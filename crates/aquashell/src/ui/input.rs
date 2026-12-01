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

//! A minimal single-line text field drawn on glass (search boxes).
//!
//! Native EDIT controls cannot render on translucent surfaces, so search
//! fields handle `WM_CHAR` / `WM_KEYDOWN` themselves. The caret always sits
//! at the end; arrow keys are reported to the owner for list navigation.

use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};

use super::canvas::{Align, Canvas};
use super::{dpi, Font, Theme};

const CF_UNICODETEXT: u32 = 13;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    None,
    Changed,
    Submit,
    Cancel,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
}

#[derive(Default)]
pub struct TextInput {
    text: String,
    pending_high: Option<u16>,
}

fn clipboard_text() -> Option<String> {
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let mut out = None;
        let h = GetClipboardData(CF_UNICODETEXT);
        if !h.is_null() {
            let p = GlobalLock(h as _) as *const u16;
            if !p.is_null() {
                let mut len = 0;
                while *p.add(len) != 0 && len < 4096 {
                    len += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, len)));
                GlobalUnlock(h as _);
            }
        }
        CloseClipboard();
        out
    }
}

impl TextInput {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.pending_high = None;
    }

    /// `WM_CHAR` (UTF-16 code unit).
    pub fn on_char(&mut self, unit: u32) -> Event {
        let unit = unit as u16;
        if (0xD800..0xDC00).contains(&unit) {
            self.pending_high = Some(unit);
            return Event::None;
        }
        let ch = if (0xDC00..0xE000).contains(&unit) {
            match self.pending_high.take() {
                Some(hi) => String::from_utf16(&[hi, unit])
                    .ok()
                    .and_then(|s| s.chars().next()),
                None => None,
            }
        } else {
            char::from_u32(unit as u32)
        };
        match ch {
            Some(c) if !c.is_control() && self.text.chars().count() < 200 => {
                self.text.push(c);
                Event::Changed
            }
            _ => Event::None,
        }
    }

    /// `WM_KEYDOWN`.
    pub fn on_key(&mut self, vk: usize, ctrl: bool) -> Event {
        match vk {
            0x08 => {
                // Backspace / Ctrl+Backspace (delete word)
                if self.text.is_empty() {
                    return Event::None;
                }
                if ctrl {
                    let trimmed = self.text.trim_end().len();
                    let cut = self.text[..trimmed]
                        .rfind(|c: char| c.is_whitespace())
                        .map_or(0, |i| i + 1);
                    self.text.truncate(cut);
                } else {
                    self.text.pop();
                }
                Event::Changed
            }
            0x0D => Event::Submit,
            0x1B => Event::Cancel,
            0x26 => Event::Up,
            0x28 => Event::Down,
            0x25 => Event::Left,
            0x27 => Event::Right,
            0x21 => Event::PageUp,
            0x22 => Event::PageDown,
            0x24 => Event::Home,
            0x23 => Event::End,
            0x56 if ctrl => match clipboard_text() {
                Some(t) => {
                    let line: String = t.lines().next().unwrap_or("").chars().take(200).collect();
                    self.text.push_str(&line);
                    Event::Changed
                }
                None => Event::None,
            },
            _ => Event::None,
        }
    }

    /// Draws the field: search glyph, text or placeholder, caret.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        c: &mut Canvas,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        font: &Font,
        theme: &Theme,
        placeholder: &str,
        caret: bool,
    ) {
        // Magnifier glyph.
        let r = (h as f32 * 0.17).max(4.0);
        let cx = x as f32 + dpi(14) as f32 + r;
        let cy = y as f32 + h as f32 / 2.0 - 1.0;
        let muted = theme.text_muted;
        c.stroke_rrect(
            cx - r,
            cy - r,
            r * 2.0,
            r * 2.0,
            r,
            dpif_line(),
            muted,
            muted,
        );
        let hx = cx + r * 0.7;
        let hy = cy + r * 0.7;
        for i in 0..(r as i32) {
            c.fill_circle(
                hx + i as f32 * 0.7,
                hy + i as f32 * 0.7,
                dpif_line() * 0.6,
                muted,
            );
        }
        let tx = (cx + r + dpi(12) as f32) as i32;
        let tw = x + w - tx - dpi(12);
        if self.text.is_empty() {
            c.text(
                placeholder,
                tx,
                y,
                tw,
                h,
                font,
                theme.text_muted,
                Align::Left,
            );
            if caret {
                c.fill_rrect(
                    tx as f32,
                    y as f32 + h as f32 * 0.25,
                    2.0,
                    h as f32 * 0.5,
                    1.0,
                    theme.accent,
                );
            }
        } else {
            let drawn = c.text(&self.text, tx, y, tw, h, font, theme.text, Align::Left);
            if caret {
                let cx = (tx + drawn + 2).min(x + w - dpi(10));
                c.fill_rrect(
                    cx as f32,
                    y as f32 + h as f32 * 0.25,
                    2.0,
                    h as f32 * 0.5,
                    1.0,
                    theme.accent,
                );
            }
        }
    }
}

fn dpif_line() -> f32 {
    super::dpif(1.8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_and_deleting() {
        let mut t = TextInput::default();
        for c in "hello world".encode_utf16() {
            t.on_char(c as u32);
        }
        assert_eq!(t.text(), "hello world");
        t.on_key(0x08, true);
        assert_eq!(t.text(), "hello ");
        t.on_key(0x08, false);
        assert_eq!(t.text(), "hello");
        assert_eq!(t.on_char(0x09), Event::None); // tab is ignored
        assert_eq!(t.on_key(0x0D, false), Event::Submit);
    }

    #[test]
    fn surrogate_pairs() {
        let mut t = TextInput::default();
        for u in "a😀".encode_utf16() {
            t.on_char(u as u32);
        }
        assert_eq!(t.text(), "a😀");
    }
}
