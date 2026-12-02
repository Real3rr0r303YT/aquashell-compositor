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

//! Blurred "liquid glass" backdrops for AquaShell's own windows.
//!
//! The desktop behind a window is blurred by DWM through the accent policy
//! (`SetWindowCompositionAttribute`), which works the same way on Windows 10
//! (1803+) and Windows 11 and - unlike the Windows 11 system backdrops - also
//! for windows that never get activated (top bar, dock). The function is
//! resolved at runtime; if it is missing, AquaShell falls back to solid,
//! opaque surfaces.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

use crate::os::wide;

const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_DISABLED: u32 = 0;
const ACCENT_ENABLE_BLURBEHIND: u32 = 3;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;

#[repr(C)]
struct AccentPolicy {
    state: u32,
    flags: u32,
    /// Tint as 0xAABBGGRR.
    gradient: u32,
    animation: u32,
}

#[repr(C)]
struct CompositionData {
    attribute: u32,
    data: *mut c_void,
    size: usize,
}

type SetWca = unsafe extern "system" fn(HWND, *mut CompositionData) -> i32;

fn set_wca() -> Option<SetWca> {
    static FN: OnceLock<Option<usize>> = OnceLock::new();
    let addr = *FN.get_or_init(|| unsafe {
        let user32 = GetModuleHandleW(wide("user32.dll").as_ptr());
        if user32.is_null() {
            return None;
        }
        GetProcAddress(
            user32,
            c"SetWindowCompositionAttribute".as_ptr() as *const u8,
        )
        .map(|f| f as usize)
    });
    addr.map(|a| unsafe { std::mem::transmute::<usize, SetWca>(a) })
}

/// Requested blur strength.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blur {
    Strong,
    Light,
    Off,
}

impl Blur {
    pub fn from_config(s: &str) -> Blur {
        match s {
            "off" => Blur::Off,
            "light" => Blur::Light,
            _ => Blur::Strong,
        }
    }
}

/// Which backdrop technique is actually in use (shown in "About").
pub fn backend(blur: Blur) -> &'static str {
    match effective(blur) {
        Blur::Strong => "Acrylic blur (DWM accent policy)",
        Blur::Light => "Blur behind (DWM accent policy)",
        Blur::Off => "Solid surfaces",
    }
}

/// Clamps the requested blur to what this system supports.
pub fn effective(blur: Blur) -> Blur {
    if set_wca().is_none() {
        return Blur::Off;
    }
    // Acrylic arrived with Windows 10 1803 (build 17134).
    if blur == Blur::Strong && crate::os::build_number() < 17134 {
        return Blur::Light;
    }
    blur
}

/// Enables (or disables) the blurred backdrop. `tint` is straight RGBA.
pub fn apply(hwnd: HWND, blur: Blur, tint: (u8, u8, u8, u8)) -> Blur {
    let Some(f) = set_wca() else { return Blur::Off };
    let blur = effective(blur);
    let (r, g, b, a) = tint;
    // Acrylic misbehaves with a fully transparent gradient; keep a minimum.
    let a = if blur == Blur::Strong { a.max(0x10) } else { a };
    let mut policy = AccentPolicy {
        state: match blur {
            Blur::Strong => ACCENT_ENABLE_ACRYLICBLURBEHIND,
            Blur::Light => ACCENT_ENABLE_BLURBEHIND,
            Blur::Off => ACCENT_DISABLED,
        },
        flags: 2,
        gradient: (a as u32) << 24 | (b as u32) << 16 | (g as u32) << 8 | r as u32,
        animation: 0,
    };
    let mut data = CompositionData {
        attribute: WCA_ACCENT_POLICY,
        data: &mut policy as *mut AccentPolicy as *mut c_void,
        size: std::mem::size_of::<AccentPolicy>(),
    };
    let ok = unsafe { f(hwnd, &mut data) } != 0;
    if !ok {
        log::debug!("SetWindowCompositionAttribute failed");
        return Blur::Off;
    }
    blur
}

/// Clips the window to a rounded rectangle.
///
/// Windows 11 draws the accent blur over the whole window *rectangle* and
/// ignores the window region, which left dark square corners around every
/// rounded panel. There panels get their blur from a carrier window (see
/// [`apply_panel`]) that is shrunk to fit inside the rounded shape.
pub fn set_shape(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, radius: i32) {
    unsafe {
        let d = (radius * 2).max(0);
        let rgn = CreateRoundRectRgn(x, y, x + w + 1, y + h + 1, d, d);
        // The system owns the region after this call.
        SetWindowRgn(hwnd, rgn, 1);
    }
    let known = CARRIERS.with(|c| {
        let mut c = c.borrow_mut();
        let entry = c.iter_mut().find(|e| e.owner == hwnd as isize);
        entry.map(|e| e.radius = radius.max(0)).is_some()
    });
    if known {
        sync_carrier(hwnd);
    }
}

