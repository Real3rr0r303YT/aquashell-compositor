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

//! Desktop Window Manager helpers with Windows 10 fallbacks.
//!
//! Attributes that only exist on Windows 11 (corner preference, border
//! color, system backdrop) are silently skipped on Windows 10.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DwmSetWindowAttribute};

const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
const DWMWA_CLOAKED: u32 = 14;
const DWMWA_USE_IMMERSIVE_DARK_MODE_OLD: u32 = 19;
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWA_BORDER_COLOR: u32 = 34;

/// Resets a DWM color attribute to the system default.
pub const COLOR_DEFAULT: u32 = 0xFFFF_FFFF;
/// `DWMWA_COLOR_NONE`: no border at all.
pub const COLOR_NONE: u32 = 0xFFFF_FFFE;
/// Radius (at 96 DPI) of `DWMWCP_ROUND` corners on Windows 11.
pub const ROUND_CORNER_RADIUS: f32 = 8.0;

fn set_u32(hwnd: HWND, attr: u32, value: u32) -> bool {
    let hr = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attr as _,
            &value as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        )
    };
    hr >= 0
}

/// Maps the config value to `DWM_WINDOW_CORNER_PREFERENCE`.
pub fn corner_from_str(s: &str) -> u32 {
    match s.trim().to_ascii_lowercase().as_str() {
        "none" | "square" => 1,
        "round" => 2,
        "small" => 3,
        _ => 0,
    }
}

/// Sets the corner preference (Windows 11 only). Returns `true` if applied.
pub fn set_corner_preference(hwnd: HWND, pref: u32) -> bool {
    crate::os::is_windows_11() && set_u32(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, pref)
}

/// Sets the window border color (Windows 11 only).
pub fn set_border_color(hwnd: HWND, colorref: u32) -> bool {
    crate::os::is_windows_11() && set_u32(hwnd, DWMWA_BORDER_COLOR, colorref)
}

/// Dark title bar / frame for our own windows (Windows 10 1809+).
pub fn set_dark_mode(hwnd: HWND, dark: bool) {
    let attr = if crate::os::build_number() >= 18985 {
        DWMWA_USE_IMMERSIVE_DARK_MODE
    } else {
        DWMWA_USE_IMMERSIVE_DARK_MODE_OLD
    };
    set_u32(hwnd, attr, dark as u32);
}

/// Cloaked windows are invisible even though `IsWindowVisible` says otherwise
/// (suspended UWP apps, windows on other virtual desktops, ...).
pub fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as _,
            &mut cloaked as *mut u32 as *mut c_void,
            std::mem::size_of::<u32>() as u32,
        )
    };
    hr >= 0 && cloaked != 0
}

/// The visible frame of a window, without the invisible resize borders.
pub fn frame_bounds(hwnd: HWND) -> Option<RECT> {
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as _,
            &mut rc as *mut RECT as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
    };
    (hr >= 0).then_some(rc)
}
