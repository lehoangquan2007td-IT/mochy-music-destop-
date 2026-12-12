//! SoundCloud tab (sidebar, right under Home), built on the `scl-stream`
//! crate: a Vietnamese home feed (`scl_stream::fetch_home`), track search,
//! and playback.
//!
//! SoundCloud songs are normal [`Song`]s with id `scl:<track id>` and no
//! video id. SoundCloud serves almost everything as HLS (fMP4 AAC), which
//! the engine can't stream, so a song is downloaded whole first
//! (`scl_stream::download_hls`, ~1–2 s for a 4-minute track), kept in
//! `<cache>/soundcloud/<id>.m4a` and played as a local file — seeking,
//! gapless/crossfade preloading and the Audio Lab work as usual. The next
//! SoundCloud song in the queue is fetched ahead ([`prefetch`]). A rare
//! progressive (MP3) stream is streamed directly instead.
//!
//! [`SoundCloudState`] owns the page; `app.rs` forwards [`SclAction`]s and
//! [`SclMsg`]s and calls [`SoundCloudState::ensure`] for the route.

pub mod ui;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use mochy_core::models::{ArtistRef, Song};
use scl_stream::{HomeFeed, SoundCloudClient, StreamProtocol, Track, TrackSummary, User};

use crate::browse::Slot;
use crate::nav::Route;
use crate::services::{AppMsg, Services};

/// Song id prefix for SoundCloud tracks.
pub const ID_PREFIX: &str = "scl:";
/// Results per search.
const SEARCH_LIMIT: u32 = 40;
/// Artists per search.
const SEARCH_USERS: u32 = 12;
/// Artist id prefix of SoundCloud uploaders (`scl-user:<user id>`).
pub const USER_PREFIX: &str = "scl-user:";
/// Tracks / popular tracks / related artists on a profile page.
const USER_TRACKS: u32 = 100;
const USER_TOP: u32 = 10;
const USER_RELATED: u32 = 12;
/// Downloaded tracks kept on disk (oldest go first).
const CACHE_MAX_BYTES: u64 = 300 * 1024 * 1024;
const CACHE_EXTS: [&str; 3] = ["m4a", "mp3", "aac"];
/// Songs in "Your most played".
const TOP_LIMIT: usize = 20;
/// "Your most played" is re-read from the database this often while on the page.
const TOP_REFRESH: Duration = Duration::from_secs(20);

// ---------------------------------------------------------------------------
// Client, songs, cache
// ---------------------------------------------------------------------------

fn client() -> Result<&'static SoundCloudClient, String> {
    static CLIENT: OnceLock<Result<SoundCloudClient, String>> = OnceLock::new();
    CLIENT.get_or_init(|| SoundCloudClient::new().map_err(|e| e.to_string())).as_ref().map_err(Clone::clone)
}

fn err_text(e: scl_stream::Error) -> String {
    format!("SoundCloud: {e}")
}

/// `scl:<id>` → the SoundCloud track id.
pub fn parse_song_id(id: &str) -> Option<u64> {
    id.strip_prefix(ID_PREFIX)?.parse().ok()
}

/// Public pages of the tracks seen this session (for "Copy link").
static PERMALINKS: LazyLock<Mutex<HashMap<u64, String>>> = LazyLock::new(Default::default);

/// A SoundCloud track as a song (the uploader is the artist).
pub fn song_of(t: &TrackSummary) -> Song {
    if let (Some(url), Ok(mut m)) = (&t.permalink_url, PERMALINKS.lock()) {
        m.insert(t.id, url.clone());
    }
    Song {
        id: format!("{ID_PREFIX}{}", t.id),
        video_id: None,
        title: t.title.clone(),
        artists: vec![ArtistRef { id: t.user_id.map(|u| format!("{USER_PREFIX}{u}")), name: t.artist.clone() }],
        duration_secs: t.duration_ms.map(|ms| ms as f64 / 1000.0),
        thumbnail_url: t.artwork_url.clone().or_else(|| t.artwork_url_thumbnail.clone()),
        ..Default::default()
    }
}

/// The track's public page (known for tracks listed this session).
pub fn link_of(song: &Song) -> Option<String> {
    PERMALINKS.lock().ok()?.get(&parse_song_id(&song.id)?).cloned()
}

