// SPDX-License-Identifier: GPL-3.0-or-later
//! Painting annotations, overlays and selection frames with egui.
//!
//! Ink strokes are drawn as triangle meshes from `ink::stroke_mesh` (egui
//! can only fill convex polygons). Tessellation is cached per annotation in
//! [`InkCache`], keyed by `(id, fingerprint, zoom bucket)`, in *page space*;
//! every frame the cached vertices are mapped to the screen with the page's
//! [`PageXform`] (a multiply-add per vertex). Entries not used for a few
//! frames are evicted.
//!
//! Highlighter ink on PDF pages is normally baked into the page texture by
//! the compositor (multiply blend); [`PaintOpts::skip_highlighters`] skips
//! them here in that case.

use std::collections::HashMap;
use std::sync::Arc;

use egui::{Align2, Color32, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};

use crate::canvas::view::PageXform;
use crate::ink::{self, OutlineOptions};
use crate::model::{AnnotId, Annotation, InkPoint, Kind, OverlayKind, Page};
use crate::settings::ToolStyle;

/// Selection accent color.
pub const SELECTION_COLOR: Color32 = Color32::from_rgb(37, 99, 235);

#[derive(Default)]
pub struct InkCache {
    meshes: HashMap<(AnnotId, u64, u32, bool), (Arc<Mesh>, u64)>,
    /// Picture textures by content hash.
    images: HashMap<u64, (Option<egui::TextureHandle>, u64)>,
    frame: u64,
}

