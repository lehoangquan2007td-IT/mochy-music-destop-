//! Modules in the app (Settings → Modules; port of Android
//! `ModuleRegistry` + `ModulesViewModel`). The logic lives in the
//! `mochy-modules` crate; this keeps the one shared registry, runs its
//! network jobs on a small runtime of its own, and hands what enabled
//! modules bring to the rest of the app:
//!
//! * lyrics modules → [`lyrics_sources`] (asked first in the lyrics chain),
//! * song sources (the built-in Monochrome and JioSaavn, and web services) →
//!   [`song_sources`] / [`search`] / [`resolve_stream`], and normal songs
//!   played through them ([`playback`]),
//! * audio modules → [`scripts`] (Liveprog scripts in the Audio Lab),
//! * looks → laid onto the settings by [`frame`] (and given back when off).
//!
//! The page itself is [`ui`].

pub mod playback;
pub mod ui;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use mochy_core::models::TrackMeta;
use mochy_core::settings::AppSettings;
use mochy_modules::install::{self, CheckError, Ready};
use mochy_modules::looks::{self, LookTarget};
use mochy_modules::SongSource;
use mochy_modules::builtin::monochrome;
use mochy_modules::registry::{Feature, Installed, ModuleScript, Registry};
use mochy_modules::web::{CatalogTrack, ModuleStream, Target, TrackMetadata, TrackQuery};

/// Where modules live in the data dir.
pub fn root() -> PathBuf {
    mochy_storage::data_dir().join("modules")
}

fn cache() -> PathBuf {
    mochy_storage::cache_dir().join("modules")
}

/// The add-a-module check (link or file).
#[derive(Debug, Clone, Default)]
pub enum CheckState {
    #[default]
    Idle,
    Checking,
    Ready(Box<Ready>),
    Failed(CheckError),
}

/// A module test's outcome (lyrics / song info / a song search).
#[derive(Debug, Clone)]
pub enum TestState {
    Running,
    Done(Box<TestReport>),
}

#[derive(Debug, Clone, Default)]
pub struct TestReport {
    pub lyrics: Option<Result<Option<String>, String>>,
    pub metadata: Option<Result<Option<TrackMetadata>, String>>,
    pub songs: Option<Result<Vec<CatalogTrack>, String>>,
    pub stream: Option<Result<Option<ModuleStream>, String>>,
}

/// Background work and its results, read by the page.
#[derive(Default)]
pub struct Busy {
    pub check: CheckState,
    /// Bumped per check so a late answer to an old one is dropped.
    check_token: u64,
    pub installing: bool,
    pub updating: Option<String>,
    pub checking_update: HashSet<String>,
    pub pinging: HashSet<String>,
    pub ping: HashMap<String, Result<String, String>>,
    /// Monochrome: a pasted server link being checked, and why the last one wasn't added.
    pub adding_server: bool,
    pub server_error: Option<String>,
    pub tests: HashMap<String, TestState>,
    /// A short message for the page (installed, updated, failed…).
    pub notice: Option<(String, Instant)>,
}

/// The registry and everything around it.
pub struct Hub {
    pub reg: Registry,
    /// Bumped on every change that matters to looks / scripts / lyrics.
    pub generation: u64,
    looks_generation: u64,
    save_at: Option<Instant>,
    pub busy: Busy,
    pub ui: ui::UiState,
    updates_checked: bool,
    scripts: Option<(u64, Arc<Vec<ModuleScript>>)>,
    /// The enabled modules' Liveprog scripts at the last change.
    live_scripts: Vec<String>,
    font_cleanup: Vec<String>,
}

/// Screenshot mode (debug builds): `MOCHY_SHOTS_MODULE_ZIPS=<dir>` installs
/// every `.zip` in it through the real install path; ones whose file name
/// starts with `on-` are switched on.
#[cfg(debug_assertions)]
fn shots_registry() -> Option<Registry> {
    std::env::var_os("MOCHY_SHOTS")?;
    let dir = std::env::var_os("MOCHY_SHOTS_MODULE_ZIPS")?;
    let mut reg = Registry::load(&root());
    let mut zips: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "zip")).collect();
    zips.sort();
    for z in zips {
        let name = z.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match install::check_zip(&z, &name).and_then(|r| install::install(&mut reg, &r, None)) {
            Ok(id) if name.starts_with("on-") => reg.set_enabled(&id, true),
            Ok(_) => {}
            Err(e) => tracing::warn!("shots: module {name}: {e:?}"),
        }
    }
    let _ = reg.save();
    Some(reg)
}

