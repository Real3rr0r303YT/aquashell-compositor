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

//! `aquashell.toml` loading, defaults, validation and live-reload bookkeeping.
//!
//! The schema is intentionally "rice-friendly": almost every size, gap,
//! radius, color and position is configurable, but every value is validated
//! and clamped so a typo can never break the desktop. Invalid files are
//! rejected as a whole and the last working configuration stays active.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use serde::{Deserialize, Deserializer};

/// The example configuration shipped with the repository, written to disk on first start.
pub const DEFAULT_CONFIG: &str = include_str!("../../../config/aquashell.toml");

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub general: General,
    #[serde(alias = "theme")]
    pub appearance: Appearance,
    pub icons: Icons,
    pub topbar: TopBar,
    pub dock: Dock,
    pub finder: Finder,
    pub launcher: Launcher,
    pub windows: Windows,
    pub animations: Animations,
    pub keybindings: Keybindings,
    /// Free-form key bindings: `[[bind]]` tables.
    pub bind: Vec<Bind>,
    /// Window rules: `[[rules]]` tables.
    pub rules: Vec<Rule>,
    pub ignore: Ignore,
    pub wallpaper: Wallpaper,
    pub gaming: Gaming,
    pub lockscreen: LockScreen,
}

/// `[lockscreen]`: how the AquaShell lock and login screen unlocks.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LockScreen {
    /// `"windows_hello_and_password"`, `"auto_or_pin"` or `"pin_or_click"`.
    pub unlock_mode: String,
    /// The AquaShell PIN as a salted PBKDF2 hash (see `passcode.rs`);
    /// empty when no PIN is set.
    pub pin_hash: String,
    /// Open the Windows Hello dialog as soon as the lock screen appears.
    pub hello_auto_prompt: bool,
}

impl Default for LockScreen {
    fn default() -> Self {
        Self {
            unlock_mode: "windows_hello_and_password".into(),
            pin_hash: String::new(),
            hello_auto_prompt: false,
        }
    }
}

/// `[gaming]`: Game Mode.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Gaming {
    /// Turn Game Mode on while a fullscreen game is in the foreground.
    pub auto_enable: bool,
    /// Run the game in front at high priority while Game Mode is on.
    pub boost_priority: bool,
    /// Hide the top bar and the dock while a fullscreen game is in front.
    pub hide_bars: bool,
    /// Show the "Game Mode On" pill when Game Mode switches.
    pub show_pill: bool,
}

impl Default for Gaming {
    fn default() -> Self {
        Self {
            auto_enable: true,
            boost_priority: true,
            hide_bars: true,
            show_pill: true,
        }
    }
}

/// `[wallpaper]`: static images and Wallpaper Engine scenes.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Wallpaper {
    /// "windows" (keep the current wallpaper), "image" or "wallpaper_engine".
    pub mode: String,
    /// Image for `mode = "image"` (.png, .jpg, .jpeg, .bmp, .webp).
    #[serde(alias = "path")]
    pub image_path: String,
    /// "fill", "fit", "stretch", "center" or "span".
    pub fit: String,
    /// Path to wallpaper64.exe / wallpaper32.exe; empty = auto-detect via Steam.
    pub wallpaper_engine_exe: String,
    /// project.json path, project folder or workshop id.
    pub wallpaper_engine_project: String,
    /// Re-apply the image or scene every time AquaShell starts.
    pub apply_on_start: bool,
    /// Tint the glass from the wallpaper's colors and keep text contrast.
    pub adapt_glass: bool,
}

