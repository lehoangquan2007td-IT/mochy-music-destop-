//! Auto-updater via GitHub Releases.
//!
//! Replaces the program files shipped in the release zip (`mochy-app.exe`,
//! `mochy-signin.exe`, `WebView2Loader.dll`); user data in
//! `%LOCALAPPDATA%\MochyMusic` (`yt_session.bin`, `settings.json`, `mochy.db`)
//! is never touched.
//!
//! Flow:
//! 1. `check_for_updates` asks the GitHub API for the latest release.
//! 2. `download_and_prepare` downloads the zip (stall timeout, cancellable),
//!    verifies size + SHA-256, and extracts the program files into
//!    `<app dir>\mochy-update\`.
//! 3. On exit the app runs `<app dir>\mochy-update\mochy-app.exe --apply-update
//!    <pid> <target exe> <version>`. That helper waits for the old process,
//!    backs up and replaces each file (rolling everything back on failure),
//!    then **always** relaunches the target exe with `--cleanup-update`.
//! 4. A failure is written to `<cache>\update_error.txt`; the relaunched app
//!    shows it (`take_last_error`).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::services::{AppMsg, Bus};

pub const GITHUB_LATEST_URL: &str =
    "https://api.github.com/repos/lehoangquan2007td-IT/mochy-music-destop-/releases/latest";

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The main executable inside the release zip (required).
const APP_EXE: &str = "mochy-app.exe";
/// Every program file the updater replaces. `APP_EXE` must be first.
const PROGRAM_FILES: [&str; 3] = [APP_EXE, "mochy-signin.exe", "WebView2Loader.dll"];
/// Staging folder (next to the app exe) holding the extracted new files.
const STAGING_DIR: &str = "mochy-update";
/// Abort the download when no data arrives for this long.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);

/// Metadata of a newer GitHub Release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    /// Normalized semver string without leading `v` (e.g. `"0.1.7"`).
    pub version: String,
    /// Original git tag (e.g. `"v0.1.7"`).
    pub tag: String,
    /// Release title on GitHub.
    pub title: String,
    /// Release notes / changelog (`body`) from GitHub.
    pub notes: String,
    /// Direct download URL for the Windows x64 zip asset.
    pub download_url: String,
    /// Asset file name.
    pub asset_name: String,
    /// Expected size in bytes (0 if unknown).
    pub size_bytes: u64,
    /// Expected SHA-256 (upper-case hex): GitHub's asset `digest`, else the
    /// checksum listed for this asset in the release notes.
    pub sha256: Option<String>,
}

/// Messages sent from background update tasks to the UI thread.
/// `id` identifies the download attempt so messages from a cancelled one are ignored.
#[derive(Debug, Clone)]
pub enum UpdateMsg {
    Checked { manual: bool, result: Result<Option<ReleaseInfo>, String> },
    Progress { id: u64, downloaded: u64, total: Option<u64> },
    ReadyToInstall { id: u64, staging: PathBuf, version: String },
    Error { id: u64, message: String },
}

/// UI state machine for the centered update modal.
#[derive(Debug, Clone, Default)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    Available(ReleaseInfo),
    Downloading { info: ReleaseInfo, downloaded: u64, total: Option<u64> },
    Error { info: Option<ReleaseInfo>, message: String },
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    /// `"sha256:<hex>"`, computed by GitHub for uploaded assets.
    #[serde(default)]
    digest: Option<String>,
}

/// Parse a version string (with or without leading `v`/`V`) into `semver::Version`.
pub fn parse_semver(s: &str) -> Option<semver::Version> {
    let trimmed = s.trim().trim_start_matches(['v', 'V']);
    semver::Version::parse(trimmed).ok()
}

