// SPDX-License-Identifier: GPL-3.0-or-later
//! Pages and documents.
//!
//! A [`Document`] is either a PDF opened from disk or a notebook created in
//! InkBoard (no source PDF). Pages keep a stable [`PageUid`] so caches,
//! history entries and the UI survive page insertion, deletion and
//! reordering. A page's [`PageSource`] says where its background comes from:
//! a page of the source PDF, or a blank paper template.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use egui::{Pos2, Vec2};
use serde::{Deserialize, Serialize};

use super::annot::{annotation_hit, AnnotId, Annotation, MeasureConfig, Overlay};
use super::geom::PageGeom;
use crate::i18n::tr;

/// Stable page identity, unique within the running process.
pub type PageUid = u64;

static NEXT_PAGE_UID: AtomicU64 = AtomicU64::new(1);

pub fn new_page_uid() -> PageUid {
    NEXT_PAGE_UID.fetch_add(1, Ordering::Relaxed)
}

/// Paper style for blank pages and new notebooks. Drawing lives in
/// `crate::paper`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PaperTemplate {
    #[default]
    Blank,
    /// Horizontal ruled lines with a left margin.
    Lined,
    /// Square grid.
    Grid,
    /// Dot grid.
    Dots,
    /// Cornell notes: cue column, note area and summary band.
    Cornell,
    /// Millimetre (engineering) paper: 1 mm, 5 mm and 10 mm lines.
    Graph,
    /// Isometric grid: lines at 30°, 90° and 150°, 5 mm apart.
    Isometric,
    /// Narrow ruled (6.35 mm, like college/narrow pads).
    LinedNarrow,
    /// Wide ruled (10 mm).
    LinedWide,
    /// Gregg shorthand: 8.7 mm lines split by a centre line.
    Gregg,
    /// Pitman shorthand: 8 mm lines, left margin and centre line.
    Pitman,
    /// Engineering pad: green 5 mm grid inside margins, header band.
    Engineering,
    /// Music manuscript: five-line staves.
    Music,
    /// Hexagon grid (5 mm sides): chemistry, maps, game boards.
    Hex,
    /// Calligraphy guide: ascender, x-height, baseline, descender, 55° slant.
    Calligraphy,
    /// Isometric dot grid.
    IsoDots,
}

/// Page size presets for new pages, in PDF points (1/72 inch).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PageSizePreset {
    #[default]
    A4,
    A5,
    Letter,
    /// 16:9 page that fills a typical monitor; good for whiteboard notes.
    Widescreen,
}

impl PageSizePreset {
    pub const ALL: [PageSizePreset; 4] = [Self::A4, Self::A5, Self::Letter, Self::Widescreen];

    /// Portrait size (Widescreen is landscape by nature and ignores
    /// `landscape`).
    pub fn size(self, landscape: bool) -> Vec2 {
        let (w, h) = match self {
            Self::A4 => (595.28, 841.89),
            Self::A5 => (419.53, 595.28),
            Self::Letter => (612.0, 792.0),
            Self::Widescreen => return Vec2::new(960.0, 540.0),
        };
        if landscape { Vec2::new(h, w) } else { Vec2::new(w, h) }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::A4 => "A4",
            Self::A5 => "A5",
            Self::Letter => "Letter",
            Self::Widescreen => tr("Geniş ekran (16:9)"),
        }
    }
}

/// Where a page's background comes from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum PageSource {
    /// Page `index` (0-based) of the document's source PDF bytes. `id` is the
    /// page object id in that PDF, when known.
    Pdf { index: usize, id: Option<(u32, u16)> },
    /// A blank page drawn with a paper template.
    Blank { template: PaperTemplate },
}

impl PageSource {
    pub fn pdf_index(&self) -> Option<usize> {
        match self {
            PageSource::Pdf { index, .. } => Some(*index),
            PageSource::Blank { .. } => None,
        }
    }

