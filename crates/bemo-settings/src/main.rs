//! Bemo's settings window: a separate egui process, so its memory is only used while it's open.
//! Saves `config.toml`, then runs `bemo.exe`, which (single instance) tells the running Bemo to reload.
//! Look: the Astryx design system, dark mode: its tokens, and its settings-template layout
//! (titled sections, rows of label + description with the control on the right).

#![windows_subsystem = "windows"]

#[path = "../../bemo/src/autostart.rs"]
mod autostart;
#[path = "../../bemo/src/config.rs"]
mod config;
#[path = "../../bemo/src/keys.rs"]
mod keys;
mod recorder;

use std::sync::Arc;

use config::{Config, Mode};
use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

const TITLE: &str = "Bemo Settings";

// Astryx Core dark tokens. Translucent ones are pre-blended over the card surface: egui has no CSS alpha stack.
const ACCENT: Color32 = Color32::from_rgb(0x01, 0x71, 0xE3); // --color-accent
const ON_ACCENT: Color32 = Color32::WHITE; // --color-on-accent
const ACCENT_TEXT: Color32 = Color32::from_rgb(0x3E, 0x9E, 0xFB); // --color-text-accent
const ACCENT_CONTAINER: Color32 = Color32::from_rgb(0x17, 0x38, 0x5A); // --color-accent-muted
const ON_ACCENT_CONTAINER: Color32 = Color32::from_rgb(0xAF, 0xD7, 0xFF); // --color-text-blue
const WINDOW: Color32 = Color32::from_rgb(0x11, 0x11, 0x12); // --color-background-body
const BAR: Color32 = Color32::from_rgb(0x18, 0x18, 0x1A);
const SURFACE: Color32 = Color32::from_rgb(0x1F, 0x1F, 0x22); // --color-background-card
const RAISED: Color32 = Color32::from_rgb(0x28, 0x29, 0x2C); // --color-background-popover
const HOVER: Color32 = Color32::from_rgb(0x33, 0x34, 0x37); // popover + --color-overlay-hover
const TEXT: Color32 = Color32::from_rgb(0xDF, 0xE2, 0xE5); // --color-text-primary
const MUTED: Color32 = Color32::from_rgb(0xB0, 0xB5, 0xBB); // --color-text-secondary
const STROKE: Color32 = Color32::from_rgb(0x34, 0x34, 0x37); // --color-border
const STROKE_STRONG: Color32 = Color32::from_rgb(0x49, 0x4D, 0x53); // --color-border-emphasized
const CONTROL: Color32 = Color32::from_rgb(0x66, 0x6A, 0x70); // --color-border-control
const WARNING: Color32 = Color32::from_rgb(0xFB, 0xCE, 0x03); // --color-text-warning
const WARNING_CONTAINER: Color32 = Color32::from_rgb(0x50, 0x40, 0x1A); // --color-warning-muted
const ON_WARNING_CONTAINER: Color32 = WARNING; // --color-on-warning-muted

// --radius-inner / -element / -container and --size-element-sm / -md.
const R_INNER: u8 = 4;
const R_ELEMENT: u8 = 8;
const R_CONTAINER: u8 = 12;
const H_SM: f32 = 28.0;
const H_MD: f32 = 32.0;

const TOGGLES: [(&str, Icon); 5] = [
    ("Wi-Fi", Icon::Wifi),
    ("Bluetooth", Icon::Bluetooth),
    ("Speaker", Icon::Speaker),
    ("Mic", Icon::Mic),
    ("Brightness", Icon::Sun),
];

fn main() -> eframe::Result {
    // One window at a time: a second launch brings the open one forward. A named mutex, not the
    // window title, decides, so an unrelated window titled "Bemo Settings" can't stop it opening.
    let _mutex = unsafe {
        use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
        use windows::Win32::System::Threading::CreateMutexW;
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow};
        let m = CreateMutexW(None, true, windows::core::w!("Local\\Bemo.Settings"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(h) = FindWindowW(None, &windows::core::HSTRING::from(TITLE)) {
                let _ = ShowWindow(h, SW_RESTORE);
                let _ = SetForegroundWindow(h);
            }
            return Ok(());
        }
        m
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([520.0, 520.0]) // the height is fitted to the content on the first frame
            .with_resizable(false)
            .with_maximize_button(false)
            // Raw 64x64 RGBA from assets/make-icon.ps1: eframe is built without a PNG decoder.
            .with_icon(egui::IconData { rgba: include_bytes!("../../../assets/icon-64.rgba").to_vec(), width: 64, height: 64 }),
        ..Default::default()
    };
    eframe::run_native(TITLE, options, Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx)))))
}