/// True when `remote_tag` represents a strictly newer version than `current`.
pub fn is_newer(remote_tag: &str, current: &str) -> bool {
    match (parse_semver(remote_tag), parse_semver(current)) {
        (Some(r), Some(c)) => r > c,
        _ => false,
    }
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// `"sha256:<hex>"` (GitHub asset digest) → upper-case hex.
fn parse_digest(d: &str) -> Option<String> {
    let hex = d.trim().strip_prefix("sha256:")?;
    is_sha256_hex(hex).then(|| hex.to_ascii_uppercase())
}

/// Extract the SHA-256 for `asset_name` from release notes.
///
/// Only lines mentioning "sha256"/"sha-256" are considered. With a single
/// checksum in the notes it is used; with several, the one on (or right after)
/// a line naming the asset wins, otherwise `None` (ambiguous).
pub fn extract_sha256(body: &str, asset_name: &str) -> Option<String> {
    let lines: Vec<&str> = body.lines().collect();
    let asset = asset_name.to_ascii_lowercase();
    let mut found: Vec<(usize, String)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let lower = line.to_ascii_lowercase();
        if !lower.contains("sha-256") && !lower.contains("sha256") {
            continue;
        }
        if let Some(tok) = line.split(|c: char| !c.is_ascii_hexdigit()).find(|t| is_sha256_hex(t)) {
            found.push((i, tok.to_ascii_uppercase()));
        }
    }
    match found.len() {
        0 => None,
        1 => found.pop().map(|(_, h)| h),
        _ => {
            let names_asset = |i: usize| lines.get(i).is_some_and(|l| l.to_ascii_lowercase().contains(&asset));
            found
                .into_iter()
                .find(|(i, _)| names_asset(*i) || (*i > 0 && names_asset(*i - 1)))
                .map(|(_, h)| h)
        }
    }
}

fn pick_windows_asset(assets: &[GhAsset]) -> Option<&GhAsset> {
    assets
        .iter()
        .find(|a| {
            let n = a.name.to_ascii_lowercase();
            n.ends_with(".zip") && n.contains("windows") && n.contains("x64")
        })
        .or_else(|| assets.iter().find(|a| a.name.to_ascii_lowercase().ends_with(".zip")))
}

/// `Ok(None)` = no newer release; `Err` = newer release exists but is unusable.
fn parse_release(gh: GhRelease) -> Result<Option<ReleaseInfo>, String> {
    if gh.draft || gh.prerelease || !is_newer(&gh.tag_name, CURRENT_VERSION) {
        return Ok(None);
    }
    let asset = pick_windows_asset(&gh.assets)
        .ok_or_else(|| format!("Release {} has no Windows .zip download", gh.tag_name))?;
    let version = parse_semver(&gh.tag_name)
        .ok_or_else(|| format!("Invalid release tag {}", gh.tag_name))?
        .to_string();
    let title = if gh.name.trim().is_empty() { gh.tag_name.clone() } else { gh.name.trim().to_string() };
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(parse_digest)
        .or_else(|| extract_sha256(&gh.body, &asset.name));
    Ok(Some(ReleaseInfo {
        version,
        tag: gh.tag_name.clone(),
        title,
        notes: gh.body.trim().to_string(),
        download_url: asset.browser_download_url.clone(),
        asset_name: asset.name.clone(),
        size_bytes: asset.size,
        sha256,
    }))
}

/// Dedicated client: the shared one has a 40 s total timeout, too short for a
/// ~40 MB zip on a slow line. Here only connect + per-read stalls time out.
fn update_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(format!("MochyMusicDesktop/{CURRENT_VERSION}"))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(STALL_TIMEOUT)
        .build()
        .unwrap_or_default()
}

/// Check GitHub Releases for a newer version.
pub async fn check_for_updates(bus: Bus, manual: bool) {
    let res = check_inner().await;
    if let Err(e) = &res {
        tracing::warn!("update check failed: {e}");
    }
    bus.send(AppMsg::Update(UpdateMsg::Checked { manual, result: res }));
}

