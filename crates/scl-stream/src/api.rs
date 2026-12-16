use std::collections::HashSet;
use std::env;
use std::time::Duration;

use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, ORIGIN, REFERER, RETRY_AFTER};
use reqwest::StatusCode;
use serde::de::DeserializeOwned;
use tokio::sync::Mutex;
use url::Url;

use crate::client_id::{extract_client_id_from_js, extract_script_urls, SOUNDCLOUD_HOME};
use crate::client_id_cache;
use crate::error::{Error, Result};
use crate::hydration::{extract_api_client_id, extract_resolve_result};
use crate::types::{Collection, Playlist, ResolveResult, StreamResponse, Track, User};

pub const DEFAULT_API_BASE: &str = "https://api-v2.soundcloud.com";

/// Public pages that embed a fresh `apiClient` / `client_id`. They are tried
/// in order, so a block on the homepage or one locale does not disable the
/// client.
const CLIENT_ID_PAGES: &[&str] = &[
    SOUNDCLOUD_HOME,
    "https://soundcloud.com/discover",
    "https://soundcloud.com/search?q=music",
];

pub const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const API_ACCEPT: &str = "application/json, text/javascript, */*; q=0.01";
const HOMEPAGE_ACCEPT: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";

fn add_api_headers(request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    request
        .header(ACCEPT, API_ACCEPT)
        .header(ACCEPT_LANGUAGE, "en-US,en;q=0.9")
        .header(ORIGIN, SOUNDCLOUD_HOME)
        .header(REFERER, format!("{SOUNDCLOUD_HOME}/"))
}

/// Async SoundCloud API client with a cached, auto-refreshing `client_id`.
///
/// The client keeps a browser-like user agent and the headers SoundCloud
/// expects from its own web player. Authentication is transparent: when the
/// API rejects the cached id with 401/403, the id is scraped again and the
/// request is retried once.
///
/// Several fallbacks make the client resilient to SoundCloud blocking:
///
/// - `SCL_CLIENT_ID` can supply a known id manually.
/// - The last good id is persisted to disk and reused on the next start.
/// - The id is scraped from `window.__sc_hydration` first, then from JS
///   bundles, across multiple public pages.
/// - `/resolve` falls back to parsing the public track page.
/// - Search and metadata requests retry 429/5xx with backoff.
///
/// `SCL_API_BASE` can point the client at a mirror or local relay.
pub struct SoundCloudClient {
    http: reqwest::Client,
    base: String,
    client_id: Mutex<Option<String>>,
}

impl SoundCloudClient {
    pub fn new() -> Result<Self> {
        let base = env::var("SCL_API_BASE")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_API_BASE.to_string());

