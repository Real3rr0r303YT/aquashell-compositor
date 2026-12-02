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

//! Hiding and - above all - reliably restoring the native Windows taskbar
//! on every monitor, without ever touching the Explorer process.
//!
//! Hiding:
//! - the original auto-hide state and every monitor's work area are saved
//!   to a marker file (`taskbar.hidden`) *before* anything changes;
//! - auto-hide is switched on (only if it was off) so the taskbars stop
//!   reserving screen space, then `Shell_TrayWnd` and every
//!   `Shell_SecondaryTrayWnd` are hidden;
//! - a small guard thread re-hides them the moment Explorer shows them again
//!   (WinEvent `EVENT_OBJECT_SHOW`) and checks every 1.5 s as a fallback.
//!   Explorer restarts and display changes are handled as well.
//!
//! Restoring puts back exactly what the marker recorded: auto-hide state,
//! visible taskbars, work areas. Everything here is thread-safe, never
//! panics on purpose and never sends blocking cross-process messages to
//! hidden windows, so it can run from the panic hook, the console handler,
//! the watchdog process and `aquashell --restore-taskbar`.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::Shell::{SHAppBarMessage, APPBARDATA};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetMessageW, GetWindowRect, IsWindowVisible, KillTimer,
    PostThreadMessageW, SetTimer, ShowWindowAsync, EVENT_OBJECT_SHOW, MSG, OBJID_WINDOW, SW_HIDE,
    SW_SHOWNA, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_QUIT, WM_TIMER,
};

use crate::monitors::{self, Rect};
use crate::os::wide;
use crate::workarea::{self, SavedWorkArea};

const ABM_GETSTATE: u32 = 0x0000_0004;
const ABM_SETSTATE: u32 = 0x0000_000A;
const ABS_AUTOHIDE: u32 = 0x1;

const PRIMARY_CLASS: &str = "Shell_TrayWnd";
const SECONDARY_CLASS: &str = "Shell_SecondaryTrayWnd";
const MARKER_VERSION: u32 = 2;
const GUARD_INTERVAL_MS: u32 = 1500;

static HIDDEN: AtomicBool = AtomicBool::new(false);
/// Set by the emergency restore: stay visible until the config is applied again.
static SUSPENDED: AtomicBool = AtomicBool::new(false);
static GUARD_RUNNING: AtomicBool = AtomicBool::new(false);
static GUARD_TID: AtomicU32 = AtomicU32::new(0);
/// In-process copy of the marker (the file may be unwritable).
static MEMORY: Mutex<Option<Marker>> = Mutex::new(None);

// ---------------------------------------------------------------------------
// Marker
// ---------------------------------------------------------------------------

/// Everything needed to undo hiding the taskbar, persisted as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    pub version: u32,
    /// Process that hid the taskbar (0 = unknown).
    pub pid: u32,
    /// `ABM_GETSTATE` before AquaShell changed anything.
    pub appbar_state: u32,
    /// `true` if AquaShell switched auto-hide on and must switch it off again.
    pub set_autohide: bool,
    /// Original work area of every monitor.
    #[serde(default)]
    pub work_areas: Vec<SavedWorkArea>,
}