struct App {
    cfg: Config,
    /// The shortcut Bemo has registered now; it's "taken" by Bemo itself, so it's never flagged.
    saved_hotkey: String,
    autostart: bool,
    recording: bool,
    /// The shortcut last checked, and the warning for it.
    checked: (String, Option<&'static str>),
    error: Option<String>,
}

impl App {
    fn new(ctx: &egui::Context) -> Self {
        style(ctx);
        let _ = recorder::CTX.set(ctx.clone());
        recorder::unblock();
        let cfg = config::load();
        Self {
            saved_hotkey: cfg.hotkey.clone(),
            cfg,
            autostart: autostart::is_enabled(),
            recording: false,
            checked: (String::new(), None),
            error: None,
        }
    }

    fn save(&mut self) -> Result<(), String> {
        if let Some(w) = self.warning() {
            // Bemo couldn't register it, or it would block typing: fix the shortcut first.
            return Err(w.into());
        }
        config::save(&self.cfg).map_err(|e| format!("Couldn't save the config: {e}"))?;
        if self.autostart != autostart::is_enabled() {
            autostart::set(self.autostart);
        }
        // Bemo is single-instance: launching it again makes the running copy reload (or starts it).
        // --reload stops the running copy from opening Settings again.
        let exe = std::env::current_exe().map(|p| p.with_file_name("bemo.exe"));
        exe.and_then(|exe| std::process::Command::new(exe).arg("--reload").spawn())
            .map(drop)
            .map_err(|e| format!("Saved, but couldn't reach bemo.exe: {e}"))
    }

    /// Keeps the recording hook alive exactly while Record is on: the next key with at least one
    /// modifier becomes the shortcut, Esc cancels.
    fn record(&mut self) {
        if !self.recording {
            return recorder::stop();
        }
        recorder::start();
        if let Some(outcome) = recorder::take() {
            recorder::stop();
            self.recording = false;
            if let Some(combo) = outcome {
                self.cfg.hotkey = combo;
            }
        }
    }

    fn warning(&mut self) -> Option<&'static str> {
        if self.checked.0 != self.cfg.hotkey {
            self.checked = (self.cfg.hotkey.clone(), check(&self.cfg.hotkey, &self.saved_hotkey));
        }
        self.checked.1
    }
}

/// `None` when the shortcut is free (or already Bemo's).
fn check(hotkey: &str, bemos: &str) -> Option<&'static str> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey};
    let Some(hk) = keys::parse(hotkey) else { return Some("Not a valid shortcut. Record a new one.") };
    if !keys::typing_safe(&hk) {
        return Some("Add Ctrl, Alt or Win: without one, this shortcut would block typing in every app.");
    }
    if keys::parse(bemos).is_some_and(|b| (b.mods, b.vk) == (hk.mods, hk.vk)) {
        return None;
    }
    // Registering it for a moment is the only way to know whether another app owns it.
    unsafe {
        if RegisterHotKey(None, 0xB33, hk.mods | MOD_NOREPEAT, hk.vk).is_ok() {
            let _ = UnregisterHotKey(None, 0xB33);
            None
        } else {
            Some("Already used by another app. Record a different shortcut.")
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        self.record();

        egui::Panel::bottom("footer")
            .exact_size(FOOTER)
            .frame(egui::Frame::new().fill(BAR).stroke(Stroke::new(1.0, STROKE)).inner_margin(Margin::symmetric(20, 0)))
            .show(ui, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if button(ui, "Save", true, vec2(72.0, H_MD)).clicked() {
                        match self.save() {
                            Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                            Err(e) => self.error = Some(e),
                        }
                    }
                    if button(ui, "Cancel", false, vec2(80.0, H_MD)).clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if let Some(e) = &self.error {
                        ui.label(text(e, 12.0, WARNING));
                    }
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(WINDOW).inner_margin(Margin::symmetric(20, 16)))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                section(ui, "Activation", None, |ui| self.trigger_card(ui));
                section(ui, "Disk", None, |ui| self.disk_card(ui));
                let on = self.cfg.toggles.iter().filter(|t| **t).count();
                section(ui, "Quick toggles", Some(format!("{on} of 5 shown")), |ui| self.toggles_card(ui));
                section(ui, "System", None, |ui| {
                    row(ui, |ui| {
                        labeled(ui, "Start with Windows", "Launch Bemo when you sign in");
                        right(ui, |ui| switch(ui, &mut self.autostart));
                    })
                });
                // Size the window to its content: no empty band, and room for the warning banner when it shows.
                let want = ui.min_rect().bottom() + 16.0 + FOOTER;
                let have = ctx.input(|i| i.viewport().inner_rect).map_or(want, |r| r.height());
                if (want - have).abs() > 0.5 {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(520.0, want)));
                }
            });
    }
}

