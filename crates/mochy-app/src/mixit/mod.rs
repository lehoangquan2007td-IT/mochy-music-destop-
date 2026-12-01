//! Mix It (Android `LocalPlaylistScreen` Mix It mode, `LocalPlaylistViewModel`,
//! `MusicService` active-playlist observer): user-crafted DJ transitions
//! between consecutive songs of a local playlist.
//!
//! - [`MixItStore`]: the playlists' Mix It switches, fallbacks and
//!   transitions, cached in memory and written through to SQLite. Shared
//!   with the player controller, which looks up the playing pair when it
//!   preloads the next song (a revision counter tells it something changed).
//! - [`EditorAnalyses`]: background track analysis for the transition
//!   editor (tempo, beats, waveform), local files directly, YouTube songs
//!   through a freshly resolved stream.
//! - [`ui`]: the playlist page's Mix It mode and the transition editor.

pub mod ui;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use mochy_audio::crossmix::TrackAnalysis;
use mochy_audio::crossmix::worker::{Analyses, Span};
use mochy_audio::{HandoverOverride, TrackSource};
use mochy_core::mixit::{MixItFallback, PlaylistMixIt, PlaylistTransition};
use mochy_core::models::Song;

use crate::services::Services;

/// Shared Mix It state of every playlist seen so far.
#[derive(Clone, Default)]
pub struct MixItStore {
    map: Arc<Mutex<HashMap<String, PlaylistMixIt>>>,
    loading: Arc<Mutex<HashSet<String>>>,
    rev: Arc<AtomicU64>,
    svc: Option<Services>,
}

impl MixItStore {
    pub fn new(svc: Option<Services>) -> Self {
        Self { svc, ..Default::default() }
    }

    /// Bumped on every change (the controller re-preloads on a new value).
    pub fn rev(&self) -> u64 {
        self.rev.load(Ordering::Acquire)
    }

    fn bump(&self) {
        self.rev.fetch_add(1, Ordering::AcqRel);
        if let Some(svc) = &self.svc {
            svc.bus.request_repaint();
        }
    }

    /// Read the playlist from the database once (async; repaints when done).
    pub fn ensure_loaded(&self, playlist_id: &str) {
        if self.map.lock().is_ok_and(|m| m.contains_key(playlist_id)) {
            return;
        }
        let Some(svc) = &self.svc else {
            if let Ok(mut m) = self.map.lock() {
                m.entry(playlist_id.to_string()).or_default();
            }
            return;
        };
        if !self.loading.lock().is_ok_and(|mut l| l.insert(playlist_id.to_string())) {
            return;
        }
        let (me, id) = (self.clone(), playlist_id.to_string());
        svc.db.run(move |db| {
            let data = db.playlist_mixit(&id).unwrap_or_else(|e| {
                tracing::warn!("mix it: {e}");
                PlaylistMixIt::default()
            });
            if let Ok(mut m) = me.map.lock() {
                m.entry(id.clone()).or_insert(data);
            }
            if let Ok(mut l) = me.loading.lock() {
                l.remove(&id);
            }
            me.bump();
        });
    }

    /// A copy of the playlist's Mix It state (`None` until loaded).
    pub fn get(&self, playlist_id: &str) -> Option<PlaylistMixIt> {
        self.map.lock().ok().and_then(|m| m.get(playlist_id).cloned())
    }

    pub fn enabled(&self, playlist_id: &str) -> bool {
        self.map.lock().is_ok_and(|m| m.get(playlist_id).is_some_and(|p| p.enabled))
    }

    fn edit(&self, playlist_id: &str, f: impl FnOnce(&mut PlaylistMixIt)) {
        if let Ok(mut m) = self.map.lock() {
            f(m.entry(playlist_id.to_string()).or_default());
        }
        self.bump();
    }

    fn db(&self, f: impl FnOnce(&mochy_storage::Db) + Send + 'static) {
        if let Some(svc) = &self.svc {
            svc.db.run(f);
        }
    }

    pub fn set_enabled(&self, playlist_id: &str, enabled: bool) {
        self.edit(playlist_id, |p| p.enabled = enabled);
        let id = playlist_id.to_string();
        self.db(move |db| {
            crate::db::log_err("mixit_enabled", db.set_playlist_mixit_enabled(&id, enabled));
        });
    }

    pub fn set_fallback(&self, playlist_id: &str, fallback: MixItFallback) {
        self.edit(playlist_id, |p| p.fallback = fallback);
        let id = playlist_id.to_string();
        self.db(move |db| {
            crate::db::log_err("mixit_fallback", db.set_playlist_mixit_fallback(&id, fallback));
        });
    }

    /// Save a transition (stamped with the time, so playback re-plans it).
    pub fn save(&self, mut t: PlaylistTransition) {
        t.updated_at = now_ms();
        let pid = t.playlist_id.clone();
        self.edit(&pid, |p| p.upsert(t.clone()));
        self.db(move |db| {
            crate::db::log_err("mixit_save", db.upsert_playlist_transition(&t));
        });
    }

    pub fn remove(&self, playlist_id: &str, from: &str, to: &str) {
        self.edit(playlist_id, |p| p.remove(from, to));
        let (id, a, b) = (playlist_id.to_string(), from.to_string(), to.to_string());
        self.db(move |db| {
            crate::db::log_err("mixit_remove", db.delete_playlist_transition(&id, &a, &b));
        });
    }

    pub fn clear(&self, playlist_id: &str) {
        self.edit(playlist_id, |p| p.transitions.clear());
        let id = playlist_id.to_string();
        self.db(move |db| {
            crate::db::log_err("mixit_clear", db.clear_playlist_transitions(&id));
        });
    }

