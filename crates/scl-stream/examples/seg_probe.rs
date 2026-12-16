//! Times the requests behind one HLS track: playlist, a ranged probe and a
//! whole fetch of each segment. `cargo run -p scl-stream --example seg_probe -- <track id>`
use std::time::Instant;

#[tokio::main]
async fn main() {
    let id: u64 = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("track id");
    let c = scl_stream::SoundCloudClient::new().unwrap();
    let (_, s) = scl_stream::resolve_stream(&c, id).await.unwrap();
    println!("{:?} {:?} {}", s.protocol, s.mime_type, s.url.split('?').next().unwrap_or(""));
    let t = Instant::now();
    let p = scl_stream::hls::fetch_media_playlist(c.http(), &s.url).await.unwrap();
    println!("playlist {:?}: {} segments, init {}", t.elapsed(), p.segments.len(), p.init.is_some());
    for (i, u) in p.segments.iter().enumerate().take(6) {
        let t = Instant::now();
        let r = c.http().get(u.clone()).header("Range", "bytes=0-1023").send().await;
        match r {
            Ok(r) => {
                let (st, ver, cr) = (r.status(), r.version(), r.headers().get("content-range").cloned());
                let n = r.bytes().await.map(|b| b.len());
                println!("seg {i} {} range: {st} {ver:?} {cr:?} body {n:?} in {:?}", u.host_str().unwrap_or(""), t.elapsed());
            }
            Err(e) => println!("seg {i} range: {e} in {:?}", t.elapsed()),
        }
        let t = Instant::now();
        let r = c.http().get(u.clone()).send().await;
        match r {
            Ok(r) => {
                let st = r.status();
                let n = r.bytes().await.map(|b| b.len());
                println!("seg {i} whole: {st} body {n:?} in {:?}", t.elapsed());
            }
            Err(e) => println!("seg {i} whole: {e} in {:?}", t.elapsed()),
        }
    }
}
