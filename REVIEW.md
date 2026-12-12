# Bemo code review — 2026-12-13

> **Status (2026-12-13): all findings below are fixed** in the working tree (not committed).
> One part was left as a marked `shortcut:` and isn't done: icon and arc geometries are still rebuilt every frame (`overlay.rs`).
> Two new tests: `keys::shift_only_shortcuts_are_unsafe` and `tests::disk_fits_small_high_dpi_monitors`.
> Debug build, tests and clippy are clean. The release build wasn't re-run because the running `bemo.exe` locks it.

Scope: every source file in `crates/bemo` and `crates/bemo-settings` (~3.6k lines). No code was changed.
State: `cargo test -p bemo` passes (4 tests, 2 hardware tests ignored). Clippy has only 4 "collapsible if" style warnings.

---

## Bugs

### 1. Crash: a large disk on a small or high-DPI screen (high)
`crates/bemo/src/main.rs:264` and `:267`
```rust
let x = (pt.x - size / 2).clamp(r.left, r.right - size);
let y = (pt.y - size / 2).clamp(r.top, r.bottom - height);
```
`i32::clamp` panics when `min > max`. The release profile uses `panic = "abort"`, so the whole app dies.
For example, a 1366×768 laptop at 125% with size 600 gives a window 855 px tall, so `r.bottom - height` is −87, below `r.top` (0), and it panics.
A 720p screen at 150% crashes from size ≈ 420 up. The settings slider allows 160–600.
**Fix:** cap `size` (and `height`) to the monitor's size before clamping, or use `max(min, ...)` instead of `clamp`.

### 2. Hold mode near a screen edge triggers a button on a plain hold and release (medium)
`main.rs:415-428`. The pie-menu release treats the art as a "dead zone" because the pointer starts at the disk's center.
Near an edge, `show` clamps the window, so the disk is no longer centered on the pointer.
Open it at the top edge, let go without moving, and the pointer is over Play: you toggle playback by accident. At the right edge it lands on Next.
**Fix:** remember the pointer position at show time and skip activation if the pointer hasn't moved, or skip it when the release happens over the same spot it started.

### 3. Hold mode can get stuck open (medium)
`main.rs:393-397`. In `Mode::Hold`, a second shortcut press while the disk is visible does nothing.
If the key-up is missed, nothing closes the disk except Esc or a click on the window itself. The key-up can be missed when:
- Windows silently drops the LL hook after a timeout
- the key is released while an elevated window has focus (UIPI blocks the hook)
- `SetForegroundWindow` failed, so the disk never gets activated and `WM_ACTIVATE` never fires

**Fix:** in Hold mode, a press while visible should `hide()`, or at least call `watch_release` again.

### 4. Touchpads and smooth-scroll wheels do nothing (medium)
`main.rs:598`: `delta / WHEEL_DELTA` truncates. Precision touchpads and many modern mice send deltas below 120 (e.g. 8–40), so `notches == 0` and volume, seek and brightness never change.
**Fix:** keep a remainder accumulator in `App` and act once it reaches ±120.

### 5. Settings accepts Shift-only shortcuts like `Shift+A` (medium, UX)
`crates/bemo-settings/src/main.rs:136` only requires *some* modifier. `Shift+A`, `Shift+1`, `Shift+Space`, `Shift+Enter` and `Shift+Tab` all pass, and registering one globally stops the user from typing that character in every app.
**Fix:** require Ctrl, Alt or Win (Shift alone is not enough), at least for letters, digits, Space, Enter and Tab.

### 6. ShellExecute is called from an MTA thread (low/medium, intermittent)
`main.rs:109` initializes COM as MTA. `ShellExecuteW` runs at `main.rs:443`, `media.rs:395` and `system.rs:93`.
Microsoft's docs say ShellExecute should run on an STA thread, because it can hand off to COM shell extensions. Under MTA, `shell:AppsFolder\…` and `ms-settings:` launches can fail at random or hang.
The MTA choice is deliberate (GSMTC `.join()`), so the fix is to run these launches on a short-lived STA thread rather than change the main thread.

### 7. Rounding sends a brightness notch too far (low)
`system.rs:68` uses `(level/step).round() + notches`. At 38% with a 5% step it goes to 45% (+7) instead of 40%, and scrolling down from 37% goes to 30% (−7).
`volume.rs:66` already has `stepped()`, which handles this correctly and is tested. Reuse it here.

