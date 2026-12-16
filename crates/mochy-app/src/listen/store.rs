//! What the YouTube audio tab remembers, in `<data dir>/listen.json`:
//! where each long video was left (so a 3-hour story resumes where you fell
//! asleep), which ones were heard to the end, the searches typed in the tab
//! and the series (playlists) played from their page.
//!
//! One process-wide store, loaded on first use; writes are throttled
//! ([`SAVE_EVERY`]) and forced by [`flush`] on exit.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use mochy_core::models::Song;
use serde::{Deserialize, Serialize};

/// Shorter videos always start from the top.
pub const MIN_RESUME_SECS: f64 = 8.0 * 60.0;
/// Positions this close to the start aren't worth keeping.
const MIN_POS_SECS: f64 = 15.0;
/// This close to the end counts as heard to the end.
const END_MARGIN_SECS: f64 = 30.0;
/// Resume a little before the point left, to pick the thread back up.
const REWIND_SECS: f64 = 3.0;
const SAVE_EVERY: Duration = Duration::from_secs(15);
const MAX_PROGRESS: usize = 400;
const MAX_SEARCHES: usize = 30;
const MAX_SERIES: usize = 24;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Progress {
    pub pos: f64,
    pub dur: f64,
    /// Last update, unix seconds.
    pub at: i64,
    /// Heard to the end.
    pub done: bool,
    pub song: Song,
}

impl Progress {
    pub fn fraction(&self) -> f32 {
        if self.done {
            1.0
        } else if self.dur > 0.0 {
            (self.pos / self.dur).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }

    /// Started and not finished.
    pub fn in_progress(&self) -> bool {
        !self.done && self.pos >= MIN_POS_SECS && self.pos < self.dur - END_MARGIN_SECS
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchEntry {
    pub q: String,
    pub n: u32,
    pub at: i64,
}

/// A playlist the user played from its page (a story told over many videos).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Series {
    pub id: String,
    pub title: String,
    pub channel: Option<String>,
    pub thumbnail: Option<String>,
    pub count: Option<String>,
    pub at: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Data {
    #[serde(default)]
    progress: HashMap<String, Progress>,
    #[serde(default)]
    searches: Vec<SearchEntry>,
    #[serde(default)]
    series: Vec<Series>,
}

struct Store {
    data: Data,
    path: Option<PathBuf>,
    dirty: bool,
    saved_at: Instant,
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn path() -> PathBuf {
    mochy_storage::data_dir().join("listen.json")
}

fn with<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    let mut guard = STORE.lock().unwrap_or_else(|e| e.into_inner());
    let store = guard.get_or_insert_with(|| {
        let p = path();
        let data = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Store { data, path: Some(p), dirty: false, saved_at: Instant::now() }
    });
    f(store)
}

impl Store {
    fn save_if_due(&mut self, force: bool) {
        if !self.dirty || (!force && self.saved_at.elapsed() < SAVE_EVERY) {
            return;
        }
        self.saved_at = Instant::now();
        self.dirty = false;
        let Some(path) = &self.path else { return };
        match serde_json::to_vec(&self.data) {
            Ok(bytes) => {
                // write-then-rename: a crash mid-write keeps the old file
                let tmp = path.with_extension("json.tmp");
                if let Err(e) = std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, path)) {
                    tracing::warn!("listen store: {e}");
                }
            }
            Err(e) => tracing::warn!("listen store: {e}"),
        }
    }

    fn prune(&mut self) {
        if self.data.progress.len() <= MAX_PROGRESS {
            return;
        }
        let mut by_age: Vec<(String, i64)> = self.data.progress.iter().map(|(k, p)| (k.clone(), p.at)).collect();
        by_age.sort_by_key(|(_, at)| *at);
        for (k, _) in by_age.iter().take(self.data.progress.len() - MAX_PROGRESS) {
            self.data.progress.remove(k);
        }
    }
}

/// Where to start `song_id` (a long video left part-way), if anywhere.
pub fn resume_at(song_id: &str) -> Option<f64> {
    with(|s| s.data.progress.get(song_id).filter(|p| p.in_progress() && p.dur >= MIN_RESUME_SECS).map(|p| (p.pos - REWIND_SECS).max(0.0)))
}

/// The player is at `pos` of `song` (called while it plays).
pub fn note(song: &Song, pos: f64, duration: Option<f64>) {
    let dur = duration.or(song.duration_secs).unwrap_or(0.0);
    if dur < MIN_RESUME_SECS || !pos.is_finite() || pos < MIN_POS_SECS {
        return;
    }
    with(|s| {
        let e = s.data.progress.entry(song.id.clone()).or_default();
        let done = pos >= dur - END_MARGIN_SECS;
        if (done && e.done) || (!done && !e.done && (e.pos - pos).abs() < 1.0) {
            return;
        }
        e.dur = dur;
        e.at = now();
        if done {
            e.done = true;
            e.pos = 0.0;
        } else {
            // heard again after finishing: a fresh listen
            e.done = false;
            e.pos = pos;
        }
        if e.song.id != song.id {
            e.song = song.clone();
        }
        s.dirty = true;
        s.prune();
        s.save_if_due(false);
    });
}

/// How far into `song_id` the user got (`None` = never heard).
pub fn progress(song_id: &str) -> Option<Progress> {
    with(|s| s.data.progress.get(song_id).cloned())
}

/// Fractions for many ids at once (one lock).
pub fn fractions<'a>(ids: impl Iterator<Item = &'a str>) -> HashMap<String, f32> {
    with(|s| ids.filter_map(|id| s.data.progress.get(id).map(|p| (id.to_string(), p.fraction()))).collect())
}

