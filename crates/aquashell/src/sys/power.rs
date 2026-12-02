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

//! Session actions from the AquaShell menu: Sleep, Lock Screen, Restart
//! Shell and the system power actions (Restart, Shut Down, Log Out).

use std::sync::atomic::Ordering;
use std::time::Duration;

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Power::{
    GetPwrCapabilities, SetSuspendState, SYSTEM_POWER_CAPABILITIES,
};
use windows_sys::Win32::System::Shutdown::LockWorkStation;
use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, SC_MONITORPOWER, WM_SYSCOMMAND};

const SYNCHRONIZE: u32 = 0x0010_0000;

/// A system power action that needs a confirmation first.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PowerAction {
    Restart,
    ShutDown,
    LogOut,
}

impl PowerAction {
    pub fn parse(s: &str) -> Option<PowerAction> {
        match s.trim().to_ascii_lowercase().as_str() {
            "restart" | "reboot" => Some(PowerAction::Restart),
            "shutdown" | "shut-down" | "poweroff" => Some(PowerAction::ShutDown),
            "logout" | "log-out" | "logoff" | "signout" => Some(PowerAction::LogOut),
            _ => None,
        }
    }
}

/// Enables `SeShutdownPrivilege` on our own process token. Needed for
/// restart and shut down; logging off works without it.
fn enable_shutdown_privilege() -> bool {
    use windows_sys::Win32::Foundation::{GetLastError, HANDLE, LUID};
    use windows_sys::Win32::Security::{
        AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
        TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        ) == 0
        {
            return false;
        }
        let mut luid = LUID {
            LowPart: 0,
            HighPart: 0,
        };
        let name = crate::os::wide("SeShutdownPrivilege");
        let mut ok = LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &mut luid) != 0;
        if ok {
            let tp = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            ok =
                AdjustTokenPrivileges(token, 0, &tp, 0, std::ptr::null_mut(), std::ptr::null_mut())
                    != 0
                    && GetLastError() == 0;
        }
        CloseHandle(token);
        ok
    }
}

/// Restarts, shuts down or logs off Windows. The taskbar, Start menu and
/// work areas are restored first, so Windows comes back in a normal state
/// even if the session ends before AquaShell's own shutdown runs.
///
/// Set `AQUASHELL_POWER_DRY_RUN=1` to log the action instead (for tests).
pub fn perform(action: PowerAction) {
    use windows_sys::Win32::System::Shutdown::{
        ExitWindowsEx, EWX_LOGOFF, EWX_POWEROFF, EWX_REBOOT, EWX_SHUTDOWN,
        SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_OTHER,
    };
    if std::env::var_os("AQUASHELL_POWER_DRY_RUN").is_some() {
        log::info!("power action {action:?} (dry run)");
        crate::ui::topbar::show_status(format!("{action:?} (dry run)"));
        return;
    }
    if action != PowerAction::LogOut && !enable_shutdown_privilege() {
        log::warn!("could not enable SeShutdownPrivilege");
    }
    crate::safety::restore_everything();
    let flags = match action {
        PowerAction::Restart => EWX_REBOOT,
        PowerAction::ShutDown => EWX_SHUTDOWN | EWX_POWEROFF,
        PowerAction::LogOut => EWX_LOGOFF,
    };
    log::info!("power action {action:?}");
    let ok =
        unsafe { ExitWindowsEx(flags, SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_FLAG_PLANNED) } != 0;
    if !ok {
        log::warn!("ExitWindowsEx refused {action:?}");
        crate::ui::topbar::show_status(crate::i18n::pick(
            "Windows refused the power action",
            "Windows hat die Aktion abgelehnt",
        ));
    }
}

/// Command-line flag used by "Restart Shell" (handled in `main`).
pub const RESTART_FLAG: &str = "--restart-after";

/// Puts the computer to sleep (off the UI thread: the call returns only
/// after wake-up on classic S3 systems).
pub fn sleep() {
    let spawned = std::thread::Builder::new()
        .name("aquashell-sleep".into())
        .spawn(|| {
            let mut caps: SYSTEM_POWER_CAPABILITIES = unsafe { std::mem::zeroed() };
            let modern_standby = unsafe { GetPwrCapabilities(&mut caps) } != 0 && caps.AoAc != 0;
            if modern_standby {
                // On Modern Standby devices switching the display off is
                // exactly what the Start menu "Sleep" does.
                let core = crate::safety::CORE_HWND.load(Ordering::SeqCst);
                if core != 0 {
                    unsafe { PostMessageW(core as _, WM_SYSCOMMAND, SC_MONITORPOWER as usize, 2) };
                }
            } else if unsafe { SetSuspendState(0, 0, 0) } == 0 {
                log::warn!("sleep was refused by the system");
            }
        });
    if let Err(e) = spawned {
        log::warn!("cannot start sleep: {e}");
    }
}

pub fn lock_screen() {
    if unsafe { LockWorkStation() } == 0 {
        log::warn!("could not lock the workstation");
    }
}

/// Restarts AquaShell: starts a new instance that waits for this process
/// to finish its normal shutdown (taskbar restore included), then quits.
pub fn restart_shell() {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            crate::ui::topbar::show_status(format!("Cannot restart: {e}"));
            return;
        }
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.arg(RESTART_FLAG).arg(std::process::id().to_string());
    cmd.arg("--config").arg(crate::config::path());
    match cmd.spawn() {
        Ok(child) => {
            log::info!("restarting: new instance pid {}", child.id());
            crate::app::request_exit();
        }
        Err(e) => {
            log::error!("cannot restart AquaShell: {e}");
            crate::ui::topbar::show_status(format!("Cannot restart: {e}"));
        }
    }
}

/// Body of `--restart-after <pid>`: waits (bounded) until the previous
/// instance has exited and released the single-instance lock.
pub fn wait_for_previous(pid: u32) {
    unsafe {
        let h = OpenProcess(SYNCHRONIZE, 0, pid);
        if !h.is_null() {
            WaitForSingleObject(h, 15_000);
            CloseHandle(h);
        }
    }
    // Let the old instance's watchdog finish before we hide the taskbar
    // again, so it cannot mistake our marker for a stale one.
    std::thread::sleep(Duration::from_millis(800));
}