### 8. DDC brightness can underflow (low)
`system.rs:152`: `cur.get() - min` is a `u32` subtraction. If a monitor reports `cur < min` (some cheap DDC monitors do), a debug build panics. A release build wraps around to a huge level, and the next notch then jumps to 100%.
**Fix:** `cur.get().saturating_sub(*min)`, or clamp `cur` when it's read.

### 9. Smaller issues
- **No media control if startup fails** (`main.rs:182-185`): if `Media::new` fails (e.g. at autostart, before the shell is ready), the app runs with no media control until it's restarted, with no retry.
- **Title disappears** (`media.rs:218`): if `TryGetMediaPropertiesAsync` fails once, the title is wiped and the pill reads "Nothing playing" while music plays. Keep the old title on error.
- **Tray menu may not dismiss** (`tray.rs:63`): `TrackPopupMenu` isn't followed by `PostMessageW(hwnd, WM_NULL, …)` (the documented workaround), so the menu sometimes won't close the second time it's opened.
- **Stale autostart** (`autostart.rs:11`): `is_enabled` only checks that the value exists, not that it points at this exe. After moving the app, the menu still shows "Start with Windows" ticked while it launches a stale path.
- **Settings may not open** (`bemo-settings/src/main.rs:52`): the single-instance check is `FindWindowW` by *title*. Any window titled "Bemo Settings", such as an Explorer folder with that name, makes Settings exit silently. Use a class name or a named mutex, as `bemo` does.
- **Stacked warning boxes** (`main.rs:224`): if the shortcut fails to register, `MessageBoxW` runs a modal loop inside `reload()`. A second reload from the tray during it opens a second box, and they stack.

---

## Optimizations

### A. The UI thread blocks on thumbnail fetches (biggest real-world lag)
`media.rs:216-219`, `:98-101`. Every track change does 3–4 async calls with `.join()` on the UI thread: get properties, open the stream, `LoadAsync`.
Spotify and browsers can take 100 ms or more. Meanwhile the open disk freezes, hover and spinner stop, and hotkey presses queue up.
**Fix:** fetch the thumbnail on a pool thread and post the bytes back with `WM_APP_MEDIA`.
`System::toggle` also blocks on `Radio::RequestAccessAsync().join()` (`system.rs:45`) on every click. Request access once in `System::open`.

### B. Every frame recreates about 30 COM objects
`overlay.rs:436-619`. Each `draw` builds, among others:
- 2 gradient stop collections and their brushes
- about 15 solid brushes via `white(a)` / `accent(a)`
- about 20 path geometries for icons and arcs
- a text layout

At the 30 fps spinner that's about 1000 allocations a second.
**Fix:** create the shadow, rim and tint brushes and the icon geometries once in `Renderer::new`. Use one solid brush with `SetColor` instead of `white(a)`. Rebuild the text layout only when the title changes.

### C. Brightness scrolling blocks on DDC
`system.rs:157-166`: each wheel notch calls `SetMonitorBrightness` synchronously, often 40–100 ms over DDC/CI. Fast scrolling queues up and lags behind.
**Fix:** merge the notches (store the target value and apply it on a worker or a short timer).

### D. Every media action re-enumerates the sessions
`media.rs:171-179`: `session()` calls `GetSessions()` plus one cross-process `SourceAppUserModelId()` per session. It runs on every TICK event, Play, Next, Prev, seek and `app_id`.
**Fix:** cache the chosen `Session`, and refresh it only on `SESSIONS`/`TRACK` events or when `cycle()` runs.

### E. The 1 s redraw runs even when nothing changes
`main.rs:292`: `TICK_TIMER` redraws the whole disk every second, even when paused or when there's no timeline.
**Fix:** start it only when `playing && timeline.is_some()`, from `redraw`, the same way `SPIN_TIMER` is handled.

### F. Small ones
- `main.rs:601`: `on_wheel` clones the whole `Config` (including a `String`) on every wheel event. Copy the three `u32` step values instead.
- `overlay.rs:404`: `decode` creates a new `IWICImagingFactory` for each image. Keep one in `Gpu`.
- `main.rs:212`: `cfg.clone()` in `reload` isn't needed. Read `hotkey` before moving `cfg` in.
- Clippy: 4 `collapsible_if` warnings (`cargo clippy --fix`).

---

## Not checked
- I didn't run anything on real hardware: brightness, radios, the GSMTC timing numbers and DDC latencies above are typical figures, not measurements from this machine.
- I didn't run `bemo-settings` tests. `hook_records_injected_combo` injects real keystrokes (Ctrl+Alt+Shift+F22) into the live desktop.
- The uncommitted font/stroke tweak in `bemo-settings/src/main.rs` looks fine; I didn't check it visually.
