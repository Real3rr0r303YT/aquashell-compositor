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

//! Vector status glyphs (Wi-Fi, Bluetooth, speaker, magnifier, Control
//! Center, lock, sun, moon...) drawn with signed distance functions, so
//! they stay crisp at every DPI. `size` is the glyph's box edge in pixels.

// Drawing helpers naturally take position, size and colors.
#![allow(clippy::too_many_arguments)]

use std::f32::consts::FRAC_PI_4;

use super::canvas::{Canvas, Rgba};

/// Icons that can be attached to popover rows and Control Center tiles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Glyph {
    /// Signal arcs 0..=3; `false` = radio off (slashed).
    Wifi(u8, bool),
    Bluetooth,
    /// Volume level 0..=1 and mute.
    Speaker(f32, bool),
    Sun,
    Lock,
    Drop,
    Headphones,
    Keyboard,
    Mouse,
    /// A game controller (Game Mode).
    Gamepad,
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
    if sa == 0 {
        return dst;
    }
    let inv = 255 - sa;
    let mut out = 0u32;
    for shift in [0u32, 8, 16, 24] {
        let s = (src >> shift) & 0xFF;
        let d = (dst >> shift) & 0xFF;
        out |= (s + (d * inv + 127) / 255).min(255) << shift;
    }
    out
}

/// Rasterizes `sdf` (negative inside) over the box `(x, y, w, h)`.
pub fn raster(
    c: &mut Canvas,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: Rgba,
    sdf: impl Fn(f32, f32) -> f32,
) {
    let x0 = (x.floor() as i32 - 1).clamp(0, c.w);
    let y0 = (y.floor() as i32 - 1).clamp(0, c.h);
    let x1 = ((x + w).ceil() as i32 + 1).clamp(0, c.w);
    let y1 = ((y + h).ceil() as i32 + 1).clamp(0, c.h);
    let opacity = c.opacity;
    for py in y0..y1 {
        for px in x0..x1 {
            let d = sdf(px as f32 + 0.5, py as f32 + 0.5);
            let cov = (0.5 - d).clamp(0.0, 1.0) * opacity;
            if cov > 0.0 {
                let i = (py * c.w + px) as usize;
                if let Some(p) = c.px.get_mut(i) {
                    *p = over(*p, premul(color, cov));
                }
            }
        }
    }
}

/// Distance to a segment `a..b`.
pub fn sd_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (pax, pay, bax, bay) = (px - ax, py - ay, bx - ax, by - ay);
    let len2 = (bax * bax + bay * bay).max(1e-6);
    let t = ((pax * bax + pay * bay) / len2).clamp(0.0, 1.0);
    let (dx, dy) = (pax - bax * t, pay - bay * t);
    (dx * dx + dy * dy).sqrt()
}

