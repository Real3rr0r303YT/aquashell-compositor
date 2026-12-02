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

//! Pure geometry of the dock: the magnification curve, the shelf layout
//! along the dock axis, the mapping between dock space and the screen,
//! hit testing and the auto-hide decision. Nothing here touches Win32, so
//! all of it is unit tested.
//!
//! Dock space uses two axes: `u` runs along the dock (it is a screen
//! coordinate: x for horizontal docks, y for vertical ones) and `v` grows
//! away from the screen edge, starting at the shelf's outer edge.

use std::f32::consts::PI;

/// The screen edge the dock is attached to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Bottom,
    Top,
    Left,
    Right,
}

impl Side {
    pub fn from_config(s: &str) -> Side {
        match s.trim().to_ascii_lowercase().as_str() {
            "top" => Side::Top,
            "left" => Side::Left,
            "right" => Side::Right,
            _ => Side::Bottom,
        }
    }

    pub fn horizontal(self) -> bool {
        matches!(self, Side::Bottom | Side::Top)
    }
}

/// A rectangle in dock space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DRect {
    pub u: f32,
    pub v: f32,
    pub lu: f32,
    pub lv: f32,
}

impl DRect {
    pub fn end_u(&self) -> f32 {
        self.u + self.lu
    }

    pub fn end_v(&self) -> f32 {
        self.v + self.lv
    }

    pub fn contains(&self, u: f32, v: f32) -> bool {
        u >= self.u && u < self.end_u() && v >= self.v && v < self.end_v()
    }

    pub fn offset_v(self, dv: f32) -> DRect {
        DRect {
            v: self.v + dv,
            ..self
        }
    }
}

/// Maps dock space to screen coordinates and back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub side: Side,
    /// Screen coordinate of the shelf's outer edge (`v = 0`): a y value for
    /// horizontal docks, an x value for vertical ones.
    pub edge: f32,
}

impl Frame {
    /// Screen rectangle `(x, y, w, h)` of a dock-space rectangle.
    pub fn to_screen(self, r: DRect) -> (f32, f32, f32, f32) {
        match self.side {
            Side::Bottom => (r.u, self.edge - r.v - r.lv, r.lu, r.lv),
            Side::Top => (r.u, self.edge + r.v, r.lu, r.lv),
            Side::Left => (self.edge + r.v, r.u, r.lv, r.lu),
            Side::Right => (self.edge - r.v - r.lv, r.u, r.lv, r.lu),
        }
    }

    /// Dock-space point `(u, v)` of a screen point.
    pub fn to_dock(self, x: f32, y: f32) -> (f32, f32) {
        match self.side {
            Side::Bottom => (x, self.edge - y),
            Side::Top => (x, y - self.edge),
            Side::Left => (y, x - self.edge),
            Side::Right => (y, self.edge - x),
        }
    }
}

/// Bell-shaped (raised cosine) magnification: `mag` right under the
/// pointer, falling smoothly to 1.0 at `range` and beyond.
pub fn magnify(distance: f32, range: f32, mag: f32) -> f32 {
    if mag <= 1.0 || range <= 0.0 || !distance.is_finite() {
        return 1.0;
    }
    let x = (distance.abs() / range).min(1.0);
    let weight = (1.0 + (PI * x).cos()) / 2.0;
    1.0 + (mag - 1.0) * weight
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotKind {
    Icon,
    Separator,
}

/// One entry of the shelf as the layout sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlotIn {
    pub kind: SlotKind,
    /// 0.0 (collapsed) .. 1.0 (fully present); animates on add / remove.
    pub presence: f32,
    /// Current magnification of an icon (1.0 at rest).
    pub scale: f32,
}

#[cfg(test)]
impl SlotIn {
    pub fn icon(presence: f32, scale: f32) -> SlotIn {
        SlotIn {
            kind: SlotKind::Icon,
            presence,
            scale,
        }
    }

    pub fn separator(presence: f32) -> SlotIn {
        SlotIn {
            kind: SlotKind::Separator,
            presence,
            scale: 1.0,
        }
    }
}

