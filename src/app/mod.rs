// SPDX-License-Identifier: GPL-3.0-or-later
//! The eframe application: frame orchestration.
//!
//! Per frame:
//! 1. resolve theme, pump background workers (raster, thumbnails,
//!    compositor, file dialogs, autosave);
//! 2. collect pen input for this frame (all coalesced samples);
//! 3. keyboard shortcuts, dropped files, close requests;
//! 4. lay out panels and the canvas, then floating windows;
//! 5. apply queued actions; save settings (debounced); update the title.

pub mod actions;
pub mod state;
pub mod tabs;

use std::path::PathBuf;

pub use actions::Action;
pub use state::{AppState, Selection, Status, StatusKind, Tool, ToolState};

use crate::settings::{Settings, ThemeMode};
use crate::ui::dialogs::{FileRequest, Modal};
use crate::{autosave, canvas, shortcuts, ui};
use crate::i18n::trf;

pub struct InkBoardApp {
    state: AppState,
    initial_file: Option<PathBuf>,
    applied_theme: Option<(bool, u32)>,
    settings_save_at: Option<f64>,
    last_title: String,
}

impl InkBoardApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial_file: Option<PathBuf>) -> Self {
        let settings = Settings::load();
        crate::i18n::set_lang(settings.language);
        ui::theme::install_fonts(&cc.egui_ctx);
        // Ctrl+plus/minus/0 zoom the page (see `shortcuts`), not the UI.
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let mut state = AppState::new(&cc.egui_ctx, settings);
        state.input.attach(cc);
        Self { state, initial_file, applied_theme: None, settings_save_at: None, last_title: String::new() }
    }
}

fn resolve_dark(ctx: &egui::Context, theme: ThemeMode) -> bool {
    match theme {
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
        ThemeMode::System => ctx.system_theme() == Some(egui::Theme::Dark),
    }
}

impl eframe::App for InkBoardApp {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        // Before egui sees the events: hide stylus side buttons from widgets.
        let state = &mut self.state;
        state.input.preprocess(raw_input, &state.settings);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let state = &mut self.state;
        state.time = ctx.input(|i| i.time);
        // A language change in the settings applies from this frame on.
        crate::i18n::set_lang(state.settings.language);

        // --- theme ---------------------------------------------------------
        let dark = resolve_dark(&ctx, state.settings.theme);
        let theme_key = (dark, (state.settings.ui_scale * 100.0).round() as u32);
        if self.applied_theme != Some(theme_key) {
            ui::theme::apply(&ctx, &state.settings, dark);
            self.applied_theme = Some(theme_key);
        }
        state.dark = dark;

        if let Some(path) = self.initial_file.take() {
            state.push(Action::Open(path));
        }

        // --- background work ---------------------------------------------
        state.render.set_night_mode(state.settings.night_pages);
        state.render.pump(&ctx);
        state.thumbs.pump(&ctx);
        state.compositor.pump(&ctx);
        crate::ocr::OcrJob::pump(state);
        crate::collab::Collab::pump(state, &ctx);
        if let Some((request, path)) = state.dialogs.poll() {
            state.push(match request {
                FileRequest::OpenPdf => Action::Open(path),
                FileRequest::SavePdfAs => Action::SaveAs(path),
                FileRequest::ExportPng => Action::ExportPng(path),
                FileRequest::ExportAllPng => Action::ExportAllPng(path),
                FileRequest::InsertImage => Action::InsertImage(path),
                FileRequest::SaveFlattened => Action::SaveFlattened(path),
            });
        }
        match state.autosave.tick(state.doc.as_ref(), &state.settings, state.time) {
            autosave::AutosaveEvent::None => {}
            autosave::AutosaveEvent::Snapshot(_) => {}
            autosave::AutosaveEvent::SaveFile => {
                if state.doc.as_ref().is_some_and(|d| d.path.is_some() && d.dirty) && !state.engine.is_busy() {
                    state.push(Action::Save);
                }
            }
            autosave::AutosaveEvent::Error(e) => state.warn(trf("Otomatik kurtarma kaydı yazılamadı: {}", &[&e])),
        }

        // --- input -----------------------------------------------------------
        let pen_frame = state.input.collect(&ctx, &state.settings);
        state.pen = state.input.status();
        shortcuts::handle(&ctx, state);

