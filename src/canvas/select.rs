// SPDX-License-Identifier: GPL-3.0-or-later
//! Selection tool: click, lasso, move, resize, rotate.
//!
//! Behaviour (all positions in page space of the gesture's page):
//! * `Down` on the round knob above the selection frame
//!   (`paint::rotate_knob`) -> rotate the selection about its center with
//!   `Annotation::rotate`; it snaps to multiples of 90° within 4°, and to
//!   15° steps while Shift is held.
//! * `Down` on a resize handle of the current selection frame
//!   (`paint::handle_rects`, hit-tested in screen space with a pen-sized
//!   radius) -> resize: the opposite handle stays fixed, annotations are
//!   scaled with `Annotation::scale`. Corner handles keep the aspect ratio
//!   (handwriting must not get distorted); Shift scales freely. Edge
//!   handles scale one axis.
//! * Resize and rotate always start again from the annotations as they were
//!   at the press, so nothing drifts over a long drag.
//! * `Down` inside the selection bbox -> move the whole selection.
//! * `Down` on an unselected annotation (`Page::top_at`, tolerance 6 screen
//!   px) -> select it (Shift adds to the selection) and move it.
//! * `Down` on empty space -> lasso: the polygon of pen positions is drawn
//!   as a dashed outline; on `Up` every annotation whose bbox center lies in
//!   the polygon (`model::polygon_contains`) is selected. A very short drag
//!   (click) clears the selection.
//! * Move / resize / rotate record one undo step at the start of the drag
//!   ("Taşı" / "Boyutlandır" / "Döndür"), dropped if nothing changed.

use egui::{Pos2, Rect, Stroke, Vec2};

use crate::canvas::ctx::{PaintCtx, ToolCtx};
use crate::canvas::paint;
use crate::canvas::view::Viewport;
use crate::input::{Phase, PointerSample};
use crate::model::{Annotation, Document};
use crate::i18n::tr;

/// Hit radius (screen points) of the handles: big enough for a pen tip.
const GRAB_R: f32 = 13.0;

/// What a press on the selection frame grabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grab {
    Rotate,
    /// Index into `paint::handle_rects`: TL, TR, BR, BL, T, R, B, L.
    Handle(usize),
}

/// The selection frame on screen (as painted).
fn frame_on_screen(doc: &Document, sel: &crate::app::Selection, view: &Viewport) -> Option<Rect> {
    if sel.is_empty() {
        return None;
    }
    selection_bbox(doc, sel).map(|bb| view.xform(sel.page).rect_to_screen(bb).expand(4.0))
}

/// The rotate knob or resize handle under `screen`, if any.
pub fn grab_at(doc: &Document, sel: &crate::app::Selection, view: &Viewport, screen: Pos2) -> Option<Grab> {
    let frame = frame_on_screen(doc, sel, view)?;
    if paint::rotate_knob(frame).distance(screen) <= GRAB_R {
        return Some(Grab::Rotate);
    }
    let handles = paint::handle_rects(frame);
    (0..handles.len())
        .map(|i| (i, handles[i].center().distance(screen)))
        .filter(|(_, d)| *d <= GRAB_R)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| Grab::Handle(i))
}

/// Handle `i`'s point on `bb` and the point that stays fixed opposite it,
/// and which axes it scales.
fn handle_geometry(bb: Rect, i: usize) -> (Pos2, Pos2, bool, bool) {
    match i {
        0 => (bb.left_top(), bb.right_bottom(), true, true),
        1 => (bb.right_top(), bb.left_bottom(), true, true),
        2 => (bb.right_bottom(), bb.left_top(), true, true),
        3 => (bb.left_bottom(), bb.right_top(), true, true),
        4 => (bb.center_top(), bb.center_bottom(), false, true),
        5 => (bb.right_center(), bb.left_center(), true, false),
        6 => (bb.center_bottom(), bb.center_top(), false, true),
        _ => (bb.left_center(), bb.right_center(), true, false),
    }
}

/// Scale factors for dragging handle `i` of `bb` from `p0` to `p`
/// (`free`: corners may change the aspect ratio).
fn scale_for(bb: Rect, i: usize, p0: Pos2, p: Pos2, free: bool) -> (Pos2, Vec2) {
    let (h, anchor, sx_on, sy_on) = handle_geometry(bb, i);
    let target = h + (p - p0);
    let axis = |t: f32, h: f32, a: f32| if (h - a).abs() < 1e-3 { 1.0 } else { ((t - a) / (h - a)).max(0.05) };
    let mut sx = if sx_on { axis(target.x, h.x, anchor.x) } else { 1.0 };
    let mut sy = if sy_on { axis(target.y, h.y, anchor.y) } else { 1.0 };
    if sx_on && sy_on && !free {
        let s = sx.max(sy);
        sx = s;
        sy = s;
    }
    (anchor, Vec2::new(sx, sy))
}

