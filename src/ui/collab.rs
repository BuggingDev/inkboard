// SPDX-License-Identifier: GPL-3.0-or-later
//! Live collaboration window: host or join a session, approve guests.

use crate::app::AppState;
use crate::collab::Role;
use crate::i18n::{tr, trf};
use crate::icons;

pub fn show(ctx: &egui::Context, state: &mut AppState) {
    if !state.collab.open {
        return;
    }
    let mut open = true;
    let mut host_now = false;
    let mut approve: Option<u32> = None;
    egui::Window::new(trf("{}  Birlikte çalış", &[&icons::COLLAB]))
        .id(egui::Id::unique("collab-window"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(460.0)
        .show(ctx, |ui| {
            let has_doc = state.doc.is_some();
            let c = &mut state.collab;
            match c.role {
                None => {
                    ui.label(tr("Aynı PDF üzerinde birkaç kişi aynı anda çizer; sunucu ya da hesap yok. Bağlantı uçtan uca şifreli: davet kodunu bilmeyen bağlanamaz, göremez, değiştiremez."));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(tr("Adınız"));
                        ui.add(egui::TextEdit::singleline(&mut c.name).char_limit(40).desired_width(200.0));
                    });
                    ui.separator();
                    ui.strong(tr("Oturum başlat"));
                    ui.horizontal(|ui| {
                        ui.label(tr("Adres"));
                        ui.add(egui::TextEdit::singleline(&mut c.address).hint_text(tr("otomatik (yerel ağ)")).desired_width(200.0));
                        ui.label(tr("Port"));
                        ui.add(egui::DragValue::new(&mut c.port).range(1024..=65535));
                    });
                    ui.label(
                        egui::RichText::new(tr("Aynı ağda doğrudan çalışır. İnternet üzerinden: ücretsiz bir VPN (Tailscale, ZeroTier) adresinizi yazın ya da modeminizde bu portu yönlendirin."))
                            .small()
                            .weak(),
                    );
                    if ui.add_enabled(has_doc, egui::Button::new(trf("{}  Açık belgeyi paylaş", &[&icons::COLLAB]))).clicked() {
                        host_now = true;
                    }
                    ui.separator();
                    ui.strong(tr("Katıl"));
                    ui.add(egui::TextEdit::singleline(&mut c.join_code).hint_text("inkb1-…").desired_width(f32::INFINITY));
                    if ui.add_enabled(!c.join_code.trim().is_empty(), egui::Button::new(tr("Katıl"))).clicked() {
                        if let Err(e) = c.join(ctx) {
                            c.error = Some(e);
                        }
                    }
                }
                Some(Role::Host) => {
                    ui.label(tr("Oturum açık. Davet kodunu güvendiğiniz kişilere güvenli bir yoldan gönderin; her katılımı ayrıca siz onaylarsınız."));
                    if let Some(code) = c.invite.clone() {
                        ui.horizontal(|ui| {
                            ui.add(egui::Label::new(egui::RichText::new(&code).monospace()).selectable(true).wrap());
                            if ui.button(icons::rich(icons::COPY, 14.0)).on_hover_text(tr("Kopyala")).clicked() {
                                ui.ctx().copy_text(code.clone());
                            }
                        });
                    }
                    for (conn, name) in c.pending.clone() {
                        ui.horizontal(|ui| {
                            ui.label(trf("{} katılmak istiyor.", &[&name]));
                            if ui.button(tr("Kabul et")).clicked() {
                                approve = Some(conn);
                            }
                            if ui.button(tr("Reddet")).clicked() {
                                c.reject(conn);
                            }
                        });
                    }
                }
                Some(Role::Guest) => {}
            }
            if c.role.is_some() {
                ui.separator();
                ui.label(egui::RichText::new(tr("Katılımcılar")).strong());
                for (id, name) in &c.roster {
                    let me = if *id == 0 { trf("{} (ev sahibi)", &[name]) } else { name.clone() };
                    ui.label(format!("• {me}"));
                }
                ui.label(egui::RichText::new(tr("Oturum sürerken sayfa ekleme, silme, taşıma ve döndürme kapalıdır.")).small().weak());
                let label = if c.role == Some(Role::Host) { tr("Oturumu bitir") } else { tr("Ayrıl") };
                if ui.button(label).clicked() {
                    c.leave();
                }
            }
            if let Some(s) = &c.status {
                ui.horizontal(|ui| {
                    if c.role == Some(Role::Guest) && c.roster.is_empty() {
                        ui.spinner();
                    }
                    ui.label(s);
                });
            }
            if let Some(e) = &c.error {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
        });
    if host_now {
        if let Some(doc) = state.doc.as_ref() {
            state.collab.error = None;
            if let Err(e) = state.collab.host(doc, ctx) {
                state.collab.error = Some(e);
            }
        }
    }
    if let (Some(conn), Some(doc)) = (approve, state.doc.as_ref()) {
        if state.collab.shares(doc) {
            state.collab.approve(conn, doc);
        } else if let Some(d) = state.tabs.parked_docs().find(|d| state.collab.shares(d)) {
            state.collab.approve(conn, d);
        }
    }
    if !open {
        state.collab.open = false;
    }
}
