// SPDX-License-Identifier: GPL-3.0-or-later
//! Page panel: thumbnails and page management.
//!
//! * One thumbnail per page, scaled to the panel width, with the page
//!   number below; the current page (`Viewport::current_page`) is outlined
//!   with the accent color. Click -> `Action::GoToPage`.
//! * PDF pages use `ThumbManager` textures (requested lazily for visible
//!   rows only, ~160 px wide); blank pages draw their paper template with
//!   `paper::paint_egui`; annotations are drawn on top with
//!   `canvas::paint` so notes are visible in the overview.
//! * Context menu per page: Önce / Sonra boş sayfa ekle (template
//!   submenu), Çoğalt, Yukarı taşı, Aşağı taşı, Sil.
//! * Dragging anywhere in the list scrolls it, with momentum after letting
//!   go (pen, finger and mouse alike); the wheel scrolls smoothly and the
//!   scrollbar is wide and always shown.
//! * Press and hold a thumbnail (`LONG_PRESS`), then drag, to reorder
//!   (`Action::MovePage`): an accent line shows where it lands, the list
//!   scrolls near its edges.
//! * Header "+": add a blank page after the current one with
//!   `Settings::default_template`.
//! * Keeps the current page scrolled into view when it changes.

use egui::{Color32, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::app::{Action, AppState};
use crate::canvas::paint;
use crate::canvas::view::PageXform;
use crate::icons;
use crate::ui::theme;
use crate::i18n::{tr, trf};

/// Hold a thumbnail this long (seconds, without moving) to start reordering.
const LONG_PRESS: f64 = 0.35;
/// Movement (points) that turns a press into a scroll instead.
const PRESS_SLOP: f32 = 8.0;

#[derive(Default)]
pub struct SidebarState {
    last_current: Option<usize>,
    /// Page whose thumbnail is being dragged.
    dragging: Option<usize>,
    /// Bookmarks of the open document (by document uid).
    outline: Option<(u64, Vec<crate::pdfio::OutlineEntry>)>,
}

/// Where a page dragged from `from` lands when dropped at insertion `slot`
/// (0..=count, the gap before thumbnail `slot`).
fn drop_target(from: usize, slot: usize) -> usize {
    if slot > from { slot - 1 } else { slot }
}

pub fn show(ui: &mut Ui, state: &mut AppState) {
    let Some(doc) = state.doc.as_ref() else { return };
    let count = doc.pages.len();
    let current = state.view.current_page();
    let p = theme::palette(state.dark);
    ui.horizontal(|ui| {
        theme::section_header(ui, icons::LAYERS, tr("Sayfalar"));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::icon_button(ui, icons::ADD, tr("Boş sayfa ekle")).clicked() {
                state.push(Action::InsertPage { at: current + 1, template: state.settings.default_template });
            }
        });
    });
    ui.separator();
    bookmarks(ui, state);
    let scroll_to = state.sidebar.last_current != Some(current) && state.sidebar.dragging.is_none();
    state.sidebar.last_current = Some(current);
    let mut actions: Vec<Action> = Vec::new();
    let doc = state.doc.as_ref().expect("checked above");
    let thumbs = &mut state.thumbs;
    let ink_cache = &mut state.ink_cache;
    let sidebar = &mut state.sidebar;
    ui.spacing_mut().scroll = egui::style::ScrollStyle { bar_width: 10.0, ..egui::style::ScrollStyle::solid() };
    let (press_time, press_origin, pointer_now, now) =
        ui.input(|i| (i.pointer.press_start_time(), i.pointer.press_origin(), i.pointer.interact_pos(), i.time));
    // Pressed and not moved (yet): the list takes every drag at once, so
    // the thumbnail's own response does not see the press go on.
    let still_press = match (press_time, press_origin, pointer_now) {
        (Some(t0), Some(a), Some(b)) if a.distance(b) < PRESS_SLOP => Some((now - t0, b)),
        _ => None,
    };
    egui::ScrollArea::vertical()
        .id_salt("page-list")
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
        // While reordering, dragging moves the page, not the list.
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: if sidebar.dragging.is_none() { egui::scroll_area::DragScroll::Always } else { egui::scroll_area::DragScroll::Never },
            ..Default::default()
        })
        .show(ui, |ui| {
        let width = (ui.available_width() - 16.0).max(60.0);
        let mut rects: Vec<Rect> = Vec::with_capacity(count);
        for i in 0..count {
            let size = doc.page_size(i);
            let h = width * size.y / size.x.max(1.0);
            ui.vertical_centered(|ui| {
                // Click only: a drag belongs to the list (scrolling).
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, h), Sense::click());
                rects.push(rect);
                if ui.is_rect_visible(rect) {
                    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                    painter.rect_filled(rect, 2.0, Color32::WHITE);
                    let zoom = width / size.x.max(1.0);
                    if let Some(index) = doc.pages[i].source.pdf_index() {
                        let px_w = 160u32;
                        let px_h = (160.0 * size.y / size.x.max(1.0)) as u32;
                        thumbs.request(index, doc.render_bytes.clone(), px_w, px_h.max(1));
                        if let Some(tex) = thumbs.texture(index) {
                            let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                            painter.image(tex.id(), rect, uv, Color32::WHITE);
                        }
                    } else if let Some(t) = doc.pages[i].source.template() {
                        crate::paper::paint_egui(&painter, rect, zoom, t, false);
                    }
                    let xf = PageXform { origin: rect.min, zoom };
                    let opts = paint::PaintOpts::default();
                    for ann in &doc.pages[i].annotations {
                        paint::annotation(&painter, ink_cache, ann, &xf, &opts);
                    }
                    if sidebar.dragging == Some(i) {
                        painter.rect_filled(rect, 2.0, p.panel.gamma_multiply(0.6));
                    }
                }
                let stroke = if i == current { Stroke::new(2.0, p.accent) } else { Stroke::new(1.0, p.border) };
                ui.painter().rect_stroke(rect, 2.0, stroke, StrokeKind::Outside);
                if i == current && scroll_to {
                    resp.scroll_to_me(Some(egui::Align::Center));
                }
                if resp.clicked() {
                    actions.push(Action::GoToPage(i));
                }
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                resp.context_menu(|ui| page_menu(ui, i, count, &mut actions));
                ui.label(egui::RichText::new(format!("{}", i + 1)).small().color(p.text_weak));
            });
            ui.add_space(6.0);
        }

        // --- long press starts a reorder ---------------------------------------
        if sidebar.dragging.is_none() && count > 1 {
            if let Some((held, pos)) = still_press {
                // The whole row: thumbnail, page number and the gap below.
                let row = |k: usize| {
                    let r = rects[k];
                    let bottom = rects.get(k + 1).map_or(r.bottom() + 24.0, |n| n.top());
                    Rect::from_min_max(r.min, Pos2::new(r.right(), bottom))
                };
                let hit = (0..rects.len()).find(|&k| row(k).contains(pos));
                if let Some(i) = hit.filter(|_| ui.clip_rect().contains(pos)) {
                    if held >= LONG_PRESS {
                        sidebar.dragging = Some(i);
                    } else {
                        ui.ctx().request_repaint();
                    }
                }
            }
        }

        // --- drag to reorder ---------------------------------------------------
        if let Some(from) = sidebar.dragging {
            let (pointer, released) = ui.input(|inp| (inp.pointer.interact_pos(), inp.pointer.any_released()));
            if let Some(pos) = pointer {
                let slot = rects.iter().filter(|r| r.center().y < pos.y).count();
                let y = match (slot.checked_sub(1).and_then(|k| rects.get(k)), rects.get(slot)) {
                    (Some(above), Some(below)) => (above.bottom() + below.top()) * 0.5,
                    (Some(above), None) => above.bottom() + 8.0,
                    (None, Some(below)) => below.top() - 4.0,
                    (None, None) => pos.y,
                };
                let x = rects.first().map_or(pos.x, |r| r.center().x);
                ui.painter().line_segment(
                    [Pos2::new(x - width * 0.5 - 4.0, y), Pos2::new(x + width * 0.5 + 4.0, y)],
                    Stroke::new(3.0, p.accent),
                );
                // Scroll when dragging near the top or bottom edge.
                let clip = ui.clip_rect();
                let edge = 36.0;
                if pos.y < clip.top() + edge {
                    ui.scroll_with_delta(Vec2::new(0.0, 10.0));
                } else if pos.y > clip.bottom() - edge {
                    ui.scroll_with_delta(Vec2::new(0.0, -10.0));
                }
                if released {
                    let to = drop_target(from, slot);
                    if to != from {
                        actions.push(Action::MovePage { from, to });
                    }
                }
            }
            if released || pointer.is_none() {
                sidebar.dragging = None;
            }
            ui.ctx().request_repaint();
        }
    });
    state.actions.extend(actions);
}

