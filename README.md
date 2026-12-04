# AquaShell Compositor

A native Rust shell layer that gives Windows 10 and 11 a macOS Tahoe-style Liquid Glass menu bar, dock and
app launcher, configured from one TOML file.

[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0A84FF)](#requirements)
[![CI](https://github.com/Real3rr0r303YT/aquashell-compositor/actions/workflows/ci.yml/badge.svg)](https://github.com/Real3rr0r303YT/aquashell-compositor/actions/workflows/ci.yml)
[![Buy Me a Coffee](https://img.shields.io/badge/Buy%20Me%20a%20Coffee-support-FFDD00?logo=buymeacoffee&logoColor=black)](https://buymeacoffee.com/3rr0r303YT)

**[Download v0.9.4 for Windows (Installer .exe)](https://github.com/Real3rr0r303YT/aquashell-compositor/releases/latest)** · [Direct link to `aquashell-setup.exe`](https://github.com/Real3rr0r303YT/aquashell-compositor/releases/latest/download/aquashell-setup.exe) ·
[Changelog](CHANGELOG.md) · [Website](https://real3rr0r303yt.github.io/aquashell-compositor/)

[Made by 3rr0r303YT on TikTok](https://www.tiktok.com/@3rr0r303YT) · [Buy Me a Coffee](https://buymeacoffee.com/3rr0r303YT)

![AquaShell on Windows 11: the glass menu bar, the dock with AquaShell's squircle icons and the AquaShell Settings window](docs/assets/aquashell-desktop.png)

![Left: the AquaShell lock screen with clock, avatar, password field and the Sign in with Windows Hello and Use Windows Lock Screen buttons. Right: AquaShell Settings, Lock Screen page with the unlock mode and the AquaShell PIN](docs/assets/aquashell-lockscreen-hello.png)

![Left: the Applications Finder, a paged grid of every installed app. Right: the AquaShell lock screen of v0.8](docs/assets/aquashell-finder-lockscreen.png)

![The Applications Finder and the dock with AquaShell's icons for File Explorer, Terminal, Command Prompt, Firefox, Settings, Mail, Notepad, Music, Photos, Calculator, Microsoft Store and the Recycle Bin](docs/assets/aquashell-icons.png)

![The Control Center with the Game Mode tile switched on, and the Game Mode On pill at the top of the screen](docs/assets/aquashell-gamemode.png)

### Promo video

A 20-second 9:16 clip for TikTok (1080 × 1920, 60 fps, no sound) with real recordings of the Applications
Finder, Game Mode and the lock screen: **[aquashell-tiktok-promo.mp4](https://github.com/Real3rr0r303YT/aquashell-compositor/releases/download/v0.9.1/aquashell-tiktok-promo.mp4)** (38 MB, attached
to the v0.9.1 release).

[![Five scenes of the promo video: the title card, the Applications Finder, Game Mode in the Control Center, the lock screen with Windows Hello, and the closing card with the GitHub repository and "Made by 3rr0r303YT on TikTok"](docs/assets/aquashell-tiktok-promo.png)](https://github.com/Real3rr0r303YT/aquashell-compositor/releases/download/v0.9.1/aquashell-tiktok-promo.mp4)

## Contents

- [Features](#features)
- [Requirements](#requirements)
- [Download and install](#download-and-install)
- [Build from source](#build-from-source)
- [Safe first run](#safe-first-run)
- [Emergency restore](#emergency-restore)
- [Configuration](#configuration)
- [Hotkeys](#hotkeys)
- [Command line](#command-line)
- [Architecture](#architecture)
- [FAQ](#faq)
- [Contributing](#contributing)
- [License](#license)
- [Support](#support)

## Features

### Top bar and Control Center

- A glass menu bar in the style of macOS Tahoe.
- **AquaShell menu:** About AquaShell, AquaShell Settings…, Setup Wizard…, Applications Finder, wallpaper
  pickers, Sleep, Restart…, Shut Down…, Lock Screen, Log Out…, Restart AquaShell, Support, Quit AquaShell and
  Uninstall AquaShell… (installer version).
- **Power actions** ask first, like macOS: a glass card counts down from 60 seconds and then restarts, shuts down
  or logs out. AquaShell enables `SeShutdownPrivilege` for the call (`ExitWindowsEx`) and restores the taskbar
  and Start menu before Windows goes down.
- The focused app's name in bold, followed by File, Edit, View, Window and Help menus that send the app's real
  keyboard shortcuts.
- On the right: Wi-Fi (SSID, network list, on/off), Bluetooth (radio, devices), volume, battery, Spotlight,
  Control Center and a clock such as `Tue Dec 1  10:02 PM`.
- Modules can be reordered or removed with `modules_left` and `modules_right`.
- **Control Center:** glass tiles for Wi-Fi, Bluetooth, Glass Blur, Game Mode and Appearance (Auto / Light /
  Dark / Clear), plus brightness and volume sliders.

### Game Mode

- Turns on by itself while a fullscreen game is in the foreground (`[gaming] auto_enable = true`), or by hand
  from the Control Center tile, *Settings → Gaming* or `aquashellctl gaming on|off|toggle|status`.
- A game is a window that covers its whole monitor and is not part of the desktop, a browser or a video player.
- While it is on:
  - the top bar and the dock hide while the game is in front;
  - the game runs at high priority (`HIGH_PRIORITY_CLASS`), and its previous priority comes back on Alt+Tab or
    when Game Mode ends;
  - Wi-Fi and Bluetooth polling and wallpaper color sampling pause, and the hidden bars stop redrawing;
  - the Start menu replacement (`intercept_start_menu`) pauses, so the Windows key behaves as in the game.
- A short glass pill, *Game Mode On*, confirms the switch. It is skipped over exclusive Direct3D fullscreen,
  where any window on top could make the game minimize.

### Dock

- A floating glass capsule at the bottom, top, left or right edge of the screen.
- Smooth magnification, running indicators, recent apps and optional auto-hide.
- Maximized windows end above the dock, as on macOS: its screen space is reserved while it is shown
  (*Settings → Dock & Top Bar → Keep maximized windows above the Dock*, `[dock] reserve_space`). With auto-hide
  on, windows use the full height.
- Recycle Bin at the end of the dock, showing whether it is empty or full; empty it from its menu.
- Right-click an app: Keep in Dock, Remove from Dock, New Window, Quit.
- **AquaShell icons** (`[icons] builtin_set`, on by default): original squircle artwork with depth gradients,
  a light edge and soft shadows for Windows' own apps: File Explorer, the browser (Edge, Chrome, Firefox, Brave,
  Opera, Vivaldi), Terminal / PowerShell / Command Prompt, Settings, Media Player, Photos, Mail and Outlook,
  Notepad and Sticky Notes, Calculator, Microsoft Store and the Recycle Bin (empty and full). They are drawn as
  vectors at the exact size, so they stay sharp from 100 % to 200 % scaling. Apps are recognized by their
  program, Store ID or Start menu name in English and German (*File Explorer* / *Datei-Explorer*, *Command
  Prompt* / *Eingabeaufforderung*, *Windows PowerShell*, *Settings* / *Einstellungen*, *Calculator* /
  *Rechner*, ...). Other apps keep their own icons, optionally on squircle plates (`plates = true`).
- **Your own icons:** PNG files in `%APPDATA%\AquaShell\icons` (*Settings → Appearance → Open Icon Folder…*)
  replace the artwork of the matching app: `finder.png`, `safari.png`, `terminal.png`, `settings.png`,
  `music.png`, `photos.png`, `mail.png`, `notes.png`, `calculator.png`, `app-store.png`, `trash.png`,
  `trash-full.png`. They are scaled with high-quality bicubic filtering; square images of 256 px or more look
  best. AquaShell does not ship Apple's icons: they are Apple's artwork and cannot be redistributed.

### AquaShell Settings

- *AquaShell Settings…* in the AquaShell menu (or `aquashellctl settings`, `aquashell --settings`) opens a
  System Settings style window. Every change is written to `aquashell.toml` and applied at once.
- **General:** language, mode (overlay or replace Explorer), start at sign-in (per-user `Run` key), hide the
  taskbar, login screen at sign-in, Setup Wizard, and the creator and support links.
- **Lock Screen:** unlock mode (*Hello & Password*, *Auto / PIN*, *PIN / Click*), open Windows Hello
  automatically, ask for the password at sign-in and when locked, *Set PIN…* / *Change PIN…* and *Remove PIN*.
- **Appearance & Wallpaper:** Auto / Light / Dark / Clear, glass blur, reduced transparency, icon style
  (Standard / Clear / Tinted / Dark), AquaShell icons, squircle plates, *Choose Image…* and *Wallpaper Engine
  Scene…*.
- **Dock & Top Bar:** dock position, icon size, magnification, spacing and corner radius sliders, auto-hide,
  top bar modules, Windows key → Applications Finder, *Reset to Defaults* (the old file is kept as
  `aquashell.toml.bak`) and *Open TOML*.

### Lock screen

- `aquashell --lock` or `aquashellctl lock` shows a full-screen lock screen on every monitor: the blurred
  wallpaper, a large clock and date, your avatar and account name, a password field, Sleep / Restart / Shut Down
  and the creator credit.
- **Login screen at sign-in:** with `mode = "replace_shell"` and `show_login_screen_on_boot = true` (the
  default), the lock screen is the first thing AquaShell shows when Windows starts it at sign-in, before the
  dock, the top bar and the desktop. The dock and the top bar stay hidden until it is unlocked. Windows has
  already checked your password, PIN or Windows Hello at that point, so a click or Enter unlocks it; set
  `require_password_on_boot = true` to ask for the password there too.
- **Unlock modes** (`[lockscreen] unlock_mode`, or *Settings → Lock Screen*):

  | Mode | At sign-in | When locked later |
  | --- | --- | --- |
  | `windows_hello_and_password` (default) | Click, or the Windows password with `require_password_on_boot = true` | Windows password or Windows Hello (`require_password_on_lock`) |
  | `auto_or_pin` | Click | AquaShell PIN; the Windows password while no PIN is set |
  | `pin_or_click` | AquaShell PIN; click while no PIN is set | AquaShell PIN; click while no PIN is set |
- **Password check:** on a worker thread with `LogonUserW`, in up to two forms so a typo costs at most two
  attempts against the account lockout policy: the local account name on this PC, then, after "wrong user name
  or password", the Microsoft account (`MicrosoftAccount\name@example.com`) or the work account's user
  principal name. If Windows accepts the password but refuses the interactive logon type, it is checked again
  as an unlock and as a network logon. The Win32 error codes are logged, the password never is, and it is
  wiped from memory after every attempt. Enter, Ctrl+Enter and pasted line breaks never become part of the
  password, and a hint shows while Caps Lock is on.
- **Sign in with Windows Hello:** opens the native Windows security dialog for your account
  (`CredUIPromptForWindowsCredentialsW`), with the sign-in options Windows offers for it: PIN, fingerprint, face
  or password. The credential it returns is checked by the Local Security Authority (`LsaLogonUser`), and the
  logon must belong to the signed-in user; a password credential falls back to the `LogonUserW` check above.
  While the dialog is open the lock screen stops pulling itself to the front. With
  `hello_auto_prompt = true` the dialog opens as soon as the lock screen appears. On PCs that only allow Windows
  Hello sign-in for Microsoft accounts the button is highlighted.
- **Use Windows Lock Screen:** locks Windows (`LockWorkStation`). After you unlock Windows with your PIN,
  Hello or password, you are back on your desktop: the AquaShell lock screen unlocks too
  (`WTS_SESSION_UNLOCK`). Use it whenever Windows Hello in the dialog does not work on your PC.
- **AquaShell PIN:** an optional passcode of 4 to 32 characters that only unlocks the AquaShell screen and is
  separate from your Windows PIN. *Settings → Lock Screen → Set PIN…* asks for it twice on the lock screen.
  Only a salted PBKDF2-HMAC-SHA256 hash (200,000 iterations, `BCryptDeriveKeyPBKDF2`) is stored in
  `[lockscreen] pin_hash`. After 5 wrong PINs the lock screen waits 30 seconds; Windows Hello and the Windows
  lock screen stay available. `aquashellctl lock-pin clear` removes the PIN.
- It is a privacy screen in front of your desktop, not a replacement for the Windows lock: Ctrl+Alt+Del still
  reaches Windows, and *Lock Screen* / Win+L keep using the real Windows lock.

### Applications Finder

- A Launchpad-style, paged grid of all installed apps: desktop programs (from their `.lnk` shortcuts) and
  Store (UWP) apps, with their real icons.
- Live search and full keyboard control.
- Opens instead of the Start menu out of the box (`intercept_start_menu = true`), nothing to switch on. Only a
  lone press of the Windows key is replaced; Win+L, Win+Tab and UAC prompts are untouched, and nothing in
  Windows is modified. <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd> brings the native Start menu back.

### Taskbar

- Optionally hidden on all monitors (`hide_taskbar = true`) without stopping `explorer.exe`.
- The work area is adjusted so maximized windows don't cover the bar or the dock.
- Always restored on quit, crash or kill, by a watchdog process and a panic handler.

### Setup, languages and modes

- A setup wizard opens on the first start (and from *Setup Wizard…* in the AquaShell menu, `aquashell --setup`
  or `aquashellctl setup`). Step one picks the UI language: English or Deutsch. Menus, panels, the Control
  Center and the About card switch at once. The repository and documentation stay in English.
- Step two picks the mode:
  - **Overlay** (`mode = "overlay"`, recommended): Explorer keeps running. AquaShell hides the taskbar and shows
    the top bar, dock and Applications Finder. Quitting restores everything immediately.
  - **Replace Windows Explorer** (`mode = "replace_shell"`): AquaShell becomes this user's shell from the next
    sign-in. Only `HKCU\Software\Microsoft\Windows NT\CurrentVersion\Winlogon\Shell` is written, never
    `HKLM`, so other accounts keep Explorer. Undo it with *Restore Windows Explorer* (Start menu or AquaShell
    menu), `aquashellctl shell restore-explorer` or `aquashell --restore-explorer`. The last two also work from
    Task Manager (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Esc</kbd> → *Run new task*) and without a running AquaShell.
- The registered value is always the installed `%LocalAppData%\Programs\AquaShell\aquashell.exe` (quoted), never a
  build folder; on start AquaShell repairs a value that points at a missing or temporary copy.
- Without Explorer, AquaShell also owns the desktop: it draws the Windows wallpaper on every monitor and offers a
  desktop menu on right-click (New Folder, Change Wallpaper…, AquaShell Settings…, Applications Finder, Open
  Terminal, Open File Explorer, Lock Screen, Restart…, Shut Down…). Wallpaper Engine renders into Explorer's
  desktop, so in this mode the static wallpaper is shown.
- The desktop is registered as the session's shell window (class `Progman`) next to an invisible
  `Shell_TrayWnd` stand-in. Opening File Explorer or a folder therefore opens a folder window instead of
  bringing back Explorer's taskbar and desktop.
- At sign-in AquaShell does what Explorer would: it tells Windows the shell is ready and starts your startup
  apps (the `Run` keys and Startup folders), skipping what Task Manager's *Startup apps* page turned off.
- **Starting apps without Explorer.** The dock, the Applications Finder, the launcher, the desktop menu and
  `aquashellctl open` use one launch pipeline:
  - `.exe` programs start with `CreateProcessW`.
  - `.lnk` shortcuts are resolved with `IShellLinkW` (target, arguments, working directory) and the target is
    started directly.
  - Packaged apps (MSIX, Microsoft Store; for example Claude, Paint, Notepad, Terminal) are activated with
    `IApplicationActivationManager` from their AppUserModelID.
  - Documents, folders, URLs and everything that fails above go to `ShellExecuteExW`, without blocking error
    dialogs.
  - Pure UWP apps (Calculator, Microsoft Store, Windows Settings, `ms-settings:` links) are hosted by Windows
    inside Explorer. The first time you open one, AquaShell starts `explorer.exe` in the background as their
    host, keeps its taskbar hidden and then opens the app. From then on Explorer's desktop replaces AquaShell's
    drawn one for the rest of the session.
- **Anti-brick safety net** for shell mode:
  - <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>E</kbd> makes Explorer your shell again, starts it
    and quits AquaShell.
  - `aquashell --restore-explorer` and the Start menu entry *Restore Windows Explorer*.
  - A watchdog process: if AquaShell crashes or is killed while it is your shell (and Windows is not shutting
    down), it removes the `HKCU` Shell value and starts `explorer.exe`.

### Wallpaper

- Pick a static image (`.png`, `.jpg`, `.jpeg`, `.bmp`, `.webp`) or a Wallpaper Engine scene from the AquaShell menu ("Choose Wallpaper Image…", "Choose Wallpaper Engine Scene…"), from the Wallpaper tile in the Control Center, or with `aquashellctl wallpaper`.
- Images are set through Windows (`SPI_SETDESKWALLPAPER` with `SPIF_UPDATEINIFILE | SPIF_SENDCHANGE`), so they stay after a restart, even without AquaShell. The path is saved in `[wallpaper]` and re-applied on start (`apply_on_start`).
- Wallpaper Engine scenes are opened with Wallpaper Engine's own command line (`wallpaper64.exe -control openWallpaper -file <project.json>`). The executable is found automatically in your Steam libraries. Wallpaper Engine keeps rendering into its `WorkerW` layer behind the desktop icons; AquaShell's bar, dock and overlays sit above it without touching it, and the blur shows the live scene.
- The glass tint follows the wallpaper's average color and gets denser when the wallpaper would hurt text contrast (`adapt_glass`). Explicit `tint_*` colors always win.

### Liquid Glass

- Acrylic blur, specular edges, soft shadows and large corner radii on every AquaShell surface.
- Appearance `auto`, `light`, `dark` or `clear`; `glass_blur`; `reduced_transparency` for solid surfaces.
- Icon styles `standard`, `clear`, `tinted` and `dark`.
- Presets: `tahoe`, `graphite`, `midnight`, `aqua`, `nord`, `sunset`.

### Ricing

- One documented TOML file, reloaded live on save or with `aquashellctl reload`.
- Gaps, margins, radii, colors, tints and animation easing.
- Window rules (`[[rules]]`) by app, class or title: center, snap, fill, float or ignore.
- Free key bindings (`[[bind]]`): any AquaShell command, a program (`exec`) or a file, folder or URL (`open`).

### Native and small

AquaShell is written in Rust against the Win32 API. There is no Electron and no WebView.

| | |
| --- | --- |
| `aquashell.exe` | ≈ 2.3 MB (v0.9 release build) |
| `aquashellctl.exe` | ≈ 0.4 MB (v0.9 release build) |
| Memory | ≈ 63 MB working set (≈ 28 MB private) with the Applications Finder open, plus a ≈ 9 MB watchdog process (measured with v0.3 on Windows 11, 1920×1080) |

## Requirements

- Windows 10 version 1903 (build 18362) or later, 64-bit, or Windows 11.
- Some window effects (rounded corners and the accent border on app windows) need Windows 11.
- No administrator rights.

To build from source:

- [Rust](https://rustup.rs/) stable, 1.81 or newer.
- The MSVC toolchain is recommended: install the
  [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with the
  *Desktop development with C++* workload, then run `rustup default stable-x86_64-pc-windows-msvc`.

## Download and install

1. Download [`aquashell-setup.exe`](https://github.com/Real3rr0r303YT/aquashell-compositor/releases/latest/download/aquashell-setup.exe) from the [latest release](https://github.com/Real3rr0r303YT/aquashell-compositor/releases/latest).
   The binaries are not code-signed yet; if SmartScreen warns you, choose *More info* → *Run anyway*.
2. Run it. It installs for your account only, without administrator rights:
   - `aquashell.exe`, `aquashellctl.exe` and `config\aquashell.toml` go to `%LocalAppData%\Programs\AquaShell\`.
   - That folder is added to your user `PATH`, so `aquashellctl` works in any new terminal.
   - Start menu entries *AquaShell*, *AquaShell Settings*, *Restore Windows Explorer* and *AquaShell Setup Wizard* are created, so
     pressing the Windows key and typing "AquaShell" finds it.
3. Start AquaShell and follow the setup: language, then overlay or shell mode.

Uninstall from the AquaShell menu (*Uninstall AquaShell…*) or *Settings → Apps*. The uninstaller asks first, then quits AquaShell, restores the taskbar and removes the
per-user `Shell` value, then removes the files and the `PATH` entry. Your settings in `%APPDATA%\AquaShell` are
kept. Prefer no installer? `aquashell-windows-x64.zip` in the same release has the same files.

Releases are built by [`.github/workflows/release.yml`](.github/workflows/release.yml) for every `v*` tag, with
the Inno Setup script [`installer/aquashell.iss`](installer/aquashell.iss).

## Build from source

```powershell
git clone https://github.com/Real3rr0r303YT/aquashell-compositor.git
cd aquashell-compositor
cargo build --release
.\target\release\aquashell.exe
```

The build produces two programs in `target\release\`:

| File | Purpose |
| --- | --- |
| `aquashell.exe` | The shell: top bar, dock, Finder, launcher, Control Center and window management. |
| `aquashellctl.exe` | Command-line controller for a running `aquashell.exe`. |

On first start AquaShell writes its configuration to `%APPDATA%\AquaShell\aquashell.toml` (a copy of
[`config/aquashell.toml`](config/aquashell.toml)). The log is at `%LOCALAPPDATA%\AquaShell\aquashell.log`.

`aquashell.exe` accepts these options:

```text
aquashell [--config <FILE>] [--setup] [--settings] [--lock] [--restore-taskbar] [--restore-explorer] [--help] [--version] [--about]
```

To start AquaShell with Windows, put a shortcut to `aquashell.exe` into `shell:startup`.

## Safe first run

1. Start AquaShell with the default configuration. The taskbar is left untouched (`hide_taskbar = false`);
   the Windows key opens the Applications Finder (`intercept_start_menu = true`). Press
   <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd> any time for the native Start menu.
2. Try the top bar, dock, Finder and hotkeys.
3. Quit with <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>Q</kbd>, *Quit* in the AquaShell menu or
   `aquashellctl quit`.
4. Enable `hide_taskbar = true`, save, and check that everything works.

For complete isolation you can also test in Windows Sandbox or a virtual machine.

## Emergency restore

The taskbar, work area and Start menu are restored automatically when AquaShell quits, crashes or is killed.
If something still looks wrong:

| Method | What to do |
| --- | --- |
| Hotkey | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>Backspace</kbd> |
| Explorer as shell again (hotkey) | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>E</kbd> |
| CLI | `aquashellctl emergency-restore` |
| Without a running AquaShell | `aquashell --restore-taskbar` |
| Explorer as shell again | Start menu → *Restore Windows Explorer*, `aquashellctl shell restore-explorer` or `aquashell --restore-explorer` (also from Task Manager → *Run new task*) |
| Native Start menu only | `aquashellctl start-menu-native` or <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd> |
| Last resort | Task Manager → *Windows Explorer* → *Restart* |

## Configuration

Everything lives in `%APPDATA%\AquaShell\aquashell.toml`. Save the file and AquaShell reloads it within a
second (or run `aquashellctl reload`). An invalid file is rejected as a whole: the last working configuration
stays active and the top bar shows what is wrong.

Colors are `"#RRGGBB"` or `"#RRGGBBAA"`. Sizes are logical pixels (DPI-scaled). A radius of `-1` means
automatic. The tables below list every key with its default; the commented reference is
[`config/aquashell.toml`](config/aquashell.toml).

### `[general]`

| Key | Default | Description |
| --- | --- | --- |
| `language` | `"en"` | UI language: `"en"` (English) or `"de"` (Deutsch). |
| `mode` | `"overlay"` | `"overlay"` keeps Explorer; `"replace_shell"` makes AquaShell this user's shell (HKCU only) from the next sign-in. |
| `setup_done` | `false` | The setup wizard opens on start while this is `false`. |
| `show_login_screen_on_boot` | `true` | With `mode = "replace_shell"`: show the login screen first when AquaShell starts at sign-in. Replaces `lock_on_start` from 0.5, which is now ignored. |
| `require_password_on_boot` | `false` | Ask for the password on that login screen. By default a click or Enter unlocks it, because Windows has just signed you in. |
| `require_password_on_lock` | `true` | Ask for the password when the lock screen is opened later (`aquashellctl lock`, `aquashell --lock`). With `false` a click unlocks it. |

`require_password_on_boot` and `require_password_on_lock` apply to `unlock_mode = "windows_hello_and_password"`.
| `hide_taskbar` | `false` | Hide the native taskbar while AquaShell runs. Always restored on exit, crash or kill. |
| `intercept_start_menu` | `true` | A lone press of the Windows key opens the Applications Finder instead of Start. |
| `intercept_ctrl_esc` | `true` | Also replace Ctrl+Esc (the other Start menu shortcut). |
| `show_support_link` | `true` | Show "Support on Buy Me a Coffee" in the AquaShell menu and About card. |
| `log_level` | `"info"` | `"error"`, `"warn"`, `"info"`, `"debug"` or `"trace"`. |

### `[lockscreen]`

| Key | Default | Description |
| --- | --- | --- |
| `unlock_mode` | `"windows_hello_and_password"` | `"windows_hello_and_password"`, `"auto_or_pin"` or `"pin_or_click"`; see [Lock screen](#lock-screen). |
| `hello_auto_prompt` | `false` | Open the Windows Hello dialog as soon as the lock screen appears. |
| `pin_hash` | `""` | The AquaShell PIN as a salted hash (`pbkdf2-sha256$iterations$salt$hash`). Set it in *Settings → Lock Screen*; never write a PIN here. |

### `[gaming]`

| Key | Default | Description |
| --- | --- | --- |
| `auto_enable` | `true` | Turn Game Mode on while a fullscreen game is in the foreground. |
| `boost_priority` | `true` | Run the game in front at high priority; restored on Alt+Tab and when Game Mode ends. |
| `hide_bars` | `true` | Hide the top bar and the dock while a fullscreen game is in front. |
| `show_pill` | `true` | Show the *Game Mode On* / *Game Mode Off* pill when Game Mode switches. |

### `[appearance]`

| Key | Default | Description |
| --- | --- | --- |
| `mode` | `"auto"` | `"auto"` follows Windows; or `"light"`, `"dark"`, `"clear"` (very transparent glass). |
| `preset` | `"none"` | `"none"`, `"tahoe"`, `"graphite"`, `"midnight"`, `"aqua"`, `"nord"` or `"sunset"`. Fills in accent and tints you have not set. |
| `glass_blur` | `true` | `true` / `"strong"` (acrylic), `"light"` (soft blur) or `false` / `"off"`. |
| `reduced_transparency` | `false` | Solid, opaque surfaces for accessibility or slower GPUs. |
| `specular` | `true` | Bright specular light edges on glass surfaces. |
| `corner_radius` | `16` | Default corner radius of all glass surfaces. |
| `accent` | `"#0A84FF"` | Accent color for selections, highlights and the active window border. |
| `font` | `""` | Font family. Empty = Segoe UI Variable Text (Windows 11) / Segoe UI (Windows 10). |
| `tint_light`, `tint_dark`, `tint_clear` | `""` | Optional glass tints per mode (`"#RRGGBBAA"`); empty = built-in defaults. |
| `text_color` | `""` | Optional text color override (`"#RRGGBB"`). |
| `icon_style` | `"standard"` | Shortcut for `[icons] style`. |

### `[icons]`

| Key | Default | Description |
| --- | --- | --- |
| `style` | `"standard"` | `"standard"`, `"clear"` (frosted), `"tinted"` (accent-colored) or `"dark"`. |
| `plates` | `false` | Uniform rounded "squircle" plates behind every icon. |
| `builtin_set` | `true` | AquaShell's own squircle icons for Windows' built-in apps, the common browsers and the Recycle Bin. |
| `custom_dir` | `""` | Folder with your own PNG icons for these apps (`finder.png`, `safari.png`, `terminal.png`, ...). Empty: `%APPDATA%\AquaShell\icons`. |

### `[wallpaper]`

| Key | Default | Description |
| --- | --- | --- |
| `mode` | `"windows"` | `"windows"` keeps the current Windows / Wallpaper Engine wallpaper, `"image"` uses `image_path`, `"wallpaper_engine"` opens `wallpaper_engine_project`. |
| `image_path` | `""` | `.png`, `.jpg`, `.jpeg`, `.bmp` or `.webp`. Use single quotes (`'C:\Pictures\a.png'`) or double backslashes. |
| `fit` | `"fill"` | `"fill"`, `"fit"`, `"stretch"`, `"center"` or `"span"` (across monitors). |
| `wallpaper_engine_exe` | `""` | Path to `wallpaper64.exe` / `wallpaper32.exe`. Empty = auto-detect in Steam libraries. |
| `wallpaper_engine_project` | `""` | A `project.json`, a project folder, or a workshop id from `steamapps\workshop\content\431960`. |
| `apply_on_start` | `true` | Re-apply the image or scene when AquaShell starts. |
| `adapt_glass` | `true` | Tint the glass from the wallpaper's colors and keep text readable. |

```powershell
aquashellctl wallpaper set "C:\Users\me\Pictures\wallpaper.png"
aquashellctl wallpaper engine 2236305858
aquashellctl wallpaper status
aquashellctl wallpaper clear
```

### `[topbar]`

| Key | Default | Description |
| --- | --- | --- |
| `enabled` | `true` | Show the top bar. |
| `position` | `"top"` | `"top"` or `"bottom"`. |
| `height` | `30` | Bar height. |
| `margin` | `0` | Gap around the bar. Greater than 0 turns it into a floating glass pill. |
| `radius` | `-1` | Corner radius (automatic: pill when floating, square when docked). |
| `opacity` | `1.0` | Strength of the glass tint, 0.3 to 1.0. |
| `clock_format` | `"%a %b %-d  %-I:%M %p"` | strftime-style: `%a %A %b %B %d %e %m %y %Y %H %I %M %S %p`; `-` removes leading zeros. |
| `show_battery` | `true` | Show the battery. |
| `show_window_title` | `true` | Show the focused window title. |
| `show_app_menus` | `true` | File, Edit, View, Window and Help menus next to the app name. |
| `modules_left` | `["menu", "app", "appmenu"]` | Available: `menu`, `app`, `appmenu`, `title`, `status`. |
| `modules_right` | `["wifi", "bluetooth", "volume", "battery", "spotlight", "controlcenter", "clock"]` | Available: `wifi`, `bluetooth`, `volume`, `battery`, `spotlight`, `controlcenter`, `clock`, `status`. |
| `status_interval_s` | `5` | Seconds between Wi-Fi, Bluetooth and volume refreshes (done in the background). |

### `[dock]`

| Key | Default | Description |
| --- | --- | --- |
| `enabled` | `true` | Show the dock. |
| `position` | `"bottom"` | `"bottom"`, `"top"`, `"left"` or `"right"`. |
| `icon_size` | `48` | Icon size. |
| `magnification` | `true` | Hover magnification. |
| `magnification_scale` | `1.6` | Zoom factor, 1.0 to 2.5. |
| `auto_hide` | `false` | Hide the dock until the pointer touches the screen edge. |
| `auto_hide_delay_ms` | `300` | Delay before the dock hides. |
| `spacing` | `6` | Space between icons. |
| `padding` | `9` | Inner padding of the shelf. |
| `corner_radius` | `-1` | Corner radius of the shelf. |
| `floating_margin` | `8` | Distance from the screen edge. |
| `show_running_indicators` | `true` | Dots under running apps; running apps that are not pinned are shown too. |
| `show_recents` | `true` | Recently used apps after the separator. |
| `recents_count` | `3` | Number of recent apps. |
| `show_trash` | `true` | Recycle Bin at the end of the dock (right-click to empty it). |
| `reserve_space` | `true` | Reserve the dock's screen space so maximized windows end above it. Ignored while `auto_hide` is on. |

Pinned apps are a list of `[[dock.pinned_apps]]` tables. `path` may be a full path, an executable on `PATH`,
a shortcut (`.lnk`) or a URI such as `ms-settings:`; `args` and `icon` are optional. *Keep in Dock* and
*Remove from Dock* edit this list.

```toml
[[dock.pinned_apps]]
name = "Terminal"
path = "wt.exe"

[[dock.pinned_apps]]
name = "Settings"
path = "ms-settings:"
```

### `[finder]`

| Key | Default | Description |
| --- | --- | --- |
| `icon_size` | `72` | Icon size. |
| `columns` | `0` | Columns (0 = as many as fit). |
| `spacing` | `26` | Space between icons. |
| `width`, `height` | `0.82` | Size relative to the screen, 0.3 to 1.0. |
| `radius` | `-1` | Corner radius. |
| `show_labels` | `true` | App names under the icons. |
| `paging` | `true` | Page-wise navigation like Launchpad (`false` = continuous scrolling). |

### `[launcher]`

| Key | Default | Description |
| --- | --- | --- |
| `width` | `640` | Width of the Spotlight-style launcher. |
| `max_results` | `8` | Maximum number of results. |
| `radius` | `-1` | Corner radius. |

### `[windows]`

| Key | Default | Description |
| --- | --- | --- |
| `corner_preference` | `"round"` | Rounded corners for app windows (Windows 11): `"default"`, `"round"`, `"small"`, `"none"`. |
| `active_border_color` | `""` | Colored border on the focused window (Windows 11). Empty = off. |
| `gap` | `8` | Gap in pixels around snapped and filled windows. |
| `restore_width`, `restore_height` | `0.6`, `0.7` | Size used by *restore*, relative to the work area. |

### `[animations]`

| Key | Default | Description |
| --- | --- | --- |
| `enabled` | `true` | Enable animations. |
| `duration_ms` | `180` | Window move and resize animations. |
| `easing` | `"ease-out"` | `"ease-out"`, `"ease-in-out"`, `"linear"` or `"spring"` (slight overshoot). |
| `overlay_ms` | `160` | Open animation of the Finder, launcher, menus and About card. |

### `[keybindings]`

See [Hotkeys](#hotkeys). Modifiers: `ctrl`, `alt`, `shift`, `win`. Keys: `a`-`z`, `0`-`9`, `f1`-`f24`, `left`,
`right`, `up`, `down`, `space`, `enter`, `backspace`, `tab`, `escape`, `home`, `end`, `pageup`, `pagedown`,
`insert`, `delete`. Set a binding to `""` to disable it.

### `[[bind]]`: free key bindings

Like `bindsym` in i3 or sway. `action` is any `aquashellctl` command, `"exec"` (start a program, `arg` = command
line) or `"open"` (open a file, folder or URL, `arg` = target).

```toml
[[bind]]
keys = "ctrl+alt+1"
action = "exec"
arg = "wt.exe"

[[bind]]
keys = "ctrl+alt+2"
action = "open"
arg = "shell:Downloads"

[[bind]]
keys = "ctrl+alt+i"
action = "about"
```

### `[[rules]]`: window rules

Like `windowrule` in Hyprland. Match by `app` (executable), `class` and/or `title` with case-insensitive globs
(`*` and `?`). The first matching rule wins, and its action runs once when a matching window appears.

- `action`: `"ignore"`, `"center"`, `"snap-left"`, `"snap-right"`, `"fill"`, `"restore"` or `"float"`
- `corners`: `"default"`, `"round"`, `"small"` or `"none"` (Windows 11)

```toml
[[rules]]
app = "*calc*"
action = "center"

[[rules]]
title = "*Picture-in-Picture*"
action = "float"
corners = "small"
```

### `[ignore]`

Extra windows AquaShell must never touch. System-critical windows (Start, Task Manager, UAC prompts, the
desktop and others) are always ignored anyway.

| Key | Default | Description |
| --- | --- | --- |
| `classes` | `[]` | Window classes. |
| `processes` | `[]` | Process names. |
| `titles` | `[]` | Case-insensitive substrings of window titles. |

## Hotkeys

Defaults from `[keybindings]`. Each one can be changed or disabled.

| Key | Hotkey | Action |
| --- | --- | --- |
| `launcher` | <kbd>Alt</kbd>+<kbd>Space</kbd> | Spotlight-style quick launcher |
| `finder` | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>A</kbd> | Applications Finder |
| `control_center` | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>O</kbd> | Control Center |
| `center` | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>C</kbd> | Center the focused window |
| `snap_left` | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>←</kbd> | Snap to the left half |
| `snap_right` | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>→</kbd> | Snap to the right half |
| `fill` | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Enter</kbd> | Fill the work area |
| `restore` | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Backspace</kbd> | Restore to a centered default size |
| `minimize` | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>M</kbd> | Minimize |
| `toggle_dock` | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>D</kbd> | Show or hide the dock |
| `toggle_topbar` | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>T</kbd> | Show or hide the top bar |
| `toggle_start_menu` | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd> | Switch between the Finder and the native Start menu |
| `reload_config` | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>R</kbd> | Reload the configuration |
| `safe_exit` | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>Q</kbd> | Quit and restore everything |
| `emergency_restore` | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>Backspace</kbd> | Bring back taskbar, work area and Start menu now |
| `restore_explorer` | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>E</kbd> | Make Explorer your shell again (HKCU), start it and quit AquaShell |

While the lock screen is shown, only `safe_exit`, `emergency_restore` and `restore_explorer` are active.

<kbd>Alt</kbd>+<kbd>Space</kbd> replaces the window system menu shortcut while AquaShell runs (like PowerToys
Run). Set `launcher = ""` or choose another key if you need it.

## Command line

```text
aquashellctl <COMMAND>
aquashellctl --help | --version | --about
```

| Command | Description |
| --- | --- |
| `ping` | Check whether the daemon is running |
| `version` | Print the daemon version |
| `list` | List all managed windows |
| `focused` | Show details about the focused window |
| `center` | Center the focused window |
| `snap-left` | Snap the focused window to the left half |
| `snap-right` | Snap the focused window to the right half |
| `fill` | Fill the work area with the focused window |
| `restore` | Restore the focused window to a centered default size |
| `minimize` | Minimize the focused window |
| `close` | Politely ask the focused window to close |
| `launcher` | Toggle the quick launcher |
| `finder` | Toggle the Applications Finder |
| `about` | Show the About AquaShell card |
| `toggle-dock` | Show or hide the dock |
| `toggle-topbar` | Show or hide the top bar |
| `reload` | Reload aquashell.toml |
| `restore-taskbar` | Show the native Windows taskbar again |
| `start-menu` | Show whether the Start menu is intercepted |
| `start-menu-native` | Use the native Windows Start menu again |
| `start-menu-intercept` | Open the Finder instead of the Start menu |
| `control-center` | Toggle the Control Center |
| `wifi` | Show the Wi-Fi status |
| `bluetooth` | Show the Bluetooth status |
| `emergency-restore` | Restore taskbar, work area and Start menu now |
| `wallpaper` | wallpaper set <image> \| engine <project.json or id> \| clear \| status |
| `setup` | Open the setup wizard (language and mode) |
| `shell` | shell status \| replace \| restore-explorer (per-user, HKCU only; works without a running AquaShell) |
| `settings` | Open the AquaShell Settings window |
| `lock` | Show the AquaShell lock screen |
| `power` | power restart \| shutdown \| logout (asks first, 60 s countdown) |
| `open` | open *program, shortcut, AppUserModelID, file or URL*: starts it through AquaShell's launch pipeline, also without Explorer |
| `gaming` | gaming on \| off \| toggle \| status: switch Game Mode or show its state |
| `lock-pin` | lock-pin status \| clear: show whether an AquaShell PIN is set, or remove it |
| `quit` | Exit AquaShell safely and restore the taskbar |

Window commands act on the focused window. When typed into a terminal, that is the terminal itself, so they
are most useful in scripts and `[[bind]]` entries.

The protocol is plain text over the local named pipe `\\.\pipe\aquashell`: one command per connection, and the
reply starts with `ok` or `error:`. Remote connections are rejected.

## Architecture

A Cargo workspace with three crates:

| Crate | Role |
| --- | --- |
| `crates/aquashell` | The shell (`aquashell.exe`). |
| `crates/aquashellctl` | The command-line client (`aquashellctl.exe`). |
| `crates/aquashell-ipc` | The shared named-pipe protocol and command table. |

Modules of `crates/aquashell/src`:

| Module | Responsibility |
| --- | --- |
| `main.rs` | Command-line flags, startup, single instance |
| `app.rs` | Core window, message loop, command dispatch, live reload, shutdown |
| `config.rs` | TOML schema, defaults, validation |
| `safety.rs` | Panic hook, console handler, watchdog process (taskbar restore, Explorer hand-back in shell mode), instance lock |
| `taskbar.rs` | Hiding and reliably restoring the native taskbar |
| `startmenu.rs` | Optional Start menu replacement (lone Win key) |
| `apps.rs` | Catalog of installed desktop and Store apps |
| `hotkeys.rs` | `[keybindings]` and `[[bind]]` via `RegisterHotKey` |
| `ipc.rs` | Named-pipe server for `aquashellctl` |
| `dwm.rs` | DWM attributes with Windows 10 fallbacks |
| `clock.rs` | Local time and strftime-style formatting |
| `logger.rs`, `os.rs` | Logging and small Win32 helpers |
| `sys/` | Wi-Fi, Bluetooth, audio and display status on worker threads |
| `wm/` | Window tracking, filters, rules, actions and animation |
| `ui/` | Top bar, dock, Finder, launcher, Control Center, Settings, lock screen, shell-mode desktop, power confirmation, popovers, About card, setup wizard, glass, icons and artwork, and the software renderer |

**Stack:** Rust with [`windows-sys`](https://crates.io/crates/windows-sys) for Win32, DWM and Shell APIs, and
`serde` + `toml` for the configuration.

## FAQ

**Is it safe?**
AquaShell uses documented, reversible Windows APIs and runs without administrator rights. System windows
(Start, Task Manager, UAC and credential prompts, the lock screen, the desktop) are always ignored. Calls into
other apps never block, and hung windows are skipped. If AquaShell crashes or is killed, a watchdog process
restores the taskbar.

**Does it modify Windows?**
Not permanently. Everything AquaShell changes while it runs (the hidden taskbar, the work area, window corners
and the Start menu shortcut) is temporary and undone when it exits. The original taskbar state is kept in a
marker file (`%LOCALAPPDATA%\AquaShell\taskbar.hidden`) so it can be restored even after a crash. No system
files are touched and Explorer is never stopped.

**How do I get my Start menu back?**
Quit AquaShell, run `aquashellctl start-menu-native`, press <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd>,
or set `intercept_start_menu = false`. The Start menu is only replaced while AquaShell runs; if the process
ends, Windows returns to the native Start menu immediately.

**My taskbar is missing.**
Press <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>Backspace</kbd> or run `aquashell --restore-taskbar`.
See [Emergency restore](#emergency-restore).

**A hotkey does nothing.**
Another program probably owns it. AquaShell notes this in the top bar and the log; choose a different
combination in `[keybindings]`.

**A window cannot be moved.**
It probably runs as administrator. Windows does not let normal programs control elevated windows.

## Contributing

Issues and pull requests are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md). Please keep code comments, UI
text and documentation in English, run `cargo fmt`, `cargo clippy --workspace` and `cargo test --workspace`
before submitting, and add the GPLv3 header to new source files. Every release updates this README and the
website (`docs/`) together with the code; CI checks it with `scripts/check-docs.ps1`.

## License

Copyright (C) 2026 Real3rr0r303YT

AquaShell Compositor is free software: you can redistribute it and/or modify it under the terms of the
GNU General Public License v3.0 as published by the Free Software Foundation, either version 3 of the License,
or (at your option) any later version. See [`LICENSE`](LICENSE) for the full text.

AquaShell is an independent project and is not affiliated with Apple or Microsoft.

## Support

AquaShell is free. [Made by 3rr0r303YT on TikTok](https://www.tiktok.com/@3rr0r303YT). If you would like to support its development:

[![Buy Me a Coffee](https://img.shields.io/badge/Buy%20Me%20a%20Coffee-3rr0r303YT-FFDD00?logo=buymeacoffee&logoColor=black)](https://buymeacoffee.com/3rr0r303YT)

The link also appears in the AquaShell menu and the About card. Turn it off with `show_support_link = false`.
