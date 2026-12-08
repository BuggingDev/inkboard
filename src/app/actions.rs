// SPDX-License-Identifier: GPL-3.0-or-later
//! Requested operations and their dispatcher.
//!
//! UI components push [`Action`]s; [`apply_all`] runs them once per frame
//! after the UI pass. Actions that would discard unsaved work go through the
//! "unsaved changes" dialog first.

use std::path::PathBuf;

use egui::{Color32, Pos2, Vec2};

use super::state::{AppState, Tool};
use super::tabs;
use crate::model::{new_id, Document, PageSizePreset, PaperTemplate};
use crate::settings::ThemeMode;
use crate::ui::dialogs::{FileRequest, Modal};
use crate::{export, pdfio};
use crate::i18n::{tr, trf};

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    // --- files ------------------------------------------------------------
    NewNotebook { template: PaperTemplate, size: PageSizePreset, landscape: bool },
    /// A new endless whiteboard with this background.
    NewBoard { template: PaperTemplate },
    OpenDialog,
    Open(PathBuf),
    Save,
    SaveAsDialog,
    SaveAs(PathBuf),
    /// Export the current page as PNG (asks for a file name).
    ExportPngDialog,
    ExportPng(PathBuf),
    /// Export every page as PNG into a folder (asks for the folder).
    ExportAllPngDialog,
    ExportAllPng(PathBuf),
    CloseDocument,
    Quit,
    /// Run the wrapped action without the unsaved-changes check.
    Force(Box<Action>),
    /// Save, then run the wrapped action if saving succeeded.
    SaveThen(Box<Action>),
    /// Restore a recovery snapshot (path of the snapshot file).
    RestoreRecovery(PathBuf),
    /// Delete a recovery snapshot.
    DiscardRecovery(PathBuf),

    // --- tabs -------------------------------------------------------------
    /// An empty tab (start screen) right of the current one.
    NewTab,
    SwitchTab(usize),
    /// Close tab `i` (asks about unsaved changes like `CloseDocument`).
    CloseTab(usize),
    NextTab,
    PrevTab,

    // --- edit -------------------------------------------------------------
    Undo,
    Redo,
    DeleteSelection,
    SelectAll,
    ClearSelection,
    Copy,
    Cut,
    Paste,
    Duplicate,
    /// Change width / opacity / text size of the selected annotations (one
    /// coalesced undo step per property while a slider is dragged).
    StyleSelection { width: Option<f32>, opacity: Option<f32>, font_size: Option<f32> },
    /// Move the selection above (`front`) or below the other annotations of
    /// its page.
    ArrangeSelection { front: bool },

    // --- tools ------------------------------------------------------------
    SetTool(Tool),
    /// Swap current and previous tool.
    SwapTool,
    /// Set the current tool's color (and the selection's, if any).
    SetColor(Color32),
    /// Multiply the current tool's width (`[` / `]` keys).
    ScaleWidth(f32),
    SetWidth(f32),
    /// Opacity (0..1) of the current tool.
    SetOpacity(f32),
    /// Font size of new text boxes.
    SetTextSize(f32),
    /// Board: keep the shape tool after drawing (Excalidraw's lock, Q).
    ToggleToolLock,
    /// Board: hide / show the background pattern (Ctrl+').
    ToggleBoardGrid,
    /// Set the document's drawing scale ("1 : ratio") and re-label every
    /// measurement in it.
    SetMeasureScale(f32),
    /// Find text in the PDF (Ctrl+F).
    OpenSearch,
    /// Save the selection as a stamp / signature.
    SaveSelectionAsStamp,
    /// Place stamp `i` in the middle of the view.
    InsertStamp(usize),
    DeleteStamp(usize),
    /// Insert a picture (PNG / JPEG).
    InsertImageDialog,
    /// Save a copy with every annotation burned into the pages.
    SaveFlattenedDialog,
    /// Recognize the text of scanned pages (OCR).
    RunOcr,
    /// Show the live collaboration window.
    OpenCollab,
    /// Open the document received from a collaboration host in a new tab.
    AdoptDocument,
    SaveFlattened(PathBuf),
    InsertImage(PathBuf),
    CloseSearch,
    SearchStep(i32),
    HighlightSearchResults,

    // --- pages ------------------------------------------------------------
    InsertPage { at: usize, template: PaperTemplate },
    DeletePage(usize),
    DuplicatePage(usize),
    /// Turn a page a quarter turn (clockwise when `cw`).
    RotatePage { page: usize, cw: bool },
    MovePage { from: usize, to: usize },
    /// Remove every annotation of a page.
    ClearPage(usize),
    /// Change the paper of a blank page.
    SetPageTemplate { page: usize, template: PaperTemplate },
    GoToPage(usize),
    NextPage,
    PrevPage,
    FirstPage,
    LastPage,

    // --- view -------------------------------------------------------------
    ZoomIn,
    ZoomOut,
    /// Absolute zoom (1.0 = 100 %).
    ZoomTo(f32),
    FitWidth,
    FitPage,
    /// Board: zoom to show the whole drawing (Shift+1).
    FitContent,
    /// Zoom to the selection (Shift+2).
    FitSelection,
    ToggleSidebar,
    ToggleInspector,
    ToggleStatusBar,
    ToggleFocusMode,
    ToggleFullscreen,
    ToggleDarkMode,
    ToggleNightPages,

    // --- windows ----------------------------------------------------------
    OpenSettings,
    OpenPenTest,
    OpenShortcuts,
    OpenAbout,
    OpenQuickMenu(Pos2),
}

impl Action {
    /// Actions that replace or close the current document.
    fn discards_document(&self) -> bool {
        // Opening and creating use a new tab; only closing loses work.
        matches!(self, Action::CloseDocument | Action::Quit)
    }
}

