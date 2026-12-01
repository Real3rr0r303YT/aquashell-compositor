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

//! Spotlight-style quick launcher: type, arrow keys, Enter.
//!
//! Sources: Start menu shortcuts (all users + current user), dock items and
//! built-in AquaShell commands. Typed URLs and paths can be opened directly.

use std::cell::RefCell;
use std::path::Path;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateRoundRectRgn, CreateSolidBrush, DeleteObject, EndPaint, InvalidateRect,
    SetBkColor, SetTextColor, SetWindowRgn, HBRUSH, HDC, HGDIOBJ, PAINTSTRUCT,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, GetWindowTextLengthW, GetWindowTextW,
    IsWindowVisible, MoveWindow, SendMessageW, SetForegroundWindow, SetWindowPos, SetWindowTextW,
    ShowWindow, HWND_TOPMOST, MSG, SWP_SHOWWINDOW, SW_HIDE, WM_ACTIVATE, WM_COMMAND,
    WM_CTLCOLOREDIT, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_PAINT, WM_SETFONT, WS_CHILD,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use super::{
    dpi, fill, palette, point_from_lparam, round_rect, text, Align, BackBuffer, Font, HwndSlot,
};
use crate::config;
use crate::os;

const CLASS: &str = "AquaShell.Launcher";
const ES_AUTOHSCROLL: u32 = 0x0080;
const EN_CHANGE: u32 = 0x0300;
const EM_SETSEL: u32 = 0x00B1;
const WA_INACTIVE: u32 = 0;
const VK_RETURN: usize = 0x0D;
const VK_ESCAPE: usize = 0x1B;
const VK_UP: usize = 0x26;
const VK_DOWN: usize = 0x28;
const INDEX_TTL: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    App,
    Dock,
    Command(Cmd),
    Open,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cmd {
    Reload,
    OpenConfig,
    ToggleDock,
    Support,
    About,
    Quit,
}

#[derive(Debug, Clone)]
struct Candidate {
    name: String,
    target: String,
    kind: Kind,
}

#[derive(Default)]
struct State {
    index: Vec<Candidate>,
    indexed_at: Option<Instant>,
    results: Vec<Candidate>,
    selected: usize,
    font: Option<Font>,
    small: Option<Font>,
    field_brush: isize,
}

thread_local! {
    static HWND_: HwndSlot = const { HwndSlot::new() };
    static EDIT: HwndSlot = const { HwndSlot::new() };
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn hwnd() -> HWND {
    HWND_.with(|h| h.get())
}

fn edit() -> HWND {
    EDIT.with(|h| h.get())
}

// ---------------------------------------------------------------------------
// Index & matching
// ---------------------------------------------------------------------------

fn scan_dir(dir: &Path, depth: usize, out: &mut Vec<Candidate>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth < 4 {
                scan_dir(&path, depth + 1, out);
            }
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !matches!(ext.as_str(), "lnk" | "url" | "exe" | "appref-ms") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let lower = stem.to_lowercase();
        // Skip uninstallers and documentation clutter.
        if lower.contains("uninstall")
            || lower.contains("readme")
            || lower.contains("help") && ext == "url"
        {
            continue;
        }
        out.push(Candidate {
            name: stem.to_string(),
            target: path.to_string_lossy().into_owned(),
            kind: Kind::App,
        });
    }
}

fn build_index() -> Vec<Candidate> {
    let started = Instant::now();
    let mut out = Vec::new();
    let roots = [
        std::env::var("ProgramData")
            .ok()
            .map(|p| format!(r"{p}\Microsoft\Windows\Start Menu\Programs")),
        std::env::var("APPDATA")
            .ok()
            .map(|p| format!(r"{p}\Microsoft\Windows\Start Menu\Programs")),
    ];
    // Dock items go first so they win the de-duplication below.
    let cfg = config::current();
    for item in &cfg.dock.items {
        out.push(Candidate {
            name: item.name.clone(),
            target: item.path.clone(),
            kind: Kind::Dock,
        });
    }
    for root in roots.into_iter().flatten() {
        scan_dir(Path::new(&root), 0, &mut out);
    }
    let mut commands = vec![
        ("AquaShell: Reload Configuration", Cmd::Reload),
        ("AquaShell: Open Configuration", Cmd::OpenConfig),
        ("AquaShell: Toggle Dock", Cmd::ToggleDock),
        ("AquaShell: About", Cmd::About),
        ("AquaShell: Quit", Cmd::Quit),
    ];
    if cfg.general.show_support_link {
        commands.push(("AquaShell: Support on Buy Me a Coffee", Cmd::Support));
    }
    for (name, cmd) in commands {
        out.push(Candidate {
            name: name.into(),
            target: String::new(),
            kind: Kind::Command(cmd),
        });
    }
    // De-duplicate by name (all-users and per-user menus often overlap).
    out.sort_by_key(|a| a.name.to_lowercase());
    out.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
    log::debug!(
        "launcher index: {} entries in {:?}",
        out.len(),
        started.elapsed()
    );
    out
}

