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

//! Native popup menus for the top bar and the dock.
//!
//! IMPORTANT: `popup` runs a modal message loop. Callers must not hold any
//! `RefCell` borrow of component state while calling it.

use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetForegroundWindow, PostMessageW,
    SetForegroundWindow, TrackPopupMenu, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_TOPALIGN, WM_NULL,
};

use crate::os::wide;

pub enum Entry {
    Item {
        id: u32,
        label: String,
        checked: bool,
        enabled: bool,
    },
    Separator,
}

impl Entry {
    pub fn item(id: u32, label: impl Into<String>) -> Entry {
        Entry::Item {
            id,
            label: label.into(),
            checked: false,
            enabled: true,
        }
    }

    pub fn checked(id: u32, label: impl Into<String>, checked: bool) -> Entry {
        Entry::Item {
            id,
            label: label.into(),
            checked,
            enabled: true,
        }
    }

    pub fn enabled(id: u32, label: impl Into<String>, enabled: bool) -> Entry {
        Entry::Item {
            id,
            label: label.into(),
            checked: false,
            enabled,
        }
    }
}

/// Shows a popup menu at screen position `(x, y)` and returns the chosen id.
/// With `upwards` the menu opens above the point (used by the dock).
pub fn popup(entries: &[Entry], x: i32, y: i32, upwards: bool) -> Option<u32> {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        for e in entries {
            match e {
                Entry::Separator => {
                    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                }
                Entry::Item {
                    id,
                    label,
                    checked,
                    enabled,
                } => {
                    let mut flags = MF_STRING;
                    if *checked {
                        flags |= MF_CHECKED;
                    }
                    if !*enabled {
                        flags |= MF_GRAYED;
                    }
                    let text = wide(label);
                    AppendMenuW(menu, flags, *id as usize, text.as_ptr());
                }
            }
        }
        // A menu only closes on outside clicks if its owner is in the
        // foreground; use the hidden core window and give focus back after.
        let owner = crate::app::core_hwnd();
        let previous = GetForegroundWindow();
        SetForegroundWindow(owner);
        let vertical = if upwards {
            TPM_BOTTOMALIGN
        } else {
            TPM_TOPALIGN
        };
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_LEFTALIGN | vertical,
            x,
            y,
            0,
            owner,
            std::ptr::null(),
        );
        PostMessageW(owner, WM_NULL, 0, 0);
        DestroyMenu(menu);
        if !previous.is_null() && previous != owner {
            SetForegroundWindow(previous);
        }
        (cmd > 0).then_some(cmd as u32)
    }
}
