#![windows_subsystem = "windows"]

mod autostart;
mod config;
mod hotkey;
mod keys;
mod media;
mod overlay;
mod system;
mod tray;
mod volume;

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use config::{Config, Mode};
use hotkey::Hotkey;
use overlay::Hit;

pub const WM_APP_TRAY: u32 = WM_APP + 1;
pub const WM_APP_HOTKEY_UP: u32 = WM_APP + 2;
/// Lives in the `Win32_UI_Controls` feature; not worth enabling for one constant.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Wheel-message key state; lives in `Win32_System_SystemServices`.
const MK_SHIFT: usize = 0x0004;

const CLASS: PCWSTR = w!("Bemo.Overlay");
/// A press shorter than this, in "both" mode, counts as a tap (toggle).
const TAP_MS: u64 = 250;
/// Repaints the progress ring while the disk is open; killed on hide.
const TICK_TIMER: usize = 1;
/// Animates the loading spinner; exists only while a track loads with the disk open.
const SPIN_TIMER: usize = 2;
/// Fires once when the hide animation ends, to free everything.
const HIDE_TIMER: usize = 3;
/// Posted by `show` so radios and brightness (~20 ms) open after the first frame.
const WM_APP_OPEN_SYSTEM: u32 = WM_APP + 6;
/// How much the screen behind the disk darkens (0–255).
const DIM_ALPHA: u8 = 70;
/// Steps the dim layer's fade; runs only for the length of a show or hide animation.
const DIM_TIMER: usize = 4;
/// One-shot: writes the brightness the wheel asked for, so a fast scroll costs one slow DDC write, not one per notch.
const BRIGHT_TIMER: usize = 5;
/// Set while the "couldn't register" box is up, so a reload during it doesn't stack a second one.
static WARNING_OPEN: AtomicBool = AtomicBool::new(false);

struct App {
    hwnd: Cell<HWND>,
    /// Click-through black layer behind the disk that darkens the monitor while it's open.
    dim: Cell<HWND>,
    /// When the current dim fade started, and whether it fades in.
    dim_fade: Cell<(u64, bool)>,
    cfg: RefCell<Config>,
    hotkey: Cell<Option<Hotkey>>,
    paused: Cell<bool>,
    visible: Cell<bool>,
    pressed_at: Cell<u64>,
    /// Cursor (screen) when the disk opened: a hold-mode release only presses a button after the pointer moved.
    shown_at: Cell<POINT>,
    /// Wheel delta below one notch, carried over so touchpads' small deltas add up.
    wheel: Cell<i32>,
    /// Device objects kept across shows (see `overlay::Gpu`).
    gpu: RefCell<Option<overlay::Gpu>>,
    /// Lives from show until the hide animation ends.
    renderer: RefCell<Option<overlay::Renderer>>,
    hover: Cell<Hit>,
    pressed: Cell<Hit>,
    media: RefCell<Option<media::Media>>,
    /// Open only while the disk is shown.
    volume: RefCell<Option<volume::Volume>>,
    /// Radios and brightness; open only while the disk is shown.
    system: RefCell<Option<system::System>>,
    /// Ring position (0..1) while the progress ring is being dragged.
    drag: Cell<Option<f32>>,
    msg_reload: Cell<u32>,
    msg_taskbar: Cell<u32>,
}

