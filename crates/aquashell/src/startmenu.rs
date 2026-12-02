// AquaShell Compositor - a macOS-inspired shell layer for Windows 10 and 11.
// Copyright (C) 2026 Real3rr0r303YT
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

//! Optional replacement of the Windows Start menu by the Applications Finder.
//!
//! How it works (and why it is safe):
//! - A low-level keyboard hook runs on its **own thread** that does nothing
//!   but watch input, so a busy UI can never delay system input.
//! - When a lone Windows key press is released, an unassigned key (vkE8,
//!   the "menu mask") is injected from the hook, which Windows processes
//!   before the Win up. Windows then treats the press as a shortcut and
//!   does not open Start. The real Win down *and* up always pass through
//!   untouched: nothing is ever swallowed or synthesized for a modifier, so
//!   the Win key can never get stuck, even if an injection is blocked (e.g.
//!   by UIPI).
//! - If the Win press stays *lone* (no other key, no mouse button or wheel,
//!   no other modifier held), releasing it asks the core window to toggle
//!   the Finder. Win+L, Win+Tab, Win+D, Win+Shift+S, Win+R ... are combos and
//!   behave exactly like before.
//! - A mouse hook is installed only while Win is held, so Win+click and
//!   Win+wheel count as combos.
//! - If the foreground window is elevated (we cannot mask input for it),
//!   the press is left alone and the native Start menu opens.
//! - State resets on desktop switches (UAC, Ctrl+Alt+Del, lock) and session
//!   changes (RDP connect/disconnect, fast user switching), and a stale "Win
//!   is down" state self-heals by checking the real key state.
//! - Ctrl+Esc can be replaced as well (`intercept_ctrl_esc`).
//! - Turning it off removes the hooks immediately. If AquaShell exits or is
//!   killed, Windows removes them automatically - the native Start menu is
//!   back at once. No system setting, registry value or Explorer process is
//!   ever modified.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU8, Ordering};
use std::sync::Mutex;
use std::thread::JoinHandle;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThreadId, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetForegroundWindow, GetMessageW, KillTimer, PostMessageW, PostThreadMessageW, SetTimer,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, EVENT_SYSTEM_DESKTOPSWITCH, HHOOK,
    HWND_MESSAGE, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WH_MOUSE_LL, WINEVENT_OUTOFCONTEXT,
    WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_QUIT,
    WM_RBUTTONDOWN, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER, WM_WTSSESSION_CHANGE, WM_XBUTTONDOWN,
};

/// Posted to the core window: open/close the Applications Finder.
pub const WM_APP_START: u32 = 0x8000 + 22;

/// Thread messages for the hook thread.
const TM_MOUSE_ON: u32 = 0x8000 + 1;
const TM_MOUSE_OFF: u32 = 0x8000 + 2;
const TM_RESET: u32 = 0x8000 + 3;
const WATCH_INTERVAL_MS: u32 = 2000;

/// Marks input we inject ourselves ("AQSH").
const MARK: usize = 0x4151_5348;
const VK_LWIN: u32 = 0x5B;
const VK_RWIN: u32 = 0x5C;
const VK_ESCAPE: u32 = 0x1B;
const VK_SHIFT: i32 = 0x10;
const VK_CONTROL: i32 = 0x11;
const VK_MENU: i32 = 0x12;
const MOUSE_BUTTONS: [i32; 5] = [0x01, 0x02, 0x04, 0x05, 0x06];
/// Unassigned virtual key used as the "menu mask".
const VK_MASK: u16 = 0xE8;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static THREAD_ID: AtomicU32 = AtomicU32::new(0);
static THREAD: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
static CTRL_ESC: AtomicBool = AtomicBool::new(true);
static WIN_DOWN: AtomicBool = AtomicBool::new(false);
static WIN_COMBO: AtomicBool = AtomicBool::new(false);
/// Which Win key started the current press.
static WIN_VK: AtomicU32 = AtomicU32::new(0);
/// The current press is ours (masked); `false` = left to Windows.
static WIN_OURS: AtomicBool = AtomicBool::new(false);
static ESC_SWALLOWED: AtomicBool = AtomicBool::new(false);
static MOUSE_HOOK: AtomicIsize = AtomicIsize::new(0);
/// Last value applied from the config: 0 = none yet, 1 = off, 2 = on.
static LAST_CONFIG: AtomicU8 = AtomicU8::new(0);

pub fn is_active() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

