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

//! Desktop wallpaper: static images and Wallpaper Engine scenes (`[wallpaper]`).
//!
//! - **Images** are set with `SystemParametersInfoW(SPI_SETDESKWALLPAPER)`
//!   using `SPIF_UPDATEINIFILE | SPIF_SENDCHANGE`, so Windows itself keeps the
//!   wallpaper across restarts, even without AquaShell. The fit mode goes to
//!   the standard `WallpaperStyle` / `TileWallpaper` registry values first.
//! - **Wallpaper Engine** renders into a `WorkerW` window behind the desktop
//!   icons. AquaShell never touches that window: its own surfaces are normal
//!   topmost windows above it, and DWM's blur samples whatever is composited
//!   underneath - including animated scenes. Scenes are opened through
//!   Wallpaper Engine's documented command line
//!   (`wallpaper64.exe -control openWallpaper -file <project.json>`).
//! - **Glass adaptation**: the average color and brightness of the wallpaper
//!   (or of the scene's preview image) are sampled on a worker thread and
//!   used to tint the glass and keep text contrast (`adapt_glass`).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::GdiPlus::{
    GdipBitmapGetPixel, GdipCreateBitmapFromFile, GdipDisposeImage, GdipGetImageHeight,
    GdipGetImageWidth, GdiplusShutdown, GdiplusStartup, GdiplusStartupInput, GpBitmap,
};
use windows_sys::Win32::System::Registry::{
    RegGetValueW, RegSetKeyValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_SZ,
    RRF_RT_REG_SZ,
};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    PostMessageW, SystemParametersInfoW, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_GETDESKWALLPAPER,
    SPI_SETDESKWALLPAPER,
};

use crate::config::{self, Config};
use crate::os::wide;

/// Posted to the core window when a new wallpaper color sample is ready.
pub const WM_APP_WALLPAPER: u32 = 0x8000 + 23;

/// Image types accepted for `mode = "image"`.
pub const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "bmp", "webp"];

/// Wallpaper Engine's Steam app id (workshop folder name).
const WE_APP_ID: &str = "431960";

/// Average wallpaper color (sRGB 0..=255) and relative luminance (0..=1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub luminance: f32,
}

static SAMPLE: Mutex<Option<Sample>> = Mutex::new(None);
/// What was applied last, so reloads only re-apply real changes.
static LAST_APPLIED: Mutex<Option<String>> = Mutex::new(None);

/// The current glass sample (if any).
pub fn sample() -> Option<Sample> {
    SAMPLE.lock().ok().and_then(|s| *s)
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// `(WallpaperStyle, TileWallpaper)` registry values for a fit mode.
pub fn fit_values(fit: &str) -> (&'static str, &'static str) {
    match fit {
        "fit" => ("6", "0"),
        "stretch" => ("2", "0"),
        "center" => ("0", "0"),
        "span" => ("22", "0"),
        _ => ("10", "0"), // fill
    }
}

/// `true` if the path has a supported image extension.
pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Library folders listed in Steam's `libraryfolders.vdf`.
pub fn parse_library_folders(vdf: &str) -> Vec<PathBuf> {
    vdf.lines()
        .filter_map(|line| {
            let t = line.trim();
            let rest = t.strip_prefix("\"path\"")?.trim();
            let value = rest.strip_prefix('"')?.strip_suffix('"')?;
            Some(PathBuf::from(value.replace("\\\\", "\\")))
        })
        .collect()
}

/// Escapes a string for a TOML basic string (`"..."`).
pub fn toml_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Strips one pair of surrounding quotes (CLI convenience).
pub fn unquote(s: &str) -> &str {
    let t = s.trim();
    t.strip_prefix('"')
        .and_then(|x| x.strip_suffix('"'))
        .unwrap_or(t)
}

// ---------------------------------------------------------------------------
// Windows wallpaper
// ---------------------------------------------------------------------------

/// Path of the wallpaper Windows currently shows (may be a transcoded copy).
pub fn current_windows_wallpaper() -> Option<PathBuf> {
    let mut buf = [0u16; 520];
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            buf.as_mut_ptr() as _,
            0,
        )
    };
    if ok == 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..len]);
    (!s.is_empty()).then(|| PathBuf::from(s))
}