/// Apply all queued actions.
pub fn apply_all(state: &mut AppState, ctx: &egui::Context) {
    // Actions may queue further actions; bound the loop.
    for _ in 0..8 {
        if state.actions.is_empty() {
            break;
        }
        let actions = std::mem::take(&mut state.actions);
        for action in actions {
            apply(state, ctx, action);
        }
    }
}

/// Page operations make no sense on an endless board.
fn board_refuses(state: &mut AppState, action: &Action) -> bool {
    let page_op = matches!(
        action,
        Action::InsertPage { .. } | Action::DeletePage(_) | Action::DuplicatePage(_) | Action::MovePage { .. } | Action::RotatePage { .. }
    );
    if page_op && state.doc.as_ref().is_some_and(|d| d.board) {
        state.info(tr("Tahtanın sayfaları yok: her yere çizebilirsiniz."));
        return true;
    }
    false
}

pub fn apply(state: &mut AppState, ctx: &egui::Context, action: Action) {
    if action.discards_document() && state.is_dirty() {
        state.dialogs.modal = Modal::Unsaved(Box::new(action));
        return;
    }
    if board_refuses(state, &action) {
        return;
    }
    match action {
        Action::Force(inner) => {
            if let Some(doc) = state.doc.as_mut() {
                doc.dirty = false;
            }
            apply(state, ctx, *inner);
        }
        Action::SaveThen(inner) => {
            if save(state) {
                apply(state, ctx, *inner);
            }
        }

        // --- files --------------------------------------------------------
        Action::NewNotebook { template, size, landscape } => {
            tabs::prepare_for_document(state);
            close_document(state);
            let doc = Document::new_notebook(template, size.size(landscape), 1);
            install_document(state, doc);
            state.success(tr("Yeni defter oluşturuldu."));
        }
        Action::NewBoard { template } => {
            tabs::prepare_for_document(state);
            close_document(state);
            install_document(state, Document::new_board(template, state.settings.board_dark));
            state.success(tr("Yeni tahta: her yöne sonsuz. Boşluk ya da orta tuşla kaydırın, Ctrl + tekerlekle yakınlaştırın."));
        }
        Action::NewTab => tabs::new_tab(state),
        Action::SwitchTab(i) => tabs::switch_to(state, i),
        Action::NextTab => tabs::cycle(state, 1),
        Action::PrevTab => tabs::cycle(state, -1),
        Action::CloseTab(i) => {
            tabs::switch_to(state, i);
            apply(state, ctx, Action::CloseDocument);
        }
        Action::OpenDialog => {
            let dir = state.settings.last_open_dir.clone();
            state.dialogs.request(FileRequest::OpenPdf, dir, None);
        }
        Action::Open(path) => open(state, path),
        Action::Save => {
            save(state);
        }
        Action::SaveAsDialog => {
            let (dir, name) = suggested_location(state, "pdf");
            state.dialogs.request(FileRequest::SavePdfAs, dir, Some(name));
        }
        Action::SaveAs(mut path) => {
            if path.extension().is_none() {
                path.set_extension("pdf");
            }
            if let Some(doc) = state.doc.as_mut() {
                doc.path = Some(path.clone());
                doc.title = path.file_stem().and_then(|s| s.to_str()).unwrap_or(tr("Adsız")).to_string();
            }
            save(state);
        }
        Action::ExportPngDialog => {
            if state.doc.is_none() {
                return;
            }
            let (dir, name) = suggested_location(state, "png");
            let dir = state.settings.last_export_dir.clone().or(dir);
            state.dialogs.request(FileRequest::ExportPng, dir, Some(name));
        }
        Action::ExportPng(mut path) => {
            if path.extension().is_none() {
                path.set_extension("png");
            }
            let page = state.current_page();
            let Some(doc) = state.doc.as_ref() else { return };
            // A board is exported around its drawing.
            let doc = &doc.for_saving();
            match export::export_page_png(doc, page, export::DEFAULT_EXPORT_SCALE, &path) {
                Ok(()) => {
                    state.settings.last_export_dir = path.parent().map(|p| p.to_path_buf());
                    state.settings_changed();
                    state.success(trf("PNG kaydedildi: {}", &[&path.display()]));
                }
                Err(e) => state.error(trf("PNG kaydedilemedi: {}", &[&e])),
            }
        }
        Action::ExportAllPngDialog => {
            if state.doc.is_none() {
                return;
            }
            let dir = state.settings.last_export_dir.clone();
            state.dialogs.request(FileRequest::ExportAllPng, dir, None);
        }
        Action::ExportAllPng(dir) => {
            let Some(doc) = state.doc.as_ref() else { return };
            let doc = &doc.for_saving();
            match export::export_all_png(doc, &dir, export::DEFAULT_EXPORT_SCALE) {
                Ok(n) => {
                    state.settings.last_export_dir = Some(dir.clone());
                    state.settings_changed();
                    state.success(trf("{} sayfa PNG olarak kaydedildi: {}", &[&n, &dir.display()]));
                }
                Err(e) => state.error(trf("Dışa aktarma başarısız: {}", &[&e])),
            }
        }
        Action::CloseDocument => {
            let had_doc = state.doc.is_some();
            close_document(state);
            tabs::remove_active(state);
            if had_doc {
                state.info(tr("Belge kapatıldı."));
            }
        }
        Action::Quit => {
            // Unsaved work in another tab: show it and ask there.
            if let Some(i) = tabs::first_dirty_parked(state) {
                tabs::switch_to(state, i);
                state.dialogs.modal = Modal::Unsaved(Box::new(Action::Quit));
                return;
            }
            if let Some(doc) = state.doc.as_ref() {
                state.autosave.on_closed(doc);
            }
            for doc in state.tabs.parked_docs() {
                state.autosave.on_closed(doc);
            }
            state.allow_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        Action::RestoreRecovery(file) => match crate::autosave::restore(&file) {
            Ok(doc) => {
                tabs::prepare_for_document(state);
                close_document(state);
                install_document(state, doc);
                if let Some(doc) = state.doc.as_mut() {
                    doc.dirty = true;
                    state.autosave.adopt(doc, file);
                }
                state.success(tr("Kaydedilmemiş çalışma geri yüklendi."));
            }
            Err(e) => state.error(trf("Kurtarma başarısız: {}", &[&e])),
        },
        Action::DiscardRecovery(file) => {
            crate::autosave::discard(&file);
            state.welcome.refresh();
        }
        Action::StyleSelection { width, opacity, font_size } => style_selection(state, width, opacity, font_size),
        Action::ArrangeSelection { front } => arrange_selection(state, front),
        Action::ClearPage(i) => {
            let sel = state.selection.ids.clone();
            let Some(doc) = state.doc.as_mut() else { return };
            if doc.pages.get(i).is_none_or(|p| p.annotations.is_empty()) {
                return;
            }
            state.history.record_page(doc, i, &sel, tr("Sayfadaki notları temizle"), None, state.time);
            doc.pages[i].annotations.clear();
            doc.dirty = true;
            state.selection.clear();
            state.info(tr("Sayfadaki notlar silindi (Ctrl+Z ile geri alın)."));
        }
        Action::SetPageTemplate { page, template } => {
            let sel = state.selection.ids.clone();
            let Some(doc) = state.doc.as_mut() else { return };
            match doc.pages.get(page).map(|p| p.source.template()) {
                Some(Some(t)) if t != template => {}
                _ => return,
            }
            state.history.record_pages(doc, &sel, tr("Kâğıt deseni"));
            doc.pages[page].source = crate::model::PageSource::Blank { template };
            doc.dirty = true;
            if doc.board && template != PaperTemplate::Blank {
                state.settings.board_pattern = template;
                state.settings_changed();
            }
        }

        // --- edit ---------------------------------------------------------
        Action::Undo => {
            let sel = state.selection.ids.clone();
            let Some(doc) = state.doc.as_mut() else { return };
            match state.history.undo(doc, &sel) {
                Some(r) => {
                    state.engine.cancel();
                    state.selection.set(r.page, r.selection);
                    sync_render_rotation(state);
                    state.info(trf("Geri alındı: {}", &[&r.label]));
                }
                None => state.info(tr("Geri alınacak işlem yok.")),
            }
        }
        Action::Redo => {
            let sel = state.selection.ids.clone();
            let Some(doc) = state.doc.as_mut() else { return };
            match state.history.redo(doc, &sel) {
                Some(r) => {
                    state.engine.cancel();
                    state.selection.set(r.page, r.selection);
                    sync_render_rotation(state);
                    state.info(trf("Yinelendi: {}", &[&r.label]));
                }
                None => state.info(tr("Yinelenecek işlem yok.")),
            }
        }
        Action::DeleteSelection => {
            if state.selection.is_empty() {
                return;
            }
            let page = state.selection.page;
            let ids = state.selection.ids.clone();
            let Some(doc) = state.doc.as_mut() else { return };
            if page >= doc.pages.len() {
                return;
            }
            state.history.record_page(doc, page, &ids, tr("Sil"), None, state.time);
            let mut n = 0;
            for id in &ids {
                if doc.pages[page].remove(*id) {
                    n += 1;
                }
            }
            if n > 0 {
                doc.dirty = true;
                state.selection.clear();
                state.info(trf("{} nesne silindi.", &[&n]));
            } else {
                state.history.discard_last();
            }
        }
        Action::SelectAll => {
            let page = state.current_page();
            if let Some(doc) = state.doc.as_ref() {
                if let Some(p) = doc.pages.get(page) {
                    let ids = p.annotations.iter().map(|a| a.id).collect();
                    state.selection.set(page, ids);
                    state.tools.set(Tool::Select);
                }
            }
        }
        Action::ClearSelection => state.selection.clear(),
        Action::Copy | Action::Cut => {
            let cut = action == Action::Cut;
            let page = state.selection.page;
            let ids = state.selection.ids.clone();
            let Some(doc) = state.doc.as_mut() else { return };
            let Some(p) = doc.pages.get(page) else { return };
            let items: Vec<_> = p.annotations.iter().filter(|a| ids.contains(&a.id)).cloned().collect();
            if items.is_empty() {
                return;
            }
            let n = items.len();
            state.clipboard = items;
            if cut {
                state.history.record_page(doc, page, &ids, tr("Kes"), None, state.time);
                for id in &ids {
                    doc.pages[page].remove(*id);
                }
                doc.dirty = true;
                state.selection.clear();
                state.info(trf("{} nesne kesildi.", &[&n]));
            } else {
                state.info(trf("{} nesne kopyalandı.", &[&n]));
            }
        }
        Action::Paste | Action::Duplicate => {
            if action == Action::Duplicate {
                // Duplicate = copy + paste in place with an offset.
                apply(state, ctx, Action::Copy);
            }
            if state.clipboard.is_empty() {
                return;
            }
            let page = state.current_page();
            let items = state.clipboard.clone();
            let sel = state.selection.ids.clone();
            let Some(doc) = state.doc.as_mut() else { return };
            if page >= doc.pages.len() {
                return;
            }
            state.history.record_page(doc, page, &sel, tr("Yapıştır"), None, state.time);
            let mut ids = Vec::new();
            for mut a in items {
                a.id = new_id();
                a.source = None;
                a.nm = None;
                a.translate(Vec2::splat(12.0));
                ids.push(a.id);
                doc.pages[page].annotations.push(a);
            }
            // Next paste lands a bit further away.
            for a in &mut state.clipboard {
                a.translate(Vec2::splat(12.0));
            }
            doc.dirty = true;
            state.selection.set(page, ids);
            state.tools.set(Tool::Select);
        }

        // --- tools --------------------------------------------------------
        Action::SetTool(tool) => {
            state.engine.cancel();
            state.tools.set(tool);
        }
        Action::SwapTool => {
            state.engine.cancel();
            state.tools.swap();
        }
        Action::SetColor(color) => {
            let tool = state.tools.effective();
            if tool == Tool::Text {
                state.settings.text_color = color;
            } else {
                state.style_mut(tool).color = color;
            }
            state.settings_changed();
            recolor_selection(state, color);
        }
        Action::ScaleWidth(factor) => {
            let tool = state.tools.effective();
            if tool == Tool::Eraser {
                state.settings.eraser_size = (state.settings.eraser_size * factor).clamp(4.0, 200.0);
            } else {
                let st = state.style_mut(tool);
                st.width = (st.width * factor).clamp(0.2, 60.0);
            }
            state.settings_changed();
        }
        Action::SetOpacity(o) => {
            let tool = state.tools.effective();
            state.style_mut(tool).opacity = o.clamp(0.05, 1.0);
            state.settings_changed();
        }
        Action::SetTextSize(s) => {
            state.settings.text_size = s.clamp(4.0, 200.0);
            state.settings_changed();
        }
        Action::ToggleBoardGrid => {
            let Some(current) = state.doc.as_ref().filter(|d| d.board).and_then(|d| d.pages.first()).and_then(|p| p.source.template()) else {
                return;
            };
            let next = if current == PaperTemplate::Blank {
                if state.settings.board_pattern == PaperTemplate::Blank { PaperTemplate::Dots } else { state.settings.board_pattern }
            } else {
                PaperTemplate::Blank
            };
            apply(state, ctx, Action::SetPageTemplate { page: 0, template: next });
        }
        Action::SetMeasureScale(ratio) => {
            if !(ratio.is_finite() && ratio > 0.0) {
                return;
            }
            let unit = state.settings.measure.unit;
            let Some(doc) = state.doc.as_mut() else { return };
            let sel = state.selection.ids.clone();
            state.history.record_scale(doc, &sel, tr("Çizim ölçeği"));
            doc.measure = crate::model::MeasureConfig { unit, units_per_point: unit.default_units_per_point() * ratio };
            for page in &mut doc.pages {
                for a in &mut page.annotations {
                    if let crate::model::Kind::Measure { unit, units_per_point, .. } | crate::model::Kind::Area { unit, units_per_point, .. } = &mut a.kind {
                        *units_per_point = unit.default_units_per_point() * ratio;
                    }
                }
            }
            doc.dirty = true;
            let shown = format!("{}", (ratio * 1000.0).round() / 1000.0);
            state.info(trf("Çizim ölçeği 1:{}", &[&shown]));
        }
        Action::OpenSearch => {
            if state.doc.as_ref().is_some_and(|d| d.board || !d.pages.iter().any(|p| p.source.pdf_index().is_some())) {
                state.info(tr("Bu belgede aranacak PDF metni yok."));
                return;
            }
            state.search.open();
        }
        Action::CloseSearch => state.search.close(),
        Action::SaveSelectionAsStamp => {
            let Some(doc) = state.doc.as_ref() else { return };
            let Some(page) = doc.pages.get(state.selection.page) else { return };
            let anns: Vec<_> = page.annotations.iter().filter(|a| state.selection.ids.contains(&a.id)).cloned().collect();
            if anns.is_empty() {
                state.info(tr("Önce damga yapılacak notları seçin."));
                return;
            }
            let name = trf("Damga {}", &[&(state.stamps.stamps.len() + 1)]);
            state.stamps.add(name.clone(), &anns);
            match state.stamps.save() {
                Ok(()) => state.success(trf("“{}” kaydedildi. Araç çubuğundaki imza düğmesinden yerleştirin.", &[&name])),
                Err(e) => state.error(trf("Damga kaydedilemedi: {}", &[&e])),
            }
        }
        Action::InsertStamp(i) => {
            let canvas = state.view.canvas_rect;
            let page = state.view.page_at(canvas.center()).unwrap_or_else(|| state.view.current_page());
            let center = state.view.screen_to_page(page, canvas.center());
            let anns = state.stamps.instantiate(i, center);
            if anns.is_empty() {
                return;
            }
            let sel = state.selection.ids.clone();
            let Some(doc) = state.doc.as_mut() else { return };
            if page >= doc.pages.len() {
                return;
            }
            state.history.record_page(doc, page, &sel, tr("Damga"), None, state.time);
            let ids: Vec<_> = anns.iter().map(|a| a.id).collect();
            doc.pages[page].annotations.extend(anns);
            doc.dirty = true;
            state.engine.cancel();
            state.tools.set(Tool::Select);
            state.selection.set(page, ids);
        }
        Action::OpenCollab => state.collab.open = true,
        Action::AdoptDocument => {
            let Some(doc) = state.collab.incoming.take() else { return };
            tabs::prepare_for_document(state);
            close_document(state);
            install_document(state, doc);
        }
        Action::RunOcr => {
            let Some(doc) = state.doc.as_ref() else { return };
            if state.ocr.running() {
                return;
            }
            if !doc.has_source_pdf() {
                state.info(tr("OCR, PDF sayfaları içindir."));
                return;
            }
            state.ocr.start(doc, ctx);
            state.info(tr("Metin tanınıyor…"));
        }
        Action::SaveFlattenedDialog => {
            let Some(doc) = state.doc.as_ref() else { return };
            let name = format!("{} (flat).pdf", doc.title.trim_end_matches(".pdf"));
            let dir = state.settings.last_open_dir.clone();
            state.dialogs.request(FileRequest::SaveFlattened, dir, Some(name));
        }
        Action::SaveFlattened(path) => {
            let Some(doc) = state.doc.as_mut() else { return };
            state.engine.commit(doc, &mut state.history, state.time);
            match pdfio::save_flattened(&doc.for_saving(), &path) {
                Ok(_) => state.success(trf("Düzleştirilmiş kopya kaydedildi: {}", &[&path.display()])),
                Err(e) => state.error(trf("Kaydedilemedi: {}", &[&e])),
            }
        }
        Action::InsertImageDialog => {
            if state.doc.is_some() {
                let dir = state.settings.last_open_dir.clone();
                state.dialogs.request(FileRequest::InsertImage, dir, None);
            }
        }
        Action::InsertImage(path) => {
            let image = match std::fs::read(&path).map_err(|e| e.to_string()).and_then(prepare_image) {
                Ok(i) => i,
                Err(e) => {
                    state.error(trf("Görsel açılamadı (PNG ya da JPEG olmalı): {}", &[&e]));
                    return;
                }
            };
            let canvas = state.view.canvas_rect;
            let zoom = state.view.zoom.max(0.01);
            let page = state.view.page_at(canvas.center()).unwrap_or_else(|| state.view.current_page());
            let center = state.view.screen_to_page(page, canvas.center());
            // Natural size at 96 dpi, at most 60 % of the visible area.
            let mut size = egui::vec2(image.size[0] as f32, image.size[1] as f32) * 0.75;
            let fit = (canvas.width() * 0.6 / zoom / size.x).min(canvas.height() * 0.6 / zoom / size.y);
            if fit < 1.0 {
                size *= fit;
            }
            let sel = state.selection.ids.clone();
            let Some(doc) = state.doc.as_mut() else { return };
            if page >= doc.pages.len() {
                return;
            }
            state.history.record_page(doc, page, &sel, tr("Görsel"), None, state.time);
            let rect = egui::Rect::from_center_size(center, size);
            let ann = crate::model::Annotation::new(crate::model::Kind::Image { rect, image }, Color32::WHITE, 1.0, 1.0);
            let id = ann.id;
            doc.pages[page].annotations.push(ann);
            doc.dirty = true;
            state.engine.cancel();
            state.tools.set(Tool::Select);
            state.selection.set(page, vec![id]);
            if let Some(dir) = path.parent() {
                state.settings.last_open_dir = Some(dir.to_path_buf());
            }
        }
        Action::DeleteStamp(i) => {
            if i < state.stamps.stamps.len() {
                state.stamps.stamps.remove(i);
                if let Err(e) = state.stamps.save() {
                    state.error(trf("Damga kaydedilemedi: {}", &[&e]));
                }
            }
        }
        Action::SearchStep(n) => crate::ui::search::step(state, n),
        Action::HighlightSearchResults => crate::ui::search::highlight_all(state),
        Action::ToggleToolLock => {
            state.tools.lock = !state.tools.lock;
            state.info(if state.tools.lock { tr("Araç kilitli: çizdikten sonra araç değişmez (Q).") } else { tr("Araç kilidi açık (Q).") });
        }
        Action::SetWidth(w) => {
            let tool = state.tools.effective();
            if tool == Tool::Eraser {
                state.settings.eraser_size = w.clamp(4.0, 200.0);
            } else {
                state.style_mut(tool).width = w.clamp(0.2, 60.0);
            }
            state.settings_changed();
        }

        // --- pages --------------------------------------------------------
        Action::InsertPage { at, template } => {
            if state.collab.active() && state.doc.as_ref().is_some_and(|d| state.collab.shares(d)) {
                state.info(tr("Birlikte çalışırken sayfa düzeni değiştirilemez."));
                return;
            }
            let sel = state.selection.ids.clone();
            let Some(doc) = state.doc.as_mut() else { return };
            state.history.record_pages(doc, &sel, tr("Sayfa ekle"));
            let i = doc.insert_blank_page(at, template, None);
            state.selection.clear();
            state.view.scroll_to_page(i);
            state.info(trf("Sayfa {} eklendi.", &[&(i + 1)]));
        }
        Action::DeletePage(i) => {
            if state.collab.active() && state.doc.as_ref().is_some_and(|d| state.collab.shares(d)) {
                state.info(tr("Birlikte çalışırken sayfa düzeni değiştirilemez."));
                return;
            }
            let sel = state.selection.ids.clone();
            let Some(doc) = state.doc.as_mut() else { return };
            if doc.pages.len() <= 1 {
                state.warn(tr("Son sayfa silinemez."));
                return;
            }
            state.history.record_pages(doc, &sel, tr("Sayfa sil"));
            if doc.delete_page(i).is_some() {
                state.selection.clear();
                state.info(trf("Sayfa {} silindi.", &[&(i + 1)]));
            } else {
                state.history.discard_last();
            }
        }
        Action::DuplicatePage(i) => {
            if state.collab.active() && state.doc.as_ref().is_some_and(|d| state.collab.shares(d)) {
                state.info(tr("Birlikte çalışırken sayfa düzeni değiştirilemez."));
                return;
            }
            let sel = state.selection.ids.clone();
            let Some(doc) = state.doc.as_mut() else { return };
            state.history.record_pages(doc, &sel, tr("Sayfayı çoğalt"));
            match doc.duplicate_page(i) {
                Some(n) => {
                    state.view.scroll_to_page(n);
                    state.info(trf("Sayfa {} çoğaltıldı.", &[&(i + 1)]));
                }
                None => state.history.discard_last(),
            }
        }
        Action::RotatePage { page, cw } => {
            if state.collab.active() && state.doc.as_ref().is_some_and(|d| state.collab.shares(d)) {
                state.info(tr("Birlikte çalışırken sayfa düzeni değiştirilemez."));
                return;
            }
            let sel = state.selection.ids.clone();
            let Some(doc) = state.doc.as_mut() else { return };
            if page >= doc.pages.len() {
                return;
            }
            state.history.record_pages(doc, &sel, tr("Sayfayı döndür"));
            doc.rotate_page(page, cw);
            doc.dirty = true;
            state.selection.clear();
            sync_render_rotation(state);
            state.info(trf("Sayfa {} döndürüldü.", &[&(page + 1)]));
        }
        Action::MovePage { from, to } => {
            if state.collab.active() && state.doc.as_ref().is_some_and(|d| state.collab.shares(d)) {
                state.info(tr("Birlikte çalışırken sayfa düzeni değiştirilemez."));
                return;
            }
            let sel = state.selection.ids.clone();
            let Some(doc) = state.doc.as_mut() else { return };
            state.history.record_pages(doc, &sel, tr("Sayfayı taşı"));
            if doc.move_page(from, to) {
                state.selection.clear();
            } else {
                state.history.discard_last();
            }
        }
        Action::GoToPage(i) => {
            let n = state.page_count();
            if n > 0 {
                state.view.scroll_to_page(i.min(n - 1));
            }
        }
        Action::NextPage => {
            let n = state.page_count();
            if n > 0 {
                let i = (state.current_page() + 1).min(n - 1);
                state.view.scroll_to_page(i);
            }
        }
        Action::PrevPage => {
            let i = state.current_page().saturating_sub(1);
            state.view.scroll_to_page(i);
        }
        Action::FirstPage => state.view.scroll_to_page(0),
        Action::LastPage => {
            let n = state.page_count();
            state.view.scroll_to_page(n.saturating_sub(1));
        }

        // --- view ---------------------------------------------------------
        Action::ZoomIn => state.view.zoom_by(1.2, None),
        Action::ZoomOut => state.view.zoom_by(1.0 / 1.2, None),
        Action::ZoomTo(z) => state.view.set_zoom(z, None),
        Action::FitWidth if state.view.board => apply(state, ctx, Action::FitContent),
        Action::FitWidth => state.view.fit_width(),
        Action::FitPage if state.view.board => apply(state, ctx, Action::FitContent),
        Action::FitPage => {
            let page = state.current_page();
            state.view.fit_page(page);
        }
        Action::FitContent => {
            let Some(doc) = state.doc.as_ref() else { return };
            if !doc.board {
                return apply(state, ctx, Action::FitPage);
            }
            let mut bb = egui::Rect::NOTHING;
            for a in doc.pages.iter().flat_map(|p| &p.annotations) {
                bb = bb.union(a.bbox());
            }
            if bb.is_positive() {
                state.view.fit_rect(bb.expand(20.0));
            } else {
                state.view.set_zoom(1.0, None);
            }
        }
        Action::FitSelection => {
            let Some(doc) = state.doc.as_ref() else { return };
            let Some(bb) = crate::canvas::select::selection_bbox(doc, &state.selection) else {
                state.info(tr("Seçim yok."));
                return;
            };
            if state.view.board {
                state.view.fit_rect(bb.expand(20.0));
            } else {
                let page = state.selection.page;
                state.view.fit_page(page);
            }
        }
        Action::ToggleSidebar => {
            state.settings.show_sidebar = !state.settings.show_sidebar;
            state.settings_changed();
        }
        Action::ToggleInspector => {
            state.settings.show_inspector = !state.settings.show_inspector;
            state.settings_changed();
        }
        Action::ToggleStatusBar => {
            state.settings.show_status = !state.settings.show_status;
            state.settings_changed();
        }
        Action::ToggleFocusMode => {
            state.focus_mode = !state.focus_mode;
            state.info(if state.focus_mode { tr("Odak modu açık (Tab ile çık).") } else { tr("Odak modu kapalı.") });
        }
        Action::ToggleFullscreen => {
            state.fullscreen = !state.fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(state.fullscreen));
        }
        Action::ToggleDarkMode => {
            state.settings.theme = if state.dark { ThemeMode::Light } else { ThemeMode::Dark };
            state.settings_changed();
        }
        Action::ToggleNightPages => {
            // On a board: dark / light board (saved with it).
            if let Some(doc) = state.doc.as_mut().filter(|d| d.board) {
                doc.board_dark = !doc.board_dark;
                doc.dirty = true;
                state.settings.board_dark = doc.board_dark;
                state.ink_cache.clear();
            } else {
                state.settings.night_pages = !state.settings.night_pages;
            }
            state.settings_changed();
        }

        // --- windows ------------------------------------------------------
        Action::OpenSettings => state.settings_window.open = true,
        Action::OpenPenTest => state.pen_test.open = true,
        Action::OpenShortcuts => state.dialogs.modal = Modal::Shortcuts,
        Action::OpenAbout => state.dialogs.modal = Modal::About,
        Action::OpenQuickMenu(pos) => state.quick_menu.open_at(pos),
    }
}

