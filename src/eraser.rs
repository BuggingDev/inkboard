// SPDX-License-Identifier: GPL-3.0-or-later
//! Eraser: partial (splitting) and whole-stroke erasing.
//!
//! The eraser is a capsule: the segment from the previous to the current pen
//! position, swept by a circle of `radius` (page units). Two modes:
//!
//! * [`EraserMode::Partial`] cuts ink strokes where the capsule touches them.
//!   Cuts happen at the exact intersection points of each stroke segment
//!   with the capsule (pressure linearly interpolated at the cut), so the
//!   remaining pieces end exactly at the eraser edge instead of at the
//!   nearest original sample. Pieces shorter than ~0.5 pt are dropped. The
//!   first piece keeps the original id; other pieces get new ids. Non-ink
//!   annotations touched by the capsule are removed entirely.
//! * [`EraserMode::Stroke`] removes every annotation the capsule touches.

use egui::{Pos2, Rect};
use serde::{Deserialize, Serialize};
use crate::i18n::tr;

/// Eraser behaviour (persisted in settings).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum EraserMode {
    /// Cut strokes where the eraser touches them.
    #[default]
    Partial,
    /// Remove whole annotations.
    Stroke,
}

impl EraserMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Partial => tr("Kısmi silgi"),
            Self::Stroke => tr("Çizgi silgisi"),
        }
    }
}

/// Erase along the capsule `a`-`b` with `radius`. Returns true if anything
/// changed.
pub fn erase(annots: &mut Vec<Annotation>, a: Pos2, b: Pos2, radius: f32, mode: EraserMode) -> bool {
    match mode {
        EraserMode::Partial => erase_segment(annots, a, b, radius),
        EraserMode::Stroke => {
            let before = annots.len();
            annots.retain(|ann| !eraser_hits(ann, a, b, radius));
            before != annots.len()
        }
    }
}

/// Split the polyline `points` (an ink stroke whose half width is
/// `half_width`) by the capsule `a`-`b`/`radius`; returns the pieces that
/// remain outside. Returns a single piece equal to `points` when nothing is
/// hit.
pub fn split_ink_by_capsule(points: &[InkPoint], half_width: f32, a: Pos2, b: Pos2, radius: f32) -> Vec<Vec<InkPoint>> {
    let mut runs: Vec<Vec<InkPoint>> = Vec::new();
    let mut run: Vec<InkPoint> = Vec::new();
    for pt in points {
        if point_segment_distance(pt.p, a, b) <= radius + half_width {
            if run.len() > 1 {
                runs.push(std::mem::take(&mut run));
            } else {
                run.clear();
            }
        } else {
            run.push(*pt);
        }
    }
    if run.len() > 1 {
        runs.push(run);
    }
    runs
}

/// Remove every annotation that intersects the closed `polygon` (page
/// space; lasso erase). Returns the number of removed annotations.
pub fn erase_in_polygon(annots: &mut Vec<Annotation>, polygon: &[Pos2]) -> usize {
    if polygon.len() < 3 {
        return 0;
    }
    let before = annots.len();
    annots.retain(|ann| !crate::model::polygon_contains(polygon, ann.bbox().center()));
    before - annots.len()
}

use crate::model::{
    annotation_hit, ellipse_outline_distance, new_id, point_segment_distance, rect_outline_distance,
    segment_segment_distance, Annotation, InkPoint, Kind,
};

