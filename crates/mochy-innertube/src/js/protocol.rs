//! JSON-lines protocol between mochy-innertube and `mochy-signin --js-helper`.
//!
//! One JSON object per line on the helper's stdin (requests) and stdout
//! (responses/events):
//!
//! ```text
//! → {"id":1,"op":"ping"}
//! → {"id":2,"op":"load_player","hash":"0004de42","path":"C:\\…\\player_0004de42.js"}
//! → {"id":3,"op":"solve","hash":"0004de42","sig":["…"],"n":["…"]}
//! → {"id":4,"op":"bg_run","challenge":{…}}
//! → {"id":5,"op":"bg_minter","integrity_token":[12,34,…]}
//! → {"id":6,"op":"bg_mint","identifier":"CgtABC…"}
//! → {"id":7,"op":"quit"}
//! ← {"event":"ready"}
//! ← {"id":1,"ok":true,"result":"pong"}
//! ← {"id":3,"ok":true,"result":{"sig":{"in":"out"},"n":{"in":"out"}}}
//! ← {"id":4,"ok":false,"error":"…"}
//! ```
//!
//! The helper host forwards every request except `quit` (and the file read
//! of `load_player`) unchanged into its page script; the page answers through
//! the WebView message channel and the host prints the answer as one line.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Command-line switch that starts `mochy-signin` as the JS helper.
pub const HELPER_SWITCH: &str = "--js-helper";
/// Largest player script the helper agrees to load.
pub const MAX_PLAYER_JS_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    Ping,
    /// Load (and preprocess with the yt-dlp/ejs solver) the cached player script.
    LoadPlayer { hash: String, path: String },
    /// Solve signature and `n` challenges with the loaded player `hash`.
    Solve {
        hash: String,
        #[serde(default)]
        sig: Vec<String>,
        #[serde(default)]
        n: Vec<String>,
    },
    /// Run the BotGuard challenge from `jnn/v1/Create`; answers `{"botguard_response": "…"}`.
    BgRun { challenge: Value },
    /// Create the PoToken minter from the `GenerateIT` integrity token bytes.
    BgMinter { integrity_token: Vec<u8> },
    /// Mint one PoToken bound to `identifier`; answers `{"token": [bytes]}`.
    BgMint { identifier: String },
    Quit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    #[serde(flatten)]
    pub op: Op,
}

impl Request {
    /// One protocol line (no trailing newline).
    pub fn encode(&self) -> String {
        serde_json::to_string(self).expect("request serializes")
    }

    pub fn decode(line: &str) -> Result<Self, String> {
        serde_json::from_str(line.trim()).map_err(|e| format!("bad request: {e}"))
    }
}

/// A line from the helper: an answer to request `id`, or an `event`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Response {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    #[serde(default)]
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub result: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Response {
    pub fn ok(id: u64, result: Value) -> Self {
        Self { id: Some(id), ok: true, result, ..Default::default() }
    }

    pub fn err(id: u64, error: impl Into<String>) -> Self {
        Self { id: Some(id), ok: false, error: Some(error.into()), ..Default::default() }
    }

    pub fn event(name: &str) -> Self {
        Self { event: Some(name.to_string()), ..Default::default() }
    }

    pub fn encode(&self) -> String {
        serde_json::to_string(self).expect("response serializes")
    }

    pub fn decode(line: &str) -> Result<Self, String> {
        serde_json::from_str(line.trim()).map_err(|e| format!("bad response: {e}"))
    }

    /// `Ok(result)` or `Err(error)`.
    pub fn into_result(self) -> Result<Value, String> {
        if self.ok { Ok(self.result) } else { Err(self.error.unwrap_or_else(|| "helper error".into())) }
    }
}

/// Answer of `solve`: input → output per challenge kind.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Solved {
    #[serde(default)]
    pub sig: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub n: std::collections::HashMap<String, String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn requests_round_trip() {
        let reqs = [
            Request { id: 1, op: Op::Ping },
            Request { id: 2, op: Op::LoadPlayer { hash: "0004de42".into(), path: r"C:\c\player_0004de42.js".into() } },
            Request { id: 3, op: Op::Solve { hash: "h".into(), sig: vec!["s1".into()], n: vec!["n1".into(), "n2".into()] } },
            Request { id: 4, op: Op::BgRun { challenge: json!({"program": "p", "globalName": "g"}) } },
            Request { id: 5, op: Op::BgMinter { integrity_token: vec![0, 1, 255] } },
            Request { id: 6, op: Op::BgMint { identifier: "CgtABC".into() } },
            Request { id: 7, op: Op::Quit },
        ];
        for r in reqs {
            let line = r.encode();
            assert!(!line.contains('\n'));
            assert_eq!(Request::decode(&line).unwrap(), r);
        }
    }

    #[test]
    fn request_wire_format() {
        let line = Request { id: 3, op: Op::Solve { hash: "h".into(), sig: vec![], n: vec!["a\"b".into()] } }.encode();
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v, json!({"id": 3, "op": "solve", "hash": "h", "sig": [], "n": ["a\"b"]}));
        assert_eq!(Request::decode(r#"{"id":9,"op":"solve","hash":"h"}"#).unwrap().op, Op::Solve { hash: "h".into(), sig: vec![], n: vec![] });
        assert_eq!(Request::decode(r#"{"id":1,"op":"quit"}"#).unwrap().op, Op::Quit);
        assert!(Request::decode(r#"{"id":1,"op":"rm -rf"}"#).is_err());
        assert!(Request::decode("not json").is_err());
    }

    #[test]
    fn responses_round_trip() {
        let ready = Response::decode(r#"{"event":"ready"}"#).unwrap();
        assert_eq!(ready.event.as_deref(), Some("ready"));
        assert_eq!(ready.id, None);
        assert_eq!(Response::decode(&Response::event("ready").encode()).unwrap(), ready);

        let ok = Response::decode(r#"{"id":3,"ok":true,"result":{"sig":{"a":"b"},"n":{"c":"d"}}}"#).unwrap();
        assert_eq!(ok.id, Some(3));
        let solved: Solved = serde_json::from_value(ok.clone().into_result().unwrap()).unwrap();
        assert_eq!(solved.sig["a"], "b");
        assert_eq!(solved.n["c"], "d");
        assert_eq!(Response::decode(&ok.encode()).unwrap(), ok);

        let err = Response::err(4, "boom");
        assert_eq!(Response::decode(&err.encode()).unwrap().into_result(), Err("boom".to_string()));
        assert_eq!(Response::ok(1, json!("pong")).into_result(), Ok(json!("pong")));
    }
}
