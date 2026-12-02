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

//! "Keep in Dock" / "Remove from Dock": edits the `[[dock.pinned_apps]]`
//! tables of the user's `aquashell.toml` in place.
//!
//! The edit is a careful line-based text edit, so comments, ordering and
//! formatting of everything else stay untouched. Every edit is verified by
//! parsing the result with the real config parser and checking that exactly
//! the expected entry was added or removed; otherwise the file is left alone.
//! The file is replaced atomically and the configuration is reloaded.

use crate::config::{Config, DockItem};

/// Keys under `[dock]` that hold the pinned apps (`items` is an alias).
const KEYS: [&str; 2] = ["pinned_apps", "items"];

/// A table header line: its dotted name and whether it is `[[array]]`.
fn header(line: &str) -> Option<(String, bool)> {
    let t = line.trim();
    let t = match t.find('#') {
        // A comment after the header (no quotes in our table names).
        Some(i) if !t[..i].contains('"') => t[..i].trim_end(),
        _ => t,
    };
    let (inner, array) = if let Some(s) = t.strip_prefix("[[") {
        (s.strip_suffix("]]")?, true)
    } else {
        (t.strip_prefix('[')?.strip_suffix(']')?, false)
    };
    let ok = !inner.trim().is_empty()
        && inner
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '"' | '\'' | ' '));
    ok.then(|| {
        let name: String = inner
            .chars()
            .filter(|c| !matches!(c, ' ' | '"' | '\''))
            .collect();
        (name, array)
    })
}

fn is_content(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty() && !t.starts_with('#')
}

/// Lines with their terminators preserved.
fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// `[start, end)` line ranges of every table, keyed by header.
struct Table {
    name: String,
    array: bool,
    start: usize,
    /// One past the last content line of the table body (trailing blank
    /// lines and comments belong to whatever follows).
    end: usize,
}

fn tables(ls: &[&str]) -> Vec<Table> {
    let heads: Vec<(usize, String, bool)> = ls
        .iter()
        .enumerate()
        .filter_map(|(i, l)| header(l).map(|(n, a)| (i, n, a)))
        .collect();
    heads
        .iter()
        .enumerate()
        .map(|(k, (i, name, array))| {
            let next = heads.get(k + 1).map_or(ls.len(), |h| h.0);
            let mut end = next;
            while end > i + 1 && !is_content(ls[end - 1]) {
                end -= 1;
            }
            Table {
                name: name.clone(),
                array: *array,
                start: *i,
                end,
            }
        })
        .collect()
}

