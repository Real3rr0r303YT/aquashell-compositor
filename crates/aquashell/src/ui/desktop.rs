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

//! The desktop when AquaShell is the shell (no Explorer): a bottom-most
//! window over every monitor that paints the Windows wallpaper and offers
//! the desktop context menu.
//!
//! With Explorer running this window is not created; Explorer's desktop
//! (and Wallpaper Engine's `WorkerW`) stay in charge. Wallpaper Engine
//! renders into Explorer's desktop, so in shell mode the static Windows
//! wallpaper is shown.

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, InvalidateRect, PaintDesktop, PAINTSTRUCT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetCursorPos, GetSystemMetrics, SetWindowPos, HWND_BOTTOM,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, WINDOWPOS, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_PAINT, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WM_WINDOWPOSCHANGING, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use super::popover::{self, Entry};
use super::HwndSlot;
use crate::i18n::pick;
use crate::os;
use crate::sys::power::{self, PowerAction};

/// Explorer's desktop class and title: tools and Explorer itself look for a
/// `Progman` window to find the running desktop.
const CLASS: &str = "Progman";
const TITLE: &str = "Program Manager";

const CMD_NEW_FOLDER: u32 = 1;
const CMD_WALLPAPER: u32 = 2;
const CMD_SETTINGS: u32 = 3;
const CMD_TERMINAL: u32 = 4;
const CMD_FILES: u32 = 5;
const CMD_LOCK: u32 = 6;
const CMD_RESTART: u32 = 7;
const CMD_SHUT_DOWN: u32 = 8;
const CMD_FINDER: u32 = 9;

thread_local! {
    static HWND_: HwndSlot = const { HwndSlot::new() };
}

fn hwnd() -> HWND {
    HWND_.with(|h| h.get())
}

pub fn exists() -> bool {
    !hwnd().is_null()
}

/// Creates the desktop window (once).
pub fn create() {
    if exists() {
        return;
    }
    let class = super::register_class(CLASS, Some(wndproc));
    let h = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            os::wide(TITLE).as_ptr(),
            WS_POPUP,
            0,
            0,
            10,
            10,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            super::hinstance(),
            std::ptr::null(),
        )
    };
    if h.is_null() {
        log::warn!("cannot create the desktop window");
        return;
    }
    HWND_.with(|s| s.set(h));
    reposition();
    log::info!("desktop window created (no Explorer shell)");
    claim_shell_window(h);
    create_tray_stand_in();
    load_wallpaper();
}

/// The wallpaper image, drawn by AquaShell: without Explorer `PaintDesktop`
/// only draws the background color for JPEG and PNG wallpapers.
static WALL: std::sync::Mutex<Option<super::canvas::Bitmap>> = std::sync::Mutex::new(None);

/// Loads the Windows wallpaper on a worker thread and repaints the desktop
/// when it is ready.
fn load_wallpaper() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    let Some(path) = crate::wallpaper::current_windows_wallpaper() else {
        return;
    };
    if !path.is_file() {
        return;
    }
    let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    // Enough detail for the screen, decoded once; scaled up when drawn.
    let scale = (1600.0 / sw.max(1) as f32).min(1.0);
    let (tw, th) = (
        ((sw as f32 * scale) as u32).max(1),
        ((sh as f32 * scale) as u32).max(1),
    );
    let h = hwnd() as isize;
    let spawned = std::thread::Builder::new()
        .name("aquashell-desktop-wallpaper".into())
        .spawn(move || {
            let bmp = crate::wallpaper::thumbnail(&path, tw, th).map(|px| super::canvas::Bitmap {
                w: tw as i32,
                h: th as i32,
                px,
            });
            log::info!(
                "desktop: wallpaper {}",
                if bmp.is_some() {
                    "loaded"
                } else {
                    "could not be read"
                }
            );
            if let Ok(mut w) = WALL.lock() {
                *w = bmp;
            }
            unsafe { InvalidateRect(h as HWND, std::ptr::null(), 0) };
        });
    if spawned.is_err() {
        log::warn!("desktop: cannot start the wallpaper loader");
    }
}

