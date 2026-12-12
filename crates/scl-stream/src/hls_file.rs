//! An HLS stream served as one seekable file over loopback HTTP, so a
//! player that streams ranged HTTP starts at once instead of after the whole
//! download.
//!
//! Opening learns every segment's size (parallel `HEAD`s, well under a
//! second even for hour-long mixes), which fixes the byte layout:
//! `init section + segment index + segments`. For fMP4 a `sidx` box built
//! from the `#EXTINF` durations sits after the init section so a demuxer can
//! jump straight to the fragment a seek lands in. Range requests fetch the
//! segments they touch (each segment once, shared) while a background task
//! downloads everything in order; when that finishes the same bytes are
//! written to `save_to` and later requests read that file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::{OnceCell, Semaphore};
use url::Url;

use crate::error::{Error, Result};
use crate::hls::{check_host, container_of, fetch_media_playlist, get_bytes, HlsContainer, ATTEMPTS, CONCURRENCY, MAX_BYTES};

/// Parallel requests while learning segment sizes.
const PROBE_CONCURRENCY: usize = 32;
/// Enough of a segment for its size (`Content-Range`) and its `sidx`.
const PROBE_RANGE: &str = "bytes=0-1023";
/// Most bytes one response carries; clients resume past it with another range.
const MAX_RESPONSE: u64 = 8 * 1024 * 1024;
/// Streams kept downloading at once (the playing one and the next).
const MAX_LIVE: usize = 3;

struct Segment {
    url: Url,
    offset: u64,
    len: u64,
    data: OnceCell<Bytes>,
}

struct Live {
    http: reqwest::Client,
    /// Init section (+ `sidx`).
    head: Bytes,
    segments: Vec<Segment>,
    total: u64,
    mime: &'static str,
    cancel: AtomicBool,
}

impl Live {
    async fn segment(&self, i: usize) -> Result<Bytes> {
        let s = &self.segments[i];
        s.data
            .get_or_try_init(|| async {
                let b = get_bytes(&self.http, &s.url).await?;
                if b.len() as u64 != s.len {
                    return Err(Error::Resolve(format!("segment {i} is {} bytes, expected {}", b.len(), s.len)));
                }
                Ok(Bytes::from(b))
            })
            .await
            .cloned()
    }

    /// Bytes `start..end` (exclusive), fetching the segments they cover
    /// (all at once).
    async fn read(self: &Arc<Self>, start: u64, end: u64) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity((end - start) as usize);
        let head_len = self.head.len() as u64;
        if start < head_len {
            out.extend_from_slice(&self.head[start as usize..end.min(head_len) as usize]);
        }
        let first = self.segments.partition_point(|s| s.offset + s.len <= start);
        let last = self.segments.partition_point(|s| s.offset < end);
        for i in (first + 1)..last {
            if self.segments[i].data.get().is_none() {
                let me = self.clone();
                tokio::spawn(async move { me.segment(i).await });
            }
        }
        for i in first..self.segments.len() {
            let s = &self.segments[i];
            if s.offset >= end {
                break;
            }
            let data = self.segment(i).await?;
            let from = start.max(s.offset) - s.offset;
            let to = end.min(s.offset + s.len) - s.offset;
            out.extend_from_slice(&data[from as usize..to as usize]);
        }
        Ok(out)
    }

    /// Every segment, in order, a few at a time; then the whole file.
    async fn download_all(self: Arc<Self>, save_to: &Path) -> Result<()> {
        let sem = Arc::new(Semaphore::new(CONCURRENCY));
        let mut set = tokio::task::JoinSet::new();
        for i in 0..self.segments.len() {
            let permit = sem.clone().acquire_owned().await.map_err(|_| Error::MissingStreamUrl)?;
            if self.cancel.load(Ordering::Relaxed) {
                return Err(Error::Resolve("cancelled".into()));
            }
            let me = self.clone();
            set.spawn(async move {
                let _permit = permit;
                me.segment(i).await.map(|_| ())
            });
        }
        while let Some(r) = set.join_next().await {
            r.map_err(|e| Error::Resolve(format!("segment task: {e}")))??;
        }
        let mut file = Vec::with_capacity(self.total as usize);
        file.extend_from_slice(&self.head);
        for s in &self.segments {
            file.extend_from_slice(s.data.get().ok_or(Error::MissingStreamUrl)?);
        }
        let part = save_to.with_extension("part");
        if let Some(dir) = save_to.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        tokio::fs::write(&part, &file).await?;
        tokio::fs::rename(&part, save_to).await?;
        Ok(())
    }
}