/// A TOML string literal for `s`.
pub fn toml_string(s: &str) -> String {
    if !s.contains('\'') && !s.chars().any(|c| c.is_control()) {
        return format!("'{s}'");
    }
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn newline(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn parse(text: &str) -> Result<Config, String> {
    Config::parse(text.trim_start_matches('\u{feff}'))
}

fn same_item(a: &DockItem, path: &str) -> bool {
    a.path.trim().eq_ignore_ascii_case(path.trim())
}

/// Appends a pinned app. Fails (without changes) if the result would not
/// be a valid configuration with exactly that one entry added.
pub fn add_pin(text: &str, item: &DockItem) -> Result<String, String> {
    let before = parse(text).map_err(|e| format!("the configuration is invalid: {e}"))?;
    if before.dock.items.iter().any(|i| same_item(i, &item.path)) {
        return Err(format!("{} is already in the Dock", item.name));
    }
    let nl = newline(text);
    let ls = lines(text);
    let tabs = tables(&ls);
    let key = tabs
        .iter()
        .find_map(|t| {
            KEYS.iter()
                .find(|k| t.array && t.name == format!("dock.{k}"))
                .copied()
        })
        .unwrap_or(KEYS[0]);
    let mut block = format!("{nl}[[dock.{key}]]{nl}");
    block.push_str(&format!("name = {}{nl}", toml_string(&item.name)));
    block.push_str(&format!("path = {}{nl}", toml_string(&item.path)));
    if let Some(a) = &item.args {
        block.push_str(&format!("args = {}{nl}", toml_string(a)));
    }
    if let Some(i) = &item.icon {
        block.push_str(&format!("icon = {}{nl}", toml_string(i)));
    }
    // After the last pinned app, else at the end of [dock], else at the end.
    let anchor = tabs
        .iter()
        .rev()
        .find(|t| t.array && t.name == format!("dock.{key}"))
        .or_else(|| tabs.iter().find(|t| !t.array && t.name == "dock"))
        .map(|t| t.end);
    let mut out = String::with_capacity(text.len() + block.len());
    match anchor {
        Some(at) => {
            for l in &ls[..at] {
                out.push_str(l);
            }
            if !out.ends_with('\n') && !out.is_empty() {
                out.push_str(nl);
            }
            out.push_str(&block);
            for l in &ls[at..] {
                out.push_str(l);
            }
        }
        None => {
            out.push_str(text);
            if !out.ends_with('\n') && !out.is_empty() {
                out.push_str(nl);
            }
            out.push_str(&block);
        }
    }
    let after = parse(&out).map_err(|e| format!("cannot edit this configuration: {e}"))?;
    let mut expected = before.dock.items.clone();
    expected.push(item.clone());
    if after.dock.items != expected {
        return Err("cannot edit this configuration safely".into());
    }
    Ok(out)
}

/// Removes the pinned app whose `path` matches. Fails (without changes) if
/// it cannot be found as its own table or the result would be invalid.
pub fn remove_pin(text: &str, path: &str) -> Result<String, String> {
    let before = parse(text).map_err(|e| format!("the configuration is invalid: {e}"))?;
    let ls = lines(text);
    let tabs = tables(&ls);
    let target = tabs
        .iter()
        .filter(|t| t.array && KEYS.iter().any(|k| t.name == format!("dock.{k}")))
        .find(|t| {
            let body: String = ls[t.start + 1..t.end].concat();
            toml::from_str::<DockItem>(&body).is_ok_and(|i| same_item(&i, path))
        })
        .ok_or_else(|| format!("\"{path}\" is not a [[dock.pinned_apps]] entry"))?;
    let mut end = target.end;
    // Swallow one blank line so repeated edits do not pile up empty lines.
    if end < ls.len() && ls[end].trim().is_empty() {
        end += 1;
    }
    let mut start = target.start;
    if end >= ls.len() {
        // Last table in the file: drop the blank line before it instead.
        while start > 0 && ls[start - 1].trim().is_empty() {
            start -= 1;
        }
    }
    let out: String = ls[..start].concat() + &ls[end..].concat();
    let after = parse(&out).map_err(|e| format!("cannot edit this configuration: {e}"))?;
    let removed = before
        .dock
        .items
        .iter()
        .position(|i| same_item(i, path))
        .ok_or("cannot edit this configuration safely")?;
    let mut expected = before.dock.items.clone();
    expected.remove(removed);
    if after.dock.items != expected {
        return Err("cannot edit this configuration safely".into());
    }
    Ok(out)
}

/// Applies `edit` to the user's config file, replaces it atomically and
/// reloads the configuration.
pub fn persist(edit: impl FnOnce(&str) -> Result<String, String>) -> Result<(), String> {
    let path = crate::config::path();
    let raw = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let bom = raw.starts_with('\u{feff}');
    let text = raw.trim_start_matches('\u{feff}');
    let mut out = edit(text)?;
    if bom {
        out.insert(0, '\u{feff}');
    }
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, out.as_bytes()).map_err(|e| format!("{}: {e}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    log::info!("updated pinned apps in {}", path.display());
    crate::app::reload_config(true);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# my config\n\
[dock]\n\
position = \"bottom\" # inline comment\n\
\n\
# Pinned applications.\n\
[[dock.pinned_apps]]\n\
name = \"File Explorer\"\n\
path = \"explorer.exe\"\n\
\n\
[[dock.pinned_apps]]\n\
name = \"Notepad\"\n\
path = \"notepad.exe\" # keep me\n\
\n\
# --- Finder ---\n\
[finder]\n\
icon_size = 72\n";

    fn item(name: &str, path: &str) -> DockItem {
        DockItem {
            name: name.into(),
            path: path.into(),
            args: None,
            icon: None,
        }
    }

    #[test]
    fn headers() {
        assert_eq!(
            header("[[dock.pinned_apps]]"),
            Some(("dock.pinned_apps".into(), true))
        );
        assert_eq!(header("  [dock]  # x"), Some(("dock".into(), false)));
        assert_eq!(header("[ \"dock\" ]"), Some(("dock".into(), false)));
        assert_eq!(header("  [1, 2],"), None);
        assert_eq!(header("name = \"x\""), None);
        assert_eq!(header("# [dock]"), None);
    }

    #[test]
    fn strings() {
        assert_eq!(toml_string(r"C:\Apps\x.exe"), r"'C:\Apps\x.exe'");
        assert_eq!(toml_string("it's"), "\"it's\"");
        assert_eq!(toml_string("a\"b'c\\"), "\"a\\\"b'c\\\\\"");
    }

    #[test]
    fn add_keeps_comments_and_order() {
        let out = add_pin(SAMPLE, &item("Code", r"C:\Apps\Code.exe")).unwrap();
        assert!(out.contains("# my config"));
        assert!(out.contains("# keep me"));
        assert!(out.contains("# inline comment"));
        // Inserted after the last pinned app, before the Finder comment.
        let pos_new = out.find("name = 'Code'").unwrap();
        let pos_notepad = out.find("Notepad").unwrap();
        let pos_finder = out.find("# --- Finder ---").unwrap();
        assert!(pos_notepad < pos_new && pos_new < pos_finder);
        let cfg = Config::parse(&out).unwrap();
        assert_eq!(cfg.dock.items.len(), 3);
        assert_eq!(cfg.dock.items[2].path, r"C:\Apps\Code.exe");
        assert_eq!(cfg.finder.icon_size, 72);
    }

    #[test]
    fn add_rejects_duplicates() {
        assert!(add_pin(SAMPLE, &item("Notepad", "NOTEPAD.EXE")).is_err());
    }

    #[test]
    fn add_without_existing_pins() {
        let text = "[dock]\nposition = \"left\"\n\n[finder]\nicon_size = 80\n";
        let out = add_pin(text, &item("Paint", "mspaint.exe")).unwrap();
        let cfg = Config::parse(&out).unwrap();
        assert_eq!(cfg.dock.items, vec![item("Paint", "mspaint.exe")]);
        assert_eq!(cfg.dock.position, "left");
        assert_eq!(cfg.finder.icon_size, 80);
        // Without any [dock] table at all.
        let out = add_pin("[finder]\nicon_size = 80", &item("Paint", "mspaint.exe")).unwrap();
        assert_eq!(Config::parse(&out).unwrap().dock.items.len(), 1);
    }

    #[test]
    fn add_uses_items_alias_and_crlf() {
        let text = "[dock]\r\n\r\n[[dock.items]]\r\nname = \"A\"\r\npath = \"a.exe\"\r\n";
        let out = add_pin(text, &item("B", "b.exe")).unwrap();
        assert!(out.contains("[[dock.items]]\r\nname = 'B'\r\npath = 'b.exe'\r\n"));
        assert!(!out.contains("pinned_apps"));
        assert_eq!(Config::parse(&out).unwrap().dock.items.len(), 2);
    }

    #[test]
    fn add_refuses_inline_arrays() {
        let text = "[dock]\npinned_apps = [{ name = \"A\", path = \"a.exe\" }]\n";
        assert!(add_pin(text, &item("B", "b.exe")).is_err());
    }

    #[test]
    fn remove_middle_and_last() {
        let out = remove_pin(SAMPLE, "EXPLORER.EXE").unwrap();
        assert!(!out.contains("File Explorer"));
        assert!(out.contains("# Pinned applications."));
        assert!(out.contains("# --- Finder ---"));
        let cfg = Config::parse(&out).unwrap();
        assert_eq!(cfg.dock.items, vec![item("Notepad", "notepad.exe")]);
        let out = remove_pin(&out, "notepad.exe").unwrap();
        let cfg = Config::parse(&out).unwrap();
        assert!(cfg.dock.items.is_empty());
        assert!(out.contains("# --- Finder ---\n[finder]"));
        assert!(!out.contains("\n\n\n"));
    }

    #[test]
    fn remove_at_end_of_file() {
        let text = "[dock]\n\n[[dock.pinned_apps]]\nname = \"A\"\npath = \"a.exe\"\n";
        let out = remove_pin(text, "a.exe").unwrap();
        assert_eq!(out, "[dock]\n");
    }

    #[test]
    fn remove_unknown_fails() {
        assert!(remove_pin(SAMPLE, "calc.exe").is_err());
    }

    #[test]
    fn round_trip() {
        let it = item("It's \"quoted\"", r"C:\Odd 'name'\app.exe");
        let added = add_pin(SAMPLE, &it).unwrap();
        assert_eq!(Config::parse(&added).unwrap().dock.items[2], it);
        let removed = remove_pin(&added, &it.path).unwrap();
        assert_eq!(removed, SAMPLE);
    }
}
