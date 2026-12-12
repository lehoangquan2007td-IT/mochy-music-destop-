//! Download an HLS (VOD) stream into one playable file.
//!
//! SoundCloud now serves most tracks only as HLS: a media playlist of
//! fragmented-MP4 AAC segments (`#EXT-X-MAP` init + `.m4s` fragments) or,
//! for some tracks, plain MP3 segments. Players that only take a single file
//! (no HLS demuxer) can play the concatenation instead:
//!
//! - fMP4: `init.mp4` + every `.m4s` fragment = a fragmented MP4 file;
//! - MP3 / ADTS AAC: the segments back to back = one elementary stream.
//!
//! Segments are fetched in parallel (bounded) and stitched in playlist order.
//! Only SoundCloud hosts are fetched (same allowlist as the proxy); encrypted
//! playlists and MPEG-TS segments are rejected.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Semaphore;
use url::Url;

use crate::error::{Error, Result};
use crate::server::is_allowed_proxy_url;

/// Parallel segment downloads.
pub(crate) const CONCURRENCY: usize = 6;
/// Attempts per segment.
pub(crate) const ATTEMPTS: u32 = 3;
/// Refuse to assemble anything bigger than this (a 10 h mix at 160 kbps is ~700 MB).
pub const MAX_BYTES: usize = 400 * 1024 * 1024;

/// Container of the assembled file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HlsContainer {
    /// Fragmented MP4 (AAC).
    Mp4,
    Mp3,
    /// ADTS AAC.
    Aac,
}

impl HlsContainer {
    /// File extension for the assembled file.
    pub fn extension(self) -> &'static str {
        match self {
            HlsContainer::Mp4 => "m4a",
            HlsContainer::Mp3 => "mp3",
            HlsContainer::Aac => "aac",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            HlsContainer::Mp4 => "audio/mp4",
            HlsContainer::Mp3 => "audio/mpeg",
            HlsContainer::Aac => "audio/aac",
        }
    }
}

/// One media playlist, parsed.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaPlaylist {
    /// `#EXT-X-MAP` init section (fMP4).
    pub init: Option<Url>,
    pub segments: Vec<Url>,
    /// `#EXTINF` duration of each segment.
    pub segment_secs: Vec<f64>,
    /// Sum of `#EXTINF` durations.
    pub duration_secs: f64,
}

/// An assembled stream.
#[derive(Debug, Clone)]
pub struct HlsAudio {
    pub bytes: Vec<u8>,
    pub container: HlsContainer,
    pub duration_secs: f64,
}

/// What a playlist is: a master (variants) or a media playlist.
#[derive(Debug, Clone, PartialEq)]
pub enum Playlist {
    /// Variant playlist URLs, in order of appearance.
    Master(Vec<Url>),
    Media(MediaPlaylist),
}

fn attr<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=");
    let start = line.find(&key)? + key.len();
    let rest = &line[start..];
    if let Some(quoted) = rest.strip_prefix('"') {
        quoted.split('"').next()
    } else {
        rest.split(',').next()
    }
}

