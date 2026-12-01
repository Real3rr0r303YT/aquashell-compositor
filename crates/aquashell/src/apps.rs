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

//! Catalog of installed applications for the Applications Finder and the
//! quick launcher.
//!
//! The primary source is the Start menu's own app list (`Get-StartApps`),
//! which includes classic programs and Store/UWP apps with their
//! AppUserModelIDs. If that is unavailable, Start menu shortcut folders are
//! scanned instead. Loading happens on a background thread; the core window
//! is notified when a fresh catalog is ready.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Deserialize;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Posted to the core window when the catalog was (re)loaded.
pub const WM_APP_CATALOG: u32 = 0x8000 + 21;

const MAX_AGE: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    /// `shell:AppsFolder\<AppUserModelID>` - works for every Start app.
    AppsFolder(String),
    /// A file, shortcut or executable path.
    Path(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub name: String,
    pub launch: Launch,
}

impl App {
    /// Key for `ui::icons::get`.
    pub fn icon_source(&self) -> String {
        match &self.launch {
            Launch::AppsFolder(id) => format!("app:{id}"),
            Launch::Path(p) => format!("path:{p}"),
        }
    }

    pub fn open(&self) -> bool {
        log::info!("opening {}", self.name);
        match &self.launch {
            Launch::AppsFolder(id) => {
                crate::os::shell_open(&format!("shell:AppsFolder\\{id}"), None)
            }
            Launch::Path(p) => crate::os::shell_open(p, None),
        }
    }
}

struct Catalog {
    apps: Arc<Vec<App>>,
    loaded: Option<Instant>,
}

fn catalog() -> &'static Mutex<Catalog> {
    static C: OnceLock<Mutex<Catalog>> = OnceLock::new();
    C.get_or_init(|| {
        Mutex::new(Catalog {
            apps: Arc::new(Vec::new()),
            loaded: None,
        })
    })
}

static LOADING: AtomicBool = AtomicBool::new(false);

/// Current snapshot (may be empty while the first load is running).
pub fn snapshot() -> Arc<Vec<App>> {
    catalog().lock().map(|c| c.apps.clone()).unwrap_or_default()
}

/// Refreshes in the background if the catalog is missing or stale.
pub fn refresh_if_stale() {
    let stale = catalog()
        .lock()
        .map(|c| c.loaded.map_or(true, |t| t.elapsed() > MAX_AGE))
        .unwrap_or(true);
    if stale {
        refresh();
    }
}

/// Starts a background reload (no-op if one is already running).
pub fn refresh() {
    if LOADING.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("aquashell-apps".into())
        .spawn(|| {
            let started = Instant::now();
            let apps = crate::safety::guard("app catalog", Vec::new(), load);
            log::info!(
                "app catalog: {} apps in {:?}",
                apps.len(),
                started.elapsed()
            );
            if let Ok(mut c) = catalog().lock() {
                if !apps.is_empty() || c.apps.is_empty() {
                    c.apps = Arc::new(apps);
                }
                c.loaded = Some(Instant::now());
            }
            LOADING.store(false, Ordering::SeqCst);
            let core = crate::safety::CORE_HWND.load(Ordering::SeqCst);
            if core != 0 {
                unsafe { PostMessageW(core as _, WM_APP_CATALOG, 0, 0) };
            }
        });
    if let Err(e) = spawned {
        LOADING.store(false, Ordering::SeqCst);
        log::error!("could not start the app catalog thread: {e}");
    }
}

#[derive(Deserialize)]
struct StartApp {
    #[serde(rename = "Name")]
    name: Option<String>,
    #[serde(rename = "AppID")]
    app_id: Option<String>,
}

fn is_clutter(name: &str) -> bool {
    let n = name.to_lowercase();
    [
        "uninstall",
        "deinstall",
        "readme",
        "release notes",
        "documentation",
        "website",
        "help and support",
    ]
    .iter()
    .any(|w| n.contains(w))
}