/// Paints the wallpaper on every monitor; `false` when there is none.
fn paint_wallpaper(h: HWND) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };
    let Some(bmp) = WALL.lock().ok().and_then(|w| w.clone()) else {
        return false;
    };
    let (vx, vy) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
        )
    };
    super::paint_with(h, |c| {
        c.fill_rrect(
            0.0,
            0.0,
            c.w as f32,
            c.h as f32,
            0.0,
            super::canvas::Rgba::BLACK,
        );
        for m in crate::monitors::all() {
            let r = m.rect.to_win();
            c.blit_scaled(
                &bmp,
                (r.left - vx) as f32,
                (r.top - vy) as f32,
                (r.right - r.left) as f32,
                (r.bottom - r.top) as f32,
                1.0,
            );
        }
    });
    true
}

thread_local! {
    static TRAY: HwndSlot = const { HwndSlot::new() };
}

/// An invisible `Shell_TrayWnd`. Explorer becomes the shell (taskbar and
/// desktop) only when no such window exists; with the stand-in it opens a
/// folder window instead. Tray-icon requests (`WM_COPYDATA`) are accepted
/// and dropped, so apps that add a notification icon do not stall.
fn create_tray_stand_in() {
    if !TRAY.with(|t| t.get()).is_null() {
        return;
    }
    let class = super::register_class("Shell_TrayWnd", Some(tray_wndproc));
    let h = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.as_ptr(),
            os::wide(aquashell_ipc::shell::TRAY_STAND_IN_TITLE).as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            super::hinstance(),
            std::ptr::null(),
        )
    };
    if h.is_null() {
        log::warn!("cannot create the tray stand-in");
        return;
    }
    TRAY.with(|t| t.set(h));
    log::info!("tray stand-in created");
}

unsafe extern "system" fn tray_wndproc(
    h: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    const WM_COPYDATA: u32 = 0x004A;
    const WM_CLOSE: u32 = 0x0010;
    match msg {
        WM_COPYDATA => return 1,
        // Only AquaShell removes the stand-in (see `destroy`).
        WM_CLOSE => return 0,
        _ => {}
    }
    DefWindowProcW(h, msg, wparam, lparam)
}

#[link(name = "user32")]
extern "system" {
    /// Registers the desktop window of the shell. Exported by user32 since
    /// Windows NT 4; Explorer uses it for its own desktop.
    fn SetShellWindow(hwnd: HWND) -> i32;
}

/// Makes the desktop window the session's shell window. Explorer checks it
/// on start: with a shell window present, `explorer.exe` (File Explorer,
/// "Open folder", `shell:` links) opens a folder window and does not take
/// over the session with its own taskbar and desktop.
fn claim_shell_window(h: HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetShellWindow;
    if !unsafe { GetShellWindow() }.is_null() {
        return;
    }
    if unsafe { SetShellWindow(h) } != 0 {
        log::info!("desktop registered as the shell window");
    } else {
        log::warn!("could not register the desktop as the shell window");
    }
}

/// Destroys the desktop window and the tray stand-in, which gives up the
/// shell window, so an Explorer started afterwards becomes the shell again.
pub fn destroy() {
    use windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow;
    let tray = TRAY.with(|t| t.get());
    if !tray.is_null() {
        TRAY.with(|t| t.set(std::ptr::null_mut()));
        unsafe { DestroyWindow(tray) };
    }
    let h = hwnd();
    if h.is_null() {
        return;
    }
    HWND_.with(|s| s.set(std::ptr::null_mut()));
    unsafe { DestroyWindow(h) };
    log::info!("desktop window destroyed");
}

