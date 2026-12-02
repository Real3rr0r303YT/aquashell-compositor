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

//! A tiny software renderer with a real alpha channel.
//!
//! GDI cannot draw translucent, anti-aliased shapes, and text drawn by GDI
//! has no alpha. Glass surfaces need both, so everything is rendered into a
//! premultiplied BGRA buffer here and copied to the window in one `BitBlt`.
//! Shapes use signed distance functions for smooth edges; text is rendered
//! by GDI into a coverage mask and composited in the wanted color.

// Drawing primitives naturally take x, y, w, h, radius, colors...
#![allow(clippy::too_many_arguments)]

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, DrawTextW, GetDC,
    ReleaseDC, SelectObject, SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS,
    DT_CALCRECT, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, HDC, HGDIOBJ, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{DrawIconEx, DI_NORMAL, HICON};

use super::Font;

/// Straight (non-premultiplied) color with components in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const TRANSPARENT: Rgba = Rgba {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    };
    pub const WHITE: Rgba = Rgba {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    pub const BLACK: Rgba = Rgba {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };

    pub const fn rgb(r: u8, g: u8, b: u8) -> Rgba {
        Rgba {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: 1.0,
        }
    }

    #[allow(clippy::self_named_constructors)]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Rgba {
        Rgba {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: a as f32 / 255.0,
        }
    }

    pub fn alpha(self, a: f32) -> Rgba {
        Rgba {
            a: a.clamp(0.0, 1.0),
            ..self
        }
    }

    pub fn fade(self, f: f32) -> Rgba {
        Rgba {
            a: (self.a * f).clamp(0.0, 1.0),
            ..self
        }
    }

    pub fn mix(self, other: Rgba, t: f32) -> Rgba {
        let t = t.clamp(0.0, 1.0);
        Rgba {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
            a: self.a + (other.a - self.a) * t,
        }
    }

    /// From a `#RRGGBB[AA]` string.
    pub fn parse(s: &str) -> Option<Rgba> {
        crate::config::parse_rgba(s).map(|(r, g, b, a)| Rgba::rgba(r, g, b, a))
    }

    /// Win32 `COLORREF` (0x00BBGGRR).
    pub fn colorref(self) -> u32 {
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
        c(self.r) | (c(self.g) << 8) | (c(self.b) << 16)
    }

    pub fn luminance(self) -> f32 {
        0.2126 * self.r + 0.7152 * self.g + 0.0722 * self.b
    }
}

/// A premultiplied BGRA image (e.g. a rendered icon).
#[derive(Clone)]
pub struct Bitmap {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

impl Bitmap {
    /// Renders an `HICON` at `size` x `size` with its alpha channel.
    pub fn from_icon(icon: HICON, size: i32) -> Option<Bitmap> {
        let mut dib = Dib::new(size, size)?;
        unsafe {
            DrawIconEx(
                dib.dc,
                0,
                0,
                icon,
                size,
                size,
                0,
                std::ptr::null_mut(),
                DI_NORMAL,
            );
        }
        let mut px = dib.pixels().to_vec();
        // Legacy icons without alpha: every drawn pixel is opaque.
        if px.iter().all(|p| p >> 24 == 0) {
            for p in px.iter_mut() {
                if *p & 0x00FF_FFFF != 0 {
                    *p |= 0xFF00_0000;
                }
            }
        }
        dib.release();
        Some(Bitmap {
            w: size,
            h: size,
            px,
        })
    }

