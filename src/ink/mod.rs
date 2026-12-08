// SPDX-License-Identifier: GPL-3.0-or-later
//! Ink pipeline: from raw pen samples to a finished stroke.
//!
//! ```text
//! pen samples ──> StrokeBuilder::push ──> live points (stabilized) ──> canvas
//!                                  └─────> StrokeBuilder::finish ──> InkPoints
//!                                           (smooth, simplify, taper)    └─> Annotation
//! ```
//!
//! Positions are in page space (PDF points, display orientation). Pressure
//! values are already shaped by the pressure curve (0..1).

pub mod outline;
pub mod simplify;
pub mod smooth;

use egui::{Pos2, Rect};

use crate::model::InkPoint;
pub use outline::{stroke_mesh, OutlineOptions};
pub use simplify::MAX_INK_POINTS;
pub use smooth::Stabilizer;

/// One raw pen sample in page space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawSample {
    pub pos: Pos2,
    /// Shaped pressure 0..1 (1.0 for devices without pressure).
    pub pressure: f32,
    /// Seconds (monotonic, e.g. egui's `input.time`).
    pub t: f64,
}

/// Parameters of one stroke.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrokeParams {
    /// Stroke width in page units.
    pub width: f32,
    /// Stabilizer strength 0..1 (`Settings::smoothing`).
    pub smoothing: f32,
    /// Screen pixels per page unit at the time of drawing. Thresholds that
    /// must feel the same at every zoom level (minimum sample distance,
    /// simplification tolerance) are defined in screen pixels and divided
    /// by this.
    pub zoom: f32,
    /// Highlighter strokes: constant width, no pressure taper.
    pub highlighter: bool,
    /// The device reports real pressure (pen); mouse strokes keep a constant
    /// width (unless `freehand`).
    pub pressure: bool,
    /// Board brush, like Excalidraw's (perfect-freehand): without real
    /// pressure the width follows the speed (slow is thick, fast is thin).
    pub freehand: bool,
}

impl Default for StrokeParams {
    fn default() -> Self {
        Self { width: 2.0, smoothing: 0.5, zoom: 1.0, highlighter: false, pressure: true, freehand: false }
    }
}

/// perfect-freehand's simulated pressure (used by Excalidraw for mouse
/// strokes): `prev` moves towards `1 - speed` at a rate that grows with the
/// speed. `dist` is the distance moved in one 60 Hz frame, `size` the
/// brush size, both in page units.
pub fn simulated_pressure(prev: f32, dist: f32, size: f32) -> f32 {
    const RATE: f32 = 0.275;
    let sp = (dist / size.max(1e-3)).min(1.0);
    let rp = (1.0 - sp).min(1.0);
    (prev + (rp - prev) * (sp * RATE)).clamp(0.0, 1.0)
}

/// Accumulates one live stroke.
///
/// * `push` dedupes samples closer than ~0.75 screen px (pressure changes are
///   still recorded, see `smooth::append_sample`), runs the stabilizer and
///   appends to the live point list.
/// * `points` is what the canvas draws while the pen is down.
/// * `finish` returns the final stroke: catch-up to the last raw position,
///   Gaussian smoothing with corner preservation, pressure-preserving RDP
///   (tolerance ~0.35 screen px, at most [`MAX_INK_POINTS`] points), and a
///   short pressure taper at the end of pen strokes so they do not end in
///   a blunt blob.
#[derive(Clone, Debug)]
pub struct StrokeBuilder {
    params: StrokeParams,
    raw: Vec<RawSample>,
    points: Vec<InkPoint>,
    stabilizer: Stabilizer,
    /// Simulated pressure state (`freehand` without a pressure device).
    sim: f32,
}

impl StrokeBuilder {
    pub fn new(params: StrokeParams) -> Self {
        Self { params, raw: Vec::new(), points: Vec::new(), stabilizer: Stabilizer::new(params.smoothing), sim: 0.5 }
    }

    pub fn params(&self) -> &StrokeParams {
        &self.params
    }

    pub fn push(&mut self, s: RawSample) {
        let last = self.raw.last().copied();
        let dt = last.map(|l| (s.t - l.t) as f32).unwrap_or(0.0);
        self.raw.push(s);
        let pos = self.stabilizer.push(s.pos, dt, self.params.zoom);
        let pressure = if self.params.highlighter {
            1.0
        } else if self.params.pressure {
            s.pressure
        } else if self.params.freehand {
            // Distance per 60 Hz frame, so the result does not depend on
            // the device's report rate.
            if let Some(l) = last {
                let per_frame = (1.0 / 60.0) / dt.max(0.001);
                let dist = s.pos.distance(l.pos) * per_frame;
                let size = (self.params.width * 3.0).max(4.0);
                // Small steps between many samples: apply the 60 Hz rule
                // proportionally to the time that passed.
                let frames = (dt * 60.0).clamp(0.05, 4.0);
                let target = simulated_pressure(self.sim, dist, size);
                self.sim += (target - self.sim) * frames.min(1.0);
            }
            // Never quite zero: fast strokes stay visible.
            0.3 + 0.7 * self.sim
        } else {
            1.0
        };
        let min_dist = 0.75 / self.params.zoom.max(0.01);
        smooth::append_sample(&mut self.points, InkPoint::new(pos, pressure), min_dist);
    }

    /// Live (stabilized) points.
    pub fn points(&self) -> &[InkPoint] {
        &self.points
    }

