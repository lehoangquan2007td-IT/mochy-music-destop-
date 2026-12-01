//! BotGuard / PoToken plumbing (port of Android `potoken/JavaScriptUtil.kt`
//! and the network half of `PoTokenWebView.kt`).
//!
//! The two BotGuard service calls (`jnn/v1/Create`, `jnn/v1/GenerateIT`) are
//! made here, from Rust: the helper's WebView has no network access at all
//! (Android's `blockNetworkLoads = true`). The helper only runs the BotGuard
//! program and the minter.

use base64::Engine;
use serde_json::{Value, json};

pub const CREATE_URL: &str = "https://www.youtube.com/api/jnn/v1/Create";
pub const GENERATE_IT_URL: &str = "https://www.youtube.com/api/jnn/v1/GenerateIT";
/// Public web API key and request key BotGuard uses for YouTube (same as Android/NewPipe).
pub const GOOGLE_API_KEY: &str = "AIzaSyDyT5W0Jh49F30Pqqtyfdf7pDLFKLJoAnw";
pub const REQUEST_KEY: &str = "O43z0dpjhgX20SCx4KAo";
pub const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.3";

/// The two tokens of one minting cycle (Android `PoTokenResult`).
#[derive(Clone, PartialEq, Eq)]
pub struct PoTokens {
    /// Minted from the session id (visitor data / data sync id); sent in the
    /// player request's `serviceIntegrityDimensions.poToken`.
    pub player: String,
    /// Minted from the video id; appended to every stream URL as `pot=`.
    pub streaming: String,
}

impl std::fmt::Debug for PoTokens {
    // Tokens never end up in logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PoTokens {{ player: {} chars, streaming: {} chars }}", self.player.len(), self.streaming.len())
    }
}

fn b64_decode_loose(s: &str) -> Option<Vec<u8>> {
    let s: String = s
        .chars()
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            '.' => '=',
            c => c,
        })
        .collect();
    let trimmed = s.trim_end_matches('=');
    base64::engine::general_purpose::STANDARD_NO_PAD.decode(trimmed).ok()
}

