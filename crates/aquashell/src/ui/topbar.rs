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

//! The macOS-style menu bar, drawn as a liquid-glass strip or floating
//! pill. Its content is laid out from `topbar.modules_left` and
//! `topbar.modules_right`: AquaShell menu, focused application, classic
//! application menus, window title, Wi-Fi, Bluetooth, volume, battery,
//! Spotlight, Control Center and clock.
//!
//! The bar never takes focus (`WS_EX_NOACTIVATE`). System status comes
//! from the cached `sys` snapshot; the workers post `WM_APP_SYS` here.

mod appmenu;
mod status;

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, InvalidateRect};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowRect, IsWindowVisible,
    KillTimer, SetTimer, SetWindowPos, ShowWindow, HWND_TOPMOST, MA_NOACTIVATE, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SW_HIDE, WM_DPICHANGED, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_TIMER, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

use super::appbar::{self, Edge, WM_APPBAR};
use super::canvas::{Align, Canvas, Rgba};
use super::glyphs;
use super::popover::{self, Entry};
use super::{dpi, glass, point_from_lparam, Font, HwndSlot};
use crate::config;
use crate::sys::{self, WM_APP_SYS};

const CLASS: &str = "AquaShell.TopBar";
const TIMER_CLOCK: usize = 1;
const STATUS_DURATION: Duration = Duration::from_secs(6);
const WM_MOUSELEAVE: u32 = 0x02A3;

// AquaShell menu command ids.
const CMD_ABOUT: u32 = 1;
const CMD_SUPPORT: u32 = 2;
const CMD_OPEN_CONFIG: u32 = 3;
const CMD_RELOAD: u32 = 4;
const CMD_OPEN_LOG: u32 = 5;
const CMD_TOGGLE_DOCK: u32 = 6;
const CMD_FINDER: u32 = 8;
const CMD_QUIT: u32 = 9;
const CMD_START_MENU: u32 = 10;
const CMD_SLEEP: u32 = 11;
const CMD_LOCK: u32 = 12;
const CMD_RESTART: u32 = 13;
const CMD_WALL_IMAGE: u32 = 14;
const CMD_WALL_ENGINE: u32 = 15;
const CMD_SETUP: u32 = 16;
const CMD_RESTORE_EXPLORER: u32 = 17;
const CMD_SETTINGS: u32 = 18;
const CMD_SYS_RESTART: u32 = 19;
const CMD_SHUT_DOWN: u32 = 20;
const CMD_LOG_OUT: u32 = 21;
const CMD_UNINSTALL: u32 = 22;

const EMPTY: RECT = RECT {
    left: 0,
    top: 0,
    right: 0,
    bottom: 0,
};

/// One clickable / drawable item of the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    Menu,
    App,
    /// Index into `appmenu::TITLES`.
    AppMenu(u8),
    Title,
    Wifi,
    Bluetooth,
    Volume,
    Battery,
    Spotlight,
    ControlCenter,
    Clock,
    Status,
}

impl Slot {
    /// Slots that open a popover (and take part in menu scrubbing).
    fn has_menu(self) -> bool {
        !matches!(
            self,
            Slot::Title | Slot::Status | Slot::Spotlight | Slot::ControlCenter
        )
    }
}

/// Expands configured module names into slots (`appmenu` becomes one slot
/// per menu title; unknown names are skipped).
pub(crate) fn slots(names: &[String], show_app_menus: bool) -> Vec<Slot> {
    let mut out = Vec::new();
    for name in names {
        match name.as_str() {
            "menu" => out.push(Slot::Menu),
            "app" => out.push(Slot::App),
            "appmenu" if show_app_menus => {
                out.extend((0..appmenu::TITLES.len() as u8).map(Slot::AppMenu))
            }
            "title" => out.push(Slot::Title),
            "wifi" => out.push(Slot::Wifi),
            "bluetooth" => out.push(Slot::Bluetooth),
            "volume" => out.push(Slot::Volume),
            "battery" => out.push(Slot::Battery),
            "spotlight" => out.push(Slot::Spotlight),
            "controlcenter" => out.push(Slot::ControlCenter),
            "clock" => out.push(Slot::Clock),
            "status" => out.push(Slot::Status),
            _ => {}
        }
    }
    out
}

/// Width meaning "take the remaining space" (window title).
pub(crate) const FLEX: i32 = -1;

