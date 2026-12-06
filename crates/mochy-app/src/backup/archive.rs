//! The backup zip: what goes in, checking one before trusting it, and the
//! staged restore that is swapped in on the next start (the running app
//! holds the database open and saves its settings on exit, so nothing is
//! replaced while it runs).
//!
//! Layout: `mochy-backup.json` (the [`Manifest`]) plus the data files under
//! their paths relative to the data dir. `mochy.db` is a `VACUUM INTO`
//! snapshot, so there is never a `-wal` file to carry.
//!
//! Sign-ins (`*.bin`: DPAPI blobs such as `yt_session.bin` and
//! `listenbrainz_token.bin`, plus the Last.fm / Libre.fm session keys and API
//! secrets inside `settings.json`) are left out unless the user opts in:
//! DPAPI blobs only open on the same Windows account, and a backup file that
//! leaves the PC shouldn't carry logins (Android leaves them out too).

use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MANIFEST: &str = "mochy-backup.json";
pub const FORMAT: u32 = 1;
pub const APP: &str = "mochy-desktop";
/// Folder (in the data dir) a checked restore waits in until the next start.
pub const PENDING_DIR: &str = "restore-pending";
/// Written last into [`PENDING_DIR`]: only a complete staging is applied.
const READY_MARK: &str = ".ready";
/// Safety copies made before a restore, and other local backups.
pub const LOCAL_BACKUPS_DIR: &str = "backups";
/// Refuse archives that unpack to more than this (zip bombs, wrong file).
const MAX_UNPACKED: u64 = 8 * 1024 * 1024 * 1024;

/// What a backup says about itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    pub app: String,
    pub app_version: String,
    /// Unix milliseconds.
    pub created_at_ms: i64,
    /// The computer it was made on.
    pub device: String,
    /// Carries sign-ins (DPAPI files + scrobble session keys).
    pub includes_sign_ins: bool,
    /// Every data file in the zip, relative paths with `/`.
    pub files: Vec<String>,
}

/// How one path in the data dir is treated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Skip,
    Data,
    /// `settings.json`: sign-ins taken out unless opted in.
    Settings,
    /// `mochy.db`: snapshotted, never copied live.
    Database,
    /// A DPAPI secret (`*.bin` at the top level).
    SignIn,
}

/// Top-level names that are caches, logs, downloads, browser profiles or
/// working folders rather than user data.
const SKIP_TOP: &[&str] = &[
    "logs",
    "updates",
    "downloads-tmp",
    "songs",
    "art",
    "cache",
    PENDING_DIR,
    LOCAL_BACKUPS_DIR,
    "backup-work",
    // the shared profile folder (other profiles' data, everyone's pictures):
    // a backup is one profile's
    mochy_storage::profiles::FOLDER,
    "mochy.db-wal",
    "mochy.db-shm",
    "mochy.db-journal",
];

/// `rel`: path relative to the data dir with `/` separators.
pub fn classify(rel: &str) -> Kind {
    let top = rel.split('/').next().unwrap_or(rel);
    let name = rel.rsplit('/').next().unwrap_or(rel);
    if top.is_empty()
        || SKIP_TOP.contains(&top)
        || top.starts_with("webview-")
        || top.starts_with("restore-replaced-")
        || name.ends_with(".tmp")
        || name.ends_with(".part")
        || name.ends_with(".old")
        || name == MANIFEST
    {
        return Kind::Skip;
    }
    if rel == "mochy.db" {
        return Kind::Database;
    }
    if rel == "settings.json" {
        return Kind::Settings;
    }
    if !rel.contains('/') && name.ends_with(".bin") {
        return Kind::SignIn;
    }
    Kind::Data
}

/// Every file under `dir` as (relative `/` path, absolute path), sorted.
fn walk(dir: &Path) -> Vec<(String, PathBuf)> {
    fn go(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(rel) = p.strip_prefix(root) else { continue };
            let rel = rel.components().filter_map(|c| c.as_os_str().to_str()).collect::<Vec<_>>().join("/");
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if classify(&rel) == Kind::Skip {
                continue;
            }
            if ft.is_dir() {
                go(root, &p, out);
            } else if ft.is_file() {
                out.push((rel, p));
            }
        }
    }
    let mut out = Vec::new();
    go(dir, dir, &mut out);
    out.sort();
    out
}

