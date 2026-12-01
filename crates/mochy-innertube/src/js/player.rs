//! YouTube's player script: find the current one, download it, cache it by
//! hash and read its `signatureTimestamp` (port of Android
//! `PlayerJsFetcher` + NewPipe's signature-timestamp lookup).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const IFRAME_API_URL: &str = "https://www.youtube.com/iframe_api";
/// How long the "current player" pointer is trusted before asking again (Android: 6 h).
pub const CACHE_TTL: Duration = Duration::from_secs(6 * 60 * 60);
/// A real player script is ~2-3 MB; anything tiny is an error page.
const MIN_PLAYER_JS_BYTES: usize = 100_000;
const FETCH_TIMEOUT: Duration = Duration::from_secs(20);

/// The player script the helper solves challenges with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerInfo {
    pub hash: String,
    /// Cached script on disk (`player_<hash>.js`).
    pub path: PathBuf,
    /// Sent as `playbackContext.contentPlaybackContext.signatureTimestamp`
    /// so ciphered URLs match this player's cipher.
    pub signature_timestamp: Option<u32>,
}

/// Player hash from the iframe API script (`…\/s\/player\/<hash>\/…`).
pub fn extract_player_hash(iframe_api: &str) -> Option<String> {
    let text = iframe_api.replace("\\/", "/");
    let mut rest = text.as_str();
    while let Some(i) = rest.find("/s/player/") {
        let after = &rest[i + "/s/player/".len()..];
        let hash: String = after.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
        if !hash.is_empty() && after[hash.len()..].starts_with('/') {
            return Some(hash);
        }
        rest = after;
    }
    None
}

/// Download URL of the player script for `hash` (the variant Android uses).
pub fn player_js_url(hash: &str) -> String {
    format!("https://www.youtube.com/s/player/{hash}/player_ias.vflset/en_GB/base.js")
}

/// `signatureTimestamp:20123` / `sts:20123` in the player script.
pub fn extract_signature_timestamp(js: &str) -> Option<u32> {
    for key in ["signatureTimestamp", "sts"] {
        let mut rest = js;
        while let Some(i) = rest.find(key) {
            let before_ok = i == 0 || !rest.as_bytes()[i - 1].is_ascii_alphanumeric();
            let after = rest[i + key.len()..].trim_start();
            rest = &rest[i + key.len()..];
            if !before_ok {
                continue;
            }
            let Some(after) = after.strip_prefix(':') else { continue };
            let digits: String = after.trim_start().chars().take_while(char::is_ascii_digit).collect();
            if digits.len() >= 5
                && let Ok(v) = digits.parse()
            {
                return Some(v);
            }
        }
    }
    None
}

