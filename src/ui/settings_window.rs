// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings window (Ctrl+,).
//!
//! A resizable window: the category list on the left, the page (title and
//! a scrolling form) on the right. Every change applies immediately and is
//! marked with `AppState::settings_changed()` (saved debounced). Esc closes
//! it. Categories:
//!
//! * **Kalem ve tablet**: pressure on/off; curve preset (Yumuşak, Normal,
//!   Sert, Doğrusal, Özel) with a live plot - for `Custom` the two inner
//!   control points are draggable - and a marker at the pen's current
//!   pressure; minimum threshold and saturation; a stroke strip showing the
//!   width response; tilt; smoothing; brush cursor; palm rejection; drawing
//!   with mouse / touch; stylus buttons; "Kalem testini aç"; XP-Pen tips
//!   for the running platform.
//! * **Akıllı mürekkep**: mode (with what each one does), hold time,
//!   straighten highlighter, and a try-out pad that recognizes what is
//!   drawn in it with the pen or the mouse.
//! * **Renkler ve kalınlık**: editable pen / highlighter palettes, width
//!   presets, text size and color, measuring unit.
//! * **Görünüm**: language, theme, UI scale, left-handed mode, night pages,
//!   panels.
//! * **Silgi**: mode and size.
//! * **Defter**: default template, page size, orientation.
//! * **Kaydetme ve kurtarma**: crash recovery, interval, saving the file
//!   itself; where settings and recovery copies are stored.
//! * **Kısayollar**: read-only list from `shortcuts::cheatsheet`.
//! * "Varsayılanlara dön" (asks for confirmation; keeps the language, recent
//!   files and folders).

use egui::{Color32, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};

use crate::app::AppState;
use crate::eraser::EraserMode;
use crate::i18n::{tr, trf, Lang};
use crate::icons;
use crate::model::{InkPoint, Kind, PageSizePreset, Unit};
use crate::pressure::{CurvePreset, PressureSettings};
use crate::settings::{ButtonAction, Settings, SmartInkMode, ThemeMode};
use crate::shapes::{self, HoldDetector, HoldEvent};
use crate::ui::theme;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Pen,
    SmartInk,
    Colors,
    Appearance,
    Eraser,
    Notebook,
    Saving,
    Shortcuts,
}

impl Page {
    const ALL: [Page; 8] = [
        Page::Pen,
        Page::SmartInk,
        Page::Colors,
        Page::Appearance,
        Page::Eraser,
        Page::Notebook,
        Page::Saving,
        Page::Shortcuts,
    ];

    fn label(self) -> &'static str {
        match self {
            Page::Pen => tr("Kalem ve tablet"),
            Page::SmartInk => tr("Akıllı mürekkep"),
            Page::Colors => tr("Renkler ve kalınlık"),
            Page::Appearance => tr("Görünüm"),
            Page::Eraser => tr("Silgi"),
            Page::Notebook => tr("Defter"),
            Page::Saving => tr("Kaydetme ve kurtarma"),
            Page::Shortcuts => tr("Kısayollar"),
        }
    }

    fn icon(self) -> char {
        match self {
            Page::Pen => icons::TABLET,
            Page::SmartInk => icons::SMART,
            Page::Colors => icons::PALETTE,
            Page::Appearance => icons::EYE,
            Page::Eraser => icons::ERASER,
            Page::Notebook => icons::NOTEBOOK,
            Page::Saving => icons::SAVE,
            Page::Shortcuts => icons::KEYBOARD,
        }
    }
}

#[derive(Default)]
pub struct SettingsWindow {
    pub open: bool,
    pub page: Page,
    confirm_reset: bool,
    pad: TryPad,
}

/// Width of the label column of the forms.
const LABEL_W: f32 = 150.0;

