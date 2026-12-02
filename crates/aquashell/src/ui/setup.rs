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

//! First-run setup wizard: language, then operating mode (overlay or
//! per-user shell replacement). Opens on the first start, from the
//! AquaShell menu ("Setup Wizard…"), `aquashell --setup` and
//! `aquashellctl setup`.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, IsWindowVisible, KillTimer, SetForegroundWindow, SetTimer,
    SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_SHOWWINDOW, SW_HIDE, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_TIMER, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::canvas::{Align, Canvas, Rgba};
use super::{dpi, glass, point_from_lparam, Font, HwndSlot};
use crate::config;
use crate::i18n::{pick, tr};
use crate::os;

const CLASS: &str = "AquaShell.Setup";
const TIMER_ANIM: usize = 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Language(usize),
    Overlay,
    ReplaceShell,
    Skip,
    Next,
    Back,
    Finish,
    Credit,
    Coffee,
}

thread_local! {
    static HWND_: HwndSlot = const { HwndSlot::new() };
    static HITS: RefCell<Vec<(Hit, RECT)>> = const { RefCell::new(Vec::new()) };
    static HOVER: Cell<Option<Hit>> = const { Cell::new(None) };
    static OPENED: Cell<Option<Instant>> = const { Cell::new(None) };
    static STEP: Cell<u8> = const { Cell::new(0) };
    /// Chosen mode on step 2: true = replace the shell.
    static REPLACE: Cell<bool> = const { Cell::new(false) };
}

fn hwnd() -> HWND {
    HWND_.with(|h| h.get())
}

fn size() -> (i32, i32) {
    (dpi(540), dpi(500))
}

pub fn is_visible() -> bool {
    let h = hwnd();
    !h.is_null() && unsafe { IsWindowVisible(h) } != 0
}

