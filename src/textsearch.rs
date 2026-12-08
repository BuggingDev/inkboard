// SPDX-License-Identifier: GPL-3.0-or-later
//! Text of PDF pages and search in it.
//!
//! hayro's content interpreter drives a small [`Device`] that only records
//! glyphs: their Unicode text (from `/ToUnicode` or the font encoding) and
//! where they sit on the page, in display page space (the same space as
//! annotations, `/Rotate` applied). Searching then matches the query
//! against the page text and returns one rectangle per matched line piece,
//! ready to be painted or turned into text highlights.

use std::sync::Arc;

use egui::{Pos2, Rect, Vec2};
use hayro::hayro_interpret::font::GlyphRun;
use hayro::hayro_interpret::hayro_syntax::Pdf;
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_interpret::{
    interpret_page, BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps, InterpreterCache,
    InterpreterSettings, SoftMask,
};
use hayro::hayro_interpret::kurbo::{Affine, BezPath, Point};

/// One character of page text and its box (display page points).
#[derive(Clone, Debug)]
pub struct TextChar {
    pub ch: char,
    pub rect: Rect,
}

/// All text of one page, in content-stream order.
#[derive(Clone, Debug, Default)]
pub struct PageText {
    pub chars: Vec<TextChar>,
}

struct Collector {
    chars: Vec<TextChar>,
}

impl<'a> Device<'a> for Collector {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode, _: bool, _: bool) {}
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        let glyphs = run.glyphs();
        let mut placed: Vec<(String, Point, Point, Vec2)> = Vec::with_capacity(glyphs.len());
        for g in glyphs {
            // Glyph space: the outline's em square, 1000 units (the font
            // matrix is part of the transform).
            let t: Affine = props.transform * g.transform();
            let origin = t * Point::new(0.0, 0.0);
            let up = t * Point::new(0.0, 1000.0);
            let right = t * Point::new(1000.0, 0.0);
            let em = Vec2::new((up.x - origin.x) as f32, (up.y - origin.y) as f32);
            let text = match g.as_unicode() {
                Some(hayro::hayro_interpret::hayro_cmap::BfString::Char(c)) => c.to_string(),
                Some(hayro::hayro_interpret::hayro_cmap::BfString::String(s)) => s,
                None => continue,
            };
            placed.push((text, origin, right, em));
        }
        for (i, (text, origin, right, em)) in placed.iter().enumerate() {
            // Width: up to the next glyph on the same line, else half an em.
            let dir = Vec2::new((right.x - origin.x) as f32, (right.y - origin.y) as f32);
            let mut end = Pos2::new(origin.x as f32, origin.y as f32) + dir * 0.5;
            if let Some((_, next, _, _)) = placed.get(i + 1) {
                let n = Pos2::new(next.x as f32, next.y as f32);
                let d = n - Pos2::new(origin.x as f32, origin.y as f32);
                if d.length() < dir.length() * 1.5 && d.dot(dir) > 0.0 {
                    end = n;
                }
            }
            let base = Pos2::new(origin.x as f32, origin.y as f32);
            // Ascent ~0.8 em above the baseline, descent ~0.2 em below.
            let pts = [base + *em * 0.8, base - *em * 0.2, end + *em * 0.8, end - *em * 0.2];
            let mut rect = Rect::NOTHING;
            for p in pts {
                rect.extend_with(p);
            }
            if !rect.is_finite() {
                continue;
            }
            for ch in text.chars() {
                self.chars.push(TextChar { ch, rect });
            }
        }
    }
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

/// Text of every page of `bytes` (empty for pages without text or a PDF
/// that cannot be read).
pub fn extract(bytes: &Arc<Vec<u8>>) -> Vec<PageText> {
    let data: hayro::hayro_syntax::PdfData = Arc::unwrap_or_clone(bytes.clone()).into();
    let Ok(pdf) = Pdf::new(data) else { return Vec::new() };
    let cache = InterpreterCache::default();
    pdf.pages()
        .iter()
        .map(|page| {
            let (w, h) = page.render_dimensions();
            let mut ctx = Context::new(
                page.initial_transform(true).to_kurbo(),
                hayro::hayro_interpret::kurbo::Rect::new(0.0, 0.0, w as f64, h as f64),
                &cache,
                page.xref(),
                InterpreterSettings::default(),
            );
            let mut dev = Collector { chars: Vec::new() };
            interpret_page(page, &mut ctx, &mut dev);
            PageText { chars: dev.chars }
        })
        .collect()
}

