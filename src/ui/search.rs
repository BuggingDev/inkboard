// SPDX-License-Identifier: GPL-3.0-or-later
//! Find text in the PDF (Ctrl+F).
//!
//! The page text is extracted on a worker thread the first time the search
//! bar opens (and again after the PDF bytes change, e.g. a page turn);
//! results are painted on the pages, Enter / Shift+Enter walk through them,
//! and "Highlight all" turns every hit into a real text highlight.

use std::sync::mpsc::Receiver;
use std::sync::Arc;

use egui::{Align2, Color32, Key, Painter, Vec2};

use crate::app::{Action, AppState};
use crate::canvas::view::PageXform;
use crate::i18n::{tr, trf};
use crate::icons;
use crate::model::{Document, Page};
use crate::textsearch::{self, Hit, PageText};

#[derive(Default)]
pub struct SearchState {
    pub open: bool,
    pub query: String,
    searched: String,
    pub hits: Vec<Hit>,
    pub current: usize,
    /// Extracted text and the document (uid, generation) it belongs to.
    text: Option<((u64, u64, usize), Arc<Vec<PageText>>)>,
    pending: Option<((u64, u64, usize), Receiver<Vec<PageText>>)>,
    focus: bool,
}

impl SearchState {
    pub fn open(&mut self) {
        self.open = true;
        self.focus = true;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.hits.clear();
        self.searched.clear();
    }

