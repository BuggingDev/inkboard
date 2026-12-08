// SPDX-License-Identifier: GPL-3.0-or-later
//! The page canvas.
//!
//! Responsibilities of [`show`]:
//! * allocate the canvas rect, keep `Viewport` in sync (page sizes, rect);
//! * navigation: mouse wheel scrolls, Ctrl+wheel / touchpad pinch zoom
//!   around the pointer, Shift+wheel scrolls horizontally; pan gestures
//!   (Hand tool, middle mouse button, Space held - `ToolState::temporary`
//!   = Hand, stylus button mapped to `ButtonAction::Pan`, finger drags when
//!   `draw_with_touch` is off, mouse drags when `draw_with_mouse` is off);
//!   thin overlay scrollbars that can be dragged;
//! * painting: canvas background, for each visible page: shadow, paper
//!   (white or `paper::paint_egui` for blank pages), the PDF raster
//!   (`RenderManager`, requested at zoom x pixels_per_point) or - when the
//!   page has highlighter ink - the compositor texture with highlighters
//!   multiplied in (falls back to the raster + egui highlighters until it is
//!   ready), read-only overlays, annotations (`paint::page_annotations`),
//!   then the tool overlay (`ToolEngine::paint`), the text editor and the
//!   brush cursor;
//! * input routing: every `PointerSample` of the frame goes either to the
//!   navigation handler or to `ToolEngine::handle`; gestures that started on
//!   the canvas keep receiving samples even if the pointer leaves it.
//!   Presses and hovering over other UI (panels, windows, menus, the text
//!   editor, the quick menu - `Context::layer_id_at`) are ignored, and the
//!   first press after a menu or the quick menu was open only closes it.
//! * right click (mouse, or a stylus button mapped to `QuickMenu`) opens
//!   the quick menu at the pointer (`Action::OpenQuickMenu`).
//! * request repaints while a gesture, an animation or a pending render is
//!   active, and while the pen hovers (cursor).
//!
//! Stylus side buttons (see the sample contract in `crate::input`): a side
//! button never starts a gesture by itself. The canvas watches `buttons`
//! edges of stylus samples and applies `Settings::barrel_lower` /
//! `barrel_upper` on presses while hovering: `QuickMenu` opens (or closes)
//! the quick menu at the pen, `Undo` pushes `Action::Undo`. `Pan` pans
//! while held - following the hovering pen, or as a drag with the tip
//! down; `Eraser` / `Select` are resolved by `ToolEngine::tool_for` at
//! tip-down.
//!
//! Highlighters on PDF pages (multiply look, see `crate::compositor`), per
//! visible PDF page when night pages are off:
//! * `hl = compositor::highlighters(&page.annotations)`; empty -> raster +
//!   all annotations;
//! * `hash = compositor::highlight_hash(&hl)`; when
//!   `compositor.latest(uid, scale)` exists: draw that texture instead of
//!   the raster, paint annotations with `skip_highlighters = true`, then
//!   paint (with egui) only the highlighters whose fingerprint is not in the
//!   baked set; when the latest composite's hash differs from `hash` (or
//!   there is none) and `render.image(index, scale)` is available, call
//!   `compositor.request(uid, image, scale, hl, hash)`;
//! * no composite yet -> raster + all annotations (egui highlighters).
//! Blank pages and night mode always paint highlighters with egui.

pub mod ctx;
pub mod cursor;
pub mod paint;
pub mod select;
pub mod text_edit;
pub mod tools;
pub mod view;

use std::collections::HashSet;

use egui::{Color32, Pos2, Rect, Sense, Vec2};

use crate::compositor;

use crate::app::{Action, AppState, Tool};
use crate::input::{DeviceKind, PenFrame, Phase, PointerSample, BTN_LOWER, BTN_UPPER};
use crate::paper;
use crate::settings::ButtonAction;