impl App {
    fn trigger_card(&mut self, ui: &mut Ui) {
        let warning = if self.recording { None } else { self.warning() };
        row(ui, |ui| {
            labeled(ui, "Shortcut", "Opens the disk from any app");
            right(ui, |ui| {
                if button(ui, if self.recording { "Stop" } else { "Record" }, false, vec2(0.0, H_SM)).clicked() {
                    self.recording = !self.recording;
                }
                if self.recording {
                    recording_pill(ui);
                } else {
                    keycaps(ui, &self.cfg.hotkey, warning.is_some());
                }
            });
        });
        if let Some(w) = warning {
            banner(ui, w);
        }
        divider(ui);
        row(ui, |ui| {
            let hint = match self.cfg.mode {
                Mode::Hold => "Shown while the shortcut is held",
                Mode::Toggle => "Press once to open, again to close",
                Mode::Both => "Tap to toggle, hold to peek",
            };
            labeled(ui, "Activation mode", hint);
            right(ui, |ui| segmented(ui, &mut self.cfg.mode));
        });
    }

    fn disk_card(&mut self, ui: &mut Ui) {
        row(ui, |ui| {
            labeled(ui, "Size", "Diameter on screen");
            right(ui, |ui| {
                ui.add_sized([52.0, 16.0], egui::Label::new(mono(&format!("{}px", self.cfg.size), TEXT)));
                slider(ui, &mut self.cfg.size, 160, 600, 10, 180.0);
            });
        });
        divider(ui);
        row(ui, |ui| labeled(ui, "Scroll steps", "How far one mouse-wheel tick moves each control"));
        ui.columns(3, |cols| {
            let fields = [
                ("Volume", "1–25%", "%", &mut self.cfg.volume_step, 25),
                ("Seek", "1–60s", "s", &mut self.cfg.seek_step, 60),
                ("Brightness", "1–25%", "%", &mut self.cfg.brightness_step, 25),
            ];
            for (ui, (label, range, unit, value, max)) in cols.iter_mut().zip(fields) {
                stepper(ui, label, range, unit, value, max);
            }
        });
    }

    fn toggles_card(&mut self, ui: &mut Ui) {
        ui.label(text("Shown around the disk. Click to turn one on or off.", 12.0, MUTED));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
            for (i, (label, icon)) in TOGGLES.into_iter().enumerate() {
                chip(ui, label, icon, &mut self.cfg.toggles[i]);
            }
        });
    }
}

// ---- Layout helpers ----

const FOOTER: f32 = 56.0;

/// A section heading (with an optional note on the right) over a card, like Astryx's settings template.
fn section(ui: &mut Ui, title: &str, note: Option<String>, add: impl FnOnce(&mut Ui)) {
    if ui.min_rect().height() > 0.0 {
        ui.add_space(8.0); // --spacing-4 between sections, with the 8 px item spacing
    }
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(title).family(FontFamily::Name("semibold".into())).size(14.0).color(TEXT));
        if let Some(note) = note {
            right(ui, |ui| ui.label(text(&note, 12.0, MUTED)));
        }
    });
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, STROKE))
        .corner_radius(R_CONTAINER)
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 10.0;
            add(ui);
        });
}