    /// Text of `doc` is extracted (starts the worker when needed).
    fn ready(&mut self, doc: &Document, ctx: &egui::Context) -> bool {
        let key = text_key(doc);
        if self.text.as_ref().is_some_and(|(k, _)| *k == key) {
            return true;
        }
        if let Some((k, rx)) = &self.pending {
            if *k == key {
                if let Ok(pages) = rx.try_recv() {
                    self.text = Some((key, Arc::new(pages)));
                    self.pending = None;
                    self.searched.clear();
                    return true;
                }
                return false;
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let bytes = doc.render_bytes.clone();
        let ocr = ocr_pages(doc);
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new().name("inkboard-text".into()).spawn(move || {
            let _ = tx.send(with_ocr(textsearch::extract(&bytes), &ocr));
            ctx.request_repaint();
        });
        self.pending = Some((key, rx));
        false
    }

    /// Search again when the query or the text changed.
    fn refresh(&mut self) {
        if self.query == self.searched {
            return;
        }
        self.searched = self.query.clone();
        self.hits = match &self.text {
            Some((_, pages)) => textsearch::search(pages, &self.query),
            None => Vec::new(),
        };
        self.current = 0;
    }

    /// Run the search synchronously (tests, "highlight all").
    pub fn run_now(&mut self, doc: &Document) {
        let key = text_key(doc);
        if !self.text.as_ref().is_some_and(|(k, _)| *k == key) {
            self.text = Some((key, Arc::new(with_ocr(textsearch::extract(&doc.render_bytes), &ocr_pages(doc)))));
            self.searched.clear();
        }
        self.refresh();
    }
}

/// What the extracted text depends on: the document, its PDF bytes and the
/// recognized words.
fn text_key(doc: &Document) -> (u64, u64, usize) {
    (doc.uid, doc.generation, doc.pages.iter().map(|p| p.ocr.len()).sum())
}

type OcrPages = Vec<(usize, crate::model::PageGeom, Vec<crate::ocr::OcrWord>)>;

fn ocr_pages(doc: &Document) -> OcrPages {
    doc.pages.iter().filter(|p| !p.ocr.is_empty()).filter_map(|p| Some((p.source.pdf_index()?, p.geom.clone(), p.ocr.clone()))).collect()
}

/// Add recognized words to the text of their PDF pages.
fn with_ocr(mut pages: Vec<PageText>, ocr: &OcrPages) -> Vec<PageText> {
    for (index, geom, words) in ocr {
        if let Some(page) = pages.get_mut(*index) {
            page.chars.extend(crate::ocr::page_text(words, geom).chars);
        }
    }
    pages
}

/// Document page that shows PDF page `pdf_page`.
fn doc_page(doc: &Document, pdf_page: usize) -> Option<usize> {
    doc.pages.iter().position(|p| p.source.pdf_index() == Some(pdf_page))
}

/// Move to hit `step` places away from the current one and show it.
pub fn step(state: &mut AppState, step: i32) {
    let n = state.search.hits.len();
    if n == 0 {
        return;
    }
    let cur = state.search.current as i64 + step as i64;
    state.search.current = cur.rem_euclid(n as i64) as usize;
    let Some(doc) = state.doc.as_ref() else { return };
    let hit = &state.search.hits[state.search.current];
    let Some(i) = doc_page(doc, hit.pdf_page) else { return };
    let Some(r) = hit.rects.first().copied() else { return };
    if !state.view.visible_pages().contains(&i) {
        state.view.scroll_to_page(i);
    }
    let on_screen = state.view.page_to_screen(i, r.center());
    let canvas = state.view.canvas_rect;
    if !canvas.shrink(40.0).contains(on_screen) {
        state.view.pan(canvas.center() - on_screen);
    }
}

/// Turn every hit into a text highlight (one undo step per page).
pub fn highlight_all(state: &mut AppState) {
    let color = state.settings.highlighter.color;
    let opacity = state.settings.highlighter.opacity;
    let sel = state.selection.ids.clone();
    let Some(doc) = state.doc.as_mut() else { return };
    state.search.run_now(doc);
    let hits = state.search.hits.clone();
    if hits.is_empty() {
        return;
    }
    let mut pages: Vec<usize> = hits.iter().filter_map(|h| doc_page(doc, h.pdf_page)).collect();
    pages.sort_unstable();
    pages.dedup();
    for &pi in &pages {
        state.history.record_page(doc, pi, &sel, tr("Vurgu"), None, state.time);
        let on_page: Vec<&Hit> = hits.iter().filter(|h| doc_page(doc, h.pdf_page) == Some(pi)).collect();
        for hit in on_page {
            let ann = crate::model::Annotation::new(crate::model::Kind::Highlight { rects: hit.rects.clone() }, color, 1.0, opacity);
            doc.pages[pi].annotations.push(ann);
        }
    }
    doc.dirty = true;
    state.info(trf("{} sonuç vurgulandı.", &[&hits.len()]));
}

/// Paint the hits on one page (the current one stronger).
pub fn paint_page(painter: &Painter, search: &SearchState, page: &Page, xf: &PageXform) {
    if !search.open || search.hits.is_empty() {
        return;
    }
    let Some(pdf) = page.source.pdf_index() else { return };
    for (i, hit) in search.hits.iter().enumerate().filter(|(_, h)| h.pdf_page == pdf) {
        let current = i == search.current;
        let fill = if current { Color32::from_rgba_unmultiplied(255, 140, 0, 110) } else { Color32::from_rgba_unmultiplied(255, 200, 0, 70) };
        for r in &hit.rects {
            let s = xf.rect_to_screen(*r).expand(1.0);
            painter.rect_filled(s, 2.0, fill);
            if current {
                painter.rect_stroke(s, 2.0, egui::Stroke::new(1.5, Color32::from_rgb(230, 110, 0)), egui::StrokeKind::Outside);
            }
        }
    }
}

/// The search bar, top right of the canvas.
pub fn show(ctx: &egui::Context, state: &mut AppState) {
    if !state.search.open {
        return;
    }
    let Some(doc) = state.doc.as_ref() else {
        state.search.close();
        return;
    };
    if doc.board {
        state.search.close();
        return;
    }
    let ready = state.search.ready(doc, ctx);
    if ready {
        state.search.refresh();
    }
    let canvas = state.view.canvas_rect;
    let mut actions: Vec<Action> = Vec::new();
    egui::Area::new(egui::Id::unique("search-bar"))
        .order(egui::Order::Foreground)
        .fixed_pos(canvas.right_top() + Vec2::new(-16.0, 12.0))
        .pivot(Align2::RIGHT_TOP)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(icons::rich(icons::SEARCH, 16.0));
                    let edit = ui.add(egui::TextEdit::singleline(&mut state.search.query).hint_text(tr("Metinde ara")).desired_width(200.0));
                    if state.search.focus {
                        edit.request_focus();
                        state.search.focus = false;
                    }
                    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if enter {
                        let back = ui.input(|i| i.modifiers.shift);
                        actions.push(Action::SearchStep(if back { -1 } else { 1 }));
                        edit.request_focus();
                    }
                    if ui.input(|i| i.key_pressed(Key::Escape)) {
                        actions.push(Action::CloseSearch);
                    }
                    let n = state.search.hits.len();
                    let label = if !ready {
                        tr("Metin okunuyor…").to_string()
                    } else if state.search.query.trim().is_empty() {
                        String::new()
                    } else if n == 0 {
                        tr("Bulunamadı").to_string()
                    } else {
                        format!("{} / {}", state.search.current + 1, n)
                    };
                    ui.label(egui::RichText::new(label).weak());
                    if ui
                        .add_enabled(!state.ocr.running(), egui::Button::new(icons::rich(icons::OCR, 14.0)))
                        .on_hover_text(tr("Taranmış sayfalarda metni tanı (OCR)"))
                        .clicked()
                    {
                        actions.push(Action::RunOcr);
                    }
                    ui.add_enabled_ui(n > 0, |ui| {
                        if ui.button(icons::rich(icons::UP, 14.0)).on_hover_text(tr("Önceki (Shift+Enter)")).clicked() {
                            actions.push(Action::SearchStep(-1));
                        }
                        if ui.button(icons::rich(icons::DOWN, 14.0)).on_hover_text(tr("Sonraki (Enter)")).clicked() {
                            actions.push(Action::SearchStep(1));
                        }
                        if ui.button(icons::rich(icons::HIGHLIGHTER, 14.0)).on_hover_text(tr("Tüm sonuçları vurgula")).clicked() {
                            actions.push(Action::HighlightSearchResults);
                        }
                    });
                    if ui.button(icons::rich(icons::CLOSE, 14.0)).on_hover_text(tr("Kapat (Esc)")).clicked() {
                        actions.push(Action::CloseSearch);
                    }
                });
            });
        });
    state.actions.extend(actions);
}

