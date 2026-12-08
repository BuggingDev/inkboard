// SPDX-License-Identifier: GPL-3.0-or-later
//! Paper templates for blank pages: drawing on screen, in PNG export and in
//! saved PDFs.
//!
//! All three renderers must produce the same pattern. Geometry is defined
//! in page points (1 pt = 1/72 in) by [`pattern`], which returns the lines
//! and dots to draw for a page size; the three backends only map them:
//!
//! * [`paint_egui`] - screen (page rect + zoom);
//! * [`paint_pixmap`] - tiny-skia pixmap at `scale` px per point (export);
//! * [`pdf_content`] - a PDF content stream in PDF user space (y up, origin
//!   bottom-left) for blank pages written by `pdfio`.
//!
//! Templates (spacing in mm, converted with 72/25.4):
//! * Blank: nothing;
//! * Lined: 8 mm ruled lines starting 25 mm from the top, light blue
//!   (#A8C7FA at ~70 %), plus a red margin line 25 mm from the left;
//! * Grid: 5 mm squares, light gray-blue, every 5th line slightly darker;
//! * Dots: 5 mm dot grid, dot radius 0.35 pt, gray;
//! * Cornell: cue column 60 mm from the left, summary band 50 mm from the
//!   bottom, header line 25 mm from the top, ruled 8 mm lines in the note
//!   area;
//! * Graph: millimetre paper, 1 mm lines with stronger 5 mm and 10 mm ones;
//! * Isometric: 5 mm triangle grid (30°, 90°, 150° lines) for 3D sketches.
//! * LinedNarrow / LinedWide: 6.35 mm / 10 mm ruled lines with a margin;
//! * Gregg: 8.7 mm lines and a centre line; Pitman: 8 mm lines, margin and
//!   centre line;
//! * Engineering: green 5 mm grid (stronger every 25 mm) inside 15 mm
//!   margins under a 30 mm header band;
//! * Music: five-line staves, 2 mm between lines, 16 mm apart;
//! * Hex: hexagons with 5 mm sides; IsoDots: dots on a 5 mm triangle lattice;
//! * Calligraphy: 5 mm x-height guides (ascender, x-height, baseline,
//!   descender) with light 55° slant lines.

use egui::{Color32, Painter, Pos2, Rect, Stroke, Vec2};

use crate::icons;
use crate::i18n::tr;
pub use crate::model::PaperTemplate;

/// mm -> PDF points.
pub fn mm(v: f32) -> f32 {
    v * 72.0 / 25.4
}

pub const ALL: [PaperTemplate; 16] =
    [
        PaperTemplate::Blank,
        PaperTemplate::Lined,
        PaperTemplate::LinedNarrow,
        PaperTemplate::LinedWide,
        PaperTemplate::Grid,
        PaperTemplate::Dots,
        PaperTemplate::Cornell,
        PaperTemplate::Graph,
        PaperTemplate::Engineering,
        PaperTemplate::Isometric,
        PaperTemplate::IsoDots,
        PaperTemplate::Hex,
        PaperTemplate::Gregg,
        PaperTemplate::Pitman,
        PaperTemplate::Music,
        PaperTemplate::Calligraphy,
    ];

pub fn label(t: PaperTemplate) -> &'static str {
    match t {
        PaperTemplate::Blank => tr("Boş"),
        PaperTemplate::Lined => tr("Çizgili"),
        PaperTemplate::Grid => tr("Kareli"),
        PaperTemplate::Dots => tr("Noktalı"),
        PaperTemplate::Cornell => "Cornell",
        PaperTemplate::Graph => tr("Milimetrik"),
        PaperTemplate::Isometric => tr("İzometrik"),
        PaperTemplate::LinedNarrow => tr("Dar çizgili"),
        PaperTemplate::LinedWide => tr("Geniş çizgili"),
        PaperTemplate::Gregg => "Gregg",
        PaperTemplate::Pitman => "Pitman",
        PaperTemplate::Engineering => tr("Mühendislik"),
        PaperTemplate::Music => tr("Nota kâğıdı"),
        PaperTemplate::Hex => tr("Altıgen"),
        PaperTemplate::Calligraphy => tr("Kaligrafi"),
        PaperTemplate::IsoDots => tr("İzometrik noktalı"),
    }
}

