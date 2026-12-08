// SPDX-License-Identifier: GPL-3.0-or-later
//! Context structs passed to canvas tools.
//!
//! They bundle disjoint borrows of `AppState` fields so tools can edit the
//! document while the canvas keeps its own state.

use crate::app::{Action, Selection, Status, ToolState};
use crate::canvas::text_edit::TextEditor;
use crate::canvas::view::Viewport;
use crate::model::{Document, History};
use crate::settings::Settings;

/// Mutable context for handling input.
pub struct ToolCtx<'a> {
    pub doc: &'a mut Document,
    pub history: &'a mut History,
    pub selection: &'a mut Selection,
    pub tools: &'a mut ToolState,
    pub settings: &'a Settings,
    pub view: &'a Viewport,
    pub status: &'a mut Status,
    pub text_editor: &'a mut TextEditor,
    pub actions: &'a mut Vec<Action>,
    /// egui time of the current frame (seconds).
    pub now: f64,
}

impl ToolCtx<'_> {
    pub fn info(&mut self, text: impl Into<String>) {
        self.status.set(crate::app::StatusKind::Info, text, self.now);
    }
}

/// Read-only context for painting tool overlays (live stroke, lasso,
/// selection handles).
pub struct PaintCtx<'a> {
    pub painter: &'a egui::Painter,
    pub view: &'a Viewport,
    pub doc: &'a Document,
    pub settings: &'a Settings,
    pub selection: &'a Selection,
    pub dark: bool,
    pub now: f64,
}

impl PaintCtx<'_> {
    /// Annotations are shown with inverted lightness (night pages or a
    /// dark board).
    pub fn night(&self) -> bool {
        self.settings.night_pages || self.doc.board_dark
    }
}
