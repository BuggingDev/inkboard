// SPDX-License-Identifier: GPL-3.0-or-later
//! Text recognition (OCR) for scanned PDF pages, through Tesseract.
//!
//! A page is rasterized at 300 dpi and handed to the `tesseract` command
//! (TSV output: one row per word with its box). Words are stored on the
//! page in PDF user space, so they survive page turns, and are
//!
//! * merged into the page text for Find (Ctrl+F) and "Highlight all";
//! * written into the saved PDF as an invisible text layer (render mode 3),
//!   so every PDF reader can search and copy the scanned text.
//!
//! Tesseract is an optional run-time dependency: Linux packages
//! `tesseract-ocr` (+ `tesseract-ocr-tur` …), on Windows the UB Mannheim
//! installer. [`find_tesseract`] looks on PATH and in the usual install
//! folders.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use egui::{Pos2, Rect};
use serde::{Deserialize, Serialize};

use crate::model::PageGeom;
use crate::textsearch::{PageText, TextChar};

/// Pixels per PDF point for recognition (300 dpi).
pub const OCR_SCALE: f32 = 300.0 / 72.0;

/// One recognized word; `rect` is in absolute PDF user space (y up).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OcrWord {
    pub text: String,
    pub rect: Rect,
    /// Words with the same line number belong to one text line.
    pub line: u32,
}

/// The tesseract executable, if installed.
pub fn find_tesseract() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("INKBOARD_TESSERACT").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    let exe = if cfg!(windows) { "tesseract.exe" } else { "tesseract" };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(v) = std::env::var_os(var) {
                dirs.push(PathBuf::from(&v).join("Tesseract-OCR"));
                dirs.push(PathBuf::from(&v).join("Programs").join("Tesseract-OCR"));
            }
        }
    } else {
        dirs.extend(["/usr/bin", "/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from));
    }
    dirs.into_iter().map(|d| d.join(exe)).find(|p| p.is_file())
}

fn command(exe: &PathBuf) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// Languages to ask for: English and Turkish when installed, plus the
/// interface language's model.
pub fn languages(exe: &PathBuf) -> String {
    let out = command(exe).arg("--list-langs").output().ok();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)).unwrap_or_default();
    let have: Vec<&str> = text.lines().map(str::trim).collect();
    let wanted: Vec<&str> = ["eng", "tur"].into_iter().filter(|l| have.contains(l)).collect();
    if wanted.is_empty() {
        "eng".into()
    } else {
        wanted.join("+")
    }
}

/// Parse tesseract's TSV output. `img_h` is the image height in pixels;
/// boxes are mapped to display page points with `1 / scale`.
pub fn parse_tsv(tsv: &str, scale: f32) -> Vec<(String, Rect, u32)> {
    let mut words = Vec::new();
    let mut line_ids: Vec<(u32, u32, u32)> = Vec::new();
    for row in tsv.lines().skip(1) {
        let cols: Vec<&str> = row.split('\t').collect();
        if cols.len() < 12 || cols[0] != "5" {
            continue;
        }
        let num = |i: usize| cols[i].trim().parse::<f32>().unwrap_or(-1.0);
        let text = cols[11].trim();
        if text.is_empty() || num(10) < 10.0 {
            continue;
        }
        let key = (num(2) as u32, num(3) as u32, num(4) as u32);
        let line = match line_ids.iter().position(|k| *k == key) {
            Some(i) => i,
            None => {
                line_ids.push(key);
                line_ids.len() - 1
            }
        } as u32;
        let (l, t, w, h) = (num(6), num(7), num(8), num(9));
        let r = Rect::from_min_size(Pos2::new(l, t), egui::vec2(w, h));
        words.push((text.to_string(), Rect::from_min_max((r.min.to_vec2() / scale).to_pos2(), (r.max.to_vec2() / scale).to_pos2()), line));
    }
    words
}

