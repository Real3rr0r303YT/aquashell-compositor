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

//! Liquid-glass popover menus (top bar, status menus and dock menus).
//!
//! `popup` behaves like `TrackPopupMenu`: it runs a nested message loop and
//! returns the chosen id. Callers must not hold any `RefCell` borrow of
//! component state while calling it. Opening a popover while another one
//! is open closes the first one (toggle behaviour).
//!
//! Besides plain items (optionally with a glyph, a right-aligned shortcut
//! or detail text and a trailing glyph) a popover can hold section headers,
//! switches and sliders. Switches and sliders keep the popover open and are
//! reported through the `live` callback of [`popup_live`]; [`update`]
//! replaces the rows of an open popover (e.g. when a Wi-Fi scan finished).

use std::cell::{Cell, RefCell};
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    GetMessageW, GetWindowRect, KillTimer, PostMessageW, PostQuitMessage, SetForegroundWindow,
    SetTimer, SetWindowPos, ShowWindow, TranslateMessage, HWND_TOPMOST, MSG, SWP_NOACTIVATE,
    SW_SHOW, WM_ACTIVATE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NULL, WM_PAINT, WM_QUIT, WM_TIMER, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::canvas::{Align, Canvas, Rgba};
use super::glyphs::{self, Glyph};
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
        /// Right-aligned keyboard shortcut, e.g. "Ctrl+S".
        shortcut: String,
        /// Right-aligned muted text, e.g. "Known" or "Connected".
        detail: String,
        /// Icon in a round badge on the left.
        glyph: Option<Glyph>,
        /// Small icon on the right (e.g. a lock for secured networks).
        trailing: Option<Glyph>,
    },
    Separator,
    /// Small, bold section title ("Known Network").
    Header(String),
    /// A row with a switch; flipping it keeps the popover open.
    Toggle {
        id: u32,
        label: String,
        on: bool,
    },
    /// A full-width slider (0.0..=1.0); dragging keeps the popover open.
    Slider {
        id: u32,
        value: f32,
        glyph: Glyph,
    },
}

impl Entry {
    pub fn item(id: u32, label: impl Into<String>) -> Entry {
        Entry::Item {
            id,
            label: crate::i18n::tr(&label.into()),
            checked: false,
            enabled: true,
            shortcut: String::new(),
            detail: String::new(),
            glyph: None,
            trailing: None,
        }
    }

    pub fn checked(id: u32, label: impl Into<String>, checked: bool) -> Entry {
        Entry::item(id, label).with_check(checked)
    }

    pub fn enabled(id: u32, label: impl Into<String>, enabled: bool) -> Entry {
        let mut e = Entry::item(id, label);
        if let Entry::Item { enabled: en, .. } = &mut e {
            *en = enabled;
        }
        e
    }

    pub fn header(label: impl Into<String>) -> Entry {
        Entry::Header(crate::i18n::tr(&label.into()))
    }

    pub fn toggle(id: u32, label: impl Into<String>, on: bool) -> Entry {
        Entry::Toggle {
            id,
            label: crate::i18n::tr(&label.into()),
            on,
        }
    }

    pub fn slider(id: u32, value: f32, glyph: Glyph) -> Entry {
        Entry::Slider {
            id,
            value: value.clamp(0.0, 1.0),
            glyph,
        }
    }

    fn with_check(mut self, on: bool) -> Entry {
        if let Entry::Item { checked, .. } = &mut self {
            *checked = on;
        }
        self
    }

    /// Adds a right-aligned shortcut text (items only).
    pub fn shortcut(mut self, text: impl Into<String>) -> Entry {
        if let Entry::Item { shortcut, .. } = &mut self {
            *shortcut = text.into();
        }
        self
    }

    /// Adds right-aligned muted detail text (items only).
    pub fn detail(mut self, text: impl Into<String>) -> Entry {
        if let Entry::Item { detail, .. } = &mut self {
            *detail = crate::i18n::tr(&text.into());
        }
        self
    }

