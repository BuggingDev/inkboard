// SPDX-License-Identifier: GPL-3.0-or-later
//! Highlighter compositing.
//!
//! A real highlighter darkens the paper but leaves black text black. egui
//! can only alpha-blend, which washes text out, so highlighter ink on PDF
//! pages is *multiplied* into the page raster on a worker thread:
//!
//! ```text
//! out = page_raster x (1 - a + a * highlighter_color)     per channel
//! ```
//!
//! where `a` is the highlighter opacity, applied over the stroke's filled
//! outline (anti-aliased coverage). Overlapping parts of *one* stroke are
//! covered once (non-zero fill of the outline polygon); two overlapping
//! strokes multiply twice, like real ink. Over white paper this is exactly
//! the alpha blend egui draws, so swapping the egui-drawn stroke for the
//! composite only changes the text under it.
//!
//! The canvas asks for a composite per visible PDF page whose highlighter
//! set is non-empty: `request(page_uid, raster, bucket, scale, highlights,
//! hash)`. `hash` is [`highlight_hash`] of the highlighter annotations; a
//! composite is reused while page, raster bucket and hash match. Until the
//! new composite is ready the canvas keeps showing the previous one of that
//! page ([`Compositor::latest`]) and paints only the highlighters not baked
//! into it with egui, so finishing a stroke never flickers.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use egui::{ColorImage, Context, TextureHandle, TextureId, TextureOptions, Vec2};

use crate::model::{Annotation, Kind, PageUid};

/// Composites unused for this many frames are dropped.
const IDLE_FRAMES: u64 = 600;

/// A finished composite of one page.
struct Entry {
    hash: u64,
    bucket: u32,
    texture: TextureHandle,
    /// `Annotation::fingerprint()` of every highlighter baked in.
    baked: HashSet<u64>,
    last_used: u64,
}

struct Job {
    generation: u64,
    page: PageUid,
    hash: u64,
    bucket: u32,
    base: Arc<ColorImage>,
    scale: Vec2,
    highlights: Vec<Annotation>,
}

struct Done {
    generation: u64,
    page: PageUid,
    hash: u64,
    bucket: u32,
    image: ColorImage,
    baked: HashSet<u64>,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    closed: bool,
}

pub struct Compositor {
    textures: HashMap<PageUid, Entry>,
    queue: Arc<(Mutex<Queue>, Condvar)>,
    rx: Receiver<Done>,
    /// Latest requested (hash, bucket) per page.
    in_flight: HashMap<PageUid, (u64, u32)>,
    generation: u64,
    frame: u64,
}

impl Compositor {
    pub fn new(ctx: Context) -> Self {
        let queue: Arc<(Mutex<Queue>, Condvar)> = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let (tx, rx) = mpsc::channel();
        spawn_worker(ctx, queue.clone(), tx);
        Self { textures: HashMap::new(), queue, rx, in_flight: HashMap::new(), generation: 0, frame: 0 }
    }

    /// Drop all composites (document changed).
    pub fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.textures.clear();
        self.in_flight.clear();
        if let Ok(mut q) = self.queue.0.lock() {
            q.jobs.clear();
        }
        while self.rx.try_recv().is_ok() {}
    }

    /// Request a composite of `base` (page raster of render bucket `bucket`,
    /// original colors; `scale` = raster pixels per page unit in x and y)
    /// with `highlights` (highlighter annotations of the page, page space).
    /// `hash` = `highlight_hash(&highlights)`.
    pub fn request(
        &mut self,
        page: PageUid,
        base: Arc<ColorImage>,
        bucket: u32,
        scale: Vec2,
        highlights: Vec<Annotation>,
        hash: u64,
    ) {
        if self.textures.get(&page).is_some_and(|e| e.hash == hash && e.bucket == bucket) {
            return;
        }
        if self.in_flight.get(&page) == Some(&(hash, bucket)) {
            return;
        }
        let job = Job { generation: self.generation, page, hash, bucket, base, scale, highlights };
        if let Ok(mut q) = self.queue.0.lock() {
            // Newest wins: one queued job per page.
            q.jobs.retain(|j| j.page != page);
            q.jobs.push_back(job);
        }
        self.queue.1.notify_one();
        self.in_flight.insert(page, (hash, bucket));
    }

    /// Upload finished composites and drop unused ones. Call once per frame.
    pub fn pump(&mut self, ctx: &Context) {
        self.frame += 1;
        while let Ok(done) = self.rx.try_recv() {
            if done.generation != self.generation {
                continue;
            }
            if self.in_flight.get(&done.page) == Some(&(done.hash, done.bucket)) {
                self.in_flight.remove(&done.page);
            }
            let frame = self.frame;
            match self.textures.get_mut(&done.page) {
                Some(entry) => {
                    entry.texture.set(done.image, TextureOptions::LINEAR);
                    entry.hash = done.hash;
                    entry.bucket = done.bucket;
                    entry.baked = done.baked;
                    entry.last_used = frame;
                }
                None => {
                    let texture = ctx.load_texture(format!("composite-{}", done.page), done.image, TextureOptions::LINEAR);
                    self.textures.insert(
                        done.page,
                        Entry { hash: done.hash, bucket: done.bucket, texture, baked: done.baked, last_used: frame },
                    );
                }
            }
        }
        let frame = self.frame;
        self.textures.retain(|_, e| e.last_used + IDLE_FRAMES >= frame);
    }

    /// The latest composite of `page` made from render bucket `bucket`,
    /// whatever its hash: its texture, the fingerprints of the highlighters
    /// baked into it, and its hash.
    pub fn latest(&mut self, page: PageUid, bucket: u32) -> Option<(TextureId, HashSet<u64>, u64)> {
        let frame = self.frame;
        let entry = self.textures.get_mut(&page).filter(|e| e.bucket == bucket)?;
        entry.last_used = frame;
        Some((entry.texture.id(), entry.baked.clone(), entry.hash))
    }

    /// A composite is being made.
    pub fn is_busy(&self) -> bool {
        !self.in_flight.is_empty()
    }
}