    /// Applies `f(r, g, b, a)` (straight colors) to every pixel.
    pub fn map(&mut self, f: impl Fn(Rgba) -> Rgba) {
        for p in self.px.iter_mut() {
            let a = (*p >> 24) as f32 / 255.0;
            if a <= 0.0 {
                continue;
            }
            let un = |v: u32| ((v & 0xFF) as f32 / 255.0 / a).min(1.0);
            let c = f(Rgba {
                r: un(*p >> 16),
                g: un(*p >> 8),
                b: un(*p),
                a,
            });
            *p = premul(c, 1.0);
        }
    }
}

#[inline]
fn premul(c: Rgba, coverage: f32) -> u32 {
    let a = (c.a * coverage).clamp(0.0, 1.0);
    let ch = |v: f32| ((v.clamp(0.0, 1.0) * a) * 255.0 + 0.5) as u32;
    ((a * 255.0 + 0.5) as u32) << 24 | ch(c.r) << 16 | ch(c.g) << 8 | ch(c.b)
}

#[inline]
fn over(dst: u32, src: u32) -> u32 {
    let sa = src >> 24;
    if sa == 255 {
        return src;
    }
    if sa == 0 {
        return dst;
    }
    let inv = 255 - sa;
    let mut out = 0u32;
    for shift in [0u32, 8, 16, 24] {
        let s = (src >> shift) & 0xFF;
        let d = (dst >> shift) & 0xFF;
        let v = s + (d * inv + 127) / 255;
        out |= v.min(255) << shift;
    }
    out
}

/// Signed distance from `(px, py)` to a rounded rectangle.
#[inline]
fn sd_rrect(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - (hw - r);
    let qy = (py - cy).abs() - (hh - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

/// A GDI DIB section used for text and icon rasterization.
struct Dib {
    dc: HDC,
    bmp: HGDIOBJ,
    old: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Dib {
    fn new(w: i32, h: i32) -> Option<Dib> {
        if w <= 0 || h <= 0 {
            return None;
        }
        unsafe {
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h; // top-down
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            let screen = GetDC(std::ptr::null_mut());
            let dc = CreateCompatibleDC(screen);
            ReleaseDC(std::ptr::null_mut(), screen);
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bmp as HGDIOBJ);
            Some(Dib {
                dc,
                bmp: bmp as HGDIOBJ,
                old,
                bits: bits as *mut u32,
                w,
                h,
            })
        }
    }

    fn pixels(&self) -> &[u32] {
        unsafe { std::slice::from_raw_parts(self.bits, (self.w * self.h) as usize) }
    }

    fn pixels_mut(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }

    fn release(&mut self) {
        if !self.dc.is_null() {
            unsafe {
                SelectObject(self.dc, self.old);
                DeleteObject(self.bmp);
                DeleteDC(self.dc);
            }
            self.dc = std::ptr::null_mut();
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        self.release();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// The drawing surface.
pub struct Canvas {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
    /// Global opacity applied to everything drawn (used by fade animations).
    pub opacity: f32,
}

impl Canvas {
    pub fn new(w: i32, h: i32) -> Canvas {
        let w = w.max(1);
        let h = h.max(1);
        Canvas {
            w,
            h,
            px: vec![0; (w * h) as usize],
            opacity: 1.0,
        }
    }

    fn bounds(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> (i32, i32, i32, i32) {
        (
            (x0.floor() as i32).clamp(0, self.w),
            (y0.floor() as i32).clamp(0, self.h),
            (x1.ceil() as i32).clamp(0, self.w),
            (y1.ceil() as i32).clamp(0, self.h),
        )
    }

    /// Generic rounded-rect rasterizer: `shade(distance, y)` returns the
    /// color and coverage for a pixel.
    fn rrect_with(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        grow: f32,
        shade: impl Fn(f32, f32) -> Option<(Rgba, f32)>,
    ) {
        let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
        let (cx, cy, hw, hh) = (x + w / 2.0, y + h / 2.0, w / 2.0, h / 2.0);
        let (x0, y0, x1, y1) = self.bounds(
            x - grow - 1.0,
            y - grow - 1.0,
            x + w + grow + 1.0,
            y + h + grow + 1.0,
        );
        let opacity = self.opacity;
        for py in y0..y1 {
            let fy = py as f32 + 0.5;
            let row = (py * self.w) as usize;
            for px in x0..x1 {
                let fx = px as f32 + 0.5;
                let d = sd_rrect(fx, fy, cx, cy, hw, hh, r);
                if let Some((color, cov)) = shade(d, (fy - y) / h.max(1.0)) {
                    let cov = cov * opacity;
                    if cov > 0.0 {
                        let i = row + px as usize;
                        self.px[i] = over(self.px[i], premul(color, cov));
                    }
                }
            }
        }
    }

    pub fn fill_rrect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, color: Rgba) {
        self.rrect_with(x, y, w, h, r, 0.0, |d, _| {
            Some((color, (0.5 - d).clamp(0.0, 1.0)))
        });
    }

    /// Vertical gradient fill.
    pub fn fill_rrect_vgrad(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        top: Rgba,
        bottom: Rgba,
    ) {
        self.rrect_with(x, y, w, h, r, 0.0, |d, t| {
            Some((top.mix(bottom, t), (0.5 - d).clamp(0.0, 1.0)))
        });
    }

    /// Anti-aliased outline of `width` pixels, inside the shape.
    pub fn stroke_rrect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        width: f32,
        top: Rgba,
        bottom: Rgba,
    ) {
        self.rrect_with(x, y, w, h, r, 0.0, |d, t| {
            let outer = (0.5 - d).clamp(0.0, 1.0);
            let inner = (0.5 - (d + width)).clamp(0.0, 1.0);
            Some((top.mix(bottom, t), (outer - inner).max(0.0)))
        });
    }

    /// Soft shadow / glow around a rounded rect.
    pub fn shadow_rrect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, blur: f32, color: Rgba) {
        let blur = blur.max(1.0);
        self.rrect_with(x, y, w, h, r, blur, |d, _| {
            if d > blur {
                return None;
            }
            let t = 1.0 - ((d + blur * 0.3) / (blur * 1.3)).clamp(0.0, 1.0);
            Some((color, t * t * (3.0 - 2.0 * t)))
        });
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: Rgba) {
        self.fill_rrect(
            cx - radius,
            cy - radius,
            radius * 2.0,
            radius * 2.0,
            radius,
            color,
        );
    }

    /// Liquid-glass panel: tint, inner sheen, specular rim.
    pub fn glass_panel(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, style: &GlassStyle) {
        self.fill_rrect_vgrad(x, y, w, h, r, style.tint_top, style.tint_bottom);
        if style.specular {
            // Soft sheen on the upper part, like light caught in the glass.
            let sheen_h = (h * 0.55).min(h);
            self.fill_rrect_vgrad(x, y, w, sheen_h, r, style.sheen, Rgba::TRANSPARENT);
            self.stroke_rrect(x, y, w, h, r, 1.0, style.rim_top, style.rim_bottom);
            if r > 2.0 && h > 8.0 {
                // Inner highlight one pixel inside the rim.
                self.stroke_rrect(
                    x + 1.0,
                    y + 1.0,
                    w - 2.0,
                    h - 2.0,
                    (r - 1.0).max(0.0),
                    1.0,
                    style.rim_inner,
                    Rgba::TRANSPARENT,
                );
            }
        } else {
            self.stroke_rrect(x, y, w, h, r, 1.0, style.rim_bottom, style.rim_bottom);
        }
    }

    /// Draws a bitmap at its natural size.
    pub fn blit(&mut self, bmp: &Bitmap, x: i32, y: i32, opacity: f32) {
        self.blit_scaled(bmp, x as f32, y as f32, bmp.w as f32, bmp.h as f32, opacity);
    }

    /// Draws a bitmap scaled with bilinear filtering.
    pub fn blit_scaled(&mut self, bmp: &Bitmap, x: f32, y: f32, w: f32, h: f32, opacity: f32) {
        if bmp.w <= 0 || bmp.h <= 0 || w < 1.0 || h < 1.0 {
            return;
        }
        let opacity = (opacity * self.opacity).clamp(0.0, 1.0);
        let (x0, y0, x1, y1) = self.bounds(x, y, x + w, y + h);
        let sx = bmp.w as f32 / w;
        let sy = bmp.h as f32 / h;
        let same = (sx - 1.0).abs() < 1e-3
            && (sy - 1.0).abs() < 1e-3
            && x.fract() == 0.0
            && y.fract() == 0.0;
        for py in y0..y1 {
            for px in x0..x1 {
                let src = if same {
                    let ix = px - x as i32;
                    let iy = py - y as i32;
                    if ix < 0 || iy < 0 || ix >= bmp.w || iy >= bmp.h {
                        continue;
                    }
                    bmp.px[(iy * bmp.w + ix) as usize]
                } else {
                    sample_bilinear(
                        bmp,
                        (px as f32 + 0.5 - x) * sx - 0.5,
                        (py as f32 + 0.5 - y) * sy - 0.5,
                    )
                };
                let src = if opacity < 1.0 {
                    scale_px(src, opacity)
                } else {
                    src
                };
                let i = (py * self.w + px) as usize;
                self.px[i] = over(self.px[i], src);
            }
        }
    }

    /// Measures single-line text.
    pub fn measure(text: &str, font: &Font) -> (i32, i32) {
        let mut buf: Vec<u16> = text.encode_utf16().collect();
        if buf.is_empty() {
            return (0, 0);
        }
        unsafe {
            let screen = GetDC(std::ptr::null_mut());
            let old = SelectObject(screen, font.0 as HGDIOBJ);
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: 10_000,
                bottom: 1000,
            };
            DrawTextW(
                screen,
                buf.as_mut_ptr(),
                buf.len() as i32,
                &mut rc,
                DT_SINGLELINE | DT_NOPREFIX | DT_CALCRECT,
            );
            SelectObject(screen, old);
            ReleaseDC(std::ptr::null_mut(), screen);
            (rc.right - rc.left, rc.bottom - rc.top)
        }
    }

    /// Draws single-line text vertically centered in the given box.
    /// Returns the drawn width.
    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &mut self,
        text: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        font: &Font,
        color: Rgba,
        align: Align,
    ) -> i32 {
        if text.is_empty() || w <= 0 || h <= 0 {
            return 0;
        }
        let (tw, _) = Canvas::measure(text, font);
        let draw_w = tw.min(w);
        let x = match align {
            Align::Left => x,
            Align::Center => x + (w - draw_w) / 2,
            Align::Right => x + w - draw_w,
        };
        let Some(mut dib) = Dib::new(draw_w.max(1), h) else {
            return 0;
        };
        let mut buf: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let old = SelectObject(dib.dc, font.0 as HGDIOBJ);
            SetBkMode(dib.dc, TRANSPARENT as _);
            SetTextColor(dib.dc, 0x00FF_FFFF);
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: draw_w,
                bottom: h,
            };
            DrawTextW(
                dib.dc,
                buf.as_mut_ptr(),
                buf.len() as i32,
                &mut rc,
                DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS | 0x0000_0004, /* DT_VCENTER */
            );
            SelectObject(dib.dc, old);
        }
        let opacity = self.opacity;
        let mask: Vec<u32> = dib.pixels_mut().to_vec();
        for py in 0..h {
            let ty = y + py;
            if ty < 0 || ty >= self.h {
                continue;
            }
            for px in 0..draw_w {
                let tx = x + px;
                if tx < 0 || tx >= self.w {
                    continue;
                }
                let m = mask[(py * draw_w + px) as usize];
                let cov = ((m >> 16) & 0xFF).max((m >> 8) & 0xFF).max(m & 0xFF) as f32 / 255.0;
                if cov > 0.0 {
                    let i = (ty * self.w + tx) as usize;
                    self.px[i] = over(self.px[i], premul(color, cov * opacity));
                }
            }
        }
        draw_w
    }

