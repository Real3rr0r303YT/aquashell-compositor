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
//! Sources, merged and deduplicated:
//! 1. Start menu shortcuts (`.lnk`, `.url`, `.appref-ms`) from the per-user
//!    and all-users `Start Menu\Programs` folders, recursively. `.lnk` files
//!    are parsed directly (MS-SHLLINK) to find their target, so broken
//!    shortcuts, uninstallers and documentation links can be dropped and
//!    duplicates pointing at the same program merged.
//! 2. The Start menu's own app list (`Get-StartApps`), which adds Store/UWP
//!    apps with their AppUserModelIDs.
//!
//! The last catalog is cached on disk and loaded instantly at startup; the
//! fresh scan runs on a background thread and the core window is notified
//! when it is ready.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Posted to the core window when the catalog was (re)loaded.
pub const WM_APP_CATALOG: u32 = 0x8000 + 21;

const MAX_AGE: Duration = Duration::from_secs(300);
const CACHE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Launch {
    /// `shell:AppsFolder\<AppUserModelID>` - works for every Start app.
    AppsFolder(String),
    /// A file, shortcut or executable path.
    Path(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

    /// Launches the app. Returns `false` if it could not be started.
    pub fn open(&self) -> bool {
        log::info!("opening {}", self.name);
        match &self.launch {
            Launch::AppsFolder(id) => {
                let target = format!("shell:AppsFolder\\{id}");
                crate::os::shell_open(&target, None)
                    || crate::os::shell_open("explorer.exe", Some(&format!("\"{target}\"")))
            }
            Launch::Path(p) => {
                if !Path::new(p).exists() {
                    log::warn!("'{p}' no longer exists");
                    refresh();
                    return false;
                }
                crate::os::shell_open(p, None)
            }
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
static CACHE_TRIED: AtomicBool = AtomicBool::new(false);

/// Current snapshot (may be empty while the very first load is running).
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

fn notify_core() {
    let core = crate::safety::CORE_HWND.load(Ordering::SeqCst);
    if core != 0 {
        unsafe { PostMessageW(core as _, WM_APP_CATALOG, 0, 0) };
    }
}

/// Starts a background reload (no-op if one is already running). The first
/// call also loads the on-disk cache synchronously so the Finder has
/// content immediately.
pub fn refresh() {
    if !CACHE_TRIED.swap(true, Ordering::SeqCst) {
        if let Some(apps) = load_cache() {
            log::info!("app catalog: {} apps from cache", apps.len());
            if let Ok(mut c) = catalog().lock() {
                if c.apps.is_empty() {
                    c.apps = Arc::new(apps);
                }
            }
            notify_core();
        }
    }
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
            let mut changed = false;
            if let Ok(mut c) = catalog().lock() {
                if !apps.is_empty() && *c.apps != apps {
                    c.apps = Arc::new(apps.clone());
                    changed = true;
                }
                c.loaded = Some(Instant::now());
            }
            if changed {
                save_cache(&apps);
            }
            LOADING.store(false, Ordering::SeqCst);
            notify_core();
        });
    if let Err(e) = spawned {
        LOADING.store(false, Ordering::SeqCst);
        log::error!("could not start the app catalog thread: {e}");
    }
}

// ---------------------------------------------------------------------------
// Disk cache
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    apps: Vec<App>,
}

fn cache_path() -> PathBuf {
    crate::config::state_dir().join("apps-cache.json")
}

fn parse_cache(text: &str) -> Option<Vec<App>> {
    let file: CacheFile = serde_json::from_str(text).ok()?;
    (file.version == CACHE_VERSION && !file.apps.is_empty()).then_some(file.apps)
}

fn load_cache() -> Option<Vec<App>> {
    parse_cache(&std::fs::read_to_string(cache_path()).ok()?)
}

fn save_cache(apps: &[App]) {
    let path = cache_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let file = CacheFile {
        version: CACHE_VERSION,
        apps: apps.to_vec(),
    };
    let Ok(text) = serde_json::to_string(&file) else {
        return;
    };
    let tmp = path.with_extension("tmp");
    if let Err(e) = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &path)) {
        log::warn!("could not write the app cache: {e}");
    }
}

