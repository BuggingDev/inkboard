// SPDX-License-Identifier: GPL-3.0-or-later
//! Variable-width stroke outlines and on-screen stroke meshes.
//!
//! Two consumers need stroke geometry:
//!
//! * PDF appearance streams and PNG export fill a closed outline polygon with
//!   the non-zero winding rule ([`outline_polygon`]).
//! * The canvas draws strokes with egui, which only fills *convex* polygons,
//!   so it needs a triangle mesh with anti-aliased edges ([`stroke_mesh`]).
//!
//! Both are built from the same centreline frame ([`Frame`]) so what you see
//! on screen is what gets saved:
//!
//! * widths come from the shared pressure mapping
//!   (`crate::pressure::width_factor`);
//! * at smooth joints the offset uses the bisector normal scaled by the
//!   miter factor (limited to [`MITER_LIMIT`]), so the stroke keeps its
//!   width around curves;
//! * at sharp corners (turn above [`SHARP_TURN_DEG`]) the stroke is split
//!   into runs. The mesh draws every run with round caps, the outline adds a
//!   round join on the outer side; both give the same round corner;
//! * stroke ends are round caps.

use egui::{epaint::Vertex, Color32, Mesh, Pos2, Vec2};

use super::smooth::dedupe_ink_points;
use crate::model::InkPoint;

/// Turn (degrees away from straight ahead) above which a stroke is split into
/// separately capped runs, i.e. drawn with a round join.
pub const SHARP_TURN_DEG: f32 = 70.0;
/// Maximum miter scaling of the offset at smooth joints.
pub const MITER_LIMIT: f32 = 1.6;
/// Points closer than this (page units) are merged before building geometry.
const DEDUPE_DIST: f32 = 0.05;

/// How a stroke's width is derived from its points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutlineOptions {
    /// Full stroke width at pressure 1.0 (same units as the points).
    pub base_width: f32,
    /// Use per-point pressure; when false the width is constant.
    pub pressure_capable: bool,
    /// Width ratio at zero pressure (`crate::pressure::MIN_WIDTH_RATIO`).
    pub min_ratio: f32,
}

impl OutlineOptions {
    pub fn new(base_width: f32, pressure_capable: bool) -> Self {
        Self { base_width, pressure_capable, min_ratio: crate::pressure::MIN_WIDTH_RATIO }
    }

    /// Options for an ink annotation (pressure capability detected from the
    /// points).
    pub fn for_points(points: &[InkPoint], base_width: f32) -> Self {
        Self::new(base_width, crate::pressure::looks_pressure_capable(points))
    }
}

/// Half width at every point.
pub fn half_widths(points: &[InkPoint], opts: &OutlineOptions) -> Vec<f32> {
    let base = opts.base_width.max(0.1);
    points
        .iter()
        .map(|p| {
            let ratio = if opts.pressure_capable {
                crate::pressure::width_factor(p.pressure, opts.min_ratio)
            } else {
                1.0
            };
            (0.5 * base * ratio).max(0.05)
        })
        .collect()
}

/// Centreline frame shared by the mesh and the outline.
struct Frame {
    pts: Vec<Pos2>,
    hw: Vec<f32>,
    /// Unit direction of segment `i` (from point `i` to `i + 1`).
    dirs: Vec<Vec2>,
    /// Inclusive point ranges of the runs; consecutive runs share their
    /// corner point.
    runs: Vec<(usize, usize)>,
}

impl Frame {
    fn new(points: &[InkPoint], opts: &OutlineOptions) -> Self {
        let deduped = dedupe_ink_points(points, DEDUPE_DIST);
        let hw = half_widths(&deduped, opts);
        let pts: Vec<Pos2> = deduped.iter().map(|p| p.p).collect();
        let dirs: Vec<Vec2> = pts
            .windows(2)
            .map(|w| {
                let d = w[1] - w[0];
                let len = d.length();
                if len > 1e-6 { d / len } else { Vec2::X }
            })
            .collect();
        let cos_sharp = SHARP_TURN_DEG.to_radians().cos();
        let mut runs = Vec::new();
        let mut start = 0usize;
        for i in 1..pts.len().saturating_sub(1) {
            if dirs[i - 1].dot(dirs[i]) < cos_sharp {
                runs.push((start, i));
                start = i;
            }
        }
        if !pts.is_empty() {
            runs.push((start, pts.len() - 1));
        }
        Self { pts, hw, dirs, runs }
    }

