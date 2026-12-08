// SPDX-License-Identifier: GPL-3.0-or-later
//! Smart ink: turn hand-drawn strokes into clean shapes.
//!
//! Interaction model ("hold to shape"):
//!
//! 1. The user draws a stroke and keeps the pen still at the end.
//! 2. [`HoldDetector`] fires after `hold_ms` (default 600 ms) if the pen has
//!    not moved more than `hold_delta_px` screen pixels (default 4 px).
//! 3. The canvas calls [`recognize`]; on success the live stroke is replaced
//!    by the clean shape immediately (while the pen is still down).
//! 4. Moving the pen further adjusts the shape with [`adjust`] (a line's end
//!    follows the pen, rectangles/ellipses scale from the fixed corner /
//!    center), until pen-up commits it.
//!
//! Highlighter strokes use [`straighten`] instead: a nearly straight
//! highlighter stroke becomes a perfectly straight one (snapped to
//! horizontal when close), which is what you want when marking text lines.

use egui::{Pos2, Rect, Vec2};

use crate::ink::simplify::rdp;
use crate::model::{point_segment_distance, InkPoint, Kind};
use crate::i18n::tr;

/// Options for [`recognize`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RecognizeOptions {
    /// Smallest shape diagonal (page units) that is considered at all.
    pub min_size: f32,
    /// Allow triangles / general polygons (otherwise only line, rectangle,
    /// ellipse).
    pub allow_polygons: bool,
    /// Snap line angles to multiples of 15° and nearly axis-aligned
    /// rectangles to exact axis alignment.
    pub snap: bool,
    /// Screen pixels per page unit while drawing. Recognition thresholds
    /// are in screen pixels, so a shape drawn at 300 % zoom is judged like
    /// the same shape drawn at 100 %.
    pub zoom: f32,
}

impl Default for RecognizeOptions {
    fn default() -> Self {
        Self { min_size: 12.0, allow_polygons: true, snap: true, zoom: 1.0 }
    }
}

/// A recognized shape.
#[derive(Clone, Debug, PartialEq)]
pub struct Recognized {
    pub kind: Kind,
    /// Turkish name for the status bar ("çizgi", "kare", "elips", ...).
    pub name: &'static str,
    /// 0..1, higher is more certain.
    pub confidence: f32,
}

/// Recognize a shape from a stroke's points (page space).
pub fn recognize(points: &[InkPoint], opts: &RecognizeOptions) -> Option<Recognized> {
    // Work in screen pixels (see `RecognizeOptions::zoom`).
    let zoom = if opts.zoom.is_finite() && opts.zoom > 0.01 { opts.zoom } else { 1.0 };
    let screen: Vec<InkPoint> = points.iter().map(|p| InkPoint { p: (p.p.to_vec2() * zoom).to_pos2(), ..*p }).collect();
    let kind = recognize_shape(&screen, 0.0)?;
    if let Kind::Polygon { .. } = &kind {
        if !opts.allow_polygons {
            return None;
        }
    }
    let bb = kind_bbox(&kind);
    if bb.width().hypot(bb.height()) < opts.min_size {
        return None;
    }
    let kind = scale_kind(kind, 1.0 / zoom);
    Some(Recognized { name: shape_name(&kind), kind, confidence: 0.8 })
}

/// Scale a recognized shape about the origin.
fn scale_kind(mut kind: Kind, s: f32) -> Kind {
    let sp = |p: &mut Pos2| *p = (p.to_vec2() * s).to_pos2();
    match &mut kind {
        Kind::Line { a, b, .. } => {
            sp(a);
            sp(b);
        }
        Kind::Rect { rect } | Kind::Ellipse { rect } => {
            *rect = Rect::from_min_max((rect.min.to_vec2() * s).to_pos2(), (rect.max.to_vec2() * s).to_pos2());
        }
        Kind::Polygon { points, .. } => points.iter_mut().for_each(sp),
        _ => {}
    }
    kind
}

/// Hand-drawn closed shapes rarely end exactly where they started: the pen
/// overshoots past the start (a circle drawn 1.2 turns, a rectangle whose
/// last side runs on) or stops a little short. Finds where the tail of the
/// stroke comes back closest to its head and returns the stroke between
/// those two points, or `None` when the stroke does not close.
fn close_loop(pts: &[Pos2], diag: f32) -> Option<Vec<Pos2>> {
    let n = pts.len();
    if n < 8 {
        return None;
    }
    let mut arc = Vec::with_capacity(n);
    let mut total = 0.0f32;
    arc.push(0.0);
    for w in pts.windows(2) {
        total += w[0].distance(w[1]);
        arc.push(total);
    }
    // A loop is much longer than its own diagonal (circle ~2.2x, square
    // ~2.8x); a straight or slightly bent stroke is not.
    if total < diag * 1.6 {
        return None;
    }
    let mut best: Option<(f32, usize, usize)> = None;
    for i in 0..n {
        if arc[i] > total * 0.25 {
            break;
        }
        for j in (i + 1..n).rev() {
            if total - arc[j] > total * 0.35 || arc[j] - arc[i] < total * 0.6 {
                break;
            }
            let d = pts[i].distance(pts[j]);
            if best.is_none_or(|(bd, _, _)| d < bd) {
                best = Some((d, i, j));
            }
        }
    }
    let (gap, i, j) = best?;
    if gap > (diag * 0.25).max(8.0) {
        return None;
    }
    // The plain ends are (nearly) as close: nothing overshoots, keep the
    // whole stroke (trimming would cut a triangle's apex).
    if pts[0].distance(pts[n - 1]) <= gap + (diag * 0.03).max(2.0) {
        return Some(pts.to_vec());
    }
    Some(pts[i..=j].to_vec())
}

