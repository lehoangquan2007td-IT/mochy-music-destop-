//! Everything the stream walk needs from YouTube's JavaScript: the player
//! script (signature/`n` challenges, `signatureTimestamp`) and BotGuard
//! PoTokens for the web clients.
//!
//! The JS itself runs out of process in `mochy-signin --js-helper` (a hidden
//! WebView2 — see `crates/mochy-signin/src/js_helper.rs`), the desktop
//! counterpart of Android's `CipherWebView`, `EjsNTransformSolver` and
//! `PoTokenWebView`. When the helper is missing or broken, [`JsBackend`]
//! reports it unavailable and the walk simply skips the clients that need it.

pub mod cipher;
pub mod helper;
pub mod player;
pub mod potoken;
pub mod protocol;

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub use cipher::SignatureCipher;
pub use helper::{HelperConfig, HelperProcess};
pub use player::{PlayerInfo, PlayerJsCache};
pub use potoken::PoTokens;
pub use protocol::Solved;

use crate::StreamCandidate;
use protocol::Op;

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What the walk asks of the JS side. Implemented by [`JsRuntime`]; tests
/// plug in a mock.
pub trait JsBackend: Send + Sync + std::fmt::Debug {
    /// Whether the JS clients are worth trying at all.
    fn available(&self) -> bool;
    /// The current player script (cached on disk; `force` refetches it).
    fn player(&self, force: bool) -> BoxFut<'_, Result<PlayerInfo, String>>;
    /// Solve signature and `n` challenges with `player`.
    fn solve<'a>(&'a self, player: &'a PlayerInfo, sig: Vec<String>, n: Vec<String>) -> BoxFut<'a, Result<Solved, String>>;
    /// PoTokens for a web client request of `video_id` in session
    /// `session_id` (visitor data, or the data sync id when signed in).
    fn po_token<'a>(&'a self, video_id: &'a str, session_id: &'a str) -> BoxFut<'a, Option<PoTokens>>;
}

/// Where the JS helper and its caches live (set up by mochy-app).
#[derive(Debug, Clone)]
pub struct JsConfig {
    /// `mochy-signin.exe` next to mochy-app.exe.
    pub helper_exe: PathBuf,
    /// Player script cache (`<cache>/player_js`).
    pub player_cache_dir: PathBuf,
    /// WebView2 data folder of the helper (`<cache>/js_helper_webview`).
    pub webview_dir: PathBuf,
    /// Close the helper after this long without requests (Android: 60 s).
    pub idle: Duration,
}

const LOAD_PLAYER_TIMEOUT: Duration = Duration::from_secs(30);
const SOLVE_TIMEOUT: Duration = Duration::from_secs(10);
const BG_RUN_TIMEOUT: Duration = Duration::from_secs(30);
const BG_MINTER_TIMEOUT: Duration = Duration::from_secs(15);
const BG_MINT_TIMEOUT: Duration = Duration::from_secs(10);
/// Whole cold PoToken setup (Android `COLD_START_TIMEOUT_MS`).
const PO_TOKEN_COLD_TIMEOUT: Duration = Duration::from_secs(45);
/// After a failed mint, no new attempt for this long (Android `MINT_COOLDOWN_MS`).
const MINT_COOLDOWN: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Default)]
struct LoadedPlayer {
    /// (helper generation, player hash) the page has preprocessed.
    loaded: Option<(u64, String)>,
}

#[derive(Debug, Default)]
struct BotGuard {
    /// Helper generation whose page holds a minter.
    generation: Option<u64>,
    expires_at: Option<Instant>,
    /// Session id → token minted for it (the player-request one).
    session_tokens: std::collections::HashMap<String, String>,
}

/// The real backend: player cache + helper process + BotGuard state.
#[derive(Debug)]
pub struct JsRuntime {
    http: reqwest::Client,
    cache: PlayerJsCache,
    helper: HelperProcess,
    current: Mutex<Option<PlayerInfo>>,
    loaded: tokio::sync::Mutex<LoadedPlayer>,
    botguard: tokio::sync::Mutex<BotGuard>,
    mint_cooldown_until: Mutex<Option<Instant>>,
}