// ---------------------------------------------------------------------------
// Filters
// ---------------------------------------------------------------------------

/// Words that mark a shortcut as documentation, uninstaller or web link.
const CLUTTER_WORDS: &[&str] = &[
    "uninstall",
    "uninstaller",
    "deinstall",
    "uninst",
    "readme",
    "help",
    "website",
    "homepage",
    "documentation",
    "docs",
    "manual",
    "license",
    "licence",
    "changelog",
    "faq",
];
const CLUTTER_PHRASES: &[&str] = &[
    "read me",
    "release notes",
    "web site",
    "user guide",
    "what's new",
    "help and support",
    "online support",
];

/// `true` for names that are not applications. `strict` also applies the
/// generic words ("Help", "Docs") - Store apps such as "Get Help" are
/// checked non-strictly.
fn is_clutter_name(name: &str, strict: bool) -> bool {
    let n = name.to_lowercase();
    if n.contains("uninstall") || n.contains("deinstall") {
        return true;
    }
    if !strict {
        return false;
    }
    if CLUTTER_PHRASES.iter().any(|p| n.contains(p)) {
        return true;
    }
    n.split(|c: char| !c.is_alphanumeric() && c != '\'')
        .any(|w| CLUTTER_WORDS.contains(&w))
}

/// `true` for shortcut targets that are not programs.
fn is_clutter_target(target: &str) -> bool {
    let t = target.trim().to_lowercase();
    if t.starts_with("http:") || t.starts_with("https:") || t.starts_with("mailto:") {
        return true;
    }
    let file = t.rsplit(['\\', '/']).next().unwrap_or(&t);
    if file.starts_with("unins") || file.contains("uninstall") {
        return true;
    }
    let ext = file.rsplit_once('.').map_or("", |(_, e)| e);
    matches!(
        ext,
        "txt" | "pdf" | "chm" | "hlp" | "htm" | "html" | "rtf" | "md" | "doc" | "docx" | "log"
    )
}

