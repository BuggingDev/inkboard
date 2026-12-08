// SPDX-License-Identifier: GPL-3.0-or-later
//! Polyline simplification (Ramer-Douglas-Peucker and variants).

use egui::Pos2;

use crate::model::{point_segment_distance, InkPoint};

pub fn rdp(points: &[Pos2], epsilon: f32) -> Vec<Pos2> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0usize, points.len() - 1)];
    while let Some((s, e)) = stack.pop() {
        let a = points[s];
        let b = points[e];
        let mut best = 0.0f32;
        let mut best_i = s;
        for i in (s + 1)..e {
            let d = point_segment_distance(points[i], a, b);
            if d > best {
                best = d;
                best_i = i;
            }
        }
        if best > epsilon && best_i > s && best_i < e {
            keep[best_i] = true;
            stack.push((s, best_i));
            stack.push((best_i, e));
        }
    }
    points
        .iter()
        .zip(keep.iter())
        .filter_map(|(p, k)| k.then_some(*p))
        .collect()
}

pub fn simplify_stroke(points: &[InkPoint], epsilon: f32) -> Vec<InkPoint> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let pts: Vec<Pos2> = points.iter().map(|p| p.p).collect();
    let keep_indices = rdp_indices(&pts, epsilon, &[]);
    let out: Vec<InkPoint> = keep_indices.iter().map(|&i| points[i]).collect();
    if out.len() < 2 {
        points.to_vec()
    } else {
        out
    }
}

/// RDP simplification that keeps the minimum and maximum pressure samples.
///
/// `looks_pressure_capable` is re-evaluated whenever the stroke is drawn,
/// exported or written to PDF. Plain RDP removes collinear samples, which can
/// also remove the only samples carrying a pressure change and make a real
/// pen stroke render as constant width. The pressure extremes are therefore
/// pinned in the simplified point set.
pub fn simplify_stroke_keeping_pressure(points: &[InkPoint], epsilon: f32) -> Vec<InkPoint> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let pts: Vec<Pos2> = points.iter().map(|p| p.p).collect();
    let mut forced = [0usize; 2];
    let mut forced_len = 0;
    if crate::pressure::looks_pressure_capable(points) {
        let mut min_i = 0usize;
        let mut max_i = 0usize;
        for (i, p) in points.iter().enumerate() {
            if p.pressure < points[min_i].pressure {
                min_i = i;
            }
            if p.pressure > points[max_i].pressure {
                max_i = i;
            }
        }
        if min_i != max_i {
            forced = [min_i, max_i];
            forced_len = 2;
        }
    }
    let keep_indices = rdp_indices(&pts, epsilon, &forced[..forced_len]);
    let out: Vec<InkPoint> = keep_indices.iter().map(|&i| points[i]).collect();
    if out.len() < 2 {
        points.to_vec()
    } else {
        out
    }
}

/// Indices kept by RDP; `forced` indices are always kept.
pub fn rdp_indices(points: &[Pos2], epsilon: f32, forced: &[usize]) -> Vec<usize> {
    if points.len() <= 2 {
        return (0..points.len()).collect();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    for &i in forced {
        if i < keep.len() {
            keep[i] = true;
        }
    }
    let mut stack = vec![(0usize, points.len() - 1)];
    while let Some((s, e)) = stack.pop() {
        let a = points[s];
        let b = points[e];
        let mut best = 0.0f32;
        let mut best_i = s;
        for i in (s + 1)..e {
            let d = point_segment_distance(points[i], a, b);
            if d > best {
                best = d;
                best_i = i;
            }
        }
        if best > epsilon && best_i > s && best_i < e {
            keep[best_i] = true;
            stack.push((s, best_i));
            stack.push((best_i, e));
        }
    }
    (0..points.len()).filter(|&i| keep[i]).collect()
}

/// Upper bound for points in one finished stroke. Beyond this the RDP epsilon
/// is raised, keeping `/InkList` and the PDF appearance stream small (the
/// analysis calls this `maximumTolerancePoints`).
pub const MAX_INK_POINTS: usize = 1500;

/// Simplify a finished stroke to at most `max_points` points.
///
/// Starts with `base_epsilon` (page units) and raises it until the point
/// count fits. Pressure extremes and sharp corners are kept (see
/// [`simplify_stroke_keeping_pressure`]). Never returns fewer than 2 points
/// for an input of 2 or more points.
pub fn simplify_adaptive(points: &[InkPoint], base_epsilon: f32, max_points: usize) -> Vec<InkPoint> {
    let mut epsilon = base_epsilon.max(0.01);
    let mut out = simplify_stroke_keeping_pressure(points, epsilon);
    while out.len() > max_points.max(2) && epsilon < 8.0 {
        epsilon *= 1.6;
        out = simplify_stroke_keeping_pressure(points, epsilon);
    }
    if out.len() < 2 { points.to_vec() } else { out }
}
