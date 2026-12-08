// SPDX-License-Identifier: GPL-3.0-or-later
//! Persistent user settings.
//!
//! Stored as JSON in the platform config directory:
//!
//! * Linux: `$XDG_CONFIG_HOME/inkboard/settings.json`
//!   (default `~/.config/inkboard/settings.json`)
//! * Windows: `%APPDATA%\InkBoard\settings.json`
//!
//! Every field has a default (`#[serde(default)]`), so settings files from
//! older versions keep loading.

use std::path::{Path, PathBuf};

use egui::Color32;
use serde::{Deserialize, Serialize};

use crate::eraser::EraserMode;
use crate::model::{MeasureConfig, PageSizePreset, PaperTemplate, Unit};
use crate::pressure::PressureSettings;
use crate::i18n::{tr, Lang};

/// UI theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    Light,
    Dark,
    /// Follow the operating system (falls back to light when unknown).
    System,
}

impl ThemeMode {
    pub const ALL: [ThemeMode; 3] = [Self::Light, Self::Dark, Self::System];

    pub fn label(self) -> &'static str {
        match self {
            Self::Light => tr("Açık"),
            Self::Dark => tr("Koyu"),
            Self::System => tr("Sistem"),
        }
    }
}

/// When smart ink converts strokes to shapes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SmartInkMode {
    Off,
    /// Hold the pen still at the end of a stroke (default; never converts
    /// handwriting by accident).
    #[default]
    Hold,
    /// Convert recognizable strokes automatically on pen-up.
    OnRelease,
}

impl SmartInkMode {
    pub const ALL: [SmartInkMode; 3] = [Self::Off, Self::Hold, Self::OnRelease];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => tr("Kapalı"),
            Self::Hold => tr("Basılı tutunca"),
            Self::OnRelease => tr("Kalem kalkınca"),
        }
    }
}

/// What a stylus side button does while it is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ButtonAction {
    None,
    /// Erase while the button is held and the tip touches.
    Eraser,
    /// Pan the page while the button is held (tip down or hovering).
    Pan,
    /// Select / lasso while held.
    Select,
    /// Open the quick tool menu at the pen position (on click).
    QuickMenu,
    /// Undo (on click).
    Undo,
}

impl ButtonAction {
    pub const ALL: [ButtonAction; 6] = [Self::None, Self::Eraser, Self::Pan, Self::Select, Self::QuickMenu, Self::Undo];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => tr("Hiçbiri"),
            Self::Eraser => tr("Silgi"),
            Self::Pan => tr("Kaydır"),
            Self::Select => tr("Seç"),
            Self::QuickMenu => tr("Hızlı menü"),
            Self::Undo => tr("Geri al"),
        }
    }
}

/// Color, width and opacity of a drawing tool.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolStyle {
    pub color: Color32,
    /// Stroke width in page points.
    pub width: f32,
    /// 0..1
    pub opacity: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Format revision of the file, for one-time migrations in `load_from`
    /// (0: files written before this field existed).
    #[serde(default)]
    pub revision: u32,
    // --- files -----------------------------------------------------------
    pub last_open_dir: Option<PathBuf>,
    pub last_export_dir: Option<PathBuf>,
    /// Most recent first, at most `MAX_RECENT`.
    pub recent_files: Vec<PathBuf>,

    // --- appearance -------------------------------------------------------
    /// Interface language. A new installation follows the system language;
    /// settings files from before this option keep Turkish.
    #[serde(default = "Lang::legacy")]
    pub language: Lang,
    pub theme: ThemeMode,
    /// egui zoom factor for the whole UI (1.0 = 100 %).
    pub ui_scale: f32,
    /// Mirror the layout for left-handed use (tools on the right, page list
    /// on the right, inspector on the left).
    pub left_handed: bool,
    pub show_sidebar: bool,
    pub show_inspector: bool,
    pub show_status: bool,
    /// Show PDF pages with inverted colors (reading at night).
    pub night_pages: bool,
    /// New boards are dark (black, drawing in white), like Excalidraw's
    /// dark mode. Follows the last toggle.
    pub board_dark: bool,
    /// Board background pattern that Ctrl+' brings back after hiding it.
    pub board_pattern: PaperTemplate,

    // --- pen & tablet -----------------------------------------------------
    pub pressure_enabled: bool,
    pub pressure: PressureSettings,
    /// Slightly widen strokes when the pen is tilted (like a pencil).
    pub tilt_enabled: bool,
    /// Live stroke stabilizer strength 0..1.
    pub smoothing: f32,
    pub smart_ink: SmartInkMode,
    /// Hold time for smart ink, milliseconds.
    pub hold_ms: u32,
    /// Make nearly straight highlighter strokes perfectly straight.
    pub straighten_highlighter: bool,
    /// Lower stylus button (X11 button 2 / Windows barrel).
    pub barrel_lower: ButtonAction,
    /// Upper stylus button (X11 button 3 / right click).
    pub barrel_upper: ButtonAction,
    /// Show the brush outline under a hovering pen / mouse.
    pub hover_cursor: bool,
    /// Ignore touch contacts while a pen is in range.
    pub palm_rejection: bool,
    /// Mouse drags draw with the current tool (otherwise they pan).
    pub draw_with_mouse: bool,
    /// Finger touches draw (otherwise they pan / zoom).
    pub draw_with_touch: bool,

    // --- tools ------------------------------------------------------------
    pub pen: ToolStyle,
    pub highlighter: ToolStyle,
    pub shape: ToolStyle,
    pub text_color: Color32,
    pub text_size: f32,
    pub pen_palette: Vec<Color32>,
    pub highlighter_palette: Vec<Color32>,
    /// Quick width presets (page points).
    pub pen_widths: [f32; 3],
    pub highlighter_widths: [f32; 3],
    pub eraser_mode: EraserMode,
    /// Eraser diameter in screen pixels (constant size on screen).
    pub eraser_size: f32,

    // --- measurement ------------------------------------------------------
    pub measure: MeasureConfig,

    // --- saving -----------------------------------------------------------
    /// Write recovery snapshots of unsaved work.
    pub autosave_recovery: bool,
    pub autosave_interval_s: u32,
    /// Also save the PDF itself automatically (off by default).
    pub autosave_to_file: bool,

    // --- new notebooks ----------------------------------------------------
    pub default_template: PaperTemplate,
    pub default_page_size: PageSizePreset,
    pub default_landscape: bool,
}