/// Sets a static image as the Windows wallpaper, persistently.
pub fn set_image(path: &Path, fit: &str) -> Result<(), String> {
    if !path.is_file() {
        return Err(format!("file not found: {}", path.display()));
    }
    if !is_image(path) {
        return Err(format!(
            "unsupported image type (use {})",
            IMAGE_EXTENSIONS.join(", ")
        ));
    }
    let full = std::fs::canonicalize(path)
        .map(|p| {
            // canonicalize returns a \\?\ path; Windows wants a plain one.
            let s = p.to_string_lossy().to_string();
            PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string())
        })
        .unwrap_or_else(|_| path.to_path_buf());
    let (style, tile) = fit_values(fit);
    set_reg_sz(
        HKEY_CURRENT_USER,
        r"Control Panel\Desktop",
        "WallpaperStyle",
        style,
    );
    set_reg_sz(
        HKEY_CURRENT_USER,
        r"Control Panel\Desktop",
        "TileWallpaper",
        tile,
    );
    let w = wide(&full.to_string_lossy());
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            w.as_ptr() as _,
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    };
    if ok == 0 {
        return Err(format!(
            "Windows rejected the image ({})",
            std::io::Error::last_os_error()
        ));
    }
    log::info!("wallpaper set to {} ({fit})", full.display());
    Ok(())
}

fn set_reg_sz(root: HKEY, subkey: &str, name: &str, value: &str) {
    let v = wide(value);
    unsafe {
        RegSetKeyValueW(
            root,
            wide(subkey).as_ptr(),
            wide(name).as_ptr(),
            REG_SZ,
            v.as_ptr() as _,
            (v.len() * 2) as u32,
        );
    }
}

fn get_reg_sz(root: HKEY, subkey: &str, name: &str) -> Option<String> {
    let mut buf = [0u16; 520];
    let mut size = (buf.len() * 2) as u32;
    let rc = unsafe {
        RegGetValueW(
            root,
            wide(subkey).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as _,
            &mut size,
        )
    };
    if rc != 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

// ---------------------------------------------------------------------------
// Wallpaper Engine
// ---------------------------------------------------------------------------

/// All Steam library roots on this machine.
fn steam_libraries() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(p) = get_reg_sz(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath") {
        roots.push(PathBuf::from(p.replace('/', "\\")));
    }
    if let Some(p) = get_reg_sz(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\WOW6432Node\Valve\Steam",
        "InstallPath",
    ) {
        roots.push(PathBuf::from(p));
    }
    for var in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(pf) = std::env::var_os(var) {
            roots.push(PathBuf::from(pf).join("Steam"));
        }
    }
    let mut libs = Vec::new();
    for root in roots {
        if let Ok(vdf) = std::fs::read_to_string(root.join("steamapps\\libraryfolders.vdf")) {
            libs.extend(parse_library_folders(&vdf));
        }
        libs.push(root);
    }
    let mut seen = Vec::new();
    libs.retain(|p| {
        let key = p.to_string_lossy().to_ascii_lowercase();
        !seen.contains(&key) && {
            seen.push(key);
            true
        }
    });
    libs
}