pub fn icon(t: PaperTemplate) -> char {
    match t {
        PaperTemplate::Blank => icons::FILE,
        PaperTemplate::Lined | PaperTemplate::LinedNarrow | PaperTemplate::LinedWide | PaperTemplate::Gregg | PaperTemplate::Pitman | PaperTemplate::Calligraphy => icons::PAGE_LINED,
        PaperTemplate::Engineering => icons::PAGE_GRID,
        PaperTemplate::Music => icons::MUSIC,
        PaperTemplate::Hex => icons::HEXAGON,
        PaperTemplate::IsoDots => icons::PAGE_DOTS,
        PaperTemplate::Grid | PaperTemplate::Graph => icons::PAGE_GRID,
        PaperTemplate::Isometric => icons::DIAMOND,
        PaperTemplate::Dots => icons::PAGE_DOTS,
        PaperTemplate::Cornell => icons::PAGE_CORNELL,
    }
}

/// One element of a paper pattern, in page points (origin top-left, y
/// down).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Line { a: Pos2, b: Pos2, width: f32, color: Color32 },
    Dot { center: Pos2, radius: f32, color: Color32 },
}

const LINE_BLUE: Color32 = Color32::from_rgba_premultiplied(118, 139, 175, 179);
const MARGIN_RED: Color32 = Color32::from_rgba_premultiplied(200, 90, 90, 200);
const GRID: Color32 = Color32::from_rgba_premultiplied(110, 122, 140, 150);
const DOT: Color32 = Color32::from_rgba_premultiplied(120, 120, 120, 200);
// Premultiplied: every channel must stay <= alpha, or PNG/PDF output
// (which un-premultiplies) washes out to white.
const GRAPH: Color32 = Color32::from_rgba_premultiplied(30, 44, 40, 72);
const ENGINEERING: Color32 = Color32::from_rgba_premultiplied(38, 76, 48, 120);
const STAFF: Color32 = Color32::from_rgba_premultiplied(70, 70, 70, 190);

/// The part of segment `a`-`b` inside `r` (Liang–Barsky), if any.
pub fn clip_segment(r: Rect, a: Pos2, b: Pos2) -> Option<(Pos2, Pos2)> {
    let d = b - a;
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (p, q) in [(-d.x, a.x - r.left()), (d.x, r.right() - a.x), (-d.y, a.y - r.top()), (d.y, r.bottom() - a.y)] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
        }
    }
    (t0 < t1).then(|| (a + d * t0, a + d * t1))
}

/// Edges of a pointy-top hexagon grid with sides `side` (lattice anchored at
/// the origin), clipped to `r`. Each edge is emitted once: every hexagon
/// draws its upper-right, right and lower-right edges.
pub fn hex_lines(r: Rect, side: f32) -> Vec<(Pos2, Pos2)> {
    let w = 3f32.sqrt() * side;
    let h = 1.5 * side;
    let corner = |c: Pos2, k: i32| {
        let a = (-90.0 + 60.0 * k as f32).to_radians();
        c + Vec2::new(a.cos(), a.sin()) * side
    };
    let mut out = Vec::new();
    for row in (r.top() / h).floor() as i64 - 1..=(r.bottom() / h).ceil() as i64 + 1 {
        let off = if row.rem_euclid(2) == 1 { w * 0.5 } else { 0.0 };
        for col in ((r.left() - off) / w).floor() as i64 - 1..=((r.right() - off) / w).ceil() as i64 + 1 {
            let c = Pos2::new(col as f32 * w + off, row as f32 * h);
            for k in 0..3 {
                if let Some(seg) = clip_segment(r, corner(c, k), corner(c, k + 1)) {
                    out.push(seg);
                }
            }
        }
    }
    out
}

/// Points of a triangular lattice (`step` apart) inside `r`.
pub fn iso_dots(r: Rect, step: f32) -> Vec<Pos2> {
    let h = step * 3f32.sqrt() * 0.5;
    let mut out = Vec::new();
    for row in (r.top() / h).ceil() as i64..=(r.bottom() / h).floor() as i64 {
        let off = if row.rem_euclid(2) == 1 { step * 0.5 } else { 0.0 };
        for col in ((r.left() - off) / step).ceil() as i64..=((r.right() - off) / step).floor() as i64 {
            out.push(Pos2::new(col as f32 * step + off, row as f32 * h));
        }
    }
    out
}