fn notify_core() {
    let core = crate::safety::CORE_HWND.load(Ordering::SeqCst);
    if core != 0 {
        unsafe { PostMessageW(core as _, WM_APP_START, 0, 0) };
    }
}

fn key(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: MARK,
            },
        },
    }
}

fn send(inputs: &[INPUT]) {
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        )
    };
}

fn pressed(vk: i32) -> bool {
    unsafe { GetAsyncKeyState(vk) < 0 }
}

fn win_physically_down() -> bool {
    pressed(VK_LWIN as i32) || pressed(VK_RWIN as i32)
}

fn post_self(msg: u32) {
    let tid = THREAD_ID.load(Ordering::SeqCst);
    if tid != 0 {
        unsafe { PostThreadMessageW(tid, msg, 0, 0) };
    }
}

fn token_elevated(process: HANDLE) -> Option<bool> {
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            &mut elevation as *mut _ as *mut core::ffi::c_void,
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        CloseHandle(token);
        (ok != 0).then_some(elevation.TokenIsElevated != 0)
    }
}

/// `true` if the foreground window runs elevated while we do not. Input we
/// inject cannot reach it (UIPI), so we must not try to replace Start there.
fn foreground_above_us() -> bool {
    if token_elevated(unsafe { GetCurrentProcess() }) == Some(true) {
        return false;
    }
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_null() {
        return false;
    }
    let pid = crate::os::window_pid(fg);
    if pid == 0 || pid == std::process::id() {
        return false;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            // Cannot even query it: most likely protected or elevated.
            return true;
        }
        let elevated = token_elevated(h);
        CloseHandle(h);
        elevated.unwrap_or(true)
    }
}

/// Forgets any in-progress Win press (desktop or session switch, stale state).
fn reset_state() {
    WIN_DOWN.store(false, Ordering::SeqCst);
    WIN_COMBO.store(false, Ordering::SeqCst);
    WIN_OURS.store(false, Ordering::SeqCst);
    ESC_SWALLOWED.store(false, Ordering::SeqCst);
    remove_mouse_hook();
}

/// Called for a Win key down. Returns nothing: the event always passes.
fn on_win_down(vk: u32) {
    // A Win key that is still down in the system's key state means this is
    // auto-repeat. If our state says "down" but the system says "up", we
    // missed the release (lock screen, secure desktop): start fresh.
    let repeat = WIN_DOWN.load(Ordering::SeqCst) && win_physically_down();
    if repeat {
        if WIN_VK.load(Ordering::SeqCst) != vk {
            // Both Win keys held: not a lone press.
            WIN_COMBO.store(true, Ordering::SeqCst);
        }
        return;
    }
    WIN_DOWN.store(true, Ordering::SeqCst);
    WIN_VK.store(vk, Ordering::SeqCst);
    // Other modifiers already held (e.g. the Office key, Ctrl+Win+D) or a
    // mouse button held: it is a combo from the start.
    let combo = pressed(VK_SHIFT)
        || pressed(VK_CONTROL)
        || pressed(VK_MENU)
        || MOUSE_BUTTONS.iter().any(|&b| pressed(b));
    WIN_COMBO.store(combo, Ordering::SeqCst);
    let ours = !foreground_above_us();
    WIN_OURS.store(ours, Ordering::SeqCst);
    if ours {
        post_self(TM_MOUSE_ON);
    }
}

