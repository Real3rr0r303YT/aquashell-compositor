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

//! `aquashell` - the AquaShell Compositor daemon.
//!
//! Debug builds keep a console window (logs + Ctrl+C to exit safely);
//! release builds run as a GUI process without a console.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod apps;
mod auth;
mod clock;
mod config;
mod dwm;
mod gaming;
mod hello;
mod hotkeys;
mod i18n;
mod ipc;
mod launch;
mod logger;
mod monitors;
mod os;
mod passcode;
mod safety;
mod session;
mod shellmode;
mod startmenu;
mod sys;
mod taskbar;
mod ui;
mod wallpaper;
mod wm;
mod workarea;

use std::path::PathBuf;

use aquashell_ipc::{CREATOR_CREDIT, PIPE_NAME, REPO_URL, SUPPORT_URL, TIKTOK_URL};
use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};

fn print_help() {
    println!("AquaShell Compositor {}", env!("CARGO_PKG_VERSION"));
    println!("A calm, macOS-inspired desktop shell layer for Windows 10 and Windows 11.");
    println!();
    println!("USAGE:");
    println!("    aquashell [OPTIONS]");
    println!();
    println!("OPTIONS:");
    println!("    -c, --config <FILE>    Use a specific aquashell.toml");
    println!(
        "        --restore-taskbar  Restore the native taskbar, auto-hide setting and work areas, then exit"
    );
    println!(
        "        --restore-explorer Make Explorer this user's shell again (removes the HKCU Shell value), start it, then exit"
    );
    println!("        --setup            Open the setup wizard (language and mode)");
    println!("        --settings         Open AquaShell Settings in the running instance");
    println!("        --lock             Show the AquaShell lock screen");
    println!("    -h, --help             Print this help");
    println!("    -V, --version          Print the version");
    println!("        --about            Print license and project information");
    println!();
    println!("Control a running instance with 'aquashellctl --help'.");
    println!("{CREATOR_CREDIT}: {TIKTOK_URL}");
    println!("Support development: {SUPPORT_URL}");
}

fn print_about() {
    println!("AquaShell Compositor {}", env!("CARGO_PKG_VERSION"));
    println!("{CREATOR_CREDIT} - {TIKTOK_URL}");
    println!("Copyright (C) 2026 Real3rr0r303YT");
    println!("License: GNU General Public License v3.0 or later <https://www.gnu.org/licenses/gpl-3.0.html>");
    println!("This program comes with ABSOLUTELY NO WARRANTY.");
    println!("Source: {REPO_URL}");
    println!("Support / Buy Me a Coffee: {SUPPORT_URL}");
}

/// Sends one command to an already running instance. True when delivered.
fn send_to_running(cmd: &str) -> bool {
    use std::io::{Read, Write};
    let Ok(mut pipe) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(PIPE_NAME)
    else {
        return false;
    };
    if pipe.write_all(format!("{cmd}\n").as_bytes()).is_err() {
        return false;
    }
    let mut reply = String::new();
    let _ = pipe.read_to_string(&mut reply);
    reply.starts_with("ok")
}

fn attach_console() {
    // Release builds have no console of their own; borrow the parent's so
    // --help & co. are visible when started from a terminal.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut config_path: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                attach_console();
                print_help();
                return;
            }
            "-V" | "--version" => {
                attach_console();
                println!("aquashell {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--about" => {
                attach_console();
                print_about();
                return;
            }
            "--restore-explorer" => {
                attach_console();
                // A running instance also updates its config and status.
                let _ = send_to_running("shell restore-explorer");
                for line in shellmode::restore_explorer_standalone() {
                    println!("{line}");
                }
                return;
            }
            "--setup" => {
                if send_to_running("setup") {
                    return;
                }
                app::FORCE_SETUP.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            "--lock" => {
                if send_to_running("lock") {
                    return;
                }
                app::FORCE_LOCK.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            "--settings" => {
                if send_to_running("settings") {
                    return;
                }
                app::FORCE_SETTINGS.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            "--restore-taskbar" => {
                attach_console();
                for line in taskbar::restore_standalone() {
                    println!("{line}");
                }
                return;
            }
            "--watchdog" => {
                // Internal: see safety::spawn_watchdog. No logger, so the
                // main process' log file is not touched.
                let pid = args.get(i + 1).and_then(|p| p.parse().ok()).unwrap_or(0);
                std::process::exit(safety::run_watchdog(pid));
            }
            "--restart-after" => {
                // Internal: "Restart Shell" waits for the old instance.
                i += 1;
                if let Some(pid) = args.get(i).and_then(|p| p.parse().ok()) {
                    sys::power::wait_for_previous(pid);
                }
            }
            "-c" | "--config" => {
                i += 1;
                match args.get(i) {
                    Some(p) => config_path = Some(PathBuf::from(p)),
                    None => {
                        attach_console();
                        eprintln!("error: --config needs a file path");
                        std::process::exit(2);
                    }
                }
            }
            other => {
                attach_console();
                eprintln!("error: unknown option '{other}' (see --help)");
                std::process::exit(2);
            }
        }
        i += 1;
    }

    logger::init(log::LevelFilter::Info);
    safety::install_panic_hook();

    let Some(lock) = safety::acquire_instance_lock() else {
        log::warn!("another instance is already running");
        let text = os::wide("AquaShell is already running.\n\nUse 'aquashellctl quit' or the AquaShell menu to exit it.");
        let title = os::wide("AquaShell");
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONINFORMATION,
            )
        };
        std::process::exit(1);
    };

    if taskbar::has_stale_marker() {
        log::warn!("previous session left the taskbar hidden - restoring it");
        taskbar::restore();
    }
    safety::install_console_handler();
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };

    let code = app::run(config_path.unwrap_or_else(config::default_config_path));
    drop(lock);
    std::process::exit(code);
}
