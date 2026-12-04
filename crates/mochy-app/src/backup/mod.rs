//! Backup & restore (Android `backup/**`, 8b007fcf "cloud backups").
//!
//! - Local: the user's data (settings, library database, taste data, covers,
//!   Audio Lab files …) to a `.zip` they pick, and back.
//! - Cloud: the same zip to a WebDAV server, by hand or on a schedule while
//!   Mochy runs. Android's Dropbox / OneDrive need Mochy's own registered app
//!   keys and are not ported.
//!
//! A restore is checked, the current data is backed up first
//! (`<data>/backups/before-restore-*.zip`), and the backup is unpacked to a
//! staging folder that is swapped in on the next start, before the database
//! and settings are opened ([`apply_pending_restore`]). The settings page
//! offers to restart right away.
//!
//! `app.rs` calls [`frame`] once per frame and [`on_exit`] when closing;
//! `main.rs` calls [`startup_cli`] and [`apply_pending_restore`].

pub mod archive;
mod ui;
pub mod webdav;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use mochy_core::settings::AppSettings;

use crate::services::Services;
use crate::ui::i18n::tr;
use webdav::{CloudBackupFile, WebDavAccount, WebDavCloud};

pub use ui::settings_section;

/// Where a backup or restore job stands, for the settings page.
#[derive(Debug, Clone, PartialEq)]
enum Job {
    Idle,
    Working { label: &'static str, progress: f32 },
    Done(String),
    Failed(String),
}

/// Changes a background job makes to the settings, applied on the UI thread.
#[derive(Debug, Clone)]
enum Patch {
    CloudBackedUp { at_ms: i64 },
}

struct Hub {
    svc: Services,
    job: Mutex<Job>,
    /// The connected WebDAV server (decrypted login).
    account: Mutex<Option<WebDavAccount>>,
    /// Address / username / password typed into the connect form.
    form: Mutex<(String, String, String)>,
    connecting: AtomicBool,
    cloud_list: Mutex<Option<Result<Vec<CloudBackupFile>, String>>>,
    patches: Mutex<Vec<Patch>>,
    /// A restore is staged: offer to restart.
    restart_ready: AtomicBool,
    /// Next time the schedule may try again after a failed automatic backup.
    retry_after: Mutex<Option<Instant>>,
    last_schedule_check: Mutex<Option<Instant>>,
}

static HUB: OnceLock<Arc<Hub>> = OnceLock::new();
static CTX: OnceLock<egui::Context> = OnceLock::new();
/// The settings page asked to restart now (read by `frame`).
static RESTART_REQUESTED: AtomicBool = AtomicBool::new(false);
/// Start Mochy again once this process has exited (read by `on_exit`).
static RELAUNCH: AtomicBool = AtomicBool::new(false);
/// What happened to a restore applied at this start.
static STARTUP_NOTICE: OnceLock<Result<String, String>> = OnceLock::new();

fn hub() -> Option<&'static Arc<Hub>> {
    HUB.get()
}

fn repaint() {
    if let Some(c) = CTX.get() {
        c.request_repaint();
    }
}

impl Hub {
    fn set_job(&self, j: Job) {
        *self.job.lock().unwrap() = j;
        repaint();
    }

    fn busy(&self) -> bool {
        matches!(*self.job.lock().unwrap(), Job::Working { .. })
    }

    /// Claim the job slot; false when another job runs.
    fn start(&self, label: &'static str) -> bool {
        let mut j = self.job.lock().unwrap();
        if matches!(*j, Job::Working { .. }) {
            return false;
        }
        *j = Job::Working { label, progress: 0.0 };
        repaint();
        true
    }

    fn progress(&self, label: &'static str, p: f32) {
        let mut j = self.job.lock().unwrap();
        if let Job::Working { label: l, progress } = &mut *j {
            *l = label;
            // whole percents: fewer repaints
            *progress = (p.clamp(0.0, 1.0) * 100.0).floor() / 100.0;
        }
        repaint();
    }
}

fn data_dir() -> PathBuf {
    mochy_storage::data_dir()
}

