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

//! Small drawing helpers shared by the glass windows that have buttons
//! (Settings, power confirmation, lock screen).

use windows_sys::Win32::Foundation::RECT;

use super::canvas::{Align, Canvas, Rgba};
use super::{Font, Theme};

pub fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

pub fn contains(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

/// First hit whose rectangle contains the point.
pub fn hit<T: Copy>(hits: &[(T, RECT)], x: i32, y: i32) -> Option<T> {
    hits.iter()
        .find(|(_, r)| contains(r, x, y))
        .map(|(k, _)| *k)
}

/// Splits `text` into lines that fit `width`.
pub fn wrap(text: &str, font: &Font, width: i32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let candidate = if line.is_empty() {
            word.to_string()
        } else {
            format!("{line} {word}")
        };
        if !line.is_empty() && Canvas::measure(&candidate, font).0 > width {
            lines.push(std::mem::take(&mut line));
            line = word.to_string();
        } else {
            line = candidate;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// A capsule button. `primary` uses the accent colour.
pub fn button(
    c: &mut Canvas,
    theme: &Theme,
    r: &RECT,
    label: &str,
    font: &Font,
    primary: bool,
    hovered: bool,
) {
    let (fill, fg) = if primary {
        (theme.accent, theme.on_accent)
    } else {
        (theme.hover, theme.text)
    };
    let fill = if hovered {
        fill.mix(Rgba::WHITE, 0.18)
    } else {
        fill
    };
    let (x, y, w, h) = (
        r.left as f32,
        r.top as f32,
        (r.right - r.left) as f32,
        (r.bottom - r.top) as f32,
    );
    c.fill_rrect(x, y, w, h, h / 2.0, fill);
    c.stroke_rrect(
        x,
        y,
        w,
        h,
        h / 2.0,
        1.0,
        Rgba::WHITE.alpha(0.35),
        Rgba::TRANSPARENT,
    );
    c.text(
        label,
        r.left,
        r.top,
        r.right - r.left,
        r.bottom - r.top,
        font,
        fg,
        Align::Center,
    );
}

#[allow(clippy::too_many_arguments)]
/// A row of centred links separated by middle dots, e.g. the creator
/// credit and the support link. Returns each link's rectangle.
pub fn link_row<T: Copy + PartialEq>(
    c: &mut Canvas,
    theme: &Theme,
    links: &[(T, &str)],
    center_x: i32,
    y: i32,
    h: i32,
    font: &Font,
    hover: Option<T>,
    color: Rgba,
) -> Vec<(T, RECT)> {
    let dot = "  \u{b7}  ";
    let widths: Vec<i32> = links
        .iter()
        .map(|(_, t)| Canvas::measure(t, font).0)
        .collect();
    let dot_w = Canvas::measure(dot, font).0;
    let total = widths.iter().sum::<i32>() + dot_w * (links.len() as i32 - 1).max(0);
    let mut x = center_x - total / 2;
    let mut out = Vec::new();
    for (i, ((id, text), tw)) in links.iter().zip(widths).enumerate() {
        if i > 0 {
            c.text(dot, x, y, dot_w, h, font, color, Align::Left);
            x += dot_w;
        }
        let col = if hover == Some(*id) {
            theme.accent
        } else {
            color
        };
        c.text(text, x, y, tw, h, font, col, Align::Left);
        out.push((*id, rect(x, y, tw, h)));
        x += tw;
    }
    out
}
