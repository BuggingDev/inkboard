// SPDX-License-Identifier: GPL-3.0-or-later
//! Pen, mouse and touch input.
//!
//! The canvas needs *every* pen report, not one position per frame: the
//! XP-Pen Star G960S Plus sends ~220 reports per second while the screen
//! refreshes at 60 Hz, so sampling once per frame turns fast strokes into
//! polygons. [`InputRouter::collect`] turns everything that happened since
//! the previous frame into an ordered list of [`PointerSample`]s.
//!
//! Where the data comes from:
//!
//! * **Positions** always come from egui's raw events of the frame
//!   (`PointerMoved`, `PointerButton`, `Touch`). winit reports every
//!   coalesced motion event, so these are full-rate and sub-pixel.
//! * **Windows** (Windows Ink / `WM_POINTER`): winit turns pen reports into
//!   `Touch` events with `force` = pressure (0..1). egui also synthesizes
//!   pointer events for the first touch; when pen `Touch` events are present
//!   those synthesized events are ignored. Tilt, barrel, eraser and inverted
//!   flags are read with `GetPointerPenInfo` ([`windows::pen_info`]) using
//!   the touch id (= Windows pointer id).
//! * **Linux X11 / XWayland**: the stylus moves the normal X pointer, so
//!   positions arrive as `PointerMoved`/`PointerButton`. Pressure, tilt,
//!   stylus buttons and the eraser end come from the XInput2 raw-event
//!   listener ([`linux_x11::X11PenListener`]), which runs on its own thread
//!   and queues one [`linux_x11::RawPenEvent`] per device report. The raw
//!   events of a frame are paired with the frame's pointer events in order:
//!   the k-th of N pointer samples gets the pressure of the raw motion event
//!   at index round(k * (M - 1) / (N - 1)) of the M pen motion events
//!   received in the same frame (both streams are produced by the same X
//!   server events, in the same order; the pairing error is below one frame
//!   and pressure changes smoothly).
//! * **Native Wayland** (`INKBOARD_NATIVE_WAYLAND=1`): no tablet protocol in
//!   winit, the pen behaves like a mouse (no pressure).
//!
//! Stylus side buttons: X11 maps the lower button to button 2 (middle) and
//! the upper one to button 3 (right); Windows reports the barrel button as a
//! pen flag. Both end up in [`PointerSample::buttons`]. The eraser end of
//! the stylus is reported as [`DeviceKind::Eraser`].
//!
//! # Sample contract (relied on by the canvas)
//!
//! * Stylus samples (`Pen` / `Eraser`): `Down` / `Up` are emitted **only**
//!   for tip contact, always with `button == Primary`. Side buttons never
//!   produce `Down` / `Up` (on X11 the middle/right mouse button events the
//!   X server generates for them are swallowed); they are reported in
//!   `buttons` on every sample. When a side button changes state, an extra
//!   sample at the current position is emitted (`Hover` when not touching,
//!   `Move` when touching), so consumers see the edge immediately.
//! * Mouse samples: `Down` / `Up` for every mouse button (`Primary`,
//!   `Secondary`, `Middle`), `buttons == 0`, `pressure == None`.
//! * Touch samples (fingers): `Down` / `Move` / `Up` per finger id, only for
//!   the first finger (multi-finger gestures arrive as egui zoom/scroll
//!   deltas). With `Settings::palm_rejection`, touches are dropped while a
//!   stylus is in range and for 500 ms after it left.
//! * A sequence is always well formed: `Down`, `Move`*, then `Up` or
//!   `Cancel`; no `Move` without a preceding `Down`; a new `Down` never
//!   arrives while another contact is active (the old one is cancelled
//!   first). On focus loss the active contact is cancelled.
//! * `t` increases monotonically within and across frames.

pub mod linux_x11;
pub mod windows;

use egui::{Pos2, Vec2};

use crate::i18n::{tr, tr_in, trf, Lang};
use crate::settings::Settings;

/// What produced a sample.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DeviceKind {
    #[default]
    Mouse,
    /// Stylus tip.
    Pen,
    /// Eraser end of the stylus (or eraser mode button).
    Eraser,
    /// Finger on a touch screen.
    Touch,
}

impl DeviceKind {
    pub fn is_stylus(self) -> bool {
        matches!(self, DeviceKind::Pen | DeviceKind::Eraser)
    }

    pub fn label(self) -> &'static str {
        match self {
            DeviceKind::Mouse => tr("Fare"),
            DeviceKind::Pen => tr("Kalem"),
            DeviceKind::Eraser => tr("Kalem silgisi"),
            DeviceKind::Touch => tr("Dokunma"),
        }
    }
}

/// Phase of a sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Moving without contact (pen hovering within ~10 mm, mouse without a
    /// pressed button).
    Hover,
    /// Contact started (tip touched, mouse button / finger down).
    Down,
    /// Moving in contact.
    Move,
    /// Contact ended. The sample carries the last position.
    Up,
    /// Contact aborted (focus lost, pointer left). Treat like `Up` without
    /// committing gestures that need a clean end.
    Cancel,
}

/// Stylus lower side button held ([`PointerSample::buttons`]).
pub const BTN_LOWER: u8 = 1;
/// Stylus upper side button held.
pub const BTN_UPPER: u8 = 2;

/// One input report.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerSample {
    /// Screen position in egui points.
    pub pos: Pos2,
    pub phase: Phase,
    pub device: DeviceKind,
    /// Device-normalized pressure 0..1 *before* the user's pressure curve.
    /// `None` for devices without pressure (mouse) or when unknown.
    pub pressure: Option<f32>,
    /// Tilt in degrees (x, y), when reported.
    pub tilt: Option<Vec2>,
    /// Stylus side buttons held (`BTN_LOWER | BTN_UPPER`).
    pub buttons: u8,
    /// Which button started / ended contact for `Down` / `Up`: `Primary`
    /// for the pen tip and touches, the mouse button for mouse samples.
    /// `Primary` (and meaningless) for other phases.
    pub button: egui::PointerButton,
    /// Seconds (egui time). Samples within a frame get interpolated times
    /// between the previous and the current frame time.
    pub t: f64,
}

