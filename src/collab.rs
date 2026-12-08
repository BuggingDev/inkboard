// SPDX-License-Identifier: GPL-3.0-or-later
//! Live collaboration, peer to peer: several people draw on the same PDF
//! at once, with no server and no account.
//!
//! # Security
//!
//! * The host makes a one-time **invite code** holding 160 random bits and
//!   its address. Every connection runs the Noise handshake
//!   `Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s` with a key derived from that
//!   code: without the code nobody can complete the handshake, read the
//!   traffic or inject anything (ChaCha20-Poly1305 with strictly sequential
//!   nonces, so replayed, reordered or altered frames are rejected), and
//!   each session has fresh ephemeral X25519 keys (forward secrecy).
//! * The host also **approves** every person who joins.
//! * Everything received is bounded and checked before use: frame and
//!   message sizes, page and annotation counts, coordinates, image
//!   dimensions, text length. The protocol carries only annotations, the
//!   drawing scale, pointer positions and (to a joining guest, once) the
//!   PDF; never file paths or commands.
//! * Failed handshakes are rate limited; idle or silent peers time out.
//!
//! # Model
//!
//! A star: guests connect to the host, the host relays. Annotations get a
//! session-wide id (`peer << 48 | counter`); each side maps them to its own
//! ids. Local edits are found by diffing every page against what was last
//! synced (fingerprints), so every tool, undo and redo is covered without
//! hooks. Changing the page list (insert, delete, move, rotate) is paused
//! while a session runs.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Pos2, Rect};
use serde::{Deserialize, Serialize};

use crate::i18n::{tr, trf};
use crate::model::{AnnotId, Annotation, Document, Kind, MeasureConfig, Page};

pub const DEFAULT_PORT: u16 = 47321;
const PATTERN: &str = "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s";
const PROLOGUE: &[u8] = b"InkBoard collaboration v1";
const VERSION: u32 = 1;
/// Largest Noise message (65535) minus the 16-byte tag.
const MAX_PLAIN: usize = 65535 - 16;
const MAX_JSON: usize = 128 << 20;
const MAX_BLOB: usize = 512 << 20;
const MAX_PEERS: usize = 16;
const MAX_PAGES: usize = 5000;
const MAX_ANNOTS_PER_PAGE: usize = 100_000;
const MAX_POINTS: usize = 200_000;
const MAX_TEXT: usize = 100_000;
const MAX_IMAGE_SIDE: u32 = 8192;
const COORD_LIMIT: f32 = 1.0e6;
const PING_EVERY: Duration = Duration::from_secs(10);
const PEER_TIMEOUT: Duration = Duration::from_secs(45);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

// --- invite codes -------------------------------------------------------------

const B32: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

fn b32_encode(data: &[u8]) -> String {
    let mut out = String::new();
    let (mut buf, mut bits) = (0u32, 0);
    for &b in data {
        buf = buf << 8 | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(B32[(buf >> bits & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(B32[(buf << (5 - bits) & 31) as usize] as char);
    }
    out
}

fn b32_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut buf, mut bits) = (0u32, 0);
    for c in s.chars().filter(|c| !c.is_whitespace() && *c != '-') {
        let c = c.to_ascii_uppercase();
        // Forgiving about look-alikes.
        let c = match c {
            '0' | 'O' => 'Q',
            '1' | 'I' => 'L',
            c => c,
        };
        let v = B32.iter().position(|&x| x as char == c)? as u32;
        buf = buf << 5 | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits & 0xff) as u8);
        }
    }
    Some(out)
}

/// An invitation: the session key and where the host listens.
#[derive(Clone, Debug, PartialEq)]
pub struct Invite {
    pub key: [u8; 20],
    pub addrs: Vec<SocketAddr>,
}

impl Invite {
    pub fn code(&self) -> String {
        let addrs: Vec<String> = self.addrs.iter().map(|a| a.to_string()).collect();
        format!("inkb1-{}@{}", b32_encode(&self.key), addrs.join(","))
    }

    pub fn parse(code: &str) -> Option<Invite> {
        let code = code.trim();
        let rest = code.strip_prefix("inkb1-")?;
        let (key, addrs) = rest.split_once('@')?;
        let key: [u8; 20] = b32_decode(key)?.get(..20)?.try_into().ok()?;
        let addrs: Vec<SocketAddr> = addrs.split(',').filter_map(|a| a.trim().parse().ok()).take(8).collect();
        (!addrs.is_empty()).then_some(Invite { key, addrs })
    }

    fn psk(&self) -> [u8; 32] {
        use sha2::Digest;
        let mut h = sha2::Sha256::new();
        h.update(PROLOGUE);
        h.update(self.key);
        h.finalize().into()
    }
}

fn random_key() -> [u8; 20] {
    let mut k = [0u8; 20];
    getrandom::fill(&mut k).expect("system random number generator");
    k
}

/// This machine's address on the local network (the interface used for
/// the default route; no packet is sent).
pub fn local_ip() -> Option<std::net::IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    s.local_addr().ok().map(|a| a.ip()).filter(|ip| !ip.is_unspecified())
}

// --- secure channel -------------------------------------------------------

fn write_frame(s: &mut TcpStream, data: &[u8]) -> std::io::Result<()> {
    let len = u16::try_from(data.len()).map_err(|_| std::io::Error::other("frame too large"))?;
    let mut buf = Vec::with_capacity(2 + data.len());
    buf.extend_from_slice(&len.to_be_bytes());
    buf.extend_from_slice(data);
    s.write_all(&buf)
}

fn read_frame(s: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut len = [0u8; 2];
    s.read_exact(&mut len)?;
    let len = u16::from_be_bytes(len) as usize;
    if len == 0 {
        return Err(std::io::Error::other("empty frame"));
    }
    let mut buf = vec![0u8; len];
    s.read_exact(&mut buf)?;
    Ok(buf)
}

fn builder(psk: &[u8; 32]) -> Result<snow::Builder<'_>, String> {
    let params: snow::params::NoiseParams = PATTERN.parse().map_err(|e| format!("{e:?}"))?;
    snow::Builder::new(params).psk(0, psk).and_then(|b| b.prologue(PROLOGUE)).map_err(|e| e.to_string())
}