impl JsRuntime {
    pub fn new(http: reqwest::Client, cfg: JsConfig) -> Self {
        Self {
            http,
            cache: PlayerJsCache::new(cfg.player_cache_dir),
            helper: HelperProcess::new(HelperConfig { exe: cfg.helper_exe, webview_dir: cfg.webview_dir, idle: cfg.idle }),
            current: Mutex::new(None),
            loaded: tokio::sync::Mutex::new(LoadedPlayer::default()),
            botguard: tokio::sync::Mutex::new(BotGuard::default()),
            mint_cooldown_until: Mutex::new(None),
        }
    }

    pub fn helper(&self) -> &HelperProcess {
        &self.helper
    }

    async fn player_impl(&self, force: bool) -> Result<PlayerInfo, String> {
        if !force && let Some(p) = self.current.lock().expect("player lock").clone() {
            return Ok(p);
        }
        if force {
            self.cache.invalidate();
            // Even an unchanged hash is preprocessed again.
            self.loaded.lock().await.loaded = None;
        }
        let p = self.cache.get(&self.http, force).await?;
        *self.current.lock().expect("player lock") = Some(p.clone());
        Ok(p)
    }

    async fn solve_impl(&self, player: &PlayerInfo, sig: Vec<String>, n: Vec<String>) -> Result<Solved, String> {
        if sig.is_empty() && n.is_empty() {
            return Ok(Solved::default());
        }
        {
            let mut loaded = self.loaded.lock().await;
            let generation = self.helper.ensure_running().await?;
            if loaded.loaded.as_ref() != Some(&(generation, player.hash.clone())) {
                let t = Instant::now();
                let r = self
                    .helper
                    .request(
                        Op::LoadPlayer { hash: player.hash.clone(), path: player.path.to_string_lossy().into_owned() },
                        LOAD_PLAYER_TIMEOUT,
                    )
                    .await?;
                if r["sig"] != true && r["n"] != true {
                    return Err("solver found neither the sig nor the n function".into());
                }
                tracing::info!(
                    target: "mochy_innertube::js",
                    hash = %player.hash, sig = %r["sig"], n = %r["n"], ms = t.elapsed().as_millis() as u64,
                    "player script loaded in the JS helper"
                );
                loaded.loaded = Some((generation, player.hash.clone()));
            }
        }
        let r = self.helper.request(Op::Solve { hash: player.hash.clone(), sig, n }, SOLVE_TIMEOUT).await;
        if r.is_err() {
            // The page may have lost the player (restart): load again next time.
            self.loaded.lock().await.loaded = None;
        }
        serde_json::from_value(r?).map_err(|e| format!("solve answer: {e}"))
    }

    fn cooling_down(&self) -> bool {
        self.mint_cooldown_until.lock().expect("cooldown lock").is_some_and(|t| Instant::now() < t)
    }

    async fn mint(&self, identifier: &str) -> Result<String, String> {
        let r = self.helper.request(Op::BgMint { identifier: identifier.to_string() }, BG_MINT_TIMEOUT).await?;
        let bytes: Vec<u8> = serde_json::from_value(r["token"].clone()).map_err(|e| format!("mint answer: {e}"))?;
        if bytes.is_empty() {
            return Err("empty PoToken".into());
        }
        Ok(potoken::token_to_base64(&bytes))
    }

