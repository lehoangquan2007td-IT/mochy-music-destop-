//! Checks a demuxer's seeks against a straight read: every seek must land on
//! a packet whose timestamp and bytes match the packet read sequentially.
//!
//! `cargo run -p mochy-audio --release --example seek_check -- <file>`

use std::collections::HashMap;
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Instant;

use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

fn open(path: &str) -> Box<dyn FormatReader> {
    let mss = MediaSourceStream::new(Box::new(File::open(path).unwrap()), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = std::path::Path::new(path).extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    symphonia::default::get_probe().format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default()).unwrap().format
}

fn hash(data: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    data.hash(&mut h);
    h.finish()
}

fn main() {
    let path = std::env::args().nth(1).expect("usage: seek_check <file>");
    let t0 = Instant::now();
    let mut straight = open(&path);
    println!("open: {:.1} ms", t0.elapsed().as_secs_f64() * 1e3);
    let tb = straight.default_track().unwrap().codec_params.time_base.unwrap();
    let mut packets: HashMap<u64, u64> = HashMap::new();
    let mut last = 0;
    while let Ok(p) = straight.next_packet() {
        packets.insert(p.ts(), hash(p.buf()));
        last = last.max(p.ts());
    }
    let secs = tb.calc_time(last).seconds;
    println!("{} packets, {secs} s", packets.len());

    let mut seeking = open(&path);
    let mut bad = 0;
    let mut targets: Vec<u64> = (0..12).map(|i| secs * i / 12 + 7).collect();
    targets.extend([secs / 2, 3, secs.saturating_sub(2), secs / 3]); // back and forth
    for t in targets {
        let t1 = Instant::now();
        let to = seeking.seek(SeekMode::Accurate, SeekTo::Time { time: Time::from(t), track_id: None }).unwrap();
        let took = t1.elapsed().as_secs_f64() * 1e3;
        let mut ok = true;
        // ~45 s: across several fragments after the seek
        for _ in 0..2000 {
            let p = match seeking.next_packet() {
                Ok(p) => p,
                Err(symphonia::core::errors::Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(e) => {
                    println!("   read after seek failed: {e}");
                    ok = false;
                    break;
                }
            };
            ok &= packets.get(&p.ts()) == Some(&hash(p.buf()));
        }
        let landed = tb.calc_time(to.actual_ts);
        let off = landed.seconds as f64 + landed.frac - t as f64;
        if !ok || off.abs() > 0.5 {
            bad += 1;
        }
        println!("seek {t:>5} s -> {:+.3} s off, {took:.1} ms, next 2000 packets {}", off, if ok { "match" } else { "DIFFER" });
    }
    println!("{}", if bad == 0 { "ALL OK" } else { "FAILED" });
}
