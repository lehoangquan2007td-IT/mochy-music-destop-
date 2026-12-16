//! Local stream proxy, mirroring Nuclear's `stream_server.rs` plus an HLS
//! playlist rewriter and a small JSON API for the demo player.
//!
//! Endpoints:
//!
//! | Path | Purpose |
//! |------|---------|
//! | `GET /health` | Liveness + cache info |
//! | `GET /api/search?q=&limit=` | Search tracks |
//! | `GET /api/resolve?track=ID` | Resolve a stream, return proxied URL |
//! | `GET /stream/{base64url}` | Progressive media proxy (Range + CORS) |
//! | `GET /hls/{base64url}` | HLS playlist proxy with URI rewriting |
//! | `GET /demo` | Browser demo using hls.js |

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use regex::Regex;
use reqwest::redirect::Policy;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use url::Url;

use crate::api::{SoundCloudClient, BROWSER_USER_AGENT};
use crate::error::{Error, Result};
use crate::home::{fetch_home, HomeFeed, HOME_TTL};
use crate::stream::{
    resolve_stream_for_track_preferred, resolve_stream_preferred, StreamPreference,
};
use crate::types::{ResolveResult, ResolvedStream, StreamProtocol, Track, TrackSummary};

/// First port tried when no port is specified (same range as Nuclear).
pub const DEFAULT_PORT_START: u16 = 9100;
/// Last port tried when no port is specified.
pub const DEFAULT_PORT_END: u16 = 9109;
/// Resolved streams are cached for slightly less than Nuclear's default
/// 1 hour expiry so a signed URL is never handed out at the edge of its life.
pub const DEFAULT_STREAM_TTL: Duration = Duration::from_secs(55 * 60);

/// Hard cap for the in-memory stream cache. Entries are cheap (a URL and a
/// small track summary), but an unbounded map would still grow forever in a
/// long-running host application.
const MAX_CACHED_STREAMS: usize = 128;

/// Domains the local proxy may fetch. Restricting this is what prevents a
/// random website from using the localhost proxy as an SSRF gateway.
const ALLOWED_PROXY_DOMAINS: &[&str] = &["soundcloud.com", "soundcloud.cloud", "sndcdn.com"];

const FORWARD_HEADERS: &[header::HeaderName] = &[
    header::CONTENT_TYPE,
    header::CONTENT_LENGTH,
    header::CONTENT_RANGE,
    header::ACCEPT_RANGES,
];

const DEMO_HTML: &str = include_str!("../static/demo.html");

#[derive(Clone)]
struct CachedStream {
    track: TrackSummary,
    stream: ResolvedStream,
}

#[derive(Clone)]
struct CachedHome {
    fetched_at: Instant,
    feed: HomeFeed,
}

struct AppState {
    soundcloud: SoundCloudClient,
    stream_http: Client,
    cache: Mutex<HashMap<u64, CachedStream>>,
    home_cache: Mutex<Option<CachedHome>>,
}

/// A bound-but-not-yet-running proxy server.
///
/// ```no_run
/// # async fn run() -> scl_stream::Result<()> {
/// let server = scl_stream::StreamServer::bind(None).await?;
/// println!("listening on {}", server.port());
/// server.run().await?;
/// # Ok(())
/// # }
/// ```
pub struct StreamServer {
    listener: TcpListener,
    state: Arc<AppState>,
}

impl StreamServer {
    /// Binds the proxy on `127.0.0.1`.
    ///
    /// With `None`, ports [`DEFAULT_PORT_START`]..=[`DEFAULT_PORT_END`] are
    /// tried in order, then an ephemeral port as a last resort.
    pub async fn bind(port_hint: Option<u16>) -> Result<Self> {
        let soundcloud = SoundCloudClient::new()?;
        let stream_http = Client::builder()
            .user_agent(BROWSER_USER_AGENT)
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(300))
            // Audio bytes must pass through untouched; never transparently
            // decompress upstream responses in the proxy.
            .no_gzip()
            // CDN redirects are common, but they must never leave the
            // SoundCloud domain allowlist.
            .redirect(Policy::custom(|attempt| {
                if attempt.previous().len() >= 8 || !is_allowed_proxy_url(attempt.url()) {
                    attempt.stop()
                } else {
                    attempt.follow()
                }
            }))
            .build()?;

