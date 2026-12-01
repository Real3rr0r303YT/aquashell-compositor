<div align="center">

# AquaShell Compositor

**A calm, macOS-inspired desktop shell and window-manager layer for Windows 10 and Windows 11.**

Slim top menu bar · animated dock · smooth window snapping · Spotlight-style launcher · keyboard & CLI control · one tidy TOML file

[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0A84FF)](#requirements)
[![Built with Rust](https://img.shields.io/badge/built%20with-Rust-orange?logo=rust)](https://www.rust-lang.org/)
[![CI](https://github.com/Real3rr0r303YT/aquashell-compositor/actions/workflows/ci.yml/badge.svg)](https://github.com/Real3rr0r303YT/aquashell-compositor/actions/workflows/ci.yml)
[![Buy Me a Coffee](https://img.shields.io/badge/Buy%20Me%20a%20Coffee-support-FFDD00?logo=buymeacoffee&logoColor=black)](https://buymeacoffee.com/3rr0r303YT)

[Website](https://real3rr0r303yt.github.io/aquashell-compositor/) · [Download](https://github.com/Real3rr0r303YT/aquashell-compositor/releases) · [Support / Donate](#support--donate)

</div>

---

> **Status: early MVP (v0.1).** The core loop works - window tracking, top bar, dock, launcher,
> hotkeys, CLI and crash-safe taskbar handling - but expect rough edges. Please test it the
> [safe way](#testing-safely) first.

## Table of contents

- [Features](#features)
- [Requirements](#requirements)
- [Build](#build)
- [Run](#run)
- [Testing safely](#testing-safely)
- [Default hotkeys](#default-hotkeys)
- [Command-line control (`aquashellctl`)](#command-line-control-aquashellctl)
- [Configuration](#configuration)
- [Safety model](#safety-model)
- [Project structure](#project-structure)
- [Troubleshooting](#troubleshooting)
- [Roadmap](#roadmap)
- [Contributing](#contributing)
- [Support / Donate](#support--donate)
- [License](#license)

## Features

| Area | What works today (v0.1) |
| --- | --- |
| **Top menu bar** | Non-focusing bar reserved via the AppBar API (maximized windows never cover it). AquaShell menu (About, Buy Me a Coffee, launcher, dock toggle, open/reload config, log, quit), active app name with a window menu (center, snap, fill, restore, minimize, close), live window title, battery, clock. Hides itself for fullscreen games and videos. |
| **Dock** | Pinned apps from the config plus running apps, running indicators, smooth hover magnification, click to focus / cycle windows or launch, right-click menu, optional reserved screen space. |
| **Window management** | Tracks windows with `SetWinEventHook` (focus, show/hide, minimize, move/resize, title changes, cloaking). Center, snap left/right, fill, restore and minimize with eased animations that compensate Windows' invisible borders and never block on hung apps. |
| **Windows 11 visuals** | Rounded corners for managed windows (`DWMWA_WINDOW_CORNER_PREFERENCE`) and an optional accent border on the focused window. Everything is reset on exit. Windows 10 falls back gracefully. |
| **Quick launcher** | Spotlight-style search over Start menu apps, dock items and AquaShell commands with fuzzy matching; open URLs and paths directly. |
| **Keyboard & CLI** | Global hotkeys via `RegisterHotKey` (no keyboard hook in the input path) and `aquashellctl` over a local named pipe. |
| **Config** | One commented `aquashell.toml` with live reload. Invalid edits are rejected and the last working config stays active. |
| **Native taskbar** | Optional hiding with guaranteed restore - on exit, on panic, on logoff and even when the process is killed. |

## Requirements

| | Windows 10 | Windows 11 |
| --- | --- | --- |
| Minimum version | 1903 (build 18362) or newer, 64-bit | 21H2 (build 22000) or newer |
| Top bar, dock, launcher, hotkeys, CLI | Yes | Yes |
| Window snapping & animations | Yes | Yes |
| Rounded corners / accent border on app windows | No (not supported by DWM) | Yes |
| Dark mode for AquaShell's own windows | 1809+ | Yes |

To **build** from source you need:

- [Rust](https://rustup.rs/) 1.81 or newer.
- One of the two Windows toolchains:
  - **MSVC (recommended):** [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with the *Desktop development with C++* workload, then `rustup default stable-x86_64-pc-windows-msvc`.
  - **GNU (no Visual Studio):** `rustup default stable-x86_64-pc-windows-gnu` (see [Troubleshooting](#troubleshooting) if you also have another MinGW on your `PATH`).

No administrator rights are needed to build or run AquaShell.

## Build

```powershell
git clone https://github.com/Real3rr0r303YT/aquashell-compositor.git
cd aquashell-compositor
cargo build --release
cargo test --workspace
```

The binaries end up in `target\release\`:

| File | Purpose |
| --- | --- |
| `aquashell.exe` | The shell daemon (top bar, dock, launcher, window manager). Release builds have no console window. |
| `aquashellctl.exe` | Command-line controller for a running daemon. |

A debug build (`cargo build`) keeps a console window that shows the log live - handy while developing.

## Run

```powershell
.\target\release\aquashell.exe
```

On first start AquaShell writes the default configuration to `%APPDATA%\AquaShell\aquashell.toml`
(a copy of [`config/aquashell.toml`](config/aquashell.toml)). Edit and save it - changes apply within a second.

Options:

```text
aquashell [--config <FILE>] [--restore-taskbar] [--help] [--version] [--about]
```

To start AquaShell automatically, put a shortcut to `aquashell.exe` into `shell:startup`
(press <kbd>Win</kbd>+<kbd>R</kbd>, type `shell:startup`, press <kbd>Enter</kbd>).

## Testing safely

AquaShell only uses documented, reversible APIs, but it is still a shell add-on. Recommended first run:

1. Keep `hide_taskbar = false` (the default) until you are happy with the bar and dock.
2. Start a **debug build** from a terminal: `cargo run -p aquashell`. The log streams into the console.
3. Try the hotkeys below and `.\target\debug\aquashellctl.exe list`.
4. Exit with <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>Q</kbd>, *Quit AquaShell* in the menu, `aquashellctl quit`, or <kbd>Ctrl</kbd>+<kbd>C</kbd> in the debug console. All of them restore everything.
5. Then enable `hide_taskbar = true` and save. To double-check the safety net, end `aquashell.exe` in Task Manager: the taskbar comes back within a moment.

If anything ever looks wrong, run `aquashell.exe --restore-taskbar` (works even when AquaShell is not running).
For maximum isolation you can also test inside **Windows Sandbox** or a virtual machine.

## Default hotkeys

| Hotkey | Action |
| --- | --- |
| <kbd>Alt</kbd>+<kbd>Space</kbd> | Open / close the quick launcher |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>C</kbd> | Center the focused window |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>←</kbd> / <kbd>→</kbd> | Snap to the left / right half |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Enter</kbd> | Fill the screen (with gaps) |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Backspace</kbd> | Restore to a centered default size |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>M</kbd> | Minimize |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>D</kbd> | Show / hide the dock |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>T</kbd> | Show / hide the top bar |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>R</kbd> | Reload the configuration |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>Q</kbd> | **Safe exit** (restores the taskbar) |

In the launcher: type to search, <kbd>↑</kbd>/<kbd>↓</kbd> to select, <kbd>Enter</kbd> to open, <kbd>Esc</kbd> to close.
If a hotkey is already taken by another program, AquaShell shows a note in the top bar and logs it; pick another
combination in `[keybindings]`.

## Command-line control (`aquashellctl`)

```text
aquashellctl <COMMAND>

ping             Check whether the daemon is running
version          Print the daemon version
list             List all managed windows
focused          Show details about the focused window
center | snap-left | snap-right | fill | restore | minimize | close
launcher         Toggle the quick launcher
toggle-dock      Show or hide the dock
toggle-topbar    Show or hide the top bar
reload           Reload aquashell.toml
restore-taskbar  Show the native Windows taskbar again
quit             Exit AquaShell safely and restore the taskbar
```

`aquashellctl --about` prints license information and the support link. Window commands act on the focused
window - when you type them into a terminal, that is the terminal itself, which makes them most useful in
scripts and hotkey tools.

The protocol is plain text over the local named pipe `\\.\pipe\aquashell` (one command per connection, reply
starts with `ok` or `error:`). Remote connections are rejected.

## Configuration

The full, commented example lives in [`config/aquashell.toml`](config/aquashell.toml). A short excerpt:

```toml
[general]
hide_taskbar = false        # hide the native taskbar while AquaShell runs
show_support_link = true    # "Support on Buy Me a Coffee" in the AquaShell menu

[theme]
mode = "auto"               # "auto", "dark" or "light"
accent = "#0A84FF"

[dock]
icon_size = 48
magnification = 1.6

[[dock.items]]
name = "File Explorer"
path = "explorer.exe"

[windows]
corner_preference = "round" # Windows 11 only
gap = 8

[keybindings]
launcher = "alt+space"
safe_exit = "ctrl+alt+shift+q"
```

| File | Location |
| --- | --- |
| Configuration | `%APPDATA%\AquaShell\aquashell.toml` |
| Log (current / previous run) | `%LOCALAPPDATA%\AquaShell\aquashell.log` / `aquashell.old.log` |
| Taskbar safety marker | `%LOCALAPPDATA%\AquaShell\taskbar.hidden` (exists only while the taskbar is hidden) |

## Safety model

AquaShell is built so that it can never leave your desktop in a broken state:

- **System windows are always ignored.** The Start menu, search, Action/Notification Center, Task Manager,
  UAC and credential prompts, the lock screen, the desktop, Alt+Tab and the taskbars are filtered by class
  *and* process before AquaShell touches anything. You can add your own rules under `[ignore]`.
- **No blocking calls into other apps.** Moves use `SWP_ASYNCWINDOWPOS`, state changes `ShowWindowAsync`,
  closing posts `WM_CLOSE`, and hung windows (`IsHungAppWindow`) are skipped.
- **Out-of-context hooks only.** WinEvent hooks run in AquaShell's own message loop, never inside other
  processes, and are released by Windows automatically if the process dies. Hotkeys use `RegisterHotKey`
  instead of a low-level keyboard hook.
- **The taskbar always comes back:**
  1. normal exit (menu, hotkey, CLI) runs a full cleanup;
  2. a panic inside a UI callback is caught and logged, the shell keeps running;
  3. any other panic triggers a hook that restores the taskbar first;
  4. <kbd>Ctrl</kbd>+<kbd>C</kbd>, console close, logoff and shutdown are handled;
  5. if the process is killed outright, a tiny watchdog process notices and restores the taskbar;
  6. on the next start, a stale marker from a previous crash is detected and repaired;
  7. `aquashell --restore-taskbar` / `aquashellctl restore-taskbar` as a manual emergency switch.
- **Explorer restarts** are detected (`TaskbarCreated`) and the bar, dock and taskbar state are re-applied.
- **Single instance.** A second start shows a message instead of fighting the first one.

## Project structure

```text
aquashell-compositor/
├── Cargo.toml                  # Cargo workspace
├── config/
│   └── aquashell.toml          # Example configuration (embedded as the default)
├── crates/
│   ├── aquashell/              # The shell daemon
│   │   └── src/
│   │       ├── main.rs         # CLI flags, startup, single instance
│   │       ├── app.rs          # Core window, message loop, commands, reload, shutdown
│   │       ├── config.rs       # TOML schema, defaults, validation, live reload
│   │       ├── safety.rs       # Panic hook, console handler, watchdog, instance lock
│   │       ├── taskbar.rs      # Hide / restore the native taskbar
│   │       ├── hotkeys.rs      # Hotkey parsing and registration
│   │       ├── ipc.rs          # Named-pipe server for aquashellctl
│   │       ├── dwm.rs          # DWM attributes with Windows 10 fallbacks
│   │       ├── clock.rs        # Local time + strftime-style formatting
│   │       ├── logger.rs       # File + console logger
│   │       ├── os.rs           # Small Win32 helpers
│   │       ├── wm/             # Window tracking, filters, actions & animation
│   │       └── ui/             # Top bar, dock, launcher, menus, app bars, drawing
│   ├── aquashellctl/           # CLI client
│   └── aquashell-ipc/          # Shared IPC protocol
├── docs/                       # GitHub Pages website
└── .github/workflows/          # CI and Pages deployment
```

**Stack:** Rust with [`windows-sys`](https://crates.io/crates/windows-sys) for raw Win32, DWM and Shell APIs;
GDI for drawing; `serde` + `toml` for the config. No runtime, no web view - the daemon idles at near-zero CPU
and a few MB of RAM.

## Troubleshooting

| Problem | Fix |
| --- | --- |
| The taskbar is missing | Run `aquashell.exe --restore-taskbar`. Still missing? Restart Explorer: Task Manager → *Windows Explorer* → *Restart*. |
| Screen space stays reserved at the top/bottom after a crash | Restart Explorer (see above) - it forgets app bars of dead processes on restart. |
| "AquaShell is already running" | Quit the running instance (`aquashellctl quit`) or end `aquashell.exe` in Task Manager. |
| A hotkey does nothing | Another app owns it. Check the top bar note or the log, then change it in `[keybindings]`. |
| <kbd>Alt</kbd>+<kbd>Space</kbd> no longer opens window menus | Expected while AquaShell runs (like PowerToys Run). Set `launcher = ""` or choose another key. |
| A window cannot be moved | It probably runs as administrator. Windows blocks normal apps from controlling elevated windows (UIPI). Run AquaShell elevated only if you really need this. |
| A window should be left alone | Add its process, class or title to `[ignore]`. Use `aquashellctl focused` to see its details. |
| Config changes have no effect | The file is probably invalid: the top bar shows "Config error" and the log has the line and column. |
| No rounded corners | Requires Windows 11; some apps draw their own frames and ignore the preference. |
| A dock icon looks generic | The app is not installed or has no icon resource; set `icon = "C:\\path\\to\\app.exe"` on the item. |
| GNU build fails with `dlltool` / `invalid bfd target` | Another (older) MinGW on your `PATH` shadows Rust's own tools. Remove it from `PATH` for the build or use the MSVC toolchain. |
| Where are the logs? | `%LOCALAPPDATA%\AquaShell\aquashell.log` (open it from the AquaShell menu). Set `log_level = "debug"` for more detail. |

## Roadmap

- Acrylic / Mica backdrop and per-pixel translucency for the bar and dock
- Real application menus in the top bar (UI Automation)
- Multi-monitor bars and per-monitor DPI
- Virtual desktop indicator and switching (`IVirtualDesktopManager`)
- Optional tiling layouts and window rules
- Dock auto-hide, drag & drop reordering, notification badges
- Signed release builds and an installer

## Contributing

Issues and pull requests are welcome. Please keep code comments, UI text and docs in English, run
`cargo fmt`, `cargo clippy --workspace` and `cargo test --workspace` before submitting, and add the GPLv3
header to new source files.

## Support / Donate

AquaShell is free and open source. If it makes your desktop a calmer place, you can support its development:

<a href="https://buymeacoffee.com/3rr0r303YT"><img src="https://cdn.buymeacoffee.com/buttons/v2/default-yellow.png" alt="Buy Me a Coffee" height="50"></a>

**[buymeacoffee.com/3rr0r303YT](https://buymeacoffee.com/3rr0r303YT)** - thank you! ☕

The link is also available in the shell itself (*AquaShell menu → Support on Buy Me a Coffee*, can be
turned off with `show_support_link = false`) and via `aquashellctl --about`.

## License

Copyright (C) 2026 Real3rr0r303YT

AquaShell Compositor is free software: you can redistribute it and/or modify it under the terms of the
**GNU General Public License v3.0** as published by the Free Software Foundation, either version 3 of the
License, or (at your option) any later version. See [`LICENSE`](LICENSE) for the full text.

AquaShell is an independent project and is not affiliated with Apple or Microsoft.