// ---------------------------------------------------------------------------
// Blur carriers (Windows 11)
// ---------------------------------------------------------------------------

const CARRIER_CLASS: &str = "AquaShell.GlassCarrier";
const EVENT_OBJECT_DESTROY: u32 = 0x8001;
const EVENT_OBJECT_SHOW: u32 = 0x8002;
const EVENT_OBJECT_HIDE: u32 = 0x8003;
const EVENT_OBJECT_LOCATIONCHANGE: u32 = 0x800B;

/// A panel and the window that carries its blur.
struct Carrier {
    owner: isize,
    glass: isize,
    radius: i32,
    /// The blur is on (otherwise the carrier stays hidden).
    on: bool,
}

thread_local! {
    static CARRIERS: RefCell<Vec<Carrier>> = const { RefCell::new(Vec::new()) };
    static HOOK: Cell<isize> = const { Cell::new(0) };
}

/// Panels use blur carriers on Windows 11, where the accent blur ignores
/// window regions; Windows 10 clips it to the region and needs none.
fn use_carriers() -> bool {
    crate::os::is_windows_11() && set_wca().is_some()
}

/// Backdrop for a panel window (Finder, menus, Control Center, ...).
///
/// On Windows 11 the panel itself gets no blur; its client area becomes a
/// per-pixel transparent DWM surface (so its painted rounded corners are
/// really transparent) and a separate, click-through carrier window right
/// below it provides blur and tint, inset so that its DWM-rounded corners
/// stay inside the panel's rounded corners. Elsewhere the panel is blurred
/// directly as before.
pub fn apply_panel(hwnd: HWND, blur: Blur, tint: (u8, u8, u8, u8)) -> Blur {
    if !use_carriers() {
        return apply(hwnd, blur, tint);
    }
    apply(hwnd, Blur::Off, tint);
    extend_frame(hwnd);
    let glass = carrier_for(hwnd);
    if glass.is_null() {
        return apply(hwnd, blur, tint);
    }
    let applied = if effective(blur) == Blur::Off {
        apply(glass, Blur::Off, tint);
        Blur::Off
    } else {
        apply(glass, blur, tint)
    };
    CARRIERS.with(|c| {
        if let Some(e) = c
            .borrow_mut()
            .iter_mut()
            .find(|e| e.glass == glass as isize)
        {
            e.on = applied != Blur::Off;
        }
    });
    sync_carrier(hwnd);
    applied
}

/// Lets DWM use the alpha channel of the whole client area.
fn extend_frame(hwnd: HWND) {
    use windows_sys::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea;
    use windows_sys::Win32::UI::Controls::MARGINS;
    let m = MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    };
    unsafe { DwmExtendFrameIntoClientArea(hwnd, &m) };
}

/// The carrier of `owner`, created on first use.
fn carrier_for(owner: HWND) -> HWND {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
        WS_POPUP,
    };
    let existing = CARRIERS.with(|c| {
        c.borrow()
            .iter()
            .find(|e| e.owner == owner as isize)
            .map(|e| e.glass)
    });
    if let Some(g) = existing {
        return g as HWND;
    }
    let class = super::register_class(CARRIER_CLASS, Some(carrier_wndproc));
    let g = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            class.as_ptr(),
            wide("AquaShell Glass").as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            super::hinstance(),
            std::ptr::null(),
        )
    };
    if g.is_null() {
        log::warn!("could not create a glass carrier window");
        return g;
    }
    CARRIERS.with(|c| {
        c.borrow_mut().push(Carrier {
            owner: owner as isize,
            glass: g as isize,
            radius: 0,
            on: false,
        })
    });
    install_hook();
    g
}