        let dropped: Vec<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        let ext_is = |p: &PathBuf, exts: &[&str]| {
            p.extension().and_then(|e| e.to_str()).is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))
        };
        if let Some(path) = dropped.iter().find(|p| ext_is(p, &["pdf"])) {
            state.push(Action::Open(path.clone()));
        } else if state.doc.is_some() {
            // Dropped pictures are placed in the middle of the view.
            for path in dropped.iter().filter(|p| ext_is(p, &["png", "jpg", "jpeg"])) {
                state.push(Action::InsertImage(path.clone()));
            }
        }

        if ctx.input(|i| i.viewport().close_requested()) {
            if state.allow_close {
                state.settings.save();
            } else if state.any_dirty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if state.is_dirty() {
                    state.dialogs.modal = Modal::Unsaved(Box::new(Action::Quit));
                } else {
                    // `Quit` shows the first tab with unsaved changes.
                    state.push(Action::Quit);
                }
            } else {
                if let Some(doc) = state.doc.as_ref() {
                    state.autosave.on_closed(doc);
                }
                for doc in state.tabs.parked_docs() {
                    state.autosave.on_closed(doc);
                }
                state.settings.save();
            }
        }

        // --- layout -----------------------------------------------------------
        state.canvas.begin_frame(&ctx, state.quick_menu.is_open());
        let left_handed = state.settings.left_handed;
        let has_doc = state.doc.is_some();
        if !state.focus_mode {
            let p = ui::theme::palette(state.dark);
            egui::Panel::top("tabs")
                .frame(egui::Frame::new().fill(p.panel_alt).inner_margin(egui::Margin { left: 6, right: 6, top: 4, bottom: 0 }))
                .show(ui, |ui| ui::tabs::show(ui, state));
            // A board has Excalidraw-like floating islands instead
            // (`ui::board`), the canvas fills the window.
            let board = state.doc.as_ref().is_some_and(|d| d.board);
            if !board {
                egui::Panel::top("toolbar").show(ui, |ui| ui::toolbar::show(ui, state));
            }
            if state.settings.show_status && !board {
                egui::Panel::bottom("statusbar").show(ui, |ui| ui::statusbar::show(ui, state));
            }
            if state.settings.show_sidebar && has_doc && !board {
                let panel = if left_handed { egui::Panel::right("sidebar") } else { egui::Panel::left("sidebar") };
                panel.resizable(true).default_size(196.0).min_size(150.0).show(ui, |ui| ui::sidebar::show(ui, state));
            }
            if state.settings.show_inspector && has_doc && !board {
                let panel = if left_handed { egui::Panel::left("inspector") } else { egui::Panel::right("inspector") };
                panel.resizable(true).default_size(250.0).min_size(200.0).show(ui, |ui| ui::inspector::show(ui, state));
            }
        }
        egui::CentralPanel::no_frame().show(ui, |ui| {
            if state.doc.is_some() {
                canvas::show(ui, state, &pen_frame);
            } else {
                ui::welcome::show(ui, state);
            }
        });
        if state.focus_mode {
            ui::toolbar::show_floating(&ctx, state);
        } else {
            ui::board::show(&ctx, state);
        }

        // --- floating windows -------------------------------------------------
        ui::settings_window::show(&ctx, state);
        ui::search::show(&ctx, state);
        ui::collab::show(&ctx, state);
        ui::pen_test::show(&ctx, state, &pen_frame);
        ui::quick_menu::show(&ctx, state, &pen_frame);
        ui::dialogs::show(&ctx, state);

        // --- apply ------------------------------------------------------------
        actions::apply_all(state, &ctx);

        if state.settings_changed {
            state.settings_changed = false;
            self.settings_save_at = Some(state.time + 1.5);
        }
        if let Some(t) = self.settings_save_at {
            if state.time >= t {
                state.settings.save();
                self.settings_save_at = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64((t - state.time).max(0.05)));
            }
        }

        let title = match state.doc.as_ref() {
            Some(doc) => format!("{}{} – InkBoard", if doc.dirty { "• " } else { "" }, doc.title),
            None => "InkBoard".to_string(),
        };
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }
    }
}
