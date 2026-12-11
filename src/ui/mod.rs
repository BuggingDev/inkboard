// SPDX-License-Identifier: GPL-3.0-or-later
//! User interface components. Every component receives `&mut AppState`,
//! edits simple settings directly and pushes `Action`s for everything else.
//!
//! UI text is written in Turkish and shown through `crate::i18n::tr` (Turkish
//! or English). Icons come from MingCute (`crate::icons`); widgets
//! are sized for a pen: hit targets at least 32 px, tooltips on everything.

pub mod dialogs;
pub mod inspector;
pub mod pen_test;
pub mod quick_menu;
pub mod search;
pub mod collab;
pub mod settings_window;
pub mod sidebar;
pub mod statusbar;
pub mod tabs;
pub mod board;
pub mod theme;
pub mod toolbar;
pub mod welcome;

#[cfg(test)]
mod shots;

#[cfg(test)]
mod tests {
    use egui::{Pos2, Rect, Vec2};

    use crate::app::{actions, Action, AppState, Tool};
    use crate::input::PenFrame;
    use crate::model::{Annotation, InkPoint, Kind, PageSizePreset, PaperTemplate};
    use crate::settings::Settings;

    thread_local! {
        /// Keyboard modifiers held in the next test frames.
        static MODS: std::cell::Cell<egui::Modifiers> = const { std::cell::Cell::new(egui::Modifiers::NONE) };
        /// Screenshot recorder fed by every test frame while set.
        static RECORDER: std::cell::RefCell<Option<super::shots::Recorder>> = const { std::cell::RefCell::new(None) };
    }

    /// One headless frame of the whole UI (no GPU).
    fn frame(ctx: &egui::Context, state: &mut AppState, t: f64) {
        frame_with(ctx, state, t, &PenFrame::default());
    }

    /// One headless frame with the given pointer samples.
    fn frame_with(ctx: &egui::Context, state: &mut AppState, t: f64, pen: &PenFrame) {
        frame_full(ctx, state, t, Some(pen), Vec::new());
    }

    /// One headless frame like the real app: egui events go through the
    /// input layer (`InputState::collect`) to the canvas.
    fn frame_real(ctx: &egui::Context, state: &mut AppState, t: f64, events: Vec<egui::Event>) {
        frame_full(ctx, state, t, None, events);
    }

    /// One headless frame with egui input events (mouse moves, buttons).
    fn frame_events(ctx: &egui::Context, state: &mut AppState, t: f64, events: Vec<egui::Event>) {
        frame_full(ctx, state, t, Some(&PenFrame::default()), events);
    }