pub fn show(ctx: &egui::Context, state: &mut AppState) {
    if !state.settings_window.open {
        return;
    }
    // Esc closes the window, unless it belongs to a text field or a popup.
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !ctx.egui_wants_keyboard_input() && !egui::Popup::is_any_open(ctx) {
        state.settings_window.open = false;
        state.settings_window.confirm_reset = false;
        return;
    }
    let mut open = true;
    let mut changed = false;
    let mut open_pen_test = false;
    let live_pressure = if state.pen.in_range { state.pen.last_pressure } else { None };
    let screen = ctx.content_rect();
    egui::Window::new(tr("Ayarlar"))
        // A fixed id: the title changes with the language.
        .id(egui::Id::unique("settings-window"))
        .open(&mut open)
        .resizable(true)
        .collapsible(false)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(screen.center())
        .default_size([(screen.width() - 40.0).clamp(560.0, 720.0), (screen.height() - 40.0).clamp(300.0, 540.0)])
        .min_width(560.0)
        .min_height(300.0)
        .show(ctx, |ui| {
            let win = &mut state.settings_window;
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(190.0);
                    for page in Page::ALL {
                        let text = format!("{}  {}", page.icon(), page.label());
                        if ui.add_sized([190.0, 30.0], egui::Button::selectable(win.page == page, text)).clicked() {
                            win.page = page;
                        }
                    }
                    ui.add_space(16.0);
                    if win.confirm_reset {
                        ui.label(tr("Tüm ayarlar varsayılana dönsün mü?"));
                        ui.horizontal(|ui| {
                            if ui.button(tr("Evet, sıfırla")).clicked() {
                                let s = &mut state.settings;
                                let keep = (s.language, s.recent_files.clone(), s.last_open_dir.clone(), s.last_export_dir.clone());
                                *s = Settings::default();
                                (s.language, s.recent_files, s.last_open_dir, s.last_export_dir) = keep;
                                win.confirm_reset = false;
                                changed = true;
                            }
                            if ui.button(tr("Vazgeç")).clicked() {
                                win.confirm_reset = false;
                            }
                        });
                    } else if ui.button(trf("{}  Varsayılanlara dön", &[&icons::REFRESH])).clicked() {
                        win.confirm_reset = true;
                    }
                });
                ui.separator();
                ui.vertical(|ui| {
                    let p = theme::palette(ui.visuals().dark_mode);
                    ui.horizontal(|ui| {
                        ui.label(icons::rich(win.page.icon(), 20.0).color(p.accent));
                        ui.label(egui::RichText::new(win.page.label()).size(18.0).strong());
                    });
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        ui.set_max_width(560.0);
                        let s = &mut state.settings;
                        match win.page {
                            Page::Pen => changed |= pen_page(ui, s, live_pressure, &mut open_pen_test),
                            Page::SmartInk => changed |= smart_ink_page(ui, s, &mut win.pad),
                            Page::Colors => changed |= colors_page(ui, s),
                            Page::Appearance => changed |= appearance_page(ui, s),
                            Page::Eraser => changed |= eraser_page(ui, s),
                            Page::Notebook => changed |= notebook_page(ui, s),
                            Page::Saving => changed |= saving_page(ui, s),
                            Page::Shortcuts => shortcuts_page(ui),
                        }
                        ui.add_space(12.0);
                    });
                });
            });
        });
    if changed {
        state.settings.sanitize();
        state.settings_changed();
    }
    if open_pen_test {
        state.pen_test.open = true;
    }
    state.settings_window.open = open;
    if !open {
        state.settings_window.confirm_reset = false;
    }
}

/// A small hint line under a control.
fn hint(ui: &mut Ui, text: &str) {
    let p = theme::palette(ui.visuals().dark_mode);
    ui.label(egui::RichText::new(text).small().color(p.text_weak));
}

/// Section title with some space above.
fn section(ui: &mut Ui, icon: char, title: &str) {
    ui.add_space(10.0);
    theme::section_header(ui, icon, title);
    ui.add_space(2.0);
}

/// A two-column form: labels on the left, controls on the right.
fn form<R>(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Grid::new(id).num_columns(2).spacing([14.0, 8.0]).min_col_width(LABEL_W).show(ui, add).inner
}

fn combo<T: Copy + PartialEq>(ui: &mut Ui, id: &str, value: &mut T, all: &[T], name: impl Fn(T) -> &'static str) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(id).width(200.0).selected_text(name(*value)).show_ui(ui, |ui| {
        for &v in all {
            changed |= ui.selectable_value(value, v, name(v)).changed();
        }
    });
    changed
}

