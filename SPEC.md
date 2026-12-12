# Bemo — circular media & quick-control overlay (Windows)

## Goals
- Hotkey opens a sleek, frosted-glass circular disk **centered on the mouse pointer**, on top of everything.
- Control the playing media and basic system toggles without leaving the current app.
- **Idle cost:** ~0% CPU (the thread sleeps in `GetMessageW`, with no timers or polling while hidden) and a working set of a few MB.

## Layout of the disk (~280 px, DPI-scaled)
```
              [ Play/Pause ]
        ╭───── outer ring: volume level ─────╮
        │  ╭── inner ring: track progress ─╮ │
 [Prev] │  │       album art (circle)      │ │ [Next]
        │  ╰───────────────────────────────╯ │
        ╰─── [WiFi] [BT] [Mute] [Mic] [☀] ───╯
```
- **Center:** circular thumbnail of the album art. Clicking it cycles to the next active media session; small dots show how many sessions there are.
- **Top:** play/pause. **Left/right:** previous/next.
- **Bottom arc:** Wi-Fi, Bluetooth, speaker mute and mic mute toggles. The brightness segment shows the level, and scrolling over it changes brightness.
- **Idle (nothing playing):** last-played art, dimmed. Play tries to resume it.

## Interaction
| Input | Action |
|---|---|
| Shortcut: hold mode | Show while held. On release, activate the button under the pointer (pie-menu style), then hide. |
| Shortcut: toggle mode | Press to show. Press again, `Esc` or click outside to hide. |
| Mode | Chosen in settings (hold / toggle / both) |
| Scroll anywhere | Master volume ±2% per notch; outer ring fills |
| Scroll over inner ring | Seek ±5 s per notch |
| Shift + scroll | Seek ±5 s per notch |
| Drag inner ring | Jog-dial seek; position is committed on mouse-up |
| Scroll over ☀ segment | Brightness ±5% |
| Click a button | Activate it; the disk stays open in toggle mode |

## Architecture
Cargo workspace with two binaries:

1. **`bemo`**: the always-running overlay. It is a `#![windows_subsystem = "windows"]` program built only on the `windows` crate, with no GUI framework.
   - **Hotkey:** `RegisterHotKey`. For hold mode, release is detected by a `WH_KEYBOARD_LL` hook that is installed *only while visible*.
   - **Window:** `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP`, composed with DirectComposition and drawn with Direct2D. It is brought to the foreground on show so it gets wheel and Esc input.
   - **Frosted glass:** on show, the screen region under the disk is captured, blurred with the D2D Gaussian blur effect and clipped to the circle. This is cheap, and it avoids the problems DWM acrylic has with non-rectangular windows.
   - **Animations:** a short scale+fade on show/hide, driven by DirectComposition animations rather than a render loop.
   - **Media:** `Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager` (WinRT). The thumbnail is decoded with WIC. It subscribes to session/property changes so the "last played" cache stays current; those events are rare and cost next to nothing.
   - **Volume/mute:** Core Audio `IAudioEndpointVolume` for the default render and capture endpoints.
   - **Wi-Fi / Bluetooth:** `Windows.Devices.Radios.Radio::SetStateAsync`.
   - **Brightness:** WMI `WmiMonitorBrightnessMethods` for the internal panel, and DDC/CI (`dxva2` `SetMonitorBrightness`) for external monitors.
   - **Tray:** `Shell_NotifyIconW` with Settings, Pause hotkey and Quit.
   - **Memory hygiene:** on hide, release D2D/DComp device resources, drop the art bitmap and call `SetProcessWorkingSetSize(-1, -1)`.
2. **`bemo-settings`**: an `eframe`/`egui` window launched from the tray. It is a separate process, so its RAM is freed when it closes. Settings:
   - Shortcut recorder
   - Activation mode (hold / toggle / both)
   - Disk size
   - Volume, seek and brightness step sizes
   - Which toggles to show
   - Start with Windows (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`)

**Config:** stored at `%APPDATA%\Bemo\config.toml`. After saving, `bemo-settings` posts a registered window message (`Bemo.Reload`) to `bemo`, which re-reads the file and re-registers the hotkey. There is no file watcher.

**Release profile:** `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true`.

## Targets
- Windows 10 21H2+ and Windows 11, x64.
- Idle: 0% CPU and roughly 3–6 MB private working set, to be measured after the first build.
- Show latency: under 50 ms from hotkey press to first frame.

## Known risks
- `Radio` access can be denied for unpackaged desktop apps on some systems. The fallback is to open `ms-settings:network-wifi` / `ms-settings:bluetooth`.
- Some apps expose incomplete GSMTC data (missing art, no seek support). Buttons are disabled when the app doesn't support them.
- `RegisterHotKey` fails if another app already owns the combo. The settings window will show an error when that happens.

## Build order
1. Workspace scaffold, tray icon, hotkey and an empty circular window (to verify idle CPU/RAM).
2. Direct2D disk rendering: blur snapshot, rings and buttons, plus hit-testing.
3. Media session (GSMTC): art, play/pause/next/prev, progress and seek, session cycling.
4. Volume and mute.
5. Radios and brightness.
6. Hold-mode release activation and animations.
7. `bemo-settings` app, reload message and autostart.
