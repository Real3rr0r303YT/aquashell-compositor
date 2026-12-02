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

//! System status services (Wi-Fi, Bluetooth, audio, display).
//!
//! Nothing here ever runs on the UI thread except reading the cached
//! [`Snapshot`]. Two worker threads do the real work:
//!
//! * the **network** worker polls Wi-Fi and Bluetooth every
//!   `topbar.status_interval_s` seconds and executes slow actions (radio
//!   toggles, scans, connects);
//! * the **control** worker owns Core Audio and display brightness. Slider
//!   moves only store the newest target value, so a fast drag is coalesced
//!   into a few API calls while the UI keeps drawing the value directly.
//!
//! Whenever the snapshot changes, `WM_APP_SYS` is posted to the window
//! registered with [`set_notify_window`] (the top bar).

pub mod audio;
pub mod bluetooth;
pub mod display;
pub mod power;
mod radios;
pub mod wifi;

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW};
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Posted to the notify window whenever the snapshot changed.
pub const WM_APP_SYS: u32 = 0x8000 + 41;

const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;

/// Everything the UI needs to draw status icons, cached.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub wifi: wifi::WifiState,
    pub bluetooth: bluetooth::BtState,
    pub audio: audio::AudioState,
    pub display: display::DisplayState,
    /// `true` once the network worker finished its first poll.
    pub network_ready: bool,
    /// `true` once the control worker finished its first poll.
    pub control_ready: bool,
}

static SNAPSHOT: Mutex<Option<Snapshot>> = Mutex::new(None);
static NOTIFY: AtomicIsize = AtomicIsize::new(0);
static INTERVAL_S: AtomicU32 = AtomicU32::new(5);
static STARTED: AtomicBool = AtomicBool::new(false);
static NET_JOBS: OnceLock<Sender<NetJob>> = OnceLock::new();

/// The latest cached system status (cheap clone, never blocks on I/O).
pub fn snapshot() -> Snapshot {
    SNAPSHOT
        .lock()
        .map(|s| s.clone().unwrap_or_default())
        .unwrap_or_default()
}

/// Applies `f` to the snapshot and notifies the UI if anything changed.
fn update(f: impl FnOnce(&mut Snapshot)) {
    let changed = match SNAPSHOT.lock() {
        Ok(mut guard) => {
            let snap = guard.get_or_insert_with(Snapshot::default);
            let before = snap.clone();
            f(snap);
            *snap != before
        }
        Err(_) => false,
    };
    if changed {
        notify();
    }
}

fn notify() {
    let h = NOTIFY.load(Ordering::SeqCst);
    if h != 0 {
        unsafe { PostMessageW(h as HWND, WM_APP_SYS, 0, 0) };
    }
}

/// Window that receives `WM_APP_SYS` (posted from worker threads).
pub fn set_notify_window(h: HWND) {
    NOTIFY.store(h as isize, Ordering::SeqCst);
}

/// Poll interval for Wi-Fi and Bluetooth (`topbar.status_interval_s`).
pub fn set_interval(secs: u32) {
    INTERVAL_S.store(secs.clamp(1, 120), Ordering::SeqCst);
}

/// Starts both worker threads (idempotent).
pub fn start() {
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let (tx, rx) = mpsc::channel();
    let _ = NET_JOBS.set(tx);
    spawn("aquashell-network", move || network_worker(rx));
    spawn("aquashell-control", control_worker);
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    let label = name.to_string();
    let r = std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || crate::safety::guard(&label, (), f));
    if let Err(e) = r {
        log::error!("cannot start the {name} thread: {e}");
    }
}

/// Opens a settings page from a worker thread. `ShellExecute` wants an STA
/// thread, so a short-lived one is used.
pub fn open_settings(uri: &'static str) {
    spawn("aquashell-open", move || {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        crate::os::shell_open(uri, None);
    });
}

