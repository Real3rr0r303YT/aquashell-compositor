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

//! Crash safety: panic hook, console control handler, single-instance lock
//! and the watchdog process that restores the taskbar if AquaShell is killed.
//!
//! Layers of protection, from cheapest to most robust:
//! 1. Normal exit runs the full cleanup in `app::shutdown`.
//! 2. Panics inside window procedures are caught and logged (`guard`).
//! 3. Any other panic triggers the panic hook, which restores the taskbar.
//! 4. Ctrl+C / console close / logoff / shutdown trigger the control handler.
//! 5. `TerminateProcess` (e.g. Task Manager "End task") cannot be intercepted,
//!    so a tiny watchdog process waits for our exit and restores the taskbar.
//!
//! WinEvent hooks and hotkeys are owned by our thread and are released by the
//! OS automatically when the process dies, so they can never outlive us.

use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
use windows_sys::Win32::System::Threading::{
    CreateMutexW, OpenProcess, WaitForSingleObject, INFINITE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

use crate::os::wide;

const SYNCHRONIZE: u32 = 0x0010_0000;

/// Core window handle, readable from any thread.
pub static CORE_HWND: AtomicIsize = AtomicIsize::new(0);

static WATCHDOG_STARTED: AtomicBool = AtomicBool::new(false);

/// Installs the panic hook. Must be called before anything touches the taskbar.
pub fn install_panic_hook() {
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        log::error!("PANIC: {info}");
        restore_everything();
        log::logger().flush();
        previous(info);
    }));
}

/// Puts back everything AquaShell changes in the system: native Start menu
/// (keyboard hook removed), taskbars, auto-hide state and work areas.
/// Non-blocking and safe from any thread, including the panic hook.
pub fn restore_everything() {
    crate::startmenu::shutdown();
    crate::taskbar::restore();
}

/// Runs `f`, catching panics so a bug in one UI callback cannot take the
/// whole shell down. Returns `fallback` if `f` panicked.
pub fn guard<T>(what: &str, fallback: T, f: impl FnOnce() -> T) -> T {
    match panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(v) => v,
        Err(_) => {
            log::error!("recovered from a panic in {what}");
            fallback
        }
    }
}

unsafe extern "system" fn console_handler(ctrl_type: u32) -> i32 {
    // CTRL_C, CTRL_BREAK, CTRL_CLOSE, CTRL_LOGOFF, CTRL_SHUTDOWN: always
    // restore the taskbar first (it's thread-safe), then ask the UI thread to quit.
    log::info!("console control event {ctrl_type}, shutting down");
    restore_everything();
    let hwnd = CORE_HWND.load(Ordering::SeqCst);
    if hwnd != 0 {
        PostMessageW(hwnd as _, WM_CLOSE, 0, 0);
    }
    1
}

pub fn install_console_handler() {
    unsafe { SetConsoleCtrlHandler(Some(console_handler), 1) };
}

/// Holds the single-instance mutex for the lifetime of the process.
pub struct InstanceLock(HANDLE);

impl Drop for InstanceLock {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// Returns `None` if another AquaShell instance is already running.
pub fn acquire_instance_lock() -> Option<InstanceLock> {
    let name = wide("Local\\AquaShellCompositor.Instance");
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if h.is_null() {
            return None;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(h);
            return None;
        }
        Some(InstanceLock(h))
    }
}

/// Starts `aquashell.exe --watchdog <pid>` once per session.
pub fn spawn_watchdog() {
    if WATCHDOG_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("cannot start watchdog: {e}");
            return;
        }
    };
    match std::process::Command::new(exe)
        .arg("--watchdog")
        .arg(std::process::id().to_string())
        .spawn()
    {
        Ok(child) => log::info!("watchdog started (pid {})", child.id()),
        Err(e) => log::warn!("cannot start watchdog: {e}"),
    }
}

/// True when the watched AquaShell ended abnormally while it is the
/// per-user shell and no Explorer shell is running. A sign-out or shutdown
/// in progress is not a crash.
fn crashed_as_shell(exit_code: u32) -> bool {
    use aquashell_ipc::shell;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
    exit_code != 0
        && unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } == 0
        && shell::current_shell().is_some_and(|v| shell::is_aquashell(&v))
        && !shell::explorer_shell_running()
}

/// Body of the watchdog process: wait until `pid` exits, then restore the
/// taskbar if it was left hidden.
pub fn run_watchdog(pid: u32) -> i32 {
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    crate::monitors::ensure_dpi_aware();
    let mut exit_code: u32 = 0;
    unsafe {
        let h = OpenProcess(SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !h.is_null() {
            WaitForSingleObject(h, INFINITE);
            GetExitCodeProcess(h, &mut exit_code);
            CloseHandle(h);
        }
    }
    if crashed_as_shell(exit_code) {
        // AquaShell was this user's shell and died: without this the
        // session would be left with no shell at all.
        log::warn!("AquaShell (pid {pid}) crashed with code {exit_code:#x} - restoring Explorer");
        let _ = aquashell_ipc::shell::restore_explorer();
    }
    // Only restore what *our* parent left behind: a newer instance may
    // already have written its own marker.
    match crate::taskbar::marker_pid() {
        Some(owner) if owner == pid || owner == 0 => {
            log::warn!("AquaShell (pid {pid}) exited without cleanup - restoring taskbar");
            crate::taskbar::restore();
        }
        _ => {}
    }
    0
}
