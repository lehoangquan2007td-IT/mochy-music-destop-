//! Live check of the Discover rows, a playlist from each row and a station.
//!
//! `cargo run -p scl-stream --example discover -- [track id for the station]`

use scl_stream::{fetch_set, mixed_selections, related_tracks, SoundCloudClient};

#[tokio::main]
async fn main() -> scl_stream::Result<()> {
    let c = SoundCloudClient::new()?;
    let t0 = std::time::Instant::now();
    let rows = mixed_selections(&c).await?;
    println!("{} rows in {:?}", rows.len(), t0.elapsed());
    for row in &rows {
        println!("== {} ({}) — {} sets", row.title, row.urn, row.sets.len());
        for s in row.sets.iter().take(3) {
            println!("   {} | {} | {:?} | {}", s.title, s.subtitle, s.track_count, s.key);
        }
        if let Some(first) = row.sets.first() {
            let t = std::time::Instant::now();
            match fetch_set(&c, &first.key).await {
                Ok(p) => println!(
                    "   -> \"{}\" {} tracks in {:?}; first: {:?}",
                    p.title,
                    p.tracks.len(),
                    t.elapsed(),
                    p.tracks.first().map(|t| t.display_title().to_owned())
                ),
                Err(e) => println!("   -> {}: {e}", first.key),
            }
        }
    }
    let id: u64 = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(1985123535);
    let station = related_tracks(&c, id, 10).await?;
    println!("station of {id}: {}", station.iter().map(|t| t.display_title()).collect::<Vec<_>>().join(" / "));
    Ok(())
}