/// `true` for an absolute local path (`C:\...`), which can be checked cheaply.
fn is_local_path(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

/// Expands `%VAR%` references using the process environment.
fn expand_env(s: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 => {
                let var = &after[..end];
                match lookup(var) {
                    Some(v) => out.push_str(&v),
                    None => {
                        out.push('%');
                        out.push_str(var);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------------------
// Shell link (.lnk) parsing - MS-SHLLINK
// ---------------------------------------------------------------------------

/// What we need to know about a `.lnk` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkTarget {
    /// Resolved target path, if the link has one we can read.
    pub path: Option<String>,
    pub args: Option<String>,
    /// Windows Installer "advertised" shortcut (no plain target path).
    pub advertised: bool,
}

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(o..o + 2)?.try_into().ok()?))
}

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

/// NUL-terminated single-byte string; `None` if it is not plain ASCII
/// (we would need the creator's code page to decode it).
fn ascii_z(d: &[u8], o: usize) -> Option<String> {
    let bytes = d.get(o..)?;
    let end = bytes.iter().position(|&b| b == 0)?;
    let s = &bytes[..end];
    s.is_ascii()
        .then(|| String::from_utf8_lossy(s).into_owned())
}

fn utf16_z(d: &[u8], o: usize, max_units: usize) -> Option<String> {
    let mut units = Vec::new();
    let mut i = o;
    while units.len() < max_units {
        let u = u16_at(d, i)?;
        if u == 0 {
            break;
        }
        units.push(u);
        i += 2;
    }
    Some(String::from_utf16_lossy(&units))
}

/// Parses the target path and arguments of a shell link.
pub fn parse_lnk(d: &[u8]) -> Option<LinkTarget> {
    const HAS_ID_LIST: u32 = 0x1;
    const HAS_LINK_INFO: u32 = 0x2;
    const HAS_NAME: u32 = 0x4;
    const HAS_RELATIVE_PATH: u32 = 0x8;
    const HAS_WORKING_DIR: u32 = 0x10;
    const HAS_ARGUMENTS: u32 = 0x20;
    const HAS_ICON_LOCATION: u32 = 0x40;
    const IS_UNICODE: u32 = 0x80;
    const HAS_DARWIN_ID: u32 = 0x1000;
    const ENV_BLOCK: u32 = 0xA000_0001;

    if u32_at(d, 0)? != 0x4C {
        return None;
    }
    let flags = u32_at(d, 0x14)?;
    let mut out = LinkTarget {
        advertised: flags & HAS_DARWIN_ID != 0,
        ..Default::default()
    };
    let mut pos = 0x4C;
    if flags & HAS_ID_LIST != 0 {
        pos += 2 + u16_at(d, pos)? as usize;
    }
    if flags & HAS_LINK_INFO != 0 {
        let start = pos;
        let size = u32_at(d, start)? as usize;
        let header = u32_at(d, start + 4)? as usize;
        let info_flags = u32_at(d, start + 8)?;
        if info_flags & 0x1 != 0 {
            let unicode = if header >= 0x24 {
                let base = u32_at(d, start + 0x1C)? as usize;
                let suffix = u32_at(d, start + 0x20)? as usize;
                let b = utf16_z(d, start + base, 1024);
                let s = if suffix > 0 {
                    utf16_z(d, start + suffix, 1024)
                } else {
                    Some(String::new())
                };
                b.zip(s).map(|(b, s)| b + &s)
            } else {
                None
            };
            let ansi = || {
                let base = u32_at(d, start + 0x10)? as usize;
                let suffix = u32_at(d, start + 0x18)? as usize;
                let b = ascii_z(d, start + base)?;
                let s = if suffix > 0 {
                    ascii_z(d, start + suffix)?
                } else {
                    String::new()
                };
                Some(b + &s)
            };
            out.path = unicode.or_else(ansi).filter(|p| !p.is_empty());
        }
        pos = start + size;
    }
    let unit = if flags & IS_UNICODE != 0 { 2 } else { 1 };
    for (flag, is_args) in [
        (HAS_NAME, false),
        (HAS_RELATIVE_PATH, false),
        (HAS_WORKING_DIR, false),
        (HAS_ARGUMENTS, true),
        (HAS_ICON_LOCATION, false),
    ] {
        if flags & flag == 0 {
            continue;
        }
        let count = u16_at(d, pos)? as usize;
        let body = d.get(pos + 2..pos + 2 + count * unit)?;
        if is_args {
            let args = if unit == 2 {
                let units: Vec<u16> = body
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                String::from_utf16_lossy(&units)
            } else {
                String::from_utf8_lossy(body).into_owned()
            };
            let args = args.trim().to_string();
            out.args = (!args.is_empty()).then_some(args);
        }
        pos += 2 + count * unit;
    }
    // Extra data: the environment-variable block carries targets such as
    // "%ProgramFiles%\App\app.exe" when there is no LinkInfo.
    while let (Some(size), Some(sig)) = (u32_at(d, pos), u32_at(d, pos + 4)) {
        if size < 8 {
            break;
        }
        if sig == ENV_BLOCK && out.path.is_none() {
            let unicode = utf16_z(d, pos + 8 + 260, 260).filter(|s| !s.is_empty());
            let target = unicode.or_else(|| ascii_z(d, pos + 8));
            out.path = target
                .map(|t| expand_env(&t, |v| std::env::var(v).ok()))
                .filter(|t| !t.is_empty());
        }
        pos += size as usize;
    }
    Some(out)
}

/// The `URL=` of an Internet shortcut.
fn url_of(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix("URL=").or_else(|| l.strip_prefix("url=")))
        .map(|u| u.trim().to_string())
}

// ---------------------------------------------------------------------------
// Sources
// ---------------------------------------------------------------------------

