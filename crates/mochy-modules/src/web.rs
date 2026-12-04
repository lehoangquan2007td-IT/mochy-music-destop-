//! Web-service modules: plain GETs to the module's server, JSON back (port
//! of Android `WebModule.kt`, wiki `modules-web` / `modules-lyrics` /
//! `modules-metadata`). Every request carries `Accept: application/json`,
//! `User-Agent: Mochy` and the module's settings as query parameters; every
//! link it answers with is checked by the URL guard. Nothing it sends runs.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Map, Value};

use crate::guard::{self, FetchError};
use crate::manifest::Manifest;

const MAX_ANSWER_BYTES: usize = 2 * 1024 * 1024;
pub const LYRICS_TIMEOUT: Duration = Duration::from_secs(20);
pub const SONG_TIMEOUT: Duration = Duration::from_secs(12);

/// A song as Mochy asks about it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackQuery {
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration_secs: Option<u32>,
    pub isrc: Option<String>,
}

/// One song from a module's `/search`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CatalogTrack {
    pub id: String,
    pub title: String,
    /// Every credited artist as one line.
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
    pub isrc: Option<String>,
    /// Given in the search answer: no `/stream` call needed.
    pub stream_url: Option<String>,
    pub cover: Option<String>,
    pub atmos: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamKind {
    /// One file (progressive, ranges welcome).
    File,
    Hls,
    Dash,
}

/// A module's answer to `/stream/{id}`.
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleStream {
    pub url: String,
    pub kind: StreamKind,
    pub codec: Option<String>,
    pub quality_label: String,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u32>,
    /// Headers the media request needs (empty: Mochy's own).
    pub headers: Vec<(String, String)>,
}

/// A module's answer to `/metadata`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackMetadata {
    pub album: Option<String>,
    pub release_date: Option<String>,
    pub genres: Vec<String>,
    pub writers: Vec<String>,
    pub producers: Vec<String>,
    pub label: Option<String>,
    pub about: Option<String>,
    pub cover_url: Option<String>,
    pub isrc: Option<String>,
}

/// What a request to a module needs: who it is, where, and its settings.
#[derive(Debug, Clone)]
pub struct Target {
    pub id: String,
    pub name: String,
    pub base: String,
    pub manifest: Manifest,
    /// Picked setting values (defaults filled in by the caller or here).
    pub values: BTreeMap<String, String>,
}

/// Percent-encode a query value (`%20` for spaces, like Android).
pub fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn str_of(o: &Map<String, Value>, k: &str) -> Option<String> {
    o.get(k).and_then(crate::manifest::as_text).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn list_of(o: &Map<String, Value>, k: &str) -> Vec<String> {
    match o.get(k) {
        Some(Value::Array(a)) => a.iter().filter_map(crate::manifest::as_text).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).take(50).collect(),
        Some(Value::String(s)) => s.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).take(50).collect(),
        _ => Vec::new(),
    }
}

impl Target {
    /// Settings as query parameters: every declared setting with its value
    /// (or default), non-empty ones only.
    fn setting_params(&self) -> Vec<(String, String)> {
        self.manifest.current_values(&self.values).into_iter().filter(|(k, v)| !k.is_empty() && !v.is_empty()).collect()
    }

    /// `title=…&artist=…&album=…&duration=…&isrc=…&<settings>` (lyrics, metadata).
    pub fn song_params(&self, q: &TrackQuery) -> String {
        let mut parts = vec![format!("title={}", enc(&q.title)), format!("artist={}", enc(&q.artists.join(", ")))];
        if let Some(a) = &q.album {
            parts.push(format!("album={}", enc(a)));
        }
        if let Some(d) = q.duration_secs {
            parts.push(format!("duration={d}"));
        }
        if let Some(i) = &q.isrc {
            parts.push(format!("isrc={}", enc(i)));
        }
        for (k, v) in self.setting_params() {
            if !["title", "artist", "album", "duration", "isrc"].contains(&k.as_str()) {
                parts.push(format!("{}={}", enc(&k), enc(&v)));
            }
        }
        parts.join("&")
    }