#[cfg(not(debug_assertions))]
fn shots_registry() -> Option<Registry> {
    None
}

static HUB: LazyLock<Mutex<Hub>> = LazyLock::new(|| {
    #[allow(unused_mut)]
    let mut ui = ui::UiState::default();
    #[cfg(debug_assertions)]
    if std::env::var_os("MOCHY_SHOTS").is_some()
        && let Ok(id) = std::env::var("MOCHY_SHOTS_MODULE")
    {
        ui.open_module(&id);
    }
    #[allow(unused_mut)]
    let mut busy = Busy::default();
    // `MOCHY_SHOTS_MODULE_CHECK=<zip>`: show the add sheet for that zip.
    #[cfg(debug_assertions)]
    if std::env::var_os("MOCHY_SHOTS").is_some()
        && let Some(z) = std::env::var_os("MOCHY_SHOTS_MODULE_CHECK")
    {
        let z = PathBuf::from(z);
        let from = z.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        busy.check = match install::check_zip(&z, &from) {
            Ok(r) => CheckState::Ready(Box::new(r)),
            Err(e) => CheckState::Failed(e),
        };
    }
    Mutex::new(Hub {
        reg: shots_registry().unwrap_or_else(|| Registry::load(&root())),
        generation: 1,
        looks_generation: 0,
        save_at: None,
        busy,
        ui,
        updates_checked: false,
        scripts: None,
        live_scripts: Vec::new(),
        font_cleanup: Vec::new(),
    })
});

static CTX: OnceLock<egui::Context> = OnceLock::new();

/// The shared registry (keep the guard short; never call back into `hub()` while holding it).
pub fn hub() -> MutexGuard<'static, Hub> {
    HUB.lock().unwrap_or_else(|e| e.into_inner())
}

/// The modules' own runtime (network checks, installs, updates).
pub fn rt() -> &'static tokio::runtime::Runtime {
    static RT: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("mochy-modules").enable_all().build().expect("modules runtime")
    });
    &RT
}