/// Thick polyline.
pub fn polyline(c: &mut Canvas, pts: &[(f32, f32)], width: f32, color: Rgba) {
    if pts.len() < 2 {
        return;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in pts {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    let hw = width / 2.0;
    raster(
        c,
        x0 - width,
        y0 - width,
        x1 - x0 + 2.0 * width,
        y1 - y0 + 2.0 * width,
        color,
        |px, py| {
            pts.windows(2)
                .map(|s| sd_segment(px, py, s[0].0, s[0].1, s[1].0, s[1].1))
                .fold(f32::MAX, f32::min)
                - hw
        },
    );
}

/// Ring arc centered at `(cx, cy)`, radius `r`, stroke `width`, spanning
/// `half_angle` radians to each side of straight up.
fn arc_up(c: &mut Canvas, cx: f32, cy: f32, r: f32, width: f32, half_angle: f32, color: Rgba) {
    let hw = width / 2.0;
    raster(
        c,
        cx - r - width,
        cy - r - width,
        2.0 * (r + width),
        r + 2.0 * width,
        color,
        |px, py| {
            let (dx, dy) = (px - cx, py - cy);
            let ang = dx.atan2(-dy).abs();
            if ang <= half_angle {
                ((dx * dx + dy * dy).sqrt() - r).abs() - hw
            } else {
                // Round caps at both ends.
                let (s, co) = half_angle.sin_cos();
                let ex = cx + r * s * dx.signum();
                let ey = cy - r * co;
                ((px - ex).powi(2) + (py - ey).powi(2)).sqrt() - hw
            }
        },
    );
}

/// macOS Wi-Fi fan: a dot and three arcs. Inactive arcs are dimmed;
/// `on = false` draws all arcs dim with a slash.
pub fn wifi(c: &mut Canvas, cx: f32, cy: f32, size: f32, bars: u8, on: bool, color: Rgba) {
    let dim = color.fade(0.28);
    let apex_y = cy + size * 0.36;
    let w = (size * 0.11).max(1.4);
    let dot = size * 0.09;
    let lit = |i: u8| on && bars > i;
    c.fill_circle(
        cx,
        apex_y - dot,
        dot,
        if on && bars > 0 { color } else { dim },
    );
    for i in 0..3u8 {
        let r = size * (0.27 + 0.2 * i as f32);
        arc_up(
            c,
            cx,
            apex_y,
            r,
            w,
            FRAC_PI_4,
            if lit(i) { color } else { dim },
        );
    }
    if !on {
        polyline(
            c,
            &[
                (cx - size * 0.38, cy - size * 0.38),
                (cx + size * 0.38, cy + size * 0.38),
            ],
            w,
            color,
        );
    }
}

/// The Bluetooth rune.
pub fn bluetooth(c: &mut Canvas, cx: f32, cy: f32, size: f32, color: Rgba) {
    let h = size * 0.42;
    let k = size * 0.2;
    let pts = [
        (cx - k, cy - h * 0.5),
        (cx + k, cy + h * 0.5),
        (cx, cy + h),
        (cx, cy - h),
        (cx + k, cy - h * 0.5),
        (cx - k, cy + h * 0.5),
    ];
    polyline(c, &pts, (size * 0.09).max(1.3), color);
}

/// Speaker with 0..=3 waves (muted: a small cross instead of waves).
pub fn speaker(c: &mut Canvas, cx: f32, cy: f32, size: f32, waves: u8, muted: bool, color: Rgba) {
    let left = cx - size * 0.42;
    let bw = size * 0.16;
    let bh = size * 0.3;
    c.fill_rrect(left, cy - bh / 2.0, bw, bh, size * 0.04, color);
    // Cone: trapezoid as the union of thin vertical slices.
    let cone_l = left + bw - 0.5;
    let cone_w = size * 0.2;
    raster(
        c,
        cone_l,
        cy - size * 0.4,
        cone_w,
        size * 0.8,
        color,
        |px, py| {
            let t = ((px - cone_l) / cone_w).clamp(0.0, 1.0);
            let half = bh / 2.0 + t * (size * 0.36 - bh / 2.0);
            let dy = (py - cy).abs() - half;
            let dx = (px - cone_l - cone_w / 2.0).abs() - cone_w / 2.0;
            dx.max(dy)
        },
    );
    let ox = cone_l + cone_w - size * 0.08;
    let w = (size * 0.08).max(1.2);
    if muted {
        let x = ox + size * 0.22;
        let k = size * 0.1;
        polyline(c, &[(x - k, cy - k), (x + k, cy + k)], w, color);
        polyline(c, &[(x - k, cy + k), (x + k, cy - k)], w, color);
        return;
    }
    for i in 0..3u8 {
        let r = size * (0.14 + 0.13 * i as f32);
        let col = if waves > i { color } else { color.fade(0.25) };
        let hw = w / 2.0;
        raster(
            c,
            ox,
            cy - r - w,
            r + w * 2.0,
            2.0 * (r + w),
            col,
            |px, py| {
                let (dx, dy) = (px - ox, py - cy);
                let ang = dy.atan2(dx).abs();
                if ang <= 0.85 {
                    ((dx * dx + dy * dy).sqrt() - r).abs() - hw
                } else {
                    let (s, co) = 0.85f32.sin_cos();
                    let ex = ox + r * co;
                    let ey = cy + r * s * dy.signum();
                    ((px - ex).powi(2) + (py - ey).powi(2)).sqrt() - hw
                }
            },
        );
    }
}

pub fn magnifier(c: &mut Canvas, cx: f32, cy: f32, size: f32, color: Rgba) {
    let r = size * 0.24;
    let w = (size * 0.1).max(1.3);
    let (ox, oy) = (cx - size * 0.07, cy - size * 0.07);
    raster(
        c,
        ox - r - w,
        oy - r - w,
        2.0 * (r + w),
        2.0 * (r + w),
        color,
        |px, py| (((px - ox).powi(2) + (py - oy).powi(2)).sqrt() - r).abs() - w / 2.0,
    );
    let d = r * 0.72 + w * 0.5;
    polyline(
        c,
        &[(ox + d, oy + d), (cx + size * 0.36, cy + size * 0.36)],
        w * 1.15,
        color,
    );
}

/// Control Center glyph: two pill switches (knob left on top, right below).
pub fn control_center(c: &mut Canvas, cx: f32, cy: f32, size: f32, color: Rgba) {
    let pw = size * 0.78;
    let ph = size * 0.3;
    let x = cx - pw / 2.0;
    let lw = (size * 0.07).max(1.1);
    for (i, knob_left) in [(0, true), (1, false)] {
        let y = cy - ph - size * 0.04 + i as f32 * (ph + size * 0.08);
        c.stroke_rrect(x, y, pw, ph, ph / 2.0, lw, color, color);
        let kx = if knob_left {
            x + ph / 2.0
        } else {
            x + pw - ph / 2.0
        };
        c.fill_circle(kx, y + ph / 2.0, ph * 0.3, color);
    }
}

pub fn lock(c: &mut Canvas, cx: f32, cy: f32, size: f32, color: Rgba) {
    let bw = size * 0.56;
    let bh = size * 0.42;
    let top = cy - size * 0.05;
    c.fill_rrect(cx - bw / 2.0, top, bw, bh, size * 0.08, color);
    let r = size * 0.17;
    let w = (size * 0.09).max(1.1);
    raster(
        c,
        cx - r - w,
        top - r * 2.2,
        2.0 * (r + w),
        r * 2.4,
        color,
        |px, py| {
            let sy = top - r * 0.2;
            if py > sy {
                // Straight legs of the shackle.
                ((px - cx).abs() - r).abs() - w / 2.0 + (py - top).max(0.0) * 10.0
            } else {
                (((px - cx).powi(2) + (py - sy).powi(2)).sqrt() - r).abs() - w / 2.0
            }
        },
    );
}

/// The IEC power symbol: a ring open at the top with a vertical bar.
pub fn power(c: &mut Canvas, cx: f32, cy: f32, size: f32, color: Rgba) {
    let r = size * 0.36;
    let w = (size * 0.1).max(1.2);
    let ext = r + w;
    raster(
        c,
        cx - ext,
        cy - ext - size * 0.12,
        2.0 * ext,
        2.0 * ext + size * 0.12,
        color,
        |px, py| {
            let (dx, dy) = (px - cx, py - cy);
            let ring = ((dx * dx + dy * dy).sqrt() - r).abs() - w / 2.0;
            // Gap of about 70 degrees at the top of the ring.
            let ring = if dy < 0.0 && dx.abs() < -dy * 0.75 {
                f32::MAX
            } else {
                ring
            };
            let bar = sd_segment(px, py, cx, cy - r - size * 0.08, cx, cy - r * 0.15) - w / 2.0;
            ring.min(bar)
        },
    );
}

/// A circular arrow (restart).
pub fn restart(c: &mut Canvas, cx: f32, cy: f32, size: f32, color: Rgba) {
    let r = size * 0.34;
    let w = (size * 0.09).max(1.2);
    // Arc from about 1 o'clock clockwise round to 11 o'clock.
    let pts: Vec<(f32, f32)> = (0..=28)
        .map(|i| {
            let a = (-60.0 + i as f32 * 10.0).to_radians();
            (cx + r * a.sin(), cy - r * a.cos())
        })
        .collect();
    polyline(c, &pts[..pts.len() - 1], w, color);
    // Arrow head at the start of the arc, pointing up-left.
    let (hx, hy) = pts[0];
    let a = size * 0.16;
    polyline(
        c,
        &[(hx + a * 0.2, hy - a), (hx, hy), (hx + a, hy + a * 0.15)],
        w,
        color,
    );
}

pub fn sun(c: &mut Canvas, cx: f32, cy: f32, size: f32, color: Rgba) {
    c.fill_circle(cx, cy, size * 0.17, color);
    let w = (size * 0.08).max(1.1);
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::FRAC_PI_4;
        let (s, co) = a.sin_cos();
        polyline(
            c,
            &[
                (cx + co * size * 0.3, cy + s * size * 0.3),
                (cx + co * size * 0.4, cy + s * size * 0.4),
            ],
            w,
            color,
        );
    }
}

pub fn moon(c: &mut Canvas, cx: f32, cy: f32, size: f32, color: Rgba) {
    let r = size * 0.34;
    let (ox, oy) = (cx + r * 0.55, cy - r * 0.45);
    raster(c, cx - r, cy - r, 2.0 * r, 2.0 * r, color, |px, py| {
        let d1 = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - r;
        let d2 = ((px - ox).powi(2) + (py - oy).powi(2)).sqrt() - r * 0.82;
        d1.max(-d2)
    });
}

/// A glass drop (used for the Glass Blur tile).
pub fn drop(c: &mut Canvas, cx: f32, cy: f32, size: f32, color: Rgba) {
    let r = size * 0.27;
    let by = cy + size * 0.12;
    let tip = cy - size * 0.4;
    raster(c, cx - r, tip, 2.0 * r, by + r - tip, color, |px, py| {
        let circle = ((px - cx).powi(2) + (py - by).powi(2)).sqrt() - r;
        // Triangle cone towards the tip.
        let t = ((by - py) / (by - tip)).clamp(0.0, 1.0);
        let half = r * (1.0 - t) * 0.98;
        let cone = if py < tip || py > by {
            f32::MAX
        } else {
            (px - cx).abs() - half
        };
        circle.min(cone)
    });
    c.fill_circle(
        cx - r * 0.35,
        by - r * 0.1,
        r * 0.22,
        Rgba::WHITE.alpha(0.55 * color.a),
    );
}

fn headphones(c: &mut Canvas, cx: f32, cy: f32, size: f32, color: Rgba) {
    let w = (size * 0.09).max(1.2);
    arc_up(
        c,
        cx,
        cy + size * 0.05,
        size * 0.32,
        w,
        std::f32::consts::FRAC_PI_2,
        color,
    );
    for s in [-1.0f32, 1.0] {
        c.fill_rrect(
            cx + s * size * 0.32 - size * 0.09,
            cy,
            size * 0.18,
            size * 0.3,
            size * 0.06,
            color,
        );
    }
}

fn keyboard(c: &mut Canvas, cx: f32, cy: f32, size: f32, color: Rgba) {
    let (w, h) = (size * 0.8, size * 0.5);
    c.stroke_rrect(
        cx - w / 2.0,
        cy - h / 2.0,
        w,
        h,
        size * 0.08,
        (size * 0.07).max(1.0),
        color,
        color,
    );
    for row in 0..2 {
        for col in 0..4 {
            c.fill_rrect(
                cx - w / 2.0 + size * (0.12 + col as f32 * 0.15),
                cy - h / 2.0 + size * (0.11 + row as f32 * 0.12),
                size * 0.08,
                size * 0.07,
                1.0,
                color,
            );
        }
    }
}

fn mouse(c: &mut Canvas, cx: f32, cy: f32, size: f32, color: Rgba) {
    let (w, h) = (size * 0.46, size * 0.72);
    c.stroke_rrect(
        cx - w / 2.0,
        cy - h / 2.0,
        w,
        h,
        w / 2.0,
        (size * 0.07).max(1.0),
        color,
        color,
    );
    c.fill_rrect(
        cx - 0.7,
        cy - h / 2.0 + size * 0.1,
        1.4,
        size * 0.16,
        0.7,
        color,
    );
}

/// A controller: a rounded body with two grips, a D-pad and two buttons cut
/// out of it.
fn gamepad(c: &mut Canvas, cx: f32, cy: f32, size: f32, color: Rgba) {
    let s = size;
    raster(
        c,
        cx - s * 0.5,
        cy - s * 0.32,
        s,
        s * 0.64,
        color,
        |px, py| {
            let (x, y) = (px - cx, py - cy);
            let bar = sd_segment(x, y, -s * 0.2, -s * 0.05, s * 0.2, -s * 0.05) - s * 0.15;
            let left = sd_segment(x, y, -s * 0.24, -s * 0.02, -s * 0.33, s * 0.17) - s * 0.11;
            let right = sd_segment(x, y, s * 0.24, -s * 0.02, s * 0.33, s * 0.17) - s * 0.11;
            let body = bar.min(left).min(right);
            let (dx, dy) = (-s * 0.21, -s * 0.05);
            let arm = s * 0.075;
            let t = s * 0.027;
            let dpad = (sd_segment(x, y, dx - arm, dy, dx + arm, dy) - t)
                .min(sd_segment(x, y, dx, dy - arm, dx, dy + arm) - t);
            let b1 = ((x - s * 0.16).powi(2) + (y + s * 0.01).powi(2)).sqrt() - s * 0.036;
            let b2 = ((x - s * 0.25).powi(2) + (y + s * 0.1).powi(2)).sqrt() - s * 0.036;
            body.max(-dpad.min(b1).min(b2))
        },
    );
}

/// Draws any [`Glyph`] centered at `(cx, cy)`.
pub fn draw(c: &mut Canvas, g: Glyph, cx: f32, cy: f32, size: f32, color: Rgba) {
    match g {
        Glyph::Wifi(bars, on) => wifi(c, cx, cy, size, bars, on, color),
        Glyph::Bluetooth => bluetooth(c, cx, cy, size, color),
        Glyph::Speaker(level, muted) => speaker(
            c,
            cx,
            cy,
            size,
            crate::sys::audio::waves(level, muted),
            muted,
            color,
        ),
        Glyph::Sun => sun(c, cx, cy, size, color),
        Glyph::Lock => lock(c, cx, cy, size, color),
        Glyph::Drop => drop(c, cx, cy, size, color),
        Glyph::Headphones => headphones(c, cx, cy, size, color),
        Glyph::Keyboard => keyboard(c, cx, cy, size, color),
        Glyph::Mouse => mouse(c, cx, cy, size, color),
        Glyph::Gamepad => gamepad(c, cx, cy, size, color),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_distance() {
        assert!((sd_segment(0.0, 1.0, -1.0, 0.0, 1.0, 0.0) - 1.0).abs() < 1e-5);
        assert!((sd_segment(3.0, 0.0, -1.0, 0.0, 1.0, 0.0) - 2.0).abs() < 1e-5);
    }

    #[test]
    fn glyphs_stay_inside_the_canvas() {
        // Drawing at the edges must never index out of bounds.
        let mut c = Canvas::new(16, 16);
        for g in [
            Glyph::Wifi(3, true),
            Glyph::Wifi(0, false),
            Glyph::Bluetooth,
            Glyph::Speaker(0.5, false),
            Glyph::Speaker(0.5, true),
            Glyph::Sun,
            Glyph::Lock,
            Glyph::Drop,
            Glyph::Headphones,
            Glyph::Mouse,
            Glyph::Gamepad,
        ] {
            draw(&mut c, g, 0.0, 15.0, 24.0, Rgba::WHITE);
        }
        moon(&mut c, 15.0, 0.0, 24.0, Rgba::WHITE);
        magnifier(&mut c, 8.0, 8.0, 40.0, Rgba::WHITE);
        control_center(&mut c, 8.0, 8.0, 40.0, Rgba::WHITE);
        assert!(c.px.iter().any(|&p| p != 0));
    }
}
