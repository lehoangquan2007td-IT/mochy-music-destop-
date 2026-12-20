//! Stream acquisition: player requests, client walk and URL validation
//! (port of `YTPlayerUtils.resolvePlaybackData`).
//!
//! VISIONOS goes first and behaves exactly as before. After it, Android's
//! `STREAM_FALLBACK_CLIENTS` order: the web/TV clients get the player's
//! `signatureTimestamp`, a BotGuard PoToken where they use one (WEB_REMIX,
//! TVHTML5), deciphered signatures and a solved `n` on every candidate URL —
//! all through the JS helper ([`crate::js`]). Every URL, whichever client
//! minted it, must pass the same ranged-GET validation at its last byte.
//! VISIONOS URLs that fail it are retried with a fresh VISIONOS visitor id
//! (googlevideo cuts off some visitor ids on every video).

use std::sync::Arc;
use std::time::{Duration, Instant};

use mochy_core::settings::AudioQuality;
use serde_json::{Value, json};

use crate::clients::{self, ClientSpec};
use crate::js::{self, JsBackend, PlayerInfo, PoTokens};
use crate::{BOT_CHECK_REST, CodecPreference, StreamCandidate, StreamResult, YtmClient, YtmError, YtmResult, parse};

/// How many candidates of one client response are probed before moving on.
const CANDIDATES_PROBED_PER_CLIENT: usize = 2;

/// googlevideo decides per *visitor id* whether a VISIONOS URL serves the
/// whole file or 403s past the first ~1 MB: roughly a third of freshly minted
/// ids are cut off on every video, for as long as they are used. So when a
/// client with its own visitor id gets only cut-off URLs, it is asked again
/// with a fresh id (which then stays cached) up to this many times.
const CUT_OFF_FRESH_VISITOR_RETRIES: usize = 3;

/// Whether a client whose URLs were all cut off is asked again with a fresh
/// visitor id (`retries_done` = fresh ids already tried for this cut-off).
pub(crate) fn retry_cut_off_with_fresh_visitor(client: &ClientSpec, retries_done: usize) -> bool {
    client.own_visitor_id && retries_done < CUT_OFF_FRESH_VISITOR_RETRIES
}

/// Extra player-request fields for the web/TV clients.
#[derive(Debug, Default, Clone)]
struct PlayerExtras {
    signature_timestamp: Option<u32>,
    po_token: Option<String>,
}

/// Why a walk step is skipped before any request (`None` = ask it).
pub(crate) fn skip_reason(client: &ClientSpec, signed_in: bool, visionos_resting: bool, js_available: bool) -> Option<&'static str> {
    if client.login_required && !signed_in {
        return Some("needs sign-in");
    }
    if client.own_visitor_id && visionos_resting {
        return Some("resting after bot check");
    }
    if client.needs_js_player && !js_available {
        return Some("no JS helper");
    }
    None
}

/// VISIONOS said the song is age/content-gated (not a bot check) and the
/// user is signed in: like Android, WEB_CREATOR is asked next.
pub(crate) fn promote_age_gate_client(order: &mut Vec<ClientSpec>, next: usize) {
    if let Some(pos) = order.iter().skip(next).position(|c| c.name == clients::WEB_CREATOR.name) {
        let c = order.remove(next + pos);
        order.insert(next, c);
    }
}

/// The player-request body (Kotlin `PlayerBody`).
fn player_body(ctx: Value, client: &ClientSpec, video_id: &str, extras: &PlayerExtras) -> Value {
    let mut ctx = ctx;
    if client.is_embedded {
        ctx["thirdParty"] = json!({ "embedUrl": format!("https://www.youtube.com/watch?v={video_id}") });
    }
    let mut body = json!({
        "context": ctx,
        "videoId": video_id,
        "contentCheckOk": true,
        "racyCheckOk": true,
    });
    if client.use_signature_timestamp
        && let Some(sts) = extras.signature_timestamp
    {
        body["playbackContext"] =
            json!({ "contentPlaybackContext": { "signatureTimestamp": sts, "html5Preference": "HTML5_PREF_WANTS" } });
    }
    if client.use_web_po_tokens
        && let Some(t) = extras.po_token.as_deref().filter(|t| !t.is_empty())
    {
        body["serviceIntegrityDimensions"] = json!({ "poToken": t });
    }
    body
}