fn from_start_apps() -> Option<Vec<App>> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = "[Console]::OutputEncoding=[Text.Encoding]::UTF8; \
                  Get-StartApps | Select-Object Name,AppID | ConvertTo-Json -Compress";
    let out = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        log::warn!(
            "Get-StartApps failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let text = text.trim().trim_start_matches('\u{feff}');
    if text.is_empty() {
        return None;
    }
    // A single result is serialized as an object instead of an array.
    let list: Vec<StartApp> = if text.starts_with('[') {
        serde_json::from_str(text).ok()?
    } else {
        vec![serde_json::from_str(text).ok()?]
    };
    Some(
        list.into_iter()
            .filter_map(|a| Some((a.name?, a.app_id?)))
            .filter(|(n, id)| !n.trim().is_empty() && !id.trim().is_empty() && !is_clutter(n))
            .map(|(name, id)| App {
                name: name.trim().to_string(),
                launch: Launch::AppsFolder(id),
            })
            .collect(),
    )
}

fn scan_dir(dir: &Path, depth: usize, out: &mut Vec<App>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth < 4 {
                scan_dir(&path, depth + 1, out);
            }
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !matches!(ext.as_str(), "lnk" | "url" | "appref-ms") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if is_clutter(stem) {
            continue;
        }
        out.push(App {
            name: stem.to_string(),
            launch: Launch::Path(path.to_string_lossy().into_owned()),
        });
    }
}

fn from_shortcuts() -> Vec<App> {
    let mut out = Vec::new();
    for var in ["ProgramData", "APPDATA"] {
        if let Ok(base) = std::env::var(var) {
            scan_dir(
                Path::new(&format!(r"{base}\Microsoft\Windows\Start Menu\Programs")),
                0,
                &mut out,
            );
        }
    }
    out
}

fn load() -> Vec<App> {
    let mut apps = from_start_apps().unwrap_or_else(|| {
        log::warn!("Start app list unavailable - scanning Start menu shortcuts instead");
        from_shortcuts()
    });
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
    apps
}

/// Fuzzy score; `None` = no match. Higher is better.
pub fn score(name: &str, query: &str) -> Option<i32> {
    let n = name.to_lowercase();
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    if n.starts_with(&q) {
        return Some(1000 - n.len() as i32);
    }
    if n.split(|c: char| !c.is_alphanumeric())
        .any(|w| w.starts_with(&q))
    {
        return Some(800 - n.len() as i32);
    }
    if n.contains(&q) {
        return Some(600 - n.len() as i32);
    }
    // Subsequence ("vsc" -> "Visual Studio Code").
    let mut chars = n.chars();
    let all = q.chars().all(|qc| chars.any(|nc| nc == qc));
    all.then(|| 300 - n.len() as i32)
}

/// Apps matching `query`, best first.
pub fn search(apps: &[App], query: &str) -> Vec<App> {
    if query.trim().is_empty() {
        return apps.to_vec();
    }
    let mut scored: Vec<(i32, &App)> = apps
        .iter()
        .filter_map(|a| score(&a.name, query).map(|s| (s, a)))
        .collect();
    scored.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    scored.into_iter().map(|(_, a)| a.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoring_prefers_prefix() {
        let a = score("Visual Studio Code", "vis").unwrap();
        let b = score("Microsoft Visual Studio", "vis").unwrap();
        let c = score("Visual Studio Code", "vsc").unwrap();
        assert!(a > b && b > c);
        assert!(score("Notepad", "xyz").is_none());
    }

    #[test]
    fn clutter_is_filtered() {
        assert!(is_clutter("Uninstall Foo"));
        assert!(!is_clutter("Firefox"));
    }

    #[test]
    fn search_orders_results() {
        let apps = vec![
            App {
                name: "Notepad".into(),
                launch: Launch::Path("n".into()),
            },
            App {
                name: "Paint".into(),
                launch: Launch::Path("p".into()),
            },
        ];
        assert_eq!(search(&apps, "pa")[0].name, "Paint");
        assert_eq!(search(&apps, "").len(), 2);
    }
}
