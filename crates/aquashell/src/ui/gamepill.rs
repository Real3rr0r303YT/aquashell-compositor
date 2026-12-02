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

//! The Game Mode pill: a small glass capsule at the top of the primary
//! monitor ("Game Mode On" / "Game Mode Off") that fades out after a few
//! seconds. It never takes focus and lets clicks through.

use std::cell::Cell;
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetSystemMetrics, KillTimer, SetTimer, SetWindowPos,
    ShowWindow, HWND_TOPMOST, SM_CXSCREEN, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WM_ERASEBKGND,
    WM_MOUSEACTIVATE, WM_PAINT, WM_TIMER, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use super::canvas::{Align, Canvas};
use super::glyphs::{self, Glyph};
use super::{dpi, glass, Font, HwndSlot};
use crate::i18n::pick;
use crate::os;

const CLASS: &str = "AquaShell.GamePill";
const TIMER_FRAME: usize = 1;
/// Visible time, including the fade in and out.
const SHOW_S: f32 = 2.6;
const FADE_S: f32 = 0.25;

thread_local! {
    static HWND_: HwndSlot = const { HwndSlot::new() };
    static SHOWN: Cell<Option<Instant>> = const { Cell::new(None) };
    static ON: Cell<bool> = const { Cell::new(true) };
}

fn hwnd() -> HWND {
    HWND_.with(|h| h.get())
}

fn label(on: bool) -> &'static str {
    if on {
        pick("Game Mode On", "Spielmodus aktiv")
    } else {
        pick("Game Mode Off", "Spielmodus aus")
    }
}

fn size(on: bool) -> (i32, i32) {
    let font = Font::new(dpi(14), 600);
    let tw = Canvas::measure(label(on), &font).0;
    (tw + dpi(70), dpi(44))
}

/// Shows the pill for a few seconds.
pub fn show(on: bool) {
    if hwnd().is_null() {
        let class = super::register_class(CLASS, Some(wndproc));
        let h = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                class.as_ptr(),
                os::wide("AquaShell Game Mode").as_ptr(),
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
            return;
        }
        HWND_.with(|s| s.set(h));
    }
    ON.with(|o| o.set(on));
    SHOWN.with(|s| s.set(Some(Instant::now())));
    let h = hwnd();
    let (w, hh) = size(on);
    let x = (unsafe { GetSystemMetrics(SM_CXSCREEN) } - w) / 2;
    let y = dpi(48);
    unsafe {
        SetWindowPos(
            h,
            HWND_TOPMOST,
            x,
            y,
            w,
            hh,
            SWP_SHOWWINDOW | SWP_NOACTIVATE,
        )
    };
    super::apply_backdrop(h);
    glass::set_shape(h, 0, 0, w, hh, hh / 2);
    unsafe {
        SetTimer(h, TIMER_FRAME, 16, None);
        InvalidateRect(h, std::ptr::null(), 0);
    }
}

fn opacity() -> f32 {
    let t = SHOWN
        .with(|s| s.get())
        .map_or(SHOW_S, |s| s.elapsed().as_secs_f32());
    let fade_in = (t / FADE_S).clamp(0.0, 1.0);
    let fade_out = ((SHOW_S - t) / FADE_S).clamp(0.0, 1.0);
    super::ease(fade_in.min(fade_out)).clamp(0.0, 1.0)
}

fn paint(h: HWND) {
    let theme = super::theme();
    let on = ON.with(|o| o.get());
    let font = Font::new(dpi(14), 600);
    let alpha = opacity();
    super::paint_with(h, |c| {
        c.opacity = alpha;
        let (w, hh) = (c.w as f32, c.h as f32);
        c.glass_panel(0.0, 0.0, w, hh, hh / 2.0, &theme.panel);
        let r = hh / 2.0 - dpi(6) as f32;
        let cx = dpi(6) as f32 + r;
        let cy = hh / 2.0;
        c.fill_circle(
            cx,
            cy,
            r,
            if on {
                theme.accent
            } else {
                theme.text_muted.alpha(0.35)
            },
        );
        glyphs::draw(
            c,
            Glyph::Gamepad,
            cx,
            cy,
            r * 1.15,
            super::canvas::Rgba::WHITE,
        );
        let tx = (cx + r) as i32 + dpi(10);
        c.text(
            label(on),
            tx,
            0,
            c.w - tx - dpi(14),
            c.h,
            &font,
            theme.text,
            Align::Left,
        );
    });
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::safety::guard("game mode pill", None, || match msg {
        WM_PAINT => {
            paint(h);
            Some(0)
        }
        WM_ERASEBKGND => Some(1),
        // MA_NOACTIVATE
        WM_MOUSEACTIVATE => Some(3),
        WM_TIMER if wparam == TIMER_FRAME => {
            let done = !matches!(
                SHOWN.with(|s| s.get()),
                Some(t) if t.elapsed().as_secs_f32() < SHOW_S
            );
            if done {
                KillTimer(h, TIMER_FRAME);
                ShowWindow(h, SW_HIDE);
                SHOWN.with(|s| s.set(None));
            } else {
                InvalidateRect(h, std::ptr::null(), 0);
            }
            Some(0)
        }
        _ => None,
    })
    .unwrap_or_else(|| DefWindowProcW(h, msg, wparam, lparam))
}