/// Sizes in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    /// Icon size at rest.
    pub base: f32,
    /// Space between icons.
    pub gap: f32,
    /// Inner padding of the shelf.
    pub pad: f32,
    /// Extra room between the icons and the outer edge for running dots.
    pub dot_zone: f32,
    /// Width of a separator slot.
    pub sep_w: f32,
    /// Peak magnification factor (1.0 = off).
    pub mag: f32,
    /// Distance at which magnification has faded out completely.
    pub range: f32,
}

impl Metrics {
    /// Thickness of the shelf (constant: magnified icons grow out of it).
    pub fn thickness(&self) -> f32 {
        self.base + 2.0 * self.pad + self.dot_zone
    }

    /// `v` of an icon's outer-edge side.
    pub fn icon_v(&self) -> f32 {
        self.pad + self.dot_zone
    }

    /// Upper bound of how much longer the magnified content can get than
    /// the content at rest (used to size the window).
    pub fn max_extra(&self) -> f32 {
        if self.mag <= 1.0 {
            return 0.0;
        }
        let step = (self.base + self.gap).max(1.0);
        self.base * (self.mag - 1.0) * (2.0 * self.range / step + 1.0)
    }
}

/// Result of a layout pass, in dock space.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// One rectangle per slot (icons are square; collapsed slots are empty).
    pub slots: Vec<DRect>,
    pub shelf: DRect,
}

fn width(slot: &SlotIn, m: &Metrics, magnified: bool) -> f32 {
    match slot.kind {
        SlotKind::Icon if magnified => m.base * slot.scale.max(0.0),
        SlotKind::Icon => m.base,
        SlotKind::Separator => m.sep_w,
    }
}

fn presence(slot: &SlotIn) -> f32 {
    slot.presence.clamp(0.0, 1.0)
}

/// Start offsets of each slot (relative to the content start) and the
/// content length.
fn run(slots: &[SlotIn], m: &Metrics, magnified: bool) -> (Vec<f32>, f32) {
    let mut x = 0.0;
    let mut starts = Vec::with_capacity(slots.len());
    let mut max_p: f32 = 0.0;
    for s in slots {
        starts.push(x);
        let p = presence(s);
        x += (width(s, m, magnified) + m.gap) * p;
        max_p = max_p.max(p);
    }
    // The trailing gap is not part of the content.
    (starts, (x - m.gap * max_p).max(0.0))
}

/// Content length of the shelf at rest (without padding).
pub fn rest_length(slots: &[SlotIn], m: &Metrics) -> f32 {
    run(slots, m, false).1
}

/// Maps a rest-layout offset to the magnified layout so that the point
/// under the pointer stays on the same spot of the same icon.
fn map_offset(x: f32, slots: &[SlotIn], m: &Metrics) -> f32 {
    let (mut rx, mut mx) = (0.0f32, 0.0f32);
    if x <= 0.0 {
        return x;
    }
    for s in slots {
        let p = presence(s);
        let rw = width(s, m, false) * p;
        let mw = width(s, m, true) * p;
        let g = m.gap * p;
        if x < rx + rw {
            // Inside the item: scale proportionally.
            return if rw > 0.0 {
                mx + (x - rx) / rw * mw
            } else {
                mx
            };
        }
        if x < rx + rw + g {
            // Inside the gap after it: keep the distance to the item.
            return mx + mw + (x - rx - rw);
        }
        rx += rw + g;
        mx += mw + g;
    }
    x - rx + mx
}

/// Lays out the shelf.
///
/// * `center` - `u` of the dock's center at rest (usually the screen center).
/// * `anchor` - `u` of the pointer while magnifying: the magnified layout is
///   shifted so the icon under the pointer stays under it.
/// * `bounds` - the shelf is kept inside this `u` range.
pub fn layout(
    slots: &[SlotIn],
    m: &Metrics,
    center: f32,
    anchor: Option<f32>,
    bounds: (f32, f32),
) -> Layout {
    let (_, rest_len) = run(slots, m, false);
    let (starts, mag_len) = run(slots, m, true);
    let rest_start = center - rest_len / 2.0;
    let mut start = match anchor {
        Some(a) if a.is_finite() => a - map_offset(a - rest_start, slots, m),
        _ => center - mag_len / 2.0,
    };
    let lo = bounds.0 + m.pad;
    let hi = bounds.1 - m.pad;
    if mag_len > hi - lo {
        start = (lo + hi - mag_len) / 2.0;
    } else if start < lo {
        start = lo;
    } else if start + mag_len > hi {
        start = hi - mag_len;
    }
    let thick = m.thickness();
    let rects = slots
        .iter()
        .zip(starts.iter())
        .map(|(s, x)| {
            let p = presence(s);
            let len = width(s, m, true) * p;
            match s.kind {
                SlotKind::Icon => DRect {
                    u: start + x,
                    v: m.icon_v(),
                    lu: len,
                    lv: len,
                },
                SlotKind::Separator => DRect {
                    u: start + x,
                    v: m.pad + m.dot_zone * 0.5,
                    lu: len,
                    lv: (thick - 2.0 * m.pad - m.dot_zone * 0.5).max(0.0),
                },
            }
        })
        .collect();
    Layout {
        slots: rects,
        shelf: DRect {
            u: start - m.pad,
            v: 0.0,
            lu: mag_len + 2.0 * m.pad,
            lv: thick,
        },
    }
}