/// Wallpaper Engine executable: configured path or auto-detected.
pub fn engine_exe(cfg: &Config) -> Option<PathBuf> {
    let explicit = cfg.wallpaper.wallpaper_engine_exe.trim();
    if !explicit.is_empty() {
        let p = PathBuf::from(explicit);
        return p.is_file().then_some(p);
    }
    let names: &[&str] = if cfg!(target_pointer_width = "64") {
        &["wallpaper64.exe", "wallpaper32.exe"]
    } else {
        &["wallpaper32.exe"]
    };
    for lib in steam_libraries() {
        let dir = lib.join("steamapps\\common\\wallpaper_engine");
        for n in names {
            let exe = dir.join(n);
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

/// Resolves a project reference (project.json path, project folder or
/// workshop id) to a `project.json` file.
pub fn resolve_project(reference: &str) -> Result<PathBuf, String> {
    let r = unquote(reference);
    if r.is_empty() {
        return Err("no Wallpaper Engine project set".into());
    }
    if !r.is_empty() && r.chars().all(|c| c.is_ascii_digit()) {
        for lib in steam_libraries() {
            let p = lib
                .join("steamapps\\workshop\\content")
                .join(WE_APP_ID)
                .join(r)
                .join("project.json");
            if p.is_file() {
                return Ok(p);
            }
        }
        return Err(format!("workshop item {r} is not downloaded"));
    }
    let p = PathBuf::from(r);
    if p.is_dir() && p.join("project.json").is_file() {
        return Ok(p.join("project.json"));
    }
    if p.is_file() {
        return Ok(p);
    }
    Err(format!("project not found: {r}"))
}

/// Preview image of a Wallpaper Engine project (for glass sampling).
fn project_preview(project: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(project).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    let name = json.get("preview")?.as_str()?;
    let p = project.parent()?.join(name);
    p.is_file().then_some(p)
}

/// Opens (and if needed starts) a Wallpaper Engine scene.
pub fn open_engine(cfg: &Config, project: &Path) -> Result<(), String> {
    let exe = engine_exe(cfg)
        .ok_or("Wallpaper Engine was not found (set wallpaper.wallpaper_engine_exe)".to_string())?;
    std::process::Command::new(&exe)
        .args(["-control", "openWallpaper", "-file"])
        .arg(project)
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", exe.display()))?;
    log::info!("Wallpaper Engine scene opened: {}", project.display());
    Ok(())
}

/// Asks a running Wallpaper Engine to unload its wallpapers (best effort).
fn stop_engine(cfg: &Config) {
    if !engine_running() {
        return;
    }
    if let Some(exe) = engine_exe(cfg) {
        let _ = std::process::Command::new(exe)
            .args(["-control", "stop"])
            .spawn();
    }
}

/// `true` while a Wallpaper Engine process is running.
pub fn engine_running() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&e.szExeFile[..len]).to_ascii_lowercase();
            if name == "wallpaper64.exe" || name == "wallpaper32.exe" {
                found = true;
                break;
            }
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
        found
    }
}

// ---------------------------------------------------------------------------
// Glass sampling
// ---------------------------------------------------------------------------

/// A small opaque ARGB copy of an image file, cropped to fill `w` x `h`
/// (used for the blurred lock-screen background).
pub fn thumbnail(path: &Path, w: u32, h: u32) -> Option<Vec<u32>> {
    if w == 0 || h == 0 {
        return None;
    }
    unsafe {
        let mut token = 0usize;
        let mut input: GdiplusStartupInput = std::mem::zeroed();
        input.GdiplusVersion = 1;
        if GdiplusStartup(&mut token, &input, std::ptr::null_mut()) != 0 {
            return None;
        }
        let mut bmp: *mut GpBitmap = std::ptr::null_mut();
        let name = wide(&path.to_string_lossy());
        let mut out = None;
        if GdipCreateBitmapFromFile(name.as_ptr(), &mut bmp) == 0 && !bmp.is_null() {
            let (mut iw, mut ih) = (0u32, 0u32);
            GdipGetImageWidth(bmp as _, &mut iw);
            GdipGetImageHeight(bmp as _, &mut ih);
            if iw > 0 && ih > 0 {
                // Cover: scale so the image fills the target, crop the rest.
                let scale = (w as f32 / iw as f32).max(h as f32 / ih as f32);
                let (cw, ch) = (w as f32 / scale, h as f32 / scale);
                let (ox, oy) = ((iw as f32 - cw) / 2.0, (ih as f32 - ch) / 2.0);
                let mut px = Vec::with_capacity((w * h) as usize);
                for y in 0..h {
                    for x in 0..w {
                        let sx = (ox + (x as f32 + 0.5) * cw / w as f32) as i32;
                        let sy = (oy + (y as f32 + 0.5) * ch / h as f32) as i32;
                        let mut argb = 0u32;
                        GdipBitmapGetPixel(bmp, sx, sy, &mut argb);
                        px.push(argb | 0xFF00_0000);
                    }
                }
                out = Some(px);
            }
            GdipDisposeImage(bmp as _);
        }
        GdiplusShutdown(token);
        out
    }
}

