// SPDX-License-Identifier: GPL-3.0-or-later
//! Text layout and glyph outlines.
//!
//! The same font (Ubuntu Light, embedded through `epaint_default_fonts`) is
//! used for the UI and for the vector outlines written into PDF appearance
//! streams. Outlining the glyphs means a saved annotation looks identical in
//! every PDF viewer, no font embedding or WinAnsi encoding is required, and
//! Turkish or other Latin Extended characters keep working.

use egui::{Pos2, Rect, Vec2};
use ttf_parser::{Face, GlyphId, OutlineBuilder};

/// Inner padding of a text annotation box (page units), on every side.
pub const TEXT_PAD: f32 = 2.0;

pub const FONT_BYTES: &[u8] = epaint_default_fonts::UBUNTU_LIGHT;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathCmd {
    Move(Pos2),
    Line(Pos2),
    Quad(Pos2, Pos2),
    Cubic(Pos2, Pos2, Pos2),
    Close,
}

#[derive(Clone, Debug)]
pub struct TextLine {
    pub text: String,
    pub width: f32,
    /// Baseline offset from the top of the text block.
    pub baseline: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct FontMetrics {
    pub ascent: f32,
    pub descent: f32,
    pub line_height: f32,
    pub scale: f32,
}

fn face() -> Face<'static> {
    Face::parse(FONT_BYTES, 0).expect("embedded Ubuntu Light font is valid")
}

pub fn metrics(size: f32) -> FontMetrics {
    let face = face();
    let upem = face.units_per_em().max(1) as f32;
    let scale = size.max(1.0) / upem;
    let ascent = face.ascender() as f32 * scale;
    let descent = (-face.descender() as f32) * scale;
    let line_height = (ascent + descent + size * 0.22).max(size * 1.05);
    FontMetrics {
        ascent,
        descent,
        line_height,
        scale,
    }
}

fn advance(face: &Face<'_>, ch: char, scale: f32) -> f32 {
    if ch == '\t' {
        return advance(face, ' ', scale) * 4.0;
    }
    face.glyph_index(ch)
        .and_then(|id| face.glyph_hor_advance(id))
        .map(|a| a as f32 * scale)
        .unwrap_or_else(|| face.glyph_index('?').and_then(|id| face.glyph_hor_advance(id)).map(|a| a as f32 * scale).unwrap_or(scale * 500.0))
}

pub fn text_width(text: &str, size: f32) -> f32 {
    let face = face();
    let m = metrics(size);
    text.chars().map(|ch| advance(&face, ch, m.scale)).sum()
}

/// Wrap a paragraph. Words are kept intact unless a single word is wider than
/// the available width, in which case it is split by characters.
fn wrap_paragraph(
    face: &Face<'_>,
    scale: f32,
    paragraph: &str,
    max_width: f32,
    out: &mut Vec<String>,
) {
    if paragraph.is_empty() {
        out.push(String::new());
        return;
    }
    if max_width <= 1.0 {
        out.push(paragraph.to_string());
        return;
    }

    let mut line = String::new();
    let mut line_w = 0.0f32;

    let mut push_line = |line: &mut String, line_w: &mut f32| {
        out.push(line.trim_end().to_string());
        line.clear();
        *line_w = 0.0;
    };

    for word in paragraph.split(' ') {
        let word_w: f32 = word.chars().map(|ch| advance(face, ch, scale)).sum();
        let space_w = advance(face, ' ', scale);

        if !line.is_empty() && line_w + space_w + word_w > max_width {
            push_line(&mut line, &mut line_w);
        }

        if word_w > max_width {
            // Break an over-long token character by character.
            for ch in word.chars() {
                let w = advance(face, ch, scale);
                if !line.is_empty() && line_w + w > max_width {
                    push_line(&mut line, &mut line_w);
                }
                line.push(ch);
                line_w += w;
            }
            continue;
        }

        if !line.is_empty() {
            line.push(' ');
            line_w += space_w;
        }
        line.push_str(word);
        line_w += word_w;
    }

    out.push(line.trim_end().to_string());
}

/// Lay out text in a box of `max_width`. Newlines are respected.
pub fn layout_text(text: &str, size: f32, max_width: f32) -> Vec<TextLine> {
    let face = face();
    let m = metrics(size);
    let mut raw = Vec::new();
    for paragraph in text.replace("\r\n", "\n").replace('\r', "\n").split('\n') {
        wrap_paragraph(&face, m.scale, paragraph, max_width, &mut raw);
    }
    raw.into_iter()
        .enumerate()
        .map(|(i, text)| TextLine {
            width: text.chars().map(|ch| advance(&face, ch, m.scale)).sum(),
            text,
            baseline: m.ascent + i as f32 * m.line_height,
        })
        .collect()
}

pub fn block_height(text: &str, size: f32, max_width: f32) -> f32 {
    let m = metrics(size);
    let lines = layout_text(text, size, max_width).len().max(1);
    m.line_height * lines as f32 + size * 0.15
}

struct GlyphCollector {
    cmds: Vec<PathCmd>,
    x: f32,
    baseline: f32,
    scale: f32,
}

impl GlyphCollector {
    fn p(&self, x: f32, y: f32) -> Pos2 {
        Pos2::new(self.x + x * self.scale, self.baseline - y * self.scale)
    }
}

