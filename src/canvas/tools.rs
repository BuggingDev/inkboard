// SPDX-License-Identifier: GPL-3.0-or-later
//! Editing gestures: pen, highlighter, eraser, shapes, text, measure.
//! Selection gestures are delegated to [`SelectTool`].
//!
//! The canvas feeds every [`PointerSample`] of a frame to
//! [`ToolEngine::handle`] (navigation gestures - Hand tool, middle button,
//! Space, touch panning, a stylus button mapped to "Pan" - never reach the
//! engine), then calls [`ToolEngine::tick`] once.
//!
//! Tool choice happens at `Down` and stays fixed for the gesture:
//! * eraser end of the stylus -> Eraser;
//! * stylus button held -> `Settings::barrel_lower` / `barrel_upper` action
//!   (`Eraser` or `Select`);
//! * otherwise `ToolState::effective()`.
//!
//! Pen and highlighter:
//! * raw pressure -> `Settings::pressure.map` -> `PressureFilter` -> stored;
//!   with `tilt_enabled`, a tilted pen widens the stroke slightly (up to
//!   +35 % at 60°, like a pencil);
//! * samples go to an `ink::StrokeBuilder` (stabilizer, dedupe), the live
//!   stroke is painted from it every frame;
//! * smart ink (`SmartInkMode::Hold`): a `shapes::HoldDetector` (hold
//!   `Settings::hold_ms`, jitter radius 4 screen px) is fed with every
//!   sample and from `tick` (a perfectly still pen sends no samples). When
//!   it fires, pen strokes are recognized with `shapes::recognize` and
//!   highlighter strokes are straightened with `shapes::straighten`; the
//!   preview switches to the shape and further movement adjusts it with
//!   `shapes::adjust` until pen-up;
//! * `SmartInkMode::OnRelease` recognizes on pen-up instead;
//!   `straighten_highlighter` straightens nearly straight highlighter
//!   strokes on pen-up;
//! * pen-up records one undo step ("Çizim") and adds one annotation.
//!
//! Eraser: capsule from the previous to the current sample with radius
//! `Settings::eraser_size / 2` screen px (converted to page units), mode
//! `Settings::eraser_mode`. One undo step per gesture (dropped if nothing
//! was erased).
//!
//! Shapes (Line, Arrow, Rect, Ellipse, Measure): drag from start to end;
//! Shift constrains (45° lines, squares/circles); clicks without dragging
//! (< 2 screen px) create nothing.
//!
//! Text: a click creates an empty text box at the pen position and opens
//! the in-place editor (`TextEditor::open`); a click on an existing text
//! annotation edits it.

use egui::{Color32, Pos2, Rect, Vec2};

use crate::app::Tool;
use crate::canvas::ctx::{PaintCtx, ToolCtx};
use crate::canvas::paint;
use crate::canvas::select::SelectTool;
use crate::eraser;
use crate::ink::{RawSample, StrokeBuilder, StrokeParams};
use crate::input::{DeviceKind, Phase, PointerSample, BTN_LOWER, BTN_UPPER};
use crate::model::{Annotation, Document, History, Kind};
use crate::pressure::PressureFilter;
use crate::settings::{ButtonAction, Settings, SmartInkMode, ToolStyle};
use crate::shapes::{self, HoldDetector, HoldEvent};
use crate::i18n::{tr, trf};

#[derive(Default)]
enum Gesture {
    #[default]
    Idle,
    Ink(InkGesture),
    Erase { page: usize, last: Pos2, changed: bool },
    Shape { page: usize, tool: Tool, start: Pos2, end: Pos2, style: ToolStyle },
    /// Area measurement: the lasso path in page points.
    Area { page: usize, path: Vec<Pos2>, style: ToolStyle },
    Select { page: usize },
}

struct InkGesture {
    page: usize,
    builder: StrokeBuilder,
    highlighter: bool,
    style: ToolStyle,
    filter: PressureFilter,
    hold: HoldDetector,
    /// Recognized shape and the page point where it was recognized.
    shape: Option<(Kind, Pos2)>,
    /// Current (adjusted) shape preview.
    preview: Option<Kind>,
    last_screen: Pos2,
    last_t: f64,
}

#[derive(Default)]
pub struct ToolEngine {
    gesture: Gesture,
    select: SelectTool,
    modifiers: egui::Modifiers,
}

