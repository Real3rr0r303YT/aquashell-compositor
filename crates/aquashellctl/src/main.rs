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

//! `aquashellctl` - talks to a running `aquashell` daemon over a named pipe.

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use aquashell_ipc::{Command, PIPE_NAME, REPO_URL, SUPPORT_URL};

const ERROR_FILE_NOT_FOUND: i32 = 2;
const ERROR_PIPE_BUSY: i32 = 231;

fn print_help() {
    println!(
        "aquashellctl {} - control the AquaShell Compositor",
        env!("CARGO_PKG_VERSION")
    );
    println!();
    println!("USAGE:");
    println!("    aquashellctl <COMMAND>");
    println!("    aquashellctl [--help | --version | --about]");
    println!();
    println!("COMMANDS:");
    for (cmd, desc) in Command::ALL {
        println!("    {:<16} {}", cmd.as_str(), desc);
    }
    println!();
    println!("OPTIONS:");
    println!("    -h, --help       Print this help");
    println!("    -V, --version    Print the version");
    println!("        --about      Print license and project information");
    println!();
    println!("Enjoying AquaShell? Support development: {SUPPORT_URL}");
}

fn print_about() {
    println!("AquaShell Compositor {}", env!("CARGO_PKG_VERSION"));
    println!("A calm, macOS-inspired desktop shell layer for Windows 10 and Windows 11.");
    println!();
    println!("Copyright (C) 2026 Real3rr0r303YT");
    println!("License: GNU General Public License v3.0 or later <https://www.gnu.org/licenses/gpl-3.0.html>");
    println!("This is free software: you are free to change and redistribute it.");
    println!("There is NO WARRANTY, to the extent permitted by law.");
    println!();
    println!("Source code:   {REPO_URL}");
    println!("Support / Buy Me a Coffee: {SUPPORT_URL}");
}

fn send(cmd: Command, arg: &str) -> Result<String, String> {
    let mut attempts = 0;
    let mut pipe = loop {
        match OpenOptions::new().read(true).write(true).open(PIPE_NAME) {
            Ok(p) => break p,
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempts < 40 => {
                attempts += 1;
                thread::sleep(Duration::from_millis(50));
            }
            Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND) => {
                return Err("AquaShell is not running (pipe not found).".into());
            }
            Err(e) => return Err(format!("cannot connect to AquaShell: {e}")),
        }
    };
    let line = if arg.is_empty() {
        format!("{cmd}\n")
    } else {
        format!("{cmd} {arg}\n")
    };
    pipe.write_all(line.as_bytes())
        .map_err(|e| format!("failed to send command: {e}"))?;
    let mut reply = String::new();
    // The server closes the pipe after replying; a broken pipe at EOF is fine.
    if let Err(e) = pipe.read_to_string(&mut reply) {
        if reply.is_empty() {
            return Err(format!("failed to read reply: {e}"));
        }
    }
    Ok(reply)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(first) = args.first() else {
        print_help();
        return ExitCode::from(2);
    };
    match first.as_str() {
        "-h" | "--help" | "help" => {
            print_help();
            return ExitCode::SUCCESS;
        }
        "-V" | "--version" => {
            println!("aquashellctl {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        "--about" | "about" => {
            print_about();
            return ExitCode::SUCCESS;
        }
        _ => {}
    }

    let cmd: Command = match first.parse() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}. Run 'aquashellctl --help' for the command list.");
            return ExitCode::from(2);
        }
    };

    // Extra words (e.g. `wallpaper set "C:\\My Pictures\\x.png"`) are passed on.
    let arg = args[1..].join(" ");
    if arg.contains('\n') {
        eprintln!("error: arguments must not contain line breaks");
        return ExitCode::from(2);
    }
    match send(cmd, &arg) {
        Ok(reply) => {
            let mut lines = reply.lines();
            let status = lines.next().unwrap_or_default();
            let payload: Vec<&str> = lines.collect();
            if let Some(reason) = status.strip_prefix("error: ") {
                eprintln!("error: {reason}");
                ExitCode::FAILURE
            } else {
                for line in payload {
                    println!("{line}");
                }
                if status != "ok" {
                    eprintln!("warning: unexpected reply '{status}'");
                }
                ExitCode::SUCCESS
            }
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
