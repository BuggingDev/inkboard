// SPDX-License-Identifier: GPL-3.0-or-later
//! Background PDF rasterization (hayro) for page textures and thumbnails.
//!
//! * One worker thread per manager; jobs carry the document bytes (`Arc`),
//!   the PDF page index and the target pixel size.
//! * [`RenderManager::texture`] returns the texture for the requested scale
//!   bucket, or - while that is still rendering - the closest available
//!   scale of the same page (progressive: a blurry page at once instead of
//!   an empty one).
//! * Newest requests win: a page has at most one queued job (a new zoom
//!   level replaces the queued one), jobs of pages that were not requested
//!   in the previous frame (scrolled away) are dropped, and while another
//!   scale of the page is already shown a new scale is only rendered after
//!   the zoom has been stable for [`ZOOM_SETTLE`] (pinch-zooming does not
//!   queue a raster per step).
//! * Size is bounded: a raster has at most [`MAX_SIDE`] pixels on its long
//!   side and [`MAX_PIXELS`] pixels in total (beyond that the page is shown
//!   slightly soft instead of exhausting memory).
//! * Memory is bounded: least-recently used rasters beyond [`BUDGET_BYTES`]
//!   or unused for [`IDLE_FRAMES`] frames are evicted.
//! * Night mode inverts the page colors for reading in the dark (only the
//!   textures; toggling re-uploads the kept images, nothing is rendered
//!   again).
//! * The CPU image of each finished raster (original colors) is kept
//!   ([`RenderManager::image`]) so the compositor can multiply highlighter
//!   strokes into it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use crate::i18n::{tr, trf};

/// Longest raster side in pixels.
pub const MAX_SIDE: u32 = 6144;
/// Most pixels in one raster (~24 MP, 96 MB as RGBA).
pub const MAX_PIXELS: u64 = 24_000_000;
/// Memory budget of kept rasters (textures + CPU images).
pub const BUDGET_BYTES: usize = 640 * 1024 * 1024;
/// Rasters unused for this many frames are evicted.
pub const IDLE_FRAMES: u64 = 600;
/// A new scale of an already shown page waits this long for the zoom to
/// settle.
pub const ZOOM_SETTLE: Duration = Duration::from_millis(140);
/// Most queued jobs.
const MAX_QUEUE: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RenderKey {
    pub page: usize,
    pub scale_bucket: u32,
}

pub struct RenderResult {
    pub key: RenderKey,
    pub image: Arc<ColorImage>,
    pub generation: u64,
}

struct RenderJob {
    key: RenderKey,
    generation: u64,
    bytes: Arc<Vec<u8>>,
    width: u32,
    height: u32,
}

#[derive(Default)]
struct JobQueue {
    jobs: VecDeque<RenderJob>,
    closed: bool,
}

type SharedQueue = Arc<(Mutex<JobQueue>, Condvar)>;

struct Entry {
    texture: TextureHandle,
    image: Arc<ColorImage>,
    last_used: u64,
}

impl Entry {
    fn bytes(&self) -> usize {
        let [w, h] = self.image.resolution();
        // GPU texture + CPU copy.
        w * h * 4 * 2
    }
}

pub struct RenderManager {
    ctx: Context,
    queue: SharedQueue,
    rx: Receiver<RenderResult>,
    entries: HashMap<RenderKey, Entry>,
    pending: HashSet<RenderKey>,
    /// Frame in which each queued key was last requested.
    requested: HashMap<RenderKey, u64>,
    /// Per page: the bucket asked for and since when (zoom settling).
    wanted: HashMap<usize, (u32, Instant)>,
    generation: u64,
    night: bool,
    frame: u64,
}

impl RenderManager {
    pub fn new(ctx: Context) -> Self {
        let queue: SharedQueue = Arc::new((Mutex::new(JobQueue::default()), Condvar::new()));
        let (res_tx, rx) = mpsc::channel::<RenderResult>();
        let source = queue.clone();
        spawn_worker(
            ctx.clone(),
            move || {
                let (lock, cvar) = &*source;
                let mut q = lock.lock().ok()?;
                loop {
                    if let Some(job) = q.jobs.pop_front() {
                        return Some(job);
                    }
                    if q.closed {
                        return None;
                    }
                    q = cvar.wait(q).ok()?;
                }
            },
            res_tx,
        );
        Self {
            ctx,
            queue,
            rx,
            entries: HashMap::new(),
            pending: HashSet::new(),
            requested: HashMap::new(),
            wanted: HashMap::new(),
            generation: 0,
            night: false,
            frame: 0,
        }
    }

