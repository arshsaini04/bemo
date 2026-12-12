//! System tray icon and its context menu.

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::WM_APP_TRAY;

pub const ID_SETTINGS: usize = 100;
pub const ID_RELOAD: usize = 101;
pub const ID_PAUSE: usize = 102;
pub const ID_AUTOSTART: usize = 103;
pub const ID_QUIT: usize = 104;

/// The exe's own icon (resource 1, see build.rs) at the small-icon size, so the tray isn't a blurry
/// downscale. LR_SHARED: the system caches it, so repeated calls don't leak and it is never destroyed.
fn icon() -> HICON {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let (cx, cy) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        LoadImageW(Some(hinst.into()), PCWSTR(1 as _), IMAGE_ICON, cx, cy, LR_SHARED)
            .map(|h| HICON(h.0))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or_default()
    }
}

fn nid(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut n = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_APP_TRAY,
        hIcon: icon(),
        ..Default::default()
    };
    let tip: Vec<u16> = "Bemo".encode_utf16().collect();
    n.szTip[..tip.len()].copy_from_slice(&tip);
    n
}

pub fn add(hwnd: HWND) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid(hwnd));
    }
}

pub fn remove(hwnd: HWND) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid(hwnd));
    }
}

/// Shows the context menu at the cursor and returns the chosen command id (0 = none).
pub fn show_menu(hwnd: HWND, paused: bool, autostart: bool) -> usize {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        let check = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
        let items: [(MENU_ITEM_FLAGS, usize, PCWSTR); 6] = [
            (MF_STRING, ID_SETTINGS, w!("Settings…")),
            (MF_STRING, ID_RELOAD, w!("Reload config")),
            (MF_STRING | check(paused), ID_PAUSE, w!("Pause shortcut")),
            (MF_STRING | check(autostart), ID_AUTOSTART, w!("Start with Windows")),
            (MF_SEPARATOR, 0, PCWSTR::null()),
            (MF_STRING, ID_QUIT, w!("Quit Bemo")),
        ];
        for (flags, id, text) in items {
            let _ = AppendMenuW(menu, flags, id, text);
        }
        let mut pt = POINT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt);
        // Required so the menu closes when the user clicks elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        );
        // Documented workaround (KB135788): without it the menu sometimes won't dismiss the next time.
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        cmd.0 as usize
    }
}