    /// Settings plus the stream quality in the words the module declared
    /// (Android `paramsFor`; the desktop always asks for lossless, stereo).
    pub fn stream_params(&self) -> String {
        let mut params: Vec<(String, String)> = self.setting_params();
        let quality_key = self.manifest.setting("quality").map(|s| s.key.clone()).unwrap_or_else(|| "quality".into());
        params.retain(|(k, _)| k != &quality_key && !k.eq_ignore_ascii_case("atmos"));
        params.push((quality_key, self.quality_value()));
        if let Some(atmos) = self.manifest.setting("atmos") {
            let off = atmos.options.iter().map(|o| o.value.clone()).find(|v| {
                matches!(v.to_ascii_lowercase().as_str(), "off" | "0" | "false" | "no" | "none" | "never" | "stereo")
            });
            params.push((atmos.key.clone(), off.unwrap_or_else(|| "0".into())));
        }
        params.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect::<Vec<_>>().join("&")
    }

    /// The declared quality option closest to lossless; Tidal's name when none is declared.
    fn quality_value(&self) -> String {
        let Some(setting) = self.manifest.setting("quality") else { return "LOSSLESS".into() };
        let offered: Vec<&str> = setting.options.iter().map(|o| o.value.as_str()).collect();
        let lossless = regex::Regex::new(r"(?i)lossless|flac|alac|hi[-_ ]?fi|\bcd\b|16[-_ ]?bit").ok();
        let hires = regex::Regex::new(r"(?i)hi[-_ ]?res|24[-_ ]?bit|max").ok();
        let is = |re: &Option<regex::Regex>, s: &str| re.as_ref().is_some_and(|r| r.is_match(s));
        offered
            .iter()
            .find(|o| is(&lossless, o) && !is(&hires, o))
            .or_else(|| offered.iter().find(|o| is(&hires, o)))
            .map(|s| (*s).to_owned())
            .or_else(|| Some(setting.default.clone()).filter(|d| !d.is_empty()))
            .or_else(|| offered.first().map(|s| (*s).to_owned()))
            .unwrap_or_else(|| "LOSSLESS".into())
    }

    async fn get(&self, path_and_query: &str, timeout: Duration) -> Result<(u16, String), FetchError> {
        if !guard::allow_rate(&self.id) {
            return Err(FetchError::RateLimited);
        }
        let url = format!("{}{}", self.base, path_and_query);
        let (status, body) = guard::get_capped(&url, "application/json", MAX_ANSWER_BYTES, timeout).await?;
        Ok((status, String::from_utf8_lossy(&body).into_owned()))
    }

    /// `/lyrics?…`: LRC text (synced preferred), `None` when it doesn't know the song.
    pub async fn lyrics(&self, q: &TrackQuery) -> Result<Option<String>, FetchError> {
        let (status, body) = self.get(&format!("/lyrics?{}", self.song_params(q)), LYRICS_TIMEOUT).await?;
        Ok(parse_lyrics(status, &body))
    }

    /// `/metadata?…`: what it knows about the song, `None` when nothing.
    pub async fn metadata(&self, q: &TrackQuery) -> Result<Option<TrackMetadata>, FetchError> {
        let (status, body) = self.get(&format!("/metadata?{}", self.song_params(q)), SONG_TIMEOUT).await?;
        Ok(if (200..300).contains(&status) { parse_metadata(&body) } else { None })
    }

    /// `/search?q=…`: the songs that match.
    pub async fn search(&self, query: &str) -> Result<Vec<CatalogTrack>, FetchError> {
        let (status, body) = self.get(&format!("/search?q={}&{}", enc(query), self.stream_params()), SONG_TIMEOUT).await?;
        if !(200..300).contains(&status) {
            return Err(FetchError::Unreachable(format!("HTTP {status}")));
        }
        Ok(parse_tracks(&body))
    }

