//! The modules that were added, their switches, settings, order and where
//! they update from (port of the storage half of Android
//! `ModuleRegistry.kt` + `ModuleUpdates.kt`). Kept as one JSON file
//! (`registry.json`) in the modules folder of the data dir; a zip's
//! pictures, fonts and scripts sit beside it in `files/<id>/`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::guard::is_safe_remote_url;
use crate::looks::Hold;
use crate::manifest::Manifest;
use crate::sanitize::{child, safe_segment};

const FILE_NAME: &str = "registry.json";
/// The "from" line of a built-in module.
pub const BUILT_IN_FROM: &str = "Built into Mochy";
/// A `.eel` script bigger than this isn't read.
pub const MAX_SCRIPT_BYTES: u64 = 512 * 1024;

/// Milliseconds since the epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Where Mochy can look for a newer copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Source {
    /// A GitHub project's release zip, with the tag and file stamp it was added at.
    Github { owner: String, repo: String, tag: String, stamp: String },
    /// A service's manifest, with a fingerprint of the one that was added.
    Link { base: String, fingerprint: String },
}

impl Source {
    /// What to check again to get the newer copy.
    pub fn link(&self) -> String {
        match self {
            Source::Github { owner, repo, .. } => format!("https://github.com/{owner}/{repo}"),
            Source::Link { base, .. } => base.clone(),
        }
    }

    /// Where it comes from, the way the module's page shows it.
    pub fn label(&self) -> String {
        match self {
            Source::Github { owner, repo, .. } => format!("github.com/{owner}/{repo}"),
            Source::Link { base, .. } => base.split_once("://").map(|(_, r)| r.to_owned()).unwrap_or_else(|| base.clone()),
        }
    }
}

/// A short hash of a manifest's text: any change counts, even one that forgot to bump the version.
pub fn fingerprint(text: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(text.trim().as_bytes()).iter().take(10).map(|b| format!("{b:02x}")).collect()
}

/// A newer copy waiting: its tag or version, `None` when it didn't say which.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Update {
    pub version: Option<String>,
}

/// What a module adds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Feature {
    Songs,
    Lyrics,
    Metadata,
    Look,
    Audio,
}

/// Which list of the Modules page a module sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Looks,
    Effects,
    Sources,
}

/// One added module.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Installed {
    pub id: String,
    /// The service it talks to (`None` for a zip without one).
    #[serde(default)]
    pub base: Option<String>,
    /// Where it came from, for its page (a link, a file name, a GitHub release).
    #[serde(default)]
    pub from: String,
    /// The manifest as it was added (parsed again on load, like Android).
    pub manifest_text: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub values: BTreeMap<String, String>,
    #[serde(default)]
    pub added_at: i64,
    #[serde(default)]
    pub installed_at: i64,
    #[serde(default)]
    pub source: Option<Source>,
    #[serde(default)]
    pub update: Option<Update>,
    #[serde(default)]
    pub checked_at: Option<i64>,
    /// Its font, once imported into the app's fonts (`custom:<uuid>`).
    #[serde(default)]
    pub font_id: Option<String>,
    /// Comes with Mochy (Monochrome, JioSaavn): written in Rust, can't be removed.
    #[serde(default)]
    pub builtin: bool,
    #[serde(skip)]
    pub manifest: Manifest,
}

impl Installed {
    pub fn name(&self) -> String {
        let n = self.manifest.display_name();
        if n.is_empty() { self.id.clone() } else { n }
    }

    pub fn version(&self) -> String {
        if self.manifest.version.is_empty() { "1".into() } else { self.manifest.version.clone() }
    }

    /// Android `WebModule.adds` / `LocalModule.adds`.
    pub fn features(&self) -> Vec<Feature> {
        if self.builtin {
            return vec![Feature::Songs];
        }
        features_of(&self.manifest, self.base.is_some())
    }

    pub fn adds(&self, f: Feature) -> bool {
        self.features().contains(&f)
    }

    pub fn section(&self) -> Section {
        let f = self.features();
        if f == [Feature::Look] {
            Section::Looks
        } else if f == [Feature::Audio] {
            Section::Effects
        } else {
            Section::Sources
        }
    }

