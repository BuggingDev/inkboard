// SPDX-License-Identifier: GPL-3.0-or-later
//! Stroke smoothing: sample filtering, Gaussian smoothing with corner
//! preservation.

use egui::{Pos2, Vec2};

use crate::model::InkPoint;

/// Remove points closer than `min_dist` (in page points), while always keeping
/// a changing pressure value visible.
///
/// A zero-length step is never appended: it would produce a NaN normal in the
/// outline builder (and a duplicate point in `/InkList`). If the pen moved less
/// than 0.01 pt but the pressure changed, the previous sample is updated in
/// place instead.
pub fn append_sample(points: &mut Vec<InkPoint>, p: InkPoint, min_dist: f32) {
    if let Some(last) = points.last_mut() {
        let dist = last.p.distance(p.p);
        if dist < 0.01 {
            last.pressure = p.pressure;
            return;
        }
        let far = dist >= min_dist;
        let press = (last.pressure - p.pressure).abs() >= 0.04;
        if !far && !press {
            return;
        }
    }
    points.push(p);
}

/// Drop consecutive samples closer than `min_dist`, keeping the highest
/// pressure at that spot. Removing piled-up samples keeps the Gaussian filter
/// and the outline normals stable.
pub fn dedupe_ink_points(points: &[InkPoint], min_dist: f32) -> Vec<InkPoint> {
    let mut out: Vec<InkPoint> = Vec::with_capacity(points.len());
    for &p in points {
        match out.last_mut() {
            Some(last) if last.p.distance(p.p) < min_dist => {
                last.pressure = last.pressure.max(p.pressure);
            }
            _ => out.push(p),
        }
    }
    out
}

/// Gaussian smoothing of the centreline, with sharp corners preserved.
///
/// `sigma_samples` is the kernel standard deviation in samples (0.5-1.0 is a
/// good pen default). Points within the kernel radius of a corner whose turn
/// angle is below `corner_angle_deg` are left untouched so "L" and "V" shapes
/// (and hand-written letters) stay crisp.
pub fn smooth_stroke(points: &[InkPoint], sigma_samples: f32, corner_angle_deg: f32) -> Vec<InkPoint> {
    if points.len() < 3 || sigma_samples <= 0.05 {
        return points.to_vec();
    }
    let sigma = sigma_samples.max(0.05);
    let radius = (sigma * 2.5).ceil().max(2.0) as usize;
    let denom = 2.0 * sigma * sigma;
    let weights: Vec<f32> = (0..=radius)
        .map(|i| (-((i * i) as f32) / denom).exp())
        .collect();
    let pts: Vec<Pos2> = points.iter().map(|p| p.p).collect();
    let corners = corner_indices(&pts, corner_angle_deg);
    let mut out = points.to_vec();
    for i in 1..points.len() - 1 {
        if corners
            .iter()
            .any(|&c| c.abs_diff(i) <= radius)
        {
            continue;
        }
        let lo = i.saturating_sub(radius);
        let hi = (i + radius).min(points.len() - 1);
        let mut sum = Vec2::ZERO;
        let mut w_sum = 0.0;
        for j in lo..=hi {
            let w = weights[i.abs_diff(j)];
            sum += pts[j].to_vec2() * w;
            w_sum += w;
        }
        if w_sum > 0.0 {
            out[i].p = Pos2::new(sum.x / w_sum, sum.y / w_sum);
        }
    }
    out
}

pub fn turn_angle_deg(a: Pos2, b: Pos2, c: Pos2) -> f32 {
    let v1 = a - b;
    let v2 = c - b;
    if v1.length_sq() < 1.0 || v2.length_sq() < 1.0 {
        return 180.0;
    }
    let ang = (v1.y.atan2(v1.x) - v2.y.atan2(v2.x)).abs().to_degrees();
    if ang > 180.0 { 360.0 - ang } else { ang }
}