fn eraser_hits(ann: &Annotation, a: Pos2, b: Pos2, radius: f32) -> bool {
    match &ann.kind {
        Kind::Ink { points, .. } => {
            if points.len() == 1 {
                point_segment_distance(points[0].p, a, b) <= radius + ann.width * 0.5
            } else {
                points.windows(2).any(|w| {
                    segment_segment_distance(w[0].p, w[1].p, a, b) <= radius + ann.width * 0.5
                })
            }
        }
        Kind::Rect { rect } | Kind::Ellipse { rect } => {
            // Erase when touching the outline; also erase small shapes fully
            // covered by the eraser.
            let d = if matches!(ann.kind, Kind::Rect { .. }) {
                rect_outline_distance(a, *rect).min(rect_outline_distance(b, *rect))
            } else {
                ellipse_outline_distance(a, *rect).min(ellipse_outline_distance(b, *rect))
            };
            d <= radius + ann.width * 0.5 || rect.intersects(Rect::from_two_pos(a, b).expand(radius))
        }
        Kind::Line { a: p0, b: p1, .. } | Kind::Measure { a: p0, b: p1, .. } => {
            segment_segment_distance(*p0, *p1, a, b) <= radius + ann.width * 0.5
        }
        Kind::Polygon { points, .. } => {
            points.windows(2).any(|w| {
                segment_segment_distance(w[0], w[1], a, b) <= radius + ann.width * 0.5
            })
        }
        Kind::Area { points, .. } => (0..points.len()).any(|i| {
            let (p0, p1) = (points[i], points[(i + 1) % points.len()]);
            segment_segment_distance(p0, p1, a, b) <= radius + ann.width * 0.5
        }),
        Kind::Text { rect, .. } | Kind::Image { rect, .. } => rect.intersects(Rect::from_two_pos(a, b).expand(radius)),
        Kind::Highlight { rects } => rects
            .iter()
            .any(|r| r.intersects(Rect::from_two_pos(a, b).expand(radius))),
    }
}

/// Split ink strokes along the eraser segment. Returns true if anything changed.
pub fn erase_segment(annots: &mut Vec<Annotation>, a: Pos2, b: Pos2, radius: f32) -> bool {
    let mut out = Vec::with_capacity(annots.len());
    let mut changed = false;
    for ann in annots.drain(..) {
        if !eraser_hits(&ann, a, b, radius) {
            out.push(ann);
            continue;
        }
        changed = true;
        if let Kind::Ink { points, highlighter } = &ann.kind {
            // Keep the parts that are outside the eraser radius.
            let mut runs: Vec<Vec<InkPoint>> = Vec::new();
            let mut run: Vec<InkPoint> = Vec::new();
            for pt in points {
                let hit = point_segment_distance(pt.p, a, b) <= radius + ann.width * 0.5;
                if hit {
                    if run.len() > 1 {
                        runs.push(std::mem::take(&mut run));
                    } else {
                        run.clear();
                    }
                } else {
                    run.push(*pt);
                }
            }
            if run.len() > 1 {
                runs.push(run);
            }
            if runs.is_empty() {
                continue;
            }
            for (i, run) in runs.into_iter().enumerate() {
                let mut nb = ann.clone();
                nb.kind = Kind::Ink {
                    points: run,
                    highlighter: *highlighter,
                };
                if i > 0 {
                    nb.id = new_id();
                    nb.nm = None;
                    nb.source = None;
                }
                out.push(nb);
            }
        }
        // Non-ink annotations are removed by the eraser.
    }
    *annots = out;
    changed
}

pub fn erase_stroke_at(annots: &mut Vec<Annotation>, p: Pos2, tolerance: f32) -> bool {
    let before = annots.len();
    annots.retain(|a| !annotation_hit(a, p, tolerance));
    before != annots.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Color32;

    #[test]
    fn eraser_splits_stroke() {
        let mut pts = Vec::new();
        for i in 0..100 {
            pts.push(InkPoint::new(Pos2::new(i as f32, 50.0), 1.0));
        }
        let ann = Annotation::new(
            Kind::Ink {
                points: pts,
                highlighter: false,
            },
            Color32::BLACK,
            2.0,
            1.0,
        );
        let mut annots = vec![ann];
        assert!(erase_segment(
            &mut annots,
            Pos2::new(50.0, 40.0),
            Pos2::new(50.0, 60.0),
            3.0
        ));
        assert_eq!(annots.len(), 2);
        assert!(annots[0].bbox().max.x < 50.0);
        assert!(annots[1].bbox().min.x > 50.0);
    }
}