/// Night pages: the page raster is inverted, so annotation colors invert
/// their lightness (black ink turns white) but keep their hue (a yellow
/// highlighter stays yellow, blue ink stays blue).
pub fn night_color(c: Color32) -> Color32 {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let d = max - min;
    let (h, s) = if d < 1e-6 {
        (0.0, 0.0)
    } else {
        let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6);
        let h = if max == r {
            ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        (h * 60.0, s.min(1.0))
    };
    let l = 1.0 - l;
    let c2 = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c2 * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = l - c2 * 0.5;
    let (r1, g1, b1) = match (h / 60.0) as u32 {
        0 => (c2, x, 0.0),
        1 => (x, c2, 0.0),
        2 => (0.0, c2, x),
        3 => (0.0, x, c2),
        4 => (x, 0.0, c2),
        _ => (c2, 0.0, x),
    };
    let to = |v: f32| ((v + m).clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(to(r1), to(g1), to(b1), a)
}

/// The color an annotation color is painted with under `opts`.
pub fn display_color(c: Color32, opts: &PaintOpts) -> Color32 {
    if opts.night { night_color(c) } else { c }
}

impl InkCache {
    pub fn clear(&mut self) {
        self.meshes.clear();
    }

    /// Call once per frame before painting.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
    }

    /// Call once per frame after painting: evicts entries unused for 120
    /// frames.
    pub fn end_frame(&mut self) {
        let frame = self.frame;
        self.meshes.retain(|_, (_, used)| frame - *used < 120);
        self.images.retain(|_, (_, used)| frame - *used < 600);
    }

    /// Texture of a picture (decoded once; at most 2048 px on a side).
    pub fn image_texture(&mut self, ctx: &egui::Context, image: &crate::model::ImageBytes) -> Option<egui::TextureId> {
        let frame = self.frame;
        let entry = self.images.entry(image.hash).or_insert_with(|| {
            let tex = image.decode().map(|mut rgba| {
                let (w, h) = rgba.dimensions();
                let max = w.max(h);
                if max > 2048 {
                    let k = 2048.0 / max as f32;
                    rgba = image::imageops::resize(&rgba, ((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1), image::imageops::FilterType::Triangle);
                }
                let size = [rgba.width() as usize, rgba.height() as usize];
                let img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                ctx.load_texture(format!("inkboard-image-{}", image.hash), img, egui::TextureOptions::LINEAR)
            });
            (tex, frame)
        });
        entry.1 = frame;
        entry.0.as_ref().map(|t| t.id())
    }

    /// Page-space mesh of an ink annotation; `scale` is physical pixels
    /// per page unit (zoom × pixels per point), which sets the
    /// anti-aliasing fringe and the cap resolution.
    pub fn ink_mesh(&mut self, ann: &Annotation, scale: f32, night: bool) -> Option<Arc<Mesh>> {
        let Kind::Ink { points, .. } = &ann.kind else { return None };
        let zoom = scale;
        let bucket = (zoom.max(0.01).log2() * 8.0).round() as i32 as u32;
        let key = (ann.id, ann.fingerprint(), bucket, night);
        let frame = self.frame;
        if let Some((mesh, used)) = self.meshes.get_mut(&key) {
            *used = frame;
            return Some(mesh.clone());
        }
        let opts = OutlineOptions::for_points(points, ann.width);
        let feather = 1.0 / zoom.max(0.01);
        let color = if night { night_color(ann.paint_color()) } else { ann.paint_color() };
        let mesh = Arc::new(ink::stroke_mesh(points, &opts, color, feather));
        self.meshes.insert(key, (mesh.clone(), frame));
        Some(mesh)
    }
}

/// Options for painting annotations.
#[derive(Clone, Copy, Debug, Default)]
pub struct PaintOpts {
    /// Skip highlighter ink (already composited into the page texture).
    pub skip_highlighters: bool,
    /// Night pages: the page raster is inverted (`RenderManager` night
    /// mode); annotation colors should be adapted so dark ink stays
    /// visible.
    pub night: bool,
}

/// Map a page-space mesh to the screen.
pub fn mesh_to_screen(mesh: &Mesh, xf: &PageXform) -> Mesh {
    let mut out = mesh.clone();
    for v in &mut out.vertices {
        v.pos = xf.to_screen(v.pos);
    }
    out
}

/// Paint one annotation.
pub fn annotation(painter: &Painter, cache: &mut InkCache, ann: &Annotation, xf: &PageXform, opts: &PaintOpts) {
    let color = display_color(ann.paint_color(), opts);
    let zoom = xf.zoom;
    let stroke = Stroke::new((ann.width * zoom).max(0.8), color);
    match &ann.kind {
        Kind::Ink { highlighter, .. } => {
            if *highlighter && opts.skip_highlighters {
                return;
            }
            if let Some(mesh) = cache.ink_mesh(ann, zoom * painter.pixels_per_point(), opts.night) {
                painter.add(Shape::mesh(mesh_to_screen(&mesh, xf)));
            }
        }
        Kind::Rect { rect } => {
            painter.rect_stroke(xf.rect_to_screen(*rect), 0.0, stroke, StrokeKind::Middle);
        }
        Kind::Ellipse { rect } => {
            let r = xf.rect_to_screen(*rect);
            painter.add(Shape::ellipse_stroke(r.center(), r.size() * 0.5, stroke));
        }
        Kind::Line { a, b, start_arrow, end_arrow } => {
            let (a, b) = (xf.to_screen(*a), xf.to_screen(*b));
            painter.line_segment([a, b], stroke);
            arrow_heads(painter, a, b, *start_arrow, *end_arrow, ann.width * zoom, color);
        }
        Kind::Polygon { points, closed } => {
            if points.len() >= 2 {
                let pts: Vec<Pos2> = points.iter().map(|p| xf.to_screen(*p)).collect();
                if *closed {
                    painter.add(Shape::closed_line(pts, stroke));
                } else {
                    painter.add(Shape::line(pts, stroke));
                }
            }
        }
        Kind::Image { rect, image } => {
            let r = xf.rect_to_screen(*rect);
            match cache.image_texture(painter.ctx(), image) {
                Some(tex) => {
                    let tint = Color32::from_white_alpha((ann.opacity.clamp(0.0, 1.0) * 255.0) as u8);
                    painter.image(tex, r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), tint);
                }
                None => {
                    painter.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::GRAY), egui::StrokeKind::Inside);
                }
            }
        }
        Kind::Area { points, .. } => {
            if points.len() >= 3 {
                let pts: Vec<Pos2> = points.iter().map(|p| xf.to_screen(*p)).collect();
                // Corner marks show the measured vertices.
                for p in &pts {
                    painter.circle_filled(*p, (ann.width * zoom).clamp(1.5, 4.0), color);
                }
                painter.add(Shape::closed_line(pts, stroke));
                if let Some(label) = ann.measured_label() {
                    painter.text(
                        xf.to_screen(crate::model::polygon_centroid(points)),
                        Align2::CENTER_CENTER,
                        label,
                        FontId::proportional((12.0 * zoom).clamp(9.0, 28.0)),
                        color,
                    );
                }
            }
        }
        Kind::Highlight { rects } => {
            if opts.skip_highlighters {
                return;
            }
            for r in rects {
                painter.rect_filled(xf.rect_to_screen(*r), 0.0, color);
            }
        }
        Kind::Text { rect, text, font_size } => {
            // Same wrapping and font (Ubuntu Light) as the saved glyph
            // outlines (`crate::text`); egui places a row's top one ascent
            // above its baseline.
            let font = FontId::proportional((font_size * zoom).max(1.0));
            let ascent = crate::text::metrics(*font_size).ascent;
            for (line, origin) in crate::text::box_lines(*rect, text, *font_size) {
                let top = xf.to_screen(Pos2::new(origin.x, origin.y - ascent));
                painter.text(top, Align2::LEFT_TOP, line.text, font.clone(), color);
            }
        }
        Kind::Measure { a, b, .. } => {
            let (sa, sb) = (xf.to_screen(*a), xf.to_screen(*b));
            painter.line_segment([sa, sb], stroke);
            arrow_heads(painter, sa, sb, true, true, ann.width * zoom, color);
            if let Some(label) = ann.measured_label() {
                painter.text(
                    sa.lerp(sb, 0.5) + Vec2::new(6.0, -8.0),
                    Align2::LEFT_BOTTOM,
                    label,
                    FontId::proportional((12.0 * zoom).clamp(9.0, 28.0)),
                    color,
                );
            }
        }
    }
}