/// Initializes COM (multithreaded) for the current worker thread.
fn com_init() {
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

// ---------------------------------------------------------------------------
// Network worker (Wi-Fi + Bluetooth)
// ---------------------------------------------------------------------------

/// Slow actions executed by the network worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetJob {
    Refresh,
    /// Ask the Wi-Fi adapter to scan, then refresh shortly after.
    Scan,
    WifiPower(bool),
    /// Connect to a network with a saved profile.
    WifiConnect(String),
    BluetoothPower(bool),
}

/// Queues a network job (no-op if the worker is not running).
pub fn request(job: NetJob) {
    if let Some(tx) = NET_JOBS.get() {
        let _ = tx.send(job);
    }
}

fn refresh_network() {
    let wifi = wifi::query();
    let bt = bluetooth::query();
    update(|s| {
        s.wifi = wifi;
        s.bluetooth = bt;
        s.network_ready = true;
    });
}

fn network_worker(rx: Receiver<NetJob>) {
    com_init();
    refresh_network();
    loop {
        let wait = Duration::from_secs(INTERVAL_S.load(Ordering::SeqCst) as u64);
        let first = match rx.recv_timeout(wait) {
            Ok(job) => Some(job),
            // Game Mode pauses the periodic Wi-Fi and Bluetooth polling.
            Err(RecvTimeoutError::Timeout) if crate::gaming::is_active() => continue,
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // Drain everything queued so bursts of clicks collapse.
        let mut jobs: Vec<NetJob> = first.into_iter().collect();
        jobs.extend(rx.try_iter());
        jobs.dedup();
        let mut rescan = false;
        for job in jobs {
            match job {
                NetJob::Refresh => {}
                NetJob::Scan => {
                    wifi::scan();
                    rescan = true;
                }
                NetJob::WifiPower(on) => {
                    if let Err(e) = wifi::set_power(on) {
                        log::warn!("Wi-Fi power: {e}");
                        open_settings("ms-settings:network-wifi");
                    }
                    // Give the adapter a moment before reading back.
                    std::thread::sleep(Duration::from_millis(700));
                    rescan = on;
                }
                NetJob::WifiConnect(ssid) => {
                    if let Err(e) = wifi::connect(&ssid) {
                        log::warn!("Wi-Fi connect to '{ssid}': {e}");
                        open_settings("ms-settings:network-wifi");
                    }
                    std::thread::sleep(Duration::from_millis(1500));
                }
                NetJob::BluetoothPower(on) => {
                    if let Err(e) = bluetooth::set_power(on) {
                        log::warn!("Bluetooth power: {e}");
                        open_settings("ms-settings:bluetooth");
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        }
        refresh_network();
        if rescan {
            // Scan results arrive within a few seconds.
            std::thread::sleep(Duration::from_secs(3));
            refresh_network();
        }
    }
}

// ---------------------------------------------------------------------------
// Control worker (volume + brightness, coalesced)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Pending {
    volume: Option<f32>,
    mute: Option<bool>,
    brightness: Option<u8>,
    read_display: bool,
}

static PENDING: Mutex<Pending> = Mutex::new(Pending {
    volume: None,
    mute: None,
    brightness: None,
    read_display: false,
});
static WAKE: Condvar = Condvar::new();

fn with_pending(f: impl FnOnce(&mut Pending)) {
    if let Ok(mut p) = PENDING.lock() {
        f(&mut p);
        WAKE.notify_one();
    }
}

/// Sets the master volume (0.0..=1.0). The newest value wins.
pub fn set_volume(level: f32) {
    let level = level.clamp(0.0, 1.0);
    // Reflect immediately so other surfaces agree with the slider.
    if let Ok(mut s) = SNAPSHOT.lock() {
        let snap = s.get_or_insert_with(Snapshot::default);
        snap.audio.level = level;
        snap.audio.muted = false;
    }
    with_pending(|p| {
        p.volume = Some(level);
        p.mute = Some(false);
    });
}

pub fn set_mute(muted: bool) {
    with_pending(|p| p.mute = Some(muted));
}

/// Sets the display brightness in percent. The newest value wins.
pub fn set_brightness(percent: u8) {
    let percent = percent.min(100);
    if let Ok(mut s) = SNAPSHOT.lock() {
        let snap = s.get_or_insert_with(Snapshot::default);
        if snap.display.supported {
            snap.display.brightness = percent;
        }
    }
    with_pending(|p| p.brightness = Some(percent));
}

/// Re-reads the display brightness (slow, done when the Control Center opens).
pub fn refresh_display() {
    with_pending(|p| p.read_display = true);
}

fn control_worker() {
    com_init();
    let mut audio = audio::Endpoint::default();
    let mut displays = display::Backend::default();
    let state = audio.read();
    let disp = displays.read();
    update(|s| {
        s.audio = state;
        s.display = disp;
        s.control_ready = true;
    });
    loop {
        let job = match PENDING.lock() {
            Ok(guard) => {
                let (mut guard, _) = WAKE
                    .wait_timeout_while(guard, Duration::from_millis(1000), |p| {
                        p.volume.is_none()
                            && p.mute.is_none()
                            && p.brightness.is_none()
                            && !p.read_display
                    })
                    .unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut *guard)
            }
            Err(_) => return,
        };
        if let Some(v) = job.volume {
            audio.set_level(v);
        }
        if let Some(m) = job.mute {
            audio.set_mute(m);
        }
        if let Some(b) = job.brightness {
            displays.set(b);
        }
        let state = audio.read();
        let disp = if job.read_display {
            Some(displays.read())
        } else {
            None
        };
        // While a drag is in progress the UI value is authoritative.
        let dragging = PENDING
            .lock()
            .map(|p| p.volume.is_some() || p.brightness.is_some())
            .unwrap_or(false);
        if !dragging {
            update(|s| {
                s.audio = state;
                if let Some(d) = disp {
                    s.display = d;
                }
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// A system DLL loaded at runtime, so machines without the component
/// (e.g. no WLAN service) still start.
pub(crate) struct Library(*mut c_void);

// SAFETY: module handles are process-wide and valid on any thread.
unsafe impl Send for Library {}
unsafe impl Sync for Library {}

impl Library {
    /// Loads `name` from System32 only (no DLL search-order hijacking).
    pub fn system(name: &str) -> Option<Library> {
        let w = crate::os::wide(name);
        let h = unsafe {
            LoadLibraryExW(
                w.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        (!h.is_null()).then_some(Library(h))
    }

    /// Raw address of an export (`name` must be NUL-terminated).
    pub fn proc(&self, name: &[u8]) -> Option<unsafe extern "system" fn() -> isize> {
        debug_assert!(name.last() == Some(&0));
        unsafe { GetProcAddress(self.0, name.as_ptr()) }
    }
}

/// Runs `f` on a helper thread and waits at most `timeout` for the result.
/// Used by the CLI `describe()` functions before the first poll finished.
fn bounded<T: Send + 'static>(
    timeout: Duration,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    let r = std::thread::Builder::new()
        .name("aquashell-query".into())
        .spawn(move || {
            com_init();
            let _ = tx.send(crate::safety::guard("status query", None, || Some(f())));
        });
    if r.is_err() {
        return None;
    }
    rx.recv_timeout(timeout).ok().flatten()
}

/// `(ready, snapshot)` for the CLI: uses the cache when the worker already
/// polled, otherwise queries once on a helper thread (bounded wait).
fn network_status() -> Snapshot {
    let snap = snapshot();
    if snap.network_ready {
        return snap;
    }
    bounded(Duration::from_secs(3), || {
        (wifi::query(), bluetooth::query())
    })
    .map(|(w, b)| Snapshot {
        wifi: w,
        bluetooth: b,
        network_ready: true,
        ..snap.clone()
    })
    .unwrap_or(snap)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live probe of this machine's Wi-Fi, Bluetooth, audio and display
    /// APIs (no UI). Run with `cargo test -- --ignored --nocapture probe`.
    #[test]
    #[ignore]
    fn probe_system_apis() {
        com_init();
        println!("{}", wifi::describe_state(&wifi::query()));
        println!("{}", bluetooth::describe_state(&bluetooth::query()));
        println!("audio: {:?}", audio::Endpoint::default().read());
        println!("display: {:?}", display::Backend::default().read());
    }
}
