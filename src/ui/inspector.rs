// SPDX-License-Identifier: GPL-3.0-or-later
//! Properties panel.
//!
//! Context-sensitive:
//! * selection present: what is selected ("3 × Kalem" or "5 öğe seçili"),
//!   color (palette + picker; recolors with one undo step), width, opacity,
//!   text size for text boxes (each slider drag is one coalesced undo
//!   step); buttons: Kopyala, Çoğalt, Sil, Öne getir, Arkaya gönder;
//! * otherwise the active tool's settings: pen (color, width, pressure,
//!   smoothing), highlighter (color, width, opacity, straighten), eraser
//!   (mode, size), shapes (color, width, opacity), text (color, size),
//!   measure (unit); hints for Select and Hand;
//! * a "Sayfa" section: number, size in mm, paper of blank pages
//!   (changeable), annotation count, "Sayfadaki notları temizle" (undoable).

use egui::{Color32, Ui};

use crate::app::{Action, AppState, Tool};
use crate::eraser::EraserMode;
use crate::icons;
use crate::model::{Kind, Unit};
use crate::ui::theme;
use crate::i18n::{tr, trf};

#[derive(Default)]
pub struct InspectorState {}

pub fn show(ui: &mut Ui, state: &mut AppState) {
    theme::section_header(ui, icons::SETTINGS, tr("Özellikler"));
    ui.separator();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if state.selection.is_empty() {
            tool_section(ui, state);
        } else {
            selection_section(ui, state);
        }
        ui.add_space(10.0);
        page_section(ui, state);
    });
}

fn same_rgb(a: Color32, b: Color32) -> bool {
    a.r() == b.r() && a.g() == b.g() && a.b() == b.b()
}

/// Palette swatches plus a picker; returns the chosen color.
fn color_row(ui: &mut Ui, palette: &[Color32], current: Color32) -> Option<Color32> {
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        for &c in palette {
            if theme::color_swatch(ui, c, same_rgb(c, current), 24.0).clicked() {
                chosen = Some(c);
            }
        }
        let mut custom = current;
        if egui::color_picker::color_edit_button_srgba(ui, &mut custom, egui::color_picker::Alpha::Opaque).changed() {
            chosen = Some(custom);
        }
    });
    chosen
}

fn selection_section(ui: &mut Ui, state: &mut AppState) {
    let Some(doc) = state.doc.as_ref() else { return };
    let Some(page) = doc.pages.get(state.selection.page) else { return };
    let selected: Vec<_> = page.annotations.iter().filter(|a| state.selection.ids.contains(&a.id)).collect();
    let Some(first) = selected.first() else { return };
    let summary = if selected.iter().all(|a| a.label_tr() == first.label_tr()) {
        format!("{} × {}", selected.len(), first.label_tr())
    } else {
        trf("{} öğe seçili", &[&selected.len()])
    };
    let has_text = selected.iter().any(|a| matches!(a.kind, Kind::Text { .. }));
    let has_stroke = selected.iter().any(|a| !matches!(a.kind, Kind::Text { .. }));
    let highlighter = selected.iter().all(|a| matches!(a.kind, Kind::Ink { highlighter: true, .. }));
    let color = first.color;
    let mut width = selected.iter().find(|a| !matches!(a.kind, Kind::Text { .. })).map_or(1.0, |a| a.width);
    let mut opacity = first.opacity;
    let mut font_size = selected
        .iter()
        .find_map(|a| if let Kind::Text { font_size, .. } = a.kind { Some(font_size) } else { None })
        .unwrap_or(14.0);

    ui.strong(summary);
    ui.add_space(4.0);
    ui.label(tr("Renk"));
    let palette = if highlighter { state.settings.highlighter_palette.clone() } else { state.settings.pen_palette.clone() };
    if let Some(c) = color_row(ui, &palette, color) {
        state.push(Action::SetColor(c));
    }
    if has_stroke {
        let max = if highlighter { 60.0 } else { 30.0 };
        if ui.add(egui::Slider::new(&mut width, 0.2..=max).text(tr("Kalınlık")).fixed_decimals(1)).changed() {
            state.push(Action::StyleSelection { width: Some(width), opacity: None, font_size: None });
        }
    }
    if ui
        .add(egui::Slider::new(&mut opacity, 0.05..=1.0).text(tr("Opaklık")).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)))
        .changed()
    {
        state.push(Action::StyleSelection { width: None, opacity: Some(opacity), font_size: None });
    }
    if has_text && ui.add(egui::Slider::new(&mut font_size, 6.0..=72.0).text(tr("Yazı boyutu")).suffix(" pt")).changed() {
        state.push(Action::StyleSelection { width: None, opacity: None, font_size: Some(font_size) });
    }
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if theme::icon_button(ui, icons::COPY, tr("Kopyala (Ctrl+C)")).clicked() {
            state.push(Action::Copy);
        }
        if theme::icon_button(ui, icons::CUT, tr("Kes (Ctrl+X)")).clicked() {
            state.push(Action::Cut);
        }
        if theme::icon_button(ui, icons::ADD, tr("Çoğalt (Ctrl+D)")).clicked() {
            state.push(Action::Duplicate);
        }
        if theme::icon_button(ui, icons::DELETE, tr("Sil (Delete)")).clicked() {
            state.push(Action::DeleteSelection);
        }
        if theme::icon_button(ui, icons::UP, tr("Öne getir")).clicked() {
            state.push(Action::ArrangeSelection { front: true });
        }
        if theme::icon_button(ui, icons::DOWN, tr("Arkaya gönder")).clicked() {
            state.push(Action::ArrangeSelection { front: false });
        }
        if theme::icon_button(ui, icons::STAMP, tr("Damga / imza olarak kaydet")).clicked() {
            state.push(Action::SaveSelectionAsStamp);
        }
    });
}

