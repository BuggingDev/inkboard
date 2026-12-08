// SPDX-License-Identifier: GPL-3.0-or-later
//! Start screen (no document open).
//!
//! Centered column, at most 720 px wide:
//! * app icon + "InkBoard" + tagline;
//! * big buttons: "PDF aç" (Ctrl+O) and "Yeni defter";
//! * template cards (Boş, Çizgili, Kareli, Noktalı, Cornell - each a small
//!   paper preview drawn with `paper::paint_egui`) that start a notebook
//!   directly, with page size / orientation selectors;
//! * unsaved work found by crash recovery (`autosave::list`): restore or
//!   delete each snapshot;
//! * "Son dosyalar": recent files (name + folder; missing files greyed out
//!   with a remove button), click opens;
//! * a drop hint, highlighted while a file is dragged over the window;
//! * a tablet card: input backend, the router's warning and a button to the
//!   pen test.

use std::time::{SystemTime, UNIX_EPOCH};

use egui::{Color32, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::app::{Action, AppState};
use crate::autosave::RecoveryEntry;
use crate::icons;
use crate::model::PageSizePreset;
use crate::ui::theme;
use crate::i18n::{tr, trf, Lang};

#[derive(Default)]
pub struct WelcomeState {
    /// Recovery snapshots, read lazily (and again after `refresh`).
    recoveries: Option<Vec<RecoveryEntry>>,
}

impl WelcomeState {
    /// Read the recovery folder again on the next frame.
    pub fn refresh(&mut self) {
        self.recoveries = None;
    }
}

/// "5 dk önce" for a Unix time.
fn ago(saved_at: u64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let s = now.saturating_sub(saved_at);
    match s {
        0..60 => tr("az önce").to_string(),
        60..3600 => trf("{} dk önce", &[&(s / 60)]),
        3600..86400 => trf("{} sa önce", &[&(s / 3600)]),
        _ => trf("{} gün önce", &[&(s / 86400)]),
    }
}

pub fn show(ui: &mut Ui, state: &mut AppState) {
    let bg = crate::canvas::canvas_background(state.dark);
    ui.painter().rect_filled(ui.max_rect(), 0.0, bg);
    let p = theme::palette(state.dark);
    let recoveries = state.welcome.recoveries.get_or_insert_with(crate::autosave::list).clone();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        // Language, top right: each name in its own language.
        // One row high: a right-to-left layout would otherwise centre itself in the whole page.
        let row = Vec2::new(ui.available_width(), 30.0);
        ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            for lang in Lang::ALL.iter().rev() {
                if ui.selectable_label(state.settings.language == *lang, lang.native_name()).clicked() {
                    crate::ui::toolbar::set_language(state, *lang);
                }
            }
            ui.label(icons::rich(icons::LANGUAGE, 15.0).color(p.text_weak));
        });
        ui.vertical_centered(|ui| {
            ui.set_max_width(720.0);
            ui.add_space((ui.available_height() * 0.08).max(24.0));
            ui.label(icons::rich(icons::EDIT_DOC, 56.0).color(p.accent));
            ui.label(RichText::new("InkBoard").size(30.0).strong());
            ui.label(RichText::new(tr("Kalemle ders çalışmak için PDF ve defter")).color(p.text_weak));
            ui.add_space(18.0);
            ui.horizontal(|ui| {
                let w = 210.0;
                ui.add_space(((ui.available_width() - 3.0 * w - 2.0 * 8.0) * 0.5).max(0.0));
                let open = egui::Button::new(RichText::new(trf("{}  PDF aç", &[&icons::OPEN])).size(16.0)).min_size(Vec2::new(w, 42.0));
                if ui.add(open).on_hover_text("Ctrl+O").clicked() {
                    state.push(Action::OpenDialog);
                }
                let new = egui::Button::new(RichText::new(trf("{}  Yeni defter", &[&icons::NOTEBOOK])).size(16.0)).min_size(Vec2::new(w, 42.0));
                if ui.add(new).on_hover_text("Ctrl+N").clicked() {
                    state.push(Action::NewNotebook {
                        template: state.settings.default_template,
                        size: state.settings.default_page_size,
                        landscape: state.settings.default_landscape,
                    });
                }
                let board = egui::Button::new(RichText::new(trf("{}  Yeni tahta", &[&icons::BOARD])).size(16.0)).min_size(Vec2::new(w, 42.0));
                if ui.add(board).on_hover_text(tr("Sonsuz beyaz tahta, Excalidraw gibi (Ctrl+Shift+N)")).clicked() {
                    state.push(Action::NewBoard { template: crate::model::PaperTemplate::Dots });
                }
            });

            ui.add_space(18.0);
            template_cards(ui, state);

            if !recoveries.is_empty() {
                ui.add_space(18.0);
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(icons::rich(icons::HISTORY, 18.0).color(p.warning));
                        ui.strong(tr("Kaydedilmemiş çalışma bulundu"));
                    });
                    for r in &recoveries {
                        ui.horizontal(|ui| {
                            ui.label(&r.title);
                            ui.label(RichText::new(ago(r.saved_at)).color(p.text_weak));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button(tr("Sil")).on_hover_text(tr("Kurtarma kopyasını sil")).clicked() {
                                    state.push(Action::DiscardRecovery(r.file.clone()));
                                }
                                if ui.button(tr("Geri yükle")).clicked() {
                                    state.push(Action::RestoreRecovery(r.file.clone()));
                                }
                            });
                        });
                    }
                });
            }

            if !state.settings.recent_files.is_empty() {
                ui.add_space(18.0);
                card(ui, |ui| {
                    ui.strong(tr("Son dosyalar"));
                    let mut remove = None;
                    for path in state.settings.recent_files.clone() {
                        let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "?".into());
                        let folder = path.parent().map(|d| d.display().to_string()).unwrap_or_default();
                        let exists = path.exists();
                        ui.horizontal(|ui| {
                            ui.label(icons::rich(icons::PDF, 16.0).color(p.text_weak));
                            let link = ui.add_enabled(exists, egui::Link::new(name));
                            if link.on_hover_text(path.display().to_string()).clicked() {
                                state.push(Action::Open(path.clone()));
                            }
                            ui.label(RichText::new(folder).small().color(p.text_weak));
                            if !exists {
                                ui.label(RichText::new(tr("bulunamadı")).small().color(p.warning));
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("×").on_hover_text(tr("Listeden kaldır")).clicked() {
                                    remove = Some(path.clone());
                                }
                            });
                        });
                    }
                    if let Some(path) = remove {
                        state.settings.recent_files.retain(|p| *p != path);
                        state.settings_changed();
                    }
                });
            }

            ui.add_space(18.0);
            let hovering_file = ui.input(|i| !i.raw.hovered_files.is_empty());
            let drop_color = if hovering_file { p.accent } else { p.text_weak };
            ui.label(RichText::new(trf("{}  PDF dosyasını pencereye sürükleyip bırakın", &[&icons::IMPORT])).color(drop_color));

            ui.add_space(18.0);
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(icons::rich(icons::TABLET, 18.0));
                    ui.strong(tr("Kalem tableti"));
                    ui.label(RichText::new(tr(&state.pen.backend)).color(p.text_weak));
                });
                if let Some(w) = &state.pen.warning {
                    ui.colored_label(p.warning, w);
                }
                ui.label(tr("XP-Pen Star G960S Plus için: kalemi tablete yaklaştırın, basıncı ve düğmeleri test edin."));
                if ui.button(trf("{}  Kalem testini aç", &[&icons::TABLET])).clicked() {
                    state.push(Action::OpenPenTest);
                }
            });
            ui.add_space(24.0);
        });
    });
}

