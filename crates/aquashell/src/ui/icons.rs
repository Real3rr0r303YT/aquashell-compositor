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

//! High-resolution application icons with styles, loaded off the UI thread.
//!
//! Icons come from the shell's "jumbo" image list (256 px), which covers
//! classic executables, shortcuts and Store/UWP apps (`shell:AppsFolder`)
//! alike. A worker thread renders them into premultiplied bitmaps, applies
//! the configured icon style and notifies the UI thread when new icons are
//! ready. Components simply ask again on the next repaint.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};

use windows_sys::core::GUID;
use windows_sys::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::UI::Controls::{ImageList_GetIcon, HIMAGELIST, ILD_TRANSPARENT};
use windows_sys::Win32::UI::Shell::{
    SHGetFileInfoW, SHGetImageList, SHParseDisplayName, SHFILEINFOW, SHGFI_PIDL, SHGFI_SYSICONINDEX,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, LoadIconW, PostMessageW, PrivateExtractIconsW, HICON, IDI_APPLICATION,
};

use super::canvas::{Bitmap, Canvas, Rgba};
use crate::os::wide;

/// Posted to the core window when new icons are ready.
pub const WM_APP_ICONS: u32 = 0x8000 + 20;

const SHIL_EXTRALARGE: i32 = 2;
const SHIL_JUMBO: i32 = 4;
const IID_IIMAGELIST: GUID = GUID::from_u128(0x46EB5926_582E_4017_9FDF_E8998DAA0950);

/// Visual treatment of icons (`[icons] style`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Style {
    Standard,
    Clear,
    Tinted,
    Dark,
}

impl Style {
    pub fn from_config(s: &str) -> Style {
        match s {
            "clear" => Style::Clear,
            "tinted" => Style::Tinted,
            "dark" => Style::Dark,
            _ => Style::Standard,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    /// "path:<file>" or "app:<AppUserModelID>".
    source: String,
    size: i32,
    style: Style,
    plates: bool,
    /// Use AquaShell's artwork for Windows' built-in apps.
    builtin: bool,
    /// Accent as 0xRRGGBB (only relevant for tinted).
    accent: u32,
    dark: bool,
}

struct Shared {
    done: HashMap<Key, Arc<Bitmap>>,
    pending: HashSet<Key>,
}

fn shared() -> &'static Mutex<Shared> {
    static S: OnceLock<Mutex<Shared>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(Shared {
            done: HashMap::new(),
            pending: HashSet::new(),
        })
    })
}

fn worker() -> &'static Mutex<Sender<Key>> {
    static W: OnceLock<Mutex<Sender<Key>>> = OnceLock::new();
    W.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Key>();
        let spawned = std::thread::Builder::new()
            .name("aquashell-icons".into())
            .spawn(move || {
                unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as _) };
                while let Ok(key) = rx.recv() {
                    let bmp = crate::safety::guard("icon worker", None, || Some(render(&key)));
                    if let Ok(mut s) = shared().lock() {
                        s.pending.remove(&key);
                        if let Some(b) = bmp {
                            s.done.insert(key, Arc::new(b));
                        }
                    }
                    // Batch notifications: only notify when the queue drained a bit.
                    let core = crate::safety::CORE_HWND.load(std::sync::atomic::Ordering::SeqCst);
                    if core != 0 {
                        unsafe { PostMessageW(core as _, WM_APP_ICONS, 0, 0) };
                    }
                }
            });
        if let Err(e) = spawned {
            log::error!("could not start icon worker: {e}");
        }
        Mutex::new(tx)
    })
}

/// Returns the icon if it is ready, otherwise queues it and returns `None`.
pub fn get(source: &str, size: i32) -> Option<Arc<Bitmap>> {
    let cfg = crate::config::current();
    let theme = super::theme();
    let key = Key {
        source: source.to_string(),
        size: size.clamp(8, 256),
        style: Style::from_config(&cfg.icons.style),
        plates: cfg.icons.plates,
        builtin: cfg.icons.builtin_set,
        accent: theme.accent.colorref(),
        dark: theme.dark,
    };
    let mut s = shared().lock().ok()?;
    if let Some(b) = s.done.get(&key) {
        return Some(b.clone());
    }
    if s.pending.insert(key.clone()) {
        drop(s);
        if let Ok(tx) = worker().lock() {
            let _ = tx.send(key);
        }
    }
    None
}

