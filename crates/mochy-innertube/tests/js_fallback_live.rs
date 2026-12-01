//! Live end-to-end checks of the JS-helper stream fallback (network +
//! `target/debug/mochy-signin.exe`). Ignored by default:
//!
//! ```text
//! cargo build -p mochy-signin
//! cargo test -p mochy-innertube --test js_fallback_live -- --ignored --nocapture
//! ```
//!
//! The detailed per-client report is `cargo run -p mochy-innertube --example js_fallback`.

use std::path::PathBuf;
use std::time::Duration;

use mochy_core::settings::AudioQuality;
use mochy_innertube::js::protocol::Op;
use mochy_innertube::js::{HelperConfig, HelperProcess, JsConfig};
use mochy_innertube::{CodecPreference, YtmClient, clients};

fn helper_exe() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/mochy-signin.exe")
}

fn scratch(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("mochy-js-live-{name}-{}", std::process::id()))
}

#[tokio::test]
#[ignore = "starts the WebView2 helper"]
async fn helper_answers_ping_and_closes_when_idle() {
    let h = HelperProcess::new(HelperConfig { exe: helper_exe(), webview_dir: scratch("wv"), idle: Duration::from_secs(2) });
    assert!(h.available(), "build mochy-signin first");
    assert_eq!(h.request(Op::Ping, Duration::from_secs(20)).await.unwrap(), "pong");
    assert!(h.is_running().await);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(!h.is_running().await, "closed after idling");
    // And comes back on the next request.
    assert_eq!(h.request(Op::Ping, Duration::from_secs(20)).await.unwrap(), "pong");
    h.kill().await;
}

#[tokio::test]
#[ignore = "network + WebView2 helper"]
async fn walk_without_visionos_serves_full_files() {
    let c = YtmClient::new().await.expect("client");
    let dir = scratch("cache");
    c.configure_js_helper(JsConfig {
        helper_exe: helper_exe(),
        player_cache_dir: dir.join("player_js"),
        webview_dir: dir.join("webview"),
        idle: Duration::from_secs(60),
    });
    let walk: Vec<_> = clients::STREAM_WALK.iter().copied().filter(|c| c.name != "VISIONOS").collect();
    let mut served = 0;
    for id in ["dQw4w9WgXcQ", "fJ9rUzIMcZQ", "kJQP7kiw5Fk"] {
        match c.resolve_stream_walk(id, AudioQuality::Auto, CodecPreference::PreferAac, &walk).await {
            Ok(st) => {
                let len = st.content_length.expect("length");
                // validate_stream_url probes the last byte: a cut-off URL fails it.
                assert!(c.validate_stream_url(&st.url, &st.headers, Some(len)).await, "{id} via {}", st.client);
                println!("{id}: {} itag={:?} {len} bytes", st.client, st.itag);
                served += 1;
            }
            Err(e) => println!("{id}: {e}"),
        }
    }
    assert!(served > 0, "no song played without VISIONOS");
}
