//! Player controller (spec §4.1): owns the queue, resolves streams, drives
//! the audio engine, auto-skips on errors, prefetches the next URL, extends
//! the queue with radio results, records plays and persists the queue.
//!
//! All network / disk work is spawned; results come back as [`AppMsg`]s that
//! the app feeds into [`PlayerController::on_prepared`] etc.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use mochy_audio::{Command, EngineHandle, Event, TrackInfo, TrackSource};
use mochy_core::models::{QueueItem, Song};
use mochy_core::settings::{AppSettings, AudioLab, AudioQuality, RepeatMode};
use mochy_innertube::StreamResult;

use crate::queue::Queue;
use crate::services::{AppMsg, Services};

mod transitions;
pub use transitions::{TransitionSnapshot, apply_transition_settings, smoke_transition_settings};
// Mix It / crossmix without tempo change
pub use transitions::stretch_refused;

/// "Previous" restarts the track when the position is past this (spec §4.1).
pub const PREV_RESTART_SECS: f64 = 3.0;
const PREFETCH_AFTER_SECS: f64 = 5.0;
const PREFETCH_TTL: Duration = Duration::from_secs(30 * 60);
const QUEUE_SAVE_DEBOUNCE: Duration = Duration::from_millis(1500);
const MIN_RECORD_SECS: f64 = 5.0;
/// Leaving a track (next, previous, another song…) before this — or before
/// half of a short track — records a skip (taste profile).
const SKIP_MAX_SECS: f64 = 30.0;
/// Recompute the taste profile after this many recorded plays / skips.
const TASTE_REFRESH_EVERY: u32 = 5;
/// Consecutive failed tracks before auto-skip gives up. Kept small: when
/// YouTube is refusing streams every skip costs a full client walk (~8
/// requests) and makes the bot-check worse.
const MAX_FAIL_STREAK: usize = 3;

/// Source switches tried for one track before it counts as unplayable.
const MAX_RECOVERY: u8 = 3;
/// Playing this long after a switch makes later failures switch again.
const RECOVERY_RESET_SECS: f64 = 30.0;
/// A backup source is resolved once the track has played this long.
const BACKUP_AFTER_SECS: f64 = 3.0;

/// Switching the current track to other sources after failures.
#[derive(Default)]
struct Recovery {
    uid: u64,
    attempts: u8,
    /// Where the next source starts (the furthest point heard).
    resume_at: f64,
}

/// A track ready for `Command::Load`.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub source: TrackSource,
    pub info: TrackInfo,
    /// YTM `loudnessDb` (for normalization).
    pub loudness_db: Option<f32>,
    /// Human-readable format label (badge).
    pub format: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlayState {
    Idle,
    Loading,
    Playing,
    Paused,
    /// Reached the end of the queue.
    Ended,
    Error(String),
}

/// Settings subset the controller needs (refreshed by the app).
#[derive(Debug, Clone, Default)]
pub struct CtlCfg {
    pub quality: AudioQuality,
    pub normalization: bool,
    pub auto_skip: bool,
    pub replay_gain: bool,
    pub replay_gain_preamp: f32,
    pub persistent_queue: bool,
    /// Gapless albums, sleep-timer fade (see `controller/transitions.rs`).
    pub transitions: mochy_core::settings::TransitionSettings,
    /// Order radio results by the taste profile.
    pub taste_rerank: bool,
    /// Local playlists left out of the taste profile (for its refreshes).
    pub taste_excluded: Vec<String>,
    /// Autoplay off: a playlist / album / list stops at its end instead of
    /// going on with radio (a song's own radio always continues).
    pub stop_after_lists: bool,
}

impl CtlCfg {
    pub fn from_settings(s: &AppSettings) -> Self {
        Self {
            quality: s.playback.audio_quality,
            normalization: s.playback.audio_normalization,
            auto_skip: s.playback.auto_skip_next_on_error,
            replay_gain: s.audio_lab.normalize_replay_gain,
            replay_gain_preamp: s.audio_lab.normalize_preamp_db,
            persistent_queue: s.misc.persistent_queue,
            transitions: s.transitions.clone(),
            taste_rerank: s.taste.rerank_radio,
            taste_excluded: s.taste.excluded_playlists.clone(),
            stop_after_lists: !s.playback.autoplay,
        }
    }
}

pub struct PlayerController {
    svc: Option<Services>,
    engine: Option<EngineHandle>,
    pub queue: Queue,
    pub state: PlayState,
    pub pos: f64,
    pub duration: Option<f64>,
    pub volume: f32,
    /// Codec badge for the current track.
    pub format: Option<String>,
    pub cfg: CtlCfg,
    generation: u64,
    /// uid of the entry whose Load was sent to the engine.
    loaded_uid: Option<u64>,
    /// True while a Load command is in flight (engine has not answered yet).
    awaiting_engine: bool,
    want_play: bool,
    prefetch: HashMap<String, (StreamResult, Instant)>,
    prefetch_requested: HashSet<String>,
    radio_inflight: bool,
    /// Seeds asked for since the queue was last replaced. A radio answer
    /// whose seed is no longer here is stale (the user started something
    /// else meanwhile) and is dropped.
    radio_seeds: HashSet<String>,
    /// Radio wanted while another request was in flight; sent afterwards.
    radio_pending: Option<(String, bool)>,
    listened: f64,
    last_pos: f64,
    /// The song the engine is playing (`loaded_uid`'s), for the history: the
    /// queue already points elsewhere when a skip / jump records the play.
    loaded_song: Option<Song>,
    /// The user is leaving the loaded track (next / previous / jump / play
    /// something else): an early exit records a skip. Consumed by the flush.
    leaving: bool,
    /// Plays / skips recorded since the last taste refresh.
    taste_records: u32,
    /// The queue is a song's radio someone asked for (Play on a single song,
    /// Start radio): it keeps finding more with autoplay off (Android
    /// `radioByChoice`, cc63155d). Cleared when a list replaces the queue.
    song_radio: bool,
    fail_streak: usize,
    /// Keeping the current track going on another source after a failure.
    recovery: Option<Recovery>,
    /// A second source made ready for the playing track: (uid, source).
    backup: Option<(u64, Prepared)>,
    /// The track whose second source was asked for.
    backup_requested: Option<u64>,
    queue_dirty: Option<Instant>,
    /// Current loudness gain applied (for display / debugging).
    pub applied_gain_db: Option<f32>,
    /// Preloaded next track, sleep timer, per-song tuning.
    pub tx: transitions::TransitionState,
}

pub fn song_from_queue_item(q: &QueueItem) -> Song {
    let mut s = Song::remote(q.video_id.clone(), q.title.clone());
    // a YouTube audio song is saved by its `ytl:` id
    if let Some(vid) = crate::listen::parse_song_id(&q.video_id) {
        s.video_id = Some(vid.to_string());
    }
    s.artists = q.artists.clone();
    s.duration_secs = q.duration_secs;
    s.thumbnail_url = q.thumbnail_url.clone();
    s
}

pub fn queue_item_from_song(s: &Song) -> QueueItem {
    QueueItem {
        // Local songs are stored by their library id and re-hydrated from the
        // DB; YouTube audio songs by their `ytl:` id (it picks their radio).
        video_id: if crate::listen::is_listen(s) { s.id.clone() } else { s.video_id.clone().unwrap_or_else(|| s.id.clone()) },
        playlist_id: None,
        set_video_id: None,
        title: s.title.clone(),
        artists: s.artists.clone(),
        duration_secs: s.duration_secs,
        thumbnail_url: s.thumbnail_url.clone(),
    }
}

pub fn format_label(st: &StreamResult) -> String {
    let codec = match st.format {
        mochy_innertube::AudioFormat::AacM4a => "AAC",
        mochy_innertube::AudioFormat::OpusWebm => "OPUS",
        mochy_innertube::AudioFormat::Mp3 => "MP3",
        mochy_innertube::AudioFormat::Flac => "FLAC",
        mochy_innertube::AudioFormat::Unknown => "?",
    };
    match st.bitrate_kbps {
        Some(b) => format!("{codec} {b} kbps"),
        None => codec.to_string(),
    }
}

