//! Settings → Backup & restore.

use std::sync::atomic::Ordering;

use egui::{Color32, RichText, Ui};
use mochy_core::backup_settings::BackupSettings;
use mochy_core::settings::AppSettings;

use super::{Job, STARTUP_NOTICE, archive, hub, webdav};
use crate::ui::i18n::tr;
use crate::widgets::{self, TEXT, TEXT_DIM};

const ERROR: Color32 = Color32::from_rgb(0xFF, 0x8A, 0x8A);
const OK: Color32 = Color32::from_rgb(0x8A, 0xE0, 0x9A);

fn group(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    ui.add_space(10.0);
    ui.label(RichText::new(title).size(18.0).strong().color(TEXT));
    ui.add_space(6.0);
    egui::Frame::new().fill(widgets::SURFACE).corner_radius(14).inner_margin(16).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 10.0;
        body(ui);
    });
}

fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(12.0).color(TEXT_DIM));
}

fn every_label(h: u32) -> String {
    match h {
        1 => tr("Every hour").to_string(),
        24 => tr("Every day").to_string(),
        168 => tr("Every week").to_string(),
        h if h % 24 == 0 => format!("{} {} {}", tr("Every"), h / 24, tr("days")),
        h => format!("{} {h} {}", tr("Every"), tr("hours")),
    }
}

/// One-line entry point from `pages/settings.rs`.
pub fn settings_section(ui: &mut Ui, s: &mut AppSettings) {
    group(ui, tr("Backup & restore"), |ui| body(ui, &mut s.backup));
}