/// Run the handshake; `initiator` is the guest.
fn handshake(s: &mut TcpStream, psk: &[u8; 32], initiator: bool) -> Result<snow::StatelessTransportState, String> {
    s.set_read_timeout(Some(HANDSHAKE_TIMEOUT)).map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(HANDSHAKE_TIMEOUT)).map_err(|e| e.to_string())?;
    let b = builder(psk)?;
    let mut hs = if initiator { b.build_initiator() } else { b.build_responder() }.map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 1024];
    let mut scratch = vec![0u8; 1024];
    if initiator {
        let n = hs.write_message(&[], &mut buf).map_err(|e| e.to_string())?;
        write_frame(s, &buf[..n]).map_err(|e| e.to_string())?;
        let m = read_frame(s).map_err(|e| e.to_string())?;
        hs.read_message(&m, &mut scratch).map_err(|_| tr("Davet kodu bu oturuma ait değil.").to_string())?;
    } else {
        let m = read_frame(s).map_err(|e| e.to_string())?;
        hs.read_message(&m, &mut scratch).map_err(|_| "bad key".to_string())?;
        let n = hs.write_message(&[], &mut buf).map_err(|e| e.to_string())?;
        write_frame(s, &buf[..n]).map_err(|e| e.to_string())?;
    }
    let t = hs.into_stateless_transport_mode().map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(PEER_TIMEOUT)).map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(PEER_TIMEOUT)).map_err(|e| e.to_string())?;
    Ok(t)
}

/// What travels over a channel: a JSON message, or the PDF (only from the
/// host to a guest that is joining).
pub enum Record {
    Msg(Msg),
    Blob(Vec<u8>),
}

fn encode(record: &Record) -> Vec<u8> {
    let (kind, body) = match record {
        Record::Msg(m) => (0u8, serde_json::to_vec(m).unwrap_or_default()),
        Record::Blob(b) => (1u8, b.clone()),
    };
    let mut out = Vec::with_capacity(5 + body.len());
    out.push(kind);
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

/// Network events for the UI thread.
pub enum Net {
    /// A peer finished the handshake (host side: a new guest; guest side:
    /// the host).
    Up { conn: u32, tx: Sender<Record> },
    Got { conn: u32, record: Record },
    Down { conn: u32, reason: String },
    Failed(String),
}

/// Start the reader and writer threads of an authenticated connection.
fn run_channel(stream: TcpStream, transport: snow::StatelessTransportState, conn: u32, accept_blob: bool, events: Sender<Net>, ctx: egui::Context) {
    let transport = Arc::new(transport);
    let (tx, rx) = std::sync::mpsc::channel::<Record>();
    let Ok(mut write_half) = stream.try_clone() else { return };
    let mut read_half = stream;
    let alive = Arc::new(AtomicBool::new(true));
    let _ = events.send(Net::Up { conn, tx });
    ctx.request_repaint();

    // Writer: records -> encrypted frames; pings when idle.
    {
        let transport = transport.clone();
        let alive = alive.clone();
        std::thread::spawn(move || {
            let mut nonce = 0u64;
            let mut out = vec![0u8; 65535];
            loop {
                let bytes = match rx.recv_timeout(PING_EVERY) {
                    Ok(r) => encode(&r),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => encode(&Record::Msg(Msg::Ping)),
                    Err(_) => break,
                };
                if !alive.load(Ordering::Relaxed) {
                    break;
                }
                for chunk in bytes.chunks(MAX_PLAIN) {
                    let Ok(n) = transport.write_message(nonce, chunk, &mut out) else { return };
                    nonce += 1;
                    if write_frame(&mut write_half, &out[..n]).is_err() {
                        alive.store(false, Ordering::Relaxed);
                        return;
                    }
                }
            }
            let _ = write_half.shutdown(std::net::Shutdown::Both);
        });
    }

    // Reader: frames -> plaintext -> records.
    std::thread::spawn(move || {
        let mut nonce = 0u64;
        let mut plain = vec![0u8; 65535];
        let mut buf: Vec<u8> = Vec::new();
        let mut blob_allowed = accept_blob;
        let reason = loop {
            let frame = match read_frame(&mut read_half) {
                Ok(f) => f,
                Err(e) => break if e.kind() == std::io::ErrorKind::UnexpectedEof { tr("Bağlantı kapandı.").to_string() } else { e.to_string() },
            };
            // Wrong key, tampering or replay: the tag does not verify.
            let Ok(n) = transport.read_message(nonce, &frame, &mut plain) else { break tr("Doğrulanamayan veri geldi; bağlantı kesildi.").to_string() };
            nonce += 1;
            buf.extend_from_slice(&plain[..n]);
            // Parse whole records.
            let mut bad = None;
            loop {
                if buf.len() < 5 {
                    break;
                }
                let kind = buf[0];
                let len = u32::from_be_bytes([buf[1], buf[2], buf[3], buf[4]]) as usize;
                let limit = match kind {
                    0 => MAX_JSON,
                    1 if blob_allowed => MAX_BLOB,
                    _ => 0,
                };
                if len > limit {
                    bad = Some(tr("İzin verilmeyen ya da çok büyük veri geldi; bağlantı kesildi.").to_string());
                    break;
                }
                if buf.len() < 5 + len {
                    break;
                }
                let body: Vec<u8> = buf.drain(..5 + len).skip(5).collect();
                let record = if kind == 0 {
                    match serde_json::from_slice::<Msg>(&body) {
                        Ok(Msg::Ping) => continue,
                        Ok(m) => Record::Msg(m),
                        Err(_) => {
                            bad = Some(tr("Anlaşılmayan veri geldi; bağlantı kesildi.").to_string());
                            break;
                        }
                    }
                } else {
                    // One PDF per connection.
                    blob_allowed = false;
                    Record::Blob(body)
                };
                if events.send(Net::Got { conn, record }).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
            if let Some(b) = bad {
                break b;
            }
        };
        alive.store(false, Ordering::Relaxed);
        let _ = read_half.shutdown(std::net::Shutdown::Both);
        let _ = events.send(Net::Down { conn, reason });
        ctx.request_repaint();
    });
}

// --- protocol -------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Msg {
    Hello { name: String, version: u32 },
    Welcome { you: u16, title: String, pages: Vec<Page>, measure: MeasureConfig, board: bool, board_dark: bool, pdf_len: u64 },
    Denied { reason: String },
    /// Changes on one page: annotations to add or replace, ids to remove,
    /// and the page's full order of ids.
    Ops { page: u32, upserts: Vec<Annotation>, removes: Vec<u64>, order: Vec<u64> },
    Measure(MeasureConfig),
    Pointer { who: u16, page: u32, x: f32, y: f32 },
    Roster(Vec<(u16, String)>),
    Ping,
    Bye,
}

fn clean_name(s: &str) -> String {
    let n: String = s.chars().filter(|c| !c.is_control()).take(40).collect();
    let n = n.trim().to_string();
    if n.is_empty() {
        "?".into()
    } else {
        n
    }
}

fn ok_pos(p: Pos2) -> bool {
    p.x.is_finite() && p.y.is_finite() && p.x.abs() < COORD_LIMIT && p.y.abs() < COORD_LIMIT
}

fn ok_rect(r: Rect) -> bool {
    ok_pos(r.min) && ok_pos(r.max)
}

/// Whether a received annotation is sane enough to show.
pub fn valid_annotation(a: &Annotation) -> bool {
    if !(a.width.is_finite() && (0.0..=500.0).contains(&a.width) && a.opacity.is_finite() && (0.0..=1.0).contains(&a.opacity)) {
        return false;
    }
    match &a.kind {
        Kind::Ink { points, .. } => points.len() <= MAX_POINTS && points.iter().all(|p| ok_pos(p.p) && p.pressure.is_finite()),
        Kind::Rect { rect } | Kind::Ellipse { rect } => ok_rect(*rect),
        Kind::Line { a, b, .. } => ok_pos(*a) && ok_pos(*b),
        Kind::Polygon { points, .. } | Kind::Area { points, .. } => points.len() <= MAX_POINTS && points.iter().all(|p| ok_pos(*p)),
        Kind::Text { rect, text, font_size } => ok_rect(*rect) && text.chars().count() <= MAX_TEXT && font_size.is_finite() && (1.0..=500.0).contains(font_size),
        Kind::Highlight { rects } => rects.len() <= 10_000 && rects.iter().all(|r| ok_rect(*r)),
        Kind::Measure { a, b, units_per_point, .. } => ok_pos(*a) && ok_pos(*b) && units_per_point.is_finite() && *units_per_point > 0.0,
        Kind::Image { rect, image } => ok_rect(*rect) && image.size[0] <= MAX_IMAGE_SIDE && image.size[1] <= MAX_IMAGE_SIDE && image.bytes.len() <= 40 << 20,
    }
}

fn valid_page(p: &Page) -> bool {
    let g = &p.geom;
    [g.crop_x0, g.crop_y0, g.crop_w, g.crop_h].iter().all(|v| v.is_finite() && v.abs() < 1.0e5)
        && g.crop_w > 0.0
        && g.crop_h > 0.0
        && p.annotations.len() <= MAX_ANNOTS_PER_PAGE
        && p.annotations.iter().all(valid_annotation)
}

// --- session ----------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Host,
    Guest,
}