/// Target magnification of every slot for a pointer at `mouse` (dock
/// space `u`), measured on the layout at rest to avoid feedback loops.
pub fn target_scales(slots: &[SlotIn], m: &Metrics, center: f32, mouse: Option<f32>) -> Vec<f32> {
    let Some(mouse) = mouse else {
        return vec![1.0; slots.len()];
    };
    let (starts, rest_len) = run(slots, m, false);
    let rest_start = center - rest_len / 2.0;
    slots
        .iter()
        .zip(starts.iter())
        .map(|(s, x)| match s.kind {
            SlotKind::Icon => {
                let c = rest_start + x + m.base * presence(s) / 2.0;
                magnify(mouse - c, m.range, m.mag)
            }
            SlotKind::Separator => 1.0,
        })
        .collect()
}

/// The icon slot at a dock-space point, if any. Inside the shelf the whole
/// slot (including half of each neighboring gap) counts; above the shelf
/// only the (magnified) icon itself does.
pub fn hit(layout: &Layout, kinds: &[SlotKind], m: &Metrics, u: f32, v: f32) -> Option<usize> {
    let shelf = layout.shelf;
    if v < shelf.v {
        return None;
    }
    let in_shelf = v < shelf.end_v();
    if in_shelf && (u < shelf.u || u >= shelf.end_u()) {
        return None;
    }
    layout.slots.iter().zip(kinds.iter()).position(|(r, k)| {
        if *k != SlotKind::Icon || r.lu < 1.0 {
            return false;
        }
        if in_shelf {
            u >= r.u - m.gap / 2.0 && u < r.end_u() + m.gap / 2.0
        } else {
            r.contains(u, v)
        }
    })
}

/// The area in which the pointer keeps the dock "hovered": the shelf, the
/// strip between it and the screen edge, and everything magnified icons
/// cover. `edge_room` is the distance from the shelf to the screen edge.
pub fn hot_zone(layout: &Layout, edge_room: f32, slack: f32) -> DRect {
    let shelf = layout.shelf;
    let top = layout
        .slots
        .iter()
        .map(|r| r.end_v())
        .fold(shelf.end_v(), f32::max);
    DRect {
        u: shelf.u - slack,
        v: -edge_room - slack,
        lu: shelf.lu + 2.0 * slack,
        lv: top + edge_room + 2.0 * slack,
    }
}

/// Auto-hide decision. Returns whether the dock should be hidden.
///
/// * `inside` - the pointer is over the dock (or a menu of it is open).
/// * `idle_ms` - time since the pointer was last inside.
/// * `trigger` - the pointer touches the screen-edge trigger strip.
pub fn auto_hide(hidden: bool, inside: bool, idle_ms: u64, delay_ms: u64, trigger: bool) -> bool {
    if inside || trigger {
        return false;
    }
    hidden || idle_ms >= delay_ms
}

/// Exponential smoothing towards `target` (frame-rate independent).
pub fn approach(current: f32, target: f32, dt_s: f32, tau_s: f32) -> f32 {
    if tau_s <= 0.0 || !current.is_finite() {
        return target;
    }
    let k = 1.0 - (-dt_s.max(0.0) / tau_s).exp();
    let next = current + (target - current) * k;
    if (next - target).abs() < 0.002 {
        target
    } else {
        next
    }
}