/// Places slots on a bar of `width` pixels. `left` grows from the left
/// edge, `right` is anchored to the right edge (listed left to right).
/// Zero-width slots are hidden; left slots that would overlap the right
/// group are dropped; a [`FLEX`] slot takes what remains (at most one).
/// Returns `(slot, x, width)`.
pub(crate) fn layout(
    left: &[(Slot, i32)],
    right: &[(Slot, i32)],
    width: i32,
    pad: i32,
    gap: i32,
) -> Vec<(Slot, i32, i32)> {
    let mut out = Vec::new();
    let mut rx = width - pad;
    let mut right_placed = Vec::new();
    for &(slot, w) in right.iter().rev() {
        if w <= 0 {
            continue;
        }
        if rx - w < pad {
            break;
        }
        rx -= w;
        right_placed.push((slot, rx, w));
        rx -= gap;
    }
    let limit = rx;
    let mut x = pad;
    let mut flex: Option<usize> = None;
    for &(slot, w) in left {
        if w == FLEX {
            if flex.is_none() {
                flex = Some(out.len());
                out.push((slot, x, 0));
                x += gap;
            }
            continue;
        }
        if w <= 0 {
            continue;
        }
        if x + w > limit {
            continue;
        }
        out.push((slot, x, w));
        x += w + gap;
    }
    if let Some(i) = flex {
        // The flexible slot takes the space between its neighbours.
        let start = out[i].1;
        let next = out.get(i + 1).map_or(limit, |n| n.1 - gap);
        out[i].2 = (next - start).max(0);
    }
    right_placed.reverse();
    out.extend(right_placed);
    out
}

#[derive(Default)]
struct State {
    enabled: bool,
    /// Hidden while a fullscreen application (game, video) is active.
    fullscreen: bool,
    registered: bool,
    /// Last rectangle granted by the shell (ignore no-op notifications).
    granted: Option<RECT>,
    /// Current hit regions.
    items: Vec<(Slot, RECT)>,
    hot: Option<Slot>,
    status: Option<(String, Instant)>,
}

thread_local! {
    static HWND_: HwndSlot = const { HwndSlot::new() };
    static STATE: RefCell<State> = RefCell::new(State::default());
    /// Slot whose popover is currently open.
    static OPEN: Cell<Option<Slot>> = const { Cell::new(None) };
    /// Slot to open next after the current popover closed (menu scrubbing).
    static PENDING: Cell<Option<Slot>> = const { Cell::new(None) };
}

fn hwnd() -> HWND {
    HWND_.with(|h| h.get())
}

/// Requests a repaint. Safe to call from anywhere on the UI thread.
pub fn invalidate() {
    let h = hwnd();
    if !h.is_null() {
        unsafe { InvalidateRect(h, std::ptr::null(), 0) };
    }
}

/// Shows a short message in the bar (e.g. config errors).
pub fn show_status(msg: impl Into<String>) {
    let msg = crate::i18n::tr(&msg.into());
    let _ = STATE.with(|s| {
        s.try_borrow_mut()
            .map(|mut s| s.status = Some((msg, Instant::now())))
    });
    invalidate();
}

pub fn create() {
    let class = super::register_class(CLASS, Some(wndproc));
    let h = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class.as_ptr(),
            crate::os::wide("AquaShell Top Bar").as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            super::hinstance(),
            std::ptr::null(),
        )
    };
    if h.is_null() {
        log::error!("could not create the top bar window");
        return;
    }
    HWND_.with(|s| s.set(h));
    sys::set_notify_window(h);
    sys::set_interval(config::current().topbar.status_interval_s);
    sys::start();
    unsafe { SetTimer(h, TIMER_CLOCK, 1000, None) };
    apply_config();
}

/// Shows/positions/hides the bar according to the current configuration.
pub fn apply_config() {
    let h = hwnd();
    if h.is_null() {
        return;
    }
    let cfg = config::current();
    sys::set_interval(cfg.topbar.status_interval_s);
    let enabled = cfg.topbar.enabled;
    STATE.with(|s| s.borrow_mut().enabled = enabled);
    // Edge changes need a fresh app bar registration.
    hide_and_release();
    if enabled {
        reposition();
    }
}

fn hide_and_release() {
    let h = hwnd();
    let registered = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.granted = None;
        std::mem::take(&mut s.registered)
    });
    if registered {
        appbar::remove(h);
    }
    unsafe { ShowWindow(h, SW_HIDE) };
}

fn edge() -> Edge {
    if config::current().topbar.position == "bottom" {
        Edge::Bottom
    } else {
        Edge::Top
    }
}

/// Reserved thickness: bar height plus gaps when floating.
fn thickness() -> i32 {
    let cfg = config::current();
    let m = dpi(cfg.topbar.margin);
    dpi(cfg.topbar.height) + if m > 0 { 2 * m } else { 0 }
}

/// Hides the bar while the lock screen is shown; `reposition` brings it
/// back after unlocking.
pub fn hide_for_lock() {
    let h = hwnd();
    if !h.is_null() {
        unsafe { ShowWindow(h, SW_HIDE) };
    }
}