/// Drops all cached icons (after style changes the keys differ anyway, but
/// this frees memory).
pub fn clear_cache() {
    if let Ok(mut s) = shared().lock() {
        s.done.clear();
    }
}

// ---------------------------------------------------------------------------
// Worker side
// ---------------------------------------------------------------------------

fn shell_icon(source: &str, list: i32) -> Option<HICON> {
    let path = if let Some(id) = source.strip_prefix("app:") {
        format!("shell:AppsFolder\\{id}")
    } else {
        source.strip_prefix("path:").unwrap_or(source).to_string()
    };
    unsafe {
        let mut pidl = std::ptr::null_mut();
        let hr = SHParseDisplayName(
            wide(&path).as_ptr(),
            std::ptr::null_mut(),
            &mut pidl,
            0,
            std::ptr::null_mut(),
        );
        if hr < 0 || pidl.is_null() {
            return None;
        }
        let mut sfi: SHFILEINFOW = std::mem::zeroed();
        let ok = SHGetFileInfoW(
            pidl as *const u16,
            0,
            &mut sfi,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_PIDL | SHGFI_SYSICONINDEX,
        );
        CoTaskMemFree(pidl as *const c_void);
        if ok == 0 {
            return None;
        }
        let mut list_ptr: *mut c_void = std::ptr::null_mut();
        if SHGetImageList(list, &IID_IIMAGELIST, &mut list_ptr) < 0 || list_ptr.is_null() {
            return None;
        }
        // Documented: an IImageList pointer can be used as an HIMAGELIST.
        let icon = ImageList_GetIcon(list_ptr as HIMAGELIST, sfi.iIcon, ILD_TRANSPARENT);
        (!icon.is_null()).then_some(icon)
    }
}

/// Extracts icon `index` (a negative value is a resource id) of a file.
fn extract_icon(path: &str, index: i32, size: i32) -> Option<HICON> {
    let mut icon: HICON = std::ptr::null_mut();
    let mut id = 0u32;
    let n = unsafe {
        PrivateExtractIconsW(
            wide(path).as_ptr(),
            index,
            size,
            size,
            &mut icon,
            &mut id,
            1,
            0,
        )
    };
    (n > 0 && n != u32::MAX && !icon.is_null()).then_some(icon)
}

fn to_bitmap(icon: HICON, size: i32) -> Option<Bitmap> {
    let b = Bitmap::from_icon(icon, size);
    unsafe { DestroyIcon(icon) };
    b
}

/// Bounding box of visible pixels.
fn content_box(b: &Bitmap) -> (i32, i32, i32, i32) {
    let (mut x0, mut y0, mut x1, mut y1) = (b.w, b.h, 0, 0);
    for y in 0..b.h {
        for x in 0..b.w {
            if b.px[(y * b.w + x) as usize] >> 24 > 8 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    (x0, y0, x1, y1)
}

/// Halves a bitmap with a 2x2 box filter (good-quality downscaling).
fn half(b: &Bitmap) -> Bitmap {
    let w = (b.w / 2).max(1);
    let h = (b.h / 2).max(1);
    let mut px = vec![0u32; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0u32; 4];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let sx = (x * 2 + dx).min(b.w - 1);
                let sy = (y * 2 + dy).min(b.h - 1);
                let p = b.px[(sy * b.w + sx) as usize];
                for (k, a) in acc.iter_mut().enumerate() {
                    *a += (p >> (k * 8)) & 0xFF;
                }
            }
            px[(y * w + x) as usize] = acc
                .iter()
                .enumerate()
                .fold(0u32, |o, (k, v)| o | (((v + 2) / 4).min(255) << (k * 8)));
        }
    }
    Bitmap { w, h, px }
}

