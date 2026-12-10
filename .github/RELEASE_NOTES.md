Mistypo for Windows corrects the active keyboard layout or mirrored text locally.

## Mistypo 1.0.0

Mistypo now checks for new versions in the background at startup by default. You can turn this off in **About**, next to **Check for updates**. Mistypo opens **About** when it finds an update. You choose whether to download and install it. Manual checks show their result in an alert centered along the top of the window.

## Download and run

From the [Mistypo releases](https://github.com/UnLuckyLust/mistypo/releases/latest), download `Mistypo.exe` for Windows x64. Keep it in a folder your Windows account can write to, then run it. Mistypo opens in the notification area. Double-click its icon to open Settings. This is a portable app, not an installer.

To check the download, run `Get-FileHash -Algorithm SHA256 -LiteralPath <downloaded-file>` in PowerShell and compare the result with the SHA-256 checksum below. The executable is unsigned. Windows may show a SmartScreen prompt.

## Updates and shortcuts

- Use **About > Check for updates** to download and verify a compatible release, then confirm installation and restart.
- Default shortcuts: **F10** corrects the full selection or the current line if nothing is selected. **F9** fixes mirrored text.
- See [CHANGELOG.md](https://github.com/UnLuckyLust/mistypo/blob/main/.github/CHANGELOG.md) for changes.
