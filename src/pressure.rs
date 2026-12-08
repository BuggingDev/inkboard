// SPDX-License-Identifier: GPL-3.0-or-later
//! Cross-platform pressure pipeline.
//!
//! 1. The platform reports a raw axis value. `PressureMapping` normalizes it
//!    to 0..1 using the device's zero / nominal / maximum points.
//! 2. The user curve applies gamma and a minimum visible width ratio.
//! 3. A single-pole asymmetric low-pass filter smooths the result: fast when
//!    the pen presses down, slow when it lifts, so a stroke does not collapse
//!    to a hairline at the end.
//! 4. Devices that do not actually report pressure (constant 0.5) are detected
//!    from the stroke's pressure variance and rendered at full width instead of
//!    pretending to be pressure sensitive.
//!
//! The same constants and helpers are used by the interactive canvas, the PNG
//! exporter and the PDF appearance stream writer, so a stroke looks the same
//! everywhere.

/// Width of a stroke at zero pressure, as a fraction of the base width.
use crate::i18n::tr;

pub const MIN_WIDTH_RATIO: f32 = 0.15;
/// Default user pressure gamma (InkPressure). >1 thins light pressure.
pub const PRESSURE_GAMMA: f32 = 1.25;
/// Attack time constant in seconds (pen pressing down).
pub const ATTACK_TAU: f32 = 0.012;
/// Release time constant in seconds (pen lifting).
pub const RELEASE_TAU: f32 = 0.030;
/// Minimum pressure spread for a stroke to count as pressure capable.
/// Matches the analysis (`LooksPressureCapable`, `eps = 1e-3`): devices that
/// do not report pressure return an exactly constant value, while a real pen
/// changes by at least one raw step.
pub const PRESSURE_EPSILON: f32 = 1e-3;
/// A stroke needs at least this many samples before the variance test is valid.
/// Two points are enough for our sparser sampling: a constant device still
/// fails, and short pen flicks keep their taper after RDP simplification.
pub const PRESSURE_MIN_SAMPLES: usize = 2;

/// Three-point normalization for a pressure axis.
///
/// `raw_zero` is "pen touching, no force"; `raw_nominal` maps to 1.0;
/// `raw_maximum` is the physical ceiling and is only used for saturation
/// diagnostics.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PressureMapping {
    #[allow(dead_code)] // exposed for diagnostics / tests
    pub raw_zero: f32,
    #[allow(dead_code)]
    pub raw_nominal: f32,
    #[allow(dead_code)]
    pub raw_maximum: f32,
}

impl Default for PressureMapping {
    fn default() -> Self {
        Self::CANONICAL
    }
}

impl PressureMapping {
    #[allow(dead_code)] // used in tests / kept for canonical device profiles
    pub const CANONICAL: Self = Self {
        raw_zero: 0.0,
        raw_nominal: 1.0,
        raw_maximum: 1.0,
    };

    /// Used by the Linux XInput2 listener (and tests) to normalize raw axes.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn new(raw_zero: f32, raw_nominal: f32, raw_maximum: f32) -> Self {
        let raw_zero = if raw_zero.is_finite() { raw_zero } else { 0.0 };
        let raw_nominal = raw_nominal.max(raw_zero + 1e-6);
        let raw_maximum = raw_maximum.max(raw_nominal);
        Self {
            raw_zero,
            raw_nominal,
            raw_maximum,
        }
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn normalize(&self, raw: f32) -> f32 {
        if !raw.is_finite() || raw <= self.raw_zero {
            return 0.0;
        }
        if raw >= self.raw_nominal {
            return 1.0;
        }
        ((raw - self.raw_zero) / (self.raw_nominal - self.raw_zero)).clamp(0.0, 1.0)
    }

    #[allow(dead_code)] // diagnostic helper from the analysis
    pub fn saturates(&self, raw: f32) -> bool {
        raw >= self.raw_maximum - 1e-6
    }
}

/// User-facing pressure shaping plus the asymmetric smoothing filter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PressureCurve {
    pub gamma: f32,
    pub min_ratio: f32,
    pub enabled: bool,
    smoothed: f32,
    initialized: bool,
}