enum Entry {
    Live(Arc<Live>),
    /// Fully downloaded: the same bytes, on disk.
    Disk { path: PathBuf, mime: &'static str },
}

#[derive(Default)]
struct Registry {
    entries: HashMap<String, Entry>,
    /// Live keys, oldest first.
    order: Vec<String>,
}

struct Inner {
    registry: Mutex<Registry>,
    /// Per-process path secret, so other local programs can't guess URLs.
    secret: String,
}

/// The loopback server. One per process is enough; see [`HlsFileServer::start`].
pub struct HlsFileServer {
    port: u16,
    inner: Arc<Inner>,
}

/// A stream opened by [`HlsFileServer::open`].
pub struct OpenedFile {
    /// `http://127.0.0.1:<port>/…`, ranged GETs welcome.
    pub url: String,
    pub container: HlsContainer,
    pub total_bytes: u64,
    pub duration_secs: f64,
    /// Resolves once the whole stream is saved (`Ok(path)`), or failed.
    pub saved: tokio::sync::oneshot::Receiver<Result<PathBuf>>,
}

impl HlsFileServer {
    /// Bind `127.0.0.1` on an ephemeral port and serve on the current
    /// tokio runtime.
    pub async fn start() -> Result<HlsFileServer> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let salt = &listener as *const _ as usize as u128;
        let secret = format!("{:x}", nanos ^ (u128::from(std::process::id()) << 64) ^ (salt << 32));
        let inner = Arc::new(Inner { registry: Mutex::new(Registry::default()), secret });
        let app = Router::new().route("/hls/{secret}/{key}", get(serve)).with_state(inner.clone());
        tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, app).await {
                tracing::warn!("HLS file server stopped: {e}");
            }
        });
        Ok(HlsFileServer { port, inner })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    fn url_of(&self, key: &str) -> String {
        format!("http://127.0.0.1:{}/hls/{}/{key}", self.port, self.inner.secret)
    }

    /// Serve the HLS playlist at `playlist_url` under `key` (letters, digits,
    /// `-`, `_`). The whole stream is also saved as `save_dir/<key>.<ext>`.
    pub async fn open(&self, http: &reqwest::Client, key: &str, playlist_url: &str, save_dir: &Path) -> Result<OpenedFile> {
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err(Error::Resolve(format!("bad stream key: {key}")));
        }
        let playlist = fetch_media_playlist(http, playlist_url).await?;
        let container = container_of(&playlist)?;
        let save_to = save_dir.join(format!("{key}.{}", container.extension()));
        let probed = probe_segments(http, &playlist.segments).await?;
        let sizes: Vec<u64> = probed.iter().map(|p| p.len).collect();
        let mut head = match &playlist.init {
            Some(u) => get_bytes(http, u).await?,
            None => Vec::new(),
        };
        if container == HlsContainer::Mp4 {
            let (timescale, durations) = timeline(&playlist.segment_secs, &probed);
            head.extend_from_slice(&sidx_box(timescale, &durations, &sizes));
        }
        let mut offset = head.len() as u64;
        let mut segments = Vec::with_capacity(sizes.len());
        for (url, len) in playlist.segments.iter().zip(&sizes) {
            segments.push(Segment { url: url.clone(), offset, len: *len, data: OnceCell::new() });
            offset += len;
        }
        if offset > MAX_BYTES as u64 {
            return Err(Error::Resolve("HLS stream is too large".into()));
        }
        let live = Arc::new(Live {
            http: http.clone(),
            head: Bytes::from(head),
            segments,
            total: offset,
            mime: container.mime(),
            cancel: AtomicBool::new(false),
        });
        {
            let mut reg = self.inner.registry.lock().unwrap_or_else(|e| e.into_inner());
            reg.order.retain(|k| k != key);
            reg.order.push(key.to_owned());
            while reg.order.len() > MAX_LIVE {
                let old = reg.order.remove(0);
                if let Some(Entry::Live(l)) = reg.entries.remove(&old) {
                    l.cancel.store(true, Ordering::Relaxed);
                }
            }
            reg.entries.insert(key.to_owned(), Entry::Live(live.clone()));
        }
        let (tx, saved) = tokio::sync::oneshot::channel();
        let (inner, key_owned, mime) = (self.inner.clone(), key.to_owned(), container.mime());
        tokio::spawn(async move {
            let r = live.clone().download_all(&save_to).await;
            if r.is_ok() {
                let mut reg = inner.registry.lock().unwrap_or_else(|e| e.into_inner());
                // still ours (not replaced by a newer open of the same key)
                if matches!(reg.entries.get(&key_owned), Some(Entry::Live(l)) if Arc::ptr_eq(l, &live)) {
                    reg.entries.insert(key_owned.clone(), Entry::Disk { path: save_to.clone(), mime });
                    reg.order.retain(|k| *k != key_owned);
                }
            }
            let _ = tx.send(r.map(|()| save_to));
        });
        Ok(OpenedFile {
            url: self.url_of(key),
            container,
            total_bytes: offset,
            duration_secs: playlist.duration_secs,
            saved,
        })
    }

    /// The URL of a stream still open under `key`.
    pub fn url_if_open(&self, key: &str) -> Option<String> {
        let reg = self.inner.registry.lock().unwrap_or_else(|e| e.into_inner());
        let open = match reg.entries.get(key) {
            Some(Entry::Live(_)) => true,
            // (the saved file may have been cleaned up since)
            Some(Entry::Disk { path, .. }) => path.is_file(),
            None => false,
        };
        open.then(|| self.url_of(key))
    }
}