/// Canvas interaction state.
#[derive(Default)]
pub struct CanvasState {
    /// A pan gesture is in progress; last pointer position.
    pan_last: Option<Pos2>,
    /// The pen hovers with a side button mapped to `Pan` held; last
    /// position.
    hover_pan_last: Option<Pos2>,
    /// The current gesture is routed to the tool engine.
    editing: bool,
    /// Side buttons of the last stylus sample (press edges).
    buttons: u8,
    /// A popup menu or the quick menu was open when the frame started: the
    /// next press on the canvas only closes it.
    dismiss_press: bool,
    last_time: f64,
    /// Ctrl (Cmd on macOS) is held this frame.
    ctrl: bool,
    /// Ctrl + right drag (mouse) or Ctrl + side button + tip drag (pen):
    /// resizing the brush, Photoshop style.
    width_drag: Option<WidthDrag>,
}

/// Brush resizing by dragging: right makes it wider, left thinner, the
/// circle at the press point shows the size on the page.
#[derive(Clone, Copy, Debug)]
pub struct WidthDrag {
    origin: Pos2,
    tool: Tool,
    start: f32,
    width: f32,
}

impl WidthDrag {
    /// Width for a pointer at `pos`: exponential in the horizontal distance,
    /// so both hairlines and fat markers are a short drag away.
    fn width_at(&self, pos: Pos2) -> f32 {
        let (lo, hi) = width_range(self.tool);
        (self.start * ((pos.x - self.origin.x) / 140.0).exp()).clamp(lo, hi)
    }
}

/// Allowed width of a tool: page points for ink and shapes, screen points
/// for the eraser.
pub fn width_range(tool: Tool) -> (f32, f32) {
    if tool == Tool::Eraser { (4.0, 200.0) } else { (0.2, 60.0) }
}

/// Current width of a tool (see [`width_range`] for the unit).
pub fn tool_width(state: &AppState, tool: Tool) -> f32 {
    match tool {
        Tool::Eraser => state.settings.eraser_size,
        Tool::Highlighter => state.settings.highlighter.width,
        Tool::Pen => state.settings.pen.width,
        _ => state.settings.shape.width,
    }
}

fn set_tool_width(state: &mut AppState, tool: Tool, w: f32) {
    if tool == Tool::Eraser {
        state.settings.eraser_size = w;
    } else {
        state.style_mut(tool).width = w;
    }
}

impl CanvasState {
    /// Call once per frame before the UI pass.
    pub fn begin_frame(&mut self, ctx: &egui::Context, quick_menu_open: bool) {
        self.dismiss_press = egui::Popup::is_any_open(ctx) || quick_menu_open;
    }

    fn in_gesture(&self) -> bool {
        self.editing || self.pan_last.is_some() || self.width_drag.is_some()
    }
}

/// Background color around the pages.
pub fn canvas_background(dark: bool) -> Color32 {
    if dark { Color32::from_rgb(30, 31, 34) } else { Color32::from_rgb(232, 234, 238) }
}

