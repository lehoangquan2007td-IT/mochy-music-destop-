//! JioSaavn (port of Android `JioSaavnModule.kt`): JioSaavn's catalog as
//! plain AAC files up to 320 kbps, no account and no DRM. Search answers
//! carry each song's media link DES-encrypted (ECB, the fixed key JioSaavn's
//! own apps use); the link names one bitrate's file and the others sit beside
//! it under the same name.

use std::sync::LazyLock;

use base64::Engine;
use des::cipher::generic_array::GenericArray;
use des::cipher::{BlockDecrypt, KeyInit};
use regex::Regex;
use serde_json::Value;

use super::{Found, Http, Memory, Resolve, USER_AGENT, enc, json_str};
use crate::guard::is_safe_remote_url;
use crate::matcher;
use crate::web::{CatalogTrack, ModuleStream, StreamKind, TrackQuery};

pub const CHOICE_QUALITY: &str = "quality";
pub const OPTION_320: &str = "320";
pub const OPTION_160: &str = "160";
pub const OPTION_96: &str = "96";
const API: &str = "https://www.jiosaavn.com/api.php";
const MEDIA_KEY: &[u8; 8] = b"38346591";
/// The key the service's down mark is kept under.
const SERVICE: &str = "jiosaavn";

static RENDITION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)_(12|48|96|160|320)\.(mp4|m4a|aac|mp3)([?#]|$)").unwrap());

/// A song from the search, with what's needed to stream it.
#[derive(Debug, Clone, PartialEq)]
pub struct SaavnSong {
    pub track: CatalogTrack,
    pub encrypted_url: String,
    pub has_320: bool,
}

fn search_url(query: &str, count: u32) -> String {
    format!("{API}?__call=search.getResults&_format=json&_marker=0&api_version=4&ctx=android&p=1&n={count}&q={}", enc(query))
}

// the explicit cookie lets the uncensored versions show up next to the clean ones
fn api_headers() -> Vec<(&'static str, String)> {
    vec![("Accept", "application/json".into()), ("User-Agent", USER_AGENT.into()), ("Cookie", "explicit_content=1".into())]
}

// titles come html-escaped ("Tum Hi Ho (From &quot;Aashiqui 2&quot;)")
fn unescape(text: &str) -> String {
    text.replace("&quot;", "\"").replace("&#039;", "'").replace("&apos;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&").trim().to_owned()
}

/// The search answer's songs (ones without a media link are left out).
pub fn songs_in(text: &str) -> Vec<SaavnSong> {
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    let Some(Value::Array(results)) = root.get("results") else { return Vec::new() };
    results
        .iter()
        .filter_map(|r| {
            let song = r.as_object()?;
            let more = song.get("more_info")?.as_object()?;
            let encrypted = json_str(more, "encrypted_media_url").filter(|e| !e.trim().is_empty())?;
            let artists: Vec<String> = more
                .get("artistMap")
                .and_then(|m| m.get("primary_artists"))
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|x| x.get("name").and_then(Value::as_str).map(unescape)).collect())
                .unwrap_or_default();
            // the 150x150 picture has bigger brothers at the same address
            let cover = json_str(song, "image").map(|u| u.replace("150x150", "500x500").replace("http://", "https://")).filter(|u| is_safe_remote_url(u));
            Some(SaavnSong {
                track: CatalogTrack {
                    id: json_str(song, "id")?,
                    title: unescape(&json_str(song, "title")?),
                    artist: artists.join(", "),
                    album: json_str(more, "album").map(|a| unescape(&a)),
                    duration_ms: json_str(more, "duration").and_then(|d| d.trim().parse::<u64>().ok()).map(|s| s * 1000),
                    cover,
                    ..Default::default()
                },
                encrypted_url: encrypted,
                has_320: json_str(more, "320kbps").is_some_and(|v| v.eq_ignore_ascii_case("true")),
            })
        })
        .collect()
}

