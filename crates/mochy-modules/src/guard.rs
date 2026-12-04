//! Keeps module traffic off localhost, the LAN and odd schemes (port of
//! Android `ModuleUrlGuard.kt`): every link a module gives (its manifest, a
//! picture, a stream, a GitHub asset) is checked here first, the HTTP client
//! re-checks each redirect hop and the addresses DNS resolves to (so a name
//! like `127.0.0.1.nip.io` can't sneak in), and bodies are read with a cap.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

const MAX_URL_LEN: usize = 4096;
const MAX_REDIRECTS: usize = 5;
const RATE_WINDOW: Duration = Duration::from_secs(10);
const RATE_MAX: usize = 60;

/// Why a fetch didn't give a body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// The link (or a redirect) points somewhere modules may not go.
    Blocked,
    /// Network error, timeout or an HTTP error status.
    Unreachable(String),
    /// The answer was bigger than allowed.
    TooBig,
    /// Too many calls from one module in a short time.
    RateLimited,
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchError::Blocked => write!(f, "blocked link"),
            FetchError::Unreachable(e) => write!(f, "{e}"),
            FetchError::TooBig => write!(f, "answer too big"),
            FetchError::RateLimited => write!(f, "too many requests"),
        }
    }
}

/// A link modules may use: `https://`, a public host name or address, no
/// user:password, no control characters.
pub fn is_safe_remote_url(raw: &str) -> bool {
    let text = raw.trim();
    if text.is_empty() || text.len() > MAX_URL_LEN || text.chars().any(|c| (c as u32) < 0x20 || c as u32 == 0x7F) {
        return false;
    }
    let Ok(parsed) = reqwest::Url::parse(text) else { return false };
    if parsed.scheme() != "https" {
        return false;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    match parsed.host() {
        Some(url::Host::Domain(d)) => is_safe_host_name(d),
        Some(url::Host::Ipv4(ip)) => !is_blocked_ip(IpAddr::V4(ip)),
        Some(url::Host::Ipv6(ip)) => !is_blocked_ip(IpAddr::V6(ip)),
        None => false,
    }
}

/// A host name modules may reach (no localhost / .local / .internal, no
/// numeric tricks like `2130706433` or `0x7f.1`).
pub fn is_safe_host_name(raw: &str) -> bool {
    let host = raw.trim().to_ascii_lowercase();
    let host = host.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.');
    if host.is_empty() {
        return false;
    }
    if host == "localhost"
        || [".localhost", ".local", ".internal", ".home.arpa", ".lan"].iter().any(|s| host.ends_with(s))
    {
        return false;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return !is_blocked_ip(ip);
    }
    !looks_like_sneaky_ip(host)
}

/// Loopback, private, link-local, CGNAT, multicast, reserved… (Android `isBlockedAddress`).
pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => {
            if v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() {
                return true;
            }
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_blocked_v4(v4);
            }
            let seg = v6.segments();
            // ULA fc00::/7, link-local fe80::/10, site-local fec0::/10
            (seg[0] & 0xfe00) == 0xfc00 || (seg[0] & 0xffc0) == 0xfe80 || (seg[0] & 0xffc0) == 0xfec0 || v6 == Ipv6Addr::LOCALHOST
        }
    }
}

fn is_blocked_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 0
        || a == 10
        || a == 127
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 198 && (b == 18 || b == 19))
        || a >= 224
}

fn looks_like_sneaky_ip(host: &str) -> bool {
    let is_hex = |p: &str| p.len() > 2 && p[..2].eq_ignore_ascii_case("0x") && p[2..].chars().all(|c| c.is_ascii_hexdigit());
    if host.chars().all(|c| c.is_ascii_digit()) || is_hex(host) {
        return true;
    }
    let parts: Vec<&str> = host.split('.').collect();
    if (2..=4).contains(&parts.len()) && parts.iter().all(|p| !p.is_empty() && (p.chars().all(|c| c.is_ascii_digit()) || is_hex(p))) {
        // a plain dotted quad was already parsed as an address; anything else numeric is a trick
        return true;
    }
    false
}

