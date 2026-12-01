//! ListenBrainz API v1 client (Android `scrobble/ListenBrainzClient.kt`,
//! c1f4d258): the user's own token (from listenbrainz.org/settings) in an
//! `Authorization: Token …` header, JSON listens, and recording feedback for
//! likes. Errors are mapped onto [`ScrobbleError`] codes so the scrobbler and
//! queue treat every service the same.

use std::time::Duration;

use serde_json::{Value, json};

use super::audioscrobbler::{ScrobbleError, ScrobbleTrack, Session};

/// The most listens one `submit-listens` request takes.
pub const MAX_BATCH: usize = 100;
const USER_AGENT: &str = "Mochy";
/// ListenBrainz refuses longer durations (24 days in ms).
const MAX_DURATION_MS: u64 = 2_073_600_000;

// Codes shared with the Audioscrobbler error vocabulary.
const AUTH_FAILED: i32 = 4;
const INVALID_PARAMETERS: i32 = 6;
const INVALID_SESSION: i32 = 9;

#[derive(Clone)]
pub struct ListenBrainz {
    api_root: String,
    http: reqwest::Client,
}

impl Default for ListenBrainz {
    fn default() -> Self {
        Self::new(Self::DEFAULT_API_ROOT)
    }
}

impl ListenBrainz {
    pub const DEFAULT_API_ROOT: &str = "https://api.listenbrainz.org";
    pub const SIGN_UP_URL: &str = "https://listenbrainz.org/login/";
    /// Where the user copies their token.
    pub const TOKEN_URL: &str = "https://listenbrainz.org/settings/";

    pub fn new(api_root: &str) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_default();
        Self { api_root: api_root.trim_end_matches('/').to_string(), http }
    }

    pub fn profile_url(username: &str) -> String {
        format!("https://listenbrainz.org/user/{username}")
    }

    /// Check `token` and return the account it belongs to (name, cleaned token).
    pub async fn validate_token(&self, token: &str) -> Result<Session, ScrobbleError> {
        let token = token.trim();
        if token.is_empty() {
            return Err(ScrobbleError::new(AUTH_FAILED, "Paste your ListenBrainz user token first."));
        }
        let resp = self
            .http
            .get(format!("{}/1/validate-token", self.api_root))
            .header("Authorization", format!("Token {token}"))
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(network)?;
        let status = resp.status().as_u16();
        let body = resp.text().await.map_err(network)?;
        validate_reply(status, &body).map(|name| Session { name, key: token.to_string() })
    }

    pub async fn update_now_playing(&self, token: &str, track: &ScrobbleTrack) -> Result<(), ScrobbleError> {
        self.submit("/1/submit-listens", token, &now_playing_payload(track)).await
    }

    /// Up to [`MAX_BATCH`] listens, each with the time it started (unix seconds).
    pub async fn scrobble(&self, token: &str, plays: &[(ScrobbleTrack, i64)]) -> Result<(), ScrobbleError> {
        if plays.is_empty() {
            return Ok(());
        }
        assert!(plays.len() <= MAX_BATCH, "at most {MAX_BATCH} listens per request");
        self.submit("/1/submit-listens", token, &scrobble_payload(plays)).await
    }

    /// Feedback needs a MusicBrainz recording id: look the song up first and
    /// skip quietly when it isn't known.
    pub async fn love(&self, token: &str, artist: &str, track: &str, love: bool) -> Result<(), ScrobbleError> {
        let Some(mbid) = self.lookup_recording_mbid(artist, track).await else { return Ok(()) };
        self.submit("/1/feedback/recording-feedback", token, &feedback_payload(&mbid, love)).await
    }

    async fn lookup_recording_mbid(&self, artist: &str, track: &str) -> Option<String> {
        let query = form_urlencoded::Serializer::new(String::new()).append_pair("artist_name", artist).append_pair("recording_name", track).finish();
        let resp = self
            .http
            .get(format!("{}/1/metadata/lookup/?{query}", self.api_root))
            .header("Accept", "application/json")
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        parse_recording_mbid(&resp.text().await.ok()?)
    }

    async fn submit(&self, path: &str, token: &str, payload: &Value) -> Result<(), ScrobbleError> {
        let resp = self
            .http
            .post(format!("{}{path}", self.api_root))
            .header("Authorization", format!("Token {token}"))
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .body(payload.to_string())
            .send()
            .await
            .map_err(network)?;
        let status = resp.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(());
        }
        let body = resp.text().await.unwrap_or_default();
        Err(error_for(status, &body))
    }
}

fn network(e: reqwest::Error) -> ScrobbleError {
    ScrobbleError::new(ScrobbleError::NETWORK, e.to_string())
}

/// The service's own message, or `fallback`.
fn error_message(body: &str, fallback: String) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("error").or_else(|| v.get("message")).and_then(Value::as_str).map(str::to_string))
        .filter(|m| !m.trim().is_empty())
        .unwrap_or(fallback)
}

/// A failed submit as a [`ScrobbleError`]: 401 = signed out, 400/413 = turned
/// down for good, anything else (429, 408, 5xx …) = try again later.
pub fn error_for(status: u16, body: &str) -> ScrobbleError {
    let msg = error_message(body, format!("ListenBrainz answered {status}"));
    let code = match status {
        401 => INVALID_SESSION,
        400 | 413 => INVALID_PARAMETERS,
        _ => ScrobbleError::SERVER_ERROR,
    };
    ScrobbleError::new(code, msg)
}

