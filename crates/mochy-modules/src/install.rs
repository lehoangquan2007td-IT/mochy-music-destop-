//! Adding and updating modules (port of the install half of Android
//! `ModuleRegistry.kt`, wiki `modules-install` / `modules-github` /
//! `modules-zip`). Whatever way a module comes in, it is checked first and
//! the person sees what it adds before anything is installed.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::archive::{self, ZipError};
use crate::github;
use crate::guard::{self, FetchError};
use crate::manifest::{self, MAX_MANIFEST_BYTES, Manifest};
use crate::registry::{Feature, Installed, Registry, Source, Update, features_of, fingerprint, now_ms};

/// A local zip bigger than this isn't a module.
const MAX_LOCAL_ZIP_BYTES: u64 = 64 * 1024 * 1024;
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);
/// Each module's source is asked at most this often (GitHub allows 60 calls an hour without an account).
pub const CHECK_EVERY_MS: i64 = 6 * 60 * 60 * 1000;

/// Why a link or a file couldn't be added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckError {
    NotALink,
    Unreachable(String),
    NotAModule,
    Website,
    NotAZip,
    /// Plays songs or lyrics but its zip doesn't say where from.
    NeedsUrl,
    /// Brings Android code, which never runs on the desktop.
    HasCode,
    /// A GitHub project with no published release.
    NoRelease,
    /// The release has no zip with `mochyymodule` in its name.
    NoModuleInRelease,
    TooBig,
    /// An update would turn into another module.
    WrongId,
    Storage(String),
}

impl From<FetchError> for CheckError {
    fn from(e: FetchError) -> Self {
        match e {
            FetchError::Blocked => CheckError::NotALink,
            FetchError::TooBig => CheckError::TooBig,
            other => CheckError::Unreachable(other.to_string()),
        }
    }
}

/// What a link or zip turned out to be, for the sheet to say before anything is added.
#[derive(Debug, Clone, PartialEq)]
pub struct Ready {
    /// The id it gets once added.
    pub id: String,
    /// The service it plays from; `None` for a look that lives in its file.
    pub base: Option<String>,
    pub manifest_text: String,
    pub name: String,
    pub version: String,
    pub features: Vec<Feature>,
    /// What the sheet shows it came from.
    pub from: String,
    /// The zip it came in and the manifest's folder inside it.
    pub zip: Option<PathBuf>,
    pub zip_root: String,
    /// Where a newer copy can be found later.
    pub source: Option<Source>,
    /// Parts only the Android app draws.
    pub android_only: Vec<&'static str>,
}

/// Check a pasted link: a GitHub project (its newest release's module zip),
/// a service's base link, or a manifest's link. `cache` is where a release
/// zip is downloaded to.
pub async fn check_link(link: &str, cache: &Path) -> Result<Ready, CheckError> {
    if let Some(gh) = github::parse(link) {
        return check_github(&gh, cache).await;
    }
    let base = manifest::base_of(link).ok_or(CheckError::NotALink)?;
    if !guard::is_safe_remote_url(&base) {
        return Err(CheckError::NotALink);
    }
    let text = guard::get_text(&format!("{base}/manifest.json"), MAX_MANIFEST_BYTES, MANIFEST_TIMEOUT).await?;
    ready_from_service(&base, text)
}

/// A service's manifest, checked.
pub fn ready_from_service(base: &str, text: String) -> Result<Ready, CheckError> {
    if Manifest::is_website(&text) {
        return Err(CheckError::Website);
    }
    let m = Manifest::parse(&text).ok_or(CheckError::NotAModule)?;
    if m.code.is_some() {
        return Err(CheckError::HasCode);
    }
    let features = features_of(&m, true);
    if features.is_empty() {
        return Err(CheckError::NotAModule);
    }
    Ok(Ready {
        id: manifest::web_id(base, &m),
        base: Some(base.to_owned()),
        name: m.display_name(),
        version: m.version.clone(),
        features,
        from: base.split_once("://").map(|(_, r)| r.to_owned()).unwrap_or_else(|| base.to_owned()),
        zip: None,
        zip_root: String::new(),
        source: Some(Source::Link { base: base.to_owned(), fingerprint: fingerprint(&text) }),
        android_only: m.android_only.clone(),
        manifest_text: text,
    })
}

