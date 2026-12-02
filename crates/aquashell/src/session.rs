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

//! What Explorer does once per sign-in, done by AquaShell when it is the
//! shell: tell Windows the shell is ready and start the user's startup apps
//! (the `Run` keys and the Startup folders, minus what Task Manager's
//! Startup page turned off).

use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_BINARY,
    REG_CREATED_NEW_KEY, REG_EXPAND_SZ, REG_OPTION_VOLATILE, REG_SZ,
};
use windows_sys::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::os::{from_wide, wide};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

/// `true` the first time it is called in this sign-in session: it creates
/// a volatile registry key, which Windows removes at sign-out.
pub fn first_start_in_session() -> bool {
    let key = wide(r"Software\AquaShell\Session");
    let mut h: HKEY = std::ptr::null_mut();
    let mut disposition = 0u32;
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_VOLATILE,
            KEY_READ,
            std::ptr::null(),
            &mut h,
            &mut disposition,
        )
    };
    if rc != 0 {
        return false;
    }
    unsafe { RegCloseKey(h) };
    disposition == REG_CREATED_NEW_KEY
}

/// Signals the events Winlogon waits for before it removes the
/// "Welcome" screen; Explorer sets them when its desktop is up.
pub fn signal_shell_ready() {
    for name in ["msgina: ShellReadyEvent", "ShellDesktopSwitchEvent"] {
        let n = wide(name);
        let h = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, n.as_ptr()) };
        if !h.is_null() {
            unsafe {
                SetEvent(h);
                CloseHandle(h);
            }
            log::info!("signalled '{name}'");
        }
    }
}

/// `StartupApproved` data: the first byte is even when the entry is on.
pub fn approved(data: Option<&[u8]>) -> bool {
    !matches!(data.and_then(|d| d.first()), Some(b) if b & 1 == 1)
}

struct Values(Vec<(String, u32, Vec<u8>)>);

fn read_values(root: HKEY, path: &str, wow: u32) -> Values {
    let mut out = Vec::new();
    let p = wide(path);
    let mut h: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(root, p.as_ptr(), 0, KEY_READ | wow, &mut h) } != 0 {
        return Values(out);
    }
    for i in 0.. {
        let mut name = vec![0u16; 512];
        let mut name_len = name.len() as u32;
        let mut kind = 0u32;
        let mut data = vec![0u8; 8192];
        let mut data_len = data.len() as u32;
        let rc = unsafe {
            RegEnumValueW(
                h,
                i,
                name.as_mut_ptr(),
                &mut name_len,
                std::ptr::null(),
                &mut kind,
                data.as_mut_ptr(),
                &mut data_len,
            )
        };
        if rc != 0 {
            break;
        }
        data.truncate(data_len as usize);
        out.push((from_wide(&name[..name_len as usize]), kind, data));
    }
    unsafe { RegCloseKey(h) };
    Values(out)
}

impl Values {
    fn get(&self, name: &str) -> Option<&[u8]> {
        self.0
            .iter()
            .find(|(n, kind, _)| *kind == REG_BINARY && n.eq_ignore_ascii_case(name))
            .map(|(_, _, d)| d.as_slice())
    }
}

fn utf16_bytes(d: &[u8]) -> String {
    let units: Vec<u16> = d
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    from_wide(&units)
}

fn expand(s: &str) -> String {
    use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
    let src = wide(s);
    let mut buf = vec![0u16; 4096];
    let n = unsafe { ExpandEnvironmentStringsW(src.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if n == 0 || n as usize > buf.len() {
        return s.to_string();
    }
    from_wide(&buf)
}

/// Command lines from one `Run` key that Task Manager has not turned off.
fn run_entries(root: HKEY, wow: u32, approved_key: &str) -> Vec<String> {
    let approved_values = read_values(root, approved_key, 0);
    read_values(root, RUN, wow)
        .0
        .into_iter()
        .filter(|(_, kind, _)| *kind == REG_SZ || *kind == REG_EXPAND_SZ)
        .filter(|(name, _, _)| approved(approved_values.get(name)))
        .map(|(_, _, data)| expand(utf16_bytes(&data).trim()))
        .filter(|cmd| !cmd.is_empty())
        .collect()
}

fn startup_folder_items(dir: &Path, approved_values: &Values) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| {
            !p.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("desktop.ini"))
        })
        .filter(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
            approved(name.as_deref().and_then(|n| approved_values.get(n)))
        })
        .collect()
}

/// Starts the user's startup apps, a moment after the shell is up.
pub fn run_startup_apps() {
    let spawned = std::thread::Builder::new()
        .name("startup-apps".into())
        .spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let mut commands = run_entries(HKEY_CURRENT_USER, 0, &format!(r"{APPROVED}\Run"));
            commands.extend(run_entries(
                HKEY_LOCAL_MACHINE,
                KEY_WOW64_64KEY,
                &format!(r"{APPROVED}\Run"),
            ));
            commands.extend(run_entries(
                HKEY_LOCAL_MACHINE,
                KEY_WOW64_32KEY,
                &format!(r"{APPROVED}\Run32"),
            ));
            // AquaShell itself is already running.
            commands.retain(|c| !c.to_ascii_lowercase().contains("aquashell.exe"));
            for cmd in &commands {
                match crate::launch::create_process(cmd, None, SW_SHOWNORMAL as u16) {
                    Ok(pid) => log::info!("startup app: {cmd} (pid {pid})"),
                    Err(code) => log::warn!("startup app failed: {cmd} (error {code})"),
                }
            }
            let user_approved =
                read_values(HKEY_CURRENT_USER, &format!(r"{APPROVED}\StartupFolder"), 0);
            let common_approved =
                read_values(HKEY_LOCAL_MACHINE, &format!(r"{APPROVED}\StartupFolder"), 0);
            let folders = [
                (std::env::var_os("APPDATA"), &user_approved),
                (std::env::var_os("ProgramData"), &common_approved),
            ];
            for (base, approved_values) in folders {
                let Some(base) = base else { continue };
                let dir =
                    PathBuf::from(base).join(r"Microsoft\Windows\Start Menu\Programs\Startup");
                for item in startup_folder_items(&dir, approved_values) {
                    let item = item.to_string_lossy().into_owned();
                    match crate::launch::open(&item, None) {
                        Ok(how) => log::info!("startup item: {how}"),
                        Err(e) => log::warn!("startup item: {e}"),
                    }
                }
            }
        });
    if let Err(e) = spawned {
        log::warn!("cannot start the startup apps thread: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_approved_flags() {
        assert!(approved(None));
        assert!(approved(Some(&[2, 0, 0, 0])));
        assert!(approved(Some(&[6, 0])));
        assert!(!approved(Some(&[3, 0, 0, 0, 1, 2])));
        assert!(!approved(Some(&[7])));
    }

    #[test]
    fn utf16_values() {
        let bytes: Vec<u8> = "\"C:\\a.exe\" -min\0"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        assert_eq!(utf16_bytes(&bytes), "\"C:\\a.exe\" -min");
    }
}