pub fn show(ui: &mut egui::Ui, state: &mut AppState, frame: &PenFrame) {
    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, canvas_background(state.dark));

    let Some(doc) = state.doc.as_ref() else { return };
    state.view.set_page_sizes(&doc.page_sizes());
    state.view.set_canvas_rect(rect);

    let tracks = scrollbar_tracks(&state.view, rect);
    let on_scrollbar = |pos: Pos2| tracks.iter().flatten().any(|t| t.expand(2.0).contains(pos));

    // --- wheel / pinch -------------------------------------------------------
    if ui.rect_contains_pointer(rect) {
        let (scroll, zoom, pointer) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.pointer.hover_pos()));
        if zoom != 1.0 {
            state.view.zoom_by(zoom, pointer);
        } else if scroll != egui::Vec2::ZERO {
            state.view.pan(scroll);
        }
    }

    // --- input routing -------------------------------------------------------
    state.engine.set_modifiers(ui.input(|i| i.modifiers));
    state.canvas.ctrl = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
    let ctx = ui.ctx().clone();
    let layer = ui.layer_id();
    // Another window, menu, the text editor or the quick menu is above the
    // canvas at `pos` (rects of the previous frame).
    let covered = |pos: Pos2| ctx.layer_id_at(pos).is_some_and(|l| l != layer);
    for s in &frame.samples {
        let blocked = !rect.contains(s.pos) || covered(s.pos) || on_scrollbar(s.pos);
        side_buttons(state, s, blocked);
        if !state.canvas.in_gesture() {
            if matches!(s.phase, Phase::Down | Phase::Hover) && blocked {
                continue;
            }
            if s.phase == Phase::Down && state.canvas.dismiss_press {
                state.canvas.dismiss_press = false;
                state.quick_menu.close();
                continue;
            }
        }
        route_sample(state, s, rect);
    }
    if !frame.pen_in_range {
        state.canvas.buttons = 0;
        state.canvas.hover_pan_last = None;
    }
    if let Some(doc) = state.doc.as_mut() {
        let mut cx = ctx::ToolCtx {
            doc,
            history: &mut state.history,
            selection: &mut state.selection,
            tools: &mut state.tools,
            settings: &state.settings,
            view: &state.view,
            status: &mut state.status,
            text_editor: &mut state.text_editor,
            actions: &mut state.actions,
            now: state.time,
        };
        state.engine.tick(&mut cx);
    }

    // --- pages -----------------------------------------------------------------
    let Some(doc) = state.doc.as_ref() else { return };
    let ppp = ui.ctx().pixels_per_point();
    let zoom = state.view.zoom;
    state.ink_cache.begin_frame();
    for i in state.view.visible_pages() {
        let page = &doc.pages[i];
        let prect = state.view.page_rect(i);
        let xf = state.view.xform(i);
        let night = state.settings.night_pages || doc.board_dark;
        if doc.board {
            // Endless paper over the whole canvas.
            let template = page.source.template().unwrap_or_default();
            paper::paint_board(&painter, rect, xf.origin, zoom, template, night);
        } else {
            paint::page_shadow(&painter, prect, state.dark);
            painter.rect_filled(prect, 0.0, if night { paint::night_color(Color32::WHITE) } else { Color32::WHITE });
            if let Some(template) = page.source.template() {
                paper::paint_egui(&painter, prect, zoom, template, night);
            }
        }
        // Highlighters baked into the shown composite are skipped; the
        // others (newer than the composite) are painted with egui below the
        // remaining annotations, like the composite would.
        let mut skip_highlighters = false;
        let mut unbaked: Option<HashSet<u64>> = None;
        if let Some(index) = page.source.pdf_index() {
            let px_w = (prect.width() * ppp).round().max(1.0) as u32;
            let px_h = (prect.height() * ppp).round().max(1.0) as u32;
            state.render.request(index, zoom * ppp, doc.render_bytes.clone(), px_w, px_h);
            if let Some((raster, bucket)) = state.render.texture(index, zoom * ppp) {
                let mut shown = raster;
                if !state.settings.night_pages {
                    let hl = compositor::highlighters(&page.annotations);
                    if !hl.is_empty() {
                        let hash = compositor::highlight_hash(&hl);
                        let current: HashSet<u64> = hl.iter().map(|a| a.fingerprint()).collect();
                        let mut stale = true;
                        if let Some((tex, baked, baked_hash)) = state.compositor.latest(page.uid, bucket) {
                            // A composite showing deleted / moved strokes is unusable.
                            if baked.is_subset(&current) {
                                shown = tex;
                                skip_highlighters = true;
                                unbaked = Some(current.difference(&baked).copied().collect());
                                stale = baked_hash != hash;
                            }
                        }
                        if stale {
                            if let Some(img) = state.render.image_bucket(index, bucket) {
                                let [w, h] = img.resolution();
                                let page_size = prect.size() / zoom.max(1e-3);
                                let scale = Vec2::new(w as f32 / page_size.x.max(1e-3), h as f32 / page_size.y.max(1e-3));
                                state.compositor.request(page.uid, img, bucket, scale, hl, hash);
                            }
                        }
                    }
                }
                painter.image(shown, prect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            }
        }
        paint::overlays(&painter, page, &xf, night);
        let selected: &[_] = if state.selection.page == i { &state.selection.ids } else { &[] };
        let opts = paint::PaintOpts { skip_highlighters, night };
        if let Some(unbaked) = &unbaked {
            let plain = paint::PaintOpts { skip_highlighters: false, ..opts };
            for ann in page.annotations.iter().filter(|a| a.is_highlighter() && unbaked.contains(&a.fingerprint())) {
                paint::annotation(&painter, &mut state.ink_cache, ann, &xf, &plain);
            }
        }
        paint::page_annotations(&painter, &mut state.ink_cache, page, &xf, &opts, selected);
        crate::ui::search::paint_page(&painter, &state.search, page, &xf);
        crate::collab::paint_page(&painter, &state.collab, i, &xf);
    }
    state.ink_cache.end_frame();

    let pc = ctx::PaintCtx {
        painter: &painter,
        view: &state.view,
        doc,
        settings: &state.settings,
        selection: &state.selection,
        dark: state.dark,
        now: state.time,
    };
    state.engine.paint(&pc);

    text_edit::show(ui, state);

    scrollbars(ui, state, rect, tracks);

    // --- cursor ------------------------------------------------------------------
    if let Some((pos, device)) = frame.hover {
        if rect.contains(pos) && !covered(pos) && !on_scrollbar(pos) && !state.text_editor.is_open() {
            let tool = state.tools.effective();
            let panning = state.canvas.pan_last.is_some() || state.canvas.hover_pan_last.is_some();
            let dark = state.settings.night_pages || state.doc.as_ref().is_some_and(|d| d.board_dark);
            let info = cursor::CursorInfo { tool, device, zoom, dark };
            let icon = if panning {
                Some(egui::CursorIcon::Grabbing)
            } else if cursor::paint(&painter, pos, &info, &state.settings) {
                Some(egui::CursorIcon::None)
            } else if tool == Tool::Hand {
                Some(egui::CursorIcon::Grab)
            } else if tool == Tool::Text {
                Some(egui::CursorIcon::Text)
            } else if tool == Tool::Select && !state.engine.is_busy() {
                state.doc.as_ref().map(|doc| state.engine.select().hover_cursor(doc, &state.selection, &state.view, pos))
            } else if tool.is_shape() {
                Some(egui::CursorIcon::Crosshair)
            } else {
                None
            };
            if let Some(icon) = icon {
                ui.ctx().set_cursor_icon(icon);
            }
        }
    }
    if let Some(wd) = state.canvas.width_drag {
        paint_width_drag(&painter, state, &wd);
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    if state.engine.is_busy() || frame.pen_in_range || state.canvas.width_drag.is_some() {
        ui.ctx().request_repaint();
    }
    let dt = (state.time - state.canvas.last_time).clamp(0.0, 0.1) as f32;
    state.canvas.last_time = state.time;
    if state.view.update(dt) {
        ui.ctx().request_repaint();
    }
}

/// The brush circle of a running resize, at its true size on the page, with
/// the width written next to it.
fn paint_width_drag(painter: &egui::Painter, state: &AppState, wd: &WidthDrag) {
    let p = crate::ui::theme::palette(state.dark);
    let diameter = if wd.tool == Tool::Eraser { wd.width } else { wd.width * state.view.zoom };
    let r = (diameter * 0.5).max(0.5);
    let color = match wd.tool {
        Tool::Eraser => Color32::from_gray(140),
        Tool::Highlighter => state.settings.highlighter.color,
        Tool::Pen => state.settings.pen.color,
        _ => state.settings.shape.color,
    };
    let fill = if wd.tool == Tool::Highlighter { color.gamma_multiply(state.settings.highlighter.opacity) } else { color.gamma_multiply(0.85) };
    painter.circle_filled(wd.origin, r, fill);
    painter.circle_stroke(wd.origin, r + 1.0, egui::Stroke::new(1.0, Color32::WHITE));
    painter.circle_stroke(wd.origin, r + 2.0, egui::Stroke::new(1.0, Color32::from_black_alpha(160)));
    let text = if wd.tool == Tool::Eraser { format!("{:.0} px", wd.width) } else { format!("{:.1} pt", wd.width) };
    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(13.0), p.text);
    let pos = wd.origin + Vec2::new(r + 10.0, -galley.size().y * 0.5);
    let bg = Rect::from_min_size(pos, galley.size()).expand2(Vec2::new(6.0, 3.0));
    painter.rect_filled(bg, 4.0, p.panel);
    painter.rect_stroke(bg, 4.0, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
    painter.galley(pos, galley, p.text);
}

/// Thickness of the scrollbar tracks.
const SCROLLBAR: f32 = 12.0;

/// Tracks of the horizontal (`[0]`) and vertical (`[1]`) scrollbars, when
/// the content is larger than the canvas on that axis.
fn scrollbar_tracks(view: &view::Viewport, rect: Rect) -> [Option<Rect>; 2] {
    // A board has no edges to scroll between.
    if view.board {
        return [None, None];
    }
    let content = view.content_size();
    let need = [content.x > rect.width() + 0.5, content.y > rect.height() + 0.5];
    let corner = |other: bool| if other { SCROLLBAR } else { 0.0 };
    let horizontal = need[0].then(|| {
        Rect::from_min_max(
            Pos2::new(rect.left() + 2.0, rect.bottom() - SCROLLBAR - 2.0),
            Pos2::new(rect.right() - 2.0 - corner(need[1]), rect.bottom() - 2.0),
        )
    });
    let vertical = need[1].then(|| {
        Rect::from_min_max(
            Pos2::new(rect.right() - SCROLLBAR - 2.0, rect.top() + 2.0),
            Pos2::new(rect.right() - 2.0, rect.bottom() - 2.0 - corner(need[0])),
        )
    });
    [horizontal, vertical]
}

/// Thin overlay scrollbars: drag the thumb, or click the track to jump
/// there. They widen while hovered or dragged.
fn scrollbars(ui: &mut egui::Ui, state: &mut AppState, rect: Rect, tracks: [Option<Rect>; 2]) {
    let p = crate::ui::theme::palette(state.dark);
    for (axis, track) in tracks.into_iter().enumerate() {
        let Some(track) = track else { continue };
        let content = state.view.content_size()[axis];
        let view = rect.size()[axis];
        let max_scroll = (content - view).max(1.0);
        let len = track.size()[axis];
        let thumb_len = (len * view / content).clamp(32.0_f32.min(len), len);
        let free = (len - thumb_len).max(1.0);
        let resp = ui.interact(track, ui.scope_id().with(("canvas-scrollbar", axis)), Sense::click_and_drag());
        if resp.dragged() {
            state.view.scroll[axis] += resp.drag_delta()[axis] * max_scroll / free;
            state.view.clamp();
        } else if resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let t = ((pos[axis] - track.min[axis] - thumb_len * 0.5) / free).clamp(0.0, 1.0);
                state.view.scroll[axis] = t * max_scroll;
                state.view.clamp();
            }
        }
        let t = (state.view.scroll[axis] / max_scroll).clamp(0.0, 1.0);
        let start = track.min[axis] + free * t;
        let hot = resp.hovered() || resp.dragged();
        let width = if hot { SCROLLBAR } else { 6.0 };
        let thumb = if axis == 0 {
            Rect::from_min_size(Pos2::new(start, track.bottom() - width), Vec2::new(thumb_len, width))
        } else {
            Rect::from_min_size(Pos2::new(track.right() - width, start), Vec2::new(width, thumb_len))
        };
        if hot {
            ui.painter().rect_filled(track, SCROLLBAR * 0.5, p.panel.gamma_multiply(0.6));
        }
        let color = if hot { p.text_weak } else { p.text_weak.gamma_multiply(0.55) };
        ui.painter().rect_filled(thumb, width * 0.5, color);
    }
}