/// Average color of an image file (GDI+; PNG, JPEG, BMP, GIF).
fn sample_file(path: &Path) -> Option<Sample> {
    unsafe {
        let mut token = 0usize;
        let mut input: GdiplusStartupInput = std::mem::zeroed();
        input.GdiplusVersion = 1;
        if GdiplusStartup(&mut token, &input, std::ptr::null_mut()) != 0 {
            return None;
        }
        let mut bmp: *mut GpBitmap = std::ptr::null_mut();
        let w = wide(&path.to_string_lossy());
        let mut out = None;
        if GdipCreateBitmapFromFile(w.as_ptr(), &mut bmp) == 0 && !bmp.is_null() {
            let (mut iw, mut ih) = (0u32, 0u32);
            GdipGetImageWidth(bmp as _, &mut iw);
            GdipGetImageHeight(bmp as _, &mut ih);
            if iw > 0 && ih > 0 {
                let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
                const GRID: u32 = 24;
                for gy in 0..GRID {
                    for gx in 0..GRID {
                        let x = (gx * 2 + 1) * iw / (GRID * 2);
                        let y = (gy * 2 + 1) * ih / (GRID * 2);
                        let mut argb = 0u32;
                        if GdipBitmapGetPixel(bmp, x as i32, y as i32, &mut argb) == 0 {
                            r += ((argb >> 16) & 0xFF) as u64;
                            g += ((argb >> 8) & 0xFF) as u64;
                            b += (argb & 0xFF) as u64;
                            n += 1;
                        }
                    }
                }
                if let (Some(r), Some(g), Some(b)) =
                    (r.checked_div(n), g.checked_div(n), b.checked_div(n))
                {
                    out = Some(make_sample(r as u8, g as u8, b as u8));
                }
            }
            GdipDisposeImage(bmp as _);
        }
        GdiplusShutdown(token);
        out
    }
}

/// Builds a sample with its relative luminance.
pub fn make_sample(r: u8, g: u8, b: u8) -> Sample {
    let lin = |c: u8| {
        let c = c as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    Sample {
        r,
        g,
        b,
        luminance: 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b),
    }
}

/// Samples the active wallpaper in the background and notifies the core.
pub fn resample(cfg: &Config) {
    let source = match cfg.wallpaper.mode.as_str() {
        "wallpaper_engine" => resolve_project(&cfg.wallpaper.wallpaper_engine_project)
            .ok()
            .and_then(|p| project_preview(&p)),
        "image" => {
            let p = PathBuf::from(cfg.wallpaper.image_path.trim());
            p.is_file().then_some(p)
        }
        _ => None,
    }
    .or_else(current_windows_wallpaper);
    let Some(source) = source else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("aquashell-wallpaper".into())
        .spawn(move || {
            let s = sample_file(&source);
            log::debug!("wallpaper sample of {}: {s:?}", source.display());
            if let Ok(mut slot) = SAMPLE.lock() {
                *slot = s;
            }
            let core = crate::safety::CORE_HWND.load(std::sync::atomic::Ordering::SeqCst);
            if core != 0 {
                unsafe { PostMessageW(core as HWND, WM_APP_WALLPAPER, 0, 0) };
            }
        });
}

// ---------------------------------------------------------------------------
// Applying the configuration
// ---------------------------------------------------------------------------

fn applied_key(cfg: &Config) -> String {
    let w = &cfg.wallpaper;
    format!(
        "{}|{}|{}|{}",
        w.mode, w.image_path, w.fit, w.wallpaper_engine_project
    )
}

