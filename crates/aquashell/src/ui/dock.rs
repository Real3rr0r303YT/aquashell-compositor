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

//! The dock: pinned and running applications on a liquid-glass shelf with
//! hover magnification, docked to the bottom, left or right screen edge.
//!
//! The window is sized for the fully magnified state; its region (and with
//! it the blurred backdrop) follows the shelf and the hover label, so the
//! glass grows and shrinks smoothly with the icons.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, CombineRgn, CreateRoundRectRgn, DeleteObject, InvalidateRect, SetWindowRgn,
    HGDIOBJ, RGN_OR,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, IsIconic, KillTimer, SetForegroundWindow,
    SetTimer, SetWindowPos, ShowWindow, ShowWindowAsync, HWND_TOPMOST, MA_NOACTIVATE,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, WM_ERASEBKGND, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_TIMER, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::appbar::{self, Edge, WM_APPBAR};
use super::canvas::{Align, Canvas, Rgba};
use super::popover::{self, Entry as MenuEntry};
use super::{dpi, point_from_lparam, Font, HwndSlot};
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
    /// Icon source for `ui::icons` ("path:..." / "app:...").
    icon: String,
}

#[derive(Default)]
struct State {
    enabled: bool,
    items: Vec<Item>,
    scales: Vec<f32>,
    /// Mouse position along the dock's main axis.
    hover: Option<i32>,
    tracking: bool,
    /// Index of the first unpinned (running-only) item, if any.
    separator: Option<usize>,
    win_w: i32,
    win_h: i32,
    last_shape: Option<(RECT, Option<RECT>)>,
    pulse: Option<(String, Instant)>,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Bottom,
    Left,
    Right,
}

fn side() -> Side {
    match config::current().dock.position.as_str() {
        "left" => Side::Left,
        "right" => Side::Right,
        _ => Side::Bottom,
    }
}

// ---------------------------------------------------------------------------
// Items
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

