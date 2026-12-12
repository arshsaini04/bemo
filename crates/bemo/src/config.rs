//! `%APPDATA%\Bemo\config.toml`: a tiny flat `key = value` file.
//! It is parsed by hand to keep dependencies and binary size down.
//! Shared with `bemo-settings` through `#[path]`, so it must not use anything from the `bemo` crate.

use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Hold,
    Toggle,
    Both,
}

/// Names of the bottom-arc toggles in config order: Wi-Fi, Bluetooth, speaker mute, mic mute, brightness.
pub const TOGGLE_NAMES: [&str; 5] = ["wifi", "bluetooth", "mute", "mic", "brightness"];

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub hotkey: String,
    pub mode: Mode,
    /// Disk diameter in px at 100% scaling.
    pub size: u32,
    /// Percent per wheel notch.
    pub volume_step: u32,
    /// Seconds per wheel notch.
    pub seek_step: u32,
    /// Percent per wheel notch.
    pub brightness_step: u32,
    /// Which toggles the bottom arc shows, in `TOGGLE_NAMES` order.
    pub toggles: [bool; 5],
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: "Alt+Shift+Space".into(),
            mode: Mode::Both,
            size: 280,
            volume_step: 2,
            seek_step: 5,
            brightness_step: 5,
            toggles: [true; 5],
        }
    }
}

pub fn path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| ".".into());
    base.join("Bemo").join("config.toml")
}

/// Loads the config, writing the default file first if none exists.
pub fn load() -> Config {
    match std::fs::read_to_string(path()) {
        Ok(t) => parse(&t),
        Err(_) => {
            let cfg = Config::default();
            let _ = save(&cfg);
            cfg
        }
    }
}

pub fn save(cfg: &Config) -> std::io::Result<()> {
    let p = path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&p, render(cfg))
}

pub fn render(cfg: &Config) -> String {
    let mode = match cfg.mode {
        Mode::Hold => "hold",
        Mode::Toggle => "toggle",
        Mode::Both => "both",
    };
    let toggles: Vec<&str> = TOGGLE_NAMES.iter().zip(cfg.toggles).filter(|(_, on)| *on).map(|(n, _)| *n).collect();
    format!(
        r#"# Bemo configuration. Edit with Settings in the tray menu, or by hand and then "Reload config".

# Shortcut: modifiers (Ctrl, Alt, Shift, Win) + one key, e.g. "Alt+Shift+Space", "Ctrl+Alt+M", "Ctrl+F12"
hotkey = "{}"

# hold   = show while held, release to hide
# toggle = press to open, press again / Esc / click outside to close
# both   = a quick tap toggles, holding works like hold
mode = "{mode}"

# Disk diameter in pixels at 100% display scaling (160-600)
size = {}

# Per wheel notch: volume and brightness in percent (1-25), seek in seconds (1-60)
volume_step = {}
seek_step = {}
brightness_step = {}

# Toggles on the bottom arc, any of: {}
toggles = "{}"
"#,
        cfg.hotkey,
        cfg.size,
        cfg.volume_step,
        cfg.seek_step,
        cfg.brightness_step,
        TOGGLE_NAMES.join(", "),
        toggles.join(", "),
    )
}

pub fn parse(text: &str) -> Config {
    let mut cfg = Config::default();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim().trim_matches('"');
        let num = |lo: u32, hi: u32| v.parse::<u32>().ok().map(|n| n.clamp(lo, hi));
        match k.trim() {
            "hotkey" => cfg.hotkey = v.to_string(),
            "mode" => {
                cfg.mode = match v.to_ascii_lowercase().as_str() {
                    "hold" => Mode::Hold,
                    "toggle" => Mode::Toggle,
                    _ => Mode::Both,
                }
            }
            "size" => cfg.size = num(160, 600).unwrap_or(cfg.size),
            "volume_step" => cfg.volume_step = num(1, 25).unwrap_or(cfg.volume_step),
            "seek_step" => cfg.seek_step = num(1, 60).unwrap_or(cfg.seek_step),
            "brightness_step" => cfg.brightness_step = num(1, 25).unwrap_or(cfg.brightness_step),
            "toggles" => {
                let names: Vec<String> = v.split(',').map(|t| t.trim().to_ascii_lowercase()).collect();
                cfg.toggles = TOGGLE_NAMES.map(|n| names.iter().any(|t| t == n));
            }
            _ => {}
        }
    }
    cfg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_round_trips() {
        let cfg = Config {
            hotkey: "Ctrl+F12".into(),
            mode: Mode::Hold,
            size: 320,
            volume_step: 4,
            seek_step: 10,
            brightness_step: 10,
            toggles: [true, false, true, false, false],
        };
        assert_eq!(parse(&render(&cfg)), cfg);
        assert_eq!(parse(&render(&Config::default())), Config::default());
        // Old files without the new keys keep the defaults.
        assert_eq!(parse("hotkey = \"Alt+Shift+Space\"\nmode = \"both\"\nsize = 280\n"), Config::default());
    }
}
