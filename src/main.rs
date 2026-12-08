// SPDX-License-Identifier: GPL-3.0-or-later
//! InkBoard - study PDFs with a pen tablet.
//!
//! Usage: `inkboard [FILE.pdf]`

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod assoc;
mod collab;
mod ocr;
mod autosave;
mod canvas;
mod compositor;
mod eraser;
mod export;
mod i18n;
mod icons;
mod ink;
mod input;
mod model;
mod paper;
mod pdfio;
mod pressure;
mod render;
mod settings;
mod shapes;
mod shortcuts;
mod stamps;
mod text;
mod textsearch;
mod ui;

use std::path::PathBuf;

const APP_ID: &str = "inkboard";
const ICON_RGBA: &[u8] = include_bytes!("../assets/icons/inkboard-128.rgba");

fn main() -> eframe::Result<()> {
    init_logging();

    let mut initial_file: Option<PathBuf> = None;
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("-h") | Some("--help") => {
                i18n::set_lang(settings::Settings::load().language);
                println!(
                    "{}",
                    i18n::trf(
                        "InkBoard {}\n\nKullanım: inkboard [DOSYA.pdf]\n\nOrtam değişkenleri:\n  INKBOARD_NATIVE_WAYLAND=1  Wayland'ı doğrudan kullan (kalem basıncı olmaz)\n  INKBOARD_LOG=debug         Ayrıntılı günlük",
                        &[&env!("CARGO_PKG_VERSION")],
                    )
                );
                return Ok(());
            }
            Some("-V") | Some("--version") => {
                println!("InkBoard {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            _ => {
                if initial_file.is_none() {
                    initial_file = Some(PathBuf::from(arg));
                }
            }
        }
    }

    let icon = egui::IconData { rgba: ICON_RGBA.to_vec(), width: 128, height: 128 };
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id(APP_ID)
            .with_title("InkBoard")
            .with_icon(icon)
            .with_inner_size([1360.0, 880.0])
            .with_min_inner_size([720.0, 480.0])
            .with_drag_and_drop(true),
        renderer: eframe::Renderer::Glow,
        glow_options: eframe::egui_glow::GlowConfiguration { vsync: true, ..Default::default() },
        multisampling: 0,
        depth_buffer: 0,
        system_font_fallback: false,
        ..Default::default()
    };

    #[cfg(target_os = "linux")]
    prefer_x11(&mut options);

    eframe::run_native(
        "InkBoard",
        options,
        Box::new(move |cc| Ok(Box::new(app::InkBoardApp::new(cc, initial_file)))),
    )
}

/// winit's Wayland backend does not implement the tablet protocol, so a
/// stylus would arrive without pressure or tilt. XWayland forwards tablet
/// events through XInput2, which `input::linux_x11` reads. Use winit's X11
/// backend whenever an X display is available; set
/// `INKBOARD_NATIVE_WAYLAND=1` to keep native Wayland (drawing still works,
/// without pressure).
#[cfg(target_os = "linux")]
fn prefer_x11(options: &mut eframe::NativeOptions) {
    if std::env::var_os("INKBOARD_NATIVE_WAYLAND").is_some() {
        return;
    }
    let has_x11 = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
    if !has_x11 {
        return;
    }
    use winit::platform::x11::EventLoopBuilderExtX11 as _;
    options.event_loop_builder = Some(Box::new(|builder| {
        builder.with_x11();
    }));
}

/// Minimal stderr logger, enabled with `INKBOARD_LOG=error|warn|info|debug|trace`.
fn init_logging() {
    struct StderrLogger;
    impl log::Log for StderrLogger {
        fn enabled(&self, metadata: &log::Metadata) -> bool {
            metadata.level() <= log::max_level()
        }
        fn log(&self, record: &log::Record) {
            if self.enabled(record.metadata()) && record.target().starts_with("inkboard") {
                eprintln!("[{}] {}: {}", record.level(), record.target(), record.args());
            }
        }
        fn flush(&self) {}
    }
    static LOGGER: StderrLogger = StderrLogger;
    let level = match std::env::var("INKBOARD_LOG").ok().as_deref() {
        Some("trace") => log::LevelFilter::Trace,
        Some("debug") => log::LevelFilter::Debug,
        Some("info") => log::LevelFilter::Info,
        Some("error") => log::LevelFilter::Error,
        Some(_) => log::LevelFilter::Warn,
        None => log::LevelFilter::Warn,
    };
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(level);
    }
}