#[cfg(test)]
mod tests {
    use crate::app::{actions, Action, AppState};
    use crate::settings::Settings;

    #[test]
    fn search_finds_steps_and_highlights() {
        let dir = std::env::temp_dir().join("inkboard-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("search.pdf");
        std::fs::write(&path, crate::textsearch::tests::text_pdf()).unwrap();
        let ctx = egui::Context::default();
        let mut state = AppState::new(&ctx, Settings::default());
        actions::apply(&mut state, &ctx, Action::Open(path.clone()));
        assert!(state.doc.is_some());
        actions::apply(&mut state, &ctx, Action::OpenSearch);
        assert!(state.search.open);
        state.search.query = "o".into();
        state.search.run_now(state.doc.as_ref().unwrap());
        assert_eq!(state.search.hits.len(), 4);
        actions::apply(&mut state, &ctx, Action::SearchStep(-1));
        assert_eq!(state.search.current, 3);
        actions::apply(&mut state, &ctx, Action::SearchStep(1));
        assert_eq!(state.search.current, 0);
        state.search.query = "hello world".into();
        actions::apply(&mut state, &ctx, Action::HighlightSearchResults);
        let page = &state.doc.as_ref().unwrap().pages[0];
        let hl: Vec<_> = page.annotations.iter().filter(|a| matches!(a.kind, crate::model::Kind::Highlight { .. })).collect();
        assert_eq!(hl.len(), 1);
        assert!(state.doc.as_ref().unwrap().dirty);
        actions::apply(&mut state, &ctx, Action::Undo);
        assert!(state.doc.as_ref().unwrap().pages[0].annotations.is_empty());
        actions::apply(&mut state, &ctx, Action::CloseSearch);
        assert!(!state.search.open);
        let _ = std::fs::remove_file(&path);
    }
}
