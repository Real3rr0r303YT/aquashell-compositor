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

//! Window actions (center, snap, fill, ...) and smooth move/resize animation.
//!
//! Every call into another process uses an asynchronous API
//! (`SWP_ASYNCWINDOWPOS`, `ShowWindowAsync`, `PostMessage`) so a hung
//! application can never block AquaShell's UI thread.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, IsHungAppWindow, IsIconic, IsZoomed, KillTimer, PostMessageW, SetTimer,
    SetWindowPos, ShowWindowAsync, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOOWNERZORDER,
    SWP_NOZORDER, SW_MINIMIZE, SW_RESTORE, WM_CLOSE,
};

use crate::config;
use crate::os::{rect_h, rect_w};

/// Timer id on the core window that drives animations.
pub const TIMER_ANIM: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WmAction {
    Center,
    SnapLeft,
    SnapRight,
    Fill,
    Restore,
    Minimize,
    Close,
}

impl WmAction {
    pub fn label(self) -> &'static str {
        match self {
            WmAction::Center => "Center",
            WmAction::SnapLeft => "Snap Left",
            WmAction::SnapRight => "Snap Right",
            WmAction::Fill => "Fill Screen",
            WmAction::Restore => "Restore Size",
            WmAction::Minimize => "Minimize",
            WmAction::Close => "Close Window",
        }
    }
}

/// Work area (screen minus app bars) of the monitor that contains `hwnd`.
pub fn monitor_work_area(hwnd: HWND) -> RECT {
    unsafe {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) != 0 {
            mi.rcWork
        } else {
            crate::os::work_area()
        }
    }
}

fn window_rect(hwnd: HWND) -> RECT {
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetWindowRect(hwnd, &mut rc) };
    rc
}

/// Visible frame (what the user sees) of a window.
fn visible_rect(hwnd: HWND) -> RECT {
    crate::dwm::frame_bounds(hwnd).unwrap_or_else(|| window_rect(hwnd))
}

/// Converts a desired *visible* rect into a `SetWindowPos` rect by adding
/// the invisible resize borders Windows 10/11 put around most windows.
fn to_window_rect(hwnd: HWND, visible: RECT) -> RECT {
    let outer = window_rect(hwnd);
    let Some(frame) = crate::dwm::frame_bounds(hwnd) else {
        return visible;
    };
    let clamp = |v: i32| v.clamp(0, 32);
    RECT {
        left: visible.left - clamp(frame.left - outer.left),
        top: visible.top - clamp(frame.top - outer.top),
        right: visible.right + clamp(outer.right - frame.right),
        bottom: visible.bottom + clamp(outer.bottom - frame.bottom),
    }
}

fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

/// Computes the target visible rect for a geometry action.
fn target_rect(action: WmAction, current: RECT, work: RECT) -> Option<RECT> {
    let cfg = config::current();
    let g = cfg.windows.gap;
    let (ww, wh) = (rect_w(&work), rect_h(&work));
    match action {
        WmAction::Fill => Some(rect(work.left + g, work.top + g, ww - 2 * g, wh - 2 * g)),
        WmAction::SnapLeft | WmAction::SnapRight => {
            let w = (ww - 3 * g) / 2;
            let x = if action == WmAction::SnapLeft {
                work.left + g
            } else {
                work.left + 2 * g + w
            };
            Some(rect(x, work.top + g, w, wh - 2 * g))
        }
        WmAction::Center => {
            let w = rect_w(&current).min(ww - 2 * g);
            let h = rect_h(&current).min(wh - 2 * g);
            Some(rect(
                work.left + (ww - w) / 2,
                work.top + (wh - h) / 2,
                w,
                h,
            ))
        }
        WmAction::Restore => {
            let w = (ww as f32 * cfg.windows.restore_width) as i32;
            let h = (wh as f32 * cfg.windows.restore_height) as i32;
            Some(rect(
                work.left + (ww - w) / 2,
                work.top + (wh - h) / 2,
                w,
                h,
            ))
        }
        WmAction::Minimize | WmAction::Close => None,
    }
}