    /// `/stream/{id}` (skipped when the search already gave the link).
    pub async fn stream(&self, track: &CatalogTrack) -> Result<Option<ModuleStream>, FetchError> {
        if let Some(url) = track.stream_url.as_deref().filter(|u| guard::is_safe_remote_url(u)) {
            return Ok(Some(stream_from(url, &Map::new())));
        }
        let (status, body) = self.get(&format!("/stream/{}?{}", enc(&track.id), self.stream_params()), SONG_TIMEOUT).await?;
        Ok(if (200..300).contains(&status) { parse_stream(&body) } else { None })
    }

    /// Asks `/manifest.json` again (the module page's "check server").
    pub async fn ping(&self) -> Result<(), FetchError> {
        let (status, _) = self.get("/manifest.json", SONG_TIMEOUT).await?;
        if (200..300).contains(&status) { Ok(()) } else { Err(FetchError::Unreachable(format!("HTTP {status}"))) }
    }

    /// Search with the first artist + the core title, pick the matching
    /// recording, then ask for its stream (Android `WebModule.resolve`).
    pub async fn resolve(&self, q: &TrackQuery) -> Result<Option<(CatalogTrack, ModuleStream)>, FetchError> {
        let query = format!("{} {}", q.artists.first().map(String::as_str).unwrap_or(""), crate::matcher::core(&q.title)).trim().to_owned();
        let found = self.search(&query).await?;
        for scored in crate::matcher::ranked(q, &found).into_iter().take(3) {
            if let Some(stream) = self.stream(&scored).await? {
                return Ok(Some((scored, stream)));
            }
        }
        Ok(None)
    }
}

/// A lyrics answer: JSON with `syncedLyrics` (preferred), `lrc`, `lyrics` or
/// `plainLyrics`, or a plain text body. 404 / `{}` / blank = no lyrics.
pub fn parse_lyrics(status: u16, body: &str) -> Option<String> {
    if !(200..300).contains(&status) {
        return None;
    }
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    // an LRC body ("[00:12.34] …") isn't JSON even though it starts with '['
    if trimmed.starts_with('[') && trimmed[1..].starts_with(|c: char| c.is_ascii_digit()) {
        return Some(trimmed.to_owned());
    }
    match serde_json::from_str::<Value>(trimmed) {
        Ok(Value::Object(o)) => ["syncedLyrics", "lrc", "lyrics", "plainLyrics"]
            .iter()
            .find_map(|k| o.get(*k).and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_owned)),
        Ok(Value::String(s)) if !s.trim().is_empty() => Some(s),
        Ok(_) => None,
        Err(_) if !trimmed.starts_with('{') && !trimmed.starts_with('[') && !trimmed.starts_with('<') => Some(trimmed.to_owned()),
        Err(_) => None,
    }
}

/// A metadata answer; `None` when it holds nothing.
pub fn parse_metadata(body: &str) -> Option<TrackMetadata> {
    let Ok(Value::Object(o)) = serde_json::from_str::<Value>(body.trim()) else { return None };
    let clean = |s: Option<String>, max: usize| s.map(|t| crate::sanitize::clean_text(&t, max, true)).filter(|t| !t.is_empty());
    let found = TrackMetadata {
        album: clean(str_of(&o, "album"), 200),
        release_date: clean(str_of(&o, "releaseDate").or_else(|| str_of(&o, "released")).or_else(|| str_of(&o, "year")), 40),
        genres: {
            let g = list_of(&o, "genres");
            if g.is_empty() { list_of(&o, "genre") } else { g }
        },
        writers: list_of(&o, "writers"),
        producers: list_of(&o, "producers"),
        label: clean(str_of(&o, "label"), 120),
        about: clean(str_of(&o, "about").or_else(|| str_of(&o, "description")), 4000),
        cover_url: ["coverUrl", "cover", "artwork"].iter().find_map(|k| str_of(&o, k)).filter(|u| guard::is_safe_remote_url(u)),
        isrc: clean(str_of(&o, "isrc"), 20),
    };
    (found != TrackMetadata::default()).then_some(found)
}

fn marks_atmos(o: &Map<String, Value>) -> bool {
    if o.get("atmos").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    let modes = o.get("audioModes").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")).unwrap_or_default();
    let text = ["audioMode", "audioQuality", "quality", "streamQuality", "codec", "format"].iter().filter_map(|k| str_of(o, k)).collect::<Vec<_>>().join(" ") + " " + &modes;
    let t = text.to_ascii_lowercase();
    t.contains("atmos") || t.contains("joc") || t.contains("ec+3")
}

