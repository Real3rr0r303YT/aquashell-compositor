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

//! Liquid-glass popover menus (top bar and dock menus).
//!
//! `popup` behaves like `TrackPopupMenu`: it runs a nested message loop and
//! returns the chosen id. Callers must not hold any `RefCell` borrow of
//! component state while calling it. Opening a popover while another one
//! is open closes the first one (toggle behaviour).

use std::cell::{Cell, RefCell};
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    GetMessageW, KillTimer, PostMessageW, PostQuitMessage, SetForegroundWindow, SetTimer,
    SetWindowPos, ShowWindow, TranslateMessage, HWND_TOPMOST, MSG, SWP_NOACTIVATE, SW_SHOW,
    WM_ACTIVATE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NULL, WM_PAINT, WM_QUIT,
    WM_TIMER, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::canvas::Align;
use super::{dpi, glass, point_from_lparam, Font};
use crate::os::wide;

const CLASS: &str = "AquaShell.Popover";
const TIMER_FADE: usize = 1;
const WM_MOUSELEAVE: u32 = 0x02A3;

pub enum Entry {
    Item {
        id: u32,
        label: String,
        checked: bool,
        enabled: bool,
    },
    Separator,
}

impl Entry {
    pub fn item(id: u32, label: impl Into<String>) -> Entry {
        Entry::Item {
            id,
            label: label.into(),
            checked: false,
            enabled: true,
        }
    }

    pub fn checked(id: u32, label: impl Into<String>, checked: bool) -> Entry {
        Entry::Item {
            id,
            label: label.into(),
            checked,
            enabled: true,
        }
    }

    pub fn enabled(id: u32, label: impl Into<String>, enabled: bool) -> Entry {
        Entry::Item {
            id,
            label: label.into(),
            checked: false,
            enabled,
        }
    }
}

struct Row {
    id: u32,
    label: String,
    checked: bool,
    enabled: bool,
    separator: bool,
    top: i32,
    height: i32,
}

struct State {
    rows: Vec<Row>,
    hover: Option<usize>,
    result: Option<u32>,
    done: bool,
    opened: Instant,
}

thread_local! {
    static ACTIVE: Cell<isize> = const { Cell::new(0) };
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
}

fn metrics() -> (i32, i32, i32, i32) {
    // (row height, separator height, padding, font size)
    (dpi(28), dpi(9), dpi(6), dpi(14))
}

/// Is a popover currently open?
pub fn is_open() -> bool {
    ACTIVE.with(|a| a.get()) != 0
}

/// Closes the open popover (if any) without a result.
pub fn close() {
    let _ = STATE.with(|s| {
        s.try_borrow_mut().map(|mut s| {
            if let Some(st) = s.as_mut() {
                st.done = true;
            }
        })
    });
    let h = ACTIVE.with(|a| a.get());
    if h != 0 {
        unsafe { PostMessageW(h as HWND, WM_NULL, 0, 0) };
    }
}

