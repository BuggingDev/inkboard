// SPDX-License-Identifier: GPL-3.0-or-later
//! Radial quick menu at the pen position.
//!
//! Opened by right click or by a stylus side button mapped to
//! `ButtonAction::QuickMenu`. Built so the pen barely has to move:
//! * an outer ring of 8 segments around the pen (segment 0 at the top,
//!   clockwise): Kalem, Fosforlu, Silgi, Şekil (last used shape), Metin,
//!   El, Seçim, Geri al. With a selection the ring offers Kopyala, Kes,
//!   Sil, Yapıştır, Çoğalt, Seçimi kaldır, Kalem, Geri al instead;
//! * an inner ring with the active tool's palette colors;
//! * the center closes the menu;
//! * the target under the pen is highlighted and named below the ring;
//!   tapping it - or pressing on one target and lifting on another -
//!   applies it and closes the menu. A press outside the menu, Escape or
//!   another press of the side button closes it (presses on the canvas are
//!   handled by the canvas, which never draws with them).
//!
//! Input comes from the frame's `PointerSample`s like the canvas, so pen,
//! mouse and touch behave the same on X11 and with Windows Ink, where a
//! hovering pen does not move egui's pointer.

use std::f32::consts::TAU;

use egui::{Align2, Color32, Pos2, Rect, Stroke, Vec2};

use crate::app::{Action, AppState, Tool};
use crate::icons;
use crate::input::{PenFrame, Phase};
use crate::ui::theme;
use crate::i18n::tr;

/// Radius of the close button in the center.
const CENTER_R: f32 = 20.0;
/// Radius of the circle the color dots sit on, and of one dot.
const COLOR_RING_R: f32 = 40.0;
const DOT_R: f32 = 9.0;
/// Inner and outer radius of the item ring.
const RING_IN: f32 = 56.0;
const RING_OUT: f32 = 106.0;
/// Space around the ring that still belongs to the menu.
const MARGIN: f32 = 6.0;
/// Height reserved below the ring for the label of the hovered target.
const LABEL_SPACE: f32 = 34.0;
/// At most this many palette colors are offered.
const MAX_COLORS: usize = 8;

#[derive(Default)]
pub struct QuickMenu {
    open_at: Option<Pos2>,
    /// Target pressed by the current contact.
    pressed: Option<Hit>,
}

impl QuickMenu {
    pub fn open_at(&mut self, pos: Pos2) {
        self.open_at = Some(pos);
        self.pressed = None;
    }

    pub fn close(&mut self) {
        self.open_at = None;
        self.pressed = None;
    }

    pub fn is_open(&self) -> bool {
        self.open_at.is_some()
    }
}

/// What lies under a point of the menu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Center,
    Color(usize),
    Item(usize),
    /// Inside the menu but on no target.
    Nothing,
    Outside,
}

/// The target at `pos` for a menu centered at `center` with `items` ring
/// segments and `colors` dots.
pub fn hit(center: Pos2, pos: Pos2, items: usize, colors: usize) -> Hit {
    let d = pos - center;
    let r = d.length();
    if r <= CENTER_R {
        return Hit::Center;
    }
    if r > RING_OUT + MARGIN {
        return Hit::Outside;
    }
    if r >= RING_IN - 2.0 {
        return if items == 0 { Hit::Nothing } else { Hit::Item(segment(d, items)) };
    }
    (0..colors)
        .find(|&i| (pos - dot_center(center, i, colors)).length() <= DOT_R + 4.0)
        .map_or(Hit::Nothing, Hit::Color)
}

/// Segment of direction `d` (y down): 0 at the top, clockwise.
fn segment(d: Vec2, n: usize) -> usize {
    let a = d.x.atan2(-d.y).rem_euclid(TAU);
    let step = TAU / n as f32;
    (((a + step * 0.5) / step) as usize) % n
}

/// Unit vector at angle `a` measured clockwise from the top.
fn dir(a: f32) -> Vec2 {
    Vec2::new(a.sin(), -a.cos())
}

fn dot_center(center: Pos2, i: usize, n: usize) -> Pos2 {
    center + dir(i as f32 * TAU / n.max(1) as f32) * COLOR_RING_R
}

/// Keep the whole menu (and its label) inside `screen`.
fn clamp_center(pos: Pos2, screen: Rect) -> Pos2 {
    let reach = RING_OUT + MARGIN + 2.0;
    let min = screen.min + Vec2::splat(reach);
    let max = screen.max - Vec2::new(reach, reach + LABEL_SPACE);
    if min.x > max.x || min.y > max.y {
        return screen.center();
    }
    Pos2::new(pos.x.clamp(min.x, max.x), pos.y.clamp(min.y, max.y))
}

struct Item {
    icon: char,
    label: &'static str,
    action: Action,
    active: bool,
    enabled: bool,
}

impl Item {
    fn new(icon: char, label: &'static str, action: Action) -> Self {
        Self { icon, label, action, active: false, enabled: true }
    }
}