    pub fn raw(&self) -> &[RawSample] {
        &self.raw
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    pub fn last_pos(&self) -> Option<Pos2> {
        self.points.last().map(|p| p.p)
    }

    pub fn bbox(&self) -> Rect {
        let mut r = Rect::NOTHING;
        for p in &self.points {
            r.extend_with(p.p);
        }
        r
    }

    /// Finish the stroke and return its final points (never empty if any
    /// sample was pushed).
    pub fn finish(mut self) -> Vec<InkPoint> {
        if let Some(last) = self.raw.last().copied() {
            let pressure = self.points.last().map(|p| p.pressure).unwrap_or(last.pressure);
            for p in self.stabilizer.catch_up(last.pos) {
                smooth::append_sample(&mut self.points, InkPoint::new(p, pressure), 0.01);
            }
        }
        finalize(&self.points, &self.params)
    }
}

/// Final processing of a stroke's points (see [`StrokeBuilder::finish`]).
pub fn finalize(points: &[InkPoint], params: &StrokeParams) -> Vec<InkPoint> {
    let zoom = params.zoom.max(0.01);
    let cleaned = smooth::dedupe_ink_points(points, 0.05 / zoom);
    let smoothed = smooth::smooth_stroke(&cleaned, 0.8, 120.0);
    let out = simplify::simplify_adaptive(&smoothed, 0.35 / zoom, MAX_INK_POINTS);
    if out.len() < 2 { smoothed } else { out }
}

/// Finalization with default parameters (zoom 1, pen).
pub fn finalize_stroke(points: &[InkPoint]) -> Vec<InkPoint> {
    finalize(points, &StrokeParams::default())
}

#[cfg(test)]
mod tests {
    use super::outline::stroke_outline;
    use super::smooth::append_sample;
    use super::*;

    /// Board brush with a mouse: slow parts are thicker than fast parts,
    /// whatever the report rate.
    #[test]
    fn freehand_mouse_width_follows_speed() {
        for rate in [125.0, 1000.0] {
            let params = StrokeParams { width: 3.0, pressure: false, freehand: true, smoothing: 0.0, ..Default::default() };
            let mut b = StrokeBuilder::new(params);
            let mut t = 0.0;
            let mut x = 0.0;
            let mut slow_end = 0.0;
            for i in 0..(rate as usize) {
                // First half second slow (30 pt/s), then fast (1500 pt/s).
                let speed = if t < 0.5 { 30.0 } else { 1500.0 };
                t += 1.0 / rate;
                x += speed / rate;
                b.push(RawSample { pos: Pos2::new(x as f32, 0.0), pressure: 1.0, t });
                if i == rate as usize / 2 - 1 {
                    slow_end = b.points().last().unwrap().pressure;
                }
            }
            let fast_end = b.points().last().unwrap().pressure;
            assert!(slow_end > 0.75 && fast_end < 0.45, "rate {rate}: slow {slow_end} fast {fast_end}");
            assert!(crate::pressure::looks_pressure_capable(b.points()));
        }
    }

    #[test]
    fn append_sample_updates_pressure_without_duplicating_the_point() {
        let mut pts = vec![InkPoint::new(Pos2::new(10.0, 10.0), 0.4)];
        append_sample(&mut pts, InkPoint::new(Pos2::new(10.001, 10.0), 0.9), 0.8);
        assert_eq!(pts.len(), 1);
        assert!((pts[0].pressure - 0.9).abs() < 1e-6);
    }

    #[test]
    fn outline_is_closed_and_tracks_pressure_width() {
        let pts: Vec<InkPoint> = (0..20)
            .map(|i| {
                let t = i as f32 / 19.0;
                InkPoint::new(Pos2::new(t * 190.0, 100.0), 0.1 + 0.9 * t)
            })
            .collect();
        assert!(crate::pressure::looks_pressure_capable(&pts));
        let poly = stroke_outline(&pts, 4.0, true);
        assert!(poly.len() > pts.len() * 2);
        assert!(poly.iter().all(|p| p.x.is_finite() && p.y.is_finite()));
        assert!(poly[0].y < poly[19].y, "start {:?} end {:?}", poly[0], poly[19]);
    }

    #[test]
    fn constant_width_outline_has_parallel_edges() {
        let pts: Vec<InkPoint> = (0..20).map(|i| InkPoint::new(Pos2::new(i as f32 * 10.0, 100.0), 0.5)).collect();
        let poly = stroke_outline(&pts, 4.0, false);
        let edge: Vec<f32> = poly[..20].iter().map(|p| p.y).collect();
        assert!(edge.iter().all(|y| (y - 102.0).abs() < 1e-3), "{edge:?}");
    }

    #[test]
    fn finalize_keeps_pressure_variation_on_a_straight_stroke() {
        let pts: Vec<InkPoint> = (0..40)
            .map(|i| {
                let t = i as f32 / 39.0;
                let pressure = 0.2 + 0.8 * (1.0 - (2.0 * t - 1.0).abs());
                InkPoint::new(Pos2::new(100.0 + t * 120.0, 100.0), pressure)
            })
            .collect();
        let out = finalize_stroke(&pts);
        assert!(crate::pressure::looks_pressure_capable(&out));
        let max = out.iter().map(|p| p.pressure).fold(f32::MIN, f32::max);
        let min = out.iter().map(|p| p.pressure).fold(f32::MAX, f32::min);
        assert!(max - min > 0.5, "pressure range collapsed: {min}..{max}");
        for w in out.windows(2) {
            assert!(w[0].p.distance(w[1].p) > 0.01, "duplicate point survived");
        }
    }

    #[test]
    fn builder_produces_points() {
        let mut b = StrokeBuilder::new(StrokeParams::default());
        for i in 0..50 {
            b.push(RawSample { pos: Pos2::new(i as f32 * 2.0, 10.0), pressure: 0.5, t: i as f64 / 220.0 });
        }
        assert!(b.len() > 10);
        let out = b.finish();
        assert!(out.len() >= 2);
        assert!((out.last().unwrap().p.x - 98.0).abs() < 1.0);
    }
}
