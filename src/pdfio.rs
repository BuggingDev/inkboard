// SPDX-License-Identifier: GPL-3.0-or-later
//! PDF loading and saving (lopdf).
//!
//! Loading: every page becomes a `Page` with `PageSource::Pdf { index, id }`.
//! Annotations InkBoard can edit (Ink, Square, Circle, Line, Polygon,
//! PolyLine, FreeText, Highlight, and our own `/InkBoard` metadata) are
//! imported into `Page::annotations` and their object ids recorded in
//! `Page::imported`; others become read-only `Overlay`s and stay untouched
//! in the file.
//!
//! Saving (`save_document`) always starts again from the *original* bytes
//! (`Document::base_bytes`, or an empty PDF for a new notebook) and writes
//! the model into it, so repeated saves never accumulate and the in-memory
//! model (page sources, imported ids, undo history) stays valid after a
//! save:
//! * page tree: rebuilt from `doc.pages` when pages were inserted, deleted,
//!   duplicated or reordered (`Document::page_structure_changed`) -
//!   inherited attributes (Resources, MediaBox, CropBox, Rotate) are copied
//!   into each page, the second and later uses of a source page get a copy
//!   of its page dictionary, unreferenced objects are pruned;
//! * blank pages: new page objects with `/MediaBox [0 0 w h]` and a content
//!   stream from `paper::pdf_content` (the paper template is part of the
//!   file);
//! * `/Annots`: the page's non-imported annotations are kept, imported ones
//!   are dropped and every model annotation is written with an appearance
//!   stream (`/AP /N`) plus `/InkBoard` metadata (exact width, opacity,
//!   per-point pressure) so they round-trip losslessly;
//! * the file is written to `<name>.pdf.tmp` and renamed over the target
//!   (atomic on the same file system).

use std::path::Path;
use std::sync::Arc;

use crate::model::PaperTemplate;

use egui::{Color32, Pos2, Rect};
use lopdf::{Dictionary, Document as LoDoc, Object, ObjectId, Stream, StringFormat};

use crate::ink::simplify::simplify_stroke_keeping_pressure;
use crate::i18n::{tr, trf};
use crate::model::{
    new_page_uid, Annotation, Document, InkPoint, Kind, MeasureConfig, Overlay, OverlayKind, Page, PageGeom,
    PageSource, Unit,
};

pub struct LoadResult {
    pub doc: Document,
    pub warnings: Vec<String>,
}

/// Result of a successful save.
#[derive(Debug, Default)]
pub struct SaveOutcome {
    pub bytes_written: usize,
    pub warnings: Vec<String>,
}

pub fn load_pdf(path: &Path) -> Result<LoadResult, String> {
    let bytes = std::fs::read(path).map_err(|e| trf("Dosya okunamadı: {}", &[&e]))?;
    load_pdf_bytes(path.to_path_buf(), bytes)
}

pub fn load_pdf_bytes(path: std::path::PathBuf, bytes: Vec<u8>) -> Result<LoadResult, String> {
    let lo = LoDoc::load_mem(&bytes).map_err(|e| trf("PDF açılamadı: {}", &[&e]))?;
    if lo.is_encrypted() {
        return Err(tr("Şifreli PDF desteklenmiyor. Lütfen şifresiz bir kopya açın.").into());
    }

    let title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(tr("Adsız"))
        .to_string();

    let mut warnings = Vec::new();
    let mut pages = Vec::new();
    let measure = read_measure(&lo);

    let mut page_nums: Vec<u32> = lo.get_pages().keys().copied().collect();
    page_nums.sort_unstable();

    for (index, page_num) in page_nums.iter().enumerate() {
        let page_id = lo.get_pages()[page_num];
        let page_dict = lo.get_dictionary(page_id).map_err(|e| trf("Sayfa okunamadı: {}", &[&e]))?;
        let geom = page_geom(&lo, page_dict);
        let (annots, overlays, src_ids) = parse_page_annots(&lo, page_dict, &geom, &mut warnings);
        pages.push(Page {
            uid: new_page_uid(),
            source: PageSource::Pdf { index, id: Some(page_id) },
            geom,
            annotations: annots,
            overlays,
            imported: src_ids,
            ocr: Vec::new(),
        });
    }
    if pages.is_empty() {
        return Err(tr("PDF'de sayfa yok.").into());
    }

    // A board saved by InkBoard: its page background is drawn endlessly again.
    let board = read_board(&lo);
    let mut board_dark = false;
    if let (Some((template, dark)), [page]) = (board, pages.as_mut_slice()) {
        page.source = PageSource::Blank { template };
        board_dark = dark;
        if dark {
            // Saved as shown; the model keeps the light colors.
            for a in &mut page.annotations {
                a.color = crate::canvas::paint::night_color(a.color);
            }
        }
    }
    let doc = Document {
        path: Some(path),
        base_bytes: Arc::new(bytes.clone()),
        render_bytes: Arc::new(bytes),
        board: board.is_some() && pages.len() == 1,
        board_dark,
        uid: crate::model::new_page_uid(),
        pages,
        measure,
        dirty: false,
        generation: 0,
        title,
    };

    Ok(LoadResult { doc, warnings })
}

/// One entry of the PDF's outline (bookmarks).
#[derive(Clone, Debug)]
pub struct OutlineEntry {
    pub level: usize,
    pub title: String,
    /// 0-based page index in the PDF.
    pub page: usize,
}

/// The PDF's bookmarks, in order (empty when it has none).
pub fn read_outline(bytes: &[u8]) -> Vec<OutlineEntry> {
    let Ok(lo) = LoDoc::load_mem(bytes) else { return Vec::new() };
    let Ok(toc) = lo.get_toc() else { return Vec::new() };
    toc.toc
        .into_iter()
        .filter(|t| t.page >= 1)
        .map(|t| OutlineEntry { level: t.level.max(1), title: t.title.trim().to_string(), page: t.page - 1 })
        .collect()
}

/// A page attribute, looked up through the page tree when the page does not
/// set it itself (MediaBox, CropBox, Rotate and Resources are inheritable,
/// PDF 32000 7.7.3.4).
fn inherited<'a>(lo: &'a LoDoc, page: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    if let Ok(v) = page.get(key) {
        return Some(v);
    }
    let mut parent = page.get(b"Parent").ok().and_then(|o| o.as_reference().ok());
    for _ in 0..32 {
        let pd = lo.get_dictionary(parent?).ok()?;
        if let Ok(v) = pd.get(key) {
            return Some(v);
        }
        parent = pd.get(b"Parent").ok().and_then(|o| o.as_reference().ok());
    }
    None
}

/// `bytes` with every PDF page's `/Rotate` set to what the document shows
/// (after the user rotated pages), so rasterizing matches the model. The
/// bytes are returned unchanged when no page differs.
pub fn with_rotations(bytes: &Arc<Vec<u8>>, pages: &[Page]) -> Result<Arc<Vec<u8>>, String> {
    if bytes.is_empty() || !pages.iter().any(|p| p.source.pdf_index().is_some()) {
        return Ok(bytes.clone());
    }
    let mut lo = LoDoc::load_mem(bytes).map_err(|e| e.to_string())?;
    let ids: Vec<ObjectId> = lo.get_pages().values().copied().collect();
    let mut changed = false;
    for page in pages {
        let Some(&id) = page.source.pdf_index().and_then(|i| ids.get(i)) else { continue };
        let current = match lo.get_dictionary(id) {
            Ok(d) => page_geom(&lo, d).rot,
            Err(_) => continue,
        };
        if current != page.geom.rot {
            if let Ok(d) = lo.get_dictionary_mut(id) {
                d.set("Rotate", Object::Integer(page.geom.rot as i64));
                changed = true;
            }
        }
    }
    if !changed {
        return Ok(bytes.clone());
    }
    let mut out = Vec::new();
    lo.save_to(&mut out).map_err(|e| e.to_string())?;
    Ok(Arc::new(out))
}

fn page_geom(lo: &LoDoc, page: &Dictionary) -> PageGeom {
    let media = rect_from_obj(lo, inherited(lo, page, b"MediaBox")).unwrap_or([0.0, 0.0, 595.0, 842.0]);
    let crop = rect_from_obj(lo, inherited(lo, page, b"CropBox")).unwrap_or(media);
    // Intersect crop with media, matching hayro.
    let x0 = crop[0].max(media[0]);
    let y0 = crop[1].max(media[1]);
    let x1 = crop[2].min(media[2]);
    let y1 = crop[3].min(media[3]);
    let (crop_x0, crop_y0, crop_x1, crop_y1) = if x1 > x0 && y1 > y0 {
        (x0, y0, x1, y1)
    } else {
        (media[0], media[1], media[2], media[3])
    };
    let mut crop_w = (crop_x1 - crop_x0).abs();
    let mut crop_h = (crop_y1 - crop_y0).abs();
    if crop_w < 1.0 || crop_h < 1.0 {
        crop_w = 595.0;
        crop_h = 842.0;
    }
    let rot = inherited(lo, page, b"Rotate")
        .and_then(|o| match o {
            Object::Reference(id) => lo.get_object(*id).ok(),
            o => Some(o),
        })
        .and_then(|o| o.as_i64().ok().or_else(|| o.as_float().ok().map(|f| f as i64)))
        .unwrap_or(0);
    let rot = (((rot % 360) + 360) % 360) as u16;
    let rot = match rot {
        90 | 180 | 270 => rot,
        _ => 0,
    };
    PageGeom {
        crop_x0,
        crop_y0,
        crop_w,
        crop_h,
        rot,
    }
}

fn rect_from_obj(lo: &LoDoc, obj: Option<&Object>) -> Option<[f32; 4]> {
    let obj = obj?;
    let arr = match obj {
        Object::Array(a) => a.clone(),
        Object::Reference(id) => lo.get_object(*id).ok()?.as_array().ok()?.clone(),
        _ => return None,
    };
    if arr.len() != 4 { return None; }
    let mut v = [0f32; 4];
    for i in 0..4 { v[i] = as_f32(&arr[i])?; }
    // normalize
    let x0 = v[0].min(v[2]);
    let y0 = v[1].min(v[3]);
    let x1 = v[0].max(v[2]);
    let y1 = v[1].max(v[3]);
    Some([x0, y0, x1, y1])
}

fn as_f32(o: &Object) -> Option<f32> {
    match o {
        Object::Integer(i) => Some(*i as f32),
        Object::Real(f) => Some(*f as f32),
        Object::Reference(_) => None,
        _ => None,
    }
}

fn as_f32_lo(lo: &LoDoc, o: &Object) -> Option<f32> {
    match o {
        Object::Reference(id) => as_f32(lo.get_object(*id).ok()?),
        _ => as_f32(o),
    }
}

fn name_str(o: &Object) -> Option<String> {
    match o {
        Object::Name(n) => Some(String::from_utf8_lossy(n).to_string()),
        _ => None,
    }
}

fn dict_get<'a>(lo: &'a LoDoc, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    let obj = dict.get(key).ok()?;
    match obj {
        Object::Reference(id) => lo.get_object(*id).ok(),
        _ => Some(obj),
    }
}

fn dict_get_owned(lo: &LoDoc, dict: &Dictionary, key: &[u8]) -> Option<Object> {
    let obj = dict.get(key).ok()?;
    Some(match obj {
        Object::Reference(id) => lo.get_object(*id).ok()?.clone(),
        _ => obj.clone(),
    })
}

