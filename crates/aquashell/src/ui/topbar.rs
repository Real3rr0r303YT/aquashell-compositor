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
//! battery and clock. It never takes focus (`WS_EX_NOACTIVATE`).

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateSolidBrush, DeleteObject, Ellipse, EndPaint, GetStockObject,
    InvalidateRect, SelectObject, HGDIOBJ, NULL_PEN, PAINTSTRUCT,
};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, KillTimer,
    SetLayeredWindowAttributes, SetTimer, SetWindowPos, ShowWindow, HWND_TOPMOST, LWA_ALPHA,
    MA_NOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WM_ERASEBKGND, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_PAINT, WM_RBUTTONUP, WM_TIMER, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::appbar::{self, Edge, WM_APPBAR};
use super::menu::{self, Entry};
use super::{
    dpi, fill, palette, point_from_lparam, round_rect, text, Align, BackBuffer, Font, HwndSlot,
};
use crate::config;
use crate::wm::actions::WmAction;

const CLASS: &str = "AquaShell.TopBar";
const TIMER_CLOCK: usize = 1;
const STATUS_DURATION: Duration = Duration::from_secs(6);

// Menu command ids.
const CMD_ABOUT: u32 = 1;
const CMD_SUPPORT: u32 = 2;
const CMD_OPEN_CONFIG: u32 = 3;
const CMD_RELOAD: u32 = 4;
const CMD_OPEN_LOG: u32 = 5;
const CMD_TOGGLE_DOCK: u32 = 6;
const CMD_LAUNCHER: u32 = 7;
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

impl Default for State {
    fn default() -> Self {
        State {
            enabled: false,
            fullscreen: false,
            registered: false,
            granted: None,
            menu_hit: EMPTY,
            app_hit: EMPTY,
            status: None,
        }
    }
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
    status: Option<(String, Instant)>,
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
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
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
    if enabled {
        reposition();
    } else {
        hide_and_release();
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

/// Reserves the top screen edge and places the bar there.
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
    let height = dpi(cfg.topbar.height);
    let alpha = (cfg.topbar.opacity * 255.0).round() as u8;
    let registered = STATE.with(|s| std::mem::replace(&mut s.borrow_mut().registered, true));
    if !registered {
        appbar::register(h);
    }
    let rc = appbar::reserve(h, Edge::Top, height);
    STATE.with(|s| s.borrow_mut().granted = Some(rc));
    unsafe {
        SetLayeredWindowAttributes(h, 0, alpha, LWA_ALPHA);
        SetWindowPos(
            h,
            HWND_TOPMOST,
            rc.left,
            rc.top,
            rc.right - rc.left,
            rc.bottom - rc.top,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
    invalidate();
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

fn circle(hdc: windows_sys::Win32::Graphics::Gdi::HDC, rc: &RECT, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(color);
        let old_b = SelectObject(hdc, brush as HGDIOBJ);
        let old_p = SelectObject(hdc, GetStockObject(NULL_PEN));
        Ellipse(hdc, rc.left, rc.top, rc.right, rc.bottom);
        SelectObject(hdc, old_b);
        SelectObject(hdc, old_p);
        DeleteObject(brush as HGDIOBJ);
    }
}

fn paint(h: HWND) {
    let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
    let hdc = unsafe { BeginPaint(h, &mut ps) };
    let mut client = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetClientRect(h, &mut client) };
    let (w, ht) = (client.right, client.bottom);
    let buf = BackBuffer::new(hdc, w, ht);
    let dc = buf.dc;
    let pal = palette();
    let cfg = config::current();

    fill(dc, &client, pal.bar_bg);
    let font_size = (ht as f32 * 0.5).round() as i32;
    let regular = Font::new(font_size, 400);
    let bold = Font::new(font_size, 600);
    let pad = dpi(12);

    // AquaShell menu: accent "drop" + name.
    let mut x = pad;
    let d = (ht as f32 * 0.42) as i32;
    let logo = RECT {
        left: x,
        top: (ht - d) / 2,
        right: x + d,
        bottom: (ht - d) / 2 + d,
    };
    circle(dc, &logo, pal.accent);
    x += d + dpi(7);
    let label_w = text(
        dc,
        "AquaShell",
        &RECT {
            left: x,
            top: 0,
            right: w,
            bottom: ht,
        },
        &bold,
        pal.bar_fg,
        Align::Left,
    );
    let menu_hit = RECT {
        left: 0,
        top: 0,
        right: x + label_w + dpi(8),
        bottom: ht,
    };
    x += label_w + dpi(20);

    // Right side: clock, then battery.
    let mut right = w - pad;
    let clock = clock_text();
    let clock_w = text(
        dc,
        &clock,
        &RECT {
            left: w / 2,
            top: 0,
            right,
            bottom: ht,
        },
        &regular,
        pal.bar_fg,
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
            let lw = text(
                dc,
                &label,
                &RECT {
                    left: w / 2,
                    top: 0,
                    right,
                    bottom: ht,
                },
                &regular,
                pal.bar_fg,
                Align::Right,
            );
            right -= lw + dpi(6);
            // Battery glyph.
            let bw = dpi(22);
            let bh = dpi(11);
            let top = (ht - bh) / 2;
            let body = RECT {
                left: right - bw,
                top,
                right,
                bottom: top + bh,
            };
            super::outline_rect(dc, &body, dpi(3), pal.bar_fg);
            let inner_w = ((bw - dpi(4)) as f32 * pct as f32 / 100.0) as i32;
            let level = if pct <= 15 { 0x003B30FF } else { pal.bar_fg };
            let fill_rc = RECT {
                left: body.left + dpi(2),
                top: top + dpi(2),
                right: body.left + dpi(2) + inner_w.max(1),
                bottom: body.bottom - dpi(2),
            };
            fill(dc, &fill_rc, level);
            let nub = RECT {
                left: right,
                top: top + bh / 3,
                right: right + dpi(2),
                bottom: top + bh - bh / 3,
            };
            fill(dc, &nub, pal.bar_fg);
            right -= bw + dpi(16);
        }
    }

    // Center-left: active application and window title, or a status message.
    let status = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if matches!(&s.status, Some((_, t)) if t.elapsed() > STATUS_DURATION) {
            s.status = None;
        }
        s.status.as_ref().map(|(m, _)| m.clone())
    });
    let fg_window = crate::wm::foreground();
    let app_name = fg_window
        .as_ref()
        .map(|w| w.app_name())
        .unwrap_or_else(|| "Desktop".into());
    let app_w = text(
        dc,
        &app_name,
        &RECT {
            left: x,
            top: 0,
            right: right.max(x),
            bottom: ht,
        },
        &bold,
        pal.bar_fg,
        Align::Left,
    );
    let app_hit = RECT {
        left: x - dpi(8),
        top: 0,
        right: x + app_w + dpi(8),
        bottom: ht,
    };
    x += app_w + dpi(14);
    let area = RECT {
        left: x,
        top: 0,
        right: right.max(x),
        bottom: ht,
    };
    if let Some(msg) = status {
        let pill = RECT {
            left: x - dpi(6),
            top: dpi(4),
            right: (x + dpi(420)).min(area.right),
            bottom: ht - dpi(4),
        };
        round_rect(dc, &pill, dpi(8), pal.accent, None);
        text(
            dc,
            &msg,
            &RECT {
                left: x,
                top: 0,
                right: pill.right - dpi(6),
                bottom: ht,
            },
            &regular,
            pal.selection_fg,
            Align::Left,
        );
    } else if cfg.topbar.show_window_title {
        if let Some(win) = &fg_window {
            text(dc, &win.title, &area, &regular, pal.muted, Align::Left);
        }
    }

    buf.present(hdc);
    unsafe { EndPaint(h, &ps) };
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.menu_hit = menu_hit;
        s.app_hit = app_hit;
    });
}