fn on_win_up(vk: u32) {
    if !WIN_DOWN.swap(false, Ordering::SeqCst) {
        return;
    }
    post_self(TM_MOUSE_OFF);
    let lone = !WIN_COMBO.load(Ordering::SeqCst)
        && WIN_VK.load(Ordering::SeqCst) == vk
        && !MOUSE_BUTTONS.iter().any(|&b| pressed(b));
    if lone && WIN_OURS.swap(false, Ordering::SeqCst) {
        // Input injected from inside the hook is processed *before* the
        // event being hooked, so the mask lands between Win down and this
        // Win up: Windows sees a shortcut and does not open Start. (Sent at
        // Win *down* it landed before the Win down and Start still opened.)
        send(&[key(VK_MASK, false), key(VK_MASK, true)]);
        notify_core();
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 || lparam == 0 {
        return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
    }
    let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
    if kb.dwExtraInfo == MARK || !ACTIVE.load(Ordering::Relaxed) {
        return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
    }
    let msg = wparam as u32;
    let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
    let vk = kb.vkCode;

    if vk == VK_LWIN || vk == VK_RWIN {
        if down {
            on_win_down(vk);
        } else if up {
            on_win_up(vk);
        }
        // The real Win key events always reach Windows.
        return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
    }

    if down && WIN_DOWN.load(Ordering::Relaxed) {
        // Any other key while Win is held makes it a shortcut: hands off.
        WIN_COMBO.store(true, Ordering::Relaxed);
    }

    if vk == VK_ESCAPE && CTRL_ESC.load(Ordering::Relaxed) && !WIN_DOWN.load(Ordering::Relaxed) {
        // Swallowing a non-modifier key is safe: its key-up is swallowed too
        // (or harmlessly passes), nothing can get stuck.
        if down && pressed(VK_CONTROL) && !pressed(VK_SHIFT) && !pressed(VK_MENU) {
            ESC_SWALLOWED.store(true, Ordering::Relaxed);
            notify_core();
            return 1;
        }
        if up && ESC_SWALLOWED.swap(false, Ordering::Relaxed) {
            return 1;
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && WIN_DOWN.load(Ordering::Relaxed) {
        match wparam as u32 {
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN | WM_MOUSEWHEEL
            | WM_MOUSEHWHEEL => WIN_COMBO.store(true, Ordering::Relaxed),
            _ => {}
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

fn install_mouse_hook() {
    if MOUSE_HOOK.load(Ordering::SeqCst) != 0 {
        return;
    }
    let h = unsafe {
        SetWindowsHookExW(
            WH_MOUSE_LL,
            Some(mouse_proc),
            GetModuleHandleW(std::ptr::null()),
            0,
        )
    };
    MOUSE_HOOK.store(h as isize, Ordering::SeqCst);
}

/// Must run on the hook thread.
fn remove_mouse_hook() {
    let h = MOUSE_HOOK.swap(0, Ordering::SeqCst);
    if h != 0 {
        unsafe { UnhookWindowsHookEx(h as HHOOK) };
    }
}

unsafe extern "system" fn on_desktop_switch(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    reset_state();
}

unsafe extern "system" fn session_wndproc(
    h: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_WTSSESSION_CHANGE {
        reset_state();
        return 0;
    }
    DefWindowProcW(h, msg, wparam, lparam)
}

/// Body of the hook thread.
unsafe fn hook_thread() {
    let module = GetModuleHandleW(std::ptr::null());
    let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), module, 0);
    if hook.is_null() {
        log::error!("could not install the keyboard hook - Start menu stays native");
        ACTIVE.store(false, Ordering::SeqCst);
        return;
    }
    THREAD_ID.store(GetCurrentThreadId(), Ordering::SeqCst);

    // Desktop switches (UAC, Ctrl+Alt+Del, lock) and session changes (RDP,
    // fast user switching) reset the key state.
    let switch_hook = SetWinEventHook(
        EVENT_SYSTEM_DESKTOPSWITCH,
        EVENT_SYSTEM_DESKTOPSWITCH,
        std::ptr::null_mut(),
        Some(on_desktop_switch),
        0,
        0,
        WINEVENT_OUTOFCONTEXT,
    );
    let class = crate::ui::register_class("AquaShell.StartMenuSession", Some(session_wndproc));
    let session = CreateWindowExW(
        0,
        class.as_ptr(),
        class.as_ptr(),
        0,
        0,
        0,
        0,
        0,
        HWND_MESSAGE,
        std::ptr::null_mut(),
        module,
        std::ptr::null(),
    );
    if !session.is_null() {
        WTSRegisterSessionNotification(session, NOTIFY_FOR_THIS_SESSION);
    }
    let watch = SetTimer(std::ptr::null_mut(), 0, WATCH_INTERVAL_MS, None);
    log::info!("Start menu replacement active (lone Win key opens the Applications Finder)");

    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
        if msg.hwnd.is_null() {
            match msg.message {
                TM_MOUSE_ON => {
                    if WIN_DOWN.load(Ordering::SeqCst) {
                        install_mouse_hook();
                    }
                    continue;
                }
                TM_MOUSE_OFF => {
                    remove_mouse_hook();
                    continue;
                }
                TM_RESET => {
                    reset_state();
                    continue;
                }
                WM_TIMER => {
                    // Self-heal a missed Win release.
                    if WIN_DOWN.load(Ordering::SeqCst) && !win_physically_down() {
                        reset_state();
                    }
                    continue;
                }
                _ => {}
            }
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    KillTimer(std::ptr::null_mut(), watch);
    if !session.is_null() {
        WTSUnRegisterSessionNotification(session);
        DestroyWindow(session);
    }
    if !switch_hook.is_null() {
        UnhookWinEvent(switch_hook);
    }
    remove_mouse_hook();
    UnhookWindowsHookEx(hook);
    reset_state();
    THREAD_ID.store(0, Ordering::SeqCst);
    log::info!("Start menu replacement removed - native Start menu restored");
}

fn start_hook_thread() {
    let Ok(mut slot) = THREAD.lock() else {
        return;
    };
    if slot.as_ref().is_some_and(|t| !t.is_finished()) {
        return;
    }
    if let Some(old) = slot.take() {
        let _ = old.join();
    }
    match std::thread::Builder::new()
        .name("aquashell-startmenu".into())
        .spawn(|| unsafe { hook_thread() })
    {
        Ok(t) => *slot = Some(t),
        Err(e) => {
            log::error!("could not start the Start menu thread: {e}");
            ACTIVE.store(false, Ordering::SeqCst);
        }
    }
}

/// Stops the hook thread and waits for it, so a quick off/on toggle can
/// never leave the replacement without a hook.
fn stop_hook_thread() {
    let Ok(mut slot) = THREAD.lock() else {
        return;
    };
    let Some(t) = slot.take() else {
        return;
    };
    // The thread publishes its id once the hook is installed.
    for _ in 0..200 {
        if t.is_finished() {
            break;
        }
        let tid = THREAD_ID.load(Ordering::SeqCst);
        if tid != 0 {
            unsafe { PostThreadMessageW(tid, WM_QUIT, 0, 0) };
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let _ = t.join();
}

static PAUSED: AtomicBool = AtomicBool::new(false);

/// Game Mode: stops the replacement for a while without changing the
/// setting, then starts it again.
pub fn pause(paused: bool) {
    if paused {
        if ACTIVE.swap(false, Ordering::SeqCst) {
            PAUSED.store(true, Ordering::SeqCst);
            stop_hook_thread();
            log::info!("start menu replacement paused");
        }
    } else if PAUSED.swap(false, Ordering::SeqCst) {
        ACTIVE.store(true, Ordering::SeqCst);
        start_hook_thread();
        log::info!("start menu replacement resumed");
    }
}

/// Turns the replacement on or off right now.
pub fn set_active(on: bool) {
    PAUSED.store(false, Ordering::SeqCst);
    let was = ACTIVE.swap(on, Ordering::SeqCst);
    if on {
        start_hook_thread();
    } else {
        stop_hook_thread();
    }
    if was != on {
        crate::ui::topbar::show_status(if on {
            "Windows key now opens Applications"
        } else {
            "Native Start menu restored"
        });
    }
}

/// Applies `intercept_start_menu` / `intercept_ctrl_esc` from the config.
/// A manual toggle stays in effect until the config value itself changes.
pub fn apply_config(cfg: &crate::config::Config) {
    CTRL_ESC.store(cfg.general.intercept_ctrl_esc, Ordering::SeqCst);
    let wanted = if cfg.general.intercept_start_menu {
        2
    } else {
        1
    };
    if LAST_CONFIG.swap(wanted, Ordering::SeqCst) != wanted {
        set_active(wanted == 2);
    }
}

/// Removes the hooks. Never blocks, so it is safe from the panic hook and
/// the console handler (Windows would also remove them on process exit).
pub fn shutdown() {
    ACTIVE.store(false, Ordering::SeqCst);
    let tid = THREAD_ID.load(Ordering::SeqCst);
    if tid != 0 {
        unsafe { PostThreadMessageW(tid, WM_QUIT, 0, 0) };
    }
}

/// Opens the real Windows Start menu even while it is replaced.
pub fn open_native() {
    post_self(TM_RESET);
    send(&[key(VK_LWIN as u16, false), key(VK_LWIN as u16, true)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn injected_keys_are_marked() {
        let k = key(VK_MASK, true);
        unsafe {
            assert_eq!(k.Anonymous.ki.dwExtraInfo, MARK);
            assert_eq!(k.Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);
        }
    }

    #[test]
    fn thread_messages_do_not_collide() {
        let ids = [TM_MOUSE_ON, TM_MOUSE_OFF, TM_RESET];
        for (i, a) in ids.iter().enumerate() {
            for b in &ids[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }
}