/// A full-width row with its content vertically centered, at least --size-element-md tall.
fn row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) {
    ui.allocate_ui_with_layout(vec2(ui.available_width(), H_MD), egui::Layout::left_to_right(egui::Align::Center), add);
}

/// A row's label in primary text over its description in secondary text.
fn labeled(ui: &mut Ui, title: &str, hint: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(strong(title));
        ui.label(text(hint, 12.0, MUTED));
    });
}

fn right<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add);
}

fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, STROKE);
}

fn text(s: &str, size: f32, color: Color32) -> egui::RichText {
    egui::RichText::new(s).size(size).color(color)
}

fn strong(s: &str) -> egui::RichText {
    egui::RichText::new(s).family(FontFamily::Name("semibold".into())).size(13.0).color(TEXT)
}

fn mono(s: &str, color: Color32) -> egui::RichText {
    egui::RichText::new(s).monospace().color(color)
}

// ---- Widgets ----

/// Accent (primary) or raised (secondary) button. A zero width sizes it to the text.
fn button(ui: &mut Ui, label: &str, primary: bool, size: egui::Vec2) -> egui::Response {
    let label = if primary { strong(label).color(ON_ACCENT) } else { text(label, 13.0, TEXT) };
    let b = egui::Button::new(label)
        .fill(if primary { ACCENT } else { RAISED })
        .stroke(if primary { Stroke::NONE } else { Stroke::new(1.0, STROKE_STRONG) })
        .corner_radius(R_ELEMENT)
        .min_size(size);
    ui.add(b)
}

/// The shortcut as key caps: [Alt] + [Shift] + [Space]. Amber border when it conflicts.
fn keycaps(ui: &mut Ui, hotkey: &str, conflict: bool) {
    egui::Frame::new()
        .fill(WINDOW)
        .stroke(Stroke::new(1.0, if conflict { WARNING } else { STROKE }))
        .corner_radius(R_ELEMENT)
        .inner_margin(Margin::symmetric(4, 2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.horizontal(|ui| {
                // These sit in right-aligned rows, where egui lays out right to left: add items last-first.
                let keys: Vec<&str> = hotkey.split('+').map(str::trim).collect();
                for (i, key) in keys.iter().rev().enumerate() {
                    if i > 0 {
                        ui.label(text("+", 12.0, MUTED));
                    }
                    egui::Frame::new()
                        .fill(RAISED)
                        .stroke(Stroke::new(1.0, STROKE_STRONG))
                        .corner_radius(R_INNER)
                        .inner_margin(Margin::symmetric(6, 1))
                        .show(ui, |ui| ui.label(mono(key, TEXT)));
                }
            });
        });
}

fn recording_pill(ui: &mut Ui) {
    egui::Frame::new()
        .fill(ACCENT_CONTAINER)
        .stroke(Stroke::new(1.0, ACCENT))
        .corner_radius(R_ELEMENT)
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                // Right to left (see `keycaps`): Esc hint, text, dot.
                ui.label(text("Esc", 12.0, ACCENT_TEXT));
                ui.label(mono("Press keys…", ON_ACCENT_CONTAINER));
                let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, ACCENT);
            });
        });
}

fn banner(ui: &mut Ui, message: &str) {
    egui::Frame::new()
        .fill(WARNING_CONTAINER)
        .stroke(Stroke::NONE)
        .corner_radius(R_ELEMENT)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                paint_icon(ui, r, Icon::Warning, WARNING);
                ui.label(text(message, 12.0, ON_WARNING_CONTAINER));
            });
        });
}