/// Shows a popover at screen position `(x, y)` and returns the chosen id.
/// With `upwards` it opens above the point (used by the dock).
pub fn popup(entries: &[Entry], x: i32, y: i32, upwards: bool) -> Option<u32> {
    if is_open() {
        close();
        return None;
    }
    if !REGISTERED.with(|r| r.replace(true)) {
        super::register_class(CLASS, Some(wndproc));
    }
    let (row_h, sep_h, pad, font_size) = metrics();
    let font = Font::new(font_size, 400);
    let mut rows = Vec::new();
    let mut top = pad;
    let mut width = dpi(180);
    for e in entries {
        match e {
            Entry::Separator => {
                rows.push(Row {
                    id: 0,
                    label: String::new(),
                    checked: false,
                    enabled: false,
                    separator: true,
                    top,
                    height: sep_h,
                });
                top += sep_h;
            }
            Entry::Item {
                id,
                label,
                checked,
                enabled,
            } => {
                let (tw, _) = super::canvas::Canvas::measure(label, &font);
                width = width.max(tw + dpi(56));
                rows.push(Row {
                    id: *id,
                    label: label.clone(),
                    checked: *checked,
                    enabled: *enabled,
                    separator: false,
                    top,
                    height: row_h,
                });
                top += row_h;
            }
        }
    }
    let height = top + pad;
    let work = super::primary_screen();
    let x = x.clamp(
        work.left + dpi(4),
        (work.right - width - dpi(4)).max(work.left),
    );
    let y = if upwards { y - height } else { y };
    let y = y.clamp(
        work.top + dpi(4),
        (work.bottom - height - dpi(4)).max(work.top),
    );

    let h = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            wide(CLASS).as_ptr(),
            wide("AquaShell Menu").as_ptr(),
            WS_POPUP,
            x,
            y,
            width,
            height,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            super::hinstance(),
            std::ptr::null(),
        )
    };
    if h.is_null() {
        return None;
    }
    let theme = super::theme();
    super::apply_backdrop(h);
    glass::set_shape(h, 0, 0, width, height, (theme.radius as i32).min(dpi(14)));
    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            rows,
            hover: None,
            result: None,
            done: false,
            opened: Instant::now(),
        })
    });
    ACTIVE.with(|a| a.set(h as isize));

    let previous = unsafe { GetForegroundWindow() };
    unsafe {
        SetWindowPos(h, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE);
        ShowWindow(h, SW_SHOW);
        SetForegroundWindow(h);
        SetTimer(h, TIMER_FADE, 15, None);
    }

    // Nested message loop until a choice is made or the popover loses focus.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        let done = STATE.with(|s| s.borrow().as_ref().map_or(true, |st| st.done));
        if done {
            break;
        }
        let r = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if r == 0 || r == -1 {
            if msg.message == WM_QUIT {
                unsafe { PostQuitMessage(msg.wParam as i32) };
            }
            break;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    let result = STATE.with(|s| s.borrow_mut().take().and_then(|st| st.result));
    ACTIVE.with(|a| a.set(0));
    unsafe {
        DestroyWindow(h);
        if !previous.is_null() && previous != h {
            SetForegroundWindow(previous);
        }
    }
    result
}

fn finish(result: Option<u32>) {
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.result = result;
            st.done = true;
        }
    });
}

fn paint(h: HWND) {
    let theme = super::theme();
    let (_, _, pad, font_size) = metrics();
    let font = Font::new(font_size, 400);
    let cfg = crate::config::current();
    super::paint_with(h, |c| {
        let st = STATE.with(|s| {
            s.borrow().as_ref().map(|st| {
                (
                    st.opened.elapsed().as_secs_f32(),
                    st.hover,
                    st.rows
                        .iter()
                        .map(|r| {
                            (
                                r.label.clone(),
                                r.checked,
                                r.enabled,
                                r.separator,
                                r.top,
                                r.height,
                            )
                        })
                        .collect::<Vec<_>>(),
                )
            })
        });
        let Some((age, hover, rows)) = st else { return };
        let dur = (cfg.animations.overlay_ms as f32 / 1000.0).max(0.001);
        if cfg.animations.enabled {
            c.opacity = super::ease(age / dur).clamp(0.0, 1.0);
        }
        let (w, hgt) = (c.w as f32, c.h as f32);
        let r = theme.radius.min(dpi(14) as f32);
        c.glass_panel(0.0, 0.0, w, hgt, r, &theme.panel);
        for (i, (label, checked, enabled, sep, top, height)) in rows.iter().enumerate() {
            if *sep {
                let y = *top as f32 + *height as f32 / 2.0;
                c.fill_rrect(
                    pad as f32 + 8.0,
                    y,
                    w - 2.0 * pad as f32 - 16.0,
                    1.0,
                    0.0,
                    theme.separator,
                );
                continue;
            }
            let selected = hover == Some(i) && *enabled;
            if selected {
                c.fill_rrect(
                    pad as f32,
                    *top as f32,
                    w - 2.0 * pad as f32,
                    *height as f32,
                    dpi(7) as f32,
                    theme.accent,
                );
            }
            let color = if !enabled {
                theme.text_muted.fade(0.6)
            } else if selected {
                theme.on_accent
            } else {
                theme.text
            };
            if *checked {
                c.text(
                    "\u{2713}",
                    pad + dpi(8),
                    *top,
                    dpi(18),
                    *height,
                    &font,
                    color,
                    Align::Left,
                );
            }
            c.text(
                label,
                pad + dpi(28),
                *top,
                c.w - 2 * pad - dpi(36),
                *height,
                &font,
                color,
                Align::Left,
            );
        }
    });
}