impl Default for PressureCurve {
    fn default() -> Self {
        Self {
            gamma: PRESSURE_GAMMA,
            min_ratio: MIN_WIDTH_RATIO,
            enabled: true,
            smoothed: 1.0,
            initialized: false,
        }
    }
}

impl PressureCurve {
    #[allow(dead_code)] // API from the analysis; default is used by the pen tracker
    pub fn new(gamma: f32, min_ratio: f32) -> Self {
        Self {
            gamma: gamma.max(0.05),
            min_ratio: min_ratio.clamp(0.0, 0.95),
            ..Default::default()
        }
    }

    /// Start a new stroke. The first sample is adopted directly instead of
    /// easing up from 1.0, which would make every stroke start too thick.
    pub fn reset(&mut self) {
        self.smoothed = 1.0;
        self.initialized = false;
    }

    /// Feed a normalized (0..1) pressure and the time since the previous
    /// sample. Returns the smoothed user-space pressure (0..1).
    pub fn update(&mut self, normalized: f32, dt: f32) -> f32 {
        let p = shape(normalized, self.gamma);
        if !self.enabled {
            self.smoothed = p;
            return p;
        }
        if !self.initialized {
            self.initialized = true;
            self.smoothed = p;
            return p;
        }
        let dt = if dt.is_finite() {
            dt.clamp(0.0, 0.1)
        } else {
            0.0
        };
        let tau = if p > self.smoothed {
            ATTACK_TAU
        } else {
            RELEASE_TAU
        };
        let alpha = 1.0 - (-dt / tau.max(1e-4)).exp();
        self.smoothed += (p - self.smoothed) * alpha;
        self.smoothed.clamp(0.0, 1.0)
    }

    /// Smooth an already shaped value (used when the platform supplied a
    /// force value directly).
    #[allow(dead_code)]
    pub fn update_shaped(&mut self, pressure: f32, dt: f32) -> f32 {
        self.update(pressure.clamp(0.0, 1.0), dt)
    }

    /// Width multiplier for a pressure value shaped by this curve.
    #[allow(dead_code)]
    pub fn width_factor(&self, pressure: f32) -> f32 {
        width_factor(pressure, self.min_ratio)
    }

    #[allow(dead_code)]
    pub fn base_widened(&self, base: f32, pressure: f32) -> f32 {
        base * self.width_factor(pressure)
    }
}

/// Apply the user gamma. 1.0 is neutral.
pub fn shape(normalized: f32, gamma: f32) -> f32 {
    normalized.clamp(0.0, 1.0).powf(gamma.max(0.05))
}

/// Map a shaped pressure (0..1) to a width multiplier.
pub fn width_factor(pressure: f32, min_ratio: f32) -> f32 {
    let min_ratio = min_ratio.clamp(0.0, 1.0);
    min_ratio + (1.0 - min_ratio) * pressure.clamp(0.0, 1.0)
}

/// True when a finished stroke contains enough pressure variation to be
/// treated as pressure sensitive. A device that reports a constant value
/// (Windows uses 0.5 for pressure-less pens) fails this test, as it should.
pub fn looks_pressure_capable(points: &[crate::model::InkPoint]) -> bool {
    if points.len() < PRESSURE_MIN_SAMPLES {
        return false;
    }
    let mut min = f32::MAX;
    let mut max = f32::MIN;
    for p in points {
        min = min.min(p.pressure);
        max = max.max(p.pressure);
    }
    max - min > PRESSURE_EPSILON
}



// ---------------------------------------------------------------------------
// User-facing pressure settings
// ---------------------------------------------------------------------------

/// Pressure curve presets shown in the settings window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CurvePreset {
    /// Light touch gives a thick line quickly (for a soft hand).
    Soft,
    /// Balanced default.
    #[default]
    Normal,
    /// Needs more force for a thick line (for a heavy hand).
    Firm,
    /// Output = input.
    Linear,
    /// User-defined cubic Bezier through (0,0), `custom[0..2]`,
    /// `custom[2..4]`, (1,1) (like a tablet driver's curve editor).
    Custom,
}