impl Default for Wallpaper {
    fn default() -> Self {
        Self {
            mode: "windows".into(),
            image_path: String::new(),
            fit: "fill".into(),
            wallpaper_engine_exe: String::new(),
            wallpaper_engine_project: String::new(),
            apply_on_start: true,
            adapt_glass: true,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct General {
    pub hide_taskbar: bool,
    pub show_support_link: bool,
    pub log_level: String,
    /// Open the Applications Finder instead of the Windows Start menu when
    /// the Windows key is pressed on its own.
    pub intercept_start_menu: bool,
    /// Also replace Ctrl+Esc (the other Start menu shortcut).
    pub intercept_ctrl_esc: bool,
    /// UI language: "en" or "de".
    pub language: String,
    /// "overlay" (Explorer keeps running) or "replace_shell" (AquaShell is
    /// this user's Windows shell, set in HKCU only).
    pub mode: String,
    /// The first-run setup wizard has been completed or skipped.
    pub setup_done: bool,
    /// Show the AquaShell login screen first when AquaShell starts as the
    /// shell at sign-in (`mode = "replace_shell"`).
    pub show_login_screen_on_boot: bool,
    /// Ask for the password on the login screen at sign-in. Windows has
    /// already signed the user in at that point, so by default a click or
    /// Enter unlocks it.
    pub require_password_on_boot: bool,
    /// Ask for the password when the lock screen is opened later
    /// (`aquashellctl lock`, the menu, `aquashell --lock`).
    pub require_password_on_lock: bool,
    /// Replaced by `show_login_screen_on_boot` in 0.6 and ignored: the 0.5
    /// config template always wrote `false` here.
    #[serde(rename = "lock_on_start")]
    #[allow(dead_code)]
    pub legacy_lock_on_start: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Appearance {
    /// "auto", "light", "dark" or "clear".
    pub mode: String,
    pub font: String,
    pub accent: String,
    /// "strong" (acrylic), "light" (classic blur) or "off"; `true` / `false`
    /// are accepted as "strong" / "off".
    #[serde(deserialize_with = "blur_setting")]
    pub glass_blur: String,
    /// Shortcut for `[icons] style` ("standard", "clear", "tinted", "dark").
    pub icon_style: String,
    /// Theme preset: "none", "tahoe", "graphite", "midnight", "aqua", "nord"
    /// or "sunset". Fills accent and tints that are not set explicitly.
    pub preset: String,
    /// Solid, opaque surfaces (accessibility / performance).
    pub reduced_transparency: bool,
    /// Bright "specular" light edges on glass surfaces.
    pub specular: bool,
    /// Default corner radius for all glass surfaces.
    pub corner_radius: i32,
    /// Optional glass tints as "#RRGGBBAA".
    pub tint_light: String,
    pub tint_dark: String,
    pub tint_clear: String,
    /// Optional text color override "#RRGGBB".
    pub text_color: String,
    // Legacy v0.1 keys (still accepted).
    pub bar_background: String,
    pub bar_foreground: String,
    pub dock_background: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Icons {
    /// "standard", "clear", "tinted" or "dark".
    pub style: String,
    /// Draw a uniform rounded "squircle" plate behind every icon.
    pub plates: bool,
    /// Use AquaShell's own squircle artwork for Windows' built-in apps
    /// (File Explorer, Edge, Terminal, Settings, Calculator, ...).
    pub builtin_set: bool,
    /// Folder with your own PNG icons for the built-in set (`finder.png`,
    /// `safari.png`, `terminal.png`, ...). Empty: `%APPDATA%\AquaShell\icons`.
    pub custom_dir: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TopBar {
    pub enabled: bool,
    /// "top" or "bottom".
    pub position: String,
    pub height: i32,
    /// Gap around the bar; > 0 turns it into a floating pill.
    pub margin: i32,
    /// Corner radius, -1 = automatic.
    pub radius: i32,
    /// Strength of the glass tint, 0.3 .. 1.0.
    pub opacity: f32,
    pub clock_format: String,
    pub show_battery: bool,
    pub show_window_title: bool,
    /// Classic app menus (File, Edit, View, Window, Help) next to the app name.
    pub show_app_menus: bool,
    /// Module order on the left side (see `TOPBAR_MODULES`).
    pub modules_left: Vec<String>,
    /// Module order on the right side (see `TOPBAR_MODULES`).
    pub modules_right: Vec<String>,
    /// Seconds between Wi-Fi / Bluetooth / volume status refreshes.
    pub status_interval_s: u32,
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
    /// "bottom", "top", "left" or "right".
    pub position: String,
    pub icon_size: i32,
    /// Hover magnification: `true` / `false`, or a factor (legacy). After
    /// loading this always holds the effective factor (1.0 = off).
    #[serde(deserialize_with = "magnification_setting")]
    pub magnification: f32,
    /// Factor used when `magnification = true`.
    pub magnification_scale: f32,
    /// Slide the dock out of view until the pointer touches the screen edge.
    pub auto_hide: bool,
    pub auto_hide_delay_ms: u32,
    pub spacing: i32,
    pub padding: i32,
    /// Corner radius, -1 = automatic.
    #[serde(alias = "corner_radius")]
    pub radius: i32,
    /// Distance from the screen edge.
    #[serde(alias = "margin_bottom", alias = "floating_margin")]
    pub margin: i32,
    #[serde(alias = "show_running_indicators")]
    pub show_running: bool,
    /// Show recently used apps that are not pinned (after the separator).
    pub show_recents: bool,
    pub recents_count: usize,
    /// Show the Recycle Bin at the end of the dock.
    pub show_trash: bool,
    /// Reserve the dock's screen space so maximized windows end above it.
    pub reserve_space: bool,
    #[serde(alias = "pinned_apps")]
    pub items: Vec<DockItem>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Finder {
    pub icon_size: i32,
    /// 0 = as many as fit.
    pub columns: i32,
    pub spacing: i32,
    /// Size relative to the screen (0.3 .. 1.0).
    pub width: f32,
    pub height: f32,
    pub radius: i32,
    pub show_labels: bool,
    /// Page-wise navigation (like Launchpad) instead of continuous scrolling.
    pub paging: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Launcher {
    pub width: i32,
    pub max_results: usize,
    pub radius: i32,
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
    /// "ease-out", "ease-in-out", "linear" or "spring".
    pub easing: String,
    /// Open/close animation of the Finder, launcher and popovers.
    pub overlay_ms: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Keybindings {
    pub launcher: String,
    pub finder: String,
    pub center: String,
    pub snap_left: String,
    pub snap_right: String,
    pub fill: String,
    pub restore: String,
    pub minimize: String,
    pub toggle_dock: String,
    pub toggle_topbar: String,
    pub toggle_start_menu: String,
    pub reload_config: String,
    pub safe_exit: String,
    /// Restores taskbar, work area and Start menu immediately, keeps running.
    pub emergency_restore: String,
    /// Anti-brick hotkey: Explorer becomes the shell again, AquaShell quits.
    pub restore_explorer: String,
    pub control_center: String,
}

/// `[[bind]]`: any key combination to any action.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Bind {
    pub keys: String,
    /// An `aquashellctl` command name, or "exec" / "open".
    pub action: String,
    /// Program / URL for "exec" and "open".
    #[serde(default)]
    pub arg: Option<String>,
}

/// `[[rules]]`: applied when a matching window appears.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Rule {
    /// Executable name glob, e.g. "code.exe" or "*steam*".
    pub app: Option<String>,
    /// Window class glob.
    pub class: Option<String>,
    /// Window title glob.
    pub title: Option<String>,
    /// "ignore", "center", "snap-left", "snap-right", "fill", "restore" or "float".
    pub action: Option<String>,
    /// Per-window corner override (Windows 11): "default", "round", "small", "none".
    pub corners: Option<String>,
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
            intercept_start_menu: true,
            intercept_ctrl_esc: true,
            language: "en".into(),
            mode: "overlay".into(),
            setup_done: false,
            show_login_screen_on_boot: true,
            require_password_on_boot: false,
            require_password_on_lock: true,
            legacy_lock_on_start: None,
        }
    }
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            mode: "auto".into(),
            font: String::new(),
            accent: "#0A84FF".into(),
            glass_blur: "strong".into(),
            icon_style: String::new(),
            preset: "none".into(),
            reduced_transparency: false,
            specular: true,
            corner_radius: 16,
            tint_light: String::new(),
            tint_dark: String::new(),
            tint_clear: String::new(),
            text_color: String::new(),
            bar_background: String::new(),
            bar_foreground: String::new(),
            dock_background: String::new(),
        }
    }
}

impl Default for Icons {
    fn default() -> Self {
        Self {
            style: "standard".into(),
            plates: false,
            builtin_set: true,
            custom_dir: String::new(),
        }
    }
}

impl Default for TopBar {
    fn default() -> Self {
        Self {
            enabled: true,
            position: "top".into(),
            height: 30,
            margin: 0,
            radius: -1,
            opacity: 1.0,
            clock_format: "%a %b %-d  %-I:%M %p".into(),
            show_battery: true,
            show_window_title: true,
            show_app_menus: true,
            modules_left: vec!["menu".into(), "app".into(), "appmenu".into()],
            modules_right: [
                "wifi",
                "bluetooth",
                "volume",
                "battery",
                "spotlight",
                "controlcenter",
                "clock",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            status_interval_s: 5,
        }
    }
}

impl Default for Dock {
    fn default() -> Self {
        Self {
            enabled: true,
            position: "bottom".into(),
            icon_size: 48,
            magnification: 1.6,
            magnification_scale: 1.6,
            auto_hide: false,
            auto_hide_delay_ms: 300,
            spacing: 6,
            padding: 9,
            radius: -1,
            margin: 8,
            show_running: true,
            show_recents: true,
            recents_count: 3,
            show_trash: true,
            reserve_space: true,
            items: Vec::new(),
        }
    }
}

impl Default for Finder {
    fn default() -> Self {
        Self {
            icon_size: 72,
            columns: 0,
            spacing: 26,
            width: 0.82,
            height: 0.82,
            radius: -1,
            show_labels: true,
            paging: true,
        }
    }
}

impl Default for Launcher {
    fn default() -> Self {
        Self {
            width: 640,
            max_results: 8,
            radius: -1,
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
            easing: "ease-out".into(),
            overlay_ms: 160,
        }
    }
}

impl Default for Keybindings {
    fn default() -> Self {
        Self {
            launcher: "alt+space".into(),
            finder: "ctrl+alt+a".into(),
            center: "ctrl+alt+c".into(),
            snap_left: "ctrl+alt+left".into(),
            snap_right: "ctrl+alt+right".into(),
            fill: "ctrl+alt+enter".into(),
            restore: "ctrl+alt+backspace".into(),
            minimize: "ctrl+alt+m".into(),
            toggle_dock: "ctrl+alt+d".into(),
            toggle_topbar: "ctrl+alt+t".into(),
            toggle_start_menu: "ctrl+alt+shift+s".into(),
            reload_config: "ctrl+alt+r".into(),
            safe_exit: "ctrl+alt+shift+q".into(),
            emergency_restore: "ctrl+alt+shift+backspace".into(),
            restore_explorer: "ctrl+alt+shift+e".into(),
            control_center: "ctrl+alt+o".into(),
        }
    }
}

/// Modules the top bar knows.
pub const TOPBAR_MODULES: &[&str] = &[
    "menu",
    "app",
    "appmenu",
    "title",
    "wifi",
    "bluetooth",
    "volume",
    "battery",
    "spotlight",
    "controlcenter",
    "clock",
    "status",
];

/// Theme presets: (name, accent, light tint, dark tint).
pub const PRESETS: &[(&str, &str, &str, &str)] = &[
    ("tahoe", "#0A84FF", "#F6F7FA70", "#1C1D2270"),
    ("graphite", "#8E8E93", "#EDEDED78", "#1E1E1E80"),
    ("midnight", "#5E5CE6", "#E6E8F070", "#0B0D1A88"),
    ("aqua", "#30B0C7", "#E8F7FA70", "#0E2A3080"),
    ("nord", "#88C0D0", "#ECEFF478", "#2E344080"),
    ("sunset", "#FF9F0A", "#FFF3E870", "#2A1A1480"),
];

fn blur_setting<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Bool(bool),
        Text(String),
    }
    Ok(match Raw::deserialize(d)? {
        Raw::Bool(true) => "strong".into(),
        Raw::Bool(false) => "off".into(),
        Raw::Text(t) => t,
    })
}

/// `true` -> 0.0 (meaning "use magnification_scale"), `false` -> 1.0.
fn magnification_setting<'de, D: Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Bool(bool),
        Int(i64),
        Float(f64),
    }
    Ok(match Raw::deserialize(d)? {
        Raw::Bool(true) => 0.0,
        Raw::Bool(false) => 1.0,
        Raw::Int(i) => i as f32,
        Raw::Float(f) => f as f32,
    })
}