fn row_at(y: i32) -> Option<usize> {
    STATE.with(|s| {
        s.borrow().as_ref().and_then(|st| {
            st.rows
                .iter()
                .position(|r| !r.separator && y >= r.top && y < r.top + r.height)
        })
    })
}

fn move_hover(delta: i32) {
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            let n = st.rows.len() as i32;
            if n == 0 {
                return;
            }
            let mut i = st
                .hover
                .map_or(if delta > 0 { -1 } else { n }, |h| h as i32);
            for _ in 0..n {
                i = (i + delta).rem_euclid(n);
                let r = &st.rows[i as usize];
                if !r.separator && r.enabled {
                    st.hover = Some(i as usize);
                    return;
                }
            }
        }
    });
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::safety::guard("popover", None, || match msg {
        WM_PAINT => {
            paint(h);
            Some(0)
        }
        WM_ERASEBKGND => Some(1),
        WM_TIMER if wparam == TIMER_FADE => {
            let dur = crate::config::current().animations.overlay_ms as f32 / 1000.0;
            let age = STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .map_or(10.0, |st| st.opened.elapsed().as_secs_f32())
            });
            if age > dur {
                KillTimer(h, TIMER_FADE);
            }
            InvalidateRect(h, std::ptr::null(), 0);
            Some(0)
        }
        WM_ACTIVATE => {
            if super::loword(wparam) == 0 {
                finish(None);
            }
            Some(0)
        }
        WM_MOUSEMOVE => {
            let (_, y) = point_from_lparam(lparam);
            let row = row_at(y);
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.hover = row;
                }
            });
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut tme);
            InvalidateRect(h, std::ptr::null(), 0);
            Some(0)
        }
        WM_MOUSELEAVE => {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.hover = None;
                }
            });
            InvalidateRect(h, std::ptr::null(), 0);
            Some(0)
        }
        WM_LBUTTONUP => {
            let (_, y) = point_from_lparam(lparam);
            if let Some(i) = row_at(y) {
                let pick = STATE.with(|s| {
                    s.borrow()
                        .as_ref()
                        .and_then(|st| st.rows.get(i).filter(|r| r.enabled).map(|r| r.id))
                });
                if let Some(id) = pick {
                    finish(Some(id));
                }
            }
            Some(0)
        }
        WM_KEYDOWN => {
            match wparam {
                0x1B => finish(None),
                0x26 => move_hover(-1),
                0x28 => move_hover(1),
                0x0D => {
                    let pick = STATE.with(|s| {
                        s.borrow().as_ref().and_then(|st| {
                            st.hover
                                .and_then(|i| st.rows.get(i))
                                .filter(|r| r.enabled)
                                .map(|r| r.id)
                        })
                    });
                    if pick.is_some() {
                        finish(pick);
                    }
                }
                _ => {}
            }
            InvalidateRect(h, std::ptr::null(), 0);
            Some(0)
        }
        _ => None,
    })
    .unwrap_or_else(|| DefWindowProcW(h, msg, wparam, lparam))
}