        let state = Arc::new(AppState {
            soundcloud,
            stream_http,
            cache: Mutex::new(HashMap::new()),
            home_cache: Mutex::new(None),
        });

        let listener = bind_listener(port_hint).await?;

        Ok(Self { listener, state })
    }

    pub fn port(&self) -> u16 {
        self.listener
            .local_addr()
            .map(|address| address.port())
            .unwrap_or(0)
    }

    /// Serves until Ctrl+C.
    pub async fn run(self) -> Result<()> {
        let app = router(self.state);
        axum::serve(self.listener, app)
            .with_graceful_shutdown(shutdown_signal())
            .await?;
        Ok(())
    }
}

/// Starts the proxy on a background task and returns its port.
pub async fn serve_in_background(
    port_hint: Option<u16>,
) -> Result<(u16, tokio::task::JoinHandle<()>)> {
    let server = StreamServer::bind(port_hint).await?;
    let port = server.port();

    let handle = tokio::spawn(async move {
        if let Err(error) = server.run().await {
            tracing::error!(%error, "stream server stopped");
        }
    });

    Ok((port, handle))
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

async fn bind_listener(port_hint: Option<u16>) -> Result<TcpListener> {
    if let Some(port) = port_hint {
        return Ok(TcpListener::bind(("127.0.0.1", port)).await?);
    }

    for port in DEFAULT_PORT_START..=DEFAULT_PORT_END {
        match TcpListener::bind(("127.0.0.1", port)).await {
            Ok(listener) => return Ok(listener),
            Err(error) => {
                tracing::debug!(port, %error, "port busy, trying next");
            }
        }
    }

    tracing::debug!("all preferred ports busy, falling back to an ephemeral port");
    Ok(TcpListener::bind(("127.0.0.1", 0)).await?)
}

fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(demo))
        .route("/demo", get(demo))
        .route("/health", get(health))
        .route("/api/home", get(api_home))
        .route("/api/search", get(api_search))
        .route("/api/resolve", get(api_resolve))
        .route(
            "/stream/{encoded}",
            get(proxy_stream).options(options_handler),
        )
        .route("/hls/{encoded}", get(proxy_hls).options(options_handler))
        .with_state(state)
}

async fn demo() -> Html<&'static str> {
    Html(DEMO_HTML)
}

async fn health(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let cached_streams = state.cache.lock().await.len();
    let home_cached = state.home_cache.lock().await.is_some();
    axum::Json(serde_json::json!({
        "status": "ok",
        "client_id_cached": state.soundcloud.has_cached_client_id(),
        "cached_streams": cached_streams,
        "home_cached": home_cached,
    }))
}

/// Default discovery page: curated Vietnamese sections.
///
/// The feed is cached for [`HOME_TTL`]. If SoundCloud throttles a refresh,
/// the previous feed keeps being served so the home screen does not go blank.
async fn api_home(State(state): State<Arc<AppState>>) -> Response {
    let stale = {
        let cache = state.home_cache.lock().await;
        match cache.as_ref() {
            Some(cached) if cached.fetched_at.elapsed() < HOME_TTL => {
                return axum::Json(cached.feed.clone()).into_response();
            }
            Some(cached) => Some(cached.feed.clone()),
            None => None,
        }
    };

    match fetch_home(&state.soundcloud).await {
        Ok(feed) => {
            *state.home_cache.lock().await = Some(CachedHome {
                fetched_at: Instant::now(),
                feed: feed.clone(),
            });
            axum::Json(feed).into_response()
        }
        Err(error) => {
            if let Some(feed) = stale {
                tracing::debug!(%error, "home refresh failed, serving cached feed");
                axum::Json(feed).into_response()
            } else {
                json_error(StatusCode::BAD_GATEWAY, &error.to_string())
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct SearchQuery {
    q: String,
    limit: Option<u32>,
}

async fn api_search(
    State(state): State<Arc<AppState>>,
    Query(query): Query<SearchQuery>,
) -> Response {
    let search = query.q.trim();
    if search.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "query parameter `q` is required");
    }

    let limit = query.limit.unwrap_or(10).clamp(1, 50);

    match state.soundcloud.search_tracks(search, limit).await {
        Ok(tracks) => {
            let summaries: Vec<TrackSummary> = tracks.iter().map(TrackSummary::from).collect();
            axum::Json(summaries).into_response()
        }
        Err(error) => json_error(StatusCode::BAD_GATEWAY, &error.to_string()),
    }
}

#[derive(Debug, Deserialize)]
struct ResolveQuery {
    track: Option<u64>,
    url: Option<String>,
    /// `auto` (default) or `progressive`.
    prefer: Option<String>,
}

#[derive(Serialize)]
struct PlayableResponse {
    track: TrackSummary,
    protocol: StreamProtocol,
    stream_url: String,
    mime_type: Option<String>,
    duration_ms: Option<u64>,
    bitrate_kbps: Option<u32>,
}

async fn api_resolve(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ResolveQuery>,
) -> Response {
    let preference = parse_preference(query.prefer.as_deref());

    if let Some(track_id) = query.track {
        return resolve_track_id(&state, track_id, preference).await;
    }

    let Some(url) = query.url.as_deref().filter(|url| url.starts_with("http")) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "provide `track` (numeric ID) or `url`",
        );
    };

    match state.soundcloud.resolve_url(url).await {
        Ok(ResolveResult::Track(track)) => resolve_track(&state, track, preference).await,
        Ok(_) => json_error(
            StatusCode::BAD_REQUEST,
            "URL does not point to a single track",
        ),
        Err(error) => json_error(StatusCode::BAD_GATEWAY, &error.to_string()),
    }
}