    /// Copies the canvas to a device context.
    pub fn present(&self, hdc: HDC) {
        let Some(mut dib) = Dib::new(self.w, self.h) else {
            return;
        };
        dib.pixels_mut().copy_from_slice(&self.px);
        unsafe { BitBlt(hdc, 0, 0, self.w, self.h, dib.dc, 0, 0, SRCCOPY) };
    }
}

fn scale_px(p: u32, f: f32) -> u32 {
    let mut out = 0;
    for shift in [0u32, 8, 16, 24] {
        let v = (((p >> shift) & 0xFF) as f32 * f + 0.5) as u32;
        out |= v.min(255) << shift;
    }
    out
}

fn sample_bilinear(bmp: &Bitmap, fx: f32, fy: f32) -> u32 {
    let x0 = fx.floor();
    let y0 = fy.floor();
    let tx = fx - x0;
    let ty = fy - y0;
    let get = |x: i32, y: i32| -> [f32; 4] {
        if x < 0 || y < 0 || x >= bmp.w || y >= bmp.h {
            return [0.0; 4];
        }
        let p = bmp.px[(y * bmp.w + x) as usize];
        [
            (p & 0xFF) as f32,
            ((p >> 8) & 0xFF) as f32,
            ((p >> 16) & 0xFF) as f32,
            (p >> 24) as f32,
        ]
    };
    let (ix, iy) = (x0 as i32, y0 as i32);
    let (a, b, c, d) = (
        get(ix, iy),
        get(ix + 1, iy),
        get(ix, iy + 1),
        get(ix + 1, iy + 1),
    );
    let mut out = 0u32;
    for k in 0..4 {
        let top = a[k] + (b[k] - a[k]) * tx;
        let bot = c[k] + (d[k] - c[k]) * tx;
        let v = (top + (bot - top) * ty + 0.5) as u32;
        out |= v.min(255) << (k * 8);
    }
    out
}

/// Colors that make up a glass surface (see `ui::glass_style`).
#[derive(Debug, Clone, Copy)]
pub struct GlassStyle {
    pub tint_top: Rgba,
    pub tint_bottom: Rgba,
    pub sheen: Rgba,
    pub rim_top: Rgba,
    pub rim_bottom: Rgba,
    pub rim_inner: Rgba,
    pub specular: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn over_is_identity_for_transparent() {
        assert_eq!(over(0x8011_2233, 0), 0x8011_2233);
        assert_eq!(over(0x8011_2233, 0xFF00_0000), 0xFF00_0000);
    }

    #[test]
    fn rrect_covers_center_not_corner() {
        let mut c = Canvas::new(20, 20);
        c.fill_rrect(0.0, 0.0, 20.0, 20.0, 8.0, Rgba::WHITE);
        assert_eq!(c.px[(10 * 20 + 10) as usize] >> 24, 255);
        assert_eq!(c.px[0] >> 24, 0);
    }

    #[test]
    fn premultiplied() {
        let p = premul(Rgba::rgba(255, 0, 0, 128), 1.0);
        assert_eq!(p >> 24, 128);
        assert_eq!((p >> 16) & 0xFF, 128);
    }
}