/// The link JioSaavn hides behind DES (ECB, PKCS5 padding, base64).
pub fn decrypt_media_url(encrypted: &str) -> Option<String> {
    let clean: String = encrypted.chars().filter(|c| !c.is_whitespace()).collect();
    let mut data = base64::engine::general_purpose::STANDARD.decode(clean.as_bytes()).ok()?;
    if data.is_empty() || data.len() % 8 != 0 {
        return None;
    }
    let cipher = des::Des::new_from_slice(MEDIA_KEY).ok()?;
    for chunk in data.chunks_exact_mut(8) {
        cipher.decrypt_block(GenericArray::from_mut_slice(chunk));
    }
    let pad = *data.last()? as usize;
    if !(1..=8).contains(&pad) || data[data.len() - pad..].iter().any(|b| *b as usize != pad) {
        return None;
    }
    data.truncate(data.len() - pad);
    let url = String::from_utf8(data).ok()?.trim().to_owned();
    // the cdn answers on https too; modules only ever stream over https
    let url = match url.strip_prefix("http://") {
        Some(rest) => format!("https://{rest}"),
        None => url,
    };
    (url.starts_with("https://") && is_safe_remote_url(&url)).then_some(url)
}

/// The bitrate a pick asks for: 320 when the song has it, else 160.
pub fn wanted_kbps(pick: Option<&str>, has_320: bool) -> u32 {
    match pick.unwrap_or(OPTION_320) {
        OPTION_96 => 96,
        OPTION_160 => 160,
        _ if has_320 => 320,
        _ => 160,
    }
}

/// `given` with its bitrate swapped for `kbps` (query parameters kept); `None` when it names no bitrate.
pub fn rendition_url(given: &str, kbps: u32) -> Option<(String, u32)> {
    let c = RENDITION.captures(given)?;
    let offered: u32 = c[1].parse().ok()?;
    let whole = c.get(0)?;
    let url = format!("{}_{kbps}.{}{}{}", &given[..whole.start()], &c[2], &c[3], &given[whole.end()..]);
    Some((url, offered))
}

/// JioSaavn with the network and its memory.
pub struct JioSaavn<'a, H: Http> {
    pub http: &'a H,
    pub mem: &'a Memory<SaavnSong>,
    /// The "quality" pick (`320` / `160` / `96`).
    pub quality: Option<String>,
}

