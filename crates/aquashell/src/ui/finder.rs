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
//!
//! With `finder.paging` the grid is split into pages (page dots, PageUp /
//! PageDown, mouse wheel, horizontal wheel or a drag to flip, with a slide
//! animation); otherwise it scrolls smoothly. The Finder opens on the
//! monitor under the mouse cursor and is laid out for that monitor's DPI.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CreateWindowExW, DefWindowProcW, GetForegroundWindow,
    GetWindowThreadProcessId, IsWindowVisible, KillTimer, SetForegroundWindow, SetTimer,
    SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_SHOWWINDOW, SW_HIDE, WM_ACTIVATE,
    WM_CAPTURECHANGED, WM_CHAR, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_TIMER, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

use super::canvas::{Align, Canvas, Rgba};
use super::input::{Event, TextInput};
use super::{glass, point_from_lparam, Font, HwndSlot};
use crate::apps::{self, App};
use crate::config;
use crate::os;

const CLASS: &str = "AquaShell.Finder";
const TIMER_ANIM: usize = 1;
const TIMER_CARET: usize = 2;
const TIMER_SHIMMER: usize = 3;
/// Re-checks activation shortly after a deactivation (see WM_ACTIVATE).
const TIMER_DEACTIVATE: usize = 4;
/// How long a deactivation may last before the Finder closes.
const DEACTIVATE_GRACE_MS: u32 = 150;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_DPICHANGED: u32 = 0x02E0;
const WHEEL_DELTA: i32 = 120;
const PAGE_MS: f32 = 320.0;
const CLOSE_MS: f32 = 150.0;
/// Placeholders shimmer this long at most; afterwards they stay still.
const SHIMMER_SECS: f32 = 6.0;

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

/// Where the Finder is shown (physical pixels) and at which DPI.
#[derive(Clone, Copy, Default)]
struct Geo {
    w: i32,
    h: i32,
}

#[derive(Clone, Copy)]
struct Drag {
    x0: i32,
    dx: i32,
    moved: bool,
}

#[derive(Default)]
struct State {
    input: TextInput,
    tiles: Vec<Tile>,
    selected: usize,
    hover: Option<usize>,
    /// Smooth-scroll offset (paging off).
    scroll: f32,
    /// Target page (paging on) and the slide animation towards it.
    page: usize,
    page_from: f32,
    page_anim: Option<Instant>,
    wheel_acc: i32,
    wheel_last: Option<Instant>,
    last_flip: Option<Instant>,
    drag: Option<Drag>,
    opened: Option<Instant>,
    closing: Option<Instant>,
    caret_on: bool,
    tracking: bool,
    geo: Geo,
}

