//! Minimal end-to-end example: search, resolve, print a playable URL.
//!
//! Run with:
//!
//! ```bash
//! cargo run --example minimal -- "radiohead"
//! ```

use scl_stream::{resolve_stream, SoundCloudClient};

#[tokio::main]
async fn main() -> scl_stream::Result<()> {
    let query = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "radiohead".to_string());

    let client = SoundCloudClient::new()?;
    let tracks = client.search_tracks(&query, 5).await?;

    if tracks.is_empty() {
        println!("No tracks found for {query:?}");
        return Ok(());
    }

    println!("Search results for {query:?}:");
    for track in &tracks {
        println!(
            "  {:>12}  {} — {}",
            track.id,
            track.display_title(),
            track.artist_name()
        );
    }

    let selected = &tracks[0];
    println!("\nResolving {:?}...", selected.display_title());

    let (track, stream) = resolve_stream(&client, selected.id).await?;

    println!(
        "{} — {}\nprotocol: {}\nbitrate: {} kbps\ncdn url: {}",
        track.display_title(),
        track.artist_name(),
        stream.protocol.as_str(),
        stream.bitrate_kbps.unwrap_or(0),
        stream.url
    );

    Ok(())
}