impl PlayerController {
    pub fn new(svc: Option<Services>, engine: Option<EngineHandle>, cfg: CtlCfg) -> Self {
        Self {
            svc,
            engine,
            queue: Queue::new(),
            state: PlayState::Idle,
            pos: 0.0,
            duration: None,
            volume: 1.0,
            format: None,
            cfg,
            generation: 0,
            loaded_uid: None,
            awaiting_engine: false,
            want_play: false,
            prefetch: HashMap::new(),
            prefetch_requested: HashSet::new(),
            radio_inflight: false,
            radio_seeds: HashSet::new(),
            radio_pending: None,
            song_radio: false,
            listened: 0.0,
            last_pos: 0.0,
            loaded_song: None,
            leaving: false,
            taste_records: 0,
            fail_streak: 0,
            recovery: None,
            backup: None,
            backup_requested: None,
            queue_dirty: None,
            applied_gain_db: None,
            tx: Default::default(),
        }
    }

    pub fn engine(&self) -> Option<&EngineHandle> {
        self.engine.as_ref()
    }

    pub fn send(&self, cmd: Command) {
        if let Some(e) = &self.engine {
            e.send(cmd);
        }
    }

    pub fn current(&self) -> Option<&Song> {
        self.queue.current_song()
    }

    pub fn is_playing(&self) -> bool {
        self.state == PlayState::Playing || (self.state == PlayState::Loading && self.want_play)
    }

    fn mark_queue_dirty(&mut self) {
        self.queue_dirty = Some(Instant::now());
    }

    // ---------------------------------------------------------------------
    // Queue-level commands
    // ---------------------------------------------------------------------

    /// Replace the queue and start playing at `start`.
    pub fn play_songs(&mut self, songs: Vec<Song>, start: usize, shuffle: bool) {
        if songs.is_empty() {
            return;
        }
        self.radio_seeds.clear();
        self.radio_pending = None;
        self.song_radio = false;
        self.leaving = true;
        self.queue.set_shuffle(false);
        self.queue.set(songs, start);
        if shuffle {
            self.queue.set_shuffle(true);
        }
        self.mark_queue_dirty();
        self.start_current(true);
    }

    /// Play a single song and fill the queue with its radio ("watch next").
    pub fn play_with_radio(&mut self, song: Song) {
        let seed = radio_seed(&song);
        self.play_songs(vec![song], 0, false);
        if let Some(seed) = seed {
            self.song_radio = true;
            self.request_radio(seed, false);
        }
    }

    pub fn play_next(&mut self, song: Song) {
        let was_empty = self.queue.is_empty();
        self.queue.insert_next(song);
        self.mark_queue_dirty();
        if was_empty {
            self.start_current(true);
        }
    }

    pub fn add_to_queue(&mut self, songs: Vec<Song>) {
        let was_empty = self.queue.is_empty();
        self.queue.append(songs);
        self.mark_queue_dirty();
        if was_empty {
            self.start_current(true);
        }
    }

    pub fn play_index(&mut self, idx: usize) {
        if self.queue.jump_to(idx) {
            self.leaving = true;
            self.mark_queue_dirty();
            self.start_current(true);
        }
    }

    pub fn remove(&mut self, idx: usize) {
        let removed_current = self.queue.remove(idx);
        self.mark_queue_dirty();
        if removed_current {
            if self.queue.is_empty() {
                self.stop();
            } else {
                let play = self.is_playing();
                self.leaving = true;
                self.start_current(play);
            }
        }
    }

    pub fn move_entry(&mut self, from: usize, to: usize) {
        self.queue.move_entry(from, to);
        self.mark_queue_dirty();
    }

    pub fn clear_queue(&mut self) {
        self.queue.clear();
        self.mark_queue_dirty();
        self.stop();
    }

    pub fn set_shuffle(&mut self, on: bool) {
        self.queue.set_shuffle(on);
        self.prefetch_requested.clear();
        // Never persist an empty queue as a side effect (e.g. at startup,
        // before the saved queue has been restored).
        if !self.queue.is_empty() {
            self.mark_queue_dirty();
        }
    }

    pub fn set_repeat(&mut self, mode: RepeatMode) {
        self.queue.repeat = mode;
    }

    pub fn cycle_repeat(&mut self) -> RepeatMode {
        self.queue.cycle_repeat()
    }

    // ---------------------------------------------------------------------
    // Transport
    // ---------------------------------------------------------------------

    pub fn toggle(&mut self) {
        match self.state {
            PlayState::Playing => {
                self.want_play = false;
                self.send(Command::Pause);
            }
            PlayState::Paused if self.loaded_uid.is_some() => {
                self.want_play = true;
                self.send(Command::Play);
            }
            PlayState::Loading => {
                self.want_play = !self.want_play;
                self.send(if self.want_play { Command::Play } else { Command::Pause });
            }
            _ => {
                // Idle (restored queue), ended or failed: (re)load the current track.
                if self.queue.current().is_some() {
                    if self.state == PlayState::Ended {
                        self.queue.jump_to(0);
                    }
                    self.start_current(true);
                }
            }
        }
    }

    pub fn play(&mut self) {
        if !self.is_playing() {
            self.toggle();
        }
    }

    pub fn pause(&mut self) {
        if self.is_playing() {
            self.toggle();
        }
    }

    pub fn stop(&mut self) {
        self.flush_play_record();
        self.generation += 1;
        self.send(Command::Stop);
        self.loaded_uid = None;
        self.awaiting_engine = false;
        self.want_play = false;
        self.state = PlayState::Idle;
        self.pos = 0.0;
    }

    pub fn next(&mut self) {
        if self.queue.advance(false).is_some() {
            self.leaving = true;
            self.mark_queue_dirty();
            self.start_current(true);
        } else if self.keeps_finding_more()
            && let Some(seed) = self.queue.current_song().and_then(radio_seed)
        {
            // End of queue: fetch radio and continue when it arrives.
            self.request_radio(seed, true);
        }
    }

    pub fn prev(&mut self) {
        if self.pos > PREV_RESTART_SECS {
            self.seek(0.0);
            return;
        }
        if self.queue.go_prev().is_some() {
            self.leaving = true;
            self.mark_queue_dirty();
            self.start_current(true);
        }
    }

    pub fn seek(&mut self, secs: f64) {
        let secs = match self.duration {
            Some(d) if d > 0.0 => secs.clamp(0.0, d),
            _ => secs.max(0.0),
        };
        self.pos = secs;
        self.last_pos = secs;
        if self.loaded_uid.is_some() {
            self.send(Command::SeekTo { secs });
        }
    }

    pub fn set_volume(&mut self, v: f32) {
        self.volume = v.clamp(0.0, 1.0);
        self.send(Command::SetVolume { linear: self.volume });
    }

    // ---------------------------------------------------------------------
    // Loading
    // ---------------------------------------------------------------------