thread_local! {
    static HWND_: HwndSlot = const { HwndSlot::new() };
    static STATE: RefCell<State> = RefCell::new(State::default());
    /// DPI of the monitor the Finder is on.
    static DPI: Cell<u32> = const { Cell::new(96) };
    static PLACEHOLDERS: Cell<bool> = const { Cell::new(false) };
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

/// Scales a logical value by the Finder monitor's DPI.
fn px(v: i32) -> i32 {
    (v as i64 * DPI.with(|d| d.get()) as i64 / 96) as i32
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
// Pure layout and navigation math
// ---------------------------------------------------------------------------

mod layout {
    /// Keyboard navigation commands.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Nav {
        Left,
        Right,
        Up,
        Down,
        PageUp,
        PageDown,
        Home,
        End,
    }

    pub fn per_page(cols: usize, rows: usize) -> usize {
        (cols.max(1) * rows.max(1)).max(1)
    }

    pub fn page_count(n: usize, per_page: usize) -> usize {
        n.div_ceil(per_page.max(1)).max(1)
    }

    /// `(page, row, column)` of tile `i`.
    pub fn slot(i: usize, cols: usize, per_page: usize) -> (usize, usize, usize) {
        let cols = cols.max(1);
        let within = i % per_page;
        (i / per_page, within / cols, within % cols)
    }

    /// Selection movement on a paged grid (Launchpad behavior): Left/Right
    /// at the page edge continue on the neighbor page in the same row.
    pub fn paged(sel: usize, n: usize, cols: usize, rows: usize, nav: Nav) -> usize {
        if n == 0 {
            return 0;
        }
        let (cols, rows) = (cols.max(1), rows.max(1));
        let per = per_page(cols, rows);
        let pages = page_count(n, per);
        let sel = sel.min(n - 1);
        let (page, r, c) = slot(sel, cols, per);
        let within = sel % per;
        match nav {
            Nav::Left if c > 0 => sel - 1,
            Nav::Left if page > 0 => (page - 1) * per + r * cols + cols - 1,
            Nav::Right if c + 1 < cols && sel + 1 < n => sel + 1,
            Nav::Right if c + 1 >= cols && page + 1 < pages => {
                ((page + 1) * per + r * cols).min(n - 1)
            }
            Nav::Up if r > 0 => sel - cols,
            Nav::Down if r + 1 < rows && sel + cols < n => sel + cols,
            Nav::Down if r + 1 < rows => {
                // Partial last row below us: jump to the last tile.
                let last = n - 1;
                let (lp, lr, _) = slot(last, cols, per);
                if lp == page && lr > r {
                    last
                } else {
                    sel
                }
            }
            Nav::PageUp if page > 0 => (page - 1) * per + within,
            Nav::PageDown if page + 1 < pages => ((page + 1) * per + within).min(n - 1),
            Nav::Home => 0,
            Nav::End => n - 1,
            _ => sel,
        }
    }

    /// Selection movement on a scrolling grid.
    pub fn scrolled(sel: usize, n: usize, cols: usize, visible_rows: usize, nav: Nav) -> usize {
        if n == 0 {
            return 0;
        }
        let cols = cols.max(1);
        let sel = sel.min(n - 1);
        let page = cols * visible_rows.max(1);
        match nav {
            Nav::Left => sel.saturating_sub(1),
            Nav::Right => (sel + 1).min(n - 1),
            Nav::Up if sel >= cols => sel - cols,
            Nav::Down if sel + cols < n => sel + cols,
            Nav::Down if (n - 1) / cols > sel / cols => n - 1,
            Nav::PageUp => sel.saturating_sub(page),
            Nav::PageDown => (sel + page).min(n - 1),
            Nav::Home => 0,
            Nav::End => n - 1,
            _ => sel,
        }
    }

    /// Center x of page dot `i` of `count`, centered on `cx`.
    pub fn dot_x(i: usize, count: usize, cx: i32, step: i32) -> i32 {
        cx - (count as i32 - 1) * step / 2 + i as i32 * step
    }

    /// The page dot under `x` (within half a step), if any.
    pub fn dot_at(x: i32, count: usize, cx: i32, step: i32) -> Option<usize> {
        if count < 2 || step <= 0 {
            return None;
        }
        (0..count).find(|&i| (x - dot_x(i, count, cx, step)).abs() <= step / 2)
    }

    /// Accumulates wheel deltas: returns the new accumulator and the page
    /// step (-1, 0, +1) once a full notch was reached.
    pub fn wheel_step(acc: i32, delta: i32, notch: i32) -> (i32, i32) {
        let acc = acc + delta;
        if acc >= notch {
            (0, 1)
        } else if acc <= -notch {
            (0, -1)
        } else {
            (acc, 0)
        }
    }

    /// First letter or digit of a name, upper-cased (placeholder tiles).
    pub fn initial(name: &str) -> String {
        name.chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_uppercase().collect())
            .unwrap_or_else(|| "?".into())
    }

    /// Stable palette index for a name (FNV-1a).
    pub fn palette_index(name: &str, len: usize) -> usize {
        let mut h: u32 = 0x811C_9DC5;
        for b in name.to_lowercase().bytes() {
            h ^= b as u32;
            h = h.wrapping_mul(0x0100_0193);
        }
        h as usize % len.max(1)
    }
}

use layout::Nav;

/// Placeholder colors (system-like hues).
const PALETTE: [(u8, u8, u8); 8] = [
    (10, 132, 255),
    (94, 92, 230),
    (191, 90, 242),
    (255, 55, 95),
    (255, 159, 10),
    (48, 209, 88),
    (64, 200, 224),
    (142, 142, 147),
];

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
    /// Rows per page (paging) or fully visible rows (scrolling).
    rows: i32,
    left: i32,
    /// Top of the first row (paging: vertically centered on the page).
    top: i32,
    area_top: i32,
    area_bottom: i32,
    /// Vertical center of the page dots.
    dots_y: i32,
    dot_step: i32,
    paging: bool,
}

impl Grid {
    fn per_page(&self) -> usize {
        layout::per_page(self.cols as usize, self.rows as usize)
    }
}

fn grid(geo: Geo) -> Grid {
    let cfg = config::current();
    let paging = cfg.finder.paging;
    let pad = px(28);
    let header = px(92);
    let icon = px(cfg.finder.icon_size);
    let spacing = px(cfg.finder.spacing);
    let label = if cfg.finder.show_labels {
        px(34)
    } else {
        px(8)
    };
    let tile_w = (icon + spacing + px(24)).max(1);
    let tile_h = (icon + label + spacing / 2 + px(12)).max(1);
    let avail = geo.w - 2 * pad;
    let fit = (avail / tile_w).max(1);
    let cols = if cfg.finder.columns > 0 {
        cfg.finder.columns.min(fit)
    } else {
        fit
    };
    let dots_h = if paging { px(40) } else { 0 };
    let area_top = header;
    let area_bottom = (geo.h - pad / 2 - dots_h).max(area_top + 1);
    let rows = ((area_bottom - area_top) / tile_h).max(1);
    let top = if paging {
        area_top + ((area_bottom - area_top) - rows * tile_h).max(0) / 2
    } else {
        area_top
    };
    Grid {
        pad,
        header,
        icon,
        tile_w,
        tile_h,
        cols,
        rows,
        left: (geo.w - cols * tile_w) / 2,
        top,
        area_top,
        area_bottom,
        dots_y: geo.h - pad / 2 - dots_h / 2,
        dot_step: px(18),
        paging,
    }
}