async fn check_inner() -> Result<Option<ReleaseInfo>, String> {
    let resp = update_client()
        .get(GITHUB_LATEST_URL)
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("Network error: {e}"))?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        // No published release yet.
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(format!("GitHub API returned HTTP {}", resp.status()));
    }
    let gh: GhRelease = resp.json().await.map_err(|e| format!("Invalid GitHub response: {e}"))?;
    parse_release(gh)
}

/// Download the release zip, verify it, and extract the program files into the
/// staging folder. `cancel` aborts the download; a cancelled attempt's
/// messages carry a stale `id` and are ignored by the UI.
pub async fn download_and_prepare(bus: Bus, info: ReleaseInfo, id: u64, cancel: Arc<AtomicBool>) {
    match download_inner(&bus, &info, id, &cancel).await {
        Ok(staging) => {
            bus.send(AppMsg::Update(UpdateMsg::ReadyToInstall { id, staging, version: info.version.clone() }));
        }
        Err(message) => {
            if cancel.load(Ordering::Relaxed) {
                tracing::info!("update download cancelled");
            } else {
                tracing::error!("update download/prepare failed: {message}");
            }
            bus.send(AppMsg::Update(UpdateMsg::Error { id, message }));
        }
    }
}

async fn download_inner(bus: &Bus, info: &ReleaseInfo, id: u64, cancel: &AtomicBool) -> Result<PathBuf, String> {
    let current_exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let exe_dir = current_exe.parent().ok_or_else(|| "Cannot determine app directory".to_string())?;
    let staging = exe_dir.join(STAGING_DIR);

    // Creating the staging folder doubles as the "can we write here?" probe,
    // done before spending time on the download.
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| {
        format!(
            "Cannot write to the app folder ({}): {e}. Move Mochy to a folder you can write to (not Program Files).",
            exe_dir.display()
        )
    })?;

    let updates_dir = mochy_storage::base_cache_dir().join("updates");
    std::fs::create_dir_all(&updates_dir).map_err(|e| format!("create updates cache dir: {e}"))?;
    let zip_path = updates_dir.join(&info.asset_name);

    let result = download_zip(bus, info, id, cancel, &zip_path).await;
    let result = match result {
        Ok(()) => {
            let (zip, dest) = (zip_path.clone(), staging.clone());
            tokio::task::spawn_blocking(move || extract_program_files(&zip, &dest))
                .await
                .map_err(|e| format!("extract task: {e}"))
                .and_then(|r| r)
        }
        Err(e) => Err(e),
    };
    let _ = std::fs::remove_file(&zip_path);
    match result {
        Ok(()) => Ok(staging),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            Err(e)
        }
    }
}

async fn download_zip(bus: &Bus, info: &ReleaseInfo, id: u64, cancel: &AtomicBool, zip_path: &Path) -> Result<(), String> {
    let mut resp = update_client()
        .get(&info.download_url)
        .send()
        .await
        .map_err(|e| format!("Download failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Download failed: HTTP {}", resp.status()));
    }

    let total = resp.content_length().or_else(|| (info.size_bytes > 0).then_some(info.size_bytes));
    let file = std::fs::File::create(zip_path).map_err(|e| format!("create zip: {e}"))?;
    let mut file = std::io::BufWriter::with_capacity(256 * 1024, file);
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_ui = Instant::now();

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Download cancelled".into());
        }
        let next = tokio::time::timeout(STALL_TIMEOUT, resp.chunk())
            .await
            .map_err(|_| format!("Download stalled (no data for {} s)", STALL_TIMEOUT.as_secs()))?
            .map_err(|e| format!("Download interrupted: {e}"))?;
        let Some(chunk) = next else { break };
        // Buffered: the 256 KB writer turns this into a few large writes.
        file.write_all(&chunk).map_err(|e| format!("write zip: {e}"))?;
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;
        if last_ui.elapsed() >= Duration::from_millis(60) {
            bus.send(AppMsg::Update(UpdateMsg::Progress { id, downloaded, total }));
            last_ui = Instant::now();
        }
    }
    file.flush().map_err(|e| format!("flush zip: {e}"))?;
    drop(file);
    bus.send(AppMsg::Update(UpdateMsg::Progress { id, downloaded, total }));

    if info.size_bytes > 0 && downloaded != info.size_bytes {
        return Err(format!("Incomplete download ({downloaded} of {} bytes)", info.size_bytes));
    }
    if let Some(expected) = &info.sha256 {
        let actual = format!("{:X}", hasher.finalize());
        if &actual != expected {
            return Err(format!("SHA-256 mismatch (expected {expected}, got {actual})"));
        }
    } else {
        tracing::warn!("update {}: no SHA-256 available, only size was checked", info.version);
    }
    Ok(())
}

