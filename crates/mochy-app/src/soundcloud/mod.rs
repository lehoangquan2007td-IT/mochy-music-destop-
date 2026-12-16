//! SoundCloud tab (sidebar, right under Home), built on the `scl-stream`
//! crate. The home page follows soundcloud.com: rows made from your own
//! listening ("More of what you like" = stations of what you play, "Recently
//! played", "Your most played"), then SoundCloud's Discover rows
//! (`mixed-selections`: playlists that open as [`Route::SoundCloudSet`]),
//! then the Vietnamese shelves (`scl_stream::fetch_home`). Track search,
//! uploader profiles, playback, and a station ([`station`]) that keeps the
//! queue going after a SoundCloud song, like SoundCloud's autoplay.
//!
//! SoundCloud songs are normal [`Song`]s with id `scl:<track id>` and no
//! video id. SoundCloud serves almost everything as HLS (fMP4 AAC), which
//! the engine can't stream, so a song plays through a loopback server that
//! serves the HLS stream as one file ([`file_server`]) while it is saved to
//! `<cache>/soundcloud/<id>.m4a`; later plays use that file — seeking,
//! gapless/crossfade preloading and the Audio Lab work as usual. The next
//! SoundCloud song in the queue is fetched ahead ([`prefetch`]). A rare
//! progressive (MP3) stream is streamed directly instead.
//!
//! Label-distributed tracks are often preview-only (`policy: SNIP`, 30
//! seconds without SoundCloud Go+). [`prepare`] reports those as
//! [`Playable::Preview`]; the controller then plays the full song from
//! YouTube ([`youtube_twin`]) and only falls back to the preview
//! ([`prepare_preview`]) when YouTube has no matching recording.
//!
//! [`SoundCloudState`] owns the page; `app.rs` forwards [`SclAction`]s and
//! [`SclMsg`]s and calls [`SoundCloudState::ensure`] for the route.

pub mod ui;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use mochy_core::models::{ArtistRef, Song};
use scl_stream::{HomeFeed, Selection, SetPage, SoundCloudClient, StreamProtocol, Track, TrackSummary, User};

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
/// A download saved or played this recently is never cleaned up.
const IN_USE: Duration = Duration::from_secs(15 * 60);
/// Songs in "Your most played".
const TOP_LIMIT: usize = 20;
/// "Your most played" is re-read from the database this often while on the page.
const TOP_REFRESH: Duration = Duration::from_secs(20);
/// Songs in "Recently played".
const RECENT_LIMIT: usize = 20;
/// "More of what you like": stations of this many recent / most played tracks…
const FOR_YOU_SEEDS: usize = 4;
/// …this many tracks each, mixed into at most this many.
const FOR_YOU_PER_SEED: u32 = 20;
const FOR_YOU_LIMIT: usize = 30;
/// Tracks fetched for a station (the queue after a SoundCloud song).
const STATION_LIMIT: u32 = 40;
/// Saved previews kept on disk (they are tiny; only used when YouTube has no match).
const PREVIEW_MAX_BYTES: u64 = 20 * 1024 * 1024;
/// A saved file smaller than this per second of the song is a cut-off
/// download or an old preview (real streams are 16 KB/s and up).
const MIN_BYTES_PER_SEC: f64 = 4000.0;
/// A YouTube result this good (and of the same length) is the same recording.
const TWIN_ACCEPT: f64 = 0.55;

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

/// What is known about preview-only tracks this session (see [`Playable::Preview`]).
static PREVIEWS: LazyLock<Mutex<HashMap<u64, PreviewOf>>> = LazyLock::new(Default::default);
/// YouTube songs found for preview-only tracks (`None`: looked, nothing matches).
static TWINS: LazyLock<Mutex<HashMap<u64, Option<Song>>>> = LazyLock::new(Default::default);

/// The track when it is known to be preview-only (learnt by [`prepare`]).
pub fn known_preview(track_id: u64) -> Option<PreviewOf> {
    PREVIEWS.lock().ok()?.get(&track_id).cloned()
}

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
    Arc::new(songs_vec(tracks))
}