    /// Adds a round icon badge on the left (items only).
    pub fn glyph(mut self, g: Glyph) -> Entry {
        if let Entry::Item { glyph, .. } = &mut self {
            *glyph = Some(g);
        }
        self
    }

    /// Adds a small icon on the right (items only).
    pub fn trailing(mut self, g: Glyph) -> Entry {
        if let Entry::Item { trailing, .. } = &mut self {
            *trailing = Some(g);
        }
        self
    }
}

/// Live events from switches and sliders.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Live {
    Toggle(u32, bool),
    Slide(u32, f32),
}

#[derive(Clone, PartialEq)]
enum Kind {
    Item {
        checked: bool,
        enabled: bool,
        shortcut: String,
        detail: String,
        glyph: Option<Glyph>,
        trailing: Option<Glyph>,
    },
    Separator,
    Header,
    Toggle(bool),
    Slider(f32, Glyph),
}

#[derive(Clone)]
struct Row {
    id: u32,
    label: String,
    kind: Kind,
    top: i32,
    height: i32,
}

impl Row {
    fn selectable(&self) -> bool {
        match &self.kind {
            Kind::Item { enabled, .. } => *enabled,
            Kind::Toggle(_) => true,
            _ => false,
        }
    }
}

struct State {
    rows: Vec<Row>,
    hover: Option<usize>,
    result: Option<u32>,
    done: bool,
    opened: Instant,
    /// Slider row being dragged.
    dragging: Option<usize>,
    events: Vec<Live>,
    upwards: bool,
}

thread_local! {
    static ACTIVE: Cell<isize> = const { Cell::new(0) };
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
}

struct Metrics {
    row: i32,
    glyph_row: i32,
    sep: i32,
    header: i32,
    toggle: i32,
    slider: i32,
    pad: i32,
    font: i32,
}

fn metrics() -> Metrics {
    Metrics {
        row: dpi(26),
        glyph_row: dpi(36),
        sep: dpi(9),
        header: dpi(24),
        toggle: dpi(36),
        slider: dpi(38),
        pad: dpi(6),
        font: dpi(14),
    }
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

/// Lays out entries; returns the rows and the popover size.
fn build(entries: &[Entry]) -> (Vec<Row>, i32, i32) {
    let m = metrics();
    let font = Font::new(m.font, 400);
    let bold = Font::new(m.font, 600);
    let mut rows = Vec::new();
    let mut top = m.pad;
    let mut width = dpi(200);
    for e in entries {
        let (id, label, kind, height) = match e {
            Entry::Separator => (0, String::new(), Kind::Separator, m.sep),
            Entry::Header(label) => {
                width = width.max(Canvas::measure(label, &bold).0 + dpi(40));
                (0, label.clone(), Kind::Header, m.header)
            }
            Entry::Toggle { id, label, on } => {
                width = width.max(Canvas::measure(label, &bold).0 + dpi(90));
                (*id, label.clone(), Kind::Toggle(*on), m.toggle)
            }
            Entry::Slider { id, value, glyph } => {
                width = width.max(dpi(250));
                (*id, String::new(), Kind::Slider(*value, *glyph), m.slider)
            }
            Entry::Item {
                id,
                label,
                checked,
                enabled,
                shortcut,
                detail,
                glyph,
                trailing,
            } => {
                let right = [shortcut, detail]
                    .iter()
                    .filter(|t| !t.is_empty())
                    .map(|t| Canvas::measure(t, &font).0 + dpi(18))
                    .sum::<i32>()
                    + if trailing.is_some() { dpi(22) } else { 0 };
                let left = if glyph.is_some() { dpi(48) } else { dpi(28) };
                width = width.max(left + Canvas::measure(label, &font).0 + right + dpi(28));
                (
                    *id,
                    label.clone(),
                    Kind::Item {
                        checked: *checked,
                        enabled: *enabled,
                        shortcut: shortcut.clone(),
                        detail: detail.clone(),
                        glyph: *glyph,
                        trailing: *trailing,
                    },
                    if glyph.is_some() { m.glyph_row } else { m.row },
                )
            }
        };
        rows.push(Row {
            id,
            label,
            kind,
            top,
            height,
        });
        top += height;
    }
    (rows, width.min(dpi(420)), top + m.pad)
}

/// Shows a popover at screen position `(x, y)` and returns the chosen id.
/// With `upwards` it opens above the point (used by the dock).
pub fn popup(entries: &[Entry], x: i32, y: i32, upwards: bool) -> Option<u32> {
    popup_live(entries, x, y, upwards, &mut |_| {})
}

fn place(x: i32, y: i32, width: i32, height: i32, upwards: bool) -> (i32, i32) {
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
    (x, y)
}

/// Like [`popup`], but switches and sliders report through `live` while
/// the popover stays open. `live` runs on the UI thread with no popover
/// state borrowed, so it may call [`update`].
pub fn popup_live(
    entries: &[Entry],
    x: i32,
    y: i32,
    upwards: bool,
    live: &mut dyn FnMut(Live),
) -> Option<u32> {
    if is_open() {
        close();
        return None;
    }
    if !REGISTERED.with(|r| r.replace(true)) {
        super::register_class(CLASS, Some(wndproc));
    }
    let (rows, width, height) = build(entries);
    // With `upwards`, `y` is the bottom edge; remember the anchor for updates.
    let (x, y) = place(x, y, width, height, upwards);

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
    super::apply_backdrop(h);
    glass::set_shape(h, 0, 0, width, height, corner());
    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            rows,
            hover: None,
            result: None,
            done: false,
            opened: Instant::now(),
            dragging: None,
            events: Vec::new(),
            upwards,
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
        let events = STATE.with(|s| {
            s.borrow_mut()
                .as_mut()
                .map(|st| std::mem::take(&mut st.events))
                .unwrap_or_default()
        });
        for e in events {
            live(e);
        }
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
        ReleaseCapture();
        DestroyWindow(h);
        if !previous.is_null() && previous != h {
            SetForegroundWindow(previous);
        }
    }
    result
}

