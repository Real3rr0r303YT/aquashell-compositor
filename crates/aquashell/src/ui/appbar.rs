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

//! Application desktop toolbar ("AppBar") registration, so maximized
//! windows do not cover the top bar (and optionally the dock).
//!
//! The AppBar API owns the reservation of AquaShell's own surfaces; see
//! `workarea.rs` for how this cooperates with `SPI_SETWORKAREA`. Every rectangle
//! the shell grants is recorded here so the work-area corrector can compute
//! targets without ever subtracting a reservation twice.

use std::sync::Mutex;

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::Shell::{SHAppBarMessage, APPBARDATA};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

/// Callback message the shell sends to our app bars.
pub const WM_APPBAR: u32 = 0x8000 + 10; // WM_APP + 10

pub const ABN_POSCHANGED: usize = 0x1;
pub const ABN_FULLSCREENAPP: usize = 0x2;

const ABM_NEW: u32 = 0x0;
const ABM_REMOVE: u32 = 0x1;
const ABM_QUERYPOS: u32 = 0x2;
const ABM_SETPOS: u32 = 0x3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

fn data(hwnd: HWND) -> APPBARDATA {
    let mut abd: APPBARDATA = unsafe { std::mem::zeroed() };
    abd.cbSize = std::mem::size_of::<APPBARDATA>() as u32;
    abd.hWnd = hwnd;
    abd.uCallbackMessage = WM_APPBAR;
    abd
}

/// A reservation the shell granted to one of our app bars.
#[derive(Clone, Copy)]
pub struct Reservation {
    hwnd: isize,
    pub edge: Edge,
    pub rect: RECT,
}

static GRANTED: Mutex<Vec<Reservation>> = Mutex::new(Vec::new());

fn record(hwnd: HWND, edge: Edge, rect: RECT) {
    if let Ok(mut g) = GRANTED.lock() {
        g.retain(|r| r.hwnd != hwnd as isize);
        g.push(Reservation {
            hwnd: hwnd as isize,
            edge,
            rect,
        });
    }
}

fn forget(hwnd: HWND) {
    if let Ok(mut g) = GRANTED.lock() {
        g.retain(|r| r.hwnd != hwnd as isize);
    }
}

/// Everything currently reserved by AquaShell's app bars.
pub fn reservations() -> Vec<Reservation> {
    GRANTED.lock().map(|g| g.clone()).unwrap_or_default()
}

/// Registers `hwnd` as an app bar (removing a stale registration first).
pub fn register(hwnd: HWND) {
    forget(hwnd);
    let mut abd = data(hwnd);
    unsafe {
        SHAppBarMessage(ABM_REMOVE, &mut abd);
        SHAppBarMessage(ABM_NEW, &mut abd);
    }
}

pub fn remove(hwnd: HWND) {
    forget(hwnd);
    let mut abd = data(hwnd);
    unsafe { SHAppBarMessage(ABM_REMOVE, &mut abd) };
}

fn request(hwnd: HWND, edge: Edge, thickness: i32) -> APPBARDATA {
    let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let mut abd = data(hwnd);
    abd.uEdge = match edge {
        Edge::Left => 0,   // ABE_LEFT
        Edge::Top => 1,    // ABE_TOP
        Edge::Right => 2,  // ABE_RIGHT
        Edge::Bottom => 3, // ABE_BOTTOM
    };
    abd.rc = match edge {
        Edge::Top => RECT {
            left: 0,
            top: 0,
            right: sw,
            bottom: thickness,
        },
        Edge::Bottom => RECT {
            left: 0,
            top: sh - thickness,
            right: sw,
            bottom: sh,
        },
        Edge::Left => RECT {
            left: 0,
            top: 0,
            right: thickness,
            bottom: sh,
        },
        Edge::Right => RECT {
            left: sw - thickness,
            top: 0,
            right: sw,
            bottom: sh,
        },
    };
    abd
}

fn clamp(rc: &mut RECT, edge: Edge, thickness: i32) {
    match edge {
        Edge::Top => rc.bottom = rc.top + thickness,
        Edge::Bottom => rc.top = rc.bottom - thickness,
        Edge::Left => rc.right = rc.left + thickness,
        Edge::Right => rc.left = rc.right - thickness,
    }
}

/// Asks the shell where an app bar of `thickness` would be placed, without
/// changing anything (used to ignore no-op position notifications).
pub fn query(hwnd: HWND, edge: Edge, thickness: i32) -> RECT {
    let mut abd = request(hwnd, edge, thickness);
    unsafe { SHAppBarMessage(ABM_QUERYPOS, &mut abd) };
    clamp(&mut abd.rc, edge, thickness);
    abd.rc
}

/// Reserves `thickness` pixels along `edge` of the primary monitor and
/// returns the rectangle the shell granted.
pub fn reserve(hwnd: HWND, edge: Edge, thickness: i32) -> RECT {
    let mut abd = request(hwnd, edge, thickness);
    unsafe {
        SHAppBarMessage(ABM_QUERYPOS, &mut abd);
        clamp(&mut abd.rc, edge, thickness);
        SHAppBarMessage(ABM_SETPOS, &mut abd);
    }
    record(hwnd, edge, abd.rc);
    abd.rc
}

pub fn same(a: &RECT, b: &RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}