/// Performs `action` on `hwnd`.
pub fn perform(action: WmAction, hwnd: HWND) -> Result<(), String> {
    if hwnd.is_null() {
        return Err("no window".into());
    }
    if unsafe { IsHungAppWindow(hwnd) } != 0 {
        return Err("the window is not responding".into());
    }
    match action {
        WmAction::Minimize => {
            unsafe { ShowWindowAsync(hwnd, SW_MINIMIZE) };
            return Ok(());
        }
        WmAction::Close => {
            unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
            return Ok(());
        }
        _ => {}
    }
    // Leave maximized / minimized state first, otherwise Windows ignores the move.
    unsafe {
        if IsZoomed(hwnd) != 0 || IsIconic(hwnd) != 0 {
            ShowWindowAsync(hwnd, SW_RESTORE);
        }
    }
    let current = visible_rect(hwnd);
    let work = monitor_work_area(hwnd);
    let target = target_rect(action, current, work).ok_or("unsupported action")?;
    animate(hwnd, window_rect(hwnd), to_window_rect(hwnd, target));
    log::debug!(
        "{} -> {}x{} at {},{}",
        action.label(),
        rect_w(&target),
        rect_h(&target),
        target.left,
        target.top
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Animation
// ---------------------------------------------------------------------------

struct Anim {
    hwnd: isize,
    from: RECT,
    to: RECT,
    start: Instant,
    duration: Duration,
}

thread_local! {
    static ANIMS: RefCell<Vec<Anim>> = const { RefCell::new(Vec::new()) };
}

fn place(hwnd: HWND, rc: &RECT) {
    unsafe {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            rc.left,
            rc.top,
            rect_w(rc),
            rect_h(rc),
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS,
        );
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

fn lerp(a: i32, b: i32, t: f32) -> i32 {
    a + ((b - a) as f32 * t).round() as i32
}

/// Moves `hwnd` from `from` to `to`, animated if enabled.
pub fn animate(hwnd: HWND, from: RECT, to: RECT) {
    let cfg = config::current();
    if !cfg.animations.enabled || cfg.animations.duration_ms == 0 {
        place(hwnd, &to);
        return;
    }
    let anim = Anim {
        hwnd: hwnd as isize,
        from,
        to,
        start: Instant::now(),
        duration: Duration::from_millis(cfg.animations.duration_ms as u64),
    };
    ANIMS.with(|a| {
        let mut list = a.borrow_mut();
        list.retain(|x| x.hwnd != anim.hwnd);
        list.push(anim);
    });
    let core = crate::app::core_hwnd();
    // ~100 fps request; Windows timer resolution caps the real rate (~64 fps).
    unsafe { SetTimer(core, TIMER_ANIM, 10, None) };
}

/// Advances all running animations; called from the core window's WM_TIMER.
pub fn tick() {
    let now = Instant::now();
    let frames: Vec<(isize, RECT, bool)> = ANIMS.with(|a| {
        let mut list = a.borrow_mut();
        let frames = list
            .iter()
            .map(|an| {
                let t = (now - an.start).as_secs_f32() / an.duration.as_secs_f32();
                let done = t >= 1.0;
                let e = ease_out_cubic(t.min(1.0));
                let rc = RECT {
                    left: lerp(an.from.left, an.to.left, e),
                    top: lerp(an.from.top, an.to.top, e),
                    right: lerp(an.from.right, an.to.right, e),
                    bottom: lerp(an.from.bottom, an.to.bottom, e),
                };
                (an.hwnd, rc, done)
            })
            .collect::<Vec<_>>();
        list.retain(|an| (now - an.start) < an.duration);
        frames
    });
    for (hwnd, rc, _) in &frames {
        place(*hwnd as HWND, rc);
    }
    if ANIMS.with(|a| a.borrow().is_empty()) {
        unsafe { KillTimer(crate::app::core_hwnd(), TIMER_ANIM) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_halves_do_not_overlap() {
        let work = rect(0, 0, 1920, 1040);
        let l = target_rect(WmAction::SnapLeft, work, work).unwrap();
        let r = target_rect(WmAction::SnapRight, work, work).unwrap();
        assert!(l.right <= r.left);
        assert_eq!(rect_h(&l), rect_h(&r));
    }

    #[test]
    fn easing_bounds() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
    }
}