/// DNS that refuses blocked names and names resolving to blocked addresses.
struct SafeResolver;

impl Resolve for SafeResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            if !is_safe_host_name(&host) {
                return Err(format!("blocked host: {host}").into());
            }
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            if addrs.is_empty() || addrs.iter().any(|a| is_blocked_ip(a.ip())) {
                return Err(format!("blocked address for {host}").into());
            }
            let it: Addrs = Box::new(addrs.into_iter());
            Ok(it)
        })
    }
}

/// The sandboxed client every module request goes through: guarded DNS,
/// redirects re-checked (at most 5), no cookies, short timeouts.
pub fn client() -> &'static reqwest::Client {
    static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
        let policy = reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                attempt.error("too many redirects")
            } else if is_safe_remote_url(attempt.url().as_str()) {
                attempt.follow()
            } else {
                attempt.error("redirect to a blocked link")
            }
        });
        reqwest::Client::builder()
            .user_agent("Mochy")
            .dns_resolver(Arc::new(SafeResolver))
            .redirect(policy)
            .connect_timeout(Duration::from_secs(12))
            .timeout(Duration::from_secs(25))
            .build()
            .unwrap_or_default()
    });
    &CLIENT
}

/// Per-module call budget (Android: 60 calls per 10 s).
pub fn allow_rate(module_id: &str) -> bool {
    static WINDOWS: LazyLock<Mutex<HashMap<String, VecDeque<Instant>>>> = LazyLock::new(Default::default);
    let Ok(mut map) = WINDOWS.lock() else { return true };
    let now = Instant::now();
    let q = map.entry(module_id.to_owned()).or_default();
    while q.front().is_some_and(|t| now.duration_since(*t) > RATE_WINDOW) {
        q.pop_front();
    }
    if q.len() >= RATE_MAX {
        return false;
    }
    q.push_back(now);
    true
}

/// GET `url` with `Accept` (JSON by default), read at most `max_bytes`.
/// Returns the HTTP status and body; a non-2xx status is still `Ok` so the
/// caller can tell "404 = don't know the song" from a network failure.
pub async fn get_capped(url: &str, accept: &str, max_bytes: usize, timeout: Duration) -> Result<(u16, Vec<u8>), FetchError> {
    if !is_safe_remote_url(url) {
        return Err(FetchError::Blocked);
    }
    let fut = async {
        let mut resp = client()
            .get(url.trim())
            .header(reqwest::header::ACCEPT, accept)
            .send()
            .await
            .map_err(|e| if is_blocked_error(&e) { FetchError::Blocked } else { FetchError::Unreachable(short_error(&e)) })?;
        let status = resp.status().as_u16();
        if resp.content_length().is_some_and(|n| n as usize > max_bytes) {
            return Err(FetchError::TooBig);
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| FetchError::Unreachable(short_error(&e)))? {
            if body.len() + chunk.len() > max_bytes {
                return Err(FetchError::TooBig);
            }
            body.extend_from_slice(&chunk);
        }
        Ok((status, body))
    };
    match tokio::time::timeout(timeout, fut).await {
        Ok(r) => r,
        Err(_) => Err(FetchError::Unreachable("timed out".into())),
    }
}

/// An answer with its headers (names lowercase), for the built-in modules.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// GET `url` with the given request headers through the guarded client,
/// reading at most `max_bytes` (a ranged read stops there too).
pub async fn get_with(url: &str, headers: &[(&str, String)], max_bytes: usize, timeout: Duration) -> Result<Answer, FetchError> {
    if !is_safe_remote_url(url) {
        return Err(FetchError::Blocked);
    }
    let fut = async {
        let mut req = client().get(url.trim());
        for (k, v) in headers {
            req = req.header(*k, v.as_str());
        }
        let mut resp = req.send().await.map_err(|e| if is_blocked_error(&e) { FetchError::Blocked } else { FetchError::Unreachable(short_error(&e)) })?;
        let status = resp.status().as_u16();
        let headers: Vec<(String, String)> =
            resp.headers().iter().filter_map(|(k, v)| v.to_str().ok().map(|v| (k.as_str().to_ascii_lowercase(), v.to_owned()))).collect();
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| FetchError::Unreachable(short_error(&e)))? {
            let room = max_bytes.saturating_sub(body.len());
            body.extend_from_slice(&chunk[..chunk.len().min(room)]);
            if body.len() >= max_bytes {
                break;
            }
        }
        Ok(Answer { status, headers, body })
    };
    match tokio::time::timeout(timeout, fut).await {
        Ok(r) => r,
        Err(_) => Err(FetchError::Unreachable("timed out".into())),
    }
}

