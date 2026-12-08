// SPDX-License-Identifier: GPL-3.0-or-later
//! Annotations: the editable objects drawn on a page.

use std::sync::atomic::{AtomicU64, Ordering};

use egui::{Color32, Pos2, Rect, Vec2};
use serde::{Deserialize, Serialize};

use super::geom::{ellipse_outline_distance, point_segment_distance, rect_outline_distance};
use crate::i18n::tr;

pub type AnnotId = u64;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn new_id() -> AnnotId {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// An annotation read from the file that we do not edit, but still want to
/// show on screen (underlines, strike-outs, notes...). The original PDF objects
/// are left untouched when saving; this is only a display hint.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Overlay {
    /// One rectangle per text line / quad, in display page space.
    pub rects: Vec<Rect>,
    pub color: Color32,
    pub kind: OverlayKind,
    pub label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OverlayKind {
    Underline,
    StrikeOut,
    Squiggly,
    Note,
    Other,
}

impl OverlayKind {
    pub fn name(self) -> &'static str {
        match self {
            OverlayKind::Underline => tr("Altı çizili"),
            OverlayKind::StrikeOut => tr("Üstü çizili"),
            OverlayKind::Squiggly => tr("Dalgalı"),
            OverlayKind::Note => tr("Not"),
            OverlayKind::Other => tr("Açıklama"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct InkPoint {
    pub p: Pos2,
    /// 0..1
    pub pressure: f32,
}

impl InkPoint {
    pub fn new(p: Pos2, pressure: f32) -> Self {
        Self {
            p,
            pressure: pressure.clamp(0.0, 1.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unit {
    Mm,
    Cm,
    In,
    Pt,
    /// Metres and feet: for plans drawn at a scale (1:50, 1:100...).
    M,
    Ft,
}

impl Unit {
    pub fn name(self) -> &'static str {
        match self {
            Unit::Mm => "Millimetres",
            Unit::Cm => "Centimetres",
            Unit::In => "Inches",
            Unit::Pt => "Points",
            Unit::M => "Metres",
            Unit::Ft => "Feet",
        }
    }
    pub fn short(self) -> &'static str {
        match self {
            Unit::Mm => "mm",
            Unit::Cm => "cm",
            Unit::In => "in",
            Unit::Pt => "pt",
            Unit::M => "m",
            Unit::Ft => "ft",
        }
    }
    /// How many of this unit one PDF point represents by default.
    pub fn default_units_per_point(self) -> f32 {
        match self {
            Unit::Mm => 25.4 / 72.0,
            Unit::Cm => 2.54 / 72.0,
            Unit::In => 1.0 / 72.0,
            Unit::Pt => 1.0,
            Unit::M => 0.0254 / 72.0,
            Unit::Ft => 1.0 / 864.0,
        }
    }
    pub fn from_name(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "cm" => Unit::Cm,
            "in" | "inch" | "inches" => Unit::In,
            "pt" | "point" | "points" => Unit::Pt,
            "m" => Unit::M,
            "ft" => Unit::Ft,
            _ => Unit::Mm,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MeasureConfig {
    pub unit: Unit,
    pub units_per_point: f32,
}

impl Default for MeasureConfig {
    fn default() -> Self {
        Self {
            unit: Unit::Mm,
            units_per_point: Unit::Mm.default_units_per_point(),
        }
    }
}

impl MeasureConfig {
    /// Drawing scale relative to true size (1.0 = the page is printed at
    /// 1:1; 100.0 = one page millimetre is 100 real millimetres).
    pub fn ratio(&self) -> f32 {
        let r = self.units_per_point / self.unit.default_units_per_point();
        if r.is_finite() && r > 0.0 { r } else { 1.0 }
    }
    /// The same drawing scale expressed in `unit`.
    pub fn with_unit(&self, unit: Unit) -> MeasureConfig {
        MeasureConfig { unit, units_per_point: unit.default_units_per_point() * self.ratio() }
    }
    pub fn calibrated(&self) -> bool {
        (self.units_per_point - self.unit.default_units_per_point()).abs() > 1e-5
    }
    pub fn format(&self, points: f32) -> String {
        let v = points * self.units_per_point;
        if self.unit == Unit::Pt {
            format!("{v:.1} pt")
        } else {
            format!("{v:.2} {}", self.unit.short())
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    Ink {
        points: Vec<InkPoint>,
        highlighter: bool,
    },
    Rect {
        rect: Rect,
    },
    Ellipse {
        rect: Rect,
    },
    Line {
        a: Pos2,
        b: Pos2,
        start_arrow: bool,
        end_arrow: bool,
    },
    Polygon {
        points: Vec<Pos2>,
        closed: bool,
    },
    Text {
        rect: Rect,
        text: String,
        font_size: f32,
    },
    Highlight {
        rects: Vec<Rect>,
    },
    Measure {
        a: Pos2,
        b: Pos2,
        unit: Unit,
        units_per_point: f32,
    },
    /// Area measurement: a closed polygon labelled with its area.
    Area {
        points: Vec<Pos2>,
        unit: Unit,
        units_per_point: f32,
    },
    /// A picture (PNG or JPEG) stretched over `rect`.
    Image {
        rect: Rect,
        image: ImageBytes,
    },
}

/// Encoded picture bytes (PNG or JPEG), shared between copies.
#[derive(Clone)]
pub struct ImageBytes {
    pub bytes: std::sync::Arc<Vec<u8>>,
    /// Content hash (texture cache key).
    pub hash: u64,
    /// Pixel size.
    pub size: [u32; 2],
}

impl ImageBytes {
    pub fn new(bytes: Vec<u8>) -> Result<Self, String> {
        use std::hash::{Hash, Hasher};
        let reader = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format().map_err(|e| e.to_string())?;
        let (w, h) = reader.into_dimensions().map_err(|e| e.to_string())?;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hasher);
        Ok(Self { hash: hasher.finish(), size: [w, h], bytes: std::sync::Arc::new(bytes) })
    }

    /// Decoded RGBA pixels (unpremultiplied).
    pub fn decode(&self) -> Option<image::RgbaImage> {
        image::load_from_memory(&self.bytes).ok().map(|i| i.to_rgba8())
    }

    pub fn is_jpeg(&self) -> bool {
        self.bytes.starts_with(&[0xFF, 0xD8])
    }
}

impl PartialEq for ImageBytes {
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash && self.bytes.len() == other.bytes.len()
    }
}

impl std::fmt::Debug for ImageBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ImageBytes({} bytes, {}x{})", self.bytes.len(), self.size[0], self.size[1])
    }
}

impl Serialize for ImageBytes {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use std::fmt::Write;
        let mut hex = String::with_capacity(self.bytes.len() * 2);
        for b in self.bytes.iter() {
            let _ = write!(hex, "{b:02x}");
        }
        s.serialize_str(&hex)
    }
}

impl<'de> Deserialize<'de> for ImageBytes {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let hex = String::deserialize(d)?;
        let bytes: Result<Vec<u8>, _> =
            (0..hex.len() / 2).map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)).collect();
        let bytes = bytes.map_err(serde::de::Error::custom)?;
        ImageBytes::new(bytes).map_err(serde::de::Error::custom)
    }
}

/// Shoelace area of a closed polygon (page units squared).
pub fn polygon_area(points: &[Pos2]) -> f32 {
    if points.len() < 3 {
        return 0.0;
    }
    let mut a = 0.0;
    for (i, p) in points.iter().enumerate() {
        let q = points[(i + 1) % points.len()];
        a += p.x * q.y - q.x * p.y;
    }
    (a * 0.5).abs()
}

/// Centroid of a closed polygon (falls back to the vertex average).
pub fn polygon_centroid(points: &[Pos2]) -> Pos2 {
    let n = points.len().max(1) as f32;
    let avg = points.iter().fold(Vec2::ZERO, |s, p| s + p.to_vec2()) / n;
    let mut a = 0.0;
    let mut c = Vec2::ZERO;
    for (i, p) in points.iter().enumerate() {
        let q = points[(i + 1) % points.len()];
        let cross = p.x * q.y - q.x * p.y;
        a += cross;
        c += (p.to_vec2() + q.to_vec2()) * cross;
    }
    if a.abs() < 1e-3 { avg.to_pos2() } else { (c / (3.0 * a)).to_pos2() }
}

/// "12.34 cm²" for an area of `pt2` square page points.
pub fn format_area(pt2: f32, unit: Unit, units_per_point: f32) -> String {
    let v = pt2 * units_per_point * units_per_point;
    match unit {
        Unit::Pt => format!("{v:.0} pt²"),
        Unit::Mm => format!("{v:.0} mm²"),
        _ => format!("{v:.2} {}²", unit.short()),
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    pub id: AnnotId,
    pub kind: Kind,
    pub color: Color32,
    pub width: f32,
    pub opacity: f32,
    /// Object number in the source PDF, if this annotation was loaded from it.
    pub source: Option<(u32, u16)>,
    pub nm: Option<String>,
}

impl Annotation {
    pub fn new(kind: Kind, color: Color32, width: f32, opacity: f32) -> Self {
        Self {
            id: new_id(),
            kind,
            color,
            width: width.max(0.1),
            opacity: opacity.clamp(0.02, 1.0),
            source: None,
            nm: None,
        }
    }

    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            Kind::Ink { highlighter: true, .. } => "Highlighter",
            Kind::Ink { .. } => "Ink",
            Kind::Rect { .. } => "Rectangle",
            Kind::Ellipse { .. } => "Ellipse",
            Kind::Line { .. } => "Line",
            Kind::Polygon { .. } => "Polygon",
            Kind::Text { .. } => "Text",
            Kind::Highlight { .. } => "Highlight",
            Kind::Measure { .. } => "Measurement",
            Kind::Area { .. } => "Area",
            Kind::Image { .. } => "Image",
        }
    }

    pub fn is_highlighter(&self) -> bool {
        matches!(
            self.kind,
            Kind::Ink {
                highlighter: true,
                ..
            } | Kind::Highlight { .. }
        )
    }

    pub fn paint_color(&self) -> Color32 {
        Color32::from_rgba_unmultiplied(
            self.color.r(),
            self.color.g(),
            self.color.b(),
            (self.opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
        )
    }

    pub fn bbox(&self) -> Rect {
        let b = match &self.kind {
            Kind::Ink { points, .. } => {
                if points.is_empty() {
                    Rect::from_center_size(Pos2::ZERO, Vec2::splat(1.0))
                } else {
                    let mut r = Rect::NOTHING;
                    for pt in points {
                        r.extend_with(pt.p);
                    }
                    // Include the rendered half-width (plus antialiasing
                    // margin) so the PDF BBox does not clip the outline and
                    // hit-testing matches what the user sees.
                    r.expand(self.width.max(0.1) * 0.5 + 1.0)
                }
            }
            Kind::Rect { rect } | Kind::Ellipse { rect } | Kind::Text { rect, .. } => *rect,
            Kind::Line {
                a,
                b,
                start_arrow,
                end_arrow,
            } => {
                let mut r = Rect::from_two_pos(*a, *b);
                if *start_arrow || *end_arrow {
                    r = r.expand(12.0);
                }
                r
            }
            Kind::Polygon { points, .. } | Kind::Area { points, .. } => {
                let mut r = Rect::NOTHING;
                for p in points {
                    r.extend_with(*p);
                }
                r
            }
            Kind::Highlight { rects } => {
                let mut r = Rect::NOTHING;
                for q in rects {
                    r = r.union(*q);
                }
                r
            }
            Kind::Measure { a, b, .. } => Rect::from_two_pos(*a, *b).expand(10.0),
            // Pictures have no stroke: their box is exact.
            Kind::Image { rect, .. } => return *rect,
        };
        if b == Rect::NOTHING || !b.is_finite() {
            Rect::from_center_size(Pos2::ZERO, Vec2::splat(1.0))
        } else {
            b.expand(self.width * 0.55 + 1.0)
        }
    }

    pub fn translate(&mut self, d: Vec2) {
        match &mut self.kind {
            Kind::Ink { points, .. } => {
                for pt in points {
                    pt.p += d;
                }
            }
            Kind::Rect { rect } | Kind::Ellipse { rect } | Kind::Text { rect, .. } => {
                *rect = rect.translate(d);
            }
            Kind::Line { a, b, .. } => {
                *a += d;
                *b += d;
            }
            Kind::Polygon { points, .. } | Kind::Area { points, .. } => {
                for p in points {
                    *p += d;
                }
            }
            Kind::Highlight { rects } => {
                for r in rects {
                    *r = r.translate(d);
                }
            }
            Kind::Measure { a, b, .. } => {
                *a += d;
                *b += d;
            }
            Kind::Image { rect, .. } => *rect = rect.translate(d),
        }
    }

    /// Rotate all geometry by `angle` radians (clockwise on screen, y down)
    /// around `c`. Rectangles and ellipses become closed polygons (their
    /// kinds are axis aligned); text boxes and text highlights only move
    /// their center (text stays upright, highlights stay on their text).
    pub fn rotate(&mut self, c: Pos2, angle: f32) {
        if angle == 0.0 {
            return;
        }
        let (sn, cs) = angle.sin_cos();
        let rot = |p: Pos2| {
            let d = p - c;
            Pos2::new(c.x + d.x * cs - d.y * sn, c.y + d.x * sn + d.y * cs)
        };
        let replaced = match &mut self.kind {
            Kind::Ink { points, .. } => {
                for pt in points {
                    pt.p = rot(pt.p);
                }
                None
            }
            Kind::Line { a, b, .. } | Kind::Measure { a, b, .. } => {
                *a = rot(*a);
                *b = rot(*b);
                None
            }
            Kind::Polygon { points, .. } | Kind::Area { points, .. } => {
                for p in points {
                    *p = rot(*p);
                }
                None
            }
            Kind::Rect { rect } => {
                let points = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()].map(rot).to_vec();
                Some(Kind::Polygon { points, closed: true })
            }
            Kind::Ellipse { rect } => {
                let (center, r) = (rect.center(), rect.size() * 0.5);
                let points = (0..72)
                    .map(|i| {
                        let t = i as f32 / 72.0 * std::f32::consts::TAU;
                        rot(center + Vec2::new(t.cos() * r.x, t.sin() * r.y))
                    })
                    .collect();
                Some(Kind::Polygon { points, closed: true })
            }
            Kind::Text { rect, .. } | Kind::Image { rect, .. } => {
                let moved = rot(rect.center()) - rect.center();
                *rect = rect.translate(moved);
                None
            }
            Kind::Highlight { .. } => None,
        };
        if let Some(kind) = replaced {
            self.kind = kind;
        }
    }

    /// Move every point through `f`, a rigid quarter-turn mapping of the
    /// page (page rotation). Rectangles stay axis aligned; text boxes keep
    /// their size and only move (text stays readable).
    pub fn map_quarter(&mut self, f: &dyn Fn(Pos2) -> Pos2) {
        let fr = |r: Rect| Rect::from_two_pos(f(r.min), f(r.max));
        match &mut self.kind {
            Kind::Ink { points, .. } => {
                for pt in points {
                    pt.p = f(pt.p);
                }
            }
            Kind::Rect { rect } | Kind::Ellipse { rect } => *rect = fr(*rect),
            Kind::Text { rect, .. } | Kind::Image { rect, .. } => *rect = Rect::from_center_size(f(rect.center()), rect.size()),
            Kind::Line { a, b, .. } | Kind::Measure { a, b, .. } => {
                *a = f(*a);
                *b = f(*b);
            }
            Kind::Polygon { points, .. } | Kind::Area { points, .. } => {
                for p in points {
                    *p = f(*p);
                }
            }
            Kind::Highlight { rects } => {
                for r in rects {
                    *r = fr(*r);
                }
            }
        }
    }

    /// Scale all geometry around `anchor`.
    pub fn scale(&mut self, anchor: Pos2, s: Vec2) {
        let sp = |p: Pos2| Pos2::new(anchor.x + (p.x - anchor.x) * s.x, anchor.y + (p.y - anchor.y) * s.y);
        match &mut self.kind {
            Kind::Ink { points, .. } => {
                for pt in points {
                    pt.p = sp(pt.p);
                }
            }
            Kind::Rect { rect } | Kind::Ellipse { rect } | Kind::Text { rect, .. } => {
                let a = sp(rect.min);
                let b = sp(rect.max);
                *rect = Rect::from_min_max(
                    Pos2::new(a.x.min(b.x), a.y.min(b.y)),
                    Pos2::new(a.x.max(b.x), a.y.max(b.y)),
                );
                if let Kind::Text { font_size, .. } = &mut self.kind {
                    *font_size = (*font_size * (s.x.abs() + s.y.abs()) * 0.5).clamp(2.0, 300.0);
                }
            }
            Kind::Line { a, b, .. } => {
                *a = sp(*a);
                *b = sp(*b);
            }
            Kind::Polygon { points, .. } | Kind::Area { points, .. } => {
                for p in points {
                    *p = sp(*p);
                }
            }
            Kind::Highlight { rects } => {
                for r in rects {
                    let a = sp(r.min);
                    let b = sp(r.max);
                    *r = Rect::from_min_max(
                        Pos2::new(a.x.min(b.x), a.y.min(b.y)),
                        Pos2::new(a.x.max(b.x), a.y.max(b.y)),
                    );
                }
            }
            Kind::Measure { a, b, .. } => {
                *a = sp(*a);
                *b = sp(*b);
            }
            Kind::Image { rect, .. } => {
                let (a, b) = (sp(rect.min), sp(rect.max));
                *rect = Rect::from_two_pos(a, b);
            }
        }
        self.width = (self.width * (s.x.abs() + s.y.abs()) * 0.5).clamp(0.1, 200.0);
    }

    pub fn measured_label(&self) -> Option<String> {
        if let Kind::Area { points, unit, units_per_point } = &self.kind {
            return Some(format_area(polygon_area(points), *unit, *units_per_point));
        }
        if let Kind::Measure {
            a,
            b,
            unit,
            units_per_point,
        } = &self.kind
        {
            let dist = a.distance(*b);
            let v = dist * units_per_point;
            let text = if *unit == Unit::Pt {
                format!("{v:.1} pt")
            } else if *unit == Unit::Cm {
                format!("{v:.3} cm")
            } else {
                format!("{v:.2} {}", unit.short())
            };
            Some(text)
        } else {
            None
        }
    }

    pub fn text(&self) -> Option<&str> {
        match &self.kind {
            Kind::Text { text, .. } => Some(text),
            _ => None,
        }
    }

    /// Turkish, user-facing name of the annotation type.
    pub fn label_tr(&self) -> &'static str {
        match self.kind {
            Kind::Ink { highlighter: true, .. } => tr("Fosforlu kalem"),
            Kind::Ink { .. } => tr("Kalem"),
            Kind::Rect { .. } => tr("Dikdörtgen"),
            Kind::Ellipse { .. } => tr("Elips"),
            Kind::Line { start_arrow: false, end_arrow: false, .. } => tr("Çizgi"),
            Kind::Line { .. } => tr("Ok"),
            Kind::Polygon { .. } => tr("Çokgen"),
            Kind::Text { .. } => tr("Metin"),
            Kind::Highlight { .. } => tr("Vurgu"),
            Kind::Measure { .. } => tr("Ölçü"),
            Kind::Area { .. } => tr("Alan"),
            Kind::Image { .. } => tr("Görsel"),
        }
    }

    /// Cheap content fingerprint used as a cache key for tessellated
    /// geometry. It changes whenever the geometry, width or color changes
    /// (it samples the first, middle and last points plus the point count,
    /// so in-place edits of a single interior point are the only blind spot;
    /// every editing operation in InkBoard changes one of the sampled values).
    pub fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.id.hash(&mut h);
        self.width.to_bits().hash(&mut h);
        self.opacity.to_bits().hash(&mut h);
        self.color.to_array().hash(&mut h);
        let hash_pos = |p: Pos2, h: &mut std::collections::hash_map::DefaultHasher| {
            p.x.to_bits().hash(h);
            p.y.to_bits().hash(h);
        };
        match &self.kind {
            Kind::Ink { points, highlighter } => {
                0u8.hash(&mut h);
                highlighter.hash(&mut h);
                points.len().hash(&mut h);
                for i in [0, points.len() / 3, points.len() / 2, (points.len() * 2) / 3, points.len().saturating_sub(1)] {
                    if let Some(pt) = points.get(i) {
                        hash_pos(pt.p, &mut h);
                        pt.pressure.to_bits().hash(&mut h);
                    }
                }
            }
            Kind::Rect { rect } | Kind::Ellipse { rect } => {
                1u8.hash(&mut h);
                hash_pos(rect.min, &mut h);
                hash_pos(rect.max, &mut h);
            }
            Kind::Line { a, b, start_arrow, end_arrow } => {
                2u8.hash(&mut h);
                hash_pos(*a, &mut h);
                hash_pos(*b, &mut h);
                start_arrow.hash(&mut h);
                end_arrow.hash(&mut h);
            }
            Kind::Polygon { points, closed } => {
                3u8.hash(&mut h);
                closed.hash(&mut h);
                points.len().hash(&mut h);
                for p in points {
                    hash_pos(*p, &mut h);
                }
            }
            Kind::Image { rect, image } => {
                10u8.hash(&mut h);
                image.hash.hash(&mut h);
                hash_pos(rect.min, &mut h);
                hash_pos(rect.max, &mut h);
            }
            Kind::Area { points, unit, units_per_point } => {
                9u8.hash(&mut h);
                unit.short().hash(&mut h);
                units_per_point.to_bits().hash(&mut h);
                points.len().hash(&mut h);
                for p in points {
                    hash_pos(*p, &mut h);
                }
            }
            Kind::Text { rect, text, font_size } => {
                4u8.hash(&mut h);
                hash_pos(rect.min, &mut h);
                hash_pos(rect.max, &mut h);
                text.hash(&mut h);
                font_size.to_bits().hash(&mut h);
            }
            Kind::Highlight { rects } => {
                5u8.hash(&mut h);
                for r in rects {
                    hash_pos(r.min, &mut h);
                    hash_pos(r.max, &mut h);
                }
            }
            Kind::Measure { a, b, unit, units_per_point } => {
                6u8.hash(&mut h);
                hash_pos(*a, &mut h);
                hash_pos(*b, &mut h);
                (*unit as u8).hash(&mut h);
                units_per_point.to_bits().hash(&mut h);
            }
        }
        h.finish()
    }
}