pub const MAX_RECENT: usize = 12;

impl Default for Settings {
    fn default() -> Self {
        Self {
            revision: Self::REVISION,
            last_open_dir: None,
            last_export_dir: None,
            recent_files: Vec::new(),
            language: Lang::system(),
            theme: ThemeMode::Light,
            ui_scale: 1.0,
            left_handed: false,
            show_sidebar: true,
            show_inspector: false,
            show_status: true,
            night_pages: false,
            board_dark: true,
            board_pattern: PaperTemplate::Dots,
            pressure_enabled: true,
            pressure: PressureSettings::default(),
            tilt_enabled: false,
            smoothing: 0.45,
            smart_ink: SmartInkMode::Hold,
            hold_ms: 600,
            straighten_highlighter: true,
            barrel_lower: ButtonAction::QuickMenu,
            barrel_upper: ButtonAction::Pan,
            hover_cursor: true,
            palm_rejection: true,
            draw_with_mouse: true,
            draw_with_touch: false,
            pen: ToolStyle { color: Color32::from_rgb(28, 28, 30), width: 1.6, opacity: 1.0 },
            highlighter: ToolStyle { color: Color32::from_rgb(255, 214, 0), width: 12.0, opacity: 0.45 },
            shape: ToolStyle { color: Color32::from_rgb(25, 103, 210), width: 1.5, opacity: 1.0 },
            text_color: Color32::from_rgb(28, 28, 30),
            text_size: 14.0,
            pen_palette: vec![
                Color32::from_rgb(28, 28, 30),
                Color32::from_rgb(25, 103, 210),
                Color32::from_rgb(211, 47, 47),
                Color32::from_rgb(46, 125, 50),
                Color32::from_rgb(123, 31, 162),
                Color32::from_rgb(239, 108, 0),
                Color32::from_rgb(0, 131, 143),
                Color32::from_rgb(117, 117, 117),
            ],
            highlighter_palette: vec![
                Color32::from_rgb(255, 214, 0),
                Color32::from_rgb(118, 255, 3),
                Color32::from_rgb(0, 229, 255),
                Color32::from_rgb(255, 64, 129),
                Color32::from_rgb(255, 145, 0),
                Color32::from_rgb(179, 136, 255),
            ],
            pen_widths: [0.8, 1.6, 3.2],
            highlighter_widths: [8.0, 12.0, 18.0],
            eraser_mode: EraserMode::Partial,
            eraser_size: 24.0,
            measure: MeasureConfig::default(),
            autosave_recovery: true,
            autosave_interval_s: 20,
            autosave_to_file: false,
            default_template: PaperTemplate::Lined,
            default_page_size: PageSizePreset::A4,
            default_landscape: false,
        }
    }
}

impl Settings {
    /// Directory for InkBoard's configuration files.
    pub fn config_dir() -> Option<PathBuf> {
        if cfg!(windows) {
            std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("InkBoard"))
        } else {
            std::env::var_os("XDG_CONFIG_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
                .map(|p| p.join("inkboard"))
        }
    }