    /// Load the queue's current entry (resolving the stream if needed).
    fn start_current(&mut self, autoplay: bool) {
        self.flush_play_record();
        if self.tx_has_preload() {
            self.send(Command::ClearNext);
        }
        self.generation += 1;
        self.format = None;
        self.pos = 0.0;
        self.last_pos = 0.0;
        self.want_play = autoplay;
        let Some(entry) = self.queue.current().cloned() else {
            self.state = PlayState::Idle;
            return;
        };
        self.duration = entry.song.duration_secs;
        self.state = PlayState::Loading;
        self.loaded_uid = None;
        let generation = self.generation;
        let uid = entry.uid;
        let song = entry.song;
        let Some(svc) = self.svc.clone() else { return };

        // Make sure the song row exists for history / likes / playlists.
        {
            let s = song.clone();
            svc.db.run(move |db| crate::db::ensure_song(db, &s));
        }

        // Downloaded (or stream-cached) songs play from disk instead of streaming.
        if let Some(path) = song.local_path.clone().or_else(|| crate::downloads::offline_file(&song)) {
            let duration = song.duration_secs;
            let rt = svc.rt.clone();
            rt.spawn(async move {
                let p = path.clone();
                let (gain, peak) = tokio::task::spawn_blocking(move || crate::local_scan::read_replay_gain(&p))
                    .await
                    .unwrap_or((None, None));
                let result = if path.exists() {
                    Ok(Prepared {
                        source: TrackSource::Local { path },
                        info: TrackInfo { duration_secs: duration, replay_gain_db: gain, replay_peak: peak, ..Default::default() },
                        loudness_db: None,
                        format: None,
                    })
                } else {
                    Err(format!("file not found: {}", path.display()))
                };
                svc.bus.send(AppMsg::Prepared { generation, uid, result });
            });
            return;
        }

        // A SoundCloud song: its saved file, its stream, or (preview-only tracks) the full song from YouTube.
        if let Some(track_id) = crate::soundcloud::parse_song_id(&song.id) {
            let quality = self.cfg.quality;
            svc.rt.clone().spawn(async move {
                let result = scl_source(&svc, track_id, &song, quality, 0, None).await;
                svc.bus.send(AppMsg::Prepared { generation, uid, result });
            });
            return;
        }

        // A song from a song-source module (Settings → Modules): ask it for the stream.
        if crate::modules::parse_song_id(&song.id).is_some() {
            let meta = mochy_core::models::TrackMeta::from(&song);
            let (id, duration) = (song.id.clone(), song.duration_secs);
            svc.rt.clone().spawn(async move {
                let result = crate::modules::resolve_stream(id, meta).await.map(|st| Prepared {
                    source: TrackSource::Remote {
                        url: st.url,
                        headers: if st.headers.is_empty() { vec![("User-Agent".into(), "Mochy".into())] } else { st.headers },
                    },
                    info: TrackInfo { duration_secs: duration, ..Default::default() },
                    loudness_db: None,
                    format: Some(st.quality_label),
                });
                svc.bus.send(AppMsg::Prepared { generation, uid, result });
            });
            return;
        }
        let Some(video_id) = song.video_id.clone() else {
            self.state = PlayState::Error("song has no source".into());
            return;
        };
        // Fresh prefetched URL?
        if let Some((st, at)) = self.prefetch.remove(&video_id)
            && at.elapsed() < PREFETCH_TTL
        {
            tracing::debug!(%video_id, "using prefetched stream");
            let p = prepared_from_stream(st, &song);
            self.on_prepared(generation, uid, Ok(p));
            return;
        }
        let quality = self.cfg.quality;
        let s2 = song.clone();
        // A song module is on (Settings → Modules): the first one that has the song plays it, YouTube the rest.
        if crate::modules::playback::active() {
            let rt = svc.rt.clone();
            rt.spawn(async move {
                let r = crate::modules::playback::resolve(svc.clone(), s2.clone(), quality).await;
                if let Err(e) = &r {
                    tracing::warn!("resolve_stream failed: {e}");
                }
                svc.bus.send(AppMsg::Prepared { generation, uid, result: r.map(|st| prepared_from_stream(st, &s2)) });
            });
            return;
        }
        svc.ytm_call(
            "resolve_stream",
            move |c| async move { c.resolve_stream(&video_id, quality).await },
            move |r| AppMsg::Prepared { generation, uid, result: r.map(|st| prepared_from_stream(st, &s2)) },
        );
    }

    /// Stream resolved (or failed) for generation `generation`.
    pub fn on_prepared(&mut self, generation: u64, uid: u64, result: Result<Prepared, String>) {
        if generation != self.generation || self.queue.current().map(|e| e.uid) != Some(uid) {
            return; // superseded
        }
        match result {
            Ok(p) => {
                // Normalization: YTM loudness or file ReplayGain (spec §4.6).
                let (gain_db, peak, preamp) = if let Some(l) = p.loudness_db.filter(|_| self.cfg.normalization) {
                    (Some(-l), None, 0.0)
                } else if self.cfg.replay_gain && p.info.replay_gain_db.is_some() {
                    (p.info.replay_gain_db, p.info.replay_peak, self.cfg.replay_gain_preamp)
                } else {
                    (None, None, 0.0)
                };
                self.applied_gain_db = gain_db;
                // ---- per-song loudness level (Android TrackLevel): a stream's loudness is evened out, not ReplayGain ----
                if p.loudness_db.is_some() && self.cfg.normalization {
                    self.send(Command::SetTrackLevel { gain_db });
                } else {
                    self.send(Command::SetReplayGain { gain_db, peak, preamp_db: preamp });
                }
                let mut info = p.info;
                if let Some(r) = self.recovery.as_ref().filter(|r| r.uid == uid && r.resume_at > 1.0) {
                    info.start_secs = r.resume_at;
                    self.pos = r.resume_at;
                    self.last_pos = r.resume_at;
                } else if let Some(at) = self.current().and_then(|s| crate::listen::store::resume_at(&s.id)) {
                    // a long YouTube audio video starts where it was left
                    tracing::info!(at, "resuming where the listener stopped");
                    info.start_secs = at;
                    self.pos = at;
                    self.last_pos = at;
                }
                if !self.cfg.replay_gain {
                    info.replay_gain_db = None;
                    info.replay_peak = None;
                }
                if info.duration_secs.is_some() {
                    self.duration = info.duration_secs;
                }
                self.format = p.format;
                self.loaded_uid = Some(uid);
                self.loaded_song = self.current().cloned();
                self.awaiting_engine = true;
                tracing::info!(title = %self.current().map(|s| s.title.as_str()).unwrap_or(""), "loading track");
                self.send(Command::Load { source: p.source, info, autoplay: self.want_play });
                self.send_song_tuning();
            }
            Err(e) => {
                tracing::warn!("track failed to resolve: {e}");
                // Asking YouTube again right away only deepens a bot check:
                // switching is for sources that broke while playing. A
                // SoundCloud song may try its saved file / a fresh download.
                let scl = self.current().is_some_and(|s| crate::soundcloud::parse_song_id(&s.id).is_some());
                self.on_track_failed(e, scl);
            }
        }
    }

    /// `can_switch`: another source may be tried first ([`Self::recover`]).
    fn on_track_failed(&mut self, err: String, can_switch: bool) {
        // a song module's stream that won't play: the same song again, from the next module or YouTube
        if let Some(vid) = self.current().and_then(|s| s.video_id.clone())
            && !self.current().is_some_and(Song::is_local)
            && crate::modules::playback::stream_failed(&vid)
        {
            tracing::warn!("module stream failed ({err}); falling back");
            self.prefetch.remove(&vid);
            self.prefetch_requested.remove(&vid);
            let autoplay = self.want_play;
            self.start_current(autoplay);
            return;
        }
        // another source for the same song, from where it stopped
        if can_switch && self.recover(&err) {
            return;
        }
        self.loaded_uid = None;
        self.awaiting_engine = false;
        self.state = PlayState::Error(err.clone());
        if let Some(svc) = &self.svc {
            let title = self.current().map(|s| s.title.clone()).unwrap_or_default();
            svc.bus.toast(format!("Can't play \"{title}\": {err}"));
        }
        if self.cfg.auto_skip && self.fail_streak < MAX_FAIL_STREAK.min(self.queue.len().saturating_sub(1)) {
            self.fail_streak += 1;
            if self.queue.advance(false).is_some() {
                self.mark_queue_dirty();
                self.start_current(true);
            }
        }
    }

    // ---------------------------------------------------------------------
    // Recovery: a second source when the first one fails
    // ---------------------------------------------------------------------

    /// Keep the current song going after its source failed: switch to the
    /// backup made ready while it played (instant), else resolve another
    /// source, and start it where the failed one stopped. `false` once
    /// [`MAX_RECOVERY`] switches have failed (or the song has no other source).
    fn recover(&mut self, err: &str) -> bool {
        let Some(entry) = self.queue.current().cloned() else { return false };
        let song = &entry.song;
        let scl = crate::soundcloud::parse_song_id(&song.id).is_some();
        if !scl && song.video_id.is_none() {
            return false; // a local file has nothing else to play from
        }
        if self.recovery.as_ref().is_none_or(|r| r.uid != entry.uid) {
            self.recovery = Some(Recovery { uid: entry.uid, ..Default::default() });
        }
        let Some(r) = self.recovery.as_mut() else { return false };
        if r.attempts >= MAX_RECOVERY {
            return false;
        }
        r.attempts += 1;
        // the furthest point heard (a source failing on load reports 0)
        if self.loaded_uid == Some(entry.uid) && self.pos > r.resume_at {
            r.resume_at = self.pos;
        }
        let (attempt, resume_at) = (r.attempts, r.resume_at);
        tracing::warn!(title = %song.title, attempt, resume_at, "source failed ({err}); switching to another one");
        self.generation += 1;
        let generation = self.generation;
        self.loaded_uid = None;
        self.awaiting_engine = false;
        self.state = PlayState::Loading;
        if let Some(v) = &song.video_id {
            self.prefetch.remove(v);
            self.prefetch_requested.remove(v);
        }
        if let Some((uid, p)) = self.backup.take()
            && uid == entry.uid
        {
            tracing::info!(title = %song.title, "playing the backup stream");
            self.on_prepared(generation, uid, Ok(p));
            return true;
        }
        let current_format = self.format.clone();
        self.request_alternate(entry.song.clone(), attempt, current_format, generation, entry.uid, false);
        true
    }