fn pen_page(ui: &mut Ui, s: &mut Settings, live: Option<f32>, open_pen_test: &mut bool) -> bool {
    let mut changed = false;
    theme::section_header(ui, icons::TABLET, tr("Basınç"));
    changed |= ui.checkbox(&mut s.pressure_enabled, tr("Basınç duyarlılığı (çizgi kalınlığı)")).changed();
    ui.add_enabled_ui(s.pressure_enabled, |ui| {
        ui.horizontal_wrapped(|ui| {
            for preset in CurvePreset::ALL {
                changed |= ui.selectable_value(&mut s.pressure.preset, preset, preset.label()).changed();
            }
        });
        ui.horizontal_top(|ui| {
            changed |= curve_editor(ui, &mut s.pressure, live);
            ui.vertical(|ui| {
                ui.label(tr("En düşük basınç"));
                changed |= ui
                    .add(egui::Slider::new(&mut s.pressure.min_threshold, 0.0..=0.3).fixed_decimals(2))
                    .on_hover_text(tr("Bunun altındaki basınç en ince çizgiyi verir (titreyen el için)."))
                    .changed();
                ui.label(tr("Doygunluk"));
                changed |= ui
                    .add(egui::Slider::new(&mut s.pressure.max_saturation, 0.5..=1.0).fixed_decimals(2))
                    .on_hover_text(tr("Bu basınçtan sonrası en kalın çizgi: hafif bastırarak tam kalınlık."))
                    .changed();
                hint(ui, tr("Özel eğride iki noktayı sürükleyin. Turuncu nokta: kalemin şu anki basıncı."));
            });
        });
        width_strip(ui, &s.pressure, s.pen.width);
    });
    changed |= ui.checkbox(&mut s.tilt_enabled, tr("Eğik kalemle çizgiyi biraz kalınlaştır (kurşun kalem gibi)")).changed();

    section(ui, icons::WAVE, tr("Çizim"));
    form(ui, "pen-drawing", |ui| {
        ui.label(tr("Titreme düzeltme"));
        changed |= ui
            .add(egui::Slider::new(&mut s.smoothing, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)))
            .changed();
        ui.end_row();
    });
    hint(ui, tr("Yavaş yazarken titremeyi siler, hızlı çizgide gecikme eklemez."));
    changed |= ui.checkbox(&mut s.hover_cursor, tr("Kalem havadayken fırça imlecini göster")).changed();
    changed |= ui.checkbox(&mut s.palm_rejection, tr("Avuç içi reddi (kalem yakındayken dokunmayı yok say)")).changed();

    section(ui, icons::MOUSE, tr("Fare ve dokunmatik ekran"));
    changed |= ui.checkbox(&mut s.draw_with_mouse, tr("Fareyle çiz (kapalıyken fare sayfayı kaydırır)")).changed();
    changed |= ui.checkbox(&mut s.draw_with_touch, tr("Parmakla çiz (kapalıyken parmak kaydırır / yakınlaştırır)")).changed();
    hint(ui, tr("Farenin sağ tuşu hızlı menüyü açar, orta tuşla sürüklemek sayfayı kaydırır."));

    section(ui, icons::TABLET, tr("Kalem düğmeleri"));
    form(ui, "pen-buttons", |ui| {
        ui.label(tr("Alt düğme"));
        changed |= combo(ui, "barrel-lower", &mut s.barrel_lower, &ButtonAction::ALL, ButtonAction::label);
        ui.end_row();
        ui.label(tr("Üst düğme"));
        changed |= combo(ui, "barrel-upper", &mut s.barrel_upper, &ButtonAction::ALL, ButtonAction::label);
        ui.end_row();
    });
    hint(ui, tr("Silgi / Seç / Kaydır: düğme basılıyken. Hızlı menü / Geri al: düğmeye basınca (kalem havadayken ya da uç değerken). Ctrl + yan tuş basılı sürükleme kalınlığı ayarlar."));

    ui.add_space(10.0);
    if ui.button(trf("{}  Kalem testini aç", &[&icons::TABLET])).clicked() {
        *open_pen_test = true;
    }
    egui::CollapsingHeader::new(tr("XP-Pen Star G960S Plus ipuçları")).id_salt("xp-pen-tips").show(ui, |ui| {
        if cfg!(windows) {
            ui.label(tr("• XP-Pen sürücüsünde kalem ayarlarında “Windows Ink” açık olmalı; kapalıyken basınç gelmez."));
            ui.label(tr("• Sürücüdeki kalem düğmesi atamaları InkBoard'un düğme ayarlarından önce gelir."));
        } else {
            ui.label(tr("• Basınç ve kalem düğmeleri X11 ya da XWayland üzerinden okunur (XInput2)."));
            ui.label(tr("• XP-Pen'in Linux sürücüsü düğme ve alan ayarı sunar. Sürücüsüz çalışıp çalışmadığını “Kalem testi” gösterir."));
            ui.label(tr("• Birden çok ekranda tableti tek ekrana eşleyin: xinput map-to-output <kalem> <ekran>."));
        }
        ui.label(tr("• Etkin alanı ekranın en/boy oranına göre ayarlamak çizgilerin bozulmamasını sağlar."));
    });
    changed
}

