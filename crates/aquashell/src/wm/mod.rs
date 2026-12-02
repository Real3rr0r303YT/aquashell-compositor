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

//! Window management engine: tracks top-level windows via WinEvent hooks.
//!
//! All state lives on the UI thread. Hooks are registered with
//! `WINEVENT_OUTOFCONTEXT`, so callbacks are delivered through our own
//! message loop and never run inside other processes.

pub mod actions;
pub mod filter;
pub mod rules;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetForegroundWindow,
};

use crate::config;
use crate::os;

// WinEvent constants (winuser.h).
const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
const EVENT_SYSTEM_MOVESIZESTART: u32 = 0x000A;
const EVENT_SYSTEM_MOVESIZEEND: u32 = 0x000B;
const EVENT_SYSTEM_MINIMIZESTART: u32 = 0x0016;
const EVENT_SYSTEM_MINIMIZEEND: u32 = 0x0017;
const EVENT_OBJECT_DESTROY: u32 = 0x8001;
const EVENT_OBJECT_SHOW: u32 = 0x8002;
const EVENT_OBJECT_HIDE: u32 = 0x8003;
const EVENT_OBJECT_NAMECHANGE: u32 = 0x800C;
const EVENT_OBJECT_CLOAKED: u32 = 0x8017;
const EVENT_OBJECT_UNCLOAKED: u32 = 0x8018;
const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;
const WINEVENT_SKIPOWNPROCESS: u32 = 0x0002;
const OBJID_WINDOW: i32 = 0;
const CHILDID_SELF: i32 = 0;

/// A managed top-level window.
#[derive(Debug, Clone)]
pub struct WinInfo {
    pub hwnd: isize,
    pub title: String,
    pub class: String,
    pub pid: u32,
    /// Full executable path, `None` for elevated / protected processes.
    pub exe_path: Option<String>,
    /// Lower-case executable file name, e.g. `code.exe`.
    pub exe_name: String,
}

impl WinInfo {
    pub fn handle(&self) -> HWND {
        self.hwnd as HWND
    }

    pub fn app_name(&self) -> String {
        match &self.exe_path {
            Some(p) => os::app_display_name(p),
            None => os::app_display_name(&self.exe_name),
        }
    }
}

#[derive(Default)]
struct Registry {
    windows: HashMap<isize, WinInfo>,
    /// Most-recently-focused first.
    mru: Vec<isize>,
    foreground: isize,
    /// Windows whose corner preference we changed (reset on exit).
    styled: HashSet<isize>,
    /// Window that currently carries our active border color.
    bordered: isize,
    hooks: Vec<isize>,
}

