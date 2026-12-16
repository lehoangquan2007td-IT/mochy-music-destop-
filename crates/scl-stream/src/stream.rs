//! Stream resolution: track details -> transcoding -> signed CDN URL.
//!
//! Selection order mirrors Nuclear's SoundCloud plugin:
//! HLS + `audio/mp4` first, then any HLS representation, then progressive
//! MP3 as a last resort. HLS is preferred because SoundCloud serves the
//! best quality over it and its segments can be streamed by players like
//! `hls.js` without downloading the whole file up front.

use std::time::Instant;

use crate::api::SoundCloudClient;
use crate::error::{Error, Result};
use crate::types::{ResolveResult, ResolvedStream, StreamProtocol, Track, Transcoding};

const BITRATE_BY_PRESET: &[(&str, u32)] = &[
    ("mp3_0_0", 128),
    ("mp3_0_1", 64),
    ("mp3_1_0", 128),
    ("opus_0_0", 64),
];

/// Which representation to try first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StreamPreference {
    /// Best available: HLS AAC, any HLS, then progressive MP3.
    #[default]
    Auto,
    /// Progressive MP3 first. Useful when the HLS CDN is blocked but the
    /// progressive CDN still works.
    Progressive,
}

fn transcoding_priority(transcoding: &Transcoding) -> Option<u8> {
    let mime = transcoding.format.mime_type.to_ascii_lowercase();

    match transcoding.format.protocol.as_str() {
        "hls" if mime.contains("audio/mp4") => Some(0),
        "hls" => Some(1),
        "progressive" if mime.contains("mpeg") => Some(2),
        "progressive" => Some(3),
        _ => None,
    }
}

/// Returns every playable transcoding in preference order.
///
/// Resolution walks this list and uses the first endpoint that responds, so
/// one dead or blocked representation does not fail the whole track.
pub fn ordered_transcodings(transcodings: &[Transcoding]) -> Vec<&Transcoding> {
    let mut ordered: Vec<&Transcoding> = transcodings
        .iter()
        .filter(|transcoding| transcoding_priority(transcoding).is_some())
        .collect();

    ordered.sort_by_key(|transcoding| transcoding_priority(transcoding).unwrap_or(u8::MAX));
    ordered
}

/// Picks the best playable transcoding from a track's media descriptions.
pub fn choose_transcoding(transcodings: &[Transcoding]) -> Option<&Transcoding> {
    ordered_transcodings(transcodings).into_iter().next()
}

/// Estimates the bitrate from the preset/quality metadata. SoundCloud does
/// not expose an exact bitrate field on transcodings.
pub fn estimate_bitrate_kbps(transcoding: &Transcoding) -> u32 {
    if let Some((_, bitrate)) = BITRATE_BY_PRESET
        .iter()
        .find(|(preset, _)| transcoding.preset.as_deref() == Some(*preset))
    {
        return *bitrate;
    }

    if transcoding.format.mime_type.contains("audio/mp4") {
        return if transcoding.quality.as_deref() == Some("hq") {
            256
        } else {
            160
        };
    }

    128
}

/// Fetches a track and resolves its stream in one call.
pub async fn resolve_stream(
    client: &SoundCloudClient,
    track_id: u64,
) -> Result<(Track, ResolvedStream)> {
    let track = client.get_track(track_id).await?;
    let stream = resolve_stream_for_track(client, &track).await?;
    Ok((track, stream))
}

/// Fetches a track and resolves its stream with a protocol preference.
pub async fn resolve_stream_preferred(
    client: &SoundCloudClient,
    track_id: u64,
    preference: StreamPreference,
) -> Result<(Track, ResolvedStream)> {
    let track = client.get_track(track_id).await?;
    let stream = resolve_stream_for_track_preferred(client, &track, preference).await?;
    Ok((track, stream))
}

/// Resolves the stream for an already-fetched track.
pub async fn resolve_stream_for_track(
    client: &SoundCloudClient,
    track: &Track,
) -> Result<ResolvedStream> {
    resolve_stream_for_track_preferred(client, track, StreamPreference::Auto).await
}