    pub fn template(&self) -> Option<PaperTemplate> {
        match self {
            PageSource::Blank { template } => Some(*template),
            PageSource::Pdf { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Page {
    pub uid: PageUid,
    pub source: PageSource,
    pub geom: PageGeom,
    pub annotations: Vec<Annotation>,
    /// Read-only annotations from the PDF that InkBoard shows but does not
    /// edit (underline, strike-out, notes, ...).
    pub overlays: Vec<Overlay>,
    /// Object ids of annotations that were imported from the source PDF into
    /// `annotations`. They are dropped from `/Annots` on save and rewritten
    /// from the model, so edits and deletions stick.
    pub imported: Vec<(u32, u16)>,
    /// Words recognized by OCR (PDF user space); written into the saved PDF
    /// as an invisible text layer.
    #[serde(default)]
    pub ocr: Vec<crate::ocr::OcrWord>,
}

impl Page {
    /// A blank page of `size` (PDF points) with `template`.
    pub fn new_blank(template: PaperTemplate, size: Vec2) -> Self {
        Self {
            uid: new_page_uid(),
            source: PageSource::Blank { template },
            geom: PageGeom {
                crop_x0: 0.0,
                crop_y0: 0.0,
                crop_w: size.x.max(1.0),
                crop_h: size.y.max(1.0),
                rot: 0,
            },
            annotations: Vec::new(),
            overlays: Vec::new(),
            imported: Vec::new(),
            ocr: Vec::new(),
        }
    }

    /// Display size in page points (rotation applied).
    pub fn size(&self) -> Vec2 {
        self.geom.display_size()
    }

    pub fn is_blank(&self) -> bool {
        matches!(self.source, PageSource::Blank { .. })
    }

    /// Index of the topmost annotation under `p` (page space). Highlighters
    /// are only picked when nothing else is hit.
    pub fn top_at(&self, p: Pos2, tolerance: f32) -> Option<usize> {
        self.annotations
            .iter()
            .enumerate()
            .rev()
            .find(|(_, a)| !a.is_highlighter() && annotation_hit(a, p, tolerance))
            .map(|(i, _)| i)
            .or_else(|| {
                self.annotations
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, a)| annotation_hit(a, p, tolerance))
                    .map(|(i, _)| i)
            })
    }

    pub fn annot(&self, id: AnnotId) -> Option<&Annotation> {
        self.annotations.iter().find(|a| a.id == id)
    }

    pub fn annot_mut(&mut self, id: AnnotId) -> Option<&mut Annotation> {
        self.annotations.iter_mut().find(|a| a.id == id)
    }

    pub fn remove(&mut self, id: AnnotId) -> bool {
        let len = self.annotations.len();
        self.annotations.retain(|a| a.id != id);
        len != self.annotations.len()
    }

    /// A deep copy with fresh page and annotation ids, detached from any
    /// source-PDF annotation objects.
    pub fn duplicate(&self) -> Page {
        let mut p = self.clone();
        p.uid = new_page_uid();
        p.imported.clear();
        for a in &mut p.annotations {
            a.id = super::annot::new_id();
            a.source = None;
            a.nm = None;
        }
        p
    }
}

pub struct Document {
    /// File the document was opened from / saved to. `None` for a new,
    /// never-saved notebook.
    pub path: Option<PathBuf>,
    /// Bytes of the source PDF as loaded. Empty for a notebook that was
    /// created in InkBoard and not saved yet.
    pub base_bytes: Arc<Vec<u8>>,
    /// Bytes used for rasterizing `PageSource::Pdf` pages.
    pub render_bytes: Arc<Vec<u8>>,
    pub pages: Vec<Page>,
    pub measure: MeasureConfig,
    pub dirty: bool,
    /// Bumped whenever `render_bytes` change; render caches compare it.
    pub generation: u64,
    pub title: String,
    /// An endless whiteboard (Excalidraw style): one page without edges,
    /// page coordinates may be anywhere (also negative). Saved as a single
    /// PDF page cropped to the drawing (`for_saving`).
    pub board: bool,
    /// Dark board, like Excalidraw's dark mode: the board is shown (and
    /// saved) near-black, and every color with its lightness inverted, so
    /// black ink is white and hues stay (`canvas::paint::night_color`).
    /// Annotation colors in the model stay the light ones, so switching is
    /// free and the palette keeps working.
    pub board_dark: bool,
    /// Identity of this open document within the running process (tabs,
    /// recovery snapshots). Not saved.
    pub uid: u64,
}

/// Margin around the drawing when a board is saved, page points.
pub const BOARD_MARGIN: f32 = 40.0;
/// Page size of an empty board when saved.
pub const BOARD_EMPTY_SIZE: Vec2 = Vec2::new(1600.0, 1000.0);

impl Document {
    /// A new notebook with `pages` blank pages.
    pub fn new_notebook(template: PaperTemplate, size: Vec2, pages: usize) -> Self {
        Self {
            path: None,
            base_bytes: Arc::new(Vec::new()),
            render_bytes: Arc::new(Vec::new()),
            pages: (0..pages.max(1)).map(|_| Page::new_blank(template, size)).collect(),
            measure: MeasureConfig::default(),
            dirty: false,
            generation: 0,
            title: tr("Yeni defter").into(),
            board: false,
            board_dark: false,
            uid: new_page_uid(),
        }
    }

    /// A new endless board with `template` as its background.
    pub fn new_board(template: PaperTemplate, dark: bool) -> Self {
        let mut doc = Self::new_notebook(template, BOARD_EMPTY_SIZE, 1);
        doc.board = true;
        doc.board_dark = dark;
        doc.title = tr("Yeni tahta").into();
        doc
    }

    /// The document as it is written to a file: a board becomes one page
    /// just around its drawing (moved to start at `BOARD_MARGIN`); anything
    /// else is copied as is. The model itself never moves, so undo history
    /// and the view stay valid.
    pub fn for_saving(&self) -> Document {
        let mut pages = self.pages.clone();
        if self.board {
            if let Some(page) = pages.first_mut() {
                let mut bb = egui::Rect::NOTHING;
                for a in &page.annotations {
                    bb = bb.union(a.bbox());
                }
                let (shift, size) = if bb.is_positive() {
                    (Vec2::splat(BOARD_MARGIN) - bb.min.to_vec2(), bb.size() + Vec2::splat(2.0 * BOARD_MARGIN))
                } else {
                    (Vec2::ZERO, BOARD_EMPTY_SIZE)
                };
                for a in &mut page.annotations {
                    a.translate(shift);
                    if self.board_dark {
                        // The file shows what the screen shows.
                        a.color = crate::canvas::paint::night_color(a.color);
                    }
                }
                page.geom = PageGeom { crop_x0: 0.0, crop_y0: 0.0, crop_w: size.x, crop_h: size.y, rot: 0 };
            }
        }
        Document {
            path: self.path.clone(),
            base_bytes: self.base_bytes.clone(),
            render_bytes: self.render_bytes.clone(),
            pages,
            measure: self.measure.clone(),
            dirty: self.dirty,
            generation: self.generation,
            title: self.title.clone(),
            board: self.board,
            board_dark: self.board_dark,
            uid: self.uid,
        }
    }

    pub fn has_source_pdf(&self) -> bool {
        !self.base_bytes.is_empty()
    }

    pub fn page_size(&self, index: usize) -> Vec2 {
        self.pages
            .get(index)
            .map(|p| p.size())
            .unwrap_or_else(|| Vec2::new(595.0, 842.0))
    }

    pub fn page_sizes(&self) -> Vec<Vec2> {
        self.pages.iter().map(|p| p.size()).collect()
    }

    pub fn all_annotations(&self) -> usize {
        self.pages.iter().map(|p| p.annotations.len()).sum()
    }

    /// Give every page and annotation a fresh id. Call after deserializing
    /// a model written by another process (ids are per-process counters).
    pub fn renumber_ids(&mut self) {
        for p in &mut self.pages {
            p.uid = new_page_uid();
            for a in &mut p.annotations {
                a.id = super::annot::new_id();
            }
        }
    }

    pub fn page_index(&self, uid: PageUid) -> Option<usize> {
        self.pages.iter().position(|p| p.uid == uid)
    }

    /// Insert a blank page at `at` (clamped to `0..=len`). The size defaults
    /// to the size of the neighbouring page. Returns the new page's index.
    pub fn insert_blank_page(&mut self, at: usize, template: PaperTemplate, size: Option<Vec2>) -> usize {
        let at = at.min(self.pages.len());
        let size = size.unwrap_or_else(|| {
            let neighbour = if at > 0 { at - 1 } else { 0 };
            self.page_size(neighbour)
        });
        self.pages.insert(at, Page::new_blank(template, size));
        self.dirty = true;
        at
    }

    /// Turn page `index` a quarter turn (clockwise when `cw`), together with
    /// its annotations. PDF pages change their `/Rotate`; blank pages simply
    /// swap width and height (their paper is drawn upright again).
    pub fn rotate_page(&mut self, index: usize, cw: bool) -> bool {
        let Some(page) = self.pages.get_mut(index) else { return false };
        let old = page.size();
        let f = move |p: Pos2| if cw { Pos2::new(old.y - p.y, p.x) } else { Pos2::new(p.y, old.x - p.x) };
        for a in &mut page.annotations {
            a.map_quarter(&f);
        }
        for o in &mut page.overlays {
            for r in &mut o.rects {
                *r = egui::Rect::from_two_pos(f(r.min), f(r.max));
            }
        }
        match page.source {
            PageSource::Pdf { .. } => page.geom.rot = (page.geom.rot + if cw { 90 } else { 270 }) % 360,
            PageSource::Blank { .. } => std::mem::swap(&mut page.geom.crop_w, &mut page.geom.crop_h),
        }
        true
    }

    /// Remove page `index`. The last remaining page cannot be deleted.
    pub fn delete_page(&mut self, index: usize) -> Option<Page> {
        if self.pages.len() <= 1 || index >= self.pages.len() {
            return None;
        }
        self.dirty = true;
        Some(self.pages.remove(index))
    }

    /// Insert a copy of page `index` right after it. Returns the new index.
    pub fn duplicate_page(&mut self, index: usize) -> Option<usize> {
        let page = self.pages.get(index)?.duplicate();
        self.pages.insert(index + 1, page);
        self.dirty = true;
        Some(index + 1)
    }

    /// Move page `from` so it ends up at index `to` (both clamped).
    pub fn move_page(&mut self, from: usize, to: usize) -> bool {
        if from >= self.pages.len() {
            return false;
        }
        let to = to.min(self.pages.len() - 1);
        if from == to {
            return false;
        }
        let page = self.pages.remove(from);
        self.pages.insert(to, page);
        self.dirty = true;
        true
    }

    /// True if pages were added, removed or reordered relative to the
    /// source PDF (so saving must rebuild the page tree).
    pub fn page_structure_changed(&self) -> bool {
        if !self.has_source_pdf() {
            return true;
        }
        self.pages
            .iter()
            .enumerate()
            .any(|(i, p)| p.source.pdf_index() != Some(i))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_ops_keep_uids() {
        let mut doc = Document::new_notebook(PaperTemplate::Lined, PageSizePreset::A4.size(false), 3);
        let uids: Vec<_> = doc.pages.iter().map(|p| p.uid).collect();
        assert!(doc.move_page(0, 2));
        assert_eq!(doc.pages[2].uid, uids[0]);
        let i = doc.insert_blank_page(1, PaperTemplate::Grid, None);
        assert_eq!(i, 1);
        assert_eq!(doc.pages.len(), 4);
        assert!(doc.delete_page(1).is_some());
        assert_eq!(doc.pages.len(), 3);
        let d = doc.duplicate_page(0).unwrap();
        assert_ne!(doc.pages[d].uid, doc.pages[0].uid);
        assert!(doc.page_structure_changed());
    }

    #[test]
    fn last_page_cannot_be_deleted() {
        let mut doc = Document::new_notebook(PaperTemplate::Blank, Vec2::new(100.0, 100.0), 1);
        assert!(doc.delete_page(0).is_none());
    }
}