/// Curve plot with draggable handles (custom preset) and a live marker.
fn curve_editor(ui: &mut Ui, ps: &mut PressureSettings, live: Option<f32>) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(190.0), Sense::hover());
    let plot = rect.shrink2(Vec2::new(12.0, 12.0));
    let p = theme::palette(ui.visuals().dark_mode);
    let painter = ui.painter_at(rect);
    let to_screen = |x: f32, y: f32| Pos2::new(plot.left() + x * plot.width(), plot.bottom() - y * plot.height());
    painter.rect_filled(plot, 4.0, p.panel_alt);
    for k in 1..4 {
        let t = k as f32 / 4.0;
        let grid = Stroke::new(1.0, p.border.gamma_multiply(0.5));
        painter.line_segment([to_screen(t, 0.0), to_screen(t, 1.0)], grid);
        painter.line_segment([to_screen(0.0, t), to_screen(1.0, t)], grid);
    }
    painter.line_segment([to_screen(0.0, 0.0), to_screen(1.0, 1.0)], Stroke::new(1.0, p.border));
    let pts: Vec<Pos2> = ps.curve_points(80).into_iter().map(|(x, y)| to_screen(x, y)).collect();
    painter.add(Shape::line(pts, Stroke::new(2.0, p.accent)));

    // The custom curve lives between the threshold and the saturation.
    let lo = ps.min_threshold.clamp(0.0, 0.5);
    let hi = ps.max_saturation.clamp(lo + 0.05, 1.0);
    let mut changed = false;
    if ps.preset == CurvePreset::Custom {
        for k in 0..2 {
            let c = to_screen(lo + ps.custom[2 * k] * (hi - lo), ps.custom[2 * k + 1]);
            let anchor = if k == 0 { to_screen(lo, 0.0) } else { to_screen(hi, 1.0) };
            painter.line_segment([anchor, c], Stroke::new(1.0, p.text_weak));
            let resp = ui.interact(Rect::from_center_size(c, Vec2::splat(22.0)), ui.scope_id().with(("curve-handle", k)), Sense::drag());
            if resp.dragged() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let x = ((pos.x - plot.left()) / plot.width() - lo) / (hi - lo);
                    let y = (plot.bottom() - pos.y) / plot.height();
                    ps.custom[2 * k] = x.clamp(0.0, 1.0);
                    ps.custom[2 * k + 1] = y.clamp(0.0, 1.0);
                    changed = true;
                }
            }
            let r = if resp.hovered() || resp.dragged() { 7.0 } else { 5.5 };
            painter.circle_filled(c, r, p.accent);
            painter.circle_stroke(c, r, Stroke::new(1.5, p.panel));
        }
    }
    if let Some(raw) = live.filter(|r| *r > 0.0) {
        let m = to_screen(raw.clamp(0.0, 1.0), ps.map(raw));
        painter.line_segment([Pos2::new(m.x, plot.bottom()), m], Stroke::new(1.0, p.warning));
        painter.circle_filled(m, 5.0, p.warning);
    }
    let small = egui::FontId::proportional(10.0);
    painter.text(plot.right_bottom() + Vec2::new(0.0, 2.0), egui::Align2::RIGHT_TOP, tr("basınç"), small.clone(), p.text_weak);
    painter.text(plot.left_top() - Vec2::new(0.0, 2.0), egui::Align2::LEFT_BOTTOM, tr("kalınlık"), small, p.text_weak);
    changed
}

/// A stroke whose width follows the curve from no pressure (left) to full
/// pressure (right).
fn width_strip(ui: &mut Ui, ps: &PressureSettings, pen_width: f32) {
    let width = ui.available_width().clamp(160.0, 380.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::hover());
    let p = theme::palette(ui.visuals().dark_mode);
    let painter = ui.painter_at(rect);
    let max_half = (pen_width * 2.5).clamp(3.0, 14.0);
    let n = 48;
    let (x0, x1, y) = (rect.left() + 8.0, rect.right() - 8.0, rect.center().y);
    let mut top = Vec::with_capacity(n + 1);
    let mut bottom = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let t = i as f32 / n as f32;
        // The stroke engine's width response to the shaped pressure.
        let half = max_half * crate::pressure::width_factor(ps.map(t), crate::pressure::MIN_WIDTH_RATIO);
        let x = x0 + (x1 - x0) * t;
        top.push(Pos2::new(x, y - half));
        bottom.push(Pos2::new(x, y + half));
    }
    let mut mesh = egui::Mesh::default();
    for i in 0..=n {
        mesh.colored_vertex(top[i], p.text);
        mesh.colored_vertex(bottom[i], p.text);
        if i > 0 {
            let k = (2 * i) as u32;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k + 1, k);
        }
    }
    painter.add(Shape::mesh(mesh));
}