/// Load a PDF and make it the current document (in a new tab when one is
/// open; an already open file just gets its tab shown).
fn open(state: &mut AppState, path: PathBuf) {
    if let Some(i) = tabs::find_path(state, &path) {
        tabs::switch_to(state, i);
        return;
    }
    match pdfio::load_pdf(&path) {
        Ok(res) => {
            tabs::prepare_for_document(state);
            close_document(state);
            state.settings.last_open_dir = path.parent().map(|p| p.to_path_buf());
            state.settings.push_recent(&path);
            state.settings_changed();
            let warnings = res.warnings.len();
            install_document(state, res.doc);
            if warnings == 0 {
                state.success(trf("Açıldı: {}", &[&path.display()]));
            } else {
                state.warn(trf("Açıldı ({} uyarı): {}", &[&warnings, &path.display()]));
            }
            if let Some(entry) = state.autosave.find_for(&path) {
                state.dialogs.modal = Modal::Recovery(entry);
            }
        }
        Err(e) => state.error(trf("Açılamadı: {}", &[&e])),
    }
}

/// Save the document to its path (or ask for one). Returns true on success.
fn save(state: &mut AppState) -> bool {
    let Some(doc) = state.doc.as_mut() else {
        state.info(tr("Kaydedilecek belge yok."));
        return false;
    };
    let Some(path) = doc.path.clone() else {
        state.push(Action::SaveAsDialog);
        return false;
    };
    state.engine.commit(doc, &mut state.history, state.time);
    match pdfio::save_document(&doc.for_saving(), &path) {
        Ok(outcome) => {
            for w in &outcome.warnings {
                log::warn!("save: {w}");
            }
            pdfio::apply_saved(doc, &path, outcome);
            state.autosave.on_saved(doc);
            state.settings.push_recent(&path);
            state.settings.last_open_dir = path.parent().map(|p| p.to_path_buf());
            state.settings_changed();
            state.success(trf("Kaydedildi: {}", &[&path.display()]));
            true
        }
        Err(e) => {
            state.error(trf("Kaydedilemedi: {}", &[&e]));
            state.dialogs.modal = Modal::Error(trf("Dosya kaydedilemedi:\n{}", &[&e]));
            false
        }
    }
}

