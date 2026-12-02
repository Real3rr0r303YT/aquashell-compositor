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

//! The focused application's name and the classic menus (File, Edit,
//! View, Window, Help). Menu commands are delivered to the target window
//! as keyboard shortcuts (`SendInput`) or window messages, after focus has
//! been handed back to it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetForegroundWindow, IsWindow, PostMessageW, SetForegroundWindow, ShowWindowAsync,
    GA_ROOTOWNER, SW_MINIMIZE, WM_CLOSE,
};

use super::super::popover::{self, Entry};
use crate::wm::actions::WmAction;
use crate::wm::WinInfo;

/// Menu titles shown by the `appmenu` module.
pub const TITLES: [&str; 5] = ["File", "Edit", "View", "Window", "Help"];

/// Timer on the top bar window that delivers a pending command.
pub const TIMER_INJECT: usize = 7;
const INJECT_INTERVAL_MS: u32 = 40;
const INJECT_TRIES: u32 = 8;

const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_F11: u16 = 0x7A;
const VK_OEM_PLUS: u16 = 0xBB;
const VK_OEM_MINUS: u16 = 0xBD;

/// What a menu item does to the target window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Modifier keys and the main key, e.g. Ctrl+S.
    Keys(&'static [u16], u16),
    /// `WM_CLOSE` (quit / close window).
    Close,
    Window(WmAction),
    /// Hide (minimize) every other managed window.
    HideOthers,
    Help,
    About,
}

struct Item {
    label: &'static str,
    shortcut: String,
    action: Action,
}

const CTRL: &[u16] = &[VK_CONTROL];
const CTRL_SHIFT: &[u16] = &[VK_CONTROL, VK_SHIFT];
const NONE: &[u16] = &[];

fn keys(label: &'static str, shortcut: &str, mods: &'static [u16], vk: u16) -> Option<Item> {
    Some(Item {
        label,
        shortcut: shortcut.into(),
        action: Action::Keys(mods, vk),
    })
}

fn window(label: &'static str, binding: &str, action: WmAction) -> Option<Item> {
    Some(Item {
        label,
        shortcut: pretty_keys(binding),
        action: Action::Window(action),
    })
}