    /// Left offset (normal × half width × miter factor) of point `i` within
    /// the run `[start, end]`.
    fn offset(&self, i: usize, start: usize, end: usize) -> Vec2 {
        let hw = self.hw[i];
        if end == start {
            return Vec2::new(0.0, hw);
        }
        if i == start {
            return left_normal(self.dirs[i]) * hw;
        }
        if i == end {
            return left_normal(self.dirs[i - 1]) * hw;
        }
        let d_in = self.dirs[i - 1];
        let d_out = self.dirs[i];
        let sum = d_in + d_out;
        let len = sum.length();
        if len < 1e-4 {
            return left_normal(d_out) * hw;
        }
        let tangent = sum / len;
        let cos_half = tangent.dot(d_out).max(1.0 / MITER_LIMIT);
        left_normal(tangent) * (hw / cos_half)
    }
}

/// Left normal of a unit direction (rotated by +90°).
fn left_normal(d: Vec2) -> Vec2 {
    Vec2::new(-d.y, d.x)
}

/// Closed outline polygon of the stroke (non-zero fill rule).
pub fn outline_polygon(points: &[InkPoint], opts: &OutlineOptions) -> Vec<Pos2> {
    let frame = Frame::new(points, opts);
    let pts = &frame.pts;
    let n = pts.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        let r = frame.hw[0];
        return (0..24)
            .map(|k| pts[0] + Vec2::angled(std::f32::consts::TAU * k as f32 / 24.0) * r)
            .collect();
    }
    let arc_steps = |r: f32, angle: f32| -> usize {
        // About one vertex per 0.4 page units of arc, 2..=12 per half turn.
        let per_half = (r * std::f32::consts::PI / 0.4).ceil().clamp(2.0, 12.0);
        ((per_half * angle.abs() / std::f32::consts::PI).ceil() as usize).max(1)
    };

    // Left side forward, then the end cap, the right side backwards and the
    // start cap.
    let mut left: Vec<Pos2> = Vec::with_capacity(n + 8);
    let mut right: Vec<Pos2> = Vec::with_capacity(n + 8);
    for (r, &(start, end)) in frame.runs.iter().enumerate() {
        for i in start..=end {
            let o = frame.offset(i, start, end);
            if i == start && r > 0 {
                // Corner between the previous run and this one.
                let o_prev = frame.offset(i, frame.runs[r - 1].0, frame.runs[r - 1].1);
                let d_in = frame.dirs[i - 1];
                let d_out = frame.dirs[i];
                let left_is_outer = d_out.dot(left_normal(d_in)) < 0.0;
                let c = pts[i];
                if left_is_outer {
                    push_arc(&mut left, c, o_prev, o, d_in - d_out, &arc_steps);
                    right.push(c - o_prev);
                    right.push(c - o);
                } else {
                    left.push(c + o_prev);
                    left.push(c + o);
                    push_arc(&mut right, c, -o_prev, -o, d_in - d_out, &arc_steps);
                }
                continue;
            }
            left.push(pts[i] + o);
            right.push(pts[i] - o);
        }
    }

    let mut poly = left;
    // End cap: from the left offset around the front to the right offset.
    let (last_start, last_end) = *frame.runs.last().unwrap_or(&(0, n - 1));
    let o_end = frame.offset(n - 1, last_start, last_end);
    let d_end = frame.dirs[n - 2];
    poly.pop();
    push_arc(&mut poly, pts[n - 1], o_end, -o_end, d_end, &arc_steps);
    // Right side backwards (its last point is the arc's end).
    right.pop();
    poly.extend(right.into_iter().rev());
    // Start cap: from the right offset around the back to the left offset.
    let (first_start, first_end) = frame.runs[0];
    let o_start = frame.offset(0, first_start, first_end);
    let d_start = frame.dirs[0];
    poly.pop();
    push_arc(&mut poly, pts[0], -o_start, o_start, -d_start, &arc_steps);
    // The arc ends on the polygon's first point.
    poly.pop();
    poly
}

