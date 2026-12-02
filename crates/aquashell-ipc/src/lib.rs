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

//! Shared IPC protocol between the `aquashell` daemon and `aquashellctl`.
//!
//! The transport is a local named pipe. A client connects, writes exactly one
//! command line terminated by `\n`, and reads the UTF-8 reply until the server
//! closes the pipe. The first reply line is either `ok` or `error: <reason>`;
//! any following lines are the payload.

pub mod shell;

use std::fmt;
use std::str::FromStr;

/// Name of the named pipe the daemon listens on.
pub const PIPE_NAME: &str = r"\\.\pipe\aquashell";

/// Maximum accepted request length in bytes.
pub const MAX_REQUEST_LEN: usize = 1024;

/// Project donation link, shared by the shell UI and the CLI.
pub const SUPPORT_URL: &str = "https://buymeacoffee.com/3rr0r303YT";

/// Creator credit shown in the setup wizard, About card, installer and CLI.
pub const CREATOR_CREDIT: &str = "Made by 3rr0r303YT on TikTok";

/// The creator's TikTok profile.
pub const TIKTOK_URL: &str = "https://www.tiktok.com/@3rr0r303YT";

/// Latest release (installer and zip).
pub const RELEASES_URL: &str =
    "https://github.com/Real3rr0r303YT/aquashell-compositor/releases/latest";

/// Project repository link.
pub const REPO_URL: &str = "https://github.com/Real3rr0r303YT/aquashell-compositor";

/// Every command the daemon understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Ping,
    Version,
    /// List all managed top-level windows.
    List,
    /// Describe the focused window.
    Focused,
    Center,
    SnapLeft,
    SnapRight,
    Fill,
    Restore,
    Minimize,
    Close,
    Launcher,
    /// Toggle the Applications Finder (app grid).
    Finder,
    /// Show the About card.
    About,
    ToggleDock,
    ToggleTopbar,
    Reload,
    /// Show the native taskbar immediately (emergency helper).
    RestoreTaskbar,
    /// Report whether the Start menu is intercepted.
    StartMenu,
    /// Use the native Windows Start menu again (stop intercepting).
    StartMenuNative,
    /// Open the Applications Finder instead of the Start menu.
    StartMenuIntercept,
    /// Toggle the Control Center.
    ControlCenter,
    /// Print Wi-Fi status (radio, SSID, signal).
    Wifi,
    /// Print Bluetooth status (radio, connected devices).
    Bluetooth,
    /// Restore taskbar, work area and Start menu, keep AquaShell running.
    EmergencyRestore,
    /// Wallpaper: `set <image>`, `engine <project>`, `clear`, `status`.
    Wallpaper,
    /// Open the first-run setup wizard.
    Setup,
    /// Shell mode: `status`, `replace`, `restore-explorer`.
    Shell,
    /// Open the AquaShell Settings window.
    Settings,
    /// Show the AquaShell lock screen.
    Lock,
    /// Ask to `restart`, `shutdown` or `logout` (with confirmation).
    Power,
    /// Start an app, shortcut, AppUserModelID, file or URL.
    Open,
    /// Game Mode: `on`, `off`, `toggle`, `status`.
    Gaming,
    /// The AquaShell PIN: `status`, `clear`.
    LockPin,
    Quit,
}

