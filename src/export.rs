// SPDX-License-Identifier: GPL-3.0-or-later
//! PNG export.
//!
//! A page is rendered at `scale` pixels per PDF point:
//! 1. background: the PDF raster (`render::rasterize_page`) for PDF pages,
//!    white + `paper::paint_pixmap` for blank pages;
//! 2. highlighter ink and `Highlight` annotations multiplied into the
//!    background (same look as the canvas, see `compositor`);
//! 3. read-only overlays;
//! 4. all other annotations in z-order (ink from `ink::outline_polygon`,
//!    filled with the non-zero rule).
//!
//! `export_all_png` writes `<title>-001.png`, `<title>-002.png`, ... into a
//! folder.

use std::path::Path;

use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::model::{Annotation, Document, Kind, Overlay, OverlayKind};
use crate::i18n::tr;

/// 2 px per point = 144 dpi.
pub const DEFAULT_EXPORT_SCALE: f32 = 2.0;

/// Render page `page_index` of `doc` with all annotations.
pub fn render_page(doc: &Document, page_index: usize, scale: f32) -> Result<Pixmap, String> {
    let page = doc.pages.get(page_index).ok_or(tr("Sayfa yok"))?;
    let size = page.size();
    let mut pixmap = match page.source.pdf_index() {
        Some(index) => {
            let img = crate::render::rasterize_page(&doc.render_bytes, index, scale)?;
            // Color32 and tiny-skia both store premultiplied RGBA.
            let mut data = Vec::with_capacity(img.pixels().len() * 4);
            for c in img.pixels() {
                data.extend_from_slice(&c.to_array());
            }
            let isize = tiny_skia::IntSize::from_wh(img.resolution()[0] as u32, img.resolution()[1] as u32).ok_or(tr("Geçersiz boyut"))?;
            Pixmap::from_vec(data, isize).ok_or(tr("Pixmap oluşturulamadı"))?
        }
        None => {
            let w = (size.x * scale).round().max(1.0) as u32;
            let h = (size.y * scale).round().max(1.0) as u32;
            let mut p = Pixmap::new(w, h).ok_or(tr("Geçersiz boyut"))?;
            let dark = doc.board && doc.board_dark;
            if dark {
                let bg = crate::paper::BOARD_DARK_BG;
                p.fill(Color::from_rgba8(bg.r(), bg.g(), bg.b(), 255));
            } else {
                p.fill(Color::WHITE);
            }
            if let Some(t) = page.source.template() {
                crate::paper::paint_pixmap_on(&mut p, scale, size, t, dark);
            }
            p
        }
    };
    draw_overlays(&mut pixmap, &page.overlays, scale);
    // Highlighters first and multiplied, like the canvas composite: text
    // and ink stay dark under them.
    let xf = Transform::from_scale(scale, scale);
    for ann in page.annotations.iter().filter(|a| a.is_highlighter()) {
        if let Some(path) = crate::compositor::highlighter_path(ann) {
            let mut paint = crate::compositor::highlighter_paint(ann);
            if doc.board && doc.board_dark {
                // Multiply would vanish on the dark board; lighten instead.
                paint.blend_mode = tiny_skia::BlendMode::Screen;
            }
            pixmap.fill_path(&path, &paint, FillRule::Winding, xf, None);
        }
    }
    for ann in page.annotations.iter().filter(|a| !a.is_highlighter()) {
        draw_annotation(&mut pixmap, ann, scale, size.x, size.y);
    }
    Ok(pixmap)
}

/// Export one page as PNG.
pub fn export_page_png(doc: &Document, page_index: usize, scale: f32, out: &Path) -> Result<(), String> {
    let pixmap = render_page(doc, page_index, scale)?;
    pixmap.save_png(out).map_err(|e| e.to_string())
}

/// Export every page as PNG into `dir`. Returns the number of pages written.
pub fn export_all_png(doc: &Document, dir: &Path, scale: f32) -> Result<usize, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let stem: String = doc.title.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    for i in 0..doc.pages.len() {
        let path = dir.join(format!("{stem}-{:03}.png", i + 1));
        export_page_png(doc, i, scale, &path)?;
    }
    Ok(doc.pages.len())
}

fn color(c: egui::Color32, opacity_mul: f32) -> Color {
    let a = ((c.a() as f32 / 255.0) * opacity_mul).clamp(0.0, 1.0);
    Color::from_rgba(c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, a).unwrap_or(Color::BLACK)
}