    /// Drop all rasters (document changed).
    pub fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.entries.clear();
        self.pending.clear();
        self.requested.clear();
        self.wanted.clear();
        if let Ok(mut q) = self.queue.0.lock() {
            q.jobs.clear();
        }
        while self.rx.try_recv().is_ok() {}
    }

    /// Invert page colors (night reading). Re-uploads the kept images.
    pub fn set_night_mode(&mut self, on: bool) {
        if self.night == on {
            return;
        }
        self.night = on;
        for entry in self.entries.values_mut() {
            let shown = if on { invert(&entry.image) } else { (*entry.image).clone() };
            entry.texture.set(shown, TextureOptions::LINEAR);
        }
    }

    pub fn night_mode(&self) -> bool {
        self.night
    }

    /// CPU image of a finished raster for `page` at `scale` (exact bucket).
    pub fn image(&self, page: usize, scale: f32) -> Option<Arc<ColorImage>> {
        let key = RenderKey { page, scale_bucket: Self::scale_bucket(scale) };
        self.entries.get(&key).map(|e| e.image.clone())
    }

    /// Requests are still being rendered.
    pub fn is_busy(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn scale_bucket(scale: f32) -> u32 {
        ((scale / 0.25).round().max(1.0) as u32).saturating_mul(25)
    }

    /// Scale and pixel size after the raster size limits.
    pub fn limited(scale: f32, width: u32, height: u32, max_side: u32) -> (f32, u32, u32) {
        let (w, h) = (width.max(1) as f64, height.max(1) as f64);
        let side = (max_side.min(MAX_SIDE).max(256)) as f64 / w.max(h);
        let area = (MAX_PIXELS as f64 / (w * h)).sqrt();
        let k = side.min(area).min(1.0);
        if k >= 1.0 {
            return (scale, width.max(1), height.max(1));
        }
        (scale * k as f32, (w * k).floor().max(1.0) as u32, (h * k).floor().max(1.0) as u32)
    }

    /// Ask for PDF page `page` at `scale` physical pixels per point,
    /// `width` × `height` pixels. Call every frame for every visible page.
    pub fn request(&mut self, page: usize, scale: f32, bytes: Arc<Vec<u8>>, width: u32, height: u32) {
        let max_side = self.ctx.input(|i| i.max_texture_side) as u32;
        let (scale, width, height) = Self::limited(scale, width, height, max_side);
        let key = RenderKey { page, scale_bucket: Self::scale_bucket(scale) };
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.last_used = self.frame;
            return;
        }
        if self.pending.contains(&key) {
            self.requested.insert(key, self.frame);
            return;
        }
        // Zoom settling: keep showing the old scale until the zoom rests.
        let now = Instant::now();
        let since = match self.wanted.get(&page) {
            Some(&(bucket, t)) if bucket == key.scale_bucket => t,
            _ => {
                self.wanted.insert(page, (key.scale_bucket, now));
                now
            }
        };
        let shown = self.entries.keys().any(|k| k.page == page);
        if shown && now.duration_since(since) < ZOOM_SETTLE {
            self.ctx.request_repaint_after(ZOOM_SETTLE);
            return;
        }
        let job = RenderJob { key, generation: self.generation, bytes, width, height };
        let Ok(mut q) = self.queue.0.lock() else { return };
        // One queued job per page: the newest scale wins.
        q.jobs.retain(|j| {
            let keep = j.key.page != page;
            if !keep {
                self.pending.remove(&j.key);
                self.requested.remove(&j.key);
            }
            keep
        });
        q.jobs.push_back(job);
        while q.jobs.len() > MAX_QUEUE {
            if let Some(old) = q.jobs.pop_front() {
                self.pending.remove(&old.key);
                self.requested.remove(&old.key);
            }
        }
        drop(q);
        self.queue.1.notify_one();
        self.pending.insert(key);
        self.requested.insert(key, self.frame);
    }

    /// Start of a frame: take finished rasters, drop jobs of pages that
    /// were not requested in the previous frame, evict unused rasters.
    pub fn pump(&mut self, ctx: &Context) {
        self.frame += 1;
        while let Ok(res) = self.rx.try_recv() {
            self.pending.remove(&res.key);
            self.requested.remove(&res.key);
            if res.generation != self.generation {
                continue;
            }
            // `image` keeps the original colors (the compositor multiplies
            // highlighters into them); only the texture is inverted.
            let shown = if self.night { invert(&res.image) } else { (*res.image).clone() };
            let texture = ctx.load_texture(
                format!("page-{}-{}", res.key.page, res.key.scale_bucket),
                shown,
                TextureOptions::LINEAR,
            );
            self.entries.insert(res.key, Entry { texture, image: res.image, last_used: self.frame });
        }

        // Scrolled away before the worker got to it.
        let frame = self.frame;
        let stale: HashSet<RenderKey> =
            self.requested.iter().filter(|(_, f)| **f + 2 < frame).map(|(k, _)| *k).collect();
        if !stale.is_empty() {
            if let Ok(mut q) = self.queue.0.lock() {
                q.jobs.retain(|j| !stale.contains(&j.key));
            }
            for key in &stale {
                // A job already being rendered still arrives; others are gone.
                self.requested.remove(key);
                self.pending.remove(key);
            }
        }
        self.evict();
    }

    fn evict(&mut self) {
        let frame = self.frame;
        self.entries.retain(|_, e| e.last_used + IDLE_FRAMES >= frame);
        let mut total: usize = self.entries.values().map(Entry::bytes).sum();
        if total <= BUDGET_BYTES {
            return;
        }
        let mut order: Vec<(u64, RenderKey, usize)> =
            self.entries.iter().map(|(k, e)| (e.last_used, *k, e.bytes())).collect();
        order.sort_by_key(|(used, _, _)| *used);
        for (used, key, bytes) in order {
            if total <= BUDGET_BYTES || used + 1 >= frame {
                break; // never evict what this or the last frame showed
            }
            self.entries.remove(&key);
            total -= bytes;
        }
    }

    /// Texture of `page` for `scale`: the exact bucket, else the closest
    /// available scale of that page (shown stretched until the exact one is
    /// ready).
    pub fn texture(&mut self, page: usize, scale: f32) -> Option<(egui::TextureId, u32)> {
        // The exact bucket after the size limit is unknown here (it depends
        // on the page size); the closest bucket in log space covers it.
        let wanted = Self::scale_bucket(scale.max(0.01)).max(1);
        let best = self
            .entries
            .keys()
            .filter(|k| k.page == page)
            .min_by(|a, b| {
                let da = ((a.scale_bucket.max(1) as f32) / wanted as f32).ln().abs();
                let db = ((b.scale_bucket.max(1) as f32) / wanted as f32).ln().abs();
                // Prefer the sharper raster on ties.
                da.total_cmp(&db).then(b.scale_bucket.cmp(&a.scale_bucket))
            })
            .copied()?;
        let frame = self.frame;
        let entry = self.entries.get_mut(&best)?;
        entry.last_used = frame;
        Some((entry.texture.id(), best.scale_bucket))
    }

    /// CPU image of the raster of `page` in render bucket `bucket`.
    pub fn image_bucket(&self, page: usize, bucket: u32) -> Option<Arc<ColorImage>> {
        self.entries.get(&RenderKey { page, scale_bucket: bucket }).map(|e| e.image.clone())
    }

    /// Drop rasters of pages farther than `keep_radius` from `current`.
    pub fn evict_far(&mut self, current: usize, keep_radius: usize) {
        let keep = |p: usize| p + keep_radius >= current && p <= current + keep_radius;
        self.entries.retain(|k, _| keep(k.page));
    }
}

