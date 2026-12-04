//! Monochrome (port of Android `MonochromeModule.kt`): lossless FLAC from
//! monochrome's own track streamer (`tracks.monochrome.st`), and from any
//! server people add off a Monochrome site. A song is searched by its first
//! artist + core title, matched with the track matcher, and its file's first
//! 42 bytes are read: it has to open as FLAC, and its STREAMINFO tells the
//! bit depth and sample rate.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Found, Http, Memory, Resolve, USER_AGENT, enc, json_str};
use crate::guard::is_safe_remote_url;
use crate::matcher;
use crate::web::{CatalogTrack, ModuleStream, StreamKind, TrackQuery};

pub const DEFAULT_SERVER_URL: &str = "https://tracks.monochrome.st";
/// The registry value the added servers are kept under (JSON).
pub const SERVERS_KEY: &str = "servers";
const SEARCH_LIMIT: u32 = 8;
const MAX_SCRIPTS: usize = 4;
const MAX_CANDIDATES: usize = 8;
const HEAD_BYTES: usize = 42;

/// The two kinds of server Monochrome sites play from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// Its own track streamer (`/search/tracks`, `/track/{id}`).
    Streamer,
    /// The audio relay some forks run (`/search`, `/s/{id}`).
    Relay,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    pub url: String,
    pub kind: Kind,
    pub name: String,
}

pub fn default_server() -> Server {
    Server { url: DEFAULT_SERVER_URL.into(), kind: Kind::Streamer, name: "tracks.monochrome.st".into() }
}

/// The servers people added (kept in the module's values).
pub fn added_servers(values: &BTreeMap<String, String>) -> Vec<Server> {
    values
        .get(SERVERS_KEY)
        .and_then(|t| serde_json::from_str::<Vec<Server>>(t).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|s| is_safe_remote_url(&s.url))
        .collect()
}

/// Every server, the added ones first since they were added for a reason.
pub fn servers(values: &BTreeMap<String, String>) -> Vec<Server> {
    let mut all = added_servers(values);
    all.retain(|s| s.url != DEFAULT_SERVER_URL);
    all.push(default_server());
    all
}

pub fn servers_value(added: &[Server]) -> String {
    serde_json::to_string(added).unwrap_or_else(|_| "[]".into())
}

/// Why a pasted server link wasn't added (Android `ServerProblem`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerProblem {
    NotALink,
    Unreachable,
    NotAServer,
    AlreadyAdded,
}

/// What a FLAC file's STREAMINFO says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlacInfo {
    pub bits_per_sample: u32,
    pub sample_rate: u32,
}

impl FlacInfo {
    pub fn hi_res(&self) -> bool {
        self.bits_per_sample > 16 || self.sample_rate > 48_000
    }

    pub fn short_label(&self) -> &'static str {
        if self.hi_res() { "Hi-Res FLAC" } else { "FLAC" }
    }

    pub fn label(&self) -> String {
        let rate = if self.sample_rate % 1000 == 0 { format!("{}", self.sample_rate / 1000) } else { format!("{:.1}", self.sample_rate as f64 / 1000.0) };
        format!("{} · {}-bit / {rate} kHz", self.short_label(), self.bits_per_sample)
    }
}

/// "fLaC", then the STREAMINFO block: 4 bytes of header, then (after the
/// block and frame sizes, 10 bytes) 20 bits of sample rate, 3 of channels − 1,
/// 5 of bits per sample − 1. `None` when it isn't FLAC at all.
pub fn flac_info(bytes: &[u8]) -> Option<FlacInfo> {
    if bytes.len() < 4 || &bytes[..4] != b"fLaC" {
        return None;
    }
    let cd = FlacInfo { bits_per_sample: 16, sample_rate: 44_100 };
    if bytes.len() < 4 + 4 + 18 {
        return Some(cd);
    }
    let b = &bytes[8..26];
    let rate = ((b[10] as u32) << 12) | ((b[11] as u32) << 4) | ((b[12] as u32) >> 4);
    let bits = ((((b[12] as u32) & 0x01) << 4) | ((b[13] as u32) >> 4)) + 1;
    Some(if (8_000..=768_000).contains(&rate) && (8..=32).contains(&bits) { FlacInfo { bits_per_sample: bits, sample_rate: rate } } else { cd })
}