/// Reserves the screen edge and places the bar there.
pub fn reposition() {
    let h = hwnd();
    let (enabled, fullscreen) = STATE.with(|s| {
        let s = s.borrow();
        (s.enabled, s.fullscreen)
    });
    if h.is_null() || !enabled || fullscreen || super::lockscreen::is_visible() {
        return;
    }
    let cfg = config::current();
    let registered = STATE.with(|s| std::mem::replace(&mut s.borrow_mut().registered, true));
    if !registered {
        appbar::register(h);
    }
    let rc = appbar::reserve(h, edge(), thickness());
    STATE.with(|s| s.borrow_mut().granted = Some(rc));
    let m = dpi(cfg.topbar.margin);
    let height = dpi(cfg.topbar.height);
    let (x, w) = (rc.left + m, rc.right - rc.left - 2 * m);
    let y = match edge() {
        Edge::Bottom => rc.bottom - m - height,
        _ => rc.top + m,
    };
    let radius = radius_px();
    unsafe {
        SetWindowPos(
            h,
            HWND_TOPMOST,
            x,
            y,
            w,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
    super::apply_backdrop(h);
    glass::set_shape(h, 0, 0, w, height, radius);
    invalidate();
}

fn radius_px() -> i32 {
    let cfg = config::current();
    if cfg.topbar.radius >= 0 {
        dpi(cfg.topbar.radius)
    } else if cfg.topbar.margin > 0 {
        dpi(cfg.topbar.height) / 2
    } else {
        0
    }
}

/// Screen rectangle of the visible bar (used to place the Control Center).
pub fn bar_rect() -> Option<RECT> {
    let h = hwnd();
    if h.is_null() || unsafe { IsWindowVisible(h) } == 0 {
        return None;
    }
    let mut rc = EMPTY;
    (unsafe { GetWindowRect(h, &mut rc) } != 0).then_some(rc)
}

/// `true` if the bar sits at the bottom edge.
pub fn at_bottom() -> bool {
    edge() == Edge::Bottom
}

/// Explorer restarted and forgot our app bar: register again.
pub fn on_shell_restart() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.registered = false;
        s.granted = None;
        s.fullscreen = false;
    });
    reposition();
}

pub fn toggle() {
    let enabled = STATE.with(|s| !s.borrow().enabled);
    STATE.with(|s| s.borrow_mut().enabled = enabled);
    if enabled {
        reposition();
    } else {
        hide_and_release();
    }
}

pub fn is_enabled() -> bool {
    STATE.with(|s| s.borrow().enabled)
}