/// Turkish display name of a shape.
pub fn shape_name(kind: &Kind) -> &'static str {
    match kind {
        Kind::Polygon { points, .. } => match points.len() {
            3 => tr("üçgen"),
            4 => tr("dörtgen"),
            5 => tr("beşgen"),
            6 => tr("altıgen"),
            _ => tr("çokgen"),
        },
        Kind::Rect { rect } => {
            let w = rect.width().max(1.0);
            let h = rect.height().max(1.0);
            if w.max(h) / w.min(h) < 1.15 { tr("kare") } else { tr("dikdörtgen") }
        }
        Kind::Ellipse { rect } => {
            let w = rect.width().max(1.0);
            let h = rect.height().max(1.0);
            if w.max(h) / w.min(h) < 1.15 { tr("daire") } else { tr("elips") }
        }
        Kind::Line { start_arrow: false, end_arrow: false, .. } => tr("çizgi"),
        Kind::Line { .. } => tr("ok"),
        _ => tr("şekil"),
    }
}

/// If a (highlighter) stroke is nearly straight, return the endpoints of the
/// straight segment. Strokes within ~5° of horizontal snap to exactly
/// horizontal (y = mean y). `tolerance` is the maximum deviation from the
/// chord in page units.
pub fn straighten(points: &[InkPoint], tolerance: f32) -> Option<(Pos2, Pos2)> {
    if points.len() < 2 {
        return None;
    }
    let a = points[0].p;
    let b = points[points.len() - 1].p;
    if a.distance(b) < 4.0 {
        return None;
    }
    let max_dev = points.iter().map(|p| point_segment_distance(p.p, a, b)).fold(0.0f32, f32::max);
    if max_dev > tolerance {
        return None;
    }
    let d = b - a;
    if (d.y.atan2(d.x).to_degrees().abs() % 180.0).min(180.0 - d.y.atan2(d.x).to_degrees().abs() % 180.0) < 5.0 {
        let y = points.iter().map(|p| p.p.y).sum::<f32>() / points.len() as f32;
        return Some((Pos2::new(a.x, y), Pos2::new(b.x, y)));
    }
    Some((a, b))
}

/// Adjust a recognized shape while the pen keeps moving after recognition.
///
/// `anchor` is the pen position when the shape was recognized, `to` is the
/// current pen position (page space). The shape follows the pen's
/// *displacement*, so `to == anchor` leaves it unchanged (the pen is
/// usually on the outline of a circle, not on its bounding box corner).
/// Lines: the endpoint nearest to `anchor` moves. Rectangles / ellipses: the
/// corner nearest to `anchor` moves, the opposite corner stays. Polygons:
/// uniform scale about the centroid by |to - c| / |anchor - c|.
pub fn adjust(kind: &Kind, anchor: Pos2, to: Pos2) -> Kind {
    let d = to - anchor;
    let mut k = kind.clone();
    match &mut k {
        Kind::Line { a, b, .. } => {
            if a.distance(anchor) < b.distance(anchor) { *a += d } else { *b += d }
        }
        Kind::Rect { rect } | Kind::Ellipse { rect } => {
            let corners = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()];
            let (i, _) = corners
                .iter()
                .enumerate()
                .map(|(i, c)| (i, c.distance(anchor)))
                .fold((0, f32::MAX), |acc, x| if x.1 < acc.1 { x } else { acc });
            let opposite = corners[(i + 2) % 4];
            *rect = Rect::from_two_pos(opposite, corners[i] + d);
        }
        Kind::Polygon { points, .. } => {
            if !points.is_empty() {
                let c = points.iter().fold(Vec2::ZERO, |s, p| s + p.to_vec2()) / points.len() as f32;
                let c = c.to_pos2();
                let s = to.distance(c) / anchor.distance(c).max(1.0);
                for p in points.iter_mut() {
                    *p = c + (*p - c) * s;
                }
            }
        }
        _ => {}
    }
    k
}

/// Result of [`HoldDetector::update`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldEvent {
    None,
    /// The pen has been held still long enough: recognize now. Fires once
    /// per hold; moving more than `hold_delta_px` re-arms it.
    Triggered,
}

/// How far (screen points) the pointer may drift while "holding still".
/// A hand on a mouse drifts a few points while pressing the button; a pen
/// resting on the tablet much less (and slow writing must not trigger).
pub fn hold_tolerance(mouse: bool) -> f32 {
    if mouse { 10.0 } else { 6.0 }
}

/// Detects "pen held still" during a stroke.
#[derive(Clone, Debug)]
pub struct HoldDetector {
    hold_ms: f64,
    hold_delta_px: f32,
    anchor: Option<(Pos2, f64)>,
    fired: bool,
}

