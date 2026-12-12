//! Shortcut recording through a low-level keyboard hook that exists only while Record is on.
//! Windows runs these hooks before it dispatches `RegisterHotKey` shortcuts, so a combo another
//! app owns still reaches us. The hook swallows it, so the other app doesn't fire either.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use eframe::egui;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::Win32::System::Threading::GetCurrentThreadId;

/// Id of the thread that owns the hook; 0 when not recording.
static THREAD: AtomicU32 = AtomicU32::new(0);
/// `Some(Some(combo))` = recorded, `Some(None)` = cancelled with Esc.
static RESULT: Mutex<Option<Option<String>>> = Mutex::new(None);
/// Woken from the hook so the window redraws with the result.
pub static CTX: OnceLock<egui::Context> = OnceLock::new();
/// Tags our own fake key press (see `hook`), so the hook lets it through.
const OURS: usize = 0xB3E0;

/// The hook gets its own thread and message loop, so a busy UI frame can't stall the
/// keyboard (Windows drops slow low-level hooks).
pub fn start() {
    if THREAD.load(Ordering::Acquire) != 0 {
        return;
    }
    *RESULT.lock().unwrap() = None;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || unsafe {
        let mut msg = MSG::default();
        // Creates this thread's message queue, so `stop`'s WM_QUIT can't get lost.
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        let Ok(h) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), None, 0) else {
            *RESULT.lock().unwrap() = Some(None); // ends recording like Esc, instead of retrying every frame
            let _ = tx.send(0);
            return;
        };
        let _ = tx.send(GetCurrentThreadId());
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
        let _ = UnhookWindowsHookEx(h);
    });
    THREAD.store(rx.recv().unwrap_or(0), Ordering::Release);
}

/// winit registers the keyboard for raw input, and while a window of a process that does so is
/// in front, Windows skips that process's low-level keyboard hooks. egui doesn't use raw input
/// for keys, so drop the registration. Call on the UI thread once the window exists.
pub fn unblock() {
    use windows::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_REMOVE, RegisterRawInputDevices};
    let keyboard = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: RIDEV_REMOVE, hwndTarget: Default::default() };
    let _ = unsafe { RegisterRawInputDevices(&[keyboard], size_of::<RAWINPUTDEVICE>() as u32) };
}

pub fn stop() {
    let id = THREAD.swap(0, Ordering::AcqRel);
    if id != 0 {
        unsafe {
            let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

/// The outcome, once: see `RESULT`.
pub fn take() -> Option<Option<String>> {
    RESULT.lock().unwrap().take()
}

/// The `keys::parse` name of a non-modifier key, if shortcuts can use it.
fn name(vk: u32) -> Option<String> {
    let s = match vk {
        0x30..=0x39 | 0x41..=0x5A => return Some(char::from(vk as u8).to_string()),
        0x70..=0x87 => return Some(format!("F{}", vk - 0x6F)),
        _ => match VIRTUAL_KEY(vk as u16) {
            VK_SPACE => "Space",
            VK_TAB => "Tab",
            VK_RETURN => "Enter",
            VK_OEM_3 => "`",
            VK_INSERT => "Insert",
            VK_HOME => "Home",
            VK_END => "End",
            VK_PRIOR => "PageUp",
            VK_NEXT => "PageDown",
            VK_PAUSE => "Pause",
            _ => return None,
        },
    };
    Some(s.into())
}

/// Ctrl/Alt/Shift/Win names held down right now.
fn held() -> Vec<&'static str> {
    let down = |k: VIRTUAL_KEY| unsafe { GetAsyncKeyState(k.0 as i32) } < 0;
    [
        (down(VK_CONTROL), "Ctrl"),
        (down(VK_MENU), "Alt"),
        (down(VK_SHIFT), "Shift"),
        (down(VK_LWIN) || down(VK_RWIN), "Win"),
    ]
    .into_iter()
    .filter_map(|(on, n)| on.then_some(n))
    .collect()
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let msg = wparam.0 as u32;
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        if code == HC_ACTION as i32 && (msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN) && kb.dwExtraInfo != OURS {
            let mut result = RESULT.lock().unwrap();
            if result.is_some() {
                // Already recorded; swallow keys until the window removes the hook.
                return LRESULT(1);
            }
            let mods = held();
            let outcome = if kb.vkCode == VK_ESCAPE.0 as u32 && mods.is_empty() {
                Some(None)
            } else if let (false, Some(key)) = (mods.is_empty(), name(kb.vkCode)) {
                Some(Some(format!("{}+{key}", mods.join("+"))))
            } else {
                None // a lone key or a modifier: let it through
            };
            if let Some(o) = outcome {
                if mods.contains(&"Win") {
                    // Swallowing the key would make the coming Win release open Start; a dummy key press prevents that.
                    keybd_event(0xE8, 0, KEYBD_EVENT_FLAGS(0), OURS);
                    keybd_event(0xE8, 0, KEYEVENTF_KEYUP, OURS);
                }
                *result = Some(o);
                if let Some(ctx) = CTX.get() {
                    ctx.request_repaint();
                }
                return LRESULT(1);
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn key_names_parse_as_shortcuts() {
        for vk in [0x41, 0x5A, 0x30, 0x70, 0x87, 0x20, 0x09, 0x0D, 0xC0, 0x2D, 0x24, 0x23, 0x21, 0x22, 0x13] {
            let name = super::name(vk).unwrap();
            let hk = crate::keys::parse(&format!("Ctrl+{name}")).unwrap();
            assert_eq!(hk.vk, vk, "{name}");
        }
        assert_eq!(super::name(0x25), None); // Left arrow isn't supported by keys::parse
    }

    #[test]
    fn hook_records_injected_combo() {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        super::start();
        let keys = [VK_CONTROL, VK_MENU, VK_SHIFT, VK_F22];
        unsafe {
            for k in keys { keybd_event(k.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0); }
            for k in keys.iter().rev() { keybd_event(k.0 as u8, 0, KEYEVENTF_KEYUP, 0); }
        }
        let mut got = None;
        for _ in 0..100 {
            if let Some(o) = super::take() { got = Some(o); break; }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        super::stop();
        assert_eq!(got, Some(Some("Ctrl+Alt+Shift+F22".into())));
    }
}
