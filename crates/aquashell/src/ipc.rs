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

//! Named-pipe server for `aquashellctl`.
//!
//! The pipe runs on a background thread; each request is forwarded to the UI
//! thread (which owns all window state) via `PostMessage` and the reply comes
//! back over a channel. Remote (network) clients are rejected.

use std::collections::VecDeque;
use std::sync::mpsc::{self, Sender};
use std::sync::Mutex;
use std::time::Duration;

use aquashell_ipc::{err_reply, Command, MAX_REQUEST_LEN, PIPE_NAME};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{FlushFileBuffers, ReadFile, WriteFile};
use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe};
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::os::wide;

/// Message posted to the core window when requests are queued.
pub const WM_APP_IPC: u32 = 0x8000 + 1; // WM_APP + 1

const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
const PIPE_TYPE_BYTE: u32 = 0x0;
const PIPE_READMODE_BYTE: u32 = 0x0;
const PIPE_WAIT: u32 = 0x0;
const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x8;
const PIPE_UNLIMITED_INSTANCES: u32 = 255;
const ERROR_PIPE_CONNECTED: u32 = 535;

pub struct Request {
    pub command: Command,
    /// Everything after the command word (e.g. `set C:\\x.png`).
    pub arg: String,
    pub reply: Sender<String>,
}

static QUEUE: Mutex<VecDeque<Request>> = Mutex::new(VecDeque::new());

/// Takes all pending requests (UI thread).
pub fn drain() -> Vec<Request> {
    QUEUE
        .lock()
        .map(|mut q| q.drain(..).collect())
        .unwrap_or_default()
}

/// Starts the pipe server thread.
pub fn start() {
    let spawned = std::thread::Builder::new()
        .name("aquashell-ipc".into())
        .spawn(server_loop);
    if let Err(e) = spawned {
        log::error!("could not start IPC thread: {e}");
    }
}

fn server_loop() {
    let name = wide(PIPE_NAME);
    let mut first = true;
    let mut failures = 0;
    loop {
        let open_mode = PIPE_ACCESS_DUPLEX
            | if first {
                FILE_FLAG_FIRST_PIPE_INSTANCE
            } else {
                0
            };
        let pipe = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                open_mode as _,
                (PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS) as _,
                PIPE_UNLIMITED_INSTANCES,
                4096,
                4096,
                0,
                std::ptr::null(),
            )
        };
        if pipe == INVALID_HANDLE_VALUE || pipe.is_null() {
            let err = unsafe { GetLastError() };
            failures += 1;
            log::error!("CreateNamedPipe failed (error {err})");
            if failures >= 5 {
                log::error!("IPC disabled: the pipe name may be taken by another process");
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        first = false;
        failures = 0;
        let connected = unsafe { ConnectNamedPipe(pipe, std::ptr::null_mut()) } != 0
            || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
        if connected {
            serve(pipe);
        }
        unsafe {
            DisconnectNamedPipe(pipe);
            CloseHandle(pipe);
        }
    }
}

fn read_line(pipe: HANDLE) -> Option<String> {
    let mut data = Vec::new();
    let mut buf = [0u8; 256];
    while data.len() < MAX_REQUEST_LEN {
        let mut read = 0u32;
        let ok = unsafe {
            ReadFile(
                pipe,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut read,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 || read == 0 {
            break;
        }
        data.extend_from_slice(&buf[..read as usize]);
        if data.contains(&b'\n') {
            break;
        }
    }
    let text = String::from_utf8(data).ok()?;
    Some(text.lines().next().unwrap_or("").to_string())
}

fn write_all(pipe: HANDLE, text: &str) {
    let mut bytes = text.as_bytes();
    while !bytes.is_empty() {
        let mut written = 0u32;
        let ok = unsafe {
            WriteFile(
                pipe,
                bytes.as_ptr(),
                bytes.len() as u32,
                &mut written,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 || written == 0 {
            return;
        }
        bytes = &bytes[written as usize..];
    }
    unsafe { FlushFileBuffers(pipe) };
}

fn serve(pipe: HANDLE) {
    let Some(line) = read_line(pipe) else {
        write_all(pipe, &err_reply("invalid request"));
        return;
    };
    let line = line.trim();
    let (word, arg) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let arg = arg.trim().to_string();
    let reply = match word.parse::<Command>() {
        Err(e) => err_reply(&e),
        Ok(command) => {
            log::debug!("ipc: {command}");
            let (tx, rx) = mpsc::channel();
            if let Ok(mut q) = QUEUE.lock() {
                q.push_back(Request {
                    command,
                    arg,
                    reply: tx,
                });
            }
            let core = crate::safety::CORE_HWND.load(std::sync::atomic::Ordering::SeqCst);
            unsafe { PostMessageW(core as _, WM_APP_IPC, 0, 0) };
            rx.recv_timeout(Duration::from_secs(5))
                .unwrap_or_else(|_| err_reply("timed out waiting for the UI thread"))
        }
    };
    write_all(pipe, &reply);
}
