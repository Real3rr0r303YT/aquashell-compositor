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

//! Confirmation card for Restart, Shut Down and Log Out, with the macOS
//! behaviour: if you do nothing, the action runs after 60 seconds.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, KillTimer, SetForegroundWindow, SetTimer, SetWindowPos,
    ShowWindow, HWND_TOPMOST, SWP_SHOWWINDOW, SW_HIDE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_TIMER, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::canvas::{Align, Rgba};
use super::{dpi, glass, kit, point_from_lparam, Font, HwndSlot};
use crate::i18n::pick;
use crate::os;
use crate::sys::power::{self, PowerAction};

const CLASS: &str = "AquaShell.Confirm";
const TIMER_TICK: usize = 1;
/// Seconds until the action runs on its own.
pub const COUNTDOWN_S: u64 = 60;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit {
    Cancel,
    Confirm,
}

thread_local! {
    static HWND_: HwndSlot = const { HwndSlot::new() };
    static HITS: RefCell<Vec<(Hit, RECT)>> = const { RefCell::new(Vec::new()) };
    static HOVER: Cell<Option<Hit>> = const { Cell::new(None) };
    static STARTED: Cell<Option<Instant>> = const { Cell::new(None) };
    static ACTION: Cell<Option<PowerAction>> = const { Cell::new(None) };
}

fn hwnd() -> HWND {
    HWND_.with(|h| h.get())
}

/// Question, countdown line and button label for `action`.
fn texts(action: PowerAction, left: u64) -> (&'static str, String, &'static str) {
    let (question, countdown, verb) = match action {
        PowerAction::Restart => (
            pick(
                "Are you sure you want to restart your computer now?",
                "Möchtest du deinen Computer jetzt wirklich neu starten?",
            ),
            pick(
                "If you do nothing, the computer will restart automatically in {} seconds.",
                "Wenn du nichts tust, startet der Computer in {} Sekunden automatisch neu.",
            ),
            pick("Restart", "Neustarten"),
        ),
        PowerAction::ShutDown => (
            pick(
                "Are you sure you want to shut down your computer now?",
                "Möchtest du deinen Computer jetzt wirklich ausschalten?",
            ),
            pick(
                "If you do nothing, the computer will shut down automatically in {} seconds.",
                "Wenn du nichts tust, wird der Computer in {} Sekunden automatisch ausgeschaltet.",
            ),
            pick("Shut Down", "Ausschalten"),
        ),
        PowerAction::LogOut => (
            pick(
                "Are you sure you want to quit all applications and log out now?",
                "Möchtest du wirklich alle Programme beenden und dich jetzt abmelden?",
            ),
            pick(
                "If you do nothing, you will be logged out automatically in {} seconds.",
                "Wenn du nichts tust, wirst du in {} Sekunden automatisch abgemeldet.",
            ),
            pick("Log Out", "Abmelden"),
        ),
    };
    (question, countdown.replace("{}", &left.to_string()), verb)
}

fn seconds_left() -> u64 {
    let elapsed = STARTED
        .with(|s| s.get())
        .map_or(0, |t| t.elapsed().as_secs());
    COUNTDOWN_S.saturating_sub(elapsed)
}