    /// Resolve a second source for the playing track ahead of time, so a
    /// failure can switch at once. YouTube songs get a stream in the other
    /// codec; SoundCloud songs need none (their saved file is the backup).
    fn maybe_request_backup(&mut self) {
        let Some(uid) = self.loaded_uid else { return };
        if self.backup_requested == Some(uid) {
            return;
        }
        self.backup_requested = Some(uid);
        self.backup = None;
        let Some(entry) = self.queue.current().filter(|e| e.uid == uid) else { return };
        let song = entry.song.clone();
        let streamed = song.video_id.is_some() && song.local_path.is_none() && crate::downloads::offline_file(&song).is_none();
        if !streamed {
            return;
        }
        let format = self.format.clone();
        self.request_alternate(song, 1, format, 0, uid, true);
    }

    pub fn on_backup(&mut self, uid: u64, result: Result<Prepared, String>) {
        match result {
            Ok(p) if self.loaded_uid == Some(uid) || self.queue.current().is_some_and(|e| e.uid == uid) => {
                tracing::debug!(format = ?p.format, "backup stream ready");
                self.backup = Some((uid, p));
            }
            Ok(_) => {}
            Err(e) => tracing::debug!("backup stream unavailable: {e}"),
        }
    }

    /// Another source for `song` (attempt 1, 2, …): YouTube songs a fresh
    /// stream (the other codec first, then the same one); SoundCloud songs
    /// their saved file, then a fresh whole download. The answer comes as
    /// `AppMsg::Prepared` (or `AppMsg::Backup` when `backup`).
    fn request_alternate(&self, song: Song, attempt: u8, current_format: Option<String>, generation: u64, uid: u64, backup: bool) {
        let Some(svc) = self.svc.clone() else { return };
        let bus = svc.bus.clone();
        let send = move |result: Result<Prepared, String>| {
            if backup { AppMsg::Backup { uid, result } } else { AppMsg::Prepared { generation, uid, result } }
        };
        if let Some(track_id) = crate::soundcloud::parse_song_id(&song.id) {
            let quality = self.cfg.quality;
            svc.rt.clone().spawn(async move {
                let result = scl_source(&svc, track_id, &song, quality, attempt, current_format).await;
                bus.send(send(result));
            });
            return;
        }
        let Some(video_id) = song.video_id.clone() else { return };
        let pref = alternate_codec(current_format.as_deref(), attempt);
        let quality = self.cfg.quality;
        svc.ytm_call(
            "resolve_stream",
            move |c| async move { c.resolve_stream_with(&video_id, quality, pref).await },
            move |r| send(r.map(|st| prepared_from_stream(st, &song))),
        );
    }

    // ---------------------------------------------------------------------
    // Engine events
    // ---------------------------------------------------------------------

    pub fn on_engine(&mut self, ev: Event) {
        match ev {
            Event::Loading => {
                if self.loaded_uid.is_some() {
                    self.state = PlayState::Loading;
                }
            }
            Event::Playing => {
                self.awaiting_engine = false;
                if self.loaded_uid.is_some() {
                    self.state = PlayState::Playing;
                }
            }
            Event::Paused => {
                self.awaiting_engine = false;
                if self.loaded_uid.is_some() {
                    self.state = PlayState::Paused;
                }
            }
            Event::Stopped => {}
            Event::Finished => {
                if self.loaded_uid.is_some() && !self.awaiting_engine {
                    self.on_track_end();
                }
            }
            Event::Error(e) => {
                tracing::warn!("engine error: {e}");
                if self.loaded_uid.is_some() {
                    self.on_track_failed(e, true);
                } else {
                    self.state = PlayState::Error(e);
                }
            }
            Event::Progress { pos_secs, duration_secs } => {
                if self.loaded_uid.is_none() || self.awaiting_engine {
                    return;
                }
                let delta = pos_secs - self.last_pos;
                if delta > 0.0 && delta < 1.5 {
                    self.listened += delta;
                }
                self.last_pos = pos_secs;
                self.pos = pos_secs;
                if let Some(d) = duration_secs.filter(|d| *d > 0.0) {
                    self.duration = Some(d);
                }
                if pos_secs > 1.0 {
                    self.fail_streak = 0;
                }
                // playing fine again for a while: later failures may switch again
                if let Some(r) = &mut self.recovery
                    && Some(r.uid) == self.loaded_uid
                    && pos_secs > r.resume_at + RECOVERY_RESET_SECS
                {
                    r.attempts = 0;
                    r.resume_at = 0.0;
                }
                if pos_secs > BACKUP_AFTER_SECS {
                    self.maybe_request_backup();
                }
                if pos_secs > PREFETCH_AFTER_SECS {
                    self.maybe_prefetch();
                    self.maybe_extend_with_radio();
                }
                self.maybe_preload_next();
            }
            Event::TrackInfo { codec, sample_rate, channels, bits_per_sample } => {
                crate::stream_facts::note_decoder(self.queue.current_song(), &codec, sample_rate, channels, bits_per_sample);
                let mut s = format!("{} {:.1} kHz", codec.to_uppercase(), sample_rate as f32 / 1000.0);
                if let Some(b) = bits_per_sample {
                    s.push_str(&format!(" {b}-bit"));
                }
                if channels == 1 {
                    s.push_str(" mono");
                }
                let from = self.current().and_then(|c| c.video_id.as_deref()).and_then(crate::modules::playback::playing_from);
                self.format = Some(match (self.format.take(), from) {
                    // "via Monochrome": where a song module's stream comes from stays on the badge
                    (f, Some(from)) => match f.as_deref().filter(|f| f.contains("kbps")).and_then(|f| f.split(" · ").next()) {
                        Some(rate) => format!("{rate} · {s} · {}", from.name),
                        None => format!("{s} · {}", from.name),
                    },
                    (Some(f), None) if f.contains("kbps") => format!("{f} · {s}"),
                    _ => s,
                });
            }
            Event::NextStarted { token } => self.on_next_started(token),
            // Mix It / crossmix without tempo change: stretching couldn't keep up
            Event::StretchRefused => self.on_stretch_refused(),
            #[allow(unreachable_patterns)]
            _ => {}
        }
    }

    fn on_track_end(&mut self) {
        let finished_uid = self.loaded_uid;
        let pause_after = self.take_sleep_end_of_song();
        self.flush_play_record();
        match self.queue.advance(true) {
            Some(_) => {
                if self.queue.current().map(|e| e.uid) == finished_uid && self.queue.repeat == RepeatMode::One {
                    tracing::debug!("repeat one");
                }
                self.mark_queue_dirty();
                self.start_current(!pause_after);
            }
            None => {
                self.state = PlayState::Ended;
                self.loaded_uid = None;
                self.pos = 0.0;
                if self.keeps_finding_more()
                    && let Some(seed) = self.queue.current_song().and_then(radio_seed)
                {
                    self.request_radio(seed, true);
                }
            }
        }
    }

    /// Book the loaded track's listening: a play (≥ 5 s, the `event` table
    /// behind Stats) and/or a skip (the user left it early, see [`is_skip`]).
    fn flush_play_record(&mut self) {
        let listened = std::mem::take(&mut self.listened);
        let leaving = std::mem::take(&mut self.leaving);
        if self.loaded_uid.is_none() {
            return;
        }
        let record = listened >= MIN_RECORD_SECS;
        // Started for real (not still loading) and the queue moved to another entry.
        let left = leaving && !self.awaiting_engine && self.queue.current().map(|e| e.uid) != self.loaded_uid;
        let duration = self.duration.filter(|d| *d > 0.0);
        let skip = left && is_skip(listened, duration);
        if !record && !skip {
            return;
        }
        let Some(song) = self.loaded_song.clone().or_else(|| self.current().cloned()) else { return };
        self.taste_records += 1;
        let refresh_taste = self.taste_records >= TASTE_REFRESH_EVERY;
        if refresh_taste {
            self.taste_records = 0;
        }
        let Some(svc) = &self.svc else { return };
        svc.db.run(move |db| {
            crate::db::ensure_song(db, &song);
            if record {
                crate::db::log_err("record_play", db.record_play(&song.id, listened));
            }
            if skip {
                tracing::debug!(id = %song.id, listened, "skip recorded");
                crate::db::log_err("record_skip", db.record_skip(&song.id, listened, duration));
            }
        });
        // Queued after the record on the same DB thread, so it sees it.
        if refresh_taste {
            crate::taste::refresh(svc, self.cfg.taste_excluded.clone());
        }
    }