impl Command {
    /// All commands with a short English description, used for `--help`.
    pub const ALL: &'static [(Command, &'static str)] = &[
        (Command::Ping, "Check whether the daemon is running"),
        (Command::Version, "Print the daemon version"),
        (Command::List, "List all managed windows"),
        (Command::Focused, "Show details about the focused window"),
        (Command::Center, "Center the focused window"),
        (
            Command::SnapLeft,
            "Snap the focused window to the left half",
        ),
        (
            Command::SnapRight,
            "Snap the focused window to the right half",
        ),
        (Command::Fill, "Fill the work area with the focused window"),
        (
            Command::Restore,
            "Restore the focused window to a centered default size",
        ),
        (Command::Minimize, "Minimize the focused window"),
        (Command::Close, "Politely ask the focused window to close"),
        (Command::Launcher, "Toggle the quick launcher"),
        (Command::Finder, "Toggle the Applications Finder"),
        (Command::About, "Show the About AquaShell card"),
        (Command::ToggleDock, "Show or hide the dock"),
        (Command::ToggleTopbar, "Show or hide the top bar"),
        (Command::Reload, "Reload aquashell.toml"),
        (
            Command::RestoreTaskbar,
            "Show the native Windows taskbar again",
        ),
        (
            Command::StartMenu,
            "Show whether the Start menu is intercepted",
        ),
        (
            Command::StartMenuNative,
            "Use the native Windows Start menu again",
        ),
        (
            Command::StartMenuIntercept,
            "Open the Finder instead of the Start menu",
        ),
        (Command::ControlCenter, "Toggle the Control Center"),
        (Command::Wifi, "Show the Wi-Fi status"),
        (Command::Bluetooth, "Show the Bluetooth status"),
        (
            Command::EmergencyRestore,
            "Restore taskbar, work area and Start menu now",
        ),
        (
            Command::Wallpaper,
            "wallpaper set <image> | engine <project.json or id> | clear | status",
        ),
        (Command::Setup, "Open the setup wizard (language and mode)"),
        (
            Command::Shell,
            "shell status | replace | restore-explorer (per-user, HKCU only)",
        ),
        (Command::Settings, "Open the AquaShell Settings window"),
        (Command::Lock, "Show the AquaShell lock screen"),
        (
            Command::Power,
            "power restart | shutdown | logout (asks first, 60 s countdown)",
        ),
        (
            Command::Open,
            "open <.exe | .lnk | AppUserModelID | file | URL> (works without Explorer)",
        ),
        (
            Command::Gaming,
            "gaming on | off | toggle | status (Game Mode)",
        ),
        (
            Command::LockPin,
            "lock-pin status | clear (the AquaShell lock screen PIN)",
        ),
        (
            Command::Quit,
            "Exit AquaShell safely and restore the taskbar",
        ),
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Command::Ping => "ping",
            Command::Version => "version",
            Command::List => "list",
            Command::Focused => "focused",
            Command::Center => "center",
            Command::SnapLeft => "snap-left",
            Command::SnapRight => "snap-right",
            Command::Fill => "fill",
            Command::Restore => "restore",
            Command::Minimize => "minimize",
            Command::Close => "close",
            Command::Launcher => "launcher",
            Command::Finder => "finder",
            Command::About => "about",
            Command::ToggleDock => "toggle-dock",
            Command::ToggleTopbar => "toggle-topbar",
            Command::Reload => "reload",
            Command::RestoreTaskbar => "restore-taskbar",
            Command::StartMenu => "start-menu",
            Command::StartMenuNative => "start-menu-native",
            Command::StartMenuIntercept => "start-menu-intercept",
            Command::ControlCenter => "control-center",
            Command::Wifi => "wifi",
            Command::Bluetooth => "bluetooth",
            Command::EmergencyRestore => "emergency-restore",
            Command::Wallpaper => "wallpaper",
            Command::Setup => "setup",
            Command::Shell => "shell",
            Command::Settings => "settings",
            Command::Lock => "lock",
            Command::Power => "power",
            Command::Open => "open",
            Command::Gaming => "gaming",
            Command::LockPin => "lock-pin",
            Command::Quit => "quit",
        }
    }
}

impl fmt::Display for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Command {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let wanted = s.trim().to_ascii_lowercase();
        Command::ALL
            .iter()
            .map(|(c, _)| *c)
            .find(|c| c.as_str() == wanted)
            .ok_or_else(|| format!("unknown command '{}'", s.trim()))
    }
}

/// Builds a successful reply.
pub fn ok_reply(payload: &str) -> String {
    if payload.is_empty() {
        "ok\n".to_string()
    } else {
        format!("ok\n{payload}\n")
    }
}

/// Builds an error reply.
pub fn err_reply(reason: &str) -> String {
    format!("error: {reason}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        for (cmd, _) in Command::ALL {
            assert_eq!(cmd.as_str().parse::<Command>().unwrap(), *cmd);
        }
    }

    #[test]
    fn unknown_is_error() {
        assert!("dance".parse::<Command>().is_err());
    }
}
