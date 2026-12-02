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

//! Game Mode.
//!
//! Once a second the core window checks the foreground window. A game is a
//! window that covers its whole monitor, belongs to another process, is not
//! part of the desktop, and is not a browser or video player. With
//! `[gaming] auto_enable = true` Game Mode turns on while such a game is in
//! front; it can also be switched on and off by hand (Control Center,
//! Settings, `aquashellctl gaming`).
//!
//! While Game Mode is on:
//! - the top bar and the dock are hidden while the game is in front;
//! - the game runs at `HIGH_PRIORITY_CLASS` while it is in front, and gets
//!   its previous priority back on Alt+Tab or when Game Mode ends;
//! - background work pauses: Wi-Fi and Bluetooth polling, wallpaper color
//!   sampling and the glass redraws of the hidden bars;
//! - the Start menu replacement (`intercept_start_menu`) pauses, so the
//!   Windows key reaches the game's own handling.
//!
//! A short glass pill ("Game Mode On") confirms the switch, except over
//! exclusive Direct3D fullscreen, where any window on top could make the
//! game minimize.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use windows_sys::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, GetPriorityClass, OpenProcess, SetPriorityClass, HIGH_PRIORITY_CLASS,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowRect, IsIconic, IsWindowVisible,
};

use crate::config;

/// Timer id on the core window: one check per second.
pub const TIMER_GAMING: usize = 13;
pub const INTERVAL_MS: u32 = 1000;

static ACTIVE: AtomicBool = AtomicBool::new(false);
/// 0 = automatic, 1 = switched on by hand, 2 = switched off by hand (until
/// the current game leaves the foreground).
static MANUAL: AtomicU8 = AtomicU8::new(0);

const AUTO: u8 = 0;
const FORCED_ON: u8 = 1;
const FORCED_OFF: u8 = 2;

thread_local! {
    /// The boosted game: process id and its previous priority class.
    static BOOSTED: Cell<Option<(u32, u32)>> = const { Cell::new(None) };
    /// The bars are hidden for a game.
    static BARS_HIDDEN: Cell<bool> = const { Cell::new(false) };
    /// The Start menu replacement was paused by Game Mode.
    static START_PAUSED: Cell<bool> = const { Cell::new(false) };
    /// The wallpaper changed while Game Mode was on: sample it afterwards.
    static RESAMPLE: Cell<bool> = const { Cell::new(false) };
}

/// True while Game Mode is on. Readable from any thread.
pub fn is_active() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

/// Processes that go fullscreen without being games.
const NOT_GAMES: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "vivaldi.exe",
    "iexplore.exe",
    "vlc.exe",
    "mpc-hc64.exe",
    "mpc-be64.exe",
    "potplayermini64.exe",
    "wmplayer.exe",
    "video.ui.exe",
    "microsoft.media.player.exe",
    "powerpnt.exe",
    "applicationframehost.exe",
    "explorer.exe",
    "searchhost.exe",
    "startmenuexperiencehost.exe",
    "shellexperiencehost.exe",
    "lockapp.exe",
    "logonui.exe",
    "screenclippinghost.exe",
    "snippingtool.exe",
    "taskmgr.exe",
    "mstsc.exe",
    "aquashell.exe",
];

/// Window classes that are never games.
const NOT_GAME_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
    "ApplicationFrameWindow",
    "ConsoleWindowClass",
    "CASCADIA_HOSTING_WINDOW_CLASS",
];

/// Pure decision: is a fullscreen window of this process and class a game?
pub fn looks_like_game(exe: &str, class: &str) -> bool {
    let exe = exe.to_ascii_lowercase();
    !NOT_GAMES.contains(&exe.as_str())
        && !NOT_GAME_CLASSES.contains(&class)
        && !class.starts_with("AquaShell")
}

fn covers(win: &RECT, mon: &RECT) -> bool {
    win.left <= mon.left && win.top <= mon.top && win.right >= mon.right && win.bottom >= mon.bottom
}