impl ToolEngine {
    /// Keyboard modifiers of the current frame (Shift constrains shapes,
    /// moves and resizes; Shift adds to selections). Called by the canvas
    /// before routing samples.
    pub fn set_modifiers(&mut self, m: egui::Modifiers) {
        self.modifiers = m;
        self.select.set_modifiers(m);
    }

    pub fn select(&self) -> &SelectTool {
        &self.select
    }

    pub fn select_mut(&mut self) -> &mut SelectTool {
        &mut self.select
    }

    /// A gesture is in progress.
    pub fn is_busy(&self) -> bool {
        !matches!(self.gesture, Gesture::Idle) || self.select.is_busy()
    }

    /// Page of the gesture in progress.
    pub fn active_page(&self) -> Option<usize> {
        match &self.gesture {
            Gesture::Idle => None,
            Gesture::Ink(g) => Some(g.page),
            Gesture::Erase { page, .. } | Gesture::Shape { page, .. } | Gesture::Area { page, .. } | Gesture::Select { page } => Some(*page),
        }
    }

    /// Abort the gesture in progress without committing it.
    pub fn cancel(&mut self) {
        self.gesture = Gesture::Idle;
        self.select.cancel();
    }

    /// Finish the gesture in progress now (e.g. before saving).
    pub fn commit(&mut self, doc: &mut Document, history: &mut History, now: f64) {
        if let Gesture::Ink(g) = std::mem::take(&mut self.gesture) {
            let page = g.page;
            if page < doc.pages.len() {
                let ann = finish_ink(g, None);
                if let Some(ann) = ann {
                    history.record_page(doc, page, &[], tr("Çizim"), None, now);
                    doc.pages[page].annotations.push(ann);
                    doc.dirty = true;
                }
            }
        }
        self.gesture = Gesture::Idle;
    }

    /// The tool a new gesture uses.
    pub fn tool_for(cx: &ToolCtx, s: &PointerSample) -> Tool {
        if s.device == DeviceKind::Eraser {
            return Tool::Eraser;
        }
        match held_action(cx.settings, s.buttons) {
            Some(ButtonAction::Eraser) => Tool::Eraser,
            Some(ButtonAction::Select) => Tool::Select,
            _ => cx.tools.effective(),
        }
    }

    /// Handle one sample.
    pub fn handle(&mut self, cx: &mut ToolCtx, s: &PointerSample) {
        match s.phase {
            Phase::Hover => {}
            Phase::Down => {
                if s.button != egui::PointerButton::Primary {
                    return;
                }
                self.begin(cx, s);
            }
            Phase::Move => self.extend(cx, s),
            Phase::Up | Phase::Cancel => {
                self.extend(cx, s);
                self.end(cx, s);
            }
        }
    }

    /// Once per frame after all samples (timers such as hold-to-shape).
    pub fn tick(&mut self, cx: &mut ToolCtx) {
        if let Gesture::Ink(g) = &mut self.gesture {
            if cx.settings.smart_ink == SmartInkMode::Hold && g.shape.is_none() {
                if g.hold.update(g.last_screen, cx.now) == HoldEvent::Triggered {
                    try_shape(g, cx);
                }
            }
        }
    }