/// A `/search` answer: `{ "tracks": [ { id, title, artist, album, duration, isrc, streamURL } ] }`.
pub fn parse_tracks(body: &str) -> Vec<CatalogTrack> {
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(body.trim()) else { return Vec::new() };
    let Some(Value::Array(tracks)) = root.get("tracks") else { return Vec::new() };
    tracks
        .iter()
        .take(50)
        .filter_map(|t| {
            let o = t.as_object()?;
            let id = str_of(o, "id")?;
            let title = crate::sanitize::clean_text(&str_of(o, "title")?, 200, false);
            let artist = str_of(o, "artist").or_else(|| {
                let a = list_of(o, "artists");
                (!a.is_empty()).then(|| a.join(", "))
            });
            let duration_ms = match o.get("duration").or_else(|| o.get("durationMs")) {
                Some(v) => crate::manifest::as_text(v).and_then(|s| s.parse::<f64>().ok()).filter(|d| d.is_finite() && *d > 0.0).map(|d| {
                    if o.contains_key("duration") && d <= 10_000.0 { (d * 1000.0) as u64 } else { d as u64 }
                }),
                None => None,
            };
            Some(CatalogTrack {
                id: id.chars().take(300).collect(),
                title,
                artist: crate::sanitize::clean_text(&artist.unwrap_or_default(), 200, false),
                album: str_of(o, "album").map(|a| crate::sanitize::clean_text(&a, 200, false)),
                duration_ms,
                isrc: str_of(o, "isrc"),
                stream_url: str_of(o, "streamURL").or_else(|| str_of(o, "streamUrl")).filter(|u| guard::is_safe_remote_url(u)),
                cover: ["cover", "coverUrl", "artwork", "thumbnail"].iter().find_map(|k| str_of(o, k)).filter(|u| guard::is_safe_remote_url(u)),
                atmos: marks_atmos(o),
            })
        })
        .collect()
}

fn codec_name(raw: &str) -> Option<String> {
    Some(
        match raw.trim().to_ascii_lowercase().as_str() {
            "flac" => "FLAC",
            "alac" => "ALAC",
            "aac" | "mp4a" | "m4a" | "mp4" => "AAC",
            "opus" | "webm" => "Opus",
            "mp3" | "mpeg" => "MP3",
            "eac3-joc" | "eac3_joc" | "ec3-joc" | "ec+3" | "atmos" => "DOLBY ATMOS",
            "eac3" | "ec-3" | "e-ac-3" => "E-AC-3",
            "ac3" | "ac-3" => "AC-3",
            "ogg" | "vorbis" => "Vorbis",
            "wav" => "WAV",
            _ => return None,
        }
        .to_owned(),
    )
}

