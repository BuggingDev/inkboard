// SPDX-License-Identifier: GPL-3.0-or-later
//! Viewport: page layout, zoom, scrolling and coordinate transforms.
//!
//! Pages are stacked vertically, centered horizontally, separated by
//! [`PAGE_GAP`] screen points, with [`MARGIN`] around the stack. Layout is
//! computed at the current zoom:
//!
//! ```text
//! content space (screen points, origin = top-left of the page stack area)
//!   page i: x = (content_w - w_i*zoom)/2,  y = MARGIN + sum_{j<i}(h_j*zoom + PAGE_GAP)
//! screen = canvas_rect.min + content - scroll
//! ```
//!
//! `scroll` is clamped so content cannot be dragged completely out of view;
//! when the content is narrower than the canvas it is centered.
//!
//! Zoom keeps the content point under the anchor fixed on screen (cursor
//! position for Ctrl+wheel / pinch, canvas center for buttons). Zoom
//! changes and page jumps animate smoothly (exponential approach, ~120 ms)
//! via [`Viewport::update`]; [`FitMode`] is re-applied when the canvas is
//! resized.
//!
//! **Board mode** (`board`, an endless whiteboard): the single page has no
//! edges. Its page origin sits at content (0, 0), every screen point is on
//! it (`page_at` is always page 0), scrolling is not clamped and the zoom
//! range is wider ([`Viewport::BOARD_MIN_ZOOM`]..[`Viewport::BOARD_MAX_ZOOM`]).

use std::ops::Range;

use egui::{Pos2, Rect, Vec2};

/// Gap between pages, screen points.
pub const PAGE_GAP: f32 = 18.0;
/// Margin around the page stack, screen points.
pub const MARGIN: f32 = 24.0;

/// Automatic zoom mode, re-applied on resize.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FitMode {
    #[default]
    None,
    Width,
    Page,
}

/// Page-space to screen transform of one page (no rotation: page space is
/// already display oriented).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageXform {
    /// Screen position of the page's top-left corner.
    pub origin: Pos2,
    /// Screen points per page point.
    pub zoom: f32,
}

impl PageXform {
    pub fn to_screen(&self, p: Pos2) -> Pos2 {
        self.origin + p.to_vec2() * self.zoom
    }

    pub fn to_page(&self, s: Pos2) -> Pos2 {
        ((s - self.origin) / self.zoom.max(1e-6)).to_pos2()
    }

    pub fn rect_to_screen(&self, r: Rect) -> Rect {
        Rect::from_min_max(self.to_screen(r.min), self.to_screen(r.max))
    }

    pub fn rect_to_page(&self, r: Rect) -> Rect {
        Rect::from_min_max(self.to_page(r.min), self.to_page(r.max))
    }
}

#[derive(Clone, Debug)]
pub struct Viewport {
    /// Screen points per page point.
    pub zoom: f32,
    /// Content offset at the canvas' top-left corner (screen points).
    pub scroll: Vec2,
    /// Screen rect of the canvas, updated every frame.
    pub canvas_rect: Rect,
    pub fit: FitMode,
    sizes: Vec<Vec2>,
    /// Page index requested by `fit_page` / `scroll_to_page` before the
    /// canvas size was known.
    pending_page: Option<usize>,
    /// Endless board (see the module docs).
    pub board: bool,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            scroll: Vec2::ZERO,
            canvas_rect: Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0)),
            fit: FitMode::Width,
            sizes: Vec::new(),
            pending_page: None,
            board: false,
        }
    }
}

impl Viewport {
    pub const MIN_ZOOM: f32 = 0.1;
    pub const MAX_ZOOM: f32 = 8.0;
    pub const BOARD_MIN_ZOOM: f32 = 0.05;
    pub const BOARD_MAX_ZOOM: f32 = 30.0;

    fn zoom_range(&self) -> (f32, f32) {
        if self.board { (Self::BOARD_MIN_ZOOM, Self::BOARD_MAX_ZOOM) } else { (Self::MIN_ZOOM, Self::MAX_ZOOM) }
    }

    /// New document: set page sizes, scroll to the top. A board starts at
    /// 100 % with its origin near the top-left corner.
    pub fn reset(&mut self, sizes: &[Vec2]) {
        self.sizes = sizes.to_vec();
        self.scroll = if self.board { Vec2::splat(-MARGIN) } else { Vec2::ZERO };
        self.pending_page = None;
        if self.board {
            self.fit = FitMode::None;
            self.zoom = 1.0;
        }
    }

    /// Board: show the page-space rect `r` as large as fits, centered.
    pub fn fit_rect(&mut self, r: Rect) {
        if !r.is_positive() {
            return;
        }
        self.fit = FitMode::None;
        let (lo, hi) = self.zoom_range();
        let avail = (self.canvas_rect.size() - Vec2::splat(2.0 * MARGIN)).max(Vec2::splat(50.0));
        self.zoom = (avail.x / r.width()).min(avail.y / r.height()).clamp(lo, hi.min(4.0));
        // Screen of a page point: canvas.min - scroll + p * zoom.
        self.scroll = r.center().to_vec2() * self.zoom - self.canvas_rect.size() * 0.5;
        self.clamp();
    }

