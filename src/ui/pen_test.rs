// SPDX-License-Identifier: GPL-3.0-or-later
//! Pen test window: "is my XP-Pen working?".
//!
//! Shows, live:
//! * input backend, detected devices and the router's warning (native
//!   Wayland, no pressure because "Windows Ink" is off, ...);
//! * in range / touching and the device (pen tip, eraser end, mouse,
//!   touch);
//! * pressure: raw value, the value after the user's curve, a bar and a
//!   scrolling 3-second graph of both;
//! * tilt as a small compass, the two stylus buttons (lit while held) and
//!   the measured report rate (Star G960S Plus: up to 220 reports/s per
//!   the maker);
//! * a scribble pad drawn with the real stroke engine (pressure width,
//!   current pen color and width), cleared with a button;
//! * a hint when the pen touches but pressure stays at 1.0 (the driver
//!   reports it as a mouse).

use std::collections::VecDeque;

use egui::{Align2, Color32, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};

use crate::app::AppState;
use crate::icons;
use crate::ink::{stroke_mesh, OutlineOptions};
use crate::input::{DeviceKind, PenFrame, Phase, BTN_LOWER, BTN_UPPER};
use crate::model::InkPoint;
use crate::pressure::PressureSettings;
use crate::ui::theme;
use crate::i18n::{tr, trf};

/// Seconds of pressure history in the graph.
const GRAPH_SECONDS: f64 = 3.0;
const PAD_HEIGHT: f32 = 170.0;

#[derive(Default)]
pub struct PenTestWindow {
    pub open: bool,
    /// (time, raw, shaped) of recent samples in contact.
    history: VecDeque<(f64, f32, f32)>,
    /// Finished scribbles and the one in progress, in pad coordinates.
    strokes: Vec<Vec<InkPoint>>,
    drawing: bool,
    /// Pen contacts seen, and those whose pressure was always 1.0.
    contacts: u32,
    full_pressure_contacts: u32,
    pen_contact: bool,
    contact_below_one: bool,
    /// Pad rect of the previous frame (samples arrive before layout).
    pad: Option<Rect>,
    device: Option<DeviceKind>,
}