/// What probing a segment learned.
struct Probed {
    len: u64,
    /// (timescale, duration) from the segment's own `sidx`, when it has one.
    timing: Option<(u32, u64)>,
}

/// Every segment's size (and exact duration) from its first bytes, fetched
/// in parallel.
async fn probe_segments(http: &reqwest::Client, segments: &[Url]) -> Result<Vec<Probed>> {
    let sem = Arc::new(Semaphore::new(PROBE_CONCURRENCY));
    let mut set = tokio::task::JoinSet::new();
    for (i, u) in segments.iter().enumerate() {
        check_host(u)?;
        let (http, sem, u) = (http.clone(), sem.clone(), u.clone());
        set.spawn(async move {
            let _permit = sem.acquire_owned().await.map_err(|_| Error::MissingStreamUrl)?;
            let mut last = None;
            for attempt in 0..ATTEMPTS {
                if attempt > 0 {
                    tokio::time::sleep(Duration::from_millis(300 * u64::from(attempt))).await;
                }
                match http.get(u.clone()).header(header::RANGE, PROBE_RANGE).send().await {
                    Ok(r) if r.status() == StatusCode::PARTIAL_CONTENT => {
                        let total = r
                            .headers()
                            .get(header::CONTENT_RANGE)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| v.rsplit('/').next())
                            .and_then(|v| v.trim().parse::<u64>().ok());
                        let Some(len) = total else {
                            return Err(Error::Resolve("segment size unknown".into()));
                        };
                        match r.bytes().await {
                            Ok(b) => return Ok((i, Probed { len, timing: segment_timing(&b) })),
                            Err(e) => last = Some(Error::Http(e)),
                        }
                    }
                    // range ignored: the whole segment came
                    Ok(r) if r.status().is_success() => match r.bytes().await {
                        Ok(b) => return Ok((i, Probed { len: b.len() as u64, timing: segment_timing(&b) })),
                        Err(e) => last = Some(Error::Http(e)),
                    },
                    Ok(r) => {
                        let status = r.status().as_u16();
                        last = Some(Error::Api { status, endpoint: u.path().to_string() });
                        if matches!(status, 401 | 403 | 404 | 410) {
                            break;
                        }
                    }
                    Err(e) => last = Some(Error::Http(e)),
                }
            }
            Err(last.unwrap_or(Error::MissingStreamUrl))
        });
    }
    let mut out: Vec<Option<Probed>> = (0..segments.len()).map(|_| None).collect();
    while let Some(r) = set.join_next().await {
        let (i, p) = r.map_err(|e| Error::Resolve(format!("probe task: {e}")))??;
        out[i] = Some(p);
    }
    out.into_iter().map(|p| p.ok_or(Error::MissingStreamUrl)).collect()
}