pub fn destroy() {
    let h = hwnd();
    if h.is_null() {
        return;
    }
    sys::set_notify_window(std::ptr::null_mut());
    hide_and_release();
    unsafe {
        KillTimer(h, TIMER_CLOCK);
        DestroyWindow(h);
    }
    HWND_.with(|s| s.set(std::ptr::null_mut()));
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

fn clock_text() -> String {
    let cfg = config::current();
    crate::clock::format(&crate::clock::now(), &cfg.topbar.clock_format)
}

/// Battery percentage and charging state, `None` on desktops.
pub(crate) fn battery() -> Option<(u8, bool)> {
    let mut st: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    if unsafe { GetSystemPowerStatus(&mut st) } == 0 {
        return None;
    }
    if st.BatteryFlag == 128 || st.BatteryFlag == 255 || st.BatteryLifePercent > 100 {
        return None;
    }
    Some((st.BatteryLifePercent, st.ACLineStatus == 1))
}

/// The AquaShell "drop" logo.
pub fn draw_logo(c: &mut Canvas, cx: f32, cy: f32, r: f32, accent: Rgba) {
    let light = accent.mix(Rgba::WHITE, 0.55);
    c.shadow_rrect(
        cx - r,
        cy - r + r * 0.15,
        r * 2.0,
        r * 2.0,
        r,
        r * 0.5,
        Rgba::BLACK.alpha(0.18),
    );
    c.fill_rrect_vgrad(cx - r, cy - r, r * 2.0, r * 2.0, r, light, accent);
    c.fill_circle(
        cx - r * 0.32,
        cy - r * 0.35,
        r * 0.3,
        Rgba::WHITE.alpha(0.75),
    );
}

fn draw_battery(c: &mut Canvas, right: f32, cy: f32, pct: u8, charging: bool, color: Rgba) {
    let bw = dpi(24) as f32;
    let bh = dpi(12) as f32;
    let left = right - bw - 3.0;
    let top = cy - bh / 2.0;
    c.stroke_rrect(
        left,
        top,
        bw,
        bh,
        dpi(4) as f32,
        1.2,
        color.fade(0.6),
        color.fade(0.6),
    );
    let level = if pct <= 15 && !charging {
        Rgba::rgb(255, 69, 58)
    } else if charging {
        Rgba::rgb(48, 209, 88)
    } else {
        color
    };
    let inner = (bw - 4.0) * pct as f32 / 100.0;
    c.fill_rrect(
        left + 2.0,
        top + 2.0,
        inner.max(1.5),
        bh - 4.0,
        dpi(2) as f32,
        level,
    );
    c.fill_rrect(
        right - 2.0,
        cy - bh / 6.0,
        2.0,
        bh / 3.0,
        1.0,
        color.fade(0.6),
    );
}

/// Everything `paint` needs, computed before drawing.
struct Model {
    app_name: String,
    title: String,
    clock: String,
    battery: Option<(u8, bool)>,
    snap: sys::Snapshot,
}

fn model() -> Model {
    let fg = crate::wm::foreground();
    Model {
        app_name: fg
            .as_ref()
            .map(appmenu::friendly_name)
            .unwrap_or_else(|| "Finder".into()),
        title: fg.map(|w| w.title).unwrap_or_default(),
        clock: clock_text(),
        battery: battery(),
        snap: sys::snapshot(),
    }
}

/// Width of a slot (0 = hidden).
fn slot_width(slot: Slot, m: &Model, regular: &Font, bold: &Font, ht: i32) -> i32 {
    let cfg = config::current();
    let icon = dpi(30).max(ht);
    let text = |s: &str, f: &Font| Canvas::measure(s, f).0 + dpi(18);
    match slot {
        Slot::Menu => dpi(34),
        Slot::App => text(&m.app_name, bold),
        Slot::AppMenu(i) => text(&crate::i18n::tr(appmenu::TITLES[i as usize]), regular),
        Slot::Title => {
            if cfg.topbar.show_window_title {
                FLEX
            } else {
                0
            }
        }
        Slot::Wifi => {
            if m.snap.network_ready && !m.snap.wifi.available {
                0
            } else {
                icon
            }
        }
        Slot::Bluetooth => {
            if m.snap.bluetooth.available {
                icon
            } else {
                0
            }
        }
        Slot::Volume => {
            if m.snap.control_ready && !m.snap.audio.available {
                0
            } else {
                icon
            }
        }
        Slot::Battery => match m.battery {
            Some((pct, _)) if cfg.topbar.show_battery => {
                Canvas::measure(&format!("{pct}%"), regular).0 + dpi(24) + dpi(24)
            }
            _ => 0,
        },
        Slot::Spotlight | Slot::ControlCenter => icon,
        Slot::Clock => text(&m.clock, regular),
        Slot::Status => 0,
    }
}

fn paint(h: HWND) {
    let theme = super::theme();
    let cfg = config::current();
    let radius = radius_px() as f32;
    let m = model();
    let (hot, status) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if matches!(&s.status, Some((_, t)) if t.elapsed() > STATUS_DURATION) {
            s.status = None;
        }
        (s.hot, s.status.as_ref().map(|(m, _)| m.clone()))
    });
    let open = OPEN.with(|o| o.get());
    let cc_open = super::controlcenter::is_open();
    let mut items = Vec::new();
    super::paint_with(h, |c| {
        let (w, ht) = (c.w, c.h);
        c.glass_panel(0.0, 0.0, w as f32, ht as f32, radius, &theme.glass);
        let font_size = (ht as f32 * 0.45).round() as i32;
        let regular = Font::new(font_size, 400);
        let bold = Font::new(font_size, 700);
        let pad = dpi(8) + (radius as i32 / 2);
        let gap = dpi(2);
        let pill_h = (ht - dpi(6)) as f32;
        let pill_y = (ht as f32 - pill_h) / 2.0;
        let cy = ht as f32 / 2.0;
        let fg = theme.text;
        let icon = (ht as f32 * 0.6).min(dpi(19) as f32);

        let measure = |list: &[String]| -> Vec<(Slot, i32)> {
            slots(list, cfg.topbar.show_app_menus)
                .into_iter()
                .map(|s| (s, slot_width(s, &m, &regular, &bold, ht)))
                .collect()
        };
        let left = measure(&cfg.topbar.modules_left);
        let right = measure(&cfg.topbar.modules_right);
        let placed = layout(&left, &right, w, pad, gap);
        let left_end = placed
            .iter()
            .filter(|(s, _, _)| left.iter().any(|(l, _)| l == s) && *s != Slot::Title)
            .map(|(_, x, w)| x + w)
            .max()
            .unwrap_or(pad);

        for &(slot, x, sw) in &placed {
            let highlighted =
                hot == Some(slot) || open == Some(slot) || (slot == Slot::ControlCenter && cc_open);
            if highlighted && slot != Slot::Title && slot != Slot::Status {
                c.fill_rrect(
                    x as f32,
                    pill_y,
                    sw as f32,
                    pill_h,
                    pill_h / 2.0,
                    theme.hover,
                );
            }
            let mid = x as f32 + sw as f32 / 2.0;
            match slot {
                Slot::Menu => draw_logo(c, mid, cy, ht as f32 * 0.22, theme.accent),
                Slot::App => {
                    c.text(&m.app_name, x, 0, sw, ht, &bold, fg, Align::Center);
                }
                Slot::AppMenu(i) => {
                    c.text(
                        &crate::i18n::tr(appmenu::TITLES[i as usize]),
                        x,
                        0,
                        sw,
                        ht,
                        &regular,
                        fg,
                        Align::Center,
                    );
                }
                Slot::Title => {
                    if status.is_none() && sw > dpi(40) {
                        c.text(
                            &m.title,
                            x + dpi(6),
                            0,
                            sw - dpi(6),
                            ht,
                            &regular,
                            theme.text_muted,
                            Align::Left,
                        );
                    }
                }
                Slot::Wifi => {
                    let wf = &m.snap.wifi;
                    let (bars, on) = match &wf.connected {
                        Some((_, sig)) if wf.power => (sys::wifi::bars(*sig).max(1), true),
                        _ => (0, wf.power || !m.snap.network_ready),
                    };
                    glyphs::wifi(c, mid, cy, icon, bars, on, fg);
                }
                Slot::Bluetooth => {
                    let col = if m.snap.bluetooth.power {
                        fg
                    } else {
                        fg.fade(0.45)
                    };
                    glyphs::bluetooth(c, mid, cy, icon, col);
                }
                Slot::Volume => {
                    let a = m.snap.audio;
                    glyphs::speaker(
                        c,
                        mid,
                        cy,
                        icon,
                        sys::audio::waves(a.level, a.muted),
                        a.muted,
                        fg,
                    );
                }
                Slot::Battery => {
                    if let Some((pct, charging)) = m.battery {
                        let label = format!("{pct}%");
                        let right_edge = (x + sw - dpi(9)) as f32;
                        draw_battery(c, right_edge, cy, pct, charging, fg);
                        c.text(
                            &label,
                            x + dpi(6),
                            0,
                            sw - dpi(6) - dpi(36),
                            ht,
                            &regular,
                            fg,
                            Align::Right,
                        );
                    }
                }
                Slot::Spotlight => glyphs::magnifier(c, mid, cy, icon * 0.95, fg),
                Slot::ControlCenter => glyphs::control_center(c, mid, cy, icon, fg),
                Slot::Clock => {
                    c.text(&m.clock, x, 0, sw, ht, &regular, fg, Align::Center);
                }
                Slot::Status => {}
            }
            items.push((
                slot,
                RECT {
                    left: x,
                    top: 0,
                    right: x + sw,
                    bottom: ht,
                },
            ));
        }

        // Status message: an accent pill after the left group.
        if let Some(msg) = status {
            let x = left_end + dpi(8);
            let limit = placed
                .iter()
                .filter(|(s, _, _)| right.iter().any(|(r, _)| r == s))
                .map(|(_, x, _)| *x)
                .min()
                .unwrap_or(w - pad);
            let avail = (limit - x - dpi(8)).max(0);
            let mw = (Canvas::measure(&msg, &regular).0 + dpi(20)).min(avail);
            if mw > dpi(24) {
                c.fill_rrect(
                    x as f32,
                    pill_y + 1.0,
                    mw as f32,
                    pill_h - 2.0,
                    (pill_h - 2.0) / 2.0,
                    theme.accent,
                );
                c.text(
                    &msg,
                    x + dpi(10),
                    0,
                    mw - dpi(20),
                    ht,
                    &regular,
                    theme.on_accent,
                    Align::Left,
                );
            }
        }
    });
    STATE.with(|s| s.borrow_mut().items = items);
}