impl CurvePreset {
    pub const ALL: [CurvePreset; 5] = [Self::Soft, Self::Normal, Self::Firm, Self::Linear, Self::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Self::Soft => tr("Yumuşak"),
            Self::Normal => "Normal",
            Self::Firm => tr("Sert"),
            Self::Linear => tr("Doğrusal"),
            Self::Custom => tr("Özel"),
        }
    }
}

/// Pressure settings, persisted in `Settings::pressure`.
///
/// Mapping from a device-normalized value `raw` (0..1) to the shaped
/// pressure stored in `InkPoint::pressure`:
///
/// 1. values below `min_threshold` count as 0 (hover noise / light drag),
///    values above `max_saturation` as 1 (so full width is reachable without
///    pressing as hard as the hardware allows - the XP-Pen reports 8192
///    levels and the top of the range needs a lot of force);
/// 2. the remaining range is rescaled to 0..1 and passed through the curve.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PressureSettings {
    pub preset: CurvePreset,
    /// Control points (x1, y1, x2, y2) of the custom Bezier curve, all 0..1.
    pub custom: [f32; 4],
    pub min_threshold: f32,
    pub max_saturation: f32,
}

impl Default for PressureSettings {
    fn default() -> Self {
        Self { preset: CurvePreset::Normal, custom: [0.25, 0.1, 0.75, 0.9], min_threshold: 0.02, max_saturation: 0.92 }
    }
}

impl PressureSettings {
    /// Shaped pressure (0..1) for a device-normalized `raw` value (0..1).
    /// Monotonic non-decreasing; `map(0) == 0`, `map(1) == 1`.
    pub fn map(&self, raw: f32) -> f32 {
        if !raw.is_finite() {
            return 0.0;
        }
        let lo = self.min_threshold.clamp(0.0, 0.5);
        let hi = self.max_saturation.clamp(lo + 0.05, 1.0);
        let x = ((raw - lo) / (hi - lo)).clamp(0.0, 1.0);
        let y = match self.preset {
            CurvePreset::Soft => shape(x, 0.6),
            CurvePreset::Normal => shape(x, 1.0),
            CurvePreset::Firm => shape(x, 1.7),
            CurvePreset::Linear => x,
            CurvePreset::Custom => bezier_curve(x, self.custom),
        };
        y.clamp(0.0, 1.0)
    }

    /// Points of the curve for plotting: `n` samples of (raw, shaped).
    pub fn curve_points(&self, n: usize) -> Vec<(f32, f32)> {
        let n = n.max(2);
        (0..n).map(|i| {
            let x = i as f32 / (n - 1) as f32;
            (x, self.map(x))
        }).collect()
    }
}

/// `y` of the cubic Bezier curve through (0,0), (x1,y1), (x2,y2), (1,1) at
/// abscissa `x` (`c = [x1, y1, x2, y2]`, clamped to 0..1). With control
/// points inside the unit square both coordinates are monotonic in the curve
/// parameter, so the curve is a monotonic function of `x`.
pub fn bezier_curve(x: f32, c: [f32; 4]) -> f32 {
    let x = if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.0 };
    let [x1, y1, x2, y2] = c.map(|v| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.5 });
    let bez = |t: f32, p1: f32, p2: f32| {
        let u = 1.0 - t;
        3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t
    };
    // Invert x(t) by bisection: robust where the derivative vanishes.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        if bez(mid, x1, x2) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    bez(0.5 * (lo + hi), y1, y2).clamp(0.0, 1.0)
}

/// Asymmetric low-pass filter for shaped pressure values: follows a rising
/// pressure quickly (`ATTACK_TAU`) and a falling one slowly
/// (`RELEASE_TAU`), so strokes do not collapse to a hairline when the pen
/// lifts. The first value after `reset` is adopted directly.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PressureFilter {
    value: Option<f32>,
}

impl PressureFilter {
    pub fn reset(&mut self) {
        self.value = None;
    }