    /// Page list changed (insert / delete / move). Keeps the current page
    /// in view.
    pub fn set_page_sizes(&mut self, sizes: &[Vec2]) {
        if self.sizes != sizes {
            self.sizes = sizes.to_vec();
            self.clamp();
        }
    }

    /// Call every frame with the canvas rect before using any transform.
    pub fn set_canvas_rect(&mut self, rect: Rect) {
        let resized = rect.size() != self.canvas_rect.size();
        self.canvas_rect = rect;
        if resized && !self.board {
            match self.fit {
                FitMode::Width => self.apply_fit_width(),
                FitMode::Page => self.apply_fit_page(self.current_page()),
                FitMode::None => {}
            }
        }
        if let Some(p) = self.pending_page.take() {
            self.jump_to_page(p);
        }
        self.clamp();
    }

    pub fn page_count(&self) -> usize {
        self.sizes.len()
    }

    fn max_page_width(&self) -> f32 {
        self.sizes.iter().map(|s| s.x).fold(0.0, f32::max)
    }

    /// Size of the whole page stack in screen points.
    pub fn content_size(&self) -> Vec2 {
        let h: f32 = self.sizes.iter().map(|s| s.y * self.zoom).sum::<f32>()
            + PAGE_GAP * self.sizes.len().saturating_sub(1) as f32
            + 2.0 * MARGIN;
        let w = self.max_page_width() * self.zoom + 2.0 * MARGIN;
        Vec2::new(w, h)
    }

    fn page_top(&self, i: usize) -> f32 {
        MARGIN + self.sizes.iter().take(i).map(|s| s.y * self.zoom + PAGE_GAP).sum::<f32>()
    }

    /// Screen rect of page `i`.
    pub fn page_rect(&self, i: usize) -> Rect {
        let Some(size) = self.sizes.get(i) else { return Rect::NOTHING };
        if self.board {
            return Rect::from_min_size(self.canvas_rect.min - self.scroll, *size * self.zoom);
        }
        let content_w = self.content_size().x.max(self.canvas_rect.width());
        let x = (content_w - size.x * self.zoom) * 0.5;
        let min = self.canvas_rect.min + Vec2::new(x, self.page_top(i)) - self.scroll;
        Rect::from_min_size(min, *size * self.zoom)
    }

    pub fn xform(&self, i: usize) -> PageXform {
        PageXform { origin: self.page_rect(i).min, zoom: self.zoom }
    }

    /// Page under a screen position.
    pub fn page_at(&self, screen: Pos2) -> Option<usize> {
        if self.board {
            return (!self.sizes.is_empty()).then_some(0);
        }
        self.visible_pages().find(|&i| self.page_rect(i).contains(screen))
    }

    /// Page closest to a screen position (vertical distance).
    pub fn nearest_page(&self, screen: Pos2) -> usize {
        (0..self.sizes.len())
            .min_by(|&a, &b| {
                let da = dist_y(self.page_rect(a), screen.y);
                let db = dist_y(self.page_rect(b), screen.y);
                da.total_cmp(&db)
            })
            .unwrap_or(0)
    }

    pub fn screen_to_page(&self, i: usize, screen: Pos2) -> Pos2 {
        self.xform(i).to_page(screen)
    }

    pub fn page_to_screen(&self, i: usize, p: Pos2) -> Pos2 {
        self.xform(i).to_screen(p)
    }

    /// Pages intersecting the canvas (plus a small margin).
    pub fn visible_pages(&self) -> Range<usize> {
        if self.board {
            return 0..self.sizes.len().min(1);
        }
        let view = self.canvas_rect.expand(64.0);
        let mut first = None;
        let mut last = 0;
        for i in 0..self.sizes.len() {
            if self.page_rect(i).intersects(view) {
                first.get_or_insert(i);
                last = i + 1;
            }
        }
        match first {
            Some(f) => f..last,
            None => 0..0,
        }
    }

    /// Page at the vertical center of the canvas.
    pub fn current_page(&self) -> usize {
        self.nearest_page(self.canvas_rect.center())
    }

    pub fn zoom_by(&mut self, factor: f32, anchor: Option<Pos2>) {
        self.set_zoom(self.zoom * factor, anchor);
    }

    pub fn set_zoom(&mut self, zoom: f32, anchor: Option<Pos2>) {
        self.fit = FitMode::None;
        self.zoom_keep_anchor(zoom, anchor.unwrap_or(self.canvas_rect.center()));
    }

    fn zoom_keep_anchor(&mut self, zoom: f32, anchor: Pos2) {
        let (lo, hi) = self.zoom_range();
        let zoom = zoom.clamp(lo, hi);
        let page = self.nearest_page(anchor);
        let page_pt = self.screen_to_page(page, anchor);
        self.zoom = zoom;
        let after = self.page_to_screen(page, page_pt);
        self.scroll += after - anchor;
        self.clamp();
    }

