//! The modules that come with Mochy (port of Android `modules/monochrome`
//! and `modules/jiosaavn`, registered like `ModuleRegistry.builtIn`). They're
//! written in Rust here instead of being a service: Monochrome streams
//! lossless FLAC, JioSaavn AAC up to 320 kbps, neither needs an account.
//! They show up in Settings → Modules like any other song module (switch,
//! order, options), start switched off like on Android, and can't be removed.
//! Every request goes through the guarded module client.

pub mod jiosaavn;
pub mod monochrome;

use std::collections::HashMap;
use std::future::Future;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::guard::{self, Answer, FetchError};
use crate::web::{CatalogTrack, ModuleStream};

pub const MONOCHROME: &str = "monochrome";
pub const JIOSAAVN: &str = "jiosaavn";
/// In the order a fresh install asks them in (Monochrome first: lossless).
pub const IDS: [&str; 2] = [MONOCHROME, JIOSAAVN];

/// A song not on a service is remembered for this long (Android `MissMemoryMs`).
pub const MISS_MEMORY: Duration = Duration::from_secs(30 * 60);
/// A server that didn't answer is left alone this long (Android `UnreachableRetryMs`).
pub const UNREACHABLE_RETRY: Duration = Duration::from_secs(10 * 60);
/// One request of a lookup may take this long.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_ANSWER_BYTES: usize = 2 * 1024 * 1024;

pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";

pub fn is_builtin(id: &str) -> bool {
    IDS.contains(&id)
}

/// The built-in module's manifest (what its page and the registry read).
pub fn manifest_text(id: &str) -> Option<String> {
    let v = match id {
        MONOCHROME => serde_json::json!({
            "id": MONOCHROME,
            "name": "Monochrome",
            "version": "2.1",
            "author": "monochrome-music",
            "description": "Lossless FLAC for every song Monochrome has, no account needed, with every Audio Lab effect",
            "resources": ["search", "stream"],
        }),
        JIOSAAVN => serde_json::json!({
            "id": JIOSAAVN,
            "name": "JioSaavn",
            "version": "1.0",
            "description": "JioSaavn's catalog in AAC up to 320 kbps, no account needed. Strongest on Indian music",
            "resources": ["search", "stream"],
            "settings": [{
                "key": jiosaavn::CHOICE_QUALITY,
                "label": "Stream",
                "type": "select",
                "default": jiosaavn::OPTION_320,
                "options": [
                    {"value": jiosaavn::OPTION_320, "label": "AAC 320", "description": "JioSaavn's best, 160 for the songs that don't have it"},
                    {"value": jiosaavn::OPTION_160, "label": "AAC 160", "description": "Half the data, still clear"},
                    {"value": jiosaavn::OPTION_96, "label": "AAC 96", "description": "For slow or metered networks"},
                ],
            }],
        }),
        _ => return None,
    };
    Some(v.to_string())
}

/// Where a built-in module's code is published (its page links it).
pub fn source_url(id: &str) -> Option<&'static str> {
    (id == MONOCHROME).then_some("https://github.com/monochrome-music/monochrome")
}

/// What a lookup ended in (Android `ResolveResult`).
#[derive(Debug, Clone, PartialEq)]
pub enum Resolve {
    Found(Box<Found>),
    /// The service doesn't have this song.
    NotFound(String),
    /// The service couldn't be asked, or gave nothing playable.
    Unavailable(String),
}

/// The recording a module matched and the stream to play it from.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub track: CatalogTrack,
    pub stream: ModuleStream,
    pub confidence: f32,
}

/// The HTTP a built-in module uses: the guarded client, or a fake in tests.
pub trait Http: Send + Sync {
    fn get(&self, url: &str, headers: &[(&str, String)], max_bytes: usize) -> impl Future<Output = Result<Answer, FetchError>> + Send;
}

/// The real network, with the module's call budget.
pub struct Net {
    pub module_id: &'static str,
}

impl Http for Net {
    async fn get(&self, url: &str, headers: &[(&str, String)], max_bytes: usize) -> Result<Answer, FetchError> {
        if !guard::allow_rate(self.module_id) {
            return Err(FetchError::RateLimited);
        }
        guard::get_with(url, headers, max_bytes.min(MAX_ANSWER_BYTES), REQUEST_TIMEOUT).await
    }
}

/// What a module remembers between songs (Android: its `matches` / `misses`
/// maps and the "unreachable" marks in its storage; kept in memory here).
pub struct Memory<T> {
    matches: Mutex<HashMap<String, T>>,
    misses: Mutex<HashMap<String, Instant>>,
    down: Mutex<HashMap<String, (String, Instant)>>,
}

impl<T: Clone> Default for Memory<T> {
    fn default() -> Self {
        Memory { matches: Mutex::new(HashMap::new()), misses: Mutex::new(HashMap::new()), down: Mutex::new(HashMap::new()) }
    }
}

impl<T: Clone> Memory<T> {
    pub fn matched(&self, key: &str) -> Option<T> {
        self.matches.lock().ok()?.get(key).cloned()
    }

