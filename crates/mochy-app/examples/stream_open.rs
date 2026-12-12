//! Times how long a long YouTube Music track takes to start: resolve, open
//! (probe) and first decoded audio.
//!
//! `cargo run -p mochy-app --release --example stream_open -- [query|video id]`

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use mochy_audio::{DecodeSession, TrackSource};
use mochy_core::settings::AudioQuality;
use mochy_innertube::{CodecPreference, YtmClient};

fn main() {
    let arg = std::env::args().nth(1).unwrap_or_else(|| "1 hour lofi mix".into());
    let rt = tokio::runtime::Runtime::new().unwrap();
    let c = rt.block_on(YtmClient::new()).expect("client");
    let id = if arg.len() == 11 && !arg.contains(' ') {
        arg
    } else {
        let songs = rt.block_on(c.search_songs(&arg, "")).expect("search");
        let s = songs.iter().find(|s| s.duration_secs.unwrap_or(0.0) > 1200.0).or(songs.first()).expect("no songs");
        println!("song: {} ({:?} s) {}", s.title, s.duration_secs, s.id);
        s.video_id.clone().unwrap_or(s.id.clone())
    };
    let t0 = Instant::now();
    let pref = if std::env::args().any(|a| a == "--opus") { CodecPreference::PreferOpus } else { CodecPreference::PreferAac };
    let st = rt.block_on(c.resolve_stream_with(&id, AudioQuality::Auto, pref)).expect("resolve");
    println!("resolve: {:.0} ms  {} {:?} len={:?} client={}", t0.elapsed().as_secs_f64() * 1e3, st.mime_type, st.codecs, st.content_length, st.client);
    drop(rt);
    if let Some(i) = std::env::args().position(|a| a == "--save") {
        let out = std::env::args().nth(i + 1).expect("--save <file>");
        let mut src = mochy_audio::http_source::HttpByteSource::new(st.url.clone(), st.headers.clone()).expect("open");
        let mut f = std::fs::File::create(&out).unwrap();
        let n = std::io::copy(&mut src, &mut f).unwrap();
        println!("saved {n} bytes to {out}");
        return;
    }
    let src = TrackSource::Remote { url: st.url, headers: st.headers };
    let t1 = Instant::now();
    let mut s = DecodeSession::open(&src, Arc::new(AtomicBool::new(false))).expect("open");
    println!("open: {:.0} ms {:?}", t1.elapsed().as_secs_f64() * 1e3, s.info);
    let t2 = Instant::now();
    let mut out = Vec::new();
    s.decode_next(&mut out).unwrap();
    println!("first audio: {:.0} ms", t2.elapsed().as_secs_f64() * 1e3);
    let t3 = Instant::now();
    let at = s.seek(s.info.duration_secs.unwrap_or(600.0) * 0.7).unwrap();
    out.clear();
    s.decode_next(&mut out).unwrap();
    println!("seek to {at:.0} s + decode: {:.0} ms", t3.elapsed().as_secs_f64() * 1e3);
}