/// Parse an `.m3u8` body fetched from `base`.
pub fn parse_playlist(body: &str, base: &Url) -> Result<Playlist> {
    let mut lines = body.lines().map(str::trim).filter(|l| !l.is_empty());
    if lines.next() != Some("#EXTM3U") {
        return Err(Error::Resolve("not an HLS playlist".into()));
    }
    let mut variants = Vec::new();
    let mut init = None;
    let mut segments = Vec::new();
    let mut duration = 0.0;
    let mut segment_secs = Vec::new();
    let mut next_secs = 0.0;
    let mut next_is_variant = false;
    for line in lines {
        if let Some(tag) = line.strip_prefix('#') {
            if tag.starts_with("EXT-X-STREAM-INF") {
                next_is_variant = true;
            } else if tag.starts_with("EXT-X-MAP") {
                let uri = attr(tag, "URI").ok_or_else(|| Error::Resolve("EXT-X-MAP without URI".into()))?;
                init = Some(base.join(uri)?);
            } else if tag.starts_with("EXT-X-KEY") {
                if attr(tag, "METHOD").is_some_and(|m| !m.eq_ignore_ascii_case("NONE")) {
                    return Err(Error::Resolve("encrypted HLS streams are not supported".into()));
                }
            } else if tag.starts_with("EXT-X-BYTERANGE") {
                return Err(Error::Resolve("byte-range HLS segments are not supported".into()));
            } else if let Some(d) = tag.strip_prefix("EXTINF:") {
                next_secs = d.split(',').next().and_then(|s| s.trim().parse::<f64>().ok()).unwrap_or(0.0);
                duration += next_secs;
            }
            continue;
        }
        let url = base.join(line)?;
        if std::mem::take(&mut next_is_variant) {
            variants.push(url);
        } else {
            segments.push(url);
            segment_secs.push(std::mem::take(&mut next_secs));
        }
    }
    if !variants.is_empty() {
        return Ok(Playlist::Master(variants));
    }
    if segments.is_empty() {
        return Err(Error::Resolve("HLS playlist has no segments".into()));
    }
    Ok(Playlist::Media(MediaPlaylist { init, segments, segment_secs, duration_secs: duration }))
}

/// Container from the playlist's shape and segment names.
pub fn container_of(p: &MediaPlaylist) -> Result<HlsContainer> {
    if p.init.is_some() {
        return Ok(HlsContainer::Mp4);
    }
    let path = p.segments[0].path().to_ascii_lowercase();
    if path.ends_with(".mp3") {
        Ok(HlsContainer::Mp3)
    } else if path.ends_with(".aac") || path.ends_with(".adts") {
        Ok(HlsContainer::Aac)
    } else if path.ends_with(".m4s") || path.ends_with(".mp4") || path.ends_with(".m4a") {
        Ok(HlsContainer::Mp4)
    } else if path.ends_with(".ts") {
        Err(Error::Resolve("MPEG-TS HLS segments are not supported".into()))
    } else {
        // SoundCloud's MP3 HLS uses extension-less segment URLs
        Ok(HlsContainer::Mp3)
    }
}

pub(crate) fn check_host(url: &Url) -> Result<()> {
    if is_allowed_proxy_url(url) {
        Ok(())
    } else {
        Err(Error::InvalidProxyUrl(format!("host not allowed: {}", url.host_str().unwrap_or(""))))
    }
}

pub(crate) async fn get_bytes(http: &reqwest::Client, url: &Url) -> Result<Vec<u8>> {
    check_host(url)?;
    let mut last = None;
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(400 * u64::from(attempt))).await;
        }
        match http.get(url.clone()).send().await {
            Ok(r) if r.status().is_success() => match r.bytes().await {
                Ok(b) => return Ok(b.to_vec()),
                Err(e) => last = Some(Error::Http(e)),
            },
            Ok(r) => {
                let status = r.status().as_u16();
                last = Some(Error::Api { status, endpoint: url.path().to_string() });
                // signed URL expired / forbidden: retrying won't help
                if matches!(status, 401 | 403 | 404 | 410) {
                    break;
                }
            }
            Err(e) => last = Some(Error::Http(e)),
        }
    }
    Err(last.unwrap_or(Error::MissingStreamUrl))
}

/// Fetch the media playlist behind `url` (following one master level).
pub async fn fetch_media_playlist(http: &reqwest::Client, url: &str) -> Result<MediaPlaylist> {
    let mut url = Url::parse(url)?;
    for _ in 0..2 {
        let body = String::from_utf8_lossy(&get_bytes(http, &url).await?).into_owned();
        match parse_playlist(&body, &url)? {
            Playlist::Media(p) => return Ok(p),
            Playlist::Master(v) => url = v.into_iter().next().ok_or(Error::MissingStreamUrl)?,
        }
    }
    Err(Error::Resolve("HLS master playlists nested too deep".into()))
}

