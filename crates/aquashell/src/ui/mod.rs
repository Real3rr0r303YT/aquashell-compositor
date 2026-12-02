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

//! Shared UI infrastructure: theme (appearance modes and glass colors),
//! fonts, DPI scaling, window classes and small helpers.

pub mod about;
pub mod appbar;
pub mod artwork;
pub mod canvas;
pub mod confirm;
pub mod controlcenter;
pub mod desktop;
pub mod dock;
mod dockmath;
mod dockpins;
mod dockstate;
mod docksys;
pub mod finder;
pub mod gamepill;
pub mod glass;
pub mod glyphs;
pub mod icons;
pub mod input;
pub mod kit;
pub mod launcher;
pub mod lockscreen;
pub mod popover;
pub mod settings;
pub mod setup;
pub mod topbar;

use std::cell::{Cell, RefCell};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontIndirectW, DeleteObject, HFONT, HGDIOBJ, LOGFONTW,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    LoadCursorW, RegisterClassExW, CS_HREDRAW, CS_VREDRAW, IDC_ARROW, WNDCLASSEXW, WNDPROC,
};

use crate::config::{self, Config};
use canvas::{GlassStyle, Rgba};
use glass::Blur;

/// Appearance mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Light,
    Dark,
    /// Very transparent glass with light text (macOS "clear" look).
    Clear,
}

/// Everything a component needs to draw itself.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub mode: Mode,
    /// Dark text-on-light (`false`) or light text-on-dark (`true`).
    pub dark: bool,
    pub text: Rgba,
    pub text_muted: Rgba,
    pub accent: Rgba,
    pub on_accent: Rgba,
    /// Bars and the dock.
    pub glass: GlassStyle,
    /// Bigger panels (Finder, launcher, About, popovers) - a bit denser.
    pub panel: GlassStyle,
    /// Hover / pressed highlight.
    pub hover: Rgba,
    pub separator: Rgba,
    pub shadow: Rgba,
    pub blur: Blur,
    /// Tint passed to the DWM accent (straight RGBA).
    pub backdrop_tint: (u8, u8, u8, u8),
    pub radius: f32,
}

/// Pulls the glass tint toward the wallpaper's average color and raises its
/// density where the wallpaper would otherwise hurt text contrast.
fn adapt_tint(base: Rgba, mode: Mode, s: crate::wallpaper::Sample) -> Rgba {
    let wall = Rgba::rgb(s.r, s.g, s.b);
    let (mix, boost) = match mode {
        // Dark glass on a bright wallpaper needs more density.
        Mode::Dark => (0.16, if s.luminance > 0.45 { 0.14 } else { 0.0 }),
        // Light glass on a dark wallpaper needs more density.
        Mode::Light => (0.12, if s.luminance < 0.18 { 0.14 } else { 0.0 }),
        Mode::Clear => (0.22, 0.0),
    };
    let tinted = base.mix(wall.alpha(base.a), mix);
    tinted.alpha((base.a + boost).min(0.92))
}

fn tint_from(s: &str, fallback: Rgba) -> Rgba {
    Rgba::parse(s).unwrap_or(fallback)
}