fn items(state: &AppState) -> Vec<Item> {
    let can_undo = state.history.can_undo();
    if !state.selection.is_empty() {
        return vec![
            Item::new(icons::COPY, tr("Kopyala"), Action::Copy),
            Item::new(icons::CUT, tr("Kes"), Action::Cut),
            Item::new(icons::DELETE, tr("Sil"), Action::DeleteSelection),
            Item::new(icons::PASTE, tr("Yapıştır"), Action::Paste),
            Item::new(icons::ADD, tr("Çoğalt"), Action::Duplicate),
            Item::new(icons::CLOSE_CIRCLE, tr("Seçimi kaldır"), Action::ClearSelection),
            Item::new(icons::PEN, tr("Kalem"), Action::SetTool(Tool::Pen)),
            Item { enabled: can_undo, ..Item::new(icons::UNDO, tr("Geri al"), Action::Undo) },
        ];
    }
    let current = state.tools.tool;
    let shape = if current.is_shape() { current } else { state.toolbar.last_shape.unwrap_or(Tool::Rect) };
    let tool = |t: Tool| Item {
        icon: if current == t { t.icon_active() } else { t.icon() },
        label: t.label(),
        action: Action::SetTool(t),
        active: current == t,
        enabled: true,
    };
    vec![
        tool(Tool::Pen),
        tool(Tool::Highlighter),
        tool(Tool::Eraser),
        tool(shape),
        tool(Tool::Text),
        tool(Tool::Hand),
        tool(Tool::Select),
        Item { enabled: can_undo, ..Item::new(icons::UNDO, tr("Geri al"), Action::Undo) },
    ]
}

fn colors(state: &AppState) -> Vec<Color32> {
    let palette = match state.tools.effective() {
        Tool::Highlighter => &state.settings.highlighter_palette,
        _ => &state.settings.pen_palette,
    };
    palette.iter().copied().take(MAX_COLORS).collect()
}