    fn begin(&mut self, cx: &mut ToolCtx, s: &PointerSample) {
        self.cancel();
        let tool = Self::tool_for(cx, s);
        // The rotate knob and handles may stick out of the page.
        let grabs_frame = tool == Tool::Select
            && crate::canvas::select::grab_at(cx.doc, cx.selection, cx.view, s.pos).is_some();
        let page = match cx.view.page_at(s.pos) {
            Some(page) if !grabs_frame => page,
            _ if grabs_frame => cx.selection.page,
            _ => return,
        };
        let p = cx.view.screen_to_page(page, s.pos);
        match tool {
            Tool::Pen | Tool::Highlighter => {
                let highlighter = tool == Tool::Highlighter;
                let style = if highlighter { cx.settings.highlighter } else { cx.settings.pen };
                let board = cx.doc.board;
                let params = StrokeParams {
                    width: style.width,
                    // Excalidraw's brush is well smoothed (streamline 0.5).
                    smoothing: if board { cx.settings.smoothing.max(0.5) } else { cx.settings.smoothing },
                    zoom: cx.view.zoom,
                    highlighter,
                    pressure: cx.settings.pressure_enabled && s.pressure.is_some(),
                    freehand: board,
                };
                let mut g = InkGesture {
                    page,
                    builder: StrokeBuilder::new(params),
                    highlighter,
                    style,
                    filter: PressureFilter::default(),
                    hold: HoldDetector::new(cx.settings.hold_ms, shapes::hold_tolerance(s.device == DeviceKind::Mouse)),
                    shape: None,
                    preview: None,
                    last_screen: s.pos,
                    last_t: s.t,
                };
                let pressure = shaped_pressure(cx, s, &mut g.filter, 0.0);
                g.builder.push(RawSample { pos: p, pressure, t: s.t });
                g.hold.update(s.pos, cx.now);
                self.gesture = Gesture::Ink(g);
            }
            Tool::Eraser => {
                let sel = cx.selection.ids.clone();
                cx.history.record_page(cx.doc, page, &sel, tr("Silgi"), None, cx.now);
                let radius = eraser_radius(cx);
                let changed = eraser::erase(&mut cx.doc.pages[page].annotations, p, p, radius, cx.settings.eraser_mode);
                if changed {
                    cx.doc.dirty = true;
                }
                self.gesture = Gesture::Erase { page, last: p, changed };
            }
            Tool::Line | Tool::Arrow | Tool::Rect | Tool::Ellipse | Tool::Measure | Tool::Diamond => {
                self.gesture = Gesture::Shape { page, tool, start: p, end: p, style: cx.settings.shape };
            }
            Tool::Area => {
                self.gesture = Gesture::Area { page, path: vec![p], style: cx.settings.shape };
            }
            Tool::Text => {
                let uid = cx.doc.pages[page].uid;
                let tol = 4.0 / cx.view.zoom.max(0.01);
                let existing = cx.doc.pages[page]
                    .top_at(p, tol)
                    .map(|i| &cx.doc.pages[page].annotations[i])
                    .filter(|a| matches!(a.kind, Kind::Text { .. }))
                    .map(|a| a.id);
                let id = match existing {
                    Some(id) => id,
                    None => {
                        let sel = cx.selection.ids.clone();
                        cx.history.record_page(cx.doc, page, &sel, tr("Metin"), None, cx.now);
                        let size = cx.settings.text_size;
                        let rect = Rect::from_min_size(p, Vec2::new(size * 14.0, size * 1.6));
                        let ann = Annotation::new(
                            Kind::Text { rect, text: String::new(), font_size: size },
                            cx.settings.text_color,
                            1.0,
                            1.0,
                        );
                        let id = ann.id;
                        cx.doc.pages[page].annotations.push(ann);
                        cx.doc.dirty = true;
                        id
                    }
                };
                cx.selection.set(page, vec![id]);
                cx.text_editor.open(uid, id);
            }
            Tool::Select => {
                self.select.handle(cx, page, p, s);
                self.gesture = Gesture::Select { page };
            }
            Tool::Hand => {}
        }
    }

    fn extend(&mut self, cx: &mut ToolCtx, s: &PointerSample) {
        match &mut self.gesture {
            Gesture::Idle => {}
            Gesture::Ink(g) => {
                let p = cx.view.screen_to_page(g.page, s.pos);
                let dt = (s.t - g.last_t) as f32;
                g.last_t = s.t;
                g.last_screen = s.pos;
                if let Some((kind, anchor)) = &g.shape {
                    // Dead zone: lifting the pen (or releasing the mouse
                    // button) moves it a little; that must not reshape.
                    let still = cx.view.page_to_screen(g.page, *anchor).distance(s.pos) < 3.0;
                    g.preview = Some(if still { kind.clone() } else { shapes::adjust(kind, *anchor, p) });
                    return;
                }
                let pressure = shaped_pressure(cx, s, &mut g.filter, dt);
                g.builder.push(RawSample { pos: p, pressure, t: s.t });
                if cx.settings.smart_ink == SmartInkMode::Hold && g.hold.update(s.pos, cx.now) == HoldEvent::Triggered {
                    try_shape(g, cx);
                }
            }
            Gesture::Erase { page, last, changed } => {
                let p = cx.view.screen_to_page(*page, s.pos);
                let radius = eraser_radius(cx);
                if eraser::erase(&mut cx.doc.pages[*page].annotations, *last, p, radius, cx.settings.eraser_mode) {
                    *changed = true;
                    cx.doc.dirty = true;
                }
                *last = p;
            }
            Gesture::Shape { page, end, .. } => {
                *end = cx.view.screen_to_page(*page, s.pos);
            }
            Gesture::Area { page, path, .. } => {
                let p = cx.view.screen_to_page(*page, s.pos);
                if path.last().is_none_or(|q| q.distance(p) * cx.view.zoom >= 2.0) {
                    path.push(p);
                }
            }
            Gesture::Select { page } => {
                let page = *page;
                let p = cx.view.screen_to_page(page, s.pos);
                self.select.handle(cx, page, p, s);
            }
        }
    }

