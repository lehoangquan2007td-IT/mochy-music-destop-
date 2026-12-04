//! Live checks of the built-in modules against the real services (not run by
//! default): `cargo test -p mochy-modules --test live_builtin -- --ignored --nocapture`.
//! The services may be down or blocked where this runs.

use std::time::Duration;

use mochy_modules::builtin::{self, Resolve};
use mochy_modules::{Registry, SongSource, TrackQuery};

fn source(id: &str) -> SongSource {
    let root = std::env::temp_dir().join(format!("mochy-modules-live-builtin-{}", std::process::id()));
    let reg = Registry::load(&root);
    SongSource::of(reg.get(id).expect("built-in module")).expect("a song source")
}

async fn first_bytes(url: &str, headers: &[(String, String)]) -> Vec<u8> {
    let mut h: Vec<(&str, String)> = headers.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    h.push(("Range", "bytes=0-15".into()));
    let a = mochy_modules::guard::get_with(url, &h, 16, Duration::from_secs(15)).await.expect("stream answers");
    println!("  stream answered {} with {} bytes", a.status, a.body.len());
    assert!(a.ok(), "stream status {}", a.status);
    a.body
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn monochrome_finds_and_streams_flac() {
    let src = source(builtin::MONOCHROME);
    let found = src.search("benny blanco eastside").await;
    println!("search: {:?}", found.as_ref().map(|l| l.iter().take(3).map(|t| format!("{} · {}", t.title, t.artist)).collect::<Vec<_>>()));
    let q = TrackQuery { title: "Eastside".into(), artists: vec!["benny blanco".into(), "Halsey".into(), "Khalid".into()], duration_secs: Some(173), ..Default::default() };
    match src.resolve(&q).await {
        Resolve::Found(f) => {
            println!("resolved: {} · {} -> {} ({}, {:?} Hz, {:?}-bit, confidence {:.2})", f.track.title, f.track.artist, f.stream.url, f.stream.quality_label, f.stream.sample_rate, f.stream.bit_depth, f.confidence);
            let head = first_bytes(&f.stream.url, &f.stream.headers).await;
            assert_eq!(&head[..4], b"fLaC");
        }
        other => panic!("monochrome: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn jiosaavn_finds_and_streams_aac() {
    let src = source(builtin::JIOSAAVN);
    let found = src.search("tum hi ho arijit singh").await;
    println!("search: {:?}", found.as_ref().map(|l| l.iter().take(3).map(|t| format!("{} · {}", t.title, t.artist)).collect::<Vec<_>>()));
    let q = TrackQuery { title: "Tum Hi Ho".into(), artists: vec!["Arijit Singh".into()], duration_secs: Some(262), ..Default::default() };
    match src.resolve(&q).await {
        Resolve::Found(f) => {
            println!("resolved: {} · {} -> {} ({}, confidence {:.2})", f.track.title, f.track.artist, f.stream.url, f.stream.quality_label, f.confidence);
            let head = first_bytes(&f.stream.url, &f.stream.headers).await;
            assert_eq!(&head[4..8], b"ftyp", "an MP4 file");
        }
        other => panic!("jiosaavn: {other:?}"),
    }
}