fn songs_of(tracks: &[Track]) -> Arc<Vec<Song>> {
    Arc::new(tracks.iter().map(TrackSummary::from).filter(|t| t.streamable).map(|t| song_of(&t)).collect())
}

/// `scl-user:<id>` → the SoundCloud user id.
pub fn parse_user_id(artist_id: &str) -> Option<u64> {
    artist_id.strip_prefix(USER_PREFIX)?.parse().ok()
}

/// A SoundCloud song whose uploader isn't linked yet (saved before
/// uploaders were kept): its track id.
pub fn needs_uploader(song: &Song) -> Option<u64> {
    let track = parse_song_id(&song.id)?;
    let linked = song.artists.first().and_then(|a| a.id.as_deref()).is_some_and(|id| parse_user_id(id).is_some());
    (!linked).then_some(track)
}

/// The SoundCloud track among `songs` whose (unlinked) artist is `artist_id`.
pub fn track_for_artist<'a>(artist_id: &str, mut songs: impl Iterator<Item = &'a Song>) -> Option<u64> {
    songs.find(|s| s.artists.iter().any(|a| a.id.as_deref() == Some(artist_id))).and_then(needs_uploader)
}

/// Artist pages of SoundCloud uploaders open their SoundCloud profile.
pub fn reroute(r: Route) -> Route {
    match &r {
        Route::Artist(id) | Route::LibraryArtist(id) => parse_user_id(id).map(Route::SoundCloudUser).unwrap_or(r),
        _ => r,
    }
}

fn cache_root() -> PathBuf {
    mochy_storage::base_cache_dir().join("soundcloud")
}

fn cached_in(dir: &Path, id: u64) -> Option<PathBuf> {
    CACHE_EXTS.iter().map(|ext| dir.join(format!("{id}.{ext}"))).find(|p| p.is_file())
}

/// The downloaded file of a SoundCloud song, when there is one.
pub fn cached_file(song: &Song) -> Option<PathBuf> {
    cached_in(&cache_root(), parse_song_id(&song.id)?)
}