impl YtmClient {
    /// The visitor id `client` should use: its own (minted once, cached) for
    /// `own_visitor_id` clients, else the web one.
    async fn visitor_for(&self, client: &ClientSpec, refresh: bool) -> Option<String> {
        if !client.own_visitor_id {
            let v = self.visitor_data();
            return (!v.is_empty()).then_some(v);
        }
        if !refresh
            && let Some(v) = self.inner.own_visitors.lock().expect("visitors lock").get(client.name)
        {
            return Some(v.clone());
        }
        match self.mint_client_visitor(client).await {
            Ok(v) => {
                self.inner.own_visitors.lock().expect("visitors lock").insert(client.name, v.clone());
                Some(v)
            }
            Err(_) => None,
        }
    }

    /// Raw `player` response for `video_id` as `client`.
    pub async fn player(&self, client: &ClientSpec, video_id: &str) -> YtmResult<Value> {
        self.player_inner(client, video_id, false, &PlayerExtras::default()).await
    }

    async fn player_inner(&self, client: &ClientSpec, video_id: &str, fresh_visitor: bool, extras: &PlayerExtras) -> YtmResult<Value> {
        let visitor = self.visitor_for(client, fresh_visitor).await;
        let ctx = self.context(client, visitor.as_deref());
        let body = player_body(ctx, client, video_id, extras);
        self.post_api(client, "player", body, visitor.as_deref(), Duration::from_millis(clients::BACKEND_TIMEOUT_MS))
            .await
    }

    /// Ranged GET of one byte at the end of the file (or at 1 MiB when the
    /// length is unknown). 200/206 = served; 416 with unknown length = the
    /// file is just shorter than the probe; 403 = cut off / refused.
    pub async fn validate_stream_url(&self, url: &str, headers: &[(String, String)], content_length: Option<u64>) -> bool {
        let offset = content_length
            .filter(|l| *l > 1)
            .map(|l| l - 1)
            .unwrap_or(clients::UNTOKENED_WINDOW_PROBE_BYTE);
        let mut req = self
            .http
            .get(url)
            .header("Range", format!("bytes={offset}-{offset}"))
            .timeout(Duration::from_secs(10));
        let mut has_ua = false;
        for (k, v) in headers {
            has_ua |= k.eq_ignore_ascii_case("user-agent");
            req = req.header(k.as_str(), v.as_str());
        }
        if !has_ua {
            req = req.header("User-Agent", clients::WEB_UA);
        }
        for attempt in 0..2 {
            match req.try_clone().expect("GET without body is clonable").send().await {
                Ok(resp) => {
                    let code = resp.status().as_u16();
                    tracing::debug!(target: "mochy_innertube::stream", code, offset, len = ?content_length, "stream url probe");
                    return resp.status().is_success() || (code == 416 && content_length.is_none());
                }
                Err(e) if attempt == 0 && (e.is_timeout() || e.is_connect()) => continue,
                Err(_) => return false,
            }
        }
        false
    }

    fn visionos_resting(&self) -> bool {
        let mut rest = self.inner.visionos_resting_until.lock().expect("rest lock");
        match *rest {
            Some(until) if Instant::now() < until => true,
            Some(_) => {
                *rest = None;
                false
            }
            None => false,
        }
    }

    /// The PoToken session id: the data sync id when signed in, else the
    /// web visitor data (Android `sessionId`).
    fn po_token_session(&self) -> Option<String> {
        if self.is_signed_in()
            && let Some(id) = self.auth().and_then(|a| a.data_sync_id)
        {
            return Some(id);
        }
        let v = self.visitor_data();
        (!v.is_empty()).then_some(v)
    }