thread_local! {
    static APP: App = App {
        hwnd: Cell::new(HWND::default()),
        dim: Cell::new(HWND::default()),
        dim_fade: Cell::new((0, false)),
        cfg: RefCell::new(Config::default()),
        hotkey: Cell::new(None),
        paused: Cell::new(false),
        visible: Cell::new(false),
        pressed_at: Cell::new(0),
        shown_at: Cell::new(POINT { x: 0, y: 0 }),
        wheel: Cell::new(0),
        gpu: RefCell::new(None),
        renderer: RefCell::new(None),
        hover: Cell::new(Hit::None),
        pressed: Cell::new(Hit::None),
        media: RefCell::new(None),
        volume: RefCell::new(None),
        system: RefCell::new(None),
        drag: Cell::new(None),
        msg_reload: Cell::new(0),
        msg_taskbar: Cell::new(0),
    };
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // MTA, so blocking on GSMTC async calls can't deadlock this thread.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let msg_reload = RegisterWindowMessageW(w!("Bemo.Reload"));

        // Single instance: if Bemo is already running, ask it to reload its config and exit.
        // Opened again by the user (Start menu), it also shows Settings; bemo-settings passes
        // --reload after saving so it doesn't reopen itself.
        let _mutex = CreateMutexW(None, true, w!("Local\\Bemo.Singleton"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let open_settings = !std::env::args().any(|a| a == "--reload");
            if let Ok(h) = FindWindowW(CLASS, None) {
                let _ = PostMessageW(Some(h), msg_reload, WPARAM(open_settings as usize), LPARAM(0));
            }
            return;
        }

        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            CLASS,
            w!("Bemo"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst),
            None,
        )
        .expect("CreateWindowExW");

        let dim_class = w!("Bemo.Dim");
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(dim_proc),
            hInstance: hinst,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            lpszClassName: dim_class,
            ..Default::default()
        });
        // Transparent to input, so a click "outside" the disk still reaches the app beneath and closes the disk.
        let dim = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            dim_class,
            None,
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst),
            None,
        )
        .unwrap_or_default();

        APP.with(|a| {
            a.hwnd.set(hwnd);
            a.dim.set(dim);
            a.msg_reload.set(msg_reload);
            a.msg_taskbar.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        });
        tray::add(hwnd);
        reload();
        match media::Media::new(hwnd) {
            Ok(m) => APP.with(|a| *a.media.borrow_mut() = Some(m)),
            Err(e) => log(&format!("media sessions unavailable: {e:?}")),
        }
        warm_up();
        trim_memory();

        // The thread sleeps here until a message arrives: zero CPU when idle.
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        tray::remove(hwnd);
    }
}

/// The windows crate's `DefWindowProcW` is a Rust fn, so the dim window's class needs this wrapper.
unsafe extern "system" fn dim_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, w, l) }
}

fn reload() {
    APP.with(|a| {
        let hwnd = a.hwnd.get();
        hotkey::unregister(hwnd);
        let cfg = config::load();
        // A Shift-only shortcut like Shift+A would swallow that character in every app.
        let hk = hotkey::parse(&cfg.hotkey).filter(keys::typing_safe);
        a.hotkey.set(hk);
        overlay::set_toggles(cfg.toggles);
        *a.cfg.borrow_mut() = cfg;
        if a.paused.get() {
            return;
        }
        let ok = hk.is_some_and(|hk| hotkey::register(hwnd, hk));
        if !ok && !WARNING_OPEN.swap(true, Ordering::Relaxed) {
            let text = HSTRING::from(format!(
                "Couldn't register the shortcut \"{}\".\n\nIt may be invalid, already used by another app, \
                 or Shift-only (which would block typing). Edit it via Settings in the tray menu.",
                a.cfg.borrow().hotkey
            ));
            unsafe {
                MessageBoxW(Some(hwnd), &text, w!("Bemo"), MB_OK | MB_ICONWARNING);
            }
            WARNING_OPEN.store(false, Ordering::Relaxed);
        }
    });
}

/// Appends one line to `%APPDATA%\Bemo\bemo.log`. Only used for failures.
pub fn log(line: &str) {
    use std::io::Write;
    let path = config::path().with_file_name("bemo.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
}

/// ShellExecute on its own STA thread: shell handlers (`ms-settings:`, `shell:AppsFolder`) expect an
/// apartment-threaded caller, and the UI thread is MTA for GSMTC.
pub fn shell_open(target: HSTRING) {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let r = ShellExecuteW(None, w!("open"), &target, None, None, SW_SHOWNORMAL);
        if r.0 as isize <= 32 {
            log(&format!("couldn't open {}", target.to_string_lossy()));
        }
    });
}