/// Append the arc around `c` from offset `a` to offset `b` (both included),
/// turning the way whose midpoint points along `towards`.
fn push_arc(out: &mut Vec<Pos2>, c: Pos2, a: Vec2, b: Vec2, towards: Vec2, steps: &dyn Fn(f32, f32) -> usize) {
    let ra = a.length();
    let rb = b.length();
    let aa = a.y.atan2(a.x);
    let ab = b.y.atan2(b.x);
    let mut delta = ab - aa;
    while delta > std::f32::consts::PI {
        delta -= std::f32::consts::TAU;
    }
    while delta < -std::f32::consts::PI {
        delta += std::f32::consts::TAU;
    }
    // Two candidate turns: `delta` and the long way round. Pick the one whose
    // midpoint points along `towards`.
    let other = if delta >= 0.0 { delta - std::f32::consts::TAU } else { delta + std::f32::consts::TAU };
    let mid = |d: f32| Vec2::angled(aa + d * 0.5);
    let delta = if towards.length_sq() > 1e-12 && mid(other).dot(towards) > mid(delta).dot(towards) {
        other
    } else {
        delta
    };
    let n = steps(ra.max(rb), delta);
    for k in 0..=n {
        let t = k as f32 / n as f32;
        let r = ra + (rb - ra) * t;
        out.push(c + Vec2::angled(aa + delta * t) * r);
    }
}

/// Triangle mesh of the stroke for egui, in the same coordinate space as
/// `points`. The caller transforms vertices to screen space.
///
/// * Within a run every interior pixel is covered once (translucent ink has
///   no darker joints there); runs overlap only at sharp corners.
/// * Round caps; round joins at sharp corners (capped runs).
/// * `feather` (same units as the points; one physical pixel converted to
///   page units) adds an anti-aliasing fringe whose outer vertices have
///   alpha 0. Parts thinner than the fringe fade out instead of aliasing.
pub fn stroke_mesh(points: &[InkPoint], opts: &OutlineOptions, color: Color32, feather: f32) -> Mesh {
    let mut mesh = Mesh::default();
    let frame = Frame::new(points, opts);
    if frame.pts.is_empty() {
        return mesh;
    }
    let f = if feather.is_finite() && feather > 0.0 { feather } else { 0.0 };
    let transparent = Color32::TRANSPARENT;
    // Core / outer radius and core color for a half width.
    let profile = |hw: f32| -> (f32, f32, Color32) {
        let core = (hw - 0.5 * f).max(0.0);
        let outer = hw + 0.5 * f;
        let c = if f > 0.0 && 2.0 * hw < f { color.gamma_multiply((2.0 * hw / f).clamp(0.0, 1.0)) } else { color };
        (core, outer, c)
    };
    let cap_steps = |outer: f32| -> usize {
        let px = if f > 0.0 { outer / f } else { outer * 4.0 };
        (px * 1.2).ceil().clamp(3.0, 24.0) as usize
    };

    for &(start, end) in &frame.runs {
        if start == end {
            // A single point: full disc.
            let (core, outer, c) = profile(frame.hw[start]);
            let steps = cap_steps(outer) * 2;
            add_fan(&mut mesh, frame.pts[start], Vec2::X, std::f32::consts::TAU, steps, core, outer, c);
            continue;
        }
        // Strip: per point [outer left, core left, core right, outer right].
        let base = mesh.vertices.len() as u32;
        for i in start..=end {
            let o = frame.offset(i, start, end);
            let hw = frame.hw[i];
            let (core, outer, c) = profile(hw);
            let unit = o / hw.max(1e-6); // includes the miter factor
            let p = frame.pts[i];
            for (pos, col) in [
                (p + unit * outer, transparent),
                (p + unit * core, c),
                (p - unit * core, c),
                (p - unit * outer, transparent),
            ] {
                mesh.vertices.push(Vertex { pos, uv: egui::epaint::WHITE_UV, color: col });
            }
        }
        for k in 0..(end - start) as u32 {
            let a = base + 4 * k;
            let b = a + 4;
            for q in 0..3 {
                mesh.indices.extend_from_slice(&[a + q, a + q + 1, b + q + 1, a + q, b + q + 1, b + q]);
            }
        }
        // Caps: half discs behind the start and beyond the end.
        let o_start = frame.offset(start, start, end);
        let (core, outer, c) = profile(frame.hw[start]);
        add_fan(&mut mesh, frame.pts[start], -o_start, std::f32::consts::PI, cap_steps(outer), core, outer, c);
        let o_end = frame.offset(end, start, end);
        let (core, outer, c) = profile(frame.hw[end]);
        add_fan(&mut mesh, frame.pts[end], o_end, -std::f32::consts::PI, cap_steps(outer), core, outer, c);
    }
    mesh
}