/// Recognize the text of a rendered page image (`png`, display page at
/// `scale` px/pt) and return the words in PDF user space.
pub fn recognize_png(exe: &PathBuf, langs: &str, png: &[u8], scale: f32, geom: &PageGeom) -> Result<Vec<OcrWord>, String> {
    let dir = std::env::temp_dir().join("inkboard-ocr");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(format!("page-{}-{}.png", std::process::id(), crate::model::new_page_uid()));
    std::fs::write(&file, png).map_err(|e| e.to_string())?;
    let out = command(exe).arg(&file).arg("stdout").args(["-l", langs, "--psm", "3", "tsv"]).output();
    let _ = std::fs::remove_file(&file);
    let out = out.map_err(|e| format!("tesseract: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("tesseract failed").to_string());
    }
    let tsv = String::from_utf8_lossy(&out.stdout);
    Ok(parse_tsv(&tsv, scale)
        .into_iter()
        .map(|(text, r, line)| OcrWord { text, rect: geom.to_user_rect(r), line })
        .collect())
}

/// Rasterize PDF page `pdf_index` of `bytes` and recognize it.
pub fn recognize_page(exe: &PathBuf, langs: &str, bytes: &Arc<Vec<u8>>, pdf_index: usize, geom: &PageGeom) -> Result<Vec<OcrWord>, String> {
    // Long pages (posters) are capped so the image stays reasonable.
    let side = geom.crop_w.max(geom.crop_h);
    let scale = OCR_SCALE.min(7000.0 / side.max(1.0));
    let img = crate::render::rasterize_page(bytes, pdf_index, scale)?;
    let [w, h] = img.resolution();
    let mut rgb = image::RgbImage::new(w as u32, h as u32);
    for (px, c) in rgb.pixels_mut().zip(img.pixels().iter()) {
        // Over white (the page is opaque, but be safe with transparency).
        let a = c.a() as u16;
        let ch = |v: u8| (v as u16 + (255 - a)).min(255) as u8;
        *px = image::Rgb([ch(c.r()), ch(c.g()), ch(c.b())]);
    }
    let mut png = Vec::new();
    rgb.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    recognize_png(exe, langs, &png, scale, geom)
}

/// The recognized words as searchable page text (display space).
pub fn page_text(words: &[OcrWord], geom: &PageGeom) -> PageText {
    let mut chars = Vec::new();
    let mut prev: Option<(u32, Rect)> = None;
    for w in words {
        let a = geom.to_display(w.rect.min);
        let b = geom.to_display(w.rect.max);
        let r = Rect::from_two_pos(a, b);
        if let Some((line, pr)) = prev {
            // A space between words; a line break counts as one too.
            let gap = if line == w.line { Rect::from_min_max(Pos2::new(pr.right(), r.top()), Pos2::new(r.left().max(pr.right()), r.bottom())) } else { pr };
            chars.push(TextChar { ch: ' ', rect: gap });
        }
        let n = w.text.chars().count().max(1) as f32;
        // Boxes run along the longer side of the word (rotated pages).
        let horizontal = r.width() >= r.height() || n == 1.0;
        for (i, ch) in w.text.chars().enumerate() {
            let (f0, f1) = (i as f32 / n, (i + 1) as f32 / n);
            let cr = if horizontal {
                Rect::from_min_max(Pos2::new(r.left() + r.width() * f0, r.top()), Pos2::new(r.left() + r.width() * f1, r.bottom()))
            } else {
                Rect::from_min_max(Pos2::new(r.left(), r.top() + r.height() * f0), Pos2::new(r.right(), r.top() + r.height() * f1))
            };
            chars.push(TextChar { ch, rect: cr });
        }
        prev = Some((w.line, r));
    }
    PageText { chars }
}

/// Plain text of the words, one line per text line.
pub fn plain_text(words: &[OcrWord]) -> String {
    let mut s = String::new();
    let mut line = None;
    for w in words {
        if let Some(l) = line {
            s.push(if l == w.line { ' ' } else { '\n' });
        }
        s.push_str(&w.text);
        line = Some(w.line);
    }
    s
}

/// Content stream and font for an invisible text layer with `words`.
///
/// The font is a simple Helvetica whose codes 32..=255 are assigned to the
/// characters actually used (any script), with a `/ToUnicode` map so text
/// extraction gives the right letters. Each word is scaled (`Tz`) to its
/// box. Returns the content and the (code -> char) table, or None when
/// there are no words. Characters beyond 224 distinct ones are dropped.
pub fn text_layer(words: &[OcrWord]) -> Option<(String, Vec<char>)> {
    use std::fmt::Write as _;
    let mut table: Vec<char> = Vec::new();
    let mut code_of = |c: char| -> Option<u8> {
        if let Some(i) = table.iter().position(|t| *t == c) {
            return Some(32 + i as u8);
        }
        if table.len() >= 224 {
            return None;
        }
        table.push(c);
        Some(32 + (table.len() - 1) as u8)
    };
    let mut s = String::from("q BT 3 Tr\n");
    let mut any = false;
    for w in words {
        let r = w.rect;
        let (h, wd) = (r.height(), r.width());
        if h <= 0.5 || wd <= 0.5 {
            continue;
        }
        let codes: Vec<u8> = w.text.chars().filter_map(&mut code_of).collect();
        if codes.is_empty() {
            continue;
        }
        let size = h;
        // All glyphs are 500/1000 em wide (see /Widths).
        let natural = codes.len() as f32 * 0.5 * size;
        let tz = (wd / natural * 100.0).clamp(1.0, 1000.0);
        let mut hex = String::new();
        for c in &codes {
            let _ = write!(hex, "{c:02X}");
        }
        // Baseline a fifth of the height above the bottom.
        let _ = writeln!(s, "/InkOCR {size:.2} Tf {tz:.1} Tz 1 0 0 1 {:.2} {:.2} Tm <{hex}> Tj", r.left(), r.top().min(r.bottom()) + h * 0.2);
        any = true;
    }
    s.push_str("ET Q\n");
    any.then_some((s, table))
}

/// `/ToUnicode` CMap for the table of [`text_layer`].
pub fn to_unicode_cmap(table: &[char]) -> String {
    use std::fmt::Write as _;
    let mut s = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /InkOCR-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<20> <FF>\nendcodespacerange\n",
    );
    for chunk in table.chunks(100).enumerate() {
        let (ci, chars) = chunk;
        let _ = writeln!(s, "{} beginbfchar", chars.len());
        for (i, c) in chars.iter().enumerate() {
            let code = 32 + ci * 100 + i;
            let mut utf16 = [0u16; 2];
            let units: String = c.encode_utf16(&mut utf16).iter().map(|u| format!("{u:04X}")).collect();
            let _ = writeln!(s, "<{code:02X}> <{units}>");
        }
        s.push_str("endbfchar\n");
    }
    s.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    s
}