/// File name of a zip entry, whatever separator the archiver used.
fn entry_basename(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

/// Extract the known program files (by exact name) into `dest`.
/// `mochy-app.exe` is required; the others are optional.
fn extract_program_files(zip_path: &Path, dest: &Path) -> Result<(), String> {
    let f = std::fs::File::open(zip_path).map_err(|e| format!("open zip: {e}"))?;
    let mut archive = zip::ZipArchive::new(f).map_err(|e| format!("invalid zip archive: {e}"))?;

    let mut extracted: Vec<&str> = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("zip entry: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let base = entry_basename(entry.name()).to_string();
        let Some(&canonical) = PROGRAM_FILES.iter().find(|n| n.eq_ignore_ascii_case(&base)) else {
            continue;
        };
        if extracted.contains(&canonical) {
            continue;
        }
        let out_path = dest.join(canonical);
        let mut out = std::fs::File::create(&out_path).map_err(|e| format!("create {canonical}: {e}"))?;
        std::io::copy(&mut entry, &mut out).map_err(|e| format!("extract {canonical}: {e}"))?;
        out.flush().map_err(|e| format!("flush {canonical}: {e}"))?;
        extracted.push(canonical);
    }
    if !extracted.contains(&APP_EXE) {
        return Err(format!("{APP_EXE} not found inside the update archive"));
    }
    Ok(())
}

/// Launch the staged `mochy-app.exe` as the update helper: it waits for this
/// process to exit, swaps the program files and restarts the app.
pub fn spawn_apply_update(staging: &Path, version: &str) -> Result<(), String> {
    let current_exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let helper = staging.join(APP_EXE);
    std::process::Command::new(&helper)
        .arg("--apply-update")
        .arg(std::process::id().to_string())
        .arg(&current_exe)
        .arg(version)
        .spawn()
        .map_err(|e| format!("spawn updater helper: {e}"))?;
    Ok(())
}

/// Handle `--apply-update` and `--cleanup-update` CLI modes at process startup.
/// Returns `Some(exit_code)` when the process should exit without starting the GUI.
pub fn maybe_handle_cli() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();

    if let Some(pos) = args.iter().position(|a| a == "--apply-update") {
        let pid: u32 = args.get(pos + 1).and_then(|s| s.parse().ok()).unwrap_or(0);
        let Some(target) = args.get(pos + 2).map(PathBuf::from) else {
            helper_log("--apply-update: missing target exe");
            return Some(1);
        };
        let expected = args.get(pos + 3).map(String::as_str);
        return Some(apply_update_and_relaunch(pid, &target, expected));
    }

    if args.iter().any(|a| a == "--cleanup-update") {
        // Off the main thread: the helper may still be exiting, and the GUI
        // shouldn't wait for the retries.
        std::thread::spawn(cleanup_after_update);
    }

    None
}

/// True when the app was just (re)started by the update helper.
pub fn launched_after_update() -> bool {
    std::env::args().any(|a| a == "--cleanup-update")
}

fn error_file() -> PathBuf {
    mochy_storage::base_cache_dir().join("update_error.txt")
}