/// All input of one frame.
#[derive(Clone, Debug, Default)]
pub struct PenFrame {
    /// Ordered samples since the previous frame.
    pub samples: Vec<PointerSample>,
    /// Latest pointer position (hovering or in contact) with its device,
    /// for the brush cursor. `None` when the pointer left the window or the
    /// pen left the tablet's range.
    pub hover: Option<(Pos2, DeviceKind)>,
    /// A contact (pen tip, mouse button, finger) is active at the end of
    /// the frame.
    pub in_contact: bool,
    /// A stylus is in proximity of the tablet (hovering or touching).
    pub pen_in_range: bool,
    /// Stylus side buttons currently held.
    pub buttons: u8,
}

/// Pen / tablet status for the status bar and the tablet test window.
#[derive(Clone, Debug, Default)]
pub struct PenStatus {
    /// Input backend in use, e.g. "X11 XInput2", "Windows Ink".
    pub backend: String,
    /// Names of detected pen devices.
    pub devices: Vec<String>,
    /// A device with a pressure axis was found / pressure was seen.
    pub pressure_available: bool,
    pub last_device: DeviceKind,
    pub last_pressure: Option<f32>,
    pub last_tilt: Option<Vec2>,
    pub buttons: u8,
    pub in_range: bool,
    /// Measured pen report rate over the last second (Hz).
    pub report_rate_hz: f32,
    /// Problem worth telling the user about (Turkish), e.g. native Wayland
    /// without pressure, no pen device found.
    pub warning: Option<String>,
}

//// Collects per-frame input from egui and the platform pen backend.
pub struct InputRouter {
    #[cfg(target_os = "linux")]
    x11: Option<linux_x11::X11PenListener>,
    /// Mirror of egui-winit's `pointer_touch_id`: the touch that egui turns
    /// into synthesized pointer events.
    egui_touch_ptr: Option<u64>,
    /// Synthesized pointer events expected right after a touch event.
    skip: Vec<SkipKind>,
    /// Device of each touch id seen (pen or finger).
    touch_kinds: Vec<(u64, DeviceKind)>,
    /// Touch id (finger or Windows pen) currently in contact, updated while
    /// events are read (the sanitizer only runs after the event loop).
    touch_open: Option<u64>,
    /// A mouse button contact is open (scan-time tracking).
    mouse_open: bool,
    /// Stylus side buttons whose press was hidden from egui (X11): their
    /// release is hidden too.
    side_swallowed: u8,
    /// Samples read by [`Self::preprocess`] for this frame.
    prepared: Option<Vec<Pending>>,
    sanitizer: Sanitizer,
    last_time: f64,
    last_t: f64,
    hover: Option<(Pos2, DeviceKind)>,
    buttons: u8,
    /// egui time of the latest stylus report.
    pen_seen: f64,
    /// Windows pointer id of the pen in range.
    pen_id: Option<u64>,
    pen_eraser: bool,
    last_pressure: Option<f32>,
    last_tilt: Option<Vec2>,
    /// Linux: the latest raw reports came from a pen device.
    linux_pen_active: bool,
    rate_count: u32,
    rate_since: f64,
    contacts_without_pressure: u32,
    pressure_seen: bool,
    devices_refreshed: f64,
    status: PenStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SkipKind {
    Moved,
    Button,
    Gone,
}

/// Seconds after the last stylus report during which the pen counts as in
/// range (X11 has no proximity events; a still, hovering pen is silent).
const PEN_RANGE_TIMEOUT: f64 = 1.5;
/// Windows: winit turns every coalesced report of a pointer message into its
/// own `Touch` event, but stamps all of them with the newest pressure
/// (`GetPointerPenInfo`). The pen reports coalesced into the last message
/// of each pointer are still available (`GetPointerPenInfoHistory`); they
/// belong to that pointer's last `Touch` events of the frame, oldest first.
/// Returns (event index, pressure) for contact samples.
#[cfg(target_os = "windows")]
fn coalesced_pressures(events: &[egui::Event]) -> Vec<(usize, f32)> {
    let mut ids: Vec<u64> = Vec::new();
    for e in events {
        if let egui::Event::Touch { id, .. } = e {
            if !ids.contains(&id.0) {
                ids.push(id.0);
            }
        }
    }
    let mut out = Vec::new();
    for id in ids {
        let history = windows::pen_history(id as u32, 128);
        if history.len() < 2 {
            continue;
        }
        let indices: Vec<usize> = events
            .iter()
            .enumerate()
            .filter_map(|(i, e)| match e {
                egui::Event::Touch { id: tid, phase: egui::TouchPhase::Start | egui::TouchPhase::Move, .. }
                    if tid.0 == id =>
                {
                    Some(i)
                }
                _ => None,
            })
            .collect();
        let pressures: Vec<Option<f32>> =
            history.iter().map(|h| h.pressure.filter(|p| h.in_contact && p.is_finite())).collect();
        out.extend(align_tail(&indices, &pressures));
    }
    out
}

/// Pair the last entries of `indices` with the last entries of `values`
/// (both oldest first); entries without a value are skipped.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn align_tail(indices: &[usize], values: &[Option<f32>]) -> Vec<(usize, f32)> {
    let k = indices.len().min(values.len());
    indices[indices.len() - k..]
        .iter()
        .zip(&values[values.len() - k..])
        .filter_map(|(&i, v)| v.map(|p| (i, p.clamp(0.0, 1.0))))
        .collect()
}

/// Palm rejection: ignore fingers this long after the pen was seen.
const PALM_TIMEOUT: f64 = 0.5;

impl InputRouter {
    /// Create the router and start the platform pen backend (the XInput2
    /// listener thread on Linux/X11).
    pub fn new(ctx: &egui::Context) -> Self {
        let _ = ctx;
        let mut status = PenStatus::default();
        #[cfg(target_os = "linux")]
        let x11 = {
            let wayland_native = std::env::var_os("DISPLAY").is_none_or(|v| v.is_empty());
            if wayland_native {
                // `backend` stays a Turkish key; the UI translates it.
                status.backend = "Wayland (yerel)".into();
                status.warning = Some(
                    tr("Yerel Wayland oturumu: kalem basıncı ve kalem düğmeleri yok. INKBOARD_NATIVE_WAYLAND ayarını kaldırıp XWayland ile başlatın.")
                        .into(),
                );
                None
            } else {
                let xwayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
                status.backend = if xwayland { "XWayland XInput2".into() } else { "X11 XInput2".into() };
                Some(linux_x11::X11PenListener::start(ctx.clone()))
            }
        };
        #[cfg(target_os = "windows")]
        {
            status.backend = "Windows Ink".into();
            status.devices = windows::pen_devices();
            status.pressure_available = !status.devices.is_empty();
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            status.backend = "Fare".into();
        }
        Self {
            #[cfg(target_os = "linux")]
            x11,
            egui_touch_ptr: None,
            skip: Vec::new(),
            touch_kinds: Vec::new(),
            touch_open: None,
            mouse_open: false,
            side_swallowed: 0,
            prepared: None,
            sanitizer: Sanitizer::default(),
            last_time: 0.0,
            last_t: 0.0,
            hover: None,
            buttons: 0,
            pen_seen: f64::NEG_INFINITY,
            pen_id: None,
            pen_eraser: false,
            last_pressure: None,
            last_tilt: None,
            linux_pen_active: false,
            rate_count: 0,
            rate_since: 0.0,
            contacts_without_pressure: 0,
            pressure_seen: false,
            devices_refreshed: 0.0,
            status,
        }
    }