/// Mapping between session ids and this side's annotation ids, plus what
/// each page looked like when it was last synced.
#[derive(Default)]
struct Sync {
    me: u16,
    counter: u64,
    gid_of: HashMap<AnnotId, u64>,
    local_of: HashMap<u64, AnnotId>,
    /// Per page: local id -> fingerprint, in page order.
    synced: Vec<Vec<(AnnotId, u64)>>,
    measure: Option<MeasureConfig>,
}

impl Sync {
    fn gid(&mut self, local: AnnotId) -> u64 {
        if let Some(g) = self.gid_of.get(&local) {
            return *g;
        }
        self.counter += 1;
        let g = (self.me as u64) << 48 | self.counter;
        self.gid_of.insert(local, g);
        self.local_of.insert(g, local);
        g
    }

    fn snapshot(page: &Page) -> Vec<(AnnotId, u64)> {
        page.annotations.iter().map(|a| (a.id, a.fingerprint())).collect()
    }

    /// Start from `doc` as it is (host).
    fn adopt(&mut self, doc: &Document) {
        self.synced = doc.pages.iter().map(Self::snapshot).collect();
        for page in &doc.pages {
            for a in &page.annotations {
                self.gid(a.id);
            }
        }
        self.measure = Some(doc.measure.clone());
    }

    /// The page list with session ids (for a joining guest).
    fn wire_pages(&mut self, doc: &Document) -> Vec<Page> {
        doc.pages
            .iter()
            .map(|p| {
                let mut p = p.clone();
                for a in &mut p.annotations {
                    a.id = self.gid(a.id);
                }
                p
            })
            .collect()
    }

    /// Local changes since the last sync, as messages.
    fn local_changes(&mut self, doc: &Document) -> Vec<Msg> {
        let mut out = Vec::new();
        if self.synced.len() != doc.pages.len() {
            self.synced.resize(doc.pages.len(), Vec::new());
        }
        for (pi, page) in doc.pages.iter().enumerate() {
            let now = Self::snapshot(page);
            if now == self.synced[pi] {
                continue;
            }
            let old: HashMap<AnnotId, u64> = self.synced[pi].iter().copied().collect();
            let present: std::collections::HashSet<AnnotId> = now.iter().map(|(id, _)| *id).collect();
            let mut removes = Vec::new();
            for (id, _) in &self.synced[pi] {
                if !present.contains(id) {
                    if let Some(g) = self.gid_of.remove(id) {
                        self.local_of.remove(&g);
                        removes.push(g);
                    }
                }
            }
            let mut upserts = Vec::new();
            for a in &page.annotations {
                if old.get(&a.id) != Some(&a.fingerprint()) {
                    let mut w = a.clone();
                    w.id = self.gid(a.id);
                    upserts.push(w);
                }
            }
            let order = page.annotations.iter().map(|a| self.gid(a.id)).collect();
            self.synced[pi] = now;
            out.push(Msg::Ops { page: pi as u32, upserts, removes, order });
        }
        if self.measure.as_ref() != Some(&doc.measure) {
            self.measure = Some(doc.measure.clone());
            out.push(Msg::Measure(doc.measure.clone()));
        }
        out
    }