thread_local! {
    static REG: RefCell<Registry> = RefCell::new(Registry::default());
    static SCANNING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

unsafe extern "system" fn find_uwp_child(child: HWND, lparam: LPARAM) -> i32 {
    let state = &mut *(lparam as *mut (u32, u32));
    let pid = os::window_pid(child);
    if pid != state.0 && pid != 0 {
        state.1 = pid;
        return 0;
    }
    1
}

/// UWP apps live inside an `ApplicationFrameHost.exe` frame; find the real app process.
fn resolve_pid(hwnd: HWND, class: &str, pid: u32) -> u32 {
    if class != "ApplicationFrameWindow" {
        return pid;
    }
    let mut state: (u32, u32) = (pid, 0);
    unsafe { EnumChildWindows(hwnd, Some(find_uwp_child), &mut state as *mut _ as LPARAM) };
    if state.1 != 0 {
        state.1
    } else {
        pid
    }
}

/// Builds a `WinInfo` if the window is manageable, applying all safety filters.
fn inspect(hwnd: HWND) -> Option<WinInfo> {
    if hwnd.is_null() || !filter::looks_like_app_window(hwnd) {
        return None;
    }
    let title = os::window_title(hwnd);
    if title.trim().is_empty() {
        return None;
    }
    let class = os::window_class(hwnd);
    let raw_pid = os::window_pid(hwnd);
    if raw_pid == std::process::id() {
        return None;
    }
    let pid = resolve_pid(hwnd, &class, raw_pid);
    let exe_path = os::process_path(pid);
    let exe_name = exe_path
        .as_deref()
        .map(|p| os::file_name(p).to_ascii_lowercase())
        .unwrap_or_default();
    if filter::is_system_window(&class, &exe_name) {
        return None;
    }
    let cfg = config::current();
    if filter::is_user_ignored(&cfg.ignore, &class, &exe_name, &title)
        || rules::is_ignored(&exe_name, &class, &title)
    {
        return None;
    }
    Some(WinInfo {
        hwnd: hwnd as isize,
        title,
        class,
        pid,
        exe_path,
        exe_name,
    })
}

fn style_window(reg: &mut Registry, hwnd: HWND, info: &WinInfo) {
    let cfg = config::current();
    let wanted = rules::corners(&info.exe_name, &info.class, &info.title)
        .unwrap_or_else(|| cfg.windows.corner_preference.clone());
    let pref = crate::dwm::corner_from_str(&wanted);
    if pref != 0 && crate::dwm::set_corner_preference(hwnd, pref) {
        reg.styled.insert(hwnd as isize);
    }
}

/// Adds a window if it is manageable. Returns `true` if it was new.
fn track(hwnd: HWND) -> bool {
    let key = hwnd as isize;
    if REG.with(|r| r.borrow().windows.contains_key(&key)) {
        return false;
    }
    let Some(info) = inspect(hwnd) else {
        return false;
    };
    log::debug!(
        "window added: {:?} [{}] {}",
        info.title,
        info.class,
        info.exe_name
    );
    REG.with(|r| {
        let mut reg = r.borrow_mut();
        style_window(&mut reg, hwnd, &info);
        reg.mru.push(key);
        reg.windows.insert(key, info.clone());
    });
    if !SCANNING.with(|s| s.get()) {
        rules::on_new_window(&info);
    }
    true
}

fn untrack(hwnd: HWND) -> bool {
    let key = hwnd as isize;
    REG.with(|r| {
        let mut reg = r.borrow_mut();
        let removed = reg.windows.remove(&key);
        if let Some(info) = &removed {
            log::debug!("window removed: {:?}", info.title);
            reg.mru.retain(|h| *h != key);
            reg.styled.remove(&key);
            if reg.foreground == key {
                reg.foreground = 0;
            }
            if reg.bordered == key {
                reg.bordered = 0;
            }
        }
        removed.is_some()
    })
}

unsafe extern "system" fn enum_proc(hwnd: HWND, _lparam: LPARAM) -> i32 {
    crate::safety::guard("enum windows", (), || {
        track(hwnd);
    });
    1
}

/// Scans all existing windows. Call once at startup (and after config reloads).
pub fn scan() {
    // Rules only apply to windows that appear later, not to existing ones.
    SCANNING.with(|s| s.set(true));
    unsafe { EnumWindows(Some(enum_proc), 0) };
    SCANNING.with(|s| s.set(false));
    set_foreground(unsafe { GetForegroundWindow() });
    log::info!(
        "tracking {} windows",
        REG.with(|r| r.borrow().windows.len())
    );
}

/// Forgets every window and rescans (used after ignore rules change).
pub fn rescan() {
    reset_styles();
    REG.with(|r| {
        let mut reg = r.borrow_mut();
        reg.windows.clear();
        reg.mru.clear();
        reg.foreground = 0;
    });
    scan();
}

fn set_foreground(hwnd: HWND) {
    track(hwnd);
    let key = hwnd as isize;
    let cfg = config::current();
    let border = config::parse_color(&cfg.windows.active_border_color);
    REG.with(|r| {
        let mut reg = r.borrow_mut();
        if !reg.windows.contains_key(&key) {
            // Desktop, shell surfaces or ignored windows: show no app.
            reg.foreground = 0;
            return;
        }
        reg.foreground = key;
        reg.mru.retain(|h| *h != key);
        reg.mru.insert(0, key);
        if let Some(color) = border {
            if reg.bordered != 0 && reg.bordered != key {
                crate::dwm::set_border_color(reg.bordered as HWND, crate::dwm::COLOR_DEFAULT);
            }
            if crate::dwm::set_border_color(hwnd, color) {
                reg.bordered = key;
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Hooks
// ---------------------------------------------------------------------------

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if hwnd.is_null() || id_object != OBJID_WINDOW || id_child != CHILDID_SELF {
        return;
    }
    crate::safety::guard("win event", (), || on_event(event, hwnd));
}

fn on_event(event: u32, hwnd: HWND) {
    match event {
        EVENT_SYSTEM_FOREGROUND => {
            set_foreground(hwnd);
            crate::ui::topbar::invalidate();
            crate::ui::dock::schedule_refresh();
        }
        EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED | EVENT_SYSTEM_MINIMIZEEND => {
            if track(hwnd) {
                crate::ui::dock::schedule_refresh();
            }
        }
        EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED => {
            if untrack(hwnd) {
                crate::ui::topbar::invalidate();
                crate::ui::dock::schedule_refresh();
            }
        }
        EVENT_OBJECT_NAMECHANGE => {
            let key = hwnd as isize;
            let is_fg = REG.with(|r| {
                let mut reg = r.borrow_mut();
                let fg = reg.foreground == key;
                if let Some(w) = reg.windows.get_mut(&key) {
                    w.title = os::window_title(hwnd);
                }
                fg
            });
            if is_fg {
                crate::ui::topbar::invalidate();
            } else if track(hwnd) {
                // Some apps get their first title after being shown.
                crate::ui::dock::schedule_refresh();
            }
        }
        EVENT_SYSTEM_MOVESIZESTART => {
            log::trace!("move/resize started: {:?}", os::window_title(hwnd))
        }
        EVENT_SYSTEM_MOVESIZEEND => {
            let rc = crate::dwm::frame_bounds(hwnd);
            if let Some(rc) = rc {
                log::debug!(
                    "window moved/resized: {:?} -> {}x{} at {},{}",
                    os::window_title(hwnd),
                    rc.right - rc.left,
                    rc.bottom - rc.top,
                    rc.left,
                    rc.top
                );
            }
        }
        EVENT_SYSTEM_MINIMIZESTART => crate::ui::dock::schedule_refresh(),
        _ => {}
    }
}

/// Registers the WinEvent hooks. Narrow ranges keep the event volume low
/// (no EVENT_OBJECT_LOCATIONCHANGE, which fires for every mouse move).
pub fn install_hooks() {
    let ranges = [
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
        (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
        (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
        (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
    ];
    let mut hooks = Vec::new();
    for (min, max) in ranges {
        let h = unsafe {
            SetWinEventHook(
                min,
                max,
                std::ptr::null_mut(),
                Some(win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if h.is_null() {
            log::error!("SetWinEventHook({min:#x}..{max:#x}) failed");
        } else {
            hooks.push(h as isize);
        }
    }
    log::info!("installed {} window event hooks", hooks.len());
    REG.with(|r| r.borrow_mut().hooks = hooks);
}

pub fn uninstall_hooks() {
    let hooks = REG.with(|r| std::mem::take(&mut r.borrow_mut().hooks));
    for h in &hooks {
        unsafe { UnhookWinEvent(*h as HWINEVENTHOOK) };
    }
    log::info!("removed {} window event hooks", hooks.len());
}

/// Undo all DWM styling we applied (on exit or before re-styling).
pub fn reset_styles() {
    REG.with(|r| {
        let mut reg = r.borrow_mut();
        for h in reg.styled.drain() {
            crate::dwm::set_corner_preference(h as HWND, 0);
        }
        if reg.bordered != 0 {
            crate::dwm::set_border_color(reg.bordered as HWND, crate::dwm::COLOR_DEFAULT);
            reg.bordered = 0;
        }
    });
}

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

/// A UWP frame is often shown before the app's own window is attached to
/// it, so it was first seen as "ApplicationFrameHost". Retry those until
/// the real app process is known.
fn resolve_frames() {
    let changed = REG.with(|r| {
        let Ok(mut reg) = r.try_borrow_mut() else {
            return false;
        };
        let mut changed = false;
        for (key, w) in reg.windows.iter_mut() {
            if w.class != "ApplicationFrameWindow" || w.exe_name != "applicationframehost.exe" {
                continue;
            }
            let pid = resolve_pid(*key as HWND, &w.class, w.pid);
            if pid == w.pid {
                continue;
            }
            let Some(path) = os::process_path(pid) else {
                continue;
            };
            w.pid = pid;
            w.exe_name = os::file_name(&path).to_ascii_lowercase();
            w.exe_path = Some(path);
            changed = true;
        }
        changed
    });
    if changed {
        crate::ui::dock::schedule_refresh();
        crate::ui::topbar::invalidate();
    }
}

/// All managed windows, most recently focused first.
pub fn windows() -> Vec<WinInfo> {
    resolve_frames();
    REG.with(|r| {
        let reg = r.borrow();
        reg.mru
            .iter()
            .filter_map(|h| reg.windows.get(h).cloned())
            .collect()
    })
}

/// The focused managed window, if any.
pub fn foreground() -> Option<WinInfo> {
    resolve_frames();
    REG.with(|r| {
        let reg = r.borrow();
        reg.windows.get(&reg.foreground).cloned()
    })
}

/// Managed windows belonging to an executable (lower-case file name), MRU first.
pub fn windows_of(exe_name: &str) -> Vec<WinInfo> {
    windows()
        .into_iter()
        .filter(|w| w.exe_name == exe_name)
        .collect()
}

/// Distinct running applications as `(exe_name, exe_path)`, MRU first.
/// (The dock now tracks AUMIDs itself; kept as a public query.)
#[allow(dead_code)]
pub fn running_apps() -> Vec<(String, String)> {
    let mut seen = HashSet::new();
    windows()
        .into_iter()
        .filter_map(|w| w.exe_path.clone().map(|p| (w.exe_name.clone(), p)))
        .filter(|(name, _)| seen.insert(name.clone()))
        .collect()
}
