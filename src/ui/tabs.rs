// SPDX-License-Identifier: GPL-3.0-or-later
//! Tab strip above the toolbar, Firefox style.
//!
//! * One tab per open document (and empty tabs showing the start screen);
//!   the active tab is raised in the panel color, the others are flat.
//! * Tabs share the width (90..220 points each); long titles end in "…".
//!   An unsaved document shows a dot; boards and PDFs have their icon.
//! * Click: show the tab. Middle click or the × button: close it (asks
//!   about unsaved changes). The "+" button opens an empty tab.
//! * Ctrl+T new tab, Ctrl+W close, Ctrl+Tab / Ctrl+Shift+Tab next / previous.

use egui::{CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use crate::app::{tabs, Action, AppState};
use crate::i18n::tr;
use crate::icons;
use crate::ui::theme;

const HEIGHT: f32 = 32.0;
const MIN_W: f32 = 90.0;
const MAX_W: f32 = 220.0;

pub fn show(ui: &mut Ui, state: &mut AppState) {
    let p = theme::palette(state.dark);
    let infos = tabs::infos(state);
    let active = state.tabs.active();
    let plus_w = 36.0;
    let avail = (ui.available_width() - plus_w - 8.0).max(MIN_W);
    let w = (avail / infos.len().max(1) as f32).clamp(MIN_W, MAX_W);
    let mut actions = Vec::new();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        egui::ScrollArea::horizontal()
            .id_salt("tab-strip")
            .max_width(avail)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for (i, info) in infos.iter().enumerate() {
                        tab(ui, &p, i, info, i == active, w, &mut actions);
                    }
                });
            });
        let plus = egui::Button::new(icons::rich(icons::ADD, 16.0)).frame(false).min_size(Vec2::new(plus_w, HEIGHT - 4.0));
        if ui.add(plus).on_hover_text(tr("Yeni sekme (Ctrl+T)")).clicked() {
            actions.push(Action::NewTab);
        }
    });
    state.actions.extend(actions);
}

fn tab(ui: &mut Ui, p: &theme::Palette, i: usize, info: &tabs::TabInfo, active: bool, w: f32, actions: &mut Vec<Action>) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, HEIGHT), Sense::click());
    let painter = ui.painter_at(rect.expand(1.0));
    let hovered = resp.hovered();
    let radius = CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 };
    if active {
        painter.rect_filled(rect, radius, p.panel);
        painter.line_segment([rect.left_top() + Vec2::new(8.0, 0.0), rect.right_top() - Vec2::new(8.0, 0.0)], Stroke::new(2.0, p.accent));
    } else if hovered {
        painter.rect_filled(rect.shrink2(Vec2::new(0.0, 2.0)), radius, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let text_color = if active { p.text } else { p.text_weak };
    let icon = if info.empty {
        icons::ADD
    } else if info.board {
        icons::BOARD
    } else {
        icons::PDF
    };
    let mut x = rect.left() + 10.0;
    painter.text(Pos2::new(x, rect.center().y), egui::Align2::LEFT_CENTER, icon, icons::font(15.0), text_color);
    x += 22.0;

    // Close button (always on the active tab, on hover on the others).
    let close_rect = Rect::from_center_size(Pos2::new(rect.right() - 16.0, rect.center().y), Vec2::splat(20.0));
    let close_resp = ui.interact(close_rect, ui.scope_id().with(("tab-close", i)), Sense::click());
    let show_close = active || hovered || close_resp.hovered();
    if show_close {
        if close_resp.hovered() {
            painter.rect_filled(close_rect, 4.0, ui.visuals().widgets.hovered.bg_fill);
        }
        painter.text(close_rect.center(), egui::Align2::CENTER_CENTER, icons::CLOSE_SMALL, icons::font(15.0), text_color);
    }

    // Title, cut to the space left.
    let title = if info.empty { tr("Yeni sekme").to_string() } else { info.title.clone() };
    let title = if info.dirty { format!("• {title}") } else { title };
    let room = (close_rect.left() - 4.0 - x).max(10.0);
    let font = FontId::proportional(13.5);
    let mut job = egui::text::LayoutJob::single_section(title.clone(), egui::TextFormat::simple(font, text_color));
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    painter.galley(Pos2::new(x, rect.center().y - galley.size().y * 0.5), galley, text_color);

    let resp = resp.on_hover_text(title);
    if close_resp.clicked() || resp.middle_clicked() {
        actions.push(Action::CloseTab(i));
    } else if resp.clicked() && !active {
        actions.push(Action::SwitchTab(i));
    }
}