impl Marker {
    pub fn to_text(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// Parses the current JSON format and the v0.2 format (a bare number:
    /// the original state, auto-hide always forced on).
    pub fn parse(text: &str) -> Option<Marker> {
        let t = text.trim().trim_start_matches('\u{feff}').trim();
        if let Ok(m) = serde_json::from_str::<Marker>(t) {
            return Some(m);
        }
        t.parse::<u32>().ok().map(|state| Marker {
            version: 1,
            pid: 0,
            appbar_state: state,
            set_autohide: true,
            work_areas: Vec::new(),
        })
    }
}

fn marker_path() -> PathBuf {
    crate::config::state_dir().join("taskbar.hidden")
}

fn read_marker() -> Option<Marker> {
    let text = std::fs::read_to_string(marker_path()).ok()?;
    let m = Marker::parse(&text);
    if m.is_none() {
        log::warn!("taskbar marker is unreadable - using safe defaults");
    }
    // An unreadable marker still means "AquaShell hid the taskbar".
    m.or(Some(Marker {
        version: 0,
        pid: 0,
        appbar_state: 0,
        set_autohide: true,
        work_areas: Vec::new(),
    }))
}

/// Writes the marker atomically (temp file + rename).
fn write_marker(m: &Marker) {
    let path = marker_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("tmp");
    let res = std::fs::write(&tmp, m.to_text()).and_then(|_| std::fs::rename(&tmp, &path));
    if let Err(e) = res {
        log::warn!("could not write the taskbar marker: {e}");
    }
}

fn memory_marker() -> Option<Marker> {
    // try_lock: the panic hook may run while this thread holds the lock.
    MEMORY.try_lock().ok().and_then(|m| m.clone())
}

fn set_memory_marker(m: Option<Marker>) {
    if let Ok(mut slot) = MEMORY.try_lock() {
        *slot = m;
    }
}

/// `true` if a previous run left the taskbar hidden.
pub fn has_stale_marker() -> bool {
    marker_path().exists()
}

/// Process id recorded in the marker file (`None` if there is no marker).
pub fn marker_pid() -> Option<u32> {
    read_marker().map(|m| m.pid)
}

// ---------------------------------------------------------------------------
// Taskbar windows
// ---------------------------------------------------------------------------

/// Primary and all secondary taskbar windows.
fn tray_windows() -> Vec<HWND> {
    let mut out = Vec::new();
    unsafe {
        let primary = FindWindowW(wide(PRIMARY_CLASS).as_ptr(), std::ptr::null());
        if !primary.is_null() {
            out.push(primary);
        }
        let class = wide(SECONDARY_CLASS);
        let mut prev: HWND = null_mut();
        loop {
            let h = FindWindowExW(null_mut(), prev, class.as_ptr(), std::ptr::null());
            if h.is_null() || out.len() > 32 {
                break;
            }
            out.push(h);
            prev = h;
        }
    }
    out
}

fn is_tray(hwnd: HWND) -> bool {
    let class = crate::os::window_class(hwnd);
    class == PRIMARY_CLASS || class == SECONDARY_CLASS
}

/// Screen rectangles of every taskbar (valid while hidden, too).
pub fn bar_rects() -> Vec<Rect> {
    tray_windows()
        .into_iter()
        .filter_map(|h| {
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            (unsafe { GetWindowRect(h, &mut rc) } != 0).then(|| Rect::from_win(&rc))
        })
        .filter(|r| !r.is_empty())
        .collect()
}

fn explorer_pid() -> u32 {
    let tray = unsafe { FindWindowW(wide(PRIMARY_CLASS).as_ptr(), std::ptr::null()) };
    if tray.is_null() {
        0
    } else {
        crate::os::window_pid(tray)
    }
}

fn appbar_data(lparam: isize) -> APPBARDATA {
    let mut abd: APPBARDATA = unsafe { std::mem::zeroed() };
    abd.cbSize = std::mem::size_of::<APPBARDATA>() as u32;
    abd.hWnd = unsafe { FindWindowW(wide(PRIMARY_CLASS).as_ptr(), std::ptr::null()) };
    abd.lParam = lparam as _;
    abd
}

fn get_state() -> u32 {
    let mut abd = appbar_data(0);
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) as u32 }
}

fn set_state(state: u32) {
    let mut abd = appbar_data(state as isize);
    unsafe { SHAppBarMessage(ABM_SETSTATE, &mut abd) };
}

/// `ShowWindowAsync`: never blocks on a busy Explorer.
fn show_all() {
    for tray in tray_windows() {
        unsafe { ShowWindowAsync(tray, SW_SHOWNA) };
    }
}

pub fn is_hidden() -> bool {
    HIDDEN.load(Ordering::SeqCst)
}

// ---------------------------------------------------------------------------
// Hide / restore
// ---------------------------------------------------------------------------

/// Applies `general.hide_taskbar` (startup and every config reload). This
/// also ends a suspension caused by the emergency restore.
pub fn apply(hide_taskbar: bool) {
    SUSPENDED.store(false, Ordering::SeqCst);
    if hide_taskbar {
        crate::safety::spawn_watchdog();
        hide();
    } else if is_hidden() {
        restore();
    }
}