/// The PDF's bookmarks, collapsible, above the thumbnails.
fn bookmarks(ui: &mut Ui, state: &mut AppState) {
    let Some(doc) = state.doc.as_ref() else { return };
    if state.sidebar.outline.as_ref().is_none_or(|(uid, _)| *uid != doc.uid) {
        let entries = if doc.base_bytes.is_empty() { Vec::new() } else { crate::pdfio::read_outline(&doc.base_bytes) };
        state.sidebar.outline = Some((doc.uid, entries));
    }
    let Some((_, entries)) = state.sidebar.outline.as_ref() else { return };
    if entries.is_empty() {
        return;
    }
    let mut go: Option<usize> = None;
    egui::CollapsingHeader::new(trf("{}  İçindekiler", &[&icons::BOOKMARK])).default_open(false).show(ui, |ui| {
        egui::ScrollArea::vertical().id_salt("bookmarks").max_height(ui.ctx().content_rect().height() * 0.35).show(ui, |ui| {
            for e in entries {
                ui.horizontal(|ui| {
                    ui.add_space((e.level - 1) as f32 * 12.0);
                    let r = ui.add(egui::Label::new(&e.title).truncate().sense(egui::Sense::click()));
                    if r.clicked() {
                        go = Some(e.page);
                    }
                    r.on_hover_text(trf("Sayfa {}", &[&(e.page + 1)]));
                });
            }
        });
    });
    if let Some(pdf_page) = go {
        if let Some(i) = doc.pages.iter().position(|p| p.source.pdf_index() == Some(pdf_page)) {
            state.view.scroll_to_page(i);
        }
    }
    ui.separator();
}

