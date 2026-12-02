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

//! System helpers used by the dock: per-pixel-alpha presentation of a
//! layered window, rounded window regions, shortcut targets, the
//! AppUserModelID of packaged processes and the Recycle Bin.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{CloseHandle, HWND, POINT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateRoundRectRgn, DeleteDC, DeleteObject, GetDC,
    ReleaseDC, SelectObject, SetWindowRgn, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, DIB_RGB_COLORS, HDC, HGDIOBJ,
};
use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows_sys::Win32::UI::Shell::{
    SHEmptyRecycleBinW, SHGetStockIconInfo, SHQueryRecycleBinW, SHGSI_ICONLOCATION, SHQUERYRBINFO,
    SHSTOCKICONINFO, SIID_RECYCLER, SIID_RECYCLERFULL,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, UpdateLayeredWindow, ULW_ALPHA};

use super::canvas::Canvas;
use crate::os::{from_wide, wide};

// ---------------------------------------------------------------------------
// Layered window surface
// ---------------------------------------------------------------------------

/// A DIB section kept alive between frames and pushed to a layered window
/// with `UpdateLayeredWindow` (premultiplied per-pixel alpha). Fully
/// transparent pixels are invisible and let clicks through.
pub struct Surface {
    dc: HDC,
    bmp: HGDIOBJ,
    old: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Surface {
    fn new(w: i32, h: i32) -> Option<Surface> {
        if w <= 0 || h <= 0 {
            return None;
        }
        unsafe {
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h;
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            let screen = GetDC(std::ptr::null_mut());
            let dc = CreateCompatibleDC(screen);
            ReleaseDC(std::ptr::null_mut(), screen);
            if dc.is_null() {
                return None;
            }
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bmp as HGDIOBJ);
            Some(Surface {
                dc,
                bmp: bmp as HGDIOBJ,
                old,
                bits: bits as *mut u32,
                w,
                h,
            })
        }
    }

