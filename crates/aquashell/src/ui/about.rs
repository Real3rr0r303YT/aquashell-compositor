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

//! "About AquaShell" as a liquid-glass card: icon, version, system and
//! glass status, license, and the Buy Me a Coffee button.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, IsWindowVisible, KillTimer, SetForegroundWindow, SetTimer,
    SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_SHOWWINDOW, SW_HIDE, WM_ACTIVATE, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_TIMER, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

use super::canvas::{Align, Rgba};
use super::{dpi, glass, point_from_lparam, Font, HwndSlot};
use crate::config;
use crate::os;

const CLASS: &str = "AquaShell.About";
const TIMER_ANIM: usize = 1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Button {
    Credit,
    Coffee,
    Source,
    Close,
}

thread_local! {
    static HWND_: HwndSlot = const { HwndSlot::new() };
    static BUTTONS: RefCell<Vec<(Button, RECT)>> = const { RefCell::new(Vec::new()) };
    static HOVER: Cell<Option<Button>> = const { Cell::new(None) };
    static OPENED: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn hwnd() -> HWND {
    HWND_.with(|h| h.get())
}

fn size() -> (i32, i32) {
    (dpi(420), dpi(468))
}

pub fn show() {
    if hwnd().is_null() {
        let class = super::register_class(CLASS, Some(wndproc));
        let h = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class.as_ptr(),
                os::wide("About AquaShell").as_ptr(),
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
    let h = hwnd();
    let (w, hh) = size();
    let work = os::work_area();
    let x = work.left + (os::rect_w(&work) - w) / 2;
    let y = work.top + (os::rect_h(&work) - hh) / 2;
    OPENED.with(|o| o.set(Some(Instant::now())));
    unsafe { SetWindowPos(h, HWND_TOPMOST, x, y, w, hh, SWP_SHOWWINDOW) };
    super::apply_backdrop(h);
    glass::set_shape(h, 0, 0, w, hh, dpi(26));
    unsafe {
        SetForegroundWindow(h);
        SetFocus(h);
        SetTimer(h, TIMER_ANIM, 15, None);
        InvalidateRect(h, std::ptr::null(), 0);
    }
}

pub fn hide() {
    let h = hwnd();
    if !h.is_null() && unsafe { IsWindowVisible(h) } != 0 {
        unsafe { ShowWindow(h, SW_HIDE) };
    }
}

fn paint(h: HWND) {
    let theme = super::theme();
    let cfg = config::current();
    let title = Font::new(dpi(22), 700);
    let body = Font::new(dpi(13), 400);
    let small = Font::new(dpi(12), 400);
    let button_font = Font::new(dpi(14), 600);
    let mut buttons = Vec::new();
    let hover = HOVER.with(|c| c.get());
    super::paint_with(h, |c| {
        if cfg.animations.enabled {
            let dur = (cfg.animations.overlay_ms as f32 / 1000.0).max(0.001);
            c.opacity = super::ease(
                OPENED
                    .with(|o| o.get())
                    .map_or(1.0, |t| t.elapsed().as_secs_f32() / dur),
            )
            .clamp(0.0, 1.0);
        }
        let (w, hh) = (c.w as f32, c.h as f32);
        c.glass_panel(0.0, 0.0, w, hh, dpi(26) as f32, &theme.panel);

        // App icon: a large glass "drop" on a squircle.
        let s = dpi(84) as f32;
        let ix = (w - s) / 2.0;
        let iy = dpi(30) as f32;
        c.shadow_rrect(
            ix + 4.0,
            iy + 10.0,
            s - 8.0,
            s - 4.0,
            s * 0.24,
            s * 0.18,
            theme.shadow,
        );
        c.fill_rrect_vgrad(
            ix,
            iy,
            s,
            s,
            s * 0.24,
            theme.accent.mix(Rgba::WHITE, 0.45),
            theme.accent.mix(Rgba::BLACK, 0.15),
        );
        c.stroke_rrect(
            ix,
            iy,
            s,
            s,
            s * 0.24,
            1.5,
            Rgba::WHITE.alpha(0.7),
            Rgba::WHITE.alpha(0.1),
        );
        // Glass layer: a soft highlight over the upper half of the icon.
        c.fill_rrect_vgrad(
            ix + 3.0,
            iy + 3.0,
            s - 6.0,
            s * 0.5,
            s * 0.21,
            Rgba::WHITE.alpha(0.35),
            Rgba::WHITE.alpha(0.0),
        );
        super::topbar::draw_logo(
            c,
            ix + s / 2.0,
            iy + s / 2.0,
            s * 0.27,
            Rgba::WHITE.mix(theme.accent, 0.25),
        );

        let mut y = (iy + s) as i32 + dpi(16);
        c.text(
            "AquaShell Compositor",
            0,
            y,
            c.w,
            dpi(30),
            &title,
            theme.text,
            Align::Center,
        );
        y += dpi(30);
        c.text(
            &format!(
                "{} {}",
                crate::i18n::tr("Version"),
                env!("CARGO_PKG_VERSION")
            ),
            0,
            y,
            c.w,
            dpi(20),
            &body,
            theme.text_muted,
            Align::Center,
        );
        y += dpi(20);
        // Creator credit, a quiet link to the TikTok profile.
        let credit = aquashell_ipc::CREATOR_CREDIT;
        let cw = super::canvas::Canvas::measure(credit, &small).0;
        let cx = (c.w - cw) / 2;
        let credit_color = if hover == Some(Button::Credit) {
            theme.accent
        } else {
            theme.text_muted
        };
        c.text(
            credit,
            cx,
            y,
            cw,
            dpi(18),
            &small,
            credit_color,
            Align::Center,
        );
        buttons.push((
            Button::Credit,
            RECT {
                left: cx,
                top: y,
                right: cx + cw,
                bottom: y + dpi(18),
            },
        ));
        y += dpi(30);

        let blur = glass::backend(theme.blur);
        // "Acrylic blur (DWM accent policy)" -> "Acrylic blur": fits one line.
        let blur = blur.split(" (").next().unwrap_or_default().to_string();
        let de = crate::i18n::is_german();
        let start = match (crate::startmenu::is_active(), de) {
            (true, false) => "replaced by the Applications Finder",
            (true, true) => "durch Programme ersetzt",
            (false, false) => "native",
            (false, true) => "Windows-Standard",
        };
        let dwm = match (os::is_windows_11(), de) {
            (true, false) => "DWM: rounded corners, dark title bars",
            (true, true) => "DWM: abgerundete Ecken, dunkle Titelleisten",
            (false, false) => "DWM: square corners (Windows 10), rounded glass regions",
            (false, true) => "DWM: eckige Fenster (Windows 10), runde Glasflächen",
        };
        let shell_mode = if cfg.general.mode == "replace_shell" {
            crate::i18n::pick("Mode: replaces Explorer", "Modus: ersetzt den Explorer")
        } else {
            crate::i18n::pick("Mode: overlay", "Modus: Overlay")
        };
        for line in [
            os::os_label(),
            format!(
                "{}: {} \u{b7} {}: {blur}",
                crate::i18n::tr("Appearance"),
                crate::i18n::tr(mode_name(theme.mode)),
                crate::i18n::pick("Glass", "Glas")
            ),
            dwm.to_string(),
            format!(
                "{}: {start} \u{b7} {shell_mode}",
                crate::i18n::pick("Start menu", "Startmenü")
            ),
        ] {
            c.text(
                &line,
                dpi(24),
                y,
                c.w - dpi(48),
                dpi(20),
                &body,
                theme.text,
                Align::Center,
            );
            y += dpi(20);
        }
        y += dpi(10);
        for line in [
            "Copyright \u{a9} 2026 Real3rr0r303YT",
            crate::i18n::pick(
                "Free software under the GNU General Public License v3.0.",
                "Freie Software unter der GNU General Public License v3.0.",
            ),
            crate::i18n::pick(
                "This program comes with ABSOLUTELY NO WARRANTY.",
                "Dieses Programm wird OHNE JEDE GEWÄHRLEISTUNG bereitgestellt.",
            ),
        ] {
            c.text(
                line,
                dpi(24),
                y,
                c.w - dpi(48),
                dpi(18),
                &small,
                theme.text_muted,
                Align::Center,
            );
            y += dpi(18);
        }

        // Buttons.
        let bh = dpi(34);
        let by = c.h - bh - dpi(22);
        let mut specs = Vec::new();
        if cfg.general.show_support_link {
            specs.push((Button::Coffee, "\u{2615}  Buy Me a Coffee"));
        }
        specs.push((Button::Source, "Source Code"));
        specs.push((Button::Close, "Close"));
        let specs: Vec<(Button, String)> = specs
            .into_iter()
            .map(|(b, l)| (b, crate::i18n::tr(l)))
            .collect();
        let gap = dpi(8);
        let widths: Vec<i32> = specs
            .iter()
            .map(|(_, l)| super::canvas::Canvas::measure(l, &button_font).0 + dpi(28))
            .collect();
        let total: i32 = widths.iter().sum::<i32>() + gap * (specs.len() as i32 - 1);
        let mut bx = (c.w - total) / 2;
        for ((kind, label), bw) in specs.iter().zip(widths) {
            let hovered = hover == Some(*kind);
            let (fill, fg) = match kind {
                Button::Coffee => (Rgba::rgb(255, 221, 0), Rgba::rgb(27, 27, 27)),
                Button::Close => (theme.accent, theme.on_accent),
                Button::Source | Button::Credit => (theme.hover, theme.text),
            };
            let fill = if hovered {
                fill.mix(Rgba::WHITE, 0.18)
            } else {
                fill
            };
            c.fill_rrect(
                bx as f32,
                by as f32,
                bw as f32,
                bh as f32,
                bh as f32 / 2.0,
                fill,
            );
            c.stroke_rrect(
                bx as f32,
                by as f32,
                bw as f32,
                bh as f32,
                bh as f32 / 2.0,
                1.0,
                Rgba::WHITE.alpha(0.35),
                Rgba::TRANSPARENT,
            );
            c.text(label, bx, by, bw, bh, &button_font, fg, Align::Center);
            buttons.push((
                *kind,
                RECT {
                    left: bx,
                    top: by,
                    right: bx + bw,
                    bottom: by + bh,
                },
            ));
            bx += bw + gap;
        }
    });
    BUTTONS.with(|b| *b.borrow_mut() = buttons);
}

fn mode_name(m: super::Mode) -> &'static str {
    match m {
        super::Mode::Light => "Light",
        super::Mode::Dark => "Dark",
        super::Mode::Clear => "Clear",
    }
}

fn button_at(x: i32, y: i32) -> Option<Button> {
    BUTTONS.with(|b| {
        b.borrow()
            .iter()
            .find(|(_, r)| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
            .map(|(k, _)| *k)
    })
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::safety::guard("about", None, || match msg {
        WM_PAINT => {
            paint(h);
            Some(0)
        }
        WM_ERASEBKGND => Some(1),
        WM_ACTIVATE => {
            if super::loword(wparam) == 0 {
                hide();
            }
            None
        }
        WM_KEYDOWN => {
            if wparam == 0x1B || wparam == 0x0D {
                hide();
            }
            Some(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = point_from_lparam(lparam);
            let b = button_at(x, y);
            if HOVER.with(|c| c.replace(b)) != b {
                InvalidateRect(h, std::ptr::null(), 0);
            }
            Some(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = point_from_lparam(lparam);
            match button_at(x, y) {
                Some(Button::Credit) => {
                    hide();
                    os::shell_open(aquashell_ipc::TIKTOK_URL, None);
                }
                Some(Button::Coffee) => {
                    hide();
                    os::shell_open(aquashell_ipc::SUPPORT_URL, None);
                }
                Some(Button::Source) => {
                    hide();
                    os::shell_open(aquashell_ipc::REPO_URL, None);
                }
                Some(Button::Close) => hide(),
                None => {}
            }
            Some(0)
        }
        WM_TIMER if wparam == TIMER_ANIM => {
            let dur = config::current().animations.overlay_ms as f32 / 1000.0;
            if OPENED
                .with(|o| o.get())
                .map_or(true, |t| t.elapsed().as_secs_f32() > dur)
            {
                KillTimer(h, TIMER_ANIM);
            }
            InvalidateRect(h, std::ptr::null(), 0);
            Some(0)
        }
        _ => None,
    })
    .unwrap_or_else(|| DefWindowProcW(h, msg, wparam, lparam))
}