/// Disk size in px, shrunk so the window (disk plus title pill, see `overlay::height`) fits a `w`×`h` monitor.
fn fit_size(size: u32, w: i32, h: i32) -> i32 {
    (size as i32).min(w).min(h * 100 / 114)
}

fn trim_memory() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

fn show() {
    // A disk still fading out is torn down first, so the snapshot doesn't catch it.
    finish_hide();
    APP.with(|a| {
        if a.visible.get() {
            return;
        }
        let hwnd = a.hwnd.get();
        unsafe {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);

            let r = mi.rcMonitor;
            // Capped to the monitor, or the clamps below would panic (min > max).
            let size = fit_size(a.cfg.borrow().size * dx / 96, r.right - r.left, r.bottom - r.top);
            let x = (pt.x - size / 2).clamp(r.left, r.right - size);
            // The window runs past the disk's square at the bottom, for the title pill.
            let height = overlay::height(size);
            let y = (pt.y - size / 2).clamp(r.top, r.bottom - height);
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, size, height, SWP_NOACTIVATE);

            // Captured while still hidden, so the glass shows what's behind the disk.
            let backdrop = overlay::snapshot(x, y, size);
            let renderer = (0..2).find_map(|_| {
                let mut gpu = a.gpu.borrow_mut();
                if gpu.is_none() {
                    *gpu = overlay::Gpu::new().map_err(|e| log(&format!("GPU init failed: {e:?}"))).ok();
                }
                let r = overlay::Renderer::new(gpu.as_ref()?, hwnd, size as u32, &backdrop);
                if r.is_err() {
                    *gpu = None; // the kept device may be lost (driver update, GPU reset): rebuild once
                }
                r.map_err(|e| log(&format!("renderer init failed: {e:?}"))).ok()
            });
            let Some(renderer) = renderer else { return };
            let _ = renderer.animate(true);
            *a.renderer.borrow_mut() = Some(renderer);
            *a.volume.borrow_mut() = Some(volume::Volume::open(hwnd));
            a.shown_at.set(pt);
            if a.media.borrow().is_none() {
                // Startup can race the shell (autostart): try again rather than stay without media for good.
                let m = media::Media::new(hwnd);
                *a.media.borrow_mut() = m.ok();
            }
            media::LIVE.store(true, std::sync::atomic::Ordering::Relaxed);
            // Position events were ignored while hidden, so read them now.
            with_media(|m| m.on_event(media::TICK, LPARAM(0)));
            a.visible.set(true);
            redraw();
            // After the snapshot, so the glass isn't darkened twice; placed right behind the disk.
            let (dim, m) = (a.dim.get(), mi.rcMonitor);
            let _ = SetLayeredWindowAttributes(dim, COLORREF(0), 0, LWA_ALPHA);
            let _ = SetWindowPos(dim, Some(hwnd), m.left, m.top, m.right - m.left, m.bottom - m.top, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            start_dim_fade(true);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = PostMessageW(Some(hwnd), WM_APP_OPEN_SYSTEM, WPARAM(0), LPARAM(0));
        }
    });
}

fn start_dim_fade(fade_in: bool) {
    APP.with(|a| {
        a.dim_fade.set((unsafe { GetTickCount64() }, fade_in));
        unsafe { SetTimer(Some(a.hwnd.get()), DIM_TIMER, 15, None) };
    });
    step_dim();
}

/// Sets the dim layer's opacity for the time elapsed in its fade, and stops the timer at the end.
fn step_dim() {
    APP.with(|a| {
        let (start, fade_in) = a.dim_fade.get();
        let t = ((unsafe { GetTickCount64() } - start) as f32 / overlay::ANIM_MS as f32).min(1.0);
        let k = if fade_in { t } else { 1.0 - t };
        unsafe {
            let _ = SetLayeredWindowAttributes(a.dim.get(), COLORREF(0), (DIM_ALPHA as f32 * k) as u8, LWA_ALPHA);
            if t >= 1.0 {
                let _ = KillTimer(Some(a.hwnd.get()), DIM_TIMER);
            }
        }
    });
}

