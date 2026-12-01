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

//! Hiding and - above all - reliably restoring the native Windows taskbar.
//!
//! Everything here is thread-safe and allocation-light so it can be called
//! from the panic hook, the console control handler and the watchdog process.
//!
//! While the taskbar is hidden a marker file (`taskbar.hidden`) stores the
//! original auto-hide state. If AquaShell dies without cleaning up, the
//! watchdog process or `aquashell --restore-taskbar` uses it to restore.

use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Shell::{SHAppBarMessage, APPBARDATA};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, IsWindowVisible, ShowWindow, SW_HIDE, SW_SHOWNA,
};

use crate::os::wide;

const ABM_GETSTATE: u32 = 0x0000_0004;
const ABM_SETSTATE: u32 = 0x0000_000A;
const ABS_AUTOHIDE: u32 = 0x1;

static HIDDEN: AtomicBool = AtomicBool::new(false);

fn marker_path() -> PathBuf {
    crate::config::state_dir().join("taskbar.hidden")
}

/// Primary and secondary taskbar windows.
fn tray_windows() -> Vec<HWND> {
    let mut out = Vec::new();
    unsafe {
        let primary = FindWindowW(wide("Shell_TrayWnd").as_ptr(), std::ptr::null());
        if !primary.is_null() {
            out.push(primary);
        }
        let class = wide("Shell_SecondaryTrayWnd");
        let mut prev: HWND = null_mut();
        loop {
            let h = FindWindowExW(null_mut(), prev, class.as_ptr(), std::ptr::null());
            if h.is_null() {
                break;
            }
            out.push(h);
            prev = h;
            if out.len() > 16 {
                break;
            }
        }
    }
    out
}

fn appbar_data(tray: HWND, lparam: isize) -> APPBARDATA {
    let mut abd: APPBARDATA = unsafe { std::mem::zeroed() };
    abd.cbSize = std::mem::size_of::<APPBARDATA>() as u32;
    abd.hWnd = tray;
    abd.lParam = lparam as _;
    abd
}

fn get_state() -> u32 {
    let tray = tray_windows().first().copied().unwrap_or(null_mut());
    let mut abd = appbar_data(tray, 0);
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) as u32 }
}

fn set_state(state: u32) {
    let tray = tray_windows().first().copied().unwrap_or(null_mut());
    let mut abd = appbar_data(tray, state as isize);
    unsafe { SHAppBarMessage(ABM_SETSTATE, &mut abd) };
}

pub fn is_hidden() -> bool {
    HIDDEN.load(Ordering::SeqCst)
}

/// Hides the taskbar. Safe to call repeatedly (e.g. after Explorer restarts).
pub fn hide() {
    let marker = marker_path();
    if !HIDDEN.load(Ordering::SeqCst) && !marker.exists() {
        // Remember the user's original auto-hide setting before touching it.
        let original = get_state();
        if let Some(dir) = marker.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&marker, original.to_string()) {
            log::warn!("could not write taskbar marker: {e}");
        }
    }
    HIDDEN.store(true, Ordering::SeqCst);
    // Auto-hide frees the reserved screen space; SW_HIDE removes the 1px strip.
    set_state(get_state() | ABS_AUTOHIDE);
    hide_windows();
    log::info!("native taskbar hidden");
}

/// Re-hides the taskbar windows only. Explorer processes the auto-hide
/// change asynchronously and may show the taskbar again afterwards, so the
/// core window calls this again after layout and work-area changes.
pub fn hide_windows() {
    if !HIDDEN.load(Ordering::SeqCst) {
        return;
    }
    for tray in tray_windows() {
        unsafe {
            if IsWindowVisible(tray) != 0 {
                ShowWindow(tray, SW_HIDE);
            }
        }
    }
}

/// Restores the taskbar if AquaShell (or a crashed previous run) hid it.
/// Idempotent, thread-safe, and never panics.
pub fn restore() {
    let was_hidden = HIDDEN.swap(false, Ordering::SeqCst);
    let marker = marker_path();
    let saved = std::fs::read_to_string(&marker).ok();
    if !was_hidden && saved.is_none() {
        return;
    }
    let original = saved.and_then(|s| s.trim().parse::<u32>().ok());
    match original {
        Some(state) => set_state(state),
        // No record: fall back to "not auto-hidden", the Windows default.
        None => set_state(get_state() & !ABS_AUTOHIDE),
    }
    for tray in tray_windows() {
        unsafe { ShowWindow(tray, SW_SHOWNA) };
    }
    let _ = std::fs::remove_file(&marker);
    log::info!("native taskbar restored");
}

/// Emergency restore for `aquashell --restore-taskbar`: uses the marker if
/// present, otherwise only makes the taskbar visible without touching the
/// user's auto-hide preference.
pub fn force_restore() {
    if marker_path().exists() {
        restore();
    } else {
        for tray in tray_windows() {
            unsafe { ShowWindow(tray, SW_SHOWNA) };
        }
    }
}

/// `true` if a previous run left the taskbar hidden.
pub fn has_stale_marker() -> bool {
    marker_path().exists()
}
