//! Live check of the JS-helper stream fallback (VISIONOS forced off).
//!
//! ```text
//! cargo build -p mochy-signin
//! cargo run -p mochy-innertube --example js_fallback -- [--exe <mochy-signin.exe>] [video ids…]
//! ```
//!
//! Uses a throw-away cache folder under %TEMP%. For each video: the walk
//! without VISIONOS, then every web/TV client on its own; a resolved URL
//! must answer ranged GETs at its first, middle and last byte with the
//! returned headers (the ~786 KB untokened cut-off fails the latter two).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use mochy_core::settings::AudioQuality;
use mochy_innertube::js::protocol::Op;
use mochy_innertube::js::{HelperConfig, HelperProcess, JsBackend, JsConfig, JsRuntime};
use mochy_innertube::{CodecPreference, StreamResult, YtmClient, clients};

const DEFAULT_IDS: [&str; 4] = ["Kx7B-XvmFtE", "dQw4w9WgXcQ", "fJ9rUzIMcZQ", "kJQP7kiw5Fk"];

fn default_exe() -> PathBuf {
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    here.join("../../target/debug/mochy-signin.exe")
}

async fn probe(c: &YtmClient, st: &StreamResult) -> Result<String, String> {
    let len = st.content_length.ok_or("no content length")?;
    let mut codes = Vec::new();
    for at in [0, len / 2, len - 1] {
        let mut req = c.http.get(&st.url).header("Range", format!("bytes={at}-{at}")).timeout(Duration::from_secs(15));
        for (k, v) in &st.headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let code = req.send().await.map_err(|e| e.to_string())?.status().as_u16();
        codes.push(code);
        if code != 200 && code != 206 {
            return Err(format!("byte {at}/{len}: HTTP {code}"));
        }
    }
    Ok(format!("{len} bytes, ranged GET start/mid/end = {codes:?}"))
}

#[tokio::main]
async fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut exe = default_exe();
    if let Some(i) = args.iter().position(|a| a == "--exe") {
        exe = PathBuf::from(args.remove(i + 1));
        args.remove(i);
    }
    let tmp = std::env::temp_dir().join("mochy-js-fallback-check");
    // `--solve-file <player.js>…`: only check that the helper's solver handles these scripts.
    if args.first().is_some_and(|a| a == "--solve-file") {
        let helper = HelperProcess::new(HelperConfig { exe, webview_dir: tmp.join("webview"), idle: Duration::from_secs(5) });
        for (i, path) in args[1..].iter().enumerate() {
            let hash = format!("probe{i}");
            let t = Instant::now();
            let r = helper.request(Op::LoadPlayer { hash: hash.clone(), path: path.clone() }, Duration::from_secs(60)).await;
            println!("[load {path}] {r:?} ({} ms)", t.elapsed().as_millis());
            let s = helper
                .request(Op::Solve { hash, sig: vec!["ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdef".into()], n: vec!["T2Xw3pWQ_Wk0xbOg".into()] }, Duration::from_secs(10))
                .await;
            println!("[solve] {s:?}");
        }
        helper.kill().await;
        return;
    }
    let ids: Vec<String> = if args.is_empty() { DEFAULT_IDS.iter().map(|s| s.to_string()).collect() } else { args };
    let cfg = JsConfig {
        helper_exe: exe.clone(),
        player_cache_dir: tmp.join("player_js"),
        webview_dir: tmp.join("webview"),
        idle: Duration::from_secs(60),
    };
    println!("helper: {} (exists: {})", exe.display(), exe.exists());

    // 1. Raw helper round trip.
    let helper = HelperProcess::new(HelperConfig { exe: exe.clone(), webview_dir: cfg.webview_dir.clone(), idle: Duration::from_secs(5) });
    let t = Instant::now();
    match helper.request(Op::Ping, Duration::from_secs(5)).await {
        Ok(v) => println!("[ping] {v} (cold start + ping {} ms)", t.elapsed().as_millis()),
        Err(e) => println!("[ping] FAILED: {e}"),
    }
    helper.kill().await;

    // 2. Player script + solver + PoToken through the runtime.
    let c = YtmClient::new().await.expect("client");
    let rt = JsRuntime::new(c.http.clone(), cfg.clone());
    let t = Instant::now();
    let player = rt.player(false).await;
    match &player {
        Ok(p) => println!("[player] hash={} sts={:?} ({} ms)", p.hash, p.signature_timestamp, t.elapsed().as_millis()),
        Err(e) => println!("[player] FAILED: {e}"),
    }
    if let Ok(p) = &player {
        let t = Instant::now();
        match rt.solve(p, vec![], vec!["T2Xw3pWQ_Wk0xbOg".into()]).await {
            Ok(s) => println!("[solve n] {:?} ({} ms incl. preprocessing)", s.n, t.elapsed().as_millis()),
            Err(e) => println!("[solve n] FAILED: {e}"),
        }
    }
    let t = Instant::now();
    match rt.po_token("dQw4w9WgXcQ", &c.visitor_data()).await {
        Some(t2) => println!("[potoken] {t2:?} ({} ms)", t.elapsed().as_millis()),
        None => println!("[potoken] none ({} ms)", t.elapsed().as_millis()),
    }
    drop(rt);

    // 3. Walks with VISIONOS forced off.
    c.configure_js_helper(cfg);
    let no_visionos: Vec<_> = clients::STREAM_WALK.iter().copied().filter(|c| c.name != "VISIONOS").collect();
    let js_clients: Vec<_> = clients::STREAM_WALK.iter().copied().filter(|c| c.needs_js_player).collect();
    for id in &ids {
        let t = Instant::now();
        match c.resolve_stream_walk(id, AudioQuality::Auto, CodecPreference::PreferAac, &no_visionos).await {
            Ok(st) => match probe(&c, &st).await {
                Ok(rep) => println!("[{id}] walk w/o VISIONOS: OK via {} itag={:?} ({} ms) {rep}", st.client, st.itag, t.elapsed().as_millis()),
                Err(e) => println!("[{id}] walk w/o VISIONOS: resolved via {} but BAD: {e}", st.client),
            },
            Err(e) => println!("[{id}] walk w/o VISIONOS: FAILED ({} ms): {e}", t.elapsed().as_millis()),
        }
        for client in &js_clients {
            let t = Instant::now();
            match c.resolve_stream_walk(id, AudioQuality::Auto, CodecPreference::PreferAac, std::slice::from_ref(client)).await {
                Ok(st) => match probe(&c, &st).await {
                    Ok(rep) => println!("  [{id} {}] OK itag={:?} ({} ms) {rep}", client.name, st.itag, t.elapsed().as_millis()),
                    Err(e) => println!("  [{id} {}] resolved but BAD: {e}", client.name),
                },
                Err(e) => println!("  [{id} {}] {e}", client.name),
            }
        }
    }
}
