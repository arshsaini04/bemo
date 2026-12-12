//! Global shortcut: `RegisterHotKey` for the press, plus a low-level keyboard
//! hook that exists **only while the disk is visible**, to detect release in hold mode.

use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::WM_APP_HOTKEY_UP;

pub const HOTKEY_ID: i32 = 1;

pub use crate::keys::{Hotkey, parse};

pub fn register(hwnd: HWND, hk: Hotkey) -> bool {
    unsafe { RegisterHotKey(Some(hwnd), HOTKEY_ID, hk.mods | MOD_NOREPEAT, hk.vk).is_ok() }
}

pub fn unregister(hwnd: HWND) {
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
    }
}

// ---- Release detection (hold mode) ----

static HOOK: AtomicIsize = AtomicIsize::new(0);
static TARGET: AtomicIsize = AtomicIsize::new(0);
static WATCH_VK: AtomicU32 = AtomicU32::new(0);
static WATCH_MODS: AtomicU32 = AtomicU32::new(0);

/// Installs the low-level hook. When the hotkey's key or any of its modifiers
/// goes up, it posts `WM_APP_HOTKEY_UP` to `hwnd` and removes itself.
pub fn watch_release(hwnd: HWND, hk: Hotkey) {
    if HOOK.load(Ordering::Acquire) != 0 {
        return;
    }
    TARGET.store(hwnd.0 as isize, Ordering::Release);
    WATCH_VK.store(hk.vk, Ordering::Release);
    WATCH_MODS.store(hk.mods.0, Ordering::Release);
    if let Ok(h) = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_proc), None, 0) } {
        HOOK.store(h.0 as isize, Ordering::Release);
    }
}

pub fn stop_watching() {
    let h = HOOK.swap(0, Ordering::AcqRel);
    if h != 0 {
        unsafe {
            let _ = UnhookWindowsHookEx(HHOOK(h as _));
        }
    }
}

fn is_watched(vk: u32) -> bool {
    if vk == WATCH_VK.load(Ordering::Acquire) {
        return true;
    }
    let mods = HOT_KEY_MODIFIERS(WATCH_MODS.load(Ordering::Acquire));
    let k = VIRTUAL_KEY(vk as u16);
    (mods.contains(MOD_CONTROL) && matches!(k, VK_CONTROL | VK_LCONTROL | VK_RCONTROL))
        || (mods.contains(MOD_ALT) && matches!(k, VK_MENU | VK_LMENU | VK_RMENU))
        || (mods.contains(MOD_SHIFT) && matches!(k, VK_SHIFT | VK_LSHIFT | VK_RSHIFT))
        || (mods.contains(MOD_WIN) && matches!(k, VK_LWIN | VK_RWIN))
}

unsafe extern "system" fn ll_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let msg = wparam.0 as u32;
            if msg == WM_KEYUP || msg == WM_SYSKEYUP {
                let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
                if is_watched(kb.vkCode) {
                    let hwnd = HWND(TARGET.load(Ordering::Acquire) as _);
                    let _ = PostMessageW(Some(hwnd), WM_APP_HOTKEY_UP, WPARAM(0), LPARAM(0));
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}