    /// Like [`YtmClient::resolve_stream`] with an explicit codec preference
    /// (`PreferOpus` for an engine that decodes Opus).
    pub async fn resolve_stream_with(
        &self,
        video_id: &str,
        quality: AudioQuality,
        pref: CodecPreference,
    ) -> YtmResult<StreamResult> {
        self.resolve_stream_walk(video_id, quality, pref, clients::STREAM_WALK).await
    }

    /// Final candidate URLs of a web/TV client's response: signatures
    /// deciphered, `n` solved, `pot=` appended. A solver that cannot do its
    /// job is retried once with a freshly downloaded player script (Android
    /// `CipherDeobfuscator.deobfuscateStreamUrl`).
    #[allow(clippy::too_many_arguments)]
    async fn js_candidates(
        &self,
        js: &dyn JsBackend,
        player: &mut PlayerInfo,
        refreshed: &mut bool,
        resp: &Value,
        quality: AudioQuality,
        pref: CodecPreference,
        pot: Option<&str>,
    ) -> Result<Vec<StreamCandidate>, String> {
        let pending = parse::audio_candidates_with_ciphers(resp, quality, pref);
        if pending.is_empty() {
            return Ok(Vec::new());
        }
        let (sig, n) = js::collect_challenges(&pending);
        let broken = |r: &Result<js::Solved, String>| match r {
            Err(_) => true,
            Ok(s) => {
                let (got_sig, got_n) = js::solved_count(&sig, &n, s);
                (!sig.is_empty() && got_sig == 0) || (!n.is_empty() && got_n == 0)
            }
        };
        let mut solved = js.solve(player, sig.clone(), n.clone()).await;
        if broken(&solved) && !*refreshed {
            *refreshed = true;
            tracing::info!(target: "mochy_innertube::stream", "solver failed ({}), retrying with a fresh player script", match &solved {
                Err(e) => e.clone(),
                Ok(_) => "unsolved challenges".into(),
            });
            if let Ok(fresh) = js.player(true).await {
                *player = fresh;
                solved = js.solve(player, sig.clone(), n.clone()).await;
            }
        }
        let solved = solved?;
        let (got_sig, got_n) = js::solved_count(&sig, &n, &solved);
        tracing::debug!(
            target: "mochy_innertube::stream",
            sig = sig.len(), sig_solved = got_sig, n = n.len(), n_solved = got_n,
            "challenges solved"
        );
        Ok(js::apply_solutions(pending, &solved, pot))
    }

