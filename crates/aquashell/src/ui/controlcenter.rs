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

//! The Control Center: a liquid-glass panel that drops down under the
//! top-right corner of the bar, with Wi-Fi, Bluetooth, Appearance and
//! Glass Blur tiles and Display / Sound sliders.
//!
//! Appearance and Glass Blur are applied by editing `appearance.mode` /
//! `appearance.glass_blur` in the user's `aquashell.toml` (a minimal,
//! comment-preserving line edit) and reloading the configuration. This
//! keeps a single source of truth, survives restarts like macOS does, and
//! reuses the normal live-reload path that refreshes every surface. If the
//! file cannot be written, nothing changes and the bar shows why.
//!
//! The panel closes on Esc, on a click outside (deactivation) and when the
//! Control Center glyph is clicked again.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, IsWindowVisible, KillTimer, PostMessageW, SetForegroundWindow,
    SetTimer, SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SW_HIDE, WM_ACTIVATE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_PAINT, WM_TIMER, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::canvas::{Align, Canvas, Rgba};
use super::glyphs::{self, Glyph};
use super::{dpi, glass, point_from_lparam, Font, HwndSlot};
use crate::config;
use crate::sys::{self, NetJob};

const CLASS: &str = "AquaShell.ControlCenter";
const TIMER_ANIM: usize = 1;
const WM_APP_OPEN_MENU: u32 = 0x8000 + 42;
/// How long a toggled radio shows its new state before the worker confirms.
const OPTIMISTIC: Duration = Duration::from_secs(5);