fn tool_section(ui: &mut Ui, state: &mut AppState) {
    let tool = state.tools.tool;
    ui.horizontal(|ui| {
        ui.label(icons::rich(tool.icon_active(), 18.0));
        ui.strong(tool.label());
    });
    ui.add_space(4.0);
    let mut changed = false;
    match tool {
        Tool::Pen | Tool::Highlighter | Tool::Line | Tool::Arrow | Tool::Rect | Tool::Ellipse | Tool::Measure | Tool::Diamond | Tool::Area => {
            let palette =
                if tool == Tool::Highlighter { state.settings.highlighter_palette.clone() } else { state.settings.pen_palette.clone() };
            let current = state.style_mut(tool).color;
            ui.label(tr("Renk"));
            if let Some(c) = color_row(ui, &palette, current) {
                state.push(Action::SetColor(c));
            }
            let max = if tool == Tool::Highlighter { 60.0 } else { 30.0 };
            let style = state.style_mut(tool);
            changed |= ui.add(egui::Slider::new(&mut style.width, 0.2..=max).text(tr("Kalınlık")).fixed_decimals(1)).changed();
            if tool != Tool::Pen {
                let range = if tool == Tool::Highlighter { 0.15..=0.8 } else { 0.05..=1.0 };
                changed |= ui
                    .add(egui::Slider::new(&mut style.opacity, range).text(tr("Opaklık")).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)))
                    .changed();
            }
            let s = &mut state.settings;
            match tool {
                Tool::Pen => {
                    changed |= ui.checkbox(&mut s.pressure_enabled, tr("Basınç duyarlılığı")).changed();
                    changed |= ui
                        .add(egui::Slider::new(&mut s.smoothing, 0.0..=1.0).text(tr("Titreme düzeltme")).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)))
                        .changed();
                }
                Tool::Highlighter => {
                    changed |= ui.checkbox(&mut s.straighten_highlighter, tr("Düz çizgileri düzelt")).changed();
                }
                Tool::Measure | Tool::Area => {
                    let before = s.measure.unit;
                    egui::ComboBox::from_label(tr("Birim")).selected_text(s.measure.unit.short()).show_ui(ui, |ui| {
                        for u in [Unit::Mm, Unit::Cm, Unit::M, Unit::In, Unit::Ft, Unit::Pt] {
                            changed |= ui.selectable_value(&mut s.measure.unit, u, u.short()).changed();
                        }
                    });
                    if s.measure.unit != before {
                        s.measure.units_per_point = s.measure.unit.default_units_per_point();
                    }
                }
                _ => {}
            }
            if matches!(tool, Tool::Measure | Tool::Area) {
                measure_scale(ui, state);
                if tool == Tool::Area {
                    hint(ui, tr("Ölçülecek alanın çevresini çizin; Shift ile dikdörtgen."));
                }
            }
        }
        Tool::Eraser => {
            let s = &mut state.settings;
            for mode in [EraserMode::Partial, EraserMode::Stroke] {
                changed |= ui.radio_value(&mut s.eraser_mode, mode, mode.label()).changed();
            }
            changed |= ui.add(egui::Slider::new(&mut s.eraser_size, 4.0..=120.0).text(tr("Boyut")).suffix(" px")).changed();
        }
        Tool::Text => {
            let current = state.settings.text_color;
            ui.label(tr("Renk"));
            if let Some(c) = color_row(ui, &state.settings.pen_palette.clone(), current) {
                state.push(Action::SetColor(c));
            }
            changed |= ui.add(egui::Slider::new(&mut state.settings.text_size, 6.0..=72.0).text(tr("Yazı boyutu")).suffix(" pt")).changed();
            hint(ui, tr("Sayfaya dokunun ve yazın; mevcut bir metne dokunmak onu düzenler."));
        }
        Tool::Select => hint(ui, tr("Notların üstüne dokunun ya da çevrelerine çizerek seçin; Shift ile ekleyin.")),
        Tool::Hand => hint(ui, tr("Sürükleyerek kaydırın. Boşluk tuşu basılıyken her araç geçici olarak el olur.")),
    }
    if changed {
        state.settings.sanitize();
        state.settings_changed();
    }
}