fn parse_preference(value: Option<&str>) -> StreamPreference {
    match value.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("progressive") | Some("mp3") => StreamPreference::Progressive,
        _ => StreamPreference::Auto,
    }
}

async fn resolve_track_id(
    state: &Arc<AppState>,
    track_id: u64,
    preference: StreamPreference,
) -> Response {
    if preference == StreamPreference::Auto {
        if let Some(response) = cached_playable(state, track_id).await {
            return response;
        }
    }

    match resolve_stream_preferred(&state.soundcloud, track_id, preference).await {
        Ok((track, stream)) => cache_and_respond(state, &track, stream, preference).await,
        Err(error) => json_error(StatusCode::BAD_GATEWAY, &error.to_string()),
    }
}

async fn resolve_track(
    state: &Arc<AppState>,
    track: Track,
    preference: StreamPreference,
) -> Response {
    if preference == StreamPreference::Auto {
        if let Some(response) = cached_playable(state, track.id).await {
            return response;
        }
    }

    match resolve_stream_for_track_preferred(&state.soundcloud, &track, preference).await {
        Ok(stream) => cache_and_respond(state, &track, stream, preference).await,
        Err(error) => json_error(StatusCode::BAD_GATEWAY, &error.to_string()),
    }
}

async fn cached_playable(state: &AppState, track_id: u64) -> Option<Response> {
    let mut cache = state.cache.lock().await;
    let cached = cache.get(&track_id).cloned()?;

    if cached.stream.is_expired(DEFAULT_STREAM_TTL) {
        cache.remove(&track_id);
        return None;
    }

    Some(playable_response(cached.track, cached.stream))
}

fn insert_cached_stream(
    cache: &mut HashMap<u64, CachedStream>,
    track_id: u64,
    entry: CachedStream,
) {
    // Drop expired entries on every write so a long-running server does not
    // accumulate stale signed URLs.
    cache.retain(|_, cached| !cached.stream.is_expired(DEFAULT_STREAM_TTL));

    if cache.len() >= MAX_CACHED_STREAMS && !cache.contains_key(&track_id) {
        if let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, cached)| cached.stream.resolved_at)
            .map(|(id, _)| *id)
        {
            cache.remove(&oldest);
        }
    }

    cache.insert(track_id, entry);
}

async fn cache_and_respond(
    state: &AppState,
    track: &Track,
    stream: ResolvedStream,
    preference: StreamPreference,
) -> Response {
    let summary = TrackSummary::from(track);

    // Only cache the default selection. A progressive fallback is used to
    // recover from a broken HLS CDN and should not poison later requests.
    if preference == StreamPreference::Auto {
        let entry = CachedStream {
            track: summary.clone(),
            stream: stream.clone(),
        };
        insert_cached_stream(&mut *state.cache.lock().await, track.id, entry);
    }

    playable_response(summary, stream)
}

