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

//! The top menu bar: AquaShell menu, active application, window title,
//! battery and clock, drawn as a liquid-glass strip or floating pill.
//! It never takes focus (`WS_EX_NOACTIVATE`).

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, InvalidateRect};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, KillTimer, SetTimer,
    SetWindowPos, ShowWindow, HWND_TOPMOST, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE,
    WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_TIMER,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::appbar::{self, Edge, WM_APPBAR};
use super::canvas::{Align, Canvas, Rgba};
use super::popover::{self, Entry};
use super::{dpi, glass, point_from_lparam, Font, HwndSlot};
use crate::config;
use crate::wm::actions::WmAction;

const CLASS: &str = "AquaShell.TopBar";
const TIMER_CLOCK: usize = 1;
const STATUS_DURATION: Duration = Duration::from_secs(6);
const WM_MOUSELEAVE: u32 = 0x02A3;

// Menu command ids.
const CMD_ABOUT: u32 = 1;
const CMD_SUPPORT: u32 = 2;
const CMD_OPEN_CONFIG: u32 = 3;
const CMD_RELOAD: u32 = 4;
const CMD_OPEN_LOG: u32 = 5;
const CMD_TOGGLE_DOCK: u32 = 6;
const CMD_LAUNCHER: u32 = 7;
const CMD_FINDER: u32 = 8;
const CMD_START_MENU: u32 = 10;
const CMD_QUIT: u32 = 9;
const CMD_WINDOW_BASE: u32 = 100;

const WINDOW_ACTIONS: [WmAction; 7] = [
    WmAction::Center,
    WmAction::SnapLeft,
    WmAction::SnapRight,
    WmAction::Fill,
    WmAction::Restore,
    WmAction::Minimize,
    WmAction::Close,
];

