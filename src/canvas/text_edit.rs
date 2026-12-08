// SPDX-License-Identifier: GPL-3.0-or-later
//! In-place text editing for text annotations.
//!
//! When the Text tool creates or clicks a text box, `TextEditor::open` is
//! called. While open, [`show`] places a multi-line `egui::TextEdit` exactly
//! over the annotation's rect (screen space, font size x zoom, the
//! annotation's color), focused, and writes every change back into the
//! annotation (`Kind::Text::text`); the box grows downwards to fit the text
//! (`crate::text::block_height`).
//!
//! The editor closes on Escape, on Ctrl+Enter, when the user clicks outside
//! the box, when the tool changes or the page scrolls out of view. On close
//! an empty text annotation is deleted (and its undo step dropped).

use crate::app::AppState;
use crate::model::{AnnotId, PageUid};
use crate::i18n::tr;

#[derive(Default)]
pub struct TextEditor {
    target: Option<(PageUid, AnnotId)>,
}

impl TextEditor {
    /// Start editing the text annotation `id` on page `page`.
    pub fn open(&mut self, page: PageUid, id: AnnotId) {
        self.target = Some((page, id));
    }

    pub fn close(&mut self) {
        self.target = None;
    }

    pub fn is_open(&self) -> bool {
        self.target.is_some()
    }

    pub fn target(&self) -> Option<(PageUid, AnnotId)> {
        self.target
    }
}

/// Show the editor overlay. Call from the canvas after painting pages.
pub fn show(ui: &mut egui::Ui, state: &mut AppState) {
    let Some((uid, id)) = state.text_editor.target() else { return };
    let Some(doc) = state.doc.as_mut() else {
        state.text_editor.close();
        return;
    };
    let Some(page_index) = doc.page_index(uid) else {
        state.text_editor.close();
        return;
    };
    let xf = state.view.xform(page_index);
    let Some(ann) = doc.pages[page_index].annot_mut(id) else {
        state.text_editor.close();
        return;
    };
    let crate::model::Kind::Text { rect, text, font_size } = &mut ann.kind else {
        state.text_editor.close();
        return;
    };
    let screen = xf.rect_to_screen(*rect);
    let font = egui::FontId::proportional((*font_size * xf.zoom).max(6.0));
    let pad = crate::text::TEXT_PAD * xf.zoom;
    let mut changed = false;
    let mut close = false;
    egui::Area::new(egui::Id::unique(("text-edit", id)))
        .fixed_pos(screen.min)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            // Inner width and padding match `crate::text::box_lines`, so the
            // text wraps like the finished annotation.
            let resp = ui.add(
                egui::TextEdit::multiline(text)
                    .font(font)
                    .margin(egui::Margin::same(pad.round().clamp(0.0, 127.0) as i8))
                    .desired_width((screen.width() - 2.0 * pad).max(40.0))
                    .desired_rows(1)
                    .hint_text(tr("Metin yazın…")),
            );
            if !resp.has_focus() && !resp.lost_focus() {
                resp.request_focus();
            }
            changed = resp.changed();
            close = resp.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
    if changed {
        doc.dirty = true;
        // Grow (or shrink) the box downwards to fit the text.
        if let Some(ann) = doc.pages[page_index].annot_mut(id) {
            if let crate::model::Kind::Text { rect, text, font_size } = &mut ann.kind {
                let h = crate::text::box_height(text, *font_size, rect.width()).max(*font_size * 1.6);
                rect.max.y = rect.min.y + h;
            }
        }
    }
    if close {
        let empty = doc.pages[page_index].annot(id).and_then(|a| a.text()).is_some_and(|t| t.trim().is_empty());
        if empty {
            doc.pages[page_index].remove(id);
            state.selection.clear();
        }
        state.text_editor.close();
    }
}
