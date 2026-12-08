// SPDX-License-Identifier: GPL-3.0-or-later
//! Headless screenshots for the documentation (tests only).
//!
//! egui's output (tessellated triangle meshes + textures) is rasterized in
//! software into an RGBA buffer, the same way the GPU would draw it:
//! premultiplied colors blended in gamma space, bilinear texture sampling.
//! No window is opened, so taking screenshots never interferes with the
//! pen or mouse of whoever is at the computer.

use std::collections::HashMap;

use egui::epaint::{ClippedPrimitive, Primitive};
use egui::{Color32, TextureId};

struct Texture {
    size: [usize; 2],
    pixels: Vec<Color32>,
}

/// Collects textures and the last frame's primitives.
#[derive(Default)]
pub struct Recorder {
    textures: HashMap<TextureId, Texture>,
    prims: Vec<ClippedPrimitive>,
    ppp: f32,
    screen: [usize; 2],
}

impl Recorder {
    /// Feed one frame's output (call before its texture delta is dropped).
    pub fn feed(&mut self, ctx: &egui::Context, out: &egui::FullOutput) {
        for (id, deltas) in &out.textures_delta.set {
            for delta in deltas.iter() {
                let egui::ImageData::Color(img) = &delta.image;
                let isize = img.resolution();
                let ipx = img.pixels();
                match delta.pos {
                    None => {
                        self.textures.insert(*id, Texture { size: isize, pixels: ipx.to_vec() });
                    }
                    Some([x0, y0]) => {
                        if let Some(t) = self.textures.get_mut(id) {
                            for y in 0..isize[1] {
                                for x in 0..isize[0] {
                                    let (tx, ty) = (x0 + x, y0 + y);
                                    if tx < t.size[0] && ty < t.size[1] {
                                        t.pixels[ty * t.size[0] + tx] = ipx[y * isize[0] + x];
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        self.ppp = out.pixels_per_point;
        self.prims = ctx.tessellate(out.shapes.clone(), out.pixels_per_point);
        let rect = ctx.content_rect();
        self.screen = [(rect.width() * self.ppp).round() as usize, (rect.height() * self.ppp).round() as usize];
        for id in &out.textures_delta.free {
            self.textures.remove(id);
        }
    }

    /// Rasterize the last frame and write it as PNG.
    pub fn save_png(&self, path: &std::path::Path) {
        let [w, h] = self.screen;
        let mut buf = vec![[0.0f32; 4]; w * h];
        for p in &self.prims {
            let Primitive::Mesh(mesh) = &p.primitive else { continue };
            let Some(tex) = self.textures.get(&mesh.texture_id) else { continue };
            let clip = p.clip_rect;
            let (cx0, cy0) = (((clip.min.x * self.ppp).floor().max(0.0)) as usize, ((clip.min.y * self.ppp).floor().max(0.0)) as usize);
            let (cx1, cy1) = (((clip.max.x * self.ppp).ceil() as usize).min(w), ((clip.max.y * self.ppp).ceil() as usize).min(h));
            for tri in mesh.indices.chunks_exact(3) {
                let v = [&mesh.vertices[tri[0] as usize], &mesh.vertices[tri[1] as usize], &mesh.vertices[tri[2] as usize]];
                raster_triangle(&mut buf, w, [cx0, cy0, cx1, cy1], v, self.ppp, tex);
            }
        }
        let mut data = Vec::with_capacity(w * h * 4);
        for px in &buf {
            // Opaque result (the panels cover everything).
            let a = px[3].clamp(0.0, 1.0);
            let bg = 1.0 - a;
            for c in &px[..3] {
                data.push(((c + bg * 0.0) * 255.0).round().clamp(0.0, 255.0) as u8);
            }
            data.push(255);
        }
        let size = tiny_skia::IntSize::from_wh(w as u32, h as u32).expect("size");
        let pixmap = tiny_skia::Pixmap::from_vec(data, size).expect("pixmap");
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).expect("dir");
        }
        pixmap.save_png(path).expect("png");
    }
}

fn sample(tex: &Texture, u: f32, v: f32) -> [f32; 4] {
    let [tw, th] = tex.size;
    let x = (u * tw as f32 - 0.5).clamp(0.0, (tw - 1) as f32);
    let y = (v * th as f32 - 0.5).clamp(0.0, (th - 1) as f32);
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(tw - 1), (y0 + 1).min(th - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let px = |x: usize, y: usize| {
        let c = tex.pixels[y * tw + x];
        [c.r() as f32, c.g() as f32, c.b() as f32, c.a() as f32]
    };
    let (a, b, c, d) = (px(x0, y0), px(x1, y0), px(x0, y1), px(x1, y1));
    let mut out = [0.0; 4];
    for i in 0..4 {
        let top = a[i] + (b[i] - a[i]) * fx;
        let bottom = c[i] + (d[i] - c[i]) * fx;
        out[i] = (top + (bottom - top) * fy) / 255.0;
    }
    out
}

fn raster_triangle(buf: &mut [[f32; 4]], w: usize, clip: [usize; 4], v: [&egui::epaint::Vertex; 3], ppp: f32, tex: &Texture) {
    let p: Vec<(f32, f32)> = v.iter().map(|v| (v.pos.x * ppp, v.pos.y * ppp)).collect();
    let area = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
    if area.abs() < 1e-8 {
        return;
    }
    let minx = (p.iter().map(|q| q.0).fold(f32::MAX, f32::min).floor().max(clip[0] as f32)) as usize;
    let maxx = (p.iter().map(|q| q.0).fold(f32::MIN, f32::max).ceil().min(clip[2] as f32)) as usize;
    let miny = (p.iter().map(|q| q.1).fold(f32::MAX, f32::min).floor().max(clip[1] as f32)) as usize;
    let maxy = (p.iter().map(|q| q.1).fold(f32::MIN, f32::max).ceil().min(clip[3] as f32)) as usize;
    let col: Vec<[f32; 4]> = v
        .iter()
        .map(|v| [v.color.r() as f32 / 255.0, v.color.g() as f32 / 255.0, v.color.b() as f32 / 255.0, v.color.a() as f32 / 255.0])
        .collect();
    for y in miny..maxy {
        for x in minx..maxx {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let w0 = ((p[1].0 - px) * (p[2].1 - py) - (p[2].0 - px) * (p[1].1 - py)) / area;
            let w1 = ((p[2].0 - px) * (p[0].1 - py) - (p[0].0 - px) * (p[2].1 - py)) / area;
            let w2 = 1.0 - w0 - w1;
            // A little tolerance: pixel centers exactly on a shared edge
            // would otherwise fall through both triangles (dashed lines).
            const EPS: f32 = -1e-4;
            if w0 < EPS || w1 < EPS || w2 < EPS {
                continue;
            }
            let u = w0 * v[0].uv.x + w1 * v[1].uv.x + w2 * v[2].uv.x;
            let vv = w0 * v[0].uv.y + w1 * v[1].uv.y + w2 * v[2].uv.y;
            let t = sample(tex, u, vv);
            let mut src = [0.0; 4];
            for i in 0..4 {
                src[i] = (w0 * col[0][i] + w1 * col[1][i] + w2 * col[2][i]) * t[i];
            }
            let d = &mut buf[y * w + x];
            for i in 0..4 {
                d[i] = src[i] + d[i] * (1.0 - src[3]);
            }
        }
    }
}