fn work_dir() -> PathBuf {
    data_dir().join("backup-work")
}

// ---------------------------------------------------------------------------
// Startup / restart
// ---------------------------------------------------------------------------

/// `--after-exit <pid>`: started by "Restart now" — wait for the old window
/// to close before taking the single-instance lock. Call before
/// `claim_single_instance`.
pub fn startup_cli() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--after-exit")
        && let Some(pid) = args.get(i + 1).and_then(|p| p.parse::<u32>().ok())
    {
        wait_for_exit(pid);
    }
}

fn wait_for_exit(pid: u32) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};
        const SYNCHRONIZE: u32 = 0x0010_0000;
        // SAFETY: plain Win32 calls on a handle we own and close.
        unsafe {
            let h = OpenProcess(SYNCHRONIZE, 0, pid);
            if !h.is_null() {
                let _ = WaitForSingleObject(h, 30_000);
                let _ = CloseHandle(h);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        std::thread::sleep(Duration::from_secs(2));
    }
    std::thread::sleep(Duration::from_millis(200));
}

/// Swap in a restore staged last time. Call at startup after the
/// single-instance lock and before the database / settings are opened.
pub fn apply_pending_restore() {
    let data = data_dir();
    match archive::apply_pending(&data) {
        None => {}
        Some(Ok(m)) => {
            tracing::info!(files = m.files.len(), from = %m.device, "restored a backup");
            let _ = STARTUP_NOTICE.set(Ok(format!("{} {}", tr("Restored the backup from"), format_date(m.created_at_ms / 1000))));
        }
        Some(Err(e)) => {
            tracing::error!("restoring the backup failed, the previous data was kept: {e}");
            let _ = STARTUP_NOTICE.set(Err(format!("{} {e}", tr("The restore didn't work and your previous data was kept:"))));
        }
    }
    let _ = std::fs::remove_dir_all(work_dir());
}

/// Called from `on_exit`: relaunch when the user chose "Restart now".
pub fn on_exit() {
    if !RELAUNCH.load(Ordering::Relaxed) {
        return;
    }
    match std::env::current_exe() {
        Ok(exe) => {
            if let Err(e) = std::process::Command::new(exe).arg("--after-exit").arg(std::process::id().to_string()).spawn() {
                tracing::error!("couldn't restart Mochy: {e}");
            }
        }
        Err(e) => tracing::error!("couldn't find Mochy to restart it: {e}"),
    }
}

fn request_restart() {
    RELAUNCH.store(true, Ordering::Relaxed);
    RESTART_REQUESTED.store(true, Ordering::Relaxed);
    repaint();
}

/// `yyyy-mm-dd hh:mm` (UTC) for messages.
fn format_date(unix_secs: i64) -> String {
    let s = webdav::names::stamp(unix_secs);
    // yyyyMMdd-HHmmss
    format!("{}-{}-{} {}:{} UTC", &s[0..4], &s[4..6], &s[6..8], &s[9..11], &s[11..13])
}

// ---------------------------------------------------------------------------
// Per frame
// ---------------------------------------------------------------------------

/// Per-frame housekeeping: settings patches from jobs and the automatic
/// cloud backup. True when the app should close now to restart.
pub fn frame(ctx: &egui::Context, svc: &Services, settings: &mut AppSettings) -> bool {
    let _ = CTX.set(ctx.clone());
    let hub = HUB.get_or_init(|| {
        Arc::new(Hub {
            svc: svc.clone(),
            job: Mutex::new(Job::Idle),
            account: Mutex::new(WebDavAccount::load()),
            form: Mutex::new(Default::default()),
            connecting: AtomicBool::new(false),
            cloud_list: Mutex::new(None),
            patches: Mutex::new(Vec::new()),
            restart_ready: AtomicBool::new(archive::pending(&data_dir()).is_some()),
            retry_after: Mutex::new(None),
            last_schedule_check: Mutex::new(None),
        })
    });
    apply_patches(hub, settings);
    schedule(hub, settings);
    if hub.busy() {
        ctx.request_repaint_after(Duration::from_millis(250));
    }
    RESTART_REQUESTED.swap(false, Ordering::Relaxed)
}