/// Hash names are used in file names: keep them boring.
fn valid_hash(hash: &str) -> bool {
    !hash.is_empty() && hash.len() <= 64 && hash.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

/// On-disk cache: `player_<hash>.js` + `current_hash.txt` (`hash\nunix_ms`).
#[derive(Debug, Clone)]
pub struct PlayerJsCache {
    dir: PathBuf,
}

impl PlayerJsCache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn file_for(&self, hash: &str) -> PathBuf {
        self.dir.join(format!("player_{hash}.js"))
    }

    /// The cached current player, when still fresh.
    pub fn read_current(&self) -> Option<PlayerInfo> {
        let text = std::fs::read_to_string(self.dir.join("current_hash.txt")).ok()?;
        let mut lines = text.lines();
        let hash = lines.next()?.trim().to_string();
        let at: u128 = lines.next()?.trim().parse().ok()?;
        if !valid_hash(&hash) || now_ms().saturating_sub(at) > CACHE_TTL.as_millis() {
            return None;
        }
        self.load(&hash)
    }

    /// A cached script by hash (any age).
    pub fn load(&self, hash: &str) -> Option<PlayerInfo> {
        if !valid_hash(hash) {
            return None;
        }
        let path = self.file_for(hash);
        let js = std::fs::read_to_string(&path).ok()?;
        if js.len() < MIN_PLAYER_JS_BYTES {
            return None;
        }
        Some(PlayerInfo { hash: hash.to_string(), signature_timestamp: extract_signature_timestamp(&js), path })
    }

    /// Store `js` as the current player; older scripts are removed.
    pub fn store(&self, hash: &str, js: &str) -> std::io::Result<PlayerInfo> {
        if !valid_hash(hash) {
            return Err(std::io::Error::other("bad player hash"));
        }
        std::fs::create_dir_all(&self.dir)?;
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with("player_") && name != format!("player_{hash}.js") {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        let path = self.file_for(hash);
        std::fs::write(&path, js)?;
        std::fs::write(self.dir.join("current_hash.txt"), format!("{hash}\n{}", now_ms()))?;
        Ok(PlayerInfo { hash: hash.to_string(), signature_timestamp: extract_signature_timestamp(js), path })
    }

    /// Forget the current pointer (next `get` asks YouTube again).
    pub fn invalidate(&self) {
        let _ = std::fs::remove_file(self.dir.join("current_hash.txt"));
    }

    /// Current player: cached unless stale or `force`, else fetched.
    pub async fn get(&self, http: &reqwest::Client, force: bool) -> Result<PlayerInfo, String> {
        if !force && let Some(p) = self.read_current() {
            return Ok(p);
        }
        let iframe = http
            .get(IFRAME_API_URL)
            .header("User-Agent", "Mozilla/5.0")
            .timeout(FETCH_TIMEOUT)
            .send()
            .await
            .map_err(|e| format!("iframe_api: {e}"))?;
        if !iframe.status().is_success() {
            return Err(format!("iframe_api: HTTP {}", iframe.status()));
        }
        let text = iframe.text().await.map_err(|e| format!("iframe_api: {e}"))?;
        let hash = extract_player_hash(&text).ok_or("iframe_api: no player hash")?;
        if !force && let Some(p) = self.load(&hash) {
            // Same player as before: just refresh the pointer.
            let _ = std::fs::write(self.dir.join("current_hash.txt"), format!("{hash}\n{}", now_ms()));
            return Ok(p);
        }
        let resp = http
            .get(player_js_url(&hash))
            .header("User-Agent", "Mozilla/5.0")
            .timeout(FETCH_TIMEOUT)
            .send()
            .await
            .map_err(|e| format!("player js: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("player js: HTTP {}", resp.status()));
        }
        let js = resp.text().await.map_err(|e| format!("player js: {e}"))?;
        if js.len() < MIN_PLAYER_JS_BYTES {
            return Err(format!("player js: only {} bytes", js.len()));
        }
        self.store(&hash, &js).map_err(|e| format!("player js cache: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_hash_from_iframe_api() {
        let api = r#"var scriptUrl = 'https:\/\/www.youtube.com\/s\/player\/0004de42\/www-widgetapi.vflset\/www-widgetapi.js';try{var ttPolicy=1}"#;
        assert_eq!(extract_player_hash(api).as_deref(), Some("0004de42"));
        assert_eq!(extract_player_hash("https://www.youtube.com/s/player/a1_b-2/x.js").as_deref(), Some("a1_b-2"));
        assert_eq!(extract_player_hash("no player here /s/player/"), None);
        assert_eq!(
            player_js_url("0004de42"),
            "https://www.youtube.com/s/player/0004de42/player_ias.vflset/en_GB/base.js"
        );
    }

    #[test]
    fn signature_timestamp_forms() {
        assert_eq!(extract_signature_timestamp("a={signatureTimestamp:20321,foo:1}"), Some(20321));
        assert_eq!(extract_signature_timestamp("x.sts : 19876 ;"), Some(19876));
        assert_eq!(extract_signature_timestamp("fists:12345,sts:20001"), Some(20001));
        assert_eq!(extract_signature_timestamp("sts:12"), None);
        assert_eq!(extract_signature_timestamp("nothing"), None);
    }

    #[test]
    fn cache_round_trip() {
        let dir = std::env::temp_dir().join(format!("mochy-player-cache-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = PlayerJsCache::new(&dir);
        assert!(cache.read_current().is_none());
        let js = format!("var a={{signatureTimestamp:20400}};{}", "x".repeat(MIN_PLAYER_JS_BYTES));
        cache.store("old1", &js).unwrap();
        let p = cache.store("new2", &js).unwrap();
        assert_eq!(p.signature_timestamp, Some(20400));
        assert!(!dir.join("player_old1.js").exists(), "older scripts are pruned");
        assert_eq!(cache.read_current(), Some(p.clone()));
        assert!(cache.store("../evil", &js).is_err());
        cache.invalidate();
        assert!(cache.read_current().is_none());
        assert_eq!(cache.load("new2"), Some(p));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