/// Hold / Toggle / Both; the selected segment is one surface step up.
fn segmented(ui: &mut Ui, mode: &mut Mode) {
    egui::Frame::new()
        .fill(WINDOW)
        .stroke(Stroke::new(1.0, STROKE))
        .corner_radius(R_ELEMENT)
        .inner_margin(2)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                // Right to left (see `keycaps`).
                for (m, name) in [(Mode::Both, "Both"), (Mode::Toggle, "Toggle"), (Mode::Hold, "Hold")] {
                    let on = *mode == m;
                    let font = if on { FontFamily::Name("semibold".into()) } else { FontFamily::Proportional };
                    let label = egui::RichText::new(name).family(font).size(12.5).color(if on { TEXT } else { MUTED });
                    let b = egui::Button::new(label)
                        .fill(if on { RAISED } else { Color32::TRANSPARENT })
                        .stroke(if on { Stroke::new(1.0, STROKE_STRONG) } else { Stroke::NONE })
                        .corner_radius(R_INNER)
                        .min_size(vec2(48.0, 24.0));
                    if ui.add(b).clicked() {
                        *mode = m;
                    }
                }
            });
        });
}

/// A 4 px track with an accent fill and a round thumb; click or drag anywhere on it.
fn slider(ui: &mut Ui, value: &mut u32, min: u32, max: u32, step: u32, width: f32) {
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 16.0), Sense::click_and_drag());
    let r = 7.0;
    let (x0, x1) = (rect.left() + r, rect.right() - r);
    if let Some(p) = resp.interact_pointer_pos() {
        let t = ((p.x - x0) / (x1 - x0)).clamp(0.0, 1.0);
        let v = min as f32 + t * (max - min) as f32;
        *value = ((v / step as f32).round() as u32 * step).clamp(min, max);
    }
    let t = (*value - min) as f32 / (max - min) as f32;
    let x = egui::lerp(x0..=x1, t);
    let y = rect.center().y;
    let p = ui.painter();
    p.rect_filled(Rect::from_min_max(pos2(rect.left(), y - 2.0), pos2(rect.right(), y + 2.0)), 2.0, STROKE_STRONG);
    p.rect_filled(Rect::from_min_max(pos2(rect.left(), y - 2.0), pos2(x, y + 2.0)), 2.0, ACCENT);
    let hot = resp.hovered() || resp.dragged();
    p.circle(pos2(x, y), r, ACCENT, Stroke::new(if hot { 2.0 } else { 3.0 }, SURFACE));
}

/// One scroll step: label and range on top, − value + below.
fn stepper(ui: &mut Ui, label: &str, range: &str, unit: &str, value: &mut u32, max: u32) {
    egui::Frame::new()
        .fill(WINDOW)
        .stroke(Stroke::new(1.0, STROKE))
        .corner_radius(R_ELEMENT)
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                ui.label(text(label, 12.0, MUTED));
                right(ui, |ui| ui.label(text(range, 12.0, MUTED)));
            });
            let row = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 24.0), row, |ui| {
                // No button padding: the 24 px squares must stay 24 px, or the three steppers overflow the card.
                ui.spacing_mut().button_padding = vec2(0.0, 0.0);
                let small = |ui: &mut Ui, s: &str| {
                    let b = egui::Button::new(text(s, 13.0, TEXT)).fill(RAISED).stroke(Stroke::new(1.0, STROKE_STRONG)).corner_radius(R_INNER);
                    ui.add_sized([24.0, 24.0], b).clicked()
                };
                if small(ui, "−") {
                    *value = value.saturating_sub(1).max(1);
                }
                let w = ui.available_width() - 24.0 - ui.spacing().item_spacing.x;
                ui.add_sized([w, 24.0], egui::Label::new(mono(&format!("{value}{unit}"), TEXT)));
                if small(ui, "+") {
                    *value = (*value + 1).min(max);
                }
            });
        });
}

/// A toggle chip: icon + label; accent-tinted when on, outlined and muted when off.
fn chip(ui: &mut Ui, label: &str, icon: Icon, on: &mut bool) {
    let galley = ui.painter().layout_no_wrap(label.to_owned(), FontId::proportional(12.5), Color32::PLACEHOLDER);
    let size = vec2(8.0 + 16.0 + 6.0 + galley.size().x + 10.0, H_SM);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let state = *on;
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, state, label));
    let (fill, border, fg, icon_fg) = match (*on, resp.hovered()) {
        (true, _) => (ACCENT_CONTAINER, ACCENT, ON_ACCENT_CONTAINER, ACCENT_TEXT),
        (false, true) => (HOVER, CONTROL, TEXT, TEXT),
        (false, false) => (Color32::TRANSPARENT, STROKE_STRONG, MUTED, MUTED),
    };
    let p = ui.painter();
    p.rect(rect, f32::from(R_ELEMENT), fill, Stroke::new(1.0, border), StrokeKind::Inside);
    let icon_rect = Rect::from_center_size(pos2(rect.left() + 8.0 + 8.0, rect.center().y), vec2(16.0, 16.0));
    paint_icon(ui, icon_rect, icon, icon_fg);
    ui.painter().galley(pos2(icon_rect.right() + 6.0, rect.center().y - galley.size().y / 2.0), galley, fg);
}