const MODES: [(&str, &str); 4] = [
    ("auto", "Auto"),
    ("light", "Light"),
    ("dark", "Dark"),
    ("clear", "Clear"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    WifiToggle,
    WifiRow,
    BtToggle,
    BtRow,
    Blur,
    Mode(usize),
    Brightness,
    Volume,
    WallImage,
    WallEngine,
    Game,
}

#[derive(Default)]
struct Cc {
    opened: Option<Instant>,
    hits: Vec<(Hit, RECT)>,
    hover: Option<Hit>,
    drag: Option<Hit>,
    /// Slider tracks `(x, width)` for drag math.
    tracks: Vec<(Hit, f32, f32)>,
    wifi_override: Option<(bool, Instant)>,
    bt_override: Option<(bool, Instant)>,
    anchor: (i32, i32),
}

thread_local! {
    static HWND_: HwndSlot = const { HwndSlot::new() };
    static CC: RefCell<Cc> = RefCell::new(Cc::default());
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
}

fn hwnd() -> HWND {
    HWND_.with(|h| h.get())
}

fn size() -> (i32, i32) {
    (dpi(336), dpi(538))
}

/// Repaints the open Control Center (Game Mode switched elsewhere).
pub fn invalidate() {
    if is_open() {
        unsafe { InvalidateRect(hwnd(), std::ptr::null(), 0) };
    }
}

pub fn is_open() -> bool {
    let h = hwnd();
    !h.is_null() && unsafe { IsWindowVisible(h) } != 0
}

pub fn toggle() {
    if is_open() {
        hide();
    } else {
        show();
    }
}

fn ensure_window() -> HWND {
    let h = hwnd();
    if !h.is_null() {
        return h;
    }
    if !REGISTERED.with(|r| r.replace(true)) {
        super::register_class(CLASS, Some(wndproc));
    }
    let h = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            crate::os::wide(CLASS).as_ptr(),
            crate::os::wide("Control Center").as_ptr(),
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
    if !h.is_null() {
        HWND_.with(|s| s.set(h));
    }
    h
}

/// Final (not animated) position: under the top-right corner of the bar.
fn anchor(w: i32, h: i32) -> (i32, i32) {
    let screen = super::primary_screen();
    let margin = dpi(8);
    let x = screen.right - w - margin;
    let y = match super::topbar::bar_rect() {
        Some(bar) if super::topbar::at_bottom() => bar.top - h - margin,
        Some(bar) => bar.bottom + margin,
        None => crate::os::work_area().top + margin,
    };
    let x = x.max(screen.left + margin);
    let y = y.clamp(screen.top, (screen.bottom - h).max(screen.top));
    (x, y)
}

pub fn show() {
    if super::popover::is_open() {
        super::popover::close();
    }
    let h = ensure_window();
    if h.is_null() {
        return;
    }
    let (w, hh) = size();
    let (x, y) = anchor(w, hh);
    CC.with(|c| {
        let mut c = c.borrow_mut();
        c.opened = Some(Instant::now());
        c.anchor = (x, y);
        c.drag = None;
        c.hover = None;
    });
    sys::refresh_display();
    sys::request(NetJob::Refresh);
    let start_y = y + slide_offset(0.0);
    unsafe { SetWindowPos(h, HWND_TOPMOST, x, start_y, w, hh, SWP_SHOWWINDOW) };
    super::apply_backdrop(h);
    glass::set_shape(h, 0, 0, w, hh, panel_radius());
    unsafe {
        SetForegroundWindow(h);
        SetFocus(h);
        SetTimer(h, TIMER_ANIM, 15, None);
        InvalidateRect(h, std::ptr::null(), 0);
    }
    super::topbar::invalidate();
}

pub fn hide() {
    let h = hwnd();
    if !h.is_null() && unsafe { IsWindowVisible(h) } != 0 {
        unsafe {
            ReleaseCapture();
            ShowWindow(h, SW_HIDE);
        }
        CC.with(|c| c.borrow_mut().drag = None);
        super::topbar::invalidate();
    }
}

/// New system status: repaint if visible.
pub fn on_status() {
    if is_open() {
        unsafe { InvalidateRect(hwnd(), std::ptr::null(), 0) };
    }
}

fn panel_radius() -> i32 {
    dpi(22)
}

fn slide_offset(progress: f32) -> i32 {
    let dist = dpi(10) as f32 * (1.0 - progress);
    if super::topbar::at_bottom() {
        dist as i32
    } else {
        -(dist as i32)
    }
}

fn progress() -> f32 {
    let cfg = config::current();
    if !cfg.animations.enabled {
        return 1.0;
    }
    let dur = (cfg.animations.overlay_ms as f32 / 1000.0).max(0.001);
    CC.with(|c| c.borrow().opened)
        .map_or(1.0, |t| super::ease(t.elapsed().as_secs_f32() / dur))
        .clamp(0.0, 1.0)
}

// ---------------------------------------------------------------------------
// Settings persistence
// ---------------------------------------------------------------------------

/// Sets `key = "value"` inside the first of `sections` present in a TOML
/// document, preserving everything else (comments, order, line endings).
/// Adds the key (or the first section) when missing.
pub fn set_toml_key(text: &str, sections: &[&str], key: &str, value: &str) -> String {
    set_toml_value(text, sections, key, &format!("\"{value}\""))
}

/// Like `set_toml_key`, but writes `raw` as it is (booleans, numbers).
pub fn set_toml_value(text: &str, sections: &[&str], key: &str, raw: &str) -> String {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<&str> = text.lines().collect();
    let new_line = |indent: &str, comment: &str| {
        let comment = if comment.is_empty() {
            String::new()
        } else {
            format!(" {comment}")
        };
        format!("{indent}{key} = {raw}{comment}")
    };
    let section_of = |line: &str| -> Option<String> {
        let t = line.trim();
        if t.starts_with("[[") {
            return Some(String::new());
        }
        let inner = t.strip_prefix('[')?;
        let end = inner.find(']')?;
        Some(inner[..end].trim().to_string())
    };
    // Locate candidate sections: (header index, end index exclusive).
    let mut spans: Vec<(String, usize, usize)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if let Some(name) = section_of(line) {
            if let Some(last) = spans.last_mut() {
                last.2 = i;
            }
            spans.push((name, i, lines.len()));
        }
    }
    let wanted: Vec<&(String, usize, usize)> = spans
        .iter()
        .filter(|(n, _, _)| sections.contains(&n.as_str()))
        .collect();
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    let key_line = |line: &str| -> Option<(String, String)> {
        let indent_len = line.len() - line.trim_start().len();
        let rest = line.trim_start();
        let after = rest.strip_prefix(key)?;
        let after = after.trim_start().strip_prefix('=')?.trim_start();
        // Find the end of the value to keep a trailing comment.
        let value_end = if let Some(q) = after.strip_prefix('"') {
            q.find('"').map_or(after.len(), |e| e + 2)
        } else {
            after.find('#').unwrap_or(after.len())
        };
        let comment = after[value_end.min(after.len())..].trim();
        let comment = if comment.starts_with('#') {
            comment.to_string()
        } else {
            String::new()
        };
        Some((line[..indent_len].to_string(), comment))
    };
    for (_, start, end) in &wanted {
        for i in start + 1..*end {
            if let Some((indent, comment)) = key_line(lines[i]) {
                out[i] = new_line(&indent, &comment);
                return out.join(eol) + if text.ends_with('\n') { eol } else { "" };
            }
        }
    }
    if let Some((_, start, _)) = wanted.first() {
        out.insert(start + 1, new_line("", ""));
    } else {
        if out.last().is_some_and(|l| !l.trim().is_empty()) {
            out.push(String::new());
        }
        out.push(format!(
            "[{}]",
            sections.first().copied().unwrap_or("appearance")
        ));
        out.push(new_line("", ""));
    }
    out.join(eol) + eol
}