/// Messages from the OCR worker.
pub enum OcrMsg {
    Progress { done: usize, total: usize },
    Page { uid: crate::model::PageUid, words: Vec<OcrWord> },
    Done { pages: usize, words: usize },
    Failed(String),
}

/// A running recognition of one document's scanned pages.
#[derive(Default)]
pub struct OcrJob {
    rx: Option<std::sync::mpsc::Receiver<OcrMsg>>,
    doc_uid: u64,
    /// (pages done, pages to do) while running.
    pub progress: Option<(usize, usize)>,
}

impl OcrJob {
    pub fn running(&self) -> bool {
        self.rx.is_some()
    }

    /// Recognize every PDF page of `doc` that has no text yet.
    pub fn start(&mut self, doc: &crate::model::Document, ctx: &egui::Context) {
        let (tx, rx) = std::sync::mpsc::channel();
        let bytes = doc.render_bytes.clone();
        let pages: Vec<(crate::model::PageUid, usize, PageGeom)> = doc
            .pages
            .iter()
            .filter(|p| p.ocr.is_empty())
            .filter_map(|p| Some((p.uid, p.source.pdf_index()?, p.geom.clone())))
            .collect();
        let ctx = ctx.clone();
        self.doc_uid = doc.uid;
        self.progress = Some((0, 0));
        self.rx = Some(rx);
        let _ = std::thread::Builder::new().name("inkboard-ocr".into()).spawn(move || {
            let send = |m: OcrMsg| {
                let _ = tx.send(m);
                ctx.request_repaint();
            };
            let Some(exe) = find_tesseract() else {
                send(OcrMsg::Failed(crate::i18n::tr("Tesseract bulunamadı. Linux: sudo apt install tesseract-ocr tesseract-ocr-tur · Windows: github.com/UB-Mannheim/tesseract").into()));
                return;
            };
            let langs = languages(&exe);
            // Only pages without a text layer.
            let text = crate::textsearch::extract(&bytes);
            let todo: Vec<_> = pages.into_iter().filter(|(_, i, _)| text.get(*i).is_none_or(|t| t.chars.iter().filter(|c| !c.ch.is_whitespace()).count() < 3)).collect();
            let (mut n_pages, mut n_words) = (0, 0);
            for (k, (uid, index, geom)) in todo.iter().enumerate() {
                send(OcrMsg::Progress { done: k, total: todo.len() });
                match recognize_page(&exe, &langs, &bytes, *index, geom) {
                    Ok(words) => {
                        if !words.is_empty() {
                            n_pages += 1;
                            n_words += words.len();
                            send(OcrMsg::Page { uid: *uid, words });
                        }
                    }
                    Err(e) => {
                        send(OcrMsg::Failed(e));
                        return;
                    }
                }
            }
            send(OcrMsg::Done { pages: n_pages, words: n_words });
        });
    }