/// A Start menu shortcut before filtering.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shortcut {
    name: String,
    file: String,
    /// Target path, URL or `None` if unknown (advertised / ID-list-only links).
    target: Option<String>,
    args: Option<String>,
    /// `Some(false)` if the target is a local path that does not exist.
    target_exists: Option<bool>,
}

fn read_shortcut(path: &Path) -> Option<Shortcut> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let name = path.file_stem()?.to_str()?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let file = path.to_string_lossy().into_owned();
    let (target, args) = match ext.as_str() {
        "lnk" => {
            let data = std::fs::read(path).ok()?;
            match parse_lnk(&data) {
                Some(t) => (t.path, t.args),
                None => (None, None),
            }
        }
        "url" => (
            std::fs::read_to_string(path).ok().and_then(|t| url_of(&t)),
            None,
        ),
        "appref-ms" => (None, None),
        _ => return None,
    };
    let target_exists = target
        .as_deref()
        .filter(|t| is_local_path(t))
        .map(|t| Path::new(t).exists());
    Some(Shortcut {
        name,
        file,
        target,
        args,
        target_exists,
    })
}

fn scan_dir(dir: &Path, depth: usize, out: &mut Vec<Shortcut>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if depth < 8 {
                scan_dir(&path, depth + 1, out);
            }
        } else if let Some(s) = read_shortcut(&path) {
            out.push(s);
        }
    }
}