/// Actions a `[[rules]]` entry may use.
pub const RULE_ACTIONS: &[&str] = &[
    "ignore",
    "center",
    "snap-left",
    "snap-right",
    "fill",
    "restore",
    "float",
];

fn one_of(field: &str, value: &str, allowed: &[&str]) -> Result<(), String> {
    if allowed.iter().any(|a| a.eq_ignore_ascii_case(value.trim())) {
        Ok(())
    } else {
        Err(format!(
            "{field} = \"{value}\" is not valid (expected one of: {})",
            allowed.join(", ")
        ))
    }
}

impl Config {
    /// Parses, validates and clamps a configuration string.
    pub fn parse(text: &str) -> Result<Config, String> {
        let mut cfg: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        cfg.validate()?;
        cfg.sanitize();
        Ok(cfg)
    }

    /// Rejects values that would otherwise be silently misread.
    fn validate(&self) -> Result<(), String> {
        one_of("general.language", &self.general.language, &["en", "de"])?;
        one_of(
            "general.mode",
            &self.general.mode,
            &["overlay", "replace_shell"],
        )?;
        one_of(
            "appearance.mode",
            &self.appearance.mode,
            &["auto", "light", "dark", "clear"],
        )?;
        one_of(
            "appearance.glass_blur",
            &self.appearance.glass_blur,
            &["strong", "light", "off"],
        )?;
        one_of(
            "icons.style",
            &self.icons.style,
            &["standard", "clear", "tinted", "dark"],
        )?;
        one_of("topbar.position", &self.topbar.position, &["top", "bottom"])?;
        one_of(
            "dock.position",
            &self.dock.position,
            &["bottom", "top", "left", "right"],
        )?;
        if !self.appearance.icon_style.trim().is_empty() {
            one_of(
                "appearance.icon_style",
                &self.appearance.icon_style,
                &["standard", "clear", "tinted", "dark"],
            )?;
        }
        one_of(
            "wallpaper.mode",
            &self.wallpaper.mode,
            &["windows", "image", "wallpaper_engine"],
        )?;
        one_of(
            "wallpaper.fit",
            &self.wallpaper.fit,
            &["fill", "fit", "stretch", "center", "span"],
        )?;
        let presets: Vec<&str> = std::iter::once("none")
            .chain(PRESETS.iter().map(|p| p.0))
            .collect();
        one_of("appearance.preset", &self.appearance.preset, &presets)?;
        for m in self
            .topbar
            .modules_left
            .iter()
            .chain(&self.topbar.modules_right)
        {
            one_of("topbar module", m, TOPBAR_MODULES)?;
        }
        one_of(
            "animations.easing",
            &self.animations.easing,
            &["ease-out", "ease-in-out", "linear", "spring"],
        )?;
        one_of(
            "windows.corner_preference",
            &self.windows.corner_preference,
            &["default", "round", "small", "none"],
        )?;
        for (i, rule) in self.rules.iter().enumerate() {
            if rule.app.is_none() && rule.class.is_none() && rule.title.is_none() {
                return Err(format!(
                    "rules[{i}] needs at least one of app, class or title"
                ));
            }
            if let Some(a) = &rule.action {
                one_of(&format!("rules[{i}].action"), a, RULE_ACTIONS)?;
            }
            if let Some(c) = &rule.corners {
                one_of(
                    &format!("rules[{i}].corners"),
                    c,
                    &["default", "round", "small", "none"],
                )?;
            }
        }
        for (i, b) in self.bind.iter().enumerate() {
            if crate::hotkeys::parse(&b.keys).is_none() {
                return Err(format!(
                    "bind[{i}].keys = \"{}\" is not a valid key combination",
                    b.keys
                ));
            }
            match b.action.as_str() {
                "exec" | "open" => {
                    if b.arg.as_deref().map_or(true, |a| a.trim().is_empty()) {
                        return Err(format!(
                            "bind[{i}] with action \"{}\" needs an arg",
                            b.action
                        ));
                    }
                }
                other => {
                    other
                        .parse::<aquashell_ipc::Command>()
                        .map_err(|e| format!("bind[{i}].action: {e}"))?;
                }
            }
        }
        for color in [
            &self.appearance.accent,
            &self.appearance.text_color,
            &self.appearance.tint_light,
            &self.appearance.tint_dark,
            &self.appearance.tint_clear,
            &self.appearance.bar_background,
            &self.appearance.bar_foreground,
            &self.appearance.dock_background,
            &self.windows.active_border_color,
        ] {
            if !color.trim().is_empty() && parse_rgba(color).is_none() {
                return Err(format!(
                    "\"{color}\" is not a color (use #RRGGBB or #RRGGBBAA)"
                ));
            }
        }
        Ok(())
    }