    /// Apply finished pages to the active document (when it is the one being
    /// recognized) and report the end.
    pub fn pump(state: &mut crate::app::AppState) {
        use crate::i18n::{tr, trf};
        let Some(rx) = state.ocr.rx.as_ref() else { return };
        let mut finished = false;
        let mut msgs = Vec::new();
        while let Ok(m) = rx.try_recv() {
            msgs.push(m);
        }
        for m in msgs {
            match m {
                OcrMsg::Progress { done, total } => {
                    state.ocr.progress = Some((done, total));
                    state.info(trf("Metin tanınıyor… {} / {}", &[&(done + 1), &total]));
                }
                OcrMsg::Page { uid, words } => {
                    let target = state.ocr.doc_uid;
                    let doc = match state.doc.as_mut() {
                        Some(d) if d.uid == target => Some(d),
                        _ => state.tabs.parked_docs_mut().find(|d| d.uid == target),
                    };
                    if let Some(doc) = doc {
                        if let Some(p) = doc.pages.iter_mut().find(|p| p.uid == uid) {
                            p.ocr = words;
                            doc.dirty = true;
                        }
                    }
                }
                OcrMsg::Done { pages, words } => {
                    finished = true;
                    if pages == 0 {
                        state.info(tr("Taranmış sayfa yok: bütün sayfalarda zaten metin var."));
                    } else {
                        state.success(trf("OCR bitti: {} sayfa, {} kelime. Artık aranabilir; kaydedince diğer okuyucularda da.", &[&pages, &words]));
                    }
                }
                OcrMsg::Failed(e) => {
                    finished = true;
                    state.error(trf("OCR olmadı: {}", &[&e]));
                }
            }
        }
        if finished {
            state.ocr.rx = None;
            state.ocr.progress = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TSV: &str = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
1\t1\t0\t0\t0\t0\t0\t0\t2480\t3508\t-1\t\n\
5\t1\t1\t1\t1\t1\t300\t400\t250\t60\t96.1\tHello\n\
5\t1\t1\t1\t1\t2\t580\t400\t260\t60\t95.0\tWorld\n\
5\t1\t1\t1\t2\t1\t300\t500\t400\t60\t91.3\tÇığır\n\
5\t1\t1\t1\t2\t2\t720\t500\t40\t60\t3.0\t~\n";

    fn a4() -> PageGeom {
        PageGeom { crop_x0: 0.0, crop_y0: 0.0, crop_w: 595.0, crop_h: 842.0, rot: 0 }
    }

    #[test]
    fn tsv_words_become_searchable_text() {
        let geom = a4();
        let words: Vec<OcrWord> =
            parse_tsv(TSV, OCR_SCALE).into_iter().map(|(text, r, line)| OcrWord { text, rect: geom.to_user_rect(r), line }).collect();
        assert_eq!(words.len(), 3, "low-confidence noise is dropped");
        assert_eq!(plain_text(&words), "Hello World\nÇığır");
        // 300 px at 300 dpi = 72 pt.
        assert!((geom.to_display(words[0].rect.min).x - 72.0).abs() < 0.5 || (geom.to_display(words[0].rect.max).x - 72.0).abs() < 0.5);
        let text = page_text(&words, &geom);
        let hits = crate::textsearch::search(&[text.clone()], "world ÇIĞIR");
        assert_eq!(hits.len(), 1, "Turkish case folds and the line break is a space");
        let hit = crate::textsearch::search(&[text], "Hello")[0].rects[0];
        assert!((hit.left() - 72.0).abs() < 1.0 && (hit.top() - 96.0).abs() < 1.0, "{hit:?}");
    }

    /// Real recognition when tesseract is installed (CI installs it on Linux).
    #[test]
    fn tesseract_reads_a_rendered_page() {
        let Some(exe) = find_tesseract() else {
            eprintln!("tesseract not installed; skipping");
            return;
        };
        let bytes = Arc::new(crate::textsearch::tests::text_pdf());
        let words = recognize_page(&exe, &languages(&exe), &bytes, 0, &a4_of(&bytes)).expect("ocr");
        let text = plain_text(&words);
        assert!(text.contains("Hello") && text.contains("Mitochondria"), "{text:?}");
    }

    fn a4_of(bytes: &Arc<Vec<u8>>) -> PageGeom {
        let doc = crate::pdfio::load_pdf_bytes("t.pdf".into(), bytes.to_vec()).unwrap().doc;
        doc.pages[0].geom.clone()
    }

    #[test]
    fn text_layer_maps_every_letter() {
        let geom = a4();
        let words: Vec<OcrWord> =
            parse_tsv(TSV, OCR_SCALE).into_iter().map(|(text, r, line)| OcrWord { text, rect: geom.to_user_rect(r), line }).collect();
        let (content, table) = text_layer(&words).unwrap();
        assert!(content.contains("3 Tr") && content.contains("/InkOCR"));
        for c in "HeloWrdÇığ".chars() {
            assert!(table.contains(&c), "{c}");
        }
        let cmap = to_unicode_cmap(&table);
        assert!(cmap.contains("<0131>"), "dotless i");
    }
}