    /// Feed a shaped pressure (0..1) observed `dt` seconds after the
    /// previous one; returns the filtered value.
    pub fn update(&mut self, target: f32, dt: f32) -> f32 {
        let target = if target.is_finite() { target.clamp(0.0, 1.0) } else { 0.0 };
        let Some(v) = self.value else {
            self.value = Some(target);
            return target;
        };
        let dt = if dt.is_finite() { dt.clamp(0.0, 0.1) } else { 0.0 };
        let tau = if target > v { ATTACK_TAU } else { RELEASE_TAU };
        let alpha = 1.0 - (-dt / tau.max(1e-4)).exp();
        let next = (v + (target - v) * alpha).clamp(0.0, 1.0);
        self.value = Some(next);
        next
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn custom_bezier_curve_is_monotonic_with_fixed_ends() {
        let settings = PressureSettings {
            preset: CurvePreset::Custom,
            custom: [0.9, 0.0, 0.1, 1.0],
            min_threshold: 0.0,
            max_saturation: 1.0,
        };
        assert!(settings.map(0.0).abs() < 1e-4);
        assert!((settings.map(1.0) - 1.0).abs() < 1e-4);
        let pts = settings.curve_points(101);
        assert!(pts.windows(2).all(|w| w[1].1 >= w[0].1 - 1e-5), "not monotonic");
        // Identity control points give the identity curve.
        for i in 0..=10 {
            let x = i as f32 / 10.0;
            let y = bezier_curve(x, [1.0 / 3.0, 1.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0]);
            assert!((y - x).abs() < 1e-3, "{x} -> {y}");
        }
        // Garbage control points do not produce NaN.
        assert!(bezier_curve(0.5, [f32::NAN, 2.0, -1.0, 0.5]).is_finite());
    }

    use super::*;

    #[test]
    fn mapping_clamps_below_zero_and_above_nominal() {
        let m = PressureMapping::new(0.1, 0.9, 1.0);
        assert_eq!(m.normalize(0.05), 0.0);
        assert_eq!(m.normalize(0.1), 0.0);
        assert_eq!(m.normalize(0.9), 1.0);
        assert_eq!(m.normalize(2.0), 1.0);
        assert!((m.normalize(0.5) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn mapping_rejects_degenerate_ranges() {
        let m = PressureMapping::new(0.5, 0.2, 0.1);
        assert!(m.raw_nominal > m.raw_zero);
        assert!(m.raw_maximum >= m.raw_nominal);
        assert_eq!(m.normalize(0.5), 0.0);
    }

    #[test]
    fn curve_resets_to_first_sample_not_full_width() {
        let mut c = PressureCurve::default();
        c.reset();
        let p = c.update(0.2, 0.016);
        assert!((p - 0.2f32.powf(PRESSURE_GAMMA)).abs() < 1e-5);
        assert!(p < 0.2);
    }

    #[test]
    fn curve_attacks_faster_than_it_releases() {
        let mut up = PressureCurve::default();
        up.reset();
        up.update(0.0, 0.0);
        let attack = up.update(1.0, 0.012);

        let mut down = PressureCurve::default();
        down.reset();
        down.update(1.0, 0.0);
        let release = down.update(0.0, 0.012);

        // Target movement is 1.0 in both directions; attack should get closer.
        assert!(attack > 1.0 - release);
    }

    #[test]
    fn width_factor_keeps_minimum_visible() {
        let ratio = width_factor(0.0, MIN_WIDTH_RATIO);
        assert!((ratio - MIN_WIDTH_RATIO).abs() < 1e-6);
        assert!((width_factor(1.0, MIN_WIDTH_RATIO) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn constant_pressure_is_not_capable() {
        let pts: Vec<crate::model::InkPoint> = (0..20)
            .map(|i| crate::model::InkPoint::new(egui::pos2(i as f32, 0.0), 0.5))
            .collect();
        assert!(!looks_pressure_capable(&pts));
    }

    #[test]
    fn short_variable_stroke_is_capable() {
        let pts = vec![
            crate::model::InkPoint::new(egui::pos2(0.0, 0.0), 0.2),
            crate::model::InkPoint::new(egui::pos2(1.0, 0.0), 0.8),
        ];
        assert!(looks_pressure_capable(&pts));
    }
}
