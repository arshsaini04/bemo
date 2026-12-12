<img src="assets/icon-256.png" width="96" alt="Bemo icon">

# bemo

A tiny circular media and quick-control overlay for Windows. Press a hotkey and a frosted-glass disk opens under your mouse pointer, on top of everything. From there you can play or pause, skip tracks, seek, change the volume and brightness, and toggle Wi-Fi, Bluetooth, speaker mute and mic mute without leaving the app you're in.

- **Default hotkey:** `Alt+Shift+Space`. You can change it in the settings app, along with hold mode or toggle mode and the disk size.
- **Light on resources:** about 0% CPU while hidden, under 1 MB private working set, and a ~200 KB exe.

## Requirements

| | |
|---|---|
| **OS** | Windows 10 21H2 or newer, or Windows 11 |
| **CPU** | x64 (64-bit Intel or AMD) |
| **GPU** | Any DirectX 11 capable graphics card or integrated GPU, with an up-to-date driver |
| **Media controls** | Any app that shows up in the Windows media flyout (Spotify, browsers, media players and so on) |
| **Brightness** | Laptop built-in screens (WMI), or external monitors that support DDC/CI |

Not supported: macOS, Linux, 32-bit Windows, and Windows on ARM, which hasn't been tested.

## Install

Download `BemoSetup-x.y.z.exe` from the [latest release](https://github.com/arshsaini04/bemo/releases/latest) and run it. It installs Bemo for your user only, so it doesn't need admin rights. It adds Bemo to the Start menu, and you can uninstall it from Settings → Apps.

Bemo runs in the system tray. To open its settings, open Bemo from the Start menu again while it's running, or use **Settings** in the tray menu.

Windows may show a SmartScreen warning because the installer isn't code-signed yet. Click **More info** → **Run anyway**.

## Build

You need [Rust](https://rustup.rs) (stable, edition 2024) on Windows.

```powershell
cargo build --release
```

This builds two programs into `target\release\`:
- `bemo.exe`: the always-running overlay.
- `bemo-settings.exe`: the settings window.

Settings are stored in `%APPDATA%\Bemo\config.toml`.

## Support the project

If Bemo is useful to you, you can support its development:

- ☕ [Buy Me a Coffee](https://buymeacoffee.com/arshsaini64)
- 🍵 [Buy Me a Chai](https://buymeachai.in/arshaps64)

## License

[MIT](LICENSE)
