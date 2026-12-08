// SPDX-License-Identifier: GPL-3.0-or-later
//! Keyboard shortcuts.
//!
//! XP-Pen express keys (the G960S Plus has 4) send ordinary key
//! combinations configured in the XP-Pen driver, so every action a student
//! needs while writing has a single-key or Ctrl shortcut here - the README
//! suggests a mapping: K1 = Ctrl+Z (geri al), K2 = E (silgi) or X (önceki
//! araç), K3 = Space (basılı tut: kaydır), K4 = Ctrl+Y.
//!
//! Rules:
//! * nothing fires while a text field has keyboard focus
//!   (`Context::egui_wants_keyboard_input`) except Escape;
//! * Ctrl+C / Ctrl+X / Ctrl+V arrive as `Event::Copy` / `Event::Cut` /
//!   `Event::Paste` (egui-winit translates them), not as key presses;
//! * Space held = temporary Hand tool (`ToolState::temporary`), released =
//!   back; the canvas does not start a new gesture while Space is down;
//! * single-letter tool keys only without modifiers.
//!
//! [`cheatsheet`] returns the same list for the shortcuts dialog and the
//! settings page; keep them in sync.

use egui::{Event, Key, Modifiers};

use crate::app::{Action, AppState, Tool};
use crate::i18n::tr;

pub fn handle(ctx: &egui::Context, state: &mut AppState) {
    // A modal dialog handles its own keys (Escape, Enter).
    if state.dialogs.has_modal() {
        state.tools.temporary = None;
        return;
    }
    let typing = ctx.egui_wants_keyboard_input();
    let (events, space_down) = ctx.input(|i| (i.events.clone(), i.key_down(Key::Space)));

    if !typing {
        state.tools.temporary = if space_down { Some(Tool::Hand) } else { None };
    }

    for ev in events {
        match ev {
            Event::Key { key, pressed: true, modifiers, repeat, .. } => {
                if typing && key != Key::Escape {
                    continue;
                }
                if let Some(action) = map_key(key, modifiers, repeat, state) {
                    state.push(action);
                }
            }
            Event::Copy if !typing => state.push(Action::Copy),
            Event::Cut if !typing => state.push(Action::Cut),
            Event::Paste(_) if !typing => state.push(Action::Paste),
            _ => {}
        }
    }
}

/// Board backgrounds, in the order Ctrl+' goes through them.
pub const BOARD_BACKGROUNDS: [crate::model::PaperTemplate; 4] = [
    crate::model::PaperTemplate::Dots,
    crate::model::PaperTemplate::Grid,
    crate::model::PaperTemplate::Lined,
    crate::model::PaperTemplate::Blank,
];