/// Icon sizes to request: the rest size, an intermediate and the fully
/// magnified size, so drawing never downscales by more than ~1.3x or
/// upscales at all (as long as the shell has big enough icons).
pub fn icon_ladder(base: i32, mag: f32) -> Vec<i32> {
    let base = base.clamp(8, 256);
    let top = ((base as f32) * mag.max(1.0)).ceil() as i32;
    let top = top.clamp(base, 256);
    let mut sizes = vec![base];
    let mut s = base;
    while s < top {
        s = (((s as f32) * 1.3).floor() as i32).max(s + 1).min(top);
        sizes.push(s);
    }
    sizes
}

/// The smallest size of the ladder that is at least `want`, or the largest.
pub fn pick_size(ladder: &[i32], want: f32) -> i32 {
    ladder
        .iter()
        .copied()
        .find(|s| *s as f32 + 0.5 >= want)
        .or_else(|| ladder.last().copied())
        .unwrap_or(want.ceil() as i32)
}

/// Vertical offset of a launch bounce at `t` seconds (0 when done).
pub fn bounce(t: f32, height: f32) -> f32 {
    const PERIOD: f32 = 0.6;
    const BOUNCES: f32 = 2.0;
    if !(0.0..PERIOD * BOUNCES).contains(&t) {
        return 0.0;
    }
    let phase = (t % PERIOD) / PERIOD;
    let damp = 1.0 - 0.35 * (t / PERIOD).floor();
    height * damp * (PI * phase).sin()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m() -> Metrics {
        Metrics {
            base: 48.0,
            gap: 6.0,
            pad: 9.0,
            dot_zone: 4.0,
            sep_w: 13.0,
            mag: 2.0,
            range: 48.0 * 3.0,
        }
    }

    fn icons(n: usize) -> Vec<SlotIn> {
        vec![SlotIn::icon(1.0, 1.0); n]
    }

    #[test]
    fn side_parsing() {
        assert_eq!(Side::from_config("top"), Side::Top);
        assert_eq!(Side::from_config(" Left "), Side::Left);
        assert_eq!(Side::from_config("whatever"), Side::Bottom);
        assert!(Side::Top.horizontal() && !Side::Right.horizontal());
    }

    #[test]
    fn magnification_curve() {
        assert_eq!(magnify(0.0, 100.0, 2.0), 2.0);
        assert_eq!(magnify(100.0, 100.0, 2.0), 1.0);
        assert_eq!(magnify(500.0, 100.0, 2.0), 1.0);
        assert!((magnify(50.0, 100.0, 2.0) - 1.5).abs() < 1e-5);
        assert_eq!(magnify(30.0, 100.0, 2.0), magnify(-30.0, 100.0, 2.0));
        // Monotonic falloff.
        let mut last = f32::MAX;
        for d in 0..=100 {
            let s = magnify(d as f32, 100.0, 1.8);
            assert!(s <= last);
            last = s;
        }
        // Disabled.
        assert_eq!(magnify(0.0, 100.0, 1.0), 1.0);
        assert_eq!(magnify(f32::NAN, 100.0, 2.0), 1.0);
    }

    #[test]
    fn rest_layout_is_centered() {
        let m = m();
        let slots = icons(4);
        let l = layout(&slots, &m, 1000.0, None, (0.0, 2000.0));
        let len = 4.0 * 48.0 + 3.0 * 6.0;
        assert!((rest_length(&slots, &m) - len).abs() < 1e-3);
        assert!((l.shelf.lu - (len + 18.0)).abs() < 1e-3);
        assert!((l.shelf.u + l.shelf.lu / 2.0 - 1000.0).abs() < 1e-3);
        assert_eq!(l.slots[0].u, l.shelf.u + 9.0);
        assert_eq!(l.slots[1].u, l.slots[0].u + 54.0);
        assert_eq!(l.shelf.lv, 48.0 + 18.0 + 4.0);
        assert_eq!(l.slots[0].v, 13.0);
    }

    #[test]
    fn separators_take_room() {
        let m = m();
        let slots = vec![
            SlotIn::icon(1.0, 1.0),
            SlotIn::separator(1.0),
            SlotIn::icon(1.0, 1.0),
        ];
        let expected = 48.0 * 2.0 + 13.0 + 2.0 * 6.0;
        assert!((rest_length(&slots, &m) - expected).abs() < 1e-3);
    }

    #[test]
    fn presence_collapses_slots() {
        let m = m();
        let mut slots = icons(3);
        slots[1].presence = 0.0;
        assert!((rest_length(&slots, &m) - (2.0 * 48.0 + 6.0)).abs() < 1e-3);
        slots[1].presence = 0.5;
        let half = rest_length(&slots, &m);
        assert!(half > 2.0 * 48.0 + 6.0 && half < 3.0 * 48.0 + 12.0);
        let all_gone = vec![SlotIn::icon(0.0, 1.0); 2];
        assert_eq!(rest_length(&all_gone, &m), 0.0);
    }

    #[test]
    fn anchor_keeps_icon_under_pointer() {
        let m = m();
        let slots = icons(7);
        let rest = layout(&slots, &m, 1000.0, None, (0.0, 2000.0));
        for (i, r) in rest.slots.iter().enumerate() {
            for frac in [0.1f32, 0.5, 0.9] {
                let mouse = r.u + r.lu * frac;
                let scales = target_scales(&slots, &m, 1000.0, Some(mouse));
                let mag: Vec<SlotIn> = scales.iter().map(|s| SlotIn::icon(1.0, *s)).collect();
                let l = layout(&mag, &m, 1000.0, Some(mouse), (0.0, 2000.0));
                let hit = l.slots[i];
                let f = (mouse - hit.u) / hit.lu;
                assert!((f - frac).abs() < 1e-3, "icon {i} frac {frac} -> {f}");
            }
        }
    }

    #[test]
    fn magnified_icon_is_largest_and_shelf_grows() {
        let m = m();
        let slots = icons(5);
        let rest = layout(&slots, &m, 500.0, None, (0.0, 1000.0));
        let mouse = rest.slots[2].u + rest.slots[2].lu / 2.0;
        let scales = target_scales(&slots, &m, 500.0, Some(mouse));
        assert!((scales[2] - 2.0).abs() < 1e-4);
        assert!(scales[1] < scales[2] && scales[0] < scales[1]);
        assert_eq!(scales[1], scales[3]);
        let mag: Vec<SlotIn> = scales.iter().map(|s| SlotIn::icon(1.0, *s)).collect();
        let l = layout(&mag, &m, 500.0, Some(mouse), (0.0, 1000.0));
        assert!(l.shelf.lu > rest.shelf.lu);
        assert!(l.shelf.lu - rest.shelf.lu <= m.max_extra() + 1e-3);
        // Symmetric pointer -> symmetric growth.
        let left = rest.shelf.u - l.shelf.u;
        let right = l.shelf.end_u() - rest.shelf.end_u();
        assert!((left - right).abs() < 1e-3);
        // Thickness never changes; icons grow outwards.
        assert_eq!(l.shelf.lv, rest.shelf.lv);
        assert!(l.slots[2].end_v() > l.shelf.end_v());
    }

    #[test]
    fn layout_respects_bounds() {
        let m = m();
        let slots = icons(3);
        let l = layout(&slots, &m, 10.0, None, (0.0, 1000.0));
        assert!(l.shelf.u >= 0.0);
        let l = layout(&slots, &m, 995.0, None, (0.0, 1000.0));
        assert!(l.shelf.end_u() <= 1000.0 + 1e-3);
    }

    #[test]
    fn hit_testing() {
        let m = m();
        let slots = vec![
            SlotIn::icon(1.0, 1.0),
            SlotIn::separator(1.0),
            SlotIn::icon(1.0, 1.0),
        ];
        let kinds: Vec<SlotKind> = slots.iter().map(|s| s.kind).collect();
        let l = layout(&slots, &m, 500.0, None, (0.0, 1000.0));
        let c0 = l.slots[0].u + 24.0;
        assert_eq!(hit(&l, &kinds, &m, c0, 30.0), Some(0));
        // In the shelf padding below the icon still counts.
        assert_eq!(hit(&l, &kinds, &m, c0, 2.0), Some(0));
        // Separators are never hit.
        let sep = l.slots[1].u + l.slots[1].lu / 2.0;
        assert_eq!(hit(&l, &kinds, &m, sep, 30.0), None);
        assert_eq!(hit(&l, &kinds, &m, l.slots[2].u + 1.0, 30.0), Some(2));
        // Outside the shelf.
        assert_eq!(hit(&l, &kinds, &m, l.shelf.u - 5.0, 30.0), None);
        assert_eq!(hit(&l, &kinds, &m, c0, -3.0), None);
        // Above the shelf only a magnified icon counts.
        assert_eq!(hit(&l, &kinds, &m, c0, l.shelf.lv + 5.0), None);
        let big = vec![
            SlotIn::icon(1.0, 2.0),
            SlotIn::separator(1.0),
            SlotIn::icon(1.0, 1.0),
        ];
        let l = layout(&big, &m, 500.0, None, (0.0, 1000.0));
        let c0 = l.slots[0].u + l.slots[0].lu / 2.0;
        assert_eq!(hit(&l, &kinds, &m, c0, l.shelf.lv + 5.0), Some(0));
    }

    #[test]
    fn hot_zone_covers_magnified_icons() {
        let m = m();
        let slots = vec![SlotIn::icon(1.0, 2.0)];
        let l = layout(&slots, &m, 500.0, None, (0.0, 1000.0));
        let z = hot_zone(&l, 8.0, 2.0);
        assert!(z.contains(l.shelf.u, -8.0));
        assert!(z.end_v() >= l.slots[0].end_v());
        assert!(!z.contains(l.shelf.u - 10.0, 10.0));
    }

    #[test]
    fn frame_round_trips() {
        let r = DRect {
            u: 100.0,
            v: 10.0,
            lu: 50.0,
            lv: 20.0,
        };
        for side in [Side::Bottom, Side::Top, Side::Left, Side::Right] {
            let f = Frame { side, edge: 800.0 };
            let (x, y, w, h) = f.to_screen(r);
            // The rect's corner closest to the screen edge maps back to v = 10.
            let (u0, v0) = f.to_dock(x + w / 2.0, y + h / 2.0);
            assert!((u0 - 125.0).abs() < 1e-3, "{side:?}");
            assert!((v0 - 20.0).abs() < 1e-3, "{side:?}");
        }
        let f = Frame {
            side: Side::Bottom,
            edge: 800.0,
        };
        assert_eq!(f.to_screen(r), (100.0, 770.0, 50.0, 20.0));
    }

    #[test]
    fn auto_hide_rules() {
        // Shown, pointer away but not long enough.
        assert!(!auto_hide(false, false, 100, 300, false));
        // Shown, pointer away long enough.
        assert!(auto_hide(false, false, 300, 300, false));
        // Hidden stays hidden until the edge is touched.
        assert!(auto_hide(true, false, 10, 300, false));
        assert!(!auto_hide(true, false, 10_000, 300, true));
        // Pointer inside always shows.
        assert!(!auto_hide(true, true, 10_000, 300, false));
    }

    #[test]
    fn smoothing_converges() {
        let mut x = 1.0;
        for _ in 0..200 {
            x = approach(x, 2.0, 0.016, 0.06);
        }
        assert_eq!(x, 2.0);
        assert_eq!(approach(1.0, 2.0, 0.016, 0.0), 2.0);
        let half = approach(0.0, 1.0, 0.06, 0.06);
        assert!(half > 0.6 && half < 0.66);
    }

    #[test]
    fn icon_sizes() {
        let l = icon_ladder(48, 2.0);
        assert_eq!(l.first(), Some(&48));
        assert_eq!(l.last(), Some(&96));
        for w in l.windows(2) {
            assert!(w[1] as f32 / w[0] as f32 <= 1.31);
        }
        assert_eq!(icon_ladder(48, 1.0), vec![48]);
        assert_eq!(*icon_ladder(200, 2.5).last().unwrap(), 256);
        assert_eq!(pick_size(&l, 48.0), 48);
        assert_eq!(pick_size(&l, 49.0), l[1]);
        assert_eq!(pick_size(&l, 500.0), 96);
    }

    #[test]
    fn bounce_shape() {
        assert_eq!(bounce(-0.1, 20.0), 0.0);
        assert_eq!(bounce(0.0, 20.0), 0.0);
        assert!((bounce(0.3, 20.0) - 20.0).abs() < 1e-3);
        assert!(bounce(0.9, 20.0) < 20.0 && bounce(0.9, 20.0) > 0.0);
        assert_eq!(bounce(5.0, 20.0), 0.0);
    }
}