/// Current (possibly animating) page position.
fn page_pos(st: &State) -> f32 {
    match st.page_anim {
        Some(t0) => {
            let t = t0.elapsed().as_secs_f32() * 1000.0 / PAGE_MS;
            if t >= 1.0 {
                st.page as f32
            } else {
                let e = super::ease(t);
                st.page_from + (st.page as f32 - st.page_from) * e
            }
        }
        None => st.page as f32,
    }
}

fn page_count(st: &State, g: &Grid) -> usize {
    layout::page_count(st.tiles.len(), g.per_page())
}

/// Top-left corner of tile `i` in client coordinates.
fn tile_origin(st: &State, g: &Grid, i: usize, pos: f32) -> (f32, f32) {
    if g.paging {
        let (p, r, c) = layout::slot(i, g.cols as usize, g.per_page());
        let drag = st.drag.map_or(0, |d| d.dx) as f32;
        let x = g.left as f32
            + (c as i32 * g.tile_w) as f32
            + (p as f32 - pos) * st.geo.w as f32
            + drag;
        (x, (g.top + r as i32 * g.tile_h) as f32)
    } else {
        let row = i as i32 / g.cols;
        let col = i as i32 % g.cols;
        (
            (g.left + col * g.tile_w) as f32,
            (g.top + row * g.tile_h) as f32 - st.scroll,
        )
    }
}

fn tile_at(st: &State, g: &Grid, x: i32, y: i32) -> Option<usize> {
    if x < g.left || x >= g.left + g.cols * g.tile_w {
        return None;
    }
    let col = (x - g.left) / g.tile_w;
    let idx = if g.paging {
        if y < g.top || y >= g.top + g.rows * g.tile_h || st.page_anim.is_some() {
            return None;
        }
        let row = (y - g.top) / g.tile_h;
        st.page * g.per_page() + (row * g.cols + col) as usize
    } else {
        if y < g.area_top || y > g.area_bottom {
            return None;
        }
        let row = ((y - g.top) as f32 + st.scroll) as i32 / g.tile_h;
        (row * g.cols + col) as usize
    };
    (idx < st.tiles.len()).then_some(idx)
}

fn max_scroll(st: &State, g: &Grid) -> f32 {
    let rows = (st.tiles.len() as i32 + g.cols - 1) / g.cols;
    ((rows * g.tile_h) - (g.area_bottom - g.area_top)).max(0) as f32
}

fn ensure_visible(st: &mut State, g: &Grid) {
    let row = st.selected as i32 / g.cols;
    let top = (row * g.tile_h) as f32;
    let bottom = top + g.tile_h as f32;
    let view = (g.area_bottom - g.area_top) as f32;
    if top < st.scroll {
        st.scroll = top;
    } else if bottom > st.scroll + view {
        st.scroll = bottom - view;
    }
    st.scroll = st.scroll.clamp(0.0, max_scroll(st, g));
}

