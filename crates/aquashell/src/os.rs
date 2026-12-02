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

//! Small, safe-ish wrappers around common Win32 helpers.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows_sys::Win32::System::Registry::{
    RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    SystemParametersInfoW, SPI_GETWORKAREA, SW_SHOWNORMAL,
};

/// Converts a Rust string into a NUL-terminated UTF-16 buffer.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Converts a UTF-16 slice (without terminator) into a `String`.
pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn window_title(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        from_wide(&buf[..n.max(0) as usize])
    }
}

pub fn window_class(hwnd: HWND) -> String {
    unsafe {
        let mut buf = [0u16; 256];
        let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        from_wide(&buf[..n.max(0) as usize])
    }
}

pub fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

/// Full image path of a process, or `None` if it cannot be opened
/// (typically an elevated or protected process).
pub fn process_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut size);
        CloseHandle(h);
        if ok == 0 {
            return None;
        }
        Some(from_wide(&buf[..size as usize]))
    }
}

/// File name of a path, e.g. `C:\x\Code.exe` -> `Code.exe`.
pub fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// Human-friendly application name derived from an executable path.
pub fn app_display_name(path: &str) -> String {
    let name = file_name(path);
    let stem = name
        .strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".EXE"))
        .unwrap_or(name);
    let mut chars = stem.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The primary monitor work area (screen minus taskbar / app bars).
pub fn work_area() -> RECT {
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut rc as *mut RECT as *mut c_void, 0);
    }
    rc
}

/// Opens a URL, file, URI or executable with the shell's default handler.
pub fn shell_open(target: &str, args: Option<&str>) -> bool {
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
    };
    let op = wide("open");
    let file = wide(target);
    let params = args.map(wide);
    // ShellExecuteExW with SEE_MASK_NOASYNC: works the same with and
    // without Explorer as the shell, and finishes before we return.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    // No error message box: it would block the caller (often the UI
    // thread); AquaShell reports failures in the top bar instead.
    info.fMask = SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
    info.lpVerb = op.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ref().map_or(std::ptr::null(), |p| p.as_ptr());
    info.nShow = SW_SHOWNORMAL;
    let ok = unsafe { ShellExecuteExW(&mut info) } != 0;
    if !ok {
        log::warn!(
            "failed to open '{target}' (code {})",
            info.hInstApp as isize
        );
    }
    ok
}

pub(crate) fn reg_dword(
    root: windows_sys::Win32::System::Registry::HKEY,
    key: &str,
    value: &str,
) -> Option<u32> {
    let key = wide(key);
    let value = wide(value);
    let mut data = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let rc = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            &mut data as *mut u32 as *mut c_void,
            &mut size,
        )
    };
    (rc == 0).then_some(data)
}

fn reg_string(
    root: windows_sys::Win32::System::Registry::HKEY,
    key: &str,
    value: &str,
) -> Option<String> {
    let key = wide(key);
    let value = wide(value);
    let mut buf = [0u16; 256];
    let mut size = (buf.len() * 2) as u32;
    let rc = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr() as *mut c_void,
            &mut size,
        )
    };
    (rc == 0).then(|| from_wide(&buf))
}

/// Windows build number (e.g. 19045 for Windows 10 22H2, 22631 for Windows 11 23H2).
pub fn build_number() -> u32 {
    static BUILD: OnceLock<u32> = OnceLock::new();
    *BUILD.get_or_init(|| {
        reg_string(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
            "CurrentBuildNumber",
        )
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
    })
}

/// Windows 11 starts at build 22000.
pub fn is_windows_11() -> bool {
    build_number() >= 22000
}

pub fn os_label() -> String {
    let build = build_number();
    let name = if is_windows_11() {
        "Windows 11"
    } else {
        "Windows 10"
    };
    format!("{name} (build {build})")
}

/// `true` if Windows apps currently use the light theme.
pub fn system_uses_light_theme() -> bool {
    reg_dword(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "AppsUseLightTheme",
    )
    .is_some_and(|v| v != 0)
}

/// Pure decision behind [`location_denied`]: the policy switch, the
/// machine-wide and per-user location consent and the per-user consent for
/// desktop (non-packaged) apps.
pub fn location_denied_by(
    policy_disable: Option<u32>,
    machine: Option<&str>,
    user: Option<&str>,
    desktop_apps: Option<&str>,
) -> bool {
    let deny = |v: Option<&str>| v.is_some_and(|v| v.trim().eq_ignore_ascii_case("deny"));
    policy_disable.is_some_and(|v| v != 0) || deny(machine) || deny(user) || deny(desktop_apps)
}

/// `true` when Windows denies desktop apps access to the location
/// capability. Since Windows 11 24H2 Wi-Fi details (SSIDs, the network
/// list) are gated behind it, and *asking* for them while it is denied
/// makes Windows show a modal, screen-dimming "Location is turned off"
/// dialog - so callers must check this first and not ask at all.
pub fn location_denied() -> bool {
    const CONSENT: &str =
        r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location";
    location_denied_by(
        reg_dword(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Policies\Microsoft\Windows\LocationAndSensors",
            "DisableLocation",
        ),
        reg_string(HKEY_LOCAL_MACHINE, CONSENT, "Value").as_deref(),
        reg_string(HKEY_CURRENT_USER, CONSENT, "Value").as_deref(),
        reg_string(
            HKEY_CURRENT_USER,
            &format!(r"{CONSENT}\NonPackaged"),
            "Value",
        )
        .as_deref(),
    )
}

/// Resolves a bare executable name (e.g. `msedge.exe`) to a full path using
/// the registered "App Paths" and then the `PATH` search order.
pub fn resolve_exe(name: &str) -> Option<String> {
    if name.contains('\\') || name.contains('/') {
        return std::path::Path::new(name)
            .exists()
            .then(|| name.to_string());
    }
    let key = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{name}");
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        if let Some(p) = reg_string(root, &key, "") {
            let p = p.trim().trim_matches('"').to_string();
            if !p.is_empty() {
                return Some(p);
            }
        }
    }
    let file = wide(name);
    let ext = wide(".exe");
    let mut buf = [0u16; 1024];
    let n = unsafe {
        windows_sys::Win32::Storage::FileSystem::SearchPathW(
            std::ptr::null(),
            file.as_ptr(),
            ext.as_ptr(),
            buf.len() as u32,
            buf.as_mut_ptr(),
            null_mut(),
        )
    };
    (n > 0 && (n as usize) < buf.len()).then(|| from_wide(&buf[..n as usize]))
}

pub fn rect_w(rc: &RECT) -> i32 {
    rc.right - rc.left
}

pub fn rect_h(rc: &RECT) -> i32 {
    rc.bottom - rc.top
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn location_consent() {
        assert!(!location_denied_by(None, None, None, None));
        assert!(!location_denied_by(
            Some(0),
            Some("Allow"),
            Some("Allow"),
            Some("Allow")
        ));
        assert!(location_denied_by(Some(1), None, None, None));
        assert!(location_denied_by(None, Some("Deny"), Some("Allow"), None));
        assert!(location_denied_by(None, None, Some("deny"), None));
        assert!(location_denied_by(None, None, Some("Allow"), Some("Deny")));
    }
}
