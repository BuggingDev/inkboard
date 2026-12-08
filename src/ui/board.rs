// SPDX-License-Identifier: GPL-3.0-or-later
//! Board interface, laid out like Excalidraw: floating "islands" over the
//! endless canvas instead of the toolbar, status bar and panels.
//!
//! * top left: menu (board items, then the file menu);
//! * top center: tools with their number keys (lock · hand · 1 select ·
//!   2 rectangle · 3 diamond · 4 ellipse · 5 arrow · 6 line · 7 pen · 8 text ·
//!   0 eraser · highlighter);
//! * left: properties of the tool or the selection (stroke color, width,
//!   opacity, layers, actions), shown only when there is something to set;
//! * bottom left: zoom (− / % / +) and undo / redo;
//! * bottom right: help (shortcuts).
//!
//! The islands follow the board (dark board, dark islands). Colors are kept
//! as their light values and shown inverted on a dark board, so black ink is
//! white there, as in Excalidraw's dark mode.

use egui::{Align2, Color32, Pos2, Sense, Stroke, Ui, Vec2};

use crate::app::{Action, AppState, Tool};
use crate::canvas::paint::night_color;
use crate::i18n::tr;
use crate::icons;
use crate::ui::theme;

/// Excalidraw's stroke colors (light theme values): black, red, green,
/// blue, orange. On the dark board black is shown (and saved) white.
pub const STROKE_COLORS: [Color32; 5] = [
    Color32::BLACK,
    Color32::from_rgb(0xe0, 0x31, 0x31),
    Color32::from_rgb(0x2f, 0x9e, 0x44),
    Color32::from_rgb(0x19, 0x71, 0xc2),
    Color32::from_rgb(0xf0, 0x8c, 0x00),
];

/// Tool island: (tool, number key).
const TOOLS: [(Tool, &str); 10] = [
    (Tool::Hand, "H"),
    (Tool::Select, "1"),
    (Tool::Rect, "2"),
    (Tool::Diamond, "3"),
    (Tool::Ellipse, "4"),
    (Tool::Arrow, "5"),
    (Tool::Line, "6"),
    (Tool::Pen, "7"),
    (Tool::Text, "8"),
    (Tool::Eraser, "0"),
];

const MARGIN: f32 = 12.0;

/// Show the islands. Call after the canvas (it sets `view.canvas_rect`).
pub fn show(ctx: &egui::Context, state: &mut AppState) {
    let Some(dark) = state.doc.as_ref().filter(|d| d.board).map(|d| d.board_dark) else { return };
    let canvas = state.view.canvas_rect;
    if !canvas.is_positive() {
        return;
    }
    island(ctx, "board-menu", Align2::LEFT_TOP, canvas.left_top() + Vec2::splat(MARGIN), dark, |ui| menu(ui, state));
    island(ctx, "board-tools", Align2::CENTER_TOP, Pos2::new(canvas.center().x, canvas.top() + MARGIN), dark, |ui| {
        tools(ui, state, dark)
    });
    if wants_properties(state) {
        island(ctx, "board-props", Align2::LEFT_TOP, canvas.left_top() + Vec2::new(MARGIN, 64.0), dark, |ui| {
            properties(ui, state, dark)
        });
    }
    island(ctx, "board-zoom", Align2::LEFT_BOTTOM, canvas.left_bottom() + Vec2::new(MARGIN, -MARGIN), dark, |ui| {
        ui.horizontal(|ui| {
            zoom(ui, state);
            ui.separator();
            undo_redo(ui, state);
        });
    });
    island(ctx, "board-help", Align2::RIGHT_BOTTOM, canvas.right_bottom() - Vec2::splat(MARGIN), dark, |ui| {
        ui.horizontal(|ui| {
            // Background pattern on / off (Excalidraw's grid toggle).
            let template = state.doc.as_ref().and_then(|d| d.pages.first()).and_then(|p| p.source.template()).unwrap_or_default();
            let on = template != crate::model::PaperTemplate::Blank;
            let tip = if on { tr("Zemin desenini kapat (Ctrl+')") } else { tr("Zemin desenini aç (Ctrl+')") };
            if small_icon(ui, icons::PAGE_DOTS, &tip, on).clicked() {
                state.push(Action::ToggleBoardGrid);
            }
            let dark = state.doc.as_ref().is_some_and(|d| d.board_dark);
            let (icon, tip) = if dark { (icons::SUN, tr("Açık tahtaya geç")) } else { (icons::MOON, tr("Koyu tahtaya geç")) };
            if small_icon(ui, icon, &tip, false).clicked() {
                state.push(Action::ToggleNightPages);
            }
            if small_icon(ui, icons::QUESTION, &tr("Kısayollar (F1)"), false).clicked() {
                state.push(Action::OpenShortcuts);
            }
        });
    });
}