/// Opens radios and brightness once the first frame is up; the fade-in covers the gap.
fn open_system() {
    APP.with(|a| {
        if a.visible.get() && a.system.borrow().is_none() {
            let mon = unsafe { MonitorFromWindow(a.hwnd.get(), MONITOR_DEFAULTTONEAREST) };
            *a.system.borrow_mut() = Some(system::System::open(mon));
        }
    });
    redraw();
}

/// Stops input at once and starts the fade-out; `finish_hide` frees everything after it.
fn hide() {
    let fading = APP.with(|a| {
        if !a.visible.replace(false) {
            return true; // already hidden or fading
        }
        hotkey::stop_watching();
        media::LIVE.store(false, std::sync::atomic::Ordering::Relaxed);
        with_media(|m| m.reset_pick());
        a.hover.set(Hit::None);
        a.pressed.set(Hit::None);
        a.drag.set(None);
        a.wheel.set(0);
        let hwnd = a.hwnd.get();
        unsafe {
            let _ = KillTimer(Some(hwnd), TICK_TIMER);
            let _ = KillTimer(Some(hwnd), SPIN_TIMER);
            let _ = ReleaseCapture();
        }
        let fading = a.renderer.borrow().as_ref().is_some_and(|r| r.animate(false).is_ok());
        if fading {
            start_dim_fade(false);
            unsafe { SetTimer(Some(hwnd), HIDE_TIMER, overlay::ANIM_MS, None) };
        }
        fading
    });
    if !fading {
        finish_hide();
    }
}

/// Hides the window and drops everything but the kept `Gpu`. No-op unless a disk is up.
fn finish_hide() {
    APP.with(|a| {
        let hwnd = a.hwnd.get();
        unsafe {
            let _ = KillTimer(Some(hwnd), HIDE_TIMER);
            let _ = KillTimer(Some(hwnd), DIM_TIMER);
        }
        if a.visible.get() || a.renderer.borrow_mut().take().is_none() {
            return;
        }
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
            let _ = ShowWindow(a.dim.get(), SW_HIDE);
        }
        a.volume.borrow_mut().take();
        if let Some(mut s) = a.system.borrow_mut().take() {
            unsafe {
                let _ = KillTimer(Some(hwnd), BRIGHT_TIMER);
            }
            s.flush(); // a brightness step still waiting for its timer
        }
        trim_memory();
    });
}

fn on_hotkey_down() {
    APP.with(|a| {
        let mode = a.cfg.borrow().mode;
        if a.visible.get() {
            // In hold mode too: if the release was missed (hook dropped, elevated window), a press still closes it.
            hide();
            return;
        }
        a.pressed_at.set(unsafe { GetTickCount64() });
        show();
        if mode != Mode::Toggle
            && let Some(hk) = a.hotkey.get()
        {
            hotkey::watch_release(a.hwnd.get(), hk);
        }
    });
}

fn on_hotkey_up() {
    APP.with(|a| {
        hotkey::stop_watching();
        let held = unsafe { GetTickCount64() } - a.pressed_at.get();
        let mode = a.cfg.borrow().mode;
        if mode == Mode::Hold || (mode == Mode::Both && held >= TAP_MS) {
            // Pie menu: letting go over a button presses it. The art is the dead zone the
            // pointer starts in, so a plain hold-and-release doesn't cycle players.
            // Near a screen edge the disk is pushed off-center, so the start point may already be over a
            // button: only a pointer that moved past the art's radius presses anything.
            let hwnd = a.hwnd.get();
            let mut pt = POINT::default();
            let mut rc = RECT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
            }
            let start = a.shown_at.get();
            let moved = ((pt.x - start.x) as f32).hypot((pt.y - start.y) as f32);
            unsafe {
                let _ = ScreenToClient(hwnd, &mut pt);
                let _ = GetClientRect(hwnd, &mut rc);
            }
            let size = rc.right as f32;
            let h = overlay::hit(pt.x as f32, pt.y as f32, size);
            if a.visible.get() && h != Hit::Art && moved >= size * 0.18 {
                activate(hwnd, h);
            }
            hide();
        }
    });
}