    /// Resolve using only the given clients, in order (diagnostics / tests).
    pub async fn resolve_stream_walk(
        &self,
        video_id: &str,
        quality: AudioQuality,
        pref: CodecPreference,
        walk: &[ClientSpec],
    ) -> YtmResult<StreamResult> {
        let mut failures: Vec<String> = Vec::new();
        let mut premium_only = false;
        let mut any_served = false;
        let mut bot_checked = false;
        let signed_in = self.is_signed_in();
        let js_backend: Option<Arc<dyn JsBackend>> = self.js_backend();
        let js_available = js_backend.as_ref().is_some_and(|j| j.available());
        // Fetched once per resolve, on the first client that needs it.
        let mut player_js: Option<Result<PlayerInfo, String>> = None;
        let mut player_refreshed = false;
        let mut po_tokens: Option<Option<PoTokens>> = None;

        let mut order: Vec<ClientSpec> = walk.to_vec();
        // Fresh visitor ids tried after cut-off URLs (own-visitor clients only).
        let mut cut_off_retries = 0;
        let mut fresh_visitor = false;
        let mut i = 0;
        while i < order.len() {
            let client = order[i];
            let first = i == 0;
            i += 1;
            // One concise line per client that could not serve (never URLs, tokens or cookies).
            let note = |failures: &mut Vec<String>, why: String| {
                tracing::info!(target: "mochy_innertube::stream", %video_id, client = client.name, "stream walk: {why}");
                failures.push(format!("{}: {why}", client.name));
            };

            let resting = client.own_visitor_id && self.visionos_resting();
            if let Some(why) = skip_reason(&client, signed_in, resting, js_available) {
                if resting {
                    bot_checked = true;
                }
                failures.push(format!("{}: skipped ({why})", client.name));
                tracing::debug!(target: "mochy_innertube::stream", %video_id, client = client.name, "stream walk: skipped ({why})");
                continue;
            }

            // Web/TV clients: player script (for the signatureTimestamp and the solver) and PoTokens.
            let mut extras = PlayerExtras::default();
            if client.needs_js_player {
                let js = js_backend.as_deref().expect("js_available checked");
                if player_js.is_none() {
                    player_js = Some(js.player(false).await);
                }
                match player_js.as_ref().expect("set above") {
                    Ok(p) => extras.signature_timestamp = p.signature_timestamp,
                    Err(e) => {
                        note(&mut failures, format!("player script unavailable ({e})"));
                        continue;
                    }
                }
                if client.use_web_po_tokens {
                    if po_tokens.is_none() {
                        po_tokens = Some(match self.po_token_session() {
                            Some(session) => js.po_token(video_id, &session).await,
                            None => None,
                        });
                    }
                    extras.po_token = po_tokens.as_ref().and_then(|t| t.as_ref()).map(|t| t.player.clone());
                }
            }

            let fresh = std::mem::take(&mut fresh_visitor);
            let mut resp = match self.player_inner(&client, video_id, fresh, &extras).await {
                Ok(r) => r,
                Err(YtmError::RateLimited) => return Err(YtmError::RateLimited),
                Err(e) => {
                    note(&mut failures, e.to_string());
                    continue;
                }
            };
            // A bot check burns the visitor id, not the client: one fresh id
            // and one more ask; twice in a row ⇒ rest the client 30 min.
            if client.own_visitor_id && parse::is_bot_check(&resp) {
                if let Ok(r) = self.player_inner(&client, video_id, true, &extras).await {
                    resp = r;
                }
                if parse::is_bot_check(&resp) {
                    bot_checked = true;
                    *self.inner.visionos_resting_until.lock().expect("rest lock") = Some(Instant::now() + BOT_CHECK_REST);
                    tracing::warn!(target: "mochy_innertube::stream", client = client.name, "bot check twice: resting it for 30 min");
                }
            }
            let (status, reason) = parse::playability(&resp);
            if status != "OK" {
                premium_only |= parse::is_premium_only(&resp);
                if client.own_visitor_id && signed_in && parse::is_restricted(&resp) {
                    promote_age_gate_client(&mut order, i);
                }
                note(&mut failures, if reason.is_empty() { status } else { format!("{status} ({reason})") });
                continue;
            }
            any_served = true;

            let candidates = if client.needs_js_player {
                let js = js_backend.as_deref().expect("js_available checked");
                let mut player = player_js.as_ref().and_then(|p| p.as_ref().ok()).cloned().expect("checked above");
                let pot = if client.use_web_po_tokens {
                    po_tokens.as_ref().and_then(|t| t.as_ref()).map(|t| t.streaming.clone())
                } else {
                    None
                };
                let res = self.js_candidates(js, &mut player, &mut player_refreshed, &resp, quality, pref, pot.as_deref()).await;
                player_js = Some(Ok(player));
                match res {
                    Ok(c) => c,
                    Err(e) => {
                        note(&mut failures, format!("solver failed ({e})"));
                        continue;
                    }
                }
            } else {
                parse::audio_candidates(&resp, quality, pref)
            };
            if candidates.is_empty() {
                note(&mut failures, if client.needs_js_player { "no audio url".into() } else { "no direct audio url".into() });
                continue;
            }
            let headers = client.stream_headers();
            for k in 0..candidates.len().min(CANDIDATES_PROBED_PER_CLIENT) {
                let c = &candidates[k];
                if self.validate_stream_url(&c.url, &headers, c.content_length).await {
                    let mut rest = candidates.clone();
                    let best = rest.remove(k);
                    let expires = parse::stream_expiry(&resp, &best.url);
                    if !first {
                        tracing::info!(
                            target: "mochy_innertube::stream",
                            %video_id, client = client.name, itag = ?best.itag,
                            po_token = client.use_web_po_tokens && extras.po_token.is_some(),
                            "stream walk: fallback client served the stream"
                        );
                    }
                    return Ok(StreamResult::from_candidate(best, rest, headers, client.name.to_string(), expires));
                }
            }
            if retry_cut_off_with_fresh_visitor(&client, cut_off_retries) {
                cut_off_retries += 1;
                tracing::info!(
                    target: "mochy_innertube::stream",
                    %video_id, client = client.name, retry = cut_off_retries,
                    "stream walk: stream cut off, asking again with a fresh visitor id"
                );
                fresh_visitor = true;
                i -= 1;
                continue;
            }
            note(&mut failures, "stream cut off".into());
        }

        if !any_served && premium_only {
            return Err(YtmError::PremiumOnly(video_id.to_string()));
        }
        let summary = format!("{video_id} [{}]", failures.join(" | "));
        if !any_served && bot_checked {
            return Err(YtmError::BotCheck(summary));
        }
        Err(YtmError::NoStream(summary))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clients::*;

    /// Which clients a walk would ask, given the session state.
    fn asked(walk: &[ClientSpec], signed_in: bool, resting: bool, js: bool) -> Vec<&'static str> {
        walk.iter().filter(|c| skip_reason(c, signed_in, resting, js).is_none()).map(|c| c.name).collect()
    }