fn stream_from(url: &str, o: &Map<String, Value>) -> ModuleStream {
    let stated = ["manifest", "mediaType", "format"].iter().filter_map(|k| str_of(o, k)).collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    let path = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    let kind = if stated.contains("hls") || stated.contains("m3u8") || path.ends_with(".m3u8") {
        StreamKind::Hls
    } else if stated.contains("dash") || stated.contains("mpd") || path.ends_with(".mpd") {
        StreamKind::Dash
    } else {
        StreamKind::File
    };
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_owned()).unwrap_or_default();
    let codec = ["codec", "fileCodec", "format"].iter().filter_map(|k| str_of(o, k)).find_map(|c| codec_name(&c)).or_else(|| codec_name(&ext));
    let quality_text = ["quality", "streamQuality", "audioQuality"].iter().filter_map(|k| str_of(o, k)).collect::<Vec<_>>().join(" ");
    let sample_rate = o
        .get("sampleRate")
        .and_then(crate::manifest::as_text)
        .and_then(|s| s.parse::<f64>().ok())
        .map(|r| if r < 1000.0 { (r * 1000.0) as u32 } else { r as u32 })
        .or_else(|| {
            regex::Regex::new(r"(?i)([\d.]+)\s*kHz").ok()?.captures(&quality_text)?.get(1)?.as_str().parse::<f64>().ok().map(|k| (k * 1000.0) as u32)
        });
    let bit_depth = o
        .get("bitDepth")
        .and_then(crate::manifest::as_text)
        .and_then(|s| s.parse::<f64>().ok())
        .map(|b| b as u32)
        .or_else(|| regex::Regex::new(r"(?i)(\d{2})\s*-?\s*bit").ok()?.captures(&quality_text)?.get(1)?.as_str().parse().ok());
    let label = ["quality", "audioQuality"].iter().find_map(|k| str_of(o, k)).unwrap_or_else(|| {
        let parts: Vec<String> = [codec.clone(), bit_depth.map(|b| format!("{b}-bit")), sample_rate.map(|r| format!("{} kHz", r as f32 / 1000.0))]
            .into_iter()
            .flatten()
            .collect();
        if parts.is_empty() { "Stream".into() } else { parts.join(" · ") }
    });
    ModuleStream { url: url.to_owned(), kind, codec, quality_label: crate::sanitize::clean_text(&label, 60, false), sample_rate, bit_depth, headers: Vec::new() }
}