    fn end(&mut self, cx: &mut ToolCtx, s: &PointerSample) {
        match std::mem::take(&mut self.gesture) {
            Gesture::Idle => {}
            Gesture::Ink(g) => {
                let page = g.page;
                let ann = finish_ink(g, Some(cx));
                if let Some(ann) = ann {
                    let sel = cx.selection.ids.clone();
                    cx.history.record_page(cx.doc, page, &sel, tr("Çizim"), None, cx.now);
                    cx.doc.pages[page].annotations.push(ann);
                    cx.doc.dirty = true;
                }
            }
            Gesture::Erase { changed, .. } => {
                if !changed {
                    cx.history.discard_last();
                }
            }
            Gesture::Shape { page, tool, start, end, style } => {
                if cx.view.page_to_screen(page, start).distance(cx.view.page_to_screen(page, end)) < 2.0 {
                    return;
                }
                let kind = shape_kind(tool, start, end, &measure_config(cx.doc, cx.settings));
                let ann = Annotation::new(kind, style.color, style.width, style.opacity);
                let sel = cx.selection.ids.clone();
                cx.history.record_page(cx.doc, page, &sel, tool.label(), None, cx.now);
                let id = ann.id;
                cx.doc.pages[page].annotations.push(ann);
                cx.doc.dirty = true;
                // Excalidraw: after a shape the board goes back to Select
                // with the new shape selected (unless the tool is locked).
                if cx.doc.board && !cx.tools.lock && cx.tools.temporary.is_none() {
                    cx.selection.page = page;
                    cx.selection.ids = vec![id];
                    cx.tools.set(Tool::Select);
                }
            }
            Gesture::Area { page, path, style } => {
                let m = measure_config(cx.doc, cx.settings);
                let Some(kind) = area_kind(&path, self.modifiers.shift, cx.view.zoom, &m) else { return };
                let ann = Annotation::new(kind, style.color, style.width, style.opacity);
                let sel = cx.selection.ids.clone();
                cx.history.record_page(cx.doc, page, &sel, Tool::Area.label(), None, cx.now);
                cx.doc.pages[page].annotations.push(ann);
                cx.doc.dirty = true;
            }
            Gesture::Select { page } => {
                let p = cx.view.screen_to_page(page, s.pos);
                self.select.handle(cx, page, p, s);
            }
        }
    }

    /// Paint the gesture in progress.
    pub fn paint(&self, pc: &PaintCtx) {
        match &self.gesture {
            Gesture::Ink(g) => {
                let xf = pc.view.xform(g.page);
                let night = pc.night();
                if let Some(kind) = &g.preview {
                    let ann = preview_annotation(kind.clone(), g.highlighter, &g.style);
                    let mut cache = paint::InkCache::default();
                    let opts = paint::PaintOpts { night, ..Default::default() };
                    paint::annotation(pc.painter, &mut cache, &ann, &xf, &opts);
                } else {
                    // Board brush: the simulated pressure shows while drawing too.
                    let pressure = g.builder.params().pressure || g.builder.params().freehand;
                    paint::live_ink(pc.painter, g.builder.points(), &g.style, g.highlighter, pressure, &xf, night);
                    if pc.settings.smart_ink == SmartInkMode::Hold {
                        hold_ring(pc, g);
                    }
                }
            }
            Gesture::Shape { page, tool, start, end, style } => {
                let xf = pc.view.xform(*page);
                let kind = shape_kind(*tool, *start, *end, &measure_config(pc.doc, pc.settings));
                let ann = Annotation::new(kind, style.color, style.width, style.opacity);
                let mut cache = paint::InkCache::default();
                let opts = paint::PaintOpts { night: pc.night(), ..Default::default() };
                paint::annotation(pc.painter, &mut cache, &ann, &xf, &opts);
            }
            Gesture::Area { page, path, style } => {
                let xf = pc.view.xform(*page);
                let m = measure_config(pc.doc, pc.settings);
                if let Some(kind) = area_kind(path, self.modifiers.shift, pc.view.zoom, &m) {
                    let ann = Annotation::new(kind, style.color, style.width, style.opacity);
                    let mut cache = paint::InkCache::default();
                    let opts = paint::PaintOpts { night: pc.night(), ..Default::default() };
                    paint::annotation(pc.painter, &mut cache, &ann, &xf, &opts);
                } else if path.len() >= 2 {
                    let pts: Vec<Pos2> = path.iter().map(|p| xf.to_screen(*p)).collect();
                    pc.painter.add(egui::Shape::line(pts, egui::Stroke::new(1.5, style.color)));
                }
            }
            _ => {}
        }
        self.select.paint(pc);
    }
}

