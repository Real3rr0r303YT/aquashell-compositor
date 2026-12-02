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

//! Spotlight-style quick launcher on liquid glass: type, arrow keys, Enter.
//!
//! Sources: the installed-apps catalog (`crate::apps`), AquaShell commands,
//! and typed URLs / paths which are opened directly.

use std::cell::RefCell;
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, IsWindowVisible, KillTimer, SetForegroundWindow, SetTimer,
    SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_SHOWWINDOW, SW_HIDE, WM_ACTIVATE, WM_CHAR,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_TIMER, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

use super::canvas::Align;
use super::input::{Event, TextInput};
use super::{dpi, glass, point_from_lparam, Font, HwndSlot};
use crate::apps::{self, App};
use crate::config;
use crate::os;

const CLASS: &str = "AquaShell.Launcher";
const TIMER_ANIM: usize = 1;
const TIMER_CARET: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cmd {
    Finder,
    Reload,
    OpenConfig,
    ToggleDock,
    ToggleStartMenu,
    Support,
    About,
    Quit,
}

#[derive(Debug, Clone)]
enum Kind {
    App(App),
    Command(Cmd),
    Open(String),
}

#[derive(Debug, Clone)]
struct Candidate {
    name: String,
    kind: Kind,
}

#[derive(Default)]
struct State {
    input: TextInput,
    results: Vec<Candidate>,
    selected: usize,
    opened: Option<Instant>,
    caret_on: bool,
}