    /// Clamps values into safe ranges so a typo can never break the desktop.
    fn sanitize(&mut self) {
        self.general.language = self.general.language.trim().to_ascii_lowercase();
        self.general.mode = self.general.mode.trim().to_ascii_lowercase();
        self.appearance.corner_radius = self.appearance.corner_radius.clamp(0, 40);
        self.topbar.height = self.topbar.height.clamp(20, 64);
        self.topbar.margin = self.topbar.margin.clamp(0, 60);
        self.topbar.radius = self.topbar.radius.clamp(-1, 40);
        self.topbar.opacity = self.topbar.opacity.clamp(0.3, 1.0);
        self.dock.icon_size = self.dock.icon_size.clamp(16, 128);
        self.dock.magnification_scale = self.dock.magnification_scale.clamp(1.0, 2.5);
        if self.dock.magnification == 0.0 {
            self.dock.magnification = self.dock.magnification_scale;
        }
        self.dock.magnification = self.dock.magnification.clamp(1.0, 2.5);
        self.dock.auto_hide_delay_ms = self.dock.auto_hide_delay_ms.clamp(0, 5000);
        self.dock.recents_count = self.dock.recents_count.clamp(0, 10);
        self.topbar.status_interval_s = self.topbar.status_interval_s.clamp(1, 120);
        self.dock.spacing = self.dock.spacing.clamp(0, 40);
        self.dock.padding = self.dock.padding.clamp(2, 40);
        self.dock.radius = self.dock.radius.clamp(-1, 60);
        self.dock.margin = self.dock.margin.clamp(0, 200);
        self.finder.icon_size = self.finder.icon_size.clamp(32, 160);
        self.finder.columns = self.finder.columns.clamp(0, 16);
        self.finder.spacing = self.finder.spacing.clamp(4, 80);
        self.finder.width = self.finder.width.clamp(0.3, 1.0);
        self.finder.height = self.finder.height.clamp(0.3, 1.0);
        self.finder.radius = self.finder.radius.clamp(-1, 60);
        self.launcher.width = self.launcher.width.clamp(320, 1600);
        self.launcher.max_results = self.launcher.max_results.clamp(1, 20);
        self.launcher.radius = self.launcher.radius.clamp(-1, 40);
        self.windows.gap = self.windows.gap.clamp(0, 100);
        self.windows.restore_width = self.windows.restore_width.clamp(0.2, 1.0);
        self.windows.restore_height = self.windows.restore_height.clamp(0.2, 1.0);
        self.animations.duration_ms = self.animations.duration_ms.clamp(0, 1000);
        self.animations.overlay_ms = self.animations.overlay_ms.clamp(0, 1000);
        for s in [
            &mut self.appearance.mode,
            &mut self.appearance.glass_blur,
            &mut self.icons.style,
            &mut self.topbar.position,
            &mut self.dock.position,
            &mut self.animations.easing,
            &mut self.appearance.icon_style,
            &mut self.appearance.preset,
            &mut self.wallpaper.mode,
            &mut self.wallpaper.fit,
        ] {
            *s = s.trim().to_ascii_lowercase();
        }
        for m in self
            .topbar
            .modules_left
            .iter_mut()
            .chain(self.topbar.modules_right.iter_mut())
        {
            *m = m.trim().to_ascii_lowercase();
        }
        if !self.appearance.icon_style.is_empty() {
            self.icons.style = self.appearance.icon_style.clone();
        }
        if let Some(&(_, accent, light, dark)) =
            PRESETS.iter().find(|p| p.0 == self.appearance.preset)
        {
            if self.appearance.accent.trim().is_empty() || self.appearance.accent == "#0A84FF" {
                self.appearance.accent = accent.into();
            }
            if self.appearance.tint_light.trim().is_empty() {
                self.appearance.tint_light = light.into();
            }
            if self.appearance.tint_dark.trim().is_empty() {
                self.appearance.tint_dark = dark.into();
            }
        }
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

    /// Effective radius: explicit value or the global default.
    pub fn radius(&self, explicit: i32) -> i32 {
        if explicit >= 0 {
            explicit
        } else {
            self.appearance.corner_radius
        }
    }
}

/// Parses `#RRGGBB` or `#RRGGBBAA` into `(r, g, b, a)`.
pub fn parse_rgba(s: &str) -> Option<(u8, u8, u8, u8)> {
    let hex = s.trim().strip_prefix('#')?;
    let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
    match hex.len() {
        6 => Some((byte(0)?, byte(2)?, byte(4)?, 255)),
        8 => Some((byte(0)?, byte(2)?, byte(4)?, byte(6)?)),
        _ => None,
    }
}

/// Parses `#RRGGBB` into a Win32 `COLORREF` (0x00BBGGRR).
pub fn parse_color(s: &str) -> Option<u32> {
    let (r, g, b, _) = parse_rgba(s)?;
    Some(r as u32 | ((g as u32) << 8) | ((b as u32) << 16))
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
    migrate_file(&path);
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

/// Default lines of earlier versions that are updated when they were never
/// edited: (old text, new text). A line the user changed is left alone.
const MIGRATIONS: &[(&str, &str)] = &[
    (
    // Up to 0.9.1 maximized windows covered the dock by default.
    "# Reserve screen space so maximized windows do not cover the dock.\nreserve_space = false",
    "# Keep maximized windows above the dock: its screen space is reserved like\n# the macOS Dock's. Turn off to let windows use the full height behind it.\nreserve_space = true",
), (
    // Up to 0.9.2 the Windows key opened the native Start menu by default.
    "# Replace the Windows Start menu: a lone press of the Windows key opens the\n# Applications Finder instead. Win+<key> shortcuts (Win+L, Win+Tab, Win+D,\n# Win+Shift+S, ...) keep working, nothing in Windows is modified, and the\n# native Start menu is back the moment AquaShell exits or you run\n# `aquashellctl start-menu-native`.\nintercept_start_menu = false",
    "# Replace the Windows Start menu (on by default): a lone press of the Windows\n# key opens the Applications Finder instead. Win+<key> shortcuts (Win+L,\n# Win+Tab, Win+D, Win+Shift+S, ...) keep working, nothing in Windows is\n# modified, and the native Start menu is back the moment AquaShell exits,\n# you press Ctrl+Alt+Shift+S or you run `aquashellctl start-menu-native`.\nintercept_start_menu = true",
)];

/// Applies [`MIGRATIONS`] to a config file's text. `None` when nothing changed.
pub fn migrate_text(text: &str) -> Option<String> {
    let crlf = text.contains("\r\n");
    let mut out = text.replace("\r\n", "\n");
    let mut changed = false;
    for (old, new) in MIGRATIONS {
        if out.contains(old) {
            out = out.replacen(old, new, 1);
            changed = true;
        }
    }
    if !changed {
        return None;
    }
    Some(if crlf { out.replace('\n', "\r\n") } else { out })
}

/// Updates untouched defaults of earlier versions in the config file.
fn migrate_file(path: &Path) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let Some(new) = migrate_text(&text) else {
        return;
    };
    if Config::parse(&new).is_err() {
        return;
    }
    match std::fs::write(path, new) {
        Ok(()) => log::info!(
            "updated default settings of an earlier version in {}",
            path.display()
        ),
        Err(e) => log::warn!("could not update {}: {e}", path.display()),
    }
}

/// Writes `key = value` pairs into `[section]` of the config file (strings
/// are quoted and escaped, `true` / `false` stay bare), validates the result
/// and reloads. The file is left untouched when the result would be invalid.
pub fn persist(section: &str, pairs: &[(&str, String)]) -> Result<(), String> {
    let path = path();
    let mut text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    for (key, value) in pairs {
        text = if value == "true" || value == "false" {
            crate::ui::controlcenter::set_toml_value(&text, &[section], key, value)
        } else {
            crate::ui::controlcenter::set_toml_key(
                &text,
                &[section],
                key,
                &crate::wallpaper::toml_escape(value),
            )
        };
    }
    Config::parse(&text).map_err(|e| format!("config would be invalid: {e}"))?;
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    crate::app::reload_config(true);
    Ok(())
}

/// Like [`persist`] for one value written as-is (a number or boolean).
pub fn persist_raw(section: &str, key: &str, raw: &str) -> Result<(), String> {
    let path = path();
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let text = crate::ui::controlcenter::set_toml_value(&text, &[section], key, raw);
    Config::parse(&text).map_err(|e| format!("config would be invalid: {e}"))?;
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    crate::app::reload_config(true);
    Ok(())
}

/// Replaces the config file with the defaults, keeping language, mode and
/// the finished setup. The old file is kept as `aquashell.toml.bak`.
pub fn reset_to_defaults() -> Result<(), String> {
    let path = path();
    let cur = current();
    if path.exists() {
        std::fs::copy(&path, path.with_extension("toml.bak")).map_err(|e| e.to_string())?;
    }
    let set = crate::ui::controlcenter::set_toml_key;
    let mut text = DEFAULT_CONFIG.to_string();
    text = set(&text, &["general"], "language", &cur.general.language);
    text = set(&text, &["general"], "mode", &cur.general.mode);
    text = crate::ui::controlcenter::set_toml_value(&text, &["general"], "setup_done", "true");
    Config::parse(&text).map_err(|e| format!("default config is invalid: {e}"))?;
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    crate::app::reload_config(true);
    Ok(())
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
        assert!(!cfg.rules.is_empty());
    }