impl<H: Http> JioSaavn<'_, H> {
    pub fn usable(&self) -> bool {
        self.mem.down_reason(SERVICE).is_none()
    }

    pub fn down_reason(&self) -> Option<String> {
        self.mem.down_reason(SERVICE)
    }

    async fn search_songs(&self, query: &str, count: u32) -> Result<Vec<SaavnSong>, String> {
        let answer = match self.http.get(&search_url(query, count), &api_headers(), 2 * 1024 * 1024).await {
            Ok(a) => a,
            Err(e) => {
                tracing::info!("jiosaavn: didn't answer ({e})");
                self.mem.mark_down(SERVICE, "JioSaavn didn't answer");
                return Err("JioSaavn didn't answer".into());
            }
        };
        if !answer.ok() {
            return Err(format!("JioSaavn answered {}", answer.status));
        }
        self.mem.clear_down(SERVICE);
        let songs = songs_in(&answer.text());
        // kept by id, so a song from Search plays without searching again
        for s in &songs {
            self.mem.remember(&format!("id:{}", s.track.id), s.clone());
        }
        Ok(songs)
    }

    /// Find `q` and its AAC file at the picked bitrate.
    pub async fn resolve(&self, q: &TrackQuery) -> Resolve {
        let key = format!("{}|{}", q.title, q.artists.join(","));
        if self.mem.missed_recently(&key) {
            return Resolve::NotFound("Not on JioSaavn".into());
        }
        let song = match self.mem.matched(&key) {
            Some(s) => s,
            None => {
                let query = format!("{} {}", matcher::core(&q.title), q.artists.first().map(String::as_str).unwrap_or("")).trim().to_owned();
                let songs = match self.search_songs(&query, 10).await {
                    Ok(s) => s,
                    Err(why) => return Resolve::Unavailable(why),
                };
                let catalog: Vec<CatalogTrack> = songs.iter().map(|s| s.track.clone()).collect();
                let best = matcher::ranked_scored(q, &catalog).into_iter().next().and_then(|(_, t)| songs.into_iter().find(|s| s.track.id == t.id));
                let Some(best) = best else {
                    self.mem.miss(&key);
                    return Resolve::NotFound("No matching recording on JioSaavn".into());
                };
                self.mem.remember(&key, best.clone());
                best
            }
        };
        match self.stream(&song).await {
            Ok(stream) => {
                let confidence = matcher::score(q, &song.track);
                Resolve::Found(Box::new(Found { track: song.track, stream, confidence }))
            }
            Err(why) => Resolve::Unavailable(why),
        }
    }

    /// The stream of a song from a JioSaavn search (`q` finds it again when it isn't remembered).
    pub async fn stream_of(&self, id: &str, q: &TrackQuery) -> Result<ModuleStream, String> {
        let key = format!("id:{id}");
        let song = match self.mem.matched(&key) {
            Some(s) => s,
            None => {
                let query = format!("{} {}", q.title, q.artists.first().map(String::as_str).unwrap_or("")).trim().to_owned();
                self.search_songs(&query, 20).await?;
                self.mem.matched(&key).ok_or_else(|| "JioSaavn doesn't have that song any more".to_owned())?
            }
        };
        self.stream(&song).await
    }

    async fn stream(&self, song: &SaavnSong) -> Result<ModuleStream, String> {
        let given = decrypt_media_url(&song.encrypted_url).ok_or_else(|| "JioSaavn's link couldn't be read".to_owned())?;
        let want = wanted_kbps(self.quality.as_deref(), song.has_320);
        let (url, kbps) = self.stream_at(&given, want).await;
        Ok(ModuleStream {
            url,
            kind: StreamKind::File,
            codec: Some("AAC".into()),
            quality_label: kbps.map(|k| format!("AAC {k}")).unwrap_or_else(|| "AAC".into()),
            sample_rate: Some(44_100),
            bit_depth: None,
            headers: vec![("User-Agent".into(), USER_AGENT.into())],
        })
    }

    /// The file at `kbps` when the cdn has it (one tiny ranged request), else the given one.
    pub async fn stream_at(&self, given: &str, kbps: u32) -> (String, Option<u32>) {
        let Some((url, offered)) = rendition_url(given, kbps) else { return (given.to_owned(), None) };
        if offered == kbps {
            return (given.to_owned(), Some(offered));
        }
        let headers = [("User-Agent", USER_AGENT.to_owned()), ("Range", "bytes=0-1".to_owned())];
        let there = self.http.get(&url, &headers, 16).await.is_ok_and(|a| a.ok());
        if there { (url, Some(kbps)) } else { (given.to_owned(), Some(offered)) }
    }

    /// Search → "From modules".
    pub async fn search(&self, query: &str) -> Result<Vec<CatalogTrack>, String> {
        Ok(self.search_songs(query, 20).await?.into_iter().map(|s| s.track).collect())
    }

    /// "Check server": one small search.
    pub async fn check(&self) -> Result<(), String> {
        self.search_songs("test", 1).await.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::super::fake::{FakeHttp, answer, fixture};
    use super::*;

    fn http(file_there: bool) -> FakeHttp {
        FakeHttp::new(move |u, _| {
            if u.contains("search.getResults") {
                answer(200, fixture("search_tum_hi_ho.json"))
            } else if u.contains("saavncdn.com") {
                answer(if file_there { 206 } else { 404 }, vec![0u8; 2])
            } else {
                answer(404, "")
            }
        })
    }

    fn tum_hi_ho() -> TrackQuery {
        TrackQuery { title: "Tum Hi Ho".into(), artists: vec!["Arijit Singh".into()], duration_secs: Some(262), ..Default::default() }
    }

    fn found(r: Resolve) -> Found {
        match r {
            Resolve::Found(f) => *f,
            other => panic!("expected Found, got {other:?}"),
        }
    }

    #[test]
    fn reads_songs_with_their_artists_and_unescaped_titles() {
        let songs = songs_in(&fixture("search_tum_hi_ho.json"));
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0].track.title, "Tum Hi Ho");
        assert_eq!(songs[0].track.artist, "Mithoon, Arijit Singh");
        assert_eq!(songs[0].track.duration_ms, Some(262_000));
        assert_eq!(songs[0].track.album.as_deref(), Some("Aashiqui 2"));
        assert_eq!(songs[1].track.title, "Tum Hi Ho (From \"Aashiqui 2\")");
        assert!(songs[0].has_320);
    }

    // the known vector from the Android test
    #[test]
    fn decrypts_the_media_link() {
        let encrypted = &songs_in(&fixture("search_tum_hi_ho.json"))[0].encrypted_url;
        assert_eq!(decrypt_media_url(encrypted).as_deref(), Some("https://aac.saavncdn.com/430/5c5ea5cc00e3bff45616013226f376fe_96.mp4"));
        assert_eq!(decrypt_media_url("not base64!"), None);
        assert_eq!(decrypt_media_url("AAAAAAAAAAA="), None);
    }

    #[tokio::test]
    async fn streams_the_320_file_when_the_song_has_one() {
        let h = http(true);
        let mem = Memory::default();
        let f = found(JioSaavn { http: &h, mem: &mem, quality: None }.resolve(&tum_hi_ho()).await);
        assert_eq!(f.stream.url, "https://aac.saavncdn.com/430/5c5ea5cc00e3bff45616013226f376fe_320.mp4");
        assert_eq!(f.stream.quality_label, "AAC 320");
        assert_eq!(f.stream.codec.as_deref(), Some("AAC"));
        assert_eq!(f.track.id, "aRZbUYD7");
        // searched as title + first artist
        assert!(h.urls()[0].contains("q=tum%20hi%20ho%20Arijit%20Singh"), "{:?}", h.urls());
        // the 160 pick asks for 160
        let mem = Memory::default();
        let f = found(JioSaavn { http: &h, mem: &mem, quality: Some("160".into()) }.resolve(&tum_hi_ho()).await);
        assert!(f.stream.url.ends_with("_160.mp4"));
    }

    #[tokio::test]
    async fn keeps_the_given_file_when_the_cdn_doesnt_have_the_one_asked_for() {
        let h = http(false);
        let mem = Memory::default();
        let f = found(JioSaavn { http: &h, mem: &mem, quality: None }.resolve(&tum_hi_ho()).await);
        assert!(f.stream.url.ends_with("_96.mp4"));
        assert_eq!(f.stream.quality_label, "AAC 96");
    }

    #[test]
    fn keeps_query_parameters_when_changing_the_bitrate() {
        assert_eq!(rendition_url("https://aac.saavncdn.com/1/abc_96.mp4?t=1", 160), Some(("https://aac.saavncdn.com/1/abc_160.mp4?t=1".into(), 96)));
        assert_eq!(rendition_url("https://aac.saavncdn.com/1/abc.mp4", 160), None);
        assert_eq!(wanted_kbps(None, true), 320);
        assert_eq!(wanted_kbps(Some("320"), false), 160);
        assert_eq!(wanted_kbps(Some("96"), true), 96);
    }

    #[tokio::test]
    async fn misses_and_outages() {
        let h = http(true);
        let mem = Memory::default();
        let s = JioSaavn { http: &h, mem: &mem, quality: None };
        let other = TrackQuery { title: "Song Nobody Has".into(), artists: vec!["Nobody".into()], duration_secs: Some(100), ..Default::default() };
        assert!(matches!(s.resolve(&other).await, Resolve::NotFound(_)));
        let n = h.urls().len();
        assert!(matches!(s.resolve(&other).await, Resolve::NotFound(_)));
        assert_eq!(h.urls().len(), n);
        // a song from search plays by its id, without another search
        let n = h.urls().len();
        let st = s.stream_of("aRZbUYD7", &tum_hi_ho()).await.unwrap();
        assert!(st.url.contains("saavncdn.com"));
        assert_eq!(h.urls().iter().skip(n).filter(|u| u.contains("search.getResults")).count(), 0);

        let down = FakeHttp::new(|_, _| Err(crate::guard::FetchError::Unreachable("timed out".into())));
        let mem = Memory::default();
        let s = JioSaavn { http: &down, mem: &mem, quality: None };
        assert!(matches!(s.resolve(&tum_hi_ho()).await, Resolve::Unavailable(_)));
        assert!(!s.usable());
    }
}
