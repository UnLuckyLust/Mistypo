# Mistypo

[עברית](README.he.md)

Mistypo fixes text typed in the wrong keyboard layout and reverses mirrored text. It runs in the notification area on Windows 10 and 11.

## Download and run

1. Download `Mistypo.exe` for Windows x64 from [GitHub Releases](https://github.com/UnLuckyLust/mistypo/releases/latest).
2. Keep it in a folder you can write to and run it. Mistypo is portable and does not need an installer.
3. Double-click the tray icon to open Settings. Right-click it to pause, resume, or quit.

Each release lists the SHA-256 checksum in its release notes. If you want to verify the download, run `Get-FileHash -Algorithm SHA256 -LiteralPath .\Mistypo.exe` in PowerShell and compare the hash with the checksum in the notes for the same release.

## Shortcuts

| Default | Action |
| --- | --- |
| **F10** | Fix the keyboard layout of the selected text or the current line. |
| **F9** | Fix mirrored text. |

Select several lines to correct them together. Layout correction remaps keys using your Windows keyboard layouts. It does not translate between languages.

## Settings and updates

- **General:** Choose the theme, startup behavior, and whether closing the window keeps Mistypo running in the tray.
- **Languages:** Choose which keyboard layouts Mistypo uses when more than two are available. Add or remove keyboards in Windows Settings.
- **Shortcuts:** Change either key or assign a key combination.
- **About:** Check for updates manually or turn off the automatic startup check. Mistypo verifies the download before replacing the executable.

Mistypo does not log or send typed text. It may briefly use the clipboard for selections in some apps. Secure fields and some terminals do not support correction.

## Develop on Windows

Use stable Rust with the MSVC toolchain, Visual Studio C++ Build Tools with the Windows SDK, and PowerShell 7.2 or newer. Run from the repository root:

```powershell
.\dev.ps1 -Once             # Build and run once
.\dev.ps1                   # Rebuild on save with Watchexec installed
.\dev.ps1 -PreviewSettings  # Open settings without global shortcuts
.\dev.ps1 -Check            # Check compilation without launching
.\dev.ps1 -SmokeTest        # Check the settings window and tray popup
cargo build --locked --release
```

Dev builds do not register themselves to start with Windows. Maintainers with a local test suite in the ignored `tests-local/` directory can run `cargo test --locked`. GitHub Actions builds and packages releases from matching version tags.

[Changelog](.github/CHANGELOG.md)

## Credits and license

Copyright (C) 2026 Mistypo contributors

Original Mistypo project by [sagiv1011](https://github.com/sagiv1011).

Licensed under [GPL-3.0-or-later](LICENSE).