fn close_document(state: &mut AppState) {
    if let Some(doc) = state.doc.take() {
        state.autosave.on_closed(&doc);
    }
    state.history.clear();
    state.selection.clear();
    state.engine.cancel();
    state.text_editor.close();
    state.render.reset();
    state.thumbs.reset();
    state.compositor.reset();
    state.ink_cache.clear();
}

fn install_document(state: &mut AppState, doc: Document) {
    let sizes = doc.page_sizes();
    let board = doc.board;
    state.doc = Some(doc);
    state.view.board = board;
    state.view.reset(&sizes);
    if !board {
        state.view.fit_width();
    }
}

/// Directory and file name to suggest in a save dialog.
fn suggested_location(state: &AppState, ext: &str) -> (Option<PathBuf>, String) {
    let doc = state.doc.as_ref();
    let dir = doc
        .and_then(|d| d.path.as_ref())
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .or_else(|| state.settings.last_open_dir.clone());
    let stem = doc.map(|d| d.title.clone()).unwrap_or_else(|| tr("Adsız").into());
    let name = if ext == "png" { format!("{stem}-s{}.png", state.current_page() + 1) } else { format!("{stem}.{ext}") };
    (dir, name)
}

fn style_selection(state: &mut AppState, width: Option<f32>, opacity: Option<f32>, font_size: Option<f32>) {
    if state.selection.is_empty() {
        return;
    }
    let page = state.selection.page;
    let ids = state.selection.ids.clone();
    let Some(doc) = state.doc.as_mut() else { return };
    if page >= doc.pages.len() {
        return;
    }
    let (label, key) = if width.is_some() {
        (tr("Kalınlık"), 0xC011)
    } else if opacity.is_some() {
        (tr("Opaklık"), 0xC012)
    } else {
        (tr("Yazı boyutu"), 0xC013)
    };
    state.history.record_page(doc, page, &ids, label, Some(key), state.time);
    for id in &ids {
        let Some(a) = doc.pages[page].annot_mut(*id) else { continue };
        if let Some(o) = opacity {
            a.opacity = o.clamp(0.05, 1.0);
        }
        match &mut a.kind {
            crate::model::Kind::Text { rect, text, font_size: size } => {
                if let Some(fs) = font_size {
                    *size = fs.clamp(4.0, 144.0);
                    let h = crate::text::box_height(text, *size, rect.width()).max(*size * 1.6);
                    rect.max.y = rect.min.y + h;
                }
            }
            _ => {
                if let Some(w) = width {
                    a.width = w.clamp(0.1, 80.0);
                }
            }
        }
    }
    doc.dirty = true;
}