impl HoldDetector {
    /// `hold_ms`: time the pen must stay still; `hold_delta_px`: allowed
    /// jitter radius in screen pixels.
    pub fn new(hold_ms: u32, hold_delta_px: f32) -> Self {
        Self { hold_ms: hold_ms as f64, hold_delta_px, anchor: None, fired: false }
    }

    pub fn reset(&mut self) {
        self.anchor = None;
        self.fired = false;
    }

    /// While the pen rests: where (screen) and how far the hold timer has
    /// run, 0..1. `None` once it fired or before the first sample.
    pub fn progress(&self, t: f64) -> Option<(Pos2, f32)> {
        match self.anchor {
            Some((a, t0)) if !self.fired => Some((a, (((t - t0) * 1000.0) / self.hold_ms.max(1.0)).clamp(0.0, 1.0) as f32)),
            _ => None,
        }
    }

    /// Feed the current pen position in *screen* pixels and the time in
    /// seconds. Call it for every sample and also once per frame while the
    /// pen is down (the pen may be perfectly still and send no samples).
    pub fn update(&mut self, pos_screen: Pos2, t: f64) -> HoldEvent {
        match self.anchor {
            Some((a, _)) if a.distance(pos_screen) > self.hold_delta_px => {
                self.anchor = Some((pos_screen, t));
                self.fired = false;
                HoldEvent::None
            }
            Some((_, t0)) => {
                if !self.fired && (t - t0) * 1000.0 >= self.hold_ms {
                    self.fired = true;
                    HoldEvent::Triggered
                } else {
                    HoldEvent::None
                }
            }
            None => {
                self.anchor = Some((pos_screen, t));
                HoldEvent::None
            }
        }
    }
}

fn kind_bbox(kind: &Kind) -> Rect {
    let mut r = Rect::NOTHING;
    match kind {
        Kind::Line { a, b, .. } => {
            r.extend_with(*a);
            r.extend_with(*b);
        }
        Kind::Rect { rect } | Kind::Ellipse { rect } => r = *rect,
        Kind::Polygon { points, .. } => points.iter().for_each(|p| r.extend_with(*p)),
        _ => {}
    }
    r
}

// ---------------------------------------------------------------------------
// Recognizer
// ---------------------------------------------------------------------------

fn polygon_area(points: &[Pos2]) -> f32 {
    if points.len() < 3 {
        return 0.0;
    }
    let mut a = 0.0;
    for i in 0..points.len() {
        let p = points[i];
        let q = points[(i + 1) % points.len()];
        a += p.x * q.y - q.x * p.y;
    }
    a * 0.5
}

fn line_length(points: &[Pos2]) -> f32 {
    points.windows(2).map(|w| w[0].distance(w[1])).sum()
}

fn straightness(points: &[Pos2]) -> f32 {
    if points.len() < 2 {
        return 1.0;
    }
    let a = points[0];
    let b = *points.last().unwrap();
    let len = a.distance(b);
    if len < 1.0 {
        return 0.0;
    }
    let max_dev = points
        .iter()
        .map(|p| point_segment_distance(*p, a, b))
        .fold(0.0f32, f32::max);
    (1.0 - max_dev / len).clamp(0.0, 1.0)
}

fn turn_angle_deg(a: Pos2, b: Pos2, c: Pos2) -> f32 {
    let v1 = a - b;
    let v2 = c - b;
    if v1.length_sq() < 1.0 || v2.length_sq() < 1.0 {
        return 180.0;
    }
    let ang = (v1.y.atan2(v1.x) - v2.y.atan2(v2.x)).abs().to_degrees();
    if ang > 180.0 { 360.0 - ang } else { ang }
}

fn corner_indices(points: &[Pos2], tolerance_deg: f32) -> Vec<usize> {
    let mut out = Vec::new();
    for i in 1..points.len().saturating_sub(1) {
        let ang = turn_angle_deg(points[i - 1], points[i], points[i + 1]);
        if ang < tolerance_deg {
            out.push(i);
        }
    }
    out
}

fn dedupe_close(points: &[Pos2], min_dist: f32) -> Vec<Pos2> {
    let mut out: Vec<Pos2> = Vec::new();
    for &p in points {
        if out.last().map(|q| q.distance(p) < min_dist).unwrap_or(false) { continue; }
        out.push(p);
    }
    if out.len() > 2 {
        let first = out[0];
        if out.last().map(|q| q.distance(first) < min_dist).unwrap_or(false) {
            out.pop();
        }
    }
    out
}

