// SPDX-License-Identifier: GPL-3.0-or-later
//! Linux / X11 (and XWayland): stylus pressure, tilt, buttons and eraser
//! from XInput2 raw events.
//!
//! winit (and therefore egui) sees a stylus on X11 as a plain pointer: no
//! pressure, no tilt. XI2 *raw* events are delivered to every client that
//! selects them on the root window, even while another client (winit) holds
//! a pointer grab, and they are tagged with the slave device id. This module
//! opens its own X connection on a background thread, selects raw motion /
//! button events for all devices and queues one [`RawPenEvent`] per report.
//! `InputRouter` drains the queue once per frame and pairs the pressure
//! values with egui's pointer positions.
//!
//! Device detection:
//! * a pen is a slave pointer with an absolute pressure valuator labelled
//!   "Abs Pressure" (or "Pressure"); touchscreens/touchpads also have
//!   pressure-like axes, so devices with a Touch class or names containing
//!   "touchscreen"/"touchpad"/"finger" are excluded;
//! * the eraser end appears as its own device: xf86-input-libinput names it
//!   "... Eraser (0)", xf86-input-wacom "... eraser", XWayland
//!   "xwayland-tablet eraser:NN";
//! * stylus side buttons arrive as raw button presses 2 (lower) and 3
//!   (upper) from the pen device; the tip is button 1.
//!
//! Hierarchy / device-changed events trigger a device rescan (tablet
//! plugged in later, tool switched).

#![cfg(target_os = "linux")]

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use x11rb::connection::{Connection, RequestConnection as _};
use x11rb::protocol::xinput::ConnectionExt as _;
use x11rb::protocol::xinput::{self, DeviceClassData, EventMask, Fp3232, RawButtonPressEvent, XIEventMask};
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use crate::i18n::trf;

/// Kind of raw event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RawKind {
    Motion,
    /// Button press (1 = tip, 2 = lower side button, 3 = upper side button).
    Press(u8),
    Release(u8),
}

/// One raw report from an XInput2 device.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawPenEvent {
    /// X server timestamp (milliseconds, wraps).
    pub time_ms: u32,
    pub device_id: u16,
    pub kind: RawKind,
    /// Pressure normalized to 0..1 from the axis range. For motion events
    /// that do not carry the pressure valuator, the device's last known
    /// pressure.
    pub pressure: Option<f32>,
    /// Tilt in degrees (x, y).
    pub tilt: Option<(f32, f32)>,
    /// The device is an eraser.
    pub eraser: bool,
    /// The device is a pen/eraser. `false` for other devices (mouse,
    /// touchpad): those events are queued too so the router knows another
    /// device moved the pointer.
    pub is_pen: bool,
}

/// A detected pen device.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    pub id: u16,
    pub name: String,
    pub pressure: bool,
    pub tilt: bool,
    pub eraser: bool,
}

/// Listener state for diagnostics.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListenerStatus {
    pub running: bool,
    pub error: Option<String>,
    pub xi_version: Option<(u16, u16)>,
    pub devices: Vec<DeviceInfo>,
}

/// Background XInput2 listener.
pub struct X11PenListener {
    queue: Arc<Mutex<VecDeque<RawPenEvent>>>,
    status: Arc<Mutex<ListenerStatus>>,
}

/// Queue bound: drop the oldest events if the UI stalls.
const MAX_QUEUE: usize = 4096;

impl X11PenListener {
    /// Start the listener thread. Never fails: errors are reported through
    /// [`Self::status`]. `ctx` is used to wake the UI when pen events arrive
    /// (so the hover cursor follows the pen even when nothing else changes).
    pub fn start(ctx: egui::Context) -> Self {
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let status = Arc::new(Mutex::new(ListenerStatus::default()));
        let (q, s) = (queue.clone(), status.clone());
        let spawned = std::thread::Builder::new().name("inkboard-xi2".into()).spawn(move || {
            if let Err(err) = run(&q, &s, &ctx) {
                log::warn!("XInput2 pen listener stopped: {err}");
                if let Ok(mut st) = s.lock() {
                    st.running = false;
                    st.error = Some(err.to_string());
                }
            }
        });
        if let Err(e) = spawned {
            if let Ok(mut st) = status.lock() {
                st.error = Some(e.to_string());
            }
        }
        Self { queue, status }
    }

    /// Take all queued events (oldest first).
    pub fn drain(&self) -> Vec<RawPenEvent> {
        self.queue.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default()
    }

