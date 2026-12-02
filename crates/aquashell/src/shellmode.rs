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

//! `[general] mode`: "overlay" (Explorer stays the shell) or
//! "replace_shell" (AquaShell is this user's shell via HKCU only).
//! The registry work lives in `aquashell_ipc::shell`, shared with the CLI.

use aquashell_ipc::shell;

use crate::config::{self, Config};
use crate::i18n::pick;

/// Applies `mode` to the per-user `Shell` value. Returns a status message.
pub fn apply(mode: &str) -> Result<String, String> {
    if mode == "replace_shell" {
        let exe = shell_exe()?;
        shell::set_shell(&exe)?;
        log::info!("per-user shell set to {}", exe.display());
        Ok(pick(
            "AquaShell will be your shell from the next sign-in.",
            "AquaShell ist ab der nächsten Anmeldung deine Shell.",
        )
        .into())
    } else {
        if shell::current_shell().is_some_and(|v| shell::is_aquashell(&v)) {
            shell::clear_shell()?;
            log::info!("per-user shell override removed");
        }
        Ok(pick(
            "Overlay mode: Explorer stays your shell.",
            "Overlay-Modus: Der Explorer bleibt deine Shell.",
        )
        .into())
    }
}

/// The executable registered as the shell: the installed copy under
/// `%LocalAppData%\Programs\AquaShell` when there is one, so a build in a
/// `target` folder never becomes the shell.
fn shell_exe() -> Result<std::path::PathBuf, String> {
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(shell::preferred_shell_exe(
        &current,
        shell::installed_exe().as_deref(),
    ))
}

thread_local! {
    static LAST_MODE: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// On start: an overlay config never leaves AquaShell registered as shell
/// (e.g. after the config was edited by hand). A "replace_shell" config is
/// left as it is; it is applied when it is chosen.
pub fn startup_check(cfg: &Config) {
    LAST_MODE.with(|m| *m.borrow_mut() = cfg.general.mode.clone());
    if cfg.general.mode == "overlay" {
        if let Err(e) = apply("overlay") {
            log::warn!("shell mode: {e}");
        }
    } else if cfg.general.mode == "replace_shell" {
        repair_shell_value();
    }
}

/// Points an AquaShell `Shell` value that names a missing or temporary
/// executable at the installed one, so the next sign-in starts AquaShell.
fn repair_shell_value() {
    let Some(value) = shell::current_shell().filter(|v| shell::is_aquashell(v)) else {
        return;
    };
    let Ok(exe) = shell_exe() else { return };
    let wanted = shell::shell_value(&exe);
    if value.eq_ignore_ascii_case(&wanted) {
        log::info!("per-user shell: {value}");
        return;
    }
    match shell::set_shell(&exe) {
        Ok(()) => log::info!("per-user shell repaired: {value} -> {wanted}"),
        Err(e) => log::warn!("per-user shell: {e}"),
    }
}

/// Applies `mode` after a config reload when it changed.
pub fn sync(cfg: &Config) {
    let changed = LAST_MODE.with(|m| {
        let mut m = m.borrow_mut();
        let changed = !m.is_empty() && *m != cfg.general.mode;
        *m = cfg.general.mode.clone();
        changed
    });
    if changed {
        if let Err(e) = apply(&cfg.general.mode) {
            log::warn!("shell mode: {e}");
            crate::ui::topbar::show_status(e);
        }
    }
}

/// On exit as the replacement shell, bring Explorer back so the desktop is
/// never left without a shell.
pub fn on_exit() {
    if config::current().general.mode == "replace_shell" && !shell::explorer_shell_running() {
        log::info!("exiting as the user's shell - starting explorer.exe");
        let _ = shell::start_explorer_if_needed();
    }
}

/// `aquashellctl shell <status | replace | restore-explorer>`.
pub fn command(arg: &str) -> Result<String, String> {
    match arg.trim().to_ascii_lowercase().as_str() {
        "" | "status" => Ok(format!(
            "{}\nconfig mode: {}",
            shell::status(),
            config::current().general.mode
        )),
        "replace" | "replace-shell" | "replace_shell" => {
            config::persist("general", &[("mode", "replace_shell".into())])?;
            apply("replace_shell")?;
            Ok(format!(
                "{}\nSign out and back in to start AquaShell as your shell.\nUndo: aquashellctl shell restore-explorer",
                shell::status()
            ))
        }
        "restore-explorer" | "restore" | "overlay" => {
            // Release the shell window, or the new Explorer would only
            // open a folder window instead of becoming the shell.
            crate::ui::desktop::destroy();
            let lines = shell::restore_explorer()?;
            config::persist("general", &[("mode", "overlay".into())])?;
            Ok(lines.join("\n"))
        }
        other => Err(format!(
            "unknown shell command '{other}' (use status, replace or restore-explorer)"
        )),
    }
}

/// `aquashell --restore-explorer`: works without a running instance.
pub fn restore_explorer_standalone() -> Vec<String> {
    let mut lines = match shell::restore_explorer() {
        Ok(l) => l,
        Err(e) => vec![format!("error: {e}")],
    };
    // Keep the config in line so the next start does not re-register.
    let path = config::default_config_path();
    if let Ok(text) = std::fs::read_to_string(&path) {
        if text.contains("replace_shell") {
            let new =
                crate::ui::controlcenter::set_toml_key(&text, &["general"], "mode", "overlay");
            if config::Config::parse(&new).is_ok() && std::fs::write(&path, new).is_ok() {
                lines.push(format!("Set mode = \"overlay\" in {}", path.display()));
            }
        }
    }
    lines.extend(crate::taskbar::restore_standalone());
    lines
}