    /// `pen: None`: collect the pointer samples from the egui events.
    fn frame_full(ctx: &egui::Context, state: &mut AppState, t: f64, pen: Option<&PenFrame>, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
            time: Some(t),
            events: std::iter::once(egui::Event::ModifiersChanged(MODS.with(|m| m.get()))).chain(events).collect(),
            ..Default::default()
        };
        let given = pen.cloned();
        let mut out = ctx.run_ui(input, |ui| {
            state.time = t;
            let pen = match &given {
                Some(p) => p.clone(),
                None => state.input.collect(ui.ctx(), &state.settings),
            };
            state.canvas.begin_frame(ui.ctx(), state.quick_menu.is_open());
            // Same layout as `InkBoardApp::ui`.
            let board = state.doc.as_ref().is_some_and(|d| d.board);
            if !state.focus_mode {
                egui::Panel::top("tabs").show(ui, |ui| super::tabs::show(ui, state));
                if !board {
                    egui::Panel::top("toolbar").show(ui, |ui| super::toolbar::show(ui, state));
                    egui::Panel::bottom("statusbar").show(ui, |ui| super::statusbar::show(ui, state));
                }
                if state.doc.is_some() && !board {
                    egui::Panel::left("sidebar").show(ui, |ui| super::sidebar::show(ui, state));
                    egui::Panel::right("inspector").show(ui, |ui| super::inspector::show(ui, state));
                }
            }
            egui::CentralPanel::no_frame().show(ui, |ui| {
                if state.doc.is_some() {
                    crate::canvas::show(ui, state, &pen);
                } else {
                    super::welcome::show(ui, state);
                }
            });
            let ctx = ui.ctx().clone();
            if state.focus_mode {
                super::toolbar::show_floating(&ctx, state);
            } else {
                super::board::show(&ctx, state);
            }
            super::settings_window::show(&ctx, state);
            super::search::show(&ctx, state);
            super::pen_test::show(&ctx, state, &pen);
            super::quick_menu::show(&ctx, state, &pen);
            super::dialogs::show(&ctx, state);
        });
        RECORDER.with(|r| {
            if let Some(rec) = r.borrow_mut().as_mut() {
                rec.feed(ctx, &out);
            }
        });
        out.textures_delta.clear();
    }

    // --- documentation screenshots ------------------------------------------

    /// Fake cursive handwriting: one word of `letters` loops from `x`.
    fn scribble_word(x: f32, base: f32, letters: usize, h: f32, seed: u32) -> Vec<InkPoint> {
        let mut pts = Vec::new();
        let lw = h * 0.55;
        let steps = letters * 14;
        for i in 0..=steps {
            let t = i as f32 / 14.0;
            let k = (t.floor() as u32).wrapping_mul(2654435761).wrapping_add(seed);
            let tall = if k % 5 == 0 { 1.9 } else if k % 7 == 0 { -0.7 } else { 1.0 };
            let ph = t.fract();
            let px = x + t * lw - 0.32 * lw * (std::f32::consts::TAU * ph).sin();
            let lift = (std::f32::consts::PI * ph).sin();
            let py = base - h * tall * lift.max(0.0) * if tall < 0.0 { -1.0 } else { 1.0 } * 0.5 - h * 0.12;
            let pressure = 0.55 + 0.35 * (std::f32::consts::PI * ph).sin();
            pts.push(InkPoint::new(Pos2::new(px, py), pressure));
        }
        pts
    }

    /// A line of handwriting: words of the given lengths.
    fn scribble_line(x: f32, base: f32, words: &[usize], h: f32, color: egui::Color32, seed: u32) -> Vec<Annotation> {
        let mut out = Vec::new();
        let mut cx = x;
        for (i, &n) in words.iter().enumerate() {
            let pts = scribble_word(cx, base, n, h, seed + i as u32 * 31);
            out.push(Annotation::new(Kind::Ink { points: pts, highlighter: false }, color, 1.6, 1.0));
            cx += n as f32 * h * 0.55 + h * 0.9;
        }
        out
    }

    /// A stroke drawn through `path` with the board's freehand brush, speed
    /// changing along the way (so the width varies like a real stroke).
    fn freehand(path: &[Pos2], width: f32) -> Vec<InkPoint> {
        use crate::ink::{RawSample, StrokeBuilder, StrokeParams};
        let params = StrokeParams { width, pressure: false, freehand: true, smoothing: 0.5, ..Default::default() };
        let mut b = StrokeBuilder::new(params);
        let mut t = 0.0;
        for (i, w) in path.windows(2).enumerate() {
            let speed = 250.0 + 220.0 * (i as f32 * 0.35).sin();
            let d = w[0].distance(w[1]).max(0.1);
            let n = (d / 2.0).ceil() as usize;
            for j in 0..n {
                let p = w[0].lerp(w[1], j as f32 / n as f32);
                t += (d / n as f32 / speed) as f64;
                b.push(RawSample { pos: p, pressure: 1.0, t });
            }
        }
        b.finish()
    }

    fn text_box(rect: Rect, text: &str, size: f32, color: egui::Color32) -> Annotation {
        Annotation::new(Kind::Text { rect, text: text.into(), font_size: size }, color, 1.0, 1.0)
    }

    /// Run frames (letting the render workers finish) and save a screenshot.
    fn shoot(ctx: &egui::Context, state: &mut AppState, t: &mut f64, name: &str) {
        for _ in 0..50 {
            *t += 0.05;
            state.render.pump(ctx);
            state.thumbs.pump(ctx);
            state.compositor.pump(ctx);
            frame(ctx, state, *t);
            actions::apply_all(state, ctx);
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/screenshots").join(format!("{name}.png"));
        RECORDER.with(|r| r.borrow().as_ref().expect("recorder").save_png(&path));
        eprintln!("wrote {}", path.display());
    }

    fn scene(dark_ui: bool) -> (egui::Context, AppState) {
        let _ = std::fs::remove_dir_all(crate::autosave::recovery_dir());
        RECORDER.with(|r| *r.borrow_mut() = Some(Default::default()));
        let ctx = egui::Context::default();
        let mut settings = Settings::default();
        settings.language = crate::i18n::Lang::En;
        crate::i18n::set_lang(crate::i18n::Lang::En);
        super::theme::install_fonts(&ctx);
        super::theme::apply(&ctx, &settings, dark_ui);
        let mut state = AppState::new(&ctx, settings);
        state.dark = dark_ui;
        (ctx, state)
    }

    /// A lecture handout PDF (real text, bookmarks, a room plan) opened,
    /// searched, measured and signed.
    fn pdf_tools(state: &mut AppState, ctx: &egui::Context) {
        use crate::model::{Annotation, Kind, Unit};
        use egui::Color32;
        use lopdf::{dictionary, Document as LoDoc, Object, Stream};
        let mut lo = LoDoc::with_version("1.5");
        let font = lo.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" });
        let bold = lo.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica-Bold", "Encoding" => "WinAnsiEncoding" });
        let mut c = String::from("BT /F2 20 Tf 72 770 Td (Lecture 7 - Cellular respiration) Tj ET
");
        let lines = [
            "Cells release the energy stored in glucose as ATP.",
            "Glycolysis splits glucose into two pyruvate and yields 2 ATP.",
            "The Krebs cycle runs in the mitochondrial matrix.",
            "Oxidative phosphorylation makes most of the ATP (about 34).",
            "Without oxygen, cells fall back on fermentation.",
        ];
        for (i, l) in lines.iter().enumerate() {
            c.push_str(&format!("BT /F1 12 Tf 72 {} Td ({l}) Tj ET
", 730 - i as i32 * 20));
        }
        c.push_str("BT /F2 15 Tf 72 590 Td (Lab room plan - scale 1:50) Tj ET
");
        c.push_str("0.25 0.25 0.3 RG 1.5 w 72 330 280 220 re S 72 450 m 200 450 l S 200 330 m 200 410 l S 1 w 260 330 92 70 re S
");
        c.push_str("BT /F1 10 Tf 90 520 Td (Bench) Tj ET BT /F1 10 Tf 270 340 Td (Store) Tj ET
");
        let contents = lo.add_object(Stream::new(dictionary! {}, c.into_bytes()));
        let pages_id = lo.new_object_id();
        let page = lo.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => contents,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font, "F2" => bold } },
        });
        lo.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
        let outlines = lo.new_object_id();
        let o1 = lo.add_object(dictionary! { "Title" => Object::string_literal("Lecture 7"), "Parent" => outlines, "Dest" => vec![page.into(), "Fit".into()] });
        let o2 = lo.add_object(dictionary! { "Title" => Object::string_literal("Lab room plan"), "Parent" => outlines, "Prev" => o1, "Dest" => vec![page.into(), "Fit".into()] });
        lo.get_dictionary_mut(o1).unwrap().set("Next", o2);
        lo.objects.insert(outlines, Object::Dictionary(dictionary! { "Type" => "Outlines", "First" => o1, "Last" => o2, "Count" => 2 }));
        let catalog = lo.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id, "Outlines" => outlines });
        lo.trailer.set("Root", catalog);
        let path = std::env::temp_dir().join("inkboard-tests").join("Lecture 7.pdf");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        lo.save(&path).unwrap();
        actions::apply(state, ctx, Action::Open(path));
        state.settings.measure.unit = Unit::M;
        actions::apply(state, ctx, Action::SetMeasureScale(50.0));
        let upp = Unit::M.default_units_per_point() * 50.0;
        let blue = Color32::from_rgb(0x19, 0x71, 0xc2);
        let page = &mut state.doc.as_mut().unwrap().pages[0].annotations;
        // The bench area of the room (display space: y down).
        let room = [Pos2::new(72.0, 292.0), Pos2::new(352.0, 292.0), Pos2::new(352.0, 512.0), Pos2::new(72.0, 512.0)];
        page.push(Annotation::new(Kind::Area { points: room.to_vec(), unit: Unit::M, units_per_point: upp }, blue, 1.6, 1.0));
        page.push(Annotation::new(Kind::Measure { a: Pos2::new(72.0, 278.0), b: Pos2::new(352.0, 278.0), unit: Unit::M, units_per_point: upp }, Color32::from_rgb(0xe0, 0x31, 0x31), 1.2, 1.0));
        page.push(Annotation::new(Kind::Measure { a: Pos2::new(366.0, 292.0), b: Pos2::new(366.0, 512.0), unit: Unit::M, units_per_point: upp }, Color32::from_rgb(0xe0, 0x31, 0x31), 1.2, 1.0));
        // A signature under the plan.
        let sig: Vec<Pos2> = (0..=90)
            .map(|i| {
                let t = i as f32 / 90.0;
                Pos2::new(380.0 + t * 130.0, 600.0 - 14.0 * (t * 9.0).sin() * (1.0 - t * 0.6) - 6.0 * (t * 23.0).sin())
            })
            .collect();
        page.push(Annotation::new(Kind::Ink { points: freehand(&sig, 1.6), highlighter: false }, Color32::from_rgb(0x1e, 0x1e, 0x5a), 1.6, 1.0));
        page.push(text_box(Rect::from_min_size(Pos2::new(380.0, 612.0), Vec2::new(150.0, 18.0)), "Checked - signature stamp", 10.0, Color32::DARK_GRAY));
        state.settings.show_inspector = true;
        state.tools.tool = Tool::Area;
        state.search.open();
        state.search.query = "ATP".into();
        state.search.run_now(state.doc.as_ref().unwrap());
        actions::apply(state, ctx, Action::FitPage);
    }

    /// The study notebook: lined paper, handwriting, highlighter, shapes.
    fn notebook(state: &mut AppState, ctx: &egui::Context, title: &str) {
        use egui::Color32;
        let nb = Action::NewNotebook { template: PaperTemplate::Lined, size: PageSizePreset::A4, landscape: false };
        actions::apply(state, ctx, nb);
        let doc = state.doc.as_mut().unwrap();
        doc.title = title.into();
        let ink = Color32::from_rgb(0x1f, 0x3a, 0x93);
        let page = &mut doc.pages[0].annotations;
        let dark = Color32::from_rgb(0x1e, 0x1e, 0x1e);
        let red = Color32::from_rgb(0xe0, 0x31, 0x31);
        let green = Color32::from_rgb(0x2f, 0x9e, 0x44);
        let line_y = |k: f32| 70.87 + 22.68 * k;
        page.push(text_box(Rect::from_min_size(Pos2::new(80.0, 36.0), Vec2::new(420.0, 34.0)), "Cellular respiration", 24.0, dark));
        // Hand-drawn wavy underline under the title.
        let wave: Vec<Pos2> = (0..=48).map(|i| Pos2::new(82.0 + i as f32 * 5.0, 72.0 + 2.2 * (i as f32 * 0.7).sin())).collect();
        page.push(Annotation::new(Kind::Ink { points: freehand(&wave, 1.8), highlighter: false }, red, 1.8, 1.0));
        let notes = [
            "Glucose is broken down to release energy (ATP).",
            "1. Glycolysis - cytoplasm, 2 ATP",
            "2. Krebs cycle - mitochondrial matrix",
            "3. Electron transport chain - inner membrane",
            "C6H12O6 + 6 O2 -> 6 CO2 + 6 H2O",
            "Without oxygen: fermentation (lactate / ethanol)",
        ];
        for (i, text) in notes.iter().enumerate() {
            let y = line_y(i as f32 + 1.0) - 17.0;
            page.push(text_box(Rect::from_min_size(Pos2::new(82.0, y), Vec2::new(430.0, 20.0)), text, 13.0, ink));
        }
        // Highlighter on the equation line.
        let hl: Vec<InkPoint> = (0..=26).map(|i| InkPoint::new(Pos2::new(80.0 + i as f32 * 8.5, line_y(5.0) - 6.0), 1.0)).collect();
        page.push(Annotation::new(Kind::Ink { points: hl, highlighter: true }, Color32::from_rgb(0xff, 0xe0, 0x33), 14.0, 0.5));
        // Red loop around "ATP" on the first line and an arrow to a boxed note.
        let circle: Vec<Pos2> = (0..=46)
            .map(|i| {
                let a = i as f32 / 42.0 * std::f32::consts::TAU;
                Pos2::new(338.0 + 26.0 * a.cos(), line_y(1.0) - 7.0 + 12.0 * a.sin())
            })
            .collect();
        page.push(Annotation::new(Kind::Ink { points: freehand(&circle, 1.8), highlighter: false }, red, 1.8, 1.0));
        page.push(Annotation::new(
            Kind::Line { a: Pos2::new(365.0, line_y(1.0) - 2.0), b: Pos2::new(448.0, 300.0), start_arrow: false, end_arrow: true },
            red,
            1.6,
            1.0,
        ));
        page.push(Annotation::new(Kind::Rect { rect: Rect::from_min_size(Pos2::new(400.0, 304.0), Vec2::new(150.0, 50.0)) }, green, 1.6, 1.0));
        page.push(text_box(Rect::from_min_size(Pos2::new(408.0, 310.0), Vec2::new(140.0, 40.0)), "36-38 ATP\nper glucose", 13.0, green));
        // A small labelled sketch of a mitochondrion.
        page.push(Annotation::new(Kind::Ellipse { rect: Rect::from_min_size(Pos2::new(96.0, 300.0), Vec2::new(200.0, 92.0)) }, ink, 1.8, 1.0));
        let cristae: Vec<Pos2> = (0..=60)
            .map(|i| {
                let x = 116.0 + i as f32 * 2.6;
                Pos2::new(x, 346.0 + 26.0 * (i as f32 * 0.42).sin() * (1.0 - ((i as f32 - 30.0) / 30.0).powi(2)).max(0.0).sqrt())
            })
            .collect();
        page.push(Annotation::new(Kind::Ink { points: freehand(&cristae, 1.6), highlighter: false }, ink, 1.6, 1.0));
        page.push(text_box(Rect::from_min_size(Pos2::new(300.0, 360.0), Vec2::new(100.0, 20.0)), "mitochondrion", 11.0, dark));
        // Check marks next to the three stages.
        for k in [2.0f32, 3.0, 4.0] {
            let y = line_y(k) - 6.0;
            let tick = [Pos2::new(60.0, y), Pos2::new(64.0, y + 5.0), Pos2::new(74.0, y - 7.0)];
            page.push(Annotation::new(Kind::Ink { points: freehand(&tick, 1.8), highlighter: false }, green, 1.8, 1.0));
        }
        page.push(Annotation::new(
            Kind::Measure { a: Pos2::new(96.0, 410.0), b: Pos2::new(296.0, 410.0), unit: crate::model::Unit::Cm, units_per_point: 2.54 / 72.0 },
            Color32::from_rgb(0x19, 0x71, 0xc2),
            1.2,
            1.0,
        ));
        doc.dirty = true;
    }

    /// The dark board: a flowchart with Excalidraw-like tools.
    fn board(state: &mut AppState, ctx: &egui::Context) {
        use egui::Color32;
        actions::apply(state, ctx, Action::NewBoard { template: PaperTemplate::Dots });
        let doc = state.doc.as_mut().unwrap();
        doc.title = "Project plan".into();
        let page = &mut doc.pages[0].annotations;
        let black = Color32::BLACK; // shown white on the dark board
        let blue = Color32::from_rgb(0x19, 0x71, 0xc2);
        let green = Color32::from_rgb(0x2f, 0x9e, 0x44);
        let orange = Color32::from_rgb(0xf0, 0x8c, 0x00);
        let red = Color32::from_rgb(0xe0, 0x31, 0x31);
        let rect = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h));
        page.push(Annotation::new(Kind::Rect { rect: rect(120.0, 160.0, 180.0, 80.0) }, blue, 2.0, 1.0));
        page.push(text_box(rect(150.0, 186.0, 140.0, 30.0), "Idea", 20.0, black));
        page.push(Annotation::new(Kind::Line { a: Pos2::new(305.0, 200.0), b: Pos2::new(420.0, 200.0), start_arrow: false, end_arrow: true }, black, 2.0, 1.0));
        page.push(Annotation::new(
            Kind::Polygon { points: vec![Pos2::new(530.0, 120.0), Pos2::new(640.0, 200.0), Pos2::new(530.0, 280.0), Pos2::new(420.0, 200.0)], closed: true },
            orange,
            2.0,
            1.0,
        ));
        page.push(text_box(rect(480.0, 186.0, 120.0, 30.0), "Works?", 20.0, black));
        page.push(Annotation::new(Kind::Line { a: Pos2::new(645.0, 200.0), b: Pos2::new(780.0, 200.0), start_arrow: false, end_arrow: true }, black, 2.0, 1.0));
        page.push(text_box(rect(690.0, 166.0, 60.0, 26.0), "yes", 16.0, green));
        page.push(Annotation::new(Kind::Rect { rect: rect(785.0, 160.0, 180.0, 80.0) }, green, 2.0, 1.0));
        page.push(text_box(rect(818.0, 186.0, 140.0, 30.0), "Ship it", 20.0, black));
        page.push(Annotation::new(Kind::Line { a: Pos2::new(530.0, 285.0), b: Pos2::new(530.0, 380.0), start_arrow: false, end_arrow: true }, black, 2.0, 1.0));
        page.push(text_box(rect(540.0, 312.0, 50.0, 26.0), "no", 16.0, red));
        page.push(Annotation::new(Kind::Ellipse { rect: rect(440.0, 385.0, 180.0, 80.0) }, red, 2.0, 1.0));
        page.push(text_box(rect(482.0, 411.0, 120.0, 30.0), "Iterate", 20.0, black));
        page.push(Annotation::new(Kind::Line { a: Pos2::new(440.0, 425.0), b: Pos2::new(210.0, 245.0), start_arrow: false, end_arrow: true }, black, 2.0, 1.0));
        // Freehand notes with the speed-sensitive brush.
        let wave: Vec<Pos2> = (0..=60).map(|i| Pos2::new(140.0 + i as f32 * 6.0, 520.0 + 14.0 * (i as f32 * 0.32).sin())).collect();
        page.push(Annotation::new(Kind::Ink { points: freehand(&wave, 4.0), highlighter: false }, black, 4.0, 1.0));
        let star: Vec<Pos2> = (0..=10)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU * 2.0 / 5.0 - std::f32::consts::FRAC_PI_2;
                Pos2::new(900.0 + 55.0 * a.cos(), 470.0 + 55.0 * a.sin())
            })
            .collect();
        page.push(Annotation::new(Kind::Ink { points: freehand(&star, 4.0), highlighter: false }, orange, 4.0, 1.0));
        page.push(text_box(rect(140.0, 548.0, 380.0, 30.0), "deadline: friday", 18.0, black));
        let hl: Vec<InkPoint> = (0..=20).map(|i| InkPoint::new(Pos2::new(140.0 + i as f32 * 8.0, 562.0), 1.0)).collect();
        page.push(Annotation::new(Kind::Ink { points: hl, highlighter: true }, Color32::from_rgb(0xff, 0xe0, 0x33), 16.0, 0.45));
        for a in page.iter_mut() {
            a.translate(Vec2::new(200.0, 0.0));
        }
        let diamond = page[3].id;
        state.selection.page = 0;
        state.selection.ids = vec![diamond];
        state.tools.tool = Tool::Select;
        doc.dirty = true;
    }

    /// Writes the README screenshots into docs/screenshots:
    /// `cargo test --release screenshots -- --ignored`.
    #[test]
    #[ignore]
    fn screenshots() {
        // 1. Notebook with tabs, sidebar and inspector.
        let (ctx, mut state) = scene(false);
        let mut t = 1.0;
        frame(&ctx, &mut state, t);
        notebook(&mut state, &ctx, "Biology notes");
        actions::apply(&mut state, &ctx, Action::NewBoard { template: PaperTemplate::Dots });
        state.doc.as_mut().unwrap().title = "Project plan".into();
        actions::apply(&mut state, &ctx, Action::NewNotebook { template: PaperTemplate::Grid, size: PageSizePreset::A4, landscape: false });
        state.doc.as_mut().unwrap().title = "Physics problems".into();
        actions::apply(&mut state, &ctx, Action::SwitchTab(0));
        state.settings.show_inspector = true;
        state.tools.tool = Tool::Pen;
        shoot(&ctx, &mut state, &mut t, "notebook");

        // 2. Quick menu at the pen tip.
        actions::apply(&mut state, &ctx, Action::OpenQuickMenu(Pos2::new(700.0, 420.0)));
        shoot(&ctx, &mut state, &mut t, "quick-menu");
        state.quick_menu.close();

        // 3. Settings: pressure curve.
        state.settings_window.open = true;
        state.settings_window.page = super::settings_window::Page::Pen;
        shoot(&ctx, &mut state, &mut t, "settings");
        state.settings_window.open = false;

        // 4. The dark board (Excalidraw-like).
        let (ctx, mut state) = scene(true);
        let mut t = 1.0;
        frame(&ctx, &mut state, t);
        board(&mut state, &ctx);
        shoot(&ctx, &mut state, &mut t, "board");
        actions::apply(&mut state, &ctx, Action::FitContent);
        state.selection.ids.clear();
        state.tools.tool = Tool::Pen;
        shoot(&ctx, &mut state, &mut t, "board-pen");

        // 5. Dark theme with night reading.
        let (ctx, mut state) = scene(true);
        let mut t = 1.0;
        frame(&ctx, &mut state, t);
        state.settings.night_pages = true;
        notebook(&mut state, &ctx, "Biology notes");
        state.settings.show_inspector = false;
        shoot(&ctx, &mut state, &mut t, "night");

        // 6. PDF tools: search, area measurement at a drawing scale, a
        // signature, bookmarks.
        let (ctx, mut state) = scene(false);
        let mut t = 1.0;
        frame(&ctx, &mut state, t);
        pdf_tools(&mut state, &ctx);
        shoot(&ctx, &mut state, &mut t, "pdf-tools");

        // 7. Start screen.
        let (ctx, mut state) = scene(false);
        let mut t = 1.0;
        shoot(&ctx, &mut state, &mut t, "welcome");
        RECORDER.with(|r| *r.borrow_mut() = None);
    }

    #[test]
    fn every_panel_and_window_renders() {
        let ctx = egui::Context::default();
        let settings = Settings::default();
        super::theme::apply(&ctx, &settings, false);
        let mut state = AppState::new(&ctx, settings);
        let mut t = 1.0;
        frame(&ctx, &mut state, t);

        let new = Action::NewNotebook { template: PaperTemplate::Cornell, size: PageSizePreset::A4, landscape: false };
        actions::apply(&mut state, &ctx, Action::Force(Box::new(new)));
        let doc = state.doc.as_mut().unwrap();
        let points = (0..20).map(|i| InkPoint::new(Pos2::new(60.0 + 8.0 * i as f32, 120.0), 0.5)).collect();
        let ink = Annotation::new(Kind::Ink { points, highlighter: true }, egui::Color32::YELLOW, 12.0, 0.4);
        let text = Annotation::new(
            Kind::Text { rect: Rect::from_min_size(Pos2::new(60.0, 200.0), Vec2::new(200.0, 30.0)), text: "Işık ğüş".into(), font_size: 14.0 },
            egui::Color32::BLACK,
            1.0,
            1.0,
        );
        let ids = vec![ink.id, text.id];
        doc.pages[0].annotations.extend([ink, text]);

        state.settings_window.open = true;
        state.pen_test.open = true;
        for page in [
            super::settings_window::Page::Pen,
            super::settings_window::Page::SmartInk,
            super::settings_window::Page::Colors,
            super::settings_window::Page::Appearance,
            super::settings_window::Page::Eraser,
            super::settings_window::Page::Notebook,
            super::settings_window::Page::Saving,
            super::settings_window::Page::Shortcuts,
        ] {
            state.settings_window.page = page;
            t += 0.1;
            frame(&ctx, &mut state, t);
        }

        // Quick menu without and with a selection, night pages, every tool.
        state.quick_menu.open_at(Pos2::new(600.0, 400.0));
        t += 0.1;
        frame(&ctx, &mut state, t);
        state.selection.set(0, ids);
        state.settings.night_pages = true;
        for _ in 0..2 {
            t += 0.1;
            frame(&ctx, &mut state, t);
        }
        state.selection.clear();
        for tool in [Tool::Pen, Tool::Highlighter, Tool::Eraser, Tool::Text, Tool::Hand, Tool::Measure, Tool::Select] {
            actions::apply(&mut state, &ctx, Action::SetTool(tool));
            t += 0.1;
            frame(&ctx, &mut state, t);
        }
        state.focus_mode = true;
        actions::apply(&mut state, &ctx, Action::OpenAbout);
        t += 0.1;
        frame(&ctx, &mut state, t);
    }

    /// The whole interface in English: every panel, window and settings
    /// page renders, and the texts are the English ones.
    #[test]
    fn every_panel_renders_in_english() {
        use crate::i18n::{set_thread_lang, tr, Lang};
        set_thread_lang(Some(Lang::En));
        assert_eq!(tr("Kalem"), "Pen");
        assert_eq!(crate::app::Tool::Highlighter.label(), "Highlighter");
        assert_eq!(crate::settings::SmartInkMode::Hold.label(), "When held");
        let ctx = egui::Context::default();
        let mut settings = Settings::default();
        settings.language = Lang::En;
        let mut state = AppState::new(&ctx, settings);
        let mut t = 1.0;
        frame(&ctx, &mut state, t);
        let new = Action::NewNotebook { template: PaperTemplate::Grid, size: PageSizePreset::A5, landscape: true };
        actions::apply(&mut state, &ctx, Action::Force(Box::new(new)));
        assert_eq!(state.doc.as_ref().unwrap().title, "New notebook");
        state.settings_window.open = true;
        state.pen_test.open = true;
        for page in [
            super::settings_window::Page::Pen,
            super::settings_window::Page::SmartInk,
            super::settings_window::Page::Colors,
            super::settings_window::Page::Appearance,
            super::settings_window::Page::Eraser,
            super::settings_window::Page::Notebook,
            super::settings_window::Page::Saving,
            super::settings_window::Page::Shortcuts,
        ] {
            state.settings_window.page = page;
            t += 0.1;
            frame(&ctx, &mut state, t);
        }
        actions::apply(&mut state, &ctx, Action::Undo);
        assert!(state.status.text.starts_with("Nothing to undo") || state.status.text.starts_with("Undone"), "{}", state.status.text);
        set_thread_lang(None);
    }

    /// The start screen with recent files: an existing PDF and a missing one
    /// both render (the rows are drawn with the painter, not widgets).
    #[test]
    fn welcome_renders_recent_files() {
        let ctx = egui::Context::default();
        let mut state = AppState::new(&ctx, Settings::default());
        let dir = std::env::temp_dir().join(format!("inkboard-welcome-render-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let existing = dir.join("vize notları.pdf");
        std::fs::write(&existing, b"%PDF-").unwrap();
        state.settings.push_recent(&existing);
        state.settings.push_recent(&dir.join("silinmiş.pdf"));
        assert!(state.doc.is_none());
        let mut t = 1.0;
        for _ in 0..3 {
            t += 0.1;
            frame(&ctx, &mut state, t);
        }
        assert_eq!(state.settings.recent_files.len(), 2, "rendering must not drop entries");
        let _ = std::fs::remove_file(&existing);
        let _ = std::fs::remove_dir(&dir);
    }

    /// The smart ink try-out pad in the settings recognizes a circle drawn
    /// with the mouse, holding still at the end or on release.
    #[test]
    fn settings_try_pad_works_with_a_mouse() {
        use crate::settings::SmartInkMode;
        use egui::{Event, Modifiers, PointerButton};
        for mode in [SmartInkMode::Hold, SmartInkMode::OnRelease] {
            let ctx = egui::Context::default();
            let mut settings = Settings::default();
            settings.smart_ink = mode;
            super::theme::apply(&ctx, &settings, false);
            let mut state = AppState::new(&ctx, settings);
            state.settings_window.open = true;
            state.settings_window.page = super::settings_window::Page::SmartInk;
            let mut t = 1.0;
            for _ in 0..4 {
                t += 0.016;
                frame(&ctx, &mut state, t);
            }
            let (pad, result) = state.settings_window.try_pad_state();
            let pad = pad.expect("pad shown");
            assert!(result.is_none());
            assert!(pad.height() > 80.0 && pad.width() > 200.0, "pad not visible: {pad:?}");
            let r = (pad.height() * 0.5 - 12.0).min(60.0);
            let c = pad.center();
            let at = |turns: f32| c + Vec2::angled(turns * std::f32::consts::TAU) * r;
            let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            frame_events(&ctx, &mut state, t, vec![Event::PointerMoved(at(0.0))]);
            t += 0.016;
            frame_events(&ctx, &mut state, t, vec![button(at(0.0), true)]);
            // A little past the start, like a real hand.
            for i in 1..=64 {
                t += 0.016;
                frame_events(&ctx, &mut state, t, vec![Event::PointerMoved(at(i as f32 / 60.0))]);
            }
            // Rest: the mouse sends nothing while it does not move.
            for _ in 0..80 {
                t += 0.016;
                frame(&ctx, &mut state, t);
            }
            t += 0.016;
            frame_events(&ctx, &mut state, t, vec![button(at(64.0 / 60.0), false)]);
            t += 0.016;
            frame(&ctx, &mut state, t);
            match state.settings_window.try_pad_state().1 {
                Some(Some(Kind::Ellipse { rect })) => {
                    assert!((rect.width() / rect.height() - 1.0).abs() < 0.08, "{mode:?}: {rect:?}");
                    assert!((rect.width() - 2.0 * r).abs() < 0.1 * r, "{mode:?}: {rect:?} r={r}");
                }
                other => panic!("{mode:?}: {other:?}"),
            }
        }
    }

    fn mouse(pos: Pos2, phase: crate::input::Phase, t: f64) -> crate::input::PointerSample {
        crate::input::PointerSample {
            pos,
            phase,
            device: crate::input::DeviceKind::Mouse,
            pressure: None,
            tilt: None,
            buttons: 0,
            button: egui::PointerButton::Primary,
            t,
        }
    }

    /// Firefox-like tabs: new documents open beside the current one, each
    /// tab keeps its own document and undo history, closing shows the
    /// neighbor, quitting stops at a tab with unsaved work.
    #[test]
    fn tabs_keep_documents_apart() {
        use crate::ui::dialogs::Modal;
        let ctx = egui::Context::default();
        let mut state = AppState::new(&ctx, Settings::default());
        let mut t = 1.0;
        let mut step = |state: &mut AppState| {
            t += 0.016;
            frame(&ctx, state, t);
            actions::apply_all(state, &ctx);
        };
        let nb = Action::NewNotebook { template: PaperTemplate::Lined, size: PageSizePreset::A4, landscape: false };
        actions::apply(&mut state, &ctx, nb.clone());
        assert_eq!(state.tabs.len(), 1, "the empty start tab is reused");
        actions::apply(&mut state, &ctx, Action::InsertPage { at: 1, template: PaperTemplate::Grid });
        assert!(state.is_dirty());
        step(&mut state);

        actions::apply(&mut state, &ctx, Action::NewBoard { template: PaperTemplate::Dots });
        assert_eq!((state.tabs.len(), state.tabs.active()), (2, 1));
        assert!(state.doc.as_ref().unwrap().board && state.view.board);
        step(&mut state);

        actions::apply(&mut state, &ctx, Action::SwitchTab(0));
        let doc = state.doc.as_ref().unwrap();
        assert!(!doc.board && !state.view.board && doc.pages.len() == 2);
        assert!(state.history.can_undo());
        step(&mut state);

        // Ctrl+T: an empty tab; a new document goes into it.
        actions::apply(&mut state, &ctx, Action::NewTab);
        assert_eq!((state.tabs.len(), state.tabs.active()), (3, 1));
        assert!(state.doc.is_none());
        step(&mut state);
        actions::apply(&mut state, &ctx, nb.clone());
        assert_eq!(state.tabs.len(), 3);
        step(&mut state);

        // Close it: the right neighbor (the board) shows.
        actions::apply(&mut state, &ctx, Action::CloseTab(1));
        assert_eq!((state.tabs.len(), state.tabs.active()), (2, 1));
        assert!(state.doc.as_ref().unwrap().board);

        // Quit: the dirty notebook in the other tab is shown and asked about.
        actions::apply(&mut state, &ctx, Action::Quit);
        assert_eq!(state.tabs.active(), 0);
        assert!(matches!(state.dialogs.modal, Modal::Unsaved(_)));
        assert!(!state.allow_close);
        let infos = crate::app::tabs::infos(&state);
        assert!(infos[0].dirty && !infos[1].dirty && infos[1].board);
        step(&mut state);
    }

    /// An endless board: drawing far left of / above the origin works, the
    /// file is one page around the drawing, and it opens as a board again.
    #[test]
    fn board_draws_anywhere_and_round_trips() {
        use crate::input::Phase;
        let ctx = egui::Context::default();
        let mut state = AppState::new(&ctx, Settings::default());
        actions::apply(&mut state, &ctx, Action::NewBoard { template: PaperTemplate::Grid });
        actions::apply(&mut state, &ctx, Action::SetTool(Tool::Pen));
        let mut t = 1.0;
        frame(&ctx, &mut state, t);
        state.view.pan(Vec2::new(3000.0, 2000.0)); // content moves right/down: we look at negative coords
        frame(&ctx, &mut state, t + 0.016);
        let c = state.view.canvas_rect.center();
        let mut samples = Vec::new();
        for i in 0..=20 {
            t += 0.01;
            samples.push(mouse(c + Vec2::new(i as f32 * 8.0, (i as f32 * 0.5).sin() * 30.0), if i == 0 { Phase::Down } else { Phase::Move }, t));
        }
        t += 0.01;
        samples.push(mouse(c + Vec2::new(160.0, 0.0), Phase::Up, t));
        frame_with(&ctx, &mut state, t, &PenFrame { samples, ..Default::default() });
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(doc.pages[0].annotations.len(), 1);
        let bb = doc.pages[0].annotations[0].bbox();
        assert!(bb.max.x < 0.0 && bb.max.y < 0.0, "drawn at negative page coords: {bb:?}");

        // Saved: one page around the drawing.
        let saved = doc.for_saving();
        let sbb = saved.pages[0].annotations[0].bbox();
        assert!((sbb.min.x - crate::model::BOARD_MARGIN).abs() < 0.01 && (sbb.min.y - crate::model::BOARD_MARGIN).abs() < 0.01);
        assert!((saved.pages[0].size() - (bb.size() + Vec2::splat(2.0 * crate::model::BOARD_MARGIN))).length() < 0.5);
        // ... while the board itself did not move.
        assert_eq!(state.doc.as_ref().unwrap().pages[0].annotations[0].bbox(), bb);

        let dir = std::env::temp_dir().join(format!("inkboard-board-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tahta.pdf");
        actions::apply(&mut state, &ctx, Action::SaveAs(path.clone()));
        assert!(!state.is_dirty(), "{}", state.status.text);
        actions::apply(&mut state, &ctx, Action::CloseDocument);
        actions::apply(&mut state, &ctx, Action::Open(path.clone()));
        let doc = state.doc.as_ref().expect("reopened");
        assert!(doc.board && state.view.board);
        assert_eq!(doc.pages[0].source.template(), Some(PaperTemplate::Grid));
        assert_eq!(doc.pages[0].annotations.len(), 1);
        frame(&ctx, &mut state, t + 1.0);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    /// Dark board (Excalidraw's dark mode): black ink is shown white; the
    /// PDF and PNG look like the screen, and the file opens dark again with
    /// the model's colors unchanged.
    #[test]
    fn dark_board_saves_as_shown() {
        use crate::model::{Annotation, Kind};
        use egui::Color32;
        let ctx = egui::Context::default();
        let mut state = AppState::new(&ctx, Settings::default());
        assert!(state.settings.board_dark, "boards start dark");
        actions::apply(&mut state, &ctx, Action::NewBoard { template: PaperTemplate::Dots });
        let doc = state.doc.as_mut().unwrap();
        assert!(doc.board_dark);
        let line = Annotation::new(Kind::Line { a: Pos2::new(-200.0, -50.0), b: Pos2::new(300.0, 120.0), start_arrow: false, end_arrow: false }, Color32::BLACK, 4.0, 1.0);
        doc.pages[0].annotations.push(line);
        doc.dirty = true;
        frame(&ctx, &mut state, 1.0);

        // Shown white on near-black; saved the same way.
        let saved = state.doc.as_ref().unwrap().for_saving();
        assert_eq!(saved.pages[0].annotations[0].color, Color32::WHITE);
        let png = crate::export::render_page(&saved, 0, 1.0).unwrap();
        let corner = png.pixel(1, 1).unwrap();
        assert_eq!((corner.red(), corner.green(), corner.blue()), (18, 18, 18));

        let dir = std::env::temp_dir().join(format!("inkboard-dark-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("koyu.pdf");
        actions::apply(&mut state, &ctx, Action::SaveAs(path.clone()));
        assert!(!state.is_dirty(), "{}", state.status.text);
        actions::apply(&mut state, &ctx, Action::CloseDocument);
        actions::apply(&mut state, &ctx, Action::Open(path.clone()));
        let doc = state.doc.as_ref().expect("reopened");
        assert!(doc.board && doc.board_dark);
        assert_eq!(doc.pages[0].annotations[0].color, Color32::BLACK, "model keeps the light color");

        // Toggle: light board, remembered for new boards.
        actions::apply(&mut state, &ctx, Action::ToggleNightPages);
        assert!(!state.doc.as_ref().unwrap().board_dark && !state.settings.board_dark && !state.settings.night_pages);
        frame(&ctx, &mut state, 2.0);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    /// Board works like Excalidraw: number keys pick tools, a drawn shape
    /// hands over to Select with the shape selected (unless locked with
    /// Q), the diamond is a closed rhombus, and the islands replace the
    /// toolbar.
    #[test]
    fn area_tool_measures_and_calibrates() {
        use crate::input::Phase;
        use crate::model::{Kind, Unit};
        let ctx = egui::Context::default();
        let mut settings = Settings::default();
        settings.measure.unit = Unit::Cm;
        let mut state = AppState::new(&ctx, settings);
        actions::apply(&mut state, &ctx, Action::NewBoard { template: PaperTemplate::Blank });
        let mut t = 1.0;
        for _ in 0..5 {
            t += 0.016;
            frame(&ctx, &mut state, t);
        }
        actions::apply(&mut state, &ctx, Action::SetTool(Tool::Area));
        // Lasso a circle of 100 px radius.
        let c = state.view.canvas_rect.center();
        let mut samples = Vec::new();
        for i in 0..=64 {
            t += 0.005;
            let a = i as f32 / 64.0 * std::f32::consts::TAU;
            samples.push(mouse(c + Vec2::new(a.cos(), a.sin()) * 100.0, if i == 0 { Phase::Down } else { Phase::Move }, t));
        }
        samples.push(mouse(c + Vec2::new(100.0, 0.0), Phase::Up, t + 0.005));
        t += 0.01;
        frame_with(&ctx, &mut state, t, &PenFrame { samples, ..Default::default() });
        actions::apply_all(&mut state, &ctx);
        let zoom = state.view.zoom;
        let doc = state.doc.as_ref().unwrap();
        let ann = doc.pages[0].annotations.last().expect("area");
        let Kind::Area { points, unit, .. } = &ann.kind else { panic!("area expected: {:?}", ann.kind_name()) };
        assert_eq!(*unit, Unit::Cm);
        let r = 100.0 / zoom;
        let area = crate::model::polygon_area(points);
        let circle = std::f32::consts::PI * r * r;
        assert!((area / circle - 1.0).abs() < 0.03, "area {area} vs {circle}");
        let before = ann.measured_label().unwrap();

        // Calibrate to 1:2: every length doubles, every area quadruples.
        actions::apply(&mut state, &ctx, Action::SetMeasureScale(2.0));
        let doc = state.doc.as_ref().unwrap();
        assert!((doc.measure.ratio() - 2.0).abs() < 1e-4);
        let Kind::Area { units_per_point, .. } = &doc.pages[0].annotations.last().unwrap().kind else { unreachable!() };
        assert!((units_per_point / Unit::Cm.default_units_per_point() - 2.0).abs() < 1e-4);
        let m = crate::canvas::tools::measure_config(doc, &state.settings);
        assert!((m.units_per_point - 2.0 * Unit::Cm.default_units_per_point()).abs() < 1e-6);
        actions::apply(&mut state, &ctx, Action::Undo);
        let doc = state.doc.as_ref().unwrap();
        assert_eq!(doc.pages[0].annotations.last().unwrap().measured_label().unwrap(), before);
        assert!((doc.measure.ratio() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn board_works_like_excalidraw() {
        use crate::input::Phase;
        use crate::model::Kind;
        let ctx = egui::Context::default();
        let mut state = AppState::new(&ctx, Settings::default());
        actions::apply(&mut state, &ctx, Action::NewBoard { template: PaperTemplate::Dots });
        let mut t = 1.0;
        for _ in 0..5 {
            t += 0.016;
            frame(&ctx, &mut state, t);
        }
        let key = |state: &mut AppState, t: f64, k: egui::Key| {
            let ev = vec![
                egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() },
                egui::Event::Key { key: k, physical_key: None, pressed: false, repeat: false, modifiers: Default::default() },
            ];
            frame_events(&ctx, state, t, ev);
            crate::shortcuts::handle(&ctx, state);
            actions::apply_all(state, &ctx);
        };
        for (k, tool) in [(egui::Key::Num3, Tool::Diamond), (egui::Key::Num7, Tool::Pen), (egui::Key::H, Tool::Hand), (egui::Key::Num1, Tool::Select)] {
            t += 0.016;
            key(&mut state, t, k);
            assert_eq!(state.tools.tool, tool, "{k:?}");
        }
        // Draw a diamond: then Select, with the diamond selected.
        t += 0.016;
        key(&mut state, t, egui::Key::Num3);
        let c = state.view.canvas_rect.center();
        let draw = |state: &mut AppState, t: &mut f64| {
            let mut samples = Vec::new();
            for i in 0..=10 {
                *t += 0.01;
                samples.push(mouse(c + Vec2::splat(i as f32 * 12.0), if i == 0 { Phase::Down } else { Phase::Move }, *t));
            }
            *t += 0.01;
            samples.push(mouse(c + Vec2::splat(120.0), Phase::Up, *t));
            frame_with(&ctx, state, *t, &PenFrame { samples, ..Default::default() });
            actions::apply_all(state, &ctx);
        };
        draw(&mut state, &mut t);
        let doc = state.doc.as_ref().unwrap();
        let last = doc.pages[0].annotations.last().unwrap();
        assert!(matches!(&last.kind, Kind::Polygon { points, closed: true } if points.len() == 4));
        assert_eq!(state.tools.tool, Tool::Select);
        assert_eq!(state.selection.ids, vec![last.id]);

        // Locked: the tool stays.
        t += 0.016;
        key(&mut state, t, egui::Key::Q);
        assert!(state.tools.lock);
        key(&mut state, t + 0.016, egui::Key::Num2);
        t += 0.032;
        draw(&mut state, &mut t);
        assert_eq!(state.tools.tool, Tool::Rect);
        assert_eq!(state.doc.as_ref().unwrap().pages[0].annotations.len(), 2);
        // The islands are there and the canvas fills the window.
        for _ in 0..3 {
            t += 0.016;
            frame(&ctx, &mut state, t);
        }
        assert!(ctx.memory(|m| m.area_rect(egui::Id::unique("board-tools")).is_some()));
    }

    /// Page list: a drag scrolls it (mouse too) without reordering or
    /// opening a page; press-and-hold then drag reorders.
    #[test]
    fn page_list_drag_scrolls_and_long_press_reorders() {
        use egui::{Event, Modifiers, PointerButton};
        let ctx = egui::Context::default();
        let mut state = AppState::new(&ctx, Settings::default());
        let new = Action::NewNotebook { template: PaperTemplate::Blank, size: PageSizePreset::A4, landscape: false };
        actions::apply(&mut state, &ctx, Action::Force(Box::new(new)));
        for _ in 0..9 {
            actions::apply(&mut state, &ctx, Action::InsertPage { at: 0, template: PaperTemplate::Grid });
        }
        let mut t = 1.0;
        let mut step = |state: &mut AppState, events: Vec<Event>| {
            t += 0.016;
            frame_events(&ctx, state, t, events);
        };
        for _ in 0..4 {
            step(&mut state, Vec::new());
        }
        state.actions.clear();
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let click = |state: &mut AppState, step: &mut dyn FnMut(&mut AppState, Vec<Event>), pos: Pos2| {
            step(state, vec![Event::PointerMoved(pos)]);
            step(state, vec![button(pos, true)]);
            step(state, vec![button(pos, false)]);
            step(state, Vec::new());
            let go = state.actions.iter().find_map(|a| if let Action::GoToPage(i) = a { Some(*i) } else { None });
            state.actions.clear();
            go
        };
        let at = Pos2::new(90.0, 200.0);
        assert_eq!(click(&mut state, &mut step, at), Some(0));

        // Drag up by 500 points: scrolls, nothing else.
        step(&mut state, vec![Event::PointerMoved(Pos2::new(90.0, 650.0))]);
        step(&mut state, vec![button(Pos2::new(90.0, 650.0), true)]);
        for k in 1..=25 {
            step(&mut state, vec![Event::PointerMoved(Pos2::new(90.0, 650.0 - 20.0 * k as f32))]);
        }
        step(&mut state, vec![button(Pos2::new(90.0, 150.0), false)]);
        for _ in 0..30 {
            step(&mut state, Vec::new());
        }
        assert!(state.actions.is_empty(), "{:?}", state.actions);
        let page = click(&mut state, &mut step, at).expect("a page under the pointer");
        assert!(page >= 2, "list did not scroll: page {page}");

        // Press, hold, drag down two thumbnails: a move.
        let start = at;
        step(&mut state, vec![button(start, true)]);
        for _ in 0..30 {
            step(&mut state, Vec::new());
        }
        for k in 1..=30 {
            step(&mut state, vec![Event::PointerMoved(start + Vec2::new(0.0, 20.0 * k as f32))]);
        }
        step(&mut state, vec![button(start + Vec2::new(0.0, 600.0), false)]);
        step(&mut state, Vec::new());
        let moved = state.actions.iter().find_map(|a| if let Action::MovePage { from, to } = a { Some((*from, *to)) } else { None });
        let (from, to) = moved.unwrap_or_else(|| panic!("no move: {:?}", state.actions));
        assert!(from + 1 >= page && from <= page + 1, "{from} vs {page}");
        assert!(to > from, "{from} -> {to}");
    }

    /// A selection is resized by its corner handle (keeping the aspect
    /// ratio) and rotated by the knob above it; undo brings it back.
    #[test]
    fn selection_resizes_and_rotates() {
        use crate::input::Phase;
        let ctx = egui::Context::default();
        let mut state = AppState::new(&ctx, Settings::default());
        let new = Action::NewNotebook { template: PaperTemplate::Blank, size: PageSizePreset::A4, landscape: false };
        actions::apply(&mut state, &ctx, Action::Force(Box::new(new)));
        // A 100 x 40 stroke ("handwriting") in the middle of the page.
        let pts: Vec<InkPoint> = (0..=40)
            .map(|i| InkPoint::new(Pos2::new(200.0 + i as f32 * 2.5, 300.0 + (i as f32 * 0.7).sin() * 20.0 + 20.0), 0.5))
            .collect();
        let ann = Annotation::new(Kind::Ink { points: pts, highlighter: false }, egui::Color32::BLACK, 2.0, 1.0);
        let id = ann.id;
        state.doc.as_mut().unwrap().pages[0].annotations.push(ann);
        actions::apply(&mut state, &ctx, Action::SetTool(Tool::Select));
        state.selection.set(0, vec![id]);
        let mut t = 1.0;
        // Let the view settle (fit animation) before aiming at handles.
        for _ in 0..40 {
            t += 0.05;
            frame(&ctx, &mut state, t);
        }
        let bbox = |state: &AppState| state.doc.as_ref().unwrap().pages[0].annotations[0].bbox();
        let before = bbox(&state);
        let drag = |state: &mut AppState, t: &mut f64, from: Pos2, to: Pos2| {
            let n = 10;
            for k in 0..=n {
                *t += 0.016;
                let pos = from + (to - from) * (k as f32 / n as f32);
                let phase = if k == 0 { Phase::Down } else { Phase::Move };
                frame_with(&ctx, state, *t, &PenFrame { samples: vec![mouse(pos, phase, *t)], in_contact: true, ..Default::default() });
            }
            *t += 0.016;
            frame_with(&ctx, state, *t, &PenFrame { samples: vec![mouse(to, Phase::Up, *t)], ..Default::default() });
        };

        // Bottom-right handle, dragged right by half the width on screen.
        let xf = state.view.xform(0);
        let frame_rect = xf.rect_to_screen(before).expand(4.0);
        let br = frame_rect.right_bottom();
        drag(&mut state, &mut t, br, br + Vec2::new(xf.zoom * before.width() * 0.5, 0.0));
        let scaled = bbox(&state);
        // (bboxes include the stroke width, which scales too)
        assert!((scaled.width() / before.width() - 1.5).abs() < 0.06, "{before:?} -> {scaled:?}");
        assert!((scaled.height() / before.height() - 1.5).abs() < 0.06, "aspect kept: {before:?} -> {scaled:?}");
        assert!((scaled.min - before.min).length() < 1.5, "top-left stays: {before:?} -> {scaled:?}");

        // Rotate 90°: drag the knob from above the center to its right.
        let frame_rect = state.view.xform(0).rect_to_screen(scaled).expand(4.0);
        let knob = crate::canvas::paint::rotate_knob(frame_rect);
        let center = frame_rect.center();
        let radius = center.distance(knob);
        drag(&mut state, &mut t, knob, center + Vec2::new(radius, 1.0));
        let rotated = bbox(&state);
        assert!((rotated.width() - scaled.height()).abs() < 2.0 && (rotated.height() - scaled.width()).abs() < 2.0, "{scaled:?} -> {rotated:?}");
        assert!((rotated.center() - scaled.center()).length() < 1.0);

        // Two undo steps restore the original.
        actions::apply(&mut state, &ctx, Action::Undo);
        actions::apply(&mut state, &ctx, Action::Undo);
        let back = bbox(&state);
        assert!((back.min - before.min).length() < 0.01 && (back.max - before.max).length() < 0.01, "{before:?} vs {back:?}");
    }

    #[test]
    fn rotating_rects_and_ellipses_makes_polygons() {
        let mut a = Annotation::new(Kind::Rect { rect: Rect::from_min_size(Pos2::ZERO, Vec2::new(20.0, 10.0)) }, egui::Color32::BLACK, 1.0, 1.0);
        let before = a.bbox();
        a.rotate(Pos2::new(10.0, 5.0), std::f32::consts::FRAC_PI_2);
        let Kind::Polygon { points, closed: true } = &a.kind else { panic!("{:?}", a.kind) };
        assert_eq!(points.len(), 4);
        let bb = a.bbox();
        assert!((bb.width() - before.height()).abs() < 0.01 && (bb.height() - before.width()).abs() < 0.01, "{before:?} -> {bb:?}");
        let mut e = Annotation::new(Kind::Ellipse { rect: Rect::from_min_size(Pos2::ZERO, Vec2::new(20.0, 10.0)) }, egui::Color32::BLACK, 1.0, 1.0);
        e.rotate(Pos2::new(10.0, 5.0), 0.3);
        assert!(matches!(e.kind, Kind::Polygon { closed: true, .. }));
    }

    /// Ctrl + right drag resizes the pen like Photoshop: right is wider,
    /// left thinner; nothing is drawn and no menu opens.
    #[test]
    fn ctrl_right_drag_resizes_the_brush() {
        use egui::{Event, Modifiers, PointerButton};
        let ctx = egui::Context::default();
        let mut state = AppState::new(&ctx, Settings::default());
        let new = Action::NewNotebook { template: PaperTemplate::Blank, size: PageSizePreset::A4, landscape: false };
        actions::apply(&mut state, &ctx, Action::Force(Box::new(new)));
        actions::apply(&mut state, &ctx, Action::SetTool(Tool::Pen));
        let start = state.settings.pen.width;
        let mut t = 1.0;
        let mut step = |state: &mut AppState, events: Vec<Event>| {
            t += 0.016;
            frame_real(&ctx, state, t, events);
            actions::apply_all(state, &ctx);
        };
        step(&mut state, Vec::new());
        let c = state.view.page_rect(0).center();
        let right = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::COMMAND };
        MODS.with(|m| m.set(Modifiers::COMMAND));
        step(&mut state, vec![Event::PointerMoved(c)]);
        step(&mut state, vec![right(c, true)]);
        for k in 1..=14 {
            step(&mut state, vec![Event::PointerMoved(c + Vec2::new(10.0 * k as f32, 3.0))]);
        }
        let wider = state.settings.pen.width;
        for k in (0..14).rev() {
            step(&mut state, vec![Event::PointerMoved(c + Vec2::new(10.0 * k as f32 - 140.0, 0.0))]);
        }
        step(&mut state, vec![right(c - Vec2::new(140.0, 0.0), false)]);
        MODS.with(|m| m.set(Modifiers::NONE));
        step(&mut state, Vec::new());
        let thinner = state.settings.pen.width;
        assert!((wider / start - std::f32::consts::E).abs() < 0.05, "{start} -> {wider}");
        assert!((thinner * std::f32::consts::E / start - 1.0).abs() < 0.05, "{start} -> {thinner}");
        assert!(!state.quick_menu.is_open());
        assert!(state.doc.as_ref().unwrap().pages[0].annotations.is_empty());
        // A plain right click still opens the menu.
        step(&mut state, vec![Event::PointerButton { pos: c, button: PointerButton::Secondary, pressed: true, modifiers: Modifiers::NONE }]);
        step(&mut state, vec![Event::PointerButton { pos: c, button: PointerButton::Secondary, pressed: false, modifiers: Modifiers::NONE }]);
        assert!(state.quick_menu.is_open());
    }

    /// The lower side button ("right click" on XP-Pen pens) opens the quick
    /// menu: pressed while hovering, and held as the tip touches. It never
    /// draws or erases.
    #[test]
    fn pen_side_button_opens_the_quick_menu() {
        use crate::input::{DeviceKind, Phase, PointerSample, BTN_LOWER};
        let ctx = egui::Context::default();
        let mut state = AppState::new(&ctx, Settings::default());
        let new = Action::NewNotebook { template: PaperTemplate::Blank, size: PageSizePreset::A4, landscape: false };
        actions::apply(&mut state, &ctx, Action::Force(Box::new(new)));
        let mut t = 1.0;
        frame(&ctx, &mut state, t);
        let c = state.view.page_rect(0).center();
        let pen = |pos: Pos2, phase, buttons, t| PointerSample {
            pos,
            phase,
            device: DeviceKind::Pen,
            pressure: if phase == Phase::Hover { None } else { Some(0.5) },
            tilt: None,
            buttons,
            button: egui::PointerButton::Primary,
            t,
        };
        let run = |state: &mut AppState, samples: Vec<PointerSample>, t: &mut f64| {
            *t += 0.016;
            let f = PenFrame { samples, pen_in_range: true, ..Default::default() };
            frame_with(&ctx, state, *t, &f);
            actions::apply_all(state, &ctx);
            *t += 0.016;
            frame_with(&ctx, state, *t, &PenFrame { pen_in_range: true, ..Default::default() });
            actions::apply_all(state, &ctx);
        };
        // Tip down with the button held.
        run(&mut state, vec![pen(c, Phase::Down, BTN_LOWER, t), pen(c + Vec2::new(30.0, 0.0), Phase::Move, BTN_LOWER, t)], &mut t);
        assert!(state.quick_menu.is_open());
        run(&mut state, vec![pen(c + Vec2::new(30.0, 0.0), Phase::Up, BTN_LOWER, t)], &mut t);
        assert!(state.doc.as_ref().unwrap().pages[0].annotations.is_empty());
        state.quick_menu.close();
        // Pressed while hovering.
        run(&mut state, vec![pen(c, Phase::Hover, 0, t)], &mut t);
        run(&mut state, vec![pen(c, Phase::Hover, BTN_LOWER, t)], &mut t);
        assert!(state.quick_menu.is_open());
        assert!(state.doc.as_ref().unwrap().pages[0].annotations.is_empty());
    }

    /// Smart ink with a plain mouse: draw a circle, hold still, release.
    fn mouse_circle(mode: crate::settings::SmartInkMode) -> (Vec<Kind>, f32) {
        use crate::input::Phase;
        let ctx = egui::Context::default();
        let mut settings = Settings::default();
        settings.smart_ink = mode;
        let mut state = AppState::new(&ctx, settings);
        let new = Action::NewNotebook { template: PaperTemplate::Blank, size: PageSizePreset::A4, landscape: false };
        actions::apply(&mut state, &ctx, Action::Force(Box::new(new)));
        actions::apply(&mut state, &ctx, Action::SetTool(Tool::Pen));
        let mut t = 1.0;
        frame(&ctx, &mut state, t);
        frame(&ctx, &mut state, t + 0.016);
        let c = state.view.page_rect(0).center();
        let n = 48;
        let mut samples = Vec::new();
        for i in 0..=n {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            let pos = c + Vec2::new(a.cos(), a.sin()) * 90.0;
            t += 0.012;
            samples.push(mouse(pos, if i == 0 { Phase::Down } else { Phase::Move }, t));
            if samples.len() == 4 {
                let pen = PenFrame { samples: std::mem::take(&mut samples), in_contact: true, ..Default::default() };
                frame_with(&ctx, &mut state, t, &pen);
            }
        }
        let last = c + Vec2::new(90.0, 0.0);
        let pen = PenFrame { samples, in_contact: true, ..Default::default() };
        frame_with(&ctx, &mut state, t, &pen);
        // Hold still: a mouse sends nothing while it does not move.
        for _ in 0..60 {
            t += 0.016;
            let pen = PenFrame { in_contact: true, ..Default::default() };
            frame_with(&ctx, &mut state, t, &pen);
        }
        t += 0.016;
        let pen = PenFrame { samples: vec![mouse(last, Phase::Up, t)], ..Default::default() };
        frame_with(&ctx, &mut state, t, &pen);
        let kinds = state.doc.as_ref().unwrap().pages[0].annotations.iter().map(|a| a.kind.clone()).collect();
        (kinds, state.view.zoom)
    }

    /// The whole path of the real app: egui mouse events -> input layer ->
    /// canvas -> smart ink, holding the button still at the end.
    #[test]
    fn smart_ink_with_real_mouse_events() {
        use crate::settings::SmartInkMode;
        use egui::{Event, Modifiers, PointerButton};
        for mode in [SmartInkMode::Hold, SmartInkMode::OnRelease] {
            let ctx = egui::Context::default();
            let mut settings = Settings::default();
            settings.smart_ink = mode;
            let mut state = AppState::new(&ctx, settings);
            let new = Action::NewNotebook { template: PaperTemplate::Blank, size: PageSizePreset::A4, landscape: false };
            actions::apply(&mut state, &ctx, Action::Force(Box::new(new)));
            actions::apply(&mut state, &ctx, Action::SetTool(Tool::Pen));
            let mut t = 1.0;
            for _ in 0..3 {
                t += 0.016;
                frame_real(&ctx, &mut state, t, Vec::new());
            }
            let c = state.view.page_rect(0).center();
            let at = |turns: f32| c + Vec2::angled(turns * std::f32::consts::TAU) * 90.0;
            let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            t += 0.016;
            frame_real(&ctx, &mut state, t, vec![Event::PointerMoved(at(0.0))]);
            t += 0.016;
            frame_real(&ctx, &mut state, t, vec![button(at(0.0), true)]);
            for i in 1..=50 {
                t += 0.016;
                frame_real(&ctx, &mut state, t, vec![Event::PointerMoved(at(i as f32 / 48.0))]);
            }
            // A hand on a mouse is never perfectly still: a few pixels of drift.
            let rest = at(50.0 / 48.0);
            let jitter = [(0.0, 0.0), (2.0, 1.0), (4.0, -1.0), (5.0, 2.0), (3.0, 4.0), (6.0, 3.0), (4.0, 5.0)];
            for i in 0..70 {
                t += 0.016;
                let (dx, dy) = jitter[i % jitter.len()];
                let events = if i % 3 == 0 { vec![Event::PointerMoved(rest + Vec2::new(dx, dy))] } else { Vec::new() };
                frame_real(&ctx, &mut state, t, events);
            }
            t += 0.016;
            frame_real(&ctx, &mut state, t, vec![button(rest, false)]);
            t += 0.016;
            frame_real(&ctx, &mut state, t, Vec::new());
            let kinds: Vec<Kind> = state.doc.as_ref().unwrap().pages[0].annotations.iter().map(|a| a.kind.clone()).collect();
            assert_round(&kinds, state.view.zoom);
        }
    }

    /// The recognized circle keeps its size and stays round (180 screen px
    /// wide at the test zoom).
    fn assert_round(kinds: &[Kind], zoom: f32) {
        assert_eq!(kinds.len(), 1, "{kinds:?}");
        let Kind::Ellipse { rect } = kinds[0] else { panic!("{:?}", kinds[0]) };
        let (w, h) = (rect.width() * zoom, rect.height() * zoom);
        assert!((w / h - 1.0).abs() < 0.08, "{w} x {h}");
        assert!((w - 180.0).abs() < 12.0, "{w} x {h}");
    }

    #[test]
    fn smart_ink_hold_works_with_a_mouse() {
        let (kinds, zoom) = mouse_circle(crate::settings::SmartInkMode::Hold);
        assert_round(&kinds, zoom);
    }

    #[test]
    fn smart_ink_on_release_works_with_a_mouse() {
        let (kinds, zoom) = mouse_circle(crate::settings::SmartInkMode::OnRelease);
        assert_round(&kinds, zoom);
    }
}
