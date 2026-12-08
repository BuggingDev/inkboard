// SPDX-License-Identifier: GPL-3.0-or-later
//! Status bar (bottom).
//!
//! Left: the latest status message (`AppState::status`) with an icon by
//! kind (info / success / warning / error), fading out after 6 s (errors
//! stay until replaced).
//! Right: pen indicator - backend (Windows Ink / X11 XInput2 / Fare) with
//! an in-range dot and a live pressure bar, warning icon when the router
//! has a warning; click opens the pen test window. Then page navigation
//! "‹ 3 / 12 ›", zoom % (click: fit width), active tool, and a spinner
//! while pages are being rendered.

use egui::{Sense, Ui, Vec2};

use crate::app::{Action, AppState, StatusKind};
use crate::icons;
use crate::ui::theme;
use crate::i18n::{tr, trf};

pub fn show(ui: &mut Ui, state: &mut AppState) {
    let p = theme::palette(state.dark);
    ui.horizontal(|ui| {
        let age = state.time - state.status.at;
        if !state.status.text.is_empty() && (age < 6.0 || state.status.kind == StatusKind::Error) {
            let (icon, color) = match state.status.kind {
                StatusKind::Info => (icons::INFO, p.text_weak),
                StatusKind::Success => (icons::CHECK_CIRCLE, p.success),
                StatusKind::Warning => (icons::WARNING, p.warning),
                StatusKind::Error => (icons::CLOSE_CIRCLE, p.danger),
            };
            ui.label(icons::rich(icon, 14.0).color(color));
            ui.label(egui::RichText::new(&state.status.text).color(p.text_weak));
            if age < 6.0 {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(6.0 - age));
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // --- pen ------------------------------------------------------------
            let pen = state.pen.clone();
            let backend = if pen.backend.is_empty() { tr("Fare") } else { tr(pen.backend.as_str()) };
            let mut tip = String::from(tr("Kalem testi"));
            if let Some(w) = &pen.warning {
                tip = trf("{}\n\nTıklayın: kalem testi", &[&w]);
            }
            let icon = if pen.warning.is_some() { icons::WARNING } else { icons::TABLET };
            if ui.small_button(format!("{icon} {backend}")).on_hover_text(tip).clicked() {
                state.push(Action::OpenPenTest);
            }
            if pen.in_range {
                let (rect, _) = ui.allocate_exact_size(Vec2::new(36.0, 8.0), Sense::hover());
                ui.painter().rect_filled(rect, 3.0, p.panel_alt);
                let level = pen.last_pressure.unwrap_or(0.0).clamp(0.0, 1.0);
                let mut bar = rect;
                bar.set_width(rect.width() * level);
                ui.painter().rect_filled(bar, 3.0, p.accent);
                ui.painter().circle_filled(rect.left_center() - Vec2::new(7.0, 0.0), 3.5, p.success);
                ui.add_space(10.0);
            }
            if state.doc.is_none() {
                return;
            }
            ui.separator();

            // --- tool, zoom, page --------------------------------------------------
            let tool = state.tools.effective();
            ui.label(egui::RichText::new(format!("{} {}", tool.icon(), tool.label())).color(p.text_weak));
            ui.separator();
            let board = state.doc.as_ref().is_some_and(|d| d.board);
            let fit_tip = if board { tr("Tüm çizimi göster (Shift+1)") } else { tr("Sayfa genişliğine sığdır (Ctrl+0)") };
            if ui.small_button(format!("{:.0}%", state.view.zoom * 100.0)).on_hover_text(fit_tip).clicked() {
                state.push(Action::FitWidth);
            }
            ui.separator();
            if board {
                ui.label(egui::RichText::new(format!("{}  {}", icons::BOARD, tr("Tahta"))).color(p.text_weak));
                let current = state.doc.as_ref().and_then(|d| d.pages.first()).and_then(|pg| pg.source.template()).unwrap_or_default();
                ui.menu_button(format!("{}  {}", crate::paper::icon(current), crate::paper::label(current)), |ui| {
                    for t in crate::shortcuts::BOARD_BACKGROUNDS {
                        if ui.selectable_label(t == current, format!("{}  {}", crate::paper::icon(t), crate::paper::label(t))).clicked() {
                            state.push(Action::SetPageTemplate { page: 0, template: t });
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text(tr("Tahta zemini (Ctrl+')"));
                let dark = state.doc.as_ref().is_some_and(|d| d.board_dark);
                let (icon, tip) = if dark { (icons::SUN, tr("Açık tahtaya geç")) } else { (icons::MOON, tr("Koyu tahtaya geç")) };
                if ui.small_button(icons::rich(icon, 14.0)).on_hover_text(tip).clicked() {
                    state.push(Action::ToggleNightPages);
                }
                if ui.small_button("100%").on_hover_text(tr("Gerçek boyut (Ctrl+1)")).clicked() {
                    state.push(Action::ZoomTo(1.0));
                }
                return;
            }
            let (current, count) = (state.current_page(), state.page_count());
            if ui.add_enabled(current + 1 < count, egui::Button::new(icons::rich(icons::RIGHT, 14.0)).small()).clicked() {
                state.push(Action::NextPage);
            }
            ui.label(format!("{} / {}", current + 1, count));
            if ui.add_enabled(current > 0, egui::Button::new(icons::rich(icons::LEFT, 14.0)).small()).clicked() {
                state.push(Action::PrevPage);
            }
            if state.render.is_busy() || state.compositor.is_busy() {
                ui.separator();
                ui.add(egui::Spinner::new().size(12.0)).on_hover_text(tr("Sayfalar çiziliyor"));
            }
        });
    });
}