    async fn po_token_impl(&self, video_id: &str, session_id: &str) -> Result<PoTokens, String> {
        let mut bg = self.botguard.lock().await;
        let generation = self.helper.ensure_running().await?;
        let fresh = bg.generation == Some(generation) && bg.expires_at.is_some_and(|t| Instant::now() < t);
        if !fresh {
            let t = Instant::now();
            *bg = BotGuard::default();
            let challenge = potoken::fetch_challenge(&self.http).await?;
            let r = self.helper.request(Op::BgRun { challenge }, BG_RUN_TIMEOUT).await?;
            let response = r["botguard_response"].as_str().ok_or("bg_run: no botguard response")?.to_string();
            let (integrity_token, lifetime) = potoken::fetch_integrity_token(&self.http, &response).await?;
            self.helper.request(Op::BgMinter { integrity_token }, BG_MINTER_TIMEOUT).await?;
            // Like Android: treat it as expired 10 minutes early.
            let lifetime = Duration::from_secs(lifetime.max(60)).saturating_sub(Duration::from_secs(600)).max(Duration::from_secs(60));
            bg.generation = Some(generation);
            bg.expires_at = Some(Instant::now() + lifetime);
            tracing::info!(target: "mochy_innertube::js", ms = t.elapsed().as_millis() as u64, "BotGuard minter ready");
        }
        // Android's pairing (PoTokenResult.kt): the session-bound token goes
        // in the player request, the video-bound one on the URL as `pot=`.
        // Measured 2026-12-01: the opposite pairing (yt-dlp's documented
        // one) got WEB_REMIX URLs cut off at the untokened window for some
        // songs; this one served all of them in full.
        let player = match bg.session_tokens.get(session_id) {
            Some(t) => t.clone(),
            None => {
                let t = self.mint(session_id).await?;
                bg.session_tokens.insert(session_id.to_string(), t.clone());
                t
            }
        };
        let streaming = self.mint(video_id).await?;
        Ok(PoTokens { player, streaming })
    }
}

impl JsBackend for JsRuntime {
    fn available(&self) -> bool {
        self.helper.available()
    }

    fn player(&self, force: bool) -> BoxFut<'_, Result<PlayerInfo, String>> {
        Box::pin(self.player_impl(force))
    }

    fn solve<'a>(&'a self, player: &'a PlayerInfo, sig: Vec<String>, n: Vec<String>) -> BoxFut<'a, Result<Solved, String>> {
        Box::pin(self.solve_impl(player, sig, n))
    }

    fn po_token<'a>(&'a self, video_id: &'a str, session_id: &'a str) -> BoxFut<'a, Option<PoTokens>> {
        Box::pin(async move {
            if self.cooling_down() {
                tracing::debug!(target: "mochy_innertube::js", "PoToken skipped: cooling down after a failure");
                return None;
            }
            match tokio::time::timeout(PO_TOKEN_COLD_TIMEOUT, self.po_token_impl(video_id, session_id)).await {
                Ok(Ok(t)) => Some(t),
                Ok(Err(e)) => {
                    tracing::warn!(target: "mochy_innertube::js", "PoToken failed: {e}");
                    *self.mint_cooldown_until.lock().expect("cooldown lock") = Some(Instant::now() + MINT_COOLDOWN);
                    None
                }
                Err(_) => {
                    tracing::warn!(target: "mochy_innertube::js", "PoToken timed out");
                    *self.mint_cooldown_until.lock().expect("cooldown lock") = Some(Instant::now() + MINT_COOLDOWN);
                    None
                }
            }
        })
    }
}

// ---------------------------------------------------------------------------
// Candidate URL assembly (pure; used by the stream walk)
// ---------------------------------------------------------------------------

/// A format before its URL is final: direct (`cipher == None`) or ciphered.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingCandidate {
    pub cand: StreamCandidate,
    pub cipher: Option<SignatureCipher>,
}

impl PendingCandidate {
    /// URL whose `n` needs solving (the base URL for ciphered formats).
    fn base_url(&self) -> &str {
        self.cipher.as_ref().map(|c| c.url.as_str()).unwrap_or(&self.cand.url)
    }
}

/// The distinct `s` and `n` challenges of a set of candidates.
pub fn collect_challenges(cands: &[PendingCandidate]) -> (Vec<String>, Vec<String>) {
    let mut sig: Vec<String> = Vec::new();
    let mut n: Vec<String> = Vec::new();
    for c in cands {
        if let Some(ci) = &c.cipher
            && !sig.contains(&ci.s)
        {
            sig.push(ci.s.clone());
        }
        if let Some(v) = cipher::n_param(c.base_url())
            && !n.contains(&v)
        {
            n.push(v);
        }
    }
    (sig, n)
}

/// A solved `n` that is usable: yt-dlp treats an unchanged value or an
/// `enhanced_except_…` marker as a failed transform.
fn good_n(input: &str, out: &str) -> bool {
    !out.is_empty() && out != input && !out.starts_with("enhanced_except")
}

