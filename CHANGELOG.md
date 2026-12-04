# Changelog

All notable changes to AquaShell Compositor. Versions follow [Semantic Versioning](https://semver.org/);
each release is published on the [Releases page](https://github.com/Real3rr0r303YT/aquashell-compositor/releases)
with `aquashell-setup.exe` and `aquashell-windows-x64.zip`.

## 0.9.4 - 2026-12-04

### Added

- *Uninstall AquaShell…* in the AquaShell menu (the logo at the top left) starts the uninstaller. It asks
  first, then quits AquaShell, puts the taskbar and Explorer back and removes the files; your settings are
  kept. The entry shows for the installer version; the ZIP version is removed by deleting its folder.
  *Quit AquaShell* stays right above it.

## 0.9.3 - 2026-12-04

### Changed

- **AquaShell replaces the Start menu out of the box.** A lone press of the Windows key opens the
  Applications Finder without switching anything on first (`[general] intercept_start_menu = true`).
  Config files that still contain the old default are updated on start; a value you set yourself is kept.
  The native Start menu is one press of <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd> away and
  comes back by itself when AquaShell exits.

## 0.9.2 - 2026-12-04

### Fixed

- **The dock covered the bottom of maximized windows.** File Explorer's status bar, the end of a Firefox page
  and other content behind the dock could not be reached. The dock now reserves its screen space by default
  (`[dock] reserve_space = true`), so maximized windows end above it, as on macOS. With auto-hide on,
  windows keep the full height. Config files that still contain the old default are updated on start;
  a value you set yourself is kept.

### Added

- *Settings → Dock & Top Bar → Keep maximized windows above the Dock* switches the reservation on and off.

## 0.9.1 - 2026-12-02

### Fixed

- **Windows icons instead of AquaShell's icons for several apps.** The built-in set matched apps only by a
  few program and Store IDs, so Start menu shortcuts with other names kept their Windows icon: *Command Prompt*
  / *Eingabeaufforderung*, *Windows PowerShell*, *Windows Media Player Legacy*, *Datei-Explorer*, and every
  browser except Edge. Apps are now also recognized by their English and German Start menu names, and Chrome,
  Firefox, Brave, Opera and Vivaldi use the browser icon.

### Added

- Your own icons for the built-in set: PNG files named `finder`, `safari`, `terminal`, `settings`, `music`,
  `photos`, `mail`, `notes`, `calculator`, `app-store`, `trash` or `trash-full` in `%APPDATA%\AquaShell\icons`
  (`[icons] custom_dir`) replace the artwork of that app. *Settings → Appearance → Open Icon Folder…*

## 0.9.0 - 2026-12-02

### Fixed

- **Windows Hello on the lock screen.** The old *Use PIN or Windows Hello* button only locked Windows. The new
  *Sign in with Windows Hello* button opens the native Windows security dialog for the signed-in account
  (`CredUIPromptForWindowsCredentialsW` with `CREDUIWIN_ENUMERATE_CURRENT_USER`): PIN, fingerprint, face or
  password, whatever Windows offers for the account. The returned credential is checked by the Local Security
  Authority (`LsaLogonUser`) and must belong to the signed-in user; a password credential falls back to the
  `LogonUserW` check. While the dialog is open the lock screen no longer pulls itself back to the front.

### Added

- *Use Windows Lock Screen*: locks Windows with `LockWorkStation`. After you unlock Windows you are back on the
  AquaShell desktop.
- `[lockscreen] hello_auto_prompt = false`: open the Windows Hello dialog as soon as the lock screen appears.
- `[lockscreen] unlock_mode`:
  - `"windows_hello_and_password"` (default): the Windows password or Windows Hello, as in 0.8;
    `require_password_on_boot` and `require_password_on_lock` apply.
  - `"auto_or_pin"`: one click at sign-in, the AquaShell PIN on later locks (the Windows password while no PIN
    is set).
  - `"pin_or_click"`: the AquaShell PIN, or one click while no PIN is set.
- **AquaShell PIN.** An optional passcode of 4 to 32 characters for the AquaShell screen, separate from the
  Windows PIN. It is chosen twice on the lock screen and stored only as a salted PBKDF2-HMAC-SHA256 hash
  (`[lockscreen] pin_hash`, 200,000 iterations, `BCryptDeriveKeyPBKDF2`). After 5 wrong PINs the screen waits
  30 seconds.
- *Settings → Lock Screen*: unlock mode, Windows Hello on open, the two password switches (moved from
  *General*), *Set PIN…* / *Change PIN…* and *Remove PIN*.
- `aquashellctl lock-pin status | clear`.

## 0.8.0 - 2026-12-02

### Fixed

- **The lock screen rejected the correct password.** It checked only the local account name with one
  `LogonUserW` call, which fails for many Microsoft accounts. The check now tries, at most twice per attempt so
  the account lockout policy is never hit by one typo:
  - the local account name (`GetUserNameW`) on this PC, or on its domain;
  - after "wrong user name or password" only: the Microsoft account (`MicrosoftAccount\name@example.com`) or the
    user principal name of a work or school account (`GetUserNameExW`).

  When Windows accepts the password but refuses the interactive logon type (1385) or reports an account
  restriction (1327), the same name is checked as an unlock and a network logon. Win32 error codes are written
  to the log; the password never is.
- Enter, Ctrl+Enter and pasted line breaks can no longer end up in the password.
- **Black desktop in shell mode.** Without Explorer, `PaintDesktop` draws only the background color for JPEG
  and PNG wallpapers. AquaShell now decodes the Windows wallpaper itself on a worker thread and draws it on
  every monitor, and reloads it when the wallpaper changes.

### Added

- **PIN and Windows Hello on the lock screen.** *Use PIN or Windows Hello* locks Windows; when Windows reports
  the session unlocked (`WTS_SESSION_UNLOCK`), the AquaShell lock screen unlocks as well. It is highlighted on
  PCs that only allow Windows Hello sign-in.
- `[general] require_password_on_boot = false`: at sign-in in shell mode, Windows has already checked the user,
  so a click or Enter unlocks the login screen. `require_password_on_lock = true` keeps the password for locks
  opened later. Both are switches in *Settings → General*.
- A *Caps Lock is on* hint under the password field.
- **Game Mode.** Turns on while a fullscreen game is in the foreground (`[gaming] auto_enable = true`) or by
  hand. It hides the top bar and the dock while the game is in front, runs the game at high priority (restored
  on Alt+Tab and when Game Mode ends), pauses Wi-Fi/Bluetooth polling, wallpaper sampling and the Start menu
  replacement, and shows a short *Game Mode On* glass pill.
  - Control Center tile, *Settings → Gaming*, `aquashellctl gaming on|off|toggle|status`.
  - `[gaming]` keys: `auto_enable`, `boost_priority`, `hide_bars`, `show_pill`.
- A two-tone Files icon (light and deep blue halves with a white folder) and a Terminal icon with a title strip
  and a `>_` prompt in the built-in icon set.
- `scripts/check-docs.ps1`, run by CI: the version in `Cargo.toml` must appear in the README, the website, the
  changelog and the installer script, and every screenshot they reference must exist.

### Unchanged safety net

<kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>E</kbd>, `aquashell --restore-explorer`, the Start menu
entry *Restore Windows Explorer* and the crash watchdog work as before. Only `HKCU` is written.

## 0.6.0 - 2026-12-02

### Fixed

- **Apps did not open in shell mode** (`mode = "replace_shell"`). Without Explorer, Store/MSIX apps such as
  Claude and some shortcuts failed, and a launch through `explorer.exe` brought back Explorer's taskbar and
  desktop. Every launch from the dock, the Applications Finder, the launcher, the desktop menu, hotkeys and
  `aquashellctl open` now goes through one pipeline:
  - `.exe` programs: `CreateProcessW`.
  - `.lnk` shortcuts: resolved with `IShellLinkW` (target, arguments, working directory), then started directly;
    advertised (MSI) and Store shortcuts go to the shell.
  - Packaged apps (MSIX, Store): `IApplicationActivationManager::ActivateApplication` on a worker thread.
  - Everything else, and every failed step: `ShellExecuteExW`, now without modal error dialogs.
  - Pure UWP apps (Calculator, Microsoft Store, Windows Settings, `ms-settings:`) need Explorer's app host. In
    shell mode the first such launch starts `explorer.exe` in the background with its taskbar hidden, then
    opens the app.
- **Explorer took over the session in shell mode.** The AquaShell desktop is now the registered shell window
  (`Progman`) with an invisible `Shell_TrayWnd` stand-in, so File Explorer and folder links open a window
  instead of starting Explorer's taskbar and desktop.
- **No AquaShell login screen after a restart.** In shell mode the login screen is now the first window
  AquaShell shows at sign-in, before the dock, top bar and desktop, and the dock and top bar stay hidden until
  it is unlocked.
- The per-user `Shell` value always names the installed `%LocalAppData%\Programs\AquaShell\aquashell.exe`
  (quoted). A value that points at a missing or temporary copy is repaired on start.

### Added

- `[general] show_login_screen_on_boot = true` (default): the login screen at sign-in in shell mode. Replaces
  `lock_on_start`, which the 0.5 template always set to `false` and which is now ignored.
- At sign-in in shell mode AquaShell signals that the shell is ready and starts the startup apps (`Run` keys and
  Startup folders), respecting Task Manager's *Startup apps* switches.
- `aquashellctl open <program | shortcut | AppUserModelID | file | URL>`.

### Unchanged safety net

<kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>E</kbd>, `aquashell --restore-explorer`, the Start menu
entry *Restore Windows Explorer* and the crash watchdog work as before. Only `HKCU` is written.

## 0.5.0 - 2026-12-02

### Added

- **AquaShell Settings**: a System Settings style window (*AquaShell Settings…* in the AquaShell menu,
  `aquashellctl settings`, `aquashell --settings`, Start menu). Pages:
  - **General:** language, mode, start at sign-in, hide the taskbar, lock screen on start, Setup Wizard, and the
    creator and support links.
  - **Appearance & Wallpaper:** appearance, glass blur, reduced transparency, icon style, AquaShell icons,
    squircle plates, and the image and Wallpaper Engine pickers.
  - **Dock & Top Bar:** position, size, magnification, spacing and radius sliders, auto-hide, top bar modules,
    and the Windows key → Applications Finder switch.
  - *Reset to Defaults* keeps the old file as `aquashell.toml.bak`; *Open TOML* opens the file.

  Every change is saved to `aquashell.toml` and applied at once.
- **Power actions** in the AquaShell menu: Restart…, Shut Down… and Log Out… ask first in a glass card with a
  60-second countdown, enable `SeShutdownPrivilege`, and restore the taskbar and Start menu before calling
  `ExitWindowsEx`. Also available as `aquashellctl power restart|shutdown|logout`.
- **Lock screen** (`aquashell --lock`, `aquashellctl lock`, and `lock_on_start = true` in shell mode).
  - Full screen on every monitor: blurred wallpaper, large clock and date, avatar and account name.
  - Password field checked with `LogonUserW` on a worker thread.
  - Sleep, Restart and Shut Down buttons, and the creator credit.
  - A *Windows sign-in* link hands over to the Windows lock screen for PIN and Windows Hello.
- **Shell-mode desktop**: without Explorer, AquaShell draws the wallpaper on every monitor and adds a desktop
  menu on right-click:
  - New Folder and Change Wallpaper…
  - AquaShell Settings… and Applications Finder
  - Open Terminal and Open File Explorer
  - Lock Screen, Restart… and Shut Down…
- **Anti-brick safety net** for `mode = "replace_shell"`:
  - The hotkey <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>E</kbd> (`restore_explorer`) restores
    Explorer as the shell and quits AquaShell.
  - The watchdog now removes the `HKCU` Shell value and starts `explorer.exe` when AquaShell crashes while it is
    the shell. A sign-out or shutdown in progress does not count as a crash.
- **AquaShell icons** (`[icons] builtin_set = true`): original squircle artwork for Windows' built-in apps (File
  Explorer, Edge, Terminal, Settings, Media Player, Photos, Mail, Notepad, Calculator, Microsoft Store) and for
  the Recycle Bin, empty and full. Drawn as vectors at the exact size, and styled by the icon style like any
  other icon.
- Start menu entry *AquaShell Settings*.
- Command line: `aquashell --settings` and `--lock`; `aquashellctl settings`, `lock` and `power`.
- New config keys: `general.lock_on_start`, `icons.builtin_set`, `keybindings.restore_explorer`.
- Documentation: new screenshots `docs/assets/aquashell-desktop.png` and
  `docs/assets/aquashell-finder-lockscreen.png`, and this changelog.

### Changed

- The AquaShell menu is reordered:
  - About AquaShell
  - AquaShell Settings…, Setup Wizard…, Applications Finder
  - Wallpaper pickers and toggles, then *Edit Config File*
  - Sleep, Restart… and Shut Down…
  - Lock Screen and Log Out…
  - Restart AquaShell and Quit AquaShell
- Files, folders and URLs now open through `ShellExecuteExW` (`SEE_MASK_NOASYNC`), which behaves the same with
  and without Explorer as the shell.
- While the lock screen is shown, only the safe-exit, emergency-restore and restore-Explorer hotkeys work.

## 0.4.0 - 2026-12-02

### Added

- Windows installer `aquashell-setup.exe` (Inno Setup).
  - Per-user install to `%LocalAppData%\Programs\AquaShell` with no administrator rights.
  - Adds the install folder to the user `PATH`.
  - Start menu entries *AquaShell* and *Restore Windows Explorer*.
  - The uninstaller restores the taskbar and the per-user shell first.
- Release workflow that builds the installer and a portable zip for every `v*` tag.
- First-run setup wizard with two steps: language (English or Deutsch), then mode (overlay or replace Explorer,
  per user via `HKCU` only).
- German user interface.
- `aquashell --restore-explorer` and `aquashellctl shell status|replace|restore-explorer`.
- Creator credit "Made by 3rr0r303YT on TikTok" in the wizard, About card, installer, CLI, README and website.

## 0.3.0

- Wallpaper picker for images and Wallpaper Engine scenes.
- Glass that adapts to the wallpaper.
- Liquid Glass Applications Finder.
- Bluetooth and Wi-Fi popovers, the Control Center, and DPI fixes.