    /// Give the backend the native window (Windows: disable press-and-hold
    /// right click and pen feedback visuals on our HWND).
    pub fn attach(&mut self, cc: &eframe::CreationContext<'_>) {
        #[cfg(target_os = "windows")]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(handle) = cc.window_handle() {
                if let RawWindowHandle::Win32(h) = handle.as_raw() {
                    if let Err(e) = windows::configure_window(h.hwnd.get()) {
                        log::warn!("pen feedback not fully disabled: {e}");
                    }
                }
            }
        }
        #[cfg(not(target_os = "windows"))]
        let _ = cc;
    }

    /// Read this frame's raw input before egui sees it; call from
    /// `eframe::App::raw_input_hook`. On X11 the pointer button events the
    /// server generates for stylus side buttons are removed, so egui widgets
    /// never take them for right / middle clicks (context menus, PRIMARY
    /// paste). [`Self::collect`] then uses the samples read here.
    pub fn preprocess(&mut self, raw: &mut egui::RawInput, settings: &Settings) {
        let now = raw.time.unwrap_or(self.last_time);
        let (pending, swallow) = self.scan(&raw.events, now, settings);
        if !swallow.is_empty() {
            let mut index = 0usize;
            raw.events.retain(|_| {
                let keep = !swallow.contains(&index);
                index += 1;
                keep
            });
        }
        self.prepared = Some(pending);
    }

    /// Build the [`PenFrame`] for this frame. Call exactly once per frame,
    /// after [`Self::preprocess`] (alone it reads egui's events itself, but
    /// then side buttons are not hidden from egui).
    pub fn collect(&mut self, ctx: &egui::Context, settings: &Settings) -> PenFrame {
        let now = ctx.input(|i| i.time);
        let pending = match self.prepared.take() {
            Some(p) => p,
            None => {
                let events = ctx.input(|i| i.raw.events.clone());
                self.scan(&events, now, settings).0
            }
        };

        #[cfg(target_os = "windows")]
        self.windows_frame_end(now);

        // Assign times, then make the sequence well formed.
        let times = interpolate_times(self.last_time, now, pending.len(), self.last_t);
        let mut frame = PenFrame::default();
        for (p, t) in pending.into_iter().zip(times) {
            self.last_t = t;
            self.sanitizer.push(p, t, &mut frame.samples);
        }
        self.last_time = now;

        for s in &frame.samples {
            if s.device.is_stylus() {
                self.status.last_device = s.device;
                if matches!(s.phase, Phase::Down | Phase::Move) {
                    if let Some(p) = s.pressure {
                        self.status.last_pressure = Some(p);
                        if p > 0.0 {
                            self.pressure_seen = true;
                        }
                    }
                }
                if s.tilt.is_some() {
                    self.status.last_tilt = s.tilt;
                }
                if s.phase == Phase::Up && !self.pressure_seen {
                    self.contacts_without_pressure += 1;
                }
            } else if s.phase == Phase::Down {
                self.status.last_device = s.device;
            }
            self.hover = match s.phase {
                Phase::Cancel => None,
                _ => Some((s.pos, s.device)),
            };
        }

        let pen_in_range = now - self.pen_seen < PEN_RANGE_TIMEOUT;
        if !pen_in_range && self.hover.is_some_and(|(_, d)| d.is_stylus()) && !self.sanitizer.is_active() {
            self.hover = None;
        }
        frame.hover = self.hover;
        frame.pen_in_range = pen_in_range;
        frame.buttons = self.buttons;
        frame.in_contact = self.sanitizer.is_active();
        self.update_status(now, pen_in_range);
        if pen_in_range && self.hover.is_some() {
            ctx.request_repaint();
        }
        frame
    }

    pub fn status(&self) -> PenStatus {
        self.status.clone()
    }

    /// Turn egui events into pending samples. Returns the samples and the
    /// indices of the events egui must not see.
    fn scan(&mut self, events: &[egui::Event], now: f64, settings: &Settings) -> (Vec<Pending>, Vec<usize>) {
        let mut pending: Vec<Pending> = Vec::new();
        let mut swallow: Vec<usize> = Vec::new();

        #[cfg(target_os = "linux")]
        let mut linux: Option<LinuxFrame> = {
            let n = events
                .iter()
                .filter(|e| {
                    matches!(
                        e,
                        egui::Event::PointerMoved(_)
                            | egui::Event::PointerButton { button: egui::PointerButton::Primary, .. }
                    )
                })
                .count();
            Some(self.linux_frame_start(n))
        };
        #[cfg(not(target_os = "linux"))]
        let mut linux: Option<LinuxFrame> = None;

        #[cfg(target_os = "windows")]
        let coalesced = coalesced_pressures(events);
        #[cfg(not(target_os = "windows"))]
        let coalesced: Vec<(usize, f32)> = Vec::new();

        for (index, ev) in events.iter().enumerate() {
            if let Some(kind) = skip_kind(ev) {
                if self.consume_skip(kind) {
                    continue;
                }
            }
            match ev {
                egui::Event::Touch { id, phase, pos, force, .. } => {
                    let force = coalesced.iter().find(|(i, _)| *i == index).map(|(_, p)| *p).or(*force);
                    self.on_touch(id.0, *phase, *pos, force, settings, now, &mut pending);
                }
                egui::Event::PointerMoved(pos) => {
                    self.on_pointer_moved(*pos, now, linux.as_mut(), &mut pending);
                }
                egui::Event::PointerButton { pos, button, pressed, .. } => {
                    if self.on_pointer_button(*pos, *button, *pressed, now, linux.as_mut(), &mut pending) {
                        swallow.push(index);
                    }
                }
                egui::Event::MiddleClickPaste { .. } => {
                    // Pushed right after the middle press it belongs to.
                    if index > 0 && swallow.last() == Some(&(index - 1)) {
                        swallow.push(index);
                    }
                }
                egui::Event::PointerGone => {
                    if self.touch_open.is_none() && !self.sanitizer.is_active() {
                        self.hover = None;
                    }
                }
                egui::Event::WindowFocused(false) => {
                    pending.push(Pending::cancel());
                    self.touch_open = None;
                    self.mouse_open = false;
                    self.buttons = 0;
                    self.side_swallowed = 0;
                }
                _ => {}
            }
        }
        self.skip.clear();

        #[cfg(target_os = "linux")]
        if let Some(l) = linux.as_ref() {
            self.linux_frame_end(l, now);
        }
        (pending, swallow)
    }

    // --- event handlers -------------------------------------------------------

    fn consume_skip(&mut self, kind: SkipKind) -> bool {
        // Expected synthesized events may be optional (egui-winit omits the
        // button release when it has no pointer position): skip forward to
        // the first matching expectation.
        if let Some(i) = self.skip.iter().position(|k| *k == kind) {
            self.skip.drain(..=i);
            true
        } else {
            self.skip.clear();
            false
        }
    }

    fn touch_device(&mut self, id: u64, phase: egui::TouchPhase) -> DeviceKind {
        if let Some((_, d)) = self.touch_kinds.iter().find(|(i, _)| *i == id) {
            return *d;
        }
        #[cfg(target_os = "windows")]
        let device = windows::pointer_kind(id as u32).map(|k| match k {
            windows::PointerKind::Pen => DeviceKind::Pen,
            _ => DeviceKind::Touch,
        });
        #[cfg(not(target_os = "windows"))]
        let device: Option<DeviceKind> = None;
        // Fingers cannot hover: a move without a contact is a pen.
        let device = device.unwrap_or(if phase == egui::TouchPhase::Move && self.touch_open != Some(id) {
            DeviceKind::Pen
        } else {
            DeviceKind::Touch
        });
        if self.touch_kinds.len() > 32 {
            self.touch_kinds.remove(0);
        }
        self.touch_kinds.push((id, device));
        device
    }

    #[allow(clippy::too_many_arguments)]
    fn on_touch(
        &mut self,
        id: u64,
        phase: egui::TouchPhase,
        pos: Pos2,
        force: Option<f32>,
        settings: &Settings,
        now: f64,
        out: &mut Vec<Pending>,
    ) {
        // Mirror egui-winit: which pointer events did it synthesize?
        let synthesized = self.egui_touch_ptr.is_none() || self.egui_touch_ptr == Some(id);
        if synthesized {
            self.skip.clear();
            match phase {
                egui::TouchPhase::Start => {
                    self.egui_touch_ptr = Some(id);
                    self.skip.extend([SkipKind::Moved, SkipKind::Button]);
                }
                egui::TouchPhase::Move => self.skip.push(SkipKind::Moved),
                egui::TouchPhase::End => {
                    self.egui_touch_ptr = None;
                    self.skip.extend([SkipKind::Button, SkipKind::Gone]);
                }
                egui::TouchPhase::Cancel => {
                    self.egui_touch_ptr = None;
                    self.skip.push(SkipKind::Gone);
                }
            }
        }

        let mut device = self.touch_device(id, phase);
        let mut pressure = force.filter(|f| f.is_finite()).map(|f| f.clamp(0.0, 1.0));
        #[allow(unused_mut)]
        let mut tilt = None;
        if device == DeviceKind::Pen {
            self.pen_seen = now;
            self.pen_id = Some(id);
            self.rate_count += 1;
            #[cfg(target_os = "windows")]
            if let Some(info) = windows::pen_info(id as u32) {
                self.pen_eraser = info.eraser || info.inverted;
                let lower = if info.barrel { BTN_LOWER } else { 0 };
                if lower != self.buttons && phase == egui::TouchPhase::Move {
                    out.push(Pending::edge(pos, self.stylus_kind(), lower));
                }
                self.buttons = lower;
                tilt = info.tilt.map(|(x, y)| Vec2::new(x, y));
                if pressure.is_none() && info.in_contact {
                    pressure = info.pressure;
                }
            }
            if self.pen_eraser {
                device = DeviceKind::Eraser;
            }
            if tilt.is_some() {
                self.last_tilt = tilt;
            }
        } else if settings.palm_rejection && now - self.pen_seen < PALM_TIMEOUT {
            // Palm or finger while writing: ignore it, but end a finger
            // contact that was already running.
            if self.touch_open == Some(id) {
                self.touch_open = None;
                out.push(Pending::cancel());
            }
            return;
        }

        let stylus = device.is_stylus();
        let phase = match phase {
            egui::TouchPhase::Start => {
                if !stylus && self.touch_open.is_some() {
                    return; // only the first finger draws
                }
                self.touch_open = Some(id);
                Phase::Down
            }
            egui::TouchPhase::Move => {
                if self.touch_open == Some(id) {
                    Phase::Move
                } else if stylus {
                    Phase::Hover
                } else {
                    return; // a second finger: multi-touch gestures are egui's job
                }
            }
            egui::TouchPhase::End => {
                if self.touch_open != Some(id) {
                    return;
                }
                self.touch_open = None;
                Phase::Up
            }
            egui::TouchPhase::Cancel => {
                if self.touch_open != Some(id) {
                    return;
                }
                self.touch_open = None;
                Phase::Cancel
            }
        };
        if stylus && phase == Phase::Hover && self.mouse_open {
            // A mouse button is held while the pen hovers (the tablet driver
            // maps a pen button to a mouse click): the pen moves that mouse.
            out.push(Pending {
                pos,
                phase: Phase::Move,
                device: DeviceKind::Mouse,
                pressure: None,
                tilt: None,
                buttons: 0,
                button: egui::PointerButton::Primary,
                touch: None,
            });
            return;
        }
        if stylus && phase == Phase::Hover {
            pressure = None;
        } else if stylus && pressure.is_some() {
            self.last_pressure = pressure;
        }
        out.push(Pending {
            pos,
            phase,
            device,
            pressure: if stylus { pressure } else { None },
            tilt: if stylus { tilt.or(self.last_tilt) } else { None },
            buttons: if stylus { self.buttons } else { 0 },
            button: egui::PointerButton::Primary,
            touch: Some(id),
        });
    }

    fn stylus_kind(&self) -> DeviceKind {
        if self.pen_eraser { DeviceKind::Eraser } else { DeviceKind::Pen }
    }

    fn on_pointer_moved(&mut self, pos: Pos2, now: f64, linux: Option<&mut LinuxFrame>, out: &mut Vec<Pending>) {
        // While a Windows pen is in range, Windows may still move the mouse
        // cursor; those moves are not mouse input.
        if cfg!(target_os = "windows") && now - self.pen_seen < 0.3 {
            return;
        }
        let mut sample = Pending {
            pos,
            phase: Phase::Move,
            device: DeviceKind::Mouse,
            pressure: None,
            tilt: None,
            buttons: 0,
            button: egui::PointerButton::Primary,
            touch: None,
        };
        if let Some(l) = linux {
            if self.linux_pen_active {
                let (p, t, eraser) = l.next_pen_values(self.last_pressure, self.last_tilt, self.pen_eraser);
                self.pen_eraser = eraser;
                sample.device = self.stylus_kind();
                sample.pressure = p;
                sample.tilt = t;
                sample.buttons = self.buttons;
                self.pen_seen = now;
            }
        }
        out.push(sample);
    }

    /// Returns `true` when the event is a stylus side button that egui must
    /// not see.
    fn on_pointer_button(
        &mut self,
        pos: Pos2,
        button: egui::PointerButton,
        pressed: bool,
        now: f64,
        linux: Option<&mut LinuxFrame>,
        out: &mut Vec<Pending>,
    ) -> bool {
        // X11: the server turns the stylus side buttons into buttons 2 / 3.
        let side = match button {
            egui::PointerButton::Middle => BTN_LOWER,
            egui::PointerButton::Secondary => BTN_UPPER,
            _ => 0,
        };
        if side != 0 {
            let pen_side =
                if pressed { linux.is_some() && self.linux_pen_active } else { self.side_swallowed & side != 0 };
            if pen_side {
                // Never a contact: new button state + an edge sample.
                if pressed {
                    self.buttons |= side;
                    self.side_swallowed |= side;
                } else {
                    self.buttons &= !side;
                    self.side_swallowed &= !side;
                }
                self.pen_seen = now;
                out.push(Pending::edge(pos, self.stylus_kind(), self.buttons));
                return true;
            }
        }
        // A primary press while a pen / finger contact is open would cancel
        // that contact: it can only be a duplicate of the touch.
        if button == egui::PointerButton::Primary && self.touch_open.is_some() {
            return false;
        }
        let mut sample = Pending {
            pos,
            phase: if pressed { Phase::Down } else { Phase::Up },
            device: DeviceKind::Mouse,
            pressure: None,
            tilt: None,
            buttons: 0,
            button,
            touch: None,
        };
        if let Some(l) = linux {
            if self.linux_pen_active && button == egui::PointerButton::Primary {
                let (p, t, eraser) = l.next_pen_values(self.last_pressure, self.last_tilt, self.pen_eraser);
                self.pen_eraser = eraser;
                sample.device = self.stylus_kind();
                // Contact pressure from the raw press itself when it arrived
                // in this frame; the release keeps the last contact pressure
                // (tapering is the ink engine's job).
                sample.pressure = if pressed { l.take_press_pressure().or(p) } else { None };
                sample.tilt = t;
                sample.buttons = self.buttons;
                self.pen_seen = now;
            }
        }
        if sample.device == DeviceKind::Mouse {
            self.mouse_open = pressed;
        }
        out.push(sample);
        false
    }

    // --- platform frame hooks -------------------------------------------------

    /// Drain the XInput2 queue. Does not mark the pen as seen: on X11 raw
    /// events are global (the pen may be used in another window); only
    /// pointer events over our window do.
    #[cfg(target_os = "linux")]
    fn linux_frame_start(&mut self, pointer_events: usize) -> LinuxFrame {
        let raw = self.x11.as_ref().map(|x| x.drain()).unwrap_or_default();
        let mut frame = LinuxFrame { n: pointer_events, ..Default::default() };
        let newest = raw.last().map(|e| e.time_ms);
        for e in raw {
            // Ignore stale reports (the queue fills while the app is idle).
            if let Some(n) = newest {
                if n.wrapping_sub(e.time_ms) > 150 {
                    continue;
                }
            }
            if !e.is_pen {
                if e.kind == linux_x11::RawKind::Motion {
                    self.linux_pen_active = false;
                }
                continue;
            }
            self.linux_pen_active = true;
            let tilt = e.tilt.map(|(x, y)| Vec2::new(x, y));
            match e.kind {
                linux_x11::RawKind::Motion => {
                    self.rate_count += 1;
                    frame.motions.push((e.pressure, tilt, e.eraser));
                }
                linux_x11::RawKind::Press(1) if frame.press_pressure.is_none() => {
                    frame.press_pressure = e.pressure;
                }
                _ => {}
            }
            frame.newest = Some((e.pressure, tilt, e.eraser));
        }
        frame
    }

    #[cfg(target_os = "linux")]
    fn linux_frame_end(&mut self, frame: &LinuxFrame, now: f64) {
        if let Some((p, t, eraser)) = frame.newest {
            if p.is_some() {
                self.last_pressure = p;
            }
            if t.is_some() {
                self.last_tilt = t;
            }
            self.pen_eraser = eraser;
        }
        if now - self.devices_refreshed < 1.0 {
            return;
        }
        self.devices_refreshed = now;
        if let Some(x11) = &self.x11 {
            let st = x11.status();
            self.status.devices = st.devices.iter().map(|d| d.name.clone()).collect();
            self.status.pressure_available = st.devices.iter().any(|d| d.pressure);
            if let Some(err) = st.error {
                self.status.warning = Some(trf("Kalem dinleyicisi çalışmıyor: {}", &[&err]));
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn windows_frame_end(&mut self, now: f64) {
        // The pen left the tablet's range when Windows forgot its pointer.
        if let Some(id) = self.pen_id {
            if now - self.pen_seen > 0.15 && self.touch_open != Some(id) && windows::pen_info(id as u32).is_none() {
                self.pen_id = None;
                self.pen_seen = f64::NEG_INFINITY;
                self.buttons = 0;
                self.touch_kinds.retain(|(i, _)| *i != id);
            }
        }
        if now - self.devices_refreshed > 5.0 {
            self.devices_refreshed = now;
            self.status.devices = windows::pen_devices();
            if !self.status.devices.is_empty() {
                self.status.pressure_available = true;
            }
        }
    }

    fn update_status(&mut self, now: f64, pen_in_range: bool) {
        self.status.in_range = pen_in_range;
        self.status.buttons = self.buttons;
        let elapsed = now - self.rate_since;
        if elapsed >= 0.5 {
            if self.rate_count > 0 {
                let hz = (self.rate_count as f64 / elapsed) as f32;
                self.status.report_rate_hz =
                    if self.status.report_rate_hz > 0.0 { self.status.report_rate_hz * 0.5 + hz * 0.5 } else { hz };
            }
            self.rate_count = 0;
            self.rate_since = now;
        }
        const NO_PRESSURE: &str = "Basınç algılanmadı";
        if self.pressure_seen {
            self.status.pressure_available = true;
            // The warning was written in whatever language was active then.
            let ours = |w: &str| Lang::ALL.iter().any(|l| w.starts_with(tr_in(*l, NO_PRESSURE)));
            if self.status.warning.as_deref().is_some_and(ours) {
                self.status.warning = None;
            }
        } else if self.contacts_without_pressure >= 3 && self.status.warning.is_none() {
            self.status.warning = Some(if cfg!(target_os = "windows") {
                trf("{}: XP-Pen sürücüsünde “Windows Ink” seçeneğini açın.", &[&tr(NO_PRESSURE)])
            } else {
                trf("{}: tablet sürücüsünü ve X11/XWayland oturumunu kontrol edin.", &[&tr(NO_PRESSURE)])
            });
        }
    }
}

/// The synthesized-event kind an egui event would match.
fn skip_kind(ev: &egui::Event) -> Option<SkipKind> {
    match ev {
        egui::Event::PointerMoved(_) => Some(SkipKind::Moved),
        egui::Event::PointerButton { .. } => Some(SkipKind::Button),
        egui::Event::PointerGone => Some(SkipKind::Gone),
        _ => None,
    }
}

/// Per-frame Linux pen data: the raw pen motion reports of the frame, paired
/// with the frame's `n` pointer events by [`pair_index`].
#[derive(Default)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct LinuxFrame {
    motions: Vec<(Option<f32>, Option<Vec2>, bool)>,
    n: usize,
    k: usize,
    /// Pressure carried by the frame's first raw tip press.
    press_pressure: Option<f32>,
    /// Values of the newest pen report of the frame.
    newest: Option<(Option<f32>, Option<Vec2>, bool)>,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl LinuxFrame {
    /// Pressure, tilt and eraser flag for the next pen pointer event.
    fn next_pen_values(
        &mut self,
        last_p: Option<f32>,
        last_t: Option<Vec2>,
        last_eraser: bool,
    ) -> (Option<f32>, Option<Vec2>, bool) {
        let m = self.motions.len();
        if m == 0 {
            return (last_p, last_t, last_eraser);
        }
        let i = pair_index(self.k, self.n.max(1), m).min(m - 1);
        self.k += 1;
        let (p, t, e) = self.motions[i];
        (p.or(last_p), t.or(last_t), e)
    }

    fn take_press_pressure(&mut self) -> Option<f32> {
        self.press_pressure.take()
    }
}

/// Index of the raw report paired with the `k`-th of `n` pointer events
/// when `m` raw reports arrived in the same frame (proportional mapping).
pub fn pair_index(k: usize, n: usize, m: usize) -> usize {
    if m == 0 {
        return 0;
    }
    if n <= 1 {
        return m - 1;
    }
    let k = k.min(n - 1);
    ((k as f64) * ((m - 1) as f64) / ((n - 1) as f64)).round() as usize
}

/// Times for `n` samples spread over (`prev`, `now`], strictly increasing
/// and later than `last_t`.
pub fn interpolate_times(prev: f64, now: f64, n: usize, last_t: f64) -> Vec<f64> {
    let mut out = Vec::with_capacity(n);
    let span = (now - prev).max(0.0);
    let mut t_last = last_t;
    for k in 0..n {
        let mut t = if prev > 0.0 { prev + span * (k + 1) as f64 / n as f64 } else { now };
        if !(t > t_last) {
            t = t_last + 1e-6;
        }
        out.push(t);
        t_last = t;
    }
    out
}

/// A sample before time assignment and sanitizing.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pending {
    pos: Pos2,
    phase: Phase,
    device: DeviceKind,
    pressure: Option<f32>,
    tilt: Option<Vec2>,
    buttons: u8,
    button: egui::PointerButton,
    /// Touch id for touch / Windows pen samples.
    touch: Option<u64>,
}

impl Pending {
    fn cancel() -> Self {
        Self {
            pos: Pos2::ZERO,
            phase: Phase::Cancel,
            device: DeviceKind::Mouse,
            pressure: None,
            tilt: None,
            buttons: 0,
            button: egui::PointerButton::Primary,
            touch: None,
        }
    }

    /// A side-button edge: same position, new button state. Becomes a
    /// `Move` during a contact, a `Hover` otherwise.
    fn edge(pos: Pos2, device: DeviceKind, buttons: u8) -> Self {
        Self {
            pos,
            phase: Phase::Hover,
            device,
            pressure: None,
            tilt: None,
            buttons,
            button: egui::PointerButton::Primary,
            touch: None,
        }
    }
}

/// Turns the per-frame stream into well-formed sequences (see the sample
/// contract).
#[derive(Default)]
struct Sanitizer {
    active: Option<Active>,
}

#[derive(Clone, Copy, Debug)]
struct Active {
    device: DeviceKind,
    touch: Option<u64>,
    last: PointerSample,
}

impl Sanitizer {
    fn is_active(&self) -> bool {
        self.active.is_some()
    }

    fn same_contact(a: &Active, p: &Pending) -> bool {
        match (a.touch, p.touch) {
            (Some(x), Some(y)) => x == y,
            (None, None) => true,
            _ => a.device.is_stylus() && p.device.is_stylus(),
        }
    }

    fn push(&mut self, p: Pending, t: f64, out: &mut Vec<PointerSample>) {
        let mk = |p: &Pending, phase: Phase| PointerSample {
            pos: p.pos,
            phase,
            device: p.device,
            pressure: p.pressure,
            tilt: p.tilt,
            buttons: p.buttons,
            button: if matches!(phase, Phase::Down | Phase::Up) { p.button } else { egui::PointerButton::Primary },
            t,
        };
        match p.phase {
            Phase::Cancel => {
                if let Some(a) = self.active.take() {
                    out.push(PointerSample { phase: Phase::Cancel, t, ..a.last });
                }
            }
            Phase::Down => {
                if let Some(a) = self.active.take() {
                    out.push(PointerSample { phase: Phase::Cancel, t, ..a.last });
                }
                let s = mk(&p, Phase::Down);
                out.push(s);
                self.active = Some(Active { device: p.device, touch: p.touch, last: s });
            }
            Phase::Move | Phase::Hover => match self.active {
                Some(ref mut a) if Self::same_contact(a, &p) => {
                    if p.phase == Phase::Hover && p.touch.is_some() {
                        // A Windows pen hovering again: the contact ended
                        // without an Up (lost event).
                        let up = PointerSample { phase: Phase::Up, t, ..a.last };
                        self.active = None;
                        out.push(up);
                        out.push(PointerSample { pressure: None, ..mk(&p, Phase::Hover) });
                    } else {
                        let mut s = mk(&p, Phase::Move);
                        s.device = a.device;
                        if s.pressure.is_none() {
                            s.pressure = a.last.pressure;
                        }
                        if s.tilt.is_none() {
                            s.tilt = a.last.tilt;
                        }
                        a.last = s;
                        out.push(s);
                    }
                }
                Some(_) => {} // another device while a contact runs
                None => out.push(PointerSample { pressure: None, ..mk(&p, Phase::Hover) }),
            },
            Phase::Up => {
                if let Some(a) = self.active {
                    if Self::same_contact(&a, &p) {
                        let mut s = mk(&p, Phase::Up);
                        s.device = a.device;
                        s.button = a.last.button;
                        if s.pressure.is_none() {
                            s.pressure = a.last.pressure;
                        }
                        out.push(s);
                        self.active = None;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesced_values_pair_with_the_last_events() {
        // Five touch events, the last message held three reports.
        let got = align_tail(&[2, 4, 5, 7, 9], &[Some(0.2), None, Some(0.4)]);
        assert_eq!(got, vec![(5, 0.2), (9, 0.4)]);
        // More reports than events: the newest ones win.
        let got = align_tail(&[3], &[Some(0.1), Some(0.9)]);
        assert_eq!(got, vec![(3, 0.9)]);
        assert!(align_tail(&[], &[Some(0.5)]).is_empty());
    }

    fn pending(phase: Phase, device: DeviceKind, x: f32) -> Pending {
        Pending {
            pos: Pos2::new(x, 0.0),
            phase,
            device,
            pressure: if device.is_stylus() { Some(0.5) } else { None },
            tilt: None,
            buttons: 0,
            button: egui::PointerButton::Primary,
            touch: None,
        }
    }

    #[test]
    fn pairing_is_proportional() {
        assert_eq!(pair_index(0, 4, 8), 0);
        assert_eq!(pair_index(3, 4, 8), 7);
        assert_eq!(pair_index(1, 3, 5), 2);
        assert_eq!(pair_index(0, 1, 5), 4);
        assert_eq!(pair_index(2, 3, 0), 0);
        assert_eq!(pair_index(9, 3, 3), 2);
    }

    #[test]
    fn linux_frame_pairs_in_order() {
        let mut f = LinuxFrame {
            motions: vec![(Some(0.1), None, false), (Some(0.5), None, false), (Some(0.9), None, true)],
            n: 2,
            ..Default::default()
        };
        assert_eq!(f.next_pen_values(None, None, false).0, Some(0.1));
        let (p, _, e) = f.next_pen_values(None, None, false);
        assert_eq!(p, Some(0.9));
        assert!(e);
        let mut empty = LinuxFrame::default();
        assert_eq!(empty.next_pen_values(Some(0.3), None, true), (Some(0.3), None, true));
    }

    #[test]
    fn times_are_monotonic() {
        let t = interpolate_times(1.0, 1.016, 4, 0.5);
        assert_eq!(t.len(), 4);
        assert!(t.windows(2).all(|w| w[1] > w[0]));
        assert!((t[3] - 1.016).abs() < 1e-9);
        // Clock did not advance: still increasing.
        let t2 = interpolate_times(2.0, 2.0, 3, 2.0);
        assert!(t2[0] > 2.0 && t2.windows(2).all(|w| w[1] > w[0]));
    }

    #[test]
    fn sanitizer_well_formed() {
        let mut s = Sanitizer::default();
        let mut out = Vec::new();
        // Move without Down becomes Hover.
        s.push(pending(Phase::Move, DeviceKind::Mouse, 1.0), 0.1, &mut out);
        assert_eq!(out[0].phase, Phase::Hover);
        // Down, Move, a second Down cancels the first.
        s.push(pending(Phase::Down, DeviceKind::Mouse, 2.0), 0.2, &mut out);
        s.push(pending(Phase::Move, DeviceKind::Mouse, 3.0), 0.3, &mut out);
        s.push(pending(Phase::Down, DeviceKind::Mouse, 4.0), 0.4, &mut out);
        let phases: Vec<Phase> = out.iter().map(|p| p.phase).collect();
        assert_eq!(phases, vec![Phase::Hover, Phase::Down, Phase::Move, Phase::Cancel, Phase::Down]);
        // Up ends it; a stray Up is dropped.
        s.push(pending(Phase::Up, DeviceKind::Mouse, 5.0), 0.5, &mut out);
        s.push(pending(Phase::Up, DeviceKind::Mouse, 6.0), 0.6, &mut out);
        assert_eq!(out.last().map(|p| p.phase), Some(Phase::Up));
        assert_eq!(out.len(), 6);
        assert!(!s.is_active());
    }

    #[test]
    fn stylus_edge_sample_during_contact_is_move() {
        let mut s = Sanitizer::default();
        let mut out = Vec::new();
        s.push(pending(Phase::Down, DeviceKind::Pen, 1.0), 0.1, &mut out);
        s.push(Pending::edge(Pos2::new(1.0, 0.0), DeviceKind::Pen, BTN_LOWER), 0.2, &mut out);
        assert_eq!(out[1].phase, Phase::Move);
        assert_eq!(out[1].buttons, BTN_LOWER);
        assert_eq!(out[1].pressure, Some(0.5), "pressure carried over");
    }

    #[test]
    fn cancel_on_focus_loss() {
        let mut s = Sanitizer::default();
        let mut out = Vec::new();
        s.push(pending(Phase::Down, DeviceKind::Pen, 1.0), 0.1, &mut out);
        s.push(Pending::cancel(), 0.2, &mut out);
        assert_eq!(out.last().map(|p| p.phase), Some(Phase::Cancel));
        assert_eq!(out.last().map(|p| p.pos.x), Some(1.0));
        assert!(!s.is_active());
    }

    fn run_frame(router: &mut InputRouter, ctx: &egui::Context, events: Vec<egui::Event>) -> PenFrame {
        let settings = Settings::default();
        let mut input = egui::RawInput { events, time: Some(1.0), ..Default::default() };
        router.preprocess(&mut input, &settings);
        let mut frame = PenFrame::default();
        let mut out = ctx.run_ui(input, |ui| {
            frame = router.collect(ui.ctx(), &settings);
        });
        // The font atlas upload of the first frame must be consumed.
        out.textures_delta.clear();
        frame
    }

    fn button(x: f32, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: Pos2::new(x, 10.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        }
    }

    #[test]
    fn mouse_events_through_router() {
        let ctx = egui::Context::default();
        let mut router = InputRouter::new(&ctx);
        let frame = run_frame(
            &mut router,
            &ctx,
            vec![
                egui::Event::PointerMoved(Pos2::new(10.0, 10.0)),
                button(10.0, true),
                egui::Event::PointerMoved(Pos2::new(20.0, 10.0)),
                button(20.0, false),
            ],
        );
        let phases: Vec<Phase> = frame.samples.iter().map(|s| s.phase).collect();
        assert_eq!(phases, vec![Phase::Hover, Phase::Down, Phase::Move, Phase::Up]);
        assert!(frame.samples.iter().all(|s| s.device == DeviceKind::Mouse));
        assert!(frame.samples.windows(2).all(|w| w[1].t > w[0].t));
        assert!(!frame.in_contact);
    }

    #[test]
    fn synthesized_pointer_events_are_skipped_for_pen_touches() {
        let ctx = egui::Context::default();
        let mut router = InputRouter::new(&ctx);
        let touch = |phase, x: f32, force| egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(77),
            phase,
            pos: Pos2::new(x, 10.0),
            force,
        };
        let frame = run_frame(
            &mut router,
            &ctx,
            vec![
                // Hover (pens can hover; fingers cannot).
                touch(egui::TouchPhase::Move, 1.0, None),
                egui::Event::PointerMoved(Pos2::new(1.0, 10.0)),
                touch(egui::TouchPhase::Start, 2.0, Some(0.4)),
                egui::Event::PointerMoved(Pos2::new(2.0, 10.0)),
                button(2.0, true),
                touch(egui::TouchPhase::Move, 3.0, Some(0.6)),
                egui::Event::PointerMoved(Pos2::new(3.0, 10.0)),
                touch(egui::TouchPhase::End, 3.0, Some(0.6)),
                button(3.0, false),
                egui::Event::PointerGone,
            ],
        );
        let phases: Vec<Phase> = frame.samples.iter().map(|s| s.phase).collect();
        assert_eq!(phases, vec![Phase::Hover, Phase::Down, Phase::Move, Phase::Up], "{:?}", frame.samples);
        assert!(frame.samples.iter().all(|s| s.device.is_stylus()));
        assert_eq!(frame.samples[1].pressure, Some(0.4));
        assert_eq!(frame.samples[2].pressure, Some(0.6));
        assert!(frame.pen_in_range);
    }

    #[test]
    fn stylus_side_buttons_are_swallowed() {
        let ctx = egui::Context::default();
        let mut r = InputRouter::new(&ctx);
        r.linux_pen_active = true;
        let mut lf = LinuxFrame::default();
        let mut out = Vec::new();
        let at = Pos2::new(5.0, 5.0);
        assert!(r.on_pointer_button(at, egui::PointerButton::Secondary, true, 1.0, Some(&mut lf), &mut out));
        assert_eq!(r.buttons, BTN_UPPER);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].buttons, BTN_UPPER);
        assert!(out[0].device.is_stylus());
        // The release is hidden too, even when the pen is no longer active.
        r.linux_pen_active = false;
        assert!(r.on_pointer_button(at, egui::PointerButton::Secondary, false, 1.1, None, &mut out));
        assert_eq!(r.buttons, 0);
        // A real right click passes through.
        assert!(!r.on_pointer_button(at, egui::PointerButton::Secondary, true, 1.2, None, &mut out));
        assert_eq!(out.last().map(|p| p.device), Some(DeviceKind::Mouse));
        assert_eq!(out.last().map(|p| p.button), Some(egui::PointerButton::Secondary));
    }

    #[test]
    fn duplicate_primary_press_during_touch_is_dropped() {
        let ctx = egui::Context::default();
        let mut router = InputRouter::new(&ctx);
        let touch = |phase, x: f32| egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(9),
            phase,
            pos: Pos2::new(x, 10.0),
            force: None,
        };
        let frame = run_frame(
            &mut router,
            &ctx,
            vec![
                touch(egui::TouchPhase::Start, 1.0),
                egui::Event::PointerMoved(Pos2::new(1.0, 10.0)),
                button(1.0, true),
                // Not expected by the mirror any more: must not cancel the touch.
                button(1.0, true),
                touch(egui::TouchPhase::Move, 2.0),
            ],
        );
        let phases: Vec<Phase> = frame.samples.iter().map(|s| s.phase).collect();
        assert_eq!(phases, vec![Phase::Down, Phase::Move], "{:?}", frame.samples);
    }

    #[test]
    fn second_finger_is_ignored() {
        let ctx = egui::Context::default();
        let mut router = InputRouter::new(&ctx);
        let touch = |id, phase, x: f32| egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(id),
            phase,
            pos: Pos2::new(x, 10.0),
            force: None,
        };
        let frame = run_frame(
            &mut router,
            &ctx,
            vec![
                touch(5, egui::TouchPhase::Start, 1.0),
                touch(6, egui::TouchPhase::Start, 50.0),
                touch(6, egui::TouchPhase::Move, 55.0),
                touch(5, egui::TouchPhase::Move, 2.0),
            ],
        );
        let phases: Vec<Phase> = frame.samples.iter().map(|s| s.phase).collect();
        assert_eq!(phases, vec![Phase::Down, Phase::Move]);
        assert!(frame.samples.iter().all(|s| s.device == DeviceKind::Touch && s.pos.x < 10.0));
        assert!(frame.in_contact);
    }
}