/// Ruled lines every `step` from 25 mm below the top, with an optional red
/// margin at `margin`.
fn ruled(out: &mut Vec<Mark>, size: Vec2, step: f32, margin: Option<f32>) {
    let mut y = mm(25.0);
    while y < size.y - mm(10.0) {
        out.push(Mark::Line { a: Pos2::new(0.0, y), b: Pos2::new(size.x, y), width: 0.5, color: LINE_BLUE });
        y += step;
    }
    if let Some(x) = margin {
        out.push(Mark::Line { a: Pos2::new(x, 0.0), b: Pos2::new(x, size.y), width: 0.6, color: MARGIN_RED });
    }
}

/// Isometric grid lines (vertical, +30° and -30°, `step` apart) clipped to
/// `r` (page points, y down).
pub fn iso_lines(r: Rect, step: f32) -> Vec<(Pos2, Pos2)> {
    let mut out = Vec::new();
    let w = step * 3f32.sqrt() * 0.5; // horizontal spacing of the verticals
    let mut i = (r.left() / w).floor() as i64;
    while (i as f32) * w <= r.right() {
        let x = i as f32 * w;
        out.push((Pos2::new(x, r.top()), Pos2::new(x, r.bottom())));
        i += 1;
    }
    // Sloped lines: y = ±tan(30°)·x + c, c on a `step` lattice.
    let t = 30f32.to_radians().tan();
    for sign in [1.0f32, -1.0] {
        let cs = [r.top() - sign * t * r.left(), r.top() - sign * t * r.right(), r.bottom() - sign * t * r.left(), r.bottom() - sign * t * r.right()];
        let (cmin, cmax) = cs.iter().fold((f32::MAX, f32::MIN), |(a, b), c| (a.min(*c), b.max(*c)));
        let mut k = (cmin / step).floor() as i64;
        while k as f32 * step <= cmax {
            let c = k as f32 * step;
            // Clip y = sign·t·x + c to the rectangle.
            let y_at = |x: f32| sign * t * x + c;
            let x_at = |y: f32| (y - c) / (sign * t);
            let mut pts: Vec<Pos2> = Vec::new();
            for x in [r.left(), r.right()] {
                let y = y_at(x);
                if y >= r.top() && y <= r.bottom() {
                    pts.push(Pos2::new(x, y));
                }
            }
            for y in [r.top(), r.bottom()] {
                let x = x_at(y);
                if x > r.left() && x < r.right() {
                    pts.push(Pos2::new(x, y));
                }
            }
            if pts.len() >= 2 {
                out.push((pts[0], pts[1]));
            }
            k += 1;
        }
    }
    out
}