impl OutlineBuilder for GlyphCollector {
    fn move_to(&mut self, x: f32, y: f32) {
        self.cmds.push(PathCmd::Move(self.p(x, y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.cmds.push(PathCmd::Line(self.p(x, y)));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.cmds.push(PathCmd::Quad(self.p(x1, y1), self.p(x, y)));
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.cmds
            .push(PathCmd::Cubic(self.p(x1, y1), self.p(x2, y2), self.p(x, y)));
    }
    fn close(&mut self) {
        self.cmds.push(PathCmd::Close);
    }
}

fn append_glyph(out: &mut Vec<PathCmd>, face: &Face<'_>, ch: char, x: f32, baseline: f32, scale: f32) -> f32 {
    let Some(id) = face.glyph_index(ch) else {
        return advance(face, ch, scale);
    };
    let mut g = GlyphCollector {
        cmds: Vec::new(),
        x,
        baseline,
        scale,
    };
    if face.outline_glyph(id, &mut g).is_some() {
        out.append(&mut g.cmds);
    }
    face.glyph_hor_advance(id)
        .map(|a| a as f32 * scale)
        .unwrap_or(0.0)
}

/// Create outline commands for a block of text starting at `origin` (top-left).
/// Lines that would extend below `max_height` are dropped.
pub fn text_paths(
    text: &str,
    origin: Pos2,
    size: f32,
    max_width: f32,
    max_height: f32,
) -> Vec<PathCmd> {
    let face = face();
    let m = metrics(size);
    let lines = layout_text(text, size, max_width);
    let mut out = Vec::new();
    for line in lines {
        if line.baseline + m.descent > max_height + 0.01 {
            break;
        }
        let mut x = origin.x;
        for ch in line.text.chars() {
            x += append_glyph(&mut out, &face, ch, x, origin.y + line.baseline, m.scale);
        }
    }
    out
}

/// The advance width of a single character, in display units.
pub fn char_advance(ch: char, size: f32) -> f32 {
    let face = face();
    advance(&face, ch, metrics(size).scale)
}

/// Approximate the visual centerline of a text box for hit testing.
pub fn text_block_size(text: &str, size: f32, max_width: f32) -> Vec2 {
    let m = metrics(size);
    let lines = layout_text(text, size, max_width);
    let w = lines.iter().map(|l| l.width).fold(0.0f32, f32::max);
    Vec2::new(w.max(1.0), m.line_height * lines.len().max(1) as f32)
}

pub fn glyph_advance_units(face: &Face<'_>, id: GlyphId) -> Option<u16> {
    face.glyph_hor_advance(id)
}

/// Lines of a text annotation box: each line with the page-space position of
/// its baseline start. Shared by the canvas, the PDF appearance stream and
/// PNG export, so all three wrap identically.
pub fn box_lines(rect: Rect, text: &str, size: f32) -> Vec<(TextLine, Pos2)> {
    let max_width = (rect.width() - 2.0 * TEXT_PAD).max(size);
    layout_text(text, size, max_width)
        .into_iter()
        .map(|line| {
            let origin = Pos2::new(rect.min.x + TEXT_PAD, rect.min.y + TEXT_PAD + line.baseline);
            (line, origin)
        })
        .collect()
}

/// Glyph outlines of a text annotation box (page space, y down).
pub fn box_paths(rect: Rect, text: &str, size: f32) -> Vec<PathCmd> {
    let max_width = (rect.width() - 2.0 * TEXT_PAD).max(size);
    text_paths(text, rect.min + Vec2::splat(TEXT_PAD), size, max_width, f32::INFINITY)
}

/// Height a text annotation box needs for `text` at `width`.
pub fn box_height(text: &str, size: f32, width: f32) -> f32 {
    block_height(text, size, (width - 2.0 * TEXT_PAD).max(size)) + 2.0 * TEXT_PAD
}

/// Control points of the cubic equal to the quadratic `p0 -> c -> p`.
pub fn quad_to_cubic(p0: Pos2, c: Pos2, p: Pos2) -> (Pos2, Pos2) {
    (p0 + (c - p0) * (2.0 / 3.0), p + (c - p) * (2.0 / 3.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turkish_letters_have_outlines() {
        for ch in ['ğ', 'Ğ', 'ş', 'Ş', 'ı', 'İ', 'ç', 'Ç', 'ö', 'Ö', 'ü', 'Ü'] {
            let face = face();
            assert!(face.glyph_index(ch).is_some(), "no glyph for {ch}");
            let paths = text_paths(&ch.to_string(), Pos2::ZERO, 12.0, 100.0, f32::INFINITY);
            assert!(paths.iter().any(|c| matches!(c, PathCmd::Move(_))), "no outline for {ch}");
        }
    }

    #[test]
    fn box_wraps_inside_its_width() {
        let rect = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(80.0, 20.0));
        let lines = box_lines(rect, "Fotosentez ışık enerjisini kimyasal enerjiye dönüştürür", 12.0);
        assert!(lines.len() > 1);
        for (line, origin) in &lines {
            assert!(origin.x + line.width <= rect.max.x - TEXT_PAD + 0.5, "{line:?}");
        }
        assert!(lines.windows(2).all(|w| w[1].1.y > w[0].1.y));
        let h = box_height("Fotosentez ışık enerjisini kimyasal enerjiye dönüştürür", 12.0, 80.0);
        assert!(h > 12.0 * lines.len() as f32);
    }
}