fn corner() -> i32 {
    (super::theme().radius as i32).min(dpi(14)).max(dpi(10))
}

/// Replaces the rows of the open popover (keeps its anchor). No-op if no
/// popover is open or nothing changed. A slider being dragged keeps its
/// local value.
pub fn update(entries: &[Entry]) {
    let h = ACTIVE.with(|a| a.get()) as HWND;
    if h.is_null() {
        return;
    }
    let (mut rows, width, height) = build(entries);
    let upwards = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let st = s.as_mut()?;
        if let Some(d) = st.dragging {
            if let (Some(old), Some(new)) = (st.rows.get(d), rows.get_mut(d)) {
                if let (Kind::Slider(v, _), Kind::Slider(nv, _)) = (&old.kind, &mut new.kind) {
                    *nv = *v;
                }
            }
        }
        let same = st.rows.len() == rows.len()
            && st
                .rows
                .iter()
                .zip(&rows)
                .all(|(a, b)| a.id == b.id && a.label == b.label && a.kind == b.kind);
        if same {
            return None;
        }
        if st.hover.is_some_and(|i| i >= rows.len()) {
            st.hover = None;
        }
        st.rows = rows;
        Some(st.upwards)
    });
    let Some(upwards) = upwards else { return };
    let mut rc = windows_sys::Win32::Foundation::RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetWindowRect(h, &mut rc) };
    let anchor_y = if upwards { rc.bottom } else { rc.top };
    let (x, y) = place(rc.left, anchor_y, width, height, upwards);
    unsafe {
        SetWindowPos(h, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE);
        InvalidateRect(h, std::ptr::null(), 0);
    }
    glass::set_shape(h, 0, 0, width, height, corner());
}

fn finish(result: Option<u32>) {
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.result = result;
            st.done = true;
        }
    });
}

