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

//! Blurred "liquid glass" backdrops for AquaShell's own windows.
//!
//! The desktop behind a window is blurred by DWM through the accent policy
//! (`SetWindowCompositionAttribute`), which works the same way on Windows 10
//! (1803+) and Windows 11 and - unlike the Windows 11 system backdrops - also
//! for windows that never get activated (top bar, dock). The function is
//! resolved at runtime; if it is missing, AquaShell falls back to solid,
//! opaque surfaces.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

use crate::os::wide;

const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_DISABLED: u32 = 0;
const ACCENT_ENABLE_BLURBEHIND: u32 = 3;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;

#[repr(C)]
struct AccentPolicy {
    state: u32,
    flags: u32,
    /// Tint as 0xAABBGGRR.
    gradient: u32,
    animation: u32,
}

#[repr(C)]
struct CompositionData {
    attribute: u32,
    data: *mut c_void,
    size: usize,
}

type SetWca = unsafe extern "system" fn(HWND, *mut CompositionData) -> i32;

fn set_wca() -> Option<SetWca> {
    static FN: OnceLock<Option<usize>> = OnceLock::new();
    let addr = *FN.get_or_init(|| unsafe {
        let user32 = GetModuleHandleW(wide("user32.dll").as_ptr());
        if user32.is_null() {
            return None;
        }
        GetProcAddress(
            user32,
            c"SetWindowCompositionAttribute".as_ptr() as *const u8,
        )
        .map(|f| f as usize)
    });
    addr.map(|a| unsafe { std::mem::transmute::<usize, SetWca>(a) })
}

/// Requested blur strength.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blur {
    Strong,
    Light,
    Off,
}

impl Blur {
    pub fn from_config(s: &str) -> Blur {
        match s {
            "off" => Blur::Off,
            "light" => Blur::Light,
            _ => Blur::Strong,
        }
    }
}

/// Which backdrop technique is actually in use (shown in "About").
pub fn backend(blur: Blur) -> &'static str {
    match effective(blur) {
        Blur::Strong => "Acrylic blur (DWM accent policy)",
        Blur::Light => "Blur behind (DWM accent policy)",
        Blur::Off => "Solid surfaces",
    }
}

/// Clamps the requested blur to what this system supports.
pub fn effective(blur: Blur) -> Blur {
    if set_wca().is_none() {
        return Blur::Off;
    }
    // Acrylic arrived with Windows 10 1803 (build 17134).
    if blur == Blur::Strong && crate::os::build_number() < 17134 {
        return Blur::Light;
    }
    blur
}

/// Enables (or disables) the blurred backdrop. `tint` is straight RGBA.
pub fn apply(hwnd: HWND, blur: Blur, tint: (u8, u8, u8, u8)) -> Blur {
    let Some(f) = set_wca() else { return Blur::Off };
    let blur = effective(blur);
    let (r, g, b, a) = tint;
    // Acrylic misbehaves with a fully transparent gradient; keep a minimum.
    let a = if blur == Blur::Strong { a.max(0x10) } else { a };
    let mut policy = AccentPolicy {
        state: match blur {
            Blur::Strong => ACCENT_ENABLE_ACRYLICBLURBEHIND,
            Blur::Light => ACCENT_ENABLE_BLURBEHIND,
            Blur::Off => ACCENT_DISABLED,
        },
        flags: 2,
        gradient: (a as u32) << 24 | (b as u32) << 16 | (g as u32) << 8 | r as u32,
        animation: 0,
    };
    let mut data = CompositionData {
        attribute: WCA_ACCENT_POLICY,
        data: &mut policy as *mut AccentPolicy as *mut c_void,
        size: std::mem::size_of::<AccentPolicy>(),
    };
    let ok = unsafe { f(hwnd, &mut data) } != 0;
    if !ok {
        log::debug!("SetWindowCompositionAttribute failed");
        return Blur::Off;
    }
    blur
}

/// Clips the window (and its blur) to a rounded rectangle.
pub fn set_shape(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, radius: i32) {
    unsafe {
        let d = (radius * 2).max(0);
        let rgn = CreateRoundRectRgn(x, y, x + w + 1, y + h + 1, d, d);
        // The system owns the region after this call.
        SetWindowRgn(hwnd, rgn, 1);
    }
}