/// Hides every taskbar. Safe to call repeatedly (Explorer restarts, display
/// changes): the saved original state is never overwritten while hidden.
pub fn hide() {
    if SUSPENDED.load(Ordering::SeqCst) {
        return;
    }
    monitors::ensure_dpi_aware();
    let marker = match memory_marker().or_else(read_marker) {
        Some(m) => m,
        None => {
            // First hide: remember the user's settings before touching them.
            let state = get_state();
            let m = Marker {
                version: MARKER_VERSION,
                pid: std::process::id(),
                appbar_state: state,
                set_autohide: state & ABS_AUTOHIDE == 0,
                work_areas: workarea::snapshot(),
            };
            write_marker(&m);
            m
        }
    };
    set_memory_marker(Some(marker.clone()));
    let first = !HIDDEN.swap(true, Ordering::SeqCst);
    if marker.set_autohide {
        // Auto-hide frees the reserved space; hiding removes the thin strip.
        set_state(marker.appbar_state | ABS_AUTOHIDE);
    }
    hide_windows();
    start_guard();
    if first {
        log::info!(
            "native taskbar hidden on {} display(s)",
            tray_windows().len()
        );
    }
}

/// Re-hides the taskbar windows (called after layout changes and by the guard).
pub fn hide_windows() {
    if !HIDDEN.load(Ordering::SeqCst) {
        return;
    }
    for tray in tray_windows() {
        unsafe {
            if IsWindowVisible(tray) != 0 {
                ShowWindowAsync(tray, SW_HIDE);
            }
        }
    }
}

/// Restores the taskbar if AquaShell (or a crashed previous run) hid it:
/// auto-hide state, visible taskbars on every monitor, original work areas.
/// Idempotent, thread-safe, never blocks on Explorer.
pub fn restore() {
    stop_guard();
    let was_hidden = HIDDEN.swap(false, Ordering::SeqCst);
    let marker = memory_marker().or_else(read_marker);
    if !was_hidden && marker.is_none() {
        return;
    }
    monitors::ensure_dpi_aware();
    if let Some(m) = &marker {
        if m.set_autohide {
            set_state(m.appbar_state);
        }
    }
    show_all();
    if let Some(m) = &marker {
        workarea::restore(&m.work_areas);
    }
    let _ = std::fs::remove_file(marker_path());
    set_memory_marker(None);
    log::info!("native taskbar restored");
}

/// `emergency-restore`: restore now and stay restored while AquaShell keeps
/// running, until the configuration is applied again.
pub fn emergency_restore() {
    SUSPENDED.store(true, Ordering::SeqCst);
    restore();
}

/// `aquashell --restore-taskbar`: asks a running instance to stand down,
/// then restores from the marker, or just shows every taskbar if there is
/// none. Returns human-readable report lines.
pub fn restore_standalone() -> Vec<String> {
    monitors::ensure_dpi_aware();
    let mut out = Vec::new();
    if let Some(reply) = notify_running_instance() {
        out.push(format!("Running AquaShell instance: {reply}"));
    }
    if has_stale_marker() {
        restore();
        out.push("Taskbar, auto-hide setting and work areas restored from the saved state.".into());
    } else {
        show_all();
        out.push("No saved state found - all taskbars were made visible.".into());
    }
    out
}

/// Sends `emergency-restore` to a running instance so its guard does not
/// hide the taskbar again. Gives up after three seconds.
fn notify_running_instance() -> Option<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("aquashell-restore-ipc".into())
        .spawn(move || {
            let reply = (|| -> Option<String> {
                let mut pipe = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(aquashell_ipc::PIPE_NAME)
                    .ok()?;
                let cmd = format!("{}\n", aquashell_ipc::Command::EmergencyRestore);
                pipe.write_all(cmd.as_bytes()).ok()?;
                let mut reply = String::new();
                let _ = pipe.read_to_string(&mut reply);
                Some(reply.trim().to_string())
            })();
            let _ = tx.send(reply);
        })
        .ok()?;
    rx.recv_timeout(Duration::from_secs(3)).ok().flatten()
}