/// Applies `[wallpaper]`. At startup (`startup = true`) only when
/// `apply_on_start` is set; on reloads only when the section changed.
pub fn apply_config(cfg: &Config, startup: bool) {
    let key = applied_key(cfg);
    let changed = LAST_APPLIED
        .lock()
        .map(|mut last| {
            let changed = last.as_deref() != Some(key.as_str());
            *last = Some(key);
            changed
        })
        .unwrap_or(true);
    let should = if startup {
        cfg.wallpaper.apply_on_start
    } else {
        changed
    };
    if should {
        if let Err(e) = apply_now(cfg) {
            log::warn!("wallpaper: {e}");
            crate::ui::topbar::show_status(format!("Wallpaper: {e}"));
        }
    }
    resample(cfg);
}

fn apply_now(cfg: &Config) -> Result<(), String> {
    let w = &cfg.wallpaper;
    match w.mode.as_str() {
        "image" => {
            stop_engine(cfg);
            set_image(Path::new(unquote(&w.image_path)), &w.fit)
        }
        "wallpaper_engine" => {
            let project = resolve_project(&w.wallpaper_engine_project)?;
            open_engine(cfg, &project)
        }
        _ => Ok(()), // "windows": keep whatever is there
    }
}

/// Writes `[wallpaper]` keys into the config file and reloads it (which
/// applies the change).
pub fn persist(pairs: &[(&str, String)]) -> Result<(), String> {
    config::persist("wallpaper", pairs)
}

/// Uses `path` as wallpaper image (CLI, menu).
pub fn choose_image_path(path: &str) -> Result<(), String> {
    let p = PathBuf::from(unquote(path));
    if !p.is_file() {
        return Err(format!("file not found: {}", p.display()));
    }
    if !is_image(&p) {
        return Err(format!(
            "unsupported image type (use {})",
            IMAGE_EXTENSIONS.join(", ")
        ));
    }
    persist(&[
        ("mode", "image".into()),
        ("image_path", p.to_string_lossy().to_string()),
    ])
}

/// Uses a Wallpaper Engine project (CLI, menu).
pub fn choose_engine_project(reference: &str) -> Result<(), String> {
    let reference = unquote(reference).to_string();
    resolve_project(&reference)?;
    if engine_exe(&config::current()).is_none() {
        return Err(
            "Wallpaper Engine was not found (set wallpaper.wallpaper_engine_exe)".to_string(),
        );
    }
    persist(&[
        ("mode", "wallpaper_engine".into()),
        ("wallpaper_engine_project", reference),
    ])
}

/// Back to "keep the Windows wallpaper".
pub fn clear() -> Result<(), String> {
    persist(&[("mode", "windows".into())])
}

/// Human-readable status for `aquashellctl wallpaper status`.
pub fn status() -> String {
    let cfg = config::current();
    let w = &cfg.wallpaper;
    let mut lines = vec![format!("mode: {}", w.mode)];
    match w.mode.as_str() {
        "image" => lines.push(format!("image: {} ({})", w.image_path, w.fit)),
        "wallpaper_engine" => lines.push(format!(
            "project: {}",
            resolve_project(&w.wallpaper_engine_project)
                .map(|p| p.display().to_string())
                .unwrap_or_else(|e| e)
        )),
        _ => {}
    }
    lines.push(format!(
        "windows wallpaper: {}",
        current_windows_wallpaper()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "(none)".into())
    ));
    lines.push(format!(
        "wallpaper engine: {}{}",
        engine_exe(&cfg)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "not found".into()),
        if engine_running() { " (running)" } else { "" }
    ));
    lines.push(format!("apply on start: {}", w.apply_on_start));
    lines.push(match sample() {
        Some(s) if w.adapt_glass => format!(
            "glass: adapted to #{:02X}{:02X}{:02X} (luminance {:.2})",
            s.r, s.g, s.b, s.luminance
        ),
        _ => "glass: default tint".into(),
    });
    lines.join("\n")
}

// ---------------------------------------------------------------------------
// File dialogs
// ---------------------------------------------------------------------------

