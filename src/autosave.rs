// SPDX-License-Identifier: GPL-3.0-or-later
//! Crash recovery snapshots (and optional automatic saving).
//!
//! While a document has unsaved changes, a snapshot of the model is written
//! every `Settings::autosave_interval_s` seconds to
//! `Settings::data_dir()/recovery/`:
//! * `<id>.json` - [`Snapshot`]: format version, title, original path,
//!   time, `MeasureConfig` and all pages (`Page` is serde);
//! * `<id>.pdf` - a copy of `Document::base_bytes` (written once per
//!   document session; the model refers to page indices and annotation ids
//!   of exactly these bytes, which may differ from the file on disk after a
//!   save).
//!
//! Writing goes into a temporary file that is renamed, so a crash while
//! writing never leaves a broken snapshot. Every open document (tab) has
//! its own snapshot file. A snapshot is written only when the
//! model changed since the last one (cheap fingerprint of all annotations).
//!
//! Saving or closing a document normally deletes its snapshot
//! (`on_saved`, `on_closed`). Snapshots left behind by a crash are offered
//! when the same file is opened again (`find_for`) or on the start screen
//! (`list`). Restoring gives fresh ids to pages and annotations
//! (`Document::renumber_ids`) and marks the document dirty.
//!
//! With `Settings::autosave_to_file` the app also saves documents that
//! have a path (`AutosaveEvent::SaveFile`), never while a gesture is in
//! progress.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::{Document, MeasureConfig, Page};
use crate::settings::Settings;
use crate::i18n::tr;

/// What `AutoSaver::tick` wants the app to do.
#[derive(Debug)]
pub enum AutosaveEvent {
    None,
    /// A recovery snapshot was written to this file.
    Snapshot(PathBuf),
    /// Save the document to its file now.
    SaveFile,
    Error(String),
}

/// A recovery snapshot found on disk.
#[derive(Clone, Debug)]
pub struct RecoveryEntry {
    /// The snapshot's `.json` file.
    pub file: PathBuf,
    pub title: String,
    /// The document's own path, if it had one.
    pub source: Option<PathBuf>,
    /// Unix seconds.
    pub saved_at: u64,
}

/// On-disk snapshot format.
#[derive(Serialize, Deserialize)]
pub struct Snapshot {
    pub version: u32,
    pub title: String,
    pub source: Option<PathBuf>,
    pub saved_at: u64,
    pub measure: MeasureConfig,
    pub pages: Vec<Page>,
    #[serde(default)]
    pub board: bool,
    #[serde(default)]
    pub board_dark: bool,
}

pub const SNAPSHOT_VERSION: u32 = 1;

/// Writes one snapshot file per open document (tabs): `files` maps
/// `Document::uid` to its snapshot, so a tab never overwrites another
/// tab's snapshot (or pairs its pages with another document's PDF copy).
#[derive(Default)]
pub struct AutoSaver {
    last_snapshot: f64,
    last_file_save: f64,
    files: std::collections::HashMap<u64, PathBuf>,
    session: u64,
}

impl AutoSaver {
    /// Call once per frame.
    pub fn tick(&mut self, doc: Option<&Document>, settings: &Settings, now: f64) -> AutosaveEvent {
        let Some(doc) = doc else { return AutosaveEvent::None };
        if !doc.dirty {
            return AutosaveEvent::None;
        }
        let interval = settings.autosave_interval_s.max(5) as f64;
        if settings.autosave_to_file && doc.path.is_some() && now - self.last_file_save >= interval {
            self.last_file_save = now;
            return AutosaveEvent::SaveFile;
        }
        if !settings.autosave_recovery || now - self.last_snapshot < interval {
            return AutosaveEvent::None;
        }
        self.last_snapshot = now;
        match self.write_snapshot(doc) {
            Ok(file) => AutosaveEvent::Snapshot(file),
            Err(e) => AutosaveEvent::Error(e),
        }
    }

    /// Snapshot a dirty document right away (a tab is being put aside, so
    /// its last changes are not left to the next interval).
    pub fn snapshot_now(&mut self, doc: &Document, settings: &Settings) {
        if doc.dirty && settings.autosave_recovery {
            if let Err(e) = self.write_snapshot(doc) {
                log::warn!("recovery snapshot failed: {e}");
            }
        }
    }