    /// Apply a peer's changes to page `pi`. Returns false when invalid.
    fn apply(&mut self, doc: &mut Document, history: Option<&mut crate::model::History>, pi: usize, upserts: Vec<Annotation>, removes: &[u64], order: &[u64]) -> bool {
        if pi >= doc.pages.len() || upserts.len() > MAX_ANNOTS_PER_PAGE || removes.len() > MAX_ANNOTS_PER_PAGE || order.len() > MAX_ANNOTS_PER_PAGE {
            return false;
        }
        if !upserts.iter().all(valid_annotation) {
            return false;
        }
        let page = &mut doc.pages[pi];
        let mut removed = Vec::new();
        for g in removes {
            if let Some(l) = self.local_of.remove(g) {
                self.gid_of.remove(&l);
                removed.push(l);
            }
        }
        page.annotations.retain(|a| !removed.contains(&a.id));
        let mut changed = Vec::new();
        for mut a in upserts {
            let g = a.id;
            let local = match self.local_of.get(&g) {
                Some(l) => *l,
                None => {
                    let l = crate::model::new_id();
                    self.local_of.insert(g, l);
                    self.gid_of.insert(l, g);
                    l
                }
            };
            a.id = local;
            match page.annotations.iter_mut().find(|x| x.id == local) {
                Some(x) => *x = a.clone(),
                None => page.annotations.push(a.clone()),
            }
            changed.push(a);
        }
        if page.annotations.len() > MAX_ANNOTS_PER_PAGE {
            page.annotations.truncate(MAX_ANNOTS_PER_PAGE);
        }
        // Order as the sender has it; unknown ones keep their place at the end.
        let rank: HashMap<AnnotId, usize> = order.iter().enumerate().filter_map(|(i, g)| self.local_of.get(g).map(|l| (*l, i))).collect();
        page.annotations.sort_by_key(|a| rank.get(&a.id).copied().unwrap_or(usize::MAX));
        if self.synced.len() < doc.pages.len() {
            self.synced.resize(doc.pages.len(), Vec::new());
        }
        let page = &doc.pages[pi];
        self.synced[pi] = Self::snapshot(page);
        if let Some(h) = history {
            h.apply_remote(page.uid, &changed, &removed);
        }
        doc.dirty = true;
        true
    }
}

/// A connected peer (host side).
struct PeerConn {
    tx: Sender<Record>,
    /// Session peer id once approved.
    id: Option<u16>,
    name: String,
}

pub struct Collab {
    pub open: bool,
    pub role: Option<Role>,
    pub name: String,
    pub join_code: String,
    pub port: u16,
    pub invite: Option<String>,
    /// Address shown in the invite (editable: VPN or public address).
    pub address: String,
    pub roster: Vec<(u16, String)>,
    /// Guests waiting for approval: (connection, name).
    pub pending: Vec<(u32, String)>,
    pub status: Option<String>,
    pub error: Option<String>,
    /// Pointers of the others: who -> (name, page, position, time).
    pub pointers: HashMap<u16, (String, usize, Pos2, f64)>,
    doc_uid: u64,
    sync: Sync,
    conns: HashMap<u32, PeerConn>,
    next_peer: u16,
    events_tx: Option<Sender<Net>>,
    events: Option<Receiver<Net>>,
    stop: Arc<AtomicBool>,
    last_check: f64,
    last_pointer: f64,
    sent_pointer: Option<(usize, Pos2)>,
    /// Guest: the welcome waiting for its PDF.
    welcome: Option<Msg>,
    /// Guest: the shared document is built but not installed yet.
    adopting: bool,
    /// Guest: the received document, until it is opened in a tab.
    pub incoming: Option<Document>,
}

impl Default for Collab {
    fn default() -> Self {
        let name = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default();
        Self {
            open: false,
            role: None,
            name: clean_name(&name),
            join_code: String::new(),
            port: DEFAULT_PORT,
            invite: None,
            address: String::new(),
            roster: Vec::new(),
            pending: Vec::new(),
            status: None,
            error: None,
            pointers: HashMap::new(),
            doc_uid: 0,
            sync: Sync::default(),
            conns: HashMap::new(),
            next_peer: 1,
            events_tx: None,
            events: None,
            stop: Arc::new(AtomicBool::new(false)),
            last_check: 0.0,
            last_pointer: 0.0,
            sent_pointer: None,
            welcome: None,
            adopting: false,
            incoming: None,
        }
    }
}

impl Collab {
    pub fn active(&self) -> bool {
        self.role.is_some()
    }

    /// Whether `doc` is the shared document.
    pub fn shares(&self, doc: &Document) -> bool {
        self.active() && doc.uid == self.doc_uid
    }