// ---------------------------------------------------------------------------
// Guard thread
// ---------------------------------------------------------------------------

unsafe extern "system" fn on_show(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object != OBJID_WINDOW || id_child != 0 || hwnd.is_null() {
        return;
    }
    if HIDDEN.load(Ordering::SeqCst) && is_tray(hwnd) {
        ShowWindowAsync(hwnd, SW_HIDE);
    }
}

fn hook_explorer(pid: u32) -> HWINEVENTHOOK {
    if pid == 0 {
        return null_mut();
    }
    unsafe {
        SetWinEventHook(
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_SHOW,
            null_mut(),
            Some(on_show),
            pid,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    }
}

fn start_guard() {
    if GUARD_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("aquashell-taskbar-guard".into())
        .spawn(|| unsafe {
            GUARD_TID.store(GetCurrentThreadId(), Ordering::SeqCst);
            let mut pid = explorer_pid();
            let mut hook = hook_explorer(pid);
            let timer = SetTimer(null_mut(), 0, GUARD_INTERVAL_MS, None);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                if msg.message != WM_TIMER {
                    continue;
                }
                if !HIDDEN.load(Ordering::SeqCst) {
                    break;
                }
                hide_windows();
                // Explorer restarted: follow the new process.
                let now = explorer_pid();
                if now != pid {
                    if !hook.is_null() {
                        UnhookWinEvent(hook);
                    }
                    pid = now;
                    hook = hook_explorer(pid);
                }
            }
            KillTimer(null_mut(), timer);
            if !hook.is_null() {
                UnhookWinEvent(hook);
            }
            GUARD_TID.store(0, Ordering::SeqCst);
            GUARD_RUNNING.store(false, Ordering::SeqCst);
            // Hidden again while we were stopping: keep guarding.
            if HIDDEN.load(Ordering::SeqCst) {
                start_guard();
            }
        });
    if let Err(e) = spawned {
        GUARD_RUNNING.store(false, Ordering::SeqCst);
        log::warn!("could not start the taskbar guard: {e}");
    }
}

fn stop_guard() {
    let tid = GUARD_TID.load(Ordering::SeqCst);
    if tid != 0 {
        unsafe { PostThreadMessageW(tid, WM_QUIT, 0, 0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Marker {
        Marker {
            version: MARKER_VERSION,
            pid: 4242,
            appbar_state: 2,
            set_autohide: true,
            work_areas: vec![
                SavedWorkArea {
                    monitor: Rect::new(0, 0, 2560, 1440),
                    work: Rect::new(0, 0, 2560, 1392),
                },
                SavedWorkArea {
                    monitor: Rect::new(-1920, 200, 0, 1280),
                    work: Rect::new(-1920, 200, 0, 1232),
                },
            ],
        }
    }

    #[test]
    fn marker_round_trip() {
        let m = sample();
        let text = m.to_text();
        assert!(text.contains("\"appbar_state\""));
        assert_eq!(Marker::parse(&text), Some(m));
    }

    #[test]
    fn marker_tolerates_bom_and_whitespace() {
        let m = sample();
        let text = format!("\u{feff}\n  {}  \r\n", m.to_text());
        assert_eq!(Marker::parse(&text), Some(m));
    }

    #[test]
    fn legacy_marker_is_understood() {
        let m = Marker::parse("3\r\n").unwrap();
        assert_eq!(m.appbar_state, 3);
        assert!(m.set_autohide);
        assert!(m.work_areas.is_empty());
        assert_eq!(m.pid, 0);
    }

    #[test]
    fn missing_work_areas_default_to_empty() {
        let text = r#"{"version":2,"pid":1,"appbar_state":0,"set_autohide":false}"#;
        let m = Marker::parse(text).unwrap();
        assert!(!m.set_autohide);
        assert!(m.work_areas.is_empty());
    }

    #[test]
    fn garbage_is_rejected() {
        assert_eq!(Marker::parse("not a marker"), None);
        assert_eq!(Marker::parse(""), None);
    }
}
