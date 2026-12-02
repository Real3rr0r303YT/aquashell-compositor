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

//! Per-monitor work areas while the native taskbar is hidden.
//!
//! # Who owns the reservation: AppBar or `SPI_SETWORKAREA`?
//!
//! **The AppBar API owns it.** The top bar and (with `dock.reserve_space`)
//! the dock register as app bars (`ui/appbar.rs`). Explorer is the app bar
//! manager: it recomputes every monitor's work area from the registered app
//! bars after display, DPI, sign-in and Explorer restarts, and it keeps other
//! app-bar-aware programs in sync. Writing those reservations with
//! `SPI_SETWORKAREA` instead would be overwritten by Explorer's next
//! recompute and would fight other docks.
//!
//! `SPI_SETWORKAREA` is only a **corrector** used while the taskbar is hidden:
//! - it reclaims space the hidden (auto-hidden) taskbar still keeps reserved
//!   on its edge - this happens on some builds, for secondary taskbars and
//!   in the moment before Explorer applies the auto-hide change;
//! - it insets an edge if a work area ever overlaps one of our app bars.
//!
//! Targets are always computed from the *monitor* rectangle and the
//! rectangles the shell granted to our app bars - never from the current work
//! area - so a reservation can never be subtracted twice, and running the
//! corrector repeatedly is idempotent. Edges that neither the taskbar nor
//! AquaShell own are left alone (other programs' app bars keep their space).
//!
//! The original work areas are saved in the taskbar marker before anything
//! changes and are written back on every restore path.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    PostMessageW, SystemParametersInfoW, HWND_BROADCAST, SPIF_SENDCHANGE, SPI_SETWORKAREA,
    WM_SETTINGCHANGE,
};

use crate::monitors::{self, Rect};
use crate::ui::appbar::Edge;

/// Work area of one monitor before AquaShell changed anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedWorkArea {
    pub monitor: Rect,
    pub work: Rect,
}

/// Current work areas of every monitor, *without* the space AquaShell's own
/// app bars reserve: this is what must come back when AquaShell is gone.
/// (The taskbar can be hidden by a config reload while the top bar is
/// already registered; saving that work area verbatim would leave a dead
/// strip at the top of the screen after quitting.)
pub fn snapshot() -> Vec<SavedWorkArea> {
    let ours = our_bars();
    monitors::all()
        .into_iter()
        .map(|m| SavedWorkArea {
            monitor: m.rect,
            work: without_ours(m.rect, m.work, &ours),
        })
        .collect()
}

/// Gives back the edges of `work` that only our app bars inset.
pub fn without_ours(monitor: Rect, work: Rect, ours: &[(Edge, Rect)]) -> Rect {
    let mut w = work;
    for (edge, rect) in ours {
        if !rect.intersects(&monitor) {
            continue;
        }
        let target = target_edge(&monitor, *edge, ours);
        let mut probe = monitor;
        set_edge(&mut probe, *edge, target);
        let current = inset(&w, &monitor, *edge);
        if current > 0 && current == inset(&probe, &monitor, *edge) {
            set_edge(&mut w, *edge, inset_to_coord(&monitor, *edge, 0));
        }
    }
    w
}

/// Coordinate of `edge` inset by `by` pixels from the monitor edge.
fn inset_to_coord(monitor: &Rect, edge: Edge, by: i32) -> i32 {
    match edge {
        Edge::Top => monitor.top + by,
        Edge::Bottom => monitor.bottom - by,
        Edge::Left => monitor.left + by,
        Edge::Right => monitor.right - by,
    }
}

/// Which edge of `monitor` a taskbar rectangle belongs to, and its thickness.
/// Works for auto-hidden bars that are mostly slid off-screen, too.
pub fn bar_edge(bar: Rect, monitor: Rect) -> Option<(Edge, i32)> {
    if bar.is_empty() || monitor.is_empty() {
        return None;
    }
    let cx = (bar.left + bar.right) / 2;
    let cy = (bar.top + bar.bottom) / 2;
    let mcx = (monitor.left + monitor.right) / 2;
    let mcy = (monitor.top + monitor.bottom) / 2;
    if bar.width() >= bar.height() {
        let edge = if cy < mcy { Edge::Top } else { Edge::Bottom };
        Some((edge, bar.height()))
    } else {
        let edge = if cx < mcx { Edge::Left } else { Edge::Right };
        Some((edge, bar.width()))
    }
}

/// Distance of `edge` of `r` from the same edge of `monitor` (how far it is inset).
fn inset(r: &Rect, monitor: &Rect, edge: Edge) -> i32 {
    match edge {
        Edge::Top => r.top - monitor.top,
        Edge::Bottom => monitor.bottom - r.bottom,
        Edge::Left => r.left - monitor.left,
        Edge::Right => monitor.right - r.right,
    }
}