/// Geometry of a slider track inside a row: `(x, y, w, h)`.
fn slider_track(row: &Row, width: i32) -> (f32, f32, f32, f32) {
    let pad = metrics().pad + dpi(8);
    let th = dpi(22) as f32;
    (
        pad as f32,
        row.top as f32 + (row.height as f32 - th) / 2.0,
        (width - 2 * pad) as f32,
        th,
    )
}

/// Draws a macOS-style switch with its right edge at `right`.
pub fn draw_switch(c: &mut Canvas, right: f32, cy: f32, on: bool) {
    let theme = super::theme();
    let (w, h) = (dpi(34) as f32, dpi(20) as f32);
    let x = right - w;
    let y = cy - h / 2.0;
    let track = if on {
        theme.accent
    } else if theme.dark {
        Rgba::WHITE.alpha(0.22)
    } else {
        Rgba::BLACK.alpha(0.14)
    };
    c.fill_rrect(x, y, w, h, h / 2.0, track);
    let r = h / 2.0 - 2.0;
    let kx = if on { x + w - h / 2.0 } else { x + h / 2.0 };
    c.shadow_rrect(
        kx - r,
        cy - r + 1.0,
        2.0 * r,
        2.0 * r,
        r,
        2.0,
        Rgba::BLACK.alpha(0.25),
    );
    c.fill_circle(kx, cy, r, Rgba::WHITE);
}

/// Draws a macOS-style thick slider with a glyph at its left end.
pub fn draw_slider(c: &mut Canvas, x: f32, y: f32, w: f32, h: f32, value: f32, glyph: Glyph) {
    let theme = super::theme();
    let value = value.clamp(0.0, 1.0);
    let track = if theme.dark {
        Rgba::WHITE.alpha(0.16)
    } else {
        Rgba::BLACK.alpha(0.10)
    };
    let fill = if theme.dark {
        Rgba::WHITE.alpha(0.92)
    } else {
        Rgba::WHITE
    };
    c.fill_rrect(x, y, w, h, h / 2.0, track);
    let fw = (h + (w - h) * value).max(h);
    c.fill_rrect(x, y, fw, h, h / 2.0, fill);
    c.stroke_rrect(x, y, w, h, h / 2.0, 1.0, theme.separator, theme.separator);
    let kx = x + fw - h / 2.0;
    c.shadow_rrect(
        kx - h / 2.0,
        y + 1.0,
        h,
        h,
        h / 2.0,
        3.0,
        Rgba::BLACK.alpha(0.22),
    );
    c.fill_circle(kx, y + h / 2.0, h / 2.0, Rgba::WHITE);
    glyphs::draw(
        c,
        glyph,
        x + h * 0.62,
        y + h / 2.0,
        h * 0.62,
        Rgba::rgb(110, 110, 118),
    );
}

