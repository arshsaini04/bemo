//! Shortcut strings like "Alt+Shift+Space" to `RegisterHotKey` arguments.
//! Shared with `bemo-settings` through `#[path]`, so it must not use anything from the `bemo` crate.

use windows::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Clone, Copy, Debug)]
pub struct Hotkey {
    pub mods: HOT_KEY_MODIFIERS,
    pub vk: u32,
}

/// Parses strings like `"Ctrl+Alt+Space"` or `"Win+Shift+M"`.
pub fn parse(s: &str) -> Option<Hotkey> {
    let mut mods = HOT_KEY_MODIFIERS(0);
    let mut vk = None;
    for tok in s.split('+').map(|t| t.trim().to_ascii_lowercase()) {
        match tok.as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" | "super" | "meta" => mods |= MOD_WIN,
            key => vk = Some(key_to_vk(key)?),
        }
    }
    Some(Hotkey { mods, vk: vk? })
}

/// False for shortcuts that would eat ordinary typing, like `A` or `Shift+A`: they need Ctrl, Alt or Win,
/// unless the key is F1–F24, which types nothing.
pub fn typing_safe(hk: &Hotkey) -> bool {
    hk.mods.0 & (MOD_CONTROL | MOD_ALT | MOD_WIN).0 != 0 || (VK_F1.0 as u32..=VK_F24.0 as u32).contains(&hk.vk)
}

fn key_to_vk(key: &str) -> Option<u32> {
    let b = key.as_bytes();
    if b.len() == 1 && b[0].is_ascii_alphanumeric() {
        return Some(b[0].to_ascii_uppercase() as u32);
    }
    if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n)
    {
        return Some(VK_F1.0 as u32 + n - 1);
    }
    let vk = match key {
        "space" => VK_SPACE,
        "tab" => VK_TAB,
        "enter" | "return" => VK_RETURN,
        "backquote" | "`" | "grave" => VK_OEM_3,
        "insert" => VK_INSERT,
        "home" => VK_HOME,
        "end" => VK_END,
        "pageup" => VK_PRIOR,
        "pagedown" => VK_NEXT,
        "pause" => VK_PAUSE,
        _ => return None,
    };
    Some(vk.0 as u32)
}


#[cfg(test)]
mod tests {
    use super::{parse, typing_safe};

    #[test]
    fn shift_only_shortcuts_are_unsafe() {
        let safe = |s: &str| typing_safe(&parse(s).unwrap());
        assert!(!safe("Shift+A"));
        assert!(!safe("A"));
        assert!(!safe("Shift+Space"));
        assert!(safe("Shift+F12"));
        assert!(safe("Ctrl+A"));
        assert!(safe("Win+Space"));
        assert!(safe("Alt+Shift+Space"));
    }
}