async fn fetch_release(gh: &github::Link) -> Result<github::Release, CheckError> {
    let (status, body) = guard::get_capped(&gh.api_url(), "application/vnd.github+json", 2 * 1024 * 1024, MANIFEST_TIMEOUT).await?;
    match status {
        404 => return Err(CheckError::NoRelease),
        200..=299 => {}
        s => return Err(CheckError::Unreachable(format!("HTTP {s}"))),
    }
    github::pick_asset(&String::from_utf8_lossy(&body)).map_err(|_| CheckError::NoModuleInRelease)
}

/// The release's zip lands in the cache, then it's read exactly like a picked zip.
pub async fn check_github(gh: &github::Link, cache: &Path) -> Result<Ready, CheckError> {
    let release = fetch_release(gh).await?;
    let (status, bytes) = guard::get_capped(&release.url, "application/octet-stream", github::MAX_ZIP_BYTES as usize, DOWNLOAD_TIMEOUT).await?;
    if !(200..300).contains(&status) {
        return Err(CheckError::Unreachable(format!("HTTP {status}")));
    }
    let dir = cache.join("github_modules");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| CheckError::Storage(e.to_string()))?;
    let file = dir.join(crate::sanitize::safe_segment(&release.asset));
    std::fs::write(&file, &bytes).map_err(|e| CheckError::Storage(e.to_string()))?;
    let mut ready = check_zip(&file, &format!("{} · {}", gh.label(), release.tag))?;
    ready.source = Some(Source::Github { owner: gh.owner.clone(), repo: gh.repo.clone(), tag: release.tag, stamp: release.stamp });
    Ok(ready)
}

/// Read a module's zip without adding anything.
pub fn check_zip(path: &Path, from: &str) -> Result<Ready, CheckError> {
    let len = std::fs::metadata(path).map_err(|e| CheckError::Storage(e.to_string()))?.len();
    if len > MAX_LOCAL_ZIP_BYTES {
        return Err(CheckError::TooBig);
    }
    let bytes = std::fs::read(path).map_err(|e| CheckError::Storage(e.to_string()))?;
    let (text, root) = archive::find_manifest(Cursor::new(&bytes)).map_err(|e| match e {
        ZipError::NotAZip | ZipError::NoManifest => CheckError::NotAZip,
        ZipError::Io(e) => CheckError::Storage(e),
    })?;
    let m = Manifest::parse(&text).ok_or(CheckError::NotAModule)?;
    if m.code.is_some() {
        return Err(CheckError::HasCode);
    }
    let (base, id) = match m.url.as_deref() {
        Some(u) => {
            let base = manifest::base_of(u).filter(|b| guard::is_safe_remote_url(b)).ok_or(CheckError::NotALink)?;
            let id = manifest::web_id(&base, &m);
            (Some(base), id)
        }
        None => {
            // songs and lyrics have to come from somewhere, a file on its own can only hold a look
            if m.needs_service() {
                return Err(CheckError::NeedsUrl);
            }
            if !m.changes_look() && !m.brings_audio() {
                return Err(CheckError::NotAModule);
            }
            (None, manifest::local_id(&m))
        }
    };
    let features = features_of(&m, base.is_some());
    if features.is_empty() {
        return Err(CheckError::NotAModule);
    }
    Ok(Ready {
        id,
        name: m.display_name(),
        version: m.version.clone(),
        features,
        from: crate::sanitize::clean_text(from, 120, false),
        zip: Some(path.to_path_buf()),
        zip_root: root,
        source: None,
        android_only: m.android_only.clone(),
        base,
        manifest_text: text,
    })
}

/// Add (or update in place) what was checked. With `expected_id`, refuses
/// to turn into another module (an update can't hijack an id).
pub fn install(reg: &mut Registry, ready: &Ready, expected_id: Option<&str>) -> Result<String, CheckError> {
    if expected_id.is_some_and(|e| e != ready.id) {
        return Err(CheckError::WrongId);
    }
    unpack_files(ready, &reg.files_dir(&ready.id))?;
    register(reg, ready, expected_id)
}