    #[test]
    fn walk_without_js_helper_is_the_old_walk() {
        assert_eq!(
            asked(STREAM_WALK, false, false, false),
            ["VISIONOS", "IOS", "ANDROID_VR", "ANDROID_VR", "ANDROID_VR", "ANDROID_VR", "ANDROID_CREATOR", "ANDROID"]
        );
    }

    #[test]
    fn walk_with_js_helper_follows_android() {
        assert_eq!(
            asked(STREAM_WALK, false, false, true),
            [
                "VISIONOS",
                "WEB_REMIX",
                "WEB",
                "IOS",
                "ANDROID_VR",
                "ANDROID_VR",
                "ANDROID_VR",
                "ANDROID_VR",
                "TVHTML5_SIMPLY_EMBEDDED_PLAYER",
                "ANDROID_CREATOR",
                "ANDROID"
            ]
        );
        // Signed in: the login-only clients join; resting VISIONOS drops out.
        let signed = asked(STREAM_WALK, true, true, true);
        assert_eq!(signed[0], "WEB_REMIX");
        assert!(signed.contains(&"WEB_CREATOR") && signed.contains(&"TVHTML5"));
        assert!(!signed.contains(&"VISIONOS"));
    }

    #[test]
    fn skip_reasons() {
        assert_eq!(skip_reason(&WEB_CREATOR, false, false, true), Some("needs sign-in"));
        assert_eq!(skip_reason(&VISIONOS, false, true, true), Some("resting after bot check"));
        assert_eq!(skip_reason(&WEB_REMIX, true, true, false), Some("no JS helper"));
        assert_eq!(skip_reason(&IPADOS, false, true, false), None);
    }

    #[test]
    fn cut_off_retries_only_own_visitor_clients_a_bounded_number_of_times() {
        let tries = |c: &ClientSpec| (0..10).take_while(|&n| retry_cut_off_with_fresh_visitor(c, n)).count();
        assert_eq!(tries(&VISIONOS), CUT_OFF_FRESH_VISITOR_RETRIES);
        // Clients on the shared web visitor id gain nothing from a fresh one.
        for c in [IPADOS, ANDROID_VR_1_61_48, WEB_REMIX, WEB, TVHTML5, MOBILE] {
            assert_eq!(tries(&c), 0, "{}", c.name);
        }
    }