    pub fn remember(&self, key: &str, value: T) {
        if let Ok(mut m) = self.matches.lock() {
            if m.len() > 2000 {
                m.clear();
            }
            m.insert(key.to_owned(), value);
        }
    }

    pub fn missed_recently(&self, key: &str) -> bool {
        self.misses.lock().ok().and_then(|m| m.get(key).copied()).is_some_and(|at| at.elapsed() < MISS_MEMORY)
    }

    pub fn miss(&self, key: &str) {
        if let Ok(mut m) = self.misses.lock() {
            m.retain(|_, at| at.elapsed() < MISS_MEMORY);
            m.insert(key.to_owned(), Instant::now());
        }
    }

    /// A server (or the service) didn't answer: a dead one costs one song a timeout, not every song.
    pub fn mark_down(&self, what: &str, reason: impl Into<String>) {
        self.mark_down_at(what, reason, Instant::now());
    }

    pub fn mark_down_at(&self, what: &str, reason: impl Into<String>, at: Instant) {
        if let Ok(mut d) = self.down.lock() {
            d.insert(what.to_owned(), (reason.into(), at));
        }
    }

    pub fn clear_down(&self, what: &str) {
        if let Ok(mut d) = self.down.lock() {
            d.remove(what);
        }
    }

    /// Why `what` is being left alone right now; `None` once its time is up.
    pub fn down_reason(&self, what: &str) -> Option<String> {
        let d = self.down.lock().ok()?;
        d.get(what).filter(|(_, at)| at.elapsed() < UNREACHABLE_RETRY).map(|(r, _)| r.clone())
    }

    /// Forget matches and misses under `prefix` (all of them for "").
    pub fn forget(&self, prefix: &str) {
        if let Ok(mut m) = self.matches.lock() {
            m.retain(|k, _| !k.starts_with(prefix));
        }
        if let Ok(mut m) = self.misses.lock() {
            m.retain(|k, _| !k.starts_with(prefix));
        }
    }
}

/// Percent-encode like Java's `URLEncoder` with `+` → `%20`.
pub(crate) fn enc(s: &str) -> String {
    crate::web::enc(s)
}

pub(crate) fn json_str(o: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<String> {
    match o.get(key)? {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::Arc;

    type Route = dyn Fn(&str, &[(&str, String)]) -> Result<Answer, FetchError> + Send + Sync;

    /// A fake network: every request is logged and answered by `route`.
    #[derive(Clone)]
    pub struct FakeHttp {
        pub route: Arc<Route>,
        pub log: Arc<Mutex<Vec<(String, Vec<(String, String)>)>>>,
    }

    impl FakeHttp {
        pub fn new(route: impl Fn(&str, &[(&str, String)]) -> Result<Answer, FetchError> + Send + Sync + 'static) -> Self {
            FakeHttp { route: Arc::new(route), log: Arc::new(Mutex::new(Vec::new())) }
        }

        pub fn urls(&self) -> Vec<String> {
            self.log.lock().unwrap().iter().map(|(u, _)| u.clone()).collect()
        }
    }

    impl Http for FakeHttp {
        async fn get(&self, url: &str, headers: &[(&str, String)], max_bytes: usize) -> Result<Answer, FetchError> {
            self.log.lock().unwrap().push((url.to_owned(), headers.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()));
            (self.route)(url, headers).map(|mut a| {
                a.body.truncate(max_bytes);
                a
            })
        }
    }

    pub fn answer(status: u16, body: impl Into<Vec<u8>>) -> Result<Answer, FetchError> {
        Ok(Answer { status, headers: Vec::new(), body: body.into() })
    }

    pub fn fixture(name: &str) -> String {
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures").join(name)).expect("fixture")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifests_parse_as_song_modules() {
        for id in IDS {
            let m = crate::manifest::Manifest::parse(&manifest_text(id).unwrap()).unwrap();
            assert_eq!(m.id, id);
            assert!(m.plays_songs());
            assert!(!m.changes_look());
        }
        let saavn = crate::manifest::Manifest::parse(&manifest_text(JIOSAAVN).unwrap()).unwrap();
        let q = saavn.setting("quality").unwrap();
        assert_eq!(q.options.iter().map(|o| o.value.as_str()).collect::<Vec<_>>(), ["320", "160", "96"]);
        assert_eq!(q.default, "320");
        assert!(manifest_text("web.x").is_none());
    }

    #[test]
    fn memory_forgets_misses_and_old_down_marks() {
        let m: Memory<u8> = Memory::default();
        m.miss("a|b");
        assert!(m.missed_recently("a|b"));
        m.remember("a|c", 1);
        m.forget("a|");
        assert!(!m.missed_recently("a|b") && m.matched("a|c").is_none());
        m.mark_down("srv", "didn't answer");
        assert_eq!(m.down_reason("srv").as_deref(), Some("didn't answer"));
        if let Some(old) = Instant::now().checked_sub(UNREACHABLE_RETRY + Duration::from_secs(60)) {
            m.mark_down_at("srv", "didn't answer", old);
            assert_eq!(m.down_reason("srv"), None, "an old mark is tried again");
        }
        m.clear_down("srv");
        assert_eq!(m.down_reason("srv"), None);
    }
}