fn playable_response(track: TrackSummary, stream: ResolvedStream) -> Response {
    let encoded = encode_proxy_url(&stream.url);
    let stream_url = match stream.protocol {
        StreamProtocol::Hls => format!("/hls/{encoded}"),
        StreamProtocol::Progressive => format!("/stream/{encoded}"),
    };

    axum::Json(PlayableResponse {
        track,
        protocol: stream.protocol,
        stream_url,
        mime_type: stream.mime_type,
        duration_ms: stream.duration_ms,
        bitrate_kbps: stream.bitrate_kbps,
    })
    .into_response()
}

/// Status codes where one immediate retry is worthwhile. SoundCloud's CDN
/// occasionally returns 502/503 for the first request of a fresh signed URL
/// while it is still warming up.
const RETRYABLE_UPSTREAM_STATUS: &[u16] = &[429, 502, 503, 504];
const UPSTREAM_RETRY_DELAY: Duration = Duration::from_millis(250);

/// Sends a GET, retrying once on transient upstream failures.
///
/// Playlists and media segments are idempotent GETs, so a single retry is cheap
/// and avoids the first-play hiccup hls.js otherwise has to recover from.
async fn upstream_get(
    client: &Client,
    url: &str,
    range: Option<header::HeaderValue>,
) -> std::result::Result<reqwest::Response, reqwest::Error> {
    let build = || {
        let mut request = client.get(url);
        if let Some(range) = range.clone() {
            request = request.header(header::RANGE, range);
        }
        request
    };

    let response = build().send().await?;
    if !RETRYABLE_UPSTREAM_STATUS.contains(&response.status().as_u16()) {
        return Ok(response);
    }

    tracing::debug!(status = %response.status(), %url, "retrying upstream request");
    drop(response);
    tokio::time::sleep(UPSTREAM_RETRY_DELAY).await;
    build().send().await
}

async fn proxy_stream(
    State(state): State<Arc<AppState>>,
    Path(encoded): Path<String>,
    headers: HeaderMap,
) -> Response {
    let url = match decode_proxy_url(&encoded) {
        Ok(url) => url,
        Err(error) => return error_response(StatusCode::BAD_REQUEST, error.to_string()),
    };

    tracing::debug!(%url, range = ?headers.get(header::RANGE), "proxying stream");

    let range = headers.get(header::RANGE).cloned();
    let upstream = match upstream_get(&state.stream_http, url.as_str(), range).await {
        Ok(response) => response,
        Err(error) => {
            return error_response(
                StatusCode::BAD_GATEWAY,
                format!("upstream request failed: {error}"),
            )
        }
    };

    if !is_allowed_proxy_url(upstream.url()) {
        return error_response(
            StatusCode::BAD_GATEWAY,
            "upstream redirected outside the SoundCloud domain allowlist".to_string(),
        );
    }

    let status = upstream.status();
    if !status.is_success() && status != StatusCode::PARTIAL_CONTENT {
        return error_response(
            StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::BAD_GATEWAY),
            format!("upstream returned {status}"),
        );
    }

    let upstream_headers = upstream.headers().clone();
    let body = Body::from_stream(upstream.bytes_stream());

    let mut response = Response::builder()
        .status(status)
        .body(body)
        .expect("valid proxy response");

    for name in FORWARD_HEADERS {
        if let Some(value) = upstream_headers.get(name) {
            response.headers_mut().insert(name, value.clone());
        }
    }

    add_cors_headers(response.headers_mut());
    response
}

