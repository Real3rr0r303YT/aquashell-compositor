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

//! The Applications Finder: a Launchpad-style grid of every installed app
//! (classic programs and Store apps) on a large liquid-glass panel, with a
//! search field and full keyboard navigation. It is also what the Windows
//! key opens when `intercept_start_menu` is enabled.

use std::cell::RefCell;
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, IsWindowVisible, KillTimer, SetForegroundWindow, SetTimer,
    SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_SHOWWINDOW, SW_HIDE, WM_ACTIVATE, WM_CHAR,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_TIMER,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::canvas::{Align, Canvas, Rgba};
use super::input::{Event, TextInput};
use super::{dpi, glass, point_from_lparam, Font, HwndSlot};
use crate::apps::{self, App};
use crate::config;
use crate::os;

const CLASS: &str = "AquaShell.Finder";
const TIMER_ANIM: usize = 1;
const TIMER_CARET: usize = 2;
const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Clone)]
enum Tile {
    App(App),
    /// Opens the real Windows Start menu (shown while it is replaced).
    WindowsStart,
}

impl Tile {
    fn name(&self) -> &str {
        match self {
            Tile::App(a) => &a.name,
            Tile::WindowsStart => "Windows Start",
        }
    }
}

#[derive(Default)]
struct State {
    input: TextInput,
    tiles: Vec<Tile>,
    selected: usize,
    hover: Option<usize>,
    scroll: f32,
    opened: Option<Instant>,
    caret_on: bool,
    tracking: bool,
}

thread_local! {
    static HWND_: HwndSlot = const { HwndSlot::new() };
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn hwnd() -> HWND {
    HWND_.with(|h| h.get())
}

fn invalidate() {
    let h = hwnd();
    if !h.is_null() {
        unsafe { InvalidateRect(h, std::ptr::null(), 0) };
    }
}

pub fn create() {
    let class = super::register_class(CLASS, Some(wndproc));
    let h = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.as_ptr(),
            os::wide("AquaShell Applications").as_ptr(),
            WS_POPUP,
            0,
            0,
            100,
            100,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            super::hinstance(),
            std::ptr::null(),
        )
    };
    if h.is_null() {
        log::error!("could not create the Applications Finder window");
        return;
    }
    HWND_.with(|s| s.set(h));
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

struct Grid {
    pad: i32,
    header: i32,
    icon: i32,
    tile_w: i32,
    tile_h: i32,
    cols: i32,
    left: i32,
}

fn grid(w: i32) -> Grid {
    let cfg = config::current();
    let pad = dpi(28);
    let icon = dpi(cfg.finder.icon_size);
    let spacing = dpi(cfg.finder.spacing);
    let label = if cfg.finder.show_labels {
        dpi(34)
    } else {
        dpi(8)
    };
    let tile_w = icon + spacing + dpi(24);
    let tile_h = icon + label + spacing / 2 + dpi(12);
    let avail = w - 2 * pad;
    let fit = (avail / tile_w).max(1);
    let cols = if cfg.finder.columns > 0 {
        cfg.finder.columns.min(fit)
    } else {
        fit
    };
    let left = (w - cols * tile_w) / 2;
    Grid {
        pad,
        header: dpi(92),
        icon,
        tile_w,
        tile_h,
        cols,
        left,
    }
}

fn tile_at(st: &State, g: &Grid, x: i32, y: i32, h: i32) -> Option<usize> {
    if y < g.header || y > h - g.pad / 2 || x < g.left {
        return None;
    }
    let col = (x - g.left) / g.tile_w;
    if col >= g.cols {
        return None;
    }
    let row = ((y - g.header) as f32 + st.scroll) as i32 / g.tile_h;
    let idx = (row * g.cols + col) as usize;
    (idx < st.tiles.len()).then_some(idx)
}

fn max_scroll(st: &State, g: &Grid, h: i32) -> f32 {
    let rows = (st.tiles.len() as i32 + g.cols - 1) / g.cols;
    ((rows * g.tile_h) - (h - g.header - g.pad / 2)).max(0) as f32
}

fn client_size() -> (i32, i32) {
    let cfg = config::current();
    let work = os::work_area();
    (
        (os::rect_w(&work) as f32 * cfg.finder.width) as i32,
        (os::rect_h(&work) as f32 * cfg.finder.height) as i32,
    )
}