    // ---------------------------------------------------------------------
    // Prefetch & radio
    // ---------------------------------------------------------------------

    fn maybe_prefetch(&mut self) {
        let Some(idx) = self.queue.peek_next(true) else { return };
        let Some(next) = self.queue.entries().get(idx) else { return };
        // SoundCloud: download the next song now, so it starts / crossfades at once
        if let Some(track_id) = crate::soundcloud::parse_song_id(&next.song.id) {
            if self.prefetch_requested.insert(next.song.id.clone())
                && let Some(svc) = &self.svc
            {
                crate::soundcloud::prefetch(svc, track_id, next.song.duration_secs);
            }
            return;
        }
        let Some(vid) = next.song.video_id.clone() else { return };
        if next.song.is_local() || !self.prefetch_requested.insert(vid.clone()) {
            return;
        }
        let Some(svc) = self.svc.clone() else { return };
        let quality = self.cfg.quality;
        let rt = svc.rt.clone();
        let via_modules = crate::modules::playback::active().then(|| next.song.clone());
        rt.spawn(async move {
            // the next song is looked up the way it will play: song modules first when one is on
            let resolved = match via_modules {
                Some(song) => crate::modules::playback::resolve(svc.clone(), song, quality).await,
                None => {
                    let Ok(c) = svc.ytm().await else { return };
                    c.resolve_stream(&vid, quality).await.map_err(|e| e.to_string())
                }
            };
            match resolved {
                Ok(stream) => {
                    tracing::debug!(%vid, "prefetched next stream");
                    svc.bus.send(AppMsg::Prefetched { video_id: vid, stream });
                }
                Err(e) => tracing::debug!(%vid, "prefetch failed: {e}"),
            }
        });
    }

    pub fn on_prefetched(&mut self, video_id: String, stream: StreamResult) {
        self.prefetch.retain(|_, (_, at)| at.elapsed() < PREFETCH_TTL);
        self.prefetch.insert(video_id, (stream, Instant::now()));
    }

    /// Infinite queue: when the last track is playing, append radio results.
    fn maybe_extend_with_radio(&mut self) {
        if !self.queue.is_last() || self.queue.repeat == RepeatMode::One || !self.keeps_finding_more() {
            return;
        }
        if let Some(seed) = self.queue.current_song().and_then(radio_seed) {
            self.request_radio(seed, false);
        }
    }

    /// Should the queue grow with radio when it runs out? Autoplay decides
    /// what follows a playlist / album / list; a song's radio the user
    /// started carries on either way (Android cc63155d "autoplay off only
    /// stops playlists").
    pub fn keeps_finding_more(&self) -> bool {
        !self.cfg.stop_after_lists || self.song_radio
    }

    pub fn request_radio(&mut self, seed: String, play_after: bool) {
        if self.radio_inflight {
            // Don't lose it: the answer in flight may be for an old queue.
            if !self.radio_seeds.contains(&seed) {
                self.radio_pending = Some((seed, play_after));
            }
            return;
        }
        if !self.radio_seeds.insert(seed.clone()) {
            return;
        }
        let Some(svc) = self.svc.clone() else { return };
        self.radio_inflight = true;
        // A YouTube audio song continues with youtube.com's "up next".
        if let Some(vid) = crate::listen::parse_song_id(&seed) {
            let vid = vid.to_string();
            svc.ytm_call(
                "listen_radio",
                move |c| async move { c.web_related(&vid).await },
                move |r| AppMsg::Radio { seed, result: r.map(crate::listen::radio), play_after },
            );
            return;
        }
        // A SoundCloud song continues with its SoundCloud station.
        if let Some(track_id) = crate::soundcloud::parse_song_id(&seed) {
            let bus = svc.bus.clone();
            svc.rt.spawn(async move {
                let result = crate::soundcloud::station(track_id).await;
                bus.send(AppMsg::Radio { seed, result, play_after });
            });
            return;
        }
        let s = seed.clone();
        svc.ytm_call(
            "get_queue",
            move |c| async move { c.get_queue(&s).await },
            move |r| AppMsg::Radio {
                seed,
                result: r.map(|items| items.iter().map(song_from_queue_item).collect()),
                play_after,
            },
        );
    }

    pub fn on_radio(&mut self, seed: String, result: Result<Vec<Song>, String>, play_after: bool) {
        self.radio_inflight = false;
        let stale = !self.radio_seeds.contains(&seed);
        if let Some((next, after)) = self.radio_pending.take() {
            self.request_radio(next, after);
        }
        if stale {
            tracing::debug!(%seed, "dropping stale radio");
            return;
        }
        let songs = match result {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(%seed, "radio failed: {e}");
                if play_after && self.queue.repeat == RepeatMode::All && !self.queue.is_empty() {
                    self.queue.jump_to(0);
                    self.start_current(true);
                }
                return;
            }
        };
        // Skip other uploads of songs already queued ("X (Lofi)", "X | MV",
        // "X [Lyric Video]"…): same title once the decorations are gone.
        let mut seen: HashSet<String> = self.queue.songs().map(|s| title_key(&s.title)).collect();
        let fresh: Vec<Song> = songs
            .into_iter()
            .filter(|s| s.video_id.as_deref() != Some(seed.as_str()) && s.id != seed && !self.queue.contains_id(&s.id))
            .filter(|s| {
                let k = title_key(&s.title);
                k.is_empty() || seen.insert(k)
            })
            .collect();
        // a SoundCloud station keeps SoundCloud's order ("Up next"); the
        // taste profile would pull familiar songs up front
        // (YouTube audio: youtube.com's order, the music taste doesn't apply)
        let fresh = if crate::soundcloud::parse_song_id(&seed).is_some() || crate::listen::parse_song_id(&seed).is_some() {
            fresh
        } else {
            self.taste_order(fresh)
        };
        tracing::info!(count = fresh.len(), "radio appended");
        if fresh.is_empty() {
            return;
        }
        self.queue.append(fresh);
        self.mark_queue_dirty();
        if play_after && matches!(self.state, PlayState::Ended | PlayState::Idle | PlayState::Error(_) | PlayState::Paused)
            && self.queue.advance(false).is_some()
        {
            self.start_current(true);
        }
    }

    /// Radio results ordered by the taste profile (Settings → "Use your
    /// taste to order radio"); unchanged without a profile.
    fn taste_order(&self, songs: Vec<Song>) -> Vec<Song> {
        if !self.cfg.taste_rerank {
            return songs;
        }
        match crate::taste::current() {
            Some(p) if !p.is_empty() => crate::taste::rerank(&p, songs),
            _ => songs,
        }
    }

    // ---------------------------------------------------------------------
    // Persistence
    // ---------------------------------------------------------------------

    /// Ask the DB for the persisted queue (result: `AppMsg::QueueRestored`).
    pub fn request_restore(&self) {
        let Some(svc) = self.svc.clone() else { return };
        let bus = svc.bus.clone();
        svc.db.run(move |db| {
            let Some((items, index)) = crate::db::log_err("load_queue", db.load_queue()).flatten() else { return };
            if items.is_empty() {
                return;
            }
            let songs: Vec<Song> = items
                .iter()
                .map(|q| match db.get_song(&q.video_id) {
                    Ok(Some(s)) => s,
                    _ => song_from_queue_item(q),
                })
                .collect();
            bus.send(AppMsg::QueueRestored { songs, index });
        });
    }

    /// Restore a persisted queue, paused (nothing loaded until play).
    pub fn on_restored(&mut self, songs: Vec<Song>, index: usize) {
        if !self.queue.is_empty() {
            return; // the user already started something
        }
        let shuffle = self.queue.shuffle();
        self.queue.set_shuffle(false);
        self.queue.set(songs, index);
        if shuffle {
            // Keep the saved (already shuffled) order: mark shuffled without reshuffling.
            self.queue.set_shuffle_flag_only(true);
        }
        self.duration = self.queue.current_song().and_then(|s| s.duration_secs);
        self.state = PlayState::Idle;
        tracing::info!(len = self.queue.len(), index, "queue restored (paused)");
    }

    /// Periodic housekeeping (debounced queue save).
    pub fn tick(&mut self) {
        self.tick_transitions();
        if let Some(t) = self.queue_dirty
            && t.elapsed() >= QUEUE_SAVE_DEBOUNCE
        {
            self.queue_dirty = None;
            self.save_queue_now();
        }
    }

    pub fn save_queue_now(&mut self) {
        if !self.cfg.persistent_queue {
            return;
        }
        let Some(svc) = &self.svc else { return };
        let items: Vec<QueueItem> = self.queue.songs().map(queue_item_from_song).collect();
        let index = self.queue.current_index().unwrap_or(0);
        svc.db.run(move |db| {
            crate::db::log_err("save_queue", db.save_queue(&items, index));
        });
    }

    /// Flush state at shutdown.
    pub fn shutdown(&mut self) {
        self.flush_play_record();
        self.save_queue_now();
        self.send(Command::Shutdown);
    }
}