/// Download a whole HLS stream into one file's bytes.
pub async fn download_hls(http: &reqwest::Client, url: &str) -> Result<HlsAudio> {
    let playlist = fetch_media_playlist(http, url).await?;
    let container = container_of(&playlist)?;
    let sem = Arc::new(Semaphore::new(CONCURRENCY));
    let mut parts: Vec<Url> = playlist.init.iter().cloned().collect();
    parts.extend(playlist.segments.iter().cloned());
    let mut set = tokio::task::JoinSet::new();
    for (i, u) in parts.into_iter().enumerate() {
        let (http, sem) = (http.clone(), sem.clone());
        set.spawn(async move {
            let _permit = sem.acquire_owned().await.map_err(|_| Error::MissingStreamUrl)?;
            get_bytes(&http, &u).await.map(|b| (i, b))
        });
    }
    let mut chunks: Vec<Option<Vec<u8>>> = Vec::new();
    let mut total = 0usize;
    while let Some(joined) = set.join_next().await {
        let (i, bytes) = match joined {
            Ok(r) => r?,
            Err(e) => return Err(Error::Resolve(format!("segment task: {e}"))),
        };
        total += bytes.len();
        if total > MAX_BYTES {
            set.abort_all();
            return Err(Error::Resolve("HLS stream is too large".into()));
        }
        if chunks.len() <= i {
            chunks.resize(i + 1, None);
        }
        chunks[i] = Some(bytes);
    }
    let mut out = Vec::with_capacity(total);
    for c in chunks {
        out.extend_from_slice(&c.ok_or(Error::MissingStreamUrl)?);
    }
    Ok(HlsAudio { bytes: out, container, duration_secs: playlist.duration_secs })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://playback.media-streaming.soundcloud.cloud/x/aac_160k/abc/playlist.m3u8?sig=1").unwrap()
    }

    #[test]
    fn parses_fmp4_media_playlist() {
        let body = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:10\n#EXT-X-PLAYLIST-TYPE:VOD\n\
            #EXT-X-MAP:URI=\"init.mp4?s=2\"\n#EXTINF:10.0,\ndata000.m4s?s=2\n#EXTINF:4.5,\nhttps://cf-media.sndcdn.com/data001.m4s\n#EXT-X-ENDLIST\n";
        let Playlist::Media(p) = parse_playlist(body, &base()).unwrap() else { panic!("media") };
        assert_eq!(p.init.as_ref().unwrap().as_str(), "https://playback.media-streaming.soundcloud.cloud/x/aac_160k/abc/init.mp4?s=2");
        assert_eq!(p.segments.len(), 2);
        assert_eq!(p.segments[1].host_str(), Some("cf-media.sndcdn.com"));
        assert!((p.duration_secs - 14.5).abs() < 1e-9);
        assert_eq!(p.segment_secs, [10.0, 4.5]);
        assert_eq!(container_of(&p).unwrap(), HlsContainer::Mp4);
    }

    #[test]
    fn parses_master_and_mp3() {
        let body = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=160000,CODECS=\"mp4a.40.2\"\nvariant/a.m3u8\n";
        assert_eq!(parse_playlist(body, &base()).unwrap(), Playlist::Master(vec![base().join("variant/a.m3u8").unwrap()]));
        let body = "#EXTM3U\n#EXTINF:9.9,\nhttps://cf-hls-media.sndcdn.com/media/0/1/abc.128.mp3?x\n";
        let Playlist::Media(p) = parse_playlist(body, &base()).unwrap() else { panic!("media") };
        assert_eq!(container_of(&p).unwrap(), HlsContainer::Mp3);
    }

    #[test]
    fn rejects_encrypted_and_ts() {
        let body = "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:1,\na.mp3\n";
        assert!(parse_playlist(body, &base()).is_err());
        let body = "#EXTM3U\n#EXT-X-KEY:METHOD=NONE\n#EXTINF:1,\na.ts\n";
        let Playlist::Media(p) = parse_playlist(body, &base()).unwrap() else { panic!("media") };
        assert!(container_of(&p).is_err());
        assert!(parse_playlist("hello", &base()).is_err());
    }

    #[test]
    fn only_soundcloud_hosts_are_fetched() {
        assert!(check_host(&Url::parse("https://evil.example/a.m4s").unwrap()).is_err());
        assert!(check_host(&base()).is_ok());
    }
}