fn smart_ink_page(ui: &mut Ui, s: &mut Settings, pad: &mut TryPad) -> bool {
    let mut changed = false;
    theme::section_header(ui, icons::SMART, tr("Şekil tanıma"));
    for mode in SmartInkMode::ALL {
        changed |= ui.radio_value(&mut s.smart_ink, mode, mode.label()).changed();
        let what = match mode {
            SmartInkMode::Off => tr("Çizgiler olduğu gibi kalır."),
            SmartInkMode::Hold => tr(
                "Çizginin sonunda kalemi (ya da fare tuşunu) bırakmadan bekleyin: çizim şekle dönüşür; bırakmadan sürükleyerek boyutunu ayarlayın.",
            ),
            SmartInkMode::OnRelease => tr("Şekle benzeyen her çizgi kalem kalkınca dönüşür."),
        };
        ui.indent(("smart-ink-mode", mode as u8), |ui| hint(ui, what));
    }
    ui.add_space(4.0);
    ui.add_enabled_ui(s.smart_ink == SmartInkMode::Hold, |ui| {
        form(ui, "smart-ink", |ui| {
            ui.label(tr("Bekleme süresi"));
            changed |= ui.add(egui::Slider::new(&mut s.hold_ms, 300..=1500).step_by(50.0).suffix(" ms")).changed();
            ui.end_row();
        });
    });
    hint(ui, tr("Tanınan şekiller: çizgi, daire, elips, üçgen, kare, dikdörtgen, dörtgen, beşgen, altıgen."));
    changed |= ui.checkbox(&mut s.straighten_highlighter, tr("Neredeyse düz fosforlu çizgileri düzelt")).changed();

    section(ui, icons::PEN, tr("Deneme alanı"));
    try_pad(ui, pad, s);
    changed
}

/// Smart ink try-out: draw in the pad with the pen or the mouse and see the
/// shape the recognizer makes, with the current mode and hold time.
#[derive(Default)]
struct TryPad {
    /// Pad-local points (screen points from the pad's corner).
    points: Vec<Pos2>,
    hold: Option<HoldDetector>,
    /// `None`: nothing tried yet; `Some(None)`: no shape; `Some(Some(_))`.
    result: Option<Option<Kind>>,
    drawing: bool,
    /// The visible part of the pad last frame (tests aim the pointer at it).
    #[cfg(test)]
    visible: Option<Rect>,
}

#[cfg(test)]
impl SettingsWindow {
    /// The try-out pad: where it is on screen and what it recognized.
    pub fn try_pad_state(&self) -> (Option<Rect>, Option<Option<Kind>>) {
        (self.pad.visible, self.pad.result.clone())
    }
}

impl TryPad {
    fn recognize(&mut self) {
        let ink: Vec<InkPoint> = self.points.iter().map(|p| InkPoint::new(*p, 1.0)).collect();
        self.result = Some(shapes::recognize(&ink, &shapes::RecognizeOptions::default()).map(|r| r.kind));
    }
}