/// Paint all annotations of a page, with a selection frame around the
/// selected ones.
pub fn page_annotations(
    painter: &Painter,
    cache: &mut InkCache,
    page: &Page,
    xf: &PageXform,
    opts: &PaintOpts,
    selected: &[AnnotId],
) {
    for ann in &page.annotations {
        annotation(painter, cache, ann, xf, opts);
    }
    if !selected.is_empty() {
        let mut bb = Rect::NOTHING;
        for ann in page.annotations.iter().filter(|a| selected.contains(&a.id)) {
            bb = bb.union(ann.bbox());
        }
        if bb.is_positive() {
            selection_frame(painter, xf.rect_to_screen(bb).expand(4.0), true);
        }
    }
}

/// Read-only PDF annotations (underline, strike-out, notes...).
pub fn overlays(painter: &Painter, page: &Page, xf: &PageXform, night: bool) {
    for ov in &page.overlays {
        let color = if night { night_color(ov.color) } else { ov.color };
        for r in &ov.rects {
            let sr = xf.rect_to_screen(*r);
            match ov.kind {
                OverlayKind::Underline | OverlayKind::Squiggly => {
                    let y = sr.max.y - 1.0;
                    painter.line_segment([Pos2::new(sr.min.x, y), Pos2::new(sr.max.x, y)], Stroke::new(1.5, color));
                }
                OverlayKind::StrikeOut => {
                    let y = sr.center().y;
                    painter.line_segment([Pos2::new(sr.min.x, y), Pos2::new(sr.max.x, y)], Stroke::new(1.5, color));
                }
                OverlayKind::Note | OverlayKind::Other => {
                    painter.rect_filled(sr, 2.0, Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 40));
                    painter.rect_stroke(sr, 2.0, Stroke::new(1.0, color), StrokeKind::Inside);
                }
            }
        }
    }
}

/// Drop shadow and border around a page.
pub fn page_shadow(painter: &Painter, rect: Rect, dark: bool) {
    let shadow = if dark { Color32::from_black_alpha(120) } else { Color32::from_black_alpha(40) };
    painter.rect_filled(rect.translate(Vec2::new(0.0, 2.0)).expand(1.5), 2.0, shadow);
    let border = if dark { Color32::from_gray(60) } else { Color32::from_gray(200) };
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0, border), StrokeKind::Outside);
}

