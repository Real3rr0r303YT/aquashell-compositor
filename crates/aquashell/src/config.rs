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

//! `aquashell.toml` loading, defaults and live-reload bookkeeping.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use serde::Deserialize;

/// The example configuration shipped with the repository, written to disk on first start.
pub const DEFAULT_CONFIG: &str = include_str!("../../../config/aquashell.toml");

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[derive(Default)]
pub struct Config {
    pub general: General,
    pub theme: Theme,
    pub topbar: TopBar,
    pub dock: Dock,
    pub windows: Windows,
    pub animations: Animations,
    pub launcher: Launcher,
    pub keybindings: Keybindings,
    pub ignore: Ignore,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct General {
    pub hide_taskbar: bool,
    pub show_support_link: bool,
    pub log_level: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Theme {
    pub mode: String,
    pub font: String,
    pub accent: String,
    pub bar_background: String,
    pub bar_foreground: String,
    pub dock_background: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TopBar {
    pub enabled: bool,
    pub height: i32,
    pub opacity: f32,
    pub clock_format: String,
    pub show_battery: bool,
    pub show_window_title: bool,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DockItem {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub args: Option<String>,
    /// Optional icon source (.ico, .exe or .dll); defaults to `path`.
    #[serde(default)]
    pub icon: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Dock {
    pub enabled: bool,
    pub icon_size: i32,
    pub magnification: f32,
    pub show_running: bool,
    pub reserve_space: bool,
    pub margin_bottom: i32,
    pub items: Vec<DockItem>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Windows {
    pub corner_preference: String,
    pub active_border_color: String,
    pub gap: i32,
    pub restore_width: f32,
    pub restore_height: f32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Animations {
    pub enabled: bool,
    pub duration_ms: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Launcher {
    pub width: i32,
    pub max_results: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Keybindings {
    pub launcher: String,
    pub center: String,
    pub snap_left: String,
    pub snap_right: String,
    pub fill: String,
    pub restore: String,
    pub minimize: String,
    pub toggle_dock: String,
    pub toggle_topbar: String,
    pub reload_config: String,
    pub safe_exit: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ignore {
    pub classes: Vec<String>,
    pub processes: Vec<String>,
    pub titles: Vec<String>,
}

impl Default for General {
    fn default() -> Self {
        Self {
            hide_taskbar: false,
            show_support_link: true,
            log_level: "info".into(),
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            mode: "auto".into(),
            font: String::new(),
            accent: "#0A84FF".into(),
            bar_background: String::new(),
            bar_foreground: String::new(),
            dock_background: String::new(),
        }
    }
}

impl Default for TopBar {
    fn default() -> Self {
        Self {
            enabled: true,
            height: 28,
            opacity: 0.94,
            clock_format: "%a %d %b  %H:%M".into(),
            show_battery: true,
            show_window_title: true,
        }
    }
}

impl Default for Dock {
    fn default() -> Self {
        Self {
            enabled: true,
            icon_size: 48,
            magnification: 1.6,
            show_running: true,
            reserve_space: false,
            margin_bottom: 8,
            items: Vec::new(),
        }
    }
}

impl Default for Windows {
    fn default() -> Self {
        Self {
            corner_preference: "round".into(),
            active_border_color: String::new(),
            gap: 8,
            restore_width: 0.6,
            restore_height: 0.7,
        }
    }
}

impl Default for Animations {
    fn default() -> Self {
        Self {
            enabled: true,
            duration_ms: 180,
        }
    }
}

impl Default for Launcher {
    fn default() -> Self {
        Self {
            width: 640,
            max_results: 8,
        }
    }
}

impl Default for Keybindings {
    fn default() -> Self {
        Self {
            launcher: "alt+space".into(),
            center: "ctrl+alt+c".into(),
            snap_left: "ctrl+alt+left".into(),
            snap_right: "ctrl+alt+right".into(),
            fill: "ctrl+alt+enter".into(),
            restore: "ctrl+alt+backspace".into(),
            minimize: "ctrl+alt+m".into(),
            toggle_dock: "ctrl+alt+d".into(),
            toggle_topbar: "ctrl+alt+t".into(),
            reload_config: "ctrl+alt+r".into(),
            safe_exit: "ctrl+alt+shift+q".into(),
        }
    }
}

impl Config {
    /// Parses and validates a configuration string.
    pub fn parse(text: &str) -> Result<Config, String> {
        let mut cfg: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        cfg.sanitize();
        Ok(cfg)
    }

    /// Clamps values into safe ranges so a typo can never break the desktop.
    fn sanitize(&mut self) {
        self.topbar.height = self.topbar.height.clamp(20, 64);
        self.topbar.opacity = self.topbar.opacity.clamp(0.3, 1.0);
        self.dock.icon_size = self.dock.icon_size.clamp(16, 128);
        self.dock.magnification = self.dock.magnification.clamp(1.0, 2.5);
        self.dock.margin_bottom = self.dock.margin_bottom.clamp(0, 200);
        self.windows.gap = self.windows.gap.clamp(0, 100);
        self.windows.restore_width = self.windows.restore_width.clamp(0.2, 1.0);
        self.windows.restore_height = self.windows.restore_height.clamp(0.2, 1.0);
        self.animations.duration_ms = self.animations.duration_ms.clamp(0, 1000);
        self.launcher.width = self.launcher.width.clamp(320, 1600);
        self.launcher.max_results = self.launcher.max_results.clamp(1, 20);
    }

    pub fn log_level(&self) -> log::LevelFilter {
        match self.general.log_level.to_ascii_lowercase().as_str() {
            "error" => log::LevelFilter::Error,
            "warn" | "warning" => log::LevelFilter::Warn,
            "debug" => log::LevelFilter::Debug,
            "trace" => log::LevelFilter::Trace,
            _ => log::LevelFilter::Info,
        }
    }
}

/// Parses `#RRGGBB` into a Win32 `COLORREF` (0x00BBGGRR).
pub fn parse_color(s: &str) -> Option<u32> {
    let hex = s.trim().strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    let (r, g, b) = ((v >> 16) & 0xFF, (v >> 8) & 0xFF, v & 0xFF);
    Some(r | (g << 8) | (b << 16))
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

fn env_dir(var: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `%APPDATA%\AquaShell` - roaming, user-editable configuration.
pub fn config_dir() -> PathBuf {
    env_dir("APPDATA").join("AquaShell")
}

/// `%LOCALAPPDATA%\AquaShell` - logs and runtime state.
pub fn state_dir() -> PathBuf {
    env_dir("LOCALAPPDATA").join("AquaShell")
}

pub fn default_config_path() -> PathBuf {
    config_dir().join("aquashell.toml")
}

// ---------------------------------------------------------------------------
// Live configuration
// ---------------------------------------------------------------------------

struct Store {
    path: PathBuf,
    current: Rc<Config>,
    modified: Option<SystemTime>,
}

thread_local! {
    static STORE: RefCell<Option<Store>> = const { RefCell::new(None) };
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Loads the config (creating the default file if missing). Never fails:
/// on errors the built-in defaults are used and the problem is logged.
pub fn init(path: PathBuf) -> Rc<Config> {
    if !path.exists() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match std::fs::write(&path, DEFAULT_CONFIG) {
            Ok(()) => log::info!("created default config at {}", path.display()),
            Err(e) => log::warn!("could not create {}: {e}", path.display()),
        }
    }
    let cfg = match std::fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|t| Config::parse(&t))
    {
        Ok(c) => c,
        Err(e) => {
            log::error!("invalid config {}: {e} - using defaults", path.display());
            Config::parse(DEFAULT_CONFIG).unwrap_or_default()
        }
    };
    let cfg = Rc::new(cfg);
    let modified = mtime(&path);
    STORE.with(|s| {
        *s.borrow_mut() = Some(Store {
            path,
            current: cfg.clone(),
            modified,
        })
    });
    cfg
}

/// The active configuration.
pub fn current() -> Rc<Config> {
    STORE
        .with(|s| s.borrow().as_ref().map(|s| s.current.clone()))
        .unwrap_or_default()
}

pub fn path() -> PathBuf {
    STORE
        .with(|s| s.borrow().as_ref().map(|s| s.path.clone()))
        .unwrap_or_else(default_config_path)
}

/// Outcome of a reload attempt.
pub enum Reload {
    Unchanged,
    Applied(Rc<Config>),
    Failed(String),
}

/// Reloads if the file changed on disk (or unconditionally when `force`).
pub fn reload(force: bool) -> Reload {
    STORE.with(|s| {
        let mut guard = s.borrow_mut();
        let Some(store) = guard.as_mut() else {
            return Reload::Unchanged;
        };
        let now = mtime(&store.path);
        if !force && now == store.modified {
            return Reload::Unchanged;
        }
        store.modified = now;
        match std::fs::read_to_string(&store.path)
            .map_err(|e| e.to_string())
            .and_then(|t| Config::parse(&t))
        {
            Ok(cfg) => {
                store.current = Rc::new(cfg);
                Reload::Applied(store.current.clone())
            }
            Err(e) => Reload::Failed(e),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_config_is_valid() {
        let cfg = Config::parse(DEFAULT_CONFIG).expect("config/aquashell.toml must parse");
        assert!(!cfg.dock.items.is_empty());
    }

    #[test]
    fn colors() {
        assert_eq!(parse_color("#0A84FF"), Some(0x00FF840A));
        assert_eq!(parse_color("nope"), None);
    }

    #[test]
    fn values_are_clamped() {
        let cfg = Config::parse("[topbar]\nheight = 999\n").unwrap();
        assert_eq!(cfg.topbar.height, 64);
    }
}