/// Shows the confirmation for `action` (replacing an open one).
pub fn show(action: PowerAction) {
    if hwnd().is_null() {
        let class = super::register_class(CLASS, Some(wndproc));
        let h = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class.as_ptr(),
                os::wide("AquaShell").as_ptr(),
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
    ACTION.with(|a| a.set(Some(action)));
    STARTED.with(|s| s.set(Some(Instant::now())));
    let h = hwnd();
    let (w, hh) = (dpi(440), dpi(250));
    let work = os::work_area();
    let x = work.left + (os::rect_w(&work) - w) / 2;
    let y = work.top + (os::rect_h(&work) - hh) / 3;
    unsafe { SetWindowPos(h, HWND_TOPMOST, x, y, w, hh, SWP_SHOWWINDOW) };
    super::apply_backdrop(h);
    glass::set_shape(h, 0, 0, w, hh, dpi(22));
    unsafe {
        SetForegroundWindow(h);
        SetFocus(h);
        SetTimer(h, TIMER_TICK, 250, None);
        InvalidateRect(h, std::ptr::null(), 0);
    }
}

pub fn hide() {
    let h = hwnd();
    if !h.is_null() {
        unsafe {
            KillTimer(h, TIMER_TICK);
            ShowWindow(h, SW_HIDE);
        }
    }
    ACTION.with(|a| a.set(None));
}

fn confirm() {
    let action = ACTION.with(|a| a.get());
    hide();
    if let Some(action) = action {
        power::perform(action);
    }
}

fn paint(h: HWND) {
    let Some(action) = ACTION.with(|a| a.get()) else {
        return;
    };
    let theme = super::theme();
    let title = Font::new(dpi(15), 700);
    let body = Font::new(dpi(13), 400);
    let button_font = Font::new(dpi(13), 600);
    let hover = HOVER.with(|c| c.get());
    let (question, detail, verb) = texts(action, seconds_left());
    let mut hits = Vec::new();
    super::paint_with(h, |c| {
        let (w, hh) = (c.w as f32, c.h as f32);
        c.glass_panel(0.0, 0.0, w, hh, dpi(22) as f32, &theme.panel);
        // Power symbol in an accent squircle.
        let s = dpi(44) as f32;
        let ix = (w - s) / 2.0;
        let iy = dpi(20) as f32;
        c.fill_rrect_vgrad(
            ix,
            iy,
            s,
            s,
            s * 0.27,
            theme.accent.mix(Rgba::WHITE, 0.4),
            theme.accent.mix(Rgba::BLACK, 0.2),
        );
        super::glyphs::power(c, ix + s / 2.0, iy + s / 2.0, s * 0.5, Rgba::WHITE);
        let pad = dpi(28);
        let inner = c.w - pad * 2;
        let mut y = (iy + s) as i32 + dpi(12);
        for line in kit::wrap(question, &title, inner) {
            c.text(
                &line,
                pad,
                y,
                inner,
                dpi(20),
                &title,
                theme.text,
                Align::Center,
            );
            y += dpi(20);
        }
        y += dpi(6);
        for line in kit::wrap(&detail, &body, inner) {
            c.text(
                &line,
                pad,
                y,
                inner,
                dpi(18),
                &body,
                theme.text_muted,
                Align::Center,
            );
            y += dpi(18);
        }
        let bh = dpi(32);
        let bw = (inner - dpi(12)) / 2;
        let by = c.h - bh - dpi(18);
        let cancel = kit::rect(pad, by, bw, bh);
        let ok = kit::rect(pad + bw + dpi(12), by, bw, bh);
        kit::button(
            c,
            &theme,
            &cancel,
            pick("Cancel", "Abbrechen"),
            &button_font,
            false,
            hover == Some(Hit::Cancel),
        );
        kit::button(
            c,
            &theme,
            &ok,
            verb,
            &button_font,
            true,
            hover == Some(Hit::Confirm),
        );
        hits.push((Hit::Cancel, cancel));
        hits.push((Hit::Confirm, ok));
    });
    HITS.with(|b| *b.borrow_mut() = hits);
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::safety::guard("confirm", None, || match msg {
        WM_PAINT => {
            paint(h);
            Some(0)
        }
        WM_ERASEBKGND => Some(1),
        WM_KEYDOWN => {
            match wparam {
                0x1B => hide(),
                0x0D => confirm(),
                _ => {}
            }
            Some(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = point_from_lparam(lparam);
            let b = HITS.with(|v| kit::hit(&v.borrow(), x, y));
            if HOVER.with(|c| c.replace(b)) != b {
                InvalidateRect(h, std::ptr::null(), 0);
            }
            Some(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = point_from_lparam(lparam);
            match HITS.with(|v| kit::hit(&v.borrow(), x, y)) {
                Some(Hit::Cancel) => hide(),
                Some(Hit::Confirm) => confirm(),
                None => {}
            }
            Some(0)
        }
        WM_TIMER if wparam == TIMER_TICK => {
            if seconds_left() == 0 {
                confirm();
            } else {
                InvalidateRect(h, std::ptr::null(), 0);
            }
            Some(0)
        }
        _ => None,
    })
    .unwrap_or_else(|| DefWindowProcW(h, msg, wparam, lparam))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countdown_is_in_the_text() {
        for a in [
            PowerAction::Restart,
            PowerAction::ShutDown,
            PowerAction::LogOut,
        ] {
            let (_, detail, _) = texts(a, 42);
            assert!(detail.contains("42"), "{detail}");
            assert!(!detail.contains("{}"));
        }
    }
}