/// Error left by a failed update helper run (read once, then deleted).
pub fn take_last_error() -> Option<String> {
    let path = error_file();
    let msg = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let msg = msg.trim().to_string();
    (!msg.is_empty()).then_some(msg)
}

/// The helper runs before logging is set up, so it appends to its own log.
fn helper_log(msg: &str) {
    let dir = mochy_storage::base_cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("update.log")) {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{secs}] v{CURRENT_VERSION}: {msg}");
    }
}

/// Wait for the old app process to exit. `false` if it is still running.
fn wait_for_pid_exit(pid: u32) -> bool {
    if pid == 0 {
        return true;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};
        const SYNCHRONIZE: u32 = 0x0010_0000;
        // SAFETY: plain Win32 calls on a handle we own and close.
        unsafe {
            let h = OpenProcess(SYNCHRONIZE, 0, pid);
            if !h.is_null() {
                let r = WaitForSingleObject(h, 60_000);
                let _ = CloseHandle(h);
                if r == WAIT_TIMEOUT {
                    return false;
                }
            }
            // Null handle: the process is already gone.
        }
    }
    std::thread::sleep(Duration::from_millis(200));
    true
}

fn backup_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".old");
    PathBuf::from(s)
}

fn retry<T>(mut f: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut last = None;
    for _ in 0..30 {
        match f() {
            Ok(v) => return Ok(v),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("retry failed")))
}

/// Helper entry point. Always relaunches `target_exe` (new version on success,
/// restored old version on failure) so the app never just disappears.
fn apply_update_and_relaunch(old_pid: u32, target_exe: &Path, expected: Option<&str>) -> i32 {
    helper_log(&format!("applying update to {}", target_exe.display()));
    let result = apply_update(old_pid, target_exe, expected);
    let code = match &result {
        Ok(()) => {
            helper_log("update applied");
            0
        }
        Err(e) => {
            helper_log(&format!("update failed: {e}"));
            let _ = std::fs::create_dir_all(mochy_storage::base_cache_dir());
            let _ = std::fs::write(error_file(), e);
            1
        }
    };
    if let Err(e) = std::process::Command::new(target_exe).arg("--cleanup-update").spawn() {
        helper_log(&format!("relaunch failed: {e}"));
    }
    code
}

fn apply_update(old_pid: u32, target_exe: &Path, expected: Option<&str>) -> Result<(), String> {
    // A release whose exe still reports the old version would update forever.
    if let Some(exp) = expected {
        if parse_semver(exp) != parse_semver(CURRENT_VERSION) {
            return Err(format!(
                "The v{exp} release contains app version {CURRENT_VERSION} (version not bumped); update aborted."
            ));
        }
    }
    if !wait_for_pid_exit(old_pid) {
        return Err("Mochy did not exit in time; update aborted.".into());
    }

    let self_exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let staging = self_exe.parent().ok_or("staging dir")?;
    install_files(staging, target_exe)
}

/// Back up and replace every staged program file; on any failure restore all
/// files touched so far, so the old install stays intact.
fn install_files(staging: &Path, target_exe: &Path) -> Result<(), String> {
    let app_dir = target_exe.parent().ok_or("app dir")?.to_path_buf();

    // (installed file, its backup if one existed)
    let mut done: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    for name in PROGRAM_FILES {
        let src = staging.join(name);
        if !src.exists() {
            continue;
        }
        let dst = if name == APP_EXE { target_exe.to_path_buf() } else { app_dir.join(name) };
        let backup = backup_path(&dst);
        let _ = std::fs::remove_file(&backup);

        let backed_up = if dst.exists() {
            // Renaming works even if the file is in use (e.g. sign-in window open).
            if let Err(e) = retry(|| std::fs::rename(&dst, &backup)) {
                rollback(&done);
                return Err(format!("Cannot replace {name}: {e}"));
            }
            Some(backup)
        } else {
            None
        };
        if let Err(e) = retry(|| std::fs::copy(&src, &dst)) {
            let _ = std::fs::remove_file(&dst);
            if let Some(b) = &backed_up {
                let _ = std::fs::rename(b, &dst);
            }
            rollback(&done);
            return Err(format!("Cannot install new {name}: {e}"));
        }
        done.push((dst, backed_up));
    }
    Ok(())
}