    #[test]
    fn old_dock_default_is_migrated() {
        let old = "[dock]\n# Reserve screen space so maximized windows do not cover the dock.\nreserve_space = false\n";
        let new = migrate_text(old).expect("the old default is updated");
        assert!(Config::parse(&new).unwrap().dock.reserve_space);
        let crlf = migrate_text(&old.replace('\n', "\r\n")).expect("CRLF files too");
        assert!(crlf.contains("reserve_space = true\r\n"));
        assert!(migrate_text(&new).is_none());
        // A value the user chose stays as it is.
        assert!(migrate_text("[dock]\nreserve_space = false\n").is_none());
        assert!(migrate_text(DEFAULT_CONFIG).is_none());
    }

    #[test]
    fn old_start_menu_default_is_migrated() {
        let old = "[general]\n# Replace the Windows Start menu: a lone press of the Windows key opens the\n# Applications Finder instead. Win+<key> shortcuts (Win+L, Win+Tab, Win+D,\n# Win+Shift+S, ...) keep working, nothing in Windows is modified, and the\n# native Start menu is back the moment AquaShell exits or you run\n# `aquashellctl start-menu-native`.\nintercept_start_menu = false\n";
        let new = migrate_text(old).expect("the old default is updated");
        assert!(Config::parse(&new).unwrap().general.intercept_start_menu);
        assert!(migrate_text(&new).is_none());
        assert!(migrate_text("[general]\nintercept_start_menu = false\n").is_none());
        assert!(Config::parse("").unwrap().general.intercept_start_menu);
    }