/// The marks of `t` for a page of `size` points.
pub fn pattern(t: PaperTemplate, size: Vec2) -> Vec<Mark> {
    let mut out = Vec::new();
    match t {
        PaperTemplate::Blank => {}
        PaperTemplate::Lined => {
            let mut y = mm(25.0);
            while y < size.y - mm(10.0) {
                out.push(Mark::Line { a: Pos2::new(0.0, y), b: Pos2::new(size.x, y), width: 0.5, color: LINE_BLUE });
                y += mm(8.0);
            }
            let x = mm(25.0);
            out.push(Mark::Line { a: Pos2::new(x, 0.0), b: Pos2::new(x, size.y), width: 0.6, color: MARGIN_RED });
        }
        PaperTemplate::Grid => {
            let step = mm(5.0);
            let mut x = step;
            while x < size.x {
                out.push(Mark::Line { a: Pos2::new(x, 0.0), b: Pos2::new(x, size.y), width: 0.35, color: GRID });
                x += step;
            }
            let mut y = step;
            while y < size.y {
                out.push(Mark::Line { a: Pos2::new(0.0, y), b: Pos2::new(size.x, y), width: 0.35, color: GRID });
                y += step;
            }
        }
        PaperTemplate::Dots => {
            let step = mm(5.0);
            let mut y = step;
            while y < size.y {
                let mut x = step;
                while x < size.x {
                    out.push(Mark::Dot { center: Pos2::new(x, y), radius: 0.6, color: DOT });
                    x += step;
                }
                y += step;
            }
        }
        PaperTemplate::Graph => {
            let step = mm(1.0);
            let style = |i: i64| {
                if i % 10 == 0 {
                    (0.55, GRAPH.gamma_multiply(1.9))
                } else if i % 5 == 0 {
                    (0.35, GRAPH.gamma_multiply(1.4))
                } else {
                    (0.2, GRAPH)
                }
            };
            let mut i = 1;
            while i as f32 * step < size.x {
                let (width, color) = style(i);
                let x = i as f32 * step;
                out.push(Mark::Line { a: Pos2::new(x, 0.0), b: Pos2::new(x, size.y), width, color });
                i += 1;
            }
            let mut j = 1;
            while j as f32 * step < size.y {
                let (width, color) = style(j);
                let y = j as f32 * step;
                out.push(Mark::Line { a: Pos2::new(0.0, y), b: Pos2::new(size.x, y), width, color });
                j += 1;
            }
        }
        PaperTemplate::Isometric => {
            for (a, b) in iso_lines(Rect::from_min_size(Pos2::ZERO, size), mm(5.0)) {
                out.push(Mark::Line { a, b, width: 0.3, color: GRID });
            }
        }
        PaperTemplate::LinedNarrow => ruled(&mut out, size, mm(6.35), Some(mm(25.0))),
        PaperTemplate::LinedWide => ruled(&mut out, size, mm(10.0), Some(mm(25.0))),
        PaperTemplate::Gregg | PaperTemplate::Pitman => {
            let pitman = t == PaperTemplate::Pitman;
            ruled(&mut out, size, mm(if pitman { 8.0 } else { 8.7 }), pitman.then(|| mm(20.0)));
            let x = size.x * 0.5;
            out.push(Mark::Line { a: Pos2::new(x, mm(25.0)), b: Pos2::new(x, size.y - mm(10.0)), width: 0.6, color: MARGIN_RED });
        }
        PaperTemplate::Engineering => {
            let (l, r, top, bottom) = (mm(15.0), size.x - mm(15.0), mm(30.0), size.y - mm(15.0));
            let step = mm(5.0);
            let strong = ENGINEERING.gamma_multiply(1.7);
            out.push(Mark::Line { a: Pos2::new(l, mm(15.0)), b: Pos2::new(r, mm(15.0)), width: 0.5, color: strong });
            let mut i = 0;
            while l + i as f32 * step <= r + 0.01 {
                let x = l + i as f32 * step;
                let (width, color) = if i % 5 == 0 { (0.5, strong) } else { (0.25, ENGINEERING) };
                out.push(Mark::Line { a: Pos2::new(x, top), b: Pos2::new(x, bottom), width, color });
                i += 1;
            }
            let mut j = 0;
            while top + j as f32 * step <= bottom + 0.01 {
                let y = top + j as f32 * step;
                let (width, color) = if j % 5 == 0 { (0.5, strong) } else { (0.25, ENGINEERING) };
                out.push(Mark::Line { a: Pos2::new(l, y), b: Pos2::new(r, y), width, color });
                j += 1;
            }
        }
        PaperTemplate::Music => {
            let (l, r) = (mm(15.0), size.x - mm(15.0));
            let mut top = mm(20.0);
            while top + mm(8.0) < size.y - mm(15.0) {
                for k in 0..5 {
                    let y = top + mm(2.0) * k as f32;
                    out.push(Mark::Line { a: Pos2::new(l, y), b: Pos2::new(r, y), width: 0.45, color: STAFF });
                }
                top += mm(16.0);
            }
        }
        PaperTemplate::Hex => {
            for (a, b) in hex_lines(Rect::from_min_size(Pos2::ZERO, size), mm(5.0)) {
                out.push(Mark::Line { a, b, width: 0.3, color: GRID });
            }
        }
        PaperTemplate::IsoDots => {
            for center in iso_dots(Rect::from_min_size(Pos2::ZERO, size), mm(5.0)) {
                out.push(Mark::Dot { center, radius: 0.6, color: DOT });
            }
        }
        PaperTemplate::Calligraphy => {
            let x = mm(5.0);
            let mut base = mm(25.0) + 2.0 * x;
            let page = Rect::from_min_size(Pos2::ZERO, size);
            while base + x < size.y - mm(10.0) {
                for (y, width, color) in [
                    (base - 2.0 * x, 0.3, LINE_BLUE.gamma_multiply(0.6)),
                    (base - x, 0.35, MARGIN_RED.gamma_multiply(0.7)),
                    (base, 0.6, LINE_BLUE),
                    (base + x, 0.3, LINE_BLUE.gamma_multiply(0.6)),
                ] {
                    out.push(Mark::Line { a: Pos2::new(0.0, y), b: Pos2::new(size.x, y), width, color });
                }
                base += 4.5 * x;
            }
            // 55° slant guides every 15 mm.
            let dx = size.y / 55f32.to_radians().tan();
            let mut x0 = -dx;
            while x0 < size.x {
                if let Some((a, b)) = clip_segment(page, Pos2::new(x0, size.y), Pos2::new(x0 + dx, 0.0)) {
                    out.push(Mark::Line { a, b, width: 0.2, color: GRID.gamma_multiply(0.5) });
                }
                x0 += mm(15.0);
            }
        }
        PaperTemplate::Cornell => {
            let top = mm(25.0);
            let cue = mm(60.0);
            let bottom = size.y - mm(50.0);
            out.push(Mark::Line { a: Pos2::new(0.0, top), b: Pos2::new(size.x, top), width: 0.8, color: LINE_BLUE });
            out.push(Mark::Line { a: Pos2::new(cue, top), b: Pos2::new(cue, bottom), width: 0.8, color: LINE_BLUE });
            out.push(Mark::Line { a: Pos2::new(0.0, bottom), b: Pos2::new(size.x, bottom), width: 0.8, color: LINE_BLUE });
            let mut y = top + mm(8.0);
            while y < bottom - mm(2.0) {
                out.push(Mark::Line { a: Pos2::new(cue, y), b: Pos2::new(size.x, y), width: 0.4, color: LINE_BLUE });
                y += mm(8.0);
            }
        }
    }
    out
}