impl Drop for Compositor {
    fn drop(&mut self) {
        if let Ok(mut q) = self.queue.0.lock() {
            q.closed = true;
            q.jobs.clear();
        }
        self.queue.1.notify_all();
    }
}

fn spawn_worker(ctx: Context, queue: Arc<(Mutex<Queue>, Condvar)>, out: Sender<Done>) {
    let spawned = thread::Builder::new().name("inkboard-composite".into()).spawn(move || {
        loop {
            let job = {
                let (lock, cvar) = &*queue;
                let Ok(mut q) = lock.lock() else { return };
                loop {
                    if let Some(job) = q.jobs.pop_front() {
                        break job;
                    }
                    if q.closed {
                        return;
                    }
                    q = match cvar.wait(q) {
                        Ok(q) => q,
                        Err(_) => return,
                    };
                }
            };
            let image = composite(&job.base, job.scale, &job.highlights);
            let baked = job.highlights.iter().map(Annotation::fingerprint).collect();
            let done = Done { generation: job.generation, page: job.page, hash: job.hash, bucket: job.bucket, image, baked };
            if out.send(done).is_err() {
                return;
            }
            ctx.request_repaint();
        }
    });
    if let Err(e) = spawned {
        log::warn!("compositor thread not started: {e}");
    }
}

/// Hash of a page's highlighter annotations (geometry, color, opacity,
/// width). Order-sensitive.
pub fn highlight_hash(highlights: &[Annotation]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for a in highlights {
        a.fingerprint().hash(&mut h);
    }
    h.finish()
}

/// The highlighter annotations of a page (ink with `highlighter: true` and
/// `Kind::Highlight`).
pub fn highlighters(annotations: &[Annotation]) -> Vec<Annotation> {
    annotations.iter().filter(|a| a.is_highlighter()).cloned().collect()
}

/// Filled path of a highlighter annotation in page space (`None` for other
/// kinds or degenerate geometry).
pub fn highlighter_path(ann: &Annotation) -> Option<tiny_skia::Path> {
    let mut pb = tiny_skia::PathBuilder::new();
    match &ann.kind {
        Kind::Ink { points, highlighter: true, .. } => {
            let opts = crate::ink::OutlineOptions::for_points(points, ann.width);
            let outline = crate::ink::outline::outline_polygon(points, &opts);
            let (first, rest) = outline.split_first()?;
            if rest.len() < 2 {
                return None;
            }
            pb.move_to(first.x, first.y);
            for p in rest {
                pb.line_to(p.x, p.y);
            }
            pb.close();
        }
        Kind::Highlight { rects } => {
            for r in rects {
                if let Some(rr) = tiny_skia::Rect::from_ltrb(r.min.x, r.min.y, r.max.x, r.max.y) {
                    pb.push_rect(rr);
                }
            }
        }
        _ => return None,
    }
    pb.finish()
}

/// Paint for multiplying a highlighter annotation.
pub fn highlighter_paint(ann: &Annotation) -> tiny_skia::Paint<'static> {
    let mut paint = tiny_skia::Paint::default();
    let alpha = (ann.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    paint.set_color_rgba8(ann.color.r(), ann.color.g(), ann.color.b(), alpha);
    paint.blend_mode = tiny_skia::BlendMode::Multiply;
    paint.anti_alias = true;
    paint
}