/// A floating rounded panel at `pos` (its `pivot` corner).
fn island(ctx: &egui::Context, id: &str, pivot: Align2, pos: Pos2, dark: bool, add: impl FnOnce(&mut Ui)) {
    let visuals = theme::visuals(dark);
    let p = theme::palette(dark);
    egui::Area::new(egui::Id::unique(id))
        .pivot(pivot)
        .fixed_pos(pos)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.style_mut().visuals = visuals.clone();
            egui::Frame::new()
                .fill(p.panel)
                .stroke(Stroke::new(1.0, p.border))
                .corner_radius(10)
                .shadow(visuals.popup_shadow)
                .inner_margin(6)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                    add(ui)
                });
        });
}

/// 36 px tool-like button; `selected` draws it filled in the accent tint.
fn small_icon(ui: &mut Ui, icon: char, tip: &str, selected: bool) -> egui::Response {
    small_glyph(ui, &icon.to_string(), icons::font(18.0), tip, selected)
}

/// `small_icon` with any text and font.
fn small_glyph(ui: &mut Ui, glyph: &str, font: egui::FontId, tip: &str, selected: bool) -> egui::Response {
    let p = theme::palette(ui.visuals().dark_mode);
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 8.0, p.accent_soft);
    } else if resp.hovered() {
        painter.rect_filled(rect, 8.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let color = if selected { p.accent } else { p.text };
    painter.text(rect.center(), Align2::CENTER_CENTER, glyph, font, color);
    resp.on_hover_text(tip)
}

fn menu(ui: &mut Ui, state: &mut AppState) {
    ui.menu_button(icons::rich(icons::MENU, 18.0), |ui| {
        let dark = state.doc.as_ref().is_some_and(|d| d.board_dark);
        let (icon, label) = if dark { (icons::SUN, tr("Açık tahta")) } else { (icons::MOON, tr("Koyu tahta")) };
        if ui.button(format!("{icon}  {label}")).clicked() {
            state.push(Action::ToggleNightPages);
            ui.close();
        }
        let current = state.doc.as_ref().and_then(|d| d.pages.first()).and_then(|p| p.source.template()).unwrap_or_default();
        ui.menu_button(format!("{}  {}", icons::GRID, tr("Tahta zemini (Ctrl+')")), |ui| {
            for t in crate::shortcuts::BOARD_BACKGROUNDS {
                if ui.selectable_label(t == current, format!("{}  {}", crate::paper::icon(t), crate::paper::label(t))).clicked() {
                    state.push(Action::SetPageTemplate { page: 0, template: t });
                    ui.close();
                }
            }
        });
        if ui.button(format!("{}  {}", icons::FIT_PAGE, tr("Tüm çizimi göster (Shift+1)"))).clicked() {
            state.push(Action::FitContent);
            ui.close();
        }
        if ui.button(format!("{}  {}", icons::DELETE, tr("Tuvali temizle"))).clicked() {
            state.push(Action::ClearPage(0));
            ui.close();
        }
        ui.separator();
        crate::ui::toolbar::file_menu_items(ui, state);
    })
    .response
    .on_hover_text(tr("Menü"));
}

fn tools(ui: &mut Ui, state: &mut AppState, _dark: bool) {
    let p = theme::palette(ui.visuals().dark_mode);
    ui.horizontal(|ui| {
        let lock = state.tools.lock;
        let lock_tip = tr("Aracı kilitle: çizdikten sonra araç değişmesin (Q)");
        if small_icon(ui, if lock { icons::LOCK } else { icons::UNLOCK }, &lock_tip, lock).clicked() {
            state.push(Action::ToggleToolLock);
        }
        ui.separator();
        let current = state.tools.effective();
        for (tool, key) in TOOLS {
            let selected = current == tool;
            let icon = if selected { tool.icon_active() } else { tool.icon() };
            let tip = format!("{} — {}", tool.label(), key);
            let resp = small_icon(ui, icon, &tip, selected);
            // Excalidraw's little number in the corner.
            ui.painter().text(
                resp.rect.right_bottom() - Vec2::new(4.0, 2.0),
                Align2::RIGHT_BOTTOM,
                key,
                egui::FontId::proportional(9.0),
                p.text_weak,
            );
            if resp.clicked() {
                state.push(Action::SetTool(tool));
            }
        }
        ui.separator();
        let hl = current == Tool::Highlighter;
        let icon = if hl { Tool::Highlighter.icon_active() } else { Tool::Highlighter.icon() };
        if small_icon(ui, icon, Tool::Highlighter.label(), hl).clicked() {
            state.push(Action::SetTool(Tool::Highlighter));
        }
    });
}

/// The properties island is shown for drawing tools and for a selection.
fn wants_properties(state: &AppState) -> bool {
    let tool = state.tools.effective();
    !state.selection.is_empty() || tool.is_ink() || tool.is_shape() || tool == Tool::Text
}

fn properties(ui: &mut Ui, state: &mut AppState, dark: bool) {
    let tool = state.tools.effective();
    let selected = !state.selection.is_empty();
    let shown = |c: Color32| if dark { night_color(c) } else { c };
    ui.set_width(196.0);
    ui.vertical(|ui| {
        // --- stroke color ---------------------------------------------------
        caption(ui, tr("Kontur"));
        let current = selection_color(state).unwrap_or_else(|| state.tool_color());
        let colors: Vec<Color32> = if tool == Tool::Highlighter {
            state.settings.highlighter_palette.iter().copied().take(5).collect()
        } else {
            STROKE_COLORS.to_vec()
        };
        ui.horizontal(|ui| {
            for c in colors {
                if theme::color_swatch(ui, shown(c), same_rgb(c, current), 28.0).clicked() {
                    state.push(Action::SetColor(c));
                }
            }
            ui.separator();
            // Custom color: picked as seen, stored as the light value.
            let mut custom = shown(current);
            let resp = egui::color_picker::color_edit_button_srgba(ui, &mut custom, egui::color_picker::Alpha::Opaque)
                .on_hover_text(tr("Özel renk"));
            if resp.changed() {
                let c = if dark { night_color(custom) } else { custom };
                if !same_rgb(c, current) {
                    state.push(Action::SetColor(c));
                }
            }
        });

        // --- width / font size ----------------------------------------------
        if tool == Tool::Text || selection_is_text(state) {
            caption(ui, tr("Yazı boyutu"));
            let size = state.settings.text_size;
            ui.horizontal(|ui| {
                for (label, s) in [("S", 12.0), ("M", 16.0), ("L", 24.0), ("XL", 36.0)] {
                    let on = (size - s).abs() < 0.5;
                    if ui.add(egui::Button::selectable(on, label).min_size(Vec2::new(40.0, 30.0))).clicked() {
                        state.push(Action::SetTextSize(s));
                        if selected {
                            state.push(Action::StyleSelection { width: None, opacity: None, font_size: Some(s) });
                        }
                    }
                }
            });
        } else {
            caption(ui, tr("Kontur kalınlığı"));
            let widths: [f32; 3] = match tool {
                Tool::Highlighter => [8.0, 14.0, 22.0],
                // The board brush thins with speed: a little wider presets.
                Tool::Pen => [2.0, 4.0, 7.0],
                _ => [1.0, 2.0, 4.0],
            };
            let current = crate::canvas::tool_width(state, if tool == Tool::Select { Tool::Rect } else { tool });
            ui.horizontal(|ui| {
                for (i, w) in widths.into_iter().enumerate() {
                    let on = (current - w).abs() < 0.05;
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(40.0, 30.0), Sense::click());
                    let p = theme::palette(ui.visuals().dark_mode);
                    let fill = if on { p.accent_soft } else if resp.hovered() { ui.visuals().widgets.hovered.weak_bg_fill } else { p.panel_alt };
                    ui.painter().rect_filled(rect, 6.0, fill);
                    let thick = [1.5, 3.0, 5.0][i];
                    ui.painter().line_segment(
                        [rect.left_center() + Vec2::new(10.0, 0.0), rect.right_center() - Vec2::new(10.0, 0.0)],
                        Stroke::new(thick, if on { p.accent } else { p.text }),
                    );
                    let tip = [tr("İnce"), tr("Kalın"), tr("Çok kalın")][i];
                    if resp.on_hover_text(tip).clicked() {
                        if tool != Tool::Select {
                            state.push(Action::SetWidth(w));
                        }
                        if selected {
                            state.push(Action::StyleSelection { width: Some(w), opacity: None, font_size: None });
                        }
                    }
                }
            });
        }

        // --- opacity ----------------------------------------------------------
        caption(ui, tr("Opaklık"));
        let mut opacity = selection_opacity(state).unwrap_or_else(|| state.tool_opacity(tool));
        let before = opacity;
        ui.add(egui::Slider::new(&mut opacity, 0.05..=1.0).show_value(false));
        if opacity != before {
            if tool != Tool::Select && tool != Tool::Text {
                state.push(Action::SetOpacity(opacity));
            }
            if selected {
                state.push(Action::StyleSelection { width: None, opacity: Some(opacity), font_size: None });
            }
        }

        // --- selection: layers and actions -----------------------------------
        if selected {
            caption(ui, tr("Katmanlar"));
            ui.horizontal(|ui| {
                if small_icon(ui, icons::SEND_BACK, &tr("Arkaya gönder"), false).clicked() {
                    state.push(Action::ArrangeSelection { front: false });
                }
                if small_icon(ui, icons::BRING_FRONT, &tr("Öne getir"), false).clicked() {
                    state.push(Action::ArrangeSelection { front: true });
                }
            });
            caption(ui, tr("Eylemler"));
            ui.horizontal(|ui| {
                if small_icon(ui, icons::COPY, &tr("Çoğalt (Ctrl+D)"), false).clicked() {
                    state.push(Action::Duplicate);
                }
                if small_icon(ui, icons::DELETE, &tr("Sil (Del)"), false).clicked() {
                    state.push(Action::DeleteSelection);
                }
            });
        }
    });
}