fn repaint() {
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

impl Hub {
    /// Something changed: save soon, re-sync looks / scripts.
    pub fn changed(&mut self) {
        self.generation += 1;
        self.save_now();
    }

    pub fn save_now(&mut self) {
        self.save_at = None;
        if let Err(e) = self.reg.save() {
            tracing::warn!("modules: couldn't save the registry: {e}");
        }
    }

    /// For typed setting values: save after a short pause.
    pub fn changed_soon(&mut self) {
        self.generation += 1;
        self.save_at = Some(Instant::now());
    }

    pub fn notice(&mut self, text: impl Into<String>) {
        self.busy.notice = Some((text.into(), Instant::now()));
    }

    pub fn set_enabled(&mut self, id: &str, on: bool) {
        self.reg.set_enabled(id, on);
        self.changed();
    }

    pub fn remove(&mut self, id: &str) {
        if let Some(m) = self.reg.remove(id) {
            if let Some(f) = m.font_id {
                self.font_cleanup.push(f);
            }
            self.busy.tests.remove(id);
            self.busy.ping.remove(id);
            self.changed();
        }
    }
}

// ---------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------

/// Check a pasted link (GitHub project, service, manifest).
pub fn start_check_link(h: &mut Hub, link: String) {
    h.busy.check_token += 1;
    let token = h.busy.check_token;
    h.busy.check = CheckState::Checking;
    rt().spawn(async move {
        let r = install::check_link(&link, &cache()).await;
        finish_check(token, r);
    });
}

/// Pick a `.zip` and check it.
pub fn start_check_file(h: &mut Hub) {
    h.busy.check_token += 1;
    let token = h.busy.check_token;
    h.busy.check = CheckState::Checking;
    std::thread::spawn(move || {
        let picked = rfd::FileDialog::new().add_filter("Mochy module (.zip)", &["zip", "ZIP"]).pick_file();
        match picked {
            Some(path) => {
                let from = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                finish_check(token, install::check_zip(&path, &from));
            }
            None => {
                let mut h = hub();
                if h.busy.check_token == token {
                    h.busy.check = CheckState::Idle;
                }
                drop(h);
                repaint();
            }
        }
    });
}

fn finish_check(token: u64, r: Result<Ready, CheckError>) {
    let mut h = hub();
    if h.busy.check_token == token {
        h.busy.check = match r {
            Ok(ready) => CheckState::Ready(Box::new(ready)),
            Err(e) => CheckState::Failed(e),
        };
    }
    drop(h);
    repaint();
}

/// Add what the check found. The new module starts switched off.
pub fn start_install(h: &mut Hub, ready: Ready) {
    h.busy.installing = true;
    let root = root();
    rt().spawn_blocking(move || {
        let files = mochy_modules::registry::files_dir_at(&root, &ready.id);
        let unpacked = install::unpack_files(&ready, &files);
        let mut h = hub();
        h.busy.installing = false;
        let result = unpacked.and_then(|_| install::register(&mut h.reg, &ready, None));
        match result {
            Ok(id) => {
                h.busy.check = CheckState::Idle;
                h.ui.link.clear();
                h.changed();
                h.ui.open_module(&id);
                h.notice(format!("{} {}", ready.name, crate::ui::i18n::tr("was added. Turn it on from its page.")));
            }
            Err(e) => h.busy.check = CheckState::Failed(e),
        }
        drop(h);
        repaint();
    });
}

/// Ask the sources of the modules that are due (`force`: right now, even if checked lately).
pub fn start_update_checks(h: &mut Hub, only: Option<&str>, force: bool) {
    let due: Vec<(String, mochy_modules::Source, String)> = h
        .reg
        .modules()
        .iter()
        .filter(|m| only.is_none_or(|o| o == m.id) && install::check_due(m, force))
        .filter_map(|m| m.source.clone().map(|s| (m.id.clone(), s, m.version())))
        .collect();
    for (id, source, version) in due {
        if !h.busy.checking_update.insert(id.clone()) {
            continue;
        }
        rt().spawn(async move {
            let found = install::check_update(&source, &version).await;
            let mut h = hub();
            h.busy.checking_update.remove(&id);
            h.reg.checked(&id, found);
            h.save_now();
            drop(h);
            repaint();
        });
    }
}

/// Bring in a module's newer copy (switch, settings and order stay).
pub fn start_update(h: &mut Hub, id: &str) {
    let Some(m) = h.reg.get(id) else { return };
    let Some(source) = m.source.clone() else { return };
    let name = m.name();
    let id = id.to_owned();
    h.busy.updating = Some(id.clone());
    let root = root();
    rt().spawn(async move {
        let fetched = install::fetch_update(&source, &cache()).await;
        let result = match fetched {
            Ok(ready) if ready.id != id => Err(CheckError::WrongId),
            Ok(ready) => {
                let files = mochy_modules::registry::files_dir_at(&root, &id);
                let r = tokio::task::spawn_blocking({
                    let ready = ready.clone();
                    move || install::unpack_files(&ready, &files)
                })
                .await
                .unwrap_or_else(|e| Err(CheckError::Storage(e.to_string())));
                r.map(|_| ready)
            }
            Err(e) => Err(e),
        };
        let mut h = hub();
        h.busy.updating = None;
        match result.and_then(|ready| install::register(&mut h.reg, &ready, Some(&id))) {
            Ok(_) => {
                h.changed();
                h.notice(format!("{name} {}", crate::ui::i18n::tr("is up to date now.")));
            }
            Err(e) => {
                let why = ui::check_error_text(&e);
                h.notice(format!("{} {name}. {why}", crate::ui::i18n::tr("Couldn't update")));
            }
        }
        drop(h);
        repaint();
    });
}

/// "Check server": ask a web module's manifest again, or a built-in
/// module's service for a small search.
pub fn start_ping(h: &mut Hub, id: &str) {
    let Some(m) = h.reg.get(id) else { return };
    type Check = std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>>;
    let check: Check = if m.builtin {
        let Some(src) = SongSource::of(m) else { return };
        Box::pin(async move { src.check().await })
    } else {
        let Some(target) = target_of(m) else { return };
        Box::pin(async move { target.ping().await.map(|_| String::new()).map_err(|e| e.to_string()) })
    };
    let id = id.to_owned();
    h.busy.pinging.insert(id.clone());
    rt().spawn(async move {
        let r = check.await;
        let mut h = hub();
        h.busy.pinging.remove(&id);
        h.busy.ping.insert(id, r);
        drop(h);
        repaint();
    });
}

/// "Test the module" with a song typed as `Artist - Title` (or just a title).
pub fn start_test(h: &mut Hub, id: &str, song: &str) {
    let Some(m) = h.reg.get(id) else { return };
    let (artist, title) = match song.split_once(" - ").or_else(|| song.split_once(" – ")) {
        Some((a, t)) => (a.trim().to_owned(), t.trim().to_owned()),
        None => (String::new(), song.trim().to_owned()),
    };
    let q = TrackQuery { title, artists: if artist.is_empty() { Vec::new() } else { vec![artist] }, ..Default::default() };
    if m.builtin {
        let Some(src) = SongSource::of(m) else { return };
        let id = id.to_owned();
        h.busy.tests.insert(id.clone(), TestState::Running);
        rt().spawn(async move {
            let mut report = TestReport::default();
            let query = format!("{} {}", q.artists.first().map(String::as_str).unwrap_or(""), q.title).trim().to_owned();
            let songs = src.search(&query).await;
            if let Ok(list) = &songs {
                let best = mochy_modules::matcher::ranked(&q, list).into_iter().next().or_else(|| list.first().cloned());
                if let Some(t) = best {
                    let tq = TrackQuery { title: t.title.clone(), artists: vec![t.artist.clone()], ..Default::default() };
                    report.stream = Some(src.stream_of(&t.id, &tq).await);
                }
            }
            report.songs = Some(songs);
            let mut h = hub();
            h.busy.tests.insert(id, TestState::Done(Box::new(report)));
            drop(h);
            repaint();
        });
        return;
    }
    let Some(target) = target_of(m) else { return };
    let features = m.features();
    let id = id.to_owned();
    h.busy.tests.insert(id.clone(), TestState::Running);
    rt().spawn(async move {
        let mut report = TestReport::default();
        if features.contains(&Feature::Lyrics) {
            report.lyrics = Some(target.lyrics(&q).await.map_err(|e| e.to_string()));
        }
        if features.contains(&Feature::Metadata) {
            report.metadata = Some(target.metadata(&q).await.map_err(|e| e.to_string()));
        }
        if features.contains(&Feature::Songs) {
            let query = format!("{} {}", q.artists.first().map(String::as_str).unwrap_or(""), q.title).trim().to_owned();
            let songs = target.search(&query).await.map_err(|e| e.to_string());
            if let Ok(list) = &songs {
                let best = mochy_modules::matcher::ranked(&q, list).into_iter().next().or_else(|| list.first().cloned());
                if let Some(t) = best {
                    report.stream = Some(target.stream(&t).await.map_err(|e| e.to_string()));
                }
            }
            report.songs = Some(songs);
        }
        let mut h = hub();
        h.busy.tests.insert(id, TestState::Done(Box::new(report)));
        drop(h);
        repaint();
    });
}

// ---------------------------------------------------------------------------
// What enabled modules bring
// ---------------------------------------------------------------------------

/// A web module's request target.
pub fn target_of(m: &Installed) -> Option<Target> {
    Some(Target { id: m.id.clone(), name: m.name(), base: m.base.clone()?, manifest: m.manifest.clone(), values: m.values.clone() })
}

pub(crate) fn query_of(meta: &TrackMeta) -> TrackQuery {
    TrackQuery {
        title: meta.title.clone(),
        artists: meta.artists.clone(),
        album: meta.album.clone().filter(|a| !a.is_empty()),
        duration_secs: meta.duration_secs.filter(|d| d.is_finite() && *d > 0.0).map(|d| d.round() as u32),
        isrc: None,
    }
}

/// The enabled lyrics modules, in the order of the Modules page, for the
/// lyrics chain (they're asked first, and win ties).
pub fn lyrics_sources() -> Vec<mochy_lyrics::ExtraSource> {
    let targets: Vec<Target> = hub().reg.enabled().filter(|m| m.adds(Feature::Lyrics)).filter_map(target_of).collect();
    targets
        .into_iter()
        .map(|t| {
            let name = t.name.clone();
            let t = Arc::new(t);
            let fetch: mochy_lyrics::ExtraFetch = Arc::new(move |meta: TrackMeta| {
                let t = Arc::clone(&t);
                Box::pin(async move {
                    match t.lyrics(&query_of(&meta)).await {
                        Ok(found) => found,
                        Err(e) => {
                            tracing::info!(module = %t.id, "lyrics module: {e}");
                            None
                        }
                    }
                })
            });
            mochy_lyrics::ExtraSource { name, fetch }
        })
        .collect()
}

/// The enabled song-source modules (built-in and web), in order.
pub fn song_sources() -> Vec<SongSource> {
    hub().reg.enabled().filter_map(SongSource::of).collect()
}

/// Search every enabled song source at once (results per module, in order).
pub async fn search(query: String) -> Vec<(String, Vec<CatalogTrack>)> {
    // asked side by side, so one slow service doesn't hold the others up
    let handles: Vec<_> = song_sources()
        .into_iter()
        .map(|t| {
            let q = query.clone();
            rt().spawn(async move {
                let found = t.search(&q).await.unwrap_or_else(|e| {
                    tracing::info!(module = %t.id, "module search: {e}");
                    Vec::new()
                });
                (t.id.clone(), found)
            })
        })
        .collect();
    let mut out = Vec::new();
    for h in handles {
        if let Ok(r) = h.await {
            out.push(r);
        }
    }
    out
}

/// A song from a module (`id` = `module:<module id>:<track id>`) → the
/// stream to play. Only single-file streams can be played by the engine.
pub async fn resolve_stream(song_id: String, meta: TrackMeta) -> Result<ModuleStream, String> {
    let (module_id, track_id) = parse_song_id(&song_id).ok_or_else(|| "not a module song".to_owned())?;
    let target = {
        let h = hub();
        let m = h.reg.get(&module_id).ok_or_else(|| crate::ui::i18n::tr("That module was removed.").to_owned())?;
        if !m.enabled {
            return Err(format!("{} {}", m.name(), crate::ui::i18n::tr("is switched off.")));
        }
        SongSource::of(m).ok_or_else(|| "no service".to_owned())?
    };
    match target.stream_of(&track_id, &query_of(&meta)).await {
        Ok(Some(s)) if s.kind == mochy_modules::StreamKind::File => Ok(s),
        Ok(Some(_)) => Err(crate::ui::i18n::tr("This module only has HLS/DASH streams, which the desktop player can't play yet.").to_owned()),
        Ok(None) => Err(format!("{} {}", target.name, crate::ui::i18n::tr("gave no stream Mochy can play."))),
        Err(e) => Err(format!("{}: {e}", target.name)),
    }
}

/// Monochrome: check a pasted server (or Monochrome site) link and add the server behind it.
pub fn start_add_server(h: &mut Hub, id: &str, link: String) {
    let Some(m) = h.reg.get(id) else { return };
    let values = m.values.clone();
    let id = id.to_owned();
    h.busy.adding_server = true;
    h.busy.server_error = None;
    rt().spawn(async move {
        let r = mochy_modules::sources::find_monochrome_server(&values, &link).await;
        let mut h = hub();
        h.busy.adding_server = false;
        match r {
            Ok(server) => {
                let mut added = h.reg.get(&id).map(|m| monochrome::added_servers(&m.values)).unwrap_or_default();
                let name = server.name.clone();
                added.push(server);
                set_servers(&mut h, &id, &added);
                h.ui.server_link.clear();
                h.notice(format!("{name} {}", crate::ui::i18n::tr("was added. Songs are looked for there first.")));
            }
            Err(p) => h.busy.server_error = Some(ui::server_problem_text(p).to_owned()),
        }
        drop(h);
        repaint();
    });
}

/// Monochrome: take an added server off the list.
pub fn remove_server(h: &mut Hub, id: &str, url: &str) {
    let Some(m) = h.reg.get(id) else { return };
    let added: Vec<monochrome::Server> = monochrome::added_servers(&m.values).into_iter().filter(|s| s.url != url).collect();
    set_servers(h, id, &added);
    mochy_modules::sources::forget_monochrome_server(url);
}

fn set_servers(h: &mut Hub, id: &str, added: &[monochrome::Server]) {
    h.reg.set_raw_value(id, monochrome::SERVERS_KEY, &monochrome::servers_value(added));
    h.busy.ping.remove(id);
    h.changed();
}

/// The song id a module song gets.
pub fn song_id(module_id: &str, track_id: &str) -> String {
    format!("module:{module_id}:{track_id}")
}

/// `module:<module id>:<track id>` → its parts (module ids never hold `:`).
pub fn parse_song_id(id: &str) -> Option<(String, String)> {
    let rest = id.strip_prefix("module:")?;
    let (m, t) = rest.split_once(':')?;
    (!m.is_empty() && !t.is_empty()).then(|| (m.to_owned(), t.to_owned()))
}

/// A catalog track as a playable song.
pub fn to_song(module_id: &str, t: &CatalogTrack) -> mochy_core::models::Song {
    use mochy_core::models::{ArtistRef, Song};
    Song {
        id: song_id(module_id, &t.id),
        title: t.title.clone(),
        artists: t.artist.split(", ").filter(|a| !a.trim().is_empty()).map(|a| ArtistRef { id: None, name: a.trim().to_owned() }).collect(),
        album_name: t.album.clone(),
        duration_secs: t.duration_ms.map(|ms| ms as f64 / 1000.0),
        thumbnail_url: t.cover.clone(),
        ..Default::default()
    }
}

/// The enabled audio modules' Liveprog scripts (cached per change).
pub fn scripts() -> Arc<Vec<ModuleScript>> {
    let mut h = hub();
    let generation = h.generation;
    if let Some((g, s)) = &h.scripts
        && *g == generation
    {
        return Arc::clone(s);
    }
    let s = Arc::new(h.reg.scripts());
    h.scripts = Some((generation, Arc::clone(&s)));
    s
}

// ---------------------------------------------------------------------------
// Per frame: debounced saves and looks
// ---------------------------------------------------------------------------

/// Once per frame from the app (before drawing): saves typed values after a
/// pause and lays the enabled looks onto `s` whenever modules changed.
pub fn frame(ctx: &egui::Context, s: &mut AppSettings) {
    let _ = CTX.set(ctx.clone());
    let mut h = hub();
    if let Some(t) = h.save_at {
        if t.elapsed() >= Duration::from_millis(600) {
            h.save_now();
        } else {
            ctx.request_repaint_after(Duration::from_millis(650));
        }
    }
    if h.looks_generation != h.generation {
        h.looks_generation = h.generation;
        sync_looks(&mut h, s);
        // a module script playing in Liveprog stops when its module goes off (Android: it passes audio through)
        let now: Vec<String> = h.reg.scripts().into_iter().map(|m| m.script).collect();
        let lp = &mut s.audio_lab.liveprog;
        if lp.enabled && h.live_scripts.contains(&lp.script) && !now.contains(&lp.script) {
            lp.enabled = false;
        }
        h.live_scripts = now;
    }
    if !h.font_cleanup.is_empty() {
        for f in std::mem::take(&mut h.font_cleanup) {
            let used = [&s.fonts.global, &s.fonts.heading, &s.fonts.subheading].iter().any(|r| r.font_id == f);
            if !used {
                s.fonts.remove_custom(&f);
            }
        }
    }
}

/// Import a look's app font into the app's fonts (once), returning its id.
fn ensure_font(h: &mut Hub, s: &mut AppSettings, id: &str) -> Option<String> {
    let m = h.reg.get(id)?;
    let spec = m.manifest.font.clone().filter(|f| f.whole_app)?;
    if let Some(f) = m.font_id.clone().filter(|f| s.fonts.custom(f).is_some()) {
        return Some(f);
    }
    let dir = h.reg.files_of(id)?;
    let font_dir = crate::ui::fonts::font_dir();
    let mut font_id = None;
    for path in std::iter::once(spec.regular.clone()).chain(spec.bold.clone()) {
        let Some(file) = mochy_modules::sanitize::child(&dir, &path).filter(|p| p.is_file()) else { continue };
        match crate::ui::fonts::import_file(&font_dir, &file) {
            Ok((name, face)) => {
                let got = s.fonts.add_face(&name, face);
                font_id.get_or_insert(got);
            }
            Err(e) => tracing::warn!(module = id, "module font skipped: {e:?}"),
        }
    }
    h.reg.set_font_id(id, font_id.clone());
    h.save_now();
    font_id
}

fn sync_looks(h: &mut Hub, s: &mut AppSettings) {
    // (module id, its look now, brings an app font)
    type OnLook = (String, Vec<(String, String)>, bool);
    let on: Vec<OnLook> = h
        .reg
        .enabled()
        .filter(|m| m.restyles())
        .map(|m| (m.id.clone(), m.manifest.effective_look(&m.values), m.manifest.font.as_ref().is_some_and(|f| f.whole_app)))
        .collect();
    let looks_in_order: Vec<Vec<(String, String)>> = on.iter().map(|(_, l, _)| l.clone()).collect();
    let mut wanted: BTreeMap<String, String> = looks::wanted(&looks_in_order);
    if let Some((font_module, ..)) = on.iter().find(|(_, _, font)| *font)
        && let Some(font) = ensure_font(h, s, &font_module.clone())
    {
        wanted.insert(looks::FONT_KEY.into(), font);
    }
    let mut target = SettingsTarget(s);
    let before = h.reg.holds_mut().clone();
    looks::sync(&mut target, h.reg.holds_mut(), &wanted);
    if *h.reg.holds_mut() != before {
        h.save_now();
    }
}

/// Mochy's settings as a look target.
struct SettingsTarget<'a>(&'a mut AppSettings);