/// Rotation (radians) for a pointer at angle `a` when the drag started at
/// `a0`, snapped.
fn snapped_angle(a0: f32, a: f32, fine_steps: bool) -> f32 {
    let mut d = a - a0;
    while d > std::f32::consts::PI {
        d -= std::f32::consts::TAU;
    }
    while d < -std::f32::consts::PI {
        d += std::f32::consts::TAU;
    }
    let step = if fine_steps { 15f32.to_radians() } else { std::f32::consts::FRAC_PI_2 };
    let snap = (d / step).round() * step;
    if fine_steps || (d - snap).abs() < 4f32.to_radians() { snap } else { d }
}

#[derive(Default)]
enum Drag {
    #[default]
    None,
    Move { page: usize, last: Pos2, moved: bool },
    Lasso { page: usize, points: Vec<Pos2> },
    Scale { page: usize, handle: usize, bb: Rect, p0: Pos2, originals: Vec<Annotation>, changed: bool },
    Rotate { page: usize, center: Pos2, a0: f32, originals: Vec<Annotation>, angle: f32 },
}

#[derive(Default)]
pub struct SelectTool {
    drag: Drag,
    modifiers: egui::Modifiers,
}

impl SelectTool {
    /// Keyboard modifiers of the current frame (Shift: add to selection,
    /// constrain moves, keep aspect ratio).
    pub fn set_modifiers(&mut self, m: egui::Modifiers) {
        self.modifiers = m;
    }

    pub fn is_busy(&self) -> bool {
        !matches!(self.drag, Drag::None)
    }

    pub fn cancel(&mut self) {
        self.drag = Drag::None;
    }

    /// Handle one sample of a selection gesture on `page` (`p` in page
    /// space).
    pub fn handle(&mut self, cx: &mut ToolCtx, page: usize, p: Pos2, s: &PointerSample) {
        match s.phase {
            Phase::Down => {
                if cx.selection.page == page {
                    if let Some(grab) = grab_at(cx.doc, cx.selection, cx.view, s.pos) {
                        let ids = cx.selection.ids.clone();
                        let originals: Vec<Annotation> =
                            cx.doc.pages[page].annotations.iter().filter(|a| ids.contains(&a.id)).cloned().collect();
                        let bb = selection_bbox(cx.doc, cx.selection).unwrap_or(Rect::from_center_size(p, Vec2::splat(1.0)));
                        match grab {
                            Grab::Handle(handle) => {
                                cx.history.record_page(cx.doc, page, &ids, tr("Boyutlandır"), None, cx.now);
                                self.drag = Drag::Scale { page, handle, bb, p0: p, originals, changed: false };
                            }
                            Grab::Rotate => {
                                cx.history.record_page(cx.doc, page, &ids, tr("Döndür"), None, cx.now);
                                let center = bb.center();
                                let a0 = (p - center).angle();
                                self.drag = Drag::Rotate { page, center, a0, originals, angle: 0.0 };
                            }
                        }
                        return;
                    }
                }
                let tol = 6.0 / cx.view.zoom.max(0.01);
                let in_selection = cx.selection.page == page
                    && selection_bbox(cx.doc, cx.selection).is_some_and(|b| b.expand(tol).contains(p));
                if in_selection {
                    let ids = cx.selection.ids.clone();
                    cx.history.record_page(cx.doc, page, &ids, tr("Taşı"), None, cx.now);
                    self.drag = Drag::Move { page, last: p, moved: false };
                } else if let Some(i) = cx.doc.pages[page].top_at(p, tol) {
                    let id = cx.doc.pages[page].annotations[i].id;
                    cx.selection.set(page, vec![id]);
                    cx.history.record_page(cx.doc, page, &[id], tr("Taşı"), None, cx.now);
                    self.drag = Drag::Move { page, last: p, moved: false };
                } else {
                    cx.selection.clear();
                    self.drag = Drag::Lasso { page, points: vec![p] };
                }
            }
            Phase::Move => match &mut self.drag {
                Drag::Move { page, last, moved } => {
                    let d = p - *last;
                    if d.length_sq() > 0.0 {
                        for id in cx.selection.ids.clone() {
                            if let Some(a) = cx.doc.pages[*page].annot_mut(id) {
                                a.translate(d);
                            }
                        }
                        *last = p;
                        *moved = true;
                        cx.doc.dirty = true;
                    }
                }
                Drag::Lasso { points, .. } => {
                    if points.last().is_none_or(|l| l.distance(p) > 1.0 / cx.view.zoom.max(0.01)) {
                        points.push(p);
                    }
                }
                Drag::Scale { page, handle, bb, p0, originals, changed } => {
                    let (anchor, scale) = scale_for(*bb, *handle, *p0, p, self.modifiers.shift);
                    let page = &mut cx.doc.pages[*page];
                    for orig in originals.iter() {
                        if let Some(a) = page.annot_mut(orig.id) {
                            *a = orig.clone();
                            a.scale(anchor, scale);
                        }
                    }
                    *changed |= (scale - Vec2::splat(1.0)).length() > 1e-4;
                    cx.doc.dirty = true;
                }
                Drag::Rotate { page, center, a0, originals, angle } => {
                    *angle = snapped_angle(*a0, (p - *center).angle(), self.modifiers.shift);
                    let page = &mut cx.doc.pages[*page];
                    for orig in originals.iter() {
                        if let Some(a) = page.annot_mut(orig.id) {
                            *a = orig.clone();
                            a.rotate(*center, *angle);
                        }
                    }
                    cx.doc.dirty = true;
                }
                Drag::None => {}
            },
            Phase::Up | Phase::Cancel => {
                match std::mem::take(&mut self.drag) {
                    Drag::Move { moved, .. } => {
                        if !moved {
                            cx.history.discard_last();
                        }
                    }
                    Drag::Scale { changed, .. } => {
                        if !changed {
                            cx.history.discard_last();
                        }
                    }
                    Drag::Rotate { page, angle, originals, .. } => {
                        if angle.abs() < 1e-4 {
                            for orig in originals {
                                if let Some(a) = cx.doc.pages[page].annot_mut(orig.id) {
                                    *a = orig;
                                }
                            }
                            cx.history.discard_last();
                        }
                    }
                    Drag::Lasso { page, points } => {
                        if points.len() >= 3 {
                            let ids: Vec<_> = cx.doc.pages[page]
                                .annotations
                                .iter()
                                .filter(|a| crate::model::polygon_contains(&points, a.bbox().center()))
                                .map(|a| a.id)
                                .collect();
                            cx.selection.set(page, ids);
                        }
                    }
                    Drag::None => {}
                }
            }
            Phase::Hover => {}
        }
    }