    #[test]
    fn colors() {
        assert_eq!(parse_color("#0A84FF"), Some(0x00FF840A));
        assert_eq!(parse_rgba("#11223380"), Some((0x11, 0x22, 0x33, 0x80)));
        assert_eq!(parse_color("nope"), None);
    }

    #[test]
    fn values_are_clamped() {
        let cfg = Config::parse("[topbar]\nheight = 999\n").unwrap();
        assert_eq!(cfg.topbar.height, 64);
    }

    #[test]
    fn legacy_theme_section_still_works() {
        let cfg = Config::parse("[theme]\nmode = \"dark\"\n[dock]\nmargin_bottom = 20\n").unwrap();
        assert_eq!(cfg.appearance.mode, "dark");
        assert_eq!(cfg.dock.margin, 20);
    }

    #[test]
    fn typos_are_rejected() {
        assert!(Config::parse("[appearance]\nmode = \"darkk\"\n").is_err());
        assert!(Config::parse("[[rules]]\napp = \"x.exe\"\naction = \"explode\"\n").is_err());
        assert!(Config::parse("[[rules]]\naction = \"center\"\n").is_err());
        assert!(Config::parse("[[bind]]\nkeys = \"ctrl+banana\"\naction = \"center\"\n").is_err());
        assert!(Config::parse("[[bind]]\nkeys = \"ctrl+alt+1\"\naction = \"exec\"\n").is_err());
        assert!(Config::parse("[[bind]]\nkeys = \"ctrl+alt+1\"\naction = \"dance\"\n").is_err());
        assert!(Config::parse("[appearance]\naccent = \"blue\"\n").is_err());
    }

