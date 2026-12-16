//! Curated Vietnamese home feed.
//!
//! SoundCloud's public API does not expose a stable personalised home feed,
//! so this module builds one from a small set of curated Vietnamese search
//! queries. The result is intentionally conservative:
//!
//! - only streamable tracks;
//! - no long mixes/DJ sets (10 minutes max);
//! - title or artist contains Vietnamese diacritics;
//! - duplicates are removed across sections.
//!
//! The server caches the assembled feed for [`crate::home::HOME_TTL`] and
//! keeps serving the previous feed if SoundCloud starts throttling.

use std::collections::HashSet;

use serde::Serialize;

use crate::api::SoundCloudClient;
use crate::error::{Error, Result};
use crate::types::{Track, TrackSummary};

/// How long a home feed stays fresh in the proxy server.
pub const HOME_TTL: std::time::Duration = std::time::Duration::from_secs(10 * 60);

const MAX_TRACK_MS: u64 = 10 * 60 * 1000;
const MIN_TRACKS_PER_SECTION: usize = 3;

const VIETNAMESE_CHARS: &str = "ăâđêôơư\
àáảãạằắẳẵặầấẩẫậ\
èéẻẽẹềếểễệ\
ìíỉĩị\
òóỏõọồốổỗộờớởỡợ\
ùúủũụừứửữự\
ỳýỷỹỵ";

/// One row on the default home screen.
#[derive(Debug, Clone, Copy)]
pub struct HomeSectionSpec {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub query: &'static str,
    /// Number of results requested from the SoundCloud search API.
    pub search_limit: u32,
    /// Maximum number of tracks kept for this section.
    pub max_tracks: usize,
}

/// The six default sections. Edit this list to change what new users see.
pub const HOME_SECTIONS: &[HomeSectionSpec] = &[
    HomeSectionSpec {
        id: "vpop",
        title: "Việt Nam hôm nay",
        subtitle: "V-pop và những bản hit đang được nghe",
        query: "vpop",
        search_limit: 30,
        max_tracks: 12,
    },
    HomeSectionSpec {
        id: "indie",
        title: "Indie Việt",
        subtitle: "Mới, lạ và rất riêng",
        query: "indie việt",
        search_limit: 30,
        max_tracks: 12,
    },
    HomeSectionSpec {
        id: "lofi",
        title: "Lofi Việt",
        subtitle: "Chill, học bài và làm việc",
        query: "lofi việt",
        search_limit: 30,
        max_tracks: 12,
    },
    HomeSectionSpec {
        id: "rap",
        title: "Rap Việt",
        subtitle: "Flow và bar từ các nghệ sĩ Việt",
        query: "rap việt",
        search_limit: 30,
        max_tracks: 12,
    },
    HomeSectionSpec {
        id: "acoustic",
        title: "Acoustic Việt",
        subtitle: "Mộc, gần và dễ nghe",
        query: "acoustic việt",
        search_limit: 30,
        max_tracks: 12,
    },
    HomeSectionSpec {
        id: "nhac-tre",
        title: "Nhạc trẻ",
        subtitle: "Những bản ballad và pop Việt quen thuộc",
        query: "nhạc trẻ",
        search_limit: 30,
        max_tracks: 10,
    },
];

#[derive(Debug, Clone, Serialize)]
pub struct HomeSection {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub tracks: Vec<TrackSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HomeFeed {
    pub sections: Vec<HomeSection>,
}

/// Builds the default Vietnamese home feed.
///
/// Sections are fetched concurrently. A failed section is skipped instead of
/// failing the whole page; only a completely empty result is an error.
pub async fn fetch_home(client: &SoundCloudClient) -> Result<HomeFeed> {
    let (vpop, indie, lofi, rap, acoustic, nhac_tre) = tokio::join!(
        load_section(client, HOME_SECTIONS[0]),
        load_section(client, HOME_SECTIONS[1]),
        load_section(client, HOME_SECTIONS[2]),
        load_section(client, HOME_SECTIONS[3]),
        load_section(client, HOME_SECTIONS[4]),
        load_section(client, HOME_SECTIONS[5]),
    );

    let mut seen = HashSet::new();
    let mut sections = Vec::new();

    for (spec, result) in HOME_SECTIONS
        .iter()
        .zip([vpop, indie, lofi, rap, acoustic, nhac_tre])
    {
        match result {
            Ok(mut section) => {
                section.tracks.retain(|track| seen.insert(track.id));
                if section.tracks.len() >= MIN_TRACKS_PER_SECTION {
                    sections.push(section);
                }
            }
            Err(error) => {
                tracing::debug!(section = spec.id, %error, "home section failed");
            }
        }
    }

    if sections.is_empty() {
        return Err(Error::Resolve(
            "home feed returned no Vietnamese tracks".to_string(),
        ));
    }

    Ok(HomeFeed { sections })
}

async fn load_section(client: &SoundCloudClient, spec: HomeSectionSpec) -> Result<HomeSection> {
    let tracks = client.search_tracks(spec.query, spec.search_limit).await?;

    let candidates: Vec<Track> = tracks
        .into_iter()
        .filter(is_home_candidate)
        .take(spec.max_tracks)
        .collect();

    Ok(HomeSection {
        id: spec.id,
        title: spec.title,
        subtitle: spec.subtitle,
        tracks: candidates.iter().map(TrackSummary::from).collect(),
    })
}

fn is_home_candidate(track: &Track) -> bool {
    if !track.is_streamable() {
        return false;
    }

    if let Some(duration) = track.duration_ms() {
        if duration == 0 || duration > MAX_TRACK_MS {
            return false;
        }
    }

    has_vietnamese_text(track.display_title()) || has_vietnamese_text(track.artist_name())
}

fn has_vietnamese_text(text: &str) -> bool {
    text.to_lowercase().chars().any(|character| {
        VIETNAMESE_CHARS.contains(character) || ('\u{0300}'..='\u{036f}').contains(&character)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_vietnamese_diacritics() {
        assert!(has_vietnamese_text("Nơi Này Có Anh"));
        assert!(has_vietnamese_text("ĐỪNG LÀM TRÁI TIM ANH ĐAU"));
        assert!(!has_vietnamese_text("ordinary people"));
        assert!(!has_vietnamese_text(""));
    }

    #[test]
    fn filters_long_mixes_and_foreign_titles() {
        let short = |title: &str, duration: u64| Track {
            id: 1,
            title: Some(title.to_string()),
            permalink_url: None,
            artwork_url: None,
            duration: Some(duration),
            full_duration: Some(duration),
            genre: None,
            user: None,
            media: Some(crate::types::Media {
                transcodings: vec![crate::types::Transcoding {
                    url: "https://api-v2.soundcloud.com/media/1".to_string(),
                    preset: Some("mp3_1_0".to_string()),
                    quality: Some("sq".to_string()),
                    format: crate::types::TranscodingFormat {
                        protocol: "progressive".to_string(),
                        mime_type: "audio/mpeg".to_string(),
                    },
                    snipped: false,
                    duration: None,
                }],
            }),
            track_authorization: None,
            policy: None,
            publisher_metadata: None,
        };

        assert!(is_home_candidate(&short("Nơi Này Có Anh", 240_000)));
        assert!(!is_home_candidate(&short("Nơi Này Có Anh", 11 * 60 * 1000)));
        assert!(!is_home_candidate(&short("ordinary people", 240_000)));
    }
}