/// Drawing scale of the document ("1 : N") and calibration from a
/// measurement of known length.
fn measure_scale(ui: &mut Ui, state: &mut AppState) {
    let Some(doc) = state.doc.as_ref() else { return };
    let unit = state.settings.measure.unit;
    let doc_ratio = doc.measure.ratio();
    // Selected measurement, else the newest one in the document.
    let selected = state
        .selection
        .ids
        .iter()
        .filter_map(|id| doc.pages.get(state.selection.page).and_then(|p| p.annotations.iter().find(|a| a.id == *id)))
        .find(|a| matches!(a.kind, Kind::Measure { .. }));
    let newest = doc
        .pages
        .iter()
        .flat_map(|p| p.annotations.iter())
        .filter(|a| matches!(a.kind, Kind::Measure { .. }))
        .max_by_key(|a| a.id);
    let reference = selected.or(newest).and_then(|a| match a.kind {
        Kind::Measure { a, b, .. } => Some(a.distance(b)),
        _ => None,
    });

    ui.add_space(6.0);
    ui.label(tr("Çizim ölçeği"));
    let mut push = None;
    ui.horizontal(|ui| {
        ui.label("1 :");
        let id = egui::Id::unique("measure_ratio_edit");
        let mut ratio = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(doc_ratio);
        let speed = (ratio * 0.01).max(0.001);
        let r = ui.add(egui::DragValue::new(&mut ratio).range(0.001..=1_000_000.0).speed(speed).max_decimals(3));
        if r.dragged() {
            ui.data_mut(|d| d.insert_temp(id, ratio));
        } else {
            ui.data_mut(|d| d.remove::<f32>(id));
            if (r.changed() || r.drag_stopped()) && (ratio - doc_ratio).abs() > 1e-6 {
                push = Some(ratio);
            }
        }
        if (doc_ratio - 1.0).abs() > 1e-6 && ui.small_button(tr("Sıfırla")).on_hover_text(tr("Gerçek boyut (1:1)")).clicked() {
            push = Some(1.0);
        }
    });
    match reference {
        Some(len) if len > 0.5 => {
            ui.label(tr("Bilinen uzunluktan kalibre et"));
            ui.horizontal(|ui| {
                let id = egui::Id::unique("measure_known_length");
                let current = len * unit.default_units_per_point() * doc_ratio;
                let mut known = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(current);
                let speed = (known * 0.01).max(0.001);
                ui.add(egui::DragValue::new(&mut known).range(0.0001..=1_000_000.0).speed(speed).suffix(format!(" {}", unit.short())));
                ui.data_mut(|d| d.insert_temp(id, known));
                if ui.button(tr("Kalibre et")).on_hover_text(tr("Seçili (ya da son çizilen) ölçünün gerçek uzunluğu bu olsun")).clicked() {
                    push = Some(known / (len * unit.default_units_per_point()));
                    ui.data_mut(|d| d.remove::<f32>(id));
                }
            });
        }
        _ => hint(ui, tr("Kalibrasyon: bilinen uzunlukta bir ölçü çizin, sonra gerçek uzunluğunu girin.")),
    }
    if let Some(r) = push {
        state.push(Action::SetMeasureScale(r));
    }
}

fn hint(ui: &mut Ui, text: &str) {
    let p = theme::palette(ui.visuals().dark_mode);
    ui.label(egui::RichText::new(text).small().color(p.text_weak));
}

fn page_section(ui: &mut Ui, state: &mut AppState) {
    let Some(doc) = state.doc.as_ref() else { return };
    let i = state.view.current_page().min(doc.pages.len().saturating_sub(1));
    let Some(page) = doc.pages.get(i) else { return };
    let (template, n, count) = (page.source.template(), page.annotations.len(), doc.pages.len());
    let size = doc.page_size(i) * (25.4 / 72.0);
    ui.separator();
    theme::section_header(ui, icons::DOCUMENT, &trf("Sayfa {} / {}", &[&(i + 1), &count]));
    ui.label(format!("{:.0} × {:.0} mm", size.x, size.y));
    if let Some(current) = template {
        ui.label(tr("Kâğıt"));
        ui.horizontal_wrapped(|ui| {
            for t in crate::paper::ALL {
                let text = format!("{}  {}", crate::paper::icon(t), crate::paper::label(t));
                if ui.selectable_label(current == t, text).clicked() && current != t {
                    state.push(Action::SetPageTemplate { page: i, template: t });
                }
            }
        });
    }
    ui.label(trf("{} not", &[&n]));
    if ui.add_enabled(n > 0, egui::Button::new(trf("{}  Sayfadaki notları temizle", &[&icons::DELETE]))).clicked() {
        state.push(Action::ClearPage(i));
    }
}