pub fn show() {
    if hwnd().is_null() {
        let class = super::register_class(CLASS, Some(wndproc));
        let h = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class.as_ptr(),
                os::wide("AquaShell Setup").as_ptr(),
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
    STEP.with(|s| s.set(0));
    REPLACE.with(|r| r.set(config::current().general.mode == "replace_shell"));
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
    if is_visible() {
        unsafe { ShowWindow(hwnd(), SW_HIDE) };
    }
}

fn redraw() {
    let h = hwnd();
    if !h.is_null() {
        super::apply_backdrop(h);
        unsafe { InvalidateRect(h, std::ptr::null(), 0) };
    }
}

/// Splits `text` into lines that fit `width`.
fn wrap(text: &str, font: &Font, width: i32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let candidate = if line.is_empty() {
            word.to_string()
        } else {
            format!("{line} {word}")
        };
        if !line.is_empty() && Canvas::measure(&candidate, font).0 > width {
            lines.push(std::mem::take(&mut line));
            line = word.to_string();
        } else {
            line = candidate;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

fn paint(h: HWND) {
    let theme = super::theme();
    let cfg = config::current();
    let title = Font::new(dpi(24), 700);
    let subtitle = Font::new(dpi(14), 400);
    let option_title = Font::new(dpi(15), 600);
    let body = Font::new(dpi(12), 400);
    let button_font = Font::new(dpi(14), 600);
    let small = Font::new(dpi(12), 400);
    let hover = HOVER.with(|c| c.get());
    let step = STEP.with(|s| s.get());
    let replace = REPLACE.with(|r| r.get());
    let mut hits: Vec<(Hit, RECT)> = Vec::new();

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

        // Header: logo, title, step.
        let s = dpi(52) as f32;
        let ix = (w - s) / 2.0;
        let iy = dpi(26) as f32;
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
            1.2,
            Rgba::WHITE.alpha(0.7),
            Rgba::WHITE.alpha(0.1),
        );
        super::topbar::draw_logo(c, ix + s / 2.0, iy + s / 2.0, s * 0.27, Rgba::WHITE);
        let mut y = (iy + s) as i32 + dpi(14);
        c.text(
            pick("Welcome to AquaShell", "Willkommen bei AquaShell"),
            0,
            y,
            c.w,
            dpi(32),
            &title,
            theme.text,
            Align::Center,
        );
        y += dpi(32);
        let (step_label, question) = if step == 0 {
            (
                pick("Step 1 of 2", "Schritt 1 von 2"),
                pick(
                    "Choose the language for menus and panels.",
                    "Wähle die Sprache für Menüs und Panels.",
                ),
            )
        } else {
            (
                pick("Step 2 of 2", "Schritt 2 von 2"),
                pick("How should AquaShell run?", "Wie soll AquaShell laufen?"),
            )
        };
        c.text(
            step_label,
            0,
            y,
            c.w,
            dpi(18),
            &small,
            theme.text_muted,
            Align::Center,
        );
        y += dpi(20);
        c.text(
            question,
            0,
            y,
            c.w,
            dpi(22),
            &subtitle,
            theme.text,
            Align::Center,
        );
        y += dpi(36);

        let pad = dpi(32);
        let inner = c.w - pad * 2;
        let tile = |c: &mut Canvas, r: &RECT, selected: bool, hovered: bool| {
            let fill = if selected {
                theme.accent.alpha(0.22)
            } else if hovered {
                theme.hover
            } else {
                theme.hover.fade(0.45)
            };
            let (x, y, w, h) = (
                r.left as f32,
                r.top as f32,
                (r.right - r.left) as f32,
                (r.bottom - r.top) as f32,
            );
            c.fill_rrect(x, y, w, h, dpi(14) as f32, fill);
            let border = if selected {
                theme.accent
            } else {
                Rgba::WHITE.alpha(0.25)
            };
            c.stroke_rrect(
                x,
                y,
                w,
                h,
                dpi(14) as f32,
                if selected { 2.0 } else { 1.0 },
                border,
                border.fade(0.4),
            );
        };

        if step == 0 {
            let gap = dpi(14);
            let tw = (inner - gap) / 2;
            let th = dpi(116);
            for (i, (code, native)) in crate::i18n::LANGUAGES.iter().enumerate() {
                let r = rect(pad + i as i32 * (tw + gap), y, tw, th);
                let selected = cfg.general.language == *code;
                tile(c, &r, selected, hover == Some(Hit::Language(i)));
                // The other language's name for it: "German" / "Englisch".
                let label = if *code == "de" { "German" } else { "Englisch" };
                c.text(
                    native,
                    r.left,
                    r.top + dpi(30),
                    tw,
                    dpi(28),
                    &Font::new(dpi(20), 600),
                    theme.text,
                    Align::Center,
                );
                c.text(
                    label,
                    r.left,
                    r.top + dpi(62),
                    tw,
                    dpi(20),
                    &body,
                    theme.text_muted,
                    Align::Center,
                );
                hits.push((Hit::Language(i), r));
            }
            y += th + dpi(14);
            for line in wrap(
                pick(
                    "The repository and documentation stay in English.",
                    "Repository und Dokumentation bleiben auf Englisch.",
                ),
                &small,
                inner,
            ) {
                c.text(
                    &line,
                    pad,
                    y,
                    inner,
                    dpi(18),
                    &small,
                    theme.text_muted,
                    Align::Center,
                );
                y += dpi(18);
            }
        } else {
            let options = [
                (
                    Hit::Overlay,
                    !replace,
                    pick("Overlay (recommended)", "Overlay (empfohlen)"),
                    pick(
                        "Explorer keeps running. AquaShell hides the taskbar and shows the top bar, dock and Applications Finder. Quitting restores everything at once.",
                        "Der Explorer läuft weiter. AquaShell blendet die Taskleiste aus und zeigt Top-Bar, Dock und Programme. Beim Beenden ist sofort alles wieder da.",
                    ),
                ),
                (
                    Hit::ReplaceShell,
                    replace,
                    pick("Replace Windows Explorer", "Windows Explorer ersetzen"),
                    pick(
                        "AquaShell becomes your shell from the next sign-in, for this account only (HKCU). Undo any time with \u{201c}Restore Windows Explorer\u{201d} or Ctrl+Shift+Esc \u{203a} Run new task \u{203a} aquashell --restore-explorer.",
                        "AquaShell wird ab der nächsten Anmeldung deine Shell, nur für dieses Konto (HKCU). Rückgängig jederzeit mit \u{201e}Windows Explorer wiederherstellen\u{201c} oder Strg+Umschalt+Esc \u{203a} Neuen Task ausführen \u{203a} aquashell --restore-explorer.",
                    ),
                ),
            ];
            for (hit, selected, name, desc) in options {
                let lines = wrap(desc, &body, inner - dpi(56));
                let th = dpi(40) + lines.len() as i32 * dpi(17);
                let r = rect(pad, y, inner, th);
                tile(c, &r, selected, hover == Some(hit));
                // Radio dot.
                let cx = (pad + dpi(22)) as f32;
                let cy = (y + dpi(22)) as f32;
                c.fill_circle(cx, cy, dpi(8) as f32, Rgba::WHITE.alpha(0.35));
                if selected {
                    c.fill_circle(cx, cy, dpi(8) as f32, theme.accent);
                    c.fill_circle(cx, cy, dpi(3) as f32, theme.on_accent);
                }
                c.text(
                    name,
                    pad + dpi(40),
                    y + dpi(11),
                    inner - dpi(56),
                    dpi(22),
                    &option_title,
                    theme.text,
                    Align::Left,
                );
                let mut ly = y + dpi(34);
                for line in &lines {
                    c.text(
                        line,
                        pad + dpi(40),
                        ly,
                        inner - dpi(56),
                        dpi(17),
                        &body,
                        theme.text_muted,
                        Align::Left,
                    );
                    ly += dpi(17);
                }
                hits.push((hit, r));
                y += th + dpi(10);
            }
        }

        // Buttons.
        let bh = dpi(34);
        let by = c.h - bh - dpi(52);
        let buttons: Vec<(Hit, String, bool)> = if step == 0 {
            vec![
                (Hit::Skip, pick("Skip", "Überspringen").into(), false),
                (Hit::Next, pick("Continue", "Weiter").into(), true),
            ]
        } else {
            vec![
                (Hit::Back, pick("Back", "Zurück").into(), false),
                (Hit::Finish, pick("Finish", "Fertig").into(), true),
            ]
        };
        let gap = dpi(10);
        let bw = dpi(128);
        let total = bw * buttons.len() as i32 + gap * (buttons.len() as i32 - 1);
        let mut bx = (c.w - total) / 2;
        for (hit, label, primary) in buttons {
            let (fill, fg) = if primary {
                (theme.accent, theme.on_accent)
            } else {
                (theme.hover, theme.text)
            };
            let fill = if hover == Some(hit) {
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
            c.text(&label, bx, by, bw, bh, &button_font, fg, Align::Center);
            hits.push((hit, rect(bx, by, bw, bh)));
            bx += bw + gap;
        }

        // Footer: creator credit and support link.
        let fy = c.h - dpi(34);
        c.fill_rrect(
            pad as f32,
            (fy - dpi(8)) as f32,
            inner as f32,
            1.0,
            0.0,
            theme.separator,
        );
        let credit = aquashell_ipc::CREATOR_CREDIT;
        let mut parts: Vec<(Hit, &str)> = vec![(Hit::Credit, credit)];
        if cfg.general.show_support_link {
            parts.push((Hit::Coffee, "\u{2615} Buy Me a Coffee"));
        }
        let dot = "  \u{b7}  ";
        let widths: Vec<i32> = parts
            .iter()
            .map(|(_, t)| Canvas::measure(t, &small).0)
            .collect();
        let dot_w = Canvas::measure(dot, &small).0;
        let total = widths.iter().sum::<i32>() + dot_w * (parts.len() as i32 - 1);
        let mut fx = (c.w - total) / 2;
        for (i, ((hit, text), tw)) in parts.iter().zip(widths).enumerate() {
            if i > 0 {
                c.text(
                    dot,
                    fx,
                    fy,
                    dot_w,
                    dpi(20),
                    &small,
                    theme.text_muted,
                    Align::Left,
                );
                fx += dot_w;
            }
            let color = if hover == Some(*hit) {
                theme.accent
            } else {
                theme.text_muted
            };
            c.text(text, fx, fy, tw, dpi(20), &small, color, Align::Left);
            hits.push((*hit, rect(fx, fy, tw, dpi(20))));
            fx += tw;
        }
    });
    HITS.with(|b| *b.borrow_mut() = hits);
}

fn hit_at(x: i32, y: i32) -> Option<Hit> {
    HITS.with(|b| {
        b.borrow()
            .iter()
            .find(|(_, r)| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
            .map(|(k, _)| *k)
    })
}

fn report(result: Result<(), String>) {
    if let Err(e) = result {
        log::warn!("setup: {e}");
        super::topbar::show_status(format!("{}: {e}", tr("Setup Wizard\u{2026}")));
    }
}

fn set_language(code: &str) {
    report(config::persist(
        "general",
        &[("language", code.to_string())],
    ));
    redraw();
}

/// Closes the wizard without changing the mode; it will not open again.
fn skip() {
    hide();
    report(config::persist("general", &[("setup_done", "true".into())]));
}

fn finish() {
    let replace = REPLACE.with(|r| r.get());
    let mode = if replace { "replace_shell" } else { "overlay" };
    hide();
    report(config::persist(
        "general",
        &[
            ("mode", mode.to_string()),
            ("hide_taskbar", "true".into()),
            ("setup_done", "true".into()),
        ],
    ));
    match crate::shellmode::apply(mode) {
        Ok(msg) => super::topbar::show_status(msg),
        Err(e) => {
            log::warn!("setup: {e}");
            super::topbar::show_status(e);
        }
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::safety::guard("setup", None, || match msg {
        WM_PAINT => {
            paint(h);
            Some(0)
        }
        WM_ERASEBKGND => Some(1),
        WM_KEYDOWN => {
            match wparam {
                0x1B => skip(),
                0x0D => {
                    if STEP.with(|s| s.get()) == 0 {
                        STEP.with(|s| s.set(1));
                        redraw();
                    } else {
                        finish();
                    }
                }
                _ => {}
            }
            Some(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = point_from_lparam(lparam);
            let b = hit_at(x, y);
            if HOVER.with(|c| c.replace(b)) != b {
                InvalidateRect(h, std::ptr::null(), 0);
            }
            Some(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = point_from_lparam(lparam);
            match hit_at(x, y) {
                Some(Hit::Language(i)) => {
                    if let Some((code, _)) = crate::i18n::LANGUAGES.get(i) {
                        set_language(code);
                    }
                }
                Some(Hit::Overlay) => {
                    REPLACE.with(|r| r.set(false));
                    redraw();
                }
                Some(Hit::ReplaceShell) => {
                    REPLACE.with(|r| r.set(true));
                    redraw();
                }
                Some(Hit::Next) => {
                    STEP.with(|s| s.set(1));
                    redraw();
                }
                Some(Hit::Back) => {
                    STEP.with(|s| s.set(0));
                    redraw();
                }
                Some(Hit::Skip) => skip(),
                Some(Hit::Finish) => finish(),
                Some(Hit::Credit) => {
                    os::shell_open(aquashell_ipc::TIKTOK_URL, None);
                }
                Some(Hit::Coffee) => {
                    os::shell_open(aquashell_ipc::SUPPORT_URL, None);
                }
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