/// Turn the `jnn/v1/Create` answer into the object `runBotGuard` expects
/// (Android `parseChallengeData`).
pub fn parse_challenge(raw: &str) -> Result<Value, String> {
    let scrambled: Value = serde_json::from_str(raw).map_err(|e| format!("challenge json: {e}"))?;
    let arr = scrambled.as_array().ok_or("challenge: not an array")?;
    let data: Vec<Value> = if let Some(s) = arr.get(1).and_then(Value::as_str) {
        let bytes = b64_decode_loose(s).ok_or("challenge: bad base64")?;
        let text: Vec<u8> = bytes.iter().map(|b| b.wrapping_add(97)).collect();
        let text = String::from_utf8(text).map_err(|_| "challenge: bad descrambled text")?;
        serde_json::from_str::<Value>(&text)
            .map_err(|e| format!("challenge descrambled json: {e}"))?
            .as_array()
            .cloned()
            .ok_or("challenge: descrambled not an array")?
    } else {
        arr.first().and_then(Value::as_array).cloned().ok_or("challenge: no data")?
    };
    let first_string = |v: Option<&Value>| -> Value {
        v.and_then(Value::as_array)
            .and_then(|a| a.iter().find(|x| x.is_string()))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let field = |i: usize| data.get(i).cloned().unwrap_or(Value::Null);
    Ok(json!({
        "messageId": field(0),
        "interpreterJavascript": {
            "privateDoNotAccessOrElseSafeScriptWrappedValue": first_string(data.get(1)),
            "privateDoNotAccessOrElseTrustedResourceUrlWrappedValue": first_string(data.get(2)),
        },
        "interpreterHash": field(3),
        "program": field(4),
        "globalName": field(5),
        "clientExperimentsStateBlob": field(7),
    }))
}

/// `jnn/v1/GenerateIT` answer → (integrity token bytes, lifetime in seconds).
pub fn parse_integrity_token(raw: &str) -> Result<(Vec<u8>, u64), String> {
    let v: Value = serde_json::from_str(raw).map_err(|e| format!("integrity json: {e}"))?;
    let token = v.get(0).and_then(Value::as_str).ok_or("integrity: no token")?;
    let bytes = b64_decode_loose(token).ok_or("integrity: bad base64")?;
    let secs = v.get(1).and_then(|x| x.as_u64().or_else(|| x.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0);
    Ok((bytes, secs))
}

/// Minted token bytes → the URL-safe base64 YouTube expects (Android `u8ToBase64`).
pub fn token_to_base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE.encode(bytes)
}

async fn botguard_post(http: &reqwest::Client, url: &str, body: String) -> Result<String, String> {
    let resp = http
        .post(url)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/json")
        .header("Content-Type", "application/json+protobuf")
        .header("x-goog-api-key", GOOGLE_API_KEY)
        .header("x-user-agent", "grpc-web-javascript/0.1")
        .timeout(std::time::Duration::from_secs(15))
        .body(body)
        .send()
        .await
        .map_err(|e| format!("botguard request: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("botguard request: HTTP {}", resp.status()));
    }
    resp.text().await.map_err(|e| format!("botguard request: {e}"))
}

/// `jnn/v1/Create` → challenge object for `bg_run`.
pub async fn fetch_challenge(http: &reqwest::Client) -> Result<Value, String> {
    let raw = botguard_post(http, CREATE_URL, json!([REQUEST_KEY]).to_string()).await?;
    parse_challenge(&raw)
}

/// `jnn/v1/GenerateIT` with the BotGuard response → integrity token + lifetime.
pub async fn fetch_integrity_token(http: &reqwest::Client, botguard_response: &str) -> Result<(Vec<u8>, u64), String> {
    let raw = botguard_post(http, GENERATE_IT_URL, json!([REQUEST_KEY, botguard_response]).to_string()).await?;
    parse_integrity_token(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scramble(text: &str) -> String {
        let bytes: Vec<u8> = text.bytes().map(|b| b.wrapping_sub(97)).collect();
        base64::engine::general_purpose::URL_SAFE.encode(bytes)
    }

    #[test]
    fn plain_challenge() {
        let raw = r#"[["msg1",["js:interp"],null,"ihash","PROGRAM","gName",null,"blob"]]"#;
        let c = parse_challenge(raw).unwrap();
        assert_eq!(c["messageId"], "msg1");
        assert_eq!(c["interpreterJavascript"]["privateDoNotAccessOrElseSafeScriptWrappedValue"], "js:interp");
        assert!(c["interpreterJavascript"]["privateDoNotAccessOrElseTrustedResourceUrlWrappedValue"].is_null());
        assert_eq!(c["interpreterHash"], "ihash");
        assert_eq!(c["program"], "PROGRAM");
        assert_eq!(c["globalName"], "gName");
        assert_eq!(c["clientExperimentsStateBlob"], "blob");
    }

    #[test]
    fn scrambled_challenge() {
        let inner = r#"["m2",[null,"code();"],["//url"],"h","P","G",0,"B"]"#;
        let raw = json!([null, scramble(inner)]).to_string();
        let c = parse_challenge(&raw).unwrap();
        assert_eq!(c["messageId"], "m2");
        assert_eq!(c["interpreterJavascript"]["privateDoNotAccessOrElseSafeScriptWrappedValue"], "code();");
        assert_eq!(c["interpreterJavascript"]["privateDoNotAccessOrElseTrustedResourceUrlWrappedValue"], "//url");
        assert_eq!(c["globalName"], "G");
        assert!(parse_challenge("{}").is_err());
        assert!(parse_challenge("[null, \"%%%\"]").is_err());
    }

    #[test]
    fn integrity_and_token_encoding() {
        let raw = json!([base64::engine::general_purpose::URL_SAFE.encode([1u8, 2, 250, 255]), 43200, 3600]).to_string();
        let (bytes, secs) = parse_integrity_token(&raw).unwrap();
        assert_eq!(bytes, vec![1, 2, 250, 255]);
        assert_eq!(secs, 43200);
        assert_eq!(token_to_base64(&[251, 255, 190]), "-_--");
        assert_eq!(token_to_base64(&[1]), "AQ==");
        assert!(parse_integrity_token("[]").is_err());
    }

    #[test]
    fn tokens_are_not_printed() {
        let t = PoTokens { player: "secretA".into(), streaming: "secretBB".into() };
        let s = format!("{t:?}");
        assert!(!s.contains("secret"));
        assert!(s.contains("7 chars") && s.contains("8 chars"));
    }
}