        Self::with_base(base)
    }

    pub fn with_base(base: impl Into<String>) -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(BROWSER_USER_AGENT)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .build()?;

        Ok(Self {
            http,
            base: base.into().trim_end_matches('/').to_string(),
            client_id: Mutex::new(None),
        })
    }

    /// Creates a client with a pre-seeded `client_id`.
    ///
    /// Useful for embedding and tests: no environment variable, disk cache or
    /// network scrape is consulted until the id is rejected and refreshed.
    pub fn with_client_id(base: impl Into<String>, client_id: impl Into<String>) -> Result<Self> {
        let client_id = client_id.into().trim().to_string();
        if client_id.is_empty() {
            return Err(Error::ClientId("client_id must not be empty".to_string()));
        }

        let mut client = Self::with_base(base)?;
        client.client_id = Mutex::new(Some(client_id));
        Ok(client)
    }

    /// Returns the cached `client_id`, scraping one if needed.
    pub async fn client_id(&self) -> Result<String> {
        self.ensure_client_id(false).await
    }

    /// Forces a scrape of a new `client_id`.
    pub async fn refresh_client_id(&self) -> Result<String> {
        self.ensure_client_id(true).await
    }

    /// The HTTP client used for API calls (browser user agent, timeouts).
    /// Handy for fetching media URLs the API returns (e.g. HLS segments).
    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// Whether a `client_id` is currently cached. Used by health endpoints.
    pub fn has_cached_client_id(&self) -> bool {
        self.client_id
            .try_lock()
            .map(|guard| guard.is_some())
            .unwrap_or(false)
    }

    async fn ensure_client_id(&self, force_refresh: bool) -> Result<String> {
        let mut cached = self.client_id.lock().await;

        if !force_refresh {
            if let Some(client_id) = cached.as_ref() {
                return Ok(client_id.clone());
            }

            if let Some(client_id) = env_client_id() {
                tracing::debug!("using client_id from SCL_CLIENT_ID");
                *cached = Some(client_id.clone());
                return Ok(client_id);
            }

            if let Some(client_id) = client_id_cache::load() {
                tracing::debug!("using client_id from disk cache");
                *cached = Some(client_id.clone());
                return Ok(client_id);
            }
        }

        let client_id = self.scrape_client_id().await?;
        client_id_cache::save(&client_id);
        *cached = Some(client_id.clone());
        Ok(client_id)
    }

    /// Tries every known source for a `client_id`:
    ///
    /// 1. `window.__sc_hydration` on the homepage and two other public pages
    ///    (a single request, no JS bundle parsing);
    /// 2. `client_id:"..."` inside every `sndcdn.com` JS bundle linked from
    ///    those pages.
    ///
    /// Failures on one page are logged and the next page is tried, so a
    /// blocked or changed homepage does not disable the whole client.
    async fn scrape_client_id(&self) -> Result<String> {
        let mut failures = Vec::new();

        for page_url in CLIENT_ID_PAGES {
            let html = match self.fetch_public_page(page_url).await {
                Ok(html) => html,
                Err(error) => {
                    tracing::debug!(page = page_url, %error, "could not read public page");
                    failures.push(format!("{page_url}: {error}"));
                    continue;
                }
            };

            if let Some(client_id) = extract_api_client_id(&html) {
                tracing::debug!(page = page_url, source = "hydration", "obtained client_id");
                return Ok(client_id);
            }

            let script_urls = extract_script_urls(&html);
            if script_urls.is_empty() {
                failures.push(format!("{page_url}: no sndcdn script URLs found"));
                continue;
            }

            // Newest bundles are usually referenced last in the HTML.
            let mut seen = HashSet::new();
            for script_url in script_urls.iter().rev() {
                if !seen.insert(script_url.as_str()) {
                    continue;
                }

                let response = match self
                    .http
                    .get(script_url.as_str())
                    .header(REFERER, format!("{SOUNDCLOUD_HOME}/"))
                    .send()
                    .await
                {
                    Ok(response) => response,
                    Err(error) => {
                        tracing::debug!(%script_url, %error, "failed to fetch JS bundle");
                        continue;
                    }
                };

                if !response.status().is_success() {
                    tracing::debug!(
                        %script_url,
                        status = response.status().as_u16(),
                        "JS bundle returned an error status"
                    );
                    continue;
                }

                // A truncated or reset bundle must not abort the whole scrape:
                // keep trying the remaining scripts and pages.
                let body = match response.text().await {
                    Ok(body) => body,
                    Err(error) => {
                        tracing::debug!(%script_url, %error, "failed to read JS bundle");
                        continue;
                    }
                };

                if let Some(client_id) = extract_client_id_from_js(&body) {
                    tracing::debug!(script_url, "extracted client_id from JS bundle");
                    return Ok(client_id);
                }
            }

            failures.push(format!(
                "{page_url}: client_id missing from hydration and JS bundles"
            ));
        }

        Err(Error::ClientId(format!(
            "all client_id sources failed: {}",
            failures.join("; ")
        )))
    }

    /// Fetches a public HTML page with browser-like headers.
    async fn fetch_public_page(&self, url: &str) -> Result<String> {
        let response = self
            .http
            .get(url)
            .header(ACCEPT, HOMEPAGE_ACCEPT)
            .header(ACCEPT_LANGUAGE, "en-US,en;q=0.9")
            .header(REFERER, format!("{SOUNDCLOUD_HOME}/"))
            .send()
            .await?;

        let status = response.status();
        if !status.is_success() {
            return Err(Error::Api {
                status: status.as_u16(),
                endpoint: url.to_string(),
            });
        }

        Ok(response.text().await?)
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        endpoint: &str,
        params: &[(&str, String)],
    ) -> Result<T> {
        let mut refreshed = false;
        let mut attempts: u32 = 0;

        loop {
            let client_id = self.ensure_client_id(false).await?;
            let url = format!("{}/{}", self.base, endpoint.trim_start_matches('/'));

            let mut query: Vec<(&str, String)> = params.to_vec();
            query.push(("client_id", client_id));

            let response = match add_api_headers(self.http.get(url.as_str()))
                .query(&query)
                .send()
                .await
            {
                Ok(response) => response,
                Err(error) => {
                    attempts += 1;
                    if attempts >= 4 {
                        return Err(Error::Http(error));
                    }
                    tracing::debug!(
                        endpoint,
                        attempt = attempts,
                        %error,
                        "SoundCloud request failed, retrying"
                    );
                    tokio::time::sleep(backoff(attempts)).await;
                    continue;
                }
            };

            let status = response.status();

            if (status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN) && !refreshed
            {
                refreshed = true;
                tracing::debug!(endpoint, "SoundCloud rejected client_id, refreshing");
                self.ensure_client_id(true).await?;
                continue;
            }

            // Rate limits and transient upstream failures are common when
            // SoundCloud throttles a shared IP. Retry the same request with
            // backoff before surfacing the error.
            if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                attempts += 1;
                if attempts >= 4 {
                    return Err(Error::Api {
                        status: status.as_u16(),
                        endpoint: endpoint.to_string(),
                    });
                }
                let delay = retry_delay(&response).unwrap_or_else(|| backoff(attempts));
                tracing::debug!(
                    endpoint,
                    attempt = attempts,
                    status = status.as_u16(),
                    delay_ms = delay.as_millis(),
                    "SoundCloud throttled the request, retrying"
                );
                tokio::time::sleep(delay).await;
                continue;
            }

            if !status.is_success() {
                return Err(Error::Api {
                    status: status.as_u16(),
                    endpoint: endpoint.to_string(),
                });
            }

            return Ok(response.json::<T>().await?);
        }
    }

    /// Any API v2 endpoint as raw JSON (`client_id` added, retries as usual).
    pub async fn get_value(&self, endpoint: &str, params: &[(&str, String)]) -> Result<serde_json::Value> {
        self.get_json(endpoint, params).await
    }

    pub async fn search_tracks(&self, query: &str, limit: u32) -> Result<Vec<Track>> {
        let page: Collection<Track> = self
            .get_json(
                "search/tracks",
                &[("q", query.to_string()), ("limit", limit.to_string())],
            )
            .await?;
        Ok(page.collection)
    }

    pub async fn search_users(&self, query: &str, limit: u32) -> Result<Vec<User>> {
        let page: Collection<User> = self
            .get_json(
                "search/users",
                &[("q", query.to_string()), ("limit", limit.to_string())],
            )
            .await?;
        Ok(page.collection)
    }

    pub async fn get_track(&self, track_id: u64) -> Result<Track> {
        let endpoint = format!("tracks/{track_id}");
        self.get_json(&endpoint, &[]).await
    }

    pub async fn get_user(&self, user_id: u64) -> Result<User> {
        let endpoint = format!("users/{user_id}");
        self.get_json(&endpoint, &[]).await
    }

    pub async fn get_user_tracks(&self, user_id: u64, limit: u32) -> Result<Vec<Track>> {
        let endpoint = format!("users/{user_id}/tracks");
        let page: Collection<Track> = self
            .get_json(&endpoint, &[("limit", limit.to_string())])
            .await?;
        Ok(page.collection)
    }

    /// A user's most played tracks.
    pub async fn get_user_top_tracks(&self, user_id: u64, limit: u32) -> Result<Vec<Track>> {
        let endpoint = format!("users/{user_id}/toptracks");
        let page: Collection<Track> = self
            .get_json(&endpoint, &[("limit", limit.to_string())])
            .await?;
        Ok(page.collection)
    }

    pub async fn get_user_playlists(&self, user_id: u64, limit: u32) -> Result<Vec<Playlist>> {
        let endpoint = format!("users/{user_id}/playlists");
        let page: Collection<Playlist> = self
            .get_json(&endpoint, &[("limit", limit.to_string())])
            .await?;
        Ok(page.collection)
    }

    pub async fn get_user_related_artists(&self, user_id: u64, limit: u32) -> Result<Vec<User>> {
        let endpoint = format!("users/{user_id}/relatedartists");
        let page: Collection<User> = self
            .get_json(&endpoint, &[("limit", limit.to_string())])
            .await?;
        Ok(page.collection)
    }

    pub async fn get_tracks(&self, ids: &[u64]) -> Result<Vec<Track>> {
        let joined = ids.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
        self.get_json("tracks", &[("ids", joined)]).await
    }

    /// Resolves a public SoundCloud URL (track, playlist or user page).
    ///
    /// The `/resolve` API endpoint is tried first. If it is blocked, rate
    /// limited or changed, the same URL is fetched as a normal page and its
    /// `window.__sc_hydration` payload is parsed instead. This keeps URL
    /// resolution working when only the JSON API is unavailable.
    pub async fn resolve_url(&self, url: &str) -> Result<ResolveResult> {
        match self
            .get_json::<serde_json::Value>("resolve", &[("url", url.to_string())])
            .await
        {
            Ok(value) => ResolveResult::from_json(value).map_err(Error::Json),
            Err(api_error) => {
                tracing::debug!(
                    %url,
                    %api_error,
                    "API resolve failed, falling back to the public page"
                );

                match self.resolve_url_from_page(url).await {
                    Ok(result) => Ok(result),
                    Err(page_error) => {
                        tracing::debug!(%url, %page_error, "page hydration fallback failed");
                        Err(api_error)
                    }
                }
            }
        }
    }

    /// Resolves a URL using only the public page's hydration payload.
    async fn resolve_url_from_page(&self, url: &str) -> Result<ResolveResult> {
        let html = self.fetch_public_page(url).await?;
        extract_resolve_result(&html)
            .ok_or_else(|| Error::Resolve(format!("no usable hydration data at {url}")))
    }

    /// Exchanges a transcoding endpoint for the final, signed CDN URL.
    ///
    /// Appends `client_id` (and `track_authorization` for protected tracks),
    /// refreshes the id on 401/403, and retries transient failures with
    /// exponential backoff.
    pub async fn fetch_transcoding_url(
        &self,
        transcoding_url: &str,
        track_authorization: Option<&str>,
    ) -> Result<String> {
        let mut refreshed = false;
        let mut attempts: u32 = 0;
        let mut last_status: u16;

        loop {
            let client_id = self.ensure_client_id(false).await?;
            let mut parsed = Url::parse(transcoding_url)?;

            let has_client_id = parsed
                .query_pairs()
                .any(|(key, _)| key.as_ref() == "client_id");
            let has_authorization = parsed
                .query_pairs()
                .any(|(key, _)| key.as_ref() == "track_authorization");

            {
                let mut pairs = parsed.query_pairs_mut();
                if !has_client_id {
                    pairs.append_pair("client_id", &client_id);
                }
                if let (Some(auth), false) = (track_authorization, has_authorization) {
                    pairs.append_pair("track_authorization", auth);
                }
            }

            let response = match add_api_headers(self.http.get(parsed)).send().await {
                Ok(response) => response,
                Err(error) => {
                    attempts += 1;
                    if attempts >= 4 {
                        return Err(Error::Http(error));
                    }
                    tracing::debug!(
                        attempt = attempts,
                        %error,
                        "transcoding request failed, retrying"
                    );
                    tokio::time::sleep(backoff(attempts)).await;
                    continue;
                }
            };

            let status = response.status();
            last_status = status.as_u16();

            if status.is_success() {
                let body: StreamResponse = response.json().await?;
                return body.url.ok_or(Error::MissingStreamUrl);
            }

            if (status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN) && !refreshed
            {
                refreshed = true;
                tracing::debug!("transcoding rejected client_id, refreshing");
                self.ensure_client_id(true).await?;
                continue;
            }

            if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                attempts += 1;
                if attempts >= 4 {
                    break;
                }
                let delay = retry_delay(&response).unwrap_or_else(|| backoff(attempts));
                tracing::debug!(
                    attempt = attempts,
                    status = status.as_u16(),
                    delay_ms = delay.as_millis(),
                    "transcoding request throttled, retrying"
                );
                tokio::time::sleep(delay).await;
                continue;
            }

            break;
        }

        Err(Error::Api {
            status: last_status,
            endpoint: "transcoding".to_string(),
        })
    }
}