fn dist_to_annotation_outline(ann: &Annotation, p: Pos2) -> f32 {
    match &ann.kind {
        Kind::Ink { points, .. } => {
            if points.len() == 1 {
                p.distance(points[0].p)
            } else {
                points
                    .windows(2)
                    .map(|w| point_segment_distance(p, w[0].p, w[1].p))
                    .fold(f32::INFINITY, f32::min)
            }
        }
        Kind::Rect { rect } => rect_outline_distance(p, *rect),
        Kind::Ellipse { rect } => ellipse_outline_distance(p, *rect),
        Kind::Line { a, b, .. } | Kind::Measure { a, b, .. } => point_segment_distance(p, *a, *b),
        Kind::Polygon { points, closed } => {
            if points.len() < 2 {
                0.0
            } else {
                let mut d = f32::INFINITY;
                for w in points.windows(2) {
                    d = d.min(point_segment_distance(p, w[0], w[1]));
                }
                if *closed {
                    d = d.min(point_segment_distance(p, *points.last().unwrap(), points[0]));
                }
                d
            }
        }
        Kind::Area { points, .. } => {
            let mut d = f32::INFINITY;
            for (i, a) in points.iter().enumerate() {
                d = d.min(point_segment_distance(p, *a, points[(i + 1) % points.len()]));
            }
            d
        }
        Kind::Image { rect, .. } => {
            if rect.contains(p) { 0.0 } else { rect.distance_to_pos(p) }
        }
        Kind::Text { .. } | Kind::Highlight { .. } => 0.0,
    }
}

pub fn annotation_hit(ann: &Annotation, p: Pos2, tolerance: f32) -> bool {
    let bb = ann.bbox().expand(tolerance);
    if !bb.contains(p) {
        return false;
    }
    match &ann.kind {
        Kind::Text { .. } | Kind::Highlight { .. } => true,
        Kind::Rect { .. } | Kind::Ellipse { .. } => {
            // Selecting the interior is more forgiving.
            true
        }
        _ => {
            let d = dist_to_annotation_outline(ann, p);
            d <= ann.width * 0.5 + tolerance + 3.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measurement_format() {
        let m = MeasureConfig::default();
        let s = m.format(72.0);
        assert!(s.contains("25.4"), "{s}");
    }
}