/// Fan of `angle` radians around `c` starting at direction `from`: a solid
/// core of radius `core` and a fringe fading out at `outer`.
#[allow(clippy::too_many_arguments)]
fn add_fan(mesh: &mut Mesh, c: Pos2, from: Vec2, angle: f32, steps: usize, core: f32, outer: f32, color: Color32) {
    let steps = steps.max(1);
    let a0 = from.y.atan2(from.x);
    let base = mesh.vertices.len() as u32;
    let v = |pos: Pos2, color: Color32| Vertex { pos, uv: egui::epaint::WHITE_UV, color };
    mesh.vertices.push(v(c, color));
    for k in 0..=steps {
        let dir = Vec2::angled(a0 + angle * k as f32 / steps as f32);
        mesh.vertices.push(v(c + dir * core, color));
        mesh.vertices.push(v(c + dir * outer, Color32::TRANSPARENT));
    }
    for k in 0..steps as u32 {
        let r0 = base + 1 + 2 * k;
        let q0 = r0 + 1;
        let r1 = r0 + 2;
        let q1 = r0 + 3;
        if core > 0.0 {
            mesh.indices.extend_from_slice(&[base, r0, r1]);
        }
        mesh.indices.extend_from_slice(&[r0, r1, q1, r0, q1, q0]);
    }
}