/// (timescale, duration) of an fMP4 segment from the `sidx` among its first
/// boxes (before its `moof`).
fn segment_timing(b: &[u8]) -> Option<(u32, u64)> {
    let be32 = |at: usize| b.get(at..at + 4).map(|x| u32::from_be_bytes(x.try_into().unwrap()));
    let mut at = 0usize;
    while let (Some(size), Some(kind)) = (be32(at), b.get(at + 4..at + 8)) {
        match kind {
            b"sidx" => {
                let version = *b.get(at + 8)?;
                let timescale = be32(at + 16)?;
                // earliest pts + first offset: 4+4 (v0) or 8+8 (v1), then reserved
                let count_at = at + 20 + if version == 0 { 8 } else { 16 } + 2;
                let count = b.get(count_at..count_at + 2).map(|x| u16::from_be_bytes(x.try_into().unwrap()))?;
                let mut dur = 0u64;
                for r in 0..usize::from(count) {
                    dur += u64::from(be32(count_at + 2 + 12 * r + 4)?);
                }
                return (timescale > 0 && dur > 0).then_some((timescale, dur));
            }
            b"moof" | b"mdat" => return None,
            _ if size < 8 => return None,
            _ => at += size as usize,
        }
    }
    None
}

/// The fragments' timescale and durations: exact from the segments' own
/// indexes when they all have one, else the playlist's (in ms; rounded
/// cumulatively so rounding never drifts).
fn timeline(secs: &[f64], probed: &[Probed]) -> (u32, Vec<u64>) {
    let first = probed.first().and_then(|p| p.timing).map(|t| t.0);
    if let Some(ts) = first.filter(|ts| probed.iter().all(|p| p.timing.is_some_and(|t| t.0 == *ts))) {
        return (ts, probed.iter().filter_map(|p| p.timing.map(|t| t.1)).collect());
    }
    let mut at = 0.0;
    let ms = secs
        .iter()
        .map(|d| {
            let start = (at * 1000.0_f64).round() as u64;
            at += d;
            (at * 1000.0_f64).round() as u64 - start
        })
        .collect();
    (1000, ms)
}

/// A version-1 `sidx` box indexing fragments that start right after it.
pub fn sidx_box(timescale: u32, durations: &[u64], sizes: &[u64]) -> Vec<u8> {
    let n = sizes.len().min(durations.len()).min(u16::MAX as usize);
    let mut b = Vec::with_capacity(40 + 12 * n);
    b.extend_from_slice(&((40 + 12 * n) as u32).to_be_bytes());
    b.extend_from_slice(b"sidx");
    b.extend_from_slice(&[1, 0, 0, 0]); // version 1, no flags
    b.extend_from_slice(&1u32.to_be_bytes()); // reference id (track 1)
    b.extend_from_slice(&timescale.to_be_bytes());
    b.extend_from_slice(&0u64.to_be_bytes()); // earliest presentation time
    b.extend_from_slice(&0u64.to_be_bytes()); // first offset (fragments follow)
    b.extend_from_slice(&0u16.to_be_bytes());
    b.extend_from_slice(&(n as u16).to_be_bytes());
    for i in 0..n {
        b.extend_from_slice(&((sizes[i] as u32) & 0x7fff_ffff).to_be_bytes());
        b.extend_from_slice(&(durations[i] as u32).to_be_bytes());
        b.extend_from_slice(&0x9000_0000u32.to_be_bytes()); // starts with SAP type 1
    }
    b
}

/// `bytes=a-b` / `bytes=a-` → (a, Some(b) | None).
fn parse_range(headers: &HeaderMap) -> Option<(u64, Option<u64>)> {
    let v = headers.get(header::RANGE)?.to_str().ok()?.trim().strip_prefix("bytes=")?;
    let (a, b) = v.split_once('-')?;
    let a = a.trim().parse().ok()?;
    let b = b.trim();
    Some((a, if b.is_empty() { None } else { Some(b.parse().ok()?) }))
}

