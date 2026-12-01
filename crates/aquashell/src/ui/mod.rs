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

//! Shared UI helpers: theme palette, fonts, GDI drawing and window classes.

pub mod appbar;
pub mod dock;
pub mod launcher;
pub mod menu;
pub mod topbar;

use std::cell::{Cell, RefCell};

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontIndirectW, CreatePen,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, FillRect, GetStockObject, RoundRect,
    SelectObject, SetBkMode, SetTextColor, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT,
    DT_SINGLELINE, DT_VCENTER, HDC, HFONT, HGDIOBJ, LOGFONTW, NULL_BRUSH, PS_SOLID, SRCCOPY,
    TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    LoadCursorW, RegisterClassExW, CS_HREDRAW, CS_VREDRAW, IDC_ARROW, WNDCLASSEXW, WNDPROC,
};

use crate::config::{self, parse_color, Config};

/// Colors are Win32 `COLORREF`s (0x00BBGGRR).
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bar_bg: u32,
    pub bar_fg: u32,
    pub muted: u32,
    pub accent: u32,
    pub dock_bg: u32,
    pub dock_border: u32,
    pub panel_bg: u32,
    pub field_bg: u32,
    pub selection_fg: u32,
}

const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16)
}

impl Palette {
    pub fn from_config(cfg: &Config) -> Palette {
        let dark = match cfg.theme.mode.to_ascii_lowercase().as_str() {
            "dark" => true,
            "light" => false,
            _ => !crate::os::system_uses_light_theme(),
        };
        let base = if dark {
            Palette {
                dark,
                bar_bg: rgb(30, 30, 34),
                bar_fg: rgb(236, 236, 240),
                muted: rgb(150, 150, 160),
                accent: rgb(10, 132, 255),
                dock_bg: rgb(40, 40, 46),
                dock_border: rgb(70, 70, 78),
                panel_bg: rgb(36, 36, 41),
                field_bg: rgb(50, 50, 57),
                selection_fg: rgb(255, 255, 255),
            }
        } else {
            Palette {
                dark,
                bar_bg: rgb(246, 246, 248),
                bar_fg: rgb(28, 28, 30),
                muted: rgb(110, 110, 118),
                accent: rgb(0, 122, 255),
                dock_bg: rgb(232, 232, 236),
                dock_border: rgb(205, 205, 212),
                panel_bg: rgb(250, 250, 252),
                field_bg: rgb(236, 236, 240),
                selection_fg: rgb(255, 255, 255),
            }
        };
        Palette {
            accent: parse_color(&cfg.theme.accent).unwrap_or(base.accent),
            bar_bg: parse_color(&cfg.theme.bar_background).unwrap_or(base.bar_bg),
            bar_fg: parse_color(&cfg.theme.bar_foreground).unwrap_or(base.bar_fg),
            dock_bg: parse_color(&cfg.theme.dock_background).unwrap_or(base.dock_bg),
            ..base
        }
    }
}