/// Windows 11 style on/off switch.
fn switch(ui: &mut Ui, on: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(36.0, 20.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let state = *on;
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, true, state, "Start with Windows"));
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.1);
    let r = rect.height() / 2.0;
    let p = ui.painter();
    if *on {
        p.rect_filled(rect, r, ACCENT);
    } else {
        p.rect(rect, r, RAISED, Stroke::new(1.0, CONTROL), StrokeKind::Inside);
    }
    let x = egui::lerp((rect.left() + r)..=(rect.right() - r), t);
    p.circle_filled(pos2(x, rect.center().y), 6.0, if *on { ON_ACCENT } else { MUTED });
    resp
}

// ---- Icons: the design's 16×16 line icons, drawn as strokes ----

#[derive(Clone, Copy)]
enum Icon {
    Wifi,
    Bluetooth,
    Speaker,
    Mic,
    Sun,
    Warning,
}

fn paint_icon(ui: &Ui, rect: Rect, icon: Icon, color: Color32) {
    let k = rect.width() / 16.0;
    let at = |x: f32, y: f32| rect.min + vec2(x, y) * k;
    let stroke = Stroke::new(1.5 * k.max(0.85), color);
    let p = ui.painter();
    let arc = |cx: f32, cy: f32, r: f32, from: f32, to: f32| -> Vec<Pos2> {
        (0..=12).map(|i| {
            let a = egui::lerp(from..=to, i as f32 / 12.0).to_radians();
            at(cx + r * a.cos(), cy + r * a.sin())
        }).collect()
    };
    let line = |pts: &[(f32, f32)]| egui::Shape::line(pts.iter().map(|&(x, y)| at(x, y)).collect(), stroke);
    match icon {
        Icon::Wifi => {
            p.add(egui::Shape::line(arc(8.0, 12.5, 8.5, -135.0, -45.0), stroke));
            p.add(egui::Shape::line(arc(8.0, 12.5, 4.5, -135.0, -45.0), stroke));
            p.circle_filled(at(8.0, 12.5), 1.0 * k, color);
        }
        Icon::Bluetooth => {
            p.add(line(&[(5.0, 4.5), (11.0, 10.5), (8.0, 13.5), (8.0, 2.5), (11.0, 5.5), (5.0, 11.5)]));
        }
        Icon::Speaker => {
            p.add(egui::Shape::closed_line([(3.0, 6.5), (5.5, 6.5), (9.0, 3.5), (9.0, 12.5), (5.5, 9.5), (3.0, 9.5)].iter().map(|&(x, y)| at(x, y)).collect(), stroke));
            p.add(egui::Shape::line(arc(9.5, 8.0, 2.5, -45.0, 45.0), stroke));
            p.add(egui::Shape::line(arc(9.5, 8.0, 4.5, -45.0, 45.0), stroke));
        }
        Icon::Mic => {
            p.rect_stroke(Rect::from_min_max(at(6.0, 2.5), at(10.0, 9.0)), 2.0 * k, stroke, StrokeKind::Middle);
            p.add(egui::Shape::line(arc(8.0, 7.5, 4.0, 180.0, 0.0), stroke));
            p.add(line(&[(8.0, 11.5), (8.0, 14.0)]));
        }
        Icon::Sun => {
            p.circle_stroke(at(8.0, 8.0), 3.0 * k, stroke);
            for i in 0..8 {
                let a = (i as f32 * 45.0).to_radians();
                let (c, s) = (a.cos(), a.sin());
                p.add(line(&[(8.0 + 5.0 * c, 8.0 + 5.0 * s), (8.0 + 6.2 * c, 8.0 + 6.2 * s)]));
            }
        }
        Icon::Warning => {
            p.add(egui::Shape::closed_line(vec![at(8.0, 2.2), at(14.2, 13.2), at(1.8, 13.2)], stroke));
            p.add(line(&[(8.0, 6.2), (8.0, 9.4)]));
            p.circle_filled(at(8.0, 11.4), 0.9 * k, color);
        }
    }
}

