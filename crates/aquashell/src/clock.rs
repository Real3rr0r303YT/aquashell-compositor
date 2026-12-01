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

//! Local time and a small strftime-style formatter (no extra dependencies).
//!
//! Supported: %a %A %b %B %d %e %m %y %Y %H %I %M %S %p %%.
//! Unknown specifiers are printed literally, so a typo never breaks the bar.

use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u16, // 1..=12
    pub day: u16,
    pub weekday: u16, // 0 = Sunday
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub millis: u16,
}

pub fn now() -> LocalTime {
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut st) };
    LocalTime {
        year: st.wYear,
        month: st.wMonth.clamp(1, 12),
        day: st.wDay,
        weekday: st.wDayOfWeek % 7,
        hour: st.wHour,
        minute: st.wMinute,
        second: st.wSecond,
        millis: st.wMilliseconds,
    }
}

pub fn format(t: &LocalTime, fmt: &str) -> String {
    let mut out = String::with_capacity(fmt.len() + 16);
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let day = DAYS[t.weekday as usize];
        let month = MONTHS[(t.month - 1) as usize];
        match chars.next() {
            Some('a') => out.push_str(&day[..3]),
            Some('A') => out.push_str(day),
            Some('b') => out.push_str(&month[..3]),
            Some('B') => out.push_str(month),
            Some('d') => out.push_str(&format!("{:02}", t.day)),
            Some('e') => out.push_str(&format!("{}", t.day)),
            Some('m') => out.push_str(&format!("{:02}", t.month)),
            Some('y') => out.push_str(&format!("{:02}", t.year % 100)),
            Some('Y') => out.push_str(&format!("{}", t.year)),
            Some('H') => out.push_str(&format!("{:02}", t.hour)),
            Some('I') => out.push_str(&format!(
                "{:02}",
                if t.hour % 12 == 0 { 12 } else { t.hour % 12 }
            )),
            Some('M') => out.push_str(&format!("{:02}", t.minute)),
            Some('S') => out.push_str(&format!("{:02}", t.second)),
            Some('p') => out.push_str(if t.hour < 12 { "AM" } else { "PM" }),
            Some('%') => out.push('%'),
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        let t = LocalTime {
            year: 2026,
            month: 12,
            day: 1,
            weekday: 2,
            hour: 20,
            minute: 5,
            second: 9,
            millis: 0,
        };
        assert_eq!(format(&t, "%a %d %b  %H:%M"), "Tue 01 Dec  20:05");
        assert_eq!(
            format(&t, "%A, %e %B %Y %I:%M:%S %p"),
            "Tuesday, 1 December 2026 08:05:09 PM"
        );
        assert_eq!(format(&t, "100%% %q"), "100% %q");
    }
}