fn open_dialog(title: &str, filter: &str, initial_dir: Option<PathBuf>) -> Option<String> {
    let mut file = [0u16; 1024];
    // Filter strings are "Name\0pattern\0...\0\0".
    let filter_w: Vec<u16> = filter.encode_utf16().chain([0, 0]).collect();
    let title_w = wide(title);
    let dir_w = initial_dir.map(|d| wide(&d.to_string_lossy()));
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.lpstrFilter = filter_w.as_ptr();
    ofn.lpstrFile = file.as_mut_ptr();
    ofn.nMaxFile = file.len() as u32;
    ofn.lpstrTitle = title_w.as_ptr();
    if let Some(d) = &dir_w {
        ofn.lpstrInitialDir = d.as_ptr();
    }
    ofn.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    if unsafe { GetOpenFileNameW(&mut ofn) } == 0 {
        return None;
    }
    let len = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    Some(String::from_utf16_lossy(&file[..len]))
}

/// "Choose Wallpaper Image…": native dialog, then apply and save.
pub fn pick_image() {
    let start = dirs_pictures();
    let Some(path) = open_dialog(
        "Choose Wallpaper Image",
        "Images (*.png;*.jpg;*.jpeg;*.bmp;*.webp)\0*.png;*.jpg;*.jpeg;*.bmp;*.webp\0All files\0*.*",
        start,
    ) else {
        return;
    };
    report(choose_image_path(&path), "Wallpaper updated");
}

/// "Choose Wallpaper Engine Scene…": pick a project.json.
pub fn pick_engine_scene() {
    let start = steam_libraries()
        .into_iter()
        .map(|l| l.join("steamapps\\workshop\\content").join(WE_APP_ID))
        .find(|p| p.is_dir());
    let Some(path) = open_dialog(
        "Choose Wallpaper Engine Scene (project.json)",
        "Wallpaper Engine project (project.json)\0project.json\0JSON files\0*.json",
        start,
    ) else {
        return;
    };
    report(
        choose_engine_project(&path),
        "Wallpaper Engine scene loaded",
    );
}

fn report(result: Result<(), String>, ok: &str) {
    match result {
        Ok(()) => crate::ui::topbar::show_status(ok),
        Err(e) => {
            log::warn!("wallpaper: {e}");
            crate::ui::topbar::show_status(format!("Wallpaper: {e}"));
        }
    }
}

fn dirs_pictures() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("USERPROFILE")?).join("Pictures");
    p.is_dir().then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_modes() {
        assert_eq!(fit_values("fill"), ("10", "0"));
        assert_eq!(fit_values("fit"), ("6", "0"));
        assert_eq!(fit_values("stretch"), ("2", "0"));
        assert_eq!(fit_values("center"), ("0", "0"));
        assert_eq!(fit_values("span"), ("22", "0"));
    }

    #[test]
    fn image_extensions() {
        assert!(is_image(Path::new(r"C:\a\nino.PNG")));
        assert!(is_image(Path::new("x.webp")));
        assert!(!is_image(Path::new("x.gif")));
        assert!(!is_image(Path::new("noext")));
    }

    #[test]
    fn steam_library_folders() {
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\SteamLibrary\"\n\t}\n}\n";
        let libs = parse_library_folders(vdf);
        assert_eq!(
            libs,
            vec![
                PathBuf::from(r"C:\Program Files (x86)\Steam"),
                PathBuf::from(r"D:\SteamLibrary")
            ]
        );
    }

    #[test]
    fn escaping_and_quotes() {
        assert_eq!(toml_escape(r#"C:\a "b""#), r#"C:\\a \"b\""#);
        assert_eq!(unquote("\"C:\\x y.png\""), "C:\\x y.png");
        assert_eq!(unquote("  plain "), "plain");
    }

    #[test]
    fn persisted_paths_parse_back() {
        let text = crate::ui::controlcenter::set_toml_key(
            "[general]\n",
            &["wallpaper"],
            "image_path",
            &toml_escape(r"C:\Users\me\Pictures\Nino Nakano.png"),
        );
        let cfg = Config::parse(&text).unwrap();
        assert_eq!(
            cfg.wallpaper.image_path,
            r"C:\Users\me\Pictures\Nino Nakano.png"
        );
    }

    #[test]
    fn luminance_range() {
        assert!(make_sample(0, 0, 0).luminance < 0.01);
        assert!(make_sample(255, 255, 255).luminance > 0.99);
    }
}