fn fold(c: char) -> char {
    // Case-insensitive, Turkish dotted/dotless i included.
    match c {
        'İ' | 'I' | 'ı' => 'i',
        _ => c.to_lowercase().next().unwrap_or(c),
    }
}

/// A search hit: page index (in the PDF) and one rectangle per line piece.
#[derive(Clone, Debug)]
pub struct Hit {
    pub pdf_page: usize,
    pub rects: Vec<Rect>,
}

/// Find `query` (case-insensitive, whitespace-tolerant) in `pages`.
pub fn search(pages: &[PageText], query: &str) -> Vec<Hit> {
    let q: Vec<char> = query.split_whitespace().collect::<Vec<_>>().join(" ").chars().map(fold).collect();
    if q.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for (pi, page) in pages.iter().enumerate() {
        // Page text with whitespace runs collapsed; `map` points back to chars.
        let mut text: Vec<char> = Vec::new();
        let mut map: Vec<Option<usize>> = Vec::new();
        let mut prev: Option<&TextChar> = None;
        for (i, c) in page.chars.iter().enumerate() {
            // A gap or a line change between glyphs counts as a space.
            if let Some(p) = prev {
                let gap = c.rect.min.x - p.rect.max.x;
                let new_line = (c.rect.center().y - p.rect.center().y).abs() > p.rect.height() * 0.6;
                if (new_line || gap > p.rect.height() * 0.25) && text.last() != Some(&' ') && !c.ch.is_whitespace() {
                    text.push(' ');
                    map.push(None);
                }
            }
            if c.ch.is_whitespace() {
                if text.last() != Some(&' ') {
                    text.push(' ');
                    map.push(None);
                }
            } else {
                text.push(fold(c.ch));
                map.push(Some(i));
            }
            prev = Some(c);
        }
        let mut start = 0;
        while start + q.len() <= text.len() {
            if text[start..start + q.len()] == q[..] {
                let mut rects: Vec<Rect> = Vec::new();
                for m in map[start..start + q.len()].iter().flatten() {
                    let r = page.chars[*m].rect;
                    match rects.last_mut() {
                        Some(last) if (last.center().y - r.center().y).abs() < last.height() * 0.5 => *last = last.union(r),
                        _ => rects.push(r),
                    }
                }
                hits.push(Hit { pdf_page: pi, rects });
                start += q.len();
            } else {
                start += 1;
            }
        }
    }
    hits
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use lopdf::{dictionary, Document as LoDoc, Object, Stream};

    /// A one-page PDF with Helvetica text at known places.
    pub(crate) fn text_pdf() -> Vec<u8> {
        let mut doc = LoDoc::with_version("1.5");
        let font = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding",
        });
        let content = b"BT /F1 12 Tf 72 700 Td (Hello World) Tj 0 -20 Td (Mitochondria make ATP) Tj ET".to_vec();
        let contents = doc.add_object(Stream::new(dictionary! {}, content));
        let pages_id = doc.new_object_id();
        let page = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => contents,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        });
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1,
        }));
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", catalog);
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    #[test]
    fn finds_text_where_it_is_drawn() {
        let pages = extract(&Arc::new(text_pdf()));
        assert_eq!(pages.len(), 1);
        let hits = search(&pages, "world");
        assert_eq!(hits.len(), 1, "{:?}", pages[0].chars.iter().map(|c| c.ch).collect::<String>());
        let r = hits[0].rects[0];
        // Baseline at y = 792 - 700 = 92 (display space, y down), 12 pt text.
        assert!(r.max.y > 92.0 && r.max.y < 96.0 && r.min.y > 80.0 && r.min.y < 84.0, "{r:?}");
        // "Hello " is ~33 pt wide in Helvetica 12.
        assert!(r.min.x > 100.0 && r.min.x < 110.0 && r.width() > 25.0 && r.width() < 40.0, "{r:?}");
        // Case-insensitive, across words.
        assert_eq!(search(&pages, "MITOCHONDRIA   make").len(), 1);
        assert_eq!(search(&pages, "o").len(), 4);
        assert!(search(&pages, "absent").is_empty());
    }
}