fn map_key(key: Key, m: Modifiers, repeat: bool, state: &AppState) -> Option<Action> {
    let cmd = m.command;
    if cmd && m.shift {
        return match key {
            Key::S => Some(Action::SaveAsDialog),
            Key::Z => Some(Action::Redo),
            Key::N => Some(Action::NewBoard { template: crate::model::PaperTemplate::Dots }),
            Key::Tab => Some(Action::PrevTab),
            _ => None,
        };
    }
    if cmd {
        return match key {
            // Excalidraw: Ctrl+' shows / hides the grid (the last pattern
            // comes back).
            Key::Quote => state.doc.as_ref().filter(|d| d.board).map(|_| Action::ToggleBoardGrid),
            Key::O => Some(Action::OpenDialog),
            Key::S => Some(Action::Save),
            Key::N => Some(Action::NewNotebook {
                template: state.settings.default_template,
                size: state.settings.default_page_size,
                landscape: state.settings.default_landscape,
            }),
            Key::W => Some(Action::CloseDocument),
            Key::T => Some(Action::NewTab),
            Key::Tab | Key::PageDown => Some(Action::NextTab),
            Key::PageUp => Some(Action::PrevTab),
            Key::Q => Some(Action::Quit),
            Key::Z => Some(Action::Undo),
            Key::Y => Some(Action::Redo),
            Key::A => Some(Action::SelectAll),
            Key::D => Some(Action::Duplicate),
            Key::Plus | Key::Equals => Some(Action::ZoomIn),
            Key::Minus => Some(Action::ZoomOut),
            Key::Num0 => Some(Action::FitWidth),
            Key::Num1 => Some(Action::ZoomTo(1.0)),
            Key::Num2 => Some(Action::FitPage),
            Key::Comma => Some(Action::OpenSettings),
            Key::B => Some(Action::ToggleSidebar),
            Key::I => Some(Action::ToggleInspector),
            Key::E => Some(Action::ExportPngDialog),
            Key::F => Some(Action::OpenSearch),
            _ => None,
        };
    }
    if m.alt {
        return None;
    }
    // Excalidraw / Figma: Shift+1 shows everything, Shift+2 the selection.
    if m.shift && !repeat {
        match key {
            Key::Num1 => return Some(Action::FitContent),
            Key::Num2 => return Some(Action::FitSelection),
            _ => {}
        }
    }
    if repeat && !matches!(key, Key::PageDown | Key::PageUp | Key::ArrowDown | Key::ArrowUp) {
        return None;
    }
    // Board: Excalidraw's keys (numbers pick tools, H is the hand, Q locks).
    if state.doc.as_ref().is_some_and(|d| d.board) && !m.shift && !m.ctrl {
        let tool = match key {
            Key::Num1 | Key::V => Some(Tool::Select),
            Key::Num2 | Key::R => Some(Tool::Rect),
            Key::Num3 | Key::D => Some(Tool::Diamond),
            Key::Num4 | Key::O => Some(Tool::Ellipse),
            Key::Num5 | Key::A => Some(Tool::Arrow),
            Key::Num6 | Key::L => Some(Tool::Line),
            Key::Num7 | Key::P | Key::B => Some(Tool::Pen),
            Key::Num8 | Key::T => Some(Tool::Text),
            Key::Num0 | Key::E => Some(Tool::Eraser),
            Key::H => Some(Tool::Hand),
            _ => None,
        };
        if let Some(tool) = tool {
            return Some(Action::SetTool(tool));
        }
        if key == Key::Q {
            return Some(Action::ToggleToolLock);
        }
    }
    match key {
        // The settings window closes on Escape itself; keep the selection.
        Key::Escape if state.settings_window.open => None,
        Key::Escape => Some(Action::ClearSelection),
        Key::Delete | Key::Backspace => Some(Action::DeleteSelection),
        Key::V => Some(Action::SetTool(Tool::Select)),
        // B as in brush (Photoshop, Krita), P as in pen.
        Key::P | Key::B => Some(Action::SetTool(Tool::Pen)),
        Key::H => Some(Action::SetTool(Tool::Highlighter)),
        Key::E => Some(Action::SetTool(Tool::Eraser)),
        Key::T => Some(Action::SetTool(Tool::Text)),
        Key::L => Some(Action::SetTool(Tool::Line)),
        Key::A => Some(Action::SetTool(Tool::Arrow)),
        Key::R => Some(Action::SetTool(Tool::Rect)),
        Key::O => Some(Action::SetTool(Tool::Ellipse)),
        Key::D => Some(Action::SetTool(Tool::Diamond)),
        Key::M => Some(Action::SetTool(if m.shift { Tool::Area } else { Tool::Measure })),
        Key::X => Some(Action::SwapTool),
        Key::OpenBracket => Some(Action::ScaleWidth(1.0 / 1.25)),
        Key::CloseBracket => Some(Action::ScaleWidth(1.25)),
        Key::PageDown => Some(Action::NextPage),
        Key::PageUp => Some(Action::PrevPage),
        Key::Home => Some(Action::FirstPage),
        Key::End => Some(Action::LastPage),
        Key::F1 => Some(Action::OpenShortcuts),
        Key::F11 => Some(Action::ToggleFullscreen),
        Key::Tab => Some(Action::ToggleFocusMode),
        _ => {
            let n = match key {
                Key::Num1 => 1,
                Key::Num2 => 2,
                Key::Num3 => 3,
                Key::Num4 => 4,
                Key::Num5 => 5,
                Key::Num6 => 6,
                Key::Num7 => 7,
                Key::Num8 => 8,
                Key::Num9 => 9,
                _ => return None,
            };
            let palette = if state.tools.tool == Tool::Highlighter {
                &state.settings.highlighter_palette
            } else {
                &state.settings.pen_palette
            };
            palette.get(n - 1).copied().map(Action::SetColor)
        }
    }
}