    /// A look that changes something the desktop applies (raised to the top when turned on).
    pub fn restyles(&self) -> bool {
        let m = &self.manifest;
        m.look.iter().any(|(k, _)| crate::looks::DESKTOP_KEYS.contains(&k.as_str()))
            || m.settings.iter().any(|s| !s.look.is_empty() || s.options.iter().any(|o| !o.look.is_empty()))
            || m.font.as_ref().is_some_and(|f| f.whole_app)
    }
}

/// What a module with `manifest` adds (`web`: it has a service behind it).
pub fn features_of(m: &Manifest, web: bool) -> Vec<Feature> {
    let mut out = Vec::new();
    if web {
        if m.plays_songs() {
            out.push(Feature::Songs);
        }
        if m.has_lyrics() {
            out.push(Feature::Lyrics);
        }
        if m.has_metadata() {
            out.push(Feature::Metadata);
        }
        if m.changes_look() {
            out.push(Feature::Look);
        }
    } else if m.changes_look() || !m.brings_audio() {
        out.push(Feature::Look);
    }
    if m.brings_audio() {
        out.push(Feature::Audio);
    }
    out
}

/// A picture of a module: a file it brought, or a checked link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Art {
    File(PathBuf),
    Url(String),
}

/// Android `resolveModulePath`: a link (checked), a path in the zip's
/// files, or a path next to a link module's manifest.
pub fn resolve_art(path: Option<&str>, files: Option<&Path>, base: Option<&str>) -> Option<Art> {
    let p = path?.trim();
    if p.is_empty() {
        return None;
    }
    if p.starts_with("https://") || p.starts_with("http://") {
        return is_safe_remote_url(p).then(|| Art::Url(p.to_owned()));
    }
    let rel = crate::sanitize::relative_path(p)?;
    if let Some(dir) = files {
        let f = child(dir, &rel)?;
        return f.is_file().then_some(Art::File(f));
    }
    let url = format!("{}/{}", base?, rel);
    is_safe_remote_url(&url).then_some(Art::Url(url))
}

/// One Liveprog script an enabled audio module brings.
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleScript {
    pub module_id: String,
    pub module_name: String,
    pub id: String,
    pub name: String,
    pub category: String,
    pub description: Option<String>,
    pub script: String,
    pub presets: Vec<(String, Vec<(String, f32)>)>,
}

/// A module's files folder under a registry root.
pub fn files_dir_at(root: &Path, id: &str) -> PathBuf {
    root.join("files").join(safe_segment(id))
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct RegistryFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    modules: Vec<Installed>,
    /// Look holds (see `looks::sync`), kept apart so they outlive restarts.
    #[serde(default)]
    holds: BTreeMap<String, Hold>,
}

/// The added modules, in the order they're asked in.
#[derive(Debug)]
pub struct Registry {
    root: PathBuf,
    file: RegistryFile,
}

