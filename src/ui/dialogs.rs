// SPDX-License-Identifier: GPL-3.0-or-later
//! Native file dialogs and modal dialogs.
//!
//! File dialogs (rfd) run on a background thread so the window keeps
//! repainting (and pen input keeps flowing) while they are open; the result
//! is picked up by `Dialogs::poll` once per frame. On Linux rfd talks to
//! the XDG desktop portal (GNOME, KDE, ...) and falls back to GTK; only one
//! dialog can be open at a time (`is_busy`).
//!
//! Modals (egui `Modal`, centered, dimmed background, Escape = cancel):
//! * `Unsaved(action)`: "Kaydedilmemiş değişiklikler" - Kaydet (pushes
//!   `Action::SaveThen(action)`), Kaydetme (`Action::Force(action)`),
//!   Vazgeç;
//! * `Recovery(entry)`: "Kurtarılabilir çalışma bulundu" with the time of
//!   the snapshot - Geri yükle (`RestoreRecovery`), Sil
//!   (`DiscardRecovery`), Sonra;
//! * `Error(text)`: message + Tamam;
//! * `Shortcuts`: two-column cheat sheet from `shortcuts::cheatsheet`,
//!   grouped;
//! * `About`: app icon, name, version, "GPL-3.0-or-later", credits (MingCute
//!   Icons - Apache-2.0, Ubuntu font, egui, hayro, lopdf), link to the
//!   project page.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use crate::app::{Action, AppState};
use crate::autosave::RecoveryEntry;
use crate::i18n::{tr, trf};

/// What a file dialog is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileRequest {
    OpenPdf,
    SavePdfAs,
    ExportPng,
    /// Pick a folder.
    ExportAllPng,
    /// Pick a picture to insert.
    InsertImage,
    SaveFlattened,
}

/// The modal dialog currently shown.
#[derive(Clone, Debug, Default)]
pub enum Modal {
    #[default]
    None,
    Unsaved(Box<Action>),
    Recovery(RecoveryEntry),
    Error(String),
    Shortcuts,
    About,
}

#[derive(Default)]
pub struct Dialogs {
    pub modal: Modal,
    pending: Option<(FileRequest, Receiver<Option<PathBuf>>)>,
}

impl Dialogs {
    /// Open a native file dialog for `kind`, starting in `dir`, suggesting
    /// `name`. Ignored while another dialog is open.
    pub fn request(&mut self, kind: FileRequest, dir: Option<PathBuf>, name: Option<String>) {
        if self.pending.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut d = rfd::FileDialog::new();
            if let Some(dir) = dir.filter(|d| d.is_dir()) {
                d = d.set_directory(dir);
            }
            if let Some(name) = name {
                d = d.set_file_name(name);
            }
            let result = match kind {
                FileRequest::OpenPdf => d.add_filter("PDF", &["pdf", "PDF"]).set_title(tr("PDF aç")).pick_file(),
                FileRequest::SavePdfAs => d.add_filter("PDF", &["pdf"]).set_title(tr("Farklı kaydet")).save_file(),
                FileRequest::SaveFlattened => d.add_filter("PDF", &["pdf"]).set_title(tr("Düzleştirilmiş kopya kaydet")).save_file(),
                FileRequest::ExportPng => d.add_filter("PNG", &["png"]).set_title(tr("PNG olarak dışa aktar")).save_file(),
                FileRequest::ExportAllPng => d.set_title(tr("Klasör seç")).pick_folder(),
                FileRequest::InsertImage => d.add_filter(tr("Görsel"), &["png", "jpg", "jpeg", "PNG", "JPG", "JPEG"]).set_title(tr("Görsel ekle")).pick_file(),
            };
            let _ = tx.send(result);
        });
        self.pending = Some((kind, rx));
    }

    /// A finished file dialog: what it was for and the chosen path.
    pub fn poll(&mut self) -> Option<(FileRequest, PathBuf)> {
        let (kind, rx) = self.pending.as_ref()?;
        match rx.try_recv() {
            Ok(result) => {
                let kind = *kind;
                self.pending = None;
                result.map(|p| (kind, p))
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.pending = None;
                None
            }
        }
    }

    /// A native file dialog is open.
    pub fn is_busy(&self) -> bool {
        self.pending.is_some()
    }

    pub fn has_modal(&self) -> bool {
        !matches!(self.modal, Modal::None)
    }
}