/// Final URLs: deciphered signature, solved `n`, and `pot=` when given.
/// Ciphered candidates whose signature was not solved are dropped; an
/// unsolved `n` keeps the original value (validation then decides).
pub fn apply_solutions(cands: Vec<PendingCandidate>, solved: &Solved, pot: Option<&str>) -> Vec<StreamCandidate> {
    cands
        .into_iter()
        .filter_map(|p| {
            let mut url = match &p.cipher {
                None => p.cand.url.clone(),
                Some(ci) => cipher::assemble_url(ci, solved.sig.get(&ci.s).filter(|v| !v.is_empty())?),
            };
            if let Some(n) = cipher::n_param(&url)
                && let Some(out) = solved.n.get(&n).filter(|out| good_n(&n, out))
            {
                url = cipher::replace_n_param(&url, out);
            }
            if let Some(pot) = pot.filter(|p| !p.is_empty()) {
                url = cipher::append_query(&url, "pot", pot);
            }
            Some(StreamCandidate { url, ..p.cand })
        })
        .collect()
}

/// How many challenges came back solved (to tell "solver broken" from
/// "nothing to solve").
pub fn solved_count(sig: &[String], n: &[String], solved: &Solved) -> (usize, usize) {
    let s = sig.iter().filter(|x| solved.sig.get(*x).is_some_and(|v| !v.is_empty())).count();
    let m = n.iter().filter(|x| solved.n.get(*x).is_some_and(|v| good_n(x, v))).count();
    (s, m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AudioFormat;

    fn cand(url: &str, itag: u32) -> StreamCandidate {
        StreamCandidate {
            url: url.into(),
            format: AudioFormat::AacM4a,
            itag: Some(itag),
            mime_type: "audio/mp4".into(),
            codecs: None,
            bitrate_kbps: None,
            sample_rate_hz: None,
            channels: None,
            content_length: None,
            approx_duration_ms: None,
            loudness_db: None,
            audio_quality: None,
        }
    }

    fn pending() -> Vec<PendingCandidate> {
        vec![
            PendingCandidate {
                cand: cand("https://g/v?itag=140&n=N1", 140),
                cipher: Some(SignatureCipher { url: "https://g/v?itag=140&n=N1".into(), s: "S1".into(), sp: "sig".into() }),
            },
            PendingCandidate {
                cand: cand("https://g/v?itag=251&n=N1", 251),
                cipher: Some(SignatureCipher { url: "https://g/v?itag=251&n=N1".into(), s: "S2".into(), sp: "sig".into() }),
            },
            PendingCandidate { cand: cand("https://g/v?itag=139&n=N2", 139), cipher: None },
        ]
    }

    #[test]
    fn challenges_are_deduplicated() {
        let (sig, n) = collect_challenges(&pending());
        assert_eq!(sig, vec!["S1", "S2"]);
        assert_eq!(n, vec!["N1", "N2"]);
    }

    #[test]
    fn solutions_build_final_urls() {
        let mut solved = Solved::default();
        solved.sig.insert("S1".into(), "D/1".into());
        solved.n.insert("N1".into(), "M1".into());
        solved.n.insert("N2".into(), "N2".into()); // unchanged = failed transform
        let out = apply_solutions(pending(), &solved, Some("tok+en"));
        assert_eq!(out.len(), 2, "unsolved S2 is dropped");
        assert_eq!(out[0].url, "https://g/v?itag=140&n=M1&sig=D%2F1&pot=tok%2Ben");
        assert_eq!(out[0].itag, Some(140));
        assert_eq!(out[1].url, "https://g/v?itag=139&n=N2&pot=tok%2Ben");
        let out = apply_solutions(pending(), &solved, None);
        assert!(!out[0].url.contains("pot="));
        let (s, n) = collect_challenges(&pending());
        assert_eq!(solved_count(&s, &n, &solved), (1, 1));
    }

    #[test]
    fn n_failure_markers() {
        assert!(good_n("abc", "xyz"));
        assert!(!good_n("abc", "abc"));
        assert!(!good_n("abc", ""));
        assert!(!good_n("abc", "enhanced_except_AbC"));
    }
}