/// Draw template `t` into the page rect `page_rect` (screen) at `zoom`;
/// `night` adapts the colors to an inverted (dark) page.
pub fn paint_egui(painter: &Painter, page_rect: Rect, zoom: f32, t: PaperTemplate, night: bool) {
    let size = page_rect.size() / zoom.max(1e-3);
    let clip = painter.clip_rect();
    let tone = |c: Color32| if night { crate::canvas::paint::night_color(c) } else { c };
    for m in pattern(t, size) {
        match m {
            Mark::Line { a, b, width, color } => {
                let color = tone(color);
                let a = page_rect.min + a.to_vec2() * zoom;
                let b = page_rect.min + b.to_vec2() * zoom;
                if Rect::from_two_pos(a, b).expand(2.0).intersects(clip) {
                    painter.line_segment([a, b], Stroke::new((width * zoom).max(0.6), color));
                }
            }
            Mark::Dot { center, radius, color } => {
                let color = tone(color);
                let c = page_rect.min + center.to_vec2() * zoom;
                if clip.contains(c) {
                    painter.circle_filled(c, (radius * zoom).max(0.7), color);
                }
            }
        }
    }
}

/// Endless board background: paper over the whole canvas `rect` and the
/// template's pattern repeated without end, only where it is visible.
/// `origin` is the screen position of page point (0, 0). The grid gets
/// coarser when zoomed out (steps × 5) so it never turns into a gray
/// carpet, and every fifth line is a little stronger, like on Excalidraw.
pub fn paint_board(painter: &Painter, rect: Rect, origin: Pos2, zoom: f32, t: PaperTemplate, night: bool) {
    let tone = |c: Color32| if night { dark_mark(c) } else { c };
    painter.rect_filled(rect, 0.0, if night { BOARD_DARK_BG } else { Color32::WHITE });
    let zoom = zoom.max(1e-4);
    // Step in page points that is at least `min_px` on screen.
    let step_for = |base: f32, min_px: f32| {
        let mut step = base;
        while step * zoom < min_px {
            step *= 5.0;
        }
        step
    };
    // Page-space range shown.
    let lo = ((rect.min - origin) / zoom).to_pos2();
    let hi = ((rect.max - origin) / zoom).to_pos2();
    let first = |v: f32, step: f32| (v / step).floor() as i64;
    match t {
        PaperTemplate::Blank => {}
        PaperTemplate::Grid | PaperTemplate::Engineering => {
            let step = step_for(mm(5.0), 10.0);
            let line = |i: i64| {
                let major = i.rem_euclid(5) == 0;
                let c = if major { GRID.gamma_multiply(1.6) } else { GRID };
                Stroke::new(if major { 1.0 } else { 0.6 }, tone(c))
            };
            for i in first(lo.x, step)..=first(hi.x, step) + 1 {
                let x = origin.x + i as f32 * step * zoom;
                painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], line(i));
            }
            for i in first(lo.y, step)..=first(hi.y, step) + 1 {
                let y = origin.y + i as f32 * step * zoom;
                painter.line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)], line(i));
            }
        }
        PaperTemplate::Dots => {
            // Dark board: sparser, small fixed dots (they do not grow when
            // zoomed in).
            let step = step_for(mm(5.0), if night { 18.0 } else { 14.0 });
            let r = if night { 1.0 } else { (0.6 * zoom).clamp(0.8, 2.2) };
            for j in first(lo.y, step)..=first(hi.y, step) + 1 {
                let y = origin.y + j as f32 * step * zoom;
                for i in first(lo.x, step)..=first(hi.x, step) + 1 {
                    let x = origin.x + i as f32 * step * zoom;
                    painter.circle_filled(Pos2::new(x, y), r, tone(DOT));
                }
            }
        }
        PaperTemplate::Graph => {
            let step = step_for(mm(1.0), 8.0);
            let line = |i: i64| {
                let c = if i.rem_euclid(10) == 0 { GRAPH.gamma_multiply(2.0) } else if i.rem_euclid(5) == 0 { GRAPH.gamma_multiply(1.4) } else { GRAPH };
                Stroke::new(if i.rem_euclid(10) == 0 { 1.0 } else { 0.6 }, tone(c))
            };
            for i in first(lo.x, step)..=first(hi.x, step) + 1 {
                let x = origin.x + i as f32 * step * zoom;
                painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], line(i));
            }
            for i in first(lo.y, step)..=first(hi.y, step) + 1 {
                let y = origin.y + i as f32 * step * zoom;
                painter.line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)], line(i));
            }
        }
        PaperTemplate::Isometric => {
            let step = step_for(mm(5.0), 12.0);
            for (a, b) in iso_lines(Rect::from_min_max(lo, hi), step) {
                painter.line_segment([origin + a.to_vec2() * zoom, origin + b.to_vec2() * zoom], Stroke::new(0.7, tone(GRID)));
            }
        }
        PaperTemplate::Hex => {
            let side = step_for(mm(5.0), 12.0);
            for (a, b) in hex_lines(Rect::from_min_max(lo, hi), side) {
                painter.line_segment([origin + a.to_vec2() * zoom, origin + b.to_vec2() * zoom], Stroke::new(0.7, tone(GRID)));
            }
        }
        PaperTemplate::IsoDots => {
            let step = step_for(mm(5.0), if night { 18.0 } else { 14.0 });
            let r = if night { 1.0 } else { (0.6 * zoom).clamp(0.8, 2.2) };
            for p in iso_dots(Rect::from_min_max(lo, hi).expand(step), step) {
                painter.circle_filled(origin + p.to_vec2() * zoom, r, tone(DOT));
            }
        }
        PaperTemplate::Music => {
            // Staves repeat every 16 mm.
            let pitch = mm(16.0);
            if pitch * zoom >= 10.0 {
                for j in first(lo.y, pitch)..=first(hi.y, pitch) + 1 {
                    for k in 0..5 {
                        let y = origin.y + (j as f32 * pitch + mm(2.0) * k as f32) * zoom;
                        painter.line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)], Stroke::new(0.7, tone(STAFF)));
                    }
                }
            }
        }
        PaperTemplate::Lined
        | PaperTemplate::LinedNarrow
        | PaperTemplate::LinedWide
        | PaperTemplate::Gregg
        | PaperTemplate::Pitman
        | PaperTemplate::Calligraphy
        | PaperTemplate::Cornell => {
            let base = match t {
                PaperTemplate::LinedNarrow => mm(6.35),
                PaperTemplate::LinedWide => mm(10.0),
                PaperTemplate::Gregg => mm(8.7),
                PaperTemplate::Calligraphy => mm(5.0),
                _ => mm(8.0),
            };
            let step = step_for(base, 8.0);
            for j in first(lo.y, step)..=first(hi.y, step) + 1 {
                let y = origin.y + j as f32 * step * zoom;
                painter.line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)], Stroke::new(0.7, tone(LINE_BLUE)));
            }
        }
    }
}

