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

//! Monitor enumeration and plain rectangle math.
//!
//! All coordinates are physical pixels. Every entry point that depends on
//! them (daemon, watchdog, `--restore-taskbar`) calls [`ensure_dpi_aware`]
//! first, so the numbers stored in the taskbar marker mean the same thing in
//! every process.

use std::sync::Once;

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{BOOL, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, MonitorFromRect, HDC, HMONITOR,
    MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, MONITORINFOF_PRIMARY};

/// A serializable rectangle (left/top inclusive, right/bottom exclusive).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn from_win(rc: &RECT) -> Rect {
        Rect::new(rc.left, rc.top, rc.right, rc.bottom)
    }

    pub fn to_win(self) -> RECT {
        RECT {
            left: self.left,
            top: self.top,
            right: self.right,
            bottom: self.bottom,
        }
    }

    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub fn is_empty(&self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    pub fn intersection(&self, o: &Rect) -> Rect {
        Rect::new(
            self.left.max(o.left),
            self.top.max(o.top),
            self.right.min(o.right),
            self.bottom.min(o.bottom),
        )
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        !self.intersection(o).is_empty()
    }

    pub fn contains(&self, o: &Rect) -> bool {
        o.left >= self.left && o.top >= self.top && o.right <= self.right && o.bottom <= self.bottom
    }
}

/// One display.
#[derive(Debug, Clone, Copy)]
pub struct Monitor {
    pub handle: isize,
    pub rect: Rect,
    pub work: Rect,
    pub primary: bool,
}

/// Makes the process per-monitor DPI aware (once). Harmless if the
/// awareness was already set elsewhere.
pub fn ensure_dpi_aware() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    });
}

fn info(h: HMONITOR) -> Option<Monitor> {
    if h.is_null() {
        return None;
    }
    let mut mi: MONITORINFO = unsafe { std::mem::zeroed() };
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if unsafe { GetMonitorInfoW(h, &mut mi) } == 0 {
        return None;
    }
    Some(Monitor {
        handle: h as isize,
        rect: Rect::from_win(&mi.rcMonitor),
        work: Rect::from_win(&mi.rcWork),
        primary: mi.dwFlags & MONITORINFOF_PRIMARY != 0,
    })
}

unsafe extern "system" fn enum_proc(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    let out = &mut *(data as *mut Vec<Monitor>);
    if let Some(m) = info(h) {
        out.push(m);
    }
    1
}

/// All monitors, primary first.
pub fn all() -> Vec<Monitor> {
    let mut out: Vec<Monitor> = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(enum_proc),
            &mut out as *mut Vec<Monitor> as LPARAM,
        );
    }
    out.sort_by_key(|m| !m.primary);
    out
}

/// The monitor under the mouse cursor (nearest one if the cursor is off-screen).
pub fn at_cursor() -> Option<Monitor> {
    let mut pt = POINT { x: 0, y: 0 };
    unsafe {
        GetCursorPos(&mut pt);
        info(MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST))
    }
}

/// The monitor that shares the largest area with `r` (or the nearest one).
pub fn for_rect(r: Rect) -> Option<Monitor> {
    let rc = r.to_win();
    unsafe { info(MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST)) }
}

/// Effective DPI of a monitor (96 = 100 %).
pub fn dpi(m: &Monitor) -> u32 {
    let (mut x, mut y) = (0u32, 0u32);
    let hr = unsafe { GetDpiForMonitor(m.handle as HMONITOR, MDT_EFFECTIVE_DPI, &mut x, &mut y) };
    if hr < 0 || x == 0 {
        96
    } else {
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_math() {
        let a = Rect::new(0, 0, 100, 50);
        let b = Rect::new(90, 40, 200, 80);
        assert!(a.intersects(&b));
        assert_eq!(a.intersection(&b), Rect::new(90, 40, 100, 50));
        assert!(!a.intersects(&Rect::new(100, 0, 120, 10)));
        assert!(a.contains(&Rect::new(10, 10, 20, 20)));
        assert!(!a.contains(&b));
        assert!(Rect::new(5, 5, 5, 10).is_empty());
    }
}