    fn channel(&mut self) -> Sender<Net> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.events_tx = Some(tx.clone());
        self.events = Some(rx);
        tx
    }

    fn send_to(&self, conn: u32, msg: Msg) {
        if let Some(c) = self.conns.get(&conn) {
            let _ = c.tx.send(Record::Msg(msg));
        }
    }

    /// Send to every approved peer except `except`.
    fn broadcast(&self, msg: &Msg, except: Option<u32>) {
        for (id, c) in &self.conns {
            if c.id.is_some() && Some(*id) != except {
                let _ = c.tx.send(Record::Msg(msg.clone()));
            }
        }
    }

    fn roster_msg(&self) -> Msg {
        let mut r = vec![(0u16, self.name.clone())];
        r.extend(self.conns.values().filter_map(|c| c.id.map(|id| (id, c.name.clone()))));
        Msg::Roster(r)
    }

    /// Host a session for `doc`.
    pub fn host(&mut self, doc: &Document, ctx: &egui::Context) -> Result<(), String> {
        self.leave();
        let listener = TcpListener::bind(("0.0.0.0", self.port)).or_else(|_| TcpListener::bind(("0.0.0.0", 0))).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let key = random_key();
        let ip = if self.address.trim().is_empty() { local_ip().map(|i| i.to_string()).unwrap_or_else(|| "127.0.0.1".into()) } else { self.address.trim().to_string() };
        let mut addrs = Vec::new();
        for host in ip.split(',') {
            let host = host.trim();
            let a = if host.contains(':') && host.parse::<SocketAddr>().is_ok() { host.parse::<SocketAddr>().ok() } else { format!("{host}:{port}").parse().ok().or_else(|| format!("[{host}]:{port}").parse().ok()) };
            addrs.extend(a);
        }
        if addrs.is_empty() {
            return Err(tr("Geçersiz adres.").into());
        }
        let invite = Invite { key, addrs };
        self.address = ip;
        self.invite = Some(invite.code());
        self.role = Some(Role::Host);
        self.doc_uid = doc.uid;
        self.sync = Sync { me: 0, ..Default::default() };
        self.sync.adopt(doc);
        self.next_peer = 1;
        self.roster = vec![(0, self.name.clone())];
        self.stop = Arc::new(AtomicBool::new(false));
        let events = self.channel();
        let stop = self.stop.clone();
        let psk = invite.psk();
        let ctx = ctx.clone();
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        std::thread::Builder::new()
            .name("inkboard-collab-listen".into())
            .spawn(move || {
                let mut conn_id = 0u32;
                let failures: Arc<std::sync::Mutex<Vec<Instant>>> = Default::default();
                let active = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                while !stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut s, _)) => {
                            let recent = {
                                let mut f = failures.lock().unwrap_or_else(|e| e.into_inner());
                                f.retain(|t| t.elapsed() < Duration::from_secs(60));
                                f.len()
                            };
                            // Too many bad attempts or too many people: refuse.
                            if recent >= 30 || active.load(Ordering::Relaxed) >= MAX_PEERS * 2 {
                                drop(s);
                                std::thread::sleep(Duration::from_millis(500));
                                continue;
                            }
                            let _ = s.set_nonblocking(false);
                            let _ = s.set_nodelay(true);
                            conn_id += 1;
                            let id = conn_id;
                            let events = events.clone();
                            let ctx = ctx.clone();
                            let active = active.clone();
                            active.fetch_add(1, Ordering::Relaxed);
                            let failures = failures.clone();
                            std::thread::spawn(move || {
                                match handshake(&mut s, &psk, false) {
                                    Ok(t) => run_channel(s, t, id, false, events, ctx),
                                    Err(_) => failures.lock().unwrap_or_else(|e| e.into_inner()).push(Instant::now()),
                                }
                                active.fetch_sub(1, Ordering::Relaxed);
                            });
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(100)),
                        Err(_) => std::thread::sleep(Duration::from_millis(200)),
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        self.status = Some(trf("Oturum açık: {} portunu dinliyor.", &[&port]));
        Ok(())
    }

    /// Join with an invite code.
    pub fn join(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let invite = Invite::parse(&self.join_code).ok_or(tr("Davet kodu geçersiz."))?;
        self.leave();
        self.doc_uid = 0;
        self.role = Some(Role::Guest);
        self.stop = Arc::new(AtomicBool::new(false));
        let events = self.channel();
        let ctx = ctx.clone();
        let name = self.name.clone();
        self.status = Some(tr("Bağlanılıyor…").into());
        std::thread::spawn(move || {
            let psk = invite.psk();
            let mut last = tr("Ev sahibine ulaşılamadı.").to_string();
            for addr in &invite.addrs {
                let mut s = match TcpStream::connect_timeout(addr, Duration::from_secs(5)) {
                    Ok(s) => s,
                    Err(e) => {
                        last = trf("{} adresine ulaşılamadı: {}", &[addr, &e]);
                        continue;
                    }
                };
                let _ = s.set_nodelay(true);
                match handshake(&mut s, &psk, true) {
                    Ok(t) => {
                        let (tx_ready, rx_ready) = std::sync::mpsc::channel::<Net>();
                        // Forward events; send Hello first through the
                        // channel's own sender.
                        run_channel(s, t, 0, true, tx_ready, ctx.clone());
                        while let Ok(ev) = rx_ready.recv() {
                            if let Net::Up { tx, .. } = &ev {
                                let _ = tx.send(Record::Msg(Msg::Hello { name: name.clone(), version: VERSION }));
                            }
                            if events.send(ev).is_err() {
                                return;
                            }
                            ctx.request_repaint();
                        }
                        return;
                    }
                    Err(e) => last = e,
                }
            }
            let _ = events.send(Net::Failed(last));
            ctx.request_repaint();
        });
        Ok(())
    }

    /// End the session (host) or leave it (guest).
    pub fn leave(&mut self) {
        if self.role.is_some() {
            for c in self.conns.values() {
                let _ = c.tx.send(Record::Msg(Msg::Bye));
            }
        }
        self.stop.store(true, Ordering::Relaxed);
        self.conns.clear();
        self.role = None;
        self.invite = None;
        self.roster.clear();
        self.pending.clear();
        self.pointers.clear();
        self.welcome = None;
        self.events = None;
        self.events_tx = None;
        self.status = None;
    }

    /// Host: let a waiting guest in.
    pub fn approve(&mut self, conn: u32, doc: &Document) {
        self.pending.retain(|(c, _)| *c != conn);
        if self.conns.values().filter(|c| c.id.is_some()).count() >= MAX_PEERS {
            self.send_to(conn, Msg::Denied { reason: tr("Oturum dolu.").into() });
            return;
        }
        let id = self.next_peer;
        self.next_peer += 1;
        let pages = self.sync.wire_pages(doc);
        let Some(c) = self.conns.get_mut(&conn) else { return };
        c.id = Some(id);
        let pdf = doc.base_bytes.clone();
        let _ = c.tx.send(Record::Msg(Msg::Welcome {
            you: id,
            title: doc.title.clone(),
            pages,
            measure: doc.measure.clone(),
            board: doc.board,
            board_dark: doc.board_dark,
            pdf_len: pdf.len() as u64,
        }));
        if !pdf.is_empty() {
            let _ = c.tx.send(Record::Blob(pdf.to_vec()));
        }
        let roster = self.roster_msg();
        if let Msg::Roster(r) = &roster {
            self.roster = r.clone();
        }
        self.broadcast(&roster, None);
    }

    pub fn reject(&mut self, conn: u32) {
        self.pending.retain(|(c, _)| *c != conn);
        self.send_to(conn, Msg::Denied { reason: tr("Ev sahibi katılımı onaylamadı.").into() });
        self.conns.remove(&conn);
    }

    /// Guest: build the shared document from the welcome and the PDF.
    fn build_document(&mut self, welcome: Msg, pdf: Vec<u8>) -> Result<Document, String> {
        let Msg::Welcome { you, title, mut pages, measure, board, board_dark, .. } = welcome else { return Err("no welcome".into()) };
        if pages.is_empty() || pages.len() > MAX_PAGES || !pages.iter().all(valid_page) {
            return Err(tr("Ev sahibinden geçersiz belge geldi.").into());
        }
        if !pdf.is_empty() && !pdf.windows(5).take(1024).any(|w| w == b"%PDF-") {
            return Err(tr("Ev sahibinden geçersiz belge geldi.").into());
        }
        self.sync = Sync { me: you, ..Default::default() };
        for p in &mut pages {
            p.uid = crate::model::new_page_uid();
            for a in &mut p.annotations {
                let g = a.id;
                let l = crate::model::new_id();
                a.id = l;
                self.sync.gid_of.insert(l, g);
                self.sync.local_of.insert(g, l);
            }
        }
        let base = Arc::new(pdf);
        let mut doc = Document {
            path: None,
            base_bytes: base.clone(),
            render_bytes: base,
            pages,
            measure,
            dirty: true,
            generation: 0,
            title: trf("{} (ortak)", &[&clean_name(&title)]),
            board,
            board_dark,
            uid: crate::model::new_page_uid(),
        };
        if doc.has_source_pdf() {
            if let Ok(b) = crate::pdfio::with_rotations(&doc.base_bytes, &doc.pages) {
                doc.render_bytes = b;
            }
        }
        self.sync.synced = doc.pages.iter().map(Sync::snapshot).collect();
        self.sync.measure = Some(doc.measure.clone());
        self.doc_uid = doc.uid;
        Ok(doc)
    }

    /// The shared document, wherever it is (active tab or parked).
    fn shared_doc<'a>(state: &'a mut crate::app::AppState) -> Option<(&'a mut Document, Option<&'a mut crate::model::History>)> {
        let uid = state.collab.doc_uid;
        if state.doc.as_ref().is_some_and(|d| d.uid == uid) {
            return state.doc.as_mut().map(|d| (d, Some(&mut state.history)));
        }
        state.tabs.parked_docs_mut().find(|d| d.uid == uid).map(|d| (d, None))
    }

    /// Network events, local changes and pointer; once per frame.
    pub fn pump(state: &mut crate::app::AppState, ctx: &egui::Context) {
        if !state.collab.active() {
            return;
        }
        let mut events = Vec::new();
        if let Some(rx) = &state.collab.events {
            while let Ok(e) = rx.try_recv() {
                events.push(e);
            }
        }
        for e in events {
            Self::handle(state, ctx, e);
            if !state.collab.active() {
                return;
            }
        }
        // The shared document was closed: end the session.
        {
            let uid = state.collab.doc_uid;
            let open = state.doc.as_ref().is_some_and(|d| d.uid == uid) || state.tabs.parked_docs().any(|d| d.uid == uid);
            if open {
                state.collab.adopting = false;
            }
            if uid != 0 && !open && !state.collab.adopting {
                state.collab.leave();
                state.info(tr("Ortak belge kapandı; oturum bitti."));
                return;
            }
        }
        // Local edits, ten times a second.
        let now = state.time;
        if now - state.collab.last_check >= 0.1 {
            state.collab.last_check = now;
            let collab = &mut state.collab;
            let uid = collab.doc_uid;
            let doc = if state.doc.as_ref().is_some_and(|d| d.uid == uid) { state.doc.as_ref() } else { state.tabs.parked_docs().find(|d| d.uid == uid) };
            if let Some(doc) = doc {
                if !collab.sync.synced.is_empty() || collab.role == Some(Role::Host) {
                    let msgs = collab.sync.local_changes(doc);
                    for m in &msgs {
                        collab.broadcast(m, None);
                    }
                }
            }
        }
        // Pointer, up to 20 times a second.
        if now - state.collab.last_pointer >= 0.05 {
            state.collab.last_pointer = now;
            let here = state.doc.as_ref().filter(|d| d.uid == state.collab.doc_uid).and_then(|_| {
                let pos = ctx.input(|i| i.pointer.hover_pos())?;
                if !state.view.canvas_rect.contains(pos) {
                    return None;
                }
                let page = state.view.page_at(pos)?;
                Some((page, state.view.screen_to_page(page, pos)))
            });
            if here != state.collab.sent_pointer {
                state.collab.sent_pointer = here;
                let me = state.collab.sync.me;
                let msg = match here {
                    Some((page, p)) => Msg::Pointer { who: me, page: page as u32, x: p.x, y: p.y },
                    None => Msg::Pointer { who: me, page: u32::MAX, x: 0.0, y: 0.0 },
                };
                state.collab.broadcast(&msg, None);
            }
        }
        // Forget pointers that stopped moving.
        state.collab.pointers.retain(|_, (_, _, _, t)| now - *t < 10.0);
        if !state.collab.pointers.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn handle(state: &mut crate::app::AppState, ctx: &egui::Context, e: Net) {
        let host = state.collab.role == Some(Role::Host);
        match e {
            Net::Up { conn, tx } => {
                state.collab.conns.insert(conn, PeerConn { tx, id: None, name: String::new() });
                if !host {
                    state.collab.status = Some(tr("Bağlandı; ev sahibinin onayı bekleniyor…").into());
                }
            }
            Net::Failed(e) => {
                state.collab.leave();
                state.collab.error = Some(e.clone());
                state.error(e);
            }
            Net::Down { conn, reason } => {
                if host {
                    let gone = state.collab.conns.remove(&conn);
                    state.collab.pending.retain(|(c, _)| *c != conn);
                    if let Some(PeerConn { id: Some(id), name, .. }) = gone {
                        state.collab.pointers.remove(&id);
                        let roster = state.collab.roster_msg();
                        if let Msg::Roster(r) = &roster {
                            state.collab.roster = r.clone();
                        }
                        state.collab.broadcast(&roster, None);
                        state.info(trf("{} oturumdan ayrıldı.", &[&name]));
                    }
                } else {
                    state.collab.leave();
                    state.collab.error = Some(reason.clone());
                    state.info(trf("Oturum bitti: {}", &[&reason]));
                }
            }
            Net::Got { conn, record } => match record {
                Record::Blob(pdf) => {
                    if host {
                        return;
                    }
                    if let Some(w) = state.collab.welcome.take() {
                        Self::finish_join(state, ctx, w, pdf);
                    }
                }
                Record::Msg(msg) => Self::message(state, ctx, conn, msg),
            },
        }
    }

    fn finish_join(state: &mut crate::app::AppState, ctx: &egui::Context, welcome: Msg, pdf: Vec<u8>) {
        match state.collab.build_document(welcome, pdf) {
            Ok(doc) => {
                state.collab.status = None;
                state.collab.adopting = true;
                state.collab.incoming = Some(doc);
                state.push(crate::app::Action::AdoptDocument);
                state.success(tr("Ortak oturuma katıldınız."));
                ctx.request_repaint();
            }
            Err(e) => {
                state.collab.leave();
                state.error(e);
            }
        }
    }

    fn message(state: &mut crate::app::AppState, ctx: &egui::Context, conn: u32, msg: Msg) {
        let host = state.collab.role == Some(Role::Host);
        let approved = state.collab.conns.get(&conn).is_some_and(|c| c.id.is_some());
        match msg {
            Msg::Hello { name, version } if host => {
                if version != VERSION {
                    state.collab.send_to(conn, Msg::Denied { reason: tr("Farklı InkBoard sürümü.").into() });
                    return;
                }
                let name = clean_name(&name);
                if let Some(c) = state.collab.conns.get_mut(&conn) {
                    if !c.name.is_empty() {
                        return;
                    }
                    c.name = name.clone();
                }
                state.collab.pending.push((conn, name.clone()));
                state.collab.open = true;
                state.info(trf("{} oturuma katılmak istiyor.", &[&name]));
            }
            Msg::Welcome { pdf_len, .. } if !host && state.collab.welcome.is_none() && state.collab.doc_uid == 0 => {
                if pdf_len > MAX_BLOB as u64 {
                    state.collab.leave();
                    state.error(tr("Ev sahibinden geçersiz belge geldi."));
                    return;
                }
                if pdf_len == 0 {
                    Self::finish_join(state, ctx, msg, Vec::new());
                } else {
                    state.collab.welcome = Some(msg);
                    state.collab.status = Some(tr("Belge alınıyor…").into());
                }
            }
            Msg::Denied { reason } if !host => {
                state.collab.leave();
                state.collab.error = Some(reason.clone());
                state.error(reason);
            }
            Msg::Roster(r) if !host => {
                state.collab.roster = r.into_iter().take(MAX_PEERS + 1).map(|(id, n)| (id, clean_name(&n))).collect();
            }
            Msg::Ops { page, upserts, removes, order } if approved || !host => {
                let relay = host.then(|| Msg::Ops { page, upserts: upserts.clone(), removes: removes.clone(), order: order.clone() });
                // The mapping lives in `collab`, the page in the document:
                // take the mapping out while the document is borrowed.
                let mut sync = std::mem::take(&mut state.collab.sync);
                let ok = match Self::shared_doc(state) {
                    Some((doc, history)) => sync.apply(doc, history, page as usize, upserts, &removes, &order),
                    None => false,
                };
                state.collab.sync = sync;
                if ok {
                    ctx.request_repaint();
                    if let Some(m) = relay {
                        state.collab.broadcast(&m, Some(conn));
                    }
                }
            }
            Msg::Measure(m) if approved || !host => {
                if m.ratio().is_finite() && m.ratio() > 0.0 {
                    state.collab.sync.measure = Some(m.clone());
                    let uid = state.collab.doc_uid;
                    if let Some(d) = state.doc.as_mut().filter(|d| d.uid == uid) {
                        d.measure = m.clone();
                    }
                    if host {
                        state.collab.broadcast(&Msg::Measure(m), Some(conn));
                    }
                }
            }
            Msg::Pointer { who, page, x, y } if approved || !host => {
                let who = if host { state.collab.conns.get(&conn).and_then(|c| c.id).unwrap_or(who) } else { who };
                if who == state.collab.sync.me {
                    return;
                }
                if page == u32::MAX || !(x.is_finite() && y.is_finite()) {
                    state.collab.pointers.remove(&who);
                } else {
                    let name = state.collab.roster.iter().find(|(id, _)| *id == who).map(|(_, n)| n.clone()).unwrap_or_default();
                    state.collab.pointers.insert(who, (name, page as usize, Pos2::new(x, y), state.time));
                }
                if host {
                    state.collab.broadcast(&Msg::Pointer { who, page, x, y }, Some(conn));
                }
            }
            Msg::Bye => {
                if !host {
                    state.collab.leave();
                    state.info(tr("Ev sahibi oturumu bitirdi."));
                }
            }
            _ => {}
        }
    }
}