fn icon_source_for(item: &DockItem, running_path: Option<&String>) -> String {
    if let Some(icon) = &item.icon {
        return format!("path:{icon}");
    }
    let lower = item.path.to_ascii_lowercase();
    if lower.starts_with("ms-settings:") {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
        return format!(r"path:{windir}\ImmersiveControlPanel\SystemSettings.exe");
    }
    // App execution aliases (e.g. wt.exe) have no icon of their own: use the
    // Start app with the same name, or the running process.
    let resolved = os::resolve_exe(&item.path);
    let is_alias = resolved
        .as_deref()
        .map_or(true, |s| s.to_ascii_lowercase().contains(r"\windowsapps\"));
    if is_alias {
        let apps = crate::apps::snapshot();
        if let Some(app) = apps
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(&item.name))
        {
            return app.icon_source();
        }
        if let Some(p) = running_path {
            return format!("path:{p}");
        }
    }
    format!("path:{}", resolved.unwrap_or_else(|| item.path.clone()))
}

/// Rebuilds the item list from the config and the running windows.
fn rebuild(state: &mut State) {
    let cfg = config::current();
    let running = crate::wm::running_apps();
    let mut items = Vec::new();
    for item in &cfg.dock.items {
        let exe_key = exe_key_for(&item.path);
        let running_path = running
            .iter()
            .find(|(n, _)| !exe_key.is_empty() && *n == exe_key)
            .map(|(_, p)| p.clone());
        items.push(Item {
            name: item.name.clone(),
            launch: item.path.clone(),
            args: item.args.clone(),
            running: running_path.is_some(),
            icon: icon_source_for(item, running_path.as_ref()),
            exe_key,
        });
    }
    let pinned = items.len();
    if cfg.dock.show_running {
        for (exe, path) in &running {
            if items.iter().any(|i| i.exe_key == *exe) {
                continue;
            }
            items.push(Item {
                name: os::app_display_name(path),
                launch: path.clone(),
                args: None,
                exe_key: exe.clone(),
                running: true,
                icon: format!("path:{path}"),
            });
        }
    }
    state.separator = (pinned > 0 && items.len() > pinned).then_some(pinned);
    state.scales.resize(items.len(), 1.0);
    state.items = items;
}

// ---------------------------------------------------------------------------
// Layout (computed along the dock's main axis, then mapped to the side)
// ---------------------------------------------------------------------------

struct Metrics {
    base: f32,
    pad: f32,
    gap: f32,
    dot: f32,
    sep: f32,
    mag: f32,
    label_h: f32,
    radius: f32,
}

fn metrics() -> Metrics {
    let cfg = config::current();
    let base = dpi(cfg.dock.icon_size) as f32;
    let pad = dpi(cfg.dock.padding) as f32;
    Metrics {
        base,
        pad,
        gap: dpi(cfg.dock.spacing) as f32,
        dot: dpi(7) as f32,
        sep: dpi(14) as f32,
        mag: cfg.dock.magnification,
        label_h: dpi(26) as f32,
        radius: if cfg.dock.radius >= 0 {
            dpi(cfg.dock.radius) as f32
        } else {
            (base + 2.0 * pad) * 0.42
        },
    }
}

/// A rect in (main axis, cross axis) coordinates: `v` grows away from the screen edge.
#[derive(Clone, Copy)]
struct Local {
    u: f32,
    v: f32,
    len_u: f32,
    len_v: f32,
}

fn to_window(state: &State, l: Local) -> (f32, f32, f32, f32) {
    let (w, h) = (state.win_w as f32, state.win_h as f32);
    match side() {
        Side::Bottom => (l.u, h - l.v - l.len_v, l.len_u, l.len_v),
        Side::Left => (l.v, l.u, l.len_v, l.len_u),
        Side::Right => (w - l.v - l.len_v, l.u, l.len_v, l.len_u),
    }
}

fn main_len(state: &State) -> f32 {
    if side() == Side::Bottom {
        state.win_w as f32
    } else {
        state.win_h as f32
    }
}

/// Icon rects (local) and the shelf rect (local) for the given scales.
fn layout(state: &State, scales: &[f32], m: &Metrics) -> (Vec<Local>, Local) {
    let n = scales.len();
    let sizes: Vec<f32> = scales.iter().map(|s| (m.base * s).round()).collect();
    let sep = if state.separator.is_some() {
        m.sep
    } else {
        0.0
    };
    let content = sizes.iter().sum::<f32>() + m.gap * n.saturating_sub(1) as f32 + sep;
    let total = content + 2.0 * m.pad;
    let tallest = sizes.iter().copied().fold(m.base, f32::max);
    let shelf_v = tallest + 2.0 * m.pad + m.dot;
    let start = ((main_len(state) - total) / 2.0).round();
    let shelf = Local {
        u: start,
        v: 0.0,
        len_u: total,
        len_v: shelf_v,
    };
    let mut u = start + m.pad;
    let mut rects = Vec::with_capacity(n);
    for (i, s) in sizes.iter().enumerate() {
        if Some(i) == state.separator {
            u += sep;
        }
        rects.push(Local {
            u,
            v: m.pad + m.dot,
            len_u: *s,
            len_v: *s,
        });
        u += s + m.gap;
    }
    (rects, shelf)
}

/// Target magnification per icon for the current mouse position.
fn target_scales(state: &State, m: &Metrics) -> Vec<f32> {
    let n = state.items.len();
    let Some(mouse) = state.hover else {
        return vec![1.0; n];
    };
    // Distances are measured on the un-magnified layout to avoid feedback.
    let (rest, _) = layout(state, &vec![1.0; n], m);
    let range = m.base * 2.5;
    rest.iter()
        .map(|r| {
            let center = r.u + r.len_u / 2.0;
            let d = ((mouse as f32 - center).abs() / range).min(1.0);
            let falloff = (1.0 + (std::f32::consts::PI * d).cos()) / 2.0;
            1.0 + (m.mag - 1.0) * falloff
        })
        .collect()
}

fn hovered_index(state: &State, m: &Metrics) -> Option<usize> {
    let mouse = state.hover? as f32;
    let (rects, _) = layout(state, &state.scales, m);
    rects
        .iter()
        .position(|r| mouse >= r.u - m.gap / 2.0 && mouse < r.u + r.len_u + m.gap / 2.0)
}

/// Label pill (local coords) beyond the hovered icon.
fn label_rect(state: &State, m: &Metrics, font: &Font) -> Option<(usize, Local)> {
    let i = hovered_index(state, m)?;
    let (rects, _) = layout(state, &state.scales, m);
    let r = rects[i];
    let (tw, _) = Canvas::measure(&state.items[i].name, font);
    let w = tw as f32 + dpi(22) as f32;
    let h = m.label_h;
    let v = r.v + r.len_v + dpi(8) as f32;
    Some(match side() {
        Side::Bottom => (
            i,
            Local {
                u: (r.u + r.len_u / 2.0 - w / 2.0).round(),
                v,
                len_u: w,
                len_v: h,
            },
        ),
        // Vertical docks: the label sits beside the icon, centered on it.
        _ => (
            i,
            Local {
                u: (r.u + r.len_u / 2.0 - h / 2.0).round(),
                v,
                len_u: h,
                len_v: w,
            },
        ),
    })
}

fn update_region(state: &mut State, shelf: Local, label: Option<Local>) {
    let m = metrics();
    let to_rect = |l: Local| {
        let (x, y, w, h) = to_window(state, l);
        RECT {
            left: x.round() as i32,
            top: y.round() as i32,
            right: (x + w).round() as i32,
            bottom: (y + h).round() as i32,
        }
    };
    let shelf_rc = to_rect(shelf);
    let label_rc = label.map(to_rect);
    let same = state.last_shape.is_some_and(|(s, l)| {
        appbar::same(&s, &shelf_rc)
            && match (l, label_rc) {
                (None, None) => true,
                (Some(a), Some(b)) => appbar::same(&a, &b),
                _ => false,
            }
    });
    if same {
        return;
    }
    state.last_shape = Some((shelf_rc, label_rc));
    unsafe {
        let d = (m.radius * 2.0) as i32;
        let rgn = CreateRoundRectRgn(
            shelf_rc.left,
            shelf_rc.top,
            shelf_rc.right + 1,
            shelf_rc.bottom + 1,
            d,
            d,
        );
        if let Some(l) = label_rc {
            let lh = (l.bottom - l.top).min(l.right - l.left);
            let extra = CreateRoundRectRgn(l.left, l.top, l.right + 1, l.bottom + 1, lh, lh);
            CombineRgn(rgn, rgn, extra, RGN_OR);
            DeleteObject(extra as HGDIOBJ);
        }
        // The system owns the region after this call.
        SetWindowRgn(hwnd(), rgn, 1);
    }
}

fn label_font() -> Font {
    Font::new(dpi(13), 500)
}

fn refresh_shape(state: &mut State) {
    let m = metrics();
    let scales = state.scales.clone();
    let (_, shelf) = layout(state, &scales, &m);
    let label = label_rect(state, &m, &label_font()).map(|(_, l)| l);
    update_region(state, shelf, label);
}

/// Resizes and places the dock window on its screen edge.
fn place(state: &mut State) {
    let h = hwnd();
    let cfg = config::current();
    let m = metrics();
    let s = side();
    let n = state.items.len().max(1) as f32;
    let extra = (m.mag - 1.0) * m.base * 3.0;
    let main = (n * m.base + (n - 1.0) * m.gap + 2.0 * m.pad + m.sep + extra).ceil() as i32;
    let cross_core = (m.base * m.mag).ceil() as i32 + 2 * m.pad as i32 + m.dot as i32;
    let cross = cross_core
        + dpi(8)
        + if s == Side::Bottom {
            m.label_h as i32
        } else {
            dpi(220)
        };
    let rest = m.base as i32 + 2 * m.pad as i32 + m.dot as i32;
    let margin = dpi(cfg.dock.margin);
    let edge = match s {
        Side::Bottom => Edge::Bottom,
        Side::Left => Edge::Left,
        Side::Right => Edge::Right,
    };
    let work = os::work_area();
    let reserved = if cfg.dock.reserve_space {
        if !state.appbar {
            appbar::register(h);
            state.appbar = true;
        }
        Some(appbar::reserve(h, edge, rest + margin))
    } else {
        if state.appbar {
            appbar::remove(h);
            state.appbar = false;
        }
        None
    };
    let (x, y, w, hgt) = match s {
        Side::Bottom => {
            let bottom = reserved.map_or(work.bottom, |r| r.bottom);
            (
                work.left + (os::rect_w(&work) - main) / 2,
                bottom - margin - cross,
                main,
                cross,
            )
        }
        Side::Left => {
            let left = reserved.map_or(work.left, |r| r.left);
            (
                left + margin,
                work.top + (os::rect_h(&work) - main) / 2,
                cross,
                main,
            )
        }
        Side::Right => {
            let right = reserved.map_or(work.right, |r| r.right);
            (
                right - margin - cross,
                work.top + (os::rect_h(&work) - main) / 2,
                cross,
                main,
            )
        }
    };
    state.win_w = w;
    state.win_h = hgt;
    state.last_shape = None;
    unsafe {
        SetWindowPos(
            h,
            HWND_TOPMOST,
            x,
            y,
            w,
            hgt,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
    super::apply_backdrop(h);
    refresh_shape(state);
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
            // The edge may have changed: start from a clean app bar state.
            if st.appbar {
                appbar::remove(h);
                st.appbar = false;
            }
            rebuild(&mut st);
            if enabled && !st.fullscreen {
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

/// Repaint only (e.g. icons finished loading).
pub fn invalidate() {
    let h = hwnd();
    if !h.is_null() {
        unsafe { InvalidateRect(h, std::ptr::null(), 0) };
    }
}

/// Re-runs placement (display, theme or work-area changes).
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

pub fn destroy() {
    let h = hwnd();
    if h.is_null() {
        return;
    }
    STATE.with(|s| {
        if let Ok(mut st) = s.try_borrow_mut() {
            hide(&mut st);
            st.items.clear();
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
        let animated = config::current().animations.enabled;
        let mut moving = false;
        for (cur, tgt) in st.scales.iter_mut().zip(targets.iter()) {
            let diff = tgt - *cur;
            if animated && diff.abs() > 0.005 {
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
        refresh_shape(&mut st);
        moving || pulsing
    });
    invalidate();
    if !busy {
        unsafe { KillTimer(hwnd(), TIMER_ANIM) };
    }
}

fn main_coord(x: i32, y: i32) -> i32 {
    if side() == Side::Bottom {
        x
    } else {
        y
    }
}

fn hit_test(x: i32, y: i32) -> Option<usize> {
    STATE.with(|s| {
        let st = s.try_borrow().ok()?;
        let m = metrics();
        let (rects, shelf) = layout(&st, &st.scales, &m);
        let (sx, sy, sw, sh) = to_window(&st, shelf);
        let (fx, fy) = (x as f32, y as f32);
        if fx < sx || fx >= sx + sw || fy < sy || fy >= sy + sh {
            return None;
        }
        let mc = main_coord(x, y) as f32;
        rects
            .iter()
            .position(|r| mc >= r.u - m.gap / 2.0 && mc < r.u + r.len_u + m.gap / 2.0)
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
                windows[windows.len() - 1]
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
    let (px, py, up) = match side() {
        Side::Bottom => (pt.x - dpi(20), pt.y - dpi(30), true),
        Side::Left => (pt.x + dpi(40), pt.y - dpi(20), false),
        Side::Right => (pt.x - dpi(240), pt.y - dpi(20), false),
    };
    match popover::popup(&entries, px, py, up) {
        Some(1) => activate(index, false),
        Some(2) => activate(index, true),
        Some(3) => close_all(index),
        _ => {}
    }
}

fn paint(h: HWND) {
    let theme = super::theme();
    let m = metrics();
    let font = label_font();
    let icon_px = (m.base * m.mag).ceil() as i32;
    super::paint_with(h, |c| {
        STATE.with(|s| {
            let Ok(st) = s.try_borrow() else { return };
            let (rects, shelf) = layout(&st, &st.scales, &m);
            let (sx, sy, sw, sh) = to_window(&st, shelf);
            c.glass_panel(sx, sy, sw, sh, m.radius, &theme.dock_glass());
            let blink_on = st
                .pulse
                .as_ref()
                .is_some_and(|(_, t)| (t.elapsed().as_millis() / 300) % 2 == 0);
            for (i, (item, r)) in st.items.iter().zip(rects.iter()).enumerate() {
                let (x, y, w, hh) = to_window(&st, *r);
                // Soft contact shadow under each icon.
                c.shadow_rrect(
                    x + w * 0.12,
                    y + hh * 0.18,
                    w * 0.76,
                    hh * 0.8,
                    w * 0.22,
                    w * 0.12,
                    theme.shadow.fade(0.5),
                );
                match super::icons::get(&item.icon, icon_px) {
                    Some(bmp) => c.blit_scaled(&bmp, x, y, w, hh, 1.0),
                    None => c.fill_rrect(
                        x + w * 0.08,
                        y + hh * 0.08,
                        w * 0.84,
                        hh * 0.84,
                        w * 0.22,
                        theme.hover,
                    ),
                }
                let launching = st.pulse.as_ref().is_some_and(|(t, _)| *t == item.launch);
                if item.running || launching {
                    let color = if launching && !item.running {
                        if blink_on {
                            theme.accent
                        } else {
                            Rgba::TRANSPARENT
                        }
                    } else {
                        theme.text.fade(0.85)
                    };
                    let d = dpi(4) as f32;
                    let dot = Local {
                        u: r.u + r.len_u / 2.0 - d / 2.0,
                        v: m.dot / 2.0 - d / 4.0,
                        len_u: d,
                        len_v: d,
                    };
                    let (dx, dy, dw, _) = to_window(&st, dot);
                    c.fill_circle(dx + dw / 2.0, dy + dw / 2.0, dw / 2.0, color);
                }
                if Some(i + 1) == st.separator {
                    let line = Local {
                        u: r.u + r.len_u + m.gap / 2.0 + m.sep / 2.0,
                        v: m.pad + m.dot / 2.0,
                        len_u: 1.0,
                        len_v: shelf.len_v - 2.0 * m.pad - m.dot / 2.0,
                    };
                    let (lx, ly, lw, lh) = to_window(&st, line);
                    c.fill_rrect(lx, ly, lw, lh, 0.0, theme.separator);
                }
            }
            if let Some((i, l)) = label_rect(&st, &m, &font) {
                let (lx, ly, lw, lh) = to_window(&st, l);
                let r = lw.min(lh) / 2.0;
                c.glass_panel(lx, ly, lw, lh, r, &theme.panel);
                c.text(
                    &st.items[i].name,
                    lx as i32,
                    ly as i32,
                    lw as i32,
                    lh as i32,
                    &font,
                    theme.text,
                    Align::Center,
                );
            }
        });
    });
}

fn on_mouse_move(h: HWND, lparam: LPARAM) {
    let (x, y) = point_from_lparam(lparam);
    let inside = hit_test(x, y).is_some();
    let need_track = STATE.with(|s| {
        let Ok(mut st) = s.try_borrow_mut() else {
            return false;
        };
        st.hover = inside.then_some(main_coord(x, y));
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
            st.hover = None;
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