/// Drop the oldest downloads until the folder fits in `max` bytes (`keep` stays).
fn prune(dir: &Path, max: u64, keep: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file().then(|| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort_by_key(|f| f.0);
    for (_, len, path) in files {
        if total <= max {
            break;
        }
        if path != keep && std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

/// How a SoundCloud song plays.
#[derive(Debug, Clone)]
pub enum Playable {
    /// Downloaded file (HLS stitched together).
    File { path: PathBuf, label: String },
    /// A progressive (MP3) stream, or an HLS stream served as a file by
    /// [`file_server`] while it downloads.
    Stream { url: String, label: String },
}

/// The loopback server that plays HLS tracks while they download (started
/// on first use, on the app's runtime).
async fn file_server() -> Result<&'static scl_stream::HlsFileServer, String> {
    static SERVER: tokio::sync::OnceCell<scl_stream::HlsFileServer> = tokio::sync::OnceCell::const_new();
    SERVER.get_or_try_init(|| async { scl_stream::HlsFileServer::start().await.map_err(err_text) }).await
}

/// One download per track at a time (playback + prefetch may ask together).
static INFLIGHT: LazyLock<Mutex<HashMap<u64, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Default::default);

/// "160 kbps · SoundCloud" (the player adds the decoded codec itself).
fn quality_label(kbps: Option<u32>) -> String {
    match kbps {
        Some(k) => format!("{k} kbps · SoundCloud"),
        None => "SoundCloud".to_owned(),
    }
}

/// Get a SoundCloud track ready to play: its cached file, else resolve it
/// and stream it (HLS through [`file_server`], saved as it goes; progressive
/// as is), downloading it whole first only when that fails.
pub async fn prepare(track_id: u64) -> Result<Playable, String> {
    let dir = cache_root();
    let label_cached = || "SoundCloud".to_owned();
    if let Some(path) = cached_in(&dir, track_id) {
        return Ok(Playable::File { path, label: label_cached() });
    }
    let gate = INFLIGHT.lock().map_err(|_| "busy".to_owned())?.entry(track_id).or_default().clone();
    let _held = gate.lock().await;
    let result = async {
        // a download that finished while we waited
        if let Some(path) = cached_in(&dir, track_id) {
            return Ok(Playable::File { path, label: label_cached() });
        }
        let key = track_id.to_string();
        let server = file_server().await;
        // still streaming from an earlier play / the prefetch
        if let Some(url) = server.as_ref().ok().and_then(|s| s.url_if_open(&key)) {
            return Ok(Playable::Stream { url, label: label_cached() });
        }
        let c = client()?;
        let (_, stream) = scl_stream::resolve_stream(c, track_id).await.map_err(err_text)?;
        let label = quality_label(stream.bitrate_kbps);
        if stream.protocol == StreamProtocol::Progressive {
            return Ok(Playable::Stream { url: stream.url, label });
        }
        let started = std::time::Instant::now();
        // Play while it downloads: long mixes would otherwise wait for the whole file.
        match server {
            Ok(server) => match server.open(c.http(), &key, &stream.url, &dir).await {
                Ok(opened) => {
                    tracing::info!(track_id, bytes = opened.total_bytes, ms = started.elapsed().as_millis() as u64, "SoundCloud track streaming");
                    let d = dir.clone();
                    tokio::spawn(async move {
                        match opened.saved.await {
                            Ok(Ok(path)) => {
                                tracing::info!(track_id, ms = started.elapsed().as_millis() as u64, "SoundCloud track downloaded");
                                tokio::task::spawn_blocking(move || prune(&d, CACHE_MAX_BYTES, &path));
                            }
                            Ok(Err(e)) => tracing::debug!(track_id, "SoundCloud download stopped: {e}"),
                            Err(_) => {}
                        }
                    });
                    return Ok(Playable::Stream { url: opened.url, label });
                }
                Err(e) => tracing::warn!(track_id, "SoundCloud streaming unavailable, downloading first: {e}"),
            },
            Err(e) => tracing::warn!("SoundCloud file server: {e}"),
        }
        let audio = scl_stream::download_hls(c.http(), &stream.url).await.map_err(err_text)?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{track_id}.{}", audio.container.extension()));
        let part = dir.join(format!("{track_id}.part"));
        std::fs::write(&part, &audio.bytes).map_err(|e| e.to_string())?;
        std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
        tracing::info!(track_id, bytes = audio.bytes.len(), ms = started.elapsed().as_millis() as u64, "SoundCloud track downloaded");
        let (d, keep) = (dir.clone(), path.clone());
        tokio::task::spawn_blocking(move || prune(&d, CACHE_MAX_BYTES, &keep));
        Ok(Playable::File { path, label })
    }
    .await;
    if let Ok(mut m) = INFLIGHT.lock() {
        m.remove(&track_id);
    }
    result
}

/// Start fetching the next SoundCloud song so it starts (and crossfades) at once.
pub fn prefetch(rt: &tokio::runtime::Handle, track_id: u64) {
    if cached_in(&cache_root(), track_id).is_some() {
        return;
    }
    rt.spawn(async move {
        if let Err(e) = prepare(track_id).await {
            tracing::debug!(track_id, "SoundCloud prefetch failed: {e}");
        }
    });
}

// ---------------------------------------------------------------------------
// Page state
// ---------------------------------------------------------------------------

/// A home feed row, as songs.
pub struct Shelf {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub songs: Arc<Vec<Song>>,
}

#[derive(Debug, Clone)]
pub enum SclAction {
    /// Search tracks for the typed text (empty → back to the home feed).
    Search(String),
    /// Reload the home feed / the failed search.
    Retry,
    /// Open the profile of a track's uploader (looked up first).
    OpenUploader(u64),
}

/// What the app should do after a [`SclMsg`].
pub enum SclEffect {
    /// Songs whose uploader was linked: (song id, new artists) for the queue.
    Relinked(Vec<(String, Vec<ArtistRef>)>),
    Navigate(Route),
}

/// An uploader's profile page.
pub struct UserPage {
    pub user: User,
    /// Most played tracks (may be empty).
    pub popular: Arc<Vec<Song>>,
    /// Latest uploads.
    pub tracks: Arc<Vec<Song>>,
    pub related: Vec<User>,
}

/// Search answer: tracks + artists.
pub struct Found {
    pub songs: Arc<Vec<Song>>,
    pub users: Vec<User>,
}

pub enum SclMsg {
    User { id: u64, result: Result<UserPage, String> },
    /// The SoundCloud songs played most (local history).
    Top(Arc<Vec<Song>>),
    Home(Result<Vec<Shelf>, String>),
    Search { query: String, result: Result<Found, String> },
    /// Tracks looked up again to link their uploaders.
    Relinked(Vec<Song>),
    /// Every saved SoundCloud song (startup check for unlinked uploaders).
    Saved(Vec<Song>),
    /// The uploader of a track whose profile was asked for.
    Uploader(Result<u64, String>),
}

#[derive(Default)]
pub struct SoundCloudState {
    pub home: Option<Slot<Vec<Shelf>>>,
    /// The search on screen (`None`: home feed).
    pub search: Option<String>,
    /// Text of the search field.
    pub search_text: String,
    pub results: HashMap<String, Slot<Found>>,
    /// Profile pages (user id → page).
    pub users: HashMap<u64, Slot<UserPage>>,
    /// "Your most played": SoundCloud songs from the play history.
    pub top: Arc<Vec<Song>>,
    top_at: Option<Instant>,
    /// Track ids already looked up to link their uploader.
    relinking: HashSet<u64>,
    /// The saved songs were checked for unlinked uploaders this session.
    saved_checked: bool,
}

fn shelves_of(feed: HomeFeed) -> Vec<Shelf> {
    feed.sections
        .into_iter()
        .map(|s| Shelf {
            id: s.id.to_owned(),
            title: s.title.to_owned(),
            subtitle: s.subtitle.to_owned(),
            songs: Arc::new(s.tracks.iter().filter(|t| t.streamable).map(song_of).collect()),
        })
        .filter(|s| !s.songs.is_empty())
        .collect()
}

impl SoundCloudState {
    /// Start the loads the page needs (called every frame; cheap).
    pub fn ensure(&mut self, route: &Route, svc: &Services) {
        if let Route::SoundCloudUser(id) = route {
            if !self.users.contains_key(id) {
                self.load_user(*id, svc);
            }
            return;
        }
        if self.top_at.is_none_or(|t| t.elapsed() >= TOP_REFRESH) {
            self.top_at = Some(Instant::now());
            let rx = svc.db.query(|db| db.most_played_with_prefix(ID_PREFIX, TOP_LIMIT));
            let bus = svc.bus.clone();
            svc.rt.spawn(async move {
                match rx.await {
                    Ok(Ok(v)) => bus.send(AppMsg::SoundCloud(SclMsg::Top(Arc::new(v)))),
                    Ok(Err(e)) => tracing::warn!("SoundCloud most played: {e}"),
                    Err(_) => {}
                }
            });
        }
        match self.search.clone() {
            None if self.home.is_none() => {
                self.home = Some(Slot::Loading);
                let bus = svc.bus.clone();
                svc.rt.spawn(async move {
                    let result = match client() {
                        Ok(c) => scl_stream::fetch_home(c).await.map(shelves_of).map_err(err_text),
                        Err(e) => Err(e),
                    };
                    bus.send(AppMsg::SoundCloud(SclMsg::Home(result)));
                });
            }
            Some(q) if !self.results.contains_key(&q) => {
                self.results.insert(q.clone(), Slot::Loading);
                let bus = svc.bus.clone();
                svc.rt.spawn(async move {
                    let result = match client() {
                        Ok(c) => {
                            let (tracks, users) = tokio::join!(c.search_tracks(&q, SEARCH_LIMIT), c.search_users(&q, SEARCH_USERS));
                            tracks.map(|t| Found { songs: songs_of(&t), users: users.unwrap_or_default() }).map_err(err_text)
                        }
                        Err(e) => Err(e),
                    };
                    bus.send(AppMsg::SoundCloud(SclMsg::Search { query: q, result }));
                });
            }
            _ => {}
        }
    }

    fn load_user(&mut self, id: u64, svc: &Services) {
        self.users.insert(id, Slot::Loading);
        let bus = svc.bus.clone();
        svc.rt.spawn(async move {
            let result = async {
                let c = client()?;
                let (user, tracks, popular, related) = tokio::join!(
                    c.get_user(id),
                    c.get_user_tracks(id, USER_TRACKS),
                    c.get_user_top_tracks(id, USER_TOP),
                    c.get_user_related_artists(id, USER_RELATED),
                );
                let user = user.map_err(err_text)?;
                Ok(UserPage {
                    user,
                    tracks: songs_of(&tracks.map_err(err_text)?),
                    popular: songs_of(&popular.unwrap_or_default()),
                    related: related.unwrap_or_default(),
                })
            }
            .await;
            bus.send(AppMsg::SoundCloud(SclMsg::User { id, result }));
        });
    }

    /// Link the uploaders of saved SoundCloud songs that don't have one yet
    /// (looked up once per track; the database and the queue are updated).
    pub fn relink<'a>(&mut self, songs: impl Iterator<Item = &'a Song>, svc: &Services) {
        if !self.saved_checked {
            // once: every SoundCloud song in the library / history
            self.saved_checked = true;
            let rx = svc.db.query(|db| db.songs_with_id_prefix(ID_PREFIX));
            let bus = svc.bus.clone();
            svc.rt.spawn(async move {
                if let Ok(Ok(v)) = rx.await
                    && v.iter().any(|s| needs_uploader(s).is_some())
                {
                    bus.send(AppMsg::SoundCloud(SclMsg::Saved(v)));
                }
            });
        }
        let ids: Vec<u64> = songs.filter_map(needs_uploader).filter(|id| self.relinking.insert(*id)).collect();
        if ids.is_empty() {
            return;
        }
        let (bus, db) = (svc.bus.clone(), svc.db.clone());
        svc.rt.spawn(async move {
            let Ok(c) = client() else { return };
            let mut fixed = Vec::new();
            for chunk in ids.chunks(50) {
                match c.get_tracks(chunk).await {
                    Ok(tracks) => fixed.extend(tracks.iter().map(|t| song_of(&TrackSummary::from(t))).filter(|s| needs_uploader(s).is_none())),
                    Err(e) => tracing::debug!("SoundCloud relink: {e}"),
                }
            }
            if fixed.is_empty() {
                return;
            }
            let save = fixed.clone();
            db.run(move |db| {
                for s in &save {
                    crate::db::ensure_song(db, s);
                }
            });
            bus.send(AppMsg::SoundCloud(SclMsg::Relinked(fixed)));
        });
    }

    pub fn apply(&mut self, a: SclAction, route: &Route, svc: &Services) {
        match a {
            SclAction::OpenUploader(track_id) => {
                let bus = svc.bus.clone();
                svc.rt.spawn(async move {
                    let result = match client() {
                        Ok(c) => c.get_track(track_id).await.map_err(err_text).and_then(|t| {
                            t.user.map(|u| u.id).ok_or_else(|| crate::ui::i18n::tr("SoundCloud sent nothing back. Try again in a moment.").to_owned())
                        }),
                        Err(e) => Err(e),
                    };
                    bus.send(AppMsg::SoundCloud(SclMsg::Uploader(result)));
                });
                return;
            }
            SclAction::Search(text) => {
                let t = text.trim();
                self.search = (!t.is_empty()).then(|| t.to_owned());
                // a fresh search always reloads
                if let Some(q) = &self.search {
                    self.results.remove(q);
                }
            }
            SclAction::Retry => match (route, &self.search) {
                (Route::SoundCloudUser(id), _) => {
                    self.users.remove(id);
                }
                (_, Some(q)) => {
                    self.results.remove(q);
                }
                (_, None) => self.home = None,
            },
        }
        self.ensure(route, svc);
    }

    pub fn on_msg(&mut self, m: SclMsg, svc: &Services) -> Option<SclEffect> {
        match m {
            SclMsg::Relinked(songs) => {
                // re-read "Your most played" with the linked uploaders
                self.top_at = None;
                return Some(SclEffect::Relinked(songs.into_iter().map(|s| (s.id, s.artists)).collect()));
            }
            SclMsg::Saved(v) => self.relink(v.iter(), svc),
            SclMsg::Uploader(Ok(uid)) => return Some(SclEffect::Navigate(Route::SoundCloudUser(uid))),
            SclMsg::Uploader(Err(e)) => svc.bus.toast(e),
            SclMsg::User { id, result } => {
                self.users.insert(
                    id,
                    match result {
                        Ok(p) => Slot::Ready(p),
                        Err(e) => Slot::Failed(e),
                    },
                );
            }
            SclMsg::Top(v) => {
                self.relink(v.iter(), svc);
                let artist = |s: &Song| s.artists.first().and_then(|a| a.id.clone());
                if v.iter().map(|s| (&s.id, artist(s))).ne(self.top.iter().map(|s| (&s.id, artist(s)))) {
                    self.top = v;
                }
            }
            SclMsg::Home(r) => {
                self.home = Some(match r {
                    Ok(v) if v.is_empty() => Slot::Failed(crate::ui::i18n::tr("SoundCloud sent nothing back. Try again in a moment.").to_owned()),
                    Ok(v) => Slot::Ready(v),
                    Err(e) => Slot::Failed(e),
                });
            }
            SclMsg::Search { query, result } => {
                self.results.insert(
                    query,
                    match result {
                        Ok(v) => Slot::Ready(v),
                        Err(e) => Slot::Failed(e),
                    },
                );
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary() -> TrackSummary {
        TrackSummary {
            id: 308451618,
            title: "Nơi Này Có Anh".into(),
            artist: "Uploader".into(),
            duration_ms: Some(261_900),
            artwork_url: Some("https://i1.sndcdn.com/a-t500x500.jpg".into()),
            artwork_url_thumbnail: None,
            permalink_url: None,
            streamable: true,
            user_id: Some(158041479),
        }
    }

    #[test]
    fn tracks_become_songs() {
        let s = song_of(&summary());
        assert_eq!(s.id, "scl:308451618");
        assert_eq!(s.video_id, None);
        assert_eq!(parse_song_id(&s.id), Some(308451618));
        assert_eq!(s.artist_name(), "Uploader");
        let aid = s.artists[0].id.clone().unwrap();
        assert_eq!(parse_user_id(&aid), Some(158041479));
        assert_eq!(reroute(Route::Artist(aid.clone())), Route::SoundCloudUser(158041479));
        assert_eq!(reroute(Route::LibraryArtist(aid)), Route::SoundCloudUser(158041479));
        assert_eq!(reroute(Route::Artist("UCabc".into())), Route::Artist("UCabc".into()));
        assert_eq!(s.duration_secs, Some(261.9));
        assert_eq!(parse_song_id("dQw4w9WgXcQ"), None);
        assert_eq!(parse_song_id("scl:abc"), None);
    }

    #[test]
    fn labels() {
        assert_eq!(quality_label(Some(160)), "160 kbps · SoundCloud");
        assert_eq!(quality_label(None), "SoundCloud");
    }

    #[test]
    fn prune_drops_oldest_first() {
        let dir = std::env::temp_dir().join(format!("mochy-scl-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (i, name) in ["1.m4a", "2.m4a", "3.m4a"].iter().enumerate() {
            let p = dir.join(name);
            std::fs::write(&p, vec![0u8; 100]).unwrap();
            let t = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + i as u64 * 10);
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(t).unwrap();
        }
        prune(&dir, 150, &dir.join("1.m4a"));
        assert!(dir.join("1.m4a").exists(), "the file just played stays");
        assert!(!dir.join("2.m4a").exists());
        assert!(!dir.join("3.m4a").exists());
        assert_eq!(cached_in(&dir, 1), Some(dir.join("1.m4a")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Live (not run by default): search, download, decode.
    /// `cargo test -p mochy-app live_soundcloud -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_soundcloud_plays() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let c = client().unwrap();
            let found = c.search_tracks("lofi việt", 5).await.unwrap();
            let t = found.iter().find(|t| t.is_streamable()).expect("a streamable track");
            let p = prepare(t.id).await.unwrap();
            println!("{} -> {p:?}", t.display_title());
            let Playable::File { path, .. } = p else { return };
            let src = mochy_audio::TrackSource::Local { path };
            let mut s = mochy_audio::DecodeSession::open(&src, Default::default()).unwrap();
            let mut out = Vec::new();
            assert!(s.decode_next(&mut out).unwrap());
            assert!(!out.is_empty());
        });
    }
}
