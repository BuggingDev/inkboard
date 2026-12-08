// SPDX-License-Identifier: GPL-3.0-or-later
//! Page geometry and small 2D helpers.
//!
//! Annotation geometry is stored in *display page space*: page points with
//! the origin at the top-left of the page as it is shown (after applying the
//! PDF `/Rotate` entry). PDF I/O converts between display space and
//! unrotated PDF user space with [`PageGeom`].

use egui::{Pos2, Rect, Vec2};
use serde::{Deserialize, Serialize};

/// Page box and rotation, in PDF user space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PageGeom {
    pub crop_x0: f32,
    pub crop_y0: f32,
    pub crop_w: f32,
    pub crop_h: f32,
    /// Normalized to 0, 90, 180 or 270 (clockwise).
    pub rot: u16,
}

impl PageGeom {
    pub fn display_size(&self) -> Vec2 {
        if self.rot == 90 || self.rot == 270 {
            Vec2::new(self.crop_h, self.crop_w)
        } else {
            Vec2::new(self.crop_w, self.crop_h)
        }
    }

    /// Display page point -> absolute PDF user-space point.
    pub fn to_user(&self, p: Pos2) -> Pos2 {
        let (u, v) = match self.rot {
            90 => (p.y, p.x),
            180 => (self.crop_w - p.x, p.y),
            270 => (self.crop_w - p.y, self.crop_h - p.x),
            _ => (p.x, self.crop_h - p.y),
        };
        Pos2::new(u + self.crop_x0, v + self.crop_y0)
    }

    /// Absolute PDF user-space point -> display page point.
    pub fn to_display(&self, p: Pos2) -> Pos2 {
        let u = p.x - self.crop_x0;
        let v = p.y - self.crop_y0;
        match self.rot {
            90 => Pos2::new(v, u),
            180 => Pos2::new(self.crop_w - u, v),
            270 => Pos2::new(self.crop_h - v, self.crop_w - u),
            _ => Pos2::new(u, self.crop_h - v),
        }
    }

    /// Returns the appearance-stream matrix and user-space bounding box for an
    /// annotation whose display-space bounding box is `db`.
    ///
    /// The AP content is written in a local, y-down coordinate system with its
    /// origin at `db.min`. The matrix maps that frame into the user-space box
    /// (relative to its lower-left corner). The `/BBox` of the form is in
    /// form space, `[0 0 db.width db.height]`. This is correct for every page
    /// rotation: viewers map the BBox to `/Rect` and then apply `/Rotate`,
    /// which cancels the matrix rotation and leaves the annotation upright.
    pub fn ap_matrix(&self, db: Rect) -> ([f32; 6], Rect) {
        let w = db.width().max(0.1);
        let h = db.height().max(0.1);
        let (matrix, ub) = match self.rot {
            90 => (
                [0.0, 1.0, 1.0, 0.0, 0.0, 0.0],
                Rect::from_min_max(
                    Pos2::new(db.min.y, db.min.x),
                    Pos2::new(db.max.y, db.max.x),
                ),
            ),
            180 => (
                [-1.0, 0.0, 0.0, 1.0, w, 0.0],
                Rect::from_min_max(
                    Pos2::new(self.crop_w - db.max.x, db.min.y),
                    Pos2::new(self.crop_w - db.min.x, db.max.y),
                ),
            ),
            270 => (
                [0.0, -1.0, -1.0, 0.0, h, w],
                Rect::from_min_max(
                    Pos2::new(self.crop_w - db.max.y, self.crop_h - db.max.x),
                    Pos2::new(self.crop_w - db.min.y, self.crop_h - db.min.x),
                ),
            ),
            _ => (
                [1.0, 0.0, 0.0, -1.0, 0.0, h],
                Rect::from_min_max(
                    Pos2::new(db.min.x, self.crop_h - db.max.y),
                    Pos2::new(db.max.x, self.crop_h - db.min.y),
                ),
            ),
        };
        // Absolute user-space rect.
        let ub = ub.translate(Vec2::new(self.crop_x0, self.crop_y0));
        (matrix, ub)
    }

    /// Transform a display-space rect into an absolute user-space rect.
    pub fn to_user_rect(&self, r: Rect) -> Rect {
        let a = self.to_user(r.min);
        let b = self.to_user(r.max);
        Rect::from_min_max(
            Pos2::new(a.x.min(b.x), a.y.min(b.y)),
            Pos2::new(a.x.max(b.x), a.y.max(b.y)),
        )
    }
}

// ---------------------------------------------------------------------------
// Geometry helpers
// ---------------------------------------------------------------------------