/// Multiply `highlights` into a copy of `base` (pure function, used by the
/// worker and tests). `scale` = raster pixels per page unit (x, y).
pub fn composite(base: &ColorImage, scale: Vec2, highlights: &[Annotation]) -> ColorImage {
    let [w, h] = base.resolution();
    let Some(mut pixmap) = tiny_skia::Pixmap::new(w as u32, h as u32) else { return base.clone() };
    // Both egui's Color32 and tiny-skia store premultiplied RGBA.
    for (dst, c) in pixmap.data_mut().chunks_exact_mut(4).zip(base.pixels()) {
        dst.copy_from_slice(&c.to_array());
    }
    let xf = tiny_skia::Transform::from_scale(scale.x, scale.y);
    for ann in highlights {
        if let Some(path) = highlighter_path(ann) {
            pixmap.fill_path(&path, &highlighter_paint(ann), tiny_skia::FillRule::Winding, xf, None);
        }
    }
    let pixels = pixmap
        .data()
        .chunks_exact(4)
        .map(|px| egui::Color32::from_rgba_premultiplied(px[0], px[1], px[2], px[3]))
        .collect();
    ColorImage::new([w, h], pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::InkPoint;
    use egui::{Color32, Pos2, Rect};

    fn page(w: usize, h: usize) -> ColorImage {
        // White page with a black "text" bar across the middle.
        let mut px = vec![Color32::WHITE; w * h];
        for y in h / 2 - 2..h / 2 + 2 {
            for x in 0..w {
                px[y * w + x] = Color32::BLACK;
            }
        }
        ColorImage::new([w, h], px)
    }

    #[test]
    fn multiply_keeps_text_black_and_tints_paper() {
        let base = page(40, 40);
        let ann = Annotation::new(Kind::Highlight { rects: vec![Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(15.0, 15.0))] }, Color32::from_rgb(255, 230, 0), 1.0, 0.5);
        // 2 px per page unit: the highlight covers pixels 0..30.
        let out = composite(&base, Vec2::splat(2.0), &[ann]);
        let at = |x: usize, y: usize| out.pixels()[y * 40 + x];
        // Paper under the highlight: yellow tint (blue channel reduced).
        let paper = at(10, 5);
        assert_eq!(paper.r(), 255);
        assert!(paper.b() < 160 && paper.b() > 100, "{paper:?}");
        // Text under the highlight stays black.
        assert_eq!(at(10, 20), Color32::BLACK);
        // Outside the highlight: unchanged.
        assert_eq!(at(10, 35), Color32::WHITE);
    }

    #[test]
    fn overlapping_strokes_multiply_twice_but_one_stroke_once() {
        let base = ColorImage::new([60, 20], vec![Color32::WHITE; 1200]);
        let stroke = |y: f32| {
            Annotation::new(
                Kind::Ink {
                    points: vec![InkPoint::new(Pos2::new(2.0, y), 1.0), InkPoint::new(Pos2::new(58.0, y), 1.0), InkPoint::new(Pos2::new(2.0, y + 0.5), 1.0)],
                    highlighter: true,
                },
                Color32::from_rgb(0, 200, 255),
                8.0,
                0.4,
            )
        };
        let one = composite(&base, Vec2::splat(1.0), &[stroke(10.0)]);
        let two = composite(&base, Vec2::splat(1.0), &[stroke(10.0), stroke(10.0)]);
        let r1 = one.pixels()[10 * 60 + 30].r();
        let r2 = two.pixels()[10 * 60 + 30].r();
        // The stroke doubles back on itself but is covered once...
        assert!((150..=160).contains(&r1), "{r1}");
        // ...while a second stroke darkens again.
        assert!(r2 < r1 - 30, "{r1} vs {r2}");
    }

    #[test]
    fn hash_changes_with_geometry() {
        let a = Annotation::new(Kind::Highlight { rects: vec![Rect::from_min_size(Pos2::ZERO, Vec2::splat(5.0))] }, Color32::YELLOW, 1.0, 0.4);
        let mut b = a.clone();
        assert_eq!(highlight_hash(&[a.clone()]), highlight_hash(&[b.clone()]));
        if let Kind::Highlight { rects } = &mut b.kind {
            rects[0] = rects[0].translate(Vec2::X);
        }
        assert_ne!(highlight_hash(&[a]), highlight_hash(&[b]));
    }
}
