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

//! Window rules (`[[rules]]`): match windows by app, class and/or title
//! (case-insensitive globs with `*` and `?`) and apply an action when they
//! first appear - like `windowrule` in Linux window managers.
//!
//! Actions run a short moment after the window shows up, because many apps
//! position themselves right after creation.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindow, KillTimer, SetTimer};

use super::actions::{self, WmAction};
use super::WinInfo;
use crate::config::{self, Rule};

/// Timer id on the core window.
pub const TIMER_RULES: usize = 101;
const DELAY: Duration = Duration::from_millis(250);

thread_local! {
    static QUEUE: RefCell<Vec<(isize, WmAction, Instant)>> = const { RefCell::new(Vec::new()) };
}

/// Case-insensitive glob match supporting `*` and `?`.
pub fn glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn matches(rule: &Rule, exe: &str, class: &str, title: &str) -> bool {
    rule.app.as_deref().map_or(true, |g| glob(g, exe))
        && rule.class.as_deref().map_or(true, |g| glob(g, class))
        && rule.title.as_deref().map_or(true, |g| glob(g, title))
}

/// First rule that matches the window, if any.
pub fn find(exe: &str, class: &str, title: &str) -> Option<Rule> {
    config::current()
        .rules
        .iter()
        .find(|r| matches(r, exe, class, title))
        .cloned()
}

/// `true` if a rule says "ignore".
pub fn is_ignored(exe: &str, class: &str, title: &str) -> bool {
    find(exe, class, title).is_some_and(|r| r.action.as_deref() == Some("ignore"))
}

/// Corner override from a matching rule.
pub fn corners(exe: &str, class: &str, title: &str) -> Option<String> {
    find(exe, class, title).and_then(|r| r.corners)
}

fn action_of(name: &str) -> Option<WmAction> {
    Some(match name {
        "center" => WmAction::Center,
        "snap-left" => WmAction::SnapLeft,
        "snap-right" => WmAction::SnapRight,
        "fill" => WmAction::Fill,
        "restore" => WmAction::Restore,
        _ => return None, // "float" and "ignore" need no geometry change
    })
}

/// Called for windows that appear while AquaShell runs.
pub fn on_new_window(w: &WinInfo) {
    let Some(rule) = find(&w.exe_name, &w.class, &w.title) else {
        return;
    };
    let Some(action) = rule.action.as_deref().and_then(action_of) else {
        return;
    };
    log::debug!("rule matched {:?}: {}", w.title, action.label());
    QUEUE.with(|q| {
        q.borrow_mut()
            .push((w.hwnd, action, Instant::now() + DELAY))
    });
    unsafe { SetTimer(crate::app::core_hwnd(), TIMER_RULES, 60, None) };
}

/// Runs due rule actions (core window timer).
pub fn tick() {
    let now = Instant::now();
    let due: Vec<(isize, WmAction)> = QUEUE.with(|q| {
        let mut q = q.borrow_mut();
        let (ready, later): (Vec<_>, Vec<_>) = q.drain(..).partition(|(_, _, t)| *t <= now);
        *q = later;
        ready.into_iter().map(|(h, a, _)| (h, a)).collect()
    });
    for (h, action) in due {
        let hwnd = h as HWND;
        if unsafe { IsWindow(hwnd) } != 0 {
            if let Err(e) = actions::perform(action, hwnd) {
                log::debug!("rule action {} failed: {e}", action.label());
            }
        }
    }
    if QUEUE.with(|q| q.borrow().is_empty()) {
        unsafe { KillTimer(crate::app::core_hwnd(), TIMER_RULES) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob("*steam*", "SteamWebHelper.exe"));
        assert!(glob("code.exe", "Code.exe"));
        assert!(glob("note?ad.exe", "notepad.exe"));
        assert!(glob("*", ""));
        assert!(!glob("chrome.exe", "msedge.exe"));
        assert!(!glob("a*b", "acd"));
        assert!(glob("*Picture-in-Picture*", "Picture-in-Picture"));
    }

    #[test]
    fn rule_matching_needs_all_fields() {
        let r = Rule {
            app: Some("code.exe".into()),
            title: Some("*settings*".into()),
            ..Rule::default()
        };
        assert!(matches(
            &r,
            "code.exe",
            "Chrome_WidgetWin_1",
            "Settings - VS Code"
        ));
        assert!(!matches(&r, "code.exe", "Chrome_WidgetWin_1", "main.rs"));
    }
}