pub fn corner_indices(points: &[Pos2], tolerance_deg: f32) -> Vec<usize> {
    let mut out = Vec::new();
    for i in 1..points.len().saturating_sub(1) {
        let ang = turn_angle_deg(points[i - 1], points[i], points[i + 1]);
        if ang < tolerance_deg {
            out.push(i);
        }
    }
    out
}

//// Live stroke stabilizer (a "One Euro" filter on the pen position).
///
/// Raw tablet positions jitter by a fraction of a pixel, and a hand shakes.
/// The filter is a low-pass whose cutoff rises with pen speed:
///
/// * slow, precise movement (small letters) → low cutoff: jitter and shake
///   are removed, and the lag *distance* stays tiny because the pen is slow;
/// * fast sweeps → high cutoff: almost no lag.
///
/// It is time based (`dt`), so it behaves the same at 133 Hz or 220 Hz
/// report rates, and speed is measured in screen pixels (`zoom`), so it
/// feels the same at every zoom level. `strength` 0.0 is pass-through,
/// 1.0 heavy smoothing.
///
/// Reference: Casiez, Roussel, Vogel, "1€ Filter: A Simple Speed-based
/// Low-pass Filter for Noisy Input in Interactive Systems", CHI 2012.
#[derive(Clone, Debug)]
pub struct Stabilizer {
    strength: f32,
    pos: Option<Pos2>,
    raw_prev: Option<Pos2>,
    /// Low-passed pen speed, screen px / s.
    speed: f32,
}

/// Cutoff of the speed estimate's own low-pass (Hz).
const SPEED_CUTOFF_HZ: f32 = 4.0;

impl Stabilizer {
    pub fn new(strength: f32) -> Self {
        Self { strength: strength.clamp(0.0, 1.0), pos: None, raw_prev: None, speed: 0.0 }
    }

    pub fn strength(&self) -> f32 {
        self.strength
    }

    pub fn reset(&mut self) {
        self.pos = None;
        self.raw_prev = None;
        self.speed = 0.0;
    }

    /// Minimum cutoff (Hz, at rest) and speed coefficient (Hz per px/s).
    fn params(&self) -> (f32, f32) {
        let s = self.strength;
        let min_cutoff = 10.0 + (2.0 - 10.0) * s;
        let beta = 0.06 + (0.015 - 0.06) * s;
        (min_cutoff, beta)
    }

    /// Feed one raw position (page space) observed `dt` seconds after the
    /// previous one; returns the stabilized position. The first call
    /// returns `raw` unchanged.
    pub fn push(&mut self, raw: Pos2, dt: f32, zoom: f32) -> Pos2 {
        let Some(prev) = self.pos else {
            self.pos = Some(raw);
            self.raw_prev = Some(raw);
            return raw;
        };
        if self.strength <= 0.001 {
            self.pos = Some(raw);
            self.raw_prev = Some(raw);
            return raw;
        }
        // Identical timestamps happen (several reports in one frame without
        // their own times); assume the tablet's nominal rate then.
        let dt = if dt.is_finite() && dt > 1e-4 { dt.min(0.05) } else { 1.0 / 220.0 };
        let zoom = zoom.max(0.01);
        let raw_prev = self.raw_prev.unwrap_or(prev);
        let inst_speed = (raw - raw_prev).length() * zoom / dt;
        self.speed += (inst_speed - self.speed) * smoothing_alpha(SPEED_CUTOFF_HZ, dt);
        let (min_cutoff, beta) = self.params();
        let cutoff = min_cutoff + beta * self.speed;
        let next = prev + (raw - prev) * smoothing_alpha(cutoff, dt);
        self.pos = Some(next);
        self.raw_prev = Some(raw);
        next
    }