fn set_edge(r: &mut Rect, edge: Edge, v: i32) {
    match edge {
        Edge::Top => r.top = v,
        Edge::Bottom => r.bottom = v,
        Edge::Left => r.left = v,
        Edge::Right => r.right = v,
    }
}

/// Where `edge` of the work area must be so that it excludes exactly our
/// app bars on that edge (or the monitor edge if there are none).
fn target_edge(monitor: &Rect, edge: Edge, ours: &[(Edge, Rect)]) -> i32 {
    let mine = ours
        .iter()
        .filter(|(e, r)| *e == edge && r.intersects(monitor))
        .map(|(_, r)| *r);
    match edge {
        Edge::Top => mine.map(|r| r.bottom).fold(monitor.top, i32::max),
        Edge::Bottom => mine.map(|r| r.top).fold(monitor.bottom, i32::min),
        Edge::Left => mine.map(|r| r.right).fold(monitor.left, i32::max),
        Edge::Right => mine.map(|r| r.left).fold(monitor.right, i32::min),
    }
}

/// The work area a monitor should have while the taskbar is hidden.
///
/// - `taskbars`: edges (and thickness) of hidden taskbars on this monitor.
///   Their space is reclaimed, but only if the current inset is not larger
///   than the taskbar itself - a bigger gap belongs to someone else.
/// - `ours`: rectangles granted to AquaShell's app bars (any monitor).
///   The work area is never allowed to overlap them.
pub fn corrected(
    monitor: Rect,
    current: Rect,
    taskbars: &[(Edge, i32)],
    ours: &[(Edge, Rect)],
) -> Rect {
    let mut w = current;
    for &(edge, thickness) in taskbars {
        let target = target_edge(&monitor, edge, ours);
        let mut probe = monitor;
        set_edge(&mut probe, edge, target);
        let gap = inset(&w, &monitor, edge) - inset(&probe, &monitor, edge);
        if gap > 0 && gap <= thickness + 2 {
            set_edge(&mut w, edge, target);
        }
    }
    for (edge, rect) in ours {
        if !rect.intersects(&monitor) {
            continue;
        }
        let target = target_edge(&monitor, *edge, ours);
        let mut probe = monitor;
        set_edge(&mut probe, *edge, target);
        if inset(&w, &monitor, *edge) < inset(&probe, &monitor, *edge) {
            set_edge(&mut w, *edge, target);
        }
    }
    if w.is_empty() || !monitor.contains(&w) {
        current
    } else {
        w
    }
}

fn our_bars() -> Vec<(Edge, Rect)> {
    crate::ui::appbar::reservations()
        .into_iter()
        .map(|r| (r.edge, Rect::from_win(&r.rect)))
        .collect()
}

/// Stops a feedback loop if Explorer keeps undoing our correction.
fn rate_limited() -> bool {
    const WINDOW: Duration = Duration::from_secs(30);
    const MAX_SETS: usize = 8;
    static SETS: Mutex<Vec<Instant>> = Mutex::new(Vec::new());
    let Ok(mut sets) = SETS.lock() else {
        return true;
    };
    sets.retain(|t| t.elapsed() < WINDOW);
    if sets.len() >= MAX_SETS {
        if sets.len() == MAX_SETS {
            log::warn!("work area keeps changing back - pausing corrections for a moment");
            sets.push(Instant::now());
        }
        return true;
    }
    sets.push(Instant::now());
    false
}

/// Reclaims the hidden taskbar's space and keeps our app bars excluded on
/// every monitor. Runs on the UI thread after layout changes; does nothing
/// while the taskbar is visible.
pub fn enforce() {
    if !crate::taskbar::is_hidden() {
        return;
    }
    let ours = our_bars();
    let bars = crate::taskbar::bar_rects();
    for m in monitors::all() {
        let taskbars: Vec<(Edge, i32)> = bars
            .iter()
            .filter(|b| monitors::for_rect(**b).is_some_and(|bm| bm.handle == m.handle))
            .filter_map(|b| bar_edge(*b, m.rect))
            .collect();
        let want = corrected(m.rect, m.work, &taskbars, &ours);
        if want == m.work || rate_limited() {
            continue;
        }
        log::info!(
            "work area {:?} -> {:?} (monitor {:?})",
            m.work,
            want,
            m.rect
        );
        let mut rc = want.to_win();
        unsafe {
            SystemParametersInfoW(
                SPI_SETWORKAREA,
                0,
                &mut rc as *mut _ as *mut core::ffi::c_void,
                SPIF_SENDCHANGE,
            );
        }
    }
}