fn parse_page_annots(
    lo: &LoDoc,
    page: &Dictionary,
    geom: &PageGeom,
    warnings: &mut Vec<String>,
) -> (Vec<Annotation>, Vec<Overlay>, Vec<(u32, u16)>) {
    let mut out = Vec::new();
    let mut overlays = Vec::new();
    let mut removed = Vec::new();

    let annots_obj = match page.get(b"Annots") {
        Ok(o) => o.clone(),
        Err(_) => return (out, overlays, removed),
    };
    let annots = match annots_obj {
        Object::Array(a) => a,
        Object::Reference(id) => match lo.get_object(id) {
            Ok(Object::Array(a)) => a.clone(),
            _ => return (out, overlays, removed),
        },
        _ => return (out, overlays, removed),
    };

    for a in annots {
        let id = match a {
            Object::Reference(id) => id,
            _ => continue,
        };
        let dict = match lo.get_dictionary(id) {
            Ok(d) => d,
            Err(_) => continue,
        };
        let subtype = dict_get(lo, dict, b"Subtype").and_then(name_str).unwrap_or_default();
        match subtype.as_str() {
            "Ink" | "Square" | "Circle" | "Line" | "Polygon" | "PolyLine" | "FreeText" | "Highlight" | "Stamp" => {
                if let Some(mut ann) = parse_supported_annot(lo, dict, geom, &subtype) {
                    ann.source = Some(id);
                    removed.push(id);
                    out.push(ann);
                } else {
                    // If we can't parse it, keep as overlay hint but do NOT remove original.
                    if let Some(ov) = parse_overlay_annot(lo, dict, geom, &subtype) {
                        overlays.push(ov);
                    }
                }
            }
            "Underline" | "StrikeOut" | "Squiggly" | "Text" | "Caret" | "FileAttachment" => {
                if let Some(ov) = parse_overlay_annot(lo, dict, geom, &subtype) {
                    overlays.push(ov);
                }
                // Do not remove.
            }
            _ => {
                // Unsupported: keep in file (do not remove). Try overlay if it has a rect.
                if let Some(ov) = parse_overlay_annot(lo, dict, geom, &subtype) {
                    overlays.push(ov);
                }
            }
        }
    }

    let _ = warnings;
    (out, overlays, removed)
}

fn parse_color(lo: &LoDoc, dict: &Dictionary) -> Color32 {
    let Some(Object::Array(arr)) = dict_get_owned(lo, dict, b"C") else {
        return Color32::from_rgb(220, 50, 47);
    };
    let nums: Vec<f32> = arr.iter().filter_map(|o| as_f32_lo(lo, o)).collect();
    match nums.len() {
        1 => {
            let g = (nums[0].clamp(0.0, 1.0) * 255.0) as u8;
            Color32::from_rgb(g, g, g)
        }
        3 => Color32::from_rgb(
            (nums[0].clamp(0.0, 1.0) * 255.0) as u8,
            (nums[1].clamp(0.0, 1.0) * 255.0) as u8,
            (nums[2].clamp(0.0, 1.0) * 255.0) as u8,
        ),
        4 => {
            // CMYK rough conversion
            let c = nums[0]; let m = nums[1]; let y = nums[2]; let k = nums[3];
            let r = (255.0 * (1.0 - c) * (1.0 - k)).clamp(0.0, 255.0) as u8;
            let g = (255.0 * (1.0 - m) * (1.0 - k)).clamp(0.0, 255.0) as u8;
            let b = (255.0 * (1.0 - y) * (1.0 - k)).clamp(0.0, 255.0) as u8;
            Color32::from_rgb(r, g, b)
        }
        _ => Color32::from_rgb(220, 50, 47),
    }
}

fn parse_opacity(lo: &LoDoc, dict: &Dictionary) -> f32 {
    dict_get(lo, dict, b"CA")
        .and_then(|o| as_f32_lo(lo, o))
        .unwrap_or(1.0)
        .clamp(0.05, 1.0)
}

fn parse_width(lo: &LoDoc, dict: &Dictionary) -> f32 {
    // Try /BS/W then Border[2]
    if let Some(bs) = dict_get_owned(lo, dict, b"BS") {
        if let Object::Dictionary(d) = bs {
            if let Some(w) = d.get(b"W").ok().and_then(|o| as_f32_lo(lo, o)) {
                return w.max(0.2);
            }
        }
    }
    if let Some(Object::Array(arr)) = dict_get_owned(lo, dict, b"Border") {
        if arr.len() >= 3 {
            if let Some(w) = as_f32_lo(lo, &arr[2]) { return w.max(0.2); }
        }
    }
    1.5
}

fn parse_rect(lo: &LoDoc, dict: &Dictionary, geom: &PageGeom) -> Option<Rect> {
    let arr = rect_from_obj(lo, dict.get(b"Rect").ok())?;
    let p0 = geom.to_display(Pos2::new(arr[0], arr[1]));
    let p1 = geom.to_display(Pos2::new(arr[2], arr[3]));
    Some(Rect::from_min_max(
        Pos2::new(p0.x.min(p1.x), p0.y.min(p1.y)),
        Pos2::new(p0.x.max(p1.x), p0.y.max(p1.y)),
    ))
}

fn parse_quadpoints(lo: &LoDoc, dict: &Dictionary, geom: &PageGeom) -> Vec<Rect> {
    let Some(Object::Array(arr)) = dict_get_owned(lo, dict, b"QuadPoints") else { return Vec::new(); };
    let nums: Vec<f32> = arr.iter().filter_map(|o| as_f32_lo(lo, o)).collect();
    let mut rects = Vec::new();
    for q in nums.chunks(8) {
        if q.len() != 8 { continue; }
        let mut r = Rect::NOTHING;
        for i in 0..4 {
            let p = geom.to_display(Pos2::new(q[i * 2], q[i * 2 + 1]));
            r.extend_with(p);
        }
        if r.is_finite() && r.width() > 0.0 && r.height() > 0.0 {
            rects.push(r);
        }
    }
    rects
}

fn parse_overlay_annot(lo: &LoDoc, dict: &Dictionary, geom: &PageGeom, subtype: &str) -> Option<Overlay> {
    let rects = {
        let qp = parse_quadpoints(lo, dict, geom);
        if !qp.is_empty() { qp } else { parse_rect(lo, dict, geom).into_iter().collect() }
    };
    if rects.is_empty() { return None; }
    let color = parse_color(lo, dict);
    let kind = match subtype {
        "Underline" => OverlayKind::Underline,
        "StrikeOut" => OverlayKind::StrikeOut,
        "Squiggly" => OverlayKind::Squiggly,
        "Text" => OverlayKind::Note,
        _ => OverlayKind::Other,
    };
    let label = dict_get(lo, dict, b"Contents")
        .and_then(|o| decode_pdf_text_obj(lo, o))
        .unwrap_or_default();
    Some(Overlay { rects, color, kind, label })
}

fn decode_pdf_text_obj(_lo: &LoDoc, o: &Object) -> Option<String> {
    match o {
        Object::String(bytes, _) => Some(decode_pdf_text(bytes)),
        _ => None,
    }
}

fn decode_pdf_text(bytes: &[u8]) -> String {
    // UTF-16BE BOM
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let units: Vec<u16> = bytes[2..]
            .chunks(2)
            .filter_map(|c| if c.len() == 2 { Some(u16::from_be_bytes([c[0], c[1]])) } else { None })
            .collect();
        return String::from_utf16_lossy(&units);
    }
    // PDFDocEncoding-ish / Latin-1 fallback
    bytes.iter().map(|&b| b as char).collect()
}

fn parse_supported_annot(lo: &LoDoc, dict: &Dictionary, geom: &PageGeom, subtype: &str) -> Option<Annotation> {
    let color = parse_color(lo, dict);
    let opacity = parse_opacity(lo, dict);
    let width = parse_width(lo, dict);
    let nm = dict_get(lo, dict, b"NM").and_then(|o| decode_pdf_text_obj(lo, o));

    // InkBoard metadata
    let meta = dict_get_owned(lo, dict, b"InkBoard").and_then(|o| match o { Object::Dictionary(d) => Some(d), _ => None });
    let meta_kind = meta.as_ref().and_then(|d| d.get(b"Kind").ok()).and_then(name_str);
    let meta_width = meta.as_ref().and_then(|d| d.get(b"Width").ok()).and_then(|o| as_f32_lo(lo, o));
    let meta_opacity = meta.as_ref().and_then(|d| d.get(b"Opacity").ok()).and_then(|o| as_f32_lo(lo, o));
    let meta_highlighter = meta.as_ref().and_then(|d| d.get(b"Highlighter").ok()).and_then(|o| match o { Object::Boolean(b) => Some(*b), _ => None }).unwrap_or(false);
    let meta_unit = meta.as_ref().and_then(|d| d.get(b"Unit").ok()).and_then(name_str);
    let meta_upp = meta.as_ref().and_then(|d| d.get(b"UPP").ok()).and_then(|o| as_f32_lo(lo, o));
    let meta_font = meta.as_ref().and_then(|d| d.get(b"FontSize").ok()).and_then(|o| as_f32_lo(lo, o));
    let meta_arrows = meta.as_ref().and_then(|d| d.get(b"Arrows").ok()).and_then(|o| o.as_i64().ok()).unwrap_or(0);

    let width = meta_width.unwrap_or(width);
    let opacity = meta_opacity.unwrap_or(opacity);

    let kind = match (subtype, meta_kind.as_deref()) {
        ("Ink", _) | (_, Some("Ink")) => {
            let mut pts = parse_ink_list(lo, dict, geom);
            if pts.is_empty() { return None; }
            // pressure metadata
            if let Some(Object::Array(arr)) = meta.as_ref().and_then(|d| d.get(b"Pressure").ok()).cloned() {
                let pressures: Vec<f32> = arr.iter().filter_map(|o| as_f32_lo(lo, o)).collect();
                if pressures.len() == pts.len() {
                    for (p, pr) in pts.iter_mut().zip(pressures) { p.pressure = pr.clamp(0.0, 1.0); }
                }
            }
            // Collapse piled-up samples only after the pressure array has been
            // aligned by index; dedupe keeps the highest pressure per spot.
            pts = crate::ink::smooth::dedupe_ink_points(&pts, 0.1);
            // Simplify a touch to keep loading fast, but never drop the
            // samples that carry the pressure extremes.
            pts = simplify_stroke_keeping_pressure(&pts, 0.15);
            // `/IT /InkHighlight` is written by other readers for highlighter
            // ink; honour it when our own metadata is absent.
            let it_highlighter = dict_get(lo, dict, b"IT")
                .and_then(name_str)
                .is_some_and(|n| n == "InkHighlight");
            Kind::Ink { points: pts, highlighter: meta_highlighter || it_highlighter }
        }
        ("Square", _) | (_, Some("Rectangle")) => Kind::Rect { rect: parse_shape_rect(lo, dict, geom, width)? },
        ("Circle", _) | (_, Some("Ellipse")) => Kind::Ellipse { rect: parse_shape_rect(lo, dict, geom, width)? },
        ("Line", Some("Measure")) => {
            let (a, b) = parse_line_points(lo, dict, geom)?;
            let unit = Unit::from_name(meta_unit.as_deref().unwrap_or("mm"));
            let units_per_point = meta_upp.unwrap_or_else(|| unit.default_units_per_point());
            Kind::Measure { a, b, unit, units_per_point }
        }
        ("Line", _) | (_, Some("Line")) => {
            let (a, b) = parse_line_points(lo, dict, geom)?;
            Kind::Line { a, b, start_arrow: (meta_arrows & 1) != 0, end_arrow: (meta_arrows & 2) != 0 }
        }
        ("Stamp", Some("Image")) => {
            let id = meta.as_ref().and_then(|d| d.get(b"Data").ok()).and_then(|o| o.as_reference().ok())?;
            let stream = lo.get_object(id).ok()?.as_stream().ok()?;
            let bytes = stream.decompressed_content().unwrap_or_else(|_| stream.content.clone());
            let image = crate::model::ImageBytes::new(bytes).ok()?;
            Kind::Image { rect: parse_rect(lo, dict, geom)?, image }
        }
        ("Polygon", Some("Area")) => {
            let points = parse_vertices(lo, dict, geom);
            if points.len() < 3 { return None; }
            let unit = Unit::from_name(meta_unit.as_deref().unwrap_or("mm"));
            let units_per_point = meta_upp.unwrap_or_else(|| unit.default_units_per_point());
            Kind::Area { points, unit, units_per_point }
        }
        ("Polygon", _) | ("PolyLine", _) | (_, Some("Polygon")) => {
            let pts = parse_vertices(lo, dict, geom);
            if pts.len() < 2 { return None; }
            let closed = subtype == "Polygon" || meta_kind.as_deref() == Some("Polygon");
            Kind::Polygon { points: pts, closed }
        }
        ("Highlight", _) | (_, Some("Highlight")) => {
            let rects = parse_quadpoints(lo, dict, geom);
            let rects = if rects.is_empty() { parse_rect(lo, dict, geom).into_iter().collect() } else { rects };
            if rects.is_empty() { return None; }
            Kind::Highlight { rects }
        }
        ("FreeText", _) | (_, Some("Text")) => {
            // `/RD` (ours, and PDF 1.5 writers) separates the padded /Rect
            // from the text box; without it /Rect is the box.
            let rect = parse_shape_rect(lo, dict, geom, 0.0)?;
            let text = dict_get(lo, dict, b"Contents").and_then(|o| decode_pdf_text_obj(lo, o)).unwrap_or_default();
            let font_size = meta_font.or_else(|| parse_font_size_from_da(lo, dict)).unwrap_or(14.0);
            Kind::Text { rect, text, font_size }
        }
        ("Stamp", _) => {
            let rect = parse_rect(lo, dict, geom)?;
            let text = dict_get(lo, dict, b"Contents").and_then(|o| decode_pdf_text_obj(lo, o)).unwrap_or_default();
            Kind::Text { rect, text, font_size: 14.0 }
        }
        _ => return None,
    };

    let mut ann = Annotation::new(kind, color, width, opacity);
    ann.nm = nm;
    Some(ann)
}