pub fn show(ctx: &egui::Context, state: &mut AppState, frame: &PenFrame) {
    if !state.pen_test.open {
        return;
    }
    track(&mut state.pen_test, frame, &state.settings.pressure, state.time);
    let mut open = true;
    egui::Window::new(tr("Kalem testi"))
        // A fixed id: the title changes with the language.
        .id(egui::Id::unique("pen-test-window"))
        .open(&mut open)
        .resizable(true)
        .collapsible(false)
        .default_width(460.0)
        .show(ctx, |ui| {
            let pen = state.pen.clone();
            let pt = &mut state.pen_test;
            let p = theme::palette(ui.visuals().dark_mode);
            ui.horizontal(|ui| {
                ui.label(icons::rich(icons::TABLET, 16.0));
                ui.strong(tr(&pen.backend));
            });
            if pen.devices.is_empty() {
                ui.label(egui::RichText::new(tr("Kalem aygıtı listesi yok (kalemi tablete yaklaştırın).")).color(p.text_weak));
            }
            for d in &pen.devices {
                ui.label(format!("• {d}"));
            }
            if let Some(w) = &pen.warning {
                ui.colored_label(p.warning, format!("{}  {w}", icons::WARNING));
            }
            if pt.contacts >= 3 && pt.full_pressure_contacts == pt.contacts {
                ui.colored_label(
                    p.warning,
                    trf("{}  Basınç hep en yüksek: sürücü kalemi fare gibi gönderiyor olabilir.", &[&icons::WARNING]),
                );
            }
            ui.separator();

            let raw = pen.last_pressure.unwrap_or(0.0);
            let shaped = state.settings.pressure.map(raw);
            egui::Grid::new("pen-test-grid").num_columns(2).spacing([18.0, 6.0]).show(ui, |ui| {
                ui.label(tr("Durum"));
                let status = if frame.in_contact {
                    tr("temas ediyor")
                } else if frame.pen_in_range || pen.in_range {
                    tr("menzilde (havada)")
                } else {
                    tr("menzil dışında")
                };
                ui.label(status);
                ui.end_row();

                ui.label(tr("Aygıt"));
                ui.label(pt.device.unwrap_or(pen.last_device).label());
                ui.end_row();

                ui.label(tr("Basınç"));
                ui.horizontal(|ui| {
                    ui.add(egui::ProgressBar::new(raw.clamp(0.0, 1.0)).desired_width(180.0).text(format!("{raw:.3}")));
                    ui.label(egui::RichText::new(trf("eğri sonrası {}", &[&format!("{:.2}", shaped)])).color(p.text_weak));
                });
                ui.end_row();

                ui.label(tr("Eğim"));
                ui.horizontal(|ui| {
                    tilt_compass(ui, pen.last_tilt);
                    match pen.last_tilt {
                        Some(t) => ui.label(format!("X {:+.0}°  Y {:+.0}°", t.x, t.y)),
                        None => ui.label(egui::RichText::new(tr("bildirilmiyor")).color(p.text_weak)),
                    };
                });
                ui.end_row();

                ui.label(tr("Düğmeler"));
                ui.horizontal(|ui| {
                    let buttons = frame.buttons | pen.buttons;
                    button_light(ui, tr("Alt"), buttons & BTN_LOWER != 0);
                    button_light(ui, tr("Üst"), buttons & BTN_UPPER != 0);
                });
                ui.end_row();

                ui.label(tr("Rapor hızı"));
                ui.label(format!("{:.0} Hz", pen.report_rate_hz))
                    .on_hover_text(tr("Kalem hareket ederken ölçülür. Star G960S Plus: üreticiye göre en çok 220 rapor/sn."));
                ui.end_row();
            });

            ui.add_space(4.0);
            pressure_graph(ui, &pt.history, state.time);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(tr("Deneme alanı"));
                if ui.small_button(tr("Temizle")).clicked() {
                    pt.strokes.clear();
                    pt.drawing = false;
                }
            });
            let width = ui.available_width().max(200.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, PAD_HEIGHT), Sense::click_and_drag());
            pt.pad = Some(rect);
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 6.0, Color32::WHITE);
            painter.rect_stroke(rect, 6.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
            if pt.strokes.is_empty() {
                painter.text(rect.center(), Align2::CENTER_CENTER, tr("Kalemle buraya yazın"), egui::FontId::proportional(14.0), Color32::from_gray(160));
            }
            let style = state.settings.pen;
            let opts_pressure = state.settings.pressure_enabled;
            let feather = 1.0 / ui.ctx().pixels_per_point();
            for stroke in &pt.strokes {
                let opts = OutlineOptions::new(style.width * 1.5, opts_pressure);
                let mut mesh = stroke_mesh(stroke, &opts, style.color, feather);
                mesh.translate(rect.min.to_vec2());
                painter.add(Shape::mesh(mesh));
            }
        });
    state.pen_test.open = open;
}

/// Feed the frame's samples into the graph history and the scribble pad.
fn track(pt: &mut PenTestWindow, frame: &PenFrame, curve: &PressureSettings, now: f64) {
    for s in &frame.samples {
        if s.phase != Phase::Hover {
            pt.device = Some(s.device);
        }
        let in_pad = pt.pad.is_some_and(|r| r.contains(s.pos));
        match s.phase {
            Phase::Down if s.button == egui::PointerButton::Primary => {
                pt.pen_contact = s.device == DeviceKind::Pen;
                pt.contact_below_one = false;
                if pt.pen_contact {
                    pt.contacts += 1;
                }
                if in_pad {
                    pt.strokes.push(Vec::new());
                    pt.drawing = true;
                }
            }
            Phase::Up | Phase::Cancel if pt.pen_contact => {
                pt.pen_contact = false;
                if !pt.contact_below_one {
                    pt.full_pressure_contacts += 1;
                }
            }
            _ => {}
        }
        if matches!(s.phase, Phase::Down | Phase::Move | Phase::Up) {
            if let Some(raw) = s.pressure {
                if raw < 0.999 {
                    pt.contact_below_one = true;
                }
                pt.history.push_back((s.t, raw, curve.map(raw)));
            }
            if pt.drawing {
                if let (Some(stroke), Some(pad)) = (pt.strokes.last_mut(), pt.pad) {
                    let pressure = s.pressure.map(|r| curve.map(r)).unwrap_or(1.0);
                    stroke.push(InkPoint::new(s.pos - pad.min.to_vec2(), pressure));
                }
            }
        }
        if matches!(s.phase, Phase::Up | Phase::Cancel) {
            pt.drawing = false;
        }
    }
    while pt.history.front().is_some_and(|(t, _, _)| now - t > GRAPH_SECONDS) {
        pt.history.pop_front();
    }
    if pt.strokes.len() > 200 {
        pt.strokes.remove(0);
    }
}