fn resize(src: &Bitmap, crop: (i32, i32, i32, i32), size: i32) -> Bitmap {
    let (x0, y0, x1, y1) = crop;
    let cw = (x1 - x0).max(1);
    let ch = (y1 - y0).max(1);
    let mut cropped = Bitmap {
        w: cw,
        h: ch,
        px: vec![0; (cw * ch) as usize],
    };
    for y in 0..ch {
        for x in 0..cw {
            cropped.px[(y * cw + x) as usize] = src.px[((y + y0) * src.w + x + x0) as usize];
        }
    }
    while cropped.w >= size * 2 && cropped.h >= size * 2 {
        cropped = half(&cropped);
    }
    let mut c = Canvas::new(size, size);
    // Keep the aspect ratio, centered.
    let scale = size as f32 / cropped.w.max(cropped.h) as f32;
    let (w, h) = (cropped.w as f32 * scale, cropped.h as f32 * scale);
    c.blit_scaled(
        &cropped,
        (size as f32 - w) / 2.0,
        (size as f32 - h) / 2.0,
        w,
        h,
        1.0,
    );
    Bitmap {
        w: size,
        h: size,
        px: c.px,
    }
}

/// Sources for which no real icon was found (they got the generic one).
fn fallbacks() -> &'static Mutex<HashSet<String>> {
    static F: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    F.get_or_init(|| Mutex::new(HashSet::new()))
}

/// `true` once an icon of `source` was rendered as the generic application
/// icon because the source had no icon of its own.
pub fn is_fallback(source: &str) -> bool {
    fallbacks().lock().is_ok_and(|f| f.contains(source))
}

fn load_raw(source: &str, size: i32) -> Bitmap {
    // "res:<index>|<file>": an icon resource, e.g. a shell stock icon.
    if let Some((index, file)) = source.strip_prefix("res:").and_then(|r| r.split_once('|')) {
        if let Some(b) = index
            .parse::<i32>()
            .ok()
            .and_then(|i| extract_icon(file, i, size))
            .and_then(|i| to_bitmap(i, size))
        {
            return b;
        }
    }
    // Jumbo (256 px) first; many classic apps only ship 32/48 px icons, which
    // the jumbo list centers in a mostly empty 256 px square - detect that.
    if let Some(b) = shell_icon(source, SHIL_JUMBO).and_then(|i| to_bitmap(i, 256)) {
        let bx = content_box(&b);
        let cw = bx.2 - bx.0;
        if cw >= 100 {
            // Square crop around the content with a little breathing room.
            let pad = 256 - cw.max(bx.3 - bx.1);
            let m = (pad / 2).clamp(0, 16);
            return resize_crop(&b, bx, m, size);
        }
    }
    if let Some(b) = shell_icon(source, SHIL_EXTRALARGE).and_then(|i| to_bitmap(i, 48)) {
        let bx = content_box(&b);
        if bx.2 > bx.0 {
            return resize_full(&b, size);
        }
    }
    let path = source.strip_prefix("path:").unwrap_or(source);
    if let Some(b) = extract_icon(path, 0, size).and_then(|i| to_bitmap(i, size)) {
        return b;
    }
    if let Ok(mut f) = fallbacks().lock() {
        f.insert(source.to_string());
    }
    let fallback = unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) };
    // Shared system icon: render without destroying it.
    Bitmap::from_icon(fallback, size).unwrap_or(Bitmap {
        w: size,
        h: size,
        px: vec![0; (size * size) as usize],
    })
}

fn resize_full(b: &Bitmap, size: i32) -> Bitmap {
    resize(b, (0, 0, b.w, b.h), size)
}

/// Square crop centered on the content box, with margin `m`.
fn resize_crop(b: &Bitmap, bx: (i32, i32, i32, i32), m: i32, size: i32) -> Bitmap {
    let side = ((bx.2 - bx.0).max(bx.3 - bx.1) + 2 * m).min(b.w.min(b.h));
    let cx = (bx.0 + bx.2) / 2;
    let cy = (bx.1 + bx.3) / 2;
    let x0 = (cx - side / 2).clamp(0, (b.w - side).max(0));
    let y0 = (cy - side / 2).clamp(0, (b.h - side).max(0));
    resize(b, (x0, y0, x0 + side, y0 + side), size)
}