/// Rect of a Square / Circle shape: `/Rect` minus `/RD` (PDF 1.5: the
/// differences left, top, right, bottom between `/Rect` and the shape) when
/// present, else minus half the border width.
fn parse_shape_rect(lo: &LoDoc, dict: &Dictionary, geom: &PageGeom, width: f32) -> Option<Rect> {
    let arr = rect_from_obj(lo, dict.get(b"Rect").ok())?;
    let (x0, y0) = (arr[0].min(arr[2]), arr[1].min(arr[3]));
    let (x1, y1) = (arr[0].max(arr[2]), arr[1].max(arr[3]));
    let rd: Option<Vec<f32>> = match dict_get_owned(lo, dict, b"RD") {
        Some(Object::Array(a)) => Some(a.iter().filter_map(|o| as_f32_lo(lo, o)).collect()),
        _ => None,
    };
    let inner = match rd.filter(|v| v.len() == 4 && v.iter().all(|x| x.is_finite() && *x >= 0.0)) {
        Some(v) => (x0 + v[0], y0 + v[3], x1 - v[2], y1 - v[1]),
        None => {
            let pad = (width * 0.5).max(0.0);
            (x0 + pad, y0 + pad, x1 - pad, y1 - pad)
        }
    };
    let (ix0, iy0, ix1, iy1) = if inner.2 > inner.0 && inner.3 > inner.1 { inner } else { (x0, y0, x1, y1) };
    let p0 = geom.to_display(Pos2::new(ix0, iy0));
    let p1 = geom.to_display(Pos2::new(ix1, iy1));
    Some(Rect::from_two_pos(p0, p1))
}

/// `/RD` of a Square / Circle / FreeText we write: `/Rect` is the
/// annotation's padded bounding box, the same padding on every side.
fn rect_differences(ann: &Annotation, rect: Rect) -> Object {
    let pad = ((ann.bbox().width() - rect.width()) * 0.5).max(0.0);
    Object::Array(vec![real(pad), real(pad), real(pad), real(pad)])
}


fn parse_ink_list(lo: &LoDoc, dict: &Dictionary, geom: &PageGeom) -> Vec<InkPoint> {
    let Some(Object::Array(strokes)) = dict_get_owned(lo, dict, b"InkList") else { return Vec::new(); };
    let mut out = Vec::new();
    for stroke in strokes {
        let arr = match stroke {
            Object::Array(a) => a,
            Object::Reference(id) => match lo.get_object(id) { Ok(Object::Array(a)) => a.clone(), _ => continue },
            _ => continue,
        };
        let nums: Vec<f32> = arr.iter().filter_map(|o| as_f32_lo(lo, o)).collect();
        for pair in nums.chunks(2) {
            if pair.len() != 2 { continue; }
            let p = geom.to_display(Pos2::new(pair[0], pair[1]));
            // Keep one sample per pair so a `/Pressure` array can be aligned by
            // index; the caller dedupes afterwards.
            out.push(InkPoint::new(p, 1.0));
        }
    }
    out
}

fn parse_line_points(lo: &LoDoc, dict: &Dictionary, geom: &PageGeom) -> Option<(Pos2, Pos2)> {
    let Object::Array(arr) = dict_get_owned(lo, dict, b"L")? else { return None; };
    let nums: Vec<f32> = arr.iter().filter_map(|o| as_f32_lo(lo, o)).collect();
    if nums.len() < 4 { return None; }
    Some((geom.to_display(Pos2::new(nums[0], nums[1])), geom.to_display(Pos2::new(nums[2], nums[3]))))
}

fn parse_vertices(lo: &LoDoc, dict: &Dictionary, geom: &PageGeom) -> Vec<Pos2> {
    let Some(Object::Array(arr)) = dict_get_owned(lo, dict, b"Vertices") else { return Vec::new(); };
    let nums: Vec<f32> = arr.iter().filter_map(|o| as_f32_lo(lo, o)).collect();
    nums.chunks(2).filter_map(|p| if p.len()==2 { Some(geom.to_display(Pos2::new(p[0], p[1]))) } else { None }).collect()
}

fn parse_font_size_from_da(lo: &LoDoc, dict: &Dictionary) -> Option<f32> {
    let s = dict_get(lo, dict, b"DA").and_then(|o| decode_pdf_text_obj(lo, o))?;
    // looks like: /Helv 12 Tf 0 g
    let parts: Vec<&str> = s.split_whitespace().collect();
    for i in 0..parts.len() {
        if parts[i] == "Tf" && i >= 2 {
            if let Ok(v) = parts[i - 1].parse::<f32>() { return Some(v); }
        }
    }
    None
}

fn read_measure(lo: &LoDoc) -> MeasureConfig {
    // Read from catalog /InkBoard if present.
    let mut m = MeasureConfig::default();
    let Ok(cat) = lo.catalog() else { return m; };
    let Some(Object::Dictionary(d)) = dict_get_owned(lo, cat, b"InkBoard") else { return m; };
    if let Ok(u) = d.get(b"Unit") { if let Some(n) = name_str(u) { m.unit = Unit::from_name(&n); } }
    if let Ok(v) = d.get(b"UPP") { if let Some(f) = as_f32_lo(lo, v) { if f > 0.0 { m.units_per_point = f; } } }
    m
}

// ---------------------------------------------------------------------------
// Save
// ---------------------------------------------------------------------------

/// Write `doc` to `path` (see the module docs).
pub fn save_document(doc: &Document, path: &Path) -> Result<SaveOutcome, String> {
    struct ResetScreen;
    impl Drop for ResetScreen {
        fn drop(&mut self) {
            SCREEN_HIGHLIGHTS.with(|c| c.set(false));
        }
    }
    SCREEN_HIGHLIGHTS.with(|c| c.set(doc.board && doc.board_dark));
    let _reset = ResetScreen;
    let mut outcome = SaveOutcome::default();
    let mut lo = if doc.has_source_pdf() {
        let lo = LoDoc::load_mem(doc.base_bytes.as_slice()).map_err(|e| trf("PDF okunamadı: {}", &[&e]))?;
        if lo.is_encrypted() {
            return Err(tr("Şifreli PDF kaydedilemez.").into());
        }
        lo
    } else {
        empty_pdf()
    };

    // Original page object ids in order.
    let original: Vec<ObjectId> = {
        let mut nums: Vec<_> = lo.get_pages().into_iter().collect();
        nums.sort_by_key(|(n, _)| *n);
        nums.into_iter().map(|(_, id)| id).collect()
    };

    let restructure = doc.page_structure_changed();
    let mut used = std::collections::HashSet::new();
    let mut page_ids = Vec::with_capacity(doc.pages.len());
    for page in &doc.pages {
        let id = match &page.source {
            PageSource::Pdf { index, .. } => {
                let Some(&src) = original.get(*index) else {
                    outcome.warnings.push(trf("Kaynak sayfa {} bulunamadı", &[&(index + 1)]));
                    continue;
                };
                let id = if used.insert(src) {
                    src
                } else {
                    // Second use of the same source page: copy its dictionary.
                    let dict = lo.get_dictionary(src).map_err(|e| e.to_string())?.clone();
                    lo.add_object(Object::Dictionary(dict))
                };
                // Pages the user turned get their new /Rotate.
                let current = lo.get_dictionary(id).map(|d| page_geom(&lo, d).rot).unwrap_or(page.geom.rot);
                if current != page.geom.rot {
                    if let Ok(d) = lo.get_dictionary_mut(id) {
                        d.set("Rotate", Object::Integer(page.geom.rot as i64));
                    }
                }
                id
            }
            PageSource::Blank { template } => {
                let size = page.size();
                let content = if doc.board && doc.board_dark {
                    let bg = crate::paper::BOARD_DARK_BG;
                    let ch = |v: u8| v as f32 / 255.0;
                    format!(
                        "q {:.3} {:.3} {:.3} rg 0 0 {:.2} {:.2} re f Q\n{}",
                        ch(bg.r()),
                        ch(bg.g()),
                        ch(bg.b()),
                        size.x,
                        size.y,
                        crate::paper::pdf_content_on(*template, size, true)
                    )
                } else {
                    crate::paper::pdf_content(*template, size)
                };
                let stream_id = lo.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
                let mut d = Dictionary::new();
                d.set("Type", pdf_name("Page"));
                d.set("MediaBox", Object::Array(vec![real(0.0), real(0.0), real(size.x), real(size.y)]));
                d.set("Contents", Object::Reference(stream_id));
                d.set("Resources", Object::Dictionary(Dictionary::new()));
                lo.add_object(Object::Dictionary(d))
            }
        };
        page_ids.push(id);
    }

    if restructure {
        rebuild_page_tree(&mut lo, &page_ids)?;
    }

    for (page, &page_id) in doc.pages.iter().zip(&page_ids) {
        let remove: std::collections::HashSet<ObjectId> = page.imported.iter().copied().collect();
        let mut annots: Vec<Object> = Vec::new();
        if let Ok(page_dict) = lo.get_dictionary(page_id) {
            if let Ok(obj) = page_dict.get(b"Annots") {
                let list = match obj {
                    Object::Array(a) => a.clone(),
                    Object::Reference(id) => match lo.get_object(*id) {
                        Ok(Object::Array(a)) => a.clone(),
                        _ => Vec::new(),
                    },
                    _ => Vec::new(),
                };
                for a in list {
                    match a {
                        Object::Reference(id) if remove.contains(&id) => {}
                        other => annots.push(other),
                    }
                }
            }
        }
        let flatten = FLATTEN.with(|c| c.get());
        let mut forms: Vec<(ObjectId, Rect)> = Vec::new();
        for ann in &page.annotations {
            let id = write_annotation(&mut lo, ann, &page.geom);
            if flatten {
                // Keep only the appearance; drop the annotation object.
                let form = lo.get_dictionary(id).ok().and_then(|d| {
                    let rect = rect_from_obj(&lo, d.get(b"Rect").ok())?;
                    let ap = match d.get(b"AP").ok()? {
                        Object::Dictionary(ap) => ap.get(b"N").ok()?.as_reference().ok()?,
                        _ => return None,
                    };
                    Some((ap, Rect::from_min_max(Pos2::new(rect[0], rect[1]), Pos2::new(rect[2], rect[3]))))
                });
                lo.objects.remove(&id);
                forms.extend(form);
                continue;
            }
            if let Ok(d) = lo.get_dictionary_mut(id) {
                d.set("P", Object::Reference(page_id));
            }
            annots.push(Object::Reference(id));
        }
        burn_into_page(&mut lo, page_id, &forms);
        if !page.ocr.is_empty() {
            add_text_layer(&mut lo, page_id, &page.ocr);
        }
        if let Ok(page_dict) = lo.get_dictionary_mut(page_id) {
            if annots.is_empty() {
                page_dict.remove(b"Annots");
            } else {
                page_dict.set("Annots", Object::Array(annots));
            }
        }
    }

    write_measure(&mut lo, &doc.measure);
    if doc.board {
        let template = doc.pages.first().and_then(|p| p.source.template()).unwrap_or_default();
        if let Ok(cat) = lo.catalog_mut() {
            if let Ok(Object::Dictionary(d)) = cat.get_mut(b"InkBoard") {
                d.set("Board", pdf_name(template_name(template)));
                if doc.board_dark {
                    d.set("BoardDark", Object::Boolean(true));
                }
            }
        }
    }
    if restructure {
        lo.prune_objects();
    }

    let mut bytes = Vec::new();
    lo.save_to(&mut bytes).map_err(|e| trf("PDF kaydedilemedi: {}", &[&e]))?;
    let tmp = path.with_extension("pdf.tmp");
    std::fs::write(&tmp, &bytes).map_err(|e| trf("Geçici dosya yazılamadı: {}", &[&e]))?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(trf("Dosya değiştirilemedi: {}", &[&e]));
    }
    outcome.bytes_written = bytes.len();
    Ok(outcome)
}