/// The zip's pictures, fonts and scripts into `files` (the module's folder,
/// see `Registry::files_dir`); a module without a zip has none. Can run
/// without holding the registry (it's the slow part).
pub fn unpack_files(ready: &Ready, files: &Path) -> Result<(), CheckError> {
    match &ready.zip {
        Some(zip) => {
            let bytes = std::fs::read(zip).map_err(|e| CheckError::Storage(e.to_string()))?;
            archive::unpack(Cursor::new(bytes), &ready.zip_root, files).map_err(|_| CheckError::NotAZip)?;
        }
        None => {
            let _ = std::fs::remove_dir_all(files);
        }
    }
    Ok(())
}

/// The registry half of [`install`] (files already unpacked).
pub fn register(reg: &mut Registry, ready: &Ready, expected_id: Option<&str>) -> Result<String, CheckError> {
    if expected_id.is_some_and(|e| e != ready.id) {
        return Err(CheckError::WrongId);
    }
    if ready.base.as_deref().is_some_and(|b| !guard::is_safe_remote_url(b)) {
        return Err(CheckError::NotALink);
    }
    reg.upsert(Installed {
        id: ready.id.clone(),
        base: ready.base.clone(),
        from: ready.from.clone(),
        manifest_text: ready.manifest_text.clone(),
        enabled: false,
        values: Default::default(),
        added_at: now_ms(),
        installed_at: now_ms(),
        source: ready.source.clone(),
        update: None,
        checked_at: None,
        font_id: None,
        builtin: false,
        manifest: Manifest::default(),
    });
    reg.save().map_err(|e| CheckError::Storage(e.to_string()))?;
    Ok(ready.id.clone())
}

/// Whether a check is due (`force` skips the wait).
pub fn check_due(m: &Installed, force: bool) -> bool {
    m.source.is_some() && (force || now_ms() - m.checked_at.unwrap_or(0) >= CHECK_EVERY_MS)
}

/// Ask a module's source whether something new is out: `None` = couldn't
/// tell (unreachable), `Some(None)` = nothing new, `Some(Some(u))` = an update.
pub async fn check_update(source: &Source, installed_version: &str) -> Option<Option<Update>> {
    match source {
        Source::Github { owner, repo, tag, stamp } => {
            let link = github::Link { owner: owner.clone(), repo: repo.clone(), tag: None };
            let r = fetch_release(&link).await.ok()?;
            let changed = &r.tag != tag || &r.stamp != stamp;
            Some(changed.then_some(Update { version: Some(r.tag) }))
        }
        Source::Link { base, fingerprint: fp } => {
            let text = guard::get_text(&format!("{base}/manifest.json"), MAX_MANIFEST_BYTES, MANIFEST_TIMEOUT).await.ok()?;
            Some(newer_manifest(&text, fp, installed_version))
        }
    }
}

/// A link module's manifest compared with the one that was added: any change counts.
pub fn newer_manifest(text: &str, added_fingerprint: &str, installed_version: &str) -> Option<Update> {
    if fingerprint(text) == added_fingerprint {
        return None;
    }
    let m = Manifest::parse(text)?;
    Some(Update { version: Some(m.version).filter(|v| !v.is_empty() && v != installed_version) })
}