/// Colour treatment of an icon for the configured style.
fn apply_style(icon: &mut Bitmap, style: Style, accent: Rgba, dark: bool) {
    match style {
        Style::Standard => {}
        Style::Tinted => icon.map(|c| {
            let l = c.luminance();
            let base = if dark {
                Rgba::rgb(20, 22, 28)
            } else {
                Rgba::rgb(250, 250, 252)
            };
            base.mix(accent, 0.25 + l * 0.75).alpha(c.a)
        }),
        Style::Clear => icon.map(|c| {
            let l = c.luminance();
            Rgba::WHITE.alpha(c.a * (0.45 + 0.5 * l))
        }),
        Style::Dark => icon.map(|c| {
            let l = c.luminance();
            Rgba {
                r: c.r * 0.8,
                g: c.g * 0.8,
                b: c.b * 0.85,
                a: c.a,
            }
            .mix(Rgba::rgb(30, 32, 40).alpha(c.a), (1.0 - l) * 0.25)
        }),
    }
}

/// The custom icon folder (`[icons] custom_dir`).
pub fn custom_dir() -> std::path::PathBuf {
    let dir = crate::config::current().icons.custom_dir.trim().to_string();
    if dir.is_empty() {
        crate::config::config_dir().join("icons")
    } else {
        std::path::PathBuf::from(dir)
    }
}

/// A PNG from the custom icon folder for `art`, scaled to `size`.
fn custom_icon(art: super::artwork::Art, size: i32) -> Option<Bitmap> {
    let dir = custom_dir();
    super::artwork::file_names(art).iter().find_map(|name| {
        let path = dir.join(format!("{name}.png"));
        if !path.is_file() {
            return None;
        }
        let icon = decode_image(&path, size);
        if icon.is_none() {
            log::warn!("cannot read the icon {}", path.display());
        }
        icon
    })
}

/// Decodes an image file with GDI+ and scales it into a premultiplied
/// `size` x `size` bitmap (high-quality bicubic, aspect ratio kept).
fn decode_image(path: &std::path::Path, size: i32) -> Option<Bitmap> {
    use windows_sys::Win32::Graphics::GdiPlus::{
        GdipCreateBitmapFromFile, GdipCreateBitmapFromScan0, GdipDeleteGraphics, GdipDisposeImage,
        GdipDrawImageRectI, GdipGetImageGraphicsContext, GdipGetImageHeight, GdipGetImageWidth,
        GdipSetInterpolationMode, GdipSetPixelOffsetMode, GdiplusShutdown, GdiplusStartup,
        GdiplusStartupInput, GpBitmap, GpGraphics, InterpolationModeHighQualityBicubic,
        PixelOffsetModeHighQuality,
    };
    const PIXEL_FORMAT_32BPP_PARGB: i32 = 0xE200B;
    let size = size.max(1);
    let mut px = vec![0u32; (size * size) as usize];
    let mut ok = false;
    unsafe {
        let mut token = 0usize;
        let mut input: GdiplusStartupInput = std::mem::zeroed();
        input.GdiplusVersion = 1;
        if GdiplusStartup(&mut token, &input, std::ptr::null_mut()) != 0 {
            return None;
        }
        let name = wide(&path.to_string_lossy());
        let mut src: *mut GpBitmap = std::ptr::null_mut();
        if GdipCreateBitmapFromFile(name.as_ptr(), &mut src) == 0 && !src.is_null() {
            let (mut iw, mut ih) = (0u32, 0u32);
            GdipGetImageWidth(src as _, &mut iw);
            GdipGetImageHeight(src as _, &mut ih);
            let mut dst: *mut GpBitmap = std::ptr::null_mut();
            if iw > 0
                && ih > 0
                && GdipCreateBitmapFromScan0(
                    size,
                    size,
                    size * 4,
                    PIXEL_FORMAT_32BPP_PARGB,
                    px.as_mut_ptr() as *mut u8,
                    &mut dst,
                ) == 0
            {
                let mut g: *mut GpGraphics = std::ptr::null_mut();
                if GdipGetImageGraphicsContext(dst as _, &mut g) == 0 {
                    GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
                    GdipSetPixelOffsetMode(g, PixelOffsetModeHighQuality);
                    let scale = size as f32 / iw.max(ih) as f32;
                    let (w, h) = (
                        (iw as f32 * scale).round() as i32,
                        (ih as f32 * scale).round() as i32,
                    );
                    ok = GdipDrawImageRectI(g, src as _, (size - w) / 2, (size - h) / 2, w, h) == 0;
                    GdipDeleteGraphics(g);
                }
                GdipDisposeImage(dst as _);
            }
            GdipDisposeImage(src as _);
        }
        GdiplusShutdown(token);
    }
    ok.then_some(Bitmap {
        w: size,
        h: size,
        px,
    })
}