/// Smart ink feedback: once the pen has rested a moment, a ring around it
/// fills up until the hold fires, so "keep still to make a shape" can be
/// discovered (and a pause in handwriting is visibly harmless).
fn hold_ring(pc: &PaintCtx, g: &InkGesture) {
    let Some((pos, t)) = g.hold.progress(pc.now) else { return };
    // Hidden for the first ~third: short pauses while writing stay quiet.
    let shown = ((t - 0.3) / 0.7).clamp(0.0, 1.0);
    if shown <= 0.0 || g.builder.len() < 6 {
        return;
    }
    let accent = Color32::from_rgb(64, 132, 255);
    let r = 13.0;
    pc.painter.circle_stroke(pos, r, egui::Stroke::new(3.0, Color32::from_black_alpha(40)));
    let n = 32;
    let end = shown * std::f32::consts::TAU;
    let arc: Vec<Pos2> = (0..=n)
        .map(|i| {
            let a = -std::f32::consts::FRAC_PI_2 + end * i as f32 / n as f32;
            pos + Vec2::new(a.cos(), a.sin()) * r
        })
        .collect();
    pc.painter.add(egui::Shape::line(arc, egui::Stroke::new(3.0, accent)));
}

/// Action of the stylus side button held in `buttons`; the upper button
/// wins when both are held.
pub fn held_action(settings: &Settings, buttons: u8) -> Option<ButtonAction> {
    if buttons & BTN_UPPER != 0 {
        Some(settings.barrel_upper)
    } else if buttons & BTN_LOWER != 0 {
        Some(settings.barrel_lower)
    } else {
        None
    }
}

fn eraser_radius(cx: &ToolCtx) -> f32 {
    cx.settings.eraser_size * 0.5 / cx.view.zoom.max(0.01)
}

/// Raw device pressure -> user curve -> filter (-> tilt widening).
fn shaped_pressure(cx: &ToolCtx, s: &PointerSample, filter: &mut PressureFilter, dt: f32) -> f32 {
    let Some(raw) = s.pressure.filter(|_| cx.settings.pressure_enabled) else { return 1.0 };
    let mut p = filter.update(cx.settings.pressure.map(raw), dt);
    if cx.settings.tilt_enabled {
        if let Some(t) = s.tilt {
            let mag = (t.length() / 60.0).clamp(0.0, 1.0);
            p = (p * (1.0 + 0.35 * mag)).clamp(0.0, 1.0);
        }
    }
    p
}

fn try_shape(g: &mut InkGesture, cx: &mut ToolCtx) {
    let points = g.builder.points();
    // The real pen position (the stabilized stroke lags slightly behind).
    let anchor = g.builder.raw().last().map(|r| r.pos).or(g.builder.last_pos()).unwrap_or(Pos2::ZERO);
    let zoom = cx.view.zoom;
    if g.highlighter {
        if let Some((a, b)) = shapes::straighten(points, g.style.width.max(4.0) * 1.5) {
            let kind = Kind::Line { a, b, start_arrow: false, end_arrow: false };
            g.preview = Some(kind.clone());
            g.shape = Some((kind, anchor));
            cx.info(tr("Düz çizgi."));
        }
    } else if let Some(rec) = shapes::recognize(points, &shapes::RecognizeOptions { zoom, ..Default::default() }) {
        cx.info(trf("Akıllı mürekkep: {}", &[&rec.name]));
        g.preview = Some(rec.kind.clone());
        g.shape = Some((rec.kind, anchor));
    } else {
        // Only for strokes big enough to be a shape attempt: a pause in
        // handwriting must stay silent.
        let b = g.builder.bbox();
        if b.width().hypot(b.height()) * zoom >= 48.0 {
            cx.info(tr("Şekil tanınamadı. Kapalı şekli başladığınız yere getirin, sonra bekleyin."));
        }
    }
}