/// Paths inside `settings.json` that hold sign-ins.
const SETTINGS_SECRETS: &[&[&str]] = &[
    &["integrations", "scrobble", "lastfm", "session_key"],
    &["integrations", "scrobble", "lastfm", "api_secret"],
    &["integrations", "scrobble", "librefm", "session_key"],
    &["integrations", "scrobble", "librefm", "api_secret"],
];

fn get_path_mut<'a>(v: &'a mut Value, path: &[&str]) -> Option<&'a mut Value> {
    path.iter().try_fold(v, |cur, k| cur.get_mut(*k))
}

/// `settings.json` without sign-ins (blanked, so the file still loads).
pub fn strip_sign_ins(settings: &str) -> Result<String, String> {
    let mut v: Value = serde_json::from_str(settings).map_err(|e| format!("settings.json can't be read: {e}"))?;
    for path in SETTINGS_SECRETS {
        if let Some(x) = get_path_mut(&mut v, path)
            && x.is_string()
        {
            *x = Value::String(String::new());
        }
    }
    serde_json::to_string_pretty(&v).map_err(|e| e.to_string())
}

/// Restored settings that came without sign-ins keep the ones this PC has
/// (only where the backup's are blank). A Last.fm account whose session is
/// kept also keeps its username. The ListenBrainz account follows this PC's
/// token file (which a backup without sign-ins doesn't replace).
pub fn merge_sign_ins(restored: &str, current: Option<&str>) -> Result<String, String> {
    let mut v: Value = serde_json::from_str(restored).map_err(|e| format!("settings.json can't be read: {e}"))?;
    let Some(cur) = current.and_then(|c| serde_json::from_str::<Value>(c).ok()) else {
        return serde_json::to_string_pretty(&v).map_err(|e| e.to_string());
    };
    for path in SETTINGS_SECRETS {
        let Some(have) = path.iter().try_fold(&cur, |c, k| c.get(*k)).and_then(Value::as_str).filter(|s| !s.is_empty()) else { continue };
        if let Some(x) = get_path_mut(&mut v, path)
            && x.as_str() == Some("")
        {
            *x = Value::String(have.to_string());
            if path.last() == Some(&"session_key") {
                let user_path = [path[0], path[1], path[2], "username"];
                let user = user_path.iter().try_fold(&cur, |c, k| c.get(*k)).cloned();
                if let (Some(u), Some(slot)) = (user, get_path_mut(&mut v, &user_path)) {
                    *slot = u;
                }
            }
        }
    }
    let lb_path = ["integrations", "scrobble", "listenbrainz"];
    let current_lb = lb_path.iter().try_fold(&cur, |c, k| c.get(*k)).cloned();
    if let Some(lb) = current_lb.filter(|lb| lb.get("username").and_then(Value::as_str).is_some_and(|u| !u.is_empty()))
        && let Some(scrobble) = get_path_mut(&mut v, &lb_path[..2]).and_then(Value::as_object_mut)
    {
        scrobble.insert("listenbrainz".into(), lb);
    }
    serde_json::to_string_pretty(&v).map_err(|e| e.to_string())
}

/// This computer's name as a file-name piece (`mochy-backup-<device>-…`).
pub fn this_device() -> String {
    let raw = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_default();
    device_slug(&raw)
}

pub fn device_slug(raw: &str) -> String {
    let mut s = String::new();
    for c in raw.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c);
        } else if !s.ends_with('-') {
            s.push('-');
        }
    }
    let s: String = s.trim_matches('-').chars().take(32).collect();
    let s = s.trim_end_matches('-').to_string();
    if s.is_empty() { "pc".into() } else { s }
}

