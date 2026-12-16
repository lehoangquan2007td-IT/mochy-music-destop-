//! Plays SoundCloud tracks end to end through the loopback file server the
//! way the app does (open, decode everything, a few seeks, the next track
//! opened meanwhile) and reports what failed and how long each step took.
//!
//! `cargo run -p mochy-app --release --example scl_stress -- <save dir> [query] [tracks]`

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use mochy_audio::{DecodeSession, TrackSource};
use scl_stream::{HlsFileServer, SoundCloudClient, StreamProtocol, resolve_stream};

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| ".".into()));
    let query = std::env::args().nth(2).unwrap_or_else(|| "remix".into());
    let count: usize = std::env::args().nth(3).and_then(|a| a.parse().ok()).unwrap_or(12);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (server, client) = rt.block_on(async { (HlsFileServer::start().await.unwrap(), SoundCloudClient::new().unwrap()) });
    let ids: Vec<(u64, String, f64)> = match query.parse::<u64>() {
        Ok(id) => vec![(id, String::new(), 0.0)],
        Err(_) => rt
            .block_on(client.search_tracks(&query, 50))
            .unwrap()
            .into_iter()
            .filter(|t| t.is_streamable())
            .take(count)
            .map(|t| (t.id, t.display_title().to_owned(), t.duration_ms().unwrap_or(0) as f64 / 1000.0))
            .collect(),
    };
    let (mut failed, mut worst_open, mut worst_first) = (0, 0.0f64, 0.0f64);
    for (n, (id, title, want_secs)) in ids.iter().enumerate() {
        println!("#{n} {id} {title} ({want_secs:.0} s)");
        let t0 = Instant::now();
        let stream = match rt.block_on(resolve_stream(&client, *id)) {
            Ok((_, s)) => s,
            Err(e) => {
                println!("  !! resolve: {e}");
                failed += 1;
                continue;
            }
        };
        let resolve = ms(t0);
        if stream.protocol != StreamProtocol::Hls {
            println!("  progressive, skipped");
            continue;
        }
        let t1 = Instant::now();
        let opened = match rt.block_on(server.open(client.http(), &id.to_string(), &stream.url, &dir)) {
            Ok(o) => o,
            Err(e) => {
                println!("  !! open: {e}");
                failed += 1;
                continue;
            }
        };
        let open = ms(t1);
        let t2 = Instant::now();
        let src = TrackSource::Remote { url: opened.url.clone(), headers: vec![] };
        let mut s = match DecodeSession::open(&src, Arc::new(AtomicBool::new(false))) {
            Ok(s) => s,
            Err(e) => {
                println!("  !! decoder open: {e}");
                failed += 1;
                continue;
            }
        };
        let mut out = Vec::new();
        if let Err(e) = s.decode_next(&mut out) {
            println!("  !! first packet: {e}");
            failed += 1;
            continue;
        }
        let first = ms(t0);
        worst_open = worst_open.max(open);
        worst_first = worst_first.max(first);
        println!("  resolve {resolve:.0} ms, open {open:.0} ms, decoder {:.0} ms, first audio {first:.0} ms, {} bytes", ms(t2), opened.total_bytes);
        // seeks while it is still downloading
        let mut bad = false;
        for frac in [0.85, 0.1, 0.5] {
            let t3 = Instant::now();
            let r = s.seek(opened.duration_secs * frac).and_then(|at| {
                out.clear();
                s.decode_next(&mut out).map(|_| at)
            });
            match r {
                Ok(at) => {
                    let took = ms(t3);
                    if took > 1500.0 || (at - opened.duration_secs * frac).abs() > 12.0 {
                        println!("  ?? seek {:.0} s -> {at:.1} s took {took:.0} ms", opened.duration_secs * frac);
                    }
                }
                Err(e) => {
                    println!("  !! seek {frac}: {e}");
                    bad = true;
                }
            }
        }
        // everything, in order
        let t4 = Instant::now();
        let rate = s.sample_rate() as f64;
        let mut frames = 0u64;
        match s.seek(0.0) {
            Ok(_) => loop {
                out.clear();
                match s.decode_next(&mut out) {
                    Ok(true) => frames += out.len() as u64 / 2,
                    Ok(false) => break,
                    Err(e) => {
                        println!("  !! decode at {:.1} s: {e}", frames as f64 / rate);
                        bad = true;
                        break;
                    }
                }
            },
            Err(e) => {
                println!("  !! seek 0: {e}");
                bad = true;
            }
        }
        let got = frames as f64 / rate;
        if (got - opened.duration_secs).abs() > 1.0 {
            println!("  !! decoded {got:.1} s of {:.1} s", opened.duration_secs);
            bad = true;
        }
        println!("  decoded {got:.1} s in {:.0} ms", ms(t4));
        match rt.block_on(opened.saved) {
            Ok(Ok(p)) => {
                // SCL_DELETE=1: the cache clean-up takes the file while it still plays
                if std::env::var_os("SCL_DELETE").is_some() {
                    let copy = p.with_extension("copy");
                    std::fs::copy(&p, &copy).unwrap();
                    std::fs::remove_file(&p).unwrap();
                    for frac in [0.03, 0.97, 0.4, 0.75, 0.2, 0.6] {
                        let r = s.seek(opened.duration_secs * frac).and_then(|_| {
                            out.clear();
                            s.decode_next(&mut out)
                        });
                        if let Err(e) = r {
                            println!("  !! after the file was deleted, seek {frac}: {e}");
                            bad = true;
                        }
                    }
                    println!("  deleted the saved file; the stream played on: {}", !bad);
                    std::fs::rename(&copy, &p).unwrap();
                }
                // the saved file is what plays next time
                let mut f = DecodeSession::open(&TrackSource::Local { path: p }, Arc::new(AtomicBool::new(false))).unwrap();
                let mut n = 0u64;
                loop {
                    out.clear();
                    match f.decode_next(&mut out) {
                        Ok(true) => n += out.len() as u64 / 2,
                        Ok(false) => break,
                        Err(e) => {
                            println!("  !! saved file at {:.1} s: {e}", n as f64 / rate);
                            bad = true;
                            break;
                        }
                    }
                }
                if n != frames {
                    println!("  !! saved file has {n} frames, stream had {frames}");
                    bad = true;
                }
            }
            Ok(Err(e)) => {
                println!("  !! save: {e}");
                bad = true;
            }
            Err(_) => println!("  !! save dropped"),
        }
        failed += usize::from(bad);
    }
    println!("\n{} tracks, {failed} with problems; slowest open {worst_open:.0} ms, slowest first audio {worst_first:.0} ms", ids.len());
}