impl Registry {
    /// Read `root/registry.json` (an empty registry when it's missing or
    /// broken). Modules whose manifest no longer parses, websites and unsafe
    /// links are dropped.
    pub fn load(root: &Path) -> Registry {
        let mut file: RegistryFile = std::fs::read_to_string(root.join(FILE_NAME)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        file.modules.retain_mut(|m| {
            if Manifest::is_website(&m.manifest_text) || m.base.as_deref().is_some_and(|b| !is_safe_remote_url(b)) {
                return false;
            }
            match Manifest::parse(&m.manifest_text) {
                Some(parsed) => {
                    m.manifest = parsed;
                    true
                }
                None => false,
            }
        });
        let mut seen = std::collections::HashSet::new();
        file.modules.retain(|m| seen.insert(m.id.clone()));
        let mut reg = Registry { root: root.to_path_buf(), file };
        reg.ensure_builtins();
        reg
    }

    /// The modules that come with Mochy are always there (Android
    /// `ModuleRegistry.builtIn`): added switched off at the top of the list
    /// the first time, Monochrome first; their manifest always follows this
    /// version of the app, and their switch, options and place stay.
    fn ensure_builtins(&mut self) {
        // something added from outside can't pose as one of them
        self.file.modules.retain(|m| m.builtin == crate::builtin::is_builtin(&m.id));
        for (at, id) in crate::builtin::IDS.iter().enumerate() {
            let Some(text) = crate::builtin::manifest_text(id) else { continue };
            let manifest = Manifest::parse(&text).unwrap_or_default();
            match self.get_mut(id) {
                Some(m) => {
                    m.manifest_text = text;
                    m.manifest = manifest;
                    m.base = None;
                    m.source = None;
                    m.update = None;
                }
                None => {
                    let m = Installed {
                        id: (*id).to_owned(),
                        base: None,
                        from: BUILT_IN_FROM.into(),
                        manifest_text: text,
                        enabled: false,
                        values: BTreeMap::new(),
                        added_at: 0,
                        installed_at: 0,
                        source: None,
                        update: None,
                        checked_at: None,
                        font_id: None,
                        builtin: true,
                        manifest,
                    };
                    self.file.modules.insert(at.min(self.file.modules.len()), m);
                }
            }
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Write `registry.json` (temp file + rename).
    pub fn save(&mut self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.root)?;
        self.file.version = 1;
        let text = serde_json::to_string_pretty(&self.file).map_err(std::io::Error::other)?;
        let tmp = self.root.join(format!("{FILE_NAME}.tmp"));
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, self.root.join(FILE_NAME))
    }

    pub fn modules(&self) -> &[Installed] {
        &self.file.modules
    }

    pub fn get(&self, id: &str) -> Option<&Installed> {
        self.file.modules.iter().find(|m| m.id == id)
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut Installed> {
        self.file.modules.iter_mut().find(|m| m.id == id)
    }

    pub fn holds_mut(&mut self) -> &mut BTreeMap<String, Hold> {
        &mut self.file.holds
    }

    /// `files/<id>` (may not exist).
    pub fn files_dir(&self, id: &str) -> PathBuf {
        files_dir_at(&self.root, id)
    }

    /// The module's files folder when it has one.
    pub fn files_of(&self, id: &str) -> Option<PathBuf> {
        Some(self.files_dir(id)).filter(|d| d.is_dir())
    }

    /// Add a module, or update the one with its id in place: its switch,
    /// settings, order and added date stay (adding the same id again is how
    /// a module updates). A new one starts switched off, at the end.
    pub fn upsert(&mut self, mut new: Installed) {
        if crate::builtin::is_builtin(&new.id) {
            return;
        }
        new.builtin = false;
        new.manifest = Manifest::parse(&new.manifest_text).unwrap_or_default();
        let now = now_ms();
        new.installed_at = now;
        new.update = None;
        new.checked_at = Some(now);
        if let Some(old) = self.get_mut(&new.id) {
            new.enabled = old.enabled;
            new.values = std::mem::take(&mut old.values);
            new.added_at = old.added_at;
            new.font_id = old.font_id.take();
            if new.source.is_none() && new.base.is_some() {
                new.source = old.source.take();
            }
            *old = new;
        } else {
            new.enabled = false;
            new.added_at = now;
            self.file.modules.push(new);
        }
    }

    /// Take a module away for good, with its files (the built-in ones stay).
    pub fn remove(&mut self, id: &str) -> Option<Installed> {
        let i = self.file.modules.iter().position(|m| m.id == id && !m.builtin)?;
        let _ = std::fs::remove_dir_all(self.files_dir(id));
        Some(self.file.modules.remove(i))
    }

    /// The one switch. A look turned on goes to the top of the list so what
    /// it brings shows over the others straight away.
    pub fn set_enabled(&mut self, id: &str, on: bool) {
        let Some(m) = self.get_mut(id) else { return };
        m.enabled = on;
        let raise = on && m.restyles();
        if raise {
            self.raise(id);
        }
    }

    /// Put a module first (a covered look back on top).
    pub fn raise(&mut self, id: &str) {
        if let Some(i) = self.file.modules.iter().position(|m| m.id == id) {
            let m = self.file.modules.remove(i);
            self.file.modules.insert(0, m);
        }
    }

    /// Move a module up (`-1`) or down (`+1`) among the ones of its section.
    pub fn nudge(&mut self, id: &str, dir: i32) {
        let Some(i) = self.file.modules.iter().position(|m| m.id == id) else { return };
        let section = self.file.modules[i].section();
        let same: Vec<usize> = (0..self.file.modules.len()).filter(|j| self.file.modules[*j].section() == section).collect();
        let Some(k) = same.iter().position(|j| *j == i) else { return };
        let target = k as i32 + dir;
        if target < 0 || target as usize >= same.len() {
            return;
        }
        self.file.modules.swap(i, same[target as usize]);
    }

    pub fn set_value(&mut self, id: &str, key: &str, value: &str) {
        if let Some(m) = self.get_mut(id) {
            m.values.insert(key.to_owned(), value.chars().take(2000).collect());
        }
    }

    /// A value Mochy itself keeps for a module (Monochrome's server list), not capped like typed ones.
    pub fn set_raw_value(&mut self, id: &str, key: &str, value: &str) {
        if let Some(m) = self.get_mut(id) {
            m.values.insert(key.to_owned(), value.to_owned());
        }
    }

    pub fn set_font_id(&mut self, id: &str, font: Option<String>) {
        if let Some(m) = self.get_mut(id) {
            m.font_id = font;
        }
    }

    /// Record an update check: `found` `None` = the source couldn't be read
    /// (what was known stays), `Some(None)` = nothing new.
    pub fn checked(&mut self, id: &str, found: Option<Option<Update>>) {
        if let Some(m) = self.get_mut(id) {
            m.checked_at = Some(now_ms());
            if let Some(u) = found {
                m.update = u;
            }
        }
    }

    /// The modules that are on, in order.
    pub fn enabled(&self) -> impl Iterator<Item = &Installed> {
        self.file.modules.iter().filter(|m| m.enabled)
    }

    /// The name of a look above `id` that takes some of what it brings.
    pub fn covered_by(&self, id: &str) -> Option<String> {
        let looks: Vec<&Installed> = self.enabled().filter(|m| m.restyles()).collect();
        let i = looks.iter().position(|m| m.id == id)?;
        let parts = |m: &Installed| -> Vec<String> {
            let mut p: Vec<String> = m.manifest.effective_look(&m.values).into_iter().map(|(k, _)| k).filter(|k| crate::looks::DESKTOP_KEYS.contains(&k.as_str())).collect();
            if m.manifest.font.as_ref().is_some_and(|f| f.whole_app) {
                p.push("font".into());
            }
            p
        };
        let mine = parts(looks[i]);
        looks[..i].iter().find(|h| parts(h).iter().any(|p| mine.contains(p))).map(|h| h.name())
    }

    /// The Liveprog scripts of the enabled audio modules.
    pub fn scripts(&self) -> Vec<ModuleScript> {
        let mut out = Vec::new();
        for m in self.enabled() {
            let Some(dir) = self.files_of(&m.id) else { continue };
            for p in &m.manifest.audio {
                if p.native {
                    continue;
                }
                let Some(path) = p.script.as_deref().and_then(|s| child(&dir, s)) else { continue };
                let Ok(meta) = std::fs::metadata(&path) else { continue };
                if !meta.is_file() || meta.len() > MAX_SCRIPT_BYTES {
                    continue;
                }
                let Ok(bytes) = std::fs::read(&path) else { continue };
                let script = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
                let description = p.description.clone().or_else(|| {
                    script.lines().take(40).find_map(|l| l.trim().strip_prefix("desc:").map(|d| crate::sanitize::clean_text(d, 200, false)))
                });
                out.push(ModuleScript {
                    module_id: m.id.clone(),
                    module_name: m.name(),
                    id: p.id.clone(),
                    name: p.name.clone(),
                    category: p.category.clone().unwrap_or_else(|| m.name()),
                    description,
                    script,
                    presets: p.presets.clone(),
                });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mochy-modules-reg-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn module(id: &str, base: Option<&str>, manifest: &str) -> Installed {
        Installed {
            id: id.into(),
            base: base.map(str::to_owned),
            from: "test".into(),
            manifest_text: manifest.into(),
            enabled: false,
            values: BTreeMap::new(),
            added_at: 0,
            installed_at: 0,
            source: None,
            update: None,
            checked_at: None,
            font_id: None,
            builtin: false,
            manifest: Manifest::default(),
        }
    }

    /// The registry's own modules, without the built-in ones.
    fn added(r: &Registry) -> Vec<&Installed> {
        r.modules().iter().filter(|m| !m.builtin).collect()
    }

    #[test]
    fn persists_and_reloads() {
        let root = tmp("persist");
        let mut r = Registry::load(&root);
        assert!(added(&r).is_empty());
        r.upsert(module("web.lyr", Some("https://lyr.example"), r#"{"id":"lyr","name":"Lyr","resources":["lyrics"],"settings":[{"key":"k","options":["a","b"]}]}"#));
        r.upsert(module("local.midnight", None, r##"{"id":"midnight","name":"Midnight","look":{"accentColor":"#FF0000"}}"##));
        r.set_enabled("web.lyr", true);
        r.set_value("web.lyr", "k", "b");
        r.get_mut("web.lyr").unwrap().source = Some(Source::Link { base: "https://lyr.example".into(), fingerprint: fingerprint("x") });
        r.holds_mut().insert("pureBlack".into(), Hold { own: "false".into(), wanted: "true".into() });
        r.save().unwrap();

        let back = Registry::load(&root);
        let ids: Vec<&str> = added(&back).iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["web.lyr", "local.midnight"]);
        let lyr = back.get("web.lyr").unwrap();
        assert!(lyr.enabled);
        assert_eq!(lyr.values.get("k").map(String::as_str), Some("b"));
        assert_eq!(lyr.name(), "Lyr");
        assert_eq!(lyr.features(), vec![Feature::Lyrics]);
        assert!(matches!(lyr.source, Some(Source::Link { .. })));
        assert_eq!(back.get("local.midnight").unwrap().section(), Section::Looks);
        assert_eq!(back.file.holds.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn broken_or_unsafe_entries_are_dropped_on_load() {
        let root = tmp("broken");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(FILE_NAME), r#"{"modules":[
            {"id":"web.a","base":"https://a.example","manifest_text":"{\"id\":\"a\"}"},
            {"id":"web.b","base":"https://127.0.0.1","manifest_text":"{\"id\":\"b\"}"},
            {"id":"web.c","base":"https://c.example","manifest_text":"not json"},
            {"id":"web.d","base":"https://d.example","manifest_text":"{\"name\":\"D\",\"start_url\":\"/\"}"},
            {"id":"web.a","base":"https://a.example","manifest_text":"{\"id\":\"a\"}"}
        ]}"#)
        .unwrap();
        let r = Registry::load(&root);
        assert_eq!(added(&r).iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), vec!["web.a"]);
        std::fs::write(root.join(FILE_NAME), "garbage").unwrap();
        assert!(added(&Registry::load(&root)).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn updating_in_place_keeps_switch_settings_and_order() {
        let root = tmp("update");
        let mut r = Registry::load(&root);
        r.upsert(module("local.a", None, r#"{"id":"a","name":"A","look":{"pureBlack":"true"},"version":"1"}"#));
        r.upsert(module("local.b", None, r#"{"id":"b","name":"B","look":{"pureBlack":"true"}}"#));
        r.set_enabled("local.a", true);
        r.set_value("local.a", "x", "y");
        r.file.modules[0].update = Some(Update { version: Some("2".into()) });
        r.upsert(module("local.a", None, r#"{"id":"a","name":"A","look":{"pureBlack":"true"},"version":"2"}"#));
        let a = r.get("local.a").unwrap();
        assert!(a.enabled);
        assert_eq!(a.version(), "2");
        assert_eq!(a.values.get("x").map(String::as_str), Some("y"));
        assert!(a.update.is_none());
        assert_eq!(r.modules()[0].id, "local.a");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn looks_raise_reorder_and_cover() {
        let root = tmp("order");
        let mut r = Registry::load(&root);
        r.upsert(module("local.a", None, r##"{"id":"a","name":"A","look":{"accentColor":"#FF0000"}}"##));
        r.upsert(module("local.b", None, r##"{"id":"b","name":"B","look":{"accentColor":"#00FF00"}}"##));
        r.upsert(module("web.s", Some("https://s.example"), r#"{"id":"s","name":"S"}"#));
        r.set_enabled("local.a", true);
        r.set_enabled("local.b", true);
        // turning a look on raises it
        assert_eq!(r.modules()[0].id, "local.b");
        assert_eq!(r.covered_by("local.a").as_deref(), Some("B"));
        assert_eq!(r.covered_by("local.b"), None);
        // nudging stays within a section
        r.nudge("local.a", -1);
        assert_eq!(r.modules()[0].id, "local.a");
        r.nudge("local.b", 1);
        assert_eq!(r.modules()[1].id, "local.b");
        r.nudge("web.s", -1);
        assert_eq!(added(&r)[2].id, "web.s");
        assert!(r.remove("local.a").is_some());
        assert!(r.get("local.a").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn built_in_modules_are_always_there() {
        let root = tmp("builtin");
        let mut r = Registry::load(&root);
        let ids: Vec<&str> = r.modules().iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["monochrome", "jiosaavn"]);
        let mono = r.get("monochrome").unwrap();
        assert!(mono.builtin && !mono.enabled, "off by default, like Android");
        assert_eq!((mono.name(), mono.features(), mono.section()), ("Monochrome".to_owned(), vec![Feature::Songs], Section::Sources));
        assert!(!mono.restyles());
        // can't be removed or replaced, can be switched on, set up and moved
        assert!(r.remove("monochrome").is_none());
        r.upsert(module("monochrome", None, r#"{"id":"monochrome","look":{"pureBlack":"true"}}"#));
        assert!(r.get("monochrome").unwrap().builtin);
        r.upsert(module("web.s", Some("https://s.example"), r#"{"id":"s","name":"S","resources":["search","stream"]}"#));
        r.set_enabled("jiosaavn", true);
        r.set_value("jiosaavn", "quality", "96");
        r.nudge("jiosaavn", -1);
        r.save().unwrap();
        let back = Registry::load(&root);
        let ids: Vec<&str> = back.modules().iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["jiosaavn", "monochrome", "web.s"]);
        let saavn = back.get("jiosaavn").unwrap();
        assert!(saavn.enabled && saavn.builtin);
        assert_eq!(saavn.values.get("quality").map(String::as_str), Some("96"));
        assert_eq!(saavn.manifest.setting("quality").map(|s| s.options.len()), Some(3));
        // a saved entry claiming to be built in without being one is dropped
        std::fs::write(root.join(FILE_NAME), r#"{"modules":[{"id":"web.x","base":"https://x.example","manifest_text":"{\"id\":\"x\"}","builtin":true}]}"#).unwrap();
        let r = Registry::load(&root);
        assert_eq!(r.modules().iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), vec!["monochrome", "jiosaavn"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn features_like_android() {
        let song = module("web.s", Some("https://s.example"), "");
        let mut song = song;
        song.manifest = Manifest::parse(r#"{"id":"s","resources":["search","stream","lyrics","metadata"]}"#).unwrap();
        assert_eq!(song.features(), vec![Feature::Songs, Feature::Lyrics, Feature::Metadata]);
        let mut fx = module("local.fx", None, "");
        fx.manifest = Manifest::parse(r#"{"id":"fx","audio":[{"id":"t","script":"t.eel"}]}"#).unwrap();
        assert_eq!((fx.features(), fx.section()), (vec![Feature::Audio], Section::Effects));
    }

    #[test]
    fn art_paths() {
        assert_eq!(resolve_art(Some("icon.png"), None, Some("https://you.github.io/glass")), Some(Art::Url("https://you.github.io/glass/icon.png".into())));
        assert_eq!(resolve_art(Some("https://img.example/i.png"), None, None), Some(Art::Url("https://img.example/i.png".into())));
        assert_eq!(resolve_art(Some("http://img.example/i.png"), None, None), None);
        assert_eq!(resolve_art(Some("../x.png"), None, Some("https://a.example")), None);
        assert_eq!(resolve_art(Some("icon.png"), None, None), None);
    }

    #[test]
    fn reads_module_scripts() {
        let root = tmp("scripts");
        let mut r = Registry::load(&root);
        r.upsert(module(
            "local.warm",
            None,
            r#"{"id":"warm","name":"Warm things","audio":[{"id":"tape","name":"Tape","script":"dsp/tape.eel","presets":[{"name":"Gentle","values":{"drive":3}}]},{"id":"gone","script":"dsp/missing.eel"},{"id":"esc","script":"../../x.eel"}]}"#,
        ));
        let dir = r.files_dir("local.warm").join("dsp");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tape.eel"), "desc: Tape warmth\r\ndrive:3<0,12,0.5>Drive\n@sample\nspl0=spl0;\n").unwrap();
        assert!(r.scripts().is_empty(), "off modules bring nothing");
        r.set_enabled("local.warm", true);
        let s = r.scripts();
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].name.as_str(), s[0].category.as_str(), s[0].description.as_deref()), ("Tape", "Warm things", Some("Tape warmth")));
        assert!(!s[0].script.contains('\r'));
        assert_eq!(s[0].presets[0].0, "Gentle");
        let _ = std::fs::remove_dir_all(&root);
    }
}
