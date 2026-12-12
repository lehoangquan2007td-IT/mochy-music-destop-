//! Resolve a track and save it as one playable file (HLS segments stitched).
//!
//! ```bash
//! cargo run -p scl-stream --example hls_download -- <track id | search words> <out dir>
//! ```

use scl_stream::{download_hls, resolve_stream, SoundCloudClient, StreamProtocol};

#[tokio::main]
async fn main() -> scl_stream::Result<()> {
    let mut args = std::env::args().skip(1);
    let what = args.next().unwrap_or_else(|| "vpop".into());
    let out_dir = std::path::PathBuf::from(args.next().unwrap_or_else(|| ".".into()));
    let client = SoundCloudClient::new()?;
    let id = match what.parse::<u64>() {
        Ok(id) => id,
        Err(_) => client.search_tracks(&what, 1).await?.first().map(|t| t.id).ok_or(scl_stream::Error::NoTranscoding)?,
    };
    let t0 = std::time::Instant::now();
    let (track, stream) = resolve_stream(&client, id).await?;
    println!("{} — {} [{} {:?} {:?} kbps] resolved in {:?}", track.id, track.display_title(), stream.protocol.as_str(), stream.mime_type, stream.bitrate_kbps, t0.elapsed());
    if stream.protocol != StreamProtocol::Hls {
        println!("progressive: {}", stream.url);
        return Ok(());
    }
    let t1 = std::time::Instant::now();
    let audio = download_hls(client.http(), &stream.url).await?;
    let path = out_dir.join(format!("{}.{}", track.id, audio.container.extension()));
    std::fs::write(&path, &audio.bytes)?;
    println!("{} bytes ({:.1} s) in {:?} -> {}", audio.bytes.len(), audio.duration_secs, t1.elapsed(), path.display());
    Ok(())
}