impl LookTarget for SettingsTarget<'_> {
    fn read(&self, key: &str) -> Option<String> {
        let a = &self.0.appearance;
        Some(match key {
            "accentColor" => a.selected_theme_color.map(|c| format!("#{c:06X}")).unwrap_or_else(|| "none".into()),
            "dynamicTheme" => a.dynamic_theme.to_string(),
            "pureBlack" => a.pure_black.to_string(),
            "thumbnailCornerRadius" => format!("{}", a.thumbnail_corner_radius),
            "blur" => (!a.disable_blur).to_string(),
            looks::FONT_KEY => self.0.fonts.global.font_id.clone(),
            _ => return None,
        })
    }

    fn write(&mut self, key: &str, value: &str) {
        let a = &mut self.0.appearance;
        match key {
            "accentColor" => a.selected_theme_color = looks::parse_hex_color(value),
            "dynamicTheme" => a.dynamic_theme = value == "true",
            "pureBlack" => a.pure_black = value == "true",
            "thumbnailCornerRadius" => {
                if let Ok(v) = value.parse::<f32>() {
                    a.thumbnail_corner_radius = v;
                }
            }
            "blur" => a.disable_blur = value != "true",
            looks::FONT_KEY => self.0.fonts.global.font_id = value.to_owned(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_song_ids_roundtrip() {
        let id = song_id("web.my-flac", "123:abc");
        assert_eq!(id, "module:web.my-flac:123:abc");
        assert_eq!(parse_song_id(&id), Some(("web.my-flac".into(), "123:abc".into())));
        assert_eq!(parse_song_id("dQw4w9WgXcQ"), None);
        assert_eq!(parse_song_id("module::x"), None);
    }

    #[test]
    fn settings_target_reads_what_it_writes() {
        let mut s = AppSettings::default();
        let mut t = SettingsTarget(&mut s);
        let mut holds = BTreeMap::new();
        let w = looks::wanted(&[vec![("accentColor".into(), "#ff6fb5".into()), ("thumbnailCornerRadius".into(), "22".into()), ("blur".into(), "false".into())]]);
        looks::sync(&mut t, &mut holds, &w);
        assert_eq!(t.read("accentColor").as_deref(), Some("#FF6FB5"));
        assert_eq!(t.read("dynamicTheme").as_deref(), Some("false"));
        assert_eq!(t.read("thumbnailCornerRadius").as_deref(), Some("22"));
        looks::sync(&mut t, &mut holds, &BTreeMap::new());
        let d = AppSettings::default();
        assert_eq!(s.appearance.selected_theme_color, d.appearance.selected_theme_color);
        assert_eq!(s.appearance.dynamic_theme, d.appearance.dynamic_theme);
        assert_eq!(s.appearance.thumbnail_corner_radius, d.appearance.thumbnail_corner_radius);
        assert_eq!(s.appearance.disable_blur, d.appearance.disable_blur);
    }

    #[test]
    fn catalog_tracks_become_songs() {
        let t = CatalogTrack { id: "1".into(), title: "My Song".into(), artist: "Me, You".into(), duration_ms: Some(201_000), ..Default::default() };
        let s = to_song("web.x", &t);
        assert_eq!(s.id, "module:web.x:1");
        assert_eq!(s.artists.len(), 2);
        assert_eq!(s.duration_secs, Some(201.0));
        assert!(s.video_id.is_none() && s.local_path.is_none());
    }
}
