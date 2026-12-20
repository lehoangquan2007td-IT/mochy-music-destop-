//! Debug: how often does a resolve end in "no playable stream"?
//! `cargo run --release -p mochy-app --example stream_signed -- <vid> [instances] [resolves_per_instance]`
//!
//! Each instance is a fresh `YtmClient` (fresh visitor ids, like an app
//! start); googlevideo's cut-off (403 past the first ~1 MB) is decided per
//! VISIONOS visitor id, so instances — not repeats — are what vary.
use std::time::Instant;

use mochy_core::settings::AudioQuality;
use mochy_innertube::{CodecPreference, YtmClient};

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let vid = a.first().cloned().unwrap_or_else(|| "OTwiERo_xKc".into());
    let instances: usize = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(8);
    let per: usize = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(1);
    let (mut ok, mut n, mut first) = (0, 0, 0);
    let mut ms: Vec<u128> = Vec::new();
    for _ in 0..instances {
        let c = YtmClient::new().await.expect("client");
        c.set_locale("vi", "VN");
        for _ in 0..per {
            n += 1;
            let t = Instant::now();
            match c.resolve_stream_with(&vid, AudioQuality::Auto, CodecPreference::PreferAac).await {
                Ok(st) => {
                    ok += 1;
                    first += (st.client == "VISIONOS") as usize;
                    print!("{}({}ms) ", st.client, t.elapsed().as_millis());
                }
                Err(_) => print!("ERR({}ms) ", t.elapsed().as_millis()),
            }
            ms.push(t.elapsed().as_millis());
        }
    }
    ms.sort();
    println!(
        "\n{vid}: {ok}/{n} ok, {first} via VISIONOS, median {} ms, max {} ms",
        ms.get(ms.len() / 2).copied().unwrap_or(0),
        ms.last().copied().unwrap_or(0)
    );
}