    /// Paint the lasso in progress.
    pub fn paint(&self, pc: &PaintCtx) {
        if let Drag::Lasso { page, points } = &self.drag {
            let xf = pc.view.xform(*page);
            let pts: Vec<Pos2> = points.iter().map(|p| xf.to_screen(*p)).collect();
            if pts.len() >= 2 {
                pc.painter.add(egui::Shape::closed_line(pts, Stroke::new(1.2, paint::SELECTION_COLOR)));
            }
        }
        // The angle while rotating.
        if let Drag::Rotate { page, center, angle, .. } = &self.drag {
            let at = pc.view.xform(*page).to_screen(*center);
            let text = format!("{:.0}°", angle.to_degrees());
            let galley = pc.painter.layout_no_wrap(text, egui::FontId::proportional(13.0), egui::Color32::WHITE);
            let r = Rect::from_center_size(at, galley.size()).expand2(Vec2::new(6.0, 3.0));
            pc.painter.rect_filled(r, 4.0, paint::SELECTION_COLOR);
            pc.painter.galley(r.min + Vec2::new(6.0, 3.0), galley, egui::Color32::WHITE);
        }
    }

    /// Mouse cursor to show when hovering `screen` with the select tool.
    pub fn hover_cursor(&self, doc: &Document, sel: &crate::app::Selection, view: &crate::canvas::view::Viewport, screen: Pos2) -> egui::CursorIcon {
        if sel.is_empty() {
            return egui::CursorIcon::Default;
        }
        match grab_at(doc, sel, view, screen) {
            Some(Grab::Rotate) => return egui::CursorIcon::Alias,
            Some(Grab::Handle(0 | 2)) => return egui::CursorIcon::ResizeNwSe,
            Some(Grab::Handle(1 | 3)) => return egui::CursorIcon::ResizeNeSw,
            Some(Grab::Handle(4 | 6)) => return egui::CursorIcon::ResizeVertical,
            Some(Grab::Handle(_)) => return egui::CursorIcon::ResizeHorizontal,
            None => {}
        }
        if let Some(bb) = selection_bbox(doc, sel) {
            let frame = view.xform(sel.page).rect_to_screen(bb).expand(4.0);
            if frame.contains(screen) {
                return egui::CursorIcon::Move;
            }
        }
        egui::CursorIcon::Default
    }
}

/// Bounding box (page space) of the selected annotations.
pub fn selection_bbox(doc: &Document, sel: &crate::app::Selection) -> Option<Rect> {
    let page = doc.pages.get(sel.page)?;
    let mut bb = Rect::NOTHING;
    for a in page.annotations.iter().filter(|a| sel.ids.contains(&a.id)) {
        bb = bb.union(a.bbox());
    }
    bb.is_positive().then_some(bb)
}