    /// Copies `canvas` into the (re)allocated surface and shows it at
    /// screen position `(x, y)`.
    pub fn present(
        slot: &mut Option<Surface>,
        hwnd: HWND,
        x: i32,
        y: i32,
        canvas: &Canvas,
    ) -> bool {
        if slot
            .as_ref()
            .map_or(true, |s| s.w != canvas.w || s.h != canvas.h)
        {
            *slot = Surface::new(canvas.w, canvas.h);
        }
        let Some(s) = slot.as_mut() else {
            return false;
        };
        let n = (s.w * s.h) as usize;
        if canvas.px.len() < n {
            return false;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(canvas.px.as_ptr(), s.bits, n);
            let screen = GetDC(std::ptr::null_mut());
            let dst = POINT { x, y };
            let size = SIZE { cx: s.w, cy: s.h };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let ok =
                UpdateLayeredWindow(hwnd, screen, &dst, &size, s.dc, &src, 0, &blend, ULW_ALPHA);
            ReleaseDC(std::ptr::null_mut(), screen);
            ok != 0
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

/// Clips a window (and its DWM backdrop) to a rounded rectangle given in
/// window coordinates.
pub fn set_round_region(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, radius: i32) {
    unsafe {
        let d = (radius * 2).clamp(0, w.min(h).max(0));
        let rgn = CreateRoundRectRgn(x, y, x + w + 1, y + h + 1, d, d);
        // The system owns the region after this call.
        if !rgn.is_null() {
            SetWindowRgn(hwnd, rgn, 1);
        }
    }
}

// ---------------------------------------------------------------------------
// Shortcuts
// ---------------------------------------------------------------------------

fn u16_at(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize)
}

fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn ansi_at(b: &[u8], at: usize) -> Option<String> {
    let rest = b.get(at..)?;
    let end = rest.iter().position(|c| *c == 0)?;
    Some(String::from_utf8_lossy(&rest[..end]).into_owned())
}

fn utf16_at(b: &[u8], at: usize) -> Option<String> {
    let rest = b.get(at..)?;
    let mut out = Vec::new();
    for c in rest.chunks_exact(2) {
        let v = u16::from_le_bytes([c[0], c[1]]);
        if v == 0 {
            return Some(String::from_utf16_lossy(&out));
        }
        out.push(v);
    }
    None
}

/// Target path of a Shell Link (`.lnk`) file from its `LinkInfo` block
/// ([MS-SHLLINK]); `None` for links without a local target.
pub fn parse_lnk(b: &[u8]) -> Option<String> {
    const HAS_ID_LIST: usize = 0x1;
    const HAS_LINK_INFO: usize = 0x2;
    if u32_at(b, 0)? != 0x4C {
        return None;
    }
    let flags = u32_at(b, 0x14)?;
    let mut at = 0x4C;
    if flags & HAS_ID_LIST != 0 {
        at += 2 + u16_at(b, at)?;
    }
    if flags & HAS_LINK_INFO == 0 {
        return None;
    }
    let info = at;
    let header = u32_at(b, info + 4)?;
    let info_flags = u32_at(b, info + 8)?;
    if info_flags & 1 == 0 {
        return None; // no local base path (network-only target)
    }
    let base = if header >= 0x24 && u32_at(b, info + 28)? != 0 {
        utf16_at(b, info + u32_at(b, info + 28)?)?
    } else {
        ansi_at(b, info + u32_at(b, info + 16)?)?
    };
    let suffix = if header >= 0x24 && u32_at(b, info + 32)? != 0 {
        utf16_at(b, info + u32_at(b, info + 32)?).unwrap_or_default()
    } else {
        ansi_at(b, info + u32_at(b, info + 24)?).unwrap_or_default()
    };
    let path = base + &suffix;
    (!path.trim().is_empty()).then_some(path)
}

/// Target of a `.lnk` file on disk (small read; cached by the caller).
pub fn lnk_target(path: &str) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > 1 << 20 {
        return None;
    }
    parse_lnk(&std::fs::read(path).ok()?)
}

// ---------------------------------------------------------------------------
// Packaged apps
// ---------------------------------------------------------------------------

type GetAumid = unsafe extern "system" fn(*mut c_void, *mut u32, *mut u16) -> i32;

fn get_aumid_fn() -> Option<GetAumid> {
    static FN: OnceLock<Option<usize>> = OnceLock::new();
    let addr = *FN.get_or_init(|| unsafe {
        let k32 = GetModuleHandleW(wide("kernel32.dll").as_ptr());
        if k32.is_null() {
            return None;
        }
        GetProcAddress(k32, c"GetApplicationUserModelId".as_ptr() as *const u8).map(|f| f as usize)
    });
    addr.map(|a| unsafe { std::mem::transmute::<usize, GetAumid>(a) })
}

/// AppUserModelID of a packaged (Store / UWP / MSIX) process.
pub fn process_aumid(pid: u32) -> Option<String> {
    let f = get_aumid_fn()?;
    if pid == 0 {
        return None;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        let rc = f(h, &mut len, buf.as_mut_ptr());
        CloseHandle(h);
        if rc != 0 {
            return None;
        }
        let s = from_wide(&buf);
        (!s.is_empty()).then_some(s)
    }
}

// ---------------------------------------------------------------------------
// Recycle Bin
// ---------------------------------------------------------------------------

/// Icon source (for `ui::icons`) of the empty or full Recycle Bin, taken
/// from the shell's stock icons so it matches the system theme.
pub fn trash_icon(full: bool) -> String {
    if crate::config::current().icons.builtin_set {
        return if full {
            super::artwork::TRASH_FULL
        } else {
            super::artwork::TRASH_EMPTY
        }
        .to_string();
    }
    static CACHE: OnceLock<[Option<String>; 2]> = OnceLock::new();
    let cache = CACHE.get_or_init(|| {
        let get = |siid| unsafe {
            let mut info: SHSTOCKICONINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SHSTOCKICONINFO>() as u32;
            if SHGetStockIconInfo(siid, SHGSI_ICONLOCATION, &mut info) < 0 {
                return None;
            }
            let path = from_wide(&info.szPath);
            (!path.is_empty()).then(|| format!("res:{}|{path}", info.iIcon))
        };
        [get(SIID_RECYCLER), get(SIID_RECYCLERFULL)]
    });
    cache[full as usize]
        .clone()
        .unwrap_or_else(|| "path:shell:RecycleBinFolder".into())
}

static QUERYING: AtomicBool = AtomicBool::new(false);

fn query_trash() -> Option<bool> {
    unsafe {
        let mut info: SHQUERYRBINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<SHQUERYRBINFO>() as u32;
        if SHQueryRecycleBinW(std::ptr::null(), &mut info) < 0 {
            return None;
        }
        Some(info.i64NumItems > 0)
    }
}

/// Posts `msg` to `hwnd` with `wparam` 1 (full) / 0 (empty) once known.
/// The query can be slow (it walks every drive), so it runs on a thread.
pub fn query_trash_async(hwnd: HWND, msg: u32) {
    if QUERYING.swap(true, Ordering::SeqCst) {
        return;
    }
    let target = hwnd as isize;
    let spawned = std::thread::Builder::new()
        .name("aquashell-trash".into())
        .spawn(move || {
            let full = crate::safety::guard("recycle bin query", None, query_trash);
            QUERYING.store(false, Ordering::SeqCst);
            if let Some(full) = full {
                unsafe { PostMessageW(target as HWND, msg, full as usize, 0) };
            }
        });
    if spawned.is_err() {
        QUERYING.store(false, Ordering::SeqCst);
    }
}

/// Empties the Recycle Bin with the shell's own confirmation dialog, then
/// posts a fresh state like `query_trash_async`.
pub fn empty_trash_async(hwnd: HWND, msg: u32) {
    let target = hwnd as isize;
    let spawned = std::thread::Builder::new()
        .name("aquashell-empty-trash".into())
        .spawn(move || {
            crate::safety::guard("empty recycle bin", (), || unsafe {
                CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as _);
                // Flags 0: confirmation, progress UI and sound stay on.
                let hr = SHEmptyRecycleBinW(std::ptr::null_mut(), std::ptr::null(), 0);
                if hr < 0 {
                    log::debug!("SHEmptyRecycleBinW returned {hr:#x}");
                }
                CoUninitialize();
            });
            if let Some(full) = query_trash() {
                unsafe { PostMessageW(target as HWND, msg, full as usize, 0) };
            }
        });
    if let Err(e) = spawned {
        log::error!("could not empty the Recycle Bin: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal shortcut with a LinkInfo block holding `ansi` (and
    /// optionally a Unicode copy).
    fn lnk(ansi: &str, unicode: Option<&str>, id_list: bool) -> Vec<u8> {
        let mut b = vec![0u8; 0x4C];
        b[0] = 0x4C;
        let flags: u32 = 0x2 | if id_list { 0x1 } else { 0 };
        b[0x14..0x18].copy_from_slice(&flags.to_le_bytes());
        if id_list {
            b.extend_from_slice(&4u16.to_le_bytes());
            b.extend_from_slice(&[9, 9, 9, 9]);
        }
        let header: u32 = if unicode.is_some() { 0x24 } else { 0x1C };
        let mut info = vec![0u8; header as usize];
        let ansi_off = info.len();
        info.extend_from_slice(ansi.as_bytes());
        info.push(0);
        let suffix_off = info.len();
        info.push(0);
        let mut uni_off = 0usize;
        let mut uni_suffix = 0usize;
        if let Some(u) = unicode {
            uni_off = info.len();
            for c in u.encode_utf16() {
                info.extend_from_slice(&c.to_le_bytes());
            }
            info.extend_from_slice(&[0, 0]);
            uni_suffix = info.len();
            info.extend_from_slice(&[0, 0]);
        }
        let size = info.len() as u32;
        info[0..4].copy_from_slice(&size.to_le_bytes());
        info[4..8].copy_from_slice(&header.to_le_bytes());
        info[8..12].copy_from_slice(&1u32.to_le_bytes());
        info[16..20].copy_from_slice(&(ansi_off as u32).to_le_bytes());
        info[24..28].copy_from_slice(&(suffix_off as u32).to_le_bytes());
        if unicode.is_some() {
            info[28..32].copy_from_slice(&(uni_off as u32).to_le_bytes());
            info[32..36].copy_from_slice(&(uni_suffix as u32).to_le_bytes());
        }
        b.extend_from_slice(&info);
        b
    }

    #[test]
    fn lnk_ansi_target() {
        let b = lnk(r"C:\Apps\Tool.exe", None, true);
        assert_eq!(parse_lnk(&b).as_deref(), Some(r"C:\Apps\Tool.exe"));
    }

    #[test]
    fn lnk_unicode_target_wins() {
        let b = lnk(r"C:\Apps\?.exe", Some(r"C:\Apps\Ünï.exe"), false);
        assert_eq!(parse_lnk(&b).as_deref(), Some(r"C:\Apps\Ünï.exe"));
    }

    #[test]
    fn lnk_garbage() {
        assert_eq!(parse_lnk(b""), None);
        assert_eq!(parse_lnk(&[0u8; 200]), None);
        let mut b = lnk(r"C:\x.exe", None, false);
        b.truncate(0x50);
        assert_eq!(parse_lnk(&b), None);
    }
}