/// Background of a dark board (Excalidraw's dark canvas is the same #121212).
pub const BOARD_DARK_BG: Color32 = Color32::from_rgb(18, 18, 18);

/// A template mark on the dark board: faint white (a few % over the
/// background, like Excalidraw's dark grid) instead of inverted gray,
/// which shone too much.
pub fn dark_mark(c: Color32) -> Color32 {
    let a = (c.a() as f32 * 0.11).round().clamp(6.0, 34.0) as u8;
    Color32::from_white_alpha(a)
}

/// Draw template `t` into `pixmap` at `scale` pixels per point.
pub fn paint_pixmap(pixmap: &mut tiny_skia::Pixmap, scale: f32, size: Vec2, t: PaperTemplate) {
    paint_pixmap_on(pixmap, scale, size, t, false);
}

/// `paint_pixmap`, with `night` colors (for a dark board).
pub fn paint_pixmap_on(pixmap: &mut tiny_skia::Pixmap, scale: f32, size: Vec2, t: PaperTemplate, night: bool) {
    use tiny_skia::{FillRule, LineCap, Paint, PathBuilder, Stroke as SkStroke, Transform};
    let paint_for = |c: Color32| {
        let c = if night { dark_mark(c) } else { c };
        let mut paint = Paint::default();
        // Color32 is premultiplied; tiny-skia's setter wants straight alpha.
        let [r, g, b, a] = c.to_srgba_unmultiplied();
        paint.set_color_rgba8(r, g, b, a);
        paint.anti_alias = true;
        paint
    };
    for m in pattern(t, size) {
        match m {
            Mark::Line { a, b, width, color } => {
                let mut pb = PathBuilder::new();
                pb.move_to(a.x * scale, a.y * scale);
                pb.line_to(b.x * scale, b.y * scale);
                if let Some(path) = pb.finish() {
                    let stroke = SkStroke { width: (width * scale).max(0.6), line_cap: LineCap::Butt, ..Default::default() };
                    pixmap.stroke_path(&path, &paint_for(color), &stroke, Transform::identity(), None);
                }
            }
            Mark::Dot { center, radius, color } => {
                if let Some(path) = PathBuilder::from_circle(center.x * scale, center.y * scale, (radius * scale).max(0.7)) {
                    pixmap.fill_path(&path, &paint_for(color), FillRule::Winding, Transform::identity(), None);
                }
            }
        }
    }
}