fn paint(h: HWND) {
    let theme = super::theme();
    let m = metrics();
    let font = Font::new(m.font, 400);
    let bold = Font::new(m.font, 600);
    let small_bold = Font::new(dpi(12), 600);
    let cfg = crate::config::current();
    super::paint_with(h, |c| {
        let st = STATE.with(|s| {
            s.borrow()
                .as_ref()
                .map(|st| (st.opened.elapsed().as_secs_f32(), st.hover, st.rows.clone()))
        });
        let Some((age, hover, rows)) = st else { return };
        let dur = (cfg.animations.overlay_ms as f32 / 1000.0).max(0.001);
        if cfg.animations.enabled {
            c.opacity = super::ease(age / dur).clamp(0.0, 1.0);
        }
        let (w, hgt) = (c.w as f32, c.h as f32);
        let r = corner() as f32;
        c.glass_panel(0.0, 0.0, w, hgt, r, &theme.panel);
        let pad = m.pad;
        for (i, row) in rows.iter().enumerate() {
            let (top, height) = (row.top, row.height);
            let cy = top as f32 + height as f32 / 2.0;
            match &row.kind {
                Kind::Separator => {
                    c.fill_rrect(
                        pad as f32 + 8.0,
                        cy,
                        w - 2.0 * pad as f32 - 16.0,
                        1.0,
                        0.0,
                        theme.separator,
                    );
                }
                Kind::Header => {
                    c.text(
                        &row.label,
                        pad + dpi(10),
                        top,
                        c.w - 2 * pad - dpi(20),
                        height,
                        &small_bold,
                        theme.text_muted,
                        Align::Left,
                    );
                }
                Kind::Toggle(on) => {
                    c.text(
                        &row.label,
                        pad + dpi(10),
                        top,
                        c.w - 2 * pad - dpi(70),
                        height,
                        &bold,
                        theme.text,
                        Align::Left,
                    );
                    draw_switch(c, (c.w - pad - dpi(10)) as f32, cy, *on);
                }
                Kind::Slider(value, glyph) => {
                    let (x, y, tw, th) = slider_track(row, c.w);
                    draw_slider(c, x, y, tw, th, *value, *glyph);
                }
                Kind::Item {
                    checked,
                    enabled,
                    shortcut,
                    detail,
                    glyph,
                    trailing,
                } => {
                    let selected = hover == Some(i) && *enabled;
                    if selected {
                        c.fill_rrect(
                            pad as f32,
                            top as f32,
                            w - 2.0 * pad as f32,
                            height as f32,
                            dpi(7) as f32,
                            if glyph.is_some() {
                                theme.hover
                            } else {
                                theme.accent
                            },
                        );
                    }
                    let on_accent = selected && glyph.is_none();
                    let color = if !enabled {
                        theme.text_muted.fade(0.6)
                    } else if on_accent {
                        theme.on_accent
                    } else {
                        theme.text
                    };
                    let muted = if on_accent {
                        theme.on_accent.fade(0.8)
                    } else {
                        theme.text_muted
                    };
                    let mut lx = pad + dpi(28);
                    if let Some(g) = glyph {
                        let br = dpi(13) as f32;
                        let bx = (pad + dpi(8)) as f32 + br;
                        let (bg, fg) = if *checked {
                            (theme.accent, Rgba::WHITE)
                        } else if theme.dark {
                            (Rgba::WHITE.alpha(0.16), theme.text)
                        } else {
                            (Rgba::BLACK.alpha(0.08), theme.text)
                        };
                        c.fill_circle(bx, cy, br, bg);
                        glyphs::draw(c, *g, bx, cy, br * 1.15, fg);
                        lx = pad + dpi(8) + (2.0 * br) as i32 + dpi(10);
                    } else if *checked {
                        c.text(
                            "\u{2713}",
                            pad + dpi(8),
                            top,
                            dpi(18),
                            height,
                            &font,
                            color,
                            Align::Left,
                        );
                    }
                    let mut right = c.w - pad - dpi(10);
                    if let Some(g) = trailing {
                        let s = dpi(13) as f32;
                        glyphs::draw(c, *g, right as f32 - s / 2.0, cy, s, muted);
                        right -= dpi(22);
                    }
                    for t in [shortcut, detail] {
                        if t.is_empty() {
                            continue;
                        }
                        let tw = Canvas::measure(t, &font).0;
                        c.text(t, right - tw, top, tw, height, &font, muted, Align::Right);
                        right -= tw + dpi(12);
                    }
                    c.text(
                        &row.label,
                        lx,
                        top,
                        (right - lx).max(0),
                        height,
                        &font,
                        color,
                        Align::Left,
                    );
                }
            }
        }
    });
}

fn row_at(y: i32) -> Option<usize> {
    STATE.with(|s| {
        s.borrow().as_ref().and_then(|st| {
            st.rows
                .iter()
                .position(|r| y >= r.top && y < r.top + r.height)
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
                if st.rows[i as usize].selectable() {
                    st.hover = Some(i as usize);
                    return;
                }
            }
        }
    });
}