fn arrange_selection(state: &mut AppState, front: bool) {
    if state.selection.is_empty() {
        return;
    }
    let page = state.selection.page;
    let ids = state.selection.ids.clone();
    let Some(doc) = state.doc.as_mut() else { return };
    if page >= doc.pages.len() {
        return;
    }
    state.history.record_page(doc, page, &ids, if front { tr("Öne getir") } else { tr("Arkaya gönder") }, None, state.time);
    let anns = &mut doc.pages[page].annotations;
    let (picked, rest): (Vec<_>, Vec<_>) = std::mem::take(anns).into_iter().partition(|a| ids.contains(&a.id));
    *anns = if front { rest.into_iter().chain(picked).collect() } else { picked.into_iter().chain(rest).collect() };
    doc.dirty = true;
}

/// Picture bytes ready to embed: PNG or JPEG, at most 2048 px on a side
/// (bigger pictures are scaled down and stored as PNG).
fn prepare_image(bytes: Vec<u8>) -> Result<crate::model::ImageBytes, String> {
    let image = crate::model::ImageBytes::new(bytes)?;
    if image.size[0].max(image.size[1]) <= 2048 {
        // Make sure it really decodes.
        image.decode().ok_or_else(|| tr("Görsel çözülemedi").to_string())?;
        return Ok(image);
    }
    let rgba = image.decode().ok_or_else(|| tr("Görsel çözülemedi").to_string())?;
    let k = 2048.0 / image.size[0].max(image.size[1]) as f32;
    let (w, h) = (((image.size[0] as f32 * k) as u32).max(1), ((image.size[1] as f32 * k) as u32).max(1));
    let small = image::imageops::resize(&rgba, w, h, image::imageops::FilterType::Lanczos3);
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(small).write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    crate::model::ImageBytes::new(out.into_inner())
}

