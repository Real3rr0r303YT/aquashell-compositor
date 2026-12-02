# Contributing to AquaShell Compositor

Issues and pull requests are welcome.

## Code

- Keep code comments, UI text and documentation in English. The UI itself is translated into German through
  `crates/aquashell/src/i18n.rs` and the `pick("English", "Deutsch")` helper.
- Every source file starts with the GPLv3 header.
- AquaShell writes to `HKCU` only, never to `HKLM`.
- Keep the emergency exits working: <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>E</kbd>,
  `aquashell --restore-explorer`, the *Restore Windows Explorer* Start menu entry and the crash watchdog.
- Before you submit:

  ```powershell
  cargo fmt --all
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  ```

## Every release updates the README and the website

A release is not done until the documentation matches it. With every version change:

1. Set the version in `Cargo.toml` (`[workspace.package] version`) and in the comment of
   `installer/aquashell.iss`.
2. Add a section to `CHANGELOG.md`.
3. Update `README.md`: the download button (`Download vX.Y.Z for Windows`), the features, the configuration
   tables and the command list.
4. Update the website in `docs/`: `index.html` (version line, download button, features, configuration
   excerpt, command table) and `style.css` when the layout needs it.
5. Take current screenshots for `docs/assets/` that show the new features.

CI runs `scripts/check-docs.ps1`, which fails when the version is missing from the README, the website, the
changelog or the installer script, or when a referenced screenshot does not exist. Run it locally with:

```powershell
pwsh scripts/check-docs.ps1
```

## Credits

Made by [3rr0r303YT on TikTok](https://www.tiktok.com/@3rr0r303YT) ·
[Buy Me a Coffee](https://buymeacoffee.com/3rr0r303YT)