/// Fonts (Segoe UI, its Semibold, Cascadia Mono) and the dark token palette for egui's own widgets.
fn style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    let mut add = |name: &str, files: &[&str], family: FontFamily| {
        if let Some(bytes) = files.iter().find_map(|f| std::fs::read(format!(r"{windir}\Fonts\{f}")).ok()) {
            let mut data = egui::FontData::from_owned(bytes);
            if family != FontFamily::Monospace {
                // Segoe UI's tall ascent sits its letters low in egui's line box; lift them to the optical center.
                data = data.tweak(egui::FontTweak { y_offset_factor: -0.1, ..Default::default() });
            }
            fonts.font_data.insert(name.into(), Arc::new(data));
            fonts.families.entry(family).or_default().insert(0, name.into());
        }
    };
    add("ui", &["segoeui.ttf"], FontFamily::Proportional);
    add("ui-semibold", &["seguisb.ttf", "segoeui.ttf"], FontFamily::Name("semibold".into()));
    add("mono", &["CascadiaMono.ttf", "consola.ttf"], FontFamily::Monospace);
    // Fallbacks (egui's built-in fonts) for glyphs the Windows fonts lack.
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    fonts.families.entry(FontFamily::Name("semibold".into())).or_default().extend(fallback);
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |s| {
        use egui::TextStyle;
        s.text_styles = [
            (TextStyle::Heading, FontId::proportional(15.0)),
            (TextStyle::Body, FontId::proportional(13.0)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Small, FontId::proportional(11.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
        s.spacing.button_padding = vec2(10.0, 4.0);
        let v = &mut s.visuals;
        v.panel_fill = WINDOW;
        v.window_fill = WINDOW;
        v.selection.bg_fill = ACCENT;
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.warn_fg_color = WARNING;
        let w = &mut v.widgets;
        for (state, fill) in [(&mut w.inactive, RAISED), (&mut w.hovered, HOVER), (&mut w.active, HOVER), (&mut w.open, RAISED)] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.corner_radius = CornerRadius::same(R_ELEMENT);
            state.fg_stroke.color = TEXT;
            state.expansion = 0.0;
        }
        // egui insets a button's content by its state's stroke width, so every state keeps 1 px or buttons shift on hover.
        w.inactive.bg_stroke = Stroke::new(1.0, STROKE);
        w.open.bg_stroke = Stroke::new(1.0, STROKE);
        w.hovered.bg_stroke = Stroke::new(1.0, STROKE_STRONG);
        w.active.bg_stroke = Stroke::new(1.0, ACCENT);
        w.noninteractive.fg_stroke.color = TEXT;
    });
}

#[cfg(test)]
mod tests {
    use super::check;

    #[test]
    fn flags_a_shortcut_another_thread_owns() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_SHIFT};
        let combo = "Ctrl+Alt+Shift+F23"; // unlikely to be taken on any machine
        assert_eq!(check(combo, "Alt+Shift+Space"), None);
        // A hotkey belongs to the thread that registered it, so this stands in for "another app".
        let (tx, rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let owner = std::thread::spawn(move || unsafe {
            tx.send(RegisterHotKey(None, 7, MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x86).is_ok()).unwrap(); // VK_F23
            done_rx.recv().unwrap();
            let _ = UnregisterHotKey(None, 7);
        });
        assert!(rx.recv().unwrap());
        assert!(check(combo, "Alt+Shift+Space").is_some_and(|w| w.starts_with("Already used")));
        assert_eq!(check(combo, combo), None, "Bemo's own shortcut is never flagged");
        assert!(check("Alt+Nope", "Alt+Shift+Space").is_some());
        assert!(check("Shift+A", "Alt+Shift+Space").is_some_and(|w| w.starts_with("Add Ctrl")));
        done_tx.send(()).unwrap();
        owner.join().unwrap();
    }
}
