// SPDX-License-Identifier: GPL-3.0-or-later
//! Start screen (no document open).
//!
//! Centered column, at most 720 px wide:
//! * app icon + "InkBoard" + tagline;
//! * big buttons: "PDF aç" (Ctrl+O) and "Yeni defter";
//! * unsaved work found by crash recovery (`autosave::list`): restore or
//!   delete each snapshot;
//! * "Son dosyalar": recent-file rows (name + folder + modified time;
//!   missing files greyed out with a remove button), the whole row opens;
//! * template cards (Boş, Çizgili, Kareli, Noktalı, Cornell - each a small
//!   paper preview drawn with `paper::paint_egui`) that start a notebook
//!   directly, with page size / orientation selectors;
//! * a drop hint, highlighted while a file is dragged over the window;
//! * a tablet card: input backend, the router's warning and a button to the
//!   pen test.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use egui::{Color32, FontId, Pos2, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};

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

/// What one recent-file row shows.
struct RecentEntry {
    name: String,
    folder: String,
    exists: bool,
    modified_ago: Option<String>,
}

fn recent_entry(path: &Path) -> RecentEntry {
    let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "?".into());
    let folder = path.parent().map(|d| d.display().to_string()).unwrap_or_default();
    let modified_ago = path
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| ago(d.as_secs()));
    RecentEntry { name, folder, exists: path.exists(), modified_ago }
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
                    theme::section_header(ui, icons::HISTORY, tr("Son dosyalar"));
                    ui.add_space(6.0);
                    let mut open = None;
                    let mut remove = None;
                    for (i, path) in state.settings.recent_files.clone().iter().enumerate() {
                        match recent_row(ui, &p, path, &recent_entry(path), i) {
                            Some(RecentRowClick::Open) => open = Some(path.clone()),
                            Some(RecentRowClick::Remove) => remove = Some(path.clone()),
                            None => {}
                        }
                    }
                    if let Some(path) = remove {
                        state.settings.recent_files.retain(|p| *p != path);
                        state.settings_changed();
                    }
                    if let Some(path) = open {
                        state.push(Action::Open(path));
                    }
                });
            }

            ui.add_space(18.0);
            template_cards(ui, state);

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

/// Row height: above the 32 px pen target so a tap on the name, the folder
/// line or the gaps around the icon all open the file.
const RECENT_ROW_HEIGHT: f32 = 44.0;
const RECENT_REMOVE_SIZE: f32 = 32.0;

enum RecentRowClick {
    Open,
    Remove,
}

/// One recent PDF: PDF icon, name, folder and modified time. Hovering fills
/// the row with `panel_alt` (the palette's own hover surface) and tints the
/// icon with the one accent color, like the tab strip. A missing file stays
/// unclickable and says so in the warning color.
fn recent_row(ui: &mut Ui, p: &theme::Palette, path: &Path, entry: &RecentEntry, index: usize) -> Option<RecentRowClick> {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), RECENT_ROW_HEIGHT), Sense::click());
    let painter = ui.painter_at(rect.expand(1.0));
    let hovered = resp.hovered() && entry.exists;
    if hovered {
        painter.rect_filled(rect, 6.0, p.panel_alt);
    }
    let icon_color = if hovered { p.accent } else { p.text_weak };
    painter.text(Pos2::new(rect.left() + 12.0, rect.center().y), egui::Align2::LEFT_CENTER, icons::PDF, icons::font(18.0), icon_color);

    let close_rect = egui::Rect::from_center_size(Pos2::new(rect.right() - 20.0, rect.center().y), Vec2::splat(RECENT_REMOVE_SIZE));
    let close_resp = ui.interact(close_rect, ui.scope_id().with(("recent-remove", index)), Sense::click());
    if close_resp.hovered() {
        painter.rect_filled(close_rect, 6.0, p.accent_soft);
    }
    let close_color = if close_resp.hovered() { p.danger } else { p.text_weak };
    painter.text(close_rect.center(), egui::Align2::CENTER_CENTER, icons::CLOSE_SMALL, icons::font(16.0), close_color);
    let close_resp = close_resp.on_hover_text(tr("Listeden kaldır"));

    let text_x = rect.left() + 40.0;
    let room = (close_rect.left() - 8.0 - text_x).max(10.0);
    let name_color = if entry.exists { p.text } else { p.text_weak };
    paint_truncated(ui, &painter, Pos2::new(text_x, rect.center().y - 10.0), &entry.name, FontId::proportional(14.0), name_color, room);
    let (sub, sub_color) = match (&entry.modified_ago, entry.exists) {
        (Some(when), true) if entry.folder.is_empty() => (when.clone(), p.text_weak),
        (Some(when), true) => (format!("{} • {when}", entry.folder), p.text_weak),
        _ if !entry.exists => (tr("bulunamadı").to_string(), p.warning),
        _ => (entry.folder.clone(), p.text_weak),
    };
    paint_truncated(ui, &painter, Pos2::new(text_x, rect.center().y + 11.0), &sub, FontId::proportional(11.5), sub_color, room);

    let resp = if entry.exists { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
    let resp = resp.on_hover_text(path.display().to_string());
    if close_resp.clicked() {
        Some(RecentRowClick::Remove)
    } else if resp.clicked() && entry.exists {
        Some(RecentRowClick::Open)
    } else {
        None
    }
}

/// Draw `text` at `pos` (vertically centred there), cut with "…" past `room`.
fn paint_truncated(ui: &mut Ui, painter: &egui::Painter, pos: Pos2, text: &str, font: FontId, color: Color32, room: f32) {
    let mut job = egui::text::LayoutJob::single_section(text.to_owned(), egui::TextFormat::simple(font, color));
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    painter.galley(Pos2::new(pos.x, pos.y - galley.size().y * 0.5), galley, color);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_entry_describes_existing_and_missing_files() {
        let dir = std::env::temp_dir().join(format!("inkboard-welcome-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Ders Notları.pdf");
        std::fs::write(&path, b"%PDF-").unwrap();

        let entry = recent_entry(&path);
        assert_eq!(entry.name, "Ders Notları.pdf");
        assert_eq!(entry.folder, dir.display().to_string());
        assert!(entry.exists);
        let ago = entry.modified_ago.expect("a fresh file was modified just now");
        assert!(ago == tr("az önce") || ago == "just now", "{ago}");

        let missing = recent_entry(&dir.join("yok.pdf"));
        assert_eq!(missing.name, "yok.pdf");
        assert!(!missing.exists);
        assert!(missing.modified_ago.is_none());

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }
}