/// Settings is a separate process, so its memory is gone once it closes. Without it, open the file.
fn open_settings() {
    let exe = std::env::current_exe().unwrap_or_default().with_file_name("bemo-settings.exe");
    // ShellExecute, not std::process: that pulls ~100 KB into the exe.
    shell_open(HSTRING::from(if exe.exists() { exe } else { config::path() }.as_os_str()));
}

fn on_tray_menu() {
    APP.with(|a| {
        let hwnd = a.hwnd.get();
        match tray::show_menu(hwnd, a.paused.get(), autostart::is_enabled()) {
            tray::ID_SETTINGS => open_settings(),
            tray::ID_RELOAD => reload(),
            tray::ID_PAUSE => {
                a.paused.set(!a.paused.get());
                reload();
            }
            tray::ID_AUTOSTART => autostart::set(!autostart::is_enabled()),
            tray::ID_QUIT => unsafe {
                let _ = DestroyWindow(hwnd);
            },
            _ => {}
        }
    });
}

/// Client-area point from a mouse message, plus the window size.
fn point(hwnd: HWND, lparam: LPARAM) -> (f32, f32, f32) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    (x, y, rc.right as f32)
}

fn hit_at(hwnd: HWND, lparam: LPARAM) -> Hit {
    let (x, y, size) = point(hwnd, lparam);
    overlay::hit(x, y, size)
}

fn with_media(f: impl FnOnce(&mut media::Media)) {
    APP.with(|a| {
        if let Some(m) = a.media.borrow_mut().as_mut() {
            f(m);
        }
    });
}

fn redraw() {
    APP.with(|a| {
        // A fading-out disk keeps its last frame; drawing it could restart the spinner timer.
        if !a.visible.get() {
            return;
        }
        if let Some(r) = a.renderer.borrow().as_ref() {
            let mut view = match a.media.borrow().as_ref() {
                Some(m) => {
                    r.set_art(&m.art, m.art_gen);
                    m.view(a.drag.get())
                }
                None => overlay::View::default(),
            };
            if let Some(v) = a.volume.borrow().as_ref() {
                v.fill(&mut view);
            }
            if let Some(s) = a.system.borrow().as_ref() {
                s.fill(&mut view);
            }
            let _ = r.draw(a.hover.get(), a.pressed.get(), &view);
            // shortcut: ~30 fps redraws while loading, a DirectComposition rotation would be free; revisit with M6's animations.
            unsafe {
                let hwnd = Some(a.hwnd.get());
                if view.loading {
                    SetTimer(hwnd, SPIN_TIMER, 33, None);
                } else {
                    let _ = KillTimer(hwnd, SPIN_TIMER);
                }
                // The once-a-second repaint only matters while the progress ring moves.
                if view.playing && view.progress.is_some() {
                    SetTimer(hwnd, TICK_TIMER, 1000, None);
                } else {
                    let _ = KillTimer(hwnd, TICK_TIMER);
                }
            }
        }
    });
}

fn on_mouse_move(hwnd: HWND, lparam: LPARAM) {
    if APP.with(|a| a.drag.get().is_some()) {
        let (x, y, size) = point(hwnd, lparam);
        APP.with(|a| a.drag.set(Some(overlay::ring_frac(x, y, size))));
        return redraw();
    }
    let h = hit_at(hwnd, lparam);
    if APP.with(|a| a.hover.replace(h)) != h {
        let mut tme = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        unsafe {
            let _ = TrackMouseEvent(&mut tme);
        }
        redraw();
    }
}