/// Rebuild the rasterizer's PDF bytes when page rotations changed, and drop
/// the page images rendered with the old ones.
pub fn sync_render_rotation(state: &mut AppState) {
    let Some(doc) = state.doc.as_mut() else { return };
    match crate::pdfio::with_rotations(&doc.base_bytes, &doc.pages) {
        Ok(bytes) => {
            if !std::sync::Arc::ptr_eq(&bytes, &doc.render_bytes) && bytes != doc.render_bytes {
                doc.render_bytes = bytes;
                doc.generation += 1;
                state.render.reset();
                state.thumbs.reset();
                state.compositor.reset();
            }
        }
        Err(e) => state.warn(trf("Sayfa döndürülemedi: {}", &[&e])),
    }
}

fn recolor_selection(state: &mut AppState, color: Color32) {
    if state.selection.is_empty() {
        return;
    }
    let page = state.selection.page;
    let ids = state.selection.ids.clone();
    let Some(doc) = state.doc.as_mut() else { return };
    if page >= doc.pages.len() {
        return;
    }
    state.history.record_page(doc, page, &ids, tr("Renk"), Some(0xC010), state.time);
    for id in &ids {
        if let Some(a) = doc.pages[page].annot_mut(*id) {
            a.color = color;
        }
    }
    doc.dirty = true;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Annotation, InkPoint, Kind};
    use crate::settings::Settings;

    fn notebook() -> (egui::Context, AppState) {
        let ctx = egui::Context::default();
        let mut state = AppState::new(&ctx, Settings::default());
        let new = Action::NewNotebook { template: PaperTemplate::Blank, size: PageSizePreset::A4, landscape: false };
        apply(&mut state, &ctx, Action::Force(Box::new(new)));
        assert!(state.doc.is_some());
        (ctx, state)
    }

    fn add_strokes(state: &mut AppState, n: usize) -> Vec<crate::model::AnnotId> {
        let doc = state.doc.as_mut().unwrap();
        (0..n)
            .map(|k| {
                let y = 100.0 + 40.0 * k as f32;
                let points = vec![InkPoint::new(Pos2::new(50.0, y), 0.5), InkPoint::new(Pos2::new(150.0, y), 0.5)];
                let ann = Annotation::new(Kind::Ink { points, highlighter: false }, Color32::BLACK, 2.0, 1.0);
                let id = ann.id;
                doc.pages[0].annotations.push(ann);
                id
            })
            .collect()
    }

    fn order(state: &AppState) -> Vec<crate::model::AnnotId> {
        state.doc.as_ref().unwrap().pages[0].annotations.iter().map(|a| a.id).collect()
    }

    #[test]
    fn style_and_arrange_selection_are_undoable() {
        let (ctx, mut state) = notebook();
        let ids = add_strokes(&mut state, 3);
        state.selection.set(0, vec![ids[0], ids[2]]);
        apply(&mut state, &ctx, Action::StyleSelection { width: Some(5.0), opacity: None, font_size: None });
        let widths: Vec<f32> = state.doc.as_ref().unwrap().pages[0].annotations.iter().map(|a| a.width).collect();
        assert_eq!(widths, vec![5.0, 2.0, 5.0]);
        apply(&mut state, &ctx, Action::ArrangeSelection { front: false });
        assert_eq!(order(&state), vec![ids[0], ids[2], ids[1]]);
        apply(&mut state, &ctx, Action::ArrangeSelection { front: true });
        assert_eq!(order(&state), vec![ids[1], ids[0], ids[2]]);
        apply(&mut state, &ctx, Action::Undo);
        apply(&mut state, &ctx, Action::Undo);
        assert_eq!(order(&state), ids);
    }

    #[test]
    fn clear_page_and_template_change_are_undoable() {
        let (ctx, mut state) = notebook();
        let ids = add_strokes(&mut state, 2);
        apply(&mut state, &ctx, Action::ClearPage(0));
        assert!(order(&state).is_empty());
        apply(&mut state, &ctx, Action::Undo);
        assert_eq!(order(&state), ids);

        apply(&mut state, &ctx, Action::SetPageTemplate { page: 0, template: PaperTemplate::Grid });
        assert_eq!(state.doc.as_ref().unwrap().pages[0].source.template(), Some(PaperTemplate::Grid));
        apply(&mut state, &ctx, Action::Undo);
        assert_eq!(state.doc.as_ref().unwrap().pages[0].source.template(), Some(PaperTemplate::Blank));
    }

    #[test]
    fn move_page_reorders() {
        let (ctx, mut state) = notebook();
        apply(&mut state, &ctx, Action::InsertPage { at: 1, template: PaperTemplate::Lined });
        apply(&mut state, &ctx, Action::InsertPage { at: 2, template: PaperTemplate::Dots });
        let templates = |s: &AppState| -> Vec<Option<PaperTemplate>> {
            s.doc.as_ref().unwrap().pages.iter().map(|p| p.source.template()).collect()
        };
        apply(&mut state, &ctx, Action::MovePage { from: 2, to: 0 });
        assert_eq!(templates(&state), vec![Some(PaperTemplate::Dots), Some(PaperTemplate::Blank), Some(PaperTemplate::Lined)]);
        apply(&mut state, &ctx, Action::Undo);
        assert_eq!(templates(&state), vec![Some(PaperTemplate::Blank), Some(PaperTemplate::Lined), Some(PaperTemplate::Dots)]);
    }
}