fn shortcuts() -> Vec<Shortcut> {
    let mut out = Vec::new();
    for var in ["APPDATA", "ProgramData"] {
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

#[derive(Deserialize)]
struct StartApp {
    #[serde(rename = "Name")]
    name: Option<String>,
    #[serde(rename = "AppID")]
    app_id: Option<String>,
}

fn parse_start_apps(text: &str) -> Option<Vec<(String, String)>> {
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
            .filter_map(|a| Some((a.name?.trim().to_string(), a.app_id?.trim().to_string())))
            .filter(|(n, id)| !n.is_empty() && !id.is_empty())
            .collect(),
    )
}

fn start_apps() -> Option<Vec<(String, String)>> {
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
    parse_start_apps(&String::from_utf8_lossy(&out.stdout))
}

/// Merges both sources: filters clutter and broken links, deduplicates by
/// target (+ arguments) and by name. Shortcuts win over Start-list entries
/// with the same name. Result is sorted by name.
fn merge(shortcuts: Vec<Shortcut>, start: Vec<(String, String)>) -> Vec<App> {
    let mut names: HashSet<String> = HashSet::new();
    let mut targets: HashSet<String> = HashSet::new();
    // Names we dropped on purpose must not come back through the Start list.
    let mut rejected: HashSet<String> = HashSet::new();
    let mut apps = Vec::new();

    let mut shortcuts = shortcuts;
    shortcuts.sort_by_key(|s| s.name.to_lowercase());
    for s in shortcuts {
        let key = s.name.to_lowercase();
        let bad = is_clutter_name(&s.name, true)
            || s.target_exists == Some(false)
            || s.target.as_deref().is_some_and(is_clutter_target);
        if bad {
            rejected.insert(key);
            continue;
        }
        if names.contains(&key) {
            continue;
        }
        if let Some(t) = &s.target {
            let tkey = format!(
                "{}|{}",
                t.to_lowercase(),
                s.args.as_deref().unwrap_or("").to_lowercase()
            );
            if !targets.insert(tkey) {
                continue;
            }
        }
        names.insert(key);
        apps.push(App {
            name: s.name,
            launch: Launch::Path(s.file),
        });
    }
    for (name, id) in start {
        let key = name.to_lowercase();
        // Packaged (Store) apps have "Family!App" ids.
        let packaged = id.contains('!');
        if names.contains(&key) || (!packaged && rejected.contains(&key)) {
            continue;
        }
        if is_clutter_name(&name, !packaged) || (!packaged && is_clutter_target(&id)) {
            continue;
        }
        names.insert(key);
        apps.push(App {
            name,
            launch: Launch::AppsFolder(id),
        });
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

fn load() -> Vec<App> {
    let links = shortcuts();
    let start = start_apps().unwrap_or_else(|| {
        log::warn!("Start app list unavailable - using Start menu shortcuts only");
        Vec::new()
    });
    merge(links, start)
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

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
    fn clutter_names() {
        assert!(is_clutter_name("Uninstall Foo", false));
        assert!(is_clutter_name("Foo Readme", true));
        assert!(is_clutter_name("Foo Help", true));
        assert!(is_clutter_name("Foo Website", true));
        assert!(is_clutter_name("Release Notes", true));
        assert!(!is_clutter_name("Firefox", true));
        assert!(!is_clutter_name("Helpdesk Pro", true));
        // Store apps are only checked for uninstallers.
        assert!(!is_clutter_name("Get Help", false));
    }

    #[test]
    fn clutter_targets() {
        assert!(is_clutter_target(r"C:\Program Files\Foo\unins000.exe"));
        assert!(is_clutter_target(r"C:\Program Files\Foo\README.TXT"));
        assert!(is_clutter_target("https://example.com"));
        assert!(is_clutter_target(r"C:\Foo\manual.pdf"));
        assert!(!is_clutter_target(r"C:\Program Files\Foo\foo.exe"));
        assert!(!is_clutter_target("steam://rungameid/42"));
    }

    #[test]
    fn env_expansion() {
        let lookup = |v: &str| (v == "ProgramFiles").then(|| r"C:\Program Files".to_string());
        assert_eq!(
            expand_env(r"%ProgramFiles%\App\app.exe", lookup),
            r"C:\Program Files\App\app.exe"
        );
        assert_eq!(expand_env("%NOPE%\\x", lookup), "%NOPE%\\x");
        assert_eq!(expand_env("100% sure", lookup), "100% sure");
    }

    fn sc(name: &str, target: Option<&str>, exists: Option<bool>) -> Shortcut {
        Shortcut {
            name: name.into(),
            file: format!(r"C:\Start\{name}.lnk"),
            target: target.map(Into::into),
            args: None,
            target_exists: exists,
        }
    }

    #[test]
    fn merge_filters_and_dedupes() {
        let links = vec![
            sc("Foo", Some(r"C:\Foo\foo.exe"), Some(true)),
            // Same target under another name (second folder): dropped.
            sc("Foo App", Some(r"c:\foo\FOO.exe"), Some(true)),
            // Same name in the all-users folder: dropped.
            sc("foo", Some(r"C:\Other\foo.exe"), Some(true)),
            sc("Broken", Some(r"C:\Gone\gone.exe"), Some(false)),
            sc("Uninstall Foo", Some(r"C:\Foo\unins000.exe"), Some(true)),
            sc("Foo Manual", Some(r"C:\Foo\manual.pdf"), Some(true)),
            // Advertised shortcut without a readable target: kept.
            sc("Office Thing", None, None),
        ];
        let start = vec![
            ("Foo".to_string(), "Foo.Exe.Id".to_string()),
            ("Broken".to_string(), r"C:\Gone\gone.exe".to_string()),
            (
                "Calculator".to_string(),
                "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".to_string(),
            ),
            (
                "Get Help".to_string(),
                "Microsoft.GetHelp_8wekyb3d8bbwe!App".to_string(),
            ),
        ];
        let apps = merge(links, start);
        let names: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, vec!["Calculator", "Foo", "Get Help", "Office Thing"]);
        assert_eq!(apps[1].launch, Launch::Path(r"C:\Start\Foo.lnk".into()));
        assert!(matches!(apps[0].launch, Launch::AppsFolder(_)));
    }

    #[test]
    fn start_apps_json() {
        let one = r#"{"Name":"Paint","AppID":"Microsoft.Paint_8wekyb3d8bbwe!App"}"#;
        assert_eq!(parse_start_apps(one).unwrap().len(), 1);
        let many = "\u{feff}[{\"Name\":\"A\",\"AppID\":\"a\"},{\"Name\":\" \",\"AppID\":\"b\"},{\"Name\":\"C\"}]";
        assert_eq!(
            parse_start_apps(many).unwrap(),
            vec![("A".into(), "a".into())]
        );
        assert!(parse_start_apps("").is_none());
    }

    #[test]
    fn cache_round_trip() {
        let apps = vec![
            App {
                name: "Paint".into(),
                launch: Launch::AppsFolder("Microsoft.Paint!App".into()),
            },
            App {
                name: "Foo".into(),
                launch: Launch::Path(r"C:\Start\Foo.lnk".into()),
            },
        ];
        let text = serde_json::to_string(&CacheFile {
            version: CACHE_VERSION,
            apps: apps.clone(),
        })
        .unwrap();
        assert_eq!(parse_cache(&text), Some(apps));
        assert_eq!(parse_cache("{\"version\":999,\"apps\":[]}"), None);
        assert_eq!(parse_cache("junk"), None);
    }

    /// Builds a minimal unicode .lnk with LinkInfo (local path) and arguments.
    fn build_lnk(path: &str, args: &str) -> Vec<u8> {
        let mut d = vec![0u8; 0x4C];
        d[0..4].copy_from_slice(&0x4Cu32.to_le_bytes());
        let flags: u32 = 0x2 | 0x20 | 0x80;
        d[0x14..0x18].copy_from_slice(&flags.to_le_bytes());
        // LinkInfo with a 0x24 header and both ANSI and unicode paths.
        let ansi: Vec<u8> = path.bytes().chain([0]).collect();
        let uni: Vec<u8> = path
            .encode_utf16()
            .chain([0])
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let header = 0x24u32;
        let ansi_off = header;
        let suffix_off = ansi_off + ansi.len() as u32;
        let uni_off = suffix_off + 1;
        let uni_suffix_off = uni_off + uni.len() as u32;
        let size = uni_suffix_off + 2;
        let mut info = Vec::new();
        for v in [
            size,
            header,
            1,
            0,
            ansi_off,
            0,
            suffix_off,
            uni_off,
            uni_suffix_off,
        ] {
            info.extend_from_slice(&v.to_le_bytes());
        }
        info.extend_from_slice(&ansi);
        info.push(0);
        info.extend_from_slice(&uni);
        info.extend_from_slice(&[0, 0]);
        assert_eq!(info.len() as u32, size);
        d.extend_from_slice(&info);
        let a: Vec<u16> = args.encode_utf16().collect();
        d.extend_from_slice(&(a.len() as u16).to_le_bytes());
        for u in a {
            d.extend_from_slice(&u.to_le_bytes());
        }
        d.extend_from_slice(&0u32.to_le_bytes());
        d
    }

    #[test]
    fn lnk_parsing() {
        let d = build_lnk(r"C:\Program Files\Ünïcode\app.exe", "--profile x");
        let t = parse_lnk(&d).unwrap();
        assert_eq!(t.path.as_deref(), Some(r"C:\Program Files\Ünïcode\app.exe"));
        assert_eq!(t.args.as_deref(), Some("--profile x"));
        assert!(!t.advertised);
        assert!(parse_lnk(b"not a link").is_none());
        // Truncated data must not panic.
        for n in 0..d.len() {
            let _ = parse_lnk(&d[..n]);
        }
    }

    #[test]
    fn url_shortcuts() {
        let text = "[InternetShortcut]\r\nURL=steam://rungameid/10\r\nIconIndex=0\r\n";
        assert_eq!(url_of(text).as_deref(), Some("steam://rungameid/10"));
        assert!(url_of("[x]").is_none());
    }

    #[test]
    fn local_paths() {
        assert!(is_local_path(r"C:\x.exe"));
        assert!(!is_local_path(r"\\server\share\x.exe"));
        assert!(!is_local_path("steam://x"));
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