async fn proxy_hls(State(state): State<Arc<AppState>>, Path(encoded): Path<String>) -> Response {
    let url = match decode_proxy_url(&encoded) {
        Ok(url) => url,
        Err(error) => return error_response(StatusCode::BAD_REQUEST, error.to_string()),
    };

    let upstream = match upstream_get(&state.stream_http, url.as_str(), None).await {
        Ok(response) => response,
        Err(error) => {
            return error_response(
                StatusCode::BAD_GATEWAY,
                format!("upstream request failed: {error}"),
            )
        }
    };

    if !is_allowed_proxy_url(upstream.url()) {
        return error_response(
            StatusCode::BAD_GATEWAY,
            "upstream redirected outside the SoundCloud domain allowlist".to_string(),
        );
    }

    let status = upstream.status();
    if !status.is_success() {
        return error_response(
            StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::BAD_GATEWAY),
            format!("upstream returned {status}"),
        );
    }

    let base = upstream.url().clone();
    let playlist = match upstream.text().await {
        Ok(playlist) => playlist,
        Err(error) => {
            return error_response(
                StatusCode::BAD_GATEWAY,
                format!("failed to read playlist: {error}"),
            )
        }
    };

    if !playlist.trim_start().starts_with("#EXTM3U") {
        return error_response(
            StatusCode::BAD_GATEWAY,
            "upstream did not return an HLS playlist".to_string(),
        );
    }

    let rewritten = rewrite_playlist(&playlist, &base);

    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(rewritten))
        .expect("valid playlist response");

    add_cors_headers(response.headers_mut());
    response
}

async fn options_handler() -> Response {
    let mut response = Response::builder()
        .status(StatusCode::NO_CONTENT)
        .body(Body::empty())
        .expect("valid options response");
    add_cors_headers(response.headers_mut());
    response
}

fn add_cors_headers(headers: &mut HeaderMap) {
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        "*".parse().expect("static header value"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        "GET, HEAD, OPTIONS".parse().expect("static header value"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        "Range, Content-Type".parse().expect("static header value"),
    );
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        "Content-Range, Content-Length, Accept-Ranges"
            .parse()
            .expect("static header value"),
    );
}

fn error_response(status: StatusCode, message: String) -> Response {
    let mut response = Response::builder()
        .status(status)
        .body(Body::from(message))
        .expect("valid error response");
    add_cors_headers(response.headers_mut());
    response
}

fn json_error(status: StatusCode, message: &str) -> Response {
    let mut response =
        (status, axum::Json(serde_json::json!({ "error": message }))).into_response();
    add_cors_headers(response.headers_mut());
    response
}

/// Base64url-encodes a URL for the `/stream/{encoded}` and `/hls/{encoded}`
/// endpoints. Uses URL-safe alphabet without padding, so the result is safe
/// as a single path segment.
pub fn encode_proxy_url(url: &str) -> String {
    URL_SAFE_NO_PAD.encode(url.as_bytes())
}

/// Decodes and validates a proxied URL path segment.
///
/// Only `http(s)` URLs on a SoundCloud-owned domain are accepted, with no
/// embedded credentials. This is enforced here as well as on redirects so a
/// crafted `/stream/...` or `/hls/...` request cannot reach local services.
pub fn decode_proxy_url(encoded: &str) -> Result<String> {
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|error| Error::InvalidProxyUrl(error.to_string()))?;

    let url =
        String::from_utf8(bytes).map_err(|error| Error::InvalidProxyUrl(error.to_string()))?;

    let parsed = Url::parse(&url).map_err(|error| Error::InvalidProxyUrl(error.to_string()))?;

    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(Error::InvalidProxyUrl(
            "expected an http(s) URL".to_string(),
        ));
    }

    if !is_allowed_proxy_url(&parsed) {
        return Err(Error::InvalidProxyUrl(format!(
            "host `{}` is not a SoundCloud domain",
            parsed.host_str().unwrap_or("<missing>")
        )));
    }

    Ok(url)
}

/// Returns `true` for an `http(s)` URL whose host is `soundcloud.com`,
/// `soundcloud.cloud`, `sndcdn.com`, or a subdomain of one of them.
///
/// Matching is done on dot-delimited suffixes, so lookalikes such as
/// `soundcloud.com.evil.example` and `evil-soundcloud.com` are rejected.
pub fn is_allowed_proxy_url(url: &Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }

    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();

    ALLOWED_PROXY_DOMAINS
        .iter()
        .any(|domain| match host.strip_suffix(*domain) {
            Some(prefix) => prefix.is_empty() || prefix.ends_with('.'),
            None => false,
        })
}

fn playlist_uri_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(r#"URI="([^"]+)""#).expect("valid URI attribute regex"))
}