fn try_pad(ui: &mut Ui, pad: &mut TryPad, s: &Settings) {
    let p = theme::palette(ui.visuals().dark_mode);
    let w = ui.available_width().clamp(240.0, 540.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 200.0), Sense::drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, if ui.visuals().dark_mode { Color32::from_gray(38) } else { Color32::WHITE });
    painter.rect_stroke(rect, 6.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
    let now = ui.input(|i| i.time);
    let to_pad = |q: Pos2| (q - rect.min).to_pos2();
    let to_screen = |q: Pos2| rect.min + q.to_vec2();
    #[cfg(test)]
    {
        pad.visible = Some(rect.intersect(ui.clip_rect()));
    }

    if resp.drag_started() {
        pad.points.clear();
        pad.result = None;
        pad.drawing = true;
        // Mouse tolerance: the pad cannot tell a pen from a mouse, and a pen rests steadier anyway.
        pad.hold = Some(HoldDetector::new(s.hold_ms, shapes::hold_tolerance(true)));
    }
    let mut pointer = None;
    if pad.drawing && resp.dragged() {
        if let Some(pos) = resp.interact_pointer_pos() {
            pointer = Some(pos);
            let q = to_pad(pos);
            if pad.points.last().is_none_or(|l| l.distance(q) > 0.75) {
                pad.points.push(q);
            }
            // Every frame, also while the pointer rests (a mouse sends nothing then).
            let fired = pad.hold.as_mut().is_some_and(|h| h.update(pos, now) == HoldEvent::Triggered);
            if fired && s.smart_ink == SmartInkMode::Hold && pad.result.is_none() {
                pad.recognize();
            }
        }
        ui.ctx().request_repaint();
    } else if pad.drawing {
        // Released (or the drag was lost, e.g. the window closed meanwhile).
        pad.drawing = false;
        if pad.result.is_none() && s.smart_ink == SmartInkMode::OnRelease {
            pad.recognize();
        }
    }

    // Ink (faded once a shape was made), then the shape.
    let shaped = matches!(pad.result, Some(Some(_)));
    if pad.points.len() >= 2 {
        let ink = if shaped { p.text_weak.gamma_multiply(0.45) } else { p.text };
        painter.add(Shape::line(pad.points.iter().map(|q| to_screen(*q)).collect(), Stroke::new(2.0, ink)));
    } else if !pad.drawing {
        let text = tr("Buraya kalemle ya da fareyle bir daire, kare ya da çizgi çizin").to_owned();
        let galley = painter.layout(text, egui::FontId::proportional(14.0), p.text_weak, rect.width() - 32.0);
        painter.galley(rect.center() - galley.size() * 0.5, galley, p.text_weak);
    }
    if let Some(Some(kind)) = &pad.result {
        let stroke = Stroke::new(2.5, p.accent);
        match kind {
            Kind::Line { a, b, .. } => {
                painter.line_segment([to_screen(*a), to_screen(*b)], stroke);
            }
            Kind::Rect { rect: r } => {
                painter.rect_stroke(Rect::from_min_max(to_screen(r.min), to_screen(r.max)), 0.0, stroke, egui::StrokeKind::Middle);
            }
            Kind::Ellipse { rect: r } => {
                painter.add(Shape::ellipse_stroke(to_screen(r.center()), r.size() * 0.5, stroke));
            }
            Kind::Polygon { points, .. } => {
                painter.add(Shape::closed_line(points.iter().map(|q| to_screen(*q)).collect(), stroke));
            }
            _ => {}
        }
    }
    // Hold progress at the pointer, like on the page.
    if let (Some(pos), Some(h), true) = (pointer, &pad.hold, s.smart_ink == SmartInkMode::Hold && pad.result.is_none()) {
        if let Some((_, t)) = h.progress(now) {
            let shown = ((t - 0.3) / 0.7).clamp(0.0, 1.0);
            if shown > 0.0 && pad.points.len() >= 6 {
                let n = 32;
                let arc: Vec<Pos2> = (0..=n)
                    .map(|i| {
                        let a = -std::f32::consts::FRAC_PI_2 + shown * std::f32::consts::TAU * i as f32 / n as f32;
                        pos + Vec2::new(a.cos(), a.sin()) * 13.0
                    })
                    .collect();
                painter.circle_stroke(pos, 13.0, Stroke::new(3.0, Color32::from_black_alpha(40)));
                painter.add(Shape::line(arc, Stroke::new(3.0, p.accent)));
            }
        }
    }

    ui.horizontal(|ui| {
        let (text, color) = match (&pad.result, s.smart_ink) {
            (Some(Some(kind)), _) => (trf("Tanındı: {}", &[&shapes::shape_name(kind)]), p.success),
            (Some(None), _) => (tr("Şekil tanınamadı. Kapalı şekli başladığınız yere getirin, sonra bekleyin.").to_string(), p.warning),
            (None, SmartInkMode::Off) => (tr("Akıllı mürekkep kapalı.").to_string(), p.text_weak),
            (None, SmartInkMode::Hold) => (tr("Çizin, sonunda bekleyin.").to_string(), p.text_weak),
            (None, SmartInkMode::OnRelease) => (tr("Çizin ve bırakın.").to_string(), p.text_weak),
        };
        if ui.small_button(tr("Temizle")).clicked() {
            *pad = TryPad::default();
        }
        ui.add(egui::Label::new(egui::RichText::new(text).color(color)).wrap());
    });
}