// ---------------------------------------------------------------------------
// Menus
// ---------------------------------------------------------------------------

/// Screen position under (or above) a slot starting at client x `left`.
fn menu_anchor(h: HWND, left: i32) -> (i32, i32, bool) {
    let mut rc = EMPTY;
    unsafe { GetClientRect(h, &mut rc) };
    let bottom_bar = edge() == Edge::Bottom;
    let y = if bottom_bar {
        rc.top - dpi(6)
    } else {
        rc.bottom + dpi(6)
    };
    let mut pt = POINT { x: left, y };
    unsafe { ClientToScreen(h, &mut pt) };
    (pt.x, pt.y, bottom_bar)
}

/// `true` when the foreground window is the desktop / wallpaper layer.
/// Hides the top bar and the dock for a fullscreen app or game, or brings
/// them back.
pub fn set_fullscreen(fullscreen: bool) {
    STATE.with(|s| s.borrow_mut().fullscreen = fullscreen);
    super::dock::set_fullscreen(fullscreen);
    if fullscreen {
        unsafe { ShowWindow(hwnd(), SW_HIDE) };
    } else {
        reposition();
    }
}

fn foreground_is_desktop() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow};
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_null() {
        return true;
    }
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(fg, buf.as_mut_ptr(), buf.len() as i32) };
    let class = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
    matches!(class.as_str(), "Progman" | "WorkerW")
}