/// Update the document after a successful save to `path`. The model keeps
/// referring to the original source bytes (see module docs).
pub fn apply_saved(doc: &mut Document, path: &Path, outcome: SaveOutcome) {
    let _ = outcome;
    doc.path = Some(path.to_path_buf());
    doc.title = path.file_stem().and_then(|s| s.to_str()).unwrap_or(tr("Adsız")).to_string();
    doc.dirty = false;
}

/// A PDF with an empty page tree (for new notebooks).
fn empty_pdf() -> LoDoc {
    let mut lo = LoDoc::with_version("1.7");
    let pages_id = lo.new_object_id();
    let mut pages = Dictionary::new();
    pages.set("Type", pdf_name("Pages"));
    pages.set("Kids", Object::Array(Vec::new()));
    pages.set("Count", Object::Integer(0));
    lo.objects.insert(pages_id, Object::Dictionary(pages));
    let mut catalog = Dictionary::new();
    catalog.set("Type", pdf_name("Catalog"));
    catalog.set("Pages", Object::Reference(pages_id));
    let catalog_id = lo.add_object(Object::Dictionary(catalog));
    lo.trailer.set("Root", Object::Reference(catalog_id));
    let mut info = Dictionary::new();
    info.set("Producer", pdf_text("InkBoard"));
    let info_id = lo.add_object(Object::Dictionary(info));
    lo.trailer.set("Info", Object::Reference(info_id));
    lo
}

/// Make the root page tree a flat list of `pages` (in order), copying
/// inherited attributes into each page.
fn rebuild_page_tree(lo: &mut LoDoc, pages: &[ObjectId]) -> Result<(), String> {
    let root_pages = {
        let cat = lo.catalog().map_err(|e| e.to_string())?;
        match cat.get(b"Pages") {
            Ok(Object::Reference(id)) => *id,
            _ => return Err(tr("Sayfa ağacı bulunamadı").into()),
        }
    };
    for &id in pages {
        // Inherited attributes (PDF 32000 7.7.3.4).
        let mut inherited: Vec<(&[u8], Object)> = Vec::new();
        for key in [&b"Resources"[..], b"MediaBox", b"CropBox", b"Rotate"] {
            let has = lo.get_dictionary(id).map(|d| d.has(key)).unwrap_or(false);
            if has {
                continue;
            }
            let mut parent = lo.get_dictionary(id).ok().and_then(|d| d.get(b"Parent").ok()).and_then(|o| o.as_reference().ok());
            let mut depth = 0;
            while let Some(pid) = parent {
                if depth > 32 {
                    break;
                }
                depth += 1;
                let Ok(pd) = lo.get_dictionary(pid) else { break };
                if let Ok(v) = pd.get(key) {
                    inherited.push((key, v.clone()));
                    break;
                }
                parent = pd.get(b"Parent").ok().and_then(|o| o.as_reference().ok());
            }
        }
        if let Ok(d) = lo.get_dictionary_mut(id) {
            for (k, v) in inherited {
                d.set(k.to_vec(), v);
            }
            d.set("Parent", Object::Reference(root_pages));
        }
    }
    let kids: Vec<Object> = pages.iter().map(|id| Object::Reference(*id)).collect();
    let d = lo.get_dictionary_mut(root_pages).map_err(|e| e.to_string())?;
    d.set("Kids", Object::Array(kids));
    d.set("Count", Object::Integer(pages.len() as i64));
    d.remove(b"Parent");
    Ok(())
}

fn template_name(t: PaperTemplate) -> &'static str {
    match t {
        PaperTemplate::Blank => "Blank",
        PaperTemplate::Lined => "Lined",
        PaperTemplate::Grid => "Grid",
        PaperTemplate::Dots => "Dots",
        PaperTemplate::Cornell => "Cornell",
        PaperTemplate::Graph => "Graph",
        PaperTemplate::Isometric => "Isometric",
        PaperTemplate::LinedNarrow => "LinedNarrow",
        PaperTemplate::LinedWide => "LinedWide",
        PaperTemplate::Gregg => "Gregg",
        PaperTemplate::Pitman => "Pitman",
        PaperTemplate::Engineering => "Engineering",
        PaperTemplate::Music => "Music",
        PaperTemplate::Hex => "Hex",
        PaperTemplate::Calligraphy => "Calligraphy",
        PaperTemplate::IsoDots => "IsoDots",
    }
}

/// `/InkBoard /Board` in the catalog: the file is an InkBoard board with
/// this background.
/// `/BoardDark true` marks a dark board.
fn read_board(lo: &LoDoc) -> Option<(PaperTemplate, bool)> {
    let cat = lo.catalog().ok()?;
    let Some(Object::Dictionary(d)) = dict_get_owned(lo, cat, b"InkBoard") else { return None };
    let name = name_str(d.get(b"Board").ok()?)?;
    let dark = matches!(d.get(b"BoardDark"), Ok(Object::Boolean(true)));
    crate::paper::ALL
        .into_iter()
        .find(|t| template_name(*t) == name)
        .map(|t| (t, dark))
}

fn write_measure(lo: &mut LoDoc, m: &MeasureConfig) {
    let mut d = Dictionary::new();
    d.set("Type", Object::Name(b"InkBoard".to_vec()));
    d.set("Unit", Object::Name(m.unit.short().as_bytes().to_vec()));
    d.set("UPP", real(m.units_per_point as f64));
    if let Ok(cat) = lo.catalog_mut() {
        cat.set("InkBoard", Object::Dictionary(d));
    }
}

fn real(v: impl Into<f64>) -> Object { lopdf::Object::Real(v.into()) }

fn pdf_name(s: &str) -> Object {
    Object::Name(s.as_bytes().to_vec())
}

fn pdf_text(s: &str) -> Object {
    // UTF-16BE with BOM for reliable Unicode round-trip.
    let mut bytes: Vec<u8> = vec![0xFE, 0xFF];
    for u in s.encode_utf16() {
        bytes.extend_from_slice(&u.to_be_bytes());
    }
    Object::String(bytes, StringFormat::Literal)
}

fn color_array(c: Color32) -> Object {
    Object::Array(vec![
        real(c.r() as f32 / 255.0),
        real(c.g() as f32 / 255.0),
        real(c.b() as f32 / 255.0),
    ])
}

fn rect_obj(r: Rect) -> Object {
    Object::Array(vec![
        real(r.min.x),
        real(r.min.y),
        real(r.max.x),
        real(r.max.y),
    ])
}

fn border_style(width: f32) -> Object {
    let mut bs = Dictionary::new();
    bs.set("Type", pdf_name("Border"));
    bs.set("W", real(width.max(0.1) as f64));
    bs.set("S", pdf_name("S"));
    Object::Dictionary(bs)
}



fn ap_stream(geom: &PageGeom, ann: &Annotation) -> (Stream, Rect) {
    let db = ann.bbox();
    let (matrix, ub) = geom.ap_matrix(db);
    let (content, resources) = ap_content_and_resources(ann, db);
    let mut stream_dict = Dictionary::new();
    stream_dict.set("Type", pdf_name("XObject"));
    stream_dict.set("Subtype", pdf_name("Form"));
    stream_dict.set("FormType", Object::Integer(1));
    // The BBox is in form space (before /Matrix): the y-down display frame
    // of the annotation, `db`'s size. (Using the user-space size swapped
    // width and height on pages turned by 90 or 270 degrees.)
    stream_dict.set("BBox", Object::Array(vec![real(0.0f64), real(0.0f64), real(db.width().max(0.1) as f64), real(db.height().max(0.1) as f64)]));
    stream_dict.set("Matrix", Object::Array(matrix.iter().map(|v| real(*v)).collect()));
    stream_dict.set("Resources", resources);
    (Stream::new(stream_dict, content.into_bytes()), ub)
}

fn pdf_text_escape(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            c if c.is_ascii() && !c.is_control() => out.push(c),
            c => {
                // Best-effort Latin-1 fallback
                let code = c as u32;
                if code <= 255 { out.push_str(&format!("\\{:03o}", code)); }
                else { out.push('?'); }
            }
        }
    }
    out
}

thread_local! {
    /// Set while a dark board is written: highlighters use the Screen blend
    /// mode (lighten) instead of Multiply.
    static SCREEN_HIGHLIGHTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Set while a flattened copy is written: annotations are burned into
    /// the page content instead of being written as annotations.
    static FLATTEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Save a flattened copy: every InkBoard annotation becomes part of the
/// page content (same look everywhere, no longer editable). The document
/// itself is not changed.
pub fn save_flattened(doc: &Document, path: &Path) -> Result<SaveOutcome, String> {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            FLATTEN.with(|c| c.set(false));
        }
    }
    FLATTEN.with(|c| c.set(true));
    let _reset = Reset;
    save_document(doc, path)
}

/// Draw the appearance streams `forms` (AP id, user-space Rect) as part of
/// page `page_id`'s content.
fn burn_into_page(lo: &mut LoDoc, page_id: ObjectId, forms: &[(ObjectId, Rect)]) {
    if forms.is_empty() {
        return;
    }
    let Ok(page) = lo.get_dictionary(page_id) else { return };
    let resolve = |lo: &LoDoc, o: Option<&Object>| -> Dictionary {
        match o {
            Some(Object::Dictionary(d)) => d.clone(),
            Some(Object::Reference(id)) => lo.get_dictionary(*id).cloned().unwrap_or_default(),
            _ => Dictionary::new(),
        }
    };
    let mut res = resolve(lo, inherited(lo, page, b"Resources"));
    let mut xo = resolve(lo, res.get(b"XObject").ok());
    let old_contents: Vec<Object> = match page.get(b"Contents") {
        Ok(Object::Array(a)) => a.clone(),
        Ok(Object::Reference(id)) => match lo.get_object(*id) {
            Ok(Object::Array(a)) => a.clone(),
            _ => vec![Object::Reference(*id)],
        },
        _ => Vec::new(),
    };
    let mut content = String::from("Q\n");
    for (k, (ap, rect)) in forms.iter().enumerate() {
        let name = format!("InkFx{k}");
        xo.set(name.as_bytes(), Object::Reference(*ap));
        content.push_str(&format!("q 1 0 0 1 {:.4} {:.4} cm /{name} Do Q\n", rect.min.x, rect.min.y));
    }
    res.set("XObject", Object::Dictionary(xo));
    let open = lo.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
    let close = lo.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
    let mut contents = vec![Object::Reference(open)];
    contents.extend(old_contents);
    contents.push(Object::Reference(close));
    if let Ok(page) = lo.get_dictionary_mut(page_id) {
        page.set("Resources", Object::Dictionary(res));
        page.set("Contents", Object::Array(contents));
    }
}

