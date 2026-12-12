# Bemo roadmap

The design is in [SPEC.md](SPEC.md). Each milestone is done only when its **Done when** checks pass on a real machine.
Budgets that hold throughout: **0% CPU while hidden** and **≤ 6 MB private working set idle** (Task Manager's Memory column; commit charge stays higher after the first show, see M2).

Legend: ✅ done · 🔶 built, needs a manual check · ⏳ next · ⬜ not started

---

## M1 · Skeleton ✅
Tray icon, global shortcut, config file, an empty disk at the pointer, and GPU memory freed on hide.
- [x] Cargo workspace and release profile (151 KB exe)
- [x] Single instance. Launching a second copy makes the first reload its config.
- [x] `%APPDATA%\Bemo\config.toml`: hotkey, mode and size, with default `Alt+Shift+Space`
- [x] `RegisterHotKey`, plus a low-level key hook that exists only while the disk is open
- [x] Hold, toggle and both modes, where in both a tap under 250 ms toggles
- [x] Tray: Settings (opens the config for now), Reload, Pause, Start with Windows, Quit
- [x] DirectComposition and Direct2D placeholder disk, per-monitor DPI aware
- [x] Closes on Esc, a click outside, or losing focus
- [x] Error log at `%APPDATA%\Bemo\bemo.log`

**Measured:** 0 ms CPU over 10 s idle, about 1.7 MB private.
**Done when:** holding the shortcut shows the disk and letting go hides it, a tap keeps it open, and memory goes back to about 2 MB after hiding. *Passed on 2026-12-12.*

## M2 · The disk's look ✅
- [x] Snapshot the screen under the disk and apply the Direct2D Gaussian blur, for frosted glass
- [x] Soft shadow and thin highlight rim
- [x] Play/pause on top, previous/next on the sides, toggle arc at the bottom, drawn as vector icons (no image files)
- [x] Hit-testing that maps the pointer to the button, ring or art underneath (unit test at 280 and 420 px)
- [x] Hover highlight and press feedback
- [x] Redraw only on events, never in a loop

**Measured:** 165 KB exe. At 125% scaling the disk renders and hovering Next highlights only Next. Private working set is 0.1 MB before the first show, about 8.5 MB while open, and **0.1–0.2 MB after hiding**. Commit charge does stay at about 13.7 MB after the first show. That memory is reserved, not resident: Windows' graphics DLLs (shader caches, and the shader compiler for the blur) keep it, and no API releases it. A probe showed device + D2D alone keeps 2.3 MB and the blur adds about 4 MB. A WARP device kept 8–10 MB plus 8 idle threads, so it's worse. Show takes 160–280 ms, which M6 must bring down.
**Done when:** the disk matches the SPEC layout at 100% and 150% scaling, and hovering highlights the right element. *Passed at 100% and 150% on 2026-12-12.*

## M3 · Media ✅
- [x] Connect to the Windows media session API (GSMTC) through the `windows` crate (WinRT)
- [x] Album art decoded with WIC and clipped to a circle
- [x] Play/pause, next and previous, greyed out when the app doesn't support them
- [x] Inner ring shows track progress
- [x] Seek four ways: scroll over the ring or the art, Shift+scroll, or drag the ring
- [x] Clicking the art opens the player (its window if open, else launched by app id); right-clicking it cycles between active players, with session dots
- [x] Idle state shows the last-played track's art, dimmed
- [x] "Title · Artist" pill under the disk, and a music-note / "Nothing playing" placeholder before any track is seen
- [x] Static glow in the art's average colour (computed once per track, no extra frames)

**Built:** `media.rs`. WinRT events only post `WM_APP_MEDIA`; position/playback events are dropped while hidden, so idle CPU stays at 0. Track changes still refresh the cached art while hidden (rare). The progress ring repaints from a 1 s timer that exists only while open. Dragging the ring sets an absolute position (ring angle = track position), not a relative jog. With no session, Play sends the media Play/Pause key. 190 KB exe; idle 0 CPU, ~2.5 MB commit.

**Done when:** it works with Spotify, a YouTube tab in Edge/Chrome, and the Windows Media Player app. *Marked done on 2026-12-12.*

## M4 · Volume ✅
- [x] Core Audio master volume, scrolling ±2% per notch
- [x] Outer ring shows the volume level
- [x] Speaker mute and mic mute toggles

**Built:** `volume.rs`. The default speaker and mic `IAudioEndpointVolume` are opened on show and dropped on hide, so a hidden Bemo holds no audio objects and gets no notifications. A change callback posts `WM_APP_VOLUME` so the ring follows outside changes live. Steps snap to the 2% grid; scrolling up also unmutes, like Windows' volume keys. Muted = slash over the icon and a dimmed ring; a missing device greys its toggle. Switching the default device while the disk is open is picked up on the next show. 195 KB exe.

Also added: a loading spinner over the art while the player reports "Changing", or from a Next/Prev click until the new track arrives (3 s cap). It redraws at ~30 fps only while loading with the disk open; M6 can move it to a DirectComposition rotation.

**Done when:** the ring tracks the volume when it's changed outside Bemo, and both mutes reflect their real state. *Passed on 2026-12-12.*

## M5 · System toggles ✅
- [x] Wi-Fi and Bluetooth through `Windows.Devices.Radios`. If access is denied, open the matching Settings page instead.
- [x] Brightness: WMI for laptop panels and DDC/CI for external monitors, by scrolling over the ☀ segment

**Built:** `system.rs`, opened on show and dropped on hide like `volume.rs`. A radio switch completes on a pool thread and posts `WM_APP_SYSTEM`. If the switch is denied, the matching `ms-settings:` page opens. A missing radio is greyed out and ignores clicks. A radio that is on gets a lit disc behind its icon, and one that is off gets the same slash as mute. Radio state is re-read on every redraw, so changes made outside Bemo show within the 1 s tick. Brightness tries DDC/CI on the disk's monitor, then WMI (which needs `CoSetProxyBlanket` impersonation, or it returns access denied). It snaps to a 5% grid and draws as an arc around the ☀. The level is cached while open, so Fn-key changes show on the next show. Known limit: with an external monitor that has no DDC/CI, WMI drives the laptop panel instead. Hardware self-check: `cargo test --release -- --ignored --nocapture`. On this laptop, opening takes ~60–85 ms (adds to show latency, see M6) and a WMI step takes 5–9 ms. 201 KB exe.

**Done when:** each toggle changes the real system state and the icon reflects it. *Passed on 2026-12-12 on the laptop panel; DDC/CI on an external monitor is untested (no external monitor available).*

## M6 · Feel ✅
- [x] Hold mode: letting go over a button activates it, like a pie menu
- [x] Scale and fade animation on show and hide, done by DirectComposition with no render loop
- [x] Show latency under 50 ms. If device creation is too slow, keep a warm D3D device and still free everything else on hide.

**Built:** Letting go of the shortcut (hold mode, or a long press in both mode) presses the button under the pointer. The art is a dead zone, because the pointer starts there, so a plain hold-and-release does nothing. Show and hide are 140 ms ease-out curves (88%→100% scale plus fade) on a DirectComposition scale transform and effect group. DWM runs them, so Bemo draws no frames. Hide stops input at once, and a one-shot timer frees everything when the fade ends. Showing again mid-fade tears down first.

Show went from 90–137 ms to **25–34 ms**, measured from hotkey to window shown over 8 synthesized shows:
- `overlay::Gpu` (D3D device, D2D device, DComp device) is created on the first show and kept. Creating it took ~30 ms per show. The swap chain, D2D context, bitmaps and blur are still per show. If the kept device fails, it's rebuilt once.
- `Present(0)`: waiting for vblank cost ~9 ms, and DWM composes the frame anyway.
- Radios and brightness (~20 ms) open from a message posted after the first frame. The fade-in covers that gap.

`warm_up` at startup creates the `Gpu`, draws one throwaway frame into the hidden window (compiling the shaders) and opens and drops Core Audio once, so the first show after launch is also 32–42 ms instead of ~145 ms. Before the first show Bemo idles at 0.2 MB private working set. Hidden after shows: **0.5 MB private working set, 0 ms CPU over 10 s**. The warm device's cost is reserved memory: commit charge is 21 MB (M2 measured 13.7 MB), and there are 24 mostly-driver threads. If that matters later, the device could be dropped after a few minutes idle. 206 KB exe.

**Done when:** a hold, flick and release on Next skips the track in one gesture, and showing the disk feels instant. *Passed on 2026-12-12; first show after launch measured at 32–47 ms over 6 fresh launches.*

## M7 · Settings app 🔶
- [x] `bemo-settings` crate (eframe/egui), a separate process launched from the tray
- [x] Shortcut recorder that warns when a combo is already taken
- [x] Mode, size, step sizes, which toggles to show, Start with Windows
- [x] Saves `config.toml`, then makes the running Bemo reload so the overlay picks up changes

**Built:** `crates/bemo-settings`, built to the second Stitch export (`stitch_bemo_settings_window_design.zip`): four flat cards (shortcut and activation mode, disk size and scroll steps, quick-toggle chips, Start with Windows), key-cap shortcut display, a recording state, an amber warning banner, and `#6CB4FF` accent. Fonts are Segoe UI, Segoe UI Semibold and Cascadia Mono, loaded from `C:\Windows\Fonts`; the chip and warning icons are drawn as strokes, so the app ships no image files. It shares `config.rs`, `keys.rs` (shortcut parsing, split out of `hotkey.rs`) and `autostart.rs` with `bemo` through `#[path]`, so there's no third crate. `config.toml` gained `volume_step`, `seek_step`, `brightness_step` and `toggles`; old files keep the defaults. Hidden toggles drop out of the bottom arc, and the rest stay centered (unit test). Save writes the file and runs `bemo.exe`, whose single-instance check posts `Bemo.Reload` to the running copy, or starts Bemo if it isn't running. The tray's Settings item opens `bemo-settings.exe` and falls back to the config file. The conflict check briefly registers the combo, and skips Bemo's own current shortcut.

Limits:
- The recorder uses a low-level keyboard hook only while Record is on, so it sees Win combos and combos other apps own. For the hook to work while the settings window is in front, it removes winit's keyboard raw-input registration (egui doesn't use it).
- A combo another app owns is swallowed while recording (that app doesn't fire) and gets the "Already used by another app" warning.
- The settings window uses about **130 MB private while open** (glow/OpenGL driver); all of it is freed on close. bemo.exe is 221 KB (it uses `ShellExecuteW` instead of `std::process`, which would add ~100 KB). bemo-settings.exe is 3.9 MB.

Checked on 2026-12-12 by driving the window: unticking Brightness, picking Hold and pressing Save rewrote the file. The same Bemo process reloaded, and the disk showed four toggles in hold mode. On 2026-12-13, with a script holding Ctrl+Shift+K through `RegisterHotKey`, recording that combo showed its key caps and the amber warning. The owner did not fire during recording and did fire outside it. The hook also has a unit test. Conflict detection has a unit test, using a hotkey held by another thread. All three design states were screenshotted. Still to check by hand: the Start with Windows switch.

**Done when:** every setting applies without restarting Bemo.

## M8 · Ship ⬜
- [ ] App icon and version info embedded in the exe
- [ ] Measure idle memory and CPU on a clean boot
- [ ] Portable zip, and possibly a winget manifest later
- [ ] README with screenshots

---

### Decisions log
- **2026-12-12:** the overlay uses plain Rust on the `windows` crate (0.101) with Direct2D. Rune was rejected because its always-on wgpu stack costs tens of MB.
- **2026-12-12:** the default shortcut changed from Ctrl+Alt+Space, which the Claude desktop app already uses, to Alt+Shift+Space.
- **2026-12-12:** the settings window uses egui as a separate process, so its memory is only used while it's open.
- **2026-12-12:** the settings look follows the Stitch export (first `stitch_bemo_circular_media_overlay.zip`, then the dedicated `stitch_bemo_settings_window_design.zip`). The design's "save to override" conflict copy was dropped, because Windows can't take a shortcut another app holds. Astryx was considered, but it's a React/web library and can't style egui. The settings app reloads Bemo by relaunching `bemo.exe` rather than posting `Bemo.Reload` itself; the single-instance path already posts it, and this also starts Bemo if it isn't running.