/// Moves the dragged slider to client x `x` and queues the new value.
fn drag_to(h: HWND, x: i32) {
    let width = {
        let mut rc = windows_sys::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        unsafe { GetWindowRect(h, &mut rc) };
        rc.right - rc.left
    };
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            let Some(i) = st.dragging else { return };
            let Some(row) = st.rows.get_mut(i) else {
                return;
            };
            let (tx, _, tw, th) = slider_track(row, width);
            let v = ((x as f32 - tx - th / 2.0) / (tw - th).max(1.0)).clamp(0.0, 1.0);
            let id = row.id;
            if let Kind::Slider(value, _) = &mut row.kind {
                if (*value - v).abs() > f32::EPSILON {
                    *value = v;
                    st.events
                        .retain(|e| !matches!(e, Live::Slide(eid, _) if *eid == id));
                    st.events.push(Live::Slide(id, v));
                }
            }
        }
    });
    unsafe { InvalidateRect(h, std::ptr::null(), 0) };
}

/// Activates row `i` (click or Enter).
fn activate(i: usize) {
    enum Act {
        Pick(u32),
        Flip,
        Nothing,
    }
    let act = STATE.with(|s| {
        s.borrow()
            .as_ref()
            .map_or(Act::Nothing, |st| match st.rows.get(i) {
                Some(r) => match r.kind {
                    Kind::Item { enabled: true, .. } => Act::Pick(r.id),
                    Kind::Toggle(_) => Act::Flip,
                    _ => Act::Nothing,
                },
                None => Act::Nothing,
            })
    });
    match act {
        Act::Pick(id) => finish(Some(id)),
        Act::Flip => STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                if let Some(row) = st.rows.get_mut(i) {
                    if let Kind::Toggle(on) = &mut row.kind {
                        *on = !*on;
                        st.events.push(Live::Toggle(row.id, *on));
                    }
                }
            }
        }),
        Act::Nothing => {}
    }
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
        WM_LBUTTONDOWN => {
            let (x, y) = point_from_lparam(lparam);
            if let Some(i) = row_at(y) {
                let slider = STATE.with(|s| {
                    s.borrow()
                        .as_ref()
                        .and_then(|st| st.rows.get(i))
                        .is_some_and(|r| matches!(r.kind, Kind::Slider(..)))
                });
                if slider {
                    STATE.with(|s| {
                        if let Some(st) = s.borrow_mut().as_mut() {
                            st.dragging = Some(i);
                        }
                    });
                    SetCapture(h);
                    drag_to(h, x);
                }
            }
            Some(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = point_from_lparam(lparam);
            let dragging =
                STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.dragging.is_some()));
            if dragging {
                drag_to(h, x);
                return Some(0);
            }
            let row = row_at(y).filter(|&i| {
                STATE.with(|s| {
                    s.borrow()
                        .as_ref()
                        .and_then(|st| st.rows.get(i))
                        .is_some_and(Row::selectable)
                })
            });
            let changed = STATE.with(|s| {
                s.borrow_mut()
                    .as_mut()
                    .is_some_and(|st| std::mem::replace(&mut st.hover, row) != row)
            });
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut tme);
            if changed {
                InvalidateRect(h, std::ptr::null(), 0);
            }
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
            let was_dragging = STATE.with(|s| {
                s.borrow_mut()
                    .as_mut()
                    .and_then(|st| st.dragging.take())
                    .is_some()
            });
            if was_dragging {
                ReleaseCapture();
                return Some(0);
            }
            let (_, y) = point_from_lparam(lparam);
            if let Some(i) = row_at(y) {
                activate(i);
            }
            InvalidateRect(h, std::ptr::null(), 0);
            Some(0)
        }
        WM_KEYDOWN => {
            match wparam {
                0x1B => finish(None),
                0x26 => move_hover(-1),
                0x28 => move_hover(1),
                0x0D | 0x20 => {
                    if let Some(i) = STATE.with(|s| s.borrow().as_ref().and_then(|st| st.hover)) {
                        activate(i);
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