    #[test]
    fn age_gate_promotes_web_creator() {
        let mut order = STREAM_WALK.to_vec();
        promote_age_gate_client(&mut order, 1);
        assert_eq!(order[0].name, "VISIONOS");
        assert_eq!(order[1].name, "WEB_CREATOR");
        assert_eq!(order[2].name, "WEB_REMIX");
        assert_eq!(order.len(), STREAM_WALK.len());
        // Already past it: nothing moves.
        let mut order = vec![VISIONOS, IPADOS];
        promote_age_gate_client(&mut order, 1);
        assert_eq!(order, vec![VISIONOS, IPADOS]);
    }

    /// Scripted JS backend: the first player is "stale" (its solve fails),
    /// a forced refresh gives a working one.
    #[derive(Debug, Default)]
    struct MockJs {
        unavailable: bool,
        player_fails: bool,
        refreshes: std::sync::atomic::AtomicUsize,
        solves: std::sync::atomic::AtomicUsize,
    }

    impl JsBackend for MockJs {
        fn available(&self) -> bool {
            !self.unavailable
        }
        fn player(&self, force: bool) -> js::BoxFut<'_, Result<PlayerInfo, String>> {
            if force {
                self.refreshes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            let fails = self.player_fails;
            Box::pin(async move {
                if fails {
                    return Err("offline".into());
                }
                Ok(PlayerInfo {
                    hash: if force { "fresh".into() } else { "stale".into() },
                    path: std::path::PathBuf::from("player.js"),
                    signature_timestamp: Some(20400),
                })
            })
        }
        fn solve<'a>(&'a self, player: &'a PlayerInfo, sig: Vec<String>, n: Vec<String>) -> js::BoxFut<'a, Result<js::Solved, String>> {
            self.solves.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Box::pin(async move {
                if player.hash == "stale" {
                    return Err("found 0 sig function possibilities".into());
                }
                let rev = |v: &String| v.chars().rev().collect::<String>();
                Ok(js::Solved {
                    sig: sig.iter().map(|s| (s.clone(), rev(s))).collect(),
                    n: n.iter().map(|s| (s.clone(), rev(s))).collect(),
                })
            })
        }
        fn po_token<'a>(&'a self, _video_id: &'a str, _session_id: &'a str) -> js::BoxFut<'a, Option<PoTokens>> {
            Box::pin(async { None })
        }
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
    }

    #[test]
    fn js_candidates_retry_with_fresh_player_and_build_urls() {
        let resp = json!({
            "playabilityStatus": {"status": "OK"},
            "streamingData": {"adaptiveFormats": [
                {"itag": 140, "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "bitrate": 130000, "contentLength": "3000000",
                 "signatureCipher": "s=SIGabc&sp=sig&url=https%3A%2F%2Fr1.googlevideo.com%2Fvideoplayback%3Fitag%3D140%26n%3DnnXY"},
                {"itag": 251, "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 150000,
                 "url": "https://r1.googlevideo.com/videoplayback?itag=251&n=nnXY"},
                {"itag": 18, "mimeType": "video/mp4", "bitrate": 500000, "url": "https://x/v"}
            ]}
        });
        let c = YtmClient::new_offline().unwrap();
        let mock = MockJs::default();
        let mut player = PlayerInfo { hash: "stale".into(), path: "p.js".into(), signature_timestamp: None };
        let mut refreshed = false;
        let out = rt()
            .block_on(c.js_candidates(&mock, &mut player, &mut refreshed, &resp, AudioQuality::Auto, CodecPreference::PreferAac, Some("POT")))
            .unwrap();
        assert!(refreshed);
        assert_eq!(player.hash, "fresh");
        assert_eq!(mock.refreshes.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(mock.solves.load(std::sync::atomic::Ordering::Relaxed), 2);
        assert_eq!(out.len(), 2, "audio only");
        assert_eq!(out[0].itag, Some(140));
        assert_eq!(out[0].url, "https://r1.googlevideo.com/videoplayback?itag=140&n=YXnn&sig=cbaGIS&pot=POT");
        assert_eq!(out[1].url, "https://r1.googlevideo.com/videoplayback?itag=251&n=YXnn&pot=POT");

        // Already refreshed once in this resolve: no second refetch, the error surfaces.
        let mut player = PlayerInfo { hash: "stale".into(), path: "p.js".into(), signature_timestamp: None };
        let err = rt()
            .block_on(c.js_candidates(&mock, &mut player, &mut refreshed, &resp, AudioQuality::Auto, CodecPreference::PreferAac, None))
            .unwrap_err();
        assert!(err.contains("sig function"));
        assert_eq!(mock.refreshes.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    #[test]
    fn walk_skips_js_clients_without_network_when_js_is_missing_or_broken() {
        let c = YtmClient::new_offline().unwrap();
        let js_only = [WEB_REMIX, WEB, TVHTML5_SIMPLY_EMBEDDED_PLAYER];
        // No backend at all.
        let err = rt().block_on(c.resolve_stream_walk("vid", AudioQuality::Auto, CodecPreference::PreferAac, &js_only)).unwrap_err();
        assert!(matches!(&err, YtmError::NoStream(m) if m.matches("skipped (no JS helper)").count() == 3), "{err}");
        // Backend present but its helper is unavailable.
        c.set_js_backend(Some(Arc::new(MockJs { unavailable: true, ..Default::default() })));
        let err = rt().block_on(c.resolve_stream_walk("vid", AudioQuality::Auto, CodecPreference::PreferAac, &js_only)).unwrap_err();
        assert!(err.to_string().contains("WEB_REMIX: skipped (no JS helper)"), "{err}");
        // Player script cannot be fetched: every JS client gives up before asking YouTube.
        c.set_js_backend(Some(Arc::new(MockJs { player_fails: true, ..Default::default() })));
        let err = rt().block_on(c.resolve_stream_walk("vid", AudioQuality::Auto, CodecPreference::PreferAac, &js_only)).unwrap_err();
        assert_eq!(err.to_string().matches("player script unavailable (offline)").count(), 3, "{err}");
        // Login-only clients are skipped when signed out.
        let err = rt()
            .block_on(c.resolve_stream_walk("vid", AudioQuality::Auto, CodecPreference::PreferAac, &[WEB_CREATOR, TVHTML5]))
            .unwrap_err();
        assert_eq!(err.to_string().matches("skipped (needs sign-in)").count(), 2, "{err}");
    }

    #[test]
    fn player_body_extras() {
        let extras = PlayerExtras { signature_timestamp: Some(20400), po_token: Some("PT".into()) };
        let b = player_body(json!({"client": {}}), &WEB_REMIX, "vid", &extras);
        assert_eq!(b["playbackContext"]["contentPlaybackContext"]["signatureTimestamp"], 20400);
        assert_eq!(b["playbackContext"]["contentPlaybackContext"]["html5Preference"], "HTML5_PREF_WANTS");
        assert_eq!(b["serviceIntegrityDimensions"]["poToken"], "PT");
        assert!(b["context"].get("thirdParty").is_none());
        // WEB: timestamp but no PoToken; native clients: neither.
        let b = player_body(json!({}), &WEB, "vid", &extras);
        assert!(b.get("serviceIntegrityDimensions").is_none());
        assert!(b.get("playbackContext").is_some());
        let b = player_body(json!({}), &VISIONOS, "vid", &extras);
        assert!(b.get("serviceIntegrityDimensions").is_none() && b.get("playbackContext").is_none());
        assert_eq!(b["videoId"], "vid");
        let b = player_body(json!({}), &TVHTML5_SIMPLY_EMBEDDED_PLAYER, "vid", &PlayerExtras::default());
        assert_eq!(b["context"]["thirdParty"]["embedUrl"], "https://www.youtube.com/watch?v=vid");
        assert!(b.get("playbackContext").is_none());
    }
}