fn show_aquashell_menu(h: HWND, left: i32) {
    let cfg = config::current();
    let mut entries = vec![
        Entry::item(CMD_ABOUT, "About AquaShell"),
        Entry::Separator,
        Entry::item(CMD_SETTINGS, "AquaShell Settings\u{2026}"),
        Entry::item(CMD_SETUP, "Setup Wizard\u{2026}"),
        Entry::item(CMD_FINDER, "Applications Finder"),
        Entry::Separator,
        Entry::item(CMD_WALL_IMAGE, "Choose Wallpaper Image\u{2026}"),
        Entry::item(CMD_WALL_ENGINE, "Choose Wallpaper Engine Scene\u{2026}"),
        Entry::checked(CMD_TOGGLE_DOCK, "Show Dock", super::dock::is_enabled()),
        Entry::checked(
            CMD_START_MENU,
            "Replace Start Menu",
            crate::startmenu::is_active(),
        ),
        Entry::item(CMD_OPEN_CONFIG, "Edit Config File"),
        Entry::item(CMD_RELOAD, "Reload Config"),
        Entry::item(CMD_OPEN_LOG, "Open Log File"),
        Entry::Separator,
        Entry::item(CMD_SLEEP, "Sleep"),
        Entry::item(CMD_SYS_RESTART, "Restart\u{2026}"),
        Entry::item(CMD_SHUT_DOWN, "Shut Down\u{2026}"),
        Entry::Separator,
        Entry::item(CMD_LOCK, "Lock Screen").shortcut("Win+L"),
        Entry::item(CMD_LOG_OUT, "Log Out\u{2026}"),
        Entry::Separator,
        Entry::item(CMD_RESTART, "Restart AquaShell"),
        Entry::Separator,
    ];
    let shell_override = aquashell_ipc::shell::current_shell()
        .is_some_and(|v| aquashell_ipc::shell::is_aquashell(&v));
    if cfg.general.mode == "replace_shell" || shell_override {
        let at = entries.len() - 1;
        entries.insert(
            at,
            Entry::item(CMD_RESTORE_EXPLORER, "Restore Windows Explorer"),
        );
    }
    if cfg.general.show_support_link {
        entries.push(Entry::item(
            CMD_SUPPORT,
            "Support on Buy Me a Coffee \u{2615}",
        ));
    }
    entries.push(Entry::item(CMD_QUIT, "Quit AquaShell"));
    let uninstaller = uninstaller();
    if uninstaller.is_some() {
        entries.push(Entry::item(CMD_UNINSTALL, "Uninstall AquaShell\u{2026}"));
    }
    let (x, y, up) = menu_anchor(h, left);
    match popover::popup(&entries, x, y, up) {
        Some(CMD_ABOUT) => super::about::show(),
        Some(CMD_SETTINGS) => super::settings::show(),
        Some(CMD_SYS_RESTART) => super::confirm::show(sys::power::PowerAction::Restart),
        Some(CMD_SHUT_DOWN) => super::confirm::show(sys::power::PowerAction::ShutDown),
        Some(CMD_LOG_OUT) => super::confirm::show(sys::power::PowerAction::LogOut),
        Some(CMD_SETUP) => super::setup::show(),
        Some(CMD_RESTORE_EXPLORER) => match crate::shellmode::command("restore-explorer") {
            Ok(_) => show_status(crate::i18n::pick(
                "Explorer is your shell again",
                "Der Explorer ist wieder deine Shell",
            )),
            Err(e) => show_status(e),
        },
        Some(CMD_SUPPORT) => {
            crate::os::shell_open(aquashell_ipc::SUPPORT_URL, None);
        }
        Some(CMD_FINDER) => super::finder::toggle(),
        Some(CMD_WALL_IMAGE) => crate::wallpaper::pick_image(),
        Some(CMD_WALL_ENGINE) => crate::wallpaper::pick_engine_scene(),
        Some(CMD_TOGGLE_DOCK) => super::dock::toggle(),
        Some(CMD_START_MENU) => crate::startmenu::set_active(!crate::startmenu::is_active()),
        Some(CMD_OPEN_CONFIG) => crate::app::open_config(),
        Some(CMD_RELOAD) => crate::app::reload_config(true),
        Some(CMD_OPEN_LOG) => {
            crate::os::shell_open(&crate::logger::log_path().to_string_lossy(), None);
        }
        Some(CMD_SLEEP) => sys::power::sleep(),
        Some(CMD_LOCK) => sys::power::lock_screen(),
        Some(CMD_RESTART) => sys::power::restart_shell(),
        Some(CMD_QUIT) => crate::app::request_exit(),
        Some(CMD_UNINSTALL) => {
            if let Some(exe) = uninstaller {
                // The uninstaller asks first; it then quits AquaShell and puts
                // Explorer back before any file is removed.
                if !crate::os::shell_open(&exe.to_string_lossy(), None) {
                    show_status(crate::i18n::pick(
                        "Could not start the uninstaller",
                        "Das Deinstallationsprogramm konnte nicht gestartet werden",
                    ));
                }
            }
        }
        _ => {}
    }
}