/// Stylus side buttons: click actions on presses while hovering, and the
/// hover pan of a held `Pan` button. `blocked`: the pen is not over the
/// canvas.
fn side_buttons(state: &mut AppState, s: &PointerSample, blocked: bool) {
    if !matches!(s.device, DeviceKind::Pen | DeviceKind::Eraser) {
        return;
    }
    let pressed = s.buttons & !state.canvas.buttons;
    state.canvas.buttons = s.buttons;
    let hovering = s.phase == Phase::Hover && !state.canvas.in_gesture();
    // Ctrl + side button is the brush resize, not the button's own action.
    if hovering && !state.canvas.ctrl {
        for (bit, action) in [(BTN_LOWER, state.settings.barrel_lower), (BTN_UPPER, state.settings.barrel_upper)] {
            if pressed & bit == 0 {
                continue;
            }
            match action {
                ButtonAction::QuickMenu if state.quick_menu.is_open() => state.quick_menu.close(),
                ButtonAction::QuickMenu if !blocked => state.push(Action::OpenQuickMenu(s.pos)),
                ButtonAction::Undo => state.push(Action::Undo),
                _ => {}
            }
        }
    }
    let pan_held = tools::held_action(&state.settings, s.buttons) == Some(ButtonAction::Pan);
    if hovering && pan_held && (!blocked || state.canvas.hover_pan_last.is_some()) {
        if let Some(last) = state.canvas.hover_pan_last {
            state.view.pan(s.pos - last);
        }
        state.canvas.hover_pan_last = Some(s.pos);
    } else {
        state.canvas.hover_pan_last = None;
    }
}