/// Shortcut list for the cheat sheet: (group, [(keys, description)]).
pub fn cheatsheet() -> Vec<(&'static str, Vec<(&'static str, &'static str)>)> {
    vec![
        (
            tr("Dosya"),
            vec![
                ("Ctrl+O", tr("PDF aç")),
                ("Ctrl+N", tr("Yeni defter")),
                ("Ctrl+Shift+N", tr("Yeni tahta")),
                ("Ctrl+T", tr("Yeni sekme")),
                ("Ctrl+Tab / Ctrl+Shift+Tab", tr("Sonraki / önceki sekme")),
                ("Ctrl+S", tr("Kaydet")),
                ("Ctrl+Shift+S", tr("Farklı kaydet")),
                ("Ctrl+E", tr("Sayfayı PNG olarak dışa aktar")),
                ("Ctrl+W", tr("Belgeyi kapat")),
                ("Ctrl+Q", tr("Çıkış")),
            ],
        ),
        (
            tr("Araçlar"),
            vec![
                ("V", tr("Seçim")),
                ("P / B", tr("Kalem")),
                ("H", tr("Fosforlu kalem")),
                ("E", tr("Silgi")),
                ("T", tr("Metin")),
                ("L / A / R / O", tr("Çizgi / Ok / Dikdörtgen / Elips")),
                ("M", tr("Ölçü")),
                (tr("Boşluk (basılı)"), tr("Kaydır")),
                ("X", tr("Önceki araç")),
                ("1–9", tr("Paletten renk")),
                ("[ / ]", tr("İnce / kalın")),
                (tr("Ctrl + sağ tık sürükle"), tr("Kalınlığı ayarla")),
            ],
        ),
        (
            tr("Tahtada"),
            vec![
                ("1 2 3 4 5 6 7 8 0", tr("1–8, 0: Seç, dikdörtgen, eşkenar dörtgen, elips, ok, çizgi, kalem, metin, silgi")),
                ("H / Q", tr("El (kaydır) / araç kilidi")),
                ("Shift+1 / Shift+2", tr("Tüm çizimi / seçimi göster")),
                ("Ctrl+'", tr("Zemin desenini aç / kapat")),
            ],
        ),
        (
            tr("Düzen"),
            vec![
                ("Ctrl+Z", tr("Geri al")),
                ("Ctrl+Y / Ctrl+Shift+Z", tr("Yinele")),
                ("Ctrl+C / Ctrl+X / Ctrl+V", tr("Kopyala / Kes / Yapıştır")),
                ("Ctrl+D", tr("Çoğalt")),
                ("Ctrl+A", tr("Sayfadakilerin tümünü seç")),
                ("Del", tr("Seçileni sil")),
                ("Esc", tr("Seçimi kaldır")),
            ],
        ),
        (
            tr("Görünüm ve gezinme"),
            vec![
                ("Ctrl++ / Ctrl+-", tr("Yakınlaştır / uzaklaştır")),
                ("Ctrl+0", tr("Genişliğe sığdır")),
                ("Ctrl+1", "%100"),
                ("Ctrl+2", tr("Sayfaya sığdır")),
                ("Shift+1 / Shift+2", tr("Tüm çizimi / seçimi göster")),
                ("Ctrl+'", tr("Zemin desenini aç / kapat")),
                ("PgDn / PgUp", tr("Sonraki / önceki sayfa")),
                ("Home / End", tr("İlk / son sayfa")),
                ("Tab", tr("Odak modu")),
                ("F11", tr("Tam ekran")),
                ("Ctrl+B / Ctrl+I", tr("Sayfa paneli / özellikler")),
                ("Ctrl+,", tr("Ayarlar")),
                ("F1", tr("Kısayollar")),
            ],
        ),
    ]
}