fn apply_patches(hub: &Hub, s: &mut AppSettings) {
    for p in std::mem::take(&mut *hub.patches.lock().unwrap()) {
        match p {
            Patch::CloudBackedUp { at_ms } => s.backup.last_cloud_backup_ms = at_ms,
        }
    }
}

/// The newest change to anything a backup holds.
fn last_change_ms(data: &Path) -> i64 {
    ["mochy.db", "mochy.db-wal", "settings.json", "taste_mixes.json"]
        .iter()
        .filter_map(|n| std::fs::metadata(data.join(n)).and_then(|m| m.modified()).ok())
        .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .max()
        .unwrap_or(0)
}

/// Whether an automatic backup is due (pure, for tests).
fn due(auto: bool, connected: bool, every_hours: u32, last_ms: i64, changed_ms: i64, now_ms: i64) -> bool {
    auto && connected && now_ms - last_ms >= every_hours.max(1) as i64 * 3_600_000 && changed_ms > last_ms
}

fn schedule(hub: &Arc<Hub>, s: &AppSettings) {
    if !s.backup.auto_cloud {
        return;
    }
    {
        // a cheap look once a minute is plenty
        let mut last = hub.last_schedule_check.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
            return;
        }
        *last = Some(Instant::now());
    }
    if hub.retry_after.lock().unwrap().is_some_and(|t| Instant::now() < t) || hub.busy() {
        return;
    }
    let connected = hub.account.lock().unwrap().is_some();
    let now = mochy_integrations::unix_millis();
    if due(true, connected, s.backup.every_hours, s.backup.last_cloud_backup_ms, last_change_ms(&data_dir()), now) {
        tracing::info!("automatic cloud backup");
        cloud_backup(hub, s.backup.include_sign_ins, s.backup.keep, true);
    }
}

// ---------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------

/// A `VACUUM INTO` copy of the live database through the app's DB worker
/// (None when the worker can't do it; the file is then snapshotted directly).
async fn db_snapshot(svc: &Services) -> Option<PathBuf> {
    let dir = work_dir();
    let _ = std::fs::create_dir_all(&dir);
    let dest = dir.join(format!("mochy-{}.db", mochy_integrations::unix_millis()));
    let d2 = dest.clone();
    match tokio::time::timeout(Duration::from_secs(120), svc.db.query(move |db| db.snapshot_to(&d2).map_err(|e| e.to_string()))).await {
        Ok(Ok(Ok(()))) => Some(dest),
        Ok(Ok(Err(e))) => {
            tracing::warn!("database snapshot failed, copying the file instead: {e}");
            None
        }
        _ => None,
    }
}

/// Snapshot + zip, off the UI thread.
async fn make_zip(hub: &Arc<Hub>, dest: PathBuf, include_sign_ins: bool, label: &'static str) -> Result<archive::Manifest, String> {
    let snap = db_snapshot(&hub.svc).await;
    let h = hub.clone();
    let snap2 = snap.clone();
    let r = tokio::task::spawn_blocking(move || {
        archive::create_backup(&data_dir(), snap2.as_deref(), &dest, include_sign_ins, &mut |p| h.progress(label, p))
    })
    .await
    .map_err(|e| e.to_string())?;
    if let Some(s) = snap {
        let _ = std::fs::remove_file(s);
    }
    r
}

fn backup_to_file(hub: &Arc<Hub>, dest: PathBuf, include_sign_ins: bool) {
    if !hub.start("Backing up…") {
        return;
    }
    let h = hub.clone();
    hub.svc.rt.spawn(async move {
        match make_zip(&h, dest.clone(), include_sign_ins, "Backing up…").await {
            Ok(m) => {
                tracing::info!(files = m.files.len(), "backup written");
                h.set_job(Job::Done(format!("{} {}", tr("Backed up to"), dest.display())));
            }
            Err(e) => h.set_job(Job::Failed(e)),
        }
    });
}