/// Write recognized words as an invisible text layer (see `ocr::text_layer`)
/// so other PDF readers can search and copy them. A page that already has
/// one (`/InkBoardOCR true`) keeps it.
fn add_text_layer(lo: &mut LoDoc, page_id: ObjectId, words: &[crate::ocr::OcrWord]) {
    let Ok(page) = lo.get_dictionary(page_id) else { return };
    if matches!(page.get(b"InkBoardOCR"), Ok(Object::Boolean(true))) {
        return;
    }
    let Some((content, table)) = crate::ocr::text_layer(words) else { return };
    let resolve = |lo: &LoDoc, o: Option<&Object>| -> Dictionary {
        match o {
            Some(Object::Dictionary(d)) => d.clone(),
            Some(Object::Reference(id)) => lo.get_dictionary(*id).cloned().unwrap_or_default(),
            _ => Dictionary::new(),
        }
    };
    let mut res = resolve(lo, inherited(lo, page, b"Resources"));
    let mut fonts = resolve(lo, res.get(b"Font").ok());
    let old_contents: Vec<Object> = match page.get(b"Contents") {
        Ok(Object::Array(a)) => a.clone(),
        Ok(Object::Reference(id)) => match lo.get_object(*id) {
            Ok(Object::Array(a)) => a.clone(),
            _ => vec![Object::Reference(*id)],
        },
        _ => Vec::new(),
    };
    let mut cmap = Stream::new(Dictionary::new(), crate::ocr::to_unicode_cmap(&table).into_bytes());
    let _ = cmap.compress();
    let cmap = lo.add_object(cmap);
    let mut font = Dictionary::new();
    font.set("Type", Object::Name(b"Font".to_vec()));
    font.set("Subtype", Object::Name(b"Type1".to_vec()));
    font.set("BaseFont", Object::Name(b"Helvetica".to_vec()));
    font.set("FirstChar", Object::Integer(32));
    font.set("LastChar", Object::Integer(255));
    font.set("Widths", Object::Array(vec![Object::Integer(500); 224]));
    font.set("ToUnicode", Object::Reference(cmap));
    let font = lo.add_object(font);
    fonts.set("InkOCR", Object::Reference(font));
    res.set("Font", Object::Dictionary(fonts));
    let open = lo.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
    let mut layer = Stream::new(Dictionary::new(), format!("Q\n{content}").into_bytes());
    let _ = layer.compress();
    let close = lo.add_object(layer);
    let mut contents = vec![Object::Reference(open)];
    contents.extend(old_contents);
    contents.push(Object::Reference(close));
    if let Ok(page) = lo.get_dictionary_mut(page_id) {
        page.set("Resources", Object::Dictionary(res));
        page.set("Contents", Object::Array(contents));
        page.set("InkBoardOCR", Object::Boolean(true));
    }
}

fn ap_content_and_resources(ann: &Annotation, db: Rect) -> (String, Object) {
    let mut out = String::new();
    let mut resources = Dictionary::new();
    let mut ext = Dictionary::new();
    // graphics state for opacity/blend
    let mut gs = Dictionary::new();
    gs.set("Type", pdf_name("ExtGState"));
    let alpha = ann.opacity.clamp(0.02, 1.0);
    gs.set("CA", real(alpha as f64));
    gs.set("ca", real(alpha as f64));
    if ann.is_highlighter() {
        // Multiply darkens; on a dark board it would hide the highlight.
        let mode = if SCREEN_HIGHLIGHTS.with(|c| c.get()) { "Screen" } else { "Multiply" };
        gs.set("BM", pdf_name(mode));
    }
    ext.set("GS0", Object::Dictionary(gs));
    resources.set("ExtGState", Object::Dictionary(ext));

    // Standard font for text/measure labels.
    let mut font = Dictionary::new();
    let mut f1 = Dictionary::new();
    f1.set("Type", pdf_name("Font"));
    f1.set("Subtype", pdf_name("Type0"));
    f1.set("BaseFont", pdf_name("Helvetica"));
    f1.set("Encoding", pdf_name("Identity-H"));
    // Minimal descendant font
    let mut cid = Dictionary::new();
    cid.set("Type", pdf_name("Font"));
    cid.set("Subtype", pdf_name("CIDFontType2"));
    cid.set("BaseFont", pdf_name("Helvetica"));
    let mut cid_sys = Dictionary::new();
    cid_sys.set("Registry", Object::String(b"Adobe".to_vec(), StringFormat::Literal));
    cid_sys.set("Ordering", Object::String(b"Identity".to_vec(), StringFormat::Literal));
    cid_sys.set("Supplement", Object::Integer(0));
    cid.set("CIDSystemInfo", Object::Dictionary(cid_sys));
    cid.set("DW", Object::Integer(600));
    // We'll store descendant as an indirect object? easier to inline via object ref is not possible here.
    // For simplicity use a plain TrueType font instead.
    font.set("F1", Object::Dictionary({
        let mut tf = Dictionary::new();
        tf.set("Type", pdf_name("Font"));
        tf.set("Subtype", pdf_name("Type1"));
        tf.set("BaseFont", pdf_name("Helvetica"));
        tf.set("Encoding", pdf_name("WinAnsiEncoding"));
        tf
    }));
    resources.set("Font", Object::Dictionary(font));

    let r = ann.color.r() as f32 / 255.0;
    let g = ann.color.g() as f32 / 255.0;
    let b = ann.color.b() as f32 / 255.0;
    let ox = db.min.x;
    let oy = db.min.y;

    out.push_str("q /GS0 gs\n");

    match &ann.kind {
        // Written by `write_image_annotation`.
        Kind::Image { .. } => {}
        Kind::Ink { points, .. } => {
            if !points.is_empty() {
                // The appearance stream is generated from the exact point set
                // stored in /InkList (single geometry, two representations).
                // Filling one outline instead of stroking per-segment keeps
                // variable pressure width consistent and avoids double
                // blending of translucent highlighter strokes.
                let capable = crate::pressure::looks_pressure_capable(points);
                let outline = crate::ink::outline::stroke_outline(points, ann.width, capable);
                if outline.len() >= 3 {
                    out.push_str(&format!("{:.4} {:.4} {:.4} rg\n", r, g, b));
                    for (i, p) in outline.iter().enumerate() {
                        let x = p.x - ox;
                        let y = p.y - oy;
                        if i == 0 {
                            out.push_str(&format!("{:.3} {:.3} m\n", x, y));
                        } else {
                            out.push_str(&format!("{:.3} {:.3} l\n", x, y));
                        }
                    }
                    out.push_str("h f\n");
                } else if points.len() == 1 {
                    let p = points[0].p;
                    let radius = (ann.width * 0.5).max(0.3);
                    out.push_str(&format!("{:.4} {:.4} {:.4} rg {:.3} {:.3} {:.3} {:.3} re f\n", r, g, b, p.x - ox - radius, p.y - oy - radius, radius * 2.0, radius * 2.0));
                }
            }
        }
        Kind::Rect { rect } => {
            out.push_str(&format!("{:.3} w {:.4} {:.4} {:.4} RG\n", ann.width.max(0.2), r, g, b));
            out.push_str(&format!("{:.3} {:.3} {:.3} {:.3} re S\n", rect.min.x - ox, rect.min.y - oy, rect.width(), rect.height()));
        }
        Kind::Ellipse { rect } => {
            out.push_str(&format!("{:.3} w {:.4} {:.4} {:.4} RG\n", ann.width.max(0.2), r, g, b));
            let cx = rect.center().x - ox;
            let cy = rect.center().y - oy;
            let rx = rect.width() * 0.5;
            let ry = rect.height() * 0.5;
            let k = 0.5522847498;
            out.push_str(&format!("{:.3} {:.3} m\n", cx + rx, cy));
            out.push_str(&format!("{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c\n", cx + rx, cy + ry*k, cx + rx*k, cy + ry, cx, cy + ry));
            out.push_str(&format!("{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c\n", cx - rx*k, cy + ry, cx - rx, cy + ry*k, cx - rx, cy));
            out.push_str(&format!("{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c\n", cx - rx, cy - ry*k, cx - rx*k, cy - ry, cx, cy - ry));
            out.push_str(&format!("{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c S\n", cx + rx*k, cy - ry, cx + rx, cy - ry*k, cx + rx, cy));
        }
        Kind::Line { a, b: pb, start_arrow, end_arrow } => {
            out.push_str(&format!("{:.3} w 1 J 1 j {:.4} {:.4} {:.4} RG {:.4} {:.4} {:.4} rg\n", ann.width.max(0.2), r, g, b, r, g, b));
            out.push_str(&format!("{:.3} {:.3} m {:.3} {:.3} l S\n", a.x - ox, a.y - oy, pb.x - ox, pb.y - oy));
            let draw_arrow = |out: &mut String, tip: Pos2, dir: egui::Vec2| {
                let len = (ann.width * 4.0).max(8.0);
                let side = len * 0.45;
                let n = egui::vec2(-dir.y, dir.x);
                let base = tip - dir * len;
                let p1 = base + n * side;
                let p2 = base - n * side;
                out.push_str(&format!("{:.3} {:.3} m {:.3} {:.3} l {:.3} {:.3} l h f\n", tip.x-ox, tip.y-oy, p1.x-ox, p1.y-oy, p2.x-ox, p2.y-oy));
            };
            let d = *pb - *a;
            let l = d.length().max(1.0);
            let dir = d / l;
            if *end_arrow { draw_arrow(&mut out, *pb, dir); }
            if *start_arrow { draw_arrow(&mut out, *a, -dir); }
        }
        Kind::Area { points, .. } => {
            if points.len() >= 3 {
                out.push_str(&format!("{:.3} w 1 J 1 j {:.4} {:.4} {:.4} RG {:.4} {:.4} {:.4} rg\n", ann.width.max(0.2), r, g, b, r, g, b));
                out.push_str(&format!("{:.3} {:.3} m\n", points[0].x - ox, points[0].y - oy));
                for p in points.iter().skip(1) { out.push_str(&format!("{:.3} {:.3} l\n", p.x - ox, p.y - oy)); }
                out.push_str("h S\n");
                let label = ann.measured_label().unwrap_or_default();
                let c = crate::model::polygon_centroid(points);
                // Roughly centred: Helvetica digits are ~0.55 em wide.
                let tx = c.x - ox - label.chars().count() as f32 * 9.0 * 0.275;
                let ty = c.y - oy + 3.0;
                out.push_str(&format!("q 1 0 0 -1 {:.3} {:.3} cm BT /F1 9 Tf 0 0 Td ({}) Tj ET Q\n", tx, ty, pdf_text_escape(&label)));
            }
        }
        Kind::Polygon { points, closed } => {
            if points.len() >= 2 {
                out.push_str(&format!("{:.3} w 1 J 1 j {:.4} {:.4} {:.4} RG\n", ann.width.max(0.2), r, g, b));
                out.push_str(&format!("{:.3} {:.3} m\n", points[0].x - ox, points[0].y - oy));
                for p in points.iter().skip(1) { out.push_str(&format!("{:.3} {:.3} l\n", p.x - ox, p.y - oy)); }
                if *closed { out.push_str("h "); }
                out.push_str("S\n");
            }
        }
        Kind::Highlight { rects } => {
            out.push_str(&format!("{:.4} {:.4} {:.4} rg\n", r, g, b));
            for rect in rects {
                out.push_str(&format!("{:.3} {:.3} {:.3} {:.3} re f\n", rect.min.x - ox, rect.min.y - oy, rect.width(), rect.height()));
            }
        }
        Kind::Text { rect, text, font_size } => {
            // Glyph outlines instead of a PDF font: identical in every viewer,
            // no font embedding, Turkish letters (ğ ş ı İ) included. The text
            // itself stays in /Contents.
            out.push_str(&format!("{:.4} {:.4} {:.4} rg\n", r, g, b));
            let mut current = Pos2::ZERO;
            let mut any = false;
            for cmd in crate::text::box_paths(*rect, text, *font_size) {
                use crate::text::PathCmd;
                match cmd {
                    PathCmd::Move(p) => {
                        out.push_str(&format!("{:.3} {:.3} m\n", p.x - ox, p.y - oy));
                        current = p;
                        any = true;
                    }
                    PathCmd::Line(p) => {
                        out.push_str(&format!("{:.3} {:.3} l\n", p.x - ox, p.y - oy));
                        current = p;
                    }
                    PathCmd::Quad(c, p) => {
                        let (c1, c2) = crate::text::quad_to_cubic(current, c, p);
                        out.push_str(&format!(
                            "{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c\n",
                            c1.x - ox, c1.y - oy, c2.x - ox, c2.y - oy, p.x - ox, p.y - oy
                        ));
                        current = p;
                    }
                    PathCmd::Cubic(c1, c2, p) => {
                        out.push_str(&format!(
                            "{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c\n",
                            c1.x - ox, c1.y - oy, c2.x - ox, c2.y - oy, p.x - ox, p.y - oy
                        ));
                        current = p;
                    }
                    PathCmd::Close => out.push_str("h\n"),
                }
            }
            if any {
                out.push_str("f\n");
            }
        }
        Kind::Measure { a, b: pb, .. } => {
            out.push_str(&format!("{:.3} w 1 J 1 j {:.4} {:.4} {:.4} RG {:.4} {:.4} {:.4} rg\n", ann.width.max(0.8), r, g, b, r, g, b));
            out.push_str(&format!("{:.3} {:.3} m {:.3} {:.3} l S\n", a.x - ox, a.y - oy, pb.x - ox, pb.y - oy));
            let d = *pb - *a;
            let len = d.length().max(1.0);
            let nx = -d.y / len * 5.0;
            let ny = d.x / len * 5.0;
            for p in [a, pb] {
                out.push_str(&format!("{:.3} {:.3} m {:.3} {:.3} l S\n", p.x-nx-ox, p.y-ny-oy, p.x+nx-ox, p.y+ny-oy));
            }
            // Same text as on screen.
            let label = ann.measured_label().unwrap_or_default();
            let tx = (a.x + pb.x) * 0.5 - ox + 4.0;
            let ty = (a.y + pb.y) * 0.5 - oy - 4.0;
            let escaped = pdf_text_escape(&label);
            // The form is y-down (see `ap_matrix`): flip the text back upright.
            out.push_str(&format!("q 1 0 0 -1 {:.3} {:.3} cm BT /F1 9 Tf 0 0 Td ({}) Tj ET Q\n", tx, ty, escaped));
        }
    }

    out.push_str("Q\n");
    (out, Object::Dictionary(resources))
}