/// Starts sliding to page `p` (clamped). Keeps the selection's slot.
fn go_to_page(st: &mut State, g: &Grid, p: usize) {
    let pages = page_count(st, g);
    let p = p.min(pages - 1);
    let per = g.per_page();
    if !st.tiles.is_empty() && st.selected / per != p {
        st.selected = (p * per + st.selected % per).min(st.tiles.len() - 1);
    }
    if p == st.page && st.drag.is_none() {
        return;
    }
    st.page_from = page_pos(st)
        - st.drag
            .map_or(0.0, |d| d.dx as f32 / st.geo.w.max(1) as f32);
    st.page = p;
    st.page_anim = Some(Instant::now());
    st.last_flip = Some(Instant::now());
    start_anim();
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
    st.page = 0;
    st.page_anim = None;
    st.hover = None;
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

pub fn is_visible() -> bool {
    let h = hwnd();
    !h.is_null() && unsafe { IsWindowVisible(h) } != 0
}

fn is_closing() -> bool {
    STATE.with(|s| s.try_borrow().is_ok_and(|s| s.closing.is_some()))
}

fn start_anim() {
    let h = hwnd();
    if !h.is_null() {
        unsafe { SetTimer(h, TIMER_ANIM, 15, None) };
    }
}

/// Brings our window to the front even if another process owns the
/// foreground (the Finder is often opened from a hook or a hotkey).
fn force_foreground(h: HWND) {
    unsafe {
        if SetForegroundWindow(h) != 0 {
            return;
        }
        let fg = GetForegroundWindow();
        let fg_tid = GetWindowThreadProcessId(fg, std::ptr::null_mut());
        let me = GetCurrentThreadId();
        if fg_tid != 0 && fg_tid != me {
            AttachThreadInput(me, fg_tid, 1);
            BringWindowToTop(h);
            SetForegroundWindow(h);
            AttachThreadInput(me, fg_tid, 0);
        }
    }
}

pub fn show() {
    let h = hwnd();
    if h.is_null() {
        return;
    }
    super::launcher::hide();
    apps::refresh_if_stale();
    let cfg = config::current();
    // Open on the monitor under the cursor, scaled for its DPI.
    let (work, dpi) = match crate::monitors::at_cursor() {
        Some(m) => (m.work.to_win(), crate::monitors::dpi(&m)),
        None => (os::work_area(), unsafe {
            windows_sys::Win32::UI::HiDpi::GetDpiForSystem()
        }),
    };
    DPI.with(|d| d.set(dpi.max(48)));
    let w = (os::rect_w(&work) as f32 * cfg.finder.width.clamp(0.2, 1.0)) as i32;
    let hgt = (os::rect_h(&work) as f32 * cfg.finder.height.clamp(0.2, 1.0)) as i32;
    let x = work.left + (os::rect_w(&work) - w) / 2;
    let y = work.top + (os::rect_h(&work) - hgt) / 2;
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.input.clear();
        st.geo = Geo { w, h: hgt };
        rebuild(&mut st);
        st.opened = Some(Instant::now());
        st.closing = None;
        st.drag = None;
        st.wheel_acc = 0;
        st.caret_on = true;
    });
    let r = px(cfg.radius(cfg.finder.radius) + 8);
    unsafe { SetWindowPos(h, HWND_TOPMOST, x, y, w, hgt, SWP_SHOWWINDOW) };
    super::apply_backdrop(h);
    glass::set_shape(h, 0, 0, w, hgt, r);
    force_foreground(h);
    unsafe {
        SetFocus(h);
        SetTimer(h, TIMER_CARET, 530, None);
    }
    start_anim();
    invalidate();
}

/// Hides immediately (shutdown, launcher, end of the close animation).
pub fn hide() {
    let h = hwnd();
    if h.is_null() {
        return;
    }
    let _ = STATE.with(|s| {
        s.try_borrow_mut().map(|mut st| {
            st.closing = None;
            st.drag = None;
        })
    });
    if is_visible() {
        unsafe {
            KillTimer(h, TIMER_CARET);
            KillTimer(h, TIMER_ANIM);
            KillTimer(h, TIMER_SHIMMER);
            KillTimer(h, TIMER_DEACTIVATE);
            ShowWindow(h, SW_HIDE);
        }
    }
}

/// Fades out, then hides.
fn close() {
    if !is_visible() || is_closing() {
        return;
    }
    if !config::current().animations.enabled {
        hide();
        return;
    }
    STATE.with(|s| s.borrow_mut().closing = Some(Instant::now()));
    unsafe { ReleaseCapture() };
    start_anim();
    invalidate();
}