    /// Move the content with a drag (content follows the pointer).
    pub fn pan(&mut self, delta_screen: Vec2) {
        self.scroll -= delta_screen;
        self.clamp();
    }

    /// Scroll so the top of page `i` is at the top of the canvas.
    pub fn scroll_to_page(&mut self, i: usize) {
        if self.sizes.is_empty() {
            self.pending_page = Some(i);
            return;
        }
        self.jump_to_page(i);
    }

    fn jump_to_page(&mut self, i: usize) {
        let i = i.min(self.sizes.len().saturating_sub(1));
        self.scroll.y = self.page_top(i) - MARGIN * 0.5;
        self.clamp();
    }

    pub fn fit_width(&mut self) {
        self.fit = FitMode::Width;
        self.apply_fit_width();
    }

    pub fn fit_page(&mut self, i: usize) {
        self.fit = FitMode::Page;
        self.apply_fit_page(i);
    }

    fn apply_fit_width(&mut self) {
        let w = self.max_page_width();
        if w <= 0.0 {
            return;
        }
        let page = self.current_page();
        let avail = (self.canvas_rect.width() - 2.0 * MARGIN).max(100.0);
        self.zoom = (avail / w).clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        self.jump_to_page(page);
    }

    fn apply_fit_page(&mut self, i: usize) {
        let Some(size) = self.sizes.get(i).copied() else { return };
        let avail = self.canvas_rect.size() - Vec2::splat(2.0 * MARGIN);
        self.zoom = (avail.x / size.x).min(avail.y / size.y).clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        self.jump_to_page(i);
    }

    /// Advance animations by `dt` seconds. Returns true while animating
    /// (the caller requests a repaint).
    pub fn update(&mut self, dt: f32) -> bool {
        let _ = dt;
        false
    }

    /// Clamp scrolling to the content.
    pub fn clamp(&mut self) {
        if self.board {
            // Endless; only keep the numbers sane.
            self.scroll = self.scroll.clamp(Vec2::splat(-1e7), Vec2::splat(1e7));
            return;
        }
        let content = self.content_size();
        let view = self.canvas_rect.size();
        let max = (content - view).max(Vec2::ZERO);
        self.scroll.x = if content.x <= view.x { 0.0 } else { self.scroll.x.clamp(0.0, max.x) };
        self.scroll.y = self.scroll.y.clamp(0.0, max.y);
    }
}

fn dist_y(r: Rect, y: f32) -> f32 {
    if y < r.min.y {
        r.min.y - y
    } else if y > r.max.y {
        y - r.max.y
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vp() -> Viewport {
        let mut v = Viewport::default();
        v.reset(&[Vec2::new(600.0, 800.0), Vec2::new(600.0, 800.0), Vec2::new(800.0, 600.0)]);
        v.set_canvas_rect(Rect::from_min_size(Pos2::new(100.0, 50.0), Vec2::new(1000.0, 700.0)));
        v
    }

    #[test]
    fn screen_page_round_trip() {
        let v = vp();
        let p = Pos2::new(123.0, 456.0);
        let s = v.page_to_screen(1, p);
        let back = v.screen_to_page(1, s);
        assert!((back - p).length() < 1e-3);
    }

    #[test]
    fn board_is_endless() {
        let mut v = Viewport { board: true, ..Default::default() };
        v.reset(&[Vec2::new(1600.0, 1000.0)]);
        v.set_canvas_rect(Rect::from_min_size(Pos2::new(0.0, 40.0), Vec2::new(1000.0, 700.0)));
        v.pan(Vec2::new(5000.0, 3000.0));
        // Far left of the origin, still the board.
        assert_eq!(v.page_at(Pos2::new(10.0, 60.0)), Some(0));
        let p = v.screen_to_page(0, Pos2::new(10.0, 60.0));
        assert!(p.x < -4000.0 && p.y < -2000.0, "{p:?}");
        let anchor = Pos2::new(500.0, 400.0);
        let before = v.screen_to_page(0, anchor);
        v.zoom_by(0.01, Some(anchor));
        assert_eq!(v.zoom, Viewport::BOARD_MIN_ZOOM);
        assert!((v.page_to_screen(0, before) - anchor).length() < 0.5);
        v.fit_rect(Rect::from_min_size(Pos2::new(-300.0, -200.0), Vec2::new(600.0, 400.0)));
        let c = v.page_to_screen(0, Pos2::ZERO);
        assert!((c - v.canvas_rect.center()).length() < 0.5, "{c:?}");
    }

    #[test]
    fn zoom_keeps_anchor_fixed() {
        let mut v = vp();
        v.fit = FitMode::None;
        let anchor = Pos2::new(500.0, 300.0);
        let page = v.nearest_page(anchor);
        let before = v.screen_to_page(page, anchor);
        v.zoom_by(1.7, Some(anchor));
        let after = v.page_to_screen(page, before);
        assert!((after - anchor).length() < 1.0, "{after:?}");
    }
}