async fn serve(State(inner): State<Arc<Inner>>, UrlPath((secret, key)): UrlPath<(String, String)>, headers: HeaderMap) -> Response {
    if secret != inner.secret {
        return StatusCode::NOT_FOUND.into_response();
    }
    enum Src {
        Live(Arc<Live>),
        Disk(PathBuf, &'static str),
    }
    let src = {
        let reg = inner.registry.lock().unwrap_or_else(|e| e.into_inner());
        match reg.entries.get(&key) {
            Some(Entry::Live(l)) => Src::Live(l.clone()),
            Some(Entry::Disk { path, mime }) => Src::Disk(path.clone(), mime),
            None => return StatusCode::NOT_FOUND.into_response(),
        }
    };
    let (total, mime) = match &src {
        Src::Live(l) => (l.total, l.mime),
        Src::Disk(p, mime) => match tokio::fs::metadata(p).await {
            Ok(m) => (m.len(), *mime),
            Err(_) => return StatusCode::NOT_FOUND.into_response(),
        },
    };
    let (ranged, start, end_incl) = match parse_range(&headers) {
        Some((a, b)) => (true, a, b.unwrap_or(u64::MAX).min(total.saturating_sub(1))),
        None => (false, 0, total.saturating_sub(1)),
    };
    if start >= total || end_incl < start {
        return (StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE, format!("bytes */{total}"))]).into_response();
    }
    // keep responses bounded; ranged clients ask again for the rest
    let end = (end_incl + 1).min(start + MAX_RESPONSE);
    let body = match &src {
        Src::Live(l) => l.read(start, end).await,
        Src::Disk(p, _) => read_file(p, start, end).await,
    };
    let body = match body {
        Ok(b) => b,
        Err(e) => {
            tracing::debug!("HLS file read failed: {e}");
            return StatusCode::BAD_GATEWAY.into_response();
        }
    };
    let status = if ranged { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK };
    let mut resp = (status, Body::from(body)).into_response();
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, header::HeaderValue::from_static(mime));
    h.insert(header::ACCEPT_RANGES, header::HeaderValue::from_static("bytes"));
    if ranged {
        if let Ok(v) = header::HeaderValue::from_str(&format!("bytes {start}-{}/{total}", end - 1)) {
            h.insert(header::CONTENT_RANGE, v);
        }
    }
    resp
}

async fn read_file(path: &Path, start: u64, end: u64) -> Result<Vec<u8>> {
    let mut f = tokio::fs::File::open(path).await?;
    f.seek(std::io::SeekFrom::Start(start)).await?;
    let mut buf = vec![0u8; (end - start) as usize];
    f.read_exact(&mut buf).await?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidx_layout() {
        let b = sidx_box(44_100, &[441_000, 220_500], &[100, 200]);
        assert_eq!(b.len(), 40 + 24);
        assert_eq!(u32::from_be_bytes(b[0..4].try_into().unwrap()) as usize, b.len());
        assert_eq!(&b[4..8], b"sidx");
        assert_eq!(u16::from_be_bytes(b[38..40].try_into().unwrap()), 2);
        assert_eq!(u32::from_be_bytes(b[40..44].try_into().unwrap()), 100);
        assert_eq!(u32::from_be_bytes(b[56..60].try_into().unwrap()), 220_500);
        // a segment's own index reads back
        let mut seg = b"\0\0\0\x18stypmsdh\0\0\0\0msdhmsix".to_vec();
        seg.extend_from_slice(&b);
        assert_eq!(segment_timing(&seg), Some((44_100, 661_500)));
    }

    #[test]
    fn playlist_timeline_never_drifts() {
        let probed: Vec<Probed> = (0..3).map(|_| Probed { len: 1, timing: None }).collect();
        let (ts, d) = timeline(&[10.0, 10.0005, 4.4995], &probed);
        assert_eq!((ts, d.iter().sum::<u64>()), (1000, 24_500));
        let exact: Vec<Probed> = (0..2).map(|i| Probed { len: 1, timing: Some((48_000, 1000 + i)) }).collect();
        assert_eq!(timeline(&[1.0, 1.0], &exact), (48_000, vec![1000, 1001]));
    }

    #[test]
    fn ranges() {
        let mut h = HeaderMap::new();
        h.insert(header::RANGE, "bytes=5-9".parse().unwrap());
        assert_eq!(parse_range(&h), Some((5, Some(9))));
        h.insert(header::RANGE, "bytes=7-".parse().unwrap());
        assert_eq!(parse_range(&h), Some((7, None)));
    }
}