/// Turn a finished ink gesture into an annotation.
fn finish_ink(g: InkGesture, cx: Option<&mut ToolCtx>) -> Option<Annotation> {
    if let Some(kind) = g.preview {
        return Some(preview_annotation(kind, g.highlighter, &g.style));
    }
    if g.builder.is_empty() {
        return None;
    }
    let highlighter = g.highlighter;
    let style = g.style;
    let mut points = g.builder.finish();
    if let Some(cx) = cx {
        if highlighter && cx.settings.straighten_highlighter {
            if let Some((a, b)) = shapes::straighten(&points, style.width.max(4.0)) {
                let p = points.first().map(|p| p.pressure).unwrap_or(1.0);
                points = vec![crate::model::InkPoint::new(a, p), crate::model::InkPoint::new(b, p)];
            }
        } else if !highlighter && cx.settings.smart_ink == SmartInkMode::OnRelease {
            let opts = shapes::RecognizeOptions { zoom: cx.view.zoom, ..Default::default() };
            if let Some(rec) = shapes::recognize(&points, &opts) {
                cx.info(trf("Akıllı mürekkep: {}", &[&rec.name]));
                return Some(Annotation::new(rec.kind, style.color, style.width, style.opacity));
            }
        }
    }
    Some(Annotation::new(Kind::Ink { points, highlighter }, style.color, style.width, style.opacity))
}

/// Annotation for a recognized shape. Highlighter lines stay highlighter
/// ink (two points) so they keep the highlighter rendering.
fn preview_annotation(kind: Kind, highlighter: bool, style: &ToolStyle) -> Annotation {
    let kind = match (highlighter, kind) {
        (true, Kind::Line { a, b, .. }) => Kind::Ink {
            points: vec![crate::model::InkPoint::new(a, 1.0), crate::model::InkPoint::new(b, 1.0)],
            highlighter: true,
        },
        (_, k) => k,
    };
    Annotation::new(kind, style.color, style.width, style.opacity)
}

/// Measurement scale for new measurements: the document's drawing scale
/// (calibration) in the unit chosen in the settings.
pub fn measure_config(doc: &Document, settings: &Settings) -> crate::model::MeasureConfig {
    doc.measure.with_unit(settings.measure.unit)
}

/// Area measurement from a lasso path: the path simplified to a polygon,
/// or the rectangle spanned by its first and last points (`rect`, Shift).
pub fn area_kind(path: &[Pos2], rect: bool, zoom: f32, m: &crate::model::MeasureConfig) -> Option<Kind> {
    let (first, last) = (*path.first()?, *path.last()?);
    let points = if rect {
        let r = Rect::from_two_pos(first, last);
        if r.width() * zoom < 3.0 || r.height() * zoom < 3.0 {
            return None;
        }
        vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()]
    } else {
        let mut pts = crate::ink::simplify::rdp(path, 2.0 / zoom.max(0.01));
        if pts.len() >= 2 && pts[0].distance(*pts.last().unwrap()) * zoom < 12.0 {
            pts.pop();
        }
        if pts.len() < 3 || crate::model::polygon_area(&pts) * zoom * zoom < 50.0 {
            return None;
        }
        pts
    };
    Some(Kind::Area { points, unit: m.unit, units_per_point: m.units_per_point })
}

fn shape_kind(tool: Tool, start: Pos2, end: Pos2, m: &crate::model::MeasureConfig) -> Kind {
    match tool {
        Tool::Arrow => Kind::Line { a: start, b: end, start_arrow: false, end_arrow: true },
        Tool::Rect => Kind::Rect { rect: Rect::from_two_pos(start, end) },
        Tool::Ellipse => Kind::Ellipse { rect: Rect::from_two_pos(start, end) },
        Tool::Diamond => {
            let r = Rect::from_two_pos(start, end);
            Kind::Polygon { points: vec![r.center_top(), r.right_center(), r.center_bottom(), r.left_center()], closed: true }
        }
        Tool::Measure => Kind::Measure { a: start, b: end, unit: m.unit, units_per_point: m.units_per_point },
        _ => Kind::Line { a: start, b: end, start_arrow: false, end_arrow: false },
    }
}