pub fn show(ctx: &egui::Context, state: &mut AppState, frame: &PenFrame) {
    let Some(open_at) = state.quick_menu.open_at else { return };
    let center = clamp_center(open_at, ctx.content_rect());
    let items = items(state);
    let colors = colors(state);
    let target = |pos: Pos2| hit(center, pos, items.len(), colors.len());

    // --- input ---------------------------------------------------------------
    let mut chosen = None;
    let mut close = false;
    let mut pointer = frame.hover.map(|(p, _)| p);
    for s in &frame.samples {
        match s.phase {
            Phase::Down if s.button == egui::PointerButton::Primary => match target(s.pos) {
                Hit::Outside => close = true,
                h => state.quick_menu.pressed = Some(h),
            },
            Phase::Up => {
                if state.quick_menu.pressed.take().is_some() {
                    chosen = Some(target(s.pos));
                }
            }
            Phase::Cancel => state.quick_menu.pressed = None,
            _ => {}
        }
        pointer = Some(s.pos);
    }
    match chosen {
        Some(Hit::Item(i)) => {
            if let Some(item) = items.get(i).filter(|it| it.enabled) {
                if let Action::SetTool(t) = item.action {
                    if t.is_shape() {
                        state.toolbar.last_shape = Some(t);
                    }
                }
                state.push(item.action.clone());
                close = true;
            }
        }
        Some(Hit::Color(i)) => {
            if let Some(&c) = colors.get(i) {
                state.push(Action::SetColor(c));
                close = true;
            }
        }
        Some(Hit::Center) => close = true,
        _ => {}
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        close = true;
    }
    if close {
        state.quick_menu.close();
        return;
    }

    // --- paint -----------------------------------------------------------------
    let hovered = pointer.map(target);
    let dark = state.dark;
    let p = theme::palette(dark);
    let current = state.tool_color();
    let reach = RING_OUT + MARGIN;
    egui::Area::new(egui::Id::unique("quick-menu"))
        .fixed_pos(center - Vec2::splat(reach))
        .order(egui::Order::Foreground)
        .constrain(false)
        .show(ctx, |ui| {
            // The interactive square keeps presses on the menu away from
            // the canvas (see `canvas::show`).
            ui.allocate_exact_size(Vec2::splat(2.0 * reach), egui::Sense::click());
            let painter = ui.painter();
            let hover_fill = if dark { Color32::from_white_alpha(22) } else { Color32::from_black_alpha(16) };

            painter.circle_filled(center + Vec2::new(0.0, 2.0), RING_OUT + 2.0, Color32::from_black_alpha(if dark { 90 } else { 40 }));
            painter.circle_filled(center, RING_OUT, p.panel);
            painter.circle_stroke(center, RING_OUT, Stroke::new(1.0, p.border));
            painter.circle_filled(center, RING_IN - 4.0, p.panel_alt);

            let n = items.len();
            let step = TAU / n.max(1) as f32;
            let mid = (RING_IN + RING_OUT) * 0.5;
            for (i, item) in items.iter().enumerate() {
                let a = i as f32 * step;
                let (a0, a1) = (a - step * 0.5 + 0.03, a + step * 0.5 - 0.03);
                if item.active {
                    sector(painter, center, RING_IN, RING_OUT - 3.0, a0, a1, p.accent_soft);
                }
                if hovered == Some(Hit::Item(i)) && item.enabled {
                    sector(painter, center, RING_IN, RING_OUT - 3.0, a0, a1, hover_fill);
                }
                let color = if !item.enabled {
                    p.text_weak.gamma_multiply(0.5)
                } else if item.active {
                    p.accent
                } else {
                    p.text
                };
                painter.text(center + dir(a) * mid, Align2::CENTER_CENTER, item.icon, icons::font(22.0), color);
            }

            for (i, &c) in colors.iter().enumerate() {
                let dc = dot_center(center, i, colors.len());
                painter.circle_filled(dc, DOT_R, c);
                painter.circle_stroke(dc, DOT_R, Stroke::new(1.0, p.border));
                if c.r() == current.r() && c.g() == current.g() && c.b() == current.b() {
                    painter.circle_stroke(dc, DOT_R + 3.0, Stroke::new(2.0, p.accent));
                } else if hovered == Some(Hit::Color(i)) {
                    painter.circle_stroke(dc, DOT_R + 2.5, Stroke::new(1.5, p.text_weak));
                }
            }

            let center_fill = if hovered == Some(Hit::Center) { p.accent_soft } else { p.panel };
            painter.circle_filled(center, CENTER_R, center_fill);
            painter.circle_stroke(center, CENTER_R, Stroke::new(1.0, p.border));
            painter.text(center, Align2::CENTER_CENTER, icons::CLOSE, icons::font(16.0), p.text_weak);

            let label = match hovered {
                Some(Hit::Item(i)) => items.get(i).map(|it| it.label),
                Some(Hit::Color(_)) => Some(tr("Renk")),
                Some(Hit::Center) => Some(tr("Kapat")),
                _ => None,
            };
            if let Some(label) = label {
                let galley = painter.layout_no_wrap(label.to_owned(), egui::FontId::proportional(14.0), p.text);
                let pos = center + Vec2::new(0.0, RING_OUT + 8.0 + galley.size().y * 0.5 + 4.0);
                let bg = Rect::from_center_size(pos, galley.size() + Vec2::new(16.0, 8.0));
                painter.rect_filled(bg, 6.0, p.panel);
                painter.rect_stroke(bg, 6.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                painter.galley(pos - galley.size() * 0.5, galley, p.text);
            }
        });
}

/// A filled ring sector between radii `r0..r1` and angles `a0..a1`
/// (clockwise from the top).
fn sector(painter: &egui::Painter, center: Pos2, r0: f32, r1: f32, a0: f32, a1: f32, color: Color32) {
    let steps = ((a1 - a0).abs() / 0.08).ceil().max(2.0) as u32;
    let mut mesh = egui::Mesh::default();
    for k in 0..=steps {
        let d = dir(a0 + (a1 - a0) * k as f32 / steps as f32);
        mesh.colored_vertex(center + d * r0, color);
        mesh.colored_vertex(center + d * r1, color);
        if k > 0 {
            let i = 2 * k;
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i + 1, i);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_regions() {
        let c = Pos2::new(200.0, 200.0);
        assert_eq!(hit(c, c, 8, 6), Hit::Center);
        assert_eq!(hit(c, c + Vec2::new(0.0, -80.0), 8, 6), Hit::Item(0));
        assert_eq!(hit(c, c + Vec2::new(80.0, 0.0), 8, 6), Hit::Item(2));
        assert_eq!(hit(c, c + Vec2::new(0.0, 80.0), 8, 6), Hit::Item(4));
        assert_eq!(hit(c, c + Vec2::new(-80.0, 0.0), 8, 6), Hit::Item(6));
        assert_eq!(hit(c, c + Vec2::new(-56.0, -56.0), 8, 6), Hit::Item(7));
        assert_eq!(hit(c, c + Vec2::new(0.0, -COLOR_RING_R), 8, 6), Hit::Color(0));
        assert_eq!(hit(c, c + Vec2::new(300.0, 0.0), 8, 6), Hit::Outside);
        // Between two color dots: nothing.
        let between = c + dir(TAU / 12.0) * COLOR_RING_R;
        assert_eq!(hit(c, between, 8, 6), Hit::Nothing);
    }

    #[test]
    fn menu_stays_on_screen() {
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0));
        let c = clamp_center(Pos2::new(5.0, 695.0), screen);
        assert!(c.x - RING_OUT >= 0.0 && c.y + RING_OUT + LABEL_SPACE <= 700.0, "{c:?}");
        let tiny = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        assert_eq!(clamp_center(Pos2::new(10.0, 10.0), tiny), tiny.center());
    }
}
