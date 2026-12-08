// SPDX-License-Identifier: GPL-3.0-or-later
//! Brush cursor.
//!
//! The XP-Pen Star G960S Plus has no screen, so the user looks at the
//! monitor while the pen hovers ~10 mm above the tablet. A cursor that shows
//! the *exact* footprint of the next stroke (diameter = tool width x zoom
//! for the pen/highlighter, eraser diameter for the eraser) is the most
//! important aid for precise work.
//!
//! * Pen: thin circle of the stroke diameter (minimum 4 px) plus a center
//!   dot in the ink color as it will appear (night pages adapt it); a
//!   two-tone outline (dark + light) keeps it visible on any background.
//! * Highlighter: the same circle (strokes have round ends), tinted with
//!   the highlighter color.
//! * Eraser (tool or the pen's eraser end): circle of
//!   `Settings::eraser_size` px.
//! * Other tools: no custom cursor (returns false); the canvas picks an OS
//!   cursor instead (grab, text, crosshair, move).
//!
//! Returns true when the OS cursor should be hidden.

use egui::{Color32, Painter, Pos2, Stroke};

use crate::app::Tool;
use crate::input::DeviceKind;
use crate::settings::Settings;

/// What the cursor should show.
#[derive(Clone, Copy, Debug)]
pub struct CursorInfo {
    pub tool: Tool,
    pub device: DeviceKind,
    /// Screen points per page point.
    pub zoom: f32,
    /// Pages are shown dark (night pages): ink colors are adapted.
    pub dark: bool,
}

/// Paint the brush cursor at `pos` (screen). Returns true if the OS cursor
/// should be hidden.
pub fn paint(painter: &Painter, pos: Pos2, info: &CursorInfo, settings: &Settings) -> bool {
    if !settings.hover_cursor {
        return false;
    }
    let tool = if info.device == DeviceKind::Eraser { Tool::Eraser } else { info.tool };
    let (diameter, color) = match tool {
        Tool::Pen => (settings.pen.width * info.zoom, settings.pen.color),
        Tool::Highlighter => (settings.highlighter.width * info.zoom, settings.highlighter.color),
        Tool::Eraser => (settings.eraser_size, Color32::GRAY),
        _ => return false,
    };
    let color = if info.dark { crate::canvas::paint::night_color(color) } else { color };
    let r = (diameter * 0.5).max(2.0);
    if tool == Tool::Highlighter {
        painter.circle_filled(pos, r, color.gamma_multiply(0.35));
    }
    painter.circle_stroke(pos, r + 1.0, Stroke::new(1.0, Color32::from_white_alpha(200)));
    painter.circle_stroke(pos, r, Stroke::new(1.0, Color32::from_black_alpha(200)));
    if tool == Tool::Pen {
        // The dot gets a contrasting rim so black ink shows on dark pages
        // and white ink on white ones.
        let rim = if color.r() as u32 + color.g() as u32 + color.b() as u32 > 384 {
            Color32::from_black_alpha(160)
        } else {
            Color32::from_white_alpha(200)
        };
        painter.circle_filled(pos, 2.5, rim);
        painter.circle_filled(pos, 1.6, color);
    }
    true
}
