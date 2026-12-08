// SPDX-License-Identifier: GPL-3.0-or-later
//! Undo / redo.
//!
//! Every editing operation records a snapshot *before* it changes the
//! document. Annotation edits snapshot one page (by [`PageUid`], so the entry
//! survives page reordering); page operations snapshot the whole page list.
//! Consecutive edits with the same coalesce key within a short time window
//! (for example eraser drags or slider changes) form one undo step.

use super::annot::{AnnotId, Annotation};
use super::document::{Document, Page, PageUid};

const MAX_STEPS: usize = 200;
const COALESCE_WINDOW_S: f64 = 0.7;

#[derive(Clone, Debug)]
pub enum Snapshot {
    /// Annotations of one page.
    Page { uid: PageUid, annotations: Vec<Annotation> },
    /// The complete page list (page insert/delete/move/duplicate).
    Pages(Vec<Page>),
    /// Page list plus the document's drawing scale (calibration).
    Scale(Vec<Page>, crate::model::MeasureConfig),
}

#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub snapshot: Snapshot,
    /// Selected annotation ids when the entry was recorded.
    pub selection: Vec<AnnotId>,
    /// Short Turkish label of the operation ("Çizim", "Silgi", ...).
    pub label: String,
}

/// What an undo or redo step restored.
#[derive(Clone, Debug)]
pub struct Restored {
    pub label: String,
    /// Index of the page that changed (for page-list snapshots: 0).
    pub page: usize,
    pub selection: Vec<AnnotId>,
}

#[derive(Default)]
pub struct History {
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    last_key: Option<(PageUid, u64, f64)>,
}

impl History {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|e| e.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|e| e.label.as_str())
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.last_key = None;
    }

    /// Snapshot page `page_index` before an annotation edit.
    ///
    /// With `coalesce_key = Some(k)`, a call with the same page and key less
    /// than 0.7 s after the previous one is merged into the previous step.
    pub fn record_page(
        &mut self,
        doc: &Document,
        page_index: usize,
        selection: &[AnnotId],
        label: impl Into<String>,
        coalesce_key: Option<u64>,
        now: f64,
    ) {
        let Some(page) = doc.pages.get(page_index) else { return };
        if let (Some(key), Some((uid, k, t))) = (coalesce_key, self.last_key) {
            if uid == page.uid && k == key && now - t < COALESCE_WINDOW_S {
                self.last_key = Some((uid, key, now));
                return;
            }
        }
        self.push(HistoryEntry {
            snapshot: Snapshot::Page { uid: page.uid, annotations: page.annotations.clone() },
            selection: selection.to_vec(),
            label: label.into(),
        });
        self.last_key = coalesce_key.map(|k| (page.uid, k, now));
    }

    /// Snapshot the whole page list before a page operation.
    pub fn record_pages(&mut self, doc: &Document, selection: &[AnnotId], label: impl Into<String>) {
        self.push(HistoryEntry {
            snapshot: Snapshot::Pages(doc.pages.clone()),
            selection: selection.to_vec(),
            label: label.into(),
        });
        self.last_key = None;
    }

    /// Snapshot pages and drawing scale before a calibration.
    pub fn record_scale(&mut self, doc: &Document, selection: &[AnnotId], label: impl Into<String>) {
        self.push(HistoryEntry {
            snapshot: Snapshot::Scale(doc.pages.clone(), doc.measure.clone()),
            selection: selection.to_vec(),
            label: label.into(),
        });
        self.last_key = None;
    }

    /// Drop the most recent undo step (used when an edit turned out to be a
    /// no-op, e.g. a click with the eraser that hit nothing).
    pub fn discard_last(&mut self) {
        self.undo.pop();
        self.last_key = None;
    }

    pub fn undo(&mut self, doc: &mut Document, selection: &[AnnotId]) -> Option<Restored> {
        let entry = self.undo.pop()?;
        self.last_key = None;
        let (restored, inverse) = apply(doc, entry, selection)?;
        self.redo.push(inverse);
        Some(restored)
    }

    pub fn redo(&mut self, doc: &mut Document, selection: &[AnnotId]) -> Option<Restored> {
        let entry = self.redo.pop()?;
        self.last_key = None;
        let (restored, inverse) = apply(doc, entry, selection)?;
        self.undo.push(inverse);
        Some(restored)
    }

    /// A collaborator changed page `uid`: make the same change in every
    /// stored state of that page, so a later undo does not take back other
    /// people's work.
    pub fn apply_remote(&mut self, uid: PageUid, upserts: &[Annotation], removed: &[AnnotId]) {
        let patch = |list: &mut Vec<Annotation>| {
            list.retain(|a| !removed.contains(&a.id));
            for u in upserts {
                match list.iter_mut().find(|a| a.id == u.id) {
                    Some(a) => *a = u.clone(),
                    None => list.push(u.clone()),
                }
            }
        };
        for entry in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            match &mut entry.snapshot {
                Snapshot::Page { uid: u, annotations } if *u == uid => patch(annotations),
                Snapshot::Page { .. } => {}
                Snapshot::Pages(pages) | Snapshot::Scale(pages, _) => {
                    if let Some(p) = pages.iter_mut().find(|p| p.uid == uid) {
                        patch(&mut p.annotations);
                    }
                }
            }
        }
    }

    fn push(&mut self, entry: HistoryEntry) {
        self.undo.push(entry);
        if self.undo.len() > MAX_STEPS {
            self.undo.remove(0);
        }
        self.redo.clear();
    }
}