    /// When the stroke ends the stabilized tip lags behind the pen. Returns
    /// the extra points (page space) that bring it to `raw`, so the stroke
    /// ends exactly where the pen lifted. May be empty.
    pub fn catch_up(&mut self, raw: Pos2) -> Vec<Pos2> {
        match self.pos {
            Some(p) if p.distance(raw) > 0.01 => {
                self.pos = Some(raw);
                self.raw_prev = Some(raw);
                // The gap is a few pixels at most; a short straight run.
                let n = 3;
                (1..=n).map(|k| p.lerp(raw, k as f32 / n as f32)).collect()
            }
            _ => Vec::new(),
        }
    }
}

/// Exponential smoothing factor of a first-order low-pass with cutoff
/// `cutoff_hz` for a step of `dt` seconds.
fn smoothing_alpha(cutoff_hz: f32, dt: f32) -> f32 {
    let tau = 1.0 / (std::f32::consts::TAU * cutoff_hz.max(1e-3));
    1.0 / (1.0 + tau / dt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_strength_passes_through() {
        let mut s = Stabilizer::new(0.0);
        for i in 0..10 {
            let p = Pos2::new(i as f32 * 3.0, (i % 2) as f32);
            assert_eq!(s.push(p, 1.0 / 220.0, 1.0), p);
        }
    }

    #[test]
    fn converges_on_a_resting_pen() {
        let mut s = Stabilizer::new(1.0);
        s.push(Pos2::ZERO, 0.0, 1.0);
        let target = Pos2::new(10.0, 0.0);
        let mut last = Pos2::ZERO;
        for _ in 0..220 {
            last = s.push(target, 1.0 / 220.0, 1.0);
        }
        assert!(last.distance(target) < 0.05, "{last:?}");
    }

    #[test]
    fn removes_jitter_on_slow_strokes() {
        let mut s = Stabilizer::new(0.5);
        let mut max_dev: f32 = 0.0;
        for i in 0..440 {
            let x = i as f32 * 0.25; // 55 px/s at 220 Hz
            let jitter = if i % 2 == 0 { 0.6 } else { -0.6 };
            let out = s.push(Pos2::new(x, jitter), 1.0 / 220.0, 1.0);
            if i > 50 {
                max_dev = max_dev.max(out.y.abs());
            }
        }
        assert!(max_dev < 0.25, "jitter left: {max_dev}");
    }

    #[test]
    fn fast_strokes_lag_little() {
        let mut s = Stabilizer::new(0.5);
        let mut out = Pos2::ZERO;
        let mut raw = Pos2::ZERO;
        for i in 0..110 {
            raw = Pos2::new(i as f32 * 10.0, 0.0); // 2200 px/s
            out = s.push(raw, 1.0 / 220.0, 1.0);
        }
        assert!(raw.x - out.x < 12.0, "lag {}", raw.x - out.x);
    }

    #[test]
    fn rate_independent() {
        // Same motion (200 px/s for 0.5 s) at 133 Hz and 220 Hz.
        let run = |hz: f32| {
            let mut s = Stabilizer::new(0.5);
            let n = (0.5 * hz) as usize;
            let mut out = Pos2::ZERO;
            let mut raw = Pos2::ZERO;
            for i in 0..=n {
                let t = i as f32 / hz;
                raw = Pos2::new(200.0 * t, 0.0);
                out = s.push(raw, 1.0 / hz, 1.0);
            }
            raw.x - out.x
        };
        let (a, b) = (run(133.0), run(220.0));
        assert!((a - b).abs() < 0.3, "lag {a} vs {b}");
    }

    #[test]
    fn catch_up_reaches_the_pen() {
        let mut s = Stabilizer::new(1.0);
        s.push(Pos2::ZERO, 0.0, 1.0);
        s.push(Pos2::new(10.0, 0.0), 0.005, 1.0);
        let pts = s.catch_up(Pos2::new(10.0, 0.0));
        assert_eq!(pts.last().copied(), Some(Pos2::new(10.0, 0.0)));
        assert!(s.catch_up(Pos2::new(10.0, 0.0)).is_empty());
    }
}