/// Send one sample to navigation or the tool engine.
fn route_sample(state: &mut AppState, s: &PointerSample, rect: Rect) {
    // --- brush resize (Ctrl + right drag) ---------------------------------------
    if let Some(mut wd) = state.canvas.width_drag {
        if s.phase != Phase::Hover {
            wd.width = wd.width_at(s.pos);
            set_tool_width(state, wd.tool, wd.width);
        }
        state.canvas.width_drag = if matches!(s.phase, Phase::Up | Phase::Cancel) {
            state.settings_changed();
            None
        } else {
            Some(wd)
        };
        return;
    }
    if s.phase == Phase::Down && state.canvas.ctrl && rect.contains(s.pos) {
        let stylus = matches!(s.device, DeviceKind::Pen | DeviceKind::Eraser);
        if s.button == egui::PointerButton::Secondary || (stylus && s.buttons != 0) {
            let tool = match state.tools.effective() {
                Tool::Select | Tool::Hand | Tool::Text | Tool::Measure => Tool::Pen,
                t => t,
            };
            let start = tool_width(state, tool);
            state.canvas.width_drag = Some(WidthDrag { origin: s.pos, tool, start, width: start });
            return;
        }
    }
    if s.phase == Phase::Down {
        if !rect.contains(s.pos) {
            return;
        }
        if s.button == egui::PointerButton::Secondary {
            state.push(Action::OpenQuickMenu(s.pos));
            return;
        }
        let stylus = matches!(s.device, DeviceKind::Pen | DeviceKind::Eraser);
        // A side button held as the tip touches: its click action instead
        // of a stroke (the menu opens next frame, so this contact is not a
        // press on it).
        if stylus {
            match tools::held_action(&state.settings, s.buttons) {
                Some(ButtonAction::QuickMenu) => {
                    state.push(Action::OpenQuickMenu(s.pos));
                    return;
                }
                Some(ButtonAction::Undo) => {
                    state.push(Action::Undo);
                    return;
                }
                _ => {}
            }
        }
        let pan = s.button == egui::PointerButton::Middle
            || state.tools.effective() == Tool::Hand
            || (stylus && tools::held_action(&state.settings, s.buttons) == Some(ButtonAction::Pan))
            || (s.device == DeviceKind::Touch && !state.settings.draw_with_touch)
            || (s.device == DeviceKind::Mouse && !state.settings.draw_with_mouse);
        if pan {
            state.canvas.pan_last = Some(s.pos);
            state.canvas.editing = false;
            return;
        }
        state.canvas.editing = true;
    }
    if let Some(last) = state.canvas.pan_last {
        state.view.pan(s.pos - last);
        state.canvas.pan_last = if matches!(s.phase, Phase::Up | Phase::Cancel) { None } else { Some(s.pos) };
        return;
    }
    if !state.canvas.editing && s.phase != Phase::Hover {
        return;
    }
    if matches!(s.phase, Phase::Up | Phase::Cancel) {
        state.canvas.editing = false;
    }
    let Some(doc) = state.doc.as_mut() else { return };
    let mut cx = ctx::ToolCtx {
        doc,
        history: &mut state.history,
        selection: &mut state.selection,
        tools: &mut state.tools,
        settings: &state.settings,
        view: &state.view,
        status: &mut state.status,
        text_editor: &mut state.text_editor,
        actions: &mut state.actions,
        now: state.time,
    };
    state.engine.handle(&mut cx, s);
}