/// Number of color components of a baseline/progressive JPEG (SOF header).
fn jpeg_components(b: &[u8]) -> Option<u8> {
    let mut i = 2;
    while i + 9 < b.len() {
        if b[i] != 0xFF {
            return None;
        }
        let m = b[i + 1];
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if (0xC0..=0xCF).contains(&m) && m != 0xC4 && m != 0xC8 && m != 0xCC {
            return b.get(i + 9).copied();
        }
        i += 2 + len;
    }
    None
}

/// Image XObject for a picture: JPEGs are embedded as they are (DCTDecode),
/// anything else as compressed RGB with an alpha soft mask.
fn image_xobject(lo: &mut LoDoc, image: &crate::model::ImageBytes) -> Option<ObjectId> {
    let [w, h] = image.size;
    let base = |cs: &str| {
        let mut d = Dictionary::new();
        d.set("Type", pdf_name("XObject"));
        d.set("Subtype", pdf_name("Image"));
        d.set("Width", Object::Integer(w as i64));
        d.set("Height", Object::Integer(h as i64));
        d.set("ColorSpace", pdf_name(cs));
        d.set("BitsPerComponent", Object::Integer(8));
        d
    };
    if image.is_jpeg() {
        let cs = match jpeg_components(&image.bytes) {
            Some(1) => Some("DeviceGray"),
            Some(3) => Some("DeviceRGB"),
            _ => None,
        };
        if let Some(cs) = cs {
            let mut d = base(cs);
            d.set("Filter", pdf_name("DCTDecode"));
            return Some(lo.add_object(Stream::new(d, image.bytes.to_vec())));
        }
    }
    let rgba = image.decode()?;
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    let mut alpha = Vec::with_capacity((w * h) as usize);
    for p in rgba.pixels() {
        rgb.extend_from_slice(&p.0[..3]);
        alpha.push(p.0[3]);
    }
    let mut d = base("DeviceRGB");
    if alpha.iter().any(|a| *a < 255) {
        let mut mask = Stream::new(base("DeviceGray"), alpha);
        let _ = mask.compress();
        d.set("SMask", Object::Reference(lo.add_object(mask)));
    }
    let mut s = Stream::new(d, rgb);
    let _ = s.compress();
    Some(lo.add_object(s))
}

/// A picture: a Stamp annotation whose appearance draws the image; the
/// original file bytes ride along in InkBoard's metadata so reopening is
/// lossless.
fn write_image_annotation(lo: &mut LoDoc, ann: &Annotation, rect: Rect, image: &crate::model::ImageBytes, geom: &PageGeom) -> ObjectId {
    let (matrix, ub) = geom.ap_matrix(rect);
    let opacity = ann.opacity.clamp(0.02, 1.0);
    let xobj = image_xobject(lo, image);
    let mut res = Dictionary::new();
    let mut xo = Dictionary::new();
    if let Some(id) = xobj {
        xo.set("Im0", Object::Reference(id));
    }
    res.set("XObject", Object::Dictionary(xo));
    let mut gs = Dictionary::new();
    gs.set("Type", pdf_name("ExtGState"));
    gs.set("ca", real(opacity));
    gs.set("CA", real(opacity));
    let mut ext = Dictionary::new();
    ext.set("GS0", Object::Dictionary(gs));
    res.set("ExtGState", Object::Dictionary(ext));
    let (w, h) = (rect.width(), rect.height());
    // The form is y-down (see `ap_matrix`); the image's top row goes up.
    let content = if xobj.is_some() { format!("q /GS0 gs {w:.3} 0 0 {:.3} 0 {h:.3} cm /Im0 Do Q\n", -h) } else { String::new() };
    let mut sd = Dictionary::new();
    sd.set("Type", pdf_name("XObject"));
    sd.set("Subtype", pdf_name("Form"));
    sd.set("FormType", Object::Integer(1));
    sd.set("BBox", Object::Array(vec![real(0.0f64), real(0.0f64), real(rect.width().max(0.1) as f64), real(rect.height().max(0.1) as f64)]));
    sd.set("Matrix", Object::Array(matrix.iter().map(|v| real(*v)).collect()));
    sd.set("Resources", Object::Dictionary(res));
    let ap_id = lo.add_object(Stream::new(sd, content.into_bytes()));
    let data_id = lo.add_object(Stream::new(Dictionary::new(), image.bytes.to_vec()));

    let mut dict = Dictionary::new();
    dict.set("Type", pdf_name("Annot"));
    dict.set("Subtype", pdf_name("Stamp"));
    dict.set("Rect", rect_obj(ub));
    dict.set("F", Object::Integer(4));
    dict.set("CA", real(opacity));
    let nm = ann.nm.clone().unwrap_or_else(|| format!("inkboard-{}", ann.id));
    dict.set("NM", pdf_text(&nm));
    let mut ap = Dictionary::new();
    ap.set("N", Object::Reference(ap_id));
    dict.set("AP", Object::Dictionary(ap));
    let mut meta = Dictionary::new();
    meta.set("V", Object::Integer(1));
    meta.set("Kind", pdf_name("Image"));
    meta.set("Opacity", real(ann.opacity as f64));
    meta.set("Data", Object::Reference(data_id));
    dict.set("InkBoard", Object::Dictionary(meta));
    lo.add_object(dict)
}

fn write_annotation(lo: &mut LoDoc, ann: &Annotation, geom: &PageGeom) -> ObjectId {
    if let Kind::Image { rect, image } = &ann.kind {
        return write_image_annotation(lo, ann, *rect, image, geom);
    }
    let (ap, ub) = ap_stream(geom, ann);
    let ap_id = lo.add_object(ap);

    let mut dict = Dictionary::new();
    // Common
    dict.set("Type", pdf_name("Annot"));
    dict.set("Rect", rect_obj(ub));
    dict.set("C", color_array(ann.color));
    dict.set("CA", real(ann.opacity.clamp(0.05, 1.0) as f64));
    dict.set("Border", Object::Array(vec![Object::Integer(0), Object::Integer(0), real(ann.width.max(0.1))]));
    dict.set("BS", border_style(ann.width));
    let nm = ann.nm.clone().unwrap_or_else(|| format!("inkboard-{}", ann.id));
    dict.set("NM", pdf_text(&nm));
    dict.set("M", pdf_text("D:20260101000000Z"));

    // AP
    let mut ap_dict = Dictionary::new();
    ap_dict.set("N", Object::Reference(ap_id));
    dict.set("AP", Object::Dictionary(ap_dict));

    // InkBoard metadata
    let mut meta = Dictionary::new();
    meta.set("V", Object::Integer(1));
    meta.set("Kind", pdf_name(ann.kind_name()));
    meta.set("Width", real(ann.width as f64));
    meta.set("Opacity", real(ann.opacity as f64));
    meta.set("Highlighter", Object::Boolean(ann.is_highlighter()));

    match &ann.kind {
        Kind::Ink { points, highlighter } => {
            dict.set("Subtype", pdf_name("Ink"));
            meta.set("Highlighter", Object::Boolean(*highlighter));
            if *highlighter {
                // Widely understood hint; Acrobat uses it to apply the
                // highlighter blend instead of darkening overlaps.
                dict.set("IT", pdf_name("InkHighlight"));
            }
            // InkList: one stroke
            let mut nums: Vec<Object> = Vec::with_capacity(points.len() * 2);
            let mut pressures: Vec<Object> = Vec::with_capacity(points.len());
            for pt in points {
                let u = geom.to_user(pt.p);
                nums.push(real(u.x));
                nums.push(real(u.y));
                pressures.push(real(pt.pressure));
            }
            dict.set("InkList", Object::Array(vec![Object::Array(nums)]));
            meta.set("Pressure", Object::Array(pressures));
        }
        Kind::Rect { rect } => {
            dict.set("Subtype", pdf_name("Square"));
            dict.set("RD", rect_differences(ann, *rect));
        }
        Kind::Ellipse { rect } => {
            dict.set("Subtype", pdf_name("Circle"));
            dict.set("RD", rect_differences(ann, *rect));
        }
        Kind::Line { a, b, start_arrow, end_arrow } => {
            dict.set("Subtype", pdf_name("Line"));
            let au = geom.to_user(*a);
            let bu = geom.to_user(*b);
            dict.set("L", Object::Array(vec![real(au.x), real(au.y), real(bu.x), real(bu.y)]));
            let le = |on: bool| if on { pdf_name("OpenArrow") } else { pdf_name("None") };
            dict.set("LE", Object::Array(vec![le(*start_arrow), le(*end_arrow)]));
            let mut flags = 0i64;
            if *start_arrow { flags |= 1; }
            if *end_arrow { flags |= 2; }
            meta.set("Arrows", Object::Integer(flags));
        }
        Kind::Polygon { points, closed } => {
            dict.set("Subtype", pdf_name(if *closed { "Polygon" } else { "PolyLine" }));
            let verts: Vec<Object> = points.iter().flat_map(|p| { let u = geom.to_user(*p); [real(u.x), real(u.y)] }).collect();
            dict.set("Vertices", Object::Array(verts));
        }
        Kind::Highlight { rects } => {
            dict.set("Subtype", pdf_name("Highlight"));
            let mut qp: Vec<Object> = Vec::new();
            for r in rects {
                // quad points in user space: top-left, top-right, bottom-left, bottom-right (PDF spec order)
                let tl = geom.to_user(r.left_top());
                let tr = geom.to_user(r.right_top());
                let bl = geom.to_user(r.left_bottom());
                let br = geom.to_user(r.right_bottom());
                for p in [tl, tr, bl, br] { qp.push(real(p.x)); qp.push(real(p.y)); }
            }
            if !qp.is_empty() { dict.set("QuadPoints", Object::Array(qp)); }
        }
        Kind::Text { rect, text, font_size } => {
            dict.set("Subtype", pdf_name("FreeText"));
            dict.set("Contents", pdf_text(text));
            dict.set("DA", Object::String(format!("/Helv {} Tf {} {} {} rg", font_size, ann.color.r() as f32/255.0, ann.color.g() as f32/255.0, ann.color.b() as f32/255.0).into_bytes(), StringFormat::Literal));
            dict.set("DS", Object::String(format!("font: Helvetica {}; color: rgb({},{},{})", font_size, ann.color.r(), ann.color.g(), ann.color.b()).into_bytes(), StringFormat::Literal));
            meta.set("FontSize", real(*font_size));
            dict.set("RD", rect_differences(ann, *rect));
        }
        Kind::Image { .. } => {}
        Kind::Area { points, unit, units_per_point } => {
            dict.set("Subtype", pdf_name("Polygon"));
            dict.set("IT", pdf_name("PolygonDimension"));
            let verts: Vec<Object> = points.iter().flat_map(|p| { let u = geom.to_user(*p); [real(u.x), real(u.y)] }).collect();
            dict.set("Vertices", Object::Array(verts));
            dict.set("Contents", pdf_text(&ann.measured_label().unwrap_or_default()));
            meta.set("Unit", pdf_name(unit.short()));
            meta.set("UPP", real(*units_per_point));
        }
        Kind::Measure { a, b, unit, units_per_point } => {
            dict.set("Subtype", pdf_name("Line"));
            let au = geom.to_user(*a);
            let bu = geom.to_user(*b);
            dict.set("L", Object::Array(vec![real(au.x), real(au.y), real(bu.x), real(bu.y)]));
            dict.set("LE", Object::Array(vec![pdf_name("None"), pdf_name("OpenArrow")]));
            let label = ann.measured_label().unwrap_or_default();
            dict.set("Contents", pdf_text(&label));
            meta.set("Unit", pdf_name(unit.short()));
            meta.set("UPP", real(*units_per_point));
            meta.set("Kind", pdf_name("Measure"));
        }
    }

    dict.set("InkBoard", Object::Dictionary(meta));
    lo.add_object(dict)
}










