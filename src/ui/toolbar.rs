// SPDX-License-Identifier: GPL-3.0-or-later
//! Top toolbar and the floating toolbar of focus mode.
//!
//! Layout (left to right), one row:
//! * file menu (MENU icon): Yeni defter (template submenu), Aç…, Son
//!   dosyalar, Kaydet, Farklı kaydet…, PNG dışa aktar (sayfa / tümü), Kapat,
//!   help entries (shortcuts, tablet test, about), Çıkış;
//! * undo / redo (disabled when empty; tooltips name the step);
//! * tools: Select, Pen, Highlighter, Eraser, Hand, Text, shapes (the button
//!   shows the last used shape; right click lists all shapes);
//! * style of the active tool: palette swatches, a custom color button,
//!   three width presets drawn as dots of the real width, and an opacity
//!   slider for the highlighter. Narrow windows fold the style group into a
//!   PALETTE popup instead of cutting it off;
//! * right side: zoom out / zoom % (click: 50-400 %, fit width, fit page) /
//!   zoom in, sidebar / inspector toggles, night pages, focus mode, theme,
//!   settings.
//!
//! Floating toolbar (focus mode): a compact vertical pill on the
//! dominant-hand side (`Settings::left_handed`) with tools, the first four
//! palette colors, undo and "exit focus mode".

use egui::{Color32, Ui, Vec2};

use crate::app::{Action, AppState, Tool};
use crate::icons;
use crate::ui::theme;
use crate::i18n::{tr, trf, Lang};

/// Below this toolbar width the style group folds into a popup.
const NARROW: f32 = 1060.0;

#[derive(Default)]
pub struct ToolbarState {
    /// Last shape tool chosen from the shapes popup.
    pub last_shape: Option<Tool>,
}

pub fn show(ui: &mut Ui, state: &mut AppState) {
    let narrow = ui.available_width() < NARROW;
    ui.horizontal_centered(|ui| {
        ui.set_min_height(40.0);
        file_menu(ui, state);
        ui.separator();
        undo_redo(ui, state);
        ui.separator();
        tools(ui, state);
        ui.separator();
        if narrow {
            ui.menu_button(icons::rich(icons::PALETTE, 18.0), |ui| {
                ui.horizontal(|ui| style(ui, state));
            })
            .response
            .on_hover_text(tr("Renk ve kalınlık"));
        } else {
            style(ui, state);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::icon_button(ui, icons::SETTINGS, tr("Ayarlar (Ctrl+,)")).clicked() {
                state.push(Action::OpenSettings);
            }
            let theme_icon = if state.dark { icons::SUN } else { icons::MOON };
            if theme::icon_button(ui, theme_icon, tr("Açık / koyu tema")).clicked() {
                state.push(Action::ToggleDarkMode);
            }
            if theme::icon_button(ui, icons::FULLSCREEN, tr("Odak modu (Tab)")).clicked() {
                state.push(Action::ToggleFocusMode);
            }
            let board = state.doc.as_ref().filter(|d| d.board).map(|d| d.board_dark);
            if let Some(dark) = board {
                if theme::icon_toggle(ui, dark, icons::MOON, tr("Koyu tahta: siyah zemin, beyaz mürekkep")).clicked() {
                    state.push(Action::ToggleNightPages);
                }
            } else {
                let night = state.settings.night_pages;
                if theme::icon_toggle(ui, night, icons::BOOK, tr("Gece okuma: sayfaları koyulaştır")).clicked() {
                    state.push(Action::ToggleNightPages);
                }
            }
            if theme::icon_toggle(ui, state.settings.show_inspector, icons::INSPECTOR_OPEN, tr("Özellikler paneli (Ctrl+I)"))
                .clicked()
            {
                state.push(Action::ToggleInspector);
            }
            if theme::icon_toggle(ui, state.settings.show_sidebar, icons::SIDEBAR_OPEN, tr("Sayfa paneli (Ctrl+B)")).clicked() {
                state.push(Action::ToggleSidebar);
            }
            ui.separator();
            zoom(ui, state);
        });
    });
}