fn ensure_visible(st: &mut State) {
    let (w, h) = client_size();
    let g = grid(w);
    let row = st.selected as i32 / g.cols;
    let top = (row * g.tile_h) as f32;
    let bottom = top + g.tile_h as f32;
    let view = (h - g.header - g.pad / 2) as f32;
    if top < st.scroll {
        st.scroll = top;
    } else if bottom > st.scroll + view {
        st.scroll = bottom - view;
    }
    st.scroll = st.scroll.clamp(0.0, max_scroll(st, &g, h));
}

fn rebuild(st: &mut State) {
    let catalog = apps::snapshot();
    let mut tiles: Vec<Tile> = apps::search(&catalog, st.input.text())
        .into_iter()
        .map(Tile::App)
        .collect();
    // While the Start menu is replaced, keep a way to reach the real one.
    if crate::startmenu::is_active() && apps::score("Windows Start", st.input.text()).is_some() {
        tiles.push(Tile::WindowsStart);
    }
    st.tiles = tiles;
    st.selected = 0;
    st.scroll = 0.0;
    st.hover = None;
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

pub fn is_visible() -> bool {
    let h = hwnd();
    !h.is_null() && unsafe { IsWindowVisible(h) } != 0
}

pub fn show() {
    let h = hwnd();
    if h.is_null() {
        return;
    }
    super::launcher::hide();
    apps::refresh_if_stale();
    let cfg = config::current();
    let (w, hgt) = client_size();
    let work = os::work_area();
    let x = work.left + (os::rect_w(&work) - w) / 2;
    let y = work.top + (os::rect_h(&work) - hgt) / 2;
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.input.clear();
        rebuild(&mut st);
        st.opened = Some(Instant::now());
        st.caret_on = true;
    });
    let r = dpi(cfg.radius(cfg.finder.radius) + 8);
    unsafe { SetWindowPos(h, HWND_TOPMOST, x, y, w, hgt, SWP_SHOWWINDOW) };
    super::apply_backdrop(h);
    glass::set_shape(h, 0, 0, w, hgt, r);
    unsafe {
        SetForegroundWindow(h);
        SetFocus(h);
        SetTimer(h, TIMER_ANIM, 15, None);
        SetTimer(h, TIMER_CARET, 530, None);
    }
    invalidate();
}

pub fn hide() {
    if is_visible() {
        unsafe {
            KillTimer(hwnd(), TIMER_CARET);
            ShowWindow(hwnd(), SW_HIDE);
        }
    }
}

pub fn toggle() {
    if is_visible() {
        hide()
    } else {
        show()
    }
}

pub fn on_catalog_changed() {
    if is_visible() {
        STATE.with(|s| {
            let mut st = s.borrow_mut();
            let sel = st.selected;
            rebuild(&mut st);
            st.selected = sel.min(st.tiles.len().saturating_sub(1));
        });
        invalidate();
    }
}

pub fn on_icons_ready() {
    if is_visible() {
        invalidate();
    }
}

pub fn refresh_theme() {
    if is_visible() {
        super::apply_backdrop(hwnd());
        invalidate();
    }
}

fn launch(tile: Tile) {
    hide();
    match tile {
        Tile::App(app) => {
            if !app.open() {
                super::topbar::show_status(format!("Could not open {}", app.name));
            }
        }
        Tile::WindowsStart => crate::startmenu::open_native(),
    }
}

fn launch_selected() {
    let tile = STATE.with(|s| {
        let st = s.borrow();
        st.tiles.get(st.selected).cloned()
    });
    if let Some(t) = tile {
        launch(t);
    }
}