fn pressure_graph(ui: &mut Ui, history: &VecDeque<(f64, f32, f32)>, now: f64) {
    let width = ui.available_width().max(200.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 70.0), Sense::hover());
    let p = theme::palette(ui.visuals().dark_mode);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, p.panel_alt);
    let to_screen = |t: f64, v: f32| {
        let x = rect.right() - ((now - t) / GRAPH_SECONDS) as f32 * rect.width();
        Pos2::new(x, rect.bottom() - 3.0 - v.clamp(0.0, 1.0) * (rect.height() - 6.0))
    };
    let mut raw_line = Vec::new();
    let mut shaped_line = Vec::new();
    let mut last_t = None;
    let flush = |raw: &mut Vec<Pos2>, shaped: &mut Vec<Pos2>| {
        if raw.len() >= 2 {
            painter.add(Shape::line(std::mem::take(raw), Stroke::new(1.0, p.text_weak)));
            painter.add(Shape::line(std::mem::take(shaped), Stroke::new(2.0, p.accent)));
        }
        raw.clear();
        shaped.clear();
    };
    for &(t, raw, shaped) in history {
        // A gap of more than 0.1 s separates two contacts.
        if last_t.is_some_and(|lt: f64| t - lt > 0.1) {
            flush(&mut raw_line, &mut shaped_line);
        }
        raw_line.push(to_screen(t, raw));
        shaped_line.push(to_screen(t, shaped));
        last_t = Some(t);
    }
    flush(&mut raw_line, &mut shaped_line);
    let small = egui::FontId::proportional(10.0);
    painter.text(rect.left_top() + Vec2::new(4.0, 2.0), Align2::LEFT_TOP, tr("basınç (ince: ham, kalın: eğri sonrası)"), small, p.text_weak);
}

fn tilt_compass(ui: &mut Ui, tilt: Option<Vec2>) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
    let p = theme::palette(ui.visuals().dark_mode);
    let painter = ui.painter_at(rect);
    let c = rect.center();
    let r = 15.0;
    painter.circle_stroke(c, r, Stroke::new(1.0, p.border));
    painter.circle_filled(c, 1.5, p.text_weak);
    if let Some(t) = tilt {
        // 60° (the tablet's limit) reaches the rim.
        let v = Vec2::new(t.x, t.y) / 60.0 * r;
        let v = if v.length() > r { v.normalized() * r } else { v };
        painter.line_segment([c, c + v], Stroke::new(2.0, p.accent));
        painter.circle_filled(c + v, 3.0, p.accent);
    }
}

fn button_light(ui: &mut Ui, label: &str, on: bool) {
    let p = theme::palette(ui.visuals().dark_mode);
    let (fill, text) = if on { (p.accent, p.on_accent) } else { (p.panel_alt, p.text_weak) };
    let galley = ui.painter().layout_no_wrap(label.to_owned(), egui::FontId::proportional(13.0), text);
    let (rect, _) = ui.allocate_exact_size(galley.size() + Vec2::new(18.0, 8.0), Sense::hover());
    ui.painter().rect_filled(rect, 10.0, fill);
    ui.painter().galley(rect.center() - galley.size() * 0.5, galley, text);
}
