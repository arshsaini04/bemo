//! "Start with Windows" via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
//! Shared with `bemo-settings` through `#[path]`.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, w};

const RUN: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: windows::core::PCWSTR = w!("Bemo");

/// The Run value for this install: the quoted path of the `bemo.exe` next to the running exe
/// (bemo-settings sits next to it too).
fn command() -> Option<String> {
    let exe = std::env::current_exe().ok()?.with_file_name("bemo.exe");
    Some(format!("\"{}\"", exe.display()))
}

/// True only when the Run value points at this install, so a moved app doesn't show as enabled.
pub fn is_enabled() -> bool {
    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    let ok = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, RUN, NAME, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut len))
    } == ERROR_SUCCESS;
    let value = String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]);
    ok && command().is_some_and(|c| c.eq_ignore_ascii_case(&value))
}

pub fn set(enabled: bool) {
    unsafe {
        if enabled {
            let Some(cmd) = command() else { return };
            let value = HSTRING::from(cmd);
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