pub fn point_segment_distance(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_sq();
    if len2 <= 1e-9 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

pub fn segments_intersect(a: Pos2, b: Pos2, c: Pos2, d: Pos2) -> bool {
    let cross = |p: Pos2, q: Pos2, r: Pos2| (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x);
    let d1 = cross(c, d, a);
    let d2 = cross(c, d, b);
    let d3 = cross(a, b, c);
    let d4 = cross(a, b, d);
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

pub fn segment_segment_distance(a: Pos2, b: Pos2, c: Pos2, d: Pos2) -> f32 {
    if segments_intersect(a, b, c, d) {
        0.0
    } else {
        point_segment_distance(a, c, d)
            .min(point_segment_distance(b, c, d))
            .min(point_segment_distance(c, a, b))
            .min(point_segment_distance(d, a, b))
    }
}

pub fn rect_outline_distance(p: Pos2, r: Rect) -> f32 {
    let c = [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
    ];
    (0..4)
        .map(|i| point_segment_distance(p, c[i], c[(i + 1) % 4]))
        .fold(f32::INFINITY, f32::min)
}

pub fn ellipse_outline_distance(p: Pos2, r: Rect) -> f32 {
    let c = r.center();
    let rx = (r.width() * 0.5).max(0.01);
    let ry = (r.height() * 0.5).max(0.01);
    let mut best = f32::INFINITY;
    let mut prev = Pos2::new(c.x + rx, c.y);
    for i in 1..=72 {
        let t = i as f32 / 72.0 * std::f32::consts::TAU;
        let q = Pos2::new(c.x + rx * t.cos(), c.y + ry * t.sin());
        best = best.min(point_segment_distance(p, prev, q));
        prev = q;
    }
    best
}

/// Point-in-polygon test (even-odd rule). `polygon` is implicitly closed.
pub fn polygon_contains(polygon: &[Pos2], p: Pos2) -> bool {
    let n = polygon.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (pi, pj) = (polygon[i], polygon[j]);
        if (pi.y > p.y) != (pj.y > p.y) && p.x < (pj.x - pi.x) * (p.y - pi.y) / (pj.y - pi.y) + pi.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Length of a polyline.
pub fn polyline_length(points: &[Pos2]) -> f32 {
    points.windows(2).map(|w| w[0].distance(w[1])).sum()
}

/// Bounding box of points (`Rect::NOTHING` for an empty slice).
pub fn bbox_of(points: impl IntoIterator<Item = Pos2>) -> Rect {
    let mut r = Rect::NOTHING;
    for p in points {
        r.extend_with(p);
    }
    r
}
#[cfg(test)]
mod tests {
    use super::*;

    fn geom(rot: u16) -> PageGeom {
        PageGeom {
            crop_x0: 10.0,
            crop_y0: 20.0,
            crop_w: 600.0,
            crop_h: 800.0,
            rot,
        }
    }

    #[test]
    fn display_user_round_trip() {
        for rot in [0u16, 90, 180, 270] {
            let g = geom(rot);
            for p in [
                Pos2::new(0.0, 0.0),
                Pos2::new(1.0, 2.0),
                Pos2::new(g.display_size().x, g.display_size().y),
                Pos2::new(123.4, 456.7),
            ] {
                let u = g.to_user(p);
                let back = g.to_display(u);
                assert!((back - p).length() < 1e-3, "rot {rot}: {p:?} -> {u:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn ap_matrix_maps_bbox_corners_to_user_box() {
        for rot in [0u16, 90, 180, 270] {
            let g = geom(rot);
            let db = Rect::from_min_size(Pos2::new(15.0, 25.0), Vec2::new(120.0, 80.0));
            let (m, ub) = g.ap_matrix(db);
            let apply = |x: f32, y: f32| {
                Pos2::new(
                    m[0] * x + m[2] * y + m[4] + ub.min.x,
                    m[1] * x + m[3] * y + m[5] + ub.min.y,
                )
            };
            let mapped = [
                apply(0.0, 0.0),
                apply(db.width(), 0.0),
                apply(db.width(), db.height()),
                apply(0.0, db.height()),
            ];
            let expected = [
                g.to_user(db.min),
                g.to_user(Pos2::new(db.max.x, db.min.y)),
                g.to_user(db.max),
                g.to_user(Pos2::new(db.min.x, db.max.y)),
            ];
            for (a, b) in mapped.iter().zip(expected.iter()) {
                assert!((*a - *b).length() < 1e-3, "rot {rot}: {a:?} != {b:?}");
            }
        }
    }
}