thread_local! {
    static PALETTE: Cell<Option<Palette>> = const { Cell::new(None) };
    static FONT_FACE: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Recomputes theme data from the current configuration.
pub fn refresh_theme() {
    let cfg = config::current();
    PALETTE.with(|p| p.set(Some(Palette::from_config(&cfg))));
    let face = if cfg.theme.font.trim().is_empty() {
        if crate::os::is_windows_11() {
            "Segoe UI Variable Text"
        } else {
            "Segoe UI"
        }
        .to_string()
    } else {
        cfg.theme.font.trim().to_string()
    };
    FONT_FACE.with(|f| *f.borrow_mut() = face);
}

pub fn palette() -> Palette {
    PALETTE
        .with(|p| p.get())
        .unwrap_or_else(|| Palette::from_config(&config::current()))
}

/// Scales a logical pixel value by the system DPI.
pub fn dpi(v: i32) -> i32 {
    let d = unsafe { GetDpiForSystem() };
    let d = if d == 0 { 96 } else { d };
    (v as i64 * d as i64 / 96) as i32
}

/// A GDI font that is deleted when dropped.
pub struct Font(pub HFONT);

impl Font {
    /// `size` is the pixel height (already DPI-scaled), `weight` 400 = regular, 600 = semibold.
    pub fn new(size: i32, weight: i32) -> Font {
        let mut lf: LOGFONTW = unsafe { std::mem::zeroed() };
        lf.lfHeight = -size;
        lf.lfWeight = weight;
        lf.lfQuality = 5 as _; // CLEARTYPE_QUALITY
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

pub fn fill(hdc: HDC, rc: &RECT, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(hdc, rc, brush);
        DeleteObject(brush as HGDIOBJ);
    }
}

/// Filled (and optionally outlined) rounded rectangle.
pub fn round_rect(hdc: HDC, rc: &RECT, radius: i32, color: u32, border: Option<u32>) {
    unsafe {
        let brush = CreateSolidBrush(color);
        let pen = CreatePen(PS_SOLID, 1, border.unwrap_or(color));
        let old_brush = SelectObject(hdc, brush as HGDIOBJ);
        let old_pen = SelectObject(hdc, pen as HGDIOBJ);
        RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, radius, radius);
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        DeleteObject(brush as HGDIOBJ);
        DeleteObject(pen as HGDIOBJ);
    }
}

/// Outline-only rounded rectangle.
pub fn outline_rect(hdc: HDC, rc: &RECT, radius: i32, color: u32) {
    unsafe {
        let pen = CreatePen(PS_SOLID, 1, color);
        let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
        let old_pen = SelectObject(hdc, pen as HGDIOBJ);
        RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, radius, radius);
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        DeleteObject(pen as HGDIOBJ);
    }
}

#[derive(Clone, Copy)]
pub enum Align {
    Left,
    Right,
}

/// Draws single-line text vertically centered in `rc`; returns the text width.
pub fn text(hdc: HDC, s: &str, rc: &RECT, font: &Font, color: u32, align: Align) -> i32 {
    let mut buf: Vec<u16> = s.encode_utf16().collect();
    if buf.is_empty() {
        return 0;
    }
    unsafe {
        let old = SelectObject(hdc, font.0 as HGDIOBJ);
        SetBkMode(hdc, TRANSPARENT as _);
        SetTextColor(hdc, color);
        // Measure first.
        let mut measure = *rc;
        DrawTextW(
            hdc,
            buf.as_mut_ptr(),
            buf.len() as i32,
            &mut measure,
            DT_SINGLELINE | DT_NOPREFIX | 0x0000_0400, /* DT_CALCRECT */
        );
        let mut r = *rc;
        let flags = DT_SINGLELINE
            | DT_VCENTER
            | DT_NOPREFIX
            | DT_END_ELLIPSIS
            | match align {
                Align::Left => DT_LEFT,
                Align::Right => DT_RIGHT,
            };
        DrawTextW(hdc, buf.as_mut_ptr(), buf.len() as i32, &mut r, flags);
        SelectObject(hdc, old);
        (measure.right - measure.left).min(rc.right - rc.left)
    }
}

/// Off-screen buffer for flicker-free painting.
pub struct BackBuffer {
    pub dc: HDC,
    bmp: HGDIOBJ,
    old: HGDIOBJ,
    w: i32,
    h: i32,
}

impl BackBuffer {
    pub fn new(target: HDC, w: i32, h: i32) -> BackBuffer {
        unsafe {
            let dc = CreateCompatibleDC(target);
            let bmp = CreateCompatibleBitmap(target, w.max(1), h.max(1)) as HGDIOBJ;
            let old = SelectObject(dc, bmp);
            BackBuffer { dc, bmp, old, w, h }
        }
    }

    pub fn present(&self, target: HDC) {
        unsafe { BitBlt(target, 0, 0, self.w, self.h, self.dc, 0, 0, SRCCOPY) };
    }
}

impl Drop for BackBuffer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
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
