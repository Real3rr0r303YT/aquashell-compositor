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

//! Minimal logger: writes to stderr and to `%LOCALAPPDATA%\AquaShell\aquashell.log`.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use log::{LevelFilter, Log, Metadata, Record};

struct Logger {
    file: Mutex<Option<File>>,
}

static LOGGER: Logger = Logger {
    file: Mutex::new(None),
};

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let t = crate::clock::now();
        let line = format!(
            "{}.{:03} {:<5} [{}] {}\n",
            crate::clock::format(&t, "%Y-%m-%d %H:%M:%S"),
            t.millis,
            record.level(),
            record.target().trim_start_matches("aquashell::"),
            record.args()
        );
        let _ = std::io::stderr().write_all(line.as_bytes());
        if let Ok(mut guard) = self.file.lock() {
            if let Some(f) = guard.as_mut() {
                let _ = f.write_all(line.as_bytes());
            }
        }
    }

    fn flush(&self) {
        if let Ok(mut guard) = self.file.lock() {
            if let Some(f) = guard.as_mut() {
                let _ = f.flush();
            }
        }
    }
}

/// Path of the log file.
pub fn log_path() -> PathBuf {
    crate::config::state_dir().join("aquashell.log")
}

/// Installs the logger. The previous log is kept as `aquashell.old.log`.
pub fn init(level: LevelFilter) {
    let path = log_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::rename(&path, path.with_file_name("aquashell.old.log"));
    if let Ok(f) = OpenOptions::new().create(true).append(true).open(&path) {
        if let Ok(mut guard) = LOGGER.file.lock() {
            *guard = Some(f);
        }
    }
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(level);
}

pub fn set_level(level: LevelFilter) {
    log::set_max_level(level);
}