/// Fuzzy score; `None` = no match. Higher is better.
fn score(name: &str, query: &str) -> Option<i32> {
    let n = name.to_lowercase();
    let q = query.to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    if n.starts_with(&q) {
        return Some(1000 - n.len() as i32);
    }
    if n.split(|c: char| !c.is_alphanumeric())
        .any(|w| w.starts_with(&q))
    {
        return Some(800 - n.len() as i32);
    }
    if n.contains(&q) {
        return Some(600 - n.len() as i32);
    }
    // Subsequence ("vsc" -> "Visual Studio Code").
    let mut chars = n.chars();
    let all = q.chars().all(|qc| chars.any(|nc| nc == qc));
    all.then(|| 300 - n.len() as i32)
}

fn looks_openable(q: &str) -> bool {
    let q = q.trim();
    q.starts_with("http://")
        || q.starts_with("https://")
        || q.starts_with("ms-settings:")
        || (q.len() > 2
            && q.as_bytes()[1] == b':'
            && (q.as_bytes()[2] == b'\\' || q.as_bytes()[2] == b'/'))
        || q.starts_with("\\\\")
}

fn filter(state: &mut State, query: &str) {
    let max = config::current().launcher.max_results;
    let mut scored: Vec<(i32, &Candidate)> = if query.trim().is_empty() {
        // Empty query: show the dock items as suggestions.
        state
            .index
            .iter()
            .filter(|c| c.kind == Kind::Dock)
            .map(|c| (0, c))
            .collect()
    } else {
        state
            .index
            .iter()
            .filter_map(|c| score(&c.name, query.trim()).map(|s| (s, c)))
            .collect()
    };
    scored.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    let mut results: Vec<Candidate> = Vec::new();
    if looks_openable(query) {
        results.push(Candidate {
            name: format!("Open {}", query.trim()),
            target: query.trim().into(),
            kind: Kind::Open,
        });
    }
    results.extend(scored.into_iter().take(max).map(|(_, c)| c.clone()));
    results.truncate(max);
    state.results = results;
    state.selected = 0;
}

// ---------------------------------------------------------------------------
// Window
// ---------------------------------------------------------------------------

struct Geometry {
    pad: i32,
    field_h: i32,
    row_h: i32,
}

fn geometry() -> Geometry {
    Geometry {
        pad: dpi(12),
        field_h: dpi(44),
        row_h: dpi(36),
    }
}

pub fn create() {
    let class = super::register_class(CLASS, Some(wndproc));
    unsafe {
        let h = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.as_ptr(),
            os::wide("AquaShell Launcher").as_ptr(),
            WS_POPUP,
            0,
            0,
            100,
            100,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            super::hinstance(),
            std::ptr::null(),
        );
        if h.is_null() {
            log::error!("could not create the launcher window");
            return;
        }
        HWND_.with(|s| s.set(h));
        let e = CreateWindowExW(
            0,
            os::wide("EDIT").as_ptr(),
            std::ptr::null(),
            WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL,
            0,
            0,
            10,
            10,
            h,
            std::ptr::null_mut(),
            super::hinstance(),
            std::ptr::null(),
        );
        EDIT.with(|s| s.set(e));
    }
}

fn apply_theme() {
    let pal = palette();
    crate::dwm::set_dark_mode(hwnd(), pal.dark);
    let font = Font::new(dpi(20), 400);
    unsafe { SendMessageW(edit(), WM_SETFONT, font.0 as WPARAM, 1) };
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        if st.field_brush != 0 {
            unsafe { DeleteObject(st.field_brush as HGDIOBJ) };
        }
        st.field_brush = unsafe { CreateSolidBrush(pal.field_bg) } as isize;
        st.font = Some(font);
        st.small = Some(Font::new(dpi(15), 400));
    });
}

