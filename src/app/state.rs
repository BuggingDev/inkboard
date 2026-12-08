// SPDX-License-Identifier: GPL-3.0-or-later
//! Application state shared by all UI components.
//!
//! UI code receives `&mut AppState`. Simple edits (changing the pen color,
//! toggling a panel) are done directly on the fields; anything that touches
//! files, the page list or needs a confirmation is requested by pushing an
//! [`Action`] with [`AppState::push`]. Actions are applied once per frame,
//! after all UI has run (see `app::actions`).

use egui::Color32;

use super::actions::Action;
use crate::autosave::AutoSaver;
use crate::canvas::paint::InkCache;
use crate::canvas::select::SelectTool;
use crate::canvas::text_edit::TextEditor;
use crate::canvas::tools::ToolEngine;
use crate::canvas::view::Viewport;
use crate::canvas::CanvasState;
use crate::compositor::Compositor;
use crate::icons;
use crate::input::{InputRouter, PenStatus};
use crate::model::{AnnotId, Annotation, Document, History};
use crate::render::{RenderManager, ThumbManager};
use crate::settings::{Settings, ThemeMode, ToolStyle};
use crate::ui::dialogs::Dialogs;
use crate::ui::inspector::InspectorState;
use crate::ui::pen_test::PenTestWindow;
use crate::ui::quick_menu::QuickMenu;
use crate::ui::settings_window::SettingsWindow;
use crate::ui::sidebar::SidebarState;
use crate::ui::toolbar::ToolbarState;
use crate::ui::welcome::WelcomeState;
use crate::i18n::tr;

/// Editing tools.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Tool {
    /// Click to select, drag on empty space for a lasso, drag a selection to
    /// move it, drag a handle to resize.
    Select,
    #[default]
    Pen,
    Highlighter,
    Eraser,
    /// Pan the page with the pen / mouse.
    Hand,
    Text,
    Line,
    Arrow,
    Rect,
    Ellipse,
    Measure,
    /// Rhombus (Excalidraw's diamond): a closed 4-point polygon.
    Diamond,
    /// Area measurement: lasso a region (Shift: rectangle).
    Area,
}

impl Tool {
    pub const ALL: [Tool; 13] = [
        Tool::Select,
        Tool::Pen,
        Tool::Highlighter,
        Tool::Eraser,
        Tool::Hand,
        Tool::Text,
        Tool::Line,
        Tool::Arrow,
        Tool::Rect,
        Tool::Ellipse,
        Tool::Measure,
        Tool::Diamond,
        Tool::Area,
    ];

    /// Shape tools grouped under one toolbar button.
    pub const SHAPES: [Tool; 7] = [Tool::Line, Tool::Arrow, Tool::Rect, Tool::Diamond, Tool::Ellipse, Tool::Measure, Tool::Area];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => tr("Seç"),
            Tool::Pen => tr("Kalem"),
            Tool::Highlighter => tr("Fosforlu kalem"),
            Tool::Eraser => tr("Silgi"),
            Tool::Hand => tr("El (kaydır)"),
            Tool::Text => tr("Metin"),
            Tool::Line => tr("Çizgi"),
            Tool::Arrow => tr("Ok"),
            Tool::Rect => tr("Dikdörtgen"),
            Tool::Ellipse => tr("Elips"),
            Tool::Measure => tr("Ölçü"),
            Tool::Diamond => tr("Eşkenar dörtgen"),
            Tool::Area => tr("Alan ölçümü"),
        }
    }

    /// MingCute glyph (line variant).
    pub fn icon(self) -> char {
        match self {
            Tool::Select => icons::SELECT,
            Tool::Pen => icons::PEN,
            Tool::Highlighter => icons::HIGHLIGHTER,
            Tool::Eraser => icons::ERASER,
            Tool::Hand => icons::HAND,
            Tool::Text => icons::TEXT,
            Tool::Line => icons::LINE,
            Tool::Arrow => icons::ARROW,
            Tool::Rect => icons::RECT,
            Tool::Ellipse => icons::ELLIPSE,
            Tool::Measure => icons::MEASURE,
            Tool::Diamond => icons::DIAMOND,
            Tool::Area => icons::AREA,
        }
    }

    /// MingCute glyph (filled variant, for the active tool). Falls back to
    /// the line icon where MingCute has no filled glyph.
    pub fn icon_active(self) -> char {
        match self {
            Tool::Select => icons::SELECT_FILL,
            Tool::Pen => icons::PEN_FILL,
            Tool::Highlighter => icons::HIGHLIGHTER_FILL,
            Tool::Eraser => icons::ERASER_FILL,
            Tool::Hand => icons::HAND_FILL,
            Tool::Text => icons::TEXT_FILL,
            Tool::Line => icons::LINE_FILL,
            Tool::Arrow => icons::ARROW_FILL,
            Tool::Rect => icons::RECT_FILL,
            Tool::Ellipse => icons::ELLIPSE_FILL,
            Tool::Measure => icons::MEASURE_FILL,
            Tool::Diamond => icons::DIAMOND_FILL,
            Tool::Area => icons::AREA_FILL,
        }
    }

    /// Single-key shortcut shown in tooltips (see `shortcuts`).
    pub fn shortcut(self) -> &'static str {
        match self {
            Tool::Select => "V",
            Tool::Pen => "P / B",
            Tool::Highlighter => "H",
            Tool::Eraser => "E",
            Tool::Hand => tr("Boşluk (basılı)"),
            Tool::Text => "T",
            Tool::Line => "L",
            Tool::Arrow => "A",
            Tool::Rect => "R",
            Tool::Ellipse => "O",
            Tool::Measure => "M",
            Tool::Diamond => "D",
            Tool::Area => "Shift+M",
        }
    }

    /// Tools that put ink on the page with a pen-like gesture.
    pub fn is_ink(self) -> bool {
        matches!(self, Tool::Pen | Tool::Highlighter)
    }

    pub fn is_shape(self) -> bool {
        Self::SHAPES.contains(&self)
    }
}