fn colors_page(ui: &mut Ui, s: &mut Settings) -> bool {
    let mut changed = false;
    let defaults = Settings::default();
    theme::section_header(ui, icons::PEN, tr("Kalem renkleri"));
    changed |= palette_editor(ui, "pen-palette", &mut s.pen_palette, &defaults.pen_palette);
    hint(ui, tr("İlk dokuz renk 1-9 tuşlarıyla seçilir."));
    section(ui, icons::HIGHLIGHTER, tr("Fosforlu kalem renkleri"));
    changed |= palette_editor(ui, "hl-palette", &mut s.highlighter_palette, &defaults.highlighter_palette);

    section(ui, icons::SCALE, tr("Hazır kalınlıklar (pt)"));
    form(ui, "widths", |ui| {
        ui.label(tr("Kalem"));
        ui.horizontal(|ui| {
            for w in s.pen_widths.iter_mut() {
                changed |= ui.add(egui::DragValue::new(w).range(0.2..=20.0).speed(0.05).fixed_decimals(1)).changed();
            }
        });
        ui.end_row();
        ui.label(tr("Fosforlu"));
        ui.horizontal(|ui| {
            for w in s.highlighter_widths.iter_mut() {
                changed |= ui.add(egui::DragValue::new(w).range(2.0..=60.0).speed(0.2).fixed_decimals(0)).changed();
            }
        });
        ui.end_row();
    });
    section(ui, icons::TEXT, tr("Metin"));
    form(ui, "text", |ui| {
        ui.label(tr("Yazı boyutu"));
        changed |= ui.add(egui::Slider::new(&mut s.text_size, 6.0..=72.0).suffix(" pt")).changed();
        ui.end_row();
        ui.label(tr("Yazı rengi"));
        changed |= egui::color_picker::color_edit_button_srgba(ui, &mut s.text_color, egui::color_picker::Alpha::Opaque).changed();
        ui.end_row();
    });
    section(ui, icons::MEASURE, tr("Ölçü"));
    let before = s.measure.unit;
    form(ui, "measure", |ui| {
        ui.label(tr("Birim"));
        changed |= combo(ui, "measure-unit", &mut s.measure.unit, &[Unit::Mm, Unit::Cm, Unit::M, Unit::In, Unit::Ft, Unit::Pt], Unit::short);
        ui.end_row();
    });
    if s.measure.unit != before {
        s.measure.units_per_point = s.measure.unit.default_units_per_point();
    }
    changed
}

fn appearance_page(ui: &mut Ui, s: &mut Settings) -> bool {
    let mut changed = false;
    theme::section_header(ui, icons::LANGUAGE, "Dil / Language");
    ui.horizontal(|ui| {
        for lang in Lang::ALL {
            let r = ui.add_sized([120.0, 30.0], egui::Button::selectable(s.language == lang, lang.native_name()));
            if r.clicked() && s.language != lang {
                s.language = lang;
                changed = true;
            }
        }
    });

    section(ui, icons::EYE, tr("Görünüm"));
    form(ui, "appearance", |ui| {
        ui.label(tr("Tema"));
        changed |= combo(ui, "theme", &mut s.theme, &ThemeMode::ALL, ThemeMode::label);
        ui.end_row();
        ui.label(tr("Arayüz boyutu"));
        let mut percent = (s.ui_scale * 100.0).round();
        let resp = ui.add(egui::Slider::new(&mut percent, 75.0..=200.0).step_by(5.0).suffix(" %"));
        // Apply on release: rescaling while dragging moves the slider itself.
        if resp.drag_stopped() || (resp.changed() && !resp.dragged()) {
            s.ui_scale = percent / 100.0;
            changed = true;
        }
        ui.end_row();
    });
    changed |= ui.checkbox(&mut s.left_handed, tr("Solak düzeni (araçlar ve paneller diğer tarafta)")).changed();
    changed |= ui.checkbox(&mut s.night_pages, tr("Gece okuma: sayfaları koyulaştır")).changed();

    section(ui, icons::LAYERS, tr("Paneller"));
    changed |= ui.checkbox(&mut s.show_sidebar, tr("Sayfa paneli")).changed();
    changed |= ui.checkbox(&mut s.show_inspector, tr("Özellikler paneli")).changed();
    changed |= ui.checkbox(&mut s.show_status, tr("Durum çubuğu")).changed();
    changed
}

fn eraser_page(ui: &mut Ui, s: &mut Settings) -> bool {
    let mut changed = false;
    theme::section_header(ui, icons::ERASER, tr("Silgi"));
    for mode in [EraserMode::Partial, EraserMode::Stroke] {
        changed |= ui.radio_value(&mut s.eraser_mode, mode, mode.label()).changed();
    }
    hint(ui, tr("Kısmi silgi değdiği yeri keser; çizgi silgisi değdiği çizginin tamamını siler."));
    ui.add_space(4.0);
    form(ui, "eraser", |ui| {
        ui.label(tr("Boyut"));
        changed |= ui.add(egui::Slider::new(&mut s.eraser_size, 4.0..=120.0).suffix(" px")).changed();
        ui.end_row();
    });
    hint(ui, tr("Kalemin silgi ucu her zaman silgi olarak çalışır."));
    changed
}

fn notebook_page(ui: &mut Ui, s: &mut Settings) -> bool {
    let mut changed = false;
    theme::section_header(ui, icons::NOTEBOOK, tr("Yeni defter"));
    ui.horizontal_wrapped(|ui| {
        for t in crate::paper::ALL {
            let text = format!("{}  {}", crate::paper::icon(t), crate::paper::label(t));
            changed |= ui.selectable_value(&mut s.default_template, t, text).changed();
        }
    });
    ui.add_space(4.0);
    form(ui, "notebook", |ui| {
        ui.label(tr("Sayfa boyutu"));
        changed |= combo(ui, "page-size", &mut s.default_page_size, &PageSizePreset::ALL, PageSizePreset::label);
        ui.end_row();
    });
    changed |= ui.checkbox(&mut s.default_landscape, tr("Yatay sayfa")).changed();
    changed
}