thread_local! {
    static HWND_: HwndSlot = const { HwndSlot::new() };
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn hwnd() -> HWND {
    HWND_.with(|h| h.get())
}

fn commands() -> Vec<Candidate> {
    let cfg = config::current();
    let mut list = vec![
        ("AquaShell: Applications", Cmd::Finder),
        ("AquaShell: Reload Configuration", Cmd::Reload),
        ("AquaShell: Open Configuration", Cmd::OpenConfig),
        ("AquaShell: Toggle Dock", Cmd::ToggleDock),
        (
            "AquaShell: Toggle Start Menu Replacement",
            Cmd::ToggleStartMenu,
        ),
        ("AquaShell: About", Cmd::About),
        ("AquaShell: Quit", Cmd::Quit),
    ];
    if cfg.general.show_support_link {
        list.push(("AquaShell: Support on Buy Me a Coffee", Cmd::Support));
    }
    list.into_iter()
        .map(|(n, c)| Candidate {
            name: n.into(),
            kind: Kind::Command(c),
        })
        .collect()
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

fn filter(state: &mut State) {
    let max = config::current().launcher.max_results;
    let query = state.input.text().trim().to_string();
    let mut results: Vec<Candidate> = Vec::new();
    if looks_openable(&query) {
        results.push(Candidate {
            name: format!("Open {query}"),
            kind: Kind::Open(query.clone()),
        });
    }
    if !query.is_empty() {
        let catalog = apps::snapshot();
        let mut scored: Vec<(i32, Candidate)> = catalog
            .iter()
            .filter_map(|a| {
                apps::score(&a.name, &query).map(|s| {
                    (
                        s,
                        Candidate {
                            name: a.name.clone(),
                            kind: Kind::App(a.clone()),
                        },
                    )
                })
            })
            .chain(
                commands()
                    .into_iter()
                    .filter_map(|c| apps::score(&c.name, &query).map(|s| (s - 50, c))),
            )
            .collect();
        scored.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
        results.extend(scored.into_iter().map(|(_, c)| c));
    }
    results.truncate(max);
    state.results = results;
    state.selected = 0;
}

struct Geometry {
    pad: i32,
    field_h: i32,
    row_h: i32,
}

fn geometry() -> Geometry {
    Geometry {
        pad: dpi(12),
        field_h: dpi(48),
        row_h: dpi(40),
    }
}

fn radius() -> i32 {
    let cfg = config::current();
    dpi(cfg.radius(cfg.launcher.radius)).max(dpi(10))
}

pub fn create() {
    let class = super::register_class(CLASS, Some(wndproc));
    let h = unsafe {
        CreateWindowExW(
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
        )
    };
    if h.is_null() {
        log::error!("could not create the launcher window");
        return;
    }
    HWND_.with(|s| s.set(h));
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
    unsafe { SetWindowPos(hwnd(), HWND_TOPMOST, x, y, w, h, SWP_SHOWWINDOW) };
    glass::set_shape(hwnd(), 0, 0, w, h, radius());
    invalidate();
}

fn invalidate() {
    let h = hwnd();
    if !h.is_null() {
        unsafe { InvalidateRect(h, std::ptr::null(), 0) };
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
    super::finder::hide();
    apps::refresh_if_stale();
    super::apply_backdrop(hwnd());
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.input.clear();
        st.opened = Some(Instant::now());
        st.caret_on = true;
        filter(&mut st);
    });
    layout();
    unsafe {
        SetForegroundWindow(hwnd());
        SetFocus(hwnd());
        SetTimer(hwnd(), TIMER_ANIM, 15, None);
        SetTimer(hwnd(), TIMER_CARET, 530, None);
    }
}

pub fn hide() {
    if is_visible() {
        unsafe {
            KillTimer(hwnd(), TIMER_CARET);
            ShowWindow(hwnd(), SW_HIDE);
        }
    }
}

pub fn toggle() {
    if is_visible() {
        hide()
    } else {
        show()
    }
}

/// Re-filters after the catalog changed.
pub fn on_catalog_changed() {
    if is_visible() {
        STATE.with(|s| {
            let mut st = s.borrow_mut();
            let sel = st.selected;
            filter(&mut st);
            st.selected = sel.min(st.results.len().saturating_sub(1));
        });
        layout();
    }
}

pub fn refresh_theme() {
    if is_visible() {
        super::apply_backdrop(hwnd());
        invalidate();
    }
}

fn run(c: Candidate) {
    hide();
    match c.kind {
        Kind::App(app) => {
            if !app.open() {
                super::topbar::show_status(format!("Could not open {}", app.name));
            }
        }
        Kind::Open(target) => {
            if crate::launch::open(&target, None).is_err() {
                super::topbar::show_status(format!("Could not open {target}"));
            }
        }
        Kind::Command(cmd) => match cmd {
            Cmd::Finder => super::finder::show(),
            Cmd::Reload => crate::app::reload_config(true),
            Cmd::OpenConfig => crate::app::open_config(),
            Cmd::ToggleDock => super::dock::toggle(),
            Cmd::ToggleStartMenu => crate::startmenu::set_active(!crate::startmenu::is_active()),
            Cmd::About => super::about::show(),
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

fn on_input(ev: Event) {
    match ev {
        Event::Changed => {
            STATE.with(|s| filter(&mut s.borrow_mut()));
            layout();
        }
        Event::Submit => run_selected(),
        Event::Cancel => hide(),
        Event::Up | Event::Down => {
            STATE.with(|s| {
                let mut st = s.borrow_mut();
                let n = st.results.len();
                if n > 0 {
                    st.selected = if ev == Event::Down {
                        (st.selected + 1) % n
                    } else {
                        (st.selected + n - 1) % n
                    };
                }
            });
            invalidate();
        }
        _ => {}
    }
}

fn kind_label(kind: &Kind) -> &'static str {
    match kind {
        Kind::App(_) => "Application",
        Kind::Command(_) => "Command",
        Kind::Open(_) => "Open",
    }
}

fn paint(h: HWND) {
    let theme = super::theme();
    let g = geometry();
    let r = radius() as f32;
    let cfg = config::current();
    let font = Font::new(dpi(20), 400);
    let row_font = Font::new(dpi(15), 500);
    let small = Font::new(dpi(13), 400);
    super::paint_with(h, |c| {
        STATE.with(|s| {
            let st = s.borrow();
            if cfg.animations.enabled {
                let dur = (cfg.animations.overlay_ms as f32 / 1000.0).max(0.001);
                c.opacity = super::ease(st.opened.map_or(1.0, |t| t.elapsed().as_secs_f32() / dur))
                    .clamp(0.0, 1.0);
            }
            let (w, hh) = (c.w as f32, c.h as f32);
            c.glass_panel(0.0, 0.0, w, hh, r, &theme.panel);
            st.input.draw(
                c,
                g.pad,
                g.pad,
                c.w - 2 * g.pad,
                g.field_h,
                &font,
                &theme,
                "Search apps and commands\u{2026}",
                st.caret_on,
            );
            if !st.results.is_empty() {
                c.fill_rrect(
                    g.pad as f32 + 6.0,
                    (g.pad + g.field_h + dpi(3)) as f32,
                    w - 2.0 * g.pad as f32 - 12.0,
                    1.0,
                    0.0,
                    theme.separator,
                );
            }
            let mut y = g.pad + g.field_h + dpi(8);
            let icon_px = dpi(26);
            for (i, cand) in st.results.iter().enumerate() {
                let selected = i == st.selected;
                if selected {
                    c.fill_rrect(
                        g.pad as f32,
                        y as f32,
                        w - 2.0 * g.pad as f32,
                        g.row_h as f32,
                        dpi(10) as f32,
                        theme.accent,
                    );
                }
                let fg = if selected {
                    theme.on_accent
                } else {
                    theme.text
                };
                let muted = if selected {
                    theme.on_accent.fade(0.8)
                } else {
                    theme.text_muted
                };
                let ix = g.pad + dpi(10);
                let iy = y + (g.row_h - icon_px) / 2;
                match &cand.kind {
                    Kind::App(app) => match super::icons::get(&app.icon_source(), icon_px) {
                        Some(b) => c.blit_scaled(
                            &b,
                            ix as f32,
                            iy as f32,
                            icon_px as f32,
                            icon_px as f32,
                            1.0,
                        ),
                        None => c.fill_rrect(
                            ix as f32,
                            iy as f32,
                            icon_px as f32,
                            icon_px as f32,
                            dpi(6) as f32,
                            theme.hover,
                        ),
                    },
                    _ => super::topbar::draw_logo(
                        c,
                        ix as f32 + icon_px as f32 / 2.0,
                        iy as f32 + icon_px as f32 / 2.0,
                        icon_px as f32 * 0.36,
                        theme.accent,
                    ),
                }
                let label_w = dpi(110);
                c.text(
                    kind_label(&cand.kind),
                    c.w - g.pad - label_w - dpi(12),
                    y,
                    label_w,
                    g.row_h,
                    &small,
                    muted,
                    Align::Right,
                );
                let tx = ix + icon_px + dpi(12);
                c.text(
                    &cand.name,
                    tx,
                    y,
                    c.w - tx - label_w - g.pad - dpi(20),
                    g.row_h,
                    &row_font,
                    fg,
                    Align::Left,
                );
                y += g.row_h;
            }
        });
    });
}

fn ctrl_down() -> bool {
    unsafe { GetKeyState(0x11) < 0 }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::safety::guard("launcher", None, || match msg {
        WM_PAINT => {
            paint(h);
            Some(0)
        }
        WM_ERASEBKGND => Some(1),
        WM_ACTIVATE => {
            if super::loword(wparam) == 0 {
                hide();
            }
            None
        }
        WM_KEYDOWN => {
            let ev = STATE.with(|s| s.borrow_mut().input.on_key(wparam, ctrl_down()));
            on_input(ev);
            Some(0)
        }
        WM_CHAR => {
            let ev = STATE.with(|s| s.borrow_mut().input.on_char(wparam as u32));
            on_input(ev);
            Some(0)
        }
        WM_TIMER => {
            match wparam {
                TIMER_ANIM => {
                    let dur = config::current().animations.overlay_ms as f32 / 1000.0;
                    if STATE.with(|s| {
                        s.borrow()
                            .opened
                            .map_or(true, |t| t.elapsed().as_secs_f32() > dur)
                    }) {
                        KillTimer(h, TIMER_ANIM);
                    }
                }
                TIMER_CARET => STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    st.caret_on = !st.caret_on;
                }),
                _ => {}
            }
            invalidate();
            Some(0)
        }
        WM_MOUSEMOVE => {
            let (_, y) = point_from_lparam(lparam);
            let g = geometry();
            let first = g.pad + g.field_h + dpi(8);
            if y >= first {
                let idx = ((y - first) / g.row_h) as usize;
                let changed = STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    let ok = idx < st.results.len() && st.selected != idx;
                    if ok {
                        st.selected = idx;
                    }
                    ok
                });
                if changed {
                    invalidate();
                }
            }
            Some(0)
        }
        WM_LBUTTONUP => {
            let (_, y) = point_from_lparam(lparam);
            let g = geometry();
            let first = g.pad + g.field_h + dpi(8);
            if y >= first {
                let idx = ((y - first) / g.row_h) as usize;
                if STATE.with(|s| idx < s.borrow().results.len()) {
                    STATE.with(|s| s.borrow_mut().selected = idx);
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
    fn openable() {
        assert!(looks_openable("https://example.com"));
        assert!(looks_openable(r"C:\Windows"));
        assert!(!looks_openable("notepad"));
    }
}