fn on_press(hwnd: HWND, lparam: LPARAM) {
    let h = hit_at(hwnd, lparam);
    if h == Hit::None {
        return hide();
    }
    APP.with(|a| a.pressed.set(h));
    if h == Hit::Progress {
        // Dragging the ring scrubs; the position is committed on release.
        let (x, y, size) = point(hwnd, lparam);
        APP.with(|a| a.drag.set(Some(overlay::ring_frac(x, y, size))));
    }
    unsafe {
        SetCapture(hwnd);
    }
    redraw();
}

fn on_release(hwnd: HWND, lparam: LPARAM) {
    let (pressed, drag) = APP.with(|a| (a.pressed.replace(Hit::None), a.drag.take()));
    if pressed == Hit::None {
        return;
    }
    unsafe {
        let _ = ReleaseCapture();
    }
    if let Some(f) = drag {
        with_media(|m| m.seek_frac(f));
    } else if hit_at(hwnd, lparam) == pressed {
        // Like a real button: releasing elsewhere cancels.
        activate(hwnd, pressed);
    }
    redraw();
}

/// Presses a button: a click, or letting go of the shortcut over it in hold mode. Brightness is scroll-only.
fn activate(hwnd: HWND, h: Hit) {
    match h {
        Hit::Toggle(0) => with_system(|s| s.toggle(hwnd, false)),
        Hit::Toggle(1) => with_system(|s| s.toggle(hwnd, true)),
        Hit::Toggle(2) => with_volume(|v| v.toggle_mute(false)),
        Hit::Toggle(3) => with_volume(|v| v.toggle_mute(true)),
        Hit::Play => with_media(|m| m.toggle()),
        Hit::Next => with_media(|m| m.skip(true)),
        Hit::Prev => with_media(|m| m.skip(false)),
        Hit::Art => {
            let id = APP.with(|a| a.media.borrow_mut().as_mut().and_then(|m| m.app_id()));
            if let Some(id) = id {
                media::open_app(&id); // takes focus, so the disk hides itself
            }
        }
        _ => {}
    }
}

fn on_wheel(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) {
    // Wheel messages carry screen coordinates.
    let mut pt = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
    unsafe {
        let _ = ScreenToClient(hwnd, &mut pt);
    }
    let lp = LPARAM(((pt.y as u16 as isize) << 16) | pt.x as u16 as isize);
    // Touchpads and smooth wheels send fractions of a notch; they count once they add up to one.
    let delta = WHEEL_DELTA as i32;
    let acc = APP.with(|a| a.wheel.get()) + ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
    APP.with(|a| a.wheel.set(acc % delta));
    let notches = (acc / delta) as i64;
    if notches == 0 {
        return;
    }
    let shift = wparam.0 & MK_SHIFT != 0;
    let h = hit_at(hwnd, lp);
    let (volume_step, seek_step, brightness_step) = APP.with(|a| {
        let c = a.cfg.borrow();
        (c.volume_step, c.seek_step, c.brightness_step)
    });
    if h == Hit::Toggle(4) {
        let mut arm = false;
        with_system(|s| arm = s.step_brightness(notches, brightness_step as f32 / 100.0));
        if arm {
            unsafe { SetTimer(Some(hwnd), BRIGHT_TIMER, 60, None) };
        }
        // No change notification for brightness, so repaint from the cached level.
        redraw();
    } else if shift || h == Hit::Progress || h == Hit::Art {
        with_media(|m| m.seek_by(notches * seek_step as i64));
        redraw();
    } else {
        // The ring repaints when Core Audio's change notification comes back.
        with_volume(|v| v.step(notches, volume_step as f32 / 100.0));
    }
}

fn with_volume(f: impl FnOnce(&volume::Volume)) {
    APP.with(|a| {
        if let Some(v) = a.volume.borrow().as_ref() {
            f(v);
        }
    });
}