impl Theme {
    pub fn from_config(cfg: &Config) -> Theme {
        let a = &cfg.appearance;
        let mode = match a.mode.as_str() {
            "dark" => Mode::Dark,
            "light" => Mode::Light,
            "clear" => Mode::Clear,
            _ => {
                if crate::os::system_uses_light_theme() {
                    Mode::Light
                } else {
                    Mode::Dark
                }
            }
        };
        let reduced = a.reduced_transparency;
        let mut blur = glass::effective(Blur::from_config(&a.glass_blur));
        if reduced {
            blur = Blur::Off;
        }
        // Without blur the tint must carry legibility on its own.
        let solid = blur == Blur::Off;
        let dark = mode != Mode::Light;

        let base = match mode {
            Mode::Light => tint_from(&a.tint_light, Rgba::rgba(246, 247, 250, 150)),
            Mode::Dark => tint_from(&a.tint_dark, Rgba::rgba(28, 30, 38, 140)),
            Mode::Clear => tint_from(&a.tint_clear, Rgba::rgba(255, 255, 255, 22)),
        };
        let explicit_tint = match mode {
            Mode::Light => !a.tint_light.trim().is_empty(),
            Mode::Dark => !a.tint_dark.trim().is_empty(),
            Mode::Clear => !a.tint_clear.trim().is_empty(),
        };
        let base = match crate::wallpaper::sample() {
            Some(s) if cfg.wallpaper.adapt_glass && !explicit_tint => adapt_tint(base, mode, s),
            _ => base,
        };
        // Legacy overrides from v0.1 configs.
        let bar_base = Rgba::parse(&a.bar_background)
            .map(|c| c.alpha(base.a.max(0.55)))
            .unwrap_or(base);

        let opaque = |c: Rgba| {
            if solid {
                let backing = if dark {
                    Rgba::rgb(24, 26, 32)
                } else {
                    Rgba::rgb(240, 241, 245)
                };
                backing.mix(c.alpha(1.0), c.a).alpha(1.0)
            } else {
                c
            }
        };
        let opacity = cfg.topbar.opacity;
        let mk = |tint: Rgba, density: f32| -> GlassStyle {
            let tint = tint.fade(density);
            let (top, bottom) = match mode {
                Mode::Light => (tint.mix(Rgba::WHITE.alpha(tint.a), 0.25), tint),
                Mode::Dark => (
                    tint.mix(Rgba::rgba(60, 64, 78, (tint.a * 255.0) as u8), 0.25),
                    tint,
                ),
                Mode::Clear => (tint.fade(1.4), tint.fade(0.7)),
            };
            let rim_alpha = match mode {
                Mode::Light => 0.9,
                Mode::Dark => 0.32,
                Mode::Clear => 0.55,
            };
            GlassStyle {
                tint_top: opaque(top),
                tint_bottom: opaque(bottom),
                sheen: Rgba::WHITE.alpha(if solid {
                    0.0
                } else if dark {
                    0.06
                } else {
                    0.22
                }),
                rim_top: Rgba::WHITE.alpha(rim_alpha),
                rim_bottom: if dark {
                    Rgba::WHITE.alpha(0.08)
                } else {
                    Rgba::BLACK.alpha(0.10)
                },
                rim_inner: Rgba::WHITE.alpha(rim_alpha * 0.35),
                specular: a.specular,
            }
        };
        let accent = Rgba::parse(&a.accent).unwrap_or(Rgba::rgb(10, 132, 255));
        let text = Rgba::parse(&a.text_color)
            .or_else(|| Rgba::parse(&a.bar_foreground))
            .unwrap_or(if dark {
                Rgba::rgb(246, 247, 250)
            } else {
                Rgba::rgb(22, 24, 30)
            });
        let backdrop = match mode {
            Mode::Light => (240, 242, 247, 40),
            Mode::Dark => (16, 18, 24, 60),
            Mode::Clear => (0, 0, 0, 24),
        };
        Theme {
            mode,
            dark,
            text,
            text_muted: text.fade(0.62),
            accent,
            on_accent: Rgba::WHITE,
            glass: mk(bar_base, opacity),
            panel: mk(
                if mode == Mode::Clear {
                    base.fade(1.6)
                } else {
                    base
                },
                1.15,
            ),
            hover: if dark {
                Rgba::WHITE.alpha(0.14)
            } else {
                Rgba::BLACK.alpha(0.07)
            },
            separator: if dark {
                Rgba::WHITE.alpha(0.16)
            } else {
                Rgba::BLACK.alpha(0.12)
            },
            shadow: Rgba::BLACK.alpha(if dark { 0.45 } else { 0.22 }),
            blur,
            backdrop_tint: backdrop,
            radius: cfg.appearance.corner_radius as f32,
        }
    }

    /// Dock surface (uses the legacy dock color if set).
    pub fn dock_glass(&self) -> GlassStyle {
        let cfg = config::current();
        match Rgba::parse(&cfg.appearance.dock_background) {
            Some(c) => GlassStyle {
                tint_top: c.alpha(self.glass.tint_top.a),
                tint_bottom: c.alpha(self.glass.tint_bottom.a),
                ..self.glass
            },
            None => self.glass,
        }
    }
}

thread_local! {
    static THEME: Cell<Option<Theme>> = const { Cell::new(None) };
    static FONT_FACE: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Recomputes theme data from the current configuration.
pub fn refresh_theme() {
    let cfg = config::current();
    THEME.with(|p| p.set(Some(Theme::from_config(&cfg))));
    let face = if cfg.appearance.font.trim().is_empty() {
        if crate::os::is_windows_11() {
            "Segoe UI Variable Text"
        } else {
            "Segoe UI"
        }
        .to_string()
    } else {
        cfg.appearance.font.trim().to_string()
    };
    FONT_FACE.with(|f| *f.borrow_mut() = face);
}

pub fn theme() -> Theme {
    THEME
        .with(|p| p.get())
        .unwrap_or_else(|| Theme::from_config(&config::current()))
}

/// Applies the current backdrop to one of our windows.
pub fn apply_backdrop(hwnd: HWND) {
    let t = theme();
    glass::apply_panel(hwnd, t.blur, t.backdrop_tint);
    crate::dwm::set_dark_mode(hwnd, t.dark);
}

/// Current DPI of the primary monitor, where the top bar, the Control
/// Center and their menus live. `GetDpiForSystem` would keep returning the
/// scale from sign-in, so a scale change in Settings left those surfaces at
/// the old size (unlike the dock and the Finder, which follow their
/// monitor). Cached briefly: it is queried many times per paint.
fn primary_dpi() -> u32 {
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    thread_local! {
        static CACHE: Cell<Option<(u32, Instant)>> = const { Cell::new(None) };
    }
    if let Some((d, at)) = CACHE.with(|c| c.get()) {
        if at.elapsed() < Duration::from_millis(500) {
            return d;
        }
    }
    let (mut x, mut y) = (0u32, 0u32);
    let hr = unsafe {
        let m = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y)
    };
    let d = if hr >= 0 && x >= 48 {
        x
    } else {
        match unsafe { GetDpiForSystem() } {
            0 => 96,
            s => s,
        }
    };
    CACHE.with(|c| c.set(Some((d, Instant::now()))));
    d
}