/// Profiles sheet → Export: the open profile's data into one zip (the same
/// backup as Settings → Storage, without sign-ins). False when another
/// backup job is running.
pub fn export_profile(dest: PathBuf) -> bool {
    let Some(h) = hub() else { return false };
    if h.busy() {
        return false;
    }
    backup_to_file(h, dest, false);
    true
}

/// Is a backup job running?
pub fn job_running() -> bool {
    hub().is_some_and(|h| h.busy())
}

/// How the last backup job ended (`None` while one runs or none ran).
pub fn job_result() -> Option<Result<String, String>> {
    match &*hub()?.job.lock().unwrap() {
        Job::Done(m) => Some(Ok(m.clone())),
        Job::Failed(e) => Some(Err(e.clone())),
        _ => None,
    }
}

/// Back up the current data to `<data>/backups/before-restore-*.zip`, then
/// check and stage `zip`. Used by both the file and the cloud restore.
async fn restore_from_zip(h: &Arc<Hub>, zip: PathBuf) -> Result<archive::Manifest, String> {
    // check before doing any work
    let z = zip.clone();
    tokio::task::spawn_blocking(move || archive::inspect(&z)).await.map_err(|e| e.to_string())??;
    let safety_dir = data_dir().join(archive::LOCAL_BACKUPS_DIR);
    let safety = safety_dir.join(format!("before-restore-{}.zip", webdav::names::stamp(mochy_integrations::unix_secs())));
    // the safety copy stays on this PC, so it keeps the sign-ins too
    make_zip(h, safety, true, "Backing up your current data first…").await.map_err(|e| format!("{} {e}", tr("Couldn't back up the current data first, so nothing was restored:")))?;
    archive::trim_local(&safety_dir, "before-restore-", 3);
    let h2 = h.clone();
    tokio::task::spawn_blocking(move || archive::stage_restore(&zip, &data_dir(), &mut |p| h2.progress("Checking the backup…", p)))
        .await
        .map_err(|e| e.to_string())?
}

fn restore_from_file(hub: &Arc<Hub>, zip: PathBuf) {
    if !hub.start("Checking the backup…") {
        return;
    }
    let h = hub.clone();
    hub.svc.rt.spawn(async move {
        match restore_from_zip(&h, zip).await {
            Ok(m) => {
                h.restart_ready.store(true, Ordering::Relaxed);
                h.set_job(Job::Done(format!("{} {}", tr("Ready to restore the backup from"), format_date(m.created_at_ms / 1000))));
            }
            Err(e) => h.set_job(Job::Failed(e)),
        }
    });
}

fn cloud_backup(hub: &Arc<Hub>, include_sign_ins: bool, keep: u32, automatic: bool) {
    let Some(account) = hub.account.lock().unwrap().clone() else { return };
    if !hub.start("Backing up…") {
        return;
    }
    let h = hub.clone();
    hub.svc.rt.spawn(async move {
        let device = archive::this_device();
        // stamped with when packing began, so a song played during a long upload still counts as new next time
        let started_ms = mochy_integrations::unix_millis();
        let name = webdav::names::new_name(&device, started_ms / 1000);
        let dir = work_dir();
        let _ = std::fs::create_dir_all(&dir);
        let zip = dir.join(&name);
        let result = async {
            make_zip(&h, zip.clone(), include_sign_ins, "Backing up…").await?;
            h.progress("Uploading…", 0.0);
            let bytes = tokio::fs::read(&zip).await.map_err(|e| e.to_string())?;
            let cloud = WebDavCloud::new(&account);
            cloud.upload(bytes, &name).await.map_err(|p| tr(p.message()).to_string())?;
            cloud.trim(&device, keep as usize).await;
            Ok::<(), String>(())
        }
        .await;
        let _ = std::fs::remove_file(&zip);
        match result {
            Ok(()) => {
                h.patches.lock().unwrap().push(Patch::CloudBackedUp { at_ms: started_ms });
                *h.retry_after.lock().unwrap() = None;
                *h.cloud_list.lock().unwrap() = None;
                h.set_job(if automatic { Job::Idle } else { Job::Done(tr("Backed up to the cloud.").to_string()) });
            }
            Err(e) => {
                tracing::warn!("cloud backup failed: {e}");
                if automatic {
                    // quiet: try again in half an hour, the page shows what went wrong
                    *h.retry_after.lock().unwrap() = Some(Instant::now() + Duration::from_secs(30 * 60));
                }
                h.set_job(Job::Failed(format!("{} {e}", tr("Cloud backup failed:"))));
            }
        }
    });
}