fn prepared_from_stream(st: StreamResult, song: &Song) -> Prepared {
    crate::stream_facts::note_stream(song.video_id.as_deref(), &st);
    let mut format = format_label(&st);
    if let Some(from) = song.video_id.as_deref().and_then(crate::modules::playback::playing_from).filter(|f| f.name == st.client) {
        format = format!("{format} · {}", from.name);
    }
    let format = Some(format);
    Prepared {
        info: TrackInfo {
            duration_secs: song.duration_secs,
            video_id: song.video_id.clone(),
            replay_gain_db: None,
            replay_peak: None,
            start_secs: 0.0,
        },
        loudness_db: st.loudness_db,
        format,
        source: TrackSource::Remote { url: st.url, headers: st.headers },
    }
}

/// The source of a SoundCloud song. `attempt` 0 is the normal one (saved
/// file / stream); 1 and 2 replace a source that failed
/// ([`crate::soundcloud::prepare_fallback`]). A track SoundCloud only
/// previews plays whole from YouTube when the same recording is there (the
/// other codec on later attempts), else its preview, with the preview's length.
async fn scl_source(svc: &Services, track_id: u64, song: &Song, quality: AudioQuality, attempt: u8, current_format: Option<String>) -> Result<Prepared, String> {
    use crate::soundcloud::{self, Playable};
    let info = TrackInfo { duration_secs: song.duration_secs, ..Default::default() };
    let first = match (attempt, soundcloud::known_preview(track_id)) {
        (0, _) => soundcloud::prepare(track_id, song.duration_secs).await?,
        (_, Some(p)) => Playable::Preview(p),
        _ => soundcloud::prepare_fallback(track_id, song.duration_secs, attempt >= 2).await?,
    };
    let Playable::Preview(p) = first else { return scl_prepared(first, info) };
    if let Some(twin) = soundcloud::youtube_twin(svc, &p).await
        && let Some(vid) = twin.video_id.clone()
    {
        let pref = if attempt == 0 { mochy_innertube::CodecPreference::PreferAac } else { alternate_codec(current_format.as_deref(), attempt) };
        let resolved = match svc.ytm().await {
            Ok(c) => c.resolve_stream_with(&vid, quality, pref).await.map_err(|e| e.to_string()),
            Err(e) => Err(format!("offline: {e}")),
        };
        match resolved {
            Ok(st) => {
                let mut prepared = prepared_from_stream(st, &twin);
                prepared.format = prepared.format.map(|f| format!("{f} · YouTube"));
                return Ok(prepared);
            }
            Err(e) => tracing::warn!(title = %song.title, "YouTube stream for a SoundCloud preview failed: {e}"),
        }
    }
    // only the preview is left: say so, and show its real length
    let play = soundcloud::prepare_preview(track_id).await?;
    if attempt == 0 {
        svc.bus.toast(crate::ui::i18n::tr("SoundCloud only offers a 30-second preview of this song."));
    }
    scl_prepared(play, TrackInfo { duration_secs: p.preview_secs.or(Some(30.0)), ..Default::default() })
}

/// A SoundCloud [`Playable`](crate::soundcloud::Playable) as the engine's source.
fn scl_prepared(p: crate::soundcloud::Playable, info: TrackInfo) -> Result<Prepared, String> {
    match p {
        crate::soundcloud::Playable::File { path, label } => Ok(Prepared { source: TrackSource::Local { path }, info, loudness_db: None, format: Some(label) }),
        crate::soundcloud::Playable::Stream { url, label } => Ok(Prepared {
            source: TrackSource::Remote { url, headers: vec![("User-Agent".into(), scl_stream::BROWSER_USER_AGENT.into())] },
            info,
            loudness_db: None,
            format: Some(label),
        }),
        crate::soundcloud::Playable::Preview(_) => Err("SoundCloud only has a preview of this track".into()),
    }
}

/// Codec of a YouTube stream replacing one that failed: the other codec
/// first (a different file, demuxer and often CDN path), then the same one.
fn alternate_codec(current_format: Option<&str>, attempt: u8) -> mochy_innertube::CodecPreference {
    let opus_now = current_format.is_some_and(|f| f.to_ascii_uppercase().contains("OPUS"));
    if opus_now != (attempt >= 2) { mochy_innertube::CodecPreference::PreferAac } else { mochy_innertube::CodecPreference::PreferOpus }
}

/// What a song's radio grows from: its video id, or a SoundCloud song's id
/// (its SoundCloud station).
fn radio_seed(song: &Song) -> Option<String> {
    if crate::listen::is_listen(song) {
        return Some(song.id.clone()); // youtube.com's "up next"
    }
    song.video_id.clone().or_else(|| crate::soundcloud::parse_song_id(&song.id).map(|_| song.id.clone()))
}

/// Leaving after `listened` seconds is a skip: less than 30 s, and less
/// than half of the track when its duration is known.
fn is_skip(listened: f64, duration: Option<f64>) -> bool {
    let limit = match duration.filter(|d| *d > 0.0) {
        Some(d) => SKIP_MAX_SECS.min(d * 0.5),
        None => SKIP_MAX_SECS,
    };
    listened < limit
}

/// Push every Audio Lab setting to the engine (startup + on change).
pub fn apply_audio_lab(engine: &EngineHandle, lab: &AudioLab) {
    crate::stream_facts::note_lab(lab);
    engine.send(Command::SetEq { eq: lab.eq.clone() });
    engine.send(Command::SetLoudness {
        enabled: lab.loudness_enabled,
        boost_db: lab.loudness_boost_db,
        compression: lab.loudness_compression,
    });
    engine.send(Command::SetVolumeCurve {
        enabled: lab.volume_curve_enabled,
        exponent: lab.volume_curve_exponent,
        limit: lab.volume_curve_limit,
    });
    engine.send(Command::SetSpeed { factor: lab.speed });
    engine.send(Command::SetPitch { semitones: lab.pitch_semitones, preserve_pitch: lab.preserve_pitch });
    engine.send(Command::SetReverb { reverb: lab.reverb.clone() });
    engine.send(Command::SetSpatial { spatial: lab.spatial.clone() });
    // 3D Sims / 8D / Liveprog go through their own lock-free hand-off (dsp/lab_extras.rs)
    mochy_audio::dsp::lab_extras::apply(&lab.stage, &lab.eight_d, &lab.liveprog);
    // ---- Audio Lab mixer (shared hub; knob moves don't rebuild) ----
    mochy_audio::mixer::apply(&lab.mixer);
}