fn render(key: &Key) -> Bitmap {
    let accent = Rgba::rgb(
        (key.accent & 0xFF) as u8,
        ((key.accent >> 8) & 0xFF) as u8,
        ((key.accent >> 16) & 0xFF) as u8,
    );
    if let Some(art) = key
        .builtin
        .then(|| super::artwork::for_source(&key.source))
        .flatten()
    {
        // Already a finished squircle: only the colour treatment applies.
        let mut icon = custom_icon(art, key.size)
            .unwrap_or_else(|| super::artwork::render(art, key.size, accent));
        apply_style(&mut icon, key.style, accent, key.dark);
        return icon;
    }
    let inner = if key.plates {
        (key.size as f32 * 0.74).round() as i32
    } else {
        key.size
    };
    let mut icon = load_raw(&key.source, inner);
    apply_style(&mut icon, key.style, accent, key.dark);
    if !key.plates && key.style != Style::Dark {
        return icon;
    }
    // Uniform rounded plate ("squircle") behind the glyph.
    let s = key.size as f32;
    let mut c = Canvas::new(key.size, key.size);
    let r = s * 0.225;
    let (top, bottom) = match key.style {
        Style::Dark => (Rgba::rgb(52, 54, 64), Rgba::rgb(28, 30, 36)),
        Style::Clear => (Rgba::WHITE.alpha(0.35), Rgba::WHITE.alpha(0.12)),
        Style::Tinted => (
            accent
                .mix(Rgba::BLACK, if key.dark { 0.55 } else { 0.0 })
                .alpha(0.9),
            accent.mix(Rgba::BLACK, 0.65).alpha(0.9),
        ),
        Style::Standard => {
            if key.dark {
                (Rgba::rgb(70, 72, 84), Rgba::rgb(44, 46, 54))
            } else {
                (Rgba::rgb(255, 255, 255), Rgba::rgb(232, 234, 240))
            }
        }
    };
    let inset = if key.plates { 0.0 } else { s * 0.04 };
    c.fill_rrect_vgrad(
        inset,
        inset,
        s - 2.0 * inset,
        s - 2.0 * inset,
        r,
        top,
        bottom,
    );
    c.stroke_rrect(
        inset,
        inset,
        s - 2.0 * inset,
        s - 2.0 * inset,
        r,
        1.0,
        Rgba::WHITE.alpha(0.45),
        Rgba::WHITE.alpha(0.05),
    );
    let glyph = if key.plates { icon.w as f32 } else { s * 0.78 };
    let off = (s - glyph) / 2.0;
    c.blit_scaled(&icon, off, off, glyph, glyph, 1.0);
    Bitmap {
        w: key.size,
        h: key.size,
        px: c.px,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_keeps_opaque_white() {
        let b = Bitmap {
            w: 4,
            h: 4,
            px: vec![0xFFFF_FFFF; 16],
        };
        let h = half(&b);
        assert_eq!((h.w, h.h), (2, 2));
        assert!(h.px.iter().all(|p| *p == 0xFFFF_FFFF));
    }

    #[test]
    fn content_box_finds_pixels() {
        let mut b = Bitmap {
            w: 8,
            h: 8,
            px: vec![0; 64],
        };
        b.px[3 * 8 + 2] = 0xFF00_0000;
        assert_eq!(content_box(&b), (2, 3, 3, 4));
    }
}