/// Restore `entry` into `doc`; returns what was restored and the inverse
/// entry (the state that was replaced).
fn apply(doc: &mut Document, entry: HistoryEntry, selection: &[AnnotId]) -> Option<(Restored, HistoryEntry)> {
    match entry.snapshot {
        Snapshot::Page { uid, annotations } => {
            let index = doc.page_index(uid)?;
            let page = &mut doc.pages[index];
            let current = std::mem::replace(&mut page.annotations, annotations);
            doc.dirty = true;
            Some((
                Restored { label: entry.label.clone(), page: index, selection: entry.selection },
                HistoryEntry {
                    snapshot: Snapshot::Page { uid, annotations: current },
                    selection: selection.to_vec(),
                    label: entry.label,
                },
            ))
        }
        Snapshot::Pages(pages) => {
            let current = std::mem::replace(&mut doc.pages, pages);
            doc.dirty = true;
            Some((
                Restored { label: entry.label.clone(), page: 0, selection: entry.selection },
                HistoryEntry { snapshot: Snapshot::Pages(current), selection: selection.to_vec(), label: entry.label },
            ))
        }
        Snapshot::Scale(pages, measure) => {
            let current = std::mem::replace(&mut doc.pages, pages);
            let current_measure = std::mem::replace(&mut doc.measure, measure);
            doc.dirty = true;
            Some((
                Restored { label: entry.label.clone(), page: 0, selection: entry.selection },
                HistoryEntry { snapshot: Snapshot::Scale(current, current_measure), selection: selection.to_vec(), label: entry.label },
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Kind, PaperTemplate};
    use egui::{Color32, Pos2, Rect};

    fn rect_ann() -> Annotation {
        Annotation::new(Kind::Rect { rect: Rect::from_min_max(Pos2::ZERO, Pos2::new(10.0, 10.0)) }, Color32::BLACK, 1.0, 1.0)
    }

    #[test]
    fn undo_redo_page_edit() {
        let mut doc = Document::new_notebook(PaperTemplate::Blank, egui::vec2(100.0, 100.0), 2);
        let mut h = History::default();
        h.record_page(&doc, 1, &[], "Çizim", None, 0.0);
        doc.pages[1].annotations.push(rect_ann());
        assert!(h.undo(&mut doc, &[]).is_some());
        assert!(doc.pages[1].annotations.is_empty());
        assert!(h.redo(&mut doc, &[]).is_some());
        assert_eq!(doc.pages[1].annotations.len(), 1);
    }

    #[test]
    fn page_snapshot_survives_reorder() {
        let mut doc = Document::new_notebook(PaperTemplate::Blank, egui::vec2(100.0, 100.0), 2);
        let mut h = History::default();
        let uid = doc.pages[0].uid;
        h.record_page(&doc, 0, &[], "Çizim", None, 0.0);
        doc.pages[0].annotations.push(rect_ann());
        doc.move_page(0, 1);
        h.undo(&mut doc, &[]).unwrap();
        assert_eq!(doc.pages[1].uid, uid);
        assert!(doc.pages[1].annotations.is_empty());
    }

    #[test]
    fn coalescing_merges_quick_edits() {
        let doc = Document::new_notebook(PaperTemplate::Blank, egui::vec2(100.0, 100.0), 1);
        let mut h = History::default();
        h.record_page(&doc, 0, &[], "Silgi", Some(7), 0.0);
        h.record_page(&doc, 0, &[], "Silgi", Some(7), 0.3);
        h.record_page(&doc, 0, &[], "Silgi", Some(7), 2.0);
        assert_eq!(h.undo.len(), 2);
    }
}