#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Annotation, Document, InkPoint, Kind, PaperTemplate};
    use egui::{Color32, Pos2, Rect, Vec2};

    fn temp_path(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("inkboard-tests");
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir.join(format!("{name}-{}.pdf", std::process::id()))
    }

    fn stroke(highlighter: bool) -> Annotation {
        let points = (0..30)
            .map(|i| {
                let x = 100.0 + i as f32 * 5.0;
                InkPoint::new(Pos2::new(x, 200.0 + (i as f32 * 0.3).sin() * 20.0), 0.3 + 0.02 * i as f32)
            })
            .collect();
        let (width, opacity) = if highlighter { (12.0, 0.4) } else { (2.0, 1.0) };
        Annotation::new(Kind::Ink { points, highlighter }, Color32::from_rgb(20, 60, 200), width, opacity)
    }

    fn ink_ends(a: &Annotation) -> (Pos2, Pos2) {
        match &a.kind {
            Kind::Ink { points, .. } => (points[0].p, points[points.len() - 1].p),
            _ => panic!("not ink: {:?}", a.kind_name()),
        }
    }

    #[test]
    fn rotated_pdf_page_round_trips() {
        // A two-page PDF (blank notebook saved once), opened as PDF pages.
        let notebook = Document::new_notebook(PaperTemplate::Lined, Vec2::new(595.0, 842.0), 2);
        let path = temp_path("rotate-src");
        save_document(&notebook, &path).expect("save");
        let mut doc = load_pdf(&path).expect("load").doc;
        let rect = Rect::from_min_size(Pos2::new(50.0, 60.0), Vec2::new(100.0, 40.0));
        doc.pages[0].annotations.push(Annotation::new(Kind::Rect { rect }, Color32::RED, 2.0, 1.0));
        assert!(doc.rotate_page(0, true));
        assert_eq!(doc.pages[0].geom.rot, 90);
        assert_eq!(doc.pages[0].size(), Vec2::new(842.0, 595.0));
        // Top-left corner of the page goes to the top-right.
        let Kind::Rect { rect: turned } = doc.pages[0].annotations[0].kind else { unreachable!() };
        assert!((turned.min - Pos2::new(842.0 - 100.0, 50.0)).length() < 0.01, "{turned:?}");
        // The rasterizer sees the new rotation.
        let render = with_rotations(&doc.base_bytes, &doc.pages).expect("rotations");
        let img = crate::render::rasterize_page(&render, 0, 0.5).unwrap();
        assert!(img.resolution()[0] > img.resolution()[1], "landscape after turning: {:?}", img.resolution());
        // Saved and opened again: same rotation, same place.
        let out = temp_path("rotate-out");
        save_document(&doc, &out).expect("save rotated");
        let again = load_pdf(&out).expect("load rotated").doc;
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&out);
        assert_eq!(again.pages[0].geom.rot, 90);
        assert_eq!(again.pages[1].geom.rot, 0);
        match &again.pages[0].annotations[0].kind {
            Kind::Rect { rect: r } => assert!((r.min - turned.min).length() < 0.5 && (r.max - turned.max).length() < 0.5, "{r:?}"),
            other => panic!("rect expected, got {other:?}"),
        }
        // Turning back restores the original geometry exactly.
        let mut back = again;
        back.rotate_page(0, false);
        assert_eq!(back.pages[0].geom.rot, 0);
        let Kind::Rect { rect: r } = back.pages[0].annotations[0].kind else { unreachable!() };
        assert!((r.min - rect.min).length() < 0.5, "{r:?}");
    }

    #[test]
    fn inherited_media_box_is_read() {
        let notebook = Document::new_notebook(PaperTemplate::Blank, Vec2::new(300.0, 500.0), 1);
        let path = temp_path("inherit");
        save_document(&notebook, &path).expect("save");
        // Move MediaBox and a Rotate from the page to the page tree root.
        let mut lo = LoDoc::load(&path).unwrap();
        let page_id = *lo.get_pages().values().next().unwrap();
        let media = lo.get_dictionary_mut(page_id).unwrap().remove(b"MediaBox").unwrap();
        let root = lo.get_dictionary(page_id).unwrap().get(b"Parent").unwrap().as_reference().unwrap();
        let rd = lo.get_dictionary_mut(root).unwrap();
        rd.set("MediaBox", media);
        rd.set("Rotate", Object::Integer(90));
        lo.save(&path).unwrap();
        let doc = load_pdf(&path).expect("load").doc;
        let _ = std::fs::remove_file(&path);
        assert_eq!(doc.pages[0].geom.rot, 90);
        assert_eq!(doc.pages[0].size(), Vec2::new(500.0, 300.0));
    }

    #[test]
    fn pictures_round_trip_and_render_upright() {
        // Top half red, bottom half blue, with a transparent corner.
        let mut img = image::RgbaImage::new(40, 20);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = if x < 4 && y < 4 { image::Rgba([0, 0, 0, 0]) } else if y < 10 { image::Rgba([220, 0, 0, 255]) } else { image::Rgba([0, 0, 220, 255]) };
        }
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img.clone()).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let mut jpg = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image::DynamicImage::ImageRgba8(img).to_rgb8()).write_to(&mut jpg, image::ImageFormat::Jpeg).unwrap();
        for (bytes, rot) in [(jpg.into_inner(), 0u16), (png.into_inner(), 90)] {
            let image = crate::model::ImageBytes::new(bytes).unwrap();
            let mut doc = Document::new_notebook(PaperTemplate::Blank, Vec2::new(400.0, 400.0), 1);
            let rect = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::new(200.0, 100.0));
            doc.pages[0].annotations.push(Annotation::new(Kind::Image { rect, image: image.clone() }, Color32::WHITE, 1.0, 1.0));
            let path = temp_path("picture");
            save_document(&doc, &path).expect("save");
            let mut loaded = load_pdf(&path).expect("load").doc;
            match &loaded.pages[0].annotations[0].kind {
                Kind::Image { rect: r, image: i } => {
                    assert_eq!(i, &image);
                    assert!((r.min - rect.min).length() < 0.5 && (r.max - rect.max).length() < 0.5, "{r:?}");
                }
                other => panic!("picture expected, got {other:?}"),
            }
            if rot == 90 {
                // A turned page keeps the picture upright and in place.
                loaded.rotate_page(0, true);
                save_document(&loaded, &path).expect("save turned");
                loaded = load_pdf(&path).expect("load turned").doc;
            }
            let bytes = std::sync::Arc::new(std::fs::read(&path).unwrap());
            let _ = std::fs::remove_file(&path);
            let img = crate::render::rasterize_page(&bytes, 0, 1.0).unwrap();
            let Kind::Image { rect: r, .. } = &loaded.pages[0].annotations[0].kind else { unreachable!() };
            let px = |p: Pos2| img.pixels()[p.y as usize * img.resolution()[0] + p.x as usize];
            let top = px(r.center() - Vec2::new(0.0, r.height() * 0.25));
            let bottom = px(r.center() + Vec2::new(0.0, r.height() * 0.25));
            assert!(top.r() > 150 && top.b() < 80, "top {top:?} (rot {rot})");
            assert!(bottom.b() > 150 && bottom.r() < 80, "bottom {bottom:?} (rot {rot})");
        }
    }

    #[test]
    fn flattened_copy_looks_the_same() {
        let notebook = Document::new_notebook(PaperTemplate::Lined, Vec2::new(300.0, 200.0), 2);
        let src = temp_path("flat-src");
        save_document(&notebook, &src).expect("save");
        let mut doc = load_pdf(&src).expect("load").doc;
        doc.rotate_page(1, true);
        for page in &mut doc.pages {
            page.annotations.push(Annotation::new(Kind::Rect { rect: Rect::from_min_size(Pos2::new(30.0, 40.0), Vec2::new(120.0, 50.0)) }, Color32::RED, 3.0, 1.0));
            page.annotations.push(stroke(true));
        }
        let (normal, flat) = (temp_path("flat-normal"), temp_path("flat-flat"));
        save_document(&doc, &normal).expect("save normal");
        save_flattened(&doc, &flat).expect("save flat");
        let reopened = load_pdf(&flat).expect("load flat").doc;
        assert!(reopened.pages.iter().all(|p| p.annotations.is_empty()));
        for i in 0..2 {
            let a = crate::render::rasterize_page(&std::sync::Arc::new(std::fs::read(&normal).unwrap()), i, 1.0).unwrap();
            let b = crate::render::rasterize_page(&std::sync::Arc::new(std::fs::read(&flat).unwrap()), i, 1.0).unwrap();
            assert_eq!(a.resolution(), b.resolution());
            let differ = a.pixels().iter().zip(b.pixels()).filter(|(p, q)| (p.r() as i32 - q.r() as i32).abs() > 40 || (p.b() as i32 - q.b() as i32).abs() > 40).count();
            let red = b.pixels().iter().filter(|p| p.r() > 200 && p.g() < 80).count();
            assert!(red > 100, "page {i}: the red box is burned in ({red})");
            assert!(differ < a.pixels().len() / 200, "page {i}: {differ} pixels differ");
        }
        for p in [src, normal, flat] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn ocr_text_layer_is_searchable_after_saving() {
        use crate::ocr::OcrWord;
        let notebook = Document::new_notebook(PaperTemplate::Blank, Vec2::new(595.0, 842.0), 1);
        let first = temp_path("ocr-src");
        save_document(&notebook, &first).expect("save");
        let mut doc = load_pdf(&first).expect("load").doc;
        let word = |text: &str, x: f32, line: u32| OcrWord { text: text.into(), rect: Rect::from_min_max(Pos2::new(x, 700.0), Pos2::new(x + 90.0, 714.0)), line };
        doc.pages[0].ocr = vec![word("Mitochondria", 72.0, 0), word("çığır", 170.0, 0), word("Ğİ", 72.0, 1)];
        let out = temp_path("ocr-out");
        save_document(&doc, &out).expect("save with OCR");
        let bytes = Arc::new(std::fs::read(&out).unwrap());
        let text = crate::textsearch::extract(&bytes);
        let all: String = text[0].chars.iter().map(|c| c.ch).collect();
        assert!(all.contains("Mitochondria") && all.contains("çığır") && all.contains("Ğİ"), "{all:?}");
        let hit = &crate::textsearch::search(&text, "mitochondria")[0];
        // Display space: y down, the word box 700..714 pt from the bottom.
        assert!((hit.rects[0].left() - 72.0).abs() < 3.0 && (hit.rects[0].center().y - (842.0 - 707.0)).abs() < 8.0, "{:?}", hit.rects);
        // Invisible: the page still renders blank.
        let img = crate::render::rasterize_page(&bytes, 0, 1.0).unwrap();
        assert!(img.pixels().iter().all(|c| c.r() > 250 && c.g() > 250 && c.b() > 250), "text layer must not paint");
        // Saving the reopened file again keeps one layer.
        let mut again = load_pdf(&out).expect("reload").doc;
        again.pages[0].ocr = doc.pages[0].ocr.clone();
        let out2 = temp_path("ocr-out2");
        save_document(&again, &out2).expect("save again");
        let text2 = crate::textsearch::extract(&Arc::new(std::fs::read(&out2).unwrap()));
        assert_eq!(crate::textsearch::search(&text2, "mitochondria").len(), 1);
        for p in [first, out, out2] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn bookmarks_are_read() {
        let notebook = Document::new_notebook(PaperTemplate::Blank, Vec2::new(300.0, 200.0), 3);
        let path = temp_path("outline");
        save_document(&notebook, &path).expect("save");
        let mut lo = LoDoc::load(&path).unwrap();
        let pages: Vec<ObjectId> = lo.get_pages().values().copied().collect();
        let outlines = lo.new_object_id();
        let mk = |title: &str, page: ObjectId| {
            let mut d = Dictionary::new();
            d.set("Title", Object::String(title.as_bytes().to_vec(), StringFormat::Literal));
            d.set("Parent", Object::Reference(outlines));
            d.set("Dest", Object::Array(vec![Object::Reference(page), pdf_name("Fit")]));
            d
        };
        let a = lo.add_object(mk("Introduction", pages[0]));
        let b = lo.add_object(mk("Results", pages[2]));
        lo.get_dictionary_mut(a).unwrap().set("Next", Object::Reference(b));
        lo.get_dictionary_mut(b).unwrap().set("Prev", Object::Reference(a));
        let mut o = Dictionary::new();
        o.set("Type", pdf_name("Outlines"));
        o.set("First", Object::Reference(a));
        o.set("Last", Object::Reference(b));
        o.set("Count", Object::Integer(2));
        lo.objects.insert(outlines, Object::Dictionary(o));
        lo.catalog_mut().unwrap().set("Outlines", Object::Reference(outlines));
        let mut bytes = Vec::new();
        lo.save_to(&mut bytes).unwrap();
        let _ = std::fs::remove_file(&path);
        let entries = read_outline(&bytes);
        let got: Vec<(&str, usize)> = entries.iter().map(|e| (e.title.as_str(), e.page)).collect();
        assert_eq!(got, vec![("Introduction", 0), ("Results", 2)]);
    }

    #[test]
    fn area_measure_round_trips() {
        let mut doc = Document::new_notebook(PaperTemplate::Blank, Vec2::new(595.0, 842.0), 1);
        let points = vec![Pos2::new(100.0, 100.0), Pos2::new(300.0, 100.0), Pos2::new(300.0, 200.0), Pos2::new(100.0, 200.0)];
        // 1:50 drawing scale in cm.
        let upp = crate::model::Unit::Cm.default_units_per_point() * 50.0;
        let area = Annotation::new(Kind::Area { points: points.clone(), unit: crate::model::Unit::Cm, units_per_point: upp }, Color32::BLUE, 1.5, 1.0);
        let label = area.measured_label().unwrap();
        // 200 x 100 pt = 7.056 x 3.528 cm on paper; x50 each side.
        let expected = (200.0 * 2.54 / 72.0 * 50.0) * (100.0 * 2.54 / 72.0 * 50.0);
        assert_eq!(label, format!("{expected:.2} cm²"));
        doc.pages[0].annotations.push(area);
        doc.pages[0].annotations.push(Annotation::new(
            Kind::Measure { a: Pos2::new(100.0, 300.0), b: Pos2::new(300.0, 300.0), unit: crate::model::Unit::Cm, units_per_point: upp },
            Color32::RED,
            1.5,
            1.0,
        ));
        let path = temp_path("area");
        save_document(&doc, &path).expect("save");
        let bytes = std::fs::read(&path).unwrap();
        if let Ok(dir) = std::env::var("INKBOARD_DEBUG_PNG") {
            let img = crate::render::rasterize_page(&std::sync::Arc::new(bytes.clone()), 0, 1.5).unwrap();
            let size = tiny_skia::IntSize::from_wh(img.resolution()[0] as u32, img.resolution()[1] as u32).unwrap();
            let data: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
            tiny_skia::Pixmap::from_vec(data, size).unwrap().save_png(std::path::Path::new(&dir).join("area.png")).unwrap();
        }
        let loaded = load_pdf(&path).expect("load").doc;
        let _ = std::fs::remove_file(&path);
        match &loaded.pages[0].annotations[0].kind {
            Kind::Area { points: p, unit, units_per_point } => {
                assert_eq!(*unit, crate::model::Unit::Cm);
                assert!((units_per_point - upp).abs() < 1e-4);
                assert!(p.iter().zip(&points).all(|(a, b)| a.distance(*b) < 0.5), "{p:?}");
            }
            other => panic!("area expected, got {other:?}"),
        }
        assert_eq!(loaded.pages[0].annotations[0].measured_label().unwrap(), label);
    }

    #[test]
    fn notebook_round_trip_keeps_annotations() {
        let mut doc = Document::new_notebook(PaperTemplate::Lined, Vec2::new(595.0, 842.0), 2);
        doc.pages[0].annotations.push(stroke(false));
        doc.pages[0].annotations.push(stroke(true));
        let rect = Rect::from_min_size(Pos2::new(50.0, 60.0), Vec2::new(100.0, 40.0));
        doc.pages[1].annotations.push(Annotation::new(Kind::Rect { rect }, Color32::RED, 2.0, 1.0));
        let path = temp_path("notebook");
        let out = save_document(&doc, &path).expect("save");
        assert!(out.bytes_written > 0);

        let loaded = load_pdf(&path).expect("load").doc;
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.pages.len(), 2);
        let kinds: Vec<&str> = loaded.pages[0].annotations.iter().map(|a| a.kind_name()).collect();
        assert_eq!(kinds, vec!["Ink", "Highlighter"]);
        let (a0, b0) = ink_ends(&doc.pages[0].annotations[0]);
        let (a1, b1) = ink_ends(&loaded.pages[0].annotations[0]);
        assert!(a0.distance(a1) < 0.5 && b0.distance(b1) < 0.5, "{a0:?}->{a1:?}, {b0:?}->{b1:?}");
        let hl = &loaded.pages[0].annotations[1];
        assert!((hl.opacity - 0.4).abs() < 0.02, "opacity {}", hl.opacity);
        assert!((hl.width - 12.0).abs() < 0.01);
        match &loaded.pages[1].annotations[0].kind {
            Kind::Rect { rect: r } => assert!((r.min - rect.min).length() < 0.5 && (r.max - rect.max).length() < 0.5, "{r:?}"),
            other => panic!("rect expected, got {other:?}"),
        }
        assert!(crate::pressure::looks_pressure_capable(match &loaded.pages[0].annotations[0].kind {
            Kind::Ink { points, .. } => points,
            _ => unreachable!(),
        }));
    }

    #[test]
    fn resaving_a_loaded_file_does_not_duplicate_annotations() {
        let mut doc = Document::new_notebook(PaperTemplate::Blank, Vec2::new(595.0, 842.0), 1);
        doc.pages[0].annotations.push(stroke(false));
        let first = temp_path("resave-a");
        save_document(&doc, &first).expect("save 1");
        let mut loaded = load_pdf(&first).expect("load 1").doc;
        assert_eq!(loaded.pages[0].annotations.len(), 1);
        loaded.pages[0].annotations.push(stroke(true));
        let second = temp_path("resave-b");
        save_document(&loaded, &second).expect("save 2");
        let again = load_pdf(&second).expect("load 2").doc;
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
        let kinds: Vec<&str> = again.pages[0].annotations.iter().map(|a| a.kind_name()).collect();
        assert_eq!(kinds, vec!["Ink", "Highlighter"]);
    }

    #[test]
    fn turkish_text_round_trips() {
        let mut doc = Document::new_notebook(PaperTemplate::Blank, Vec2::new(595.0, 842.0), 1);
        let rect = Rect::from_min_size(Pos2::new(60.0, 80.0), Vec2::new(200.0, 40.0));
        let text = "Işık ğüşiöç
İĞÜŞÖÇ";
        doc.pages[0].annotations.push(Annotation::new(
            Kind::Text { rect, text: text.into(), font_size: 14.0 },
            Color32::BLACK,
            1.0,
            1.0,
        ));
        let path = temp_path("text");
        save_document(&doc, &path).expect("save");
        let loaded = load_pdf(&path).expect("load").doc;
        let _ = std::fs::remove_file(&path);
        match &loaded.pages[0].annotations[0].kind {
            Kind::Text { text: t, rect: r, font_size } => {
                assert_eq!(t, text);
                assert!((font_size - 14.0).abs() < 0.01);
                assert!((r.min - rect.min).length() < 0.6, "{r:?}");
            }
            other => panic!("text expected, got {other:?}"),
        }
    }

    #[test]
    fn deleting_an_imported_annotation_removes_it_from_the_file() {
        let mut doc = Document::new_notebook(PaperTemplate::Blank, Vec2::new(595.0, 842.0), 1);
        doc.pages[0].annotations.push(stroke(false));
        doc.pages[0].annotations.push(stroke(true));
        let first = temp_path("delete-a");
        save_document(&doc, &first).expect("save 1");
        let mut loaded = load_pdf(&first).expect("load").doc;
        loaded.pages[0].annotations.remove(0);
        let second = temp_path("delete-b");
        save_document(&loaded, &second).expect("save 2");
        let again = load_pdf(&second).expect("load 2").doc;
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
        let kinds: Vec<&str> = again.pages[0].annotations.iter().map(|a| a.kind_name()).collect();
        assert_eq!(kinds, vec!["Highlighter"]);
    }
}