    /// Directory for application data (recovery snapshots).
    ///
    /// * Linux: `$XDG_DATA_HOME/inkboard` (default `~/.local/share/inkboard`)
    /// * Windows: `%LOCALAPPDATA%\InkBoard`
    pub fn data_dir() -> Option<PathBuf> {
        if cfg!(windows) {
            std::env::var_os("LOCALAPPDATA")
                .or_else(|| std::env::var_os("APPDATA"))
                .map(|p| PathBuf::from(p).join("InkBoard"))
        } else {
            std::env::var_os("XDG_DATA_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")))
                .map(|p| p.join("inkboard"))
        }
    }

    pub fn path() -> Option<PathBuf> {
        Self::config_dir().map(|d| d.join("settings.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        let mut s: Settings = serde_json::from_slice(&bytes).unwrap_or_default();
        s.migrate();
        s.sanitize();
        s
    }

    /// Current `revision`.
    pub const REVISION: u32 = 1;

    /// One-time changes for files from older versions.
    fn migrate(&mut self) {
        if self.revision < 1 {
            // The lower side button (the one XP-Pen sells as "right click")
            // opened nothing: it now opens the quick menu, as users expect.
            // The eraser end of the pen still erases.
            if self.barrel_lower == ButtonAction::Eraser {
                self.barrel_lower = ButtonAction::QuickMenu;
            }
        }
        self.revision = Self::REVISION;
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else { return };
        if let Err(e) = self.save_to(&path) {
            log::warn!("settings not saved: {e}");
        }
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, &json)?;
        std::fs::rename(&tmp, path)
    }

    /// Clamp values that a hand-edited file could break.
    pub fn sanitize(&mut self) {
        self.ui_scale = if self.ui_scale.is_finite() { self.ui_scale.clamp(0.6, 2.5) } else { 1.0 };
        self.smoothing = if self.smoothing.is_finite() { self.smoothing.clamp(0.0, 1.0) } else { 0.45 };
        self.hold_ms = self.hold_ms.clamp(250, 2000);
        self.eraser_size = if self.eraser_size.is_finite() { self.eraser_size.clamp(4.0, 200.0) } else { 24.0 };
        self.text_size = if self.text_size.is_finite() { self.text_size.clamp(4.0, 144.0) } else { 14.0 };
        self.autosave_interval_s = self.autosave_interval_s.clamp(5, 600);
        for st in [&mut self.pen, &mut self.highlighter, &mut self.shape] {
            st.width = if st.width.is_finite() { st.width.clamp(0.1, 80.0) } else { 1.6 };
            st.opacity = if st.opacity.is_finite() { st.opacity.clamp(0.05, 1.0) } else { 1.0 };
        }
        if !(self.measure.units_per_point.is_finite() && self.measure.units_per_point > 0.0) {
            self.measure.units_per_point = self.measure.unit.default_units_per_point();
        }
        if self.pen_palette.is_empty() {
            self.pen_palette = Settings::default().pen_palette;
        }
        if self.highlighter_palette.is_empty() {
            self.highlighter_palette = Settings::default().highlighter_palette;
        }
        self.recent_files.truncate(MAX_RECENT);
    }

    /// Put `path` at the front of the recent-files list.
    pub fn push_recent(&mut self, path: &Path) {
        self.recent_files.retain(|p| p != path);
        self.recent_files.insert(0, path.to_path_buf());
        self.recent_files.truncate(MAX_RECENT);
    }

    pub fn measure_unit(&self) -> Unit {
        self.measure.unit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_defaults_for_missing_fields() {
        let s = Settings::default();
        let json = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(s, back);
        let partial: Settings = serde_json::from_str(r#"{"left_handed": true}"#).unwrap();
        assert!(partial.left_handed);
        assert_eq!(partial.hold_ms, 600);
    }

    #[test]
    fn old_files_get_the_quick_menu_on_the_lower_button_once() {
        let dir = std::env::temp_dir().join(format!("inkboard-settings-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.json");
        std::fs::write(&path, r#"{"barrel_lower": "Eraser", "barrel_upper": "Pan"}"#).unwrap();
        let s = Settings::load_from(&path);
        assert_eq!(s.barrel_lower, ButtonAction::QuickMenu);
        assert_eq!(s.barrel_upper, ButtonAction::Pan);
        assert_eq!(s.revision, Settings::REVISION);
        // A user who picks the eraser again keeps it.
        std::fs::write(&path, r#"{"revision": 1, "barrel_lower": "Eraser"}"#).unwrap();
        assert_eq!(Settings::load_from(&path).barrel_lower, ButtonAction::Eraser);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn recent_files_are_unique_and_capped() {
        let mut s = Settings::default();
        for i in 0..20 {
            s.push_recent(Path::new(&format!("/tmp/{i}.pdf")));
        }
        s.push_recent(Path::new("/tmp/5.pdf"));
        assert_eq!(s.recent_files.len(), MAX_RECENT);
        assert_eq!(s.recent_files[0], PathBuf::from("/tmp/5.pdf"));
    }
}