/// `validate-token` reply → the user name, or a wrong-login / temporary error.
pub fn validate_reply(status: u16, body: &str) -> Result<String, ScrobbleError> {
    if status == 401 || status == 403 {
        return Err(ScrobbleError::new(AUTH_FAILED, error_message(body, "Invalid ListenBrainz user token".into())));
    }
    let parsed: Option<Value> = serde_json::from_str(body).ok().filter(Value::is_object);
    let Some(v) = parsed.filter(|_| (200..300).contains(&status)) else {
        return Err(ScrobbleError::new(ScrobbleError::SERVER_ERROR, error_message(body, format!("ListenBrainz answered {status}"))));
    };
    validated_username(&v).ok_or_else(|| ScrobbleError::new(AUTH_FAILED, error_message(body, "That ListenBrainz token isn't valid".into())))
}

/// `{"valid": true, "user_name": "…"}` → the name.
pub fn validated_username(v: &Value) -> Option<String> {
    if !v.get("valid").and_then(Value::as_bool).unwrap_or(false) {
        return None;
    }
    v.get("user_name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty()).map(str::to_string)
}

pub fn parse_recording_mbid(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    v.get("recording_mbid").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string)
}

fn track_metadata(t: &ScrobbleTrack) -> Value {
    let mut info = json!({ "media_player": "Mochy", "submission_client": "Mochy" });
    if let Some(ms) = t.duration_seconds.filter(|d| *d > 0).map(|d| d as u64 * 1000)
        && ms <= MAX_DURATION_MS
    {
        info["duration_ms"] = json!(ms);
    }
    let mut m = json!({ "artist_name": t.artist, "track_name": t.track, "additional_info": info });
    if let Some(album) = t.album.as_deref().filter(|a| !a.trim().is_empty()) {
        m["release_name"] = json!(album);
    }
    m
}

pub fn now_playing_payload(t: &ScrobbleTrack) -> Value {
    json!({ "listen_type": "playing_now", "payload": [{ "track_metadata": track_metadata(t) }] })
}

/// One listen is `single`, more are an `import`.
pub fn scrobble_payload(plays: &[(ScrobbleTrack, i64)]) -> Value {
    let payload: Vec<Value> = plays.iter().map(|(t, at)| json!({ "listened_at": at, "track_metadata": track_metadata(t) })).collect();
    json!({ "listen_type": if plays.len() == 1 { "single" } else { "import" }, "payload": payload })
}

pub fn feedback_payload(mbid: &str, love: bool) -> Value {
    json!({ "recording_mbid": mbid, "score": if love { 1 } else { 0 } })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(album: Option<&str>, secs: Option<u32>) -> ScrobbleTrack {
        ScrobbleTrack { artist: "Band".into(), track: "Song".into(), album: album.map(str::to_string), duration_seconds: secs }
    }

    #[test]
    fn now_playing_shape() {
        let p = now_playing_payload(&t(Some("LP"), Some(200)));
        assert_eq!(p["listen_type"], "playing_now");
        let m = &p["payload"][0]["track_metadata"];
        assert_eq!(m["artist_name"], "Band");
        assert_eq!(m["track_name"], "Song");
        assert_eq!(m["release_name"], "LP");
        assert_eq!(m["additional_info"]["duration_ms"], 200_000);
        assert_eq!(m["additional_info"]["media_player"], "Mochy");
        assert!(p["payload"][0].get("listened_at").is_none());
    }

    #[test]
    fn scrobble_shapes() {
        let one = scrobble_payload(&[(t(None, None), 100)]);
        assert_eq!(one["listen_type"], "single");
        assert_eq!(one["payload"][0]["listened_at"], 100);
        let m = &one["payload"][0]["track_metadata"];
        assert!(m.get("release_name").is_none(), "no album, no release_name");
        assert!(m["additional_info"].get("duration_ms").is_none());
        let two = scrobble_payload(&[(t(Some(" "), Some(0)), 1), (t(None, Some(90)), 2)]);
        assert_eq!(two["listen_type"], "import");
        assert_eq!(two["payload"].as_array().unwrap().len(), 2);
        assert!(two["payload"][0]["track_metadata"].get("release_name").is_none(), "blank album left out");
        assert_eq!(two["payload"][1]["track_metadata"]["additional_info"]["duration_ms"], 90_000);
        assert_eq!(feedback_payload("abc", true), json!({"recording_mbid": "abc", "score": 1}));
        assert_eq!(feedback_payload("abc", false)["score"], 0);
    }

    #[test]
    fn token_validation_replies() {
        assert_eq!(validate_reply(200, r#"{"code":200,"valid":true,"user_name":" me "}"#).unwrap(), "me");
        assert!(validate_reply(200, r#"{"code":200,"valid":false,"message":"Token invalid."}"#).unwrap_err().is_wrong_login());
        assert!(validate_reply(401, r#"{"error":"nope"}"#).unwrap_err().is_wrong_login());
        let busy = validate_reply(503, "<html>").unwrap_err();
        assert!(busy.is_temporary());
        assert!(!busy.is_wrong_login());
    }

    #[test]
    fn submit_errors_map_to_queue_rules() {
        assert!(error_for(401, r#"{"code":401,"error":"Invalid authorization token."}"#).is_signed_out());
        let bad = error_for(400, r#"{"code":400,"error":"bad listen"}"#);
        assert!(bad.is_rejected());
        assert_eq!(bad.message, "bad listen");
        assert!(error_for(413, "").is_rejected());
        assert!(error_for(429, "").is_temporary());
        assert!(error_for(500, "").is_temporary());
        assert_eq!(parse_recording_mbid(r#"{"recording_mbid":"m-1","recording_name":"x"}"#).as_deref(), Some("m-1"));
        assert_eq!(parse_recording_mbid("{}"), None);
    }
}