fn with_system(f: impl FnOnce(&mut system::System)) {
    APP.with(|a| {
        if let Some(s) = a.system.borrow_mut().as_mut() {
            f(s);
        }
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let (reload_msg, taskbar_msg, live) = APP.with(|a| (a.msg_reload.get(), a.msg_taskbar.get(), a.visible.get()));
    match msg {
        WM_HOTKEY if wparam.0 as i32 == hotkey::HOTKEY_ID => on_hotkey_down(),
        WM_APP_HOTKEY_UP => on_hotkey_up(),
        WM_APP_TRAY => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            if ev == WM_RBUTTONUP || ev == WM_LBUTTONUP {
                on_tray_menu();
            }
        }
        WM_KEYDOWN if wparam.0 as u16 == VK_ESCAPE.0 => hide(),
        WM_ACTIVATE if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE => hide(),
        // Mouse input is ignored while the disk fades out.
        WM_LBUTTONDOWN if live => on_press(hwnd, lparam),
        WM_RBUTTONDOWN if live && hit_at(hwnd, lparam) == Hit::None => hide(),
        // Right-click on the art switches between players; left-click opens the player.
        WM_RBUTTONUP if live && hit_at(hwnd, lparam) == Hit::Art => {
            with_media(|m| m.cycle());
            redraw();
        }
        WM_LBUTTONUP if live => on_release(hwnd, lparam),
        WM_MOUSEMOVE if live => on_mouse_move(hwnd, lparam),
        WM_MOUSEWHEEL if live => on_wheel(hwnd, wparam, lparam),
        WM_TIMER if wparam.0 == TICK_TIMER || wparam.0 == SPIN_TIMER => redraw(),
        WM_TIMER if wparam.0 == HIDE_TIMER => finish_hide(),
        WM_TIMER if wparam.0 == DIM_TIMER => step_dim(),
        WM_TIMER if wparam.0 == BRIGHT_TIMER => {
            unsafe {
                let _ = KillTimer(Some(hwnd), BRIGHT_TIMER);
            }
            with_system(|s| s.flush());
        }
        WM_APP_OPEN_SYSTEM => open_system(),
        volume::WM_APP_VOLUME => redraw(), // no-op while hidden
        system::WM_APP_SYSTEM => {
            system::on_done(wparam, lparam);
            redraw();
        }
        media::WM_APP_MEDIA => {
            with_media(|m| m.on_event(wparam.0, lparam));
            redraw(); // no-op while hidden
        }
        WM_MOUSELEAVE => {
            if APP.with(|a| a.hover.replace(Hit::None)) != Hit::None {
                redraw();
            }
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        m if m == reload_msg && m != 0 => {
            reload();
            if wparam.0 == 1 {
                open_settings();
            }
        }
        m if m == taskbar_msg && m != 0 => tray::add(hwnd),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    LRESULT(0)
}

/// Pays the one-time GPU costs at startup instead of on the first show (~145 ms there):
/// creates the kept `Gpu` and draws one throwaway frame into the hidden window, which
/// compiles the blur and brush shaders. Only the `Gpu` survives. Core Audio is warmed the same way.
fn warm_up() {
    APP.with(|a| {
        let gpu = overlay::Gpu::new().map_err(|e| log(&format!("GPU init failed: {e:?}"))).ok();
        if let Some(g) = &gpu {
            let size = a.cfg.borrow().size;
            let blank = vec![0u8; (size * size * 4) as usize];
            if let Ok(r) = overlay::Renderer::new(g, a.hwnd.get(), size, &blank) {
                // Also loads DirectWrite's fonts: the empty view draws the "Nothing playing" pill.
                let _ = r.draw(Hit::None, Hit::None, &overlay::View::default());
            }
        }
        *a.gpu.borrow_mut() = gpu;
        // Loads the audio DLLs once; the endpoints are released right away.
        drop(volume::Volume::open(a.hwnd.get()));
    });
}

#[cfg(test)]
mod tests {
    use super::fit_size;

    #[test]
    fn disk_fits_small_high_dpi_monitors() {
        // 600 px at 125% on a 1366x768 laptop: the window must fit, or `show`'s clamps panic.
        let s = fit_size(600 * 120 / 96, 1366, 768);
        assert!(s <= 1366 && crate::overlay::height(s) <= 768, "{s}");
        assert_eq!(fit_size(280, 1920, 1080), 280);
    }
}