/// Videos left part-way, last heard first.
pub fn continue_listening(limit: usize) -> Vec<Progress> {
    with(|s| {
        let mut v: Vec<Progress> = s.data.progress.values().filter(|p| p.in_progress()).cloned().collect();
        v.sort_by_key(|p| std::cmp::Reverse(p.at));
        v.truncate(limit);
        v
    })
}

/// Drop a video from "Continue listening" (keeps it out of it for good: it
/// counts as heard).
pub fn forget_progress(song_id: &str) {
    with(|s| {
        if let Some(p) = s.data.progress.get_mut(song_id) {
            p.done = true;
            p.pos = 0.0;
            s.dirty = true;
            s.save_if_due(true);
        }
    });
}

/// Every video with a saved position or heard to the end.
pub fn heard_ids() -> HashSet<String> {
    with(|s| s.data.progress.keys().cloned().collect())
}

pub fn add_search(q: &str) {
    let q = q.trim();
    if q.is_empty() {
        return;
    }
    with(|s| {
        let key = q.to_lowercase();
        match s.data.searches.iter_mut().find(|e| e.q.to_lowercase() == key) {
            Some(e) => {
                e.n += 1;
                e.at = now();
            }
            None => s.data.searches.push(SearchEntry { q: q.to_string(), n: 1, at: now() }),
        }
        s.data.searches.sort_by_key(|e| std::cmp::Reverse(e.at));
        s.data.searches.truncate(MAX_SEARCHES);
        s.dirty = true;
        s.save_if_due(true);
    });
}

/// Searches, newest first.
pub fn searches() -> Vec<SearchEntry> {
    with(|s| s.data.searches.clone())
}

pub fn remove_search(q: &str) {
    with(|s| {
        s.data.searches.retain(|e| e.q != q);
        s.dirty = true;
        s.save_if_due(true);
    });
}

/// A series was played from its page: keep it at the front of "Your series".
pub fn touch_series(mut series: Series) {
    with(|s| {
        series.at = now();
        s.data.series.retain(|x| x.id != series.id);
        s.data.series.insert(0, series);
        s.data.series.truncate(MAX_SERIES);
        s.dirty = true;
        s.save_if_due(true);
    });
}

pub fn series() -> Vec<Series> {
    with(|s| s.data.series.clone())
}

pub fn remove_series(id: &str) {
    with(|s| {
        s.data.series.retain(|x| x.id != id);
        s.dirty = true;
        s.save_if_due(true);
    });
}

/// Write pending changes now (on exit).
pub fn flush() {
    let mut guard = STORE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = guard.as_mut() {
        s.save_if_due(true);
    }
}

#[cfg(test)]
pub(crate) fn reset_for_test() {
    *STORE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Store { data: Data::default(), path: None, dirty: false, saved_at: Instant::now() });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, dur: f64) -> Song {
        Song { id: id.into(), duration_secs: Some(dur), ..Default::default() }
    }

    #[test]
    fn resume_and_finish() {
        // one test: the store is process-wide
        reset_for_test();
        let s = song("ytl:aaaaaaaaaaa", 3600.0);
        note(&s, 5.0, None);
        assert_eq!(resume_at(&s.id), None, "too early to keep");
        note(&s, 1200.0, None);
        assert_eq!(resume_at(&s.id), Some(1197.0));
        assert_eq!(continue_listening(10).len(), 1);
        note(&s, 3590.0, None);
        assert_eq!(resume_at(&s.id), None, "finished");
        assert!(progress(&s.id).unwrap().done);
        assert!(continue_listening(10).is_empty());
        // short videos aren't tracked
        let short = song("ytl:bbbbbbbbbbb", 300.0);
        note(&short, 120.0, None);
        assert!(progress(&short.id).is_none());
        // searches: newest first, case-insensitive
        add_search("truyện ma");
        add_search("Bình luận");
        add_search("TRUYỆN MA");
        let q = searches();
        assert_eq!(q.len(), 2);
        assert_eq!(q.iter().find(|e| e.q == "truyện ma").map(|e| e.n), Some(2));
        // series: most recent first, no duplicates
        touch_series(Series { id: "PL1".into(), ..Default::default() });
        touch_series(Series { id: "PL2".into(), ..Default::default() });
        touch_series(Series { id: "PL1".into(), ..Default::default() });
        assert_eq!(series().iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["PL1", "PL2"]);
    }
}