/// A `/stream/{id}` answer; `None` when it has no usable link or is encrypted.
pub fn parse_stream(body: &str) -> Option<ModuleStream> {
    let Ok(Value::Object(o)) = serde_json::from_str::<Value>(body.trim()) else { return None };
    let encrypted = match o.get("encrypted") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => !matches!(s.trim().to_ascii_lowercase().as_str(), "" | "false" | "none"),
        Some(Value::Null) | None => false,
        Some(_) => true,
    };
    if encrypted {
        return None;
    }
    let url = str_of(&o, "url").filter(|u| guard::is_safe_remote_url(u))?;
    Some(stream_from(&url, &o))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(manifest: &str) -> Target {
        Target { id: "web.t".into(), name: "T".into(), base: "https://svc.example".into(), manifest: Manifest::parse(manifest).unwrap(), values: BTreeMap::new() }
    }

    #[test]
    fn lyrics_answers() {
        assert_eq!(parse_lyrics(200, r#"{"syncedLyrics":"[00:12.34] first line\n[00:15.80] second line"}"#).as_deref(), Some("[00:12.34] first line\n[00:15.80] second line"));
        assert_eq!(parse_lyrics(200, r#"{"plainLyrics":"first\nsecond","syncedLyrics":""}"#).as_deref(), Some("first\nsecond"));
        assert_eq!(parse_lyrics(200, r#"{"lrc":"[00:01.00]a","plainLyrics":"a"}"#).as_deref(), Some("[00:01.00]a"));
        assert_eq!(parse_lyrics(200, "[00:01.00] plain text body").as_deref(), Some("[00:01.00] plain text body"));
        assert_eq!(parse_lyrics(200, "just words\nmore words").as_deref(), Some("just words\nmore words"));
        assert_eq!(parse_lyrics(200, "{}"), None);
        assert_eq!(parse_lyrics(200, "   "), None);
        assert_eq!(parse_lyrics(404, r#"{"syncedLyrics":"[00:01.00]a"}"#), None);
        assert_eq!(parse_lyrics(200, "<html>nope</html>"), None);
    }

    #[test]
    fn metadata_answers() {
        let m = parse_metadata(
            r#"{"album":"Short n' Sweet","releaseDate":"2024-04-11","genres":["Pop","Disco"],"writers":"Sabrina Carpenter, Amy Allen",
               "producers":["Julian Bunetta"],"label":"Island","description":"A playful summer song.","artwork":"https://img.example/c.jpg","isrc":"USUM72401994"}"#,
        )
        .unwrap();
        assert_eq!(m.album.as_deref(), Some("Short n' Sweet"));
        assert_eq!(m.genres, vec!["Pop", "Disco"]);
        assert_eq!(m.writers, vec!["Sabrina Carpenter", "Amy Allen"]);
        assert_eq!(m.about.as_deref(), Some("A playful summer song."));
        assert_eq!(m.cover_url.as_deref(), Some("https://img.example/c.jpg"));
        assert_eq!(parse_metadata(r#"{"genre":"Indie","year":2026}"#).unwrap().release_date.as_deref(), Some("2026"));
        assert_eq!(parse_metadata("{}"), None);
        assert_eq!(parse_metadata(r#"{"coverUrl":"http://insecure.example/c.jpg"}"#), None);
    }

    #[test]
    fn search_answers() {
        let t = parse_tracks(
            r#"{"tracks":[
              {"id":"123","title":"Eastside","artist":"benny blanco, Halsey, Khalid","album":"Eastside","duration":173,"isrc":"USUM71809132","streamURL":"https://cdn.example/123.flac"},
              {"id":456,"title":"Eastside (Live)","artists":["benny blanco"],"duration":173000},
              {"title":"no id"},
              {"id":"789","title":"Atmos mix","audioModes":["DOLBY_ATMOS"],"streamURL":"https://127.0.0.1/x"}
            ]}"#,
        );
        assert_eq!(t.len(), 3);
        assert_eq!(t[0].duration_ms, Some(173_000));
        assert_eq!(t[0].stream_url.as_deref(), Some("https://cdn.example/123.flac"));
        assert_eq!((t[1].id.as_str(), t[1].artist.as_str(), t[1].duration_ms), ("456", "benny blanco", Some(173_000)));
        assert!(t[2].atmos && t[2].stream_url.is_none());
        assert!(parse_tracks("nope").is_empty());
    }

    #[test]
    fn stream_answers() {
        let s = parse_stream(r#"{"url":"https://cdn.example/123.flac","format":"flac","codec":"flac","quality":"LOSSLESS","sampleRate":44100,"bitDepth":16}"#).unwrap();
        assert_eq!((s.kind, s.codec.as_deref(), s.sample_rate, s.bit_depth, s.quality_label.as_str()), (StreamKind::File, Some("FLAC"), Some(44100), Some(16), "LOSSLESS"));
        let h = parse_stream(r#"{"url":"https://cdn.example/a/master.m3u8?x=1","quality":"24-bit 96 kHz"}"#).unwrap();
        assert_eq!((h.kind, h.sample_rate, h.bit_depth), (StreamKind::Hls, Some(96_000), Some(24)));
        assert_eq!(parse_stream(r#"{"url":"https://cdn.example/a","manifest":"application/dash+xml"}"#).unwrap().kind, StreamKind::Dash);
        assert!(parse_stream(r#"{"url":"https://cdn.example/a.flac","encrypted":true}"#).is_none());
        assert!(parse_stream(r#"{"url":"https://cdn.example/a.flac","encrypted":"widevine"}"#).is_none());
        assert!(parse_stream(r#"{"url":"http://cdn.example/a.flac"}"#).is_none());
        assert!(parse_stream(r#"{"url":"https://192.168.0.2/a.flac"}"#).is_none());
    }

    #[test]
    fn query_parameters() {
        let mut t = target(
            r#"{"id":"x","resources":["search","stream","lyrics"],"settings":[
                {"key":"quality","default":"lossless","options":["hires","lossless","high"]},
                {"key":"region","options":["us","jp"]},{"key":"token","type":"text"}]}"#,
        );
        t.values.insert("region".into(), "jp".into());
        let q = TrackQuery { title: "Eastside".into(), artists: vec!["benny blanco".into(), "Halsey".into()], album: Some("E & S".into()), duration_secs: Some(173), isrc: None };
        assert_eq!(t.song_params(&q), "title=Eastside&artist=benny%20blanco%2C%20Halsey&album=E%20%26%20S&duration=173&quality=lossless&region=jp");
        assert_eq!(t.stream_params(), "region=jp&quality=lossless");
        let plain = target(r#"{"id":"y"}"#);
        assert_eq!(plain.stream_params(), "quality=LOSSLESS");
    }

    #[test]
    fn encodes_like_android() {
        assert_eq!(enc("a b/ç"), "a%20b%2F%C3%A7");
    }
}
