//! Times a SoundCloud HLS track played through the loopback file server:
//! open, first audio, a far seek; then waits for the saved file.
//!
//! `cargo run -p mochy-app --release --example scl_open -- <track id> <save dir>`

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use mochy_audio::{DecodeSession, TrackSource};
use scl_stream::{HlsFileServer, SoundCloudClient, resolve_stream};

fn main() {
    let id: u64 = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(1985123535);
    let dir = std::path::PathBuf::from(std::env::args().nth(2).unwrap_or_else(|| ".".into()));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let t0 = Instant::now();
    let (server, client) = rt.block_on(async { (HlsFileServer::start().await.unwrap(), SoundCloudClient::new().unwrap()) });
    let (_, stream) = rt.block_on(resolve_stream(&client, id)).unwrap();
    println!("resolve: {:.0} ms", t0.elapsed().as_secs_f64() * 1e3);
    let t1 = Instant::now();
    let opened = rt.block_on(server.open(client.http(), &id.to_string(), &stream.url, &dir)).unwrap();
    println!("open file server: {:.0} ms, {} bytes, {:.0} s", t1.elapsed().as_secs_f64() * 1e3, opened.total_bytes, opened.duration_secs);
    let url = opened.url.clone();
    let t2 = Instant::now();
    let mut s = DecodeSession::open(&TrackSource::Remote { url, headers: vec![] }, Arc::new(AtomicBool::new(false))).unwrap();
    println!("decoder open: {:.0} ms {:?}", t2.elapsed().as_secs_f64() * 1e3, s.info);
    let mut out = Vec::new();
    s.decode_next(&mut out).unwrap();
    println!("time to first audio (after resolve): {:.0} ms", t1.elapsed().as_secs_f64() * 1e3);
    for frac in [0.7, 0.2, 0.95] {
        let t3 = Instant::now();
        let at = s.seek(opened.duration_secs * frac).unwrap();
        out.clear();
        s.decode_next(&mut out).unwrap();
        println!("seek {:.0} s -> {at:.2} s: {:.0} ms", opened.duration_secs * frac, t3.elapsed().as_secs_f64() * 1e3);
    }
    let t4 = Instant::now();
    let saved = rt.block_on(opened.saved).unwrap();
    println!("saved {:?} after {:.1} s more", saved.map(|p| p.display().to_string()), t4.elapsed().as_secs_f64());
}