fn caption(ui: &mut Ui, text: &str) {
    let p = theme::palette(ui.visuals().dark_mode);
    ui.add_space(2.0);
    ui.label(egui::RichText::new(text).size(11.5).color(p.text_weak));
}

fn zoom(ui: &mut Ui, state: &mut AppState) {
    // A plain minus sign: MingCute's "subtract" glyph is a boolean-shape icon.
    if small_glyph(ui, "\u{2212}", egui::FontId::proportional(22.0), &tr("Uzaklaştır (Ctrl+-)"), false).clicked() {
        state.push(Action::ZoomOut);
    }
    let pct = format!("{:.0}%", state.view.zoom * 100.0);
    let resp = ui.add(egui::Button::new(pct).frame(false).min_size(Vec2::new(56.0, 34.0)));
    if resp.on_hover_text(tr("%100'e dön (Ctrl+1)")).clicked() {
        state.push(Action::ZoomTo(1.0));
    }
    if small_icon(ui, icons::ADD, &tr("Yakınlaştır (Ctrl++)"), false).clicked() {
        state.push(Action::ZoomIn);
    }
}

fn undo_redo(ui: &mut Ui, state: &mut AppState) {
    let (undo, redo) = (state.history.can_undo(), state.history.can_redo());
    ui.add_enabled_ui(undo, |ui| {
        if small_icon(ui, icons::UNDO, &tr("Geri al (Ctrl+Z)"), false).clicked() {
            state.push(Action::Undo);
        }
    });
    ui.add_enabled_ui(redo, |ui| {
        if small_icon(ui, icons::REDO, &tr("Yinele (Ctrl+Y)"), false).clicked() {
            state.push(Action::Redo);
        }
    });
}

fn selected_annots(state: &AppState) -> impl Iterator<Item = &crate::model::Annotation> {
    let ids = &state.selection.ids;
    state
        .doc
        .as_ref()
        .and_then(|d| d.pages.get(state.selection.page))
        .into_iter()
        .flat_map(|p| p.annotations.iter())
        .filter(move |a| ids.contains(&a.id))
}

fn selection_color(state: &AppState) -> Option<Color32> {
    selected_annots(state).next().map(|a| a.color)
}

fn selection_opacity(state: &AppState) -> Option<f32> {
    selected_annots(state).next().map(|a| a.opacity)
}

fn selection_is_text(state: &AppState) -> bool {
    let mut any = false;
    for a in selected_annots(state) {
        if !matches!(a.kind, crate::model::Kind::Text { .. }) {
            return false;
        }
        any = true;
    }
    any
}

fn same_rgb(a: Color32, b: Color32) -> bool {
    a.r() == b.r() && a.g() == b.g() && a.b() == b.b()
}