/// [`get_capped`] for a 2xx text answer.
pub async fn get_text(url: &str, max_bytes: usize, timeout: Duration) -> Result<String, FetchError> {
    let (status, body) = get_capped(url, "application/json", max_bytes, timeout).await?;
    if !(200..300).contains(&status) {
        return Err(FetchError::Unreachable(format!("HTTP {status}")));
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

fn is_blocked_error(e: &reqwest::Error) -> bool {
    let mut src: Option<&dyn std::error::Error> = Some(e);
    while let Some(s) = src {
        let text = s.to_string();
        if text.contains("blocked host") || text.contains("blocked address") || text.contains("blocked link") {
            return true;
        }
        src = s.source();
    }
    false
}

fn short_error(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "timed out".into()
    } else if e.is_connect() {
        "couldn't connect".into()
    } else if let Some(s) = e.status() {
        format!("HTTP {}", s.as_u16())
    } else {
        "network error".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_public_https_links() {
        assert!(is_safe_remote_url("https://example.com/manifest.json"));
        assert!(is_safe_remote_url("https://my-flac.example:8443/a?b=c"));
        assert!(is_safe_remote_url("https://8.8.8.8/x"));
        assert!(is_safe_remote_url("https://raw.githubusercontent.com/you/midnight/main/manifest.json"));
    }

    #[test]
    fn refuses_other_schemes_and_credentials() {
        assert!(!is_safe_remote_url("http://example.com"));
        assert!(!is_safe_remote_url("file:///C:/Windows/win.ini"));
        assert!(!is_safe_remote_url("ftp://example.com"));
        assert!(!is_safe_remote_url("https://user:pass@example.com/"));
        assert!(!is_safe_remote_url("https://exa\nmple.com/"));
        assert!(!is_safe_remote_url(""));
        assert!(!is_safe_remote_url(&format!("https://example.com/{}", "a".repeat(5000))));
    }

    #[test]
    fn refuses_local_and_private_hosts() {
        for bad in [
            "https://localhost/",
            "https://foo.localhost/",
            "https://printer.local/",
            "https://db.internal/",
            "https://127.0.0.1/",
            "https://10.0.0.5/",
            "https://172.16.3.4/",
            "https://192.168.1.1/",
            "https://169.254.169.254/latest/meta-data",
            "https://100.64.0.1/",
            "https://0.0.0.0/",
            "https://[::1]/",
            "https://[fd00::1]/",
            "https://[fe80::1]/",
            "https://[::ffff:127.0.0.1]/",
            "https://2130706433/",
            "https://0x7f000001/",
            "https://0177.0.0.1/",
            "https://127.1/",
        ] {
            assert!(!is_safe_remote_url(bad), "{bad} should be blocked");
        }
    }

    #[test]
    fn blocked_ip_ranges() {
        assert!(is_blocked_ip("224.0.0.1".parse().unwrap()));
        assert!(is_blocked_ip("198.18.0.1".parse().unwrap()));
        assert!(!is_blocked_ip("1.1.1.1".parse().unwrap()));
        assert!(!is_blocked_ip("2606:4700::1111".parse().unwrap()));
    }

    #[test]
    fn rate_limit_kicks_in() {
        let id = "test.rate.module";
        let ok = (0..RATE_MAX).all(|_| allow_rate(id));
        assert!(ok);
        assert!(!allow_rate(id));
    }

    #[tokio::test]
    async fn blocked_link_never_hits_the_network() {
        assert_eq!(get_capped("https://127.0.0.1/x", "*/*", 10, Duration::from_secs(1)).await, Err(FetchError::Blocked));
    }
}