/// Bring the newer copy in from where the module came from.
pub async fn fetch_update(source: &Source, cache: &Path) -> Result<Ready, CheckError> {
    check_link(&source.link(), cache).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::make_zip;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mochy-modules-inst-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn checks_and_installs_a_look_zip() {
        let dir = tmp("look");
        let zip = dir.join("midnight.zip");
        std::fs::write(
            &zip,
            make_zip(&[
                ("midnight/manifest.json", br##"{"id":"midnight","name":"Midnight","version":"1.0","icon":"icon.png","look":{"pureBlack":"true","accentColor":"#FF6FB5"},"player":{}}"##),
                ("midnight/icon.png", b"png"),
            ]),
        )
        .unwrap();
        let ready = check_zip(&zip, "midnight.zip").unwrap();
        assert_eq!((ready.id.as_str(), ready.name.as_str(), ready.base.as_deref()), ("local.midnight", "Midnight", None));
        assert_eq!(ready.features, vec![Feature::Look]);
        assert_eq!(ready.android_only, vec!["player"]);
        assert_eq!(ready.zip_root, "midnight/");

        let mut reg = Registry::load(&dir.join("modules"));
        assert_eq!(install(&mut reg, &ready, None).unwrap(), "local.midnight");
        assert!(reg.files_dir("local.midnight").join("icon.png").is_file());
        let m = reg.get("local.midnight").unwrap();
        assert!(!m.enabled, "a new module starts off");
        // reloaded from disk
        assert!(Registry::load(&dir.join("modules")).get("local.midnight").is_some());
        assert_eq!(install(&mut reg, &ready, Some("local.other")), Err(CheckError::WrongId));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zip_rules() {
        let dir = tmp("rules");
        let put = |name: &str, manifest: &[u8]| {
            let p = dir.join(name);
            std::fs::write(&p, make_zip(&[("manifest.json", manifest)])).unwrap();
            p
        };
        assert_eq!(check_zip(&put("a.zip", br#"{"id":"a","resources":["lyrics"]}"#), "a"), Err(CheckError::NeedsUrl));
        assert_eq!(check_zip(&put("b.zip", br#"{"id":"b","code":"module.apk"}"#), "b"), Err(CheckError::HasCode));
        assert_eq!(check_zip(&put("c.zip", br#"{"id":"c","version":"1"}"#), "c"), Err(CheckError::NotAModule));
        assert_eq!(check_zip(&put("d.zip", br#"{"version":"1"}"#), "d"), Err(CheckError::NotAModule));
        assert_eq!(check_zip(&put("e.zip", br#"{"id":"e","url":"https://127.0.0.1","resources":["lyrics"]}"#), "e"), Err(CheckError::NotALink));
        let web = check_zip(&put("f.zip", br#"{"id":"f","url":"https://lyr.example/","resources":["lyrics"]}"#), "f").unwrap();
        assert_eq!((web.id.as_str(), web.base.as_deref(), web.features.clone()), ("web.f", Some("https://lyr.example"), vec![Feature::Lyrics]));
        let fx = check_zip(&put("g.zip", br#"{"id":"g","audio":[{"id":"t","script":"t.eel"}]}"#), "g").unwrap();
        assert_eq!(fx.features, vec![Feature::Audio]);
        let not_zip = dir.join("h.zip");
        std::fs::write(&not_zip, b"hello").unwrap();
        assert_eq!(check_zip(&not_zip, "h"), Err(CheckError::NotAZip));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn service_manifests() {
        let r = ready_from_service("https://my-flac.example", r#"{"id":"my-flac","name":"My FLAC","version":"1.2","resources":["search","stream"]}"#.into()).unwrap();
        assert_eq!((r.id.as_str(), r.from.as_str(), r.features.clone()), ("web.my-flac", "my-flac.example", vec![Feature::Songs]));
        assert!(matches!(r.source, Some(Source::Link { .. })));
        assert_eq!(ready_from_service("https://x.example", r#"{"name":"Site","start_url":"/","icons":[]}"#.into()), Err(CheckError::Website));
        assert_eq!(ready_from_service("https://x.example", "nope".into()), Err(CheckError::NotAModule));
    }

    #[test]
    fn link_updates_follow_any_change() {
        let text = r#"{"id":"a","version":"1"}"#;
        let fp = fingerprint(text);
        assert_eq!(newer_manifest(text, &fp, "1"), None);
        assert_eq!(newer_manifest(r#"{"id":"a","version":"2"}"#, &fp, "1"), Some(Update { version: Some("2".into()) }));
        assert_eq!(newer_manifest(r#"{"id":"a","version":"1","description":"fixed"}"#, &fp, "1"), Some(Update { version: None }));
    }

    #[tokio::test]
    async fn bad_links_are_refused_without_network() {
        let dir = tmp("links");
        assert_eq!(check_link("not a link", &dir).await, Err(CheckError::NotALink));
        assert_eq!(check_link("http://insecure.example", &dir).await, Err(CheckError::NotALink));
        assert_eq!(check_link("https://192.168.1.10/manifest.json", &dir).await, Err(CheckError::NotALink));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