fn draw_annotation(pix: &mut Pixmap, ann: &Annotation, scale: f32, _pw: f32, _ph: f32) {
    let paint_color = color(ann.paint_color(), 1.0);
    let mut paint = Paint::default();
    paint.set_color(paint_color);
    paint.anti_alias = true;

    match &ann.kind {
        Kind::Image { rect, image } => {
            let Some(rgba) = image.decode() else { return };
            let (w, h) = rgba.dimensions();
            let mut data = rgba.into_raw();
            for px in data.chunks_exact_mut(4) {
                let a = px[3] as u16;
                for c in &mut px[..3] {
                    *c = ((*c as u16 * a + 127) / 255) as u8;
                }
            }
            let Some(size) = tiny_skia::IntSize::from_wh(w, h) else { return };
            let Some(src) = Pixmap::from_vec(data, size) else { return };
            let paint = tiny_skia::PixmapPaint { opacity: ann.opacity.clamp(0.0, 1.0), quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
            let (sx, sy) = (rect.width() * scale / w as f32, rect.height() * scale / h as f32);
            pix.draw_pixmap(0, 0, src.as_ref(), &paint, Transform::from_row(sx, 0.0, 0.0, sy, rect.min.x * scale, rect.min.y * scale), None);
        }
        Kind::Ink { points, .. } => {
            if points.is_empty() { return; }
            let capable = crate::pressure::looks_pressure_capable(points);
            let outline = crate::ink::outline::stroke_outline(points, ann.width, capable);
            if outline.len() < 3 { return; }
            let mut pb = PathBuilder::new();
            pb.move_to(outline[0].x * scale, outline[0].y * scale);
            for p in outline.iter().skip(1) {
                pb.line_to(p.x * scale, p.y * scale);
            }
            pb.close();
            if let Some(path) = pb.finish() {
                // One filled outline: pressure width is preserved and a
                // translucent highlighter does not darken at segment joins.
                pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
        Kind::Rect { rect } => {
            if let Some(rr) = tiny_skia::Rect::from_xywh(rect.min.x * scale, rect.min.y * scale, rect.width() * scale, rect.height() * scale) {
                let path = PathBuilder::from_rect(rr);
                let mut stroke = Stroke::default();
                stroke.width = (ann.width * scale).max(0.5);
                pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        Kind::Ellipse { rect } => {
            if let Some(rr) = tiny_skia::Rect::from_xywh(rect.min.x * scale, rect.min.y * scale, rect.width() * scale, rect.height() * scale) {
                if let Some(path) = PathBuilder::from_oval(rr) {
                    let mut stroke = Stroke::default();
                    stroke.width = (ann.width * scale).max(0.5);
                    pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                }
            }
        }
        Kind::Line { a, b, start_arrow, end_arrow } => {
            let mut pb = PathBuilder::new();
            pb.move_to(a.x * scale, a.y * scale);
            pb.line_to(b.x * scale, b.y * scale);
            if let Some(path) = pb.finish() {
                let mut stroke = Stroke::default();
                stroke.width = (ann.width * scale).max(0.5);
                stroke.line_cap = LineCap::Round;
                pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
            draw_arrow_heads(pix, *a, *b, *start_arrow, *end_arrow, ann.width, &paint, scale);
        }
        Kind::Area { points, .. } => {
            if points.len() < 3 { return; }
            let mut pb = PathBuilder::new();
            pb.move_to(points[0].x * scale, points[0].y * scale);
            for p in points.iter().skip(1) { pb.line_to(p.x * scale, p.y * scale); }
            pb.close();
            if let Some(path) = pb.finish() {
                let mut stroke = Stroke::default();
                stroke.width = (ann.width * scale).max(0.5);
                stroke.line_join = LineJoin::Round;
                pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        Kind::Polygon { points, closed } => {
            if points.len() < 2 { return; }
            let mut pb = PathBuilder::new();
            pb.move_to(points[0].x * scale, points[0].y * scale);
            for p in points.iter().skip(1) { pb.line_to(p.x * scale, p.y * scale); }
            if *closed { pb.close(); }
            if let Some(path) = pb.finish() {
                let mut stroke = Stroke::default();
                stroke.width = (ann.width * scale).max(0.5);
                stroke.line_join = LineJoin::Round;
                pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        Kind::Highlight { rects } => {
            for r in rects {
                if let Some(rr) = tiny_skia::Rect::from_xywh(r.min.x * scale, r.min.y * scale, r.width() * scale, r.height() * scale) {
                    pix.fill_rect(rr, &paint, Transform::identity(), None);
                }
            }
        }
        Kind::Text { rect, text, font_size } => {
            // The same glyph outlines the PDF appearance stream uses.
            use crate::text::PathCmd;
            let mut pb = PathBuilder::new();
            for cmd in crate::text::box_paths(*rect, text, *font_size) {
                match cmd {
                    PathCmd::Move(p) => pb.move_to(p.x * scale, p.y * scale),
                    PathCmd::Line(p) => pb.line_to(p.x * scale, p.y * scale),
                    PathCmd::Quad(c, p) => pb.quad_to(c.x * scale, c.y * scale, p.x * scale, p.y * scale),
                    PathCmd::Cubic(c1, c2, p) => {
                        pb.cubic_to(c1.x * scale, c1.y * scale, c2.x * scale, c2.y * scale, p.x * scale, p.y * scale)
                    }
                    PathCmd::Close => pb.close(),
                }
            }
            if let Some(path) = pb.finish() {
                pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }
            let _ = paint_color;
        }
        Kind::Measure { a, b, .. } => {
            let mut pb = PathBuilder::new();
            pb.move_to(a.x * scale, a.y * scale);
            pb.line_to(b.x * scale, b.y * scale);
            if let Some(path) = pb.finish() {
                let mut stroke = Stroke::default();
                stroke.width = (ann.width * scale).max(1.0);
                stroke.line_cap = LineCap::Round;
                pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
            // end ticks
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            let len = (dx * dx + dy * dy).sqrt().max(1.0);
            let nx = -dy / len * 5.0;
            let ny = dx / len * 5.0;
            for p in [a, b] {
                let mut pb = PathBuilder::new();
                pb.move_to((p.x - nx) * scale, (p.y - ny) * scale);
                pb.line_to((p.x + nx) * scale, (p.y + ny) * scale);
                if let Some(path) = pb.finish() {
                    let mut stroke = Stroke::default();
                    stroke.width = (ann.width * scale).max(1.0);
                    pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                }
            }
        }
    }
}

fn draw_arrow_heads(pix: &mut Pixmap, a: egui::Pos2, b: egui::Pos2, start: bool, end: bool, width: f32, paint: &Paint, scale: f32) {
    let draw_one = |pix: &mut Pixmap, tip: egui::Pos2, dir: egui::Vec2| {
        let len = (width * 4.0).max(8.0);
        let side = len * 0.45;
        let n = egui::vec2(-dir.y, dir.x);
        let base = tip - dir * len;
        let p1 = base + n * side;
        let p2 = base - n * side;
        let mut pb = PathBuilder::new();
        pb.move_to(tip.x * scale, tip.y * scale);
        pb.line_to(p1.x * scale, p1.y * scale);
        pb.line_to(p2.x * scale, p2.y * scale);
        pb.close();
        if let Some(path) = pb.finish() {
            pix.fill_path(&path, paint, FillRule::Winding, Transform::identity(), None);
        }
    };
    let d = b - a;
    let l = d.length().max(1.0);
    let dir = d / l;
    if end { draw_one(pix, b, dir); }
    if start { draw_one(pix, a, -dir); }
}

fn draw_overlays(pix: &mut Pixmap, overlays: &[Overlay], scale: f32) {
    for ov in overlays {
        let mut paint = Paint::default();
        let c = ov.color;
        let alpha = match ov.kind { OverlayKind::Note => 0.25, _ => 0.35 };
        paint.set_color(Color::from_rgba(c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, alpha).unwrap_or(Color::BLACK));
        paint.anti_alias = true;
        for r in &ov.rects {
            if let Some(rr) = tiny_skia::Rect::from_xywh(r.min.x * scale, r.min.y * scale, r.width() * scale, r.height() * scale) {
                match ov.kind {
                    OverlayKind::StrikeOut | OverlayKind::Underline | OverlayKind::Squiggly => {
                        // draw a thin line
                        let y = if ov.kind == OverlayKind::Underline { rr.bottom() - 1.0 } else { rr.y() + rr.height() * 0.5 };
                        if let Some(line) = tiny_skia::Rect::from_xywh(rr.x(), y, rr.width(), (1.5 * scale).max(1.0)) {
                            pix.fill_rect(line, &paint, Transform::identity(), None);
                        }
                    }
                    OverlayKind::Note | OverlayKind::Other => {
                        pix.fill_rect(rr, &paint, Transform::identity(), None);
                    }
                }
            }
        }
    }
}