/// The process id of the fullscreen game in the foreground, if any.
fn foreground_game() -> Option<u32> {
    let fg: HWND = unsafe { GetForegroundWindow() };
    if fg.is_null() || unsafe { IsWindowVisible(fg) } == 0 || unsafe { IsIconic(fg) } != 0 {
        return None;
    }
    let pid = crate::os::window_pid(fg);
    if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
        return None;
    }
    let mut win: RECT = unsafe { std::mem::zeroed() };
    if unsafe { GetWindowRect(fg, &mut win) } == 0 {
        return None;
    }
    let mon = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
    let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if unsafe { GetMonitorInfoW(mon, &mut info) } == 0 || !covers(&win, &info.rcMonitor) {
        return None;
    }
    let class = crate::os::window_class(fg);
    let exe = crate::os::process_path(pid)
        .map(|p| crate::os::file_name(&p).to_string())
        .unwrap_or_default();
    looks_like_game(&exe, &class).then_some(pid)
}

/// Exclusive Direct3D fullscreen: no window may be shown on top.
fn exclusive_fullscreen() -> bool {
    use windows_sys::Win32::UI::Shell::{
        SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN,
    };
    let mut state = 0;
    let hr = unsafe { SHQueryUserNotificationState(&mut state) };
    hr == 0 && state == QUNS_RUNNING_D3D_FULL_SCREEN
}

/// Called every second from the core window.
pub fn tick() {
    let cfg = config::current();
    let game = foreground_game();
    let manual = MANUAL.load(Ordering::SeqCst);
    if manual == FORCED_OFF && game.is_none() {
        // The game the user switched off for is gone: automatic again.
        MANUAL.store(AUTO, Ordering::SeqCst);
    }
    let want = match MANUAL.load(Ordering::SeqCst) {
        FORCED_ON => true,
        FORCED_OFF => false,
        _ => cfg.gaming.auto_enable && game.is_some(),
    };
    if want != is_active() {
        set(want, game.is_some());
    }
    if is_active() {
        follow_game(game, &cfg.gaming);
    }
}

/// Bars and priority follow the game in front while Game Mode is on.
fn follow_game(game: Option<u32>, cfg: &config::Gaming) {
    let hide = game.is_some() && cfg.hide_bars;
    if BARS_HIDDEN.with(|b| b.replace(hide)) != hide {
        crate::ui::topbar::set_fullscreen(hide);
    }
    let boosted = BOOSTED.with(|b| b.get()).map(|(pid, _)| pid);
    let wanted = if cfg.boost_priority { game } else { None };
    if boosted != wanted {
        restore_priority();
        if let Some(pid) = wanted {
            boost(pid);
        }
    }
}

fn boost(pid: u32) {
    let h = unsafe {
        OpenProcess(
            PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        )
    };
    if h.is_null() {
        log::info!("game mode: cannot raise the priority of process {pid}");
        return;
    }
    let old = unsafe { GetPriorityClass(h) };
    if old != 0
        && old != HIGH_PRIORITY_CLASS
        && unsafe { SetPriorityClass(h, HIGH_PRIORITY_CLASS) } != 0
    {
        BOOSTED.with(|b| b.set(Some((pid, old))));
        log::info!("game mode: process {pid} raised to high priority");
    }
    unsafe { CloseHandle(h) };
}

fn restore_priority() {
    let Some((pid, old)) = BOOSTED.with(|b| b.take()) else {
        return;
    };
    let h = unsafe { OpenProcess(PROCESS_SET_INFORMATION, 0, pid) };
    if h.is_null() {
        // The game has exited.
        return;
    }
    unsafe {
        SetPriorityClass(h, old);
        CloseHandle(h);
    }
    log::info!("game mode: process {pid} priority restored");
}

