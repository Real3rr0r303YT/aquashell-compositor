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

//! Per-user shell replacement, shared by `aquashell` and `aquashellctl` so
//! Explorer can be restored even when the daemon is not running.
//!
//! Only `HKCU\Software\Microsoft\Windows NT\CurrentVersion\Winlogon\Shell`
//! is ever written. The machine-wide `HKLM` value is never touched, so other
//! accounts keep Explorer and this account can always be repaired with
//! `aquashellctl shell restore-explorer` or `aquashell --restore-explorer`
//! (both can be run from Task Manager: Ctrl+Shift+Esc > Run new task).

use std::path::{Path, PathBuf};

/// Registry key (under HKCU) that holds the per-user shell override.
pub const WINLOGON_KEY: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon";

/// Title of the invisible `Shell_TrayWnd` AquaShell creates when it is the
/// shell. Explorer only takes over as the shell while no `Shell_TrayWnd`
/// exists, and AquaShell's own checks skip a window with this title.
pub const TRAY_STAND_IN_TITLE: &str = "AquaShell Tray Stand-in";

/// The registry value written for `exe`: the quoted executable path.
pub fn shell_value(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

/// True when a `Shell` value starts AquaShell.
pub fn is_aquashell(value: &str) -> bool {
    value.to_ascii_lowercase().contains("aquashell.exe")
}

/// Where the installer puts `aquashell.exe`, for a `%LocalAppData%`.
pub fn installed_exe_in(local_app_data: &Path) -> PathBuf {
    local_app_data.join(r"Programs\AquaShell\aquashell.exe")
}

/// The installed `aquashell.exe`, if it exists.
pub fn installed_exe() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(installed_exe_in(Path::new(&base))).filter(|p| p.is_file())
}

/// The executable to register as the shell: the installed copy when there
/// is one, otherwise the running executable.
pub fn preferred_shell_exe(current: &Path, installed: Option<&Path>) -> PathBuf {
    installed.unwrap_or(current).to_path_buf()
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowTextW};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// The per-user `Shell` value, if one is set.
    pub fn current_shell() -> Option<String> {
        let key = wide(WINLOGON_KEY);
        let name = wide("Shell");
        let mut buf = vec![0u16; 1024];
        let mut len = (buf.len() * 2) as u32;
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut len,
            )
        };
        if rc != ERROR_SUCCESS {
            return None;
        }
        let n = (len as usize / 2).saturating_sub(1).min(buf.len());
        let v = String::from_utf16_lossy(&buf[..n]);
        (!v.trim().is_empty()).then_some(v)
    }

    /// Makes `exe` this user's Windows shell (HKCU only, never HKLM).
    pub fn set_shell(exe: &Path) -> Result<(), String> {
        if !exe.is_file() {
            return Err(format!("{} does not exist", exe.display()));
        }
        let key = wide(WINLOGON_KEY);
        let name = wide("Shell");
        let data = wide(&shell_value(exe));
        let rc = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        };
        if rc == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!(
                "cannot write HKCU\\{WINLOGON_KEY}\\Shell (error {rc})"
            ))
        }
    }

    /// Deletes the per-user `Shell` value. `Ok(false)` when none was set.
    pub fn clear_shell() -> Result<bool, String> {
        let key = wide(WINLOGON_KEY);
        let name = wide("Shell");
        let rc = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
        match rc {
            ERROR_SUCCESS => Ok(true),
            ERROR_FILE_NOT_FOUND => Ok(false),
            _ => Err(format!(
                "cannot delete HKCU\\{WINLOGON_KEY}\\Shell (error {rc})"
            )),
        }
    }

    /// Explorer's taskbar window (`Shell_TrayWnd`), skipping AquaShell's
    /// stand-in.
    pub fn explorer_tray() -> Option<HWND> {
        let class = wide("Shell_TrayWnd");
        let mut prev: HWND = std::ptr::null_mut();
        for _ in 0..16 {
            let h = unsafe {
                FindWindowExW(std::ptr::null_mut(), prev, class.as_ptr(), std::ptr::null())
            };
            if h.is_null() {
                return None;
            }
            let mut buf = [0u16; 64];
            let n = unsafe { GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32) };
            let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
            if title != TRAY_STAND_IN_TITLE {
                return Some(h);
            }
            prev = h;
        }
        None
    }

    /// True while Explorer's taskbar (the desktop shell) is running.
    pub fn explorer_shell_running() -> bool {
        explorer_tray().is_some()
    }

    /// Starts `explorer.exe` when no Explorer shell is running.
    /// `Ok(true)` when it was started.
    pub fn start_explorer_if_needed() -> Result<bool, String> {
        if explorer_shell_running() {
            return Ok(false);
        }
        let windir = std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into());
        std::process::Command::new(Path::new(&windir).join("explorer.exe"))
            .spawn()
            .map(|_| true)
            .map_err(|e| format!("cannot start explorer.exe: {e}"))
    }

    /// Removes the per-user shell override and makes sure Explorer runs.
    /// Returns human-readable lines describing what happened.
    pub fn restore_explorer() -> Result<Vec<String>, String> {
        let mut lines = Vec::new();
        if clear_shell()? {
            lines.push(format!(
                "Removed HKCU\\{WINLOGON_KEY}\\Shell - Explorer is your shell again."
            ));
        } else {
            lines.push("No per-user shell override was set - Explorer is your shell.".into());
        }
        if start_explorer_if_needed()? {
            lines.push("Started explorer.exe.".into());
        } else {
            lines.push("explorer.exe is already running.".into());
        }
        Ok(lines)
    }

    /// One-line description of the current shell setting.
    pub fn status() -> String {
        match current_shell() {
            Some(v) if is_aquashell(&v) => {
                format!("AquaShell is your Windows shell (HKCU): {v}")
            }
            Some(v) => format!("Custom per-user shell (HKCU): {v}"),
            None => "Explorer is your Windows shell (no per-user override).".into(),
        }
    }
}

#[cfg(windows)]
pub use imp::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_is_quoted_path() {
        let v = shell_value(Path::new(
            r"C:\Users\me\AppData\Local\Programs\AquaShell\aquashell.exe",
        ));
        assert!(v.starts_with('"') && v.ends_with('"'));
        assert!(is_aquashell(&v));
        assert!(!is_aquashell("explorer.exe"));
    }

    #[test]
    fn installed_copy_is_preferred() {
        let installed = installed_exe_in(Path::new(r"C:\Users\me\AppData\Local"));
        assert_eq!(
            installed,
            Path::new(r"C:\Users\me\AppData\Local\Programs\AquaShell\aquashell.exe")
        );
        let dev = Path::new(r"C:\src\aqs\target\release\aquashell.exe");
        assert_eq!(preferred_shell_exe(dev, Some(&installed)), installed);
        assert_eq!(preferred_shell_exe(dev, None), dev);
    }
}