/// Resolves the stream for an already-fetched track with an explicit
/// preference.
///
/// Every playable transcoding is attempted in order until one responds, so a
/// failed representation falls through to the next one. Progressive-first
/// mode is a deliberate fallback for networks where the HLS CDN is blocked.
pub async fn resolve_stream_for_track_preferred(
    client: &SoundCloudClient,
    track: &Track,
    preference: StreamPreference,
) -> Result<ResolvedStream> {
    let mut track = track.clone();

    // Some block policies return a track with an empty `media` object even
    // though its public page still hydrates playable transcodings. Refresh
    // once from the permalink before giving up.
    if !track.is_streamable() {
        if let Some(permalink) = track.permalink_url.clone() {
            tracing::debug!(
                %permalink,
                "track has no transcodings, retrying from its public page"
            );

            if let Ok(ResolveResult::Track(hydrated)) = client.resolve_url(&permalink).await {
                if hydrated.is_streamable() {
                    track = hydrated;
                }
            }
        }
    }

    let transcodings = track
        .media
        .as_ref()
        .map(|media| media.transcodings.as_slice())
        .ok_or(Error::NoTranscoding)?;

    let mut ordered = ordered_transcodings(transcodings);
    if preference == StreamPreference::Progressive {
        // Stable sort: progressive MP3 first, HLS afterwards.
        ordered.sort_by_key(|transcoding| {
            if transcoding.format.protocol == "progressive" {
                0u8
            } else {
                1u8
            }
        });
    }

    if ordered.is_empty() {
        return Err(Error::NoTranscoding);
    }

    let mut last_error = None;
    for transcoding in ordered {
        match client
            .fetch_transcoding_url(&transcoding.url, track.track_authorization.as_deref())
            .await
        {
            Ok(url) => {
                let protocol = if transcoding.format.protocol == "hls" {
                    StreamProtocol::Hls
                } else {
                    StreamProtocol::Progressive
                };

                return Ok(ResolvedStream {
                    track_id: track.id,
                    url,
                    protocol,
                    mime_type: Some(transcoding.format.mime_type.clone()),
                    duration_ms: track.duration_ms(),
                    bitrate_kbps: Some(estimate_bitrate_kbps(transcoding)),
                    preset: transcoding.preset.clone(),
                    resolved_at: Instant::now(),
                });
            }
            Err(error) => {
                tracing::debug!(
                    track_id = track.id,
                    preset = ?transcoding.preset,
                    %error,
                    "transcoding failed, trying the next representation"
                );
                last_error = Some(error);
            }
        }
    }

    Err(last_error.unwrap_or(Error::NoTranscoding))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::TranscodingFormat;

    fn transcoding(protocol: &str, mime_type: &str, preset: &str, quality: &str) -> Transcoding {
        Transcoding {
            url: "https://api-v2.soundcloud.com/media/example".to_string(),
            preset: Some(preset.to_string()),
            quality: Some(quality.to_string()),
            format: TranscodingFormat {
                protocol: protocol.to_string(),
                mime_type: mime_type.to_string(),
            },
            snipped: false,
            duration: None,
        }
    }

    #[test]
    fn prefers_hls_mp4() {
        let transcodings = vec![
            transcoding("progressive", "audio/mpeg", "mp3_1_0", "sq"),
            transcoding("hls", "audio/mpeg", "mp3_0_0", "sq"),
            transcoding("hls", "audio/mp4", "aac_160k", "sq"),
        ];

        let chosen = choose_transcoding(&transcodings).expect("a transcoding");

        assert_eq!(chosen.format.protocol, "hls");
        assert_eq!(chosen.format.mime_type, "audio/mp4");
    }

    #[test]
    fn falls_back_to_any_hls() {
        let transcodings = vec![
            transcoding("progressive", "audio/mpeg", "mp3_1_0", "sq"),
            transcoding("hls", "audio/mpeg", "mp3_0_0", "sq"),
        ];

        let chosen = choose_transcoding(&transcodings).expect("a transcoding");

        assert_eq!(chosen.format.mime_type, "audio/mpeg");
        assert_eq!(chosen.format.protocol, "hls");
    }

    #[test]
    fn falls_back_to_progressive_mp3() {
        let transcodings = vec![transcoding("progressive", "audio/mpeg", "mp3_1_0", "sq")];

        let chosen = choose_transcoding(&transcodings).expect("a transcoding");

        assert_eq!(chosen.format.protocol, "progressive");
    }

    #[test]
    fn returns_none_without_transcodings() {
        assert!(choose_transcoding(&[]).is_none());
    }

    #[test]
    fn orders_every_transcoding_best_first() {
        let transcodings = vec![
            transcoding("progressive", "audio/mpeg", "mp3_1_0", "sq"),
            transcoding("hls", "audio/mpeg", "mp3_0_0", "sq"),
            transcoding("hls", "audio/mp4", "aac_160k", "sq"),
        ];

        let ordered = ordered_transcodings(&transcodings);

        assert_eq!(ordered.len(), 3);
        assert_eq!(ordered[0].format.mime_type, "audio/mp4");
        assert_eq!(ordered[1].format.protocol, "hls");
        assert_eq!(ordered[2].format.protocol, "progressive");
    }

    #[test]
    fn skips_unsupported_protocols() {
        let transcodings = vec![
            transcoding("download", "audio/mpeg", "mp3_1_0", "sq"),
            transcoding("hls", "audio/mp4", "aac_160k", "sq"),
        ];

        let ordered = ordered_transcodings(&transcodings);

        assert_eq!(ordered.len(), 1);
        assert_eq!(ordered[0].format.protocol, "hls");
    }

    #[test]
    fn estimates_known_presets() {
        let transcoding = transcoding("progressive", "audio/mpeg", "mp3_0_1", "sq");

        assert_eq!(estimate_bitrate_kbps(&transcoding), 64);
    }

    #[test]
    fn estimates_hq_mp4_as_256() {
        let transcoding = transcoding("hls", "audio/mp4", "aac_160k", "hq");

        assert_eq!(estimate_bitrate_kbps(&transcoding), 256);
    }

    #[test]
    fn estimates_unknown_as_128() {
        let transcoding = transcoding("progressive", "audio/mpeg", "weird", "sq");

        assert_eq!(estimate_bitrate_kbps(&transcoding), 128);
    }
}