impl Drop for RenderManager {
    fn drop(&mut self) {
        if let Ok(mut q) = self.queue.0.lock() {
            q.closed = true;
            q.jobs.clear();
        }
        self.queue.1.notify_all();
    }
}

fn spawn_worker(ctx: Context, mut next_job: impl FnMut() -> Option<RenderJob> + Send + 'static, out: Sender<RenderResult>) {
    thread::Builder::new()
        .name("inkboard-render".into())
        .spawn(move || {
            let mut cache = hayro::RenderCache::default();
            let mut last_gen: u64 = u64::MAX;
            let mut pdf: Option<hayro::hayro_syntax::Pdf> = None;
            let mut last_ptr: usize = 0;
            let interpreter_settings = hayro::hayro_interpret::InterpreterSettings::default();

            while let Some(job) = next_job() {
                let ptr = Arc::as_ptr(&job.bytes) as usize;
                if pdf.is_none() || job.generation != last_gen || ptr != last_ptr {
                    let data: hayro::hayro_syntax::PdfData = Arc::unwrap_or_clone(job.bytes.clone()).into();
                    match hayro::hayro_syntax::Pdf::new(data) {
                        Ok(p) => {
                            pdf = Some(p);
                            last_gen = job.generation;
                            last_ptr = ptr;
                            cache = hayro::RenderCache::default();
                        }
                        Err(_) => {
                            continue;
                        }
                    }
                }
                let Some(pdf_ref) = pdf.as_ref() else { continue };
                let Some(page) = pdf_ref.pages().get(job.key.page) else {
                    continue;
                };

                let (pw, ph) = page.render_dimensions();
                let sx = job.width as f32 / pw.max(1.0);
                let sy = job.height as f32 / ph.max(1.0);
                let scale = sx.min(sy).max(0.01);
                let render_settings = hayro::RenderSettings::default();
                let pixmap_settings = hayro::PixmapSettings {
                    x_scale: scale,
                    y_scale: scale,
                    ..Default::default()
                };

                let pixmap = hayro::render(
                    page,
                    &cache,
                    &interpreter_settings,
                    &render_settings,
                    &pixmap_settings,
                );

                let w = pixmap.width() as usize;
                let h = pixmap.height() as usize;
                let rgba = pixmap.data_as_u8_slice();
                // Premultiplied RGBA -> unmultiplied for egui.
                let mut pixels: Vec<egui::Color32> = Vec::with_capacity(w * h);
                for px in rgba.chunks_exact(4) {
                    let a = px[3] as u32;
                    if a == 0 {
                        pixels.push(egui::Color32::TRANSPARENT);
                    } else if a == 255 {
                        pixels.push(egui::Color32::from_rgba_unmultiplied(px[0], px[1], px[2], 255));
                    } else {
                        let r = ((px[0] as u32 * 255 + a / 2) / a).min(255) as u8;
                        let g = ((px[1] as u32 * 255 + a / 2) / a).min(255) as u8;
                        let b = ((px[2] as u32 * 255 + a / 2) / a).min(255) as u8;
                        pixels.push(egui::Color32::from_rgba_unmultiplied(r, g, b, px[3]));
                    }
                }
                let image = Arc::new(ColorImage::new([w, h], pixels));

                if out.send(RenderResult { key: job.key, image, generation: job.generation }).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        })
        .ok();
}

pub struct ThumbManager {
    tx: SyncSender<RenderJob>,
    rx: Receiver<RenderResult>,
    textures: HashMap<usize, TextureHandle>,
    pending: HashSet<usize>,
    generation: u64,
}

impl ThumbManager {
    pub fn new(ctx: Context) -> Self {
        let (tx, job_rx) = mpsc::sync_channel::<RenderJob>(8);
        let (res_tx, rx) = mpsc::channel::<RenderResult>();
        spawn_worker(ctx, move || job_rx.recv().ok(), res_tx);
        Self { tx, rx, textures: HashMap::new(), pending: HashSet::new(), generation: 0 }
    }

    pub fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.textures.clear();
        self.pending.clear();
        while self.rx.try_recv().is_ok() {}
    }

    pub fn request(&mut self, page: usize, bytes: Arc<Vec<u8>>, width: u32, height: u32) {
        if self.textures.contains_key(&page) || self.pending.contains(&page) { return; }
        let key = RenderKey { page, scale_bucket: 0 };
        let job = RenderJob { key, generation: self.generation, bytes, width, height };
        match self.tx.try_send(job) {
            Ok(()) => { self.pending.insert(page); }
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {}
        }
    }

    pub fn pump(&mut self, ctx: &Context) {
        while let Ok(res) = self.rx.try_recv() {
            self.pending.remove(&res.key.page);
            if res.generation != self.generation { continue; }
            let tex = ctx.load_texture(
                format!("thumb-{}", res.key.page),
                (*res.image).clone(),
                TextureOptions::LINEAR,
            );
            self.textures.insert(res.key.page, tex);
        }
    }

    /// Thumbnail texture of PDF page `page`, if rendered.
    pub fn texture(&self, page: usize) -> Option<&TextureHandle> {
        self.textures.get(&page)
    }
}