// ---------------------------------------------------------------------------
// Menus
// ---------------------------------------------------------------------------

fn screen_point(h: HWND, x: i32, y: i32) -> (i32, i32) {
    let mut pt = POINT { x, y };
    unsafe { ClientToScreen(h, &mut pt) };
    (pt.x, pt.y)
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
        Entry::item(CMD_LAUNCHER, "Quick Launcher\u{2026}"),
        Entry::checked(CMD_TOGGLE_DOCK, "Show Dock", super::dock::is_enabled()),
        Entry::Separator,
        Entry::item(CMD_OPEN_CONFIG, "Open Configuration\u{2026}"),
        Entry::item(CMD_RELOAD, "Reload Configuration"),
        Entry::item(CMD_OPEN_LOG, "Open Log File"),
        Entry::Separator,
        Entry::item(CMD_QUIT, "Quit AquaShell"),
    ]);
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetClientRect(h, &mut rc) };
    let (sx, sy) = screen_point(h, left, rc.bottom);
    match menu::popup(&entries, sx, sy, false) {
        Some(CMD_ABOUT) => crate::app::show_about(),
        Some(CMD_SUPPORT) => {
            crate::os::shell_open(aquashell_ipc::SUPPORT_URL, None);
        }
        Some(CMD_LAUNCHER) => super::launcher::toggle(),
        Some(CMD_TOGGLE_DOCK) => super::dock::toggle(),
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
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetClientRect(h, &mut rc) };
    let (sx, sy) = screen_point(h, left, rc.bottom);
    if let Some(cmd) = menu::popup(&entries, sx, sy, false) {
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

fn on_click(h: HWND, lparam: LPARAM) {
    let (x, y) = point_from_lparam(lparam);
    let (menu_hit, app_hit) = STATE.with(|s| {
        let s = s.borrow();
        (s.menu_hit, s.app_hit)
    });
    let inside = |r: &RECT| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
    // No state borrow is held here: menus run a modal loop.
    if inside(&menu_hit) {
        show_aquashell_menu(h, menu_hit.left + dpi(4));
    } else if inside(&app_hit) {
        show_window_menu(h, app_hit.left);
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
                let height = dpi(config::current().topbar.height);
                let wanted = appbar::query(hwnd(), Edge::Top, height);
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