/// Rewrites every URI in an HLS playlist so it is fetched through this
/// server. This is what makes the proxy work for players that cannot reach
/// SoundCloud's CDN directly (CORS, custom headers, offline DNS, ...).
///
/// - Regular URI lines (segments, variant playlists) are resolved against
///   the playlist base URL and proxied.
/// - `#EXT-X-KEY`, `#EXT-X-MAP`, `#EXT-X-MEDIA`, ... `URI="..."` attributes
///   are rewritten the same way.
/// - Nested `.m3u8` playlists use `/hls/...`; everything else uses
///   `/stream/...`.
pub fn rewrite_playlist(playlist: &str, base: &Url) -> String {
    let uri_attribute = playlist_uri_regex();
    let mut output = String::with_capacity(playlist.len() + 256);

    for line in playlist.lines() {
        let trimmed = line.trim();

        if trimmed.is_empty() {
            output.push('\n');
            continue;
        }

        if trimmed.starts_with('#') {
            let rewritten = uri_attribute.replace_all(trimmed, |captures: &regex::Captures| {
                let original = &captures[1];
                format!("URI=\"{}\"", proxy_path_for(original, base))
            });
            output.push_str(&rewritten);
            output.push('\n');
            continue;
        }

        output.push_str(&proxy_path_for(trimmed, base));
        output.push('\n');
    }

    output
}