/// The stroke being drawn (not cached).
pub fn live_ink(
    painter: &Painter,
    points: &[InkPoint],
    style: &ToolStyle,
    highlighter: bool,
    pressure: bool,
    xf: &PageXform,
    night: bool,
) {
    if points.is_empty() {
        return;
    }
    let opts = OutlineOptions::new(style.width, pressure && !highlighter);
    let opacity = if highlighter { style.opacity } else { style.opacity.clamp(0.0, 1.0) };
    let color = Color32::from_rgba_unmultiplied(style.color.r(), style.color.g(), style.color.b(), (opacity * 255.0) as u8);
    let color = if night { night_color(color) } else { color };
    let feather = 1.0 / (xf.zoom * painter.pixels_per_point()).max(0.01);
    let mesh = ink::stroke_mesh(points, &opts, color, feather);
    painter.add(Shape::mesh(mesh_to_screen(&mesh, xf)));
}

/// The 8 resize handles of a selection frame (corners, then edge
/// midpoints: TL, TR, BR, BL, T, R, B, L), as screen rects.
pub fn handle_rects(frame: Rect) -> [Rect; 8] {
    let s = Vec2::splat(9.0);
    [
        Rect::from_center_size(frame.left_top(), s),
        Rect::from_center_size(frame.right_top(), s),
        Rect::from_center_size(frame.right_bottom(), s),
        Rect::from_center_size(frame.left_bottom(), s),
        Rect::from_center_size(frame.center_top(), s),
        Rect::from_center_size(frame.right_center(), s),
        Rect::from_center_size(frame.center_bottom(), s),
        Rect::from_center_size(frame.left_center(), s),
    ]
}

/// Center of the rotate knob above a selection frame (screen space).
pub fn rotate_knob(frame: Rect) -> Pos2 {
    frame.center_top() - Vec2::new(0.0, 26.0)
}

/// Selection frame (screen space) with optional resize handles and the
/// rotate knob.
pub fn selection_frame(painter: &Painter, frame: Rect, handles: bool) {
    painter.rect_stroke(frame, 2.0, Stroke::new(1.2, SELECTION_COLOR), StrokeKind::Middle);
    if handles {
        let knob = rotate_knob(frame);
        painter.line_segment([frame.center_top(), knob], Stroke::new(1.2, SELECTION_COLOR));
        painter.circle_filled(knob, 6.5, Color32::WHITE);
        painter.circle_stroke(knob, 6.5, Stroke::new(1.5, SELECTION_COLOR));
        painter.circle_filled(knob, 2.0, SELECTION_COLOR);
        for h in handle_rects(frame) {
            painter.rect_filled(h, 2.0, Color32::WHITE);
            painter.rect_stroke(h, 2.0, Stroke::new(1.2, SELECTION_COLOR), StrokeKind::Inside);
        }
    }
}

fn arrow_heads(painter: &Painter, a: Pos2, b: Pos2, start: bool, end: bool, width: f32, color: Color32) {
    let draw = |tip: Pos2, dir: Vec2| {
        let len = (width * 4.0).max(8.0);
        let n = Vec2::new(-dir.y, dir.x);
        let base = tip - dir * len;
        painter.add(Shape::convex_polygon(vec![tip, base + n * len * 0.45, base - n * len * 0.45], color, Stroke::NONE));
    };
    let d = b - a;
    let l = d.length();
    if l < 0.5 {
        return;
    }
    let dir = d / l;
    if end {
        draw(b, dir);
    }
    if start {
        draw(a, -dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn night_color_inverts_lightness_and_keeps_hue() {
        assert_eq!(night_color(Color32::BLACK), Color32::WHITE);
        assert_eq!(night_color(Color32::WHITE), Color32::BLACK);
        // Dark blue ink becomes light blue.
        let c = night_color(Color32::from_rgb(20, 40, 120));
        assert!(c.b() > c.r() && c.b() > c.g(), "{c:?}");
        assert!(c.r() > 100, "{c:?}");
        // Pure yellow (lightness 0.5) stays yellow; alpha is kept.
        let y = night_color(Color32::from_rgba_unmultiplied(255, 220, 0, 100));
        let [r, g, b, a] = y.to_srgba_unmultiplied();
        assert!(r > 200 && g > 150 && b < 60 && a == 100, "{:?}", (r, g, b, a));
    }
}