/// Current tool, with a "previous tool" for quick swapping (X key / express
/// key) and a temporary override while a key or stylus button is held.
#[derive(Clone, Debug, Default)]
pub struct ToolState {
    pub tool: Tool,
    pub previous: Tool,
    /// Overrides `tool` while set (Space held -> Hand, stylus button held ->
    /// Eraser, ...). Owners set and clear it every frame.
    pub temporary: Option<Tool>,
    /// Board (Excalidraw's lock, Q): keep a shape tool after drawing.
    /// Without it the board switches to Select with the new shape selected.
    pub lock: bool,
}

impl ToolState {
    pub fn effective(&self) -> Tool {
        self.temporary.unwrap_or(self.tool)
    }

    pub fn set(&mut self, tool: Tool) {
        if tool != self.tool {
            self.previous = self.tool;
            self.tool = tool;
        }
    }

    /// Swap with the previous tool.
    pub fn swap(&mut self) {
        std::mem::swap(&mut self.tool, &mut self.previous);
    }
}

/// Selected annotations. A selection lives on a single page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    pub page: usize,
    pub ids: Vec<AnnotId>,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn clear(&mut self) {
        self.ids.clear();
    }

    pub fn set(&mut self, page: usize, ids: Vec<AnnotId>) {
        self.page = page;
        self.ids = ids;
    }

    pub fn contains(&self, page: usize, id: AnnotId) -> bool {
        self.page == page && self.ids.contains(&id)
    }

    /// The single selected annotation, if exactly one is selected.
    pub fn single(&self) -> Option<(usize, AnnotId)> {
        (self.ids.len() == 1).then(|| (self.page, self.ids[0]))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusKind {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

/// One-line status message shown in the status bar (and as a toast in focus
/// mode).
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub text: String,
    pub kind: StatusKind,
    /// `AppState::time` when the message was set.
    pub at: f64,
}

impl Status {
    pub fn set(&mut self, kind: StatusKind, text: impl Into<String>, now: f64) {
        self.kind = kind;
        self.text = text.into();
        self.at = now;
    }
}

/// Everything the UI works with.
pub struct AppState {
    // --- document ---------------------------------------------------------
    pub doc: Option<Document>,
    pub history: History,
    pub selection: Selection,
    /// In-app clipboard for annotations (copy / cut / paste).
    pub clipboard: Vec<Annotation>,

    // --- tools & settings -------------------------------------------------
    pub tools: ToolState,
    pub settings: Settings,
    /// Set when `settings` changed; the app saves them (debounced).
    pub settings_changed: bool,

    // --- view -------------------------------------------------------------
    pub view: Viewport,
    pub focus_mode: bool,
    pub fullscreen: bool,
    /// Effective dark theme for this frame (resolved from `ThemeMode`).
    pub dark: bool,

    // --- frame info -------------------------------------------------------
    /// egui time (seconds) of the current frame.
    pub time: f64,
    pub status: Status,
    /// Pen / tablet status for this frame (copied from `input`).
    pub pen: PenStatus,
    /// Requested operations, applied after the UI pass.
    pub actions: Vec<Action>,
    /// Set once the user confirmed quitting; the next close request is not
    /// intercepted.
    pub allow_close: bool,

    // --- subsystems -------------------------------------------------------
    pub input: InputRouter,
    pub render: RenderManager,
    pub thumbs: ThumbManager,
    pub compositor: Compositor,
    pub autosave: AutoSaver,

    // --- component state --------------------------------------------------
    pub canvas: CanvasState,
    pub engine: ToolEngine,
    pub ink_cache: InkCache,
    pub text_editor: TextEditor,
    pub toolbar: ToolbarState,
    pub sidebar: SidebarState,
    pub inspector: InspectorState,
    pub settings_window: SettingsWindow,
    pub pen_test: PenTestWindow,
    pub dialogs: Dialogs,
    pub quick_menu: QuickMenu,
    pub welcome: WelcomeState,
    /// The other open documents (see `app::tabs`).
    pub tabs: crate::app::tabs::Tabs,
    /// Find text (Ctrl+F).
    pub search: crate::ui::search::SearchState,
    /// Saved stamps and signatures.
    pub stamps: crate::stamps::StampLibrary,
    pub ocr: crate::ocr::OcrJob,
    pub collab: crate::collab::Collab,
}

impl AppState {
    pub fn new(ctx: &egui::Context, settings: Settings) -> Self {
        let dark = matches!(settings.theme, ThemeMode::Dark);
        Self {
            doc: None,
            history: History::default(),
            selection: Selection::default(),
            clipboard: Vec::new(),
            tools: ToolState::default(),
            settings,
            settings_changed: false,
            view: Viewport::default(),
            focus_mode: false,
            fullscreen: false,
            dark,
            time: 0.0,
            status: Status { text: tr("Hazır.").into(), ..Default::default() },
            pen: PenStatus::default(),
            actions: Vec::new(),
            allow_close: false,
            input: InputRouter::new(ctx),
            render: RenderManager::new(ctx.clone()),
            thumbs: ThumbManager::new(ctx.clone()),
            compositor: Compositor::new(ctx.clone()),
            autosave: AutoSaver::default(),
            canvas: CanvasState::default(),
            engine: ToolEngine::default(),
            ink_cache: InkCache::default(),
            text_editor: TextEditor::default(),
            toolbar: ToolbarState::default(),
            sidebar: SidebarState::default(),
            inspector: InspectorState::default(),
            settings_window: SettingsWindow::default(),
            pen_test: PenTestWindow::default(),
            search: Default::default(),
            stamps: crate::stamps::StampLibrary::load(),
            ocr: Default::default(),
            collab: Default::default(),
            dialogs: Dialogs::default(),
            quick_menu: QuickMenu::default(),
            welcome: WelcomeState::default(),
            tabs: Default::default(),
        }
    }

    /// Queue an action (applied after the UI pass).
    pub fn push(&mut self, action: Action) {
        self.actions.push(action);
    }

    pub fn info(&mut self, text: impl Into<String>) {
        self.status.set(StatusKind::Info, text, self.time);
    }

    pub fn success(&mut self, text: impl Into<String>) {
        self.status.set(StatusKind::Success, text, self.time);
    }

    pub fn warn(&mut self, text: impl Into<String>) {
        self.status.set(StatusKind::Warning, text, self.time);
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.status.set(StatusKind::Error, text, self.time);
    }

    /// Mark settings as changed (saved by the app shortly after).
    pub fn settings_changed(&mut self) {
        self.settings_changed = true;
    }

    pub fn page_count(&self) -> usize {
        self.doc.as_ref().map(|d| d.pages.len()).unwrap_or(0)
    }

    /// Index of the page at the center of the viewport (0 without a
    /// document).
    pub fn current_page(&self) -> usize {
        self.view.current_page().min(self.page_count().saturating_sub(1))
    }

    /// Style of the pen or highlighter tool.
    pub fn ink_style(&self, highlighter: bool) -> ToolStyle {
        if highlighter { self.settings.highlighter } else { self.settings.pen }
    }

    /// Mutable style for a tool: pen, highlighter or (for every other tool)
    /// the shape style.
    pub fn style_mut(&mut self, tool: Tool) -> &mut ToolStyle {
        match tool {
            Tool::Highlighter => &mut self.settings.highlighter,
            Tool::Pen => &mut self.settings.pen,
            _ => &mut self.settings.shape,
        }
    }

    /// Opacity of `tool`'s style (text: always opaque).
    pub fn tool_opacity(&self, tool: Tool) -> f32 {
        match tool {
            Tool::Highlighter => self.settings.highlighter.opacity,
            Tool::Pen => self.settings.pen.opacity,
            Tool::Text => 1.0,
            _ => self.settings.shape.opacity,
        }
    }

    /// Color of the current tool (text tool: text color).
    pub fn tool_color(&self) -> Color32 {
        match self.tools.effective() {
            Tool::Highlighter => self.settings.highlighter.color,
            Tool::Pen => self.settings.pen.color,
            Tool::Text => self.settings.text_color,
            _ => self.settings.shape.color,
        }
    }

    /// The document is open and has unsaved changes.
    pub fn is_dirty(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.dirty)
    }

    /// Unsaved changes in any tab.
    pub fn any_dirty(&self) -> bool {
        self.is_dirty() || self.tabs.parked_docs().any(|d| d.dirty)
    }

    /// The `SelectTool` lives inside the tool engine; convenience accessor.
    pub fn select_tool(&mut self) -> &mut SelectTool {
        self.engine.select_mut()
    }
}