fn cloud_refresh_list(hub: &Arc<Hub>) {
    let Some(account) = hub.account.lock().unwrap().clone() else { return };
    let h = hub.clone();
    hub.svc.rt.spawn(async move {
        let r = WebDavCloud::new(&account).list().await.map_err(|p| tr(p.message()).to_string());
        *h.cloud_list.lock().unwrap() = Some(r);
        repaint();
    });
}

fn cloud_restore(hub: &Arc<Hub>, file: CloudBackupFile) {
    let Some(account) = hub.account.lock().unwrap().clone() else { return };
    if !hub.start("Downloading…") {
        return;
    }
    let h = hub.clone();
    hub.svc.rt.spawn(async move {
        let dir = work_dir();
        let _ = std::fs::create_dir_all(&dir);
        let zip = dir.join("restore.zip");
        let result = async {
            let bytes = WebDavCloud::new(&account).download(&file.name).await.map_err(|p| tr(p.message()).to_string())?;
            tokio::fs::write(&zip, bytes).await.map_err(|e| e.to_string())?;
            restore_from_zip(&h, zip.clone()).await
        }
        .await;
        let _ = std::fs::remove_file(&zip);
        match result {
            Ok(m) => {
                h.restart_ready.store(true, Ordering::Relaxed);
                h.set_job(Job::Done(format!("{} {}", tr("Ready to restore the backup from"), format_date(m.created_at_ms / 1000))));
            }
            Err(e) => h.set_job(Job::Failed(e)),
        }
    });
}

fn cloud_connect(hub: &Arc<Hub>, address: String, user: String, pass: String) {
    if hub.connecting.swap(true, Ordering::Relaxed) {
        return;
    }
    let h = hub.clone();
    hub.svc.rt.spawn(async move {
        match WebDavCloud::connect(&address, &user, &pass).await {
            Ok(acc) => match acc.save() {
                Ok(()) => {
                    *h.account.lock().unwrap() = Some(acc);
                    *h.form.lock().unwrap() = Default::default();
                    *h.cloud_list.lock().unwrap() = None;
                    h.set_job(Job::Done(tr("Connected to the backup server.").to_string()));
                }
                Err(e) => {
                    tracing::warn!("couldn't store the WebDAV login: {e}");
                    h.set_job(Job::Failed(tr("Couldn't save the login on this computer.").to_string()));
                }
            },
            Err(p) => h.set_job(Job::Failed(tr(p.message()).to_string())),
        }
        h.connecting.store(false, Ordering::Relaxed);
        repaint();
    });
}

fn cloud_disconnect(hub: &Hub) {
    WebDavAccount::forget();
    *hub.account.lock().unwrap() = None;
    *hub.cloud_list.lock().unwrap() = None;
    repaint();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedule_rules() {
        let h = 3_600_000;
        // never backed up, data exists: due
        assert!(due(true, true, 24, 0, 5, 30 * h));
        // off / not connected
        assert!(!due(false, true, 24, 0, 5, 30 * h));
        assert!(!due(true, false, 24, 0, 5, 30 * h));
        // too soon
        assert!(!due(true, true, 24, 10 * h, 11 * h, 20 * h));
        // time's up but nothing changed since
        assert!(!due(true, true, 24, 10 * h, 9 * h, 40 * h));
        assert!(due(true, true, 24, 10 * h, 12 * h, 40 * h));
        assert_eq!(format_date(1_796_136_219), "2026-12-01 14:43 UTC");
    }
}