/// Turn a finished pen stroke into a geometric shape when it clearly is one.
/// Classic recognizer used by [`recognize`].
pub fn recognize_shape(points: &[InkPoint], _width: f32) -> Option<Kind> {
    if points.len() < 6 {
        return None;
    }
    let bbox_of = |pts: &[Pos2]| {
        let mut r = Rect::NOTHING;
        for p in pts {
            r.extend_with(*p);
        }
        r
    };
    let raw: Vec<Pos2> = points.iter().map(|p| p.p).collect();
    let raw_box = bbox_of(&raw);
    let raw_diag = raw_box.width().hypot(raw_box.height());
    if raw_diag < 20.0 {
        return None;
    }
    // A closed shape comes back near its start (overshoot trimmed, see
    // `close_loop`). The tolerance is relative to the shape size: a short
    // straight dash must not be mistaken for a loop.
    let Some(pts) = close_loop(&raw, raw_diag) else {
        // Line
        if straightness(&raw) > 0.965 {
            return Some(Kind::Line {
                a: raw[0],
                b: *raw.last().unwrap(),
                start_arrow: false,
                end_arrow: false,
            });
        }
        return None;
    };
    let bbox = bbox_of(&pts);
    let diag = bbox.width().hypot(bbox.height());
    if diag < 20.0 {
        return None;
    }
    let total = line_length(&pts);
    // A back-and-forth scribble or a figure eight encloses (almost) no area.
    if polygon_area(&pts).abs() < bbox.area() * 0.15 {
        return None;
    }
    // A closed shape must be drawn with roughly its own perimeter, not as a
    // tiny wiggle. (A straight open stroke has total == diag and is handled
    // by the branch above.)
    if total < diag * 0.9 {
        return None;
    }

    // Simplify with RDP. Try a couple of epsilons for robustness.
    let mut simp = rdp(&pts, (diag * 0.04).max(2.5));
    simp = dedupe_close(&simp, (diag * 0.04).max(3.0));
    if simp.len() < 3 {
        simp = rdp(&pts, (diag * 0.025).max(1.5));
        simp = dedupe_close(&simp, (diag * 0.03).max(2.0));
    }

    // Corner detection for a closed shape. Drop the duplicated closing
    // sample and evaluate every vertex cyclically, including the first one
    // (a rectangle's start corner sits at both ends of the point list).
    let mut poly = simp.clone();
    if poly.len() > 3 && poly[0].distance(*poly.last().unwrap()) < 1.0 {
        poly.pop();
    }
    // Collect corner candidates as (point, angle). A hand wobble on a side can
    // create a weak "corner" (angle ~105-118°) that would turn a rectangle into
    // a pentagon; keep the angle so we can prefer the strongest corners.
    let mut corner_cands: Vec<(Pos2, f32)> = Vec::new();
    if poly.len() >= 3 {
        let n = poly.len();
        for i in 0..n {
            let prev = poly[(i + n - 1) % n];
            let cur = poly[i];
            let next = poly[(i + 1) % n];
            let ang = turn_angle_deg(prev, cur, next);
            if ang < 120.0 {
                corner_cands.push((cur, ang));
            }
        }
    }
    // Spatially dedupe candidates: when two detections are the same real corner
    // (common near the start/end of a hand-drawn shape), keep the sharper one.
    let mut corner_cands_dedup: Vec<(Pos2, f32)> = Vec::new();
    let corner_min_dist = (diag * 0.08).max(5.0);
    for (p, ang) in &corner_cands {
        if let Some(existing) = corner_cands_dedup
            .iter_mut()
            .find(|(q, _)| q.distance(*p) < corner_min_dist)
        {
            if *ang < existing.1 {
                *existing = (*p, *ang);
            }
        } else {
            corner_cands_dedup.push((*p, *ang));
        }
    }
    // Also drop wrap-around duplicate (first ~ last) keeping the sharper one.
    if corner_cands_dedup.len() > 2 {
        let n = corner_cands_dedup.len();
        if corner_cands_dedup[0].0.distance(corner_cands_dedup[n - 1].0) < corner_min_dist {
            if corner_cands_dedup[n - 1].1 < corner_cands_dedup[0].1 {
                corner_cands_dedup[0] = corner_cands_dedup[n - 1];
            }
            corner_cands_dedup.pop();
        }
    }
    // Prefer the strongest (sharpest) corners. This prevents a single side
    // wobble from promoting a rectangle/quadrilateral to a pentagon.
    corner_cands_dedup.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let corner_pts_all: Vec<Pos2> = corner_cands_dedup.iter().map(|(p, _)| *p).collect();
    let pick_strongest = |n: usize| -> Vec<Pos2> {
        let mut pts: Vec<Pos2> = corner_pts_all.iter().take(n).copied().collect();
        // Restore drawing order (by proximity to original poly order) so the
        // polygon is not scrambled.
        let mut ordered: Vec<Pos2> = Vec::with_capacity(pts.len());
        let mut used = vec![false; pts.len()];
        for &pp in &poly {
            let mut best: Option<(usize, f32)> = None;
            for (i, cp) in pts.iter().enumerate() {
                if used[i] { continue; }
                let d = pp.distance(*cp);
                if best.map(|(_, bd)| d < bd).unwrap_or(true) {
                    best = Some((i, d));
                }
            }
            if let Some((i, d)) = best {
                if d < corner_min_dist * 1.5 {
                    ordered.push(pts[i]);
                    used[i] = true;
                    if ordered.len() == pts.len() { break; }
                }
            }
        }
        // Append any missed (shouldn't happen) in original order.
        for (i, p) in pts.iter().enumerate() {
            if !used[i] { ordered.push(*p); }
        }
        let _ = &mut pts;
        ordered
    };
    let corner_pts: Vec<Pos2> = corner_pts_all.clone();

    // Triangle: 3 corners/vertices => proper closed triangle.
    if corner_pts_all.len() == 3 {
        return Some(Kind::Polygon {
            points: pick_strongest(3),
            closed: true,
        });
    }
    // Fallback: simplified closed polygon with 3 vertices.
    let verts = dedupe_close(&simp, (diag * 0.05).max(3.0));
    if verts.len() == 3 && corner_pts_all.len() < 3 {
        return Some(Kind::Polygon {
            points: verts,
            closed: true,
        });
    }

    fn regular_polygon(center: Pos2, radius: f32, n: usize, start_angle: f32) -> Vec<Pos2> {
        (0..n).map(|i| {
            let a = start_angle + i as f32 * std::f32::consts::TAU / n as f32;
            Pos2::new(center.x + radius * a.cos(), center.y + radius * a.sin())
        }).collect()
    }
    fn centroid(pts: &[Pos2]) -> Pos2 {
        let mut sx=0.0f32; let mut sy=0.0f32;
        for p in pts { sx+=p.x; sy+=p.y; }
        let n = pts.len().max(1) as f32;
        Pos2::new(sx/n, sy/n)
    }
    fn mean_radius(center: Pos2, pts: &[Pos2]) -> f32 {
        let mut s=0.0f32;
        for p in pts { s += center.distance(*p); }
        s / pts.len().max(1) as f32
    }
    fn angle_snap(a: f32, step: f32) -> f32 {
        (a/step).round()*step
    }
    fn normalize_poly(pts: &[Pos2], n: usize) -> Option<Vec<Pos2>> {
        if pts.len() != n { return None; }
        let c = centroid(pts);
        let r = mean_radius(c, pts);
        if r < 5.0 { return None; }
        // orient by first point
        let a0 = (pts[0].y - c.y).atan2(pts[0].x - c.x);
        // snap orientation: for 4-gon snap to 45deg, others to half-step
        let step = if n == 4 { std::f32::consts::FRAC_PI_4 } else { std::f32::consts::TAU / (n as f32 * 2.0) };
        let start = angle_snap(a0, step);
        Some(regular_polygon(c, r, n, start))
    }
    fn is_axis_aligned_rect(pts: &[Pos2], tol_deg: f32) -> bool {
        if pts.len() != 4 { return false; }
        for i in 0..4 {
            let a = pts[i];
            let b = pts[(i+1)%4];
            let c = pts[(i+2)%4];
            let ang = turn_angle_deg(a,b,c);
            if (ang - 90.0).abs() > tol_deg { return false; }
        }
        true
    }

    // Quadrilateral: distinguish square / rectangle / general quadrilateral clearly.
    // If a side wobble created an extra weak corner (5 candidates total), try the
    // 4 strongest first so a rectangle is not promoted to a pentagon.
    let quad_pts = if corner_pts_all.len() == 4 {
        Some(pick_strongest(4))
    } else if corner_pts_all.len() == 5 {
        let weakest = corner_cands_dedup.last().map(|(_, a)| *a).unwrap_or(0.0);
        let fourth = corner_cands_dedup.get(3).map(|(_, a)| *a).unwrap_or(180.0);
        // The 5th is a wobble when it's noticeably weaker than the real corners,
        // or when it's just a borderline bend (> 105°) while we have 4 strong ones.
        let has_wobble = weakest > 105.0 && (weakest - fourth > 8.0 || fourth < 105.0);
        if has_wobble {
            Some(pick_strongest(4))
        } else {
            None
        }
    } else if verts.len() == 4 {
        let mut p = verts.clone();
        p.push(verts[0]);
        if corner_indices(&p, 120.0).len() == 4 { Some(verts.clone()) } else { None }
    } else {
        None
    };
    if let Some(qp) = quad_pts {
        // Order points around centroid to form a proper quad.
        let c = centroid(&qp);
        let mut ordered = qp.clone();
        ordered.sort_by(|a,b| {
            let aa = (a.y-c.y).atan2(a.x-c.x);
            let bb = (b.y-c.y).atan2(b.x-c.x);
            aa.partial_cmp(&bb).unwrap_or(std::cmp::Ordering::Equal)
        });

        let side = |i: usize, j: usize| ordered[i].distance(ordered[j]);
        let s0 = side(0,1); let s1 = side(1,2); let s2 = side(2,3); let s3 = side(3,0);
        let avg = (s0+s1+s2+s3) / 4.0;
        let opp_dev = ((s0-s2).abs() + (s1-s3).abs()) / (avg.max(1.0)*2.0);

        // Angles at corners
        let mut rightish = 0usize;
        let mut angs = [0.0f32;4];
        for i in 0..4 {
            let a = ordered[(i+3)%4];
            let b = ordered[i];
            let d = ordered[(i+1)%4];
            let ang = turn_angle_deg(a,b,d);
            angs[i] = ang;
            if (ang - 90.0).abs() <= 22.0 { rightish += 1; }
        }
        let avg_ang_dev = angs.iter().map(|a| (a-90.0).abs()).sum::<f32>() / 4.0;

        // Orientation: length-weighted mean of all four edge directions
        // modulo 90° (angles quadrupled so 0°, 90°, 180° agree). One wobbly
        // edge does not tilt the result.
        let (mut sx, mut sy) = (0.0f32, 0.0f32);
        for i in 0..4 {
            let e = ordered[(i + 1) % 4] - ordered[i];
            let a4 = e.y.atan2(e.x) * 4.0;
            sx += a4.cos() * e.length();
            sy += a4.sin() * e.length();
        }
        let mut ang0 = sy.atan2(sx) / 4.0; // (-45°, 45°]
        // Within 10° of the axes: exactly axis aligned.
        if ang0.abs() < 10.0f32.to_radians() {
            ang0 = 0.0;
        }
        // Width runs along `ang0`: is edge 0 along it or across it?
        let e0 = ordered[1] - ordered[0];
        let off = (e0.y.atan2(e0.x) - ang0).rem_euclid(std::f32::consts::PI);
        let along = !(std::f32::consts::FRAC_PI_4..3.0 * std::f32::consts::FRAC_PI_4).contains(&off);
        let (w, h) = if along { ((s0 + s2) * 0.5, (s1 + s3) * 0.5) } else { ((s1 + s3) * 0.5, (s0 + s2) * 0.5) };
        let (w, h) = (w.max(8.0), h.max(8.0));

        // At least three corners close to 90°: rules out rhombi and
        // trapezoids whose average angle error is still small.
        let corners_ok = rightish >= 3;
        // Square: sides within ~15 % of each other (the mean side deviation
        // alone is too lax: a 3:2 rectangle passes it).
        let is_square = corners_ok && avg_ang_dev <= 20.0 && w.max(h) / w.min(h).max(1.0) < 1.15;
        let is_rectangle = corners_ok && avg_ang_dev <= 22.0 && opp_dev < 0.22;

        if is_square || is_rectangle {
            let (rw, rh) = if is_square {
                let side_len = (w + h) * 0.5;
                (side_len, side_len)
            } else {
                (w, h)
            };
            // If axis-aligned use Rect kind for simplicity; else return rotated polygon.
            if (ang0.abs() < 0.001) || ((ang0 - std::f32::consts::FRAC_PI_2).abs() < 0.001) || ((ang0 + std::f32::consts::FRAC_PI_2).abs() < 0.001) || ((ang0 - std::f32::consts::PI).abs() < 0.001) || ((ang0 + std::f32::consts::PI).abs() < 0.001) {
                let rect = Rect::from_center_size(c, Vec2::new(rw, rh));
                return Some(Kind::Rect { rect });
            }
            // Rotated perfect rectangle/square as polygon
            let cos = ang0.cos(); let sin = ang0.sin();
            let hw = rw * 0.5; let hh = rh * 0.5;
            let local = [(-hw,-hh), (hw,-hh), (hw,hh), (-hw,hh)];
            let pts: Vec<Pos2> = local.iter().map(|(x,y)| Pos2::new(c.x + x*cos - y*sin, c.y + x*sin + y*cos)).collect();
            return Some(Kind::Polygon { points: pts, closed: true });
        }

        // General quadrilateral (dörtgen): keep clean detected corners.
        return Some(Kind::Polygon { points: ordered, closed: true });
    }

    // Pentagon / Hexagon (up to 6 as requested)
    for n in 5usize..=6 {
        let n_pts = if corner_pts.len() == n { Some(corner_pts.clone()) } else if verts.len() == n { Some(verts.clone()) } else { None };
        if let Some(np) = n_pts {
            // Produce a clean regular polygon (düzgün) based on centroid/radius/orientation.
            if let Some(reg) = normalize_poly(&np, n) {
                return Some(Kind::Polygon { points: reg, closed: true });
            }
            return Some(Kind::Polygon { points: np, closed: true });
        }
    }

    // Ellipse / circle
    let c = bbox.center();
    let rx = bbox.width() * 0.5;
    let ry = bbox.height() * 0.5;
    if rx > 2.0 && ry > 2.0 {
        let mut err = 0.0;
        let mut n = 0.0;
        for p in &pts {
            let v = ((p.x - c.x) / rx).powi(2) + ((p.y - c.y) / ry).powi(2);
            err += (v - 1.0).abs();
            n += 1.0;
        }
        let perim = line_length(&simp).max(1.0f32);
        let area = polygon_area(&simp).abs();
        let circularity = 4.0 * std::f32::consts::PI * area / ((perim * perim));
        if err / f32::max(n, 1.0f32) < 0.18 && circularity > 0.72 && bbox.width().min(bbox.height()) > diag * 0.15 {
            return Some(Kind::Ellipse { rect: bbox });
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangle_recognition() {
        let mut pts = Vec::new();
        let corners = [
            Pos2::new(100.0, 100.0),
            Pos2::new(300.0, 100.0),
            Pos2::new(300.0, 220.0),
            Pos2::new(100.0, 220.0),
            Pos2::new(100.0, 100.0),
        ];
        for w in corners.windows(2) {
            for i in 0..20 {
                let t = i as f32 / 20.0;
                pts.push(InkPoint::new(w[0].lerp(w[1], t), 1.0));
            }
        }
        pts.push(InkPoint::new(Pos2::new(100.0, 100.0), 1.0));
        let shape = recognize_shape(&pts, 2.0);
        assert!(matches!(shape, Some(Kind::Rect { .. })), "{shape:?}");
    }

    #[test]
    fn line_recognition() {
        let pts: Vec<InkPoint> = (0..50)
            .map(|i| InkPoint::new(Pos2::new(100.0 + i as f32 * 4.0, 100.0 + i as f32 * 2.0), 1.0))
            .collect();
        assert!(matches!(recognize_shape(&pts, 2.0), Some(Kind::Line { .. })));
    }

    fn ink(pts: impl IntoIterator<Item = Pos2>) -> Vec<InkPoint> {
        pts.into_iter().map(|p| InkPoint::new(p, 1.0)).collect()
    }

    fn circle(c: Pos2, r: f32, turns: f32, n: usize) -> Vec<InkPoint> {
        ink((0..=n).map(|i| {
            let a = 0.3 + i as f32 / n as f32 * turns * std::f32::consts::TAU;
            // a little wobble, like a hand
            let rr = r * (1.0 + 0.02 * (a * 5.0).sin());
            c + Vec2::new(a.cos(), a.sin()) * rr
        }))
    }

    fn polyline(corners: &[Pos2], per_side: usize) -> Vec<InkPoint> {
        let mut out = Vec::new();
        for w in corners.windows(2) {
            for i in 0..per_side {
                out.push(w[0].lerp(w[1], i as f32 / per_side as f32));
            }
        }
        out.push(*corners.last().unwrap());
        ink(out)
    }

    #[test]
    fn overshooting_and_open_circles_are_circles() {
        let c = Pos2::new(200.0, 200.0);
        for turns in [1.0, 1.12, 1.25, 0.9] {
            let shape = recognize_shape(&circle(c, 60.0, turns, 60), 0.0);
            let Some(Kind::Ellipse { rect }) = shape else { panic!("{turns}: {shape:?}") };
            assert!((rect.width() / rect.height() - 1.0).abs() < 0.1, "{turns}: {rect:?}");
            assert!((rect.center().distance(c)) < 6.0, "{turns}: {rect:?}");
        }
        // A deliberate arc stays ink.
        assert_eq!(recognize_shape(&circle(c, 60.0, 0.75, 60), 0.0), None);
    }

    #[test]
    fn rectangle_with_a_running_last_side_is_a_rectangle_not_a_square() {
        let (a, b, c, d) = (Pos2::new(100.0, 100.0), Pos2::new(250.0, 100.0), Pos2::new(250.0, 200.0), Pos2::new(100.0, 200.0));
        let shape = recognize_shape(&polyline(&[a, b, c, d, a, Pos2::new(130.0, 100.0)], 16), 0.0);
        let Some(Kind::Rect { rect }) = shape else { panic!("{shape:?}") };
        assert!((rect.width() - 150.0).abs() < 8.0 && (rect.height() - 100.0).abs() < 8.0, "{rect:?}");
        assert_eq!(shape_name(&Kind::Rect { rect }), "dikdörtgen");
    }

    #[test]
    fn rotated_rectangle_keeps_its_angle() {
        let c = Pos2::new(300.0, 300.0);
        let rot = 30.0f32.to_radians();
        let r = |x: f32, y: f32| c + Vec2::new(x * rot.cos() - y * rot.sin(), x * rot.sin() + y * rot.cos());
        let corners = [r(-80.0, -50.0), r(80.0, -50.0), r(80.0, 50.0), r(-80.0, 50.0), r(-80.0, -50.0)];
        let shape = recognize_shape(&polyline(&corners, 16), 0.0);
        let Some(Kind::Polygon { points, .. }) = shape else { panic!("{shape:?}") };
        let e = points[1] - points[0];
        let ang = e.y.atan2(e.x).to_degrees().rem_euclid(90.0);
        assert!((ang - 30.0).abs() < 4.0 || (ang - 60.0).abs() < 4.0, "{ang}");
    }

    #[test]
    fn recognition_thresholds_are_in_screen_pixels() {
        // 12 x 12 page units: too small at 100 %, a 36 px circle at 300 %.
        let small = circle(Pos2::new(50.0, 50.0), 6.0, 1.0, 60);
        assert_eq!(recognize(&small, &RecognizeOptions::default()), None);
        let rec = recognize(&small, &RecognizeOptions { zoom: 3.0, ..Default::default() }).expect("recognized");
        let Kind::Ellipse { rect } = rec.kind else { panic!("{:?}", rec.kind) };
        assert!((rect.width() - 12.0).abs() < 1.0, "{rect:?}");
    }

    #[test]
    fn adjusting_without_moving_keeps_the_shape() {
        let rect = Rect::from_center_size(Pos2::new(100.0, 100.0), Vec2::splat(120.0));
        // The pen rests on the circle's outline, far from the box corners.
        let anchor = Pos2::new(160.0, 100.0);
        for kind in [
            Kind::Ellipse { rect },
            Kind::Rect { rect },
            Kind::Line { a: Pos2::new(0.0, 0.0), b: Pos2::new(158.0, 101.0), start_arrow: false, end_arrow: false },
            Kind::Polygon { points: vec![Pos2::new(100.0, 40.0), Pos2::new(160.0, 100.0), Pos2::new(40.0, 150.0)], closed: true },
        ] {
            assert_eq!(adjust(&kind, anchor, anchor), kind);
        }
        // Moving 10 to the right grows the ellipse by 10 to the right.
        let Kind::Ellipse { rect: r } = adjust(&Kind::Ellipse { rect }, anchor, anchor + Vec2::new(10.0, 0.0)) else { panic!() };
        assert_eq!((r.width(), r.height()), (130.0, 120.0));
    }

    /// Exploration: how often hand-drawn (noisy, overshooting, open)
    /// shapes are recognized. `cargo test explore_recognition -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn explore_recognition() {
        struct Rng(u64);
        impl Rng {
            fn f(&mut self) -> f32 {
                self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                ((self.0 >> 33) as f32 / (1u64 << 31) as f32) * 2.0 - 1.0
            }
        }
        fn name(k: &Option<Kind>) -> String {
            match k {
                None => "-".into(),
                Some(k) => shape_name(k).to_string(),
            }
        }
        let mut rng = Rng(7);
        let c = Pos2::new(300.0, 300.0);
        let mut report = |label: &str, make: &mut dyn FnMut(&mut Rng) -> Vec<Pos2>| {
            let mut out = Vec::new();
            for _ in 0..12 {
                let pts: Vec<InkPoint> = make(&mut rng).into_iter().map(|p| InkPoint::new(p, 1.0)).collect();
                out.push(name(&recognize_shape(&pts, 2.0)));
            }
            println!("{label:<34} {}", out.join(" "));
        };
        for (turns, noise, n) in [(1.0, 1.5, 48), (1.12, 1.5, 48), (1.25, 1.5, 48), (0.9, 1.5, 48), (0.82, 1.5, 48), (1.0, 4.0, 48), (1.0, 1.5, 16), (1.1, 3.0, 22)] {
            report(&format!("daire r60 tur{turns} gürültü{noise} n{n}"), &mut |r: &mut Rng| {
                let a0 = r.f() * 3.0;
                let rx = 60.0 * (1.0 + 0.08 * r.f());
                let ry = 60.0 * (1.0 + 0.08 * r.f());
                (0..=n)
                    .map(|i| {
                        let a = a0 + i as f32 / n as f32 * turns * std::f32::consts::TAU;
                        c + Vec2::new(a.cos() * rx, a.sin() * ry) + Vec2::new(r.f(), r.f()) * noise
                    })
                    .collect()
            });
        }
        for (over, gap, noise, rot) in [(0.0, 0.0, 1.0, 0.0), (0.0, 0.0, 1.0, 3.0), (25.0, 0.0, 1.0, 0.0), (0.0, 20.0, 1.0, 0.0), (0.0, 0.0, 3.0, 2.0), (15.0, 0.0, 2.0, 4.0)] {
            report(&format!("dikdörtgen taşma{over} boşluk{gap} gür{noise} dön{rot}"), &mut |r: &mut Rng| {
                let w = 160.0 * (1.0 + 0.1 * r.f());
                let h = 100.0 * (1.0 + 0.1 * r.f());
                let rot = (rot * (0.5 + 0.5 * r.f().abs())).to_radians();
                let corners = [Vec2::new(-w, -h), Vec2::new(w, -h), Vec2::new(w, h), Vec2::new(-w, h), Vec2::new(-w, -h)];
                let rotv = |v: Vec2| Vec2::new(v.x * rot.cos() - v.y * rot.sin(), v.x * rot.sin() + v.y * rot.cos()) * 0.5;
                let mut pts = Vec::new();
                for (k, wv) in corners.windows(2).enumerate() {
                    let (a, mut b) = (c + rotv(wv[0]), c + rotv(wv[1]));
                    if k == 3 {
                        b = b + (b - a).normalized() * (over - gap);
                    }
                    for i in 0..12 {
                        pts.push(a.lerp(b, i as f32 / 12.0) + Vec2::new(r.f(), r.f()) * noise);
                    }
                }
                pts
            });
        }
        for (noise, over) in [(1.0, 0.0), (2.5, 0.0), (1.5, 20.0)] {
            report(&format!("üçgen gür{noise} taşma{over}"), &mut |r: &mut Rng| {
                let a = c + Vec2::new(0.0, -70.0);
                let b = c + Vec2::new(80.0 + 10.0 * r.f(), 60.0);
                let d = c + Vec2::new(-80.0, 60.0 + 8.0 * r.f());
                let end = a + (a - d).normalized() * over;
                let mut pts = Vec::new();
                for (p, q) in [(a, b), (b, d), (d, end)] {
                    for i in 0..14 {
                        pts.push(p.lerp(q, i as f32 / 14.0) + Vec2::new(r.f(), r.f()) * noise);
                    }
                }
                pts
            });
        }
        for noise in [1.0, 3.0] {
            report(&format!("çizgi gür{noise}"), &mut |r: &mut Rng| {
                let a = c + Vec2::new(-120.0, 10.0 * r.f());
                let b = c + Vec2::new(120.0, 40.0 * r.f());
                (0..30).map(|i| a.lerp(b, i as f32 / 29.0) + Vec2::new(r.f(), r.f()) * noise).collect()
            });
        }
    }
}