/// Write a backup of `data_dir` to `dest` (via `dest.tmp`, renamed when
/// complete). `db_snapshot`: a ready `VACUUM INTO` copy of the database;
/// without one the database file is snapshotted here.
pub fn create_backup(
    data_dir: &Path,
    db_snapshot: Option<&Path>,
    dest: &Path,
    include_sign_ins: bool,
    progress: &mut dyn FnMut(f32),
) -> Result<Manifest, String> {
    let files = walk(data_dir);
    let tmp = dest.with_extension("zip.tmp");
    if let Some(dir) = tmp.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let result = (|| {
        let mut own_snapshot = None;
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&tmp).map_err(|e| format!("can't create the backup file: {e}"))?);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(true);
        let mut written = Vec::new();
        let total = files.len().max(1) as f32;
        for (i, (rel, abs)) in files.iter().enumerate() {
            progress(i as f32 / total);
            let kind = classify(rel);
            let bytes: Vec<u8> = match kind {
                Kind::Skip => continue,
                Kind::SignIn if !include_sign_ins => continue,
                Kind::Database => {
                    let snap = match db_snapshot {
                        Some(p) => p.to_path_buf(),
                        None => {
                            let p = tmp.with_extension("db.tmp");
                            let _ = std::fs::remove_file(&p);
                            mochy_storage::snapshot::snapshot_file(abs, &p).map_err(|e| format!("couldn't copy the library database: {e}"))?;
                            own_snapshot = Some(p.clone());
                            p
                        }
                    };
                    std::fs::read(&snap).map_err(|e| format!("couldn't read the database copy: {e}"))?
                }
                Kind::Settings if !include_sign_ins => {
                    let text = std::fs::read_to_string(abs).map_err(|e| format!("couldn't read settings.json: {e}"))?;
                    strip_sign_ins(&text)?.into_bytes()
                }
                _ => match std::fs::read(abs) {
                    Ok(b) => b,
                    // a file that vanished mid-backup (a cache being rotated) is skipped
                    Err(e) => {
                        tracing::debug!("backup skipped {rel}: {e}");
                        continue;
                    }
                },
            };
            zip.start_file(rel.as_str(), opts).map_err(|e| e.to_string())?;
            zip.write_all(&bytes).map_err(|e| e.to_string())?;
            written.push(rel.clone());
        }
        // the database is part of every backup, even when the walker didn't see it
        if !written.iter().any(|r| r == "mochy.db")
            && let Some(snap) = db_snapshot
        {
            zip.start_file("mochy.db", opts).map_err(|e| e.to_string())?;
            zip.write_all(&std::fs::read(snap).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            written.push("mochy.db".into());
        }
        let manifest = Manifest {
            format: FORMAT,
            app: APP.into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            created_at_ms: mochy_integrations::unix_millis(),
            device: this_device(),
            includes_sign_ins: include_sign_ins,
            files: written,
        };
        zip.start_file(MANIFEST, opts).map_err(|e| e.to_string())?;
        zip.write_all(serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?.as_bytes()).map_err(|e| e.to_string())?;
        zip.finish().map_err(|e| format!("couldn't finish the backup file: {e}"))?;
        if let Some(p) = own_snapshot {
            let _ = std::fs::remove_file(p);
        }
        Ok(manifest)
    })();
    match result {
        Ok(m) => {
            std::fs::rename(&tmp, dest).map_err(|e| format!("couldn't save the backup: {e}"))?;
            progress(1.0);
            Ok(m)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            let _ = std::fs::remove_file(tmp.with_extension("db.tmp"));
            Err(e)
        }
    }
}

