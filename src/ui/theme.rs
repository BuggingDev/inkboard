// SPDX-License-Identifier: GPL-3.0-or-later
//! Look and feel: fonts, colors, spacing and the small shared widgets.
//!
//! Design goals (studying with a pen tablet for hours):
//! * calm, low-contrast chrome so the page is the brightest thing on screen;
//!   a dark theme that is really dark (no pure black, no glare);
//! * large hit targets (>= 32 px) - a pen hovering 10 mm above an XP-Pen
//!   tablet is less precise than a mouse;
//! * one accent color (indigo) for the active tool and selection;
//! * `Settings::ui_scale` scales everything (`Context::set_zoom_factor`).

use egui::{Color32, CornerRadius, Response, RichText, Sense, Stroke, Ui, Vec2};

use crate::icons;
use crate::settings::Settings;

/// Colors of the current theme.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub accent: Color32,
    pub accent_soft: Color32,
    pub on_accent: Color32,
    pub text: Color32,
    pub text_weak: Color32,
    pub panel: Color32,
    pub panel_alt: Color32,
    pub border: Color32,
    pub danger: Color32,
    pub success: Color32,
    pub warning: Color32,
}

pub fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            accent: Color32::from_rgb(129, 140, 248),
            accent_soft: Color32::from_rgba_unmultiplied(129, 140, 248, 48),
            on_accent: Color32::from_rgb(17, 18, 24),
            text: Color32::from_rgb(226, 228, 233),
            text_weak: Color32::from_rgb(150, 154, 164),
            panel: Color32::from_rgb(37, 38, 43),
            panel_alt: Color32::from_rgb(45, 46, 52),
            border: Color32::from_rgb(58, 60, 67),
            danger: Color32::from_rgb(248, 113, 113),
            success: Color32::from_rgb(74, 222, 128),
            warning: Color32::from_rgb(251, 191, 36),
        }
    } else {
        Palette {
            accent: Color32::from_rgb(79, 70, 229),
            accent_soft: Color32::from_rgba_unmultiplied(79, 70, 229, 36),
            on_accent: Color32::WHITE,
            text: Color32::from_rgb(31, 35, 41),
            text_weak: Color32::from_rgb(101, 109, 118),
            panel: Color32::from_rgb(250, 250, 251),
            panel_alt: Color32::from_rgb(241, 242, 245),
            border: Color32::from_rgb(222, 224, 229),
            danger: Color32::from_rgb(220, 38, 38),
            success: Color32::from_rgb(22, 163, 74),
            warning: Color32::from_rgb(217, 119, 6),
        }
    }
}

/// Install the MingCute icon font next to egui's default fonts.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    icons::install(&mut fonts);
    ctx.set_fonts(fonts);
}

/// Apply visuals, spacing and UI scale.
pub fn apply(ctx: &egui::Context, settings: &Settings, dark: bool) {
    ctx.set_visuals(visuals(dark));
    ctx.global_style_mut(|style| {
        style.spacing.interact_size = Vec2::new(32.0, 28.0);
        style.spacing.button_padding = Vec2::new(8.0, 5.0);
        style.spacing.item_spacing = Vec2::new(6.0, 6.0);
    });
    ctx.set_zoom_factor(settings.ui_scale);
}

/// The app's light or dark visuals.
pub fn visuals(dark: bool) -> egui::Visuals {
    let p = palette(dark);
    let mut visuals = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    visuals.panel_fill = p.panel;
    visuals.window_fill = p.panel;
    visuals.extreme_bg_color = p.panel_alt;
    visuals.selection.bg_fill = p.accent;
    visuals.selection.stroke = Stroke::new(1.0, p.on_accent);
    visuals.hyperlink_color = p.accent;
    visuals.window_stroke = Stroke::new(1.0, p.border);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals
}

/// A square icon button (32 px) with a tooltip.
pub fn icon_button(ui: &mut Ui, icon: char, tooltip: &str) -> Response {
    ui.add(egui::Button::new(icons::rich(icon, 18.0)).min_size(Vec2::splat(32.0)).frame(false))
        .on_hover_text(tooltip)
}

/// A toggle-style icon button; highlighted with the accent color when
/// `selected`.
pub fn icon_toggle(ui: &mut Ui, selected: bool, icon: char, tooltip: &str) -> Response {
    let p = palette(ui.visuals().dark_mode);
    let text = if selected { icons::rich(icon, 18.0).color(p.accent) } else { icons::rich(icon, 18.0) };
    let mut button = egui::Button::new(text).min_size(Vec2::splat(32.0)).frame(selected);
    if selected {
        button = button.fill(p.accent_soft);
    }
    ui.add(button).on_hover_text(tooltip)
}

/// A round color swatch; `selected` draws a ring around it.
pub fn color_swatch(ui: &mut Ui, color: Color32, selected: bool, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let p = palette(ui.visuals().dark_mode);
    let center = rect.center();
    let r = size * 0.5 - 3.0;
    ui.painter().circle_filled(center, r, color);
    ui.painter().circle_stroke(center, r, Stroke::new(1.0, p.border));
    if selected {
        ui.painter().circle_stroke(center, r + 2.5, Stroke::new(2.0, p.accent));
    } else if response.hovered() {
        ui.painter().circle_stroke(center, r + 2.0, Stroke::new(1.0, p.text_weak));
    }
    response
}

/// A small section title with an icon.
pub fn section_header(ui: &mut Ui, icon: char, text: &str) {
    let p = palette(ui.visuals().dark_mode);
    ui.horizontal(|ui| {
        ui.label(icons::rich(icon, 14.0).color(p.text_weak));
        ui.label(RichText::new(text).strong().color(p.text_weak));
    });
}

/// A small, weak hint line (wraps).
pub fn hint_text(ui: &mut Ui, text: &str) {
    let p = palette(ui.visuals().dark_mode);
    ui.add(egui::Label::new(RichText::new(text).small().color(p.text_weak)).wrap());
}