/// PDF content stream (operators) that draws template `t` on a page of
/// `size` points, in PDF user space. Empty for `Blank`.
///
/// Colors are pre-blended over white paper (no transparency groups needed);
/// dots are zero-length round-capped lines (the PDF imaging model paints
/// those as filled circles), which keeps a dotted page small.
pub fn pdf_content(t: PaperTemplate, size: Vec2) -> String {
    pdf_content_on(t, size, false)
}

/// `pdf_content`; with `night` the colors are inverted and blended over
/// [`BOARD_DARK_BG`] (a dark board).
pub fn pdf_content_on(t: PaperTemplate, size: Vec2, night: bool) -> String {
    use std::fmt::Write as _;
    let marks = pattern(t, size);
    if marks.is_empty() {
        return String::new();
    }
    // Color32 is premultiplied.
    let over_white = |c: Color32| {
        if night {
            let c = dark_mark(c);
            let a = c.a() as f32 / 255.0;
            let ch = |v: u8, bg: u8| ((v as f32 + bg as f32 * (1.0 - a)) / 255.0).clamp(0.0, 1.0);
            return (ch(c.r(), BOARD_DARK_BG.r()), ch(c.g(), BOARD_DARK_BG.g()), ch(c.b(), BOARD_DARK_BG.b()));
        }
        let a = c.a() as f32 / 255.0;
        let ch = |v: u8| ((v as f32 + 255.0 * (1.0 - a)) / 255.0).clamp(0.0, 1.0);
        (ch(c.r()), ch(c.g()), ch(c.b()))
    };
    let mut s = String::from("q\n");
    let mut current: Option<(Color32, f32, bool)> = None;
    for m in &marks {
        let (color, width, dot) = match *m {
            Mark::Line { width, color, .. } => (color, width, false),
            Mark::Dot { radius, color, .. } => (color, radius * 2.0, true),
        };
        if current != Some((color, width, dot)) {
            let (r, g, b) = over_white(color);
            let cap = if dot { 1 } else { 0 };
            let _ = writeln!(s, "{r:.3} {g:.3} {b:.3} RG {width:.2} w {cap} J");
            current = Some((color, width, dot));
        }
        match *m {
            Mark::Line { a, b, .. } => {
                let _ = writeln!(s, "{:.2} {:.2} m {:.2} {:.2} l S", a.x, size.y - a.y, b.x, size.y - b.y);
            }
            Mark::Dot { center, .. } => {
                let (x, y) = (center.x, size.y - center.y);
                let _ = writeln!(s, "{x:.2} {y:.2} m {x:.2} {y:.2} l S");
            }
        }
    }
    s.push_str("Q\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const A4: Vec2 = Vec2::new(595.0, 842.0);

    #[test]
    fn pdf_content_is_balanced_and_flipped() {
        assert!(pdf_content(PaperTemplate::Blank, A4).is_empty());
        for t in ALL.into_iter().skip(1) {
            let c = pdf_content(t, A4);
            assert!(c.starts_with("q\n") && c.ends_with("Q\n"), "{t:?}");
            assert!(c.contains(" S\n"));
            assert!(!c.contains("NaN") && !c.contains("inf"));
        }
        // First ruled line is 25 mm below the top: y = 842 - 70.87.
        let lined = pdf_content(PaperTemplate::Lined, A4);
        assert!(lined.contains("771.13"), "{}", &lined[..200.min(lined.len())]);
    }

    /// `cargo test --release paper_sheet -- --ignored`: all templates side by
    /// side in docs/screenshots/paper.png.
    #[test]
    #[ignore]
    fn paper_sheet() {
        let (cols, scale, gap) = (8u32, 0.42f32, 14u32);
        let (w, h) = ((A4.x * scale) as u32, (A4.y * scale) as u32);
        let rows = (ALL.len() as u32).div_ceil(cols);
        let mut sheet = tiny_skia::Pixmap::new(cols * (w + gap) + gap, rows * (h + gap) + gap).unwrap();
        sheet.fill(tiny_skia::Color::from_rgba8(232, 234, 238, 255));
        for (i, t) in ALL.into_iter().enumerate() {
            let mut page = tiny_skia::Pixmap::new(w, h).unwrap();
            page.fill(tiny_skia::Color::WHITE);
            paint_pixmap(&mut page, scale, A4, t);
            let (c, r) = (i as u32 % cols, i as u32 / cols);
            sheet.draw_pixmap((gap + c * (w + gap)) as i32, (gap + r * (h + gap)) as i32, page.as_ref(), &tiny_skia::PixmapPaint::default(), tiny_skia::Transform::identity(), None);
        }
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/screenshots/paper.png");
        sheet.save_png(&out).unwrap();
        println!("wrote {}", out.display());
    }

    #[test]
    fn colors_are_valid_premultiplied() {
        for c in [LINE_BLUE, MARGIN_RED, GRID, DOT, GRAPH, ENGINEERING, STAFF] {
            assert!(c.r() <= c.a() && c.g() <= c.a() && c.b() <= c.a(), "{c:?}");
        }
    }

    #[test]
    fn every_template_stays_on_the_page() {
        let page = Rect::from_min_size(Pos2::ZERO, A4).expand(0.01);
        for t in ALL.into_iter().skip(1) {
            let marks = pattern(t, A4);
            assert!(marks.len() > 10, "{t:?}");
            for m in marks {
                match m {
                    Mark::Line { a, b, .. } => assert!(page.contains(a) && page.contains(b), "{t:?} {a:?} {b:?}"),
                    Mark::Dot { center, .. } => assert!(page.contains(center), "{t:?}"),
                }
            }
        }
        // Hexagon edges have the side length unless clipped.
        let full = hex_lines(Rect::from_min_size(Pos2::ZERO, A4), mm(5.0));
        let mut inner = full.iter().filter(|(a, b)| a.x > 20.0 && b.x > 20.0 && a.x < 500.0 && b.x < 500.0 && a.y > 20.0 && b.y > 20.0 && a.y < 800.0 && b.y < 800.0);
        assert!(inner.clone().count() > 100);
        assert!(inner.all(|(a, b)| (a.distance(*b) - mm(5.0)).abs() < 0.01));
    }

    #[test]
    fn isometric_lines_stay_on_the_page() {
        let r = Rect::from_min_size(Pos2::ZERO, A4);
        let lines = iso_lines(r, mm(5.0));
        assert!(lines.len() > 100);
        for (a, b) in lines {
            for p in [a, b] {
                assert!(r.expand(0.01).contains(p), "{p:?}");
            }
            // Vertical or ±30°.
            let d = b - a;
            let angle = d.y.atan2(d.x).to_degrees().rem_euclid(180.0);
            assert!([30.0f32, 90.0, 150.0].iter().any(|t| (angle - t).abs() < 0.1), "{angle}");
        }
    }

    #[test]
    fn pixmap_draws_something() {
        let mut p = tiny_skia::Pixmap::new(100, 140).unwrap();
        p.fill(tiny_skia::Color::WHITE);
        paint_pixmap(&mut p, 100.0 / A4.x, A4, PaperTemplate::Grid);
        assert!(p.data().chunks_exact(4).any(|px| px[0] < 250));
    }
}