fn json_headers() -> Vec<(&'static str, String)> {
    vec![("Accept", "application/json".into()), ("User-Agent", USER_AGENT.into())]
}

// the relay only answers clients that say which version of its api they speak
fn relay_headers() -> Vec<(&'static str, String)> {
    let mut h = json_headers();
    h.push(("X-Relay-Client", "relay/2".into()));
    h
}

fn stream_headers() -> Vec<(String, String)> {
    vec![("User-Agent".into(), USER_AGENT.into())]
}

fn duration_ms(v: Option<&Value>) -> Option<u64> {
    // the streamer gives milliseconds; older answers gave seconds
    let d = match v? {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse().ok()?,
        _ => return None,
    };
    (d > 0.0).then(|| if d > 10_000.0 { d as u64 } else { (d * 1000.0) as u64 })
}

/// The streamer's `/search/tracks` answer.
pub fn tracks_in(text: &str) -> Vec<CatalogTrack> {
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    let Some(Value::Array(tracks)) = root.get("tracks") else { return Vec::new() };
    tracks
        .iter()
        .filter_map(|t| {
            let o = t.as_object()?;
            if o.get("playable").and_then(Value::as_bool) == Some(false) {
                return None;
            }
            let id = json_str(o, "trackId").or_else(|| json_str(o, "id"))?;
            let artists: Vec<String> = o.get("artistNames").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default();
            Some(CatalogTrack {
                id,
                title: json_str(o, "title")?,
                artist: artists.join(", "),
                album: json_str(o, "albumTitle").or_else(|| json_str(o, "releaseTitle")),
                duration_ms: duration_ms(o.get("duration")),
                isrc: json_str(o, "isrc"),
                cover: json_str(o, "artwork").filter(|u| is_safe_remote_url(u)),
                ..Default::default()
            })
        })
        .collect()
}

static RELAY_ARTIST_JOIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(^|[^ ])&([^ ]|$)").unwrap());

/// A bare `&` between artists, so a name like "Simon & Garfunkel" keeps its spaced one.
fn split_relay_artists(line: &str) -> String {
    // (Android splits on `(?<! )&(?! )`; Rust's regex has no look-around)
    let marked = RELAY_ARTIST_JOIN.replace_all(line, "$1\u{1}$2");
    let marked = RELAY_ARTIST_JOIN.replace_all(&marked, "$1\u{1}$2");
    marked.split('\u{1}').map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")
}

/// The relay's `/search` answer: every artist on one line joined by a bare `&`, and seconds.
pub fn relay_tracks_in(text: &str) -> Vec<CatalogTrack> {
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    let Some(Value::Array(rows)) = root.get("data") else { return Vec::new() };
    rows.iter()
        .filter_map(|t| {
            let o = t.as_object()?;
            Some(CatalogTrack {
                id: json_str(o, "id")?,
                title: json_str(o, "title")?,
                artist: split_relay_artists(&json_str(o, "artist").unwrap_or_default()),
                album: json_str(o, "album").filter(|a| !a.trim().is_empty()),
                duration_ms: duration_ms(o.get("duration")),
                isrc: json_str(o, "isrc"),
                ..Default::default()
            })
        })
        .collect()
}

fn search_request(server: &Server, query: &str, limit: u32) -> (String, Vec<(&'static str, String)>) {
    match server.kind {
        Kind::Streamer => (format!("{}/search/tracks?q={}&limit={limit}", server.url, enc(query)), json_headers()),
        Kind::Relay => (format!("{}/search?q={}&n={limit}", server.url, enc(query)), relay_headers()),
    }
}

fn tracks_of(kind: Kind, text: &str) -> Vec<CatalogTrack> {
    match kind {
        Kind::Streamer => tracks_in(text),
        Kind::Relay => relay_tracks_in(text),
    }
}

fn origin_of(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    let host = u.host_str()?;
    Some(match u.port() {
        Some(p) => format!("{}://{host}:{p}", u.scheme()),
        None => format!("{}://{host}", u.scheme()),
    })
}

fn host_of(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default()
}

/// Monochrome with its servers, the network and its memory.
pub struct Monochrome<'a, H: Http> {
    pub http: &'a H,
    pub servers: Vec<Server>,
    pub mem: &'a Memory<CatalogTrack>,
}