/// Scales a logical pixel value by the primary monitor's DPI.
pub fn dpi(v: i32) -> i32 {
    (v as i64 * primary_dpi() as i64 / 96) as i32
}

pub fn dpif(v: f32) -> f32 {
    v * primary_dpi() as f32 / 96.0
}

/// A GDI font that is deleted when dropped.
pub struct Font(pub HFONT);

impl Font {
    /// `size` is the pixel height (already DPI-scaled), `weight` 400 = regular, 600 = semibold.
    pub fn new(size: i32, weight: i32) -> Font {
        let mut lf: LOGFONTW = unsafe { std::mem::zeroed() };
        lf.lfHeight = -size;
        lf.lfWeight = weight;
        lf.lfQuality = 4 as _; // ANTIALIASED_QUALITY: grayscale, alpha friendly
        lf.lfCharSet = 1 as _; // DEFAULT_CHARSET
        FONT_FACE.with(|f| {
            for (i, c) in f.borrow().encode_utf16().take(31).enumerate() {
                lf.lfFaceName[i] = c;
            }
        });
        Font(unsafe { CreateFontIndirectW(&lf) })
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { DeleteObject(self.0 as HGDIOBJ) };
        }
    }
}

pub fn hinstance() -> windows_sys::Win32::Foundation::HINSTANCE {
    unsafe { GetModuleHandleW(std::ptr::null()) }
}

/// Registers a window class; returns the class name as UTF-16.
pub fn register_class(name: &str, proc_: WNDPROC) -> Vec<u16> {
    let class = crate::os::wide(name);
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: proc_,
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance(),
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        RegisterClassExW(&wc);
    }
    class
}

/// Thread-local storage for a component's window handle, readable without
/// borrowing any component state (safe during re-entrant window messages).
pub struct HwndSlot(Cell<isize>);

impl HwndSlot {
    pub const fn new() -> Self {
        HwndSlot(Cell::new(0))
    }
    pub fn get(&self) -> HWND {
        self.0.get() as HWND
    }
    pub fn set(&self, h: HWND) {
        self.0.set(h as isize)
    }
}

impl Default for HwndSlot {
    fn default() -> Self {
        Self::new()
    }
}

/// Low word / high word helpers for message parameters.
pub fn loword(v: usize) -> u32 {
    (v & 0xFFFF) as u32
}

pub fn hiword(v: usize) -> u32 {
    ((v >> 16) & 0xFFFF) as u32
}

/// Signed client coordinates from an `LPARAM`.
pub fn point_from_lparam(lp: isize) -> (i32, i32) {
    (
        (lp & 0xFFFF) as i16 as i32,
        ((lp >> 16) & 0xFFFF) as i16 as i32,
    )
}

/// Easing used by overlay animations (respects `animations.easing`).
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let cfg = config::current();
    match cfg.animations.easing.as_str() {
        "linear" => t,
        "ease-in-out" => {
            if t < 0.5 {
                4.0 * t * t * t
            } else {
                1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
            }
        }
        "spring" => {
            // Slight overshoot, settles at 1.
            let c4 = (2.0 * std::f32::consts::PI) / 3.0;
            if t == 0.0 || t == 1.0 {
                t
            } else {
                2f32.powf(-10.0 * t) * ((t * 10.0 - 0.75) * c4).sin() + 1.0
            }
        }
        _ => 1.0 - (1.0 - t).powi(3),
    }
}

/// Paints a full canvas into a window during `WM_PAINT`.
pub fn paint_with(hwnd: HWND, draw: impl FnOnce(&mut canvas::Canvas)) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
    let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetClientRect(hwnd, &mut rc) };
    let mut c = canvas::Canvas::new(rc.right - rc.left, rc.bottom - rc.top);
    draw(&mut c);
    c.present(hdc);
    unsafe { EndPaint(hwnd, &ps) };
}

/// Full bounds of the primary monitor.
pub fn primary_screen() -> windows_sys::Win32::Foundation::RECT {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    windows_sys::Win32::Foundation::RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    }
}

/// Repaints every AquaShell surface (after theme changes).
pub fn invalidate_all() {
    topbar::invalidate();
    dock::reposition();
    launcher::refresh_theme();
    finder::refresh_theme();
}