/// A framed group the width of the column.
fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let p = theme::palette(ui.visuals().dark_mode);
    egui::Frame::new()
        .fill(p.panel)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(8.0)
        .inner_margin(12.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), add);
        });
}

fn template_cards(ui: &mut Ui, state: &mut AppState) {
    let p = theme::palette(state.dark);
    let landscape = state.settings.default_landscape;
    let size = state.settings.default_page_size.size(landscape);
    let card_w = 92.0;
    let card_h = (card_w * size.y / size.x.max(1.0)).clamp(52.0, 130.0);
    let n = crate::paper::ALL.len() as f32;
    ui.horizontal(|ui| {
        ui.add_space(((ui.available_width() - n * (card_w + 12.0)) * 0.5).max(0.0));
        for t in crate::paper::ALL {
            ui.vertical(|ui| {
                ui.set_width(card_w + 4.0);
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(card_w, card_h), Sense::click());
                let painter = ui.painter().with_clip_rect(rect);
                painter.rect_filled(rect, 3.0, Color32::WHITE);
                crate::paper::paint_egui(&painter, rect, card_w / size.x.max(1.0), t, false);
                let selected = state.settings.default_template == t;
                let stroke = if resp.hovered() || selected { Stroke::new(2.0, p.accent) } else { Stroke::new(1.0, p.border) };
                ui.painter().rect_stroke(rect, 3.0, stroke, StrokeKind::Outside);
                ui.label(RichText::new(crate::paper::label(t)).small());
                if resp.on_hover_text(tr("Bu kâğıtla yeni defter")).clicked() {
                    state.settings.default_template = t;
                    state.settings_changed();
                    state.push(Action::NewNotebook { template: t, size: state.settings.default_page_size, landscape });
                }
            });
            ui.add_space(8.0);
        }
    });
    ui.horizontal(|ui| {
        ui.add_space(((ui.available_width() - 300.0) * 0.5).max(0.0));
        let mut changed = false;
        egui::ComboBox::from_id_salt("welcome-size").selected_text(state.settings.default_page_size.label()).show_ui(ui, |ui| {
            for s in PageSizePreset::ALL {
                changed |= ui.selectable_value(&mut state.settings.default_page_size, s, s.label()).changed();
            }
        });
        changed |= ui.checkbox(&mut state.settings.default_landscape, tr("Yatay")).changed();
        if changed {
            state.settings_changed();
        }
    });
}