/// Resizes the window to fit the current number of results.
fn layout() {
    let cfg = config::current();
    let g = geometry();
    let rows = STATE.with(|s| s.borrow().results.len()) as i32;
    let w = dpi(cfg.launcher.width);
    let h = g.pad * 2 + g.field_h + if rows > 0 { dpi(8) + rows * g.row_h } else { 0 };
    let screen = os::work_area();
    let x = screen.left + (os::rect_w(&screen) - w) / 2;
    let y = screen.top + os::rect_h(&screen) / 5;
    unsafe {
        SetWindowPos(hwnd(), HWND_TOPMOST, x, y, w, h, SWP_SHOWWINDOW);
        let inner = dpi(14);
        let font_h = dpi(26);
        MoveWindow(
            edit(),
            g.pad + inner,
            g.pad + (g.field_h - font_h) / 2,
            w - 2 * (g.pad + inner),
            font_h,
            1,
        );
        let r = dpi(16);
        SetWindowRgn(hwnd(), CreateRoundRectRgn(0, 0, w + 1, h + 1, r, r), 1);
        InvalidateRect(hwnd(), std::ptr::null(), 0);
    }
}

pub fn is_visible() -> bool {
    let h = hwnd();
    !h.is_null() && unsafe { IsWindowVisible(h) } != 0
}

pub fn show() {
    if hwnd().is_null() {
        return;
    }
    apply_theme();
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        if st.indexed_at.map_or(true, |t| t.elapsed() > INDEX_TTL) {
            st.index = build_index();
            st.indexed_at = Some(Instant::now());
        }
        filter(&mut st, "");
    });
    unsafe { SetWindowTextW(edit(), os::wide("").as_ptr()) };
    layout();
    unsafe {
        SetForegroundWindow(hwnd());
        SetFocus(edit());
        SendMessageW(edit(), EM_SETSEL, 0, -1);
    }
}

pub fn hide() {
    if is_visible() {
        unsafe { ShowWindow(hwnd(), SW_HIDE) };
    }
}

pub fn toggle() {
    if is_visible() {
        hide()
    } else {
        show()
    }
}

/// Forces a re-scan next time the launcher opens (after config reloads).
pub fn invalidate_index() {
    let _ = STATE.with(|s| s.try_borrow_mut().map(|mut st| st.indexed_at = None));
}

fn query_text() -> String {
    unsafe {
        let len = GetWindowTextLengthW(edit());
        let mut buf = vec![0u16; len.max(0) as usize + 1];
        let n = GetWindowTextW(edit(), buf.as_mut_ptr(), buf.len() as i32);
        os::from_wide(&buf[..n.max(0) as usize])
    }
}

fn run(c: Candidate) {
    hide();
    match c.kind {
        Kind::App | Kind::Dock | Kind::Open => {
            log::info!("launcher: opening {}", c.target);
            if !os::shell_open(&c.target, None) {
                super::topbar::show_status(format!("Could not open {}", c.name));
            }
        }
        Kind::Command(cmd) => match cmd {
            Cmd::Reload => crate::app::reload_config(true),
            Cmd::OpenConfig => crate::app::open_config(),
            Cmd::ToggleDock => super::dock::toggle(),
            Cmd::About => crate::app::show_about(),
            Cmd::Support => {
                os::shell_open(aquashell_ipc::SUPPORT_URL, None);
            }
            Cmd::Quit => crate::app::request_exit(),
        },
    }
}

fn run_selected() {
    let chosen = STATE.with(|s| {
        let st = s.borrow();
        st.results.get(st.selected).cloned()
    });
    if let Some(c) = chosen {
        run(c);
    }
}

