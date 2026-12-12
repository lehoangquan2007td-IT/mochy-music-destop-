//! Small on-disk cache for the scraped `client_id`.
//!
//! SoundCloud can be unreachable from some networks even though the API
//! still works with an id obtained earlier. Persisting the id lets the crate
//! start without touching the homepage. The file contains public data only.
//!
//! Locations:
//! - custom: `SCL_CLIENT_ID_CACHE`
//! - Windows: `%LOCALAPPDATA%\scl-stream\client_id.json`
//! - Unix: `$XDG_CACHE_HOME/scl-stream/client_id.json` or
//!   `$HOME/.cache/scl-stream/client_id.json`
//!
//! Set `SCL_DISABLE_CACHE=1` to disable reading and writing.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
struct CacheEntry {
    client_id: String,
    #[serde(default)]
    saved_at_unix: u64,
}

fn cache_disabled() -> bool {
    env::var("SCL_DISABLE_CACHE")
        .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

/// Returns the cache file location, or `None` when no suitable directory is
/// available.
pub fn cache_path() -> Option<PathBuf> {
    if let Some(path) = env::var_os("SCL_CLIENT_ID_CACHE") {
        return Some(PathBuf::from(path));
    }

    if cfg!(windows) {
        env::var_os("LOCALAPPDATA").map(|base| {
            PathBuf::from(base)
                .join("scl-stream")
                .join("client_id.json")
        })
    } else {
        env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
            .map(|base| base.join("scl-stream").join("client_id.json"))
    }
}

/// Loads the cached id, if present and readable.
pub fn load() -> Option<String> {
    if cache_disabled() {
        return None;
    }

    let path = cache_path()?;
    let contents = fs::read_to_string(&path).ok()?;
    let entry: CacheEntry = serde_json::from_str(&contents).ok()?;
    let client_id = entry.client_id.trim().to_string();

    if client_id.is_empty() {
        return None;
    }

    let age_days = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|now| now.as_secs().saturating_sub(entry.saved_at_unix) / 86_400);

    tracing::debug!(path = %path.display(), age_days = ?age_days, "loaded cached client_id");
    Some(client_id)
}

/// Saves the id for the next process start. Errors are logged at debug level
/// only; a cache miss must never break streaming.
pub fn save(client_id: &str) {
    if cache_disabled() || client_id.is_empty() {
        return;
    }

    let Some(path) = cache_path() else {
        return;
    };

    let entry = CacheEntry {
        client_id: client_id.to_string(),
        saved_at_unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or_default(),
    };

    let Ok(serialized) = serde_json::to_string(&entry) else {
        return;
    };

    if let Some(parent) = path.parent() {
        if let Err(error) = fs::create_dir_all(parent) {
            tracing::debug!(path = %parent.display(), %error, "could not create cache directory");
            return;
        }
    }

    match fs::write(&path, serialized) {
        Ok(()) => tracing::debug!(path = %path.display(), "saved client_id cache"),
        Err(error) => {
            tracing::debug!(path = %path.display(), %error, "could not save client_id cache")
        }
    }
}