fn env_client_id() -> Option<String> {
    env::var("SCL_CLIENT_ID")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn backoff(attempt: u32) -> Duration {
    Duration::from_millis(500 * 2u64.pow(attempt.clamp(1, 5)))
}

/// Parses a `Retry-After` header value in seconds and caps it at 5 seconds.
///
/// SoundCloud generally sends small values, but an untrusted or misconfigured
/// relay must not be able to stall the client for minutes. HTTP-date values
/// are ignored and fall back to the normal backoff.
fn parse_retry_after(value: Option<&str>) -> Option<Duration> {
    let seconds = value?.trim().parse::<u64>().ok()?;
    let delay = Duration::from_secs(seconds);
    if delay.is_zero() {
        return None;
    }

    Some(delay.min(Duration::from_secs(5)))
}

fn retry_delay(response: &reqwest::Response) -> Option<Duration> {
    parse_retry_after(
        response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|value| value.to_str().ok()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_exponentially() {
        assert_eq!(backoff(1), Duration::from_millis(1_000));
        assert_eq!(backoff(2), Duration::from_millis(2_000));
        assert_eq!(backoff(3), Duration::from_millis(4_000));
    }

    #[test]
    fn backoff_is_capped() {
        assert_eq!(backoff(9), Duration::from_millis(16_000));
    }

    #[test]
    fn parses_retry_after_seconds() {
        assert_eq!(parse_retry_after(Some("2")), Some(Duration::from_secs(2)));
        assert_eq!(
            parse_retry_after(Some(" 120 ")),
            Some(Duration::from_secs(5))
        );
        assert_eq!(parse_retry_after(Some("0")), None);
        assert_eq!(
            parse_retry_after(Some("Wed, 21 Oct 2015 07:28:00 GMT")),
            None
        );
        assert_eq!(parse_retry_after(None), None);
    }

    #[test]
    fn seeded_client_id_is_cached() {
        let client =
            SoundCloudClient::with_client_id(DEFAULT_API_BASE, "test_id").expect("client builds");

        assert!(client.has_cached_client_id());
        assert!(SoundCloudClient::with_client_id(DEFAULT_API_BASE, "  ").is_err());
    }
}