    #[test]
    fn friendly_booleans_and_aliases() {
        let cfg = Config::parse(
            "[appearance]\nglass_blur = false\nicon_style = \"tinted\"\npreset = \"nord\"\n\
             [dock]\nposition = \"top\"\nmagnification = true\nmagnification_scale = 2.0\n\
             corner_radius = 20\nfloating_margin = 12\nshow_running_indicators = false\n",
        )
        .unwrap();
        assert_eq!(cfg.appearance.glass_blur, "off");
        assert_eq!(cfg.icons.style, "tinted");
        assert_eq!(cfg.appearance.accent, "#88C0D0");
        assert_eq!(cfg.dock.magnification, 2.0);
        assert_eq!(cfg.dock.radius, 20);
        assert_eq!(cfg.dock.margin, 12);
        assert!(!cfg.dock.show_running);
        let off = Config::parse("[dock]\nmagnification = false\n").unwrap();
        assert_eq!(off.dock.magnification, 1.0);
        assert!(Config::parse("[topbar]\nmodules_right = [\"weather\"]\n").is_err());
    }

    #[test]
    fn wallpaper_section() {
        let cfg = Config::parse(
            "[wallpaper]\nmode = \"image\"\npath = \"C:\\\\x.png\"\nfit = \"span\"\n",
        )
        .unwrap();
        assert_eq!(cfg.wallpaper.mode, "image");
        assert_eq!(cfg.wallpaper.image_path, "C:\\x.png");
        assert!(cfg.wallpaper.apply_on_start);
        assert!(Config::parse("[wallpaper]\nfit = \"tile\"\n").is_err());
        assert!(Config::parse("[wallpaper]\nmode = \"video\"\n").is_err());
    }

    #[test]
    fn binds_and_rules_parse() {
        let cfg = Config::parse(
            "[[bind]]\nkeys = \"ctrl+alt+1\"\naction = \"exec\"\narg = \"wt.exe\"\n\
             [[bind]]\nkeys = \"ctrl+alt+2\"\naction = \"finder\"\n\
             [[rules]]\napp = \"*steam*\"\naction = \"ignore\"\n",
        )
        .unwrap();
        assert_eq!(cfg.bind.len(), 2);
        assert_eq!(cfg.rules[0].action.as_deref(), Some("ignore"));
    }
}