fn undo_redo(ui: &mut Ui, state: &mut AppState) {
    let undo_tip = match state.history.undo_label() {
        Some(l) => trf("Geri al: {} (Ctrl+Z)", &[&l]),
        None => tr("Geri alınacak bir şey yok").to_string(),
    };
    let redo_tip = match state.history.redo_label() {
        Some(l) => trf("Yinele: {} (Ctrl+Y)", &[&l]),
        None => tr("Yinelenecek bir şey yok").to_string(),
    };
    let (can_undo, can_redo) = (state.history.can_undo(), state.history.can_redo());
    if ui.add_enabled_ui(can_undo, |ui| theme::icon_button(ui, icons::UNDO, &undo_tip)).inner.clicked() {
        state.push(Action::Undo);
    }
    if ui.add_enabled_ui(can_redo, |ui| theme::icon_button(ui, icons::REDO, &redo_tip)).inner.clicked() {
        state.push(Action::Redo);
    }
}

fn zoom(ui: &mut Ui, state: &mut AppState) {
    let has_doc = state.doc.is_some();
    ui.add_enabled_ui(has_doc, |ui| {
        if theme::icon_button(ui, icons::ZOOM_IN, tr("Yakınlaştır (Ctrl++)")).clicked() {
            state.push(Action::ZoomIn);
        }
        ui.menu_button(format!("{:.0}%", state.view.zoom * 100.0), |ui| {
            if ui.button(trf("{}  Sayfa genişliğine sığdır (Ctrl+0)", &[&icons::FIT_WIDTH])).clicked() {
                state.push(Action::FitWidth);
                ui.close();
            }
            if ui.button(trf("{}  Sayfayı sığdır (Ctrl+2)", &[&icons::FIT_PAGE])).clicked() {
                state.push(Action::FitPage);
                ui.close();
            }
            ui.separator();
            for z in [0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0] {
                if ui.button(format!("{:.0}%", z * 100.0)).clicked() {
                    state.push(Action::ZoomTo(z));
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text(tr("Yakınlaştırma"));
        if theme::icon_button(ui, icons::ZOOM_OUT, tr("Uzaklaştır (Ctrl+-)")).clicked() {
            state.push(Action::ZoomOut);
        }
    });
}

fn file_menu(ui: &mut Ui, state: &mut AppState) {
    ui.menu_button(icons::rich(icons::MENU, 18.0), |ui| file_menu_items(ui, state)).response.on_hover_text(tr("Dosya"));
}

/// Items of the file menu (also the lower part of the board's menu).
pub fn file_menu_items(ui: &mut Ui, state: &mut AppState) {
    {
        ui.menu_button(trf("{}  Yeni defter", &[&icons::NOTEBOOK]), |ui| {
            for t in crate::paper::ALL {
                if ui.button(format!("{}  {}", crate::paper::icon(t), crate::paper::label(t))).clicked() {
                    state.push(Action::NewNotebook {
                        template: t,
                        size: state.settings.default_page_size,
                        landscape: state.settings.default_landscape,
                    });
                    ui.close();
                }
            }
        });
        ui.menu_button(trf("{}  Yeni tahta", &[&icons::BOARD]), |ui| {
            for t in [crate::model::PaperTemplate::Dots, crate::model::PaperTemplate::Grid, crate::model::PaperTemplate::Lined, crate::model::PaperTemplate::Blank] {
                if ui.button(format!("{}  {}", crate::paper::icon(t), crate::paper::label(t))).clicked() {
                    state.push(Action::NewBoard { template: t });
                    ui.close();
                }
            }
        });
        if ui.button(trf("{}  Yeni sekme  (Ctrl+T)", &[&icons::ADD])).clicked() {
            state.push(Action::NewTab);
            ui.close();
        }
        if ui.button(trf("{}  Aç…  (Ctrl+O)", &[&icons::OPEN])).clicked() {
            state.push(Action::OpenDialog);
            ui.close();
        }
        let recent = state.settings.recent_files.clone();
        ui.add_enabled_ui(!recent.is_empty(), |ui| {
            ui.menu_button(trf("{}  Son dosyalar", &[&icons::HISTORY]), |ui| {
                for path in recent {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let exists = path.exists();
                    let resp = ui.add_enabled(exists, egui::Button::new(name));
                    let resp = resp.on_hover_text(path.display().to_string());
                    if resp.clicked() {
                        state.push(Action::Open(path.clone()));
                        ui.close();
                    }
                }
            });
        });
        ui.separator();
        let has_doc = state.doc.is_some();
        if ui.add_enabled(has_doc, egui::Button::new(trf("{}  Kaydet  (Ctrl+S)", &[&icons::SAVE]))).clicked() {
            state.push(Action::Save);
            ui.close();
        }
        if ui.add_enabled(has_doc, egui::Button::new(trf("{}  Farklı kaydet…  (Ctrl+Shift+S)", &[&icons::SAVE_AS]))).clicked()
        {
            state.push(Action::SaveAsDialog);
            ui.close();
        }
        if ui.add_enabled(has_doc, egui::Button::new(trf("{}  Düzleştirilmiş kopya kaydet…", &[&icons::SAVE_AS])))
            .on_hover_text(tr("Notlar sayfanın parçası olur: her okuyucuda aynı görünür, artık düzenlenemez."))
            .clicked()
        {
            state.push(Action::SaveFlattenedDialog);
            ui.close();
        }
        ui.separator();
        if ui.button(trf("{}  Birlikte çalış…", &[&icons::COLLAB])).clicked() {
            state.push(Action::OpenCollab);
            ui.close();
        }
        ui.separator();
        if ui.add_enabled(has_doc && !state.ocr.running(), egui::Button::new(trf("{}  Metni tanı (OCR)", &[&icons::OCR])))
            .on_hover_text(tr("Taranmış sayfalardaki yazıyı tanır: Bul ile aranabilir olur, kaydedilen PDF'te her okuyucuda seçilip kopyalanabilir. Tesseract gerekir."))
            .clicked()
        {
            state.push(Action::RunOcr);
            ui.close();
        }
        if ui.add_enabled(has_doc, egui::Button::new(trf("{}  Sayfayı PNG olarak dışa aktar…  (Ctrl+E)", &[&icons::EXPORT]))).clicked()
        {
            state.push(Action::ExportPngDialog);
            ui.close();
        }
        if ui.add_enabled(has_doc, egui::Button::new(trf("{}  Tüm sayfaları PNG olarak dışa aktar…", &[&icons::EXPORT]))).clicked() {
            state.push(Action::ExportAllPngDialog);
            ui.close();
        }
        if ui.add_enabled(has_doc, egui::Button::new(trf("{}  Kapat  (Ctrl+W)", &[&icons::CLOSE]))).clicked() {
            state.push(Action::CloseDocument);
            ui.close();
        }
        ui.separator();
        if ui.button(trf("{}  Klavye kısayolları  (F1)", &[&icons::KEYBOARD])).clicked() {
            state.push(Action::OpenShortcuts);
            ui.close();
        }
        if ui.button(trf("{}  Kalem testi", &[&icons::TABLET])).clicked() {
            state.push(Action::OpenPenTest);
            ui.close();
        }
        if ui.button(trf("{}  Ayarlar", &[&icons::SETTINGS])).clicked() {
            state.settings_window.open = true;
            ui.close();
        }
        ui.menu_button(trf("{}  Dil", &[&icons::LANGUAGE]), |ui| {
            for lang in Lang::ALL {
                if ui.selectable_label(state.settings.language == lang, lang.native_name()).clicked() {
                    set_language(state, lang);
                    ui.close();
                }
            }
        });
        let status_label = if state.settings.show_status { tr("Durum çubuğunu gizle") } else { tr("Durum çubuğunu göster") };
        if ui.button(format!("{}  {status_label}", icons::EYE)).clicked() {
            state.push(Action::ToggleStatusBar);
            ui.close();
        }
        if ui.button(trf("{}  InkBoard hakkında", &[&icons::INFO])).clicked() {
            state.push(Action::OpenAbout);
            ui.close();
        }
        ui.separator();
        if ui.button(tr("Çıkış  (Ctrl+Q)")).clicked() {
            state.push(Action::Quit);
            ui.close();
        }
    }
}

/// Switch the interface language (from the menu or the welcome page).
pub fn set_language(state: &mut AppState, lang: Lang) {
    if state.settings.language != lang {
        state.settings.language = lang;
        crate::i18n::set_lang(lang);
        state.info(tr("Dil: Türkçe"));
        state.settings_changed();
    }
}

fn tools(ui: &mut Ui, state: &mut AppState) {
    let current = state.tools.tool;
    for tool in [Tool::Select, Tool::Pen, Tool::Highlighter, Tool::Eraser, Tool::Hand, Tool::Text] {
        let tip = format!("{} ({})", tool.label(), tool.shortcut());
        let icon = if current == tool { tool.icon_active() } else { tool.icon() };
        if theme::icon_toggle(ui, current == tool, icon, &tip).clicked() {
            state.push(Action::SetTool(tool));
        }
    }
    let shape = state.toolbar.last_shape.unwrap_or(Tool::Rect);
    let active = current.is_shape();
    let shown = if active { current } else { shape };
    let resp = theme::icon_toggle(ui, active, shown.icon(), tr("Şekiller (sağ tık: tümü)"));
    if resp.clicked() {
        state.push(Action::SetTool(shown));
    }
    resp.context_menu(|ui| {
        for tool in Tool::SHAPES {
            if ui.button(format!("{}  {} ({})", tool.icon(), tool.label(), tool.shortcut())).clicked() {
                state.toolbar.last_shape = Some(tool);
                state.push(Action::SetTool(tool));
                ui.close();
            }
        }
    });
    ui.menu_button(icons::rich(icons::SIGNATURE, 18.0), |ui| stamp_menu_items(ui, state)).response.on_hover_text(tr("İmzalar ve damgalar"));
    if theme::icon_button(ui, icons::PICTURE, tr("Görsel ekle (PNG, JPEG; sürükleyip bırakmak da olur)")).clicked() {
        state.push(Action::InsertImageDialog);
    }
}

/// Stamp library: insert, rename, delete; save the selection as a stamp.
pub fn stamp_menu_items(ui: &mut Ui, state: &mut AppState) {
    ui.set_min_width(240.0);
    if state.stamps.stamps.is_empty() {
        ui.label(egui::RichText::new(tr("Henüz damga yok. İmzanızı ya da sık kullandığınız bir işareti çizin, seçin ve “Seçimi damga olarak kaydet”e basın.")).weak());
    }
    let mut renamed = false;
    for i in 0..state.stamps.stamps.len() {
        ui.horizontal(|ui| {
            if ui.button(icons::rich(icons::STAMP, 16.0)).on_hover_text(tr("Sayfaya yerleştir")).clicked() {
                state.push(Action::InsertStamp(i));
                ui.close();
            }
            let r = ui.add(egui::TextEdit::singleline(&mut state.stamps.stamps[i].name).desired_width(150.0));
            renamed |= r.lost_focus();
            if ui.small_button(icons::rich(icons::DELETE, 14.0)).on_hover_text(tr("Damgayı sil")).clicked() {
                state.push(Action::DeleteStamp(i));
            }
        });
    }
    if renamed {
        let _ = state.stamps.save();
    }
    ui.separator();
    let has_selection = !state.selection.is_empty();
    if ui.add_enabled(has_selection, egui::Button::new(trf("{}  Seçimi damga olarak kaydet", &[&icons::ADD]))).clicked() {
        state.push(Action::SaveSelectionAsStamp);
        ui.close();
    }
}

fn style(ui: &mut Ui, state: &mut AppState) {
    let tool = state.tools.effective();
    let palette: Vec<Color32> = match tool {
        Tool::Highlighter => state.settings.highlighter_palette.clone(),
        _ => state.settings.pen_palette.clone(),
    };
    let current = state.tool_color();
    // A dark board shows colors inverted: so do the swatches (black is white).
    let dark_board = state.doc.as_ref().is_some_and(|d| d.board_dark);
    let shown = |c: Color32| if dark_board { crate::canvas::paint::night_color(c) } else { c };
    for (i, c) in palette.into_iter().enumerate() {
        let tip = if i < 9 { trf("Renk {} (tuş {})", &[&(i + 1), &(i + 1)]) } else { tr("Renk").to_string() };
        if theme::color_swatch(ui, shown(c), same_rgb(c, current), 26.0).on_hover_text(tip).clicked() {
            state.push(Action::SetColor(c));
        }
    }
    // Custom color.
    let mut custom = current;
    let resp = egui::color_picker::color_edit_button_srgba(ui, &mut custom, egui::color_picker::Alpha::Opaque)
        .on_hover_text(tr("Özel renk"));
    if resp.changed() && !same_rgb(custom, current) {
        state.push(Action::SetColor(custom));
    }

    ui.separator();
    let (widths, current_width) = match tool {
        Tool::Highlighter => (state.settings.highlighter_widths, state.settings.highlighter.width),
        Tool::Eraser => ([8.0, 16.0, 32.0], state.settings.eraser_size),
        _ => (state.settings.pen_widths, state.settings.pen.width),
    };
    let max_w = widths.iter().copied().fold(1.0f32, f32::max);
    for w in widths {
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), egui::Sense::click());
        let r = (w / max_w * 10.0).clamp(1.5, 10.0);
        let selected = (w - current_width).abs() < 0.05;
        let p = theme::palette(ui.visuals().dark_mode);
        if selected {
            ui.painter().rect_filled(rect.shrink(1.0), 6.0, p.accent_soft);
        } else if resp.hovered() {
            ui.painter().rect_filled(rect.shrink(1.0), 6.0, ui.visuals().widgets.hovered.weak_bg_fill);
        }
        let dot = if selected { p.accent } else { ui.visuals().text_color() };
        ui.painter().circle_filled(rect.center(), r, dot);
        if resp.on_hover_text(trf("Kalınlık {} pt  ([ / ] ile değiştir)", &[&format!("{:.1}", w)])).clicked() {
            state.push(Action::SetWidth(w));
        }
    }
    custom_width(ui, state, tool, &widths, current_width);
    if tool == Tool::Highlighter {
        ui.separator();
        let mut opacity = state.settings.highlighter.opacity;
        let slider = egui::Slider::new(&mut opacity, 0.15..=0.8).show_value(false).custom_formatter(|v, _| format!("{:.0}%", v * 100.0));
        if ui.add_sized([90.0, 20.0], slider).on_hover_text(tr("Fosforlu kalem saydamlığı")).changed() {
            state.settings.highlighter.opacity = opacity;
            state.settings_changed();
        }
    }
}

/// The width button after the presets: shows the current width (marked
/// when it is none of the presets) and opens a slider with a live preview.
fn custom_width(ui: &mut Ui, state: &mut AppState, tool: Tool, presets: &[f32], current: f32) {
    let eraser = tool == Tool::Eraser;
    let unit = if eraser { "px" } else { "pt" };
    let p = theme::palette(ui.visuals().dark_mode);
    let custom = !presets.iter().any(|w| (w - current).abs() < 0.05);
    let label = if eraser { format!("{current:.0}") } else { format!("{current:.1}") };
    let text = egui::RichText::new(label).monospace().color(if custom { p.accent } else { ui.visuals().text_color() });
    let resp = ui
        .menu_button(text, |ui| {
            ui.set_min_width(230.0);
            ui.label(egui::RichText::new(tr("Özel kalınlık")).strong());
            let (lo, hi) = crate::canvas::width_range(tool);
            let mut w = current;
            let mut changed = ui
                .add(egui::Slider::new(&mut w, lo..=hi).logarithmic(true).suffix(format!(" {unit}")).fixed_decimals(if eraser { 0 } else { 1 }))
                .changed();
            ui.horizontal(|ui| {
                for (delta, label) in [(-1.0f32, "−"), (1.0, "+")] {
                    if ui.add_sized([32.0, 28.0], egui::Button::new(label)).clicked() {
                        w = (w * 1.12f32.powf(delta)).clamp(lo, hi);
                        changed = true;
                    }
                }
                changed |= ui.add(egui::DragValue::new(&mut w).range(lo..=hi).speed(0.05).suffix(format!(" {unit}"))).changed();
            });
            // The stroke at its size on the page (eraser: on screen).
            let diameter = if eraser { w } else { w * state.view.zoom };
            let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), (diameter + 16.0).clamp(36.0, 140.0)), egui::Sense::hover());
            let color = if eraser { Color32::from_gray(150) } else { state.tool_color() };
            let painter = ui.painter_at(rect);
            if eraser {
                painter.circle_stroke(rect.center(), diameter * 0.5, egui::Stroke::new(1.5, color));
            } else {
                let y = rect.center().y;
                let pts: Vec<egui::Pos2> = (0..=40)
                    .map(|i| {
                        let t = i as f32 / 40.0;
                        egui::pos2(rect.left() + 16.0 + t * (rect.width() - 32.0), y + (t * std::f32::consts::TAU).sin() * 6.0)
                    })
                    .collect();
                painter.add(egui::Shape::line(pts, egui::Stroke::new(diameter.max(0.5), color)));
            }
            theme::hint_text(ui, tr("Tuvalde: Ctrl + sağ tık (kalemde Ctrl + yan tuş) basılı sürükleyin."));
            if changed {
                state.push(Action::SetWidth(w));
            }
        })
        .response;
    resp.on_hover_text(trf("Özel kalınlık ({})", &[&unit]));
}