/// Build a closed, variable-width outline for an ink stroke (see
/// [`outline_polygon`]).
pub fn stroke_outline(points: &[InkPoint], base_width: f32, pressure_capable: bool) -> Vec<Pos2> {
    outline_polygon(points, &OutlineOptions::new(base_width, pressure_capable))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(n: usize, step: f32) -> Vec<InkPoint> {
        (0..n).map(|i| InkPoint::new(Pos2::new(i as f32 * step, 50.0), 0.5)).collect()
    }

    /// Signed area (shoelace) and point-in-polygon with the non-zero rule.
    fn winding(poly: &[Pos2], p: Pos2) -> i32 {
        let mut w = 0;
        for i in 0..poly.len() {
            let a = poly[i];
            let b = poly[(i + 1) % poly.len()];
            let cross = (b.x - a.x) * (p.y - a.y) - (p.x - a.x) * (b.y - a.y);
            if a.y <= p.y {
                if b.y > p.y && cross > 0.0 {
                    w += 1;
                }
            } else if b.y <= p.y && cross < 0.0 {
                w -= 1;
            }
        }
        w
    }

    #[test]
    fn straight_line_mesh_is_compact_and_feathered() {
        let pts = line(30, 2.0);
        let mesh = stroke_mesh(&pts, &OutlineOptions::new(4.0, false), Color32::BLACK, 0.5);
        // 4 vertices per point plus two caps: far fewer than one fan per point.
        assert!(mesh.vertices.len() < 30 * 4 + 2 * (2 * 25 + 1) + 1, "{}", mesh.vertices.len());
        assert!(mesh.indices.iter().all(|&i| (i as usize) < mesh.vertices.len()));
        assert!(mesh.vertices.iter().any(|v| v.color == Color32::TRANSPARENT));
        let max_y = mesh.vertices.iter().map(|v| v.pos.y).fold(f32::MIN, f32::max);
        assert!((max_y - (50.0 + 2.0 + 0.25)).abs() < 1e-3, "outer fringe at hw + f/2, got {max_y}");
        assert!(mesh.vertices.iter().all(|v| v.pos.x.is_finite() && v.pos.y.is_finite()));
    }

    #[test]
    fn thin_strokes_fade_instead_of_aliasing() {
        let pts = line(5, 2.0);
        let mesh = stroke_mesh(&pts, &OutlineOptions::new(0.2, false), Color32::BLACK, 1.0);
        let max_alpha = mesh.vertices.iter().map(|v| v.color.a()).max().unwrap_or(0);
        assert!(max_alpha < 255 && max_alpha > 0, "alpha {max_alpha}");
    }

    #[test]
    fn sharp_corner_splits_runs_and_outline_covers_the_corner() {
        // A "V": down-right then up-right.
        let mut pts: Vec<InkPoint> = (0..=10).map(|i| InkPoint::new(Pos2::new(i as f32, i as f32 * 2.0), 0.5)).collect();
        pts.extend((1..=10).map(|i| InkPoint::new(Pos2::new(10.0 + i as f32, 20.0 - i as f32 * 2.0), 0.5)));
        let opts = OutlineOptions::new(3.0, false);
        let frame = Frame::new(&pts, &opts);
        assert_eq!(frame.runs.len(), 2, "{:?}", frame.runs);
        let poly = outline_polygon(&pts, &opts);
        // The tip of the V (beyond the corner point, on the outer side) is
        // covered by the round join.
        assert_ne!(winding(&poly, Pos2::new(10.0, 21.2)), 0);
        // Inside the V's opening (well away from both strokes) is empty.
        assert_eq!(winding(&poly, Pos2::new(10.0, 8.0)), 0);
        // Points along both arms are covered.
        assert_ne!(winding(&poly, Pos2::new(5.0, 10.0)), 0);
        assert_ne!(winding(&poly, Pos2::new(15.0, 10.0)), 0);
    }

    #[test]
    fn single_point_is_a_disc() {
        let pts = vec![InkPoint::new(Pos2::new(5.0, 5.0), 1.0)];
        let poly = outline_polygon(&pts, &OutlineOptions::new(4.0, false));
        assert!(poly.len() >= 12);
        assert!(poly.iter().all(|p| (p.distance(Pos2::new(5.0, 5.0)) - 2.0).abs() < 1e-3));
        let mesh = stroke_mesh(&pts, &OutlineOptions::new(4.0, false), Color32::RED, 0.5);
        assert!(!mesh.indices.is_empty());
    }

    #[test]
    fn miter_keeps_width_around_gentle_turns() {
        // 40° turn at the middle point.
        let a = Vec2::angled(0.0);
        let b = Vec2::angled(40f32.to_radians());
        let mut pts = vec![InkPoint::new(Pos2::new(0.0, 0.0), 0.5)];
        for i in 1..=5 {
            pts.push(InkPoint::new(Pos2::ZERO + a * (i as f32 * 2.0), 0.5));
        }
        let corner = pts.last().unwrap().p;
        for i in 1..=5 {
            pts.push(InkPoint::new(corner + b * (i as f32 * 2.0), 0.5));
        }
        let frame = Frame::new(&pts, &OutlineOptions::new(2.0, false));
        assert_eq!(frame.runs.len(), 1);
        let o = frame.offset(5, 0, pts.len() - 1);
        // Distance from the offset point to the incoming segment's line is
        // the half width (1.0).
        let off = o.dot(left_normal(a));
        assert!((off - 1.0).abs() < 1e-3, "{off}");
    }

    #[test]
    fn mesh_and_outline_agree_on_extent() {
        let pts: Vec<InkPoint> = (0..40)
            .map(|i| {
                let t = i as f32 / 39.0;
                InkPoint::new(Pos2::new(t * 100.0, (t * 6.0).sin() * 20.0), 0.3 + 0.7 * t)
            })
            .collect();
        let opts = OutlineOptions::new(5.0, true);
        let poly = outline_polygon(&pts, &opts);
        let mesh = stroke_mesh(&pts, &opts, Color32::BLACK, 0.0);
        let bb = |it: &mut dyn Iterator<Item = Pos2>| {
            let mut r = egui::Rect::NOTHING;
            for p in it {
                r.extend_with(p);
            }
            r
        };
        let a = bb(&mut poly.iter().copied());
        let b = bb(&mut mesh.vertices.iter().map(|v| v.pos));
        assert!((a.min - b.min).length() < 0.3 && (a.max - b.max).length() < 0.3, "{a:?} vs {b:?}");
    }
}
