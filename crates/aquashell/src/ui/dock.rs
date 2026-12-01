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

//! The dock: pinned and running applications with hover magnification.
//!
//! The window is sized for the fully magnified state; a rounded window
//! region ("shelf") grows and shrinks smoothly with the icons, so no
//! per-pixel alpha is needed and it works identically on Windows 10 and 11.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateRoundRectRgn, CreateSolidBrush, DeleteObject, Ellipse,
    EndPaint, GetStockObject, InvalidateRect, SelectObject, SetWindowRgn, HGDIOBJ, NULL_PEN,
    PAINTSTRUCT,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, DrawIconEx, GetClientRect,
    IsIconic, KillTimer, LoadIconW, PrivateExtractIconsW, SetForegroundWindow, SetTimer,
    SetWindowPos, ShowWindow, ShowWindowAsync, DI_NORMAL, HICON, HWND_TOPMOST, IDI_APPLICATION,
    MA_NOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, WM_ERASEBKGND,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_TIMER,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::appbar::{self, Edge, WM_APPBAR};
use super::menu::{self, Entry as MenuEntry};
use super::{dpi, fill, palette, point_from_lparam, round_rect, BackBuffer, HwndSlot};
use crate::config::{self, DockItem};
use crate::os;

const CLASS: &str = "AquaShell.Dock";
const TIMER_ANIM: usize = 1;
const TIMER_REFRESH: usize = 2;
const WM_MOUSELEAVE: u32 = 0x02A3;
const LAUNCH_PULSE: Duration = Duration::from_millis(1800);

struct Item {
    name: String,
    /// What to launch (path, executable name or URI).
    launch: String,
    args: Option<String>,
    /// Lower-case executable name used to match running windows.
    exe_key: String,
    running: bool,
    icon: HICON,
}

#[derive(Default)]
struct State {
    enabled: bool,
    items: Vec<Item>,
    scales: Vec<f32>,
    hover_x: Option<i32>,
    tracking: bool,
    /// Index of the first unpinned (running-only) item, if any.
    separator: Option<usize>,
    win_w: i32,
    win_h: i32,
    last_shelf: Option<RECT>,
    pulse: Option<(String, Instant)>,
    /// Icon cache: source path (lower-case) -> (icon, owned by us).
    icons: HashMap<String, (isize, bool)>,
    appbar: bool,
    fullscreen: bool,
}

thread_local! {
    static HWND_: HwndSlot = const { HwndSlot::new() };
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn hwnd() -> HWND {
    HWND_.with(|h| h.get())
}

// ---------------------------------------------------------------------------
// Items & icons
// ---------------------------------------------------------------------------

/// Maps launch targets to the executable that actually owns their windows.
fn exe_key_for(path: &str) -> String {
    let lower = path.trim().to_ascii_lowercase();
    if lower.starts_with("ms-settings:") {
        return "systemsettings.exe".into();
    }
    if lower.contains(':') && !lower.contains('\\') {
        return String::new(); // other URIs
    }
    let name = os::file_name(&lower).to_string();
    match name.as_str() {
        "wt.exe" | "wt" => "windowsterminal.exe".into(),
        n if n.ends_with(".lnk") || n.ends_with(".url") => String::new(),
        n if !n.contains('.') => format!("{n}.exe"),
        n => n.to_string(),
    }
}

fn icon_source_for(item: &DockItem) -> Option<String> {
    if let Some(icon) = &item.icon {
        return Some(icon.clone());
    }
    let lower = item.path.to_ascii_lowercase();
    if lower.starts_with("ms-settings:") {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
        return Some(format!(
            r"{windir}\ImmersiveControlPanel\SystemSettings.exe"
        ));
    }
    os::resolve_exe(&item.path)
}

fn load_icon(cache: &mut HashMap<String, (isize, bool)>, source: Option<&str>, size: i32) -> HICON {
    if let Some(src) = source {
        let key = src.to_ascii_lowercase();
        if let Some((h, _)) = cache.get(&key) {
            return *h as HICON;
        }
        let path = os::wide(src);
        let mut icon: HICON = std::ptr::null_mut();
        let mut id = 0u32;
        let n =
            unsafe { PrivateExtractIconsW(path.as_ptr(), 0, size, size, &mut icon, &mut id, 1, 0) };
        if n > 0 && n != u32::MAX && !icon.is_null() {
            cache.insert(key, (icon as isize, true));
            return icon;
        }
        log::debug!("no icon in {src}");
    }
    // Shared system icon: must never be destroyed.
    unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) }
}