fn on_input(ev: Event) {
    let (w, _) = client_size();
    let cols = grid(w).cols as usize;
    match ev {
        Event::Changed => STATE.with(|s| rebuild(&mut s.borrow_mut())),
        Event::Submit => {
            launch_selected();
            return;
        }
        Event::Cancel => {
            hide();
            return;
        }
        Event::None => return,
        nav => STATE.with(|s| {
            let mut st = s.borrow_mut();
            let n = st.tiles.len();
            if n == 0 {
                return;
            }
            let cur = st.selected;
            st.selected = match nav {
                Event::Left => cur.saturating_sub(1),
                Event::Right => (cur + 1).min(n - 1),
                Event::Up => cur.saturating_sub(cols),
                Event::Down => (cur + cols).min(n - 1),
                Event::PageUp => cur.saturating_sub(cols * 3),
                Event::PageDown => (cur + cols * 3).min(n - 1),
                Event::Home => 0,
                Event::End => n - 1,
                _ => cur,
            };
            ensure_visible(&mut st);
        }),
    }
    invalidate();
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

fn paint(h: HWND) {
    let theme = super::theme();
    let cfg = config::current();
    let search_font = Font::new(dpi(18), 400);
    let label_font = Font::new(dpi(13), 500);
    let title_font = Font::new(dpi(15), 400);
    let radius = dpi(cfg.radius(cfg.finder.radius) + 8) as f32;
    super::paint_with(h, |c| {
        let g = grid(c.w);
        STATE.with(|s| {
            let st = s.borrow();
            let t = if cfg.animations.enabled {
                let dur = (cfg.animations.overlay_ms as f32 * 1.4 / 1000.0).max(0.001);
                super::ease(st.opened.map_or(1.0, |o| o.elapsed().as_secs_f32() / dur))
            } else {
                1.0
            };
            c.opacity = t.clamp(0.0, 1.0);
            let (w, hh) = (c.w as f32, c.h as f32);
            c.glass_panel(0.0, 0.0, w, hh, radius, &theme.panel);

            // Search field.
            let sw = dpi(440).min(c.w - 2 * g.pad);
            let sx = (c.w - sw) / 2;
            let sy = dpi(26);
            let sh = dpi(40);
            c.glass_panel(
                sx as f32,
                sy as f32,
                sw as f32,
                sh as f32,
                sh as f32 / 2.0,
                &theme.glass,
            );
            st.input.draw(
                c,
                sx,
                sy,
                sw,
                sh,
                &search_font,
                &theme,
                "Search",
                st.caret_on,
            );

            if st.tiles.is_empty() {
                let msg = if apps::snapshot().is_empty() {
                    "Loading applications\u{2026}"
                } else {
                    "No results"
                };
                c.text(
                    msg,
                    0,
                    g.header,
                    c.w,
                    dpi(60),
                    &title_font,
                    theme.text_muted,
                    Align::Center,
                );
                return;
            }

            // Slide-in offset for the grid while opening.
            let slide = (1.0 - t) * dpi(24) as f32;
            let view_top = g.header;
            let view_bottom = c.h - g.pad / 2;
            for (i, tile) in st.tiles.iter().enumerate() {
                let row = i as i32 / g.cols;
                let col = i as i32 % g.cols;
                let ty = (view_top as f32 + (row * g.tile_h) as f32 - st.scroll + slide) as i32;
                if ty + g.tile_h < view_top || ty > view_bottom {
                    continue;
                }
                let tx = g.left + col * g.tile_w;
                let ix = tx + (g.tile_w - g.icon) / 2;
                let iy = ty + dpi(8);
                let selected = i == st.selected;
                let hovered = st.hover == Some(i);
                if selected || hovered {
                    let color = if selected {
                        theme.accent.fade(0.28)
                    } else {
                        theme.hover
                    };
                    c.fill_rrect(
                        tx as f32 + 4.0,
                        ty as f32,
                        g.tile_w as f32 - 8.0,
                        g.tile_h as f32 - 6.0,
                        dpi(18) as f32,
                        color,
                    );
                    if selected {
                        c.stroke_rrect(
                            tx as f32 + 4.0,
                            ty as f32,
                            g.tile_w as f32 - 8.0,
                            g.tile_h as f32 - 6.0,
                            dpi(18) as f32,
                            1.5,
                            theme.accent,
                            theme.accent.fade(0.6),
                        );
                    }
                }
                // Soft shadow under the icon.
                let (fx, fy, fs) = (ix as f32, iy as f32, g.icon as f32);
                c.shadow_rrect(
                    fx + fs * 0.1,
                    fy + fs * 0.16,
                    fs * 0.8,
                    fs * 0.84,
                    fs * 0.22,
                    fs * 0.14,
                    theme.shadow.fade(0.55),
                );
                match tile {
                    Tile::App(app) => match super::icons::get(&app.icon_source(), g.icon) {
                        Some(bmp) => c.blit(&bmp, ix, iy, 1.0),
                        None => c.fill_rrect(
                            fx + fs * 0.06,
                            fy + fs * 0.06,
                            fs * 0.88,
                            fs * 0.88,
                            fs * 0.22,
                            theme.hover,
                        ),
                    },
                    Tile::WindowsStart => draw_windows_glyph(c, fx, fy, fs, &theme),
                }
                if cfg.finder.show_labels {
                    let color = if selected {
                        theme.text
                    } else {
                        theme.text.fade(0.92)
                    };
                    c.text(
                        tile.name(),
                        tx + dpi(4),
                        iy + g.icon + dpi(6),
                        g.tile_w - dpi(8),
                        dpi(22),
                        &label_font,
                        color,
                        Align::Center,
                    );
                }
            }
            // Scroll indicator.
            let max = max_scroll(&st, &g, c.h);
            if max > 0.0 {
                let view = (view_bottom - view_top) as f32;
                let track = view - dpi(16) as f32;
                let thumb = (track * view / (view + max)).max(dpi(30) as f32);
                let pos = (track - thumb) * (st.scroll / max);
                c.fill_rrect(
                    w - dpi(10) as f32,
                    view_top as f32 + dpi(8) as f32 + pos,
                    dpi(4) as f32,
                    thumb,
                    dpi(2) as f32,
                    theme.text_muted.fade(0.5),
                );
            }
        });
    });
}

/// A neutral four-pane glyph for the "Windows Start" tile.
fn draw_windows_glyph(c: &mut Canvas, x: f32, y: f32, s: f32, theme: &super::Theme) {
    c.fill_rrect_vgrad(
        x + s * 0.04,
        y + s * 0.04,
        s * 0.92,
        s * 0.92,
        s * 0.22,
        theme.accent.mix(Rgba::WHITE, 0.3),
        theme.accent,
    );
    let pane = s * 0.2;
    let gap = s * 0.04;
    let ox = x + s / 2.0 - pane - gap / 2.0;
    let oy = y + s / 2.0 - pane - gap / 2.0;
    for (dx, dy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        c.fill_rrect(
            ox + dx * (pane + gap),
            oy + dy * (pane + gap),
            pane,
            pane,
            s * 0.03,
            Rgba::WHITE.alpha(0.95),
        );
    }
}

fn ctrl_down() -> bool {
    unsafe { GetKeyState(0x11) < 0 }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::safety::guard("finder", None, || match msg {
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
            let ev = STATE.with(|s| s.borrow_mut().input.on_key(wparam, ctrl_down()));
            on_input(ev);
            Some(0)
        }
        WM_CHAR => {
            let ev = STATE.with(|s| s.borrow_mut().input.on_char(wparam as u32));
            on_input(ev);
            Some(0)
        }
        WM_MOUSEWHEEL => {
            let delta = (super::hiword(wparam) as u16 as i16) as f32 / 120.0;
            let (w, hh) = client_size();
            let g = grid(w);
            STATE.with(|s| {
                let mut st = s.borrow_mut();
                let max = max_scroll(&st, &g, hh);
                st.scroll = (st.scroll - delta * g.tile_h as f32).clamp(0.0, max);
            });
            invalidate();
            Some(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = point_from_lparam(lparam);
            let (w, hh) = client_size();
            let g = grid(w);
            let changed = STATE.with(|s| {
                let mut st = s.borrow_mut();
                let hit = tile_at(&st, &g, x, y, hh);
                let changed = st.hover != hit;
                st.hover = hit;
                if !st.tracking {
                    st.tracking = true;
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: h,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&mut tme);
                }
                changed
            });
            if changed {
                invalidate();
            }
            Some(0)
        }
        WM_MOUSELEAVE => {
            STATE.with(|s| {
                let mut st = s.borrow_mut();
                st.hover = None;
                st.tracking = false;
            });
            invalidate();
            Some(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = point_from_lparam(lparam);
            let (w, hh) = client_size();
            let g = grid(w);
            let tile = STATE.with(|s| {
                let st = s.borrow();
                tile_at(&st, &g, x, y, hh).and_then(|i| st.tiles.get(i).cloned())
            });
            match tile {
                Some(t) => launch(t),
                // Clicking empty glass outside the search field closes the Finder.
                None if y > dpi(80) => hide(),
                None => {}
            }
            Some(0)
        }
        WM_TIMER => {
            match wparam {
                TIMER_ANIM => {
                    let dur = config::current().animations.overlay_ms as f32 * 1.4 / 1000.0;
                    if STATE.with(|s| {
                        s.borrow()
                            .opened
                            .map_or(true, |t| t.elapsed().as_secs_f32() > dur)
                    }) {
                        KillTimer(h, TIMER_ANIM);
                    }
                }
                TIMER_CARET => STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    st.caret_on = !st.caret_on;
                }),
                _ => {}
            }
            invalidate();
            Some(0)
        }
        _ => None,
    })
    .unwrap_or_else(|| DefWindowProcW(h, msg, wparam, lparam))
}