/// "ctrl+alt+left" -> "Ctrl+Alt+Left" (empty stays empty).
pub fn pretty_keys(binding: &str) -> String {
    binding
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| match p.to_ascii_lowercase().as_str() {
            "win" | "super" | "meta" => "Win".to_string(),
            "esc" | "escape" => "Esc".to_string(),
            "pgup" | "pageup" => "PgUp".to_string(),
            "pgdn" | "pagedown" => "PgDn".to_string(),
            other => {
                let mut c = other.chars();
                match c.next() {
                    Some(f) => f.to_uppercase().chain(c).collect(),
                    None => String::new(),
                }
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// Items of menu `index` (`None` = separator).
fn items(index: usize) -> Vec<Option<Item>> {
    let kb = crate::config::current().keybindings.clone();
    match index {
        0 => vec![
            keys("New", "Ctrl+N", CTRL, b'N' as u16),
            keys("Open\u{2026}", "Ctrl+O", CTRL, b'O' as u16),
            None,
            keys("Save", "Ctrl+S", CTRL, b'S' as u16),
            keys("Save As\u{2026}", "Ctrl+Shift+S", CTRL_SHIFT, b'S' as u16),
            None,
            keys("Print\u{2026}", "Ctrl+P", CTRL, b'P' as u16),
            None,
            keys("Close Window", "Ctrl+W", CTRL, b'W' as u16),
        ],
        1 => vec![
            keys("Undo", "Ctrl+Z", CTRL, b'Z' as u16),
            keys("Redo", "Ctrl+Y", CTRL, b'Y' as u16),
            None,
            keys("Cut", "Ctrl+X", CTRL, b'X' as u16),
            keys("Copy", "Ctrl+C", CTRL, b'C' as u16),
            keys("Paste", "Ctrl+V", CTRL, b'V' as u16),
            keys("Select All", "Ctrl+A", CTRL, b'A' as u16),
            None,
            keys("Find\u{2026}", "Ctrl+F", CTRL, b'F' as u16),
        ],
        2 => vec![
            keys("Enter Full Screen", "F11", NONE, VK_F11),
            None,
            keys("Zoom In", "Ctrl++", CTRL, VK_OEM_PLUS),
            keys("Zoom Out", "Ctrl+-", CTRL, VK_OEM_MINUS),
            keys("Actual Size", "Ctrl+0", CTRL, b'0' as u16),
        ],
        3 => vec![
            window("Minimize", &kb.minimize, WmAction::Minimize),
            window("Zoom", &kb.fill, WmAction::Fill),
            window("Center", &kb.center, WmAction::Center),
            None,
            window("Move Window to Left", &kb.snap_left, WmAction::SnapLeft),
            window("Move Window to Right", &kb.snap_right, WmAction::SnapRight),
            window("Restore", &kb.restore, WmAction::Restore),
        ],
        _ => vec![
            Some(Item {
                label: "AquaShell Help",
                shortcut: String::new(),
                action: Action::Help,
            }),
            Some(Item {
                label: "About AquaShell",
                shortcut: String::new(),
                action: Action::About,
            }),
        ],
    }
}

/// Shows menu `index` for `target` and runs the chosen command.
pub fn show_menu(index: usize, target: Option<&WinInfo>, x: i32, y: i32, up: bool) {
    let list = items(index);
    let entries: Vec<Entry> = list
        .iter()
        .enumerate()
        .map(|(i, it)| match it {
            None => Entry::Separator,
            Some(it) => {
                // Commands for a window need one; Help always works.
                let needs_target = !matches!(it.action, Action::Help | Action::About);
                Entry::enabled(i as u32 + 1, it.label, target.is_some() || !needs_target)
                    .shortcut(it.shortcut.clone())
            }
        })
        .collect();
    let Some(id) = popover::popup(&entries, x, y, up) else {
        return;
    };
    let Some(Some(item)) = list.get(id as usize - 1) else {
        return;
    };
    run(item.action, target);
}

const APP_HIDE: u32 = 1;
const APP_HIDE_OTHERS: u32 = 2;
const APP_QUIT: u32 = 3;

/// The bold application-name menu (macOS app menu).
pub fn show_app_menu(target: Option<&WinInfo>, x: i32, y: i32, up: bool) {
    let name = target.map_or_else(|| "Finder".to_string(), friendly_name);
    let has = target.is_some();
    let entries = vec![
        Entry::enabled(APP_HIDE, format!("Hide {name}"), has),
        Entry::enabled(APP_HIDE_OTHERS, "Hide Others", has),
        Entry::Separator,
        Entry::enabled(APP_QUIT, format!("Quit {name}"), has).shortcut("Alt+F4"),
    ];
    let action = match popover::popup(&entries, x, y, up) {
        Some(APP_HIDE) => Action::Window(WmAction::Minimize),
        Some(APP_HIDE_OTHERS) => Action::HideOthers,
        Some(APP_QUIT) => Action::Close,
        _ => return,
    };
    run(action, target);
}

thread_local! {
    /// Command waiting for its target window to regain the foreground.
    static PENDING: RefCell<Option<(isize, Action, u32)>> = const { RefCell::new(None) };
    static NAMES: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

fn run(action: Action, target: Option<&WinInfo>) {
    match action {
        Action::Help => {
            crate::os::shell_open(aquashell_ipc::REPO_URL, None);
        }
        Action::About => super::super::about::show(),
        Action::Window(a) => {
            if let Some(t) = target {
                if let Err(e) = crate::wm::actions::perform(a, t.handle()) {
                    super::show_status(format!("{}: {e}", a.label()));
                }
            }
        }
        Action::HideOthers => {
            if let Some(t) = target {
                for w in crate::wm::windows() {
                    if w.hwnd != t.hwnd {
                        unsafe { ShowWindowAsync(w.handle(), SW_MINIMIZE) };
                    }
                }
            }
        }
        Action::Close => {
            if let Some(t) = target {
                unsafe { PostMessageW(t.handle(), WM_CLOSE, 0, 0) };
            }
        }
        Action::Keys(..) => {
            let Some(t) = target else { return };
            // The popover had the foreground; give it back first and
            // inject once the target is really active.
            unsafe { SetForegroundWindow(t.handle()) };
            PENDING.with(|p| *p.borrow_mut() = Some((t.hwnd, action, 0)));
            super::start_timer(TIMER_INJECT, INJECT_INTERVAL_MS);
        }
    }
}

fn root(h: HWND) -> HWND {
    let r = unsafe { GetAncestor(h, GA_ROOTOWNER) };
    if r.is_null() {
        h
    } else {
        r
    }
}

/// Timer tick: inject the pending shortcut once the target is focused.
pub fn on_inject_timer(_bar: HWND) {
    let Some((hwnd, action, tries)) = PENDING.with(|p| *p.borrow()) else {
        super::stop_timer(TIMER_INJECT);
        return;
    };
    let target = hwnd as HWND;
    if unsafe { IsWindow(target) } == 0 {
        PENDING.with(|p| *p.borrow_mut() = None);
        super::stop_timer(TIMER_INJECT);
        return;
    }
    let fg = unsafe { GetForegroundWindow() };
    if !fg.is_null() && root(fg) == root(target) {
        PENDING.with(|p| *p.borrow_mut() = None);
        super::stop_timer(TIMER_INJECT);
        if let Action::Keys(mods, vk) = action {
            send_keys(mods, vk);
        }
    } else if tries >= INJECT_TRIES {
        PENDING.with(|p| *p.borrow_mut() = None);
        super::stop_timer(TIMER_INJECT);
        super::show_status("Could not focus the application");
    } else {
        unsafe { SetForegroundWindow(target) };
        PENDING.with(|p| *p.borrow_mut() = Some((hwnd, action, tries + 1)));
    }
}

fn key(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// The key sequence for a shortcut: modifiers down, key, modifiers up.
pub fn sequence(mods: &[u16], vk: u16) -> Vec<(u16, bool)> {
    let mut seq: Vec<(u16, bool)> = mods.iter().map(|&m| (m, false)).collect();
    seq.push((vk, false));
    seq.push((vk, true));
    seq.extend(mods.iter().rev().map(|&m| (m, true)));
    seq
}

fn send_keys(mods: &[u16], vk: u16) {
    let inputs: Vec<INPUT> = sequence(mods, vk)
        .into_iter()
        .map(|(k, up)| key(k, up))
        .collect();
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        )
    };
    if sent as usize != inputs.len() {
        log::warn!("SendInput delivered {sent} of {} events", inputs.len());
    }
}

// ---------------------------------------------------------------------------
// Friendly application names
// ---------------------------------------------------------------------------

/// Cleans a FileDescription: trims, rejects empty or absurdly long ones.
pub fn clean_description(desc: &str) -> Option<String> {
    let d = desc.trim().trim_end_matches('\0').trim();
    if d.is_empty() || d.chars().count() > 40 || d.contains(".exe") {
        None
    } else {
        Some(d.to_string())
    }
}

/// `FileDescription` from the version resource of `path`.
fn file_description(path: &str) -> Option<String> {
    let wpath = crate::os::wide(path);
    unsafe {
        let mut handle = 0u32;
        let size = GetFileVersionInfoSizeW(wpath.as_ptr(), &mut handle);
        if size == 0 || size > 4 * 1024 * 1024 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(wpath.as_ptr(), 0, size, data.as_mut_ptr() as *mut c_void) == 0 {
            return None;
        }
        let query = |sub: &str| -> Option<(*const c_void, u32)> {
            let w = crate::os::wide(sub);
            let mut ptr: *mut c_void = std::ptr::null_mut();
            let mut len = 0u32;
            (VerQueryValueW(
                data.as_ptr() as *const c_void,
                w.as_ptr(),
                &mut ptr,
                &mut len,
            ) != 0
                && !ptr.is_null()
                && len > 0)
                .then_some((ptr as *const c_void, len))
        };
        let mut langs: Vec<String> = Vec::new();
        if let Some((ptr, len)) = query("\\VarFileInfo\\Translation") {
            let n = (len as usize / 4).min(8);
            let pairs = std::slice::from_raw_parts(ptr as *const u16, n * 2);
            for p in pairs.chunks(2) {
                langs.push(format!("{:04x}{:04x}", p[0], p[1]));
            }
        }
        langs.extend(["040904b0".to_string(), "040904e4".to_string()]);
        for lang in langs {
            if let Some((ptr, len)) = query(&format!("\\StringFileInfo\\{lang}\\FileDescription")) {
                let s = std::slice::from_raw_parts(ptr as *const u16, len as usize);
                if let Some(d) = clean_description(&crate::os::from_wide(s)) {
                    return Some(d);
                }
            }
        }
        None
    }
}

/// Friendly name of a window's application: the executable's
/// FileDescription, falling back to the file stem. Cached per path.
pub fn friendly_name(w: &WinInfo) -> String {
    let Some(path) = &w.exe_path else {
        return w.app_name();
    };
    if let Some(n) = NAMES.with(|n| n.borrow().get(path).cloned()) {
        return n;
    }
    let name = file_description(path).unwrap_or_else(|| w.app_name());
    NAMES.with(|n| {
        let mut n = n.borrow_mut();
        if n.len() > 256 {
            n.clear();
        }
        n.insert(path.clone(), name.clone());
    });
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_are_prettified() {
        assert_eq!(pretty_keys("ctrl+alt+m"), "Ctrl+Alt+M");
        assert_eq!(pretty_keys("ctrl+alt+left"), "Ctrl+Alt+Left");
        assert_eq!(pretty_keys("win+shift+pagedown"), "Win+Shift+PgDn");
        assert_eq!(pretty_keys(""), "");
        assert_eq!(
            pretty_keys(" ctrl + alt + backspace "),
            "Ctrl+Alt+Backspace"
        );
    }

    #[test]
    fn shortcut_sequences() {
        assert_eq!(
            sequence(CTRL_SHIFT, b'S' as u16),
            vec![
                (VK_CONTROL, false),
                (VK_SHIFT, false),
                (b'S' as u16, false),
                (b'S' as u16, true),
                (VK_SHIFT, true),
                (VK_CONTROL, true),
            ]
        );
        assert_eq!(
            sequence(NONE, VK_F11),
            vec![(VK_F11, false), (VK_F11, true)]
        );
    }

    #[test]
    fn descriptions() {
        assert_eq!(
            clean_description(" Visual Studio Code \0"),
            Some("Visual Studio Code".into())
        );
        assert_eq!(clean_description("   "), None);
        assert_eq!(clean_description("setup.exe"), None);
    }

    #[test]
    fn every_menu_has_items() {
        for i in 0..TITLES.len() {
            assert!(items(i).iter().any(Option::is_some));
        }
    }
}
