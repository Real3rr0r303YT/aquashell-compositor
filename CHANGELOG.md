# Changelog

All notable changes to AquaShell Compositor. Versions follow [Semantic Versioning](https://semver.org/);
each release is published on the [Releases page](https://github.com/Real3rr0r303YT/aquashell-compositor/releases)
with `aquashell-setup.exe` and `aquashell-windows-x64.zip`.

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