/// Draw the other people's pointers on page `index`.
pub fn paint_page(painter: &egui::Painter, collab: &Collab, index: usize, xf: &crate::canvas::view::PageXform) {
    const COLORS: [egui::Color32; 6] = [
        egui::Color32::from_rgb(0xe0, 0x31, 0x31),
        egui::Color32::from_rgb(0x19, 0x71, 0xc2),
        egui::Color32::from_rgb(0x2f, 0x9e, 0x44),
        egui::Color32::from_rgb(0xf0, 0x8c, 0x00),
        egui::Color32::from_rgb(0x9c, 0x36, 0xb5),
        egui::Color32::from_rgb(0x0c, 0x85, 0x99),
    ];
    for (who, (name, page, pos, _)) in &collab.pointers {
        if *page != index {
            continue;
        }
        let c = COLORS[*who as usize % COLORS.len()];
        let p = xf.to_screen(*pos);
        painter.circle_filled(p, 5.0, c);
        painter.circle_stroke(p, 6.5, egui::Stroke::new(1.5, egui::Color32::WHITE));
        let galley = painter.layout_no_wrap(name.clone(), egui::FontId::proportional(12.0), egui::Color32::WHITE);
        let r = egui::Rect::from_min_size(p + egui::vec2(9.0, 6.0), galley.size() + egui::vec2(10.0, 4.0));
        painter.rect_filled(r, 4.0, c);
        painter.galley(r.min + egui::vec2(5.0, 2.0), galley, egui::Color32::WHITE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{InkPoint, PaperTemplate};
    use egui::{pos2, vec2, Color32};

    fn ink(x: f32) -> Annotation {
        let points = (0..5).map(|i| InkPoint::new(pos2(x + i as f32, 10.0), 0.5)).collect();
        Annotation::new(Kind::Ink { points, highlighter: false }, Color32::BLACK, 2.0, 1.0)
    }

    #[test]
    fn invite_codes_round_trip_and_reject_garbage() {
        let inv = Invite { key: random_key(), addrs: vec!["192.168.1.20:47321".parse().unwrap(), "[fd7a::1]:47321".parse().unwrap()] };
        let code = inv.code();
        assert_eq!(Invite::parse(&code), Some(inv.clone()));
        assert_eq!(Invite::parse(&format!("  {}  ", code.to_lowercase().replace("inkb1-", "inkb1-"))).map(|i| i.key), Some(inv.key));
        assert!(Invite::parse("inkb1-AAAA@1.2.3.4:5").is_none(), "short key");
        assert!(Invite::parse("hello").is_none());
        assert!(Invite::parse(&code.replace('@', "#")).is_none());
        assert_ne!(random_key(), random_key());
    }

    fn pair() -> (TcpStream, TcpStream) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (b, _) = l.accept().unwrap();
        (a, b)
    }

    #[test]
    fn wrong_invite_code_cannot_connect() {
        let good = Invite { key: random_key(), addrs: vec!["127.0.0.1:1".parse().unwrap()] };
        let bad = Invite { key: random_key(), ..good.clone() };
        let (mut g, mut h) = pair();
        let host = std::thread::spawn(move || handshake(&mut h, &good.psk(), false).is_ok());
        assert!(handshake(&mut g, &bad.psk(), true).is_err());
        assert!(!host.join().unwrap());
    }

    #[test]
    fn right_code_connects_and_tampering_is_caught() {
        let inv = Invite { key: random_key(), addrs: vec!["127.0.0.1:1".parse().unwrap()] };
        let psk = inv.psk();
        let (mut g, mut h) = pair();
        let host = std::thread::spawn(move || {
            let t = handshake(&mut h, &psk, false).unwrap();
            let mut out = vec![0u8; 1024];
            let a = read_frame(&mut h).unwrap();
            let ok = t.read_message(0, &a, &mut out).map(|n| out[..n].to_vec());
            // Second frame was altered in transit.
            let b = read_frame(&mut h).unwrap();
            let tampered = t.read_message(1, &b, &mut out).is_err();
            // Replay of the first frame under the next nonce.
            let replay = t.read_message(1, &a, &mut out).is_err();
            (ok.unwrap(), tampered, replay)
        });
        let t = handshake(&mut g, &inv.psk(), true).unwrap();
        let mut buf = vec![0u8; 1024];
        let n = t.write_message(0, b"hello", &mut buf).unwrap();
        write_frame(&mut g, &buf[..n]).unwrap();
        let n = t.write_message(1, b"world", &mut buf).unwrap();
        buf[3] ^= 1;
        write_frame(&mut g, &buf[..n]).unwrap();
        let (got, tampered, replay) = host.join().unwrap();
        assert_eq!(got, b"hello");
        assert!(tampered && replay);
    }

    #[test]
    fn channel_carries_messages_and_refuses_unasked_pdfs() {
        let inv = Invite { key: random_key(), addrs: vec!["127.0.0.1:1".parse().unwrap()] };
        let psk = inv.psk();
        let (mut g, mut h) = pair();
        let ctx = egui::Context::default();
        let (htx, hrx) = std::sync::mpsc::channel();
        let (gtx, grx) = std::sync::mpsc::channel();
        let c2 = ctx.clone();
        let host = std::thread::spawn(move || {
            let t = handshake(&mut h, &psk, false).unwrap();
            run_channel(h, t, 7, false, htx, c2);
        });
        let t = handshake(&mut g, &inv.psk(), true).unwrap();
        run_channel(g, t, 0, true, gtx, ctx);
        host.join().unwrap();
        let up = |rx: &Receiver<Net>| match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Net::Up { tx, .. } => tx,
            _ => panic!("expected Up"),
        };
        let (host_tx, guest_tx) = (up(&hrx), up(&grx));
        // Host -> guest: a message and a large PDF (several frames).
        let pdf: Vec<u8> = (0..300_000u32).map(|i| i as u8).collect();
        host_tx.send(Record::Msg(Msg::Pointer { who: 0, page: 1, x: 2.0, y: 3.0 })).unwrap();
        host_tx.send(Record::Blob(pdf.clone())).unwrap();
        match grx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Net::Got { record: Record::Msg(Msg::Pointer { page: 1, .. }), .. } => {}
            _ => panic!("expected pointer"),
        }
        match grx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Net::Got { record: Record::Blob(b), .. } => assert_eq!(b, pdf),
            _ => panic!("expected pdf"),
        }
        // Guest -> host: a PDF the host never asked for drops the guest.
        guest_tx.send(Record::Blob(vec![1, 2, 3])).unwrap();
        match hrx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Net::Down { conn: 7, .. } => {}
            _ => panic!("expected disconnect"),
        }
    }

    #[test]
    fn edits_travel_between_two_copies() {
        let mut a_doc = Document::new_notebook(PaperTemplate::Lined, vec2(595.0, 842.0), 2);
        a_doc.pages[0].annotations.push(ink(10.0));
        let mut a = Sync { me: 0, ..Default::default() };
        a.adopt(&a_doc);
        // Guest copy from the welcome.
        let wire = a.wire_pages(&a_doc);
        let mut b = Sync { me: 1, ..Default::default() };
        let mut b_doc = Document::new_notebook(PaperTemplate::Lined, vec2(595.0, 842.0), 2);
        b_doc.pages = wire;
        for p in &mut b_doc.pages {
            for x in &mut p.annotations {
                let l = crate::model::new_id();
                b.local_of.insert(x.id, l);
                b.gid_of.insert(l, x.id);
                x.id = l;
            }
        }
        b.synced = b_doc.pages.iter().map(Sync::snapshot).collect();
        b.measure = Some(b_doc.measure.clone());
        let deliver = |msgs: Vec<Msg>, to: &mut Sync, doc: &mut Document| {
            for m in msgs {
                if let Msg::Ops { page, upserts, removes, order } = m {
                    assert!(to.apply(doc, None, page as usize, upserts, &removes, &order));
                }
            }
        };
        let fps = |d: &Document, i: usize| d.pages[i].annotations.iter().map(|a| { let mut a = a.clone(); a.id = 0; a.fingerprint() }).collect::<Vec<_>>();

        // B adds a stroke on page 2 and moves A's stroke.
        b_doc.pages[1].annotations.push(ink(50.0));
        if let Kind::Ink { points, .. } = &mut b_doc.pages[0].annotations[0].kind {
            points[0] = InkPoint::new(pos2(99.0, 99.0), 0.5);
        }
        let msgs = b.local_changes(&b_doc);
        assert_eq!(msgs.len(), 2);
        deliver(msgs, &mut a, &mut a_doc);
        assert_eq!(fps(&a_doc, 0), fps(&b_doc, 0));
        assert_eq!(fps(&a_doc, 1), fps(&b_doc, 1));
        // Applying a remote change is not echoed back.
        assert!(a.local_changes(&a_doc).is_empty());

        // A deletes B's stroke.
        a_doc.pages[1].annotations.clear();
        deliver(a.local_changes(&a_doc), &mut b, &mut b_doc);
        assert!(b_doc.pages[1].annotations.is_empty());
        assert!(b.local_changes(&b_doc).is_empty());
    }

    #[test]
    fn hostile_content_is_refused() {
        let mut doc = Document::new_notebook(PaperTemplate::Blank, vec2(595.0, 842.0), 1);
        let mut s = Sync::default();
        s.adopt(&doc);
        let mut far = ink(0.0);
        if let Kind::Ink { points, .. } = &mut far.kind {
            points[0] = InkPoint::new(pos2(f32::NAN, 1.0), 0.5);
        }
        assert!(!valid_annotation(&far));
        assert!(!s.apply(&mut doc, None, 0, vec![far], &[], &[]));
        let mut fat = ink(0.0);
        fat.width = 1e9;
        assert!(!valid_annotation(&fat));
        let huge_text = Annotation::new(Kind::Text { rect: Rect::from_min_size(pos2(0.0, 0.0), vec2(10.0, 10.0)), text: "x".repeat(MAX_TEXT + 1), font_size: 12.0 }, Color32::BLACK, 1.0, 1.0);
        assert!(!valid_annotation(&huge_text));
        // Page that does not exist.
        assert!(!s.apply(&mut doc, None, 7, vec![ink(0.0)], &[], &[]));
        assert!(doc.pages[0].annotations.is_empty());
        assert_eq!(clean_name("  a\u{7}b\n  "), "ab");
        assert_eq!(clean_name(&"x".repeat(100)).len(), 40);
    }
}
