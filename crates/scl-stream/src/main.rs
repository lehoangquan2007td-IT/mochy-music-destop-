use std::process::Command;

use clap::{Parser, Subcommand, ValueEnum};
use scl_stream::server::StreamServer;
use scl_stream::stream::{resolve_stream_for_track_preferred, StreamPreference};
use scl_stream::types::{ResolveResult, Track, TrackSummary};
use scl_stream::{Result, SoundCloudClient};

#[derive(Parser)]
#[command(
    name = "scl-stream",
    version,
    about = "SoundCloud streaming core in Rust: client_id, search, HLS resolution and a local stream proxy"
)]
struct Cli {
    #[command(subcommand)]
    command: CliCommand,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum ProtocolPreference {
    /// Best available (HLS AAC first)
    Auto,
    /// Progressive MP3 first, for networks where HLS is blocked
    Progressive,
}

impl From<ProtocolPreference> for StreamPreference {
    fn from(value: ProtocolPreference) -> Self {
        match value {
            ProtocolPreference::Auto => Self::Auto,
            ProtocolPreference::Progressive => Self::Progressive,
        }
    }
}

#[derive(Subcommand)]
enum CliCommand {
    /// Extract the current SoundCloud client_id (debugging)
    ClientId,

    /// Search SoundCloud tracks
    Search {
        query: String,

        #[arg(short, long, default_value_t = 10)]
        limit: u32,

        /// Print machine-readable JSON
        #[arg(long)]
        json: bool,
    },

    /// Resolve a track ID or SoundCloud URL to a playable stream
    Resolve {
        /// Numeric track ID or a public soundcloud.com URL
        target: String,

        /// Print machine-readable JSON
        #[arg(long)]
        json: bool,

        /// Prefer progressive MP3 when the HLS CDN is blocked
        #[arg(long, value_enum, default_value_t = ProtocolPreference::Auto)]
        prefer: ProtocolPreference,
    },

    /// Run the local stream proxy with a browser demo player
    Serve {
        /// Fixed port (default: first free port in 9100-9109)
        #[arg(short, long)]
        port: Option<u16>,

        /// Open the demo page in the default browser
        #[arg(long)]
        open: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    init_tracing();

    match Cli::parse().command {
        CliCommand::ClientId => {
            let client = SoundCloudClient::new()?;
            println!("{}", client.client_id().await?);
        }

        CliCommand::Search { query, limit, json } => {
            let client = SoundCloudClient::new()?;
            let tracks = client.search_tracks(&query, limit).await?;

            if json {
                let summaries: Vec<TrackSummary> = tracks.iter().map(TrackSummary::from).collect();
                println!("{}", serde_json::to_string_pretty(&summaries)?);
            } else if tracks.is_empty() {
                println!("No tracks found for \"{query}\".");
            } else {
                println!(
                    "{:<12} {:<48} {:<24} {:>8}",
                    "ID", "TITLE", "ARTIST", "DURATION"
                );
                for track in &tracks {
                    println!(
                        "{:<12} {:<48} {:<24} {:>8}",
                        track.id,
                        truncate(track.display_title(), 48),
                        truncate(track.artist_name(), 24),
                        format_duration(track.duration_ms()),
                    );
                }
            }
        }

        CliCommand::Resolve {
            target,
            json,
            prefer,
        } => {
            let client = SoundCloudClient::new()?;
            let track = resolve_track(&client, &target).await?;
            let stream = resolve_stream_for_track_preferred(&client, &track, prefer.into()).await?;
            let encoded = scl_stream::encode_proxy_url(&stream.url);
            let proxy_path = match stream.protocol {
                scl_stream::StreamProtocol::Hls => format!("/hls/{encoded}"),
                scl_stream::StreamProtocol::Progressive => format!("/stream/{encoded}"),
            };

            if json {
                let payload = serde_json::json!({
                    "track": TrackSummary::from(&track),
                    "protocol": stream.protocol,
                    "url": stream.url,
                    "proxy_path": proxy_path,
                    "mime_type": stream.mime_type,
                    "duration_ms": stream.duration_ms,
                    "bitrate_kbps": stream.bitrate_kbps,
                });
                println!("{}", serde_json::to_string_pretty(&payload)?);
            } else {
                println!(
                    "Track:    {} — {}",
                    track.display_title(),
                    track.artist_name()
                );
                println!("Protocol: {}", stream.protocol.as_str());
                println!("MIME:     {}", stream.mime_type.as_deref().unwrap_or("-"));
                println!(
                    "Bitrate:  {}",
                    stream
                        .bitrate_kbps
                        .map(|bitrate| format!("{bitrate} kbps"))
                        .unwrap_or_else(|| "-".to_string())
                );
                println!("Duration: {}", format_duration(stream.duration_ms));
                println!();
                println!("Direct CDN URL (signed, expires):");
                println!("{}", stream.url);
                println!();
                println!("Proxy path (after `scl-stream serve`):");
                println!("{proxy_path}");
            }
        }

        CliCommand::Serve { port, open } => {
            let server = StreamServer::bind(port).await?;
            let actual_port = server.port();
            let demo_url = format!("http://127.0.0.1:{actual_port}/demo");

            println!("scl-stream proxy listening on http://127.0.0.1:{actual_port}");
            println!("Demo player: {demo_url}");
            println!("Press Ctrl+C to stop.");

            if open {
                open_browser(&demo_url);
            }

            server.run().await?;
        }
    }

    Ok(())
}

async fn resolve_track(client: &SoundCloudClient, target: &str) -> Result<Track> {
    if let Ok(track_id) = target.parse::<u64>() {
        return client.get_track(track_id).await;
    }

    if target.starts_with("http") {
        return match client.resolve_url(target).await? {
            ResolveResult::Track(track) => Ok(track),
            ResolveResult::Playlist(playlist) => {
                eprintln!(
                    "\"{}\" is a playlist ({} tracks). Resolve one of its track IDs instead.",
                    playlist.title.as_deref().unwrap_or("Untitled"),
                    playlist.track_count.unwrap_or(playlist.tracks.len() as u64)
                );
                std::process::exit(2);
            }
            ResolveResult::User(user) => {
                eprintln!(
                    "\"{}\" is an artist profile. Use `search` to find tracks.",
                    user.username.as_deref().unwrap_or("Unknown")
                );
                std::process::exit(2);
            }
        };
    }

    eprintln!("Expected a numeric track ID or a SoundCloud URL, got: {target}");
    std::process::exit(2);
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("scl_stream=info"));

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .init();
}

fn truncate(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_string();
    }

    let truncated: String = value.chars().take(max_chars.saturating_sub(3)).collect();
    format!("{truncated}...")
}

fn format_duration(duration_ms: Option<u64>) -> String {
    let Some(duration_ms) = duration_ms else {
        return "-".to_string();
    };

    let total_seconds = duration_ms / 1000;
    format!("{}:{:02}", total_seconds / 60, total_seconds % 60)
}

fn open_browser(url: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("cmd").args(["/C", "start", "", url]).spawn();
    }

    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(url).spawn();
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
}