/// A song title reduced to what identifies the song: lowercase, without
/// bracketed parts and ` - ` / ` | ` suffixes (version, "Official MV"…).
pub(crate) fn title_key(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut depth = 0usize;
    for ch in title.chars() {
        match ch {
            '(' | '[' | '{' | '【' | '「' => depth += 1,
            ')' | ']' | '}' | '】' | '」' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    let cut = [" | ", " - ", " – ", " — ", " ft.", " feat."]
        .iter()
        .filter_map(|sep| out.to_lowercase().find(sep))
        .min();
    let mut lower = out.to_lowercase();
    if let Some(i) = cut {
        lower.truncate(i);
    }
    lower.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs(n: usize) -> Vec<Song> {
        (0..n).map(|i| Song::remote(format!("v{i}"), format!("Song {i}"))).collect()
    }

    fn ctl() -> PlayerController {
        PlayerController::new(None, None, CtlCfg { auto_skip: true, ..Default::default() })
    }

    #[test]
    fn prev_restarts_after_three_seconds() {
        let mut c = ctl();
        c.play_songs(songs(3), 1, false);
        c.pos = 10.0;
        c.prev();
        assert_eq!(c.queue.current_index(), Some(1));
        assert_eq!(c.pos, 0.0);
        c.pos = 1.0;
        c.prev();
        assert_eq!(c.queue.current_index(), Some(0));
    }

    #[test]
    fn next_and_stale_prepared_results_are_ignored() {
        let mut c = ctl();
        c.play_songs(songs(3), 0, false);
        let first_uid = c.queue.current().unwrap().uid;
        let first_gen = c.generation;
        c.next();
        assert_eq!(c.queue.current_index(), Some(1));
        // A late result for the first track must not load anything.
        c.on_prepared(first_gen, first_uid, Err("late".into()));
        assert_eq!(c.state, PlayState::Loading);
        assert_eq!(c.queue.current_index(), Some(1));
    }

    #[test]
    fn auto_skip_on_resolve_error() {
        let mut c = ctl();
        c.play_songs(songs(4), 0, false);
        let (generation, uid) = (c.generation, c.queue.current().unwrap().uid);
        c.on_prepared(generation, uid, Err("no stream".into()));
        assert_eq!(c.queue.current_index(), Some(1));
        assert_eq!(c.state, PlayState::Loading);
    }

    #[test]
    fn a_module_stream_that_fails_is_retried_before_skipping() {
        use crate::modules::playback::{PlayingFrom, set_from};
        let mut c = ctl();
        let ids = ["ctl-module-a", "ctl-module-b", "ctl-module-c"];
        c.play_songs(ids.iter().map(|v| Song::remote(*v, "Song")).collect(), 0, false);
        load_and_play(&mut c);
        set_from(ids[0], Some(PlayingFrom { module_id: "monochrome".into(), name: "Monochrome".into(), quality: "FLAC".into() }));
        // the module's stream breaks: the same song is loaded again (from the next provider)
        c.on_engine(Event::Error("decode error".into()));
        assert_eq!(c.queue.current_index(), Some(0));
        assert_eq!(c.state, PlayState::Loading);
        assert!(c.want_play);
        // that one (YouTube) breaking too switches YouTube streams, then skips
        for _ in 0..MAX_RECOVERY {
            load_and_play(&mut c);
            c.on_engine(Event::Error("decode error".into()));
            assert_eq!(c.queue.current_index(), Some(0), "another stream of the same song");
        }
        load_and_play(&mut c);
        c.on_engine(Event::Error("decode error".into()));
        assert_eq!(c.queue.current_index(), Some(1));
    }

    fn prepared(format: &str) -> Prepared {
        Prepared { source: TrackSource::Local { path: "x.mp3".into() }, info: TrackInfo::default(), loudness_db: None, format: Some(format.into()) }
    }

    #[test]
    fn a_stream_breaking_mid_song_switches_to_the_backup_where_it_stopped() {
        let mut c = ctl();
        c.play_songs(songs(3), 0, false);
        load_and_play(&mut c);
        let uid = c.queue.current().unwrap().uid;
        c.on_engine(Event::Progress { pos_secs: 2.0, duration_secs: Some(200.0) });
        c.on_engine(Event::Progress { pos_secs: 3.2, duration_secs: Some(200.0) });
        assert_eq!(c.backup_requested, Some(uid), "a second stream is asked for while it plays");
        c.on_backup(uid, Ok(prepared("OPUS backup")));
        c.on_engine(Event::Progress { pos_secs: 3.9, duration_secs: Some(200.0) });
        c.on_engine(Event::Error("decode failed".into()));
        // same song, at once, from the backup, at the same point
        assert_eq!(c.queue.current_index(), Some(0));
        assert_eq!(c.loaded_uid, Some(uid), "loaded without waiting for a resolve");
        assert_eq!(c.format.as_deref(), Some("OPUS backup"));
        assert!((c.pos - 3.9).abs() < 1e-9, "resumes where it stopped: {}", c.pos);
        assert!(!matches!(c.state, PlayState::Error(_)));
    }

    #[test]
    fn a_failed_switch_tries_again_then_gives_up() {
        let mut c = ctl();
        c.play_songs(songs(3), 0, false);
        load_and_play(&mut c);
        c.on_engine(Event::Progress { pos_secs: 50.0, duration_secs: Some(200.0) });
        c.on_engine(Event::Error("decode failed".into()));
        assert_eq!(c.state, PlayState::Loading, "resolving another stream");
        assert_eq!(c.queue.current_index(), Some(0));
        // the other streams fail to come: after MAX_RECOVERY switches the song is skipped
        let uid = c.queue.current().unwrap().uid;
        for _ in 1..MAX_RECOVERY {
            c.on_track_failed("still broken".into(), true);
            assert_eq!(c.queue.current_index(), Some(0));
        }
        assert_eq!(c.recovery.as_ref().map(|r| (r.uid, r.resume_at)), Some((uid, 50.0)));
        c.on_track_failed("still broken".into(), true);
        assert_eq!(c.queue.current_index(), Some(1));
    }

    #[test]
    fn local_files_and_youtube_resolve_errors_do_not_switch() {
        let mut c = ctl();
        let mut local = Song::remote("l", "Local");
        local.video_id = None;
        local.id = "LOCAL1".into();
        c.play_songs(vec![local, Song::remote("v1", "B"), Song::remote("v2", "C")], 0, false);
        load_and_play(&mut c);
        c.on_engine(Event::Error("decode failed".into()));
        assert_eq!(c.queue.current_index(), Some(1), "a local file has no other source");
        let (generation, uid) = (c.generation, c.queue.current().unwrap().uid);
        c.on_prepared(generation, uid, Err("bot check".into()));
        assert_eq!(c.queue.current_index(), Some(2), "YouTube isn't asked again at once");
    }

    #[test]
    fn a_soundcloud_song_plays_on_with_its_station_in_soundcloud_order() {
        let mut c = PlayerController::new(None, None, CtlCfg { taste_rerank: true, ..Default::default() });
        let scl = |id: u64| Song { id: format!("scl:{id}"), title: format!("Track {id}"), ..Default::default() };
        c.play_with_radio(scl(1));
        assert!(c.radio_seeds.contains("scl:1"), "the station of the song is asked for");
        assert!(c.keeps_finding_more());
        c.on_radio("scl:1".into(), Ok(vec![scl(1), scl(7), scl(3), scl(9)]), false);
        let ids: Vec<&str> = c.queue.songs().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["scl:1", "scl:7", "scl:3", "scl:9"], "the seed isn't repeated; SoundCloud's order kept");
    }

    #[test]
    fn alternate_codecs() {
        use mochy_innertube::CodecPreference::*;
        assert!(matches!(alternate_codec(Some("AAC 44.1 kHz"), 1), PreferOpus));
        assert!(matches!(alternate_codec(Some("OPUS 48.0 kHz"), 1), PreferAac));
        assert!(matches!(alternate_codec(Some("AAC 44.1 kHz"), 2), PreferAac));
        assert!(matches!(alternate_codec(None, 1), PreferOpus));
    }

    #[test]
    fn no_auto_skip_when_disabled() {
        let mut c = PlayerController::new(None, None, CtlCfg::default());
        c.play_songs(songs(4), 0, false);
        let (generation, uid) = (c.generation, c.queue.current().unwrap().uid);
        c.on_prepared(generation, uid, Err("no stream".into()));
        assert_eq!(c.queue.current_index(), Some(0));
        assert!(matches!(c.state, PlayState::Error(_)));
    }

    #[test]
    fn finished_advances_and_repeat_one_replays() {
        let mut c = ctl();
        c.play_songs(songs(3), 0, false);
        let (generation, uid) = (c.generation, c.queue.current().unwrap().uid);
        c.on_prepared(generation, uid, Ok(Prepared {
            source: TrackSource::Local { path: "x.mp3".into() },
            info: TrackInfo::default(),
            loudness_db: None,
            format: None,
        }));
        c.on_engine(Event::Playing);
        assert_eq!(c.state, PlayState::Playing);
        c.on_engine(Event::Finished);
        assert_eq!(c.queue.current_index(), Some(1));

        c.set_repeat(RepeatMode::One);
        let (generation, uid) = (c.generation, c.queue.current().unwrap().uid);
        c.on_prepared(generation, uid, Ok(Prepared {
            source: TrackSource::Local { path: "x.mp3".into() },
            info: TrackInfo::default(),
            loudness_db: None,
            format: None,
        }));
        c.on_engine(Event::Playing);
        c.on_engine(Event::Finished);
        assert_eq!(c.queue.current_index(), Some(1));
    }

    #[test]
    fn end_of_queue_with_repeat_off() {
        let mut c = ctl();
        c.set_repeat(RepeatMode::Off);
        c.play_songs(songs(1), 0, false);
        let (generation, uid) = (c.generation, c.queue.current().unwrap().uid);
        c.on_prepared(generation, uid, Ok(Prepared {
            source: TrackSource::Local { path: "x.mp3".into() },
            info: TrackInfo::default(),
            loudness_db: None,
            format: None,
        }));
        c.on_engine(Event::Playing);
        c.on_engine(Event::Finished);
        assert_eq!(c.state, PlayState::Ended);
        // radio arriving later continues playback
        c.on_radio("v0".into(), Ok(vec![Song::remote("r1", "R1"), Song::remote("v0", "seed")]), true);
        assert_eq!(c.queue.len(), 2);
        assert_eq!(c.current().unwrap().id, "r1");
    }

    fn finish_current(c: &mut PlayerController) {
        let (generation, uid) = (c.generation, c.queue.current().unwrap().uid);
        c.on_prepared(generation, uid, Ok(Prepared {
            source: TrackSource::Local { path: "x.mp3".into() },
            info: TrackInfo::default(),
            loudness_db: None,
            format: None,
        }));
        c.on_engine(Event::Playing);
        c.on_engine(Event::Finished);
    }

    #[test]
    fn radio_seeds() {
        let yt = Song { id: "abc".into(), video_id: Some("abc".into()), ..Default::default() };
        let scl = Song { id: "scl:42".into(), ..Default::default() };
        let local = Song { id: "LA123".into(), ..Default::default() };
        assert_eq!(radio_seed(&yt).as_deref(), Some("abc"));
        assert_eq!(radio_seed(&scl).as_deref(), Some("scl:42"), "SoundCloud songs grow their station");
        let ytl = Song { id: "ytl:abc".into(), video_id: Some("abc".into()), ..Default::default() };
        assert_eq!(radio_seed(&ytl).as_deref(), Some("ytl:abc"), "YouTube audio grows youtube.com's up next");
        let q = queue_item_from_song(&ytl);
        assert_eq!(q.video_id, "ytl:abc");
        let back = song_from_queue_item(&q);
        assert_eq!((back.id.as_str(), back.video_id.as_deref()), ("ytl:abc", Some("abc")));
        assert_eq!(radio_seed(&local), None);
    }

    #[test]
    fn autoplay_off_only_stops_lists() {
        // Android cc63155d: with autoplay off a playlist / album ends there…
        let mut c = PlayerController::new(None, None, CtlCfg { stop_after_lists: true, ..Default::default() });
        c.set_repeat(RepeatMode::Off);
        c.play_songs(songs(1), 0, false);
        assert!(!c.keeps_finding_more());
        finish_current(&mut c);
        assert_eq!(c.state, PlayState::Ended);
        assert!(c.radio_seeds.is_empty(), "no radio asked for after a list");
        c.next();
        assert!(c.radio_seeds.is_empty(), "nor when pressing next at the end");

        // …but a song's own radio always carries on.
        c.play_with_radio(Song::remote("s0", "Seed"));
        assert!(c.keeps_finding_more());
        assert!(c.radio_seeds.contains("s0"));
        c.radio_seeds.clear();
        finish_current(&mut c);
        assert_eq!(c.state, PlayState::Ended);
        assert!(c.radio_seeds.contains("s0"), "the end of a song's radio asks for more");

        // Playing a list again drops the radio flag.
        c.play_songs(songs(2), 0, false);
        assert!(!c.keeps_finding_more());

        // Autoplay on: lists continue as before.
        let mut c = ctl();
        c.play_songs(songs(1), 0, false);
        assert!(c.keeps_finding_more());
    }

    #[test]
    fn title_key_strips_versions() {
        assert_eq!(title_key("Nơi Này Có Anh"), "nơi này có anh");
        assert_eq!(title_key("Nơi Này Có Anh (Lofi Version)"), "nơi này có anh");
        assert_eq!(title_key("NƠI NÀY CÓ ANH | OFFICIAL MUSIC VIDEO"), "nơi này có anh");
        assert_eq!(title_key("Nơi này có anh - Sơn Tùng M-TP [Lyric Video]"), "nơi này có anh");
        assert_eq!(title_key("Tìm Em (feat. Bảo Anh)"), "tìm em");
        assert_ne!(title_key("Chúng Ta Của Hiện Tại"), title_key("Nơi Này Có Anh"));
    }

    #[test]
    fn radio_skips_other_versions_and_stale_answers() {
        let mut c = ctl();
        c.play_songs(vec![Song::remote("v0", "Nơi Này Có Anh")], 0, false);
        c.radio_seeds.insert("v0".into());
        c.on_radio(
            "v0".into(),
            Ok(vec![
                Song::remote("a", "Nơi Này Có Anh (Lofi)"),
                Song::remote("b", "Chúng Ta Của Hiện Tại"),
                Song::remote("c", "NƠI NÀY CÓ ANH | OFFICIAL MV"),
                Song::remote("d", "Chúng ta của hiện tại [Lyrics]"),
                Song::remote("e", "Thằng Điên"),
            ]),
            false,
        );
        let ids: Vec<_> = c.queue.songs().map(|s| s.id.clone()).collect();
        assert_eq!(ids, ["v0", "b", "e"]);
        // A new queue makes an older answer stale.
        c.play_songs(vec![Song::remote("x", "X")], 0, false);
        c.on_radio("v0".into(), Ok(vec![Song::remote("r", "R")]), false);
        assert_eq!(c.queue.len(), 1);
    }

    fn load_and_play(c: &mut PlayerController) {
        let (generation, uid) = (c.generation, c.queue.current().unwrap().uid);
        c.on_prepared(generation, uid, Ok(Prepared {
            source: TrackSource::Local { path: "x.mp3".into() },
            info: TrackInfo::default(),
            loudness_db: None,
            format: None,
        }));
        c.on_engine(Event::Playing);
    }

    #[test]
    fn skip_rule() {
        assert!(is_skip(0.0, None));
        assert!(is_skip(29.0, Some(240.0)));
        assert!(!is_skip(30.0, Some(240.0)));
        assert!(!is_skip(31.0, None));
        // Short track: half of it.
        assert!(is_skip(9.0, Some(20.0)));
        assert!(!is_skip(10.0, Some(20.0)));
    }

    #[test]
    fn skips_are_counted_only_when_the_user_leaves_early() {
        let mut c = ctl();
        c.play_songs(songs(4), 0, false);
        load_and_play(&mut c);
        assert_eq!(c.loaded_song.as_ref().map(|s| s.id.as_str()), Some("v0"));
        // 2 s then next: a skip (under the 5 s play minimum, still booked).
        c.listened = 2.0;
        c.next();
        assert_eq!(c.taste_records, 1);
        // Next while the new track is still loading: nothing to book.
        c.next();
        assert_eq!(c.taste_records, 1);
        load_and_play(&mut c);
        // Natural end after a short listen: not a skip.
        c.listened = 2.0;
        c.on_engine(Event::Finished);
        assert_eq!(c.taste_records, 1);
        load_and_play(&mut c);
        // Long enough to count as listened: a play, not a skip, still one record.
        c.listened = 45.0;
        c.play_index(0);
        assert_eq!(c.taste_records, 2);
        load_and_play(&mut c);
        // Restarting with "previous" past 3 s isn't leaving.
        c.pos = 10.0;
        c.listened = 1.0;
        c.prev();
        assert_eq!(c.taste_records, 2);
    }

    #[test]
    fn remove_current_loads_successor() {
        let mut c = ctl();
        c.play_songs(songs(3), 1, false);
        c.remove(1);
        assert_eq!(c.current().unwrap().id, "v2");
        c.remove(0);
        c.remove(0);
        assert!(c.queue.is_empty());
        assert_eq!(c.state, PlayState::Idle);
    }

    #[test]
    fn queue_item_roundtrip() {
        let mut s = Song::remote("abc", "T");
        s.duration_secs = Some(12.0);
        let q = queue_item_from_song(&s);
        let back = song_from_queue_item(&q);
        assert_eq!(back.id, "abc");
        assert_eq!(back.duration_secs, Some(12.0));
        let mut local = Song { id: "LOC_1".into(), title: "L".into(), ..Default::default() };
        local.local_path = Some("a.mp3".into());
        assert_eq!(queue_item_from_song(&local).video_id, "LOC_1");
    }
}