fn page_menu(ui: &mut Ui, i: usize, count: usize, actions: &mut Vec<Action>) {
    ui.menu_button(trf("{}  Önce boş sayfa ekle", &[&icons::UP]), |ui| template_menu(ui, i, actions));
    ui.menu_button(trf("{}  Sonra boş sayfa ekle", &[&icons::DOWN]), |ui| template_menu(ui, i + 1, actions));
    if ui.button(trf("{}  Çoğalt", &[&icons::COPY])).clicked() {
        actions.push(Action::DuplicatePage(i));
        ui.close();
    }
    if ui.button(trf("{}  Sağa döndür", &[&icons::ROTATE_CW])).clicked() {
        actions.push(Action::RotatePage { page: i, cw: true });
        ui.close();
    }
    if ui.button(trf("{}  Sola döndür", &[&icons::ROTATE_CCW])).clicked() {
        actions.push(Action::RotatePage { page: i, cw: false });
        ui.close();
    }
    ui.separator();
    if ui.add_enabled(i > 0, egui::Button::new(tr("Yukarı taşı"))).clicked() {
        actions.push(Action::MovePage { from: i, to: i - 1 });
        ui.close();
    }
    if ui.add_enabled(i + 1 < count, egui::Button::new(tr("Aşağı taşı"))).clicked() {
        actions.push(Action::MovePage { from: i, to: i + 1 });
        ui.close();
    }
    ui.separator();
    if ui.add_enabled(count > 1, egui::Button::new(trf("{}  Sil", &[&icons::DELETE]))).clicked() {
        actions.push(Action::DeletePage(i));
        ui.close();
    }
}

fn template_menu(ui: &mut Ui, at: usize, actions: &mut Vec<Action>) {
    for t in crate::paper::ALL {
        if ui.button(format!("{}  {}", crate::paper::icon(t), crate::paper::label(t))).clicked() {
            actions.push(Action::InsertPage { at, template: t });
            ui.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_slots() {
        // Dragging page 1 of 4.
        assert_eq!(drop_target(1, 0), 0); // before page 0
        assert_eq!(drop_target(1, 1), 1); // its own gap: no move
        assert_eq!(drop_target(1, 2), 1); // just after itself: no move
        assert_eq!(drop_target(1, 3), 2);
        assert_eq!(drop_target(1, 4), 3); // to the end
        assert_eq!(drop_target(3, 0), 0);
    }
}
