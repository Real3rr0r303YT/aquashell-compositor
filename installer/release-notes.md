AquaShell {version} for Windows 10 (1903 or later) and Windows 11, x64.

**Download `aquashell-setup.exe`** and run it. It installs for your account only, so no administrator rights are needed:

- Files go to `%LocalAppData%\Programs\AquaShell`, which is also added to your user `PATH` so `aquashellctl` works in any terminal.
- Start menu entries: **AquaShell**, **AquaShell Settings**, **Restore Windows Explorer** and **AquaShell Setup Wizard**. Press the Windows key and type "AquaShell" to start it.
- On first start, a short setup asks for the language (English or Deutsch) and the mode:
  - **Overlay** (recommended): Explorer keeps running and everything comes back when AquaShell quits.
  - **Replace Windows Explorer**: AquaShell becomes your shell from the next sign-in, for this account only (HKCU). Undo it with "Restore Windows Explorer", or press Ctrl+Shift+Esc, choose Run new task and enter `aquashell --restore-explorer`.
- Uninstall from Settings > Apps. The uninstaller quits AquaShell and restores the taskbar and Explorer first. Your settings in `%AppData%\AquaShell` are kept.

What's new in this version: see [CHANGELOG.md](https://github.com/Real3rr0r303YT/aquashell-compositor/blob/main/CHANGELOG.md).

Prefer no installer? `aquashell-windows-x64.zip` has the same files. Check your download against `SHA256SUMS.txt`.

The binaries are not code-signed yet. If SmartScreen warns you, choose **More info > Run anyway**.

Made by 3rr0r303YT on TikTok · [tiktok.com/@3rr0r303YT](https://www.tiktok.com/@3rr0r303YT) · Support development: [Buy Me a Coffee](https://buymeacoffee.com/3rr0r303YT)
