//! Helpers for SoundCloud's server-rendered hydration payload.
//!
//! Every public SoundCloud page embeds a `window.__sc_hydration = [...]`
//! JSON array. It contains, among other things:
//!
//! - an `apiClient` entry with a currently valid `client_id`;
//! - a `sound` entry with track metadata (used as a resolve fallback);
//! - `playlist` and `user` entries for their respective pages.
//!
//! Reading this payload is faster and less fragile than scanning every JS
//! bundle, so it is tried first when scraping a `client_id`.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::types::{Playlist, ResolveResult, Track, User};

fn hydration_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?s)window\.__sc_hydration\s*=\s*(\[.*?\]);?\s*</script>")
            .expect("valid hydration regex")
    })
}

/// Parses the `window.__sc_hydration` JSON array from a page.
pub fn extract_hydration(html: &str) -> Option<Value> {
    let captures = hydration_regex().captures(html)?;
    let payload = captures.get(1)?.as_str();
    serde_json::from_str(payload).ok()
}

fn hydratable_data<'a>(hydration: &'a Value, kind: &str) -> Option<&'a Value> {
    hydration
        .as_array()?
        .iter()
        .find(|entry| entry.get("hydratable").and_then(Value::as_str) == Some(kind))?
        .get("data")
}

/// Extracts the `apiClient.id` embedded in a SoundCloud page.
///
/// This id is the same `client_id` used by the public v2 API.
pub fn extract_api_client_id(html: &str) -> Option<String> {
    hydratable_data(&extract_hydration(html)?, "apiClient")?
        .get("id")?
        .as_str()
        .map(str::to_string)
}

/// Rebuilds a [`ResolveResult`] from hydration metadata.
///
/// Tracks and playlists are preferred over users, because a track page also
/// hydrates its owner as a `user` entry.
pub fn extract_resolve_result(html: &str) -> Option<ResolveResult> {
    let hydration = extract_hydration(html)?;

    if let Some(data) = hydratable_data(&hydration, "sound") {
        if let Ok(track) = serde_json::from_value::<Track>(data.clone()) {
            return Some(ResolveResult::Track(track));
        }
    }

    if let Some(data) = hydratable_data(&hydration, "playlist") {
        if let Ok(playlist) = serde_json::from_value::<Playlist>(data.clone()) {
            return Some(ResolveResult::Playlist(playlist));
        }
    }

    if let Some(data) = hydratable_data(&hydration, "user") {
        if let Ok(user) = serde_json::from_value::<User>(data.clone()) {
            return Some(ResolveResult::User(user));
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page_with(payload: &str) -> String {
        format!("<html><body><script>window.__sc_hydration = {payload};</script></body></html>")
    }

    #[test]
    fn reads_api_client_id() {
        let html = page_with(
            r#"[{"hydratable":"anonymousId","data":"x"},{"hydratable":"apiClient","data":{"id":"abc_123","isExpiring":true}}]"#,
        );

        assert_eq!(extract_api_client_id(&html).as_deref(), Some("abc_123"));
    }

    #[test]
    fn missing_hydration_is_none() {
        assert_eq!(extract_api_client_id("<html>nothing</html>"), None);
        assert!(extract_resolve_result("<html>nothing</html>").is_none());
    }

    #[test]
    fn track_wins_over_owner_user() {
        let html = page_with(
            r#"[
                {"hydratable":"user","data":{"id":7,"username":"Radiohead"}},
                {"hydratable":"sound","data":{"id":42,"title":"Creep","media":{"transcodings":[]}}}
            ]"#,
        );

        match extract_resolve_result(&html).expect("hydrated result") {
            ResolveResult::Track(track) => {
                assert_eq!(track.id, 42);
                assert_eq!(track.title.as_deref(), Some("Creep"));
            }
            _ => panic!("expected a track"),
        }
    }

    #[test]
    fn reads_playlist_and_user_pages() {
        let playlist_html = page_with(
            r#"[{"hydratable":"user","data":{"id":7,"username":"Radiohead"}},{"hydratable":"playlist","data":{"id":9,"title":"Best of"}}]"#,
        );
        let user_html =
            page_with(r#"[{"hydratable":"user","data":{"id":7,"username":"Radiohead"}}]"#);

        assert!(matches!(
            extract_resolve_result(&playlist_html),
            Some(ResolveResult::Playlist(playlist)) if playlist.id == 9
        ));
        assert!(matches!(
            extract_resolve_result(&user_html),
            Some(ResolveResult::User(user)) if user.id == 7
        ));
    }
}