/// The installer's uninstaller next to `aquashell.exe` (`unins000.exe`).
/// `None` for the ZIP version, which is removed by deleting its folder.
fn uninstaller() -> Option<std::path::PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let mut found: Vec<_> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(is_uninstaller_name)
        })
        .collect();
    found.sort();
    found.pop()
}

fn is_uninstaller_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("unins") && name.ends_with(".exe")
}

/// Opens the popover of `slot`. Blocks (nested loop) until it closes.
fn open_slot(h: HWND, slot: Slot, left: i32, target: Option<&crate::wm::WinInfo>) {
    let (x, y, up) = menu_anchor(h, left);
    match slot {
        Slot::Menu => show_aquashell_menu(h, left),
        Slot::App => appmenu::show_app_menu(target, x, y, up),
        Slot::AppMenu(i) => appmenu::show_menu(i as usize, target, x, y, up),
        Slot::Wifi => status::show_wifi(x, y, up),
        Slot::Bluetooth => status::show_bluetooth(x, y, up),
        Slot::Volume => status::show_volume(x, y, up),
        Slot::Battery => status::show_battery(x, y, up),
        Slot::Clock => status::show_clock(x, y, up),
        Slot::Spotlight => super::launcher::toggle(),
        Slot::ControlCenter => super::controlcenter::toggle(),
        Slot::Title | Slot::Status => {}
    }
}

/// Opens a status popover from outside the bar (Control Center tiles).
pub fn open_module(slot_name: &str) {
    let h = hwnd();
    if h.is_null() || popover::is_open() {
        return;
    }
    let slot = match slot_name {
        "wifi" => Slot::Wifi,
        "bluetooth" => Slot::Bluetooth,
        "volume" => Slot::Volume,
        _ => return,
    };
    let left = item_rect(slot).map(|r| r.left);
    let left = left.unwrap_or_else(|| {
        let mut rc = EMPTY;
        unsafe { GetClientRect(h, &mut rc) };
        rc.right - dpi(320)
    });
    run_menus(h, slot, left);
}

fn item_rect(slot: Slot) -> Option<RECT> {
    STATE.with(|s| {
        s.borrow()
            .items
            .iter()
            .find(|(sl, _)| *sl == slot)
            .map(|(_, r)| *r)
    })
}

fn hit(x: i32, y: i32) -> Option<Slot> {
    STATE.with(|s| {
        s.borrow()
            .items
            .iter()
            .find(|(_, r)| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
            .map(|(slot, _)| *slot)
            .filter(|s| *s != Slot::Title && *s != Slot::Status)
    })
}

fn set_hot(h: Option<Slot>) {
    let changed = STATE.with(|s| std::mem::replace(&mut s.borrow_mut().hot, h) != h);
    if changed {
        invalidate();
    }
}

/// Opens `first` and keeps opening the slot the pointer scrubs to.
fn run_menus(h: HWND, first: Slot, left: i32) {
    // The focused application is captured once: while a popover is open,
    // the popover itself owns the foreground.
    let target = crate::wm::foreground();
    let mut next = Some((first, left));
    while let Some((slot, left)) = next.take() {
        OPEN.with(|o| o.set(Some(slot)));
        set_hot(Some(slot));
        open_slot(h, slot, left, target.as_ref());
        OPEN.with(|o| o.set(None));
        if let Some(p) = PENDING.with(|p| p.take()) {
            if let Some(r) = item_rect(p) {
                next = Some((p, r.left));
            }
        }
    }
    set_hot(None);
}

fn on_click(h: HWND, lparam: LPARAM) {
    let (x, y) = point_from_lparam(lparam);
    let Some(slot) = hit(x, y) else { return };
    if popover::is_open() {
        // Clicking the open item closes it; another item switches to it.
        if OPEN.with(|o| o.get()) != Some(slot) && slot.has_menu() {
            PENDING.with(|p| p.set(Some(slot)));
        }
        popover::close();
        return;
    }
    if !slot.has_menu() {
        open_slot(h, slot, 0, None);
        invalidate();
        return;
    }
    let left = item_rect(slot).map_or(x, |r| r.left);
    // No state borrow is held here: popovers run a nested message loop.
    run_menus(h, slot, left);
}

fn on_mouse_move(h: HWND, x: i32, y: i32) {
    let slot = hit(x, y);
    let open = OPEN.with(|o| o.get());
    if popover::is_open() {
        // Menu-bar scrubbing: hovering another item switches menus.
        if let (Some(open), Some(s)) = (open, slot) {
            if s != open && s.has_menu() && PENDING.with(|p| p.get()).is_none() {
                PENDING.with(|p| p.set(Some(s)));
                set_hot(Some(s));
                popover::close();
            }
        }
    } else {
        set_hot(slot);
    }
    let mut tme = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: h,
        dwHoverTime: 0,
    };
    unsafe { TrackMouseEvent(&mut tme) };
}