/// Invert the luminance of an image (night mode).
pub fn invert(image: &ColorImage) -> ColorImage {
    let pixels = image
        .pixels()
        .iter()
        .map(|c| Color32::from_rgba_unmultiplied(255 - c.r(), 255 - c.g(), 255 - c.b(), c.a()))
        .collect();
    ColorImage::new(image.resolution(), pixels)
}

/// Rasterize PDF page `page_index` of `bytes` at `scale` pixels per point,
/// on a white background, synchronously (export, tests).
pub fn rasterize_page(bytes: &Arc<Vec<u8>>, page_index: usize, scale: f32) -> Result<ColorImage, String> {
    let data: hayro::hayro_syntax::PdfData = Arc::unwrap_or_clone(bytes.clone()).into();
    let pdf = hayro::hayro_syntax::Pdf::new(data).map_err(|e| trf("PDF açılamadı: {}", &[&format!("{:?}", e)]))?;
    let page = pdf.pages().get(page_index).ok_or_else(|| tr("Sayfa bulunamadı").to_string())?;
    let pixmap_settings = hayro::PixmapSettings {
        x_scale: scale,
        y_scale: scale,
        bg_color: hayro::vello_cpu::peniko::color::AlphaColor::from_rgba8(255, 255, 255, 255),
        ..Default::default()
    };
    let interpreter_settings = hayro::hayro_interpret::InterpreterSettings::default();
    let cache = hayro::RenderCache::default();
    let rendered = hayro::render(page, &cache, &interpreter_settings, &hayro::RenderSettings::default(), &pixmap_settings);
    let (w, h) = (rendered.width() as usize, rendered.height() as usize);
    let pixels = rendered
        .data_as_u8_slice()
        .chunks_exact(4)
        .map(|px| {
            let a = px[3] as u32;
            if a == 0 {
                Color32::TRANSPARENT
            } else if a == 255 {
                Color32::from_rgba_unmultiplied(px[0], px[1], px[2], 255)
            } else {
                let un = |c: u8| ((c as u32 * 255 + a / 2) / a).min(255) as u8;
                Color32::from_rgba_unmultiplied(un(px[0]), un(px[1]), un(px[2]), px[3])
            }
        })
        .collect();
    Ok(ColorImage::new([w, h], pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raster_size_is_limited() {
        let (s, w, h) = RenderManager::limited(2.0, 1000, 1400, 8192);
        assert_eq!((s, w, h), (2.0, 1000, 1400));
        let (s, w, h) = RenderManager::limited(10.0, 5950, 8420, 16384);
        assert!(w <= MAX_SIDE && h <= MAX_SIDE);
        assert!((w as u64) * (h as u64) <= MAX_PIXELS);
        assert!(s < 10.0 && s > 5.0, "{s}");
        // GPU limit below ours.
        let (_, w, h) = RenderManager::limited(4.0, 3000, 4000, 2048);
        assert!(w.max(h) <= 2048);
    }

    #[test]
    fn invert_keeps_alpha() {
        let img = ColorImage::new([1, 1], vec![Color32::from_rgba_unmultiplied(10, 20, 30, 128)]);
        let inv = invert(&img);
        let c = inv.pixels()[0];
        assert_eq!(c.a(), 128);
    }
}