    pub fn status(&self) -> ListenerStatus {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

struct Atoms {
    pressure: u32,
    pressure_alt: u32,
    tilt_x: u32,
    tilt_x_alt: u32,
    tilt_y: u32,
    tilt_y_alt: u32,
}

type BoxErr = Box<dyn std::error::Error + Send + Sync>;

impl Atoms {
    fn intern(conn: &RustConnection, name: &[u8]) -> Result<u32, BoxErr> {
        Ok(conn.intern_atom(false, name)?.reply()?.atom)
    }

    fn new(conn: &RustConnection) -> Result<Self, BoxErr> {
        Ok(Self {
            pressure: Self::intern(conn, b"Abs Pressure")?,
            pressure_alt: Self::intern(conn, b"Pressure")?,
            tilt_x: Self::intern(conn, b"Abs Tilt X")?,
            tilt_x_alt: Self::intern(conn, b"Tilt X")?,
            tilt_y: Self::intern(conn, b"Abs Tilt Y")?,
            tilt_y_alt: Self::intern(conn, b"Tilt Y")?,
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct Axis {
    number: u16,
    min: f32,
    max: f32,
}

impl Axis {
    fn normalize(self, value: f32) -> f32 {
        let span = self.max - self.min;
        if !value.is_finite() || span <= 0.0 {
            return 0.0;
        }
        ((value - self.min) / span).clamp(0.0, 1.0)
    }

    /// Tilt axes usually carry degrees (typically -64..63). A range that does
    /// not fit in ±90 (e.g. 0..127) is scaled to ±60°.
    fn degrees(self, value: f32) -> f32 {
        if !value.is_finite() {
            return 0.0;
        }
        let span = self.max - self.min;
        if span > 0.0 && self.min >= -90.0 && self.max <= 90.0 {
            value.clamp(-90.0, 90.0)
        } else if span > 0.0 {
            (((value - self.min) / span).clamp(0.0, 1.0) * 2.0 - 1.0) * 60.0
        } else {
            0.0
        }
    }
}

#[derive(Clone, Debug, Default)]
struct PenDevice {
    name: String,
    pressure: Option<Axis>,
    tilt_x: Option<Axis>,
    tilt_y: Option<Axis>,
    eraser: bool,
}

fn fp(value: Fp3232) -> f32 {
    value.integral as f32 + (value.frac as f32 / 4_294_967_296.0)
}

fn is_eraser_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("eraser") || lower.contains("rubber")
}

fn is_finger_device_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("touchscreen") || lower.contains("touchpad") || lower.contains("finger")
}

fn load_devices(conn: &RustConnection, atoms: &Atoms) -> Result<HashMap<u16, PenDevice>, BoxErr> {
    let reply = conn.xinput_xi_query_device(xinput::Device::ALL)?.reply()?;
    let mut out = HashMap::new();
    for info in reply.infos {
        let name = String::from_utf8_lossy(&info.name).into_owned();
        if info.type_ == xinput::DeviceType::MASTER_POINTER
            || info.type_ == xinput::DeviceType::MASTER_KEYBOARD
            || is_finger_device_name(&name)
        {
            continue;
        }
        let mut dev = PenDevice { eraser: is_eraser_name(&name), name: name.clone(), ..Default::default() };
        let mut has_pressure = false;
        let mut is_touch = false;
        for class in &info.classes {
            if matches!(&class.data, DeviceClassData::Touch(_)) {
                is_touch = true;
                continue;
            }
            let DeviceClassData::Valuator(v) = &class.data else { continue };
            let axis = Axis { number: v.number, min: fp(v.min), max: fp(v.max) };
            if v.label == atoms.pressure || v.label == atoms.pressure_alt {
                dev.pressure = Some(axis);
                has_pressure = true;
            } else if v.label == atoms.tilt_x || v.label == atoms.tilt_x_alt {
                dev.tilt_x = Some(axis);
            } else if v.label == atoms.tilt_y || v.label == atoms.tilt_y_alt {
                dev.tilt_y = Some(axis);
            }
        }
        if (has_pressure || dev.eraser) && !is_touch {
            out.insert(info.deviceid, dev);
        }
    }
    Ok(out)
}

fn axis_value(event: &RawButtonPressEvent, axis: u16) -> Option<f32> {
    let mut index = 0usize;
    for (word_i, word) in event.valuator_mask.iter().enumerate() {
        for bit in 0..32u16 {
            if (word >> bit) & 1 != 0 {
                let number = (word_i as u16).saturating_mul(32).saturating_add(bit);
                if number == axis {
                    return event.axisvalues.get(index).map(|v| fp(*v));
                }
                index += 1;
            }
        }
    }
    None
}

#[derive(Clone, Copy, Default)]
struct DeviceState {
    pressure: Option<f32>,
    tilt_x: Option<f32>,
    tilt_y: Option<f32>,
}

/// Convert a raw event. Returns `None` for the copies the server sends for
/// master devices (`deviceid != sourceid`): with `XIAllDevices` selected
/// every report arrives once from the slave device and once from its master;
/// only the slave copy carries the device's own valuator numbering.
fn to_event(
    devices: &HashMap<u16, PenDevice>,
    state: &mut HashMap<u16, DeviceState>,
    e: &RawButtonPressEvent,
    kind: RawKind,
) -> Option<RawPenEvent> {
    if e.deviceid != e.sourceid && !devices.contains_key(&e.deviceid) {
        return None;
    }
    Some(to_event_inner(devices, state, e, kind))
}

fn to_event_inner(
    devices: &HashMap<u16, PenDevice>,
    state: &mut HashMap<u16, DeviceState>,
    e: &RawButtonPressEvent,
    kind: RawKind,
) -> RawPenEvent {
    let Some(dev) = devices.get(&e.deviceid) else {
        return RawPenEvent {
            time_ms: e.time,
            device_id: e.deviceid,
            kind,
            pressure: None,
            tilt: None,
            eraser: false,
            is_pen: false,
        };
    };
    let st = state.entry(e.deviceid).or_default();
    if let Some(axis) = dev.pressure {
        if let Some(v) = axis_value(e, axis.number) {
            st.pressure = Some(axis.normalize(v));
        }
    }
    if let Some(axis) = dev.tilt_x {
        if let Some(v) = axis_value(e, axis.number) {
            st.tilt_x = Some(axis.degrees(v));
        }
    }
    if let Some(axis) = dev.tilt_y {
        if let Some(v) = axis_value(e, axis.number) {
            st.tilt_y = Some(axis.degrees(v));
        }
    }
    if kind == RawKind::Release(1) {
        st.pressure = Some(0.0);
    }
    let tilt = match (st.tilt_x, st.tilt_y) {
        (Some(x), Some(y)) => Some((x, y)),
        _ => None,
    };
    RawPenEvent {
        time_ms: e.time,
        device_id: e.deviceid,
        kind,
        pressure: st.pressure,
        tilt,
        eraser: dev.eraser,
        is_pen: true,
    }
}

fn publish_devices(status: &Arc<Mutex<ListenerStatus>>, devices: &HashMap<u16, PenDevice>) {
    if let Ok(mut st) = status.lock() {
        let mut list: Vec<DeviceInfo> = devices
            .iter()
            .map(|(id, d)| DeviceInfo {
                id: *id,
                name: d.name.clone(),
                pressure: d.pressure.is_some(),
                tilt: d.tilt_x.is_some() && d.tilt_y.is_some(),
                eraser: d.eraser,
            })
            .collect();
        list.sort_by_key(|d| d.id);
        st.devices = list;
    }
}

fn run(queue: &Arc<Mutex<VecDeque<RawPenEvent>>>, status: &Arc<Mutex<ListenerStatus>>, ctx: &egui::Context) -> Result<(), BoxErr> {
    let (conn, screen_num) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen_num].root;
    let version = conn.xinput_xi_query_version(2, 4)?.reply()?;
    if (version.major_version, version.minor_version) < (2, 1) {
        return Err(trf("XInput {}.{} raw pen events için çok eski (en az 2.1 gerekli)", &[&version.major_version, &version.minor_version])
        .into());
    }
    let atoms = Atoms::new(&conn)?;
    let mask = XIEventMask::RAW_MOTION
        | XIEventMask::RAW_BUTTON_PRESS
        | XIEventMask::RAW_BUTTON_RELEASE
        | XIEventMask::HIERARCHY
        | XIEventMask::DEVICE_CHANGED;
    conn.xinput_xi_select_events(root, &[EventMask { deviceid: 0, mask: vec![mask] }])?.check()?;
    conn.flush()?;

    let mut devices = load_devices(&conn, &atoms)?;
    publish_devices(status, &devices);
    if let Ok(mut st) = status.lock() {
        st.running = true;
        st.error = None;
        st.xi_version = Some((version.major_version, version.minor_version));
    }
    let mut state: HashMap<u16, DeviceState> = HashMap::new();

    loop {
        let raw = conn.wait_for_raw_event()?;
        let Ok(event) = conn.parse_event(&raw) else { continue };
        let ev = match event {
            Event::XinputRawMotion(e) => to_event(&devices, &mut state, &e, RawKind::Motion),
            Event::XinputRawButtonPress(e) => {
                to_event(&devices, &mut state, &e, RawKind::Press(e.detail.min(255) as u8))
            }
            Event::XinputRawButtonRelease(e) => {
                to_event(&devices, &mut state, &e, RawKind::Release(e.detail.min(255) as u8))
            }
            Event::XinputHierarchy(_) | Event::XinputDeviceChanged(_) => {
                match load_devices(&conn, &atoms) {
                    Ok(next) => {
                        state.clear();
                        devices = next;
                        publish_devices(status, &devices);
                    }
                    Err(err) => log::warn!("XInput2 device refresh failed: {err}"),
                }
                None
            }
            _ => None,
        };
        if let Some(ev) = ev {
            let is_pen = ev.is_pen;
            if let Ok(mut q) = queue.lock() {
                q.push_back(ev);
                while q.len() > MAX_QUEUE {
                    q.pop_front();
                }
            }
            // Pointer motion over our window wakes the UI by itself; waking
            // it for every global pen report would burn CPU while the pen
            // is used in other applications.
            let _ = (is_pen, ctx);
        }
    }
}