/// Places the carrier right below its (visible) panel, or hides it.
fn sync_carrier(owner: HWND) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, IsWindowVisible, SetWindowPos, ShowWindow, SWP_NOACTIVATE, SWP_SHOWWINDOW,
        SW_HIDE,
    };
    let Some((glass, radius, on)) = CARRIERS.with(|c| {
        c.borrow()
            .iter()
            .find(|e| e.owner == owner as isize)
            .map(|e| (e.glass as HWND, e.radius, e.on))
    }) else {
        return;
    };
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let visible =
        unsafe { IsWindowVisible(owner) } != 0 && unsafe { GetWindowRect(owner, &mut rc) } != 0;
    let scale = match unsafe { GetDpiForWindow(owner) } {
        0 => 1.0,
        d => d as f32 / 96.0,
    };
    let inset = carrier_inset(radius as f32, crate::dwm::ROUND_CORNER_RADIUS * scale) as i32;
    let (w, h) = (
        rc.right - rc.left - 2 * inset,
        rc.bottom - rc.top - 2 * inset,
    );
    if !on || !visible || w < 2 || h < 2 {
        unsafe { ShowWindow(glass, SW_HIDE) };
        return;
    }
    round_corners(glass, radius > 0);
    unsafe {
        // Directly below the panel (and topmost like it).
        SetWindowPos(
            glass,
            owner,
            rc.left + inset,
            rc.top + inset,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

fn drop_carrier(owner: HWND) {
    let glass = CARRIERS.with(|c| {
        let mut c = c.borrow_mut();
        let i = c.iter().position(|e| e.owner == owner as isize)?;
        Some(c.remove(i).glass)
    });
    if let Some(g) = glass {
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(g as HWND) };
    }
}

/// Follows our own panels being shown, hidden, moved and destroyed.
fn install_hook() {
    use windows_sys::Win32::UI::Accessibility::SetWinEventHook;
    use windows_sys::Win32::UI::WindowsAndMessaging::WINEVENT_OUTOFCONTEXT;
    if HOOK.with(|h| h.get()) != 0 {
        return;
    }
    let hook = unsafe {
        SetWinEventHook(
            EVENT_OBJECT_DESTROY,
            EVENT_OBJECT_LOCATIONCHANGE,
            std::ptr::null_mut(),
            Some(on_event),
            std::process::id(),
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    };
    HOOK.with(|h| h.set(hook as isize));
}

unsafe extern "system" fn on_event(
    _hook: windows_sys::Win32::UI::Accessibility::HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if hwnd.is_null() || id_object != 0 || id_child != 0 {
        return;
    }
    let ours = CARRIERS.with(|c| {
        c.try_borrow()
            .is_ok_and(|c| c.iter().any(|e| e.owner == hwnd as isize))
    });
    if !ours {
        return;
    }
    crate::safety::guard("glass carrier", (), || match event {
        EVENT_OBJECT_DESTROY => drop_carrier(hwnd),
        EVENT_OBJECT_SHOW | EVENT_OBJECT_HIDE | EVENT_OBJECT_LOCATIONCHANGE => sync_carrier(hwnd),
        _ => {}
    });
}

/// The carrier paints nothing (only the DWM backdrop shows) and never
/// takes input.
unsafe extern "system" fn carrier_wndproc(
    h: HWND,
    msg: u32,
    wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, HTTRANSPARENT, MA_NOACTIVATE, WM_ERASEBKGND, WM_MOUSEACTIVATE,
        WM_NCHITTEST, WM_PAINT,
    };
    match msg {
        WM_PAINT => {
            super::paint_with(h, |_| {});
            0
        }
        WM_ERASEBKGND => 1,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as _,
        WM_NCHITTEST => HTTRANSPARENT as _,
        _ => DefWindowProcW(h, msg, wparam, lparam),
    }
}

/// Windows 11: DWM-rounded corners (they clip the accent blur, unlike
/// window regions) without the 1 px system border.
pub fn round_corners(hwnd: HWND, round: bool) {
    if crate::dwm::set_corner_preference(hwnd, if round { 2 } else { 1 }) {
        crate::dwm::set_border_color(hwnd, crate::dwm::COLOR_NONE);
    }
}

/// How far a blur carrier with Windows 11's rounded corners (`dwm_radius`)
/// must be inset into a shape with corner `radius` so that none of its blur
/// shows outside the shape's rounded corners.
pub fn carrier_inset(radius: f32, dwm_radius: f32) -> f32 {
    if radius <= dwm_radius {
        return 0.0;
    }
    ((radius - dwm_radius) * (1.0 - std::f32::consts::FRAC_1_SQRT_2)).ceil()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carrier_fits_inside_the_shape() {
        assert_eq!(carrier_inset(8.0, 8.0), 0.0);
        assert_eq!(carrier_inset(4.0, 8.0), 0.0);
        // r = 30: the inner arc (radius 8, center at k+8) must stay inside
        // the outer arc (radius 30, center at 30) along the diagonal.
        let k = carrier_inset(30.0, 8.0);
        assert_eq!(k, 7.0);
        let gap = (30.0 - (k + 8.0)) * std::f32::consts::SQRT_2;
        assert!(gap + 8.0 <= 30.0 + 0.01);
    }
}
