//! "Start with Windows" via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
//! Shared with `bemo-settings` through `#[path]`.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, w};

const RUN: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: windows::core::PCWSTR = w!("Bemo");

pub fn is_enabled() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, NAME, RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS }
}

pub fn set(enabled: bool) {
    unsafe {
        if enabled {
            // Also called from bemo-settings, which sits next to bemo.exe.
            let Ok(exe) = std::env::current_exe().map(|p| p.with_file_name("bemo.exe")) else { return };
            let value = HSTRING::from(format!("\"{}\"", exe.display()));
            let bytes = std::slice::from_raw_parts(value.as_ptr() as *const u8, (value.len() + 1) * 2);
            let _ = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                NAME,
                REG_SZ.0,
                Some(bytes.as_ptr() as _),
                bytes.len() as u32,
            );
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME);
        }
    }
}
