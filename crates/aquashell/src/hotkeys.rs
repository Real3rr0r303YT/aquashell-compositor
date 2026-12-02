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

//! Global hotkeys via `RegisterHotKey`: the fixed `[keybindings]` table plus
//! free-form `[[bind]]` entries (any command, program or URL).

use std::cell::RefCell;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};

use aquashell_ipc::Command;

use crate::config::Config;
use crate::wm::actions::WmAction;

const MOD_ALT: u32 = 0x0001;
const MOD_CONTROL: u32 = 0x0002;
const MOD_SHIFT: u32 = 0x0004;
const MOD_WIN: u32 = 0x0008;
const MOD_NOREPEAT: u32 = 0x4000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyAction {
    Launcher,
    Finder,
    Window(WmAction),
    ToggleDock,
    ToggleTopbar,
    ToggleStartMenu,
    ReloadConfig,
    SafeExit,
    /// Make Explorer the shell again (HKCU), start it and quit AquaShell.
    RestoreExplorer,
    /// Any `aquashellctl` command (from `[[bind]]`).
    Command(Command),
    /// Start a program (from `[[bind]]`).
    Exec(String),
    /// Open a file, folder or URL (from `[[bind]]`).
    Open(String),
}

thread_local! {
    static REGISTERED: RefCell<Vec<(i32, HotkeyAction)>> = const { RefCell::new(Vec::new()) };
}

/// Parses e.g. `"ctrl+alt+left"` into `(modifiers, virtual key)`.
pub fn parse(spec: &str) -> Option<(u32, u32)> {
    let mut mods = 0u32;
    let mut key = None;
    for part in spec.split('+').map(|p| p.trim().to_ascii_lowercase()) {
        match part.as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" | "super" | "meta" => mods |= MOD_WIN,
            other => {
                if key.is_some() {
                    return None; // two non-modifier keys
                }
                key = Some(vk_from_name(other)?);
            }
        }
    }
    Some((mods, key?))
}

fn vk_from_name(name: &str) -> Option<u32> {
    let bytes = name.as_bytes();
    if bytes.len() == 1 {
        let c = bytes[0];
        if c.is_ascii_lowercase() {
            return Some(c.to_ascii_uppercase() as u32);
        }
        if c.is_ascii_digit() {
            return Some(c as u32);
        }
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x70 + n - 1);
        }
    }
    Some(match name {
        "space" => 0x20,
        "enter" | "return" => 0x0D,
        "tab" => 0x09,
        "escape" | "esc" => 0x1B,
        "backspace" => 0x08,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "insert" => 0x2D,
        "delete" | "del" => 0x2E,
        _ => return None,
    })
}

fn bindings(cfg: &Config) -> Vec<(String, String, HotkeyAction)> {
    let kb = &cfg.keybindings;
    let fixed: [(&str, &str, HotkeyAction); 16] = [
        ("launcher", &kb.launcher, HotkeyAction::Launcher),
        ("finder", &kb.finder, HotkeyAction::Finder),
        ("center", &kb.center, HotkeyAction::Window(WmAction::Center)),
        (
            "snap_left",
            &kb.snap_left,
            HotkeyAction::Window(WmAction::SnapLeft),
        ),
        (
            "snap_right",
            &kb.snap_right,
            HotkeyAction::Window(WmAction::SnapRight),
        ),
        ("fill", &kb.fill, HotkeyAction::Window(WmAction::Fill)),
        (
            "restore",
            &kb.restore,
            HotkeyAction::Window(WmAction::Restore),
        ),
        (
            "minimize",
            &kb.minimize,
            HotkeyAction::Window(WmAction::Minimize),
        ),
        ("toggle_dock", &kb.toggle_dock, HotkeyAction::ToggleDock),
        (
            "toggle_topbar",
            &kb.toggle_topbar,
            HotkeyAction::ToggleTopbar,
        ),
        (
            "toggle_start_menu",
            &kb.toggle_start_menu,
            HotkeyAction::ToggleStartMenu,
        ),
        (
            "reload_config",
            &kb.reload_config,
            HotkeyAction::ReloadConfig,
        ),
        ("safe_exit", &kb.safe_exit, HotkeyAction::SafeExit),
        (
            "restore_explorer",
            &kb.restore_explorer,
            HotkeyAction::RestoreExplorer,
        ),
        (
            "emergency_restore",
            &kb.emergency_restore,
            HotkeyAction::Command(Command::EmergencyRestore),
        ),
        (
            "control_center",
            &kb.control_center,
            HotkeyAction::Command(Command::ControlCenter),
        ),
    ];
    let mut out: Vec<(String, String, HotkeyAction)> = fixed
        .into_iter()
        .map(|(n, s, a)| (n.to_string(), s.to_string(), a))
        .collect();
    for (i, b) in cfg.bind.iter().enumerate() {
        let action = match b.action.as_str() {
            "exec" => HotkeyAction::Exec(b.arg.clone().unwrap_or_default()),
            "open" => HotkeyAction::Open(b.arg.clone().unwrap_or_default()),
            other => match other.parse::<Command>() {
                Ok(c) => HotkeyAction::Command(c),
                Err(_) => continue, // rejected by config validation already
            },
        };
        out.push((format!("bind[{i}]"), b.keys.clone(), action));
    }
    out
}
/// (Re-)registers all configured hotkeys on `hwnd`. Returns human-readable
/// warnings for bindings that could not be registered.
pub fn register_all(hwnd: HWND, cfg: &Config) -> Vec<String> {
    unregister_all(hwnd);
    let mut warnings = Vec::new();
    let mut registered = Vec::new();
    for (id, (name, spec, action)) in bindings(cfg).into_iter().enumerate() {
        if spec.trim().is_empty() {
            continue;
        }
        let Some((mods, vk)) = parse(&spec) else {
            warnings.push(format!("invalid hotkey for {name}: '{spec}'"));
            continue;
        };
        let id = id as i32 + 1;
        if unsafe { RegisterHotKey(hwnd, id, mods | MOD_NOREPEAT, vk) } == 0 {
            warnings.push(format!(
                "hotkey '{spec}' for {name} is already used by another application"
            ));
        } else {
            registered.push((id, action));
        }
    }
    log::info!("registered {} hotkeys", registered.len());
    for w in &warnings {
        log::warn!("{w}");
    }
    REGISTERED.with(|r| *r.borrow_mut() = registered);
    warnings
}

pub fn unregister_all(hwnd: HWND) {
    let list = REGISTERED.with(|r| std::mem::take(&mut *r.borrow_mut()));
    for (id, _) in list {
        unsafe { UnregisterHotKey(hwnd, id) };
    }
}

pub fn action_for(id: i32) -> Option<HotkeyAction> {
    REGISTERED.with(|r| {
        r.borrow()
            .iter()
            .find(|(i, _)| *i == id)
            .map(|(_, a)| a.clone())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_combos() {
        assert_eq!(parse("ctrl+alt+left"), Some((MOD_CONTROL | MOD_ALT, 0x25)));
        assert_eq!(parse("Alt+Space"), Some((MOD_ALT, 0x20)));
        assert_eq!(parse("win+f12"), Some((MOD_WIN, 0x7B)));
        assert_eq!(
            parse("ctrl+alt+shift+q"),
            Some((MOD_CONTROL | MOD_ALT | MOD_SHIFT, b'Q' as u32))
        );
        assert_eq!(parse("ctrl+a+b"), None);
        assert_eq!(parse("ctrl+alt"), None);
        assert_eq!(parse("ctrl+banana"), None);
    }
}
