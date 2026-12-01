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
//!   but watch keys, so a busy UI can never delay system input.
//! - Only a *lone* press of the Windows key is intercepted. If any other key
//!   is pressed while Win is held (Win+L, Win+Tab, Win+D, Win+Shift+S, ...)
//!   everything passes through untouched.
//! - For a lone Win press, the key-up is replaced by "unassigned key down/up,
//!   then Win up" (the well-known "menu mask" technique), which makes Windows
//!   treat it as a shortcut instead of opening Start. Nothing is ever kept
//!   pressed or blocked.
//! - Ctrl+Esc can be replaced as well (`intercept_ctrl_esc`).
//! - Secure-desktop UI (UAC, Ctrl+Alt+Del, lock screen) never reaches hooks.
//! - Turning it off (`aquashellctl start-menu-native`, hotkey, menu, config)
//!   removes the hook immediately. If AquaShell exits or is killed, Windows
//!   removes the hook automatically - the native Start menu is back at once.
//!   No system setting, registry value or Explorer process is ever modified.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, PostMessageW, PostThreadMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL,
    WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

/// Posted to the core window: open/close the Applications Finder.
pub const WM_APP_START: u32 = 0x8000 + 22;

/// Marks input we inject ourselves ("AQSH").
const MARK: usize = 0x4151_5348;
const VK_LWIN: u32 = 0x5B;
const VK_RWIN: u32 = 0x5C;
const VK_ESCAPE: u32 = 0x1B;
const VK_CONTROL: i32 = 0x11;
/// Unassigned virtual key used as the "menu mask".
const VK_MASK: u16 = 0xE8;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static THREAD_ID: AtomicU32 = AtomicU32::new(0);
static CTRL_ESC: AtomicBool = AtomicBool::new(true);
static WIN_DOWN: AtomicBool = AtomicBool::new(false);
static WIN_COMBO: AtomicBool = AtomicBool::new(false);
static ESC_SWALLOWED: AtomicBool = AtomicBool::new(false);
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

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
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
            if !WIN_DOWN.swap(true, Ordering::Relaxed) {
                WIN_COMBO.store(false, Ordering::Relaxed);
            }
        } else if up {
            WIN_DOWN.store(false, Ordering::Relaxed);
            if !WIN_COMBO.load(Ordering::Relaxed) {
                // Lone Win press: mask it, release Win ourselves, open the Finder.
                send(&[
                    key(VK_MASK, false),
                    key(VK_MASK, true),
                    key(vk as u16, true),
                ]);
                notify_core();
                return 1;
            }
        }
        return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
    }

    if down && WIN_DOWN.load(Ordering::Relaxed) {
        // Any other key while Win is held makes it a shortcut: hands off.
        WIN_COMBO.store(true, Ordering::Relaxed);
    }

    if vk == VK_ESCAPE && CTRL_ESC.load(Ordering::Relaxed) && !WIN_DOWN.load(Ordering::Relaxed) {
        if down && GetAsyncKeyState(VK_CONTROL) < 0 {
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

fn start_hook_thread() {
    if THREAD_ID.load(Ordering::SeqCst) != 0 {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("aquashell-startmenu".into())
        .spawn(|| unsafe {
            let hook = SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(hook_proc),
                GetModuleHandleW(std::ptr::null()),
                0,
            );
            if hook.is_null() {
                log::error!("could not install the keyboard hook - Start menu stays native");
                ACTIVE.store(false, Ordering::SeqCst);
                return;
            }
            THREAD_ID.store(GetCurrentThreadId(), Ordering::SeqCst);
            log::info!(
                "Start menu replacement active (lone Win key opens the Applications Finder)"
            );
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            UnhookWindowsHookEx(hook);
            WIN_DOWN.store(false, Ordering::SeqCst);
            THREAD_ID.store(0, Ordering::SeqCst);
            log::info!("Start menu replacement removed - native Start menu restored");
        });
    if let Err(e) = spawned {
        log::error!("could not start the Start menu thread: {e}");
        ACTIVE.store(false, Ordering::SeqCst);
    }
}

fn stop_hook_thread() {
    let tid = THREAD_ID.load(Ordering::SeqCst);
    if tid != 0 {
        unsafe { PostThreadMessageW(tid, WM_QUIT, 0, 0) };
    }
}

/// Turns the replacement on or off right now.
pub fn set_active(on: bool) {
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

/// Removes the hook (shutdown). Windows would also do this on process exit.
pub fn shutdown() {
    ACTIVE.store(false, Ordering::SeqCst);
    stop_hook_thread();
}

/// Opens the real Windows Start menu even while it is replaced.
pub fn open_native() {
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
}