fn proxy_path_for(uri: &str, base: &Url) -> String {
    let absolute = match base.join(uri) {
        Ok(absolute) => absolute,
        Err(_) => return uri.to_string(),
    };

    // Playlists should only reference SoundCloud CDNs. If a manifest points
    // somewhere else, leave it untouched rather than emitting a proxy URL
    // that the server will reject.
    if !is_allowed_proxy_url(&absolute) {
        return absolute.to_string();
    }

    let endpoint = if absolute.path().ends_with(".m3u8") {
        "hls"
    } else {
        "stream"
    };

    format!("/{endpoint}/{}", encode_proxy_url(absolute.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stream_preference() {
        assert_eq!(parse_preference(None), StreamPreference::Auto);
        assert_eq!(parse_preference(Some("auto")), StreamPreference::Auto);
        assert_eq!(
            parse_preference(Some("progressive")),
            StreamPreference::Progressive
        );
        assert_eq!(
            parse_preference(Some(" MP3 ")),
            StreamPreference::Progressive
        );
    }

    #[test]
    fn proxy_url_roundtrip() {
        let url = "https://cf-hls-media.sndcdn.com/playlist/abc.m3u8?token=123";

        let encoded = encode_proxy_url(url);
        let decoded = decode_proxy_url(&encoded).expect("decodable");

        assert_eq!(decoded, url);
        assert!(!encoded.contains('+'));
        assert!(!encoded.contains('/'));
        assert!(!encoded.contains('='));
    }

    #[test]
    fn rejects_non_http_urls() {
        let encoded = encode_proxy_url("file:///etc/passwd");

        assert!(decode_proxy_url(&encoded).is_err());
    }

    #[test]
    fn rejects_non_soundcloud_proxy_hosts() {
        for url in [
            "http://127.0.0.1:8080/admin",
            "http://localhost/health",
            "https://soundcloud.com.evil.example/track",
            "https://evil-soundcloud.com/track",
            "https://soundcloud.com@127.0.0.1/track",
        ] {
            let encoded = encode_proxy_url(url);
            assert!(decode_proxy_url(&encoded).is_err(), "should reject {url}");
        }
    }

    #[test]
    fn accepts_soundcloud_subdomains() {
        for url in [
            "https://soundcloud.com/artist/track",
            "https://cf-hls-media.sndcdn.com/playlist/abc.m3u8",
            "https://playback.media-streaming.soundcloud.cloud/segment.aac",
            "https://soundcloud.com./artist/track",
        ] {
            let parsed = Url::parse(url).expect("valid url");
            assert!(is_allowed_proxy_url(&parsed), "should allow {url}");
        }
    }

    #[test]
    fn rejects_malformed_base64() {
        assert!(decode_proxy_url("not base64 !!!").is_err());
    }

    #[test]
    fn rewrites_master_playlist() {
        let base =
            Url::parse("https://cf-hls-media.sndcdn.com/path/master.m3u8").expect("valid base");
        let playlist = "#EXTM3U\n\
#EXT-X-STREAM-INF:BANDWIDTH=160000,CODECS=\"mp4a.40.2\"\n\
media/level_1.m3u8\n";

        let rewritten = rewrite_playlist(playlist, &base);
        let lines: Vec<&str> = rewritten.lines().collect();

        assert_eq!(lines[0], "#EXTM3U");
        assert!(lines[1].starts_with("#EXT-X-STREAM-INF"));
        assert!(lines[2].starts_with("/hls/"));

        let encoded = lines[2].trim_start_matches("/hls/");
        assert_eq!(
            decode_proxy_url(encoded).expect("decodable"),
            "https://cf-hls-media.sndcdn.com/path/media/level_1.m3u8"
        );
    }

    #[test]
    fn rewrites_segments_and_key_attributes() {
        let base =
            Url::parse("https://cf-hls-media.sndcdn.com/path/media.m3u8").expect("valid base");
        let playlist = "#EXTM3U\n\
#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\"\n\
#EXTINF:4.0,\n\
seg-1.aac\n\
#EXT-X-ENDLIST\n";

        let rewritten = rewrite_playlist(playlist, &base);
        let lines: Vec<&str> = rewritten.lines().collect();

        assert!(lines[1].starts_with("#EXT-X-KEY:"));
        assert!(lines[1].contains("/stream/"));

        let key_encoded = lines[1]
            .split("URI=\"")
            .nth(1)
            .expect("key URI")
            .trim_end_matches('"');
        assert_eq!(
            decode_proxy_url(key_encoded.trim_start_matches("/stream/")).expect("decodable"),
            "https://cf-hls-media.sndcdn.com/path/key.bin"
        );

        assert!(lines[3].starts_with("/stream/"));
        let segment = decode_proxy_url(lines[3].trim_start_matches("/stream/")).expect("decodable");
        assert_eq!(segment, "https://cf-hls-media.sndcdn.com/path/seg-1.aac");
    }

    #[test]
    fn leaves_non_soundcloud_playlist_uris_untouched() {
        let base =
            Url::parse("https://cf-hls-media.sndcdn.com/path/media.m3u8").expect("valid base");
        let playlist = "#EXTM3U\n\
https://other.example.com/a/seg-9.aac\n\
https://cf-media.sndcdn.com/a/seg-10.aac\n";

        let rewritten = rewrite_playlist(playlist, &base);
        let lines: Vec<&str> = rewritten.lines().collect();

        assert_eq!(lines[1], "https://other.example.com/a/seg-9.aac");
        assert!(lines[2].starts_with("/stream/"));
        assert_eq!(
            decode_proxy_url(lines[2].trim_start_matches("/stream/")).expect("decodable"),
            "https://cf-media.sndcdn.com/a/seg-10.aac"
        );
    }

    fn cached_entry(track_id: u64, age: Duration) -> CachedStream {
        CachedStream {
            track: TrackSummary {
                id: track_id,
                title: format!("Track {track_id}"),
                artist: "Artist".to_string(),
                duration_ms: None,
                artwork_url: None,
                artwork_url_thumbnail: None,
                permalink_url: None,
                streamable: true,
                user_id: None,
                preview: false,
            },
            stream: ResolvedStream {
                track_id,
                url: "https://cf-media.sndcdn.com/test".to_string(),
                protocol: StreamProtocol::Progressive,
                mime_type: None,
                duration_ms: None,
                bitrate_kbps: None,
                preset: None,
                resolved_at: std::time::Instant::now() - age,
            },
        }
    }

    #[test]
    fn cache_drops_expired_entries_on_insert() {
        let mut cache = HashMap::new();
        insert_cached_stream(
            &mut cache,
            1,
            cached_entry(1, DEFAULT_STREAM_TTL + Duration::from_secs(1)),
        );
        insert_cached_stream(&mut cache, 2, cached_entry(2, Duration::from_secs(1)));

        assert!(!cache.contains_key(&1));
        assert!(cache.contains_key(&2));
    }

    #[test]
    fn cache_is_bounded_and_evicts_oldest() {
        let mut cache = HashMap::new();
        let last = MAX_CACHED_STREAMS as u64 + 2;

        for track_id in 2..=last {
            insert_cached_stream(
                &mut cache,
                track_id,
                cached_entry(track_id, Duration::from_secs(track_id)),
            );
        }

        assert_eq!(cache.len(), MAX_CACHED_STREAMS);
        assert!(!cache.contains_key(&(last - 1)));
        assert!(cache.contains_key(&2));
    }
}