/// A zip entry name that is safe to unpack: relative, plain parts only.
pub fn safe_rel_path(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.contains('\\') || name.contains(':') || name.starts_with('/') {
        return None;
    }
    let p = Path::new(name);
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(x) => out.push(x),
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

fn read_manifest(archive: &mut zip::ZipArchive<std::fs::File>) -> Result<Manifest, String> {
    let mut f = archive.by_name(MANIFEST).map_err(|_| {
        "This isn't a Mochy desktop backup (no mochy-backup.json inside). Backups from Mochy for Android can't be restored here.".to_string()
    })?;
    let mut text = String::new();
    f.by_ref().take(1024 * 1024).read_to_string(&mut text).map_err(|e| format!("the backup's description can't be read: {e}"))?;
    let m: Manifest = serde_json::from_str(&text).map_err(|e| format!("the backup's description can't be read: {e}"))?;
    if m.app != APP {
        return Err("This backup wasn't made by Mochy for desktop.".into());
    }
    if m.format > FORMAT {
        return Err("This backup was made by a newer Mochy. Update Mochy first, then restore it.".into());
    }
    Ok(m)
}

/// Open a backup and check its description and every entry name.
pub fn inspect(zip_path: &Path) -> Result<Manifest, String> {
    let f = std::fs::File::open(zip_path).map_err(|e| format!("can't open the backup: {e}"))?;
    let mut archive = zip::ZipArchive::new(f).map_err(|_| "That file isn't a zip backup.".to_string())?;
    let m = read_manifest(&mut archive)?;
    let mut total = 0u64;
    for i in 0..archive.len() {
        let e = archive.by_index_raw(i).map_err(|e| e.to_string())?;
        if safe_rel_path(e.name()).is_none() && !e.is_dir() {
            return Err(format!("The backup has an unsafe file name ({}).", e.name()));
        }
        total = total.saturating_add(e.size());
    }
    if total > MAX_UNPACKED {
        return Err("The backup is too large to restore.".into());
    }
    if !m.files.iter().any(|f| f == "mochy.db" || f == "settings.json") {
        return Err("The backup has neither a library nor settings in it.".into());
    }
    Ok(m)
}

/// Check a backup and unpack it into `<data_dir>/restore-pending`, ready to
/// be swapped in by [`apply_pending`] on the next start. Nothing in the live
/// data is touched.
pub fn stage_restore(zip_path: &Path, data_dir: &Path, progress: &mut dyn FnMut(f32)) -> Result<Manifest, String> {
    let m = inspect(zip_path)?;
    let staging = data_dir.join(PENDING_DIR);
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| format!("can't prepare the restore: {e}"))?;
    let result = (|| {
        let f = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
        let mut archive = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
        let total = m.files.len().max(1) as f32;
        let mut unpacked = 0u64;
        for (i, rel) in m.files.iter().enumerate() {
            progress(i as f32 / total);
            let Some(safe) = safe_rel_path(rel) else { return Err(format!("unsafe file name {rel}")) };
            let kind = classify(rel);
            if kind == Kind::Skip {
                continue;
            }
            if kind == Kind::SignIn && !m.includes_sign_ins {
                continue;
            }
            let mut entry = archive.by_name(rel).map_err(|_| format!("The backup is missing {rel}."))?;
            let out_path = staging.join(&safe);
            if let Some(dir) = out_path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            let mut out = std::fs::File::create(&out_path).map_err(|e| e.to_string())?;
            let left = MAX_UNPACKED.saturating_sub(unpacked);
            let n = std::io::copy(&mut entry.by_ref().take(left + 1), &mut out).map_err(|e| format!("couldn't unpack {rel}: {e}"))?;
            unpacked += n;
            if unpacked > MAX_UNPACKED {
                return Err("The backup is too large to restore.".into());
            }
        }
        // the parts that matter most must be sound before anything is swapped
        let db = staging.join("mochy.db");
        if db.exists() {
            mochy_storage::snapshot::validate_db_file(&db).map_err(|e| format!("The library in the backup can't be used: {e}"))?;
        }
        let settings = staging.join("settings.json");
        if settings.exists() {
            let text = std::fs::read_to_string(&settings).map_err(|e| e.to_string())?;
            serde_json::from_str::<mochy_core::settings::AppSettings>(&text).map_err(|e| format!("The settings in the backup can't be read: {e}"))?;
        }
        std::fs::write(staging.join(READY_MARK), serde_json::to_vec(&m).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        progress(1.0);
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    Ok(m)
}

/// A restore is waiting for the next start.
pub fn pending(data_dir: &Path) -> Option<Manifest> {
    let text = std::fs::read(data_dir.join(PENDING_DIR).join(READY_MARK)).ok()?;
    serde_json::from_slice(&text).ok()
}

/// Drop a staged restore that hasn't been applied yet.
pub fn cancel_pending(data_dir: &Path) {
    let _ = std::fs::remove_dir_all(data_dir.join(PENDING_DIR));
}

/// Swap a staged restore into place (call at startup, before the database
/// and settings are opened). Each replaced item is moved aside first and put
/// back if anything fails, so a failed restore leaves the old data intact.
/// None when nothing was waiting.
pub fn apply_pending(data_dir: &Path) -> Option<Result<Manifest, String>> {
    let staging = data_dir.join(PENDING_DIR);
    let m = pending(data_dir)?;
    let stamp = mochy_integrations::unix_millis();
    let aside = data_dir.join(format!("restore-replaced-{stamp}"));
    let result = (|| {
        std::fs::create_dir_all(&aside).map_err(|e| e.to_string())?;
        // restored settings without sign-ins keep this PC's
        let staged_settings = staging.join("settings.json");
        if staged_settings.exists() && !m.includes_sign_ins {
            let restored = std::fs::read_to_string(&staged_settings).map_err(|e| e.to_string())?;
            let current = std::fs::read_to_string(data_dir.join("settings.json")).ok();
            std::fs::write(&staged_settings, merge_sign_ins(&restored, current.as_deref())?).map_err(|e| e.to_string())?;
        }
        // top-level items in the staging dir replace their live versions
        let mut items: Vec<String> = std::fs::read_dir(&staging)
            .map_err(|e| e.to_string())?
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter(|n| n != READY_MARK)
            .collect();
        items.sort();
        let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new(); // (live, aside)
        let mut placed: Vec<PathBuf> = Vec::new();
        let swap = (|| {
            let mut targets: Vec<String> = items.clone();
            if items.iter().any(|n| n == "mochy.db") {
                // a stale write-ahead log would be replayed onto the restored database
                targets.extend(["mochy.db-wal".to_string(), "mochy.db-shm".to_string()]);
            }
            for name in &targets {
                let live = data_dir.join(name);
                if live.exists() {
                    let to = aside.join(name);
                    std::fs::rename(&live, &to).map_err(|e| format!("couldn't move {name} aside: {e}"))?;
                    moved.push((live, to));
                }
            }
            for name in &items {
                let live = data_dir.join(name);
                std::fs::rename(staging.join(name), &live).map_err(|e| format!("couldn't put {name} in place: {e}"))?;
                placed.push(live);
            }
            Ok::<(), String>(())
        })();
        if let Err(e) = swap {
            // undo: take out what was placed, put back what was moved aside
            for p in placed.iter().rev() {
                if p.is_dir() {
                    let _ = std::fs::remove_dir_all(p);
                } else {
                    let _ = std::fs::remove_file(p);
                }
            }
            for (live, to) in moved.iter().rev() {
                let _ = std::fs::rename(to, live);
            }
            return Err(e);
        }
        Ok(())
    })();
    match result {
        Ok(()) => {
            let _ = std::fs::remove_dir_all(&staging);
            let _ = std::fs::remove_dir_all(&aside);
            Some(Ok(m))
        }
        Err(e) => {
            // the staging stays out of the way: a broken restore isn't retried on every start
            let _ = std::fs::remove_dir_all(&staging);
            if std::fs::read_dir(&aside).map(|mut d| d.next().is_none()).unwrap_or(true) {
                let _ = std::fs::remove_dir_all(&aside);
            }
            Some(Err(e))
        }
    }
}

/// Keep only the newest `keep` zips starting with `prefix` in `dir`.
pub fn trim_local(dir: &Path, prefix: &str, keep: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut names: Vec<String> =
        rd.flatten().filter_map(|e| e.file_name().to_str().map(str::to_string)).filter(|n| n.starts_with(prefix) && n.ends_with(".zip")).collect();
    names.sort();
    let extra = names.len().saturating_sub(keep);
    for n in names.into_iter().take(extra) {
        let _ = std::fs::remove_file(dir.join(n));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mochy-backup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const SETTINGS: &str = r#"{"integrations":{"scrobble":{"lastfm":{"api_key":"K","api_secret":"S","session_key":"SK","username":"me","enabled":true},"librefm":{"api_key":"","api_secret":"","session_key":"","username":"","enabled":false},"listenbrainz":{"username":"lb","enabled":true}}}}"#;

    fn fill(data: &Path) {
        std::fs::write(data.join("settings.json"), SETTINGS).unwrap();
        let db = mochy_storage::Db::open(&data.join("mochy.db")).unwrap();
        db.create_playlist("Kept").unwrap();
        drop(db);
        std::fs::write(data.join("taste_mixes.json"), "[1,2,3]").unwrap();
        std::fs::write(data.join("yt_session.bin"), b"dpapi-blob").unwrap();
        std::fs::write(data.join("listenbrainz_token.bin"), b"dpapi-blob-2").unwrap();
        std::fs::create_dir_all(data.join("covers")).unwrap();
        std::fs::write(data.join("covers").join("p1.png"), b"png").unwrap();
        for skip in ["logs", "songs", "webview-youtube", "art", "updates"] {
            std::fs::create_dir_all(data.join(skip)).unwrap();
            std::fs::write(data.join(skip).join("x"), b"big").unwrap();
        }
        std::fs::write(data.join("settings.json.tmp"), b"half").unwrap();
    }

    #[test]
    fn classification() {
        assert_eq!(classify("mochy.db"), Kind::Database);
        assert_eq!(classify("mochy.db-wal"), Kind::Skip);
        assert_eq!(classify("settings.json"), Kind::Settings);
        assert_eq!(classify("yt_session.bin"), Kind::SignIn);
        assert_eq!(classify("covers/abc.bin"), Kind::Data, "only top-level .bin files are secrets");
        assert_eq!(classify("webview-youtube/Default/Cookies"), Kind::Skip);
        assert_eq!(classify("songs/a.opus"), Kind::Skip);
        assert_eq!(classify("logs/mochy.log"), Kind::Skip);
        assert_eq!(classify("autoeq/x.json"), Kind::Data);
        assert_eq!(classify("taste_mixes.json"), Kind::Data);
        assert_eq!(classify("restore-pending/settings.json"), Kind::Skip);
        assert_eq!(classify("backups/mochy-backup-pc.zip"), Kind::Skip);
        assert_eq!(classify("scrobble_queue.json.tmp"), Kind::Skip);
    }

    #[test]
    fn sign_ins_stripped_and_merged_back() {
        let stripped = strip_sign_ins(SETTINGS).unwrap();
        let v: Value = serde_json::from_str(&stripped).unwrap();
        assert_eq!(v["integrations"]["scrobble"]["lastfm"]["session_key"], "");
        assert_eq!(v["integrations"]["scrobble"]["lastfm"]["api_secret"], "");
        assert_eq!(v["integrations"]["scrobble"]["lastfm"]["api_key"], "K");
        assert_eq!(v["integrations"]["scrobble"]["lastfm"]["username"], "me");
        // still loads as settings
        serde_json::from_str::<mochy_core::settings::AppSettings>(&stripped).unwrap();
        // restored on a PC signed in as someone else: that PC's sign-in stays
        let current = SETTINGS.replace("\"SK\"", "\"OTHER\"").replace("\"me\"", "\"them\"");
        let merged: Value = serde_json::from_str(&merge_sign_ins(&stripped, Some(&current)).unwrap()).unwrap();
        assert_eq!(merged["integrations"]["scrobble"]["lastfm"]["session_key"], "OTHER");
        assert_eq!(merged["integrations"]["scrobble"]["lastfm"]["username"], "them");
        // nothing to merge from: stays signed out
        let alone: Value = serde_json::from_str(&merge_sign_ins(&stripped, None).unwrap()).unwrap();
        assert_eq!(alone["integrations"]["scrobble"]["lastfm"]["session_key"], "");
        // a backup that carries its own session isn't overwritten
        let kept: Value = serde_json::from_str(&merge_sign_ins(SETTINGS, Some(&current)).unwrap()).unwrap();
        assert_eq!(kept["integrations"]["scrobble"]["lastfm"]["session_key"], "SK");
        // ListenBrainz follows this PC's token: its account stays
        let here = SETTINGS.replace("\"lb\"", "\"here\"");
        let lb: Value = serde_json::from_str(&merge_sign_ins(&stripped, Some(&here)).unwrap()).unwrap();
        assert_eq!(lb["integrations"]["scrobble"]["listenbrainz"]["username"], "here");
        // not signed in here: the backup's name stays (the card asks for the token again)
        let none_here = SETTINGS.replace("\"lb\"", "\"\"");
        let lb2: Value = serde_json::from_str(&merge_sign_ins(&stripped, Some(&none_here)).unwrap()).unwrap();
        assert_eq!(lb2["integrations"]["scrobble"]["listenbrainz"]["username"], "lb");

    }

    #[test]
    fn backup_restore_roundtrip() {
        let root = tmp("roundtrip");
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        fill(&data);
        let zip_path = root.join("out").join("b.zip");
        let mut last = 0.0;
        let m = create_backup(&data, None, &zip_path, false, &mut |p| last = p).unwrap();
        assert_eq!(last, 1.0);
        assert!(zip_path.exists() && !zip_path.with_extension("zip.tmp").exists());
        assert!(m.files.contains(&"mochy.db".to_string()));
        assert!(m.files.contains(&"settings.json".to_string()));
        assert!(m.files.contains(&"covers/p1.png".to_string()));
        assert!(m.files.contains(&"taste_mixes.json".to_string()));
        assert!(!m.files.iter().any(|f| f.ends_with(".bin")), "no DPAPI files without opt-in: {:?}", m.files);
        assert!(!m.files.iter().any(|f| f.starts_with("logs") || f.starts_with("songs") || f.starts_with("webview") || f.ends_with(".tmp")));
        assert_eq!(inspect(&zip_path).unwrap(), m);

        // change the live data, then restore the backup over it
        std::fs::write(data.join("taste_mixes.json"), "changed").unwrap();
        std::fs::write(data.join("settings.json"), SETTINGS.replace("\"SK\"", "\"NEW\"")).unwrap();
        let db = mochy_storage::Db::open(&data.join("mochy.db")).unwrap();
        db.create_playlist("Added later").unwrap();
        drop(db);
        let staged = stage_restore(&zip_path, &data, &mut |_| {}).unwrap();
        assert_eq!(staged.files, m.files);
        assert!(pending(&data).is_some());
        // staging doesn't touch live data
        assert_eq!(std::fs::read_to_string(data.join("taste_mixes.json")).unwrap(), "changed");
        let applied = apply_pending(&data).unwrap().unwrap();
        assert_eq!(applied.created_at_ms, m.created_at_ms);
        assert!(pending(&data).is_none());
        assert!(!data.join(PENDING_DIR).exists());
        assert_eq!(std::fs::read_to_string(data.join("taste_mixes.json")).unwrap(), "[1,2,3]");
        let db = mochy_storage::Db::open(&data.join("mochy.db")).unwrap();
        let names: Vec<String> = db.playlists().unwrap().into_iter().map(|p| p.name).collect();
        assert!(names.contains(&"Kept".to_string()));
        assert!(!names.contains(&"Added later".to_string()));
        drop(db);
        // this PC's sign-in survived the restore of a backup without sign-ins
        let s: Value = serde_json::from_str(&std::fs::read_to_string(data.join("settings.json")).unwrap()).unwrap();
        assert_eq!(s["integrations"]["scrobble"]["lastfm"]["session_key"], "NEW");
        // the DPAPI files of this PC are untouched
        assert_eq!(std::fs::read(data.join("yt_session.bin")).unwrap(), b"dpapi-blob");
        // nothing pending: nothing happens
        assert!(apply_pending(&data).is_none());
        assert!(!std::fs::read_dir(&data).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("restore-replaced-")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn opt_in_sign_ins_are_carried() {
        let root = tmp("signins");
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        fill(&data);
        let zip_path = root.join("b.zip");
        let m = create_backup(&data, None, &zip_path, true, &mut |_| {}).unwrap();
        assert!(m.includes_sign_ins);
        assert!(m.files.contains(&"yt_session.bin".to_string()));
        assert!(m.files.contains(&"listenbrainz_token.bin".to_string()));
        std::fs::remove_file(data.join("yt_session.bin")).unwrap();
        stage_restore(&zip_path, &data, &mut |_| {}).unwrap();
        apply_pending(&data).unwrap().unwrap();
        assert_eq!(std::fs::read(data.join("yt_session.bin")).unwrap(), b"dpapi-blob");
        let s: Value = serde_json::from_str(&std::fs::read_to_string(data.join("settings.json")).unwrap()).unwrap();
        assert_eq!(s["integrations"]["scrobble"]["lastfm"]["session_key"], "SK");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bad_archives_are_refused() {
        let root = tmp("bad");
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        // not a zip
        let junk = root.join("junk.zip");
        std::fs::write(&junk, b"nope").unwrap();
        assert!(inspect(&junk).is_err());
        // a zip without a manifest (e.g. an Android backup)
        let android = root.join("android.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&android).unwrap());
            w.start_file("song.db", zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(b"x").unwrap();
            w.finish().unwrap();
        }
        assert!(inspect(&android).unwrap_err().contains("Android"));
        // a newer format, and a path escaping the data dir
        let write_with = |path: &Path, manifest: &Manifest, extra: &str| {
            let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            w.start_file(MANIFEST, o).unwrap();
            w.write_all(serde_json::to_string(manifest).unwrap().as_bytes()).unwrap();
            w.start_file(extra, o).unwrap();
            w.write_all(b"{}").unwrap();
            w.finish().unwrap();
        };
        let mut man = Manifest {
            format: FORMAT + 1,
            app: APP.into(),
            app_version: "9.9.9".into(),
            created_at_ms: 0,
            device: "pc".into(),
            includes_sign_ins: false,
            files: vec!["settings.json".into()],
        };
        let newer = root.join("newer.zip");
        write_with(&newer, &man, "settings.json");
        assert!(inspect(&newer).unwrap_err().contains("newer"));
        man.format = FORMAT;
        let evil = root.join("evil.zip");
        write_with(&evil, &man, "../escape.txt");
        assert!(inspect(&evil).is_err());
        // settings that don't parse are caught before anything is swapped
        let broken = root.join("broken.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&broken).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            w.start_file(MANIFEST, o).unwrap();
            w.write_all(serde_json::to_string(&man).unwrap().as_bytes()).unwrap();
            w.start_file("settings.json", o).unwrap();
            w.write_all(b"[not settings").unwrap();
            w.finish().unwrap();
        }
        assert!(stage_restore(&broken, &data, &mut |_| {}).is_err());
        assert!(pending(&data).is_none());
        assert!(!data.join(PENDING_DIR).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn names_and_paths() {
        assert_eq!(device_slug("DESKTOP-AB12 CD"), "desktop-ab12-cd");
        assert_eq!(device_slug("***"), "pc");
        assert!(safe_rel_path("covers/a.png").is_some());
        assert!(safe_rel_path("../a").is_none());
        assert!(safe_rel_path("/etc/passwd").is_none());
        assert!(safe_rel_path("C:/x").is_none());
        assert!(safe_rel_path("a\\..\\b").is_none());
        let d = tmp("trim");
        for n in ["mochy-backup-a-1.zip", "mochy-backup-a-2.zip", "mochy-backup-a-3.zip", "other.zip"] {
            std::fs::write(d.join(n), b"").unwrap();
        }
        trim_local(&d, "mochy-backup-a-", 2);
        assert!(!d.join("mochy-backup-a-1.zip").exists());
        assert!(d.join("mochy-backup-a-3.zip").exists());
        assert!(d.join("other.zip").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