/// Switches Game Mode on or off right now.
fn set(on: bool, game_in_front: bool) {
    ACTIVE.store(on, Ordering::SeqCst);
    log::info!("game mode {}", if on { "on" } else { "off" });
    if on {
        if crate::startmenu::is_active() {
            crate::startmenu::pause(true);
            START_PAUSED.with(|s| s.set(true));
        }
    } else {
        restore_priority();
        if BARS_HIDDEN.with(|b| b.replace(false)) {
            crate::ui::topbar::set_fullscreen(false);
        }
        if START_PAUSED.with(|s| s.replace(false)) {
            crate::startmenu::pause(false);
        }
        if RESAMPLE.with(|r| r.replace(false)) {
            crate::wallpaper::resample(&config::current());
        }
        crate::sys::request(crate::sys::NetJob::Refresh);
    }
    let cfg = config::current();
    if cfg.gaming.show_pill && !(game_in_front && exclusive_fullscreen()) {
        crate::ui::gamepill::show(on);
    }
    crate::ui::controlcenter::invalidate();
    crate::ui::settings::on_config_changed();
}

/// Turns Game Mode on or off by hand. `None` toggles.
pub fn switch(on: Option<bool>) -> bool {
    let on = on.unwrap_or(!is_active());
    MANUAL.store(if on { FORCED_ON } else { FORCED_OFF }, Ordering::SeqCst);
    if on != is_active() {
        set(on, false);
    }
    on
}

/// The wallpaper changed: sample it now, or after Game Mode.
pub fn wallpaper_changed() {
    if is_active() {
        RESAMPLE.with(|r| r.set(true));
    } else {
        crate::wallpaper::resample(&config::current());
    }
}

/// Restores everything Game Mode changed (on exit).
pub fn shutdown() {
    if is_active() {
        restore_priority();
        if START_PAUSED.with(|s| s.replace(false)) {
            crate::startmenu::pause(false);
        }
        ACTIVE.store(false, Ordering::SeqCst);
    }
}

/// `aquashellctl gaming on|off|toggle|status`.
pub fn command(arg: &str) -> Result<String, String> {
    let on = match arg.trim().to_ascii_lowercase().as_str() {
        "" | "status" => None,
        "on" => Some(Some(true)),
        "off" => Some(Some(false)),
        "toggle" => Some(None),
        other => {
            return Err(format!(
                "unknown gaming option '{other}' (use on, off, toggle or status)"
            ))
        }
    };
    if let Some(on) = on {
        switch(on);
    }
    Ok(status())
}

pub fn status() -> String {
    let cfg = config::current();
    let how = match MANUAL.load(Ordering::SeqCst) {
        FORCED_ON => "switched on",
        FORCED_OFF => "switched off",
        _ if cfg.gaming.auto_enable => "automatic",
        _ => "manual",
    };
    format!(
        "game mode: {} ({how}); auto_enable={}, boost_priority={}, hide_bars={}",
        if is_active() { "on" } else { "off" },
        cfg.gaming.auto_enable,
        cfg.gaming.boost_priority,
        cfg.gaming.hide_bars,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_and_non_games() {
        assert!(looks_like_game("Cyberpunk2077.exe", "UnrealWindow"));
        assert!(looks_like_game("game.exe", "SDL_app"));
        assert!(!looks_like_game("chrome.exe", "Chrome_WidgetWin_1"));
        assert!(!looks_like_game("MSEDGE.EXE", "Chrome_WidgetWin_1"));
        assert!(!looks_like_game("vlc.exe", "Qt5QWindowIcon"));
        assert!(!looks_like_game("x.exe", "Progman"));
        assert!(!looks_like_game("aquashell.exe", "AquaShell.Desktop"));
    }

    #[test]
    fn cover_check() {
        let mon = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert!(covers(&mon, &mon));
        let small = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert!(!covers(&small, &mon));
    }

    #[test]
    fn command_parsing() {
        assert!(command("dance").is_err());
    }
}