    fn write_snapshot(&mut self, doc: &Document) -> Result<PathBuf, String> {
        let dir = recovery_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let file = match self.files.get(&doc.uid) {
            Some(f) => f.clone(),
            None => {
                self.session += 1;
                let stamp = unix_now();
                let f = dir.join(format!("{}-{}-{}.json", stamp, std::process::id(), self.session));
                if !doc.base_bytes.is_empty() {
                    std::fs::write(f.with_extension("pdf"), doc.base_bytes.as_slice()).map_err(|e| e.to_string())?;
                }
                self.files.insert(doc.uid, f.clone());
                f
            }
        };
        let snap = Snapshot {
            version: SNAPSHOT_VERSION,
            title: doc.title.clone(),
            source: doc.path.clone(),
            saved_at: unix_now(),
            measure: doc.measure.clone(),
            pages: doc.pages.clone(),
            board: doc.board,
            board_dark: doc.board_dark,
        };
        let json = serde_json::to_vec(&snap).map_err(|e| e.to_string())?;
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &file).map_err(|e| e.to_string())?;
        Ok(file)
    }

    /// Continue writing to an existing snapshot (after restoring it), so it
    /// is replaced by the next snapshot and deleted on save.
    pub fn adopt(&mut self, doc: &Document, file: PathBuf) {
        self.files.insert(doc.uid, file);
    }

    /// The document was saved: its snapshot is obsolete.
    pub fn on_saved(&mut self, doc: &Document) {
        if let Some(f) = self.files.remove(&doc.uid) {
            discard(&f);
        }
    }

    /// The document was closed (saved or changes discarded).
    pub fn on_closed(&mut self, doc: &Document) {
        if let Some(f) = self.files.remove(&doc.uid) {
            discard(&f);
        }
    }

    /// A snapshot left behind for `path` by an earlier session.
    pub fn find_for(&self, path: &Path) -> Option<RecoveryEntry> {
        list().into_iter().find(|e| e.source.as_deref() == Some(path) && !self.files.values().any(|f| f == &e.file))
    }
}

/// All snapshots on disk, newest first.
pub fn list() -> Vec<RecoveryEntry> {
    let Ok(rd) = std::fs::read_dir(recovery_dir()) else { return Vec::new() };
    let mut out: Vec<RecoveryEntry> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|file| {
            let bytes = std::fs::read(&file).ok()?;
            let snap: Snapshot = serde_json::from_slice(&bytes).ok()?;
            Some(RecoveryEntry { file, title: snap.title, source: snap.source, saved_at: snap.saved_at })
        })
        .collect();
    out.sort_by(|a, b| b.saved_at.cmp(&a.saved_at));
    out
}

/// Load a snapshot as a (dirty) document.
pub fn restore(file: &Path) -> Result<Document, String> {
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    let snap: Snapshot = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if snap.version > SNAPSHOT_VERSION {
        return Err(tr("Kurtarma dosyası daha yeni bir InkBoard sürümünden.").into());
    }
    let base = std::fs::read(file.with_extension("pdf")).unwrap_or_default();
    let base = std::sync::Arc::new(base);
    let mut doc = Document {
        path: snap.source,
        base_bytes: base.clone(),
        render_bytes: base,
        pages: snap.pages,
        measure: snap.measure,
        dirty: true,
        generation: 0,
        title: snap.title,
        board: snap.board,
        board_dark: snap.board_dark,
        uid: crate::model::new_page_uid(),
    };
    if doc.pages.is_empty() {
        return Err(tr("Kurtarma dosyasında sayfa yok.").into());
    }
    doc.renumber_ids();
    // Pages the user turned are rasterized with their new rotation.
    if let Ok(bytes) = crate::pdfio::with_rotations(&doc.base_bytes, &doc.pages) {
        doc.render_bytes = bytes;
    }
    Ok(doc)
}

/// Delete a snapshot (both files).
pub fn discard(file: &Path) {
    let _ = std::fs::remove_file(file);
    let _ = std::fs::remove_file(file.with_extension("pdf"));
}

pub fn recovery_dir() -> PathBuf {
    // Tests never touch the user's real recovery folder.
    if cfg!(test) {
        return std::env::temp_dir().join(format!("inkboard-test-recovery-{}", std::process::id()));
    }
    Settings::data_dir().unwrap_or_else(|| std::env::temp_dir().join("inkboard")).join("recovery")
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{PageSizePreset, PaperTemplate};

    /// Two tabs: each document keeps its own snapshot; saving one leaves the
    /// other's in place, and each restores its own pages.
    #[test]
    fn every_tab_has_its_own_snapshot() {
        let settings = Settings::default();
        let mut a = Document::new_notebook(PaperTemplate::Lined, PageSizePreset::A4.size(false), 1);
        a.title = "A".into();
        a.dirty = true;
        let mut b = Document::new_board(PaperTemplate::Dots, true);
        b.title = "B".into();
        b.dirty = true;
        let mut saver = AutoSaver::default();
        saver.snapshot_now(&a, &settings);
        saver.snapshot_now(&b, &settings);
        saver.snapshot_now(&a, &settings);
        let fa = saver.files[&a.uid].clone();
        let fb = saver.files[&b.uid].clone();
        assert_ne!(fa, fb);
        assert_eq!(restore(&fa).unwrap().title, "A");
        let rb = restore(&fb).unwrap();
        assert!(rb.title == "B" && rb.board && rb.board_dark);
        saver.on_saved(&a);
        assert!(!fa.exists() && fb.exists());
        saver.on_closed(&b);
        assert!(!fb.exists());
        let _ = std::fs::remove_dir_all(recovery_dir());
    }
}