fn reposition() {
    let h = hwnd();
    if h.is_null() {
        return;
    }
    unsafe {
        SetWindowPos(
            h,
            HWND_BOTTOM,
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        InvalidateRect(h, std::ptr::null(), 1);
    }
}

/// The user's Desktop folder.
fn desktop_dir() -> std::path::PathBuf {
    std::env::var_os("USERPROFILE")
        .map(std::path::PathBuf::from)
        .unwrap_or_default()
        .join("Desktop")
}

/// "New folder", "New folder (2)", ... in `dir`, created on disk.
pub fn new_folder_in(dir: &std::path::Path, base: &str) -> std::io::Result<std::path::PathBuf> {
    for i in 1..1000 {
        let name = if i == 1 {
            base.to_string()
        } else {
            format!("{base} ({i})")
        };
        let p = dir.join(name);
        if !p.exists() {
            std::fs::create_dir_all(&p)?;
            return Ok(p);
        }
    }
    Err(std::io::Error::other("too many folders with that name"))
}

fn open_terminal() {
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let started = if os::resolve_exe("wt.exe").is_some() {
        crate::launch::open("wt.exe", Some(&format!("-d \"{home}\"")))
    } else {
        crate::launch::open("powershell.exe", Some("-NoExit"))
    };
    if let Err(e) = started {
        super::topbar::show_status(e);
    }
}

fn show_menu() {
    let mut p = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut p) };
    let entries = vec![
        Entry::item(CMD_NEW_FOLDER, pick("New Folder", "Neuer Ordner")),
        Entry::Separator,
        Entry::item(
            CMD_WALLPAPER,
            pick("Change Wallpaper\u{2026}", "Hintergrundbild ändern\u{2026}"),
        ),
        Entry::item(CMD_SETTINGS, "AquaShell Settings\u{2026}"),
        Entry::Separator,
        Entry::item(CMD_FINDER, "Applications Finder"),
        Entry::item(CMD_TERMINAL, pick("Open Terminal", "Terminal öffnen")),
        Entry::item(
            CMD_FILES,
            pick("Open File Explorer", "Datei-Explorer öffnen"),
        ),
        Entry::Separator,
        Entry::item(CMD_LOCK, "Lock Screen"),
        Entry::item(CMD_RESTART, "Restart\u{2026}"),
        Entry::item(CMD_SHUT_DOWN, "Shut Down\u{2026}"),
    ];
    match popover::popup(&entries, p.x, p.y, false) {
        Some(CMD_NEW_FOLDER) => {
            match new_folder_in(&desktop_dir(), pick("New folder", "Neuer Ordner")) {
                Ok(dir) => {
                    os::shell_open(&dir.to_string_lossy(), None);
                }
                Err(e) => super::topbar::show_status(format!("New Folder: {e}")),
            }
        }
        Some(CMD_WALLPAPER) => crate::wallpaper::pick_image(),
        Some(CMD_SETTINGS) => super::settings::show(),
        Some(CMD_FINDER) => super::finder::toggle(),
        Some(CMD_TERMINAL) => open_terminal(),
        Some(CMD_FILES) => {
            // Explorer opens a folder window only: AquaShell's desktop is
            // the registered shell window, so it does not take over.
            let _ = crate::launch::open(
                "explorer.exe",
                Some(&format!("\"{}\"", desktop_dir().display())),
            );
        }
        Some(CMD_LOCK) => power::lock_screen(),
        Some(CMD_RESTART) => super::confirm::show(PowerAction::Restart),
        Some(CMD_SHUT_DOWN) => super::confirm::show(PowerAction::ShutDown),
        _ => {}
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::safety::guard("desktop", None, || match msg {
        WM_PAINT => {
            if !paint_wallpaper(h) {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let dc = BeginPaint(h, &mut ps);
                // The Windows background color (or a BMP wallpaper).
                PaintDesktop(dc);
                EndPaint(h, &ps);
            }
            Some(0)
        }
        WM_ERASEBKGND => Some(1),
        WM_WINDOWPOSCHANGING => {
            // Stay at the bottom of the z-order, below every window.
            let pos = lparam as *mut WINDOWPOS;
            if !pos.is_null() {
                (*pos).hwndInsertAfter = HWND_BOTTOM;
            }
            None
        }
        WM_RBUTTONUP => {
            show_menu();
            Some(0)
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            if msg == WM_SETTINGCHANGE
                && wparam
                    == windows_sys::Win32::UI::WindowsAndMessaging::SPI_SETDESKWALLPAPER as usize
            {
                load_wallpaper();
            }
            reposition();
            None
        }
        _ => None,
    })
    .unwrap_or_else(|| DefWindowProcW(h, msg, wparam, lparam))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_folder_names_are_unique() {
        let dir = std::env::temp_dir().join(format!("aqs-desktop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = new_folder_in(&dir, "New folder").unwrap();
        let b = new_folder_in(&dir, "New folder").unwrap();
        assert!(a.ends_with("New folder"));
        assert!(b.ends_with("New folder (2)"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