impl<H: Http> Monochrome<'_, H> {
    /// Whether any server is worth asking now (Android: signed in unless every server is down).
    pub fn usable(&self) -> bool {
        self.servers.iter().any(|s| self.mem.down_reason(&s.url).is_none())
    }

    /// Why the module is being passed over, when every server is down.
    pub fn down_reason(&self) -> Option<String> {
        if self.usable() { None } else { self.servers.first().and_then(|s| self.mem.down_reason(&s.url)) }
    }

    // a server that just failed waits its turn, unless every one of them did
    fn usable_servers(&self) -> Vec<&Server> {
        let up: Vec<&Server> = self.servers.iter().filter(|s| self.mem.down_reason(&s.url).is_none()).collect();
        if up.is_empty() { self.servers.iter().collect() } else { up }
    }

    /// Find `q` and its FLAC stream on the first server that has it.
    pub async fn resolve(&self, q: &TrackQuery) -> Resolve {
        let mut result = Resolve::NotFound("Not on Monochrome".into());
        for server in self.usable_servers() {
            result = self.resolve_on(server, q).await;
            if matches!(result, Resolve::Found(_)) {
                return result;
            }
        }
        result
    }

    async fn resolve_on(&self, server: &Server, q: &TrackQuery) -> Resolve {
        let key = format!("{}|{}|{}", server.url, q.title, q.artists.join(","));
        if self.mem.missed_recently(&key) {
            return Resolve::NotFound("Not on Monochrome".into());
        }
        let found = match self.mem.matched(&key) {
            Some(t) => t,
            None => {
                let query = format!("{} {}", q.artists.first().map(String::as_str).unwrap_or(""), matcher::core(&q.title)).trim().to_owned();
                let (url, headers) = search_request(server, &query, SEARCH_LIMIT);
                let answer = match self.http.get(&url, &headers, 2 * 1024 * 1024).await {
                    Ok(a) => a,
                    Err(e) => {
                        let reason = format!("{} didn't answer", server.name);
                        tracing::info!(server = %server.url, "monochrome: {reason} ({e})");
                        self.mem.mark_down(&server.url, reason.clone());
                        return Resolve::Unavailable(reason);
                    }
                };
                if !answer.ok() {
                    return Resolve::Unavailable(format!("{} answered {}", server.name, answer.status));
                }
                self.mem.clear_down(&server.url);
                let Some((_, best)) = matcher::ranked_scored(q, &tracks_of(server.kind, &answer.text())).into_iter().next() else {
                    self.mem.miss(&key);
                    return Resolve::NotFound("No matching recording on Monochrome".into());
                };
                self.mem.remember(&key, best.clone());
                best
            }
        };
        match self.open_flac(server, &found.id).await {
            Ok(stream) => {
                let confidence = matcher::score(q, &found);
                Resolve::Found(Box::new(Found { track: found, stream, confidence }))
            }
            Err(why) => Resolve::Unavailable(why),
        }
    }

    /// The stream of a track id (a song from a Monochrome search), from the first server that has it.
    pub async fn stream_of(&self, id: &str) -> Result<ModuleStream, String> {
        let mut last = "Monochrome gave no stream".to_owned();
        for server in self.usable_servers() {
            match self.open_flac(server, id).await {
                Ok(s) => return Ok(s),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    // a stream that doesn't answer (the streamer sometimes hangs) leaves the server alone for a while,
    // so the songs after it go straight to the next server or YouTube instead of each waiting out a timeout
    fn stream_unreachable(&self, server: &Server, e: crate::guard::FetchError) -> String {
        let reason = format!("{} didn't answer", server.name);
        tracing::info!(server = %server.url, "monochrome: stream {reason} ({e})");
        self.mem.mark_down(&server.url, reason.clone());
        reason
    }

    // the head of the file: it should open as flac, and its streaminfo says how fine it is
    async fn open_flac(&self, server: &Server, id: &str) -> Result<ModuleStream, String> {
        let range = ("Range", format!("bytes=0-{}", HEAD_BYTES - 1));
        let (url, head) = match server.kind {
            Kind::Streamer => {
                let url = format!("{}/track/{id}", server.url);
                let headers = vec![("User-Agent", USER_AGENT.to_owned()), range];
                match self.http.get(&url, &headers, HEAD_BYTES).await {
                    Ok(a) if a.ok() => (url, a.body),
                    Ok(_) => return Err(format!("{} gave no stream", server.name)),
                    Err(e) => return Err(self.stream_unreachable(server, e)),
                }
            }
            // the relay finds the file on the first ask and hands back a link of its own, which plays without the relay's header
            Kind::Relay => {
                let mut headers = relay_headers();
                headers.push(range);
                let asked = format!("{}/s/{}?q=flac", server.url, enc(id));
                let origin = origin_of(&server.url).unwrap_or_default();
                match self.http.get(&asked, &headers, HEAD_BYTES).await {
                    Ok(a) if a.ok() => match a.header("x-relay-stream").filter(|l| l.starts_with(&format!("{origin}/")) && is_safe_remote_url(l)) {
                        Some(link) => (link.to_owned(), a.body),
                        None => return Err(format!("{} gave no stream", server.name)),
                    },
                    Ok(_) => return Err(format!("{} gave no stream", server.name)),
                    Err(e) => return Err(self.stream_unreachable(server, e)),
                }
            }
        };
        let info = flac_info(&head).ok_or_else(|| "Monochrome's stream isn't FLAC".to_owned())?;
        Ok(ModuleStream {
            url,
            kind: StreamKind::File,
            codec: Some("FLAC".into()),
            quality_label: info.short_label().into(),
            sample_rate: Some(info.sample_rate),
            bit_depth: Some(info.bits_per_sample),
            headers: stream_headers(),
        })
    }

    /// Search the first server that answers (Search → "From modules").
    pub async fn search(&self, query: &str) -> Result<Vec<CatalogTrack>, String> {
        let mut last = "Monochrome didn't answer".to_owned();
        for server in self.usable_servers() {
            let (url, headers) = search_request(server, query, 20);
            match self.http.get(&url, &headers, 2 * 1024 * 1024).await {
                Ok(a) if a.ok() => {
                    self.mem.clear_down(&server.url);
                    return Ok(tracks_of(server.kind, &a.text()));
                }
                Ok(a) => last = format!("{} answered {}", server.name, a.status),
                Err(e) => {
                    last = format!("{} didn't answer ({e})", server.name);
                    self.mem.mark_down(&server.url, format!("{} didn't answer", server.name));
                }
            }
        }
        Err(last)
    }

    /// One small search per server ("Check server"): how many answer.
    pub async fn check(&self) -> (usize, usize) {
        let mut up = 0;
        for server in &self.servers {
            let (url, headers) = search_request(server, "test", 1);
            match self.http.get(&url, &headers, 256 * 1024).await {
                Ok(a) if a.ok() => {
                    self.mem.clear_down(&server.url);
                    up += 1;
                }
                other => {
                    let code = other.map(|a| a.status.to_string()).unwrap_or_else(|_| "offline".into());
                    self.mem.mark_down(&server.url, format!("{} didn't answer ({code})", server.name));
                }
            }
        }
        (up, self.servers.len())
    }

    // which kind of server answers a search at this link, if either does
    async fn identify(&self, base: &str) -> Option<Server> {
        for kind in [Kind::Streamer, Kind::Relay] {
            let server = Server { url: base.to_owned(), kind, name: host_of(base) };
            let (url, headers) = search_request(&server, "test", 1);
            if let Ok(a) = self.http.get(&url, &headers, 256 * 1024).await
                && a.ok()
                && answers_search(kind, &a.text())
            {
                return Some(server);
            }
        }
        None
    }

    /// A pasted link → the server behind it: a server's own link answers a
    /// search; a site's doesn't, so its scripts are read for the server it plays from.
    pub async fn find_server(&self, link: &str) -> Result<Server, ServerProblem> {
        let (base, origin) = link_parts(link).ok_or(ServerProblem::NotALink)?;
        let mut found = None;
        for candidate in [base.clone(), origin.clone()] {
            if found.is_none() && (candidate == base || base != origin) {
                found = self.identify(&candidate).await;
            }
        }
        let found = match found {
            Some(s) => s,
            None => {
                let page = self.http.get(&origin, &[("User-Agent", USER_AGENT.to_owned())], 1024 * 1024).await.map_err(|_| ServerProblem::Unreachable)?;
                if !page.ok() {
                    return Err(ServerProblem::NotAServer);
                }
                let mut s = self.server_in_site(&origin, &page.text()).await.ok_or(ServerProblem::NotAServer)?;
                s.name = host_of(&origin);
                s
            }
        };
        if self.servers.iter().any(|s| s.url == found.url) {
            return Err(ServerProblem::AlreadyAdded);
        }
        self.mem.clear_down(&found.url);
        Ok(found)
    }

    // a monochrome site names its server in its own scripts, so each server-looking link in them gets tried
    async fn server_in_site(&self, origin: &str, html: &str) -> Option<Server> {
        static SCRIPT_SRC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)<script[^>]+src=["']([^"']+)["']"#).unwrap());
        static SERVER_LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https://[a-z0-9-]+(?:\.[a-z0-9-]+)+").unwrap());
        let base = url::Url::parse(&format!("{origin}/")).ok()?;
        let scripts: Vec<String> = SCRIPT_SRC
            .captures_iter(html)
            .filter_map(|c| base.join(&c[1]).ok().map(|u| u.to_string()))
            .filter(|u| u.starts_with(&format!("{origin}/")))
            .take(MAX_SCRIPTS)
            .collect();
        let mut candidates: Vec<String> = Vec::new();
        for script in scripts {
            let Ok(a) = self.http.get(&script, &[("User-Agent", USER_AGENT.to_owned())], 4 * 1024 * 1024).await else { continue };
            if !a.ok() {
                continue;
            }
            for m in SERVER_LINK.find_iter(&a.text()) {
                let link = m.as_str().to_owned();
                let host = host_of(&link);
                if (host.starts_with("tracks.") || host.contains("relay")) && !candidates.contains(&link) {
                    candidates.push(link);
                }
            }
        }
        for link in candidates.into_iter().take(MAX_CANDIDATES) {
            if let Some(s) = self.identify(&link).await {
                return Some(s);
            }
        }
        None
    }
}

// a real search answer of that kind, not a web page or some other api that happens to say 200
fn answers_search(kind: Kind, text: &str) -> bool {
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(text) else { return false };
    root.get(if kind == Kind::Streamer { "tracks" } else { "data" }).is_some_and(Value::is_array)
}

/// A pasted link as its own base and its site's origin, spaces and a missing https:// forgiven.
fn link_parts(link: &str) -> Option<(String, String)> {
    let text = link.trim().replace(' ', "%20");
    if text.is_empty() {
        return None;
    }
    let text = if text.contains("://") { text } else { format!("https://{text}") };
    if !is_safe_remote_url(&text) {
        return None;
    }
    let u = url::Url::parse(&text).ok()?;
    let origin = origin_of(&text)?;
    Some(((origin.clone() + u.path()).trim_end_matches('/').to_owned(), origin))
}

#[cfg(test)]
mod tests {
    use super::super::fake::{FakeHttp, answer, fixture};
    use super::*;
    use crate::guard::{Answer, FetchError};

    // the real first 42 bytes of Eastside's FLAC from tracks.monochrome.st (Android test)
    const EASTSIDE_HEAD: [u8; 42] = [
        0x66, 0x4c, 0x61, 0x43, 0x00, 0x00, 0x00, 0x22, 0x04, 0x80, 0x04, 0x80, 0x00, 0x00, 0x0e, 0x00, 0x11, 0x2d, 0x0a, 0xc4, 0x42, 0xf0, 0x00, 0x74,
        0xf3, 0xbf, 0xdc, 0xee, 0xc0, 0x89, 0xf2, 0x89, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];

    // as YouTube names it: no "(with Halsey & Khalid)", a second off
    fn eastside() -> TrackQuery {
        TrackQuery { title: "Eastside".into(), artists: vec!["benny blanco".into(), "Halsey".into(), "Khalid".into()], duration_secs: Some(173), ..Default::default() }
    }

    fn default_route(url: &str) -> Result<Answer, FetchError> {
        if url.contains("/search/tracks?") {
            answer(200, fixture("search_eastside.json"))
        } else if url.contains("/track/") {
            answer(206, EASTSIDE_HEAD.to_vec())
        } else {
            answer(404, "")
        }
    }

    fn mono<'a>(http: &'a FakeHttp, mem: &'a Memory<CatalogTrack>, servers: Vec<Server>) -> Monochrome<'a, FakeHttp> {
        Monochrome { http, servers, mem }
    }

    fn found(r: Resolve) -> Found {
        match r {
            Resolve::Found(f) => *f,
            other => panic!("expected Found, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn finds_the_song_and_streams_its_flac() {
        let http = FakeHttp::new(|u, _| default_route(u));
        let mem = Memory::default();
        let f = found(mono(&http, &mem, vec![default_server()]).resolve(&eastside()).await);
        assert_eq!(f.stream.url, "https://tracks.monochrome.st/track/157948484734181376");
        assert_eq!(f.stream.kind, StreamKind::File);
        assert_eq!(f.stream.quality_label, "FLAC");
        assert_eq!(f.stream.codec.as_deref(), Some("FLAC"));
        assert_eq!((f.stream.sample_rate, f.stream.bit_depth), (Some(44_100), Some(16)));
        assert!(f.confidence >= matcher::MIN_SCORE);
        // searched as the web app does: artist first
        assert!(http.urls()[0].contains("q=benny%20blanco%20eastside"), "{:?}", http.urls());
        // the head is read with a range
        let log = http.log.lock().unwrap();
        assert!(log[1].1.iter().any(|(k, v)| k == "Range" && v == "bytes=0-41"));
    }

    #[test]
    fn streaminfo() {
        let info = flac_info(&EASTSIDE_HEAD).unwrap();
        assert_eq!((info.sample_rate, info.bits_per_sample), (44_100, 16));
        assert_eq!(info.label(), "FLAC · 16-bit / 44.1 kHz");
        // 96000 Hz, 2 channels, 24 bits
        let mut si = [0u8; 18];
        si[10] = 0x17;
        si[11] = 0x70;
        si[12] = (1 << 1) | ((23 >> 4) & 1);
        si[13] = (23 & 0x0f) << 4;
        let head: Vec<u8> = b"fLaC".iter().copied().chain([0, 0, 0, 0x22]).chain(si).collect();
        let info = flac_info(&head).unwrap();
        assert_eq!((info.sample_rate, info.bits_per_sample), (96_000, 24));
        assert_eq!(info.label(), "Hi-Res FLAC · 24-bit / 96 kHz");
        assert!(flac_info(b"<html").is_none());
        assert_eq!(flac_info(b"fLaC"), Some(FlacInfo { bits_per_sample: 16, sample_rate: 44_100 }));
    }

    #[tokio::test]
    async fn a_stream_that_hangs_passes_the_server_over() {
        let http = FakeHttp::new(|u, _| if u.contains("/track/") { Err(FetchError::Unreachable("timed out".into())) } else { default_route(u) });
        let mem = Memory::default();
        let m = mono(&http, &mem, vec![default_server()]);
        assert!(matches!(m.resolve(&eastside()).await, Resolve::Unavailable(_)));
        assert!(!m.usable(), "the next songs don't wait on it again");
    }

    #[tokio::test]
    async fn a_file_that_isnt_flac_isnt_played() {
        let http = FakeHttp::new(|u, _| if u.contains("/track/") { answer(200, "<html") } else { default_route(u) });
        let mem = Memory::default();
        assert!(matches!(mono(&http, &mem, vec![default_server()]).resolve(&eastside()).await, Resolve::Unavailable(_)));
    }

    #[tokio::test]
    async fn a_song_it_doesnt_have_is_a_miss_remembered() {
        let http = FakeHttp::new(|u, _| default_route(u));
        let mem = Memory::default();
        let m = mono(&http, &mem, vec![default_server()]);
        let other = TrackQuery { title: "Some Song Nobody Has".into(), artists: vec!["Nobody".into()], duration_secs: Some(200), ..Default::default() };
        assert!(matches!(m.resolve(&other).await, Resolve::NotFound(_)));
        let n = http.urls().len();
        assert!(matches!(m.resolve(&other).await, Resolve::NotFound(_)));
        assert_eq!(http.urls().len(), n, "no second search");
        // a match is remembered too: only the head is read again
        found(m.resolve(&eastside()).await);
        let n = http.urls().len();
        found(m.resolve(&eastside()).await);
        assert_eq!(http.urls().len(), n + 1);
    }

    #[tokio::test]
    async fn a_lookup_the_server_doesnt_answer_passes_the_module_over() {
        let http = FakeHttp::new(|_, _| Err(FetchError::Unreachable("timed out".into())));
        let mem = Memory::default();
        let m = mono(&http, &mem, vec![default_server()]);
        assert!(m.usable());
        assert!(matches!(m.resolve(&eastside()).await, Resolve::Unavailable(_)));
        assert!(!m.usable(), "every server down: playback passes it over for a while");
        assert!(m.down_reason().is_some());
        // a server answering 503 isn't down, just unavailable for this song
        let http = FakeHttp::new(|_, _| answer(503, ""));
        let mem = Memory::default();
        let m = mono(&http, &mem, vec![default_server()]);
        assert!(matches!(m.resolve(&eastside()).await, Resolve::Unavailable(_)));
        assert!(m.usable());
        assert_eq!(m.check().await, (0, 1));
        assert!(!m.usable());
    }

    // the audio relay indiachrome plays from, as it answered on 2026-11-01
    const RELAY_SEARCH: &str = r#"{"data":[{"id":"r1","title":"Eastside","artist":"benny blanco&Halsey&Khalid","album":"Eastside","duration":173,"subtitle":""}]}"#;

    fn relay(url: &str, headers: &[(&str, String)]) -> Option<Result<Answer, FetchError>> {
        if !url.starts_with("https://audio-relay.example.dev") {
            return None;
        }
        // like the real one, it turns away anyone who doesn't say which api it speaks
        if !headers.iter().any(|(k, v)| *k == "X-Relay-Client" && v == "relay/2") {
            return Some(answer(404, r#"{"error":"not found"}"#));
        }
        Some(if url.contains("/search?") {
            answer(200, RELAY_SEARCH)
        } else if url.contains("/s/r1?q=flac") {
            Ok(Answer { status: 206, headers: vec![("x-relay-stream".into(), "https://audio-relay.example.dev/s/token".into())], body: EASTSIDE_HEAD.to_vec() })
        } else {
            answer(404, "")
        })
    }

    #[tokio::test]
    async fn a_relay_server_plays_from_the_link_it_hands_back() {
        let http = FakeHttp::new(|u, h| relay(u, h).unwrap_or_else(|| default_route(u)));
        let mem = Memory::default();
        let m = mono(&http, &mem, vec![default_server()]);
        let server = m.find_server("audio-relay.example.dev").await.unwrap();
        assert_eq!((server.url.as_str(), server.kind), ("https://audio-relay.example.dev", Kind::Relay));
        let m = mono(&http, &mem, vec![server, default_server()]);
        let f = found(m.resolve(&eastside()).await);
        assert_eq!(f.stream.url, "https://audio-relay.example.dev/s/token");
        assert_eq!(f.track.artist, "benny blanco, Halsey, Khalid");
    }

    // a monochrome fork: a page that answers every path with itself, and a script naming its relay
    fn site(url: &str, headers: &[(&str, String)]) -> Result<Answer, FetchError> {
        if let Some(r) = relay(url, headers) {
            return r;
        }
        if url == "https://fork.example.dev/assets/index-abc.js" {
            return answer(200, r#"const a="https://fonts.googleapis.com",b="https://audio-relay.example.dev",c="https://canvas-relay.example.dev";"#);
        }
        if url.starts_with("https://fork.example.dev") {
            return answer(200, r#"<!doctype html><html><head><script type="module" crossorigin src="./assets/index-abc.js"></script></head></html>"#);
        }
        if url.starts_with("https://plain.example.dev") {
            return answer(200, "<html>hi</html>");
        }
        default_route(url)
    }

    #[tokio::test]
    async fn a_site_link_finds_the_server_its_scripts_name() {
        let http = FakeHttp::new(site);
        let mem = Memory::default();
        let m = mono(&http, &mem, vec![default_server()]);
        let s = m.find_server("https://fork.example.dev/search/what%20if%20i%20call").await.unwrap();
        assert_eq!(s, Server { url: "https://audio-relay.example.dev".into(), kind: Kind::Relay, name: "fork.example.dev".into() });
        // kept in the module's values, read back after a restart, added ones first
        let mut values = BTreeMap::new();
        values.insert(SERVERS_KEY.to_owned(), servers_value(std::slice::from_ref(&s)));
        assert_eq!(servers(&values), vec![s.clone(), default_server()]);
        let m = mono(&http, &mem, servers(&values));
        assert_eq!(m.find_server("fork.example.dev").await, Err(ServerProblem::AlreadyAdded));
        assert_eq!(m.find_server("plain.example.dev").await, Err(ServerProblem::NotAServer));
        assert_eq!(m.find_server("   ").await, Err(ServerProblem::NotALink));
        assert_eq!(m.find_server("https://127.0.0.1/").await, Err(ServerProblem::NotALink));
    }

    #[tokio::test]
    async fn while_one_server_is_down_the_next_one_plays() {
        let http = FakeHttp::new(|u, h| if u.contains("audio-relay") { Err(FetchError::Unreachable("timed out".into())) } else { relay(u, h).unwrap_or_else(|| default_route(u)) });
        let mem = Memory::default();
        let relay_server = Server { url: "https://audio-relay.example.dev".into(), kind: Kind::Relay, name: "relay".into() };
        let m = mono(&http, &mem, vec![relay_server, default_server()]);
        let f = found(m.resolve(&eastside()).await);
        assert_eq!(f.stream.url, "https://tracks.monochrome.st/track/157948484734181376");
        assert!(m.usable());
    }

    #[test]
    fn search_answers() {
        let t = tracks_in(&fixture("search_eastside.json"));
        assert_eq!(t.len(), 3);
        assert_eq!(t[0].id, "157948484734181376");
        assert_eq!(t[0].title, "Eastside (with Halsey & Khalid)");
        assert_eq!(t[0].artist, "benny blanco, Halsey, Khalid");
        assert_eq!(t[0].duration_ms, Some(173_799));
        assert_eq!(t[0].isrc.as_deref(), Some("USUM71809132"));
        assert!(t[0].cover.as_deref().is_some_and(|c| c.starts_with("https://tracks.monochrome.st/proxy/")));
        // milliseconds and seconds both read right; unplayable ones are left out
        let t = tracks_in(r#"{"tracks":[{"trackId":"1","title":"A","artistNames":["X"],"duration":173799},{"trackId":"2","title":"B","artistNames":["X"],"duration":174},{"trackId":"3","title":"C","playable":false}]}"#);
        assert_eq!(t.iter().map(|t| t.duration_ms).collect::<Vec<_>>(), [Some(173_799), Some(174_000)]);
        assert_eq!(split_relay_artists("Simon & Garfunkel&Someone"), "Simon & Garfunkel, Someone");
        assert_eq!(split_relay_artists("a&b&c"), "a, b, c");
    }

    #[tokio::test]
    async fn stream_of_a_search_result() {
        let http = FakeHttp::new(|u, _| default_route(u));
        let mem = Memory::default();
        let m = mono(&http, &mem, vec![default_server()]);
        assert_eq!(m.stream_of("42").await.unwrap().url, "https://tracks.monochrome.st/track/42");
        assert_eq!(m.search("eastside").await.unwrap().len(), 3);
    }
}