/// Persists an appearance key and reloads the configuration.
fn apply_appearance(key: &str, value: &str) {
    let path = config::path();
    let result = std::fs::read_to_string(&path)
        .map(|text| set_toml_key(&text, &["appearance", "theme"], key, value))
        .and_then(|text| std::fs::write(&path, text));
    match result {
        Ok(()) => {
            crate::app::reload_config(true);
            let h = hwnd();
            if !h.is_null() {
                super::apply_backdrop(h);
                unsafe { InvalidateRect(h, std::ptr::null(), 0) };
            }
        }
        Err(e) => {
            log::warn!("cannot update {}: {e}", path.display());
            super::topbar::show_status(format!("Cannot save the setting: {e}"));
        }
    }
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

fn tile(c: &mut Canvas, x: f32, y: f32, w: f32, h: f32, theme: &super::Theme) {
    let bg = if theme.dark {
        Rgba::WHITE.alpha(0.08)
    } else {
        Rgba::WHITE.alpha(0.45)
    };
    c.fill_rrect(x, y, w, h, dpi(18) as f32, bg);
    c.stroke_rrect(
        x,
        y,
        w,
        h,
        dpi(18) as f32,
        1.0,
        Rgba::WHITE.alpha(if theme.dark { 0.18 } else { 0.7 }),
        theme.separator,
    );
}

/// Round toggle button with a glyph.
#[allow(clippy::too_many_arguments)]
fn round_button(
    c: &mut Canvas,
    cx: f32,
    cy: f32,
    r: f32,
    on: bool,
    g: Glyph,
    hot: bool,
    theme: &super::Theme,
) {
    let bg = if on {
        theme.accent
    } else if theme.dark {
        Rgba::WHITE.alpha(0.16)
    } else {
        Rgba::BLACK.alpha(0.09)
    };
    let bg = if hot { bg.mix(Rgba::WHITE, 0.15) } else { bg };
    c.fill_circle(cx, cy, r, bg);
    glyphs::draw(
        c,
        g,
        cx,
        cy,
        r * 1.05,
        if on { Rgba::WHITE } else { theme.text },
    );
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> RECT {
    RECT {
        left: x as i32,
        top: y as i32,
        right: (x + w) as i32,
        bottom: (y + h) as i32,
    }
}

fn effective(over: Option<(bool, Instant)>, actual: bool) -> bool {
    match over {
        Some((v, t)) if t.elapsed() < OPTIMISTIC => v,
        _ => actual,
    }
}

fn paint(h: HWND) {
    let theme = super::theme();
    let cfg = config::current();
    let snap = sys::snapshot();
    let title = Font::new(dpi(13), 600);
    let small = Font::new(dpi(12), 400);
    let seg_font = Font::new(dpi(12), 600);
    let (hover, wifi_over, bt_over) = CC.with(|c| {
        let c = c.borrow();
        (c.hover, c.wifi_override, c.bt_override)
    });
    let mut hits = Vec::new();
    let mut tracks = Vec::new();
    let opacity = progress();
    super::paint_with(h, |c| {
        c.opacity = opacity;
        let (w, hh) = (c.w as f32, c.h as f32);
        c.glass_panel(0.0, 0.0, w, hh, panel_radius() as f32, &theme.panel);
        let pad = dpi(12) as f32;
        let gap = dpi(10) as f32;
        let col_w = (w - 2.0 * pad - gap) / 2.0;

        // Connectivity tile: Wi-Fi and Bluetooth rows.
        let top = pad;
        let tile_h = dpi(124) as f32;
        tile(c, pad, top, col_w, tile_h, &theme);
        let r = dpi(16) as f32;
        let wifi_on = effective(wifi_over, snap.wifi.power);
        let bt_on = effective(bt_over, snap.bluetooth.power);
        let rows = [
            (
                Hit::WifiToggle,
                Hit::WifiRow,
                "Wi-Fi",
                wifi_on && snap.wifi.available,
                Glyph::Wifi(3, true),
                if !snap.wifi.available {
                    "Not available".to_string()
                } else if !wifi_on {
                    "Off".to_string()
                } else {
                    snap.wifi
                        .connected
                        .as_ref()
                        .map_or("Not connected".to_string(), |(s, _)| {
                            if s.is_empty() {
                                "Connected".to_string()
                            } else {
                                s.clone()
                            }
                        })
                },
            ),
            (
                Hit::BtToggle,
                Hit::BtRow,
                "Bluetooth",
                bt_on && snap.bluetooth.available,
                Glyph::Bluetooth,
                if !snap.bluetooth.available {
                    "Not available".to_string()
                } else if !bt_on {
                    "Off".to_string()
                } else {
                    match snap.bluetooth.connected_count() {
                        0 => "On".to_string(),
                        1 => "1 device".to_string(),
                        n => format!("{n} devices"),
                    }
                },
            ),
        ];
        for (i, (toggle, row, label, on, g, sub)) in rows.into_iter().enumerate() {
            let ry = top + tile_h / 2.0 * i as f32;
            let cy = ry + tile_h / 4.0;
            let cx = pad + dpi(12) as f32 + r;
            round_button(c, cx, cy, r, on, g, hover == Some(toggle), &theme);
            hits.push((toggle, rect(cx - r, cy - r, 2.0 * r, 2.0 * r)));
            let tx = (cx + r) as i32 + dpi(9);
            let tw = (pad + col_w) as i32 - tx - dpi(8);
            c.text(
                &crate::i18n::tr(label),
                tx,
                cy as i32 - dpi(16),
                tw,
                dpi(17),
                &title,
                theme.text,
                Align::Left,
            );
            c.text(
                &crate::i18n::tr(&sub),
                tx,
                cy as i32 + dpi(1),
                tw,
                dpi(16),
                &small,
                theme.text_muted,
                Align::Left,
            );
            hits.push((row, rect(cx + r, ry, pad + col_w - cx - r, tile_h / 2.0)));
        }

        // Glass Blur tile.
        let gx = pad + col_w + gap;
        tile(c, gx, top, col_w, tile_h, &theme);
        let blur_on = cfg.appearance.glass_blur != "off";
        let bcx = gx + col_w / 2.0;
        let bcy = top + dpi(44) as f32;
        round_button(
            c,
            bcx,
            bcy,
            dpi(22) as f32,
            blur_on,
            Glyph::Drop,
            hover == Some(Hit::Blur),
            &theme,
        );
        c.text(
            &crate::i18n::tr("Glass Blur"),
            gx as i32,
            (top as i32) + dpi(72),
            col_w as i32,
            dpi(18),
            &title,
            theme.text,
            Align::Center,
        );
        c.text(
            &crate::i18n::tr(if blur_on { "On" } else { "Off" }),
            gx as i32,
            (top as i32) + dpi(90),
            col_w as i32,
            dpi(16),
            &small,
            theme.text_muted,
            Align::Center,
        );
        hits.push((Hit::Blur, rect(gx, top, col_w, tile_h)));

        // Game Mode tile.
        let gy = top + tile_h + gap;
        let gh = dpi(64) as f32;
        let full = w - 2.0 * pad;
        tile(c, pad, gy, full, gh, &theme);
        let game_on = crate::gaming::is_active();
        let gr = dpi(18) as f32;
        let gcx = pad + dpi(12) as f32 + gr;
        let gcy = gy + gh / 2.0;
        round_button(
            c,
            gcx,
            gcy,
            gr,
            game_on,
            Glyph::Gamepad,
            hover == Some(Hit::Game),
            &theme,
        );
        let gtx = (gcx + gr) as i32 + dpi(10);
        let gtw = (pad + full) as i32 - gtx - dpi(12);
        c.text(
            &crate::i18n::tr("Game Mode"),
            gtx,
            gcy as i32 - dpi(17),
            gtw,
            dpi(18),
            &title,
            theme.text,
            Align::Left,
        );
        let game_sub = if game_on {
            "On"
        } else if cfg.gaming.auto_enable {
            "Automatic for fullscreen games"
        } else {
            "Off"
        };
        c.text(
            &crate::i18n::tr(game_sub),
            gtx,
            gcy as i32 + dpi(1),
            gtw,
            dpi(16),
            &small,
            theme.text_muted,
            Align::Left,
        );
        hits.push((Hit::Game, rect(pad, gy, full, gh)));

        // Appearance tile: segmented control.
        let ay = gy + gh + gap;
        let ah = dpi(72) as f32;
        tile(c, pad, ay, full, ah, &theme);
        let moon_x = pad + dpi(20) as f32;
        glyphs::moon(c, moon_x, ay + dpi(20) as f32, dpi(15) as f32, theme.text);
        c.text(
            &crate::i18n::tr("Appearance"),
            moon_x as i32 + dpi(14),
            ay as i32 + dpi(8),
            dpi(200),
            dpi(24),
            &title,
            theme.text,
            Align::Left,
        );
        let sx = pad + dpi(10) as f32;
        let sw = full - dpi(20) as f32;
        let sh = dpi(28) as f32;
        let sy = ay + ah - sh - dpi(10) as f32;
        let track = if theme.dark {
            Rgba::BLACK.alpha(0.25)
        } else {
            Rgba::BLACK.alpha(0.07)
        };
        c.fill_rrect(sx, sy, sw, sh, sh / 2.0, track);
        let seg = sw / MODES.len() as f32;
        for (i, (value, label)) in MODES.iter().enumerate() {
            let x = sx + seg * i as f32;
            let selected = cfg.appearance.mode == *value;
            if selected {
                c.shadow_rrect(
                    x + 2.0,
                    sy + 3.0,
                    seg - 4.0,
                    sh - 4.0,
                    (sh - 4.0) / 2.0,
                    3.0,
                    Rgba::BLACK.alpha(0.18),
                );
                c.fill_rrect(
                    x + 2.0,
                    sy + 2.0,
                    seg - 4.0,
                    sh - 4.0,
                    (sh - 4.0) / 2.0,
                    if theme.dark {
                        Rgba::WHITE.alpha(0.28)
                    } else {
                        Rgba::WHITE
                    },
                );
            } else if hover == Some(Hit::Mode(i)) {
                c.fill_rrect(
                    x + 2.0,
                    sy + 2.0,
                    seg - 4.0,
                    sh - 4.0,
                    (sh - 4.0) / 2.0,
                    theme.hover,
                );
            }
            c.text(
                &crate::i18n::tr(label),
                x as i32,
                sy as i32,
                seg as i32,
                sh as i32,
                &seg_font,
                theme.text,
                Align::Center,
            );
            hits.push((Hit::Mode(i), rect(x, sy, seg, sh)));
        }

        // Display and Sound sliders.
        let mut y = ay + ah + gap;
        let sl_h = dpi(70) as f32;
        let sliders = [
            (
                Hit::Brightness,
                "Display",
                Glyph::Sun,
                snap.display.supported,
                snap.display.brightness as f32 / 100.0,
                if snap.control_ready {
                    "Not supported"
                } else {
                    "Checking\u{2026}"
                },
            ),
            (
                Hit::Volume,
                "Sound",
                Glyph::Speaker(snap.audio.level, snap.audio.muted),
                snap.audio.available,
                snap.audio.level,
                if snap.control_ready {
                    "No output device"
                } else {
                    "Checking\u{2026}"
                },
            ),
        ];
        for (hit, label, g, ok, value, missing) in sliders {
            tile(c, pad, y, full, sl_h, &theme);
            c.text(
                &crate::i18n::tr(label),
                pad as i32 + dpi(14),
                y as i32 + dpi(6),
                dpi(200),
                dpi(22),
                &title,
                theme.text,
                Align::Left,
            );
            let tx = pad + dpi(12) as f32;
            let tw = full - dpi(24) as f32;
            let th = dpi(24) as f32;
            let ty = y + sl_h - th - dpi(12) as f32;
            if ok {
                super::popover::draw_slider(c, tx, ty, tw, th, value, g);
                hits.push((hit, rect(tx, ty - 4.0, tw, th + 8.0)));
                tracks.push((hit, tx, tw));
            } else {
                c.text(
                    &crate::i18n::tr(missing),
                    tx as i32,
                    ty as i32,
                    tw as i32,
                    th as i32,
                    &small,
                    theme.text_muted,
                    Align::Left,
                );
            }
            y += sl_h + gap;
        }

        // Wallpaper tile: two pill buttons.
        let wh = dpi(64) as f32;
        tile(c, pad, y, full, wh, &theme);
        c.text(
            &crate::i18n::tr("Wallpaper"),
            pad as i32 + dpi(14),
            y as i32 + dpi(6),
            dpi(200),
            dpi(22),
            &title,
            theme.text,
            Align::Left,
        );
        let bh = dpi(26) as f32;
        let by = y + wh - bh - dpi(10) as f32;
        let bw = (full - dpi(24) as f32 - gap) / 2.0;
        for (i, (hit, label)) in [
            (Hit::WallImage, "Choose Image\u{2026}"),
            (Hit::WallEngine, "Wallpaper Engine\u{2026}"),
        ]
        .into_iter()
        .enumerate()
        {
            let bx = pad + dpi(12) as f32 + (bw + gap) * i as f32;
            let bg = if hover == Some(hit) {
                theme.accent
            } else if theme.dark {
                Rgba::WHITE.alpha(0.14)
            } else {
                Rgba::BLACK.alpha(0.07)
            };
            c.fill_rrect(bx, by, bw, bh, bh / 2.0, bg);
            c.text(
                &crate::i18n::tr(label),
                bx as i32,
                by as i32,
                bw as i32,
                bh as i32,
                &seg_font,
                if hover == Some(hit) {
                    Rgba::WHITE
                } else {
                    theme.text
                },
                Align::Center,
            );
            hits.push((hit, rect(bx, by, bw, bh)));
        }
    });
    CC.with(|c| {
        let mut c = c.borrow_mut();
        c.hits = hits;
        c.tracks = tracks;
    });
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

fn hit_at(x: i32, y: i32) -> Option<Hit> {
    CC.with(|c| {
        c.borrow()
            .hits
            .iter()
            .find(|(_, r)| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
            .map(|(h, _)| *h)
    })
}

/// Slider value (0..=1) for client x on the track of `hit`.
fn slider_value(hit: Hit, x: i32) -> Option<f32> {
    let (tx, tw) = CC.with(|c| {
        c.borrow()
            .tracks
            .iter()
            .find(|(h, _, _)| *h == hit)
            .map(|(_, x, w)| (*x, *w))
    })?;
    let th = dpi(24) as f32;
    Some(((x as f32 - tx - th / 2.0) / (tw - th).max(1.0)).clamp(0.0, 1.0))
}

fn drag(hit: Hit, x: i32) {
    let Some(v) = slider_value(hit, x) else {
        return;
    };
    match hit {
        Hit::Brightness => sys::set_brightness((v * 100.0).round() as u8),
        Hit::Volume => {
            sys::set_volume(v);
            super::topbar::invalidate();
        }
        _ => {}
    }
    unsafe { InvalidateRect(hwnd(), std::ptr::null(), 0) };
}

fn click(h: HWND, hit: Hit) {
    let snap = sys::snapshot();
    match hit {
        Hit::WifiToggle if snap.wifi.available => {
            let on = !CC.with(|c| effective(c.borrow().wifi_override, snap.wifi.power));
            CC.with(|c| c.borrow_mut().wifi_override = Some((on, Instant::now())));
            sys::request(NetJob::WifiPower(on));
        }
        Hit::BtToggle if snap.bluetooth.available => {
            let on = !CC.with(|c| effective(c.borrow().bt_override, snap.bluetooth.power));
            CC.with(|c| c.borrow_mut().bt_override = Some((on, Instant::now())));
            sys::request(NetJob::BluetoothPower(on));
        }
        Hit::WifiRow | Hit::BtRow => {
            // Close first, then open the bar's menu outside this handler.
            hide();
            let which = if hit == Hit::WifiRow { 0 } else { 1 };
            unsafe { PostMessageW(h, WM_APP_OPEN_MENU, which, 0) };
            return;
        }
        Hit::WallImage | Hit::WallEngine => {
            // Close first: the file dialog is modal.
            hide();
            if hit == Hit::WallImage {
                crate::wallpaper::pick_image();
            } else {
                crate::wallpaper::pick_engine_scene();
            }
            return;
        }
        Hit::Game => {
            crate::gaming::switch(None);
        }
        Hit::Blur => {
            let on = config::current().appearance.glass_blur != "off";
            apply_appearance("glass_blur", if on { "off" } else { "strong" });
        }
        Hit::Mode(i) => {
            if let Some((value, _)) = MODES.get(i) {
                if config::current().appearance.mode != *value {
                    apply_appearance("mode", value);
                }
            }
        }
        _ => {}
    }
    unsafe { InvalidateRect(h, std::ptr::null(), 0) };
}

fn on_timer(h: HWND) {
    let p = progress();
    let (x, y) = CC.with(|c| c.borrow().anchor);
    unsafe {
        SetWindowPos(
            h,
            HWND_TOPMOST,
            x,
            y + slide_offset(p),
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE,
        );
        if p >= 1.0 {
            KillTimer(h, TIMER_ANIM);
        }
        InvalidateRect(h, std::ptr::null(), 0);
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::safety::guard("control center", None, || match msg {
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
            if wparam == 0x1B {
                hide();
            }
            Some(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = point_from_lparam(lparam);
            if let Some(hit @ (Hit::Brightness | Hit::Volume)) = hit_at(x, y) {
                CC.with(|c| c.borrow_mut().drag = Some(hit));
                SetCapture(h);
                drag(hit, x);
            }
            Some(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = point_from_lparam(lparam);
            if let Some(hit) = CC.with(|c| c.borrow().drag) {
                drag(hit, x);
                return Some(0);
            }
            let hot = hit_at(x, y);
            if CC.with(|c| std::mem::replace(&mut c.borrow_mut().hover, hot)) != hot {
                InvalidateRect(h, std::ptr::null(), 0);
            }
            Some(0)
        }
        WM_LBUTTONUP => {
            if CC.with(|c| c.borrow_mut().drag.take()).is_some() {
                ReleaseCapture();
                return Some(0);
            }
            let (x, y) = point_from_lparam(lparam);
            if let Some(hit) = hit_at(x, y) {
                click(h, hit);
            }
            Some(0)
        }
        WM_TIMER if wparam == TIMER_ANIM => {
            on_timer(h);
            Some(0)
        }
        WM_APP_OPEN_MENU => {
            super::topbar::open_module(if wparam == 0 { "wifi" } else { "bluetooth" });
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
    fn replaces_existing_key_keeping_comments() {
        let text = "# top\n[appearance]\n# Mode\nmode = \"auto\"   # auto/light\nfont = \"\"\n\n[dock]\nmode = \"x\"\n";
        let out = set_toml_key(text, &["appearance"], "mode", "dark");
        assert_eq!(
            out,
            "# top\n[appearance]\n# Mode\nmode = \"dark\" # auto/light\nfont = \"\"\n\n[dock]\nmode = \"x\"\n"
        );
    }

    #[test]
    fn handles_bool_values_and_crlf() {
        let text = "[appearance]\r\n  glass_blur = false\r\n";
        let out = set_toml_key(text, &["appearance"], "glass_blur", "strong");
        assert_eq!(out, "[appearance]\r\n  glass_blur = \"strong\"\r\n");
    }

    #[test]
    fn inserts_missing_key_or_section() {
        let out = set_toml_key(
            "[appearance]\nfont = \"\"\n",
            &["appearance"],
            "mode",
            "light",
        );
        assert_eq!(out, "[appearance]\nmode = \"light\"\nfont = \"\"\n");
        let out = set_toml_key(
            "[dock]\nsize = 1\n",
            &["appearance", "theme"],
            "mode",
            "clear",
        );
        assert_eq!(out, "[dock]\nsize = 1\n\n[appearance]\nmode = \"clear\"\n");
        // Legacy [theme] section is honoured.
        let out = set_toml_key(
            "[theme]\nmode = \"dark\"\n",
            &["appearance", "theme"],
            "mode",
            "auto",
        );
        assert_eq!(out, "[theme]\nmode = \"auto\"\n");
    }

    #[test]
    fn does_not_touch_similar_keys() {
        let text = "[appearance]\nmode_extra = 1\nmode = \"auto\"\n";
        let out = set_toml_key(text, &["appearance"], "mode", "dark");
        assert!(out.contains("mode_extra = 1\nmode = \"dark\""));
        // The result still parses as a valid configuration.
        let cfg = crate::config::Config::parse(&set_toml_key(
            crate::config::DEFAULT_CONFIG,
            &["appearance", "theme"],
            "mode",
            "clear",
        ))
        .expect("valid config");
        assert_eq!(cfg.appearance.mode, "clear");
    }
}
