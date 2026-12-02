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

//! Recently used applications for the dock's middle section.
//!
//! An app counts as "used" when it is launched from the dock or when its
//! first window appears. The list is kept most-recent-first in
//! `%LOCALAPPDATA%\AquaShell\dock-recents.json` and written off the UI
//! thread only when it changed.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// How many entries are remembered (more than are ever shown).
const MAX_STORED: usize = 24;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recent {
    pub name: String,
    /// What to launch (path, executable or `shell:AppsFolder\...`).
    pub launch: String,
    /// Icon source for `ui::icons`.
    pub icon: String,
    /// Lower-case executable name used to match windows (may be empty).
    #[serde(default)]
    pub exe_key: String,
    /// AppUserModelID of packaged apps.
    #[serde(default)]
    pub aumid: Option<String>,
    /// Seconds since the Unix epoch.
    #[serde(default)]
    pub last_used: u64,
}

impl Recent {
    /// Identity used for de-duplication.
    pub fn key(&self) -> String {
        if let Some(a) = self.aumid.as_deref().filter(|a| !a.is_empty()) {
            return format!("aumid:{}", a.to_lowercase());
        }
        if !self.exe_key.is_empty() {
            return format!("exe:{}", self.exe_key.to_lowercase());
        }
        format!("launch:{}", self.launch.trim().to_lowercase())
    }
}

#[derive(Debug, Default)]
pub struct Recents {
    pub list: Vec<Recent>,
    dirty: bool,
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn file() -> PathBuf {
    crate::config::state_dir().join("dock-recents.json")
}

impl Recents {
    pub fn from_json(text: &str) -> Recents {
        let mut list: Vec<Recent> = serde_json::from_str(text).unwrap_or_default();
        list.retain(|r| !r.launch.trim().is_empty());
        list.sort_by_key(|r| std::cmp::Reverse(r.last_used));
        let mut seen = std::collections::HashSet::new();
        list.retain(|r| seen.insert(r.key()));
        list.truncate(MAX_STORED);
        Recents { list, dirty: false }
    }

    pub fn load() -> Recents {
        std::fs::read_to_string(file())
            .map(|t| Recents::from_json(&t))
            .unwrap_or_default()
    }

    /// Moves (or adds) an app to the front.
    pub fn touch(&mut self, mut r: Recent, at: u64) {
        r.last_used = at;
        let key = r.key();
        if self.list.first().is_some_and(|f| f.key() == key && *f == r) {
            return;
        }
        self.list.retain(|x| x.key() != key);
        self.list.insert(0, r);
        self.list.truncate(MAX_STORED);
        self.dirty = true;
    }

    /// Up to `n` most recent apps that `skip` does not exclude.
    pub fn visible(&self, n: usize, skip: impl Fn(&Recent) -> bool) -> Vec<Recent> {
        self.list
            .iter()
            .filter(|r| !skip(r))
            .take(n)
            .cloned()
            .collect()
    }

    #[cfg(test)]
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Writes the list in the background if it changed.
    pub fn save_if_dirty(&mut self) {
        if !std::mem::replace(&mut self.dirty, false) {
            return;
        }
        let Ok(json) = serde_json::to_string_pretty(&self.list) else {
            return;
        };
        let spawned = std::thread::Builder::new()
            .name("aquashell-recents".into())
            .spawn(move || {
                let path = file();
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let tmp = path.with_extension("json.tmp");
                let ok = std::fs::write(&tmp, json).and_then(|_| std::fs::rename(&tmp, &path));
                if let Err(e) = ok {
                    log::debug!("could not save dock recents: {e}");
                }
            });
        if let Err(e) = spawned {
            log::debug!("could not save dock recents: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(name: &str, exe: &str) -> Recent {
        Recent {
            name: name.into(),
            launch: format!(r"C:\Apps\{exe}"),
            icon: format!(r"path:C:\Apps\{exe}"),
            exe_key: exe.to_lowercase(),
            aumid: None,
            last_used: 0,
        }
    }

    #[test]
    fn touch_moves_to_front_and_dedupes() {
        let mut r = Recents::default();
        r.touch(rec("A", "a.exe"), 1);
        r.touch(rec("B", "b.exe"), 2);
        r.touch(rec("A", "A.EXE"), 3);
        assert_eq!(r.list.len(), 2);
        assert_eq!(r.list[0].name, "A");
        assert_eq!(r.list[0].last_used, 3);
        assert!(r.is_dirty());
    }

    #[test]
    fn touch_is_capped() {
        let mut r = Recents::default();
        for i in 0..40 {
            r.touch(rec(&format!("App{i}"), &format!("app{i}.exe")), i);
        }
        assert_eq!(r.list.len(), MAX_STORED);
        assert_eq!(r.list[0].name, "App39");
    }

    #[test]
    fn visible_filters_and_limits() {
        let mut r = Recents::default();
        for (i, n) in ["a", "b", "c", "d"].iter().enumerate() {
            r.touch(rec(n, &format!("{n}.exe")), i as u64);
        }
        let v = r.visible(2, |x| x.name == "d");
        assert_eq!(
            v.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(),
            ["c", "b"]
        );
        assert!(r.visible(0, |_| false).is_empty());
    }

    #[test]
    fn keys_prefer_aumid() {
        let mut a = rec("Calc", "calc.exe");
        a.aumid = Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into());
        assert!(a.key().starts_with("aumid:microsoft.windowscalculator"));
        let mut b = rec("X", "");
        b.exe_key.clear();
        assert_eq!(b.key(), r"launch:c:\apps\");
    }

    #[test]
    fn json_round_trip_and_garbage() {
        let mut r = Recents::default();
        r.touch(rec("A", "a.exe"), 5);
        r.touch(rec("B", "b.exe"), 9);
        let json = serde_json::to_string(&r.list).unwrap();
        let back = Recents::from_json(&json);
        assert_eq!(back.list, r.list);
        assert!(!back.is_dirty());
        assert!(Recents::from_json("not json").list.is_empty());
        // Unsorted duplicates are cleaned up.
        let messy = format!(
            "[{},{}]",
            serde_json::to_string(&Recent {
                last_used: 1,
                ..rec("A", "a.exe")
            })
            .unwrap(),
            serde_json::to_string(&Recent {
                last_used: 7,
                ..rec("A2", "a.exe")
            })
            .unwrap()
        );
        let m = Recents::from_json(&messy);
        assert_eq!(m.list.len(), 1);
        assert_eq!(m.list[0].name, "A2");
    }

    #[test]
    fn touching_the_front_entry_again_is_not_a_change() {
        let mut r = Recents::default();
        r.touch(rec("A", "a.exe"), 1);
        r.dirty = false;
        r.touch(rec("A", "a.exe"), 1);
        assert!(!r.is_dirty());
        r.touch(rec("A", "a.exe"), 2);
        assert!(r.is_dirty());
    }
}