fn songs_vec(tracks: &[Track]) -> Vec<Song> {
    tracks.iter().map(TrackSummary::from).filter(|t| t.streamable).map(|t| song_of(&t)).collect()
}

/// A SoundCloud song's station: what SoundCloud plays after it (radio for
/// SoundCloud songs).
pub async fn station(track_id: u64) -> Result<Vec<Song>, String> {
    let c = client()?;
    scl_stream::related_tracks(c, track_id, STATION_LIMIT).await.map(|t| songs_vec(&t)).map_err(err_text)
}

/// "More of what you like": the stations of `seeds`, taken in turns, without
/// the seeds themselves or repeats.
async fn for_you(seeds: Vec<u64>) -> Result<Vec<Song>, String> {
    let c = client()?;
    let mut set = tokio::task::JoinSet::new();
    for (i, id) in seeds.iter().copied().enumerate() {
        set.spawn(async move { (i, scl_stream::related_tracks(c, id, FOR_YOU_PER_SEED).await) });
    }
    let mut lists: Vec<Vec<Song>> = vec![Vec::new(); seeds.len()];
    let mut last_err = None;
    while let Some(r) = set.join_next().await {
        match r {
            Ok((i, Ok(t))) => lists[i] = songs_vec(&t),
            Ok((_, Err(e))) => last_err = Some(err_text(e)),
            Err(e) => last_err = Some(e.to_string()),
        }
    }
    if lists.iter().all(Vec::is_empty) {
        return Err(last_err.unwrap_or_default());
    }
    let mut seen: HashSet<String> = seeds.iter().map(|id| format!("{ID_PREFIX}{id}")).collect();
    let mut out = Vec::new();
    let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
    for k in 0..longest {
        for l in &lists {
            if let Some(song) = l.get(k)
                && seen.insert(song.id.clone())
            {
                out.push(song.clone());
            }
        }
    }
    out.truncate(FOR_YOU_LIMIT);
    Ok(out)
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

/// A saved file far too small for a song of `duration_secs`: a download cut
/// short, or the 30-second preview an older version saved as the song.
fn looks_cut(path: &Path, duration_secs: Option<f64>) -> bool {
    let Some(d) = duration_secs.filter(|d| *d >= 60.0) else { return false };
    std::fs::metadata(path).is_ok_and(|m| (m.len() as f64) < d * MIN_BYTES_PER_SEC)
}

/// The saved file of a track when it is whole; a cut one is removed. Using
/// it counts as a play for the clean-up (oldest *played* go first).
fn usable_cached(dir: &Path, id: u64, duration_secs: Option<f64>) -> Option<PathBuf> {
    let path = cached_in(dir, id)?;
    if looks_cut(&path, duration_secs) {
        tracing::info!(track_id = id, "dropping a cut-off SoundCloud download");
        let _ = std::fs::remove_file(&path);
        return None;
    }
    if let Ok(f) = std::fs::File::options().write(true).open(&path) {
        let _ = f.set_modified(SystemTime::now());
    }
    Some(path)
}

/// The downloaded file of a SoundCloud song, when there is one (and it is
/// the whole song).
pub fn cached_file(song: &Song) -> Option<PathBuf> {
    let id = parse_song_id(&song.id)?;
    if known_preview(id).is_some() {
        return None;
    }
    cached_in(&cache_root(), id).filter(|p| !looks_cut(p, song.duration_secs))
}

/// Drop the downloads played longest ago until the folder fits in `max`
/// bytes. `keep` stays, and so does anything saved or played in the last
/// [`IN_USE`]: it may be loading or playing right now (two long mixes can be
/// bigger than the whole cache).
fn prune(dir: &Path, max: u64, keep: &Path) {
    prune_at(dir, max, keep, SystemTime::now());
}

fn prune_at(dir: &Path, max: u64, keep: &Path, now: SystemTime) {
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
    for (used, len, path) in files {
        if total <= max {
            break;
        }
        let in_use = now.duration_since(used).is_ok_and(|age| age < IN_USE) || used > now;
        if path != keep && !in_use && std::fs::remove_file(&path).is_ok() {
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
    /// SoundCloud only streams a short preview of this track: play its
    /// [`youtube_twin`], else the preview ([`prepare_preview`]).
    Preview(PreviewOf),
}

/// A track SoundCloud only gives a preview of.
#[derive(Debug, Clone)]
pub struct PreviewOf {
    pub track_id: u64,
    pub title: String,
    /// The release's artist when the label says, else the uploader.
    pub artist: String,
    /// Length of the whole song.
    pub full_secs: Option<f64>,
    /// Length of the preview.
    pub preview_secs: Option<f64>,
}

impl PreviewOf {
    fn of(t: &Track) -> PreviewOf {
        let label_artist = t.publisher_metadata.as_ref().and_then(|p| p.artist.clone()).filter(|a| !a.trim().is_empty());
        PreviewOf {
            track_id: t.id,
            title: t.display_title().to_owned(),
            artist: label_artist.unwrap_or_else(|| t.artist_name().to_owned()),
            full_secs: t.duration_ms().map(|ms| ms as f64 / 1000.0),
            preview_secs: t.playable_ms().map(|ms| ms as f64 / 1000.0),
        }
    }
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
/// as is), downloading it whole first only when that fails. A track
/// SoundCloud only previews comes back as [`Playable::Preview`] (nothing is
/// fetched for it). `duration_secs`: the song's length, to tell a whole
/// saved file from a cut one.
pub async fn prepare(track_id: u64, duration_secs: Option<f64>) -> Result<Playable, String> {
    let dir = cache_root();
    let label_cached = || "SoundCloud".to_owned();
    let known_preview = || known_preview(track_id);
    if let Some(p) = known_preview() {
        return Ok(Playable::Preview(p));
    }
    if let Some(path) = usable_cached(&dir, track_id, duration_secs) {
        return Ok(Playable::File { path, label: label_cached() });
    }
    let gate = INFLIGHT.lock().map_err(|_| "busy".to_owned())?.entry(track_id).or_default().clone();
    let _held = gate.lock().await;
    let result = async {
        // a download / look-up that finished while we waited
        if let Some(p) = known_preview() {
            return Ok(Playable::Preview(p));
        }
        if let Some(path) = usable_cached(&dir, track_id, duration_secs) {
            return Ok(Playable::File { path, label: label_cached() });
        }
        let key = track_id.to_string();
        // still streaming from an earlier play / the prefetch
        if let Some(url) = file_server().await.ok().and_then(|s| s.url_if_open(&key)) {
            return Ok(Playable::Stream { url, label: label_cached() });
        }
        let c = client()?;
        let track = c.get_track(track_id).await.map_err(err_text)?;
        if track.is_preview() {
            let p = PreviewOf::of(&track);
            tracing::info!(track_id, title = %p.title, "SoundCloud only has a preview of this track");
            if let Ok(mut m) = PREVIEWS.lock() {
                m.insert(track_id, p.clone());
            }
            return Ok(Playable::Preview(p));
        }
        let stream = scl_stream::resolve_stream_for_track(c, &track).await.map_err(err_text)?;
        stream_or_download(c, &key, stream, &dir, CACHE_MAX_BYTES).await
    }
    .await;
    if let Ok(mut m) = INFLIGHT.lock() {
        m.remove(&track_id);
    }
    result
}

/// Play a resolved stream: progressive as is; HLS through [`file_server`]
/// under `key` while it is saved to `dir/<key>.<ext>` (the folder is then
/// kept under `max_bytes`), or downloaded whole first when that fails.
async fn stream_or_download(c: &SoundCloudClient, key: &str, stream: scl_stream::ResolvedStream, dir: &Path, max_bytes: u64) -> Result<Playable, String> {
    let track_id = stream.track_id;
    let label = quality_label(stream.bitrate_kbps);
    if stream.protocol == StreamProtocol::Progressive {
        return Ok(Playable::Stream { url: stream.url, label });
    }
    let started = std::time::Instant::now();
    // Play while it downloads: long mixes would otherwise wait for the whole file.
    match file_server().await {
        Ok(server) => match server.open(c.http(), key, &stream.url, dir).await {
            Ok(opened) => {
                tracing::info!(track_id, bytes = opened.total_bytes, ms = started.elapsed().as_millis() as u64, "SoundCloud track streaming");
                let d = dir.to_path_buf();
                tokio::spawn(async move {
                    match opened.saved.await {
                        Ok(Ok(path)) => {
                            tracing::info!(track_id, ms = started.elapsed().as_millis() as u64, "SoundCloud track downloaded");
                            tokio::task::spawn_blocking(move || prune(&d, max_bytes, &path));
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
    download_whole(c, key, &stream.url, dir, label, max_bytes).await
}

/// Download an HLS track whole into `dir`, then play the file.
async fn download_whole(c: &SoundCloudClient, key: &str, url: &str, dir: &Path, label: String, max_bytes: u64) -> Result<Playable, String> {
    let started = std::time::Instant::now();
    let audio = scl_stream::download_hls(c.http(), url).await.map_err(err_text)?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{key}.{}", audio.container.extension()));
    let part = dir.join(format!("{key}.part"));
    std::fs::write(&part, &audio.bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
    tracing::info!(key, bytes = audio.bytes.len(), ms = started.elapsed().as_millis() as u64, "SoundCloud track downloaded");
    let (d, keep) = (dir.to_path_buf(), path.clone());
    tokio::task::spawn_blocking(move || prune(&d, max_bytes, &keep));
    Ok(Playable::File { path, label })
}

/// A second way to play a SoundCloud track whose stream failed. First
/// (`fresh` false): the file the background download saved, else a new
/// stream from newly signed URLs (the old ones may have run out). Then
/// (`fresh`): the saved file is dropped (it may be what failed) and the
/// track is downloaded whole first, SoundCloud's progressive MP3 preferred
/// when it still has one.
pub async fn prepare_fallback(track_id: u64, duration_secs: Option<f64>, fresh: bool) -> Result<Playable, String> {
    let dir = cache_root();
    let key = track_id.to_string();
    if fresh {
        for ext in CACHE_EXTS {
            let _ = std::fs::remove_file(dir.join(format!("{track_id}.{ext}")));
        }
    } else if let Some(path) = usable_cached(&dir, track_id, duration_secs) {
        return Ok(Playable::File { path, label: "SoundCloud".to_owned() });
    }
    // whatever the server still holds for this track is what failed
    if let Ok(server) = file_server().await {
        server.close(&key);
    }
    let c = client()?;
    let pref = if fresh { scl_stream::StreamPreference::Progressive } else { scl_stream::StreamPreference::Auto };
    let (_, stream) = scl_stream::resolve_stream_preferred(c, track_id, pref).await.map_err(err_text)?;
    if !fresh {
        return stream_or_download(c, &key, stream, &dir, CACHE_MAX_BYTES).await;
    }
    let label = quality_label(stream.bitrate_kbps);
    if stream.protocol == StreamProtocol::Progressive {
        return Ok(Playable::Stream { url: stream.url, label });
    }
    download_whole(c, &key, &stream.url, &dir, label, CACHE_MAX_BYTES).await
}

/// The preview SoundCloud offers of a preview-only track (kept apart from
/// the whole songs, so it is never taken for one).
pub async fn prepare_preview(track_id: u64) -> Result<Playable, String> {
    let dir = cache_root().join("preview");
    let key = format!("p{track_id}");
    let label = || "SoundCloud · preview".to_owned();
    let relabel = |p: Playable| match p {
        Playable::File { path, .. } => Playable::File { path, label: label() },
        Playable::Stream { url, .. } => Playable::Stream { url, label: label() },
        p => p,
    };
    if let Some(path) = CACHE_EXTS.iter().map(|ext| dir.join(format!("{key}.{ext}"))).find(|p| p.is_file()) {
        return Ok(Playable::File { path, label: label() });
    }
    if let Some(url) = file_server().await.ok().and_then(|s| s.url_if_open(&key)) {
        return Ok(Playable::Stream { url, label: label() });
    }
    let c = client()?;
    let (_, stream) = scl_stream::resolve_stream(c, track_id).await.map_err(err_text)?;
    stream_or_download(c, &key, stream, &dir, PREVIEW_MAX_BYTES).await.map(relabel)
}

/// The same recording on YouTube Music for a track SoundCloud only
/// previews: the best search result of the same length (within a few
/// seconds) whose title and artist fit. Remembered for the session.
pub async fn youtube_twin(svc: &Services, p: &PreviewOf) -> Option<Song> {
    if let Some(known) = TWINS.lock().ok().and_then(|m| m.get(&p.track_id).cloned()) {
        return known;
    }
    let ytm = match svc.ytm().await {
        Ok(c) => c,
        Err(e) => {
            tracing::debug!("YouTube twin: {e}");
            return None; // offline now: ask again next time
        }
    };
    let found = match find_twin(&ytm, p).await {
        Ok(f) => f,
        Err(e) => {
            tracing::debug!("YouTube twin search: {e}");
            return None;
        }
    };
    match &found {
        Some(s) => tracing::info!(track_id = p.track_id, title = %p.title, twin = %s.title, video_id = ?s.video_id, "full song found on YouTube"),
        None => tracing::info!(track_id = p.track_id, title = %p.title, "no YouTube match; only the preview can play"),
    }
    if let Ok(mut m) = TWINS.lock() {
        m.insert(p.track_id, found.clone());
    }
    found
}

/// Search YouTube Music for the recording behind a preview-only track.
async fn find_twin(ytm: &mochy_innertube::YtmClient, p: &PreviewOf) -> Result<Option<Song>, String> {
    let variants = twin_queries(p);
    let mut asked = HashSet::new();
    for track in &variants {
        let query = mochy_importer::matcher::search_query(track);
        if !asked.insert(query.clone()) {
            continue;
        }
        let songs = ytm.search_songs(&query, mochy_innertube::search_filters::SONG).await.map_err(|e| e.to_string())?;
        if let Some(s) = pick_twin(&variants, songs) {
            return Ok(Some(s));
        }
    }
    Ok(None)
}

/// How the track may be named on YouTube: as it is, and (for "Artist -
/// Title" uploads) each side of the dash as the title.
fn twin_queries(p: &PreviewOf) -> Vec<mochy_importer::ImportedTrack> {
    let make = |title: &str| mochy_importer::ImportedTrack {
        duration_ms: p.full_secs.map(|s| (s * 1000.0) as i64),
        ..mochy_importer::ImportedTrack::new(title.trim(), p.artist.clone(), None)
    };
    let mut v = vec![make(&p.title)];
    if let Some((a, b)) = p.title.split_once(" - ") {
        for part in [b, a] {
            if part.trim().chars().count() >= 2 {
                v.push(make(part));
            }
        }
    }
    v
}

/// The search result that is the same recording as one of `variants`: of
/// the same length, with the best title/artist score at or above [`TWIN_ACCEPT`].
fn pick_twin(variants: &[mochy_importer::ImportedTrack], songs: Vec<Song>) -> Option<Song> {
    use mochy_importer::matcher::{CLOSE_SECONDS, CandidateInfo, score};
    let want = variants.first()?.duration_ms.filter(|d| *d > 0)? as f64 / 1000.0;
    let mut best: Option<(f64, Song)> = None;
    for s in songs {
        if s.video_id.is_none() || !s.duration_secs.is_some_and(|d| (d - want).abs() <= CLOSE_SECONDS) {
            continue;
        }
        let info = CandidateInfo::from_song(&s);
        let sc = variants.iter().map(|t| score(t, &info)).fold(0.0, f64::max);
        if sc >= TWIN_ACCEPT && best.as_ref().is_none_or(|b| sc > b.0) {
            best = Some((sc, s));
        }
    }
    best.map(|b| b.1)
}

/// Start fetching the next SoundCloud song so it starts (and crossfades) at
/// once; for a preview-only track its YouTube twin is looked up instead.
pub fn prefetch(svc: &Services, track_id: u64, duration_secs: Option<f64>) {
    let svc = svc.clone();
    svc.rt.clone().spawn(async move {
        match prepare(track_id, duration_secs).await {
            Ok(Playable::Preview(p)) => {
                youtube_twin(&svc, &p).await;
            }
            Ok(_) => {}
            Err(e) => tracing::debug!(track_id, "SoundCloud prefetch failed: {e}"),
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
    /// Show more / less of a playlist's description.
    ToggleSetDescription(String),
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

/// The home page rows from SoundCloud: its Discover selections and the
/// Vietnamese shelves (either may be missing when its request failed).
pub struct Home {
    pub selections: Vec<Selection>,
    pub shelves: Vec<Shelf>,
}

/// A playlist page (user playlist or SoundCloud system playlist).
pub struct SetView {
    pub page: SetPage,
    pub songs: Arc<Vec<Song>>,
    pub expanded: bool,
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
    Home(Result<Home, String>),
    /// SoundCloud songs from the play history, newest first.
    Recent(Arc<Vec<Song>>),
    /// "More of what you like" for these seed tracks.
    ForYou { seeds: Vec<u64>, result: Result<Vec<Song>, String> },
    Set { key: String, result: Result<SetPage, String> },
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
    pub home: Option<Slot<Home>>,
    /// "Recently played": SoundCloud songs from the play history.
    pub recent: Arc<Vec<Song>>,
    /// "More of what you like" and the seed tracks it was made from.
    pub for_you: Option<(Vec<u64>, Slot<Arc<Vec<Song>>>)>,
    /// Playlist pages (set key → page).
    pub sets: HashMap<String, Slot<SetView>>,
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
        match route {
            Route::SoundCloudUser(id) => {
                if !self.users.contains_key(id) {
                    self.load_user(*id, svc);
                }
                return;
            }
            Route::SoundCloudSet(key) => {
                if !self.sets.contains_key(key) {
                    self.load_set(key.clone(), svc);
                }
                return;
            }
            _ => {}
        }
        if self.top_at.is_none_or(|t| t.elapsed() >= TOP_REFRESH) {
            self.top_at = Some(Instant::now());
            let rx = svc.db.query(|db| (db.most_played_with_prefix(ID_PREFIX, TOP_LIMIT), db.recent_with_prefix(ID_PREFIX, RECENT_LIMIT)));
            let bus = svc.bus.clone();
            svc.rt.spawn(async move {
                if let Ok((top, recent)) = rx.await {
                    match recent {
                        Ok(v) => bus.send(AppMsg::SoundCloud(SclMsg::Recent(Arc::new(v)))),
                        Err(e) => tracing::warn!("SoundCloud recently played: {e}"),
                    }
                    match top {
                        Ok(v) => bus.send(AppMsg::SoundCloud(SclMsg::Top(Arc::new(v)))),
                        Err(e) => tracing::warn!("SoundCloud most played: {e}"),
                    }
                }
            });
        }
        match self.search.clone() {
            None if self.home.is_none() => {
                self.home = Some(Slot::Loading);
                let bus = svc.bus.clone();
                svc.rt.spawn(async move {
                    let result = match client() {
                        Ok(c) => {
                            let (selections, feed) = tokio::join!(scl_stream::mixed_selections(c), scl_stream::fetch_home(c));
                            match (selections, feed) {
                                (Err(e), Err(_)) => Err(err_text(e)),
                                (selections, feed) => Ok(Home {
                                    selections: selections.unwrap_or_default(),
                                    shelves: feed.map(shelves_of).unwrap_or_default(),
                                }),
                            }
                        }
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

    fn load_set(&mut self, key: String, svc: &Services) {
        self.sets.insert(key.clone(), Slot::Loading);
        let bus = svc.bus.clone();
        svc.rt.spawn(async move {
            let result = match client() {
                Ok(c) => scl_stream::fetch_set(c, &key).await.map_err(err_text),
                Err(e) => Err(e),
            };
            bus.send(AppMsg::SoundCloud(SclMsg::Set { key, result }));
        });
    }

    /// (Re)make "More of what you like" when its seeds changed: the latest
    /// and the most played SoundCloud tracks.
    fn refresh_for_you(&mut self, svc: &Services) {
        let mut seeds: Vec<u64> = Vec::new();
        let (recent, top) = (self.recent.iter().take(FOR_YOU_SEEDS / 2), self.top.iter());
        for s in recent.chain(top) {
            if let Some(id) = parse_song_id(&s.id)
                && !seeds.contains(&id)
            {
                seeds.push(id);
            }
            if seeds.len() >= FOR_YOU_SEEDS {
                break;
            }
        }
        if seeds.is_empty() || self.for_you.as_ref().is_some_and(|(old, slot)| *old == seeds && !matches!(slot, Slot::Failed(_))) {
            return;
        }
        // keep showing the old row while the new one loads
        let shown = match self.for_you.take() {
            Some((_, Slot::Ready(v))) => Slot::Ready(v),
            _ => Slot::Loading,
        };
        self.for_you = Some((seeds.clone(), shown));
        let bus = svc.bus.clone();
        svc.rt.spawn(async move {
            let result = for_you(seeds.clone()).await;
            bus.send(AppMsg::SoundCloud(SclMsg::ForYou { seeds, result }));
        });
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
            SclAction::ToggleSetDescription(key) => {
                if let Some(Slot::Ready(v)) = self.sets.get_mut(&key) {
                    v.expanded = !v.expanded;
                }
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
                (Route::SoundCloudSet(key), _) => {
                    self.sets.remove(key);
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
                // (sent after Recent: both are in)
                self.refresh_for_you(svc);
            }
            SclMsg::Recent(v) => {
                self.relink(v.iter(), svc);
                let artist = |s: &Song| s.artists.first().and_then(|a| a.id.clone());
                if v.iter().map(|s| (&s.id, artist(s))).ne(self.recent.iter().map(|s| (&s.id, artist(s)))) {
                    self.recent = v;
                }
            }
            SclMsg::ForYou { seeds, result } => {
                if self.for_you.as_ref().is_some_and(|(cur, _)| *cur == seeds) {
                    let slot = match result {
                        Ok(v) => Slot::Ready(Arc::new(v)),
                        Err(e) => {
                            tracing::debug!("SoundCloud for you: {e}");
                            Slot::Failed(e)
                        }
                    };
                    self.for_you = Some((seeds, slot));
                }
            }
            SclMsg::Set { key, result } => {
                let slot = match result {
                    Ok(page) => {
                        let songs = songs_of(&page.tracks);
                        Slot::Ready(SetView { page, songs, expanded: false })
                    }
                    Err(e) => Slot::Failed(e),
                };
                self.sets.insert(key, slot);
            }
            SclMsg::Home(r) => {
                self.home = Some(match r {
                    Ok(v) if v.selections.is_empty() && v.shelves.is_empty() => Slot::Failed(crate::ui::i18n::tr("SoundCloud sent nothing back. Try again in a moment.").to_owned()),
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
            preview: false,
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
    fn a_cut_download_is_not_the_song() {
        let dir = std::env::temp_dir().join(format!("mochy-scl-cut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // a 30-second preview (480 KB) saved as a 230-second song
        std::fs::write(dir.join("7.mp3"), vec![0u8; 480_000]).unwrap();
        assert!(looks_cut(&dir.join("7.mp3"), Some(230.0)));
        assert_eq!(usable_cached(&dir, 7, Some(230.0)), None);
        assert!(!dir.join("7.mp3").exists(), "it is removed, so the song is fetched again");
        // the whole song (64 kbps and up), a short clip, an unknown length: kept
        std::fs::write(dir.join("8.m4a"), vec![0u8; 2_000_000]).unwrap();
        assert_eq!(usable_cached(&dir, 8, Some(230.0)), Some(dir.join("8.m4a")));
        std::fs::write(dir.join("9.m4a"), vec![0u8; 100_000]).unwrap();
        assert_eq!(usable_cached(&dir, 9, Some(25.0)), Some(dir.join("9.m4a")));
        assert_eq!(usable_cached(&dir, 9, None), Some(dir.join("9.m4a")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_youtube_twin_is_the_same_recording() {
        let yt = |id: &str, title: &str, artist: &str, secs: f64| Song {
            artists: vec![ArtistRef { id: None, name: artist.into() }],
            duration_secs: Some(secs),
            ..Song::remote(id, title)
        };
        let p = PreviewOf { track_id: 1, title: "Huỳnh Phong - Lương Duyên Dở Dang (HeineKen x HHD Remix)".into(), artist: "Huỳnh Phong".into(), full_secs: Some(230.0), preview_secs: Some(30.0) };
        let v = twin_queries(&p);
        assert_eq!(v.len(), 3, "the title as it is, and each side of the dash");
        let results = vec![
            yt("aaaaaaaaaaa", "Lương Duyên Dở Dang", "Huỳnh Phong", 301.0),
            yt("bbbbbbbbbbb", "Lương Duyên Dở Dang (HeineKen x HHD Remix)", "Huỳnh Phong", 231.0),
            yt("ccccccccccc", "Something Else", "Nobody", 230.0),
        ];
        assert_eq!(pick_twin(&v, results).and_then(|s| s.video_id).as_deref(), Some("bbbbbbbbbbb"));
        // nothing of the same length: no twin (the preview plays)
        let other = vec![yt("aaaaaaaaaaa", "Lương Duyên Dở Dang", "Huỳnh Phong", 301.0)];
        assert!(pick_twin(&v, other).is_none());
        // the same length but another song: no twin
        assert!(pick_twin(&v, vec![yt("ccccccccccc", "Something Else", "Nobody", 230.0)]).is_none());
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
        let later = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_020 + 60);
        prune_at(&dir, 150, &dir.join("1.m4a"), later);
        assert!(dir.join("1.m4a").exists() && dir.join("2.m4a").exists() && dir.join("3.m4a").exists(), "nothing saved or played just now goes");
        prune(&dir, 150, &dir.join("1.m4a"));
        assert!(dir.join("1.m4a").exists(), "the file just played stays");
        assert!(!dir.join("2.m4a").exists());
        assert!(!dir.join("3.m4a").exists());
        assert_eq!(cached_in(&dir, 1), Some(dir.join("1.m4a")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Live (not run by default): how many preview-only tracks of a few
    /// searches get their full song from YouTube.
    /// `cargo test -p mochy-app live_twins -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_twins() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let c = client().unwrap();
            let ytm = mochy_innertube::YtmClient::new().await.unwrap();
            let (mut previews, mut matched) = (0, 0);
            for q in ["taylor swift", "lương duyên dở dang", "the weeknd", "đen vâu", "hoàng thùy linh"] {
                for t in c.search_tracks(q, 30).await.unwrap().iter().filter(|t| t.is_preview()).take(6) {
                    previews += 1;
                    let p = PreviewOf::of(t);
                    let twin = find_twin(&ytm, &p).await.unwrap();
                    matched += usize::from(twin.is_some());
                    let shown = twin.map(|s| format!("{} — {} ({:?} s, {:?})", s.title, s.artist_name(), s.duration_secs, s.video_id));
                    println!("{} — {} ({:?} s)
    -> {shown:?}", p.title, p.artist, p.full_secs);
                }
            }
            println!("{matched} of {previews} preview-only tracks have a YouTube twin");
            assert!(previews > 0 && matched * 2 >= previews);
        });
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
            let p = prepare(t.id, None).await.unwrap();
            println!("{} -> {p:?}", t.display_title());
            let src = match p {
                Playable::File { path, .. } => mochy_audio::TrackSource::Local { path },
                Playable::Stream { url, .. } => mochy_audio::TrackSource::Remote { url, headers: vec![] },
                Playable::Preview(_) => return,
            };
            // (the HTTP source is blocking: not on a runtime thread)
            let mut s = tokio::task::spawn_blocking(move || mochy_audio::DecodeSession::open(&src, Default::default())).await.unwrap().unwrap();
            let mut out = Vec::new();
            assert!(s.decode_next(&mut out).unwrap());
            assert!(!out.is_empty());
        });
    }
}