fn rollback(done: &[(PathBuf, Option<PathBuf>)]) {
    for (dst, backup) in done.iter().rev() {
        let _ = std::fs::remove_file(dst);
        if let Some(b) = backup {
            let _ = std::fs::rename(b, dst);
        }
    }
}

fn remove_with_retry(p: &Path, dir: bool) {
    for _ in 0..30 {
        let gone = !p.exists() || if dir { std::fs::remove_dir_all(p).is_ok() } else { std::fs::remove_file(p).is_ok() };
        if gone {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn cleanup_after_update() {
    let Ok(cur) = std::env::current_exe() else { return };
    let Some(app_dir) = cur.parent() else { return };
    // Backups of the replaced files (the sign-in exe may still be running → retry).
    remove_with_retry(&backup_path(&cur), false);
    for name in &PROGRAM_FILES[1..] {
        remove_with_retry(&backup_path(&app_dir.join(name)), false);
    }
    // Staging folder: the helper exe inside it is exiting right now.
    remove_with_retry(&app_dir.join(STAGING_DIR), true);
    let _ = std::fs::remove_dir_all(mochy_storage::base_cache_dir().join("updates"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison() {
        assert!(is_newer("v0.1.7", "0.1.6"));
        assert!(is_newer("0.2.0", "0.1.6"));
        assert!(is_newer("v0.1.10", "0.1.9"));
        assert!(!is_newer("v0.1.6", "0.1.6"));
        assert!(!is_newer("v0.1.5", "0.1.6"));
        assert!(!is_newer("not-a-version", "0.1.6"));
    }

    #[test]
    fn parses_sha256_from_release_notes() {
        let body = "\
## Tải về
- File: `mochy-music-desktop-v0.1.6-windows-x64.zip`
- SHA-256: `a1d810569f9c09f6f3dab150ba86acf3fc37174c7c66421461989164a453cf6d`
";
        assert_eq!(
            extract_sha256(body, "mochy-music-desktop-v0.1.6-windows-x64.zip").as_deref(),
            Some("A1D810569F9C09F6F3DAB150BA86ACF3FC37174C7C66421461989164A453CF6D")
        );
        assert_eq!(extract_sha256("no checksum here", "x.zip"), None);
    }

    #[test]
    fn picks_checksum_of_the_right_asset() {
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let body = format!("- linux.tar.gz\n- SHA256: {a}\n- mochy-windows-x64.zip\n- SHA256: {b}\n");
        assert_eq!(extract_sha256(&body, "mochy-windows-x64.zip"), Some(b.to_ascii_uppercase()));
        // Several checksums, none tied to the asset → ambiguous.
        let body = format!("sha256 {a}\nsha256 {b}\n");
        assert_eq!(extract_sha256(&body, "mochy-windows-x64.zip"), None);
    }

    #[test]
    fn parses_github_digest() {
        let h = "c".repeat(64);
        assert_eq!(parse_digest(&format!("sha256:{h}")), Some(h.to_ascii_uppercase()));
        assert_eq!(parse_digest("md5:abc"), None);
    }

    fn asset(name: &str) -> GhAsset {
        GhAsset { name: name.into(), browser_download_url: format!("https://example.com/{name}"), size: 1, digest: None }
    }

    #[test]
    fn picks_windows_x64_zip_asset() {
        let assets = vec![asset("mochy-linux-x64.tar.gz"), asset("mochy-music-desktop-v0.1.7-windows-x64.zip")];
        let picked = pick_windows_asset(&assets).unwrap();
        assert_eq!(picked.name, "mochy-music-desktop-v0.1.7-windows-x64.zip");
    }

    #[test]
    fn newer_release_without_zip_is_an_error() {
        let gh = GhRelease {
            tag_name: "v999.0.0".into(),
            name: String::new(),
            body: String::new(),
            draft: false,
            prerelease: false,
            assets: vec![asset("notes.txt")],
        };
        assert!(parse_release(gh).is_err());
        let gh = GhRelease {
            tag_name: "v0.0.1".into(),
            name: String::new(),
            body: String::new(),
            draft: false,
            prerelease: false,
            assets: vec![],
        };
        assert_eq!(parse_release(gh), Ok(None));
    }

    fn test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mochy-upd-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::create_dir_all(dir.join("staging")).unwrap();
        for n in PROGRAM_FILES {
            std::fs::write(dir.join("app").join(n), "old").unwrap();
        }
        dir
    }

    #[test]
    fn install_replaces_all_program_files() {
        let dir = test_dir("ok");
        for n in PROGRAM_FILES {
            std::fs::write(dir.join("staging").join(n), "new").unwrap();
        }
        install_files(&dir.join("staging"), &dir.join("app").join(APP_EXE)).unwrap();
        for n in PROGRAM_FILES {
            assert_eq!(std::fs::read_to_string(dir.join("app").join(n)).unwrap(), "new");
            assert_eq!(std::fs::read_to_string(backup_path(&dir.join("app").join(n))).unwrap(), "old");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_failure_rolls_everything_back() {
        let dir = test_dir("rollback");
        std::fs::write(dir.join("staging").join(APP_EXE), "new").unwrap();
        std::fs::write(dir.join("staging").join("mochy-signin.exe"), "new").unwrap();
        // A directory where the DLL should be → copying it fails.
        std::fs::create_dir_all(dir.join("staging").join("WebView2Loader.dll")).unwrap();
        assert!(install_files(&dir.join("staging"), &dir.join("app").join(APP_EXE)).is_err());
        for n in PROGRAM_FILES {
            assert_eq!(std::fs::read_to_string(dir.join("app").join(n)).unwrap(), "old", "{n}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zip_entry_basenames() {
        assert_eq!(entry_basename("mochy-music-desktop-v0.1.8-windows-x64\\mochy-app.exe"), "mochy-app.exe");
        assert_eq!(entry_basename("dir/sub/mochy-signin.exe"), "mochy-signin.exe");
        assert_eq!(entry_basename("mochy-app.exe"), "mochy-app.exe");
    }

    #[test]
    fn extracts_only_exact_program_files() {
        let dir = std::env::temp_dir().join(format!("mochy-upd-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("out")).unwrap();
        let zip_path = dir.join("u.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            for (name, data) in [
                ("pkg\\README.md", "readme"),
                ("pkg\\not-mochy-app.exe", "decoy"),
                ("pkg\\mochy-app.exe", "app"),
                ("pkg\\mochy-signin.exe", "signin"),
                ("pkg\\WebView2Loader.dll", "dll"),
            ] {
                w.start_file(name, opts).unwrap();
                w.write_all(data.as_bytes()).unwrap();
            }
            w.finish().unwrap();
        }
        extract_program_files(&zip_path, &dir.join("out")).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("out/mochy-app.exe")).unwrap(), "app");
        assert_eq!(std::fs::read_to_string(dir.join("out/mochy-signin.exe")).unwrap(), "signin");
        assert_eq!(std::fs::read_to_string(dir.join("out/WebView2Loader.dll")).unwrap(), "dll");
        assert!(!dir.join("out/README.md").exists());

        // An archive without mochy-app.exe is rejected (no "any .exe" fallback).
        let bad = dir.join("bad.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&bad).unwrap());
            w.start_file("pkg/mochy-signin.exe", zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(b"signin").unwrap();
            w.finish().unwrap();
        }
        assert!(extract_program_files(&bad, &dir.join("out")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