fn same_rgb(a: Color32, b: Color32) -> bool {
    a.r() == b.r() && a.g() == b.g() && a.b() == b.b()
}

/// Compact floating toolbar for focus mode.
pub fn show_floating(ctx: &egui::Context, state: &mut AppState) {
    let anchor = if state.settings.left_handed { egui::Align2::LEFT_CENTER } else { egui::Align2::RIGHT_CENTER };
    let offset = if state.settings.left_handed { Vec2::new(12.0, 0.0) } else { Vec2::new(-12.0, 0.0) };
    egui::Area::new(egui::Id::unique("floating-toolbar"))
        .anchor(anchor, offset)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.vertical(|ui| {
                    for tool in [Tool::Pen, Tool::Highlighter, Tool::Eraser, Tool::Select, Tool::Hand] {
                        let icon = if state.tools.tool == tool { tool.icon_active() } else { tool.icon() };
                        if theme::icon_toggle(ui, state.tools.tool == tool, icon, tool.label()).clicked() {
                            state.push(Action::SetTool(tool));
                        }
                    }
                    ui.separator();
                    let palette: Vec<Color32> = match state.tools.effective() {
                        Tool::Highlighter => state.settings.highlighter_palette.clone(),
                        _ => state.settings.pen_palette.clone(),
                    };
                    let current = state.tool_color();
                    for c in palette.into_iter().take(4) {
                        if theme::color_swatch(ui, c, same_rgb(c, current), 30.0).clicked() {
                            state.push(Action::SetColor(c));
                        }
                    }
                    ui.separator();
                    if ui.add_enabled_ui(state.history.can_undo(), |ui| theme::icon_button(ui, icons::UNDO, tr("Geri al"))).inner.clicked() {
                        state.push(Action::Undo);
                    }
                    if theme::icon_button(ui, icons::FULLSCREEN_EXIT, tr("Odak modundan çık (Tab)")).clicked() {
                        state.push(Action::ToggleFocusMode);
                    }
                });
            });
        });
}