/// Called from the message loop before dispatch so the EDIT control's
/// navigation keys reach us. Returns `true` if the message was consumed.
pub fn pre_translate(msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN || msg.hwnd.is_null() || msg.hwnd != edit() {
        return false;
    }
    match msg.wParam {
        VK_ESCAPE => hide(),
        VK_RETURN => run_selected(),
        VK_UP | VK_DOWN => {
            STATE.with(|s| {
                let mut st = s.borrow_mut();
                let n = st.results.len();
                if n > 0 {
                    st.selected = if msg.wParam == VK_DOWN {
                        (st.selected + 1) % n
                    } else {
                        (st.selected + n - 1) % n
                    };
                }
            });
            unsafe { InvalidateRect(hwnd(), std::ptr::null(), 0) };
        }
        _ => return false,
    }
    true
}

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::App => "Application",
        Kind::Dock => "Dock",
        Kind::Command(_) => "Command",
        Kind::Open => "Open",
    }
}

fn paint(h: HWND) {
    let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
    let hdc = unsafe { BeginPaint(h, &mut ps) };
    let mut client = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetClientRect(h, &mut client) };
    let buf = BackBuffer::new(hdc, client.right, client.bottom);
    let dc = buf.dc;
    let pal = palette();
    let g = geometry();
    fill(dc, &client, pal.panel_bg);
    let field = RECT {
        left: g.pad,
        top: g.pad,
        right: client.right - g.pad,
        bottom: g.pad + g.field_h,
    };
    round_rect(dc, &field, dpi(10), pal.field_bg, None);
    STATE.with(|s| {
        let st = s.borrow();
        let (Some(font), Some(small)) = (st.font.as_ref(), st.small.as_ref()) else {
            return;
        };
        let mut y = field.bottom + dpi(8);
        for (i, c) in st.results.iter().enumerate() {
            let row = RECT {
                left: g.pad,
                top: y,
                right: client.right - g.pad,
                bottom: y + g.row_h,
            };
            let selected = i == st.selected;
            if selected {
                round_rect(dc, &row, dpi(8), pal.accent, None);
            }
            let fg = if selected {
                pal.selection_fg
            } else {
                pal.bar_fg
            };
            let muted = if selected {
                pal.selection_fg
            } else {
                pal.muted
            };
            let label_rc = RECT {
                left: row.right - dpi(130),
                right: row.right - dpi(12),
                ..row
            };
            text(
                dc,
                kind_label(c.kind),
                &label_rc,
                small,
                muted,
                Align::Right,
            );
            let name_rc = RECT {
                left: row.left + dpi(12),
                right: label_rc.left - dpi(8),
                ..row
            };
            text(dc, &c.name, &name_rc, font, fg, Align::Left);
            y += g.row_h;
        }
    });
    buf.present(hdc);
    unsafe { EndPaint(h, &ps) };
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::safety::guard("launcher", None, || match msg {
        WM_PAINT => {
            paint(h);
            Some(0)
        }
        WM_ERASEBKGND => Some(1),
        WM_ACTIVATE => {
            if super::loword(wparam) == WA_INACTIVE {
                hide();
            }
            None
        }
        WM_COMMAND if super::hiword(wparam) == EN_CHANGE => {
            let q = query_text();
            STATE.with(|s| filter(&mut s.borrow_mut(), &q));
            layout();
            Some(0)
        }
        WM_CTLCOLOREDIT => {
            let pal = palette();
            let dc = wparam as HDC;
            SetTextColor(dc, pal.bar_fg);
            SetBkColor(dc, pal.field_bg);
            let brush = STATE.with(|s| s.borrow().field_brush);
            Some(brush as HBRUSH as LRESULT)
        }
        WM_LBUTTONUP => {
            let (_, y) = point_from_lparam(lparam);
            let g = geometry();
            let first = g.pad + g.field_h + dpi(8);
            if y >= first {
                let idx = ((y - first) / g.row_h) as usize;
                let valid = STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    let ok = idx < st.results.len();
                    if ok {
                        st.selected = idx;
                    }
                    ok
                });
                if valid {
                    run_selected();
                }
            }
            Some(0)
        }
        _ => None,
    })
    .unwrap_or_else(|| DefWindowProcW(h, msg, wparam, lparam))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoring_prefers_prefix() {
        let a = score("Visual Studio Code", "vis").unwrap();
        let b = score("Microsoft Visual Studio", "vis").unwrap();
        let c = score("Visual Studio Code", "vsc").unwrap();
        assert!(a > b && b > c);
        assert!(score("Notepad", "xyz").is_none());
    }

    #[test]
    fn openable() {
        assert!(looks_openable("https://example.com"));
        assert!(looks_openable(r"C:\Windows"));
        assert!(!looks_openable("notepad"));
    }
}