/// Rebuilds the item list from the config and the running windows.
fn rebuild(state: &mut State) {
    let cfg = config::current();
    let icon_px = (dpi(cfg.dock.icon_size) as f32 * cfg.dock.magnification).round() as i32;
    let running = crate::wm::running_apps();
    let mut items = Vec::new();
    for item in &cfg.dock.items {
        let exe_key = exe_key_for(&item.path);
        let running_path = running
            .iter()
            .find(|(n, _)| !exe_key.is_empty() && *n == exe_key)
            .map(|(_, p)| p.clone());
        let mut source = icon_source_for(item);
        // App execution aliases (e.g. wt.exe) have no icon; prefer the live process.
        if source
            .as_deref()
            .map_or(true, |s| s.to_ascii_lowercase().contains(r"\windowsapps\"))
        {
            source = running_path.clone().or(source);
        }
        let icon = load_icon(&mut state.icons, source.as_deref(), icon_px);
        items.push(Item {
            name: item.name.clone(),
            launch: item.path.clone(),
            args: item.args.clone(),
            running: running_path.is_some(),
            exe_key,
            icon,
        });
    }
    let pinned = items.len();
    if cfg.dock.show_running {
        for (exe, path) in &running {
            if items.iter().any(|i| i.exe_key == *exe) {
                continue;
            }
            let icon = load_icon(&mut state.icons, Some(path), icon_px);
            items.push(Item {
                name: os::app_display_name(path),
                launch: path.clone(),
                args: None,
                exe_key: exe.clone(),
                running: true,
                icon,
            });
        }
    }
    state.separator = (pinned > 0 && items.len() > pinned).then_some(pinned);
    state.scales.resize(items.len(), 1.0);
    state.items = items;
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

struct Metrics {
    base: f32,
    pad: i32,
    gap: i32,
    dot: i32,
    sep: i32,
    mag: f32,
}

fn metrics() -> Metrics {
    let cfg = config::current();
    Metrics {
        base: dpi(cfg.dock.icon_size) as f32,
        pad: dpi(8),
        gap: dpi(6),
        dot: dpi(7),
        sep: dpi(14),
        mag: cfg.dock.magnification,
    }
}

/// Icon rectangles (client coords) for given scales, plus the shelf rect.
fn layout(state: &State, scales: &[f32], m: &Metrics) -> (Vec<RECT>, RECT) {
    let n = scales.len();
    let widths: Vec<i32> = scales.iter().map(|s| (m.base * s).round() as i32).collect();
    let sep = if state.separator.is_some() { m.sep } else { 0 };
    let content = widths.iter().sum::<i32>() + m.gap * (n.saturating_sub(1) as i32) + sep;
    let total = content + 2 * m.pad;
    let tallest = widths
        .iter()
        .copied()
        .max()
        .unwrap_or(m.base as i32)
        .max(m.base as i32);
    let shelf_h = tallest + 2 * m.pad + m.dot;
    let left = (state.win_w - total) / 2;
    let shelf = RECT {
        left,
        top: state.win_h - shelf_h,
        right: left + total,
        bottom: state.win_h,
    };
    let mut x = left + m.pad;
    let mut rects = Vec::with_capacity(n);
    for (i, w) in widths.iter().enumerate() {
        if Some(i) == state.separator {
            x += sep;
        }
        let bottom = state.win_h - m.pad - m.dot;
        rects.push(RECT {
            left: x,
            top: bottom - w,
            right: x + w,
            bottom,
        });
        x += w + m.gap;
    }
    (rects, shelf)
}

/// Target magnification per icon for the current mouse position.
fn target_scales(state: &State, m: &Metrics) -> Vec<f32> {
    let n = state.items.len();
    let Some(mx) = state.hover_x else {
        return vec![1.0; n];
    };
    // Distances are measured on the un-magnified layout to avoid feedback.
    let (rest, _) = layout(state, &vec![1.0; n], m);
    let range = m.base * 2.5;
    rest.iter()
        .map(|r| {
            let center = (r.left + r.right) as f32 / 2.0;
            let d = ((mx as f32 - center).abs() / range).min(1.0);
            let falloff = (1.0 + (std::f32::consts::PI * d).cos()) / 2.0;
            1.0 + (m.mag - 1.0) * falloff
        })
        .collect()
}

fn update_region(state: &mut State, shelf: RECT) {
    if state.last_shelf.is_some_and(|s| appbar::same(&s, &shelf)) {
        return;
    }
    state.last_shelf = Some(shelf);
    let r = dpi(18);
    unsafe {
        let rgn = CreateRoundRectRgn(
            shelf.left,
            shelf.top,
            shelf.right + 1,
            shelf.bottom + 1,
            r,
            r,
        );
        // The system owns the region after this call.
        SetWindowRgn(hwnd(), rgn, 1);
    }
}

/// Resizes and places the dock window at the bottom center of the primary monitor.
fn place(state: &mut State) {
    let h = hwnd();
    let cfg = config::current();
    let m = metrics();
    let n = state.items.len().max(1) as f32;
    let extra = (m.mag - 1.0) * m.base * 3.0;
    state.win_w =
        (n * m.base + (n - 1.0) * m.gap as f32 + 2.0 * m.pad as f32 + m.sep as f32 + extra).ceil()
            as i32;
    state.win_h = (m.base * m.mag).ceil() as i32 + 2 * m.pad + m.dot;
    let rest_h = m.base as i32 + 2 * m.pad + m.dot;
    let margin = dpi(cfg.dock.margin_bottom);

    let bottom = if cfg.dock.reserve_space {
        if !state.appbar {
            appbar::register(h);
            state.appbar = true;
        }
        appbar::reserve(h, Edge::Bottom, rest_h + margin).bottom
    } else {
        if state.appbar {
            appbar::remove(h);
            state.appbar = false;
        }
        os::work_area().bottom
    };
    let screen = os::work_area();
    let x = screen.left + (os::rect_w(&screen) - state.win_w) / 2;
    let y = bottom - margin - state.win_h;
    state.last_shelf = None;
    unsafe {
        SetWindowPos(
            h,
            HWND_TOPMOST,
            x,
            y,
            state.win_w,
            state.win_h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
    let scales = state.scales.clone();
    let (_, shelf) = layout(state, &scales, &m);
    update_region(state, shelf);
    unsafe { InvalidateRect(h, std::ptr::null(), 0) };
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

pub fn create() {
    let class = super::register_class(CLASS, Some(wndproc));
    let h = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class.as_ptr(),
            os::wide("AquaShell Dock").as_ptr(),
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
        log::error!("could not create the dock window");
        return;
    }
    HWND_.with(|s| s.set(h));
    apply_config();
}

/// Rebuilds items and placement from the current configuration.
pub fn apply_config() {
    let h = hwnd();
    if h.is_null() {
        return;
    }
    let enabled = config::current().dock.enabled;
    let _ = STATE.with(|s| {
        s.try_borrow_mut().map(|mut st| {
            st.enabled = enabled;
            // Icon size may have changed: drop the cache.
            free_icons(&mut st);
            rebuild(&mut st);
            if enabled {
                place(&mut st);
            } else {
                hide(&mut st);
            }
        })
    });
}

fn hide(state: &mut State) {
    if state.appbar {
        appbar::remove(hwnd());
        state.appbar = false;
    }
    unsafe { ShowWindow(hwnd(), SW_HIDE) };
}

pub fn toggle() {
    let _ = STATE.with(|s| {
        s.try_borrow_mut().map(|mut st| {
            st.enabled = !st.enabled;
            if st.enabled {
                rebuild(&mut st);
                place(&mut st);
            } else {
                hide(&mut st);
            }
        })
    });
}

pub fn is_enabled() -> bool {
    STATE.with(|s| s.try_borrow().map(|s| s.enabled).unwrap_or(false))
}

/// Debounced refresh after window changes (cheap to call very often).
pub fn schedule_refresh() {
    let h = hwnd();
    if !h.is_null() {
        unsafe { SetTimer(h, TIMER_REFRESH, 150, None) };
    }
}

/// Re-runs placement (display or work-area changes).
pub fn reposition() {
    let _ = STATE.with(|s| {
        s.try_borrow_mut().map(|mut st| {
            if st.enabled && !st.fullscreen {
                place(&mut st);
            }
        })
    });
}

/// Explorer restarted and forgot our app bar: register again.
pub fn on_shell_restart() {
    let _ = STATE.with(|s| {
        s.try_borrow_mut().map(|mut st| {
            st.appbar = false;
            st.fullscreen = false;
            if st.enabled {
                place(&mut st);
            }
        })
    });
}

/// Steps out of the way while a fullscreen app (game, video) is in front.
pub fn set_fullscreen(fullscreen: bool) {
    let changed = STATE.with(|s| {
        s.try_borrow_mut()
            .map(|mut st| std::mem::replace(&mut st.fullscreen, fullscreen) != fullscreen)
            .unwrap_or(false)
    });
    if !changed {
        return;
    }
    if fullscreen {
        unsafe { ShowWindow(hwnd(), SW_HIDE) };
    } else {
        reposition();
    }
}

fn free_icons(state: &mut State) {
    for (_, (h, owned)) in state.icons.drain() {
        if owned {
            unsafe { DestroyIcon(h as HICON) };
        }
    }
}

pub fn destroy() {
    let h = hwnd();
    if h.is_null() {
        return;
    }
    STATE.with(|s| {
        if let Ok(mut st) = s.try_borrow_mut() {
            hide(&mut st);
            st.items.clear();
            free_icons(&mut st);
        }
    });
    unsafe {
        KillTimer(h, TIMER_ANIM);
        KillTimer(h, TIMER_REFRESH);
        DestroyWindow(h);
    }
    HWND_.with(|s| s.set(std::ptr::null_mut()));
}

// ---------------------------------------------------------------------------
// Behaviour
// ---------------------------------------------------------------------------

fn start_animation() {
    unsafe { SetTimer(hwnd(), TIMER_ANIM, 16, None) };
}

fn animate_step() {
    let busy = STATE.with(|s| {
        let Ok(mut st) = s.try_borrow_mut() else {
            return true;
        };
        let m = metrics();
        let targets = target_scales(&st, &m);
        let mut moving = false;
        for (cur, tgt) in st.scales.iter_mut().zip(targets.iter()) {
            let diff = tgt - *cur;
            if diff.abs() > 0.005 {
                *cur += diff * 0.3;
                moving = true;
            } else {
                *cur = *tgt;
            }
        }
        let pulsing = matches!(&st.pulse, Some((_, t)) if t.elapsed() < LAUNCH_PULSE);
        if !pulsing {
            st.pulse = None;
        }
        let scales = st.scales.clone();
        let (_, shelf) = layout(&st, &scales, &m);
        update_region(&mut st, shelf);
        moving || pulsing
    });
    unsafe { InvalidateRect(hwnd(), std::ptr::null(), 0) };
    if !busy {
        unsafe { KillTimer(hwnd(), TIMER_ANIM) };
    }
}

fn hit_test(x: i32, y: i32) -> Option<usize> {
    STATE.with(|s| {
        let st = s.try_borrow().ok()?;
        let m = metrics();
        let (rects, _) = layout(&st, &st.scales, &m);
        rects.iter().position(|r| {
            x >= r.left - m.gap / 2 && x < r.right + m.gap / 2 && y >= r.top - m.pad && y < st.win_h
        })
    })
}

enum Activation {
    Focus(Vec<isize>),
    Launch(String, Option<String>, String),
}

fn activation_for(index: usize, new_instance: bool) -> Option<Activation> {
    STATE.with(|s| {
        let st = s.try_borrow().ok()?;
        let item = st.items.get(index)?;
        let windows: Vec<isize> = if item.exe_key.is_empty() {
            Vec::new()
        } else {
            crate::wm::windows_of(&item.exe_key)
                .iter()
                .map(|w| w.hwnd)
                .collect()
        };
        Some(if windows.is_empty() || new_instance {
            Activation::Launch(item.launch.clone(), item.args.clone(), item.name.clone())
        } else {
            Activation::Focus(windows)
        })
    })
}

fn activate(index: usize, new_instance: bool) {
    match activation_for(index, new_instance) {
        Some(Activation::Focus(windows)) => {
            // Cycle through the app's windows if it is already focused.
            let fg = crate::wm::foreground().map(|w| w.hwnd);
            let target = if windows.len() > 1 && fg == Some(windows[0]) {
                *windows.last().unwrap()
            } else {
                windows[0]
            };
            let h = target as HWND;
            unsafe {
                if IsIconic(h) != 0 {
                    ShowWindowAsync(h, SW_RESTORE);
                }
                SetForegroundWindow(h);
            }
        }
        Some(Activation::Launch(target, args, name)) => {
            log::info!("launching {name} ({target})");
            if os::shell_open(&target, args.as_deref()) {
                let _ = STATE.with(|s| {
                    s.try_borrow_mut()
                        .map(|mut st| st.pulse = Some((target, Instant::now())))
                });
                start_animation();
            } else {
                super::topbar::show_status(format!("Could not open {name}"));
            }
        }
        None => {}
    }
}

fn close_all(index: usize) {
    let key = STATE.with(|s| {
        s.try_borrow()
            .ok()
            .and_then(|st| st.items.get(index).map(|i| i.exe_key.clone()))
    });
    if let Some(key) = key.filter(|k| !k.is_empty()) {
        for w in crate::wm::windows_of(&key) {
            let _ = crate::wm::actions::perform(crate::wm::actions::WmAction::Close, w.handle());
        }
    }
}

fn context_menu(h: HWND, index: usize, x: i32, y: i32) {
    let running = STATE
        .with(|s| {
            s.try_borrow()
                .ok()
                .and_then(|st| st.items.get(index).map(|i| i.running))
        })
        .unwrap_or(false);
    let entries = [
        MenuEntry::item(1, "Open"),
        MenuEntry::item(2, "New Window"),
        MenuEntry::Separator,
        MenuEntry::enabled(3, "Close All Windows", running),
    ];
    let mut pt = POINT { x, y };
    unsafe { ClientToScreen(h, &mut pt) };
    match menu::popup(&entries, pt.x, pt.y, true) {
        Some(1) => activate(index, false),
        Some(2) => activate(index, true),
        Some(3) => close_all(index),
        _ => {}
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
    let buf = BackBuffer::new(hdc, client.right, client.bottom);
    let dc = buf.dc;
    let pal = palette();
    let m = metrics();
    STATE.with(|s| {
        let Ok(st) = s.try_borrow() else { return };
        fill(dc, &client, pal.dock_bg);
        let (rects, shelf) = layout(&st, &st.scales, &m);
        round_rect(
            dc,
            &RECT {
                right: shelf.right - 1,
                bottom: shelf.bottom - 1,
                ..shelf
            },
            dpi(18),
            pal.dock_bg,
            Some(pal.dock_border),
        );
        let blink_on = st
            .pulse
            .as_ref()
            .is_some_and(|(_, t)| (t.elapsed().as_millis() / 300) % 2 == 0);
        for (i, (item, r)) in st.items.iter().zip(rects.iter()).enumerate() {
            unsafe {
                DrawIconEx(
                    dc,
                    r.left,
                    r.top,
                    item.icon,
                    r.right - r.left,
                    r.bottom - r.top,
                    0,
                    std::ptr::null_mut(),
                    DI_NORMAL,
                );
            }
            let launching = st.pulse.as_ref().is_some_and(|(t, _)| *t == item.launch);
            if item.running || launching {
                let color = if launching && !item.running {
                    if blink_on {
                        pal.accent
                    } else {
                        pal.dock_bg
                    }
                } else {
                    pal.bar_fg
                };
                let cx = (r.left + r.right) / 2;
                let cy = r.bottom + m.dot / 2 + dpi(1);
                let rad = dpi(2).max(2);
                unsafe {
                    let brush = CreateSolidBrush(color);
                    let ob = SelectObject(dc, brush as HGDIOBJ);
                    let op = SelectObject(dc, GetStockObject(NULL_PEN));
                    Ellipse(dc, cx - rad, cy - rad, cx + rad + 1, cy + rad + 1);
                    SelectObject(dc, ob);
                    SelectObject(dc, op);
                    DeleteObject(brush as HGDIOBJ);
                }
            }
            if Some(i + 1) == st.separator {
                let x = r.right + m.gap / 2 + m.sep / 2;
                let line = RECT {
                    left: x,
                    top: shelf.top + m.pad + dpi(4),
                    right: x + 1,
                    bottom: shelf.bottom - m.pad,
                };
                fill(dc, &line, pal.dock_border);
            }
        }
    });
    buf.present(hdc);
    unsafe { EndPaint(h, &ps) };
}

fn on_mouse_move(h: HWND, lparam: LPARAM) {
    let (x, _) = point_from_lparam(lparam);
    let need_track = STATE.with(|s| {
        let Ok(mut st) = s.try_borrow_mut() else {
            return false;
        };
        st.hover_x = Some(x);
        !std::mem::replace(&mut st.tracking, true)
    });
    if need_track {
        let mut tme = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: h,
            dwHoverTime: 0,
        };
        unsafe { TrackMouseEvent(&mut tme) };
    }
    start_animation();
}

fn on_mouse_leave() {
    let _ = STATE.with(|s| {
        s.try_borrow_mut().map(|mut st| {
            st.hover_x = None;
            st.tracking = false;
        })
    });
    start_animation();
}

fn on_refresh(h: HWND) {
    unsafe { KillTimer(h, TIMER_REFRESH) };
    let _ = STATE.with(|s| {
        s.try_borrow_mut().map(|mut st| {
            if !st.enabled {
                return;
            }
            let before = st.items.len();
            rebuild(&mut st);
            if st.items.len() != before && !st.fullscreen {
                place(&mut st);
            } else {
                unsafe { InvalidateRect(h, std::ptr::null(), 0) };
            }
        })
    });
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::safety::guard("dock", None, || match msg {
        WM_PAINT => {
            paint(h);
            Some(0)
        }
        WM_ERASEBKGND => Some(1),
        WM_MOUSEACTIVATE => Some(MA_NOACTIVATE as LRESULT),
        WM_MOUSEMOVE => {
            on_mouse_move(h, lparam);
            Some(0)
        }
        WM_MOUSELEAVE => {
            on_mouse_leave();
            Some(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = point_from_lparam(lparam);
            if let Some(i) = hit_test(x, y) {
                activate(i, false);
            }
            Some(0)
        }
        WM_RBUTTONUP => {
            let (x, y) = point_from_lparam(lparam);
            if let Some(i) = hit_test(x, y) {
                context_menu(h, i, x, y);
            }
            Some(0)
        }
        WM_TIMER if wparam == TIMER_ANIM => {
            animate_step();
            Some(0)
        }
        WM_TIMER if wparam == TIMER_REFRESH => {
            on_refresh(h);
            Some(0)
        }
        WM_APPBAR => {
            if wparam == appbar::ABN_FULLSCREENAPP {
                set_fullscreen(lparam != 0);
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
    fn exe_keys() {
        assert_eq!(exe_key_for("explorer.exe"), "explorer.exe");
        assert_eq!(exe_key_for(r"C:\Apps\Code.exe"), "code.exe");
        assert_eq!(exe_key_for("wt.exe"), "windowsterminal.exe");
        assert_eq!(exe_key_for("ms-settings:"), "systemsettings.exe");
        assert_eq!(exe_key_for("https://example.com"), "");
        assert_eq!(exe_key_for("notepad"), "notepad.exe");
    }
}