/// New system status arrived from a worker thread.
fn on_sys_status() {
    invalidate();
    if popover::is_open() {
        if let Some(slot) = OPEN.with(|o| o.get()) {
            status::refresh(slot);
        }
    }
    super::controlcenter::on_status();
}

fn on_appbar(wparam: WPARAM, lparam: LPARAM) {
    match wparam {
        appbar::ABN_POSCHANGED => {
            // Only react if our slot actually moved; avoids notification ping-pong.
            let (granted, registered) = STATE.with(|s| {
                let s = s.borrow();
                (s.granted, s.registered)
            });
            if registered {
                let wanted = appbar::query(hwnd(), edge(), thickness());
                if granted.map_or(true, |g| !appbar::same(&g, &wanted)) {
                    reposition();
                }
            }
        }
        appbar::ABN_FULLSCREENAPP => {
            // The desktop itself (Progman / WorkerW, where Wallpaper Engine
            // renders) is never a fullscreen app: keep the bar and dock.
            let fullscreen = lparam != 0 && !foreground_is_desktop();
            set_fullscreen(fullscreen);
        }
        _ => {}
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::safety::guard("top bar", None, || match msg {
        WM_PAINT => {
            paint(h);
            Some(0)
        }
        WM_ERASEBKGND => Some(1),
        WM_MOUSEACTIVATE => Some(MA_NOACTIVATE as LRESULT),
        WM_MOUSEMOVE => {
            let (x, y) = point_from_lparam(lparam);
            on_mouse_move(h, x, y);
            Some(0)
        }
        WM_MOUSELEAVE => {
            if !popover::is_open() {
                set_hot(None);
            }
            Some(0)
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            on_click(h, lparam);
            Some(0)
        }
        WM_TIMER if wparam == TIMER_CLOCK => {
            invalidate();
            Some(0)
        }
        WM_TIMER if wparam == appmenu::TIMER_INJECT => {
            appmenu::on_inject_timer(h);
            Some(0)
        }
        WM_APP_SYS => {
            on_sys_status();
            Some(0)
        }
        WM_APPBAR => {
            on_appbar(wparam, lparam);
            Some(0)
        }
        WM_DPICHANGED => {
            // Display scale changed: re-reserve the edge at the new size
            // (the suggested rectangle is ignored, the bar places itself).
            reposition();
            Some(0)
        }
        _ => None,
    })
    .unwrap_or_else(|| DefWindowProcW(h, msg, wparam, lparam))
}

/// Starts the delayed key injection timer (see `appmenu`).
fn start_timer(id: usize, ms: u32) {
    let h = hwnd();
    if !h.is_null() {
        unsafe { SetTimer(h, id, ms, None) };
    }
}

fn stop_timer(id: usize) {
    let h = hwnd();
    if !h.is_null() {
        unsafe { KillTimer(h, id) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn modules_expand() {
        let s = slots(&names(&["menu", "app", "appmenu", "nope"]), true);
        assert_eq!(s.len(), 2 + appmenu::TITLES.len());
        assert_eq!(s[2], Slot::AppMenu(0));
        let s = slots(&names(&["menu", "app", "appmenu"]), false);
        assert_eq!(s, vec![Slot::Menu, Slot::App]);
        let s = slots(&names(&["wifi", "clock", "controlcenter"]), true);
        assert_eq!(s, vec![Slot::Wifi, Slot::Clock, Slot::ControlCenter]);
    }

    #[test]
    fn layout_places_both_sides() {
        let left = [(Slot::Menu, 30), (Slot::App, 60), (Slot::Title, FLEX)];
        let right = [(Slot::Wifi, 30), (Slot::Bluetooth, 0), (Slot::Clock, 100)];
        let placed = layout(&left, &right, 500, 10, 2);
        assert_eq!(
            placed,
            vec![
                (Slot::Menu, 10, 30),
                (Slot::App, 42, 60),
                (Slot::Title, 104, 252),
                (Slot::Wifi, 358, 30),
                (Slot::Clock, 390, 100),
            ]
        );
    }

    #[test]
    fn layout_drops_overflowing_left_items() {
        let left = [(Slot::Menu, 30), (Slot::App, 300), (Slot::AppMenu(0), 20)];
        let right = [(Slot::Clock, 100)];
        let placed = layout(&left, &right, 300, 0, 0);
        assert_eq!(
            placed,
            vec![
                (Slot::Menu, 0, 30),
                (Slot::AppMenu(0), 30, 20),
                (Slot::Clock, 200, 100),
            ]
        );
    }

    #[test]
    fn layout_on_a_tiny_bar() {
        let right = [(Slot::Wifi, 30), (Slot::Clock, 100)];
        let placed = layout(&[(Slot::Title, FLEX)], &right, 120, 5, 2);
        // Only the clock fits; the title gets what is left.
        assert_eq!(placed.last(), Some(&(Slot::Clock, 15, 100)));
        assert_eq!(placed[0], (Slot::Title, 5, 8));
    }
}