pub fn toggle() {
    if is_visible() && !is_closing() {
        close()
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
            let g = grid(st.geo);
            if g.paging {
                st.page = st.selected / g.per_page();
            } else {
                ensure_visible(&mut st, &g);
            }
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
    close();
    match tile {
        Tile::App(app) => {
            if !app.open() {
                super::topbar::show_status(format!("Could not open {}", app.name));
            }
        }
        Tile::WindowsStart => {
            hide();
            crate::startmenu::open_native();
        }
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

fn nav_of(ev: Event) -> Option<Nav> {
    Some(match ev {
        Event::Left => Nav::Left,
        Event::Right => Nav::Right,
        Event::Up => Nav::Up,
        Event::Down => Nav::Down,
        Event::PageUp => Nav::PageUp,
        Event::PageDown => Nav::PageDown,
        Event::Home => Nav::Home,
        Event::End => Nav::End,
        _ => return None,
    })
}

fn on_input(ev: Event) {
    if is_closing() {
        return;
    }
    match ev {
        Event::Changed => STATE.with(|s| rebuild(&mut s.borrow_mut())),
        Event::Submit => {
            launch_selected();
            return;
        }
        Event::Cancel => {
            // Esc clears the search first, then closes.
            let cleared = STATE.with(|s| {
                let mut st = s.borrow_mut();
                if st.input.text().is_empty() {
                    false
                } else {
                    st.input.clear();
                    rebuild(&mut st);
                    true
                }
            });
            if !cleared {
                close();
                return;
            }
        }
        Event::None => return,
        other => {
            let Some(nav) = nav_of(other) else {
                return;
            };
            STATE.with(|s| {
                let mut st = s.borrow_mut();
                let n = st.tiles.len();
                if n == 0 {
                    return;
                }
                let g = grid(st.geo);
                let (cols, rows) = (g.cols as usize, g.rows as usize);
                if g.paging {
                    st.selected = layout::paged(st.selected, n, cols, rows, nav);
                    let p = st.selected / g.per_page();
                    go_to_page(&mut st, &g, p);
                } else {
                    st.selected = layout::scrolled(st.selected, n, cols, rows, nav);
                    ensure_visible(&mut st, &g);
                }
            });
        }
    }
    invalidate();
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

/// Progress of the open / close animation as an opacity (1 = fully shown).
fn presence(st: &State) -> f32 {
    let cfg = config::current();
    if !cfg.animations.enabled {
        return 1.0;
    }
    if let Some(c) = st.closing {
        let t = c.elapsed().as_secs_f32() * 1000.0 / CLOSE_MS;
        return 1.0 - super::ease(t).clamp(0.0, 1.0);
    }
    let dur = (cfg.animations.overlay_ms as f32 * 1.4 / 1000.0).max(0.001);
    super::ease(st.opened.map_or(1.0, |o| o.elapsed().as_secs_f32() / dur)).clamp(0.0, 1.0)
}

#[allow(clippy::too_many_arguments)]
fn draw_placeholder(
    c: &mut Canvas,
    name: &str,
    index: usize,
    x: f32,
    y: f32,
    s: f32,
    font: &Font,
    shimmer: Option<f32>,
) {
    let (r, g, b) = PALETTE[layout::palette_index(name, PALETTE.len())];
    let base = Rgba::rgb(r, g, b);
    let (ix, iy, is) = (x + s * 0.06, y + s * 0.06, s * 0.88);
    let radius = is * 0.25;
    // Tinted glass squircle.
    c.fill_rrect_vgrad(
        ix,
        iy,
        is,
        is,
        radius,
        base.mix(Rgba::WHITE, 0.25).alpha(0.78),
        base.alpha(0.62),
    );
    // A soft highlight that breathes while the icon loads.
    let a = match shimmer {
        Some(t) => {
            let phase = t * std::f32::consts::TAU * 0.7 - index as f32 * 0.45;
            0.10 + 0.14 * (0.5 + 0.5 * phase.sin())
        }
        None => 0.16,
    };
    c.fill_rrect_vgrad(
        ix,
        iy,
        is,
        is * 0.62,
        radius,
        Rgba::WHITE.alpha(a + 0.1),
        Rgba::TRANSPARENT,
    );
    c.stroke_rrect(
        ix,
        iy,
        is,
        is,
        radius,
        1.0,
        Rgba::WHITE.alpha(0.5),
        Rgba::WHITE.alpha(0.12),
    );
    c.text(
        &layout::initial(name),
        ix as i32,
        iy as i32,
        is as i32,
        is as i32,
        font,
        Rgba::WHITE.alpha(0.96),
        Align::Center,
    );
}

fn paint(h: HWND) {
    let theme = super::theme();
    let cfg = config::current();
    let search_font = Font::new(px(18), 400);
    let label_font = Font::new(px(13), 500);
    let title_font = Font::new(px(15), 400);
    let radius = px(cfg.radius(cfg.finder.radius) + 8) as f32;
    PLACEHOLDERS.with(|p| p.set(false));
    super::paint_with(h, |c| {
        STATE.with(|s| {
            let st = s.borrow();
            let g = grid(Geo { w: c.w, h: c.h });
            let letter_font = Font::new((g.icon as f32 * 0.44) as i32, 600);
            let t = presence(&st);
            c.opacity = t;
            let (w, hh) = (c.w as f32, c.h as f32);
            c.glass_panel(0.0, 0.0, w, hh, radius, &theme.panel);

            // Search field.
            let sw = px(440).min(c.w - 2 * g.pad);
            let sx = (c.w - sw) / 2;
            let sy = px(26);
            let sh = px(40);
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
                &crate::i18n::tr("Search"),
                st.caret_on,
            );

            if st.tiles.is_empty() {
                let msg = if apps::snapshot().is_empty() {
                    "Loading applications\u{2026}"
                } else {
                    "No results"
                };
                c.text(
                    &crate::i18n::tr(msg),
                    0,
                    g.header,
                    c.w,
                    px(60),
                    &title_font,
                    theme.text_muted,
                    Align::Center,
                );
                return;
            }

            // Grid drifts in while opening and down a little while closing.
            let drift = if st.closing.is_some() {
                (1.0 - t) * px(12) as f32
            } else {
                (1.0 - t) * px(24) as f32
            };
            let pos = page_pos(&st);
            let shimmer = st
                .opened
                .map(|o| o.elapsed().as_secs_f32())
                .filter(|s| *s < SHIMMER_SECS);
            for (i, tile) in st.tiles.iter().enumerate() {
                let (fx0, fy0) = tile_origin(&st, &g, i, pos);
                let tx = fx0 as i32;
                let ty = (fy0 + drift) as i32;
                if tx + g.tile_w < 0 || tx > c.w {
                    continue;
                }
                if !g.paging && (ty + g.tile_h < g.area_top || ty > g.area_bottom) {
                    continue;
                }
                let ix = tx + (g.tile_w - g.icon) / 2;
                let iy = ty + px(8);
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
                        px(18) as f32,
                        color,
                    );
                    if selected {
                        c.stroke_rrect(
                            tx as f32 + 4.0,
                            ty as f32,
                            g.tile_w as f32 - 8.0,
                            g.tile_h as f32 - 6.0,
                            px(18) as f32,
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
                        None => {
                            PLACEHOLDERS.with(|p| p.set(true));
                            draw_placeholder(c, &app.name, i, fx, fy, fs, &letter_font, shimmer);
                        }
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
                        tx + px(4),
                        iy + g.icon + px(6),
                        g.tile_w - px(8),
                        px(22),
                        &label_font,
                        color,
                        Align::Center,
                    );
                }
            }

            if g.paging {
                // Page dots.
                let pages = page_count(&st, &g);
                if pages > 1 {
                    let active = pos.round().clamp(0.0, (pages - 1) as f32) as usize;
                    let r = px(4) as f32;
                    for p in 0..pages {
                        let x = layout::dot_x(p, pages, c.w / 2, g.dot_step) as f32;
                        let color = if p == active {
                            theme.text.fade(0.9)
                        } else {
                            theme.text.fade(0.32)
                        };
                        c.fill_circle(x, g.dots_y as f32, r, color);
                    }
                }
            } else {
                // Scroll indicator.
                let max = max_scroll(&st, &g);
                if max > 0.0 {
                    let view = (g.area_bottom - g.area_top) as f32;
                    let track = view - px(16) as f32;
                    let thumb = (track * view / (view + max)).max(px(30) as f32);
                    let pos = (track - thumb) * (st.scroll / max);
                    c.fill_rrect(
                        w - px(10) as f32,
                        g.area_top as f32 + px(8) as f32 + pos,
                        px(4) as f32,
                        thumb,
                        px(2) as f32,
                        theme.text_muted.fade(0.5),
                    );
                }
            }
        });
    });
    // Keep placeholders shimmering while icons load (for a few seconds).
    let still_loading = PLACEHOLDERS.with(|p| p.get())
        && STATE.with(|s| {
            s.borrow()
                .opened
                .is_some_and(|o| o.elapsed().as_secs_f32() < SHIMMER_SECS)
        });
    unsafe {
        if still_loading {
            SetTimer(h, TIMER_SHIMMER, 90, None);
        } else {
            KillTimer(h, TIMER_SHIMMER);
        }
    }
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

// ---------------------------------------------------------------------------
// Input handlers
// ---------------------------------------------------------------------------

/// Wheel input. `horizontal`: tilt wheel / two-finger horizontal swipe.
fn on_wheel(delta: i32, horizontal: bool) {
    if is_closing() {
        return;
    }
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        let g = grid(st.geo);
        if !g.paging {
            if !horizontal {
                let max = max_scroll(&st, &g);
                let step = delta as f32 / WHEEL_DELTA as f32 * g.tile_h as f32;
                st.scroll = (st.scroll - step).clamp(0.0, max);
            }
            return;
        }
        // One page per notch; a cooldown keeps touchpad momentum from
        // racing through every page.
        if st.wheel_last.is_some_and(|t| t.elapsed().as_millis() > 350) {
            st.wheel_acc = 0;
        }
        st.wheel_last = Some(Instant::now());
        if st.last_flip.is_some_and(|t| t.elapsed().as_millis() < 300) {
            st.wheel_acc = 0;
            return;
        }
        // Wheel down / swipe right = next page.
        let signed = if horizontal { delta } else { -delta };
        let (acc, step) = layout::wheel_step(st.wheel_acc, signed, WHEEL_DELTA);
        st.wheel_acc = acc;
        if step != 0 {
            let target = st.page as i64 + step as i64;
            if target >= 0 {
                go_to_page(&mut st, &g, target as usize);
            }
        }
    });
    invalidate();
}

fn on_mouse_move(h: HWND, x: i32, y: i32) {
    let changed = STATE.with(|s| {
        let mut st = s.borrow_mut();
        let g = grid(st.geo);
        let mut changed = false;
        if let Some(d) = st.drag.as_mut() {
            d.dx = x - d.x0;
            if d.dx.abs() > px(8) {
                d.moved = true;
            }
            changed = g.paging && d.moved;
        }
        let hit = if st.drag.is_some_and(|d| d.moved) {
            None
        } else {
            tile_at(&st, &g, x, y)
        };
        changed |= st.hover != hit;
        st.hover = hit;
        if !st.tracking {
            st.tracking = true;
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            unsafe { TrackMouseEvent(&mut tme) };
        }
        changed
    });
    if changed {
        invalidate();
    }
}

enum Click {
    Tile(Tile),
    Page,
    Close,
    Nothing,
}

fn on_button_up(x: i32, y: i32) {
    let drag = STATE.with(|s| s.borrow_mut().drag);
    let click = STATE.with(|s| {
        let mut st = s.borrow_mut();
        let g = grid(st.geo);
        if let Some(d) = drag {
            if g.paging && d.moved {
                // Swipe: flip if dragged far enough, otherwise snap back.
                let threshold = st.geo.w / 8;
                let target = if d.dx < -threshold {
                    st.page + 1
                } else if d.dx > threshold {
                    st.page.saturating_sub(1)
                } else {
                    st.page
                };
                go_to_page(&mut st, &g, target);
                st.drag = None;
                return Click::Page;
            }
        }
        st.drag = None;
        if d_moved(drag) {
            return Click::Nothing;
        }
        if g.paging && (y - g.dots_y).abs() <= px(12) {
            let pages = page_count(&st, &g);
            if let Some(p) = layout::dot_at(x, pages, st.geo.w / 2, g.dot_step) {
                go_to_page(&mut st, &g, p);
                return Click::Page;
            }
        }
        match tile_at(&st, &g, x, y).and_then(|i| st.tiles.get(i).cloned()) {
            Some(t) => Click::Tile(t),
            // Clicking empty glass outside the search field closes the Finder.
            None if y > px(80) => Click::Close,
            None => Click::Nothing,
        }
    });
    match click {
        Click::Tile(t) => launch(t),
        Click::Close => close(),
        Click::Page => invalidate(),
        Click::Nothing => {}
    }
}

fn d_moved(d: Option<Drag>) -> bool {
    d.is_some_and(|d| d.moved)
}

fn on_timer(h: HWND, id: usize) {
    match id {
        TIMER_DEACTIVATE => {
            unsafe { KillTimer(h, TIMER_DEACTIVATE) };
            if unsafe { GetForegroundWindow() } != h {
                close();
            }
        }
        TIMER_ANIM => {
            let (done_closing, busy) = STATE.with(|s| {
                let mut st = s.borrow_mut();
                if let Some(t0) = st.page_anim {
                    if t0.elapsed().as_secs_f32() * 1000.0 >= PAGE_MS {
                        st.page_anim = None;
                    }
                }
                let cfg = config::current();
                let open_dur = cfg.animations.overlay_ms as f32 * 1.4 / 1000.0;
                let opening = st
                    .opened
                    .is_some_and(|t| t.elapsed().as_secs_f32() <= open_dur);
                let closing = st.closing;
                let done = closing.is_some_and(|t| t.elapsed().as_secs_f32() * 1000.0 >= CLOSE_MS);
                (done, opening || st.page_anim.is_some() || closing.is_some())
            });
            if done_closing {
                hide();
                return;
            }
            if !busy {
                unsafe { KillTimer(h, TIMER_ANIM) };
            }
        }
        TIMER_CARET => STATE.with(|s| {
            let mut st = s.borrow_mut();
            st.caret_on = !st.caret_on;
        }),
        _ => {}
    }
    invalidate();
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::safety::guard("finder", None, || match msg {
        WM_PAINT => {
            paint(h);
            Some(0)
        }
        WM_ERASEBKGND => Some(1),
        WM_DPICHANGED => Some(0),
        WM_ACTIVATE => {
            // Taking the foreground from another process can bounce the
            // activation (inactive, then active again) right after show().
            // Only close once the Finder is still inactive a moment later.
            if super::loword(wparam) == 0 {
                SetTimer(h, TIMER_DEACTIVATE, DEACTIVATE_GRACE_MS, None);
            } else {
                KillTimer(h, TIMER_DEACTIVATE);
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
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let delta = super::hiword(wparam) as u16 as i16 as i32;
            on_wheel(delta, msg == WM_MOUSEHWHEEL);
            Some(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = point_from_lparam(lparam);
            on_mouse_move(h, x, y);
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
        WM_LBUTTONDOWN => {
            if !is_closing() {
                let (x, _) = point_from_lparam(lparam);
                STATE.with(|s| {
                    s.borrow_mut().drag = Some(Drag {
                        x0: x,
                        dx: 0,
                        moved: false,
                    })
                });
                SetCapture(h);
            }
            Some(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = point_from_lparam(lparam);
            let had_drag = STATE.with(|s| s.borrow().drag.is_some());
            if had_drag && !is_closing() {
                on_button_up(x, y);
            }
            ReleaseCapture();
            Some(0)
        }
        WM_CAPTURECHANGED => {
            // Capture lost mid-drag: snap back to the current page.
            let _ = STATE.with(|s| {
                s.try_borrow_mut().map(|mut st| {
                    if st.drag.take().is_some_and(|d| d.moved) {
                        let g = grid(st.geo);
                        let p = st.page;
                        st.page_from = p as f32;
                        go_to_page(&mut st, &g, p);
                    }
                })
            });
            invalidate();
            Some(0)
        }
        WM_TIMER => {
            on_timer(h, wparam);
            Some(0)
        }
        _ => None,
    })
    .unwrap_or_else(|| DefWindowProcW(h, msg, wparam, lparam))
}

#[cfg(test)]
mod tests {
    use super::layout::*;

    #[test]
    fn paging_math() {
        assert_eq!(per_page(7, 5), 35);
        assert_eq!(page_count(0, 35), 1);
        assert_eq!(page_count(35, 35), 1);
        assert_eq!(page_count(36, 35), 2);
        assert_eq!(slot(0, 7, 35), (0, 0, 0));
        assert_eq!(slot(36, 7, 35), (1, 0, 1));
        assert_eq!(slot(34, 7, 35), (0, 4, 6));
    }

    #[test]
    fn paged_navigation() {
        // 3 columns x 2 rows = 6 per page, 14 tiles -> pages of 6, 6, 2.
        let (cols, rows, n) = (3, 2, 14);
        let nav = |s, k| paged(s, n, cols, rows, k);
        assert_eq!(nav(0, Nav::Right), 1);
        // Right edge continues on the next page, same row.
        assert_eq!(nav(2, Nav::Right), 6);
        assert_eq!(nav(5, Nav::Right), 9);
        // Left edge goes back to the previous page's last column.
        assert_eq!(nav(9, Nav::Left), 5);
        assert_eq!(nav(0, Nav::Left), 0);
        assert_eq!(nav(4, Nav::Up), 1);
        assert_eq!(nav(1, Nav::Up), 1);
        assert_eq!(nav(1, Nav::Down), 4);
        assert_eq!(nav(4, Nav::Down), 4);
        // Last page: 12, 13 on row 0; second row empty.
        assert_eq!(nav(12, Nav::Down), 12);
        assert_eq!(nav(13, Nav::Right), 13);
        // Right edge of the second page's bottom row: next page has no row 1.
        assert_eq!(nav(11, Nav::Right), 13);
        assert_eq!(nav(1, Nav::PageDown), 7);
        assert_eq!(nav(7, Nav::PageDown), 13);
        assert_eq!(nav(13, Nav::PageDown), 13);
        assert_eq!(nav(13, Nav::PageUp), 7);
        assert_eq!(nav(3, Nav::PageUp), 3);
        assert_eq!(nav(8, Nav::Home), 0);
        assert_eq!(nav(0, Nav::End), 13);
        assert_eq!(paged(5, 0, cols, rows, Nav::Right), 0);
        // Out-of-range selection is clamped first.
        assert_eq!(nav(99, Nav::Left), 12);
    }

    #[test]
    fn partial_row_down_jumps_to_last() {
        // 4 columns x 3 rows, 6 tiles: row 1 has two tiles.
        assert_eq!(paged(3, 6, 4, 3, Nav::Down), 5);
        assert_eq!(scrolled(3, 6, 4, 3, Nav::Down), 5);
    }

    #[test]
    fn scrolled_navigation() {
        let nav = |s, k| scrolled(s, 20, 4, 2, k);
        assert_eq!(nav(0, Nav::Left), 0);
        assert_eq!(nav(3, Nav::Right), 4);
        assert_eq!(nav(19, Nav::Right), 19);
        assert_eq!(nav(5, Nav::Up), 1);
        assert_eq!(nav(1, Nav::Up), 1);
        assert_eq!(nav(17, Nav::Down), 17);
        assert_eq!(nav(0, Nav::PageDown), 8);
        assert_eq!(nav(18, Nav::PageDown), 19);
        assert_eq!(nav(9, Nav::PageUp), 1);
        assert_eq!(nav(9, Nav::Home), 0);
        assert_eq!(nav(9, Nav::End), 19);
    }

    #[test]
    fn page_dots() {
        // Three dots, 20 px apart, centered at 100: 80, 100, 120.
        assert_eq!(dot_x(0, 3, 100, 20), 80);
        assert_eq!(dot_x(2, 3, 100, 20), 120);
        assert_eq!(dot_at(81, 3, 100, 20), Some(0));
        assert_eq!(dot_at(109, 3, 100, 20), Some(1));
        assert_eq!(dot_at(200, 3, 100, 20), None);
        assert_eq!(dot_at(100, 1, 100, 20), None);
    }

    #[test]
    fn wheel_accumulates() {
        assert_eq!(wheel_step(0, 60, 120), (60, 0));
        assert_eq!(wheel_step(60, 60, 120), (0, 1));
        assert_eq!(wheel_step(0, -120, 120), (0, -1));
        assert_eq!(wheel_step(-30, 20, 120), (-10, 0));
    }

    #[test]
    fn placeholder_helpers() {
        assert_eq!(initial("visual studio"), "V");
        assert_eq!(initial("7-Zip"), "7");
        assert_eq!(initial("  (beta) app"), "B");
        assert_eq!(initial("---"), "?");
        let a = palette_index("Firefox", 8);
        assert_eq!(a, palette_index("firefox", 8));
        assert!(a < 8);
    }
}