/// Writes saved work areas back. Only monitors whose geometry is unchanged
/// are touched; everything else is left to Explorer's own recompute.
///
/// Safe from any thread and from the panic hook: it never sends messages
/// synchronously (the change notification is posted).
pub fn restore(saved: &[SavedWorkArea]) {
    if saved.is_empty() {
        return;
    }
    let current = monitors::all();
    let mut changed = false;
    for s in saved {
        let Some(m) = current.iter().find(|m| m.rect == s.monitor) else {
            continue;
        };
        if !m.rect.contains(&s.work) || s.work.is_empty() || m.work == s.work {
            continue;
        }
        let mut rc = s.work.to_win();
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_SETWORKAREA,
                0,
                &mut rc as *mut _ as *mut core::ffi::c_void,
                0,
            )
        };
        changed |= ok != 0;
    }
    if changed {
        unsafe {
            PostMessageW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                SPI_SETWORKAREA as usize,
                0,
            )
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON: Rect = Rect::new(0, 0, 1920, 1080);

    #[test]
    fn bar_edges() {
        assert_eq!(
            bar_edge(Rect::new(0, 1032, 1920, 1080), MON),
            Some((Edge::Bottom, 48))
        );
        // Auto-hidden: slid down, two pixels visible.
        assert_eq!(
            bar_edge(Rect::new(0, 1078, 1920, 1126), MON),
            Some((Edge::Bottom, 48))
        );
        assert_eq!(
            bar_edge(Rect::new(0, 0, 1920, 40), MON),
            Some((Edge::Top, 40))
        );
        assert_eq!(
            bar_edge(Rect::new(1858, 0, 1920, 1080), MON),
            Some((Edge::Right, 62))
        );
        assert_eq!(
            bar_edge(Rect::new(0, 0, 62, 1080), MON),
            Some((Edge::Left, 62))
        );
        assert_eq!(bar_edge(Rect::default(), MON), None);
    }

    #[test]
    fn reclaims_taskbar_space() {
        let current = Rect::new(0, 0, 1920, 1032);
        let w = corrected(MON, current, &[(Edge::Bottom, 48)], &[]);
        assert_eq!(w, MON);
    }

    #[test]
    fn keeps_our_bars_and_never_double_subtracts() {
        let topbar = (Edge::Top, Rect::new(0, 0, 1920, 32));
        let dock = (Edge::Bottom, Rect::new(0, 1000, 1920, 1080));
        // Explorer already excluded the top bar; the hidden taskbar still holds 48 px.
        let current = Rect::new(0, 32, 1920, 1032);
        let w = corrected(MON, current, &[(Edge::Bottom, 48)], &[topbar, dock]);
        assert_eq!(w, Rect::new(0, 32, 1920, 1000));
        // Idempotent: running again changes nothing.
        let again = corrected(MON, w, &[(Edge::Bottom, 48)], &[topbar, dock]);
        assert_eq!(again, w);
    }

    #[test]
    fn insets_edges_overlapping_our_bars() {
        let topbar = (Edge::Top, Rect::new(0, 0, 1920, 32));
        let w = corrected(MON, MON, &[], &[topbar]);
        assert_eq!(w, Rect::new(0, 32, 1920, 1080));
    }

    #[test]
    fn leaves_foreign_reservations_alone() {
        // Something else reserves 200 px at the bottom: more than the taskbar.
        let current = Rect::new(0, 0, 1920, 880);
        let w = corrected(MON, current, &[(Edge::Bottom, 48)], &[]);
        assert_eq!(w, current);
        // A third-party bar on the left is untouched as well.
        let current = Rect::new(100, 0, 1920, 1032);
        let w = corrected(MON, current, &[(Edge::Bottom, 48)], &[]);
        assert_eq!(w, Rect::new(100, 0, 1920, 1080));
    }

    #[test]
    fn saved_work_area_excludes_our_bars() {
        let topbar = (Edge::Top, Rect::new(0, 0, 1920, 30));
        // Taskbar visible at the bottom, top bar registered at the top.
        let work = Rect::new(0, 30, 1920, 1032);
        assert_eq!(
            without_ours(MON, work, &[topbar]),
            Rect::new(0, 0, 1920, 1032)
        );
        // Nothing of ours registered: unchanged.
        assert_eq!(without_ours(MON, work, &[]), work);
        // A foreign bar that is thicker than ours is left alone.
        let foreign = Rect::new(0, 80, 1920, 1032);
        assert_eq!(without_ours(MON, foreign, &[topbar]), foreign);
    }

    #[test]
    fn ignores_bars_on_other_monitors() {
        let second = Rect::new(1920, 0, 3840, 1080);
        let topbar = (Edge::Top, Rect::new(0, 0, 1920, 32));
        let w = corrected(second, second, &[], &[topbar]);
        assert_eq!(w, second);
    }
}