fn body(ui: &mut Ui, b: &mut BackupSettings) {
    hint(ui, tr("Save your library, playlists, likes, history, settings, Audio Lab and taste data to a .zip file, or to your own WebDAV cloud. Downloaded songs and caches are left out."));
    if let Some(n) = STARTUP_NOTICE.get() {
        match n {
            Ok(t) => ui.label(RichText::new(t).color(OK)),
            Err(e) => ui.label(RichText::new(e).color(ERROR)),
        };
    }
    let Some(h) = hub() else {
        hint(ui, tr("Backups become available once Mochy has finished starting."));
        return;
    };
    let job = h.job.lock().unwrap().clone();
    let busy = matches!(job, Job::Working { .. });

    ui.checkbox(&mut b.include_sign_ins, tr("Include sign-ins (YouTube, scrobbling)"));
    hint(ui, tr("Sign-ins are encrypted for your Windows account: they only work again when restored on this PC under the same Windows user. Leave this off for a backup you keep elsewhere."));

    // ---- local file ----
    ui.horizontal(|ui| {
        ui.add_enabled_ui(!busy, |ui| {
            if ui.button(tr("Back up to a file…")).clicked() {
                let name = webdav::names::new_name(&archive::this_device(), mochy_integrations::unix_secs());
                if let Some(path) = rfd::FileDialog::new().set_title(tr("Save backup")).set_file_name(&name).add_filter("Zip", &["zip"]).save_file() {
                    super::backup_to_file(h, path, b.include_sign_ins);
                }
            }
            if ui.button(tr("Restore from a file…")).clicked()
                && let Some(path) = rfd::FileDialog::new().set_title(tr("Restore backup")).add_filter("Zip", &["zip"]).pick_file()
            {
                super::restore_from_file(h, path);
            }
        });
    });

    // ---- job status ----
    match &job {
        Job::Idle => {}
        Job::Working { label, progress } => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr(label));
            });
            ui.add(egui::ProgressBar::new(*progress).show_percentage());
        }
        Job::Done(t) => {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(t).color(OK));
                if ui.small_button(tr("OK")).clicked() {
                    h.set_job(Job::Idle);
                }
            });
        }
        Job::Failed(e) => {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(e).color(ERROR));
                if ui.small_button(tr("OK")).clicked() {
                    h.set_job(Job::Idle);
                }
            });
        }
    }

    // ---- restart prompt ----
    if h.restart_ready.load(Ordering::Relaxed) && !busy {
        egui::Frame::new().fill(widgets::SURFACE_2).corner_radius(10).inner_margin(12).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(tr("Restart Mochy to finish restoring")).strong());
            hint(ui, tr("The backup is checked and waiting. It replaces your current data when Mochy starts again; a copy of your current data was saved in the backups folder first."));
            ui.horizontal(|ui| {
                if ui.button(tr("Restart now")).clicked() {
                    super::request_restart();
                }
                if ui.small_button(tr("Cancel the restore")).clicked() {
                    archive::cancel_pending(&super::data_dir());
                    h.restart_ready.store(false, Ordering::Relaxed);
                }
                if ui.small_button(tr("Open the backups folder")).clicked() {
                    let dir = super::data_dir().join(archive::LOCAL_BACKUPS_DIR);
                    let _ = std::fs::create_dir_all(&dir);
                    ui.ctx().open_url(egui::OpenUrl::new_tab(format!("file:///{}", dir.display().to_string().replace('\\', "/"))));
                }
            });
        });
    }

    // ---- WebDAV cloud ----
    ui.separator();
    ui.label(RichText::new(tr("Cloud backup (WebDAV)")).strong().size(15.0));
    let account = h.account.lock().unwrap().clone();
    match account {
        None => {
            hint(ui, tr("Works with Nextcloud, ownCloud, pCloud, Koofr, Yandex Disk, a NAS and any other WebDAV server. Backups go to a \"Mochy Backups\" folder there. The login is kept encrypted on this computer."));
            let connecting = h.connecting.load(Ordering::Relaxed);
            let mut form = h.form.lock().unwrap();
            let (addr, user, pass) = &mut *form;
            ui.horizontal(|ui| {
                ui.add_sized([90.0, 18.0], egui::Label::new(tr("Server address")));
                ui.add(egui::TextEdit::singleline(addr).hint_text("https://cloud.example.com/remote.php/dav/files/me/").desired_width(320.0));
            });
            ui.horizontal(|ui| {
                ui.add_sized([90.0, 18.0], egui::Label::new(tr("Username")));
                ui.add(egui::TextEdit::singleline(user).desired_width(200.0));
            });
            ui.horizontal(|ui| {
                ui.add_sized([90.0, 18.0], egui::Label::new(tr("Password")));
                ui.add(egui::TextEdit::singleline(pass).password(true).desired_width(200.0));
            });
            hint(ui, tr("Use an app password if your cloud offers one."));
            let mut connect = None;
            ui.horizontal(|ui| {
                if connecting {
                    ui.spinner();
                    ui.label(tr("Connecting…"));
                } else if ui.add_enabled(!addr.trim().is_empty() && !user.trim().is_empty(), egui::Button::new(tr("Connect"))).clicked() {
                    connect = Some((addr.trim().to_string(), user.trim().to_string(), pass.clone()));
                }
            });
            drop(form);
            if let Some((a, u, p)) = connect {
                super::cloud_connect(h, a, u, p);
            }
        }
        Some(acc) => {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} {} ({})", tr("Connected to"), acc.host(), acc.username)).color(OK));
                if ui.small_button(tr("Disconnect")).clicked() {
                    super::cloud_disconnect(h);
                    b.auto_cloud = false;
                }
            });
            let last = if b.last_cloud_backup_ms > 0 { super::format_date(b.last_cloud_backup_ms / 1000) } else { tr("never").to_string() };
            hint(ui, &format!("{} {last}", tr("Last cloud backup:")));
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    if ui.button(tr("Back up now")).clicked() {
                        super::cloud_backup(h, b.include_sign_ins, b.keep, false);
                    }
                    if ui.button(tr("Show backups")).clicked() {
                        super::cloud_refresh_list(h);
                    }
                });
            });
            ui.checkbox(&mut b.auto_cloud, tr("Back up automatically while Mochy runs"));
            ui.add_enabled_ui(b.auto_cloud, |ui| {
                ui.horizontal(|ui| {
                    ui.label(tr("How often"));
                    egui::ComboBox::from_id_salt("backup_every").selected_text(every_label(b.every_hours)).show_ui(ui, |ui| {
                        for step in BackupSettings::EVERY_HOURS_STEPS {
                            ui.selectable_value(&mut b.every_hours, step, every_label(step));
                        }
                    });
                });
                hint(ui, tr("Skipped when nothing changed since the last backup."));
            });
            ui.horizontal(|ui| {
                ui.label(tr("Keep this PC's newest"));
                ui.add(egui::Slider::new(&mut b.keep, 1..=BackupSettings::MAX_KEEP));
            });
            let list = h.cloud_list.lock().unwrap().clone();
            match list {
                None => {}
                Some(Err(e)) => {
                    ui.label(RichText::new(e).color(ERROR));
                }
                Some(Ok(files)) if files.is_empty() => hint(ui, tr("No backups on the server yet.")),
                Some(Ok(files)) => {
                    let me = archive::this_device();
                    for f in files {
                        egui::Frame::new().fill(widgets::SURFACE_2).corner_radius(8).inner_margin(8).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let device = f.device();
                                let who = if device == me { tr("this PC").to_string() } else { device };
                                ui.label(RichText::new(&f.name).color(TEXT));
                                ui.label(RichText::new(format!("{who} · {:.1} MB", f.bytes as f64 / 1_048_576.0)).size(12.0).color(TEXT_DIM));
                                if ui.add_enabled(!busy, egui::Button::new(tr("Restore"))).clicked() {
                                    super::cloud_restore(h, f.clone());
                                }
                            });
                        });
                    }
                }
            }
        }
    }
    hint(ui, tr("Dropbox and OneDrive backups from Mochy for Android need Mochy's own app keys and aren't available on desktop. Android backups can't be restored here."));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Headless draw without the hub (before `frame` ran).
    #[test]
    fn section_draws_without_hub() {
        let ctx = egui::Context::default();
        let mut s = AppSettings::default();
        for _ in 0..2 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| settings_section(ui, &mut s));
            });
            out.textures_delta.clear();
        }
        assert_eq!(s.backup, BackupSettings::default());
    }
}