const EMPTY: RECT = RECT {
    left: 0,
    top: 0,
    right: 0,
    bottom: 0,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hot {
    None,
    Menu,
    App,
}

struct State {
    enabled: bool,
    /// Hidden while a fullscreen application (game, video) is active.
    fullscreen: bool,
    registered: bool,
    /// Last rectangle granted by the shell (ignore no-op notifications).
    granted: Option<RECT>,
    menu_hit: RECT,
    app_hit: RECT,
    hot: Hot,
    status: Option<(String, Instant)>,
}

impl Default for State {
    fn default() -> Self {
        State {
            enabled: false,
            fullscreen: false,
            registered: false,
            granted: None,
            menu_hit: EMPTY,
            app_hit: EMPTY,
            hot: Hot::None,
            status: None,
        }
    }
}

thread_local! {
    static HWND_: HwndSlot = const { HwndSlot::new() };
    static STATE: RefCell<State> = RefCell::new(State::default());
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
    let msg = msg.into();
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

/// Reserves the screen edge and places the bar there.
pub fn reposition() {
    let h = hwnd();
    let (enabled, fullscreen) = STATE.with(|s| {
        let s = s.borrow();
        (s.enabled, s.fullscreen)
    });
    if h.is_null() || !enabled || fullscreen {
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
fn battery() -> Option<(u8, bool)> {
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

fn paint(h: HWND) {
    let theme = super::theme();
    let cfg = config::current();
    let radius = radius_px() as f32;
    let mut menu_hit = EMPTY;
    let mut app_hit = EMPTY;
    let (hot, status) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if matches!(&s.status, Some((_, t)) if t.elapsed() > STATUS_DURATION) {
            s.status = None;
        }
        (s.hot, s.status.as_ref().map(|(m, _)| m.clone()))
    });
    super::paint_with(h, |c| {
        let (w, ht) = (c.w, c.h);
        c.glass_panel(0.0, 0.0, w as f32, ht as f32, radius, &theme.glass);
        let font_size = (ht as f32 * 0.47).round() as i32;
        let regular = Font::new(font_size, 400);
        let bold = Font::new(font_size, 600);
        let pad = dpi(12) + (radius as i32 / 2);
        let pill_h = (ht - dpi(6)) as f32;
        let pill_y = (ht as f32 - pill_h) / 2.0;

        // AquaShell menu.
        let mut x = pad;
        let label_w = Canvas::measure("AquaShell", &bold).0;
        let logo_r = ht as f32 * 0.2;
        menu_hit = RECT {
            left: x - dpi(8),
            top: 0,
            right: x + (logo_r * 2.0) as i32 + dpi(7) + label_w + dpi(8),
            bottom: ht,
        };
        if hot == Hot::Menu {
            c.fill_rrect(
                menu_hit.left as f32,
                pill_y,
                (menu_hit.right - menu_hit.left) as f32,
                pill_h,
                pill_h / 2.0,
                theme.hover,
            );
        }
        draw_logo(c, x as f32 + logo_r, ht as f32 / 2.0, logo_r, theme.accent);
        x += (logo_r * 2.0) as i32 + dpi(7);
        c.text(
            "AquaShell",
            x,
            0,
            label_w,
            ht,
            &bold,
            theme.text,
            Align::Left,
        );
        x += label_w + dpi(22);

        // Right side: clock, then battery.
        let mut right = w - pad;
        let clock = clock_text();
        let clock_w = Canvas::measure(&clock, &regular).0;
        c.text(
            &clock,
            right - clock_w,
            0,
            clock_w,
            ht,
            &regular,
            theme.text,
            Align::Right,
        );
        right -= clock_w + dpi(16);
        if cfg.topbar.show_battery {
            if let Some((pct, charging)) = battery() {
                let label = if charging {
                    format!("{pct}% \u{26A1}")
                } else {
                    format!("{pct}%")
                };
                let lw = Canvas::measure(&label, &regular).0;
                c.text(
                    &label,
                    right - lw,
                    0,
                    lw,
                    ht,
                    &regular,
                    theme.text,
                    Align::Right,
                );
                right -= lw + dpi(6);
                let bw = dpi(22) as f32;
                let bh = dpi(11) as f32;
                let top = (ht as f32 - bh) / 2.0;
                let left = right as f32 - bw;
                c.stroke_rrect(
                    left,
                    top,
                    bw,
                    bh,
                    dpi(3) as f32,
                    1.2,
                    theme.text,
                    theme.text,
                );
                let level = if pct <= 15 {
                    Rgba::rgb(255, 69, 58)
                } else {
                    theme.text
                };
                let inner = (bw - 4.0) * pct as f32 / 100.0;
                c.fill_rrect(left + 2.0, top + 2.0, inner.max(1.0), bh - 4.0, 1.5, level);
                c.fill_rrect(
                    right as f32 + 1.0,
                    top + bh / 3.0,
                    2.0,
                    bh / 3.0,
                    1.0,
                    theme.text,
                );
                right -= bw as i32 + dpi(16);
            }
        }

        // Active application, title or status message.
        let fg = crate::wm::foreground();
        let app_name = fg
            .as_ref()
            .map(|w| w.app_name())
            .unwrap_or_else(|| "Desktop".into());
        let app_w = Canvas::measure(&app_name, &bold).0.min((right - x).max(0));
        app_hit = RECT {
            left: x - dpi(8),
            top: 0,
            right: x + app_w + dpi(8),
            bottom: ht,
        };
        if hot == Hot::App {
            c.fill_rrect(
                app_hit.left as f32,
                pill_y,
                (app_hit.right - app_hit.left) as f32,
                pill_h,
                pill_h / 2.0,
                theme.hover,
            );
        }
        c.text(&app_name, x, 0, app_w, ht, &bold, theme.text, Align::Left);
        x += app_w + dpi(14);
        let avail = (right - x).max(0);
        if let Some(msg) = status {
            let mw = (Canvas::measure(&msg, &regular).0 + dpi(20)).min(avail);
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
        } else if cfg.topbar.show_window_title {
            if let Some(win) = &fg {
                c.text(
                    &win.title,
                    x,
                    0,
                    avail,
                    ht,
                    &regular,
                    theme.text_muted,
                    Align::Left,
                );
            }
        }
    });
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.menu_hit = menu_hit;
        s.app_hit = app_hit;
    });
}

// ---------------------------------------------------------------------------
// Menus
// ---------------------------------------------------------------------------

fn menu_anchor(h: HWND, left: i32) -> (i32, i32, bool) {
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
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

fn show_aquashell_menu(h: HWND, left: i32) {
    let cfg = config::current();
    let mut entries = vec![Entry::item(CMD_ABOUT, "About AquaShell")];
    if cfg.general.show_support_link {
        entries.push(Entry::item(
            CMD_SUPPORT,
            "Support on Buy Me a Coffee \u{2615}",
        ));
    }
    entries.extend([
        Entry::Separator,
        Entry::item(CMD_FINDER, "Applications\u{2026}"),
        Entry::item(CMD_LAUNCHER, "Quick Launcher\u{2026}"),
        Entry::checked(CMD_TOGGLE_DOCK, "Show Dock", super::dock::is_enabled()),
        Entry::checked(
            CMD_START_MENU,
            "Replace Start Menu",
            crate::startmenu::is_active(),
        ),
        Entry::Separator,
        Entry::item(CMD_OPEN_CONFIG, "Open Configuration\u{2026}"),
        Entry::item(CMD_RELOAD, "Reload Configuration"),
        Entry::item(CMD_OPEN_LOG, "Open Log File"),
        Entry::Separator,
        Entry::item(CMD_QUIT, "Quit AquaShell"),
    ]);
    let (x, y, up) = menu_anchor(h, left);
    match popover::popup(&entries, x, y, up) {
        Some(CMD_ABOUT) => super::about::show(),
        Some(CMD_SUPPORT) => {
            crate::os::shell_open(aquashell_ipc::SUPPORT_URL, None);
        }
        Some(CMD_FINDER) => super::finder::toggle(),
        Some(CMD_LAUNCHER) => super::launcher::toggle(),
        Some(CMD_TOGGLE_DOCK) => super::dock::toggle(),
        Some(CMD_START_MENU) => crate::startmenu::set_active(!crate::startmenu::is_active()),
        Some(CMD_OPEN_CONFIG) => crate::app::open_config(),
        Some(CMD_RELOAD) => crate::app::reload_config(true),
        Some(CMD_OPEN_LOG) => {
            crate::os::shell_open(&crate::logger::log_path().to_string_lossy(), None);
        }
        Some(CMD_QUIT) => crate::app::request_exit(),
        _ => {}
    }
}

fn show_window_menu(h: HWND, left: i32) {
    let Some(target) = crate::wm::foreground() else {
        return;
    };
    let mut entries: Vec<Entry> = Vec::new();
    for (i, action) in WINDOW_ACTIONS.iter().enumerate() {
        if *action == WmAction::Minimize {
            entries.push(Entry::Separator);
        }
        entries.push(Entry::item(CMD_WINDOW_BASE + i as u32, action.label()));
    }
    let (x, y, up) = menu_anchor(h, left);
    if let Some(cmd) = popover::popup(&entries, x, y, up) {
        if let Some(action) = cmd
            .checked_sub(CMD_WINDOW_BASE)
            .and_then(|i| WINDOW_ACTIONS.get(i as usize))
        {
            if let Err(e) = crate::wm::actions::perform(*action, target.handle()) {
                show_status(format!("{}: {e}", action.label()));
            }
        }
    }
}

fn hit(x: i32, y: i32) -> Hot {
    STATE.with(|s| {
        let s = s.borrow();
        let inside = |r: &RECT| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
        if inside(&s.menu_hit) {
            Hot::Menu
        } else if inside(&s.app_hit) {
            Hot::App
        } else {
            Hot::None
        }
    })
}

fn set_hot(h: Hot) {
    let changed = STATE.with(|s| std::mem::replace(&mut s.borrow_mut().hot, h) != h);
    if changed {
        invalidate();
    }
}

fn on_click(h: HWND, lparam: LPARAM) {
    let (x, y) = point_from_lparam(lparam);
    let (menu_hit, app_hit) = STATE.with(|s| {
        let s = s.borrow();
        (s.menu_hit, s.app_hit)
    });
    // No state borrow is held here: popovers run a nested message loop.
    match hit(x, y) {
        Hot::Menu => {
            set_hot(Hot::Menu);
            show_aquashell_menu(h, menu_hit.left);
            set_hot(Hot::None);
        }
        Hot::App => {
            set_hot(Hot::App);
            show_window_menu(h, app_hit.left);
            set_hot(Hot::None);
        }
        Hot::None => {}
    }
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
            let fullscreen = lparam != 0;
            STATE.with(|s| s.borrow_mut().fullscreen = fullscreen);
            super::dock::set_fullscreen(fullscreen);
            if fullscreen {
                unsafe { ShowWindow(hwnd(), SW_HIDE) };
            } else {
                reposition();
            }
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
            if !popover::is_open() {
                set_hot(hit(x, y));
            }
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut tme);
            Some(0)
        }
        WM_MOUSELEAVE => {
            if !popover::is_open() {
                set_hot(Hot::None);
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
        WM_APPBAR => {
            on_appbar(wparam, lparam);
            Some(0)
        }
        _ => None,
    })
    .unwrap_or_else(|| DefWindowProcW(h, msg, wparam, lparam))
}