    /// What the pair `from → to` gets while `playlist_id` is playing:
    /// its custom transition, else the playlist's fallback (`None` = the
    /// configured transition). Nothing when Mix It is off.
    pub fn handover(&self, playlist_id: &str, from: &str, to: &str) -> (Option<PlaylistTransition>, Option<HandoverOverride>) {
        let Ok(m) = self.map.lock() else { return (None, None) };
        let Some(p) = m.get(playlist_id).filter(|p| p.enabled) else { return (None, None) };
        match p.get(from, to) {
            Some(t) => (Some(t.clone()), None),
            None => (None, fallback_override(p.fallback)),
        }
    }
}

/// The hand-over an unconfigured pair gets (`MusicService.scheduleCrossfade`).
pub fn fallback_override(f: MixItFallback) -> Option<HandoverOverride> {
    match f {
        MixItFallback::AppDefault => None,
        MixItFallback::Crossmix => Some(HandoverOverride::Crossmix),
        MixItFallback::AutoCrossfade => Some(HandoverOverride::Crossfade(5.0)),
        MixItFallback::Off => Some(HandoverOverride::Gapless),
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Background analysis for the editor, by song id.
#[derive(Clone, Default)]
pub struct EditorAnalyses {
    analyses: Analyses,
    resolving: Arc<Mutex<HashSet<String>>>,
    failed: Arc<Mutex<HashSet<String>>>,
    cancel: Arc<AtomicBool>,
}

impl EditorAnalyses {
    /// The analysis if done; starts it otherwise.
    pub fn get_or_start(&self, svc: Option<&Services>, song: &Song) -> Option<Arc<TrackAnalysis>> {
        if let Some(a) = self.analyses.get(&song.id, Span::Whole) {
            return Some(a);
        }
        if self.analyses.pending(&song.id, Span::Whole) || self.failed.lock().is_ok_and(|f| f.contains(&song.id)) {
            return None;
        }
        let local = song.local_path.clone().or_else(|| crate::downloads::offline_file(song)).filter(|p| p.exists());
        if let Some(path) = local {
            self.analyses.request(song.id.clone(), TrackSource::Local { path }, Span::Whole, song.duration_secs, self.cancel.clone());
            return None;
        }
        let (Some(svc), Some(vid)) = (svc, song.video_id.clone()) else { return None };
        if !self.resolving.lock().is_ok_and(|mut r| r.insert(song.id.clone())) {
            return None;
        }
        let (me, id, dur, svc2) = (self.clone(), song.id.clone(), song.duration_secs, svc.clone());
        svc.rt.spawn(async move {
            let res = match svc2.ytm().await {
                Ok(c) => c.resolve_stream(&vid, mochy_core::settings::AudioQuality::Low).await.map_err(|e| e.to_string()),
                Err(e) => Err(e),
            };
            if let Ok(mut r) = me.resolving.lock() {
                r.remove(&id);
            }
            match res {
                Ok(st) => {
                    me.analyses.request(id, TrackSource::Remote { url: st.url, headers: st.headers }, Span::Whole, dur, me.cancel.clone());
                }
                Err(e) => {
                    tracing::warn!("mix it: no stream to analyse {id}: {e}");
                    if let Ok(mut f) = me.failed.lock() {
                        f.insert(id);
                    }
                }
            }
            svc2.bus.request_repaint();
        });
        None
    }

    /// Cached only (rows show a BPM when the editor already analysed the song).
    pub fn cached(&self, song_id: &str) -> Option<Arc<TrackAnalysis>> {
        self.analyses.get(song_id, Span::Whole)
    }

    pub fn busy(&self, song_id: &str) -> bool {
        self.analyses.pending(song_id, Span::Whole) || self.resolving.lock().is_ok_and(|r| r.contains(song_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handover_follows_switch_pairs_and_fallback() {
        let s = MixItStore::new(None);
        s.ensure_loaded("LP");
        let rev = s.rev();
        s.save(PlaylistTransition::new("LP", "a", "b", 100_000, 5_000));
        assert!(s.rev() > rev);
        // Mix It off: nothing changes
        assert_eq!(s.handover("LP", "a", "b"), (None, None));
        s.set_enabled("LP", true);
        let (t, o) = s.handover("LP", "a", "b");
        assert_eq!(t.unwrap().out_start_ms, 100_000);
        assert_eq!(o, None);
        // unconfigured pairs: the app's own setting, or the playlist's fallback
        assert_eq!(s.handover("LP", "b", "c"), (None, None));
        s.set_fallback("LP", MixItFallback::AutoCrossfade);
        assert_eq!(s.handover("LP", "b", "c").1, Some(HandoverOverride::Crossfade(5.0)));
        s.set_fallback("LP", MixItFallback::Off);
        assert_eq!(s.handover("LP", "b", "c").1, Some(HandoverOverride::Gapless));
        s.set_fallback("LP", MixItFallback::Crossmix);
        assert_eq!(s.handover("LP", "b", "c").1, Some(HandoverOverride::Crossmix));
        s.remove("LP", "a", "b");
        assert!(s.handover("LP", "a", "b").0.is_none());
        s.save(PlaylistTransition::new("LP", "a", "b", 1, 2));
        s.clear("LP");
        assert!(s.get("LP").unwrap().transitions.is_empty());
        // other playlists know nothing of it
        assert_eq!(s.handover("LP2", "a", "b"), (None, None));
    }
}