/// Show the current modal, if any.
pub fn show(ctx: &egui::Context, state: &mut AppState) {
    if state.dialogs.is_busy() {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    let modal = std::mem::take(&mut state.dialogs.modal);
    let keep = match &modal {
        Modal::None => false,
        Modal::Unsaved(action) => {
            let mut keep = true;
            egui::Modal::new(egui::Id::unique("modal-unsaved")).show(ctx, |ui| {
                ui.heading(tr("Kaydedilmemiş değişiklikler"));
                ui.label(tr("Değişiklikler kaydedilsin mi?"));
                ui.horizontal(|ui| {
                    if ui.button(tr("Kaydet")).clicked() {
                        state.push(Action::SaveThen(action.clone()));
                        keep = false;
                    }
                    if ui.button(tr("Kaydetme")).clicked() {
                        state.push(Action::Force(action.clone()));
                        keep = false;
                    }
                    if ui.button(tr("Vazgeç")).clicked() {
                        keep = false;
                    }
                });
            });
            keep
        }
        Modal::Recovery(entry) => {
            let mut keep = true;
            egui::Modal::new(egui::Id::unique("modal-recovery")).show(ctx, |ui| {
                ui.heading(tr("Kurtarılabilir çalışma bulundu"));
                ui.label(entry.title.clone());
                ui.horizontal(|ui| {
                    if ui.button(tr("Geri yükle")).clicked() {
                        state.push(Action::RestoreRecovery(entry.file.clone()));
                        keep = false;
                    }
                    if ui.button(tr("Sil")).clicked() {
                        state.push(Action::DiscardRecovery(entry.file.clone()));
                        keep = false;
                    }
                    if ui.button(tr("Sonra")).clicked() {
                        keep = false;
                    }
                });
            });
            keep
        }
        Modal::Error(text) => {
            let mut keep = true;
            egui::Modal::new(egui::Id::unique("modal-error")).show(ctx, |ui| {
                ui.heading(tr("Hata"));
                ui.label(text.as_str());
                if ui.button(tr("Tamam")).clicked() {
                    keep = false;
                }
            });
            keep
        }
        Modal::Shortcuts => {
            let mut keep = true;
            egui::Modal::new(egui::Id::unique("modal-shortcuts")).show(ctx, |ui| {
                ui.heading(tr("Klavye kısayolları"));
                for (group, items) in crate::shortcuts::cheatsheet() {
                    ui.label(egui::RichText::new(group).strong());
                    for (keys, what) in items {
                        ui.label(format!("{keys} — {what}"));
                    }
                }
                if ui.button(tr("Kapat")).clicked() {
                    keep = false;
                }
            });
            keep
        }
        Modal::About => {
            let mut keep = true;
            egui::Modal::new(egui::Id::unique("modal-about")).show(ctx, |ui| {
                ui.heading("InkBoard");
                ui.label(trf("Sürüm {}", &[&env!("CARGO_PKG_VERSION")]));
                ui.label(tr("GPL-3.0 lisanslı özgür ve açık kaynak PDF not alma uygulaması."));
                ui.label(tr("Simgeler: MingCute Icons (Apache-2.0)"));
                ui.hyperlink_to(tr("Proje sayfası"), env!("CARGO_PKG_REPOSITORY"));
                if ui.button(tr("Kapat")).clicked() {
                    keep = false;
                }
            });
            keep
        }
    };
    // A modal may have been replaced by an action this frame; keep the new one.
    if keep && matches!(state.dialogs.modal, Modal::None) {
        state.dialogs.modal = modal;
    }
}