fn saving_page(ui: &mut Ui, s: &mut Settings) -> bool {
    let mut changed = false;
    theme::section_header(ui, icons::SAVE, tr("Kaydetme ve kurtarma"));
    changed |= ui.checkbox(&mut s.autosave_recovery, tr("Kaydedilmemiş işin kurtarma kopyasını tut")).changed();
    hint(ui, tr("Program kapanırsa açılışta kurtarma kopyası önerilir."));
    changed |= ui.checkbox(&mut s.autosave_to_file, tr("Dosyanın kendisini de otomatik kaydet")).changed();
    hint(ui, tr("Yalnızca daha önce kaydedilmiş dosyalar için."));
    ui.add_space(4.0);
    // One interval for both.
    ui.add_enabled_ui(s.autosave_recovery || s.autosave_to_file, |ui| {
        form(ui, "saving", |ui| {
            ui.label(tr("Aralık"));
            changed |= ui.add(egui::Slider::new(&mut s.autosave_interval_s, 5..=300).suffix(tr(" sn"))).changed();
            ui.end_row();
        });
    });

    section(ui, icons::PDF, tr("PDF dosyaları"));
    let id = egui::Id::unique("default-pdf-result");
    if ui.button(tr("InkBoard'u varsayılan PDF uygulaması yap")).clicked() {
        let r = crate::assoc::make_default_pdf_app();
        ui.data_mut(|d| d.insert_temp(id, r));
    }
    hint(ui, tr("Çift tıklanan PDF'ler InkBoard ile açılır."));
    match ui.data(|d| d.get_temp::<Result<String, String>>(id)) {
        Some(Ok(msg)) => {
            ui.label(egui::RichText::new(msg).color(theme::palette(ui.visuals().dark_mode).accent));
        }
        Some(Err(e)) => {
            ui.colored_label(ui.visuals().error_fg_color, crate::i18n::trf("Olmadı: {}", &[&e]));
        }
        None => {}
    }

    section(ui, icons::FOLDER, tr("Klasörler"));
    form(ui, "folders", |ui| {
        let path = |p: Option<std::path::PathBuf>| p.map(|p| p.display().to_string()).unwrap_or_else(|| "-".into());
        ui.label(tr("Ayar dosyası"));
        ui.add(egui::Label::new(egui::RichText::new(path(Settings::path())).monospace().small()).selectable(true).wrap());
        ui.end_row();
        ui.label(tr("Kurtarma kopyaları"));
        ui.add(egui::Label::new(egui::RichText::new(path(Some(crate::autosave::recovery_dir()))).monospace().small()).selectable(true).wrap());
        ui.end_row();
    });
    changed
}

fn shortcuts_page(ui: &mut Ui) {
    for (i, (group, items)) in crate::shortcuts::cheatsheet().into_iter().enumerate() {
        if i > 0 {
            ui.add_space(8.0);
        }
        ui.label(egui::RichText::new(group).strong());
        egui::Grid::new(("shortcuts", i)).num_columns(2).spacing([16.0, 4.0]).min_col_width(LABEL_W).striped(true).show(ui, |ui| {
            for (keys, what) in items {
                ui.monospace(keys);
                ui.label(what);
                ui.end_row();
            }
        });
    }
}

/// Editable palette: click a swatch to change it, × removes it.
fn palette_editor(ui: &mut Ui, id: &str, colors: &mut Vec<Color32>, default: &[Color32]) -> bool {
    let mut changed = false;
    let mut remove = None;
    ui.horizontal_wrapped(|ui| {
        for (i, c) in colors.iter_mut().enumerate() {
            ui.push_id((id, i), |ui| {
                changed |= egui::color_picker::color_edit_button_srgba(ui, c, egui::color_picker::Alpha::Opaque).changed();
                if ui.small_button("×").on_hover_text(tr("Rengi kaldır")).clicked() {
                    remove = Some(i);
                }
            });
        }
    });
    if let Some(i) = remove {
        if colors.len() > 1 {
            colors.remove(i);
            changed = true;
        }
    }
    ui.horizontal(|ui| {
        if colors.len() < 12 && ui.button(trf("{}  Renk ekle", &[&icons::ADD])).clicked() {
            colors.push(colors.last().copied().unwrap_or(Color32::BLACK));
            changed = true;
        }
        if ui.button(tr("Varsayılan renkler")).clicked() {
            *colors = default.to_vec();
            changed = true;
        }
    });
    changed
}

