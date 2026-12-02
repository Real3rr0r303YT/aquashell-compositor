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

//! Decides which windows AquaShell may touch.
//!
//! System-critical shell surfaces are ALWAYS ignored, regardless of the user
//! configuration: moving or restyling them can freeze or break Explorer.

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindow, GetWindowLongW, GetWindowRect, IsWindow, IsWindowVisible, GWL_EXSTYLE, GWL_STYLE,
    GW_OWNER, WS_CHILD, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

use crate::config::Ignore;

/// Window classes that belong to the Windows shell or security UI.
const SYSTEM_CLASSES: &[&str] = &[
    "Shell_TrayWnd",                       // primary taskbar
    "Shell_SecondaryTrayWnd",              // taskbars on other monitors
    "Progman",                             // desktop
    "WorkerW",                             // desktop / wallpaper host
    "Windows.UI.Core.CoreWindow",          // Start, Search, Action Center, ...
    "XamlExplorerHostIslandWindow",        // Windows 11 shell flyouts, Alt+Tab
    "TopLevelWindowForOverflowXamlIsland", // tray overflow
    "NotifyIconOverflowWindow",            // Windows 10 tray overflow
    "MultitaskingViewFrame",               // Windows 10 Alt+Tab
    "TaskSwitcherWnd",
    "ForegroundStaging",
    "Shell_InputSwitchTopLevelWindow", // input language switcher
    "TaskManagerWindow",               // Task Manager
    "Credential Dialog Xaml Host",     // Windows Hello / credential prompts
    "#32768",                          // menus
    "LockScreenBackstopFrame",
    "Shell_SystemDialog", // system prompts, e.g. "Location is turned off"
];

/// Processes that host system-critical UI.
const SYSTEM_PROCESSES: &[&str] = &[
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "searchapp.exe",
    "searchui.exe",
    "lockapp.exe",
    "logonui.exe",
    "consent.exe", // UAC
    "credentialuibroker.exe",
    "taskmgr.exe",
    "shellhost.exe",
    "textinputhost.exe",
    "screenclippinghost.exe",
    "widgets.exe",
    "pickerhost.exe", // hosts system dialogs and pickers
    "aquashell.exe",
];

/// `true` for shell / security windows that must never be touched.
pub fn is_system_window(class: &str, exe_name: &str) -> bool {
    SYSTEM_CLASSES.iter().any(|c| c.eq_ignore_ascii_case(class))
        || SYSTEM_PROCESSES
            .iter()
            .any(|p| p.eq_ignore_ascii_case(exe_name))
        || class.starts_with("AquaShell.")
}

/// `true` if the user configuration excludes this window.
pub fn is_user_ignored(ignore: &Ignore, class: &str, exe_name: &str, title: &str) -> bool {
    let title_lc = title.to_lowercase();
    ignore.classes.iter().any(|c| c.eq_ignore_ascii_case(class))
        || ignore
            .processes
            .iter()
            .any(|p| p.eq_ignore_ascii_case(exe_name))
        || ignore
            .titles
            .iter()
            .any(|t| !t.is_empty() && title_lc.contains(&t.to_lowercase()))
}

/// Alt+Tab-style heuristic: is this a real, visible application window?
pub fn looks_like_app_window(hwnd: HWND) -> bool {
    unsafe {
        if IsWindow(hwnd) == 0 || IsWindowVisible(hwnd) == 0 {
            return false;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if style & WS_CHILD != 0 {
            return false;
        }
        if ex & WS_EX_TOOLWINDOW != 0 || ex & WS_EX_NOACTIVATE != 0 {
            return false;
        }
        // Owned windows (dialogs, popups) only count if they opt into the taskbar.
        if !GetWindow(hwnd, GW_OWNER).is_null() && ex & WS_EX_APPWINDOW == 0 {
            return false;
        }
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        GetWindowRect(hwnd, &mut rc);
        if rc.right - rc.left <= 1 || rc.bottom - rc.top <= 1 {
            return false;
        }
    }
    !crate::dwm::is_cloaked(hwnd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_windows_are_protected() {
        assert!(is_system_window("Shell_TrayWnd", "explorer.exe"));
        assert!(is_system_window("Whatever", "Taskmgr.exe"));
        assert!(is_system_window("AquaShell.Dock", "x.exe"));
        assert!(is_system_window("Shell_SystemDialog", "PickerHost.exe"));
        assert!(is_system_window("", "pickerhost.exe"));
        // Regular File Explorer windows stay manageable.
        assert!(!is_system_window("CabinetWClass", "explorer.exe"));
    }

    #[test]
    fn user_ignores() {
        let ig = Ignore {
            classes: vec![],
            processes: vec!["Game.exe".into()],
            titles: vec!["secret".into()],
        };
        assert!(is_user_ignored(&ig, "X", "game.exe", ""));
        assert!(is_user_ignored(&ig, "X", "a.exe", "My SECRET doc"));
        assert!(!is_user_ignored(&ig, "X", "a.exe", "Notes"));
    }
}
