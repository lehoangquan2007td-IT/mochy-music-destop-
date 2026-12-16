use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::artwork::{artwork_large, artwork_thumbnail};

/// A paginated SoundCloud API collection.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
pub struct Collection<T> {
    #[serde(default)]
    pub collection: Vec<T>,
    #[serde(default)]
    pub total_results: Option<u64>,
    #[serde(default)]
    pub next_href: Option<String>,
}

/// A SoundCloud track as returned by the v2 API.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Track {
    pub id: u64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub permalink_url: Option<String>,
    #[serde(default)]
    pub artwork_url: Option<String>,
    /// Duration in milliseconds.
    #[serde(default)]
    pub duration: Option<u64>,
    /// Full duration in milliseconds (includes the outro).
    #[serde(default)]
    pub full_duration: Option<u64>,
    #[serde(default)]
    pub genre: Option<String>,
    #[serde(default)]
    pub user: Option<User>,
    #[serde(default)]
    pub media: Option<Media>,
    /// Required by some protected tracks when resolving a transcoding.
    #[serde(default)]
    pub track_authorization: Option<String>,
    /// `"ALLOW"`, `"MONETIZE"`, `"SNIP"` (30-second preview only), `"BLOCK"`.
    #[serde(default)]
    pub policy: Option<String>,
    /// Release details of label-distributed tracks.
    #[serde(default)]
    pub publisher_metadata: Option<PublisherMetadata>,
}

/// What a label / distributor says a track is.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct PublisherMetadata {
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub release_title: Option<String>,
    #[serde(default)]
    pub album_title: Option<String>,
    #[serde(default)]
    pub isrc: Option<String>,
}

impl Track {
    pub fn display_title(&self) -> &str {
        self.title.as_deref().unwrap_or("Unknown title")
    }

    pub fn artist_name(&self) -> &str {
        self.user
            .as_ref()
            .and_then(|user| user.username.as_deref())
            .unwrap_or("Unknown artist")
    }

    pub fn duration_ms(&self) -> Option<u64> {
        self.full_duration.or(self.duration)
    }

    pub fn artwork(&self) -> Option<&str> {
        self.artwork_url.as_deref().or_else(|| {
            self.user
                .as_ref()
                .and_then(|user| user.avatar_url.as_deref())
        })
    }

    /// 500×500 cover URL, with artist avatar as a fallback.
    pub fn artwork_large(&self) -> Option<String> {
        self.artwork().map(artwork_large)
    }

    /// 200×200 thumbnail URL, with artist avatar as a fallback.
    pub fn artwork_thumbnail(&self) -> Option<String> {
        self.artwork().map(artwork_thumbnail)
    }

    pub fn is_streamable(&self) -> bool {
        self.media
            .as_ref()
            .map(|media| !media.transcodings.is_empty())
            .unwrap_or(false)
    }

    /// Only a preview (usually 30 seconds) can be streamed: the track's
    /// policy is `SNIP`, or every representation is cut short.
    pub fn is_preview(&self) -> bool {
        if self.policy.as_deref() == Some("SNIP") {
            return true;
        }
        self.media
            .as_ref()
            .is_some_and(|m| !m.transcodings.is_empty() && m.transcodings.iter().all(|t| t.snipped))
    }

    /// Length of what can actually be streamed, in milliseconds (the
    /// preview's for [`Self::is_preview`] tracks).
    pub fn playable_ms(&self) -> Option<u64> {
        if self.is_preview() {
            let cut = self.media.as_ref().and_then(|m| m.transcodings.iter().filter_map(|t| t.duration).min());
            return cut.or(self.duration);
        }
        self.duration_ms()
    }
}

/// A SoundCloud user (artist).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct User {
    pub id: u64,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub permalink_url: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub city: Option<String>,
    #[serde(default)]
    pub country_code: Option<String>,
    #[serde(default)]
    pub followers_count: Option<u64>,
    #[serde(default)]
    pub track_count: Option<u64>,
    /// Real name, when the user set one.
    #[serde(default)]
    pub full_name: Option<String>,
    #[serde(default)]
    pub followings_count: Option<u64>,
    #[serde(default)]
    pub verified: Option<bool>,
    /// Profile banner(s).
    #[serde(default)]
    pub visuals: Option<Visuals>,
}

/// A user's profile banners (`visuals.visuals[].visual_url`).
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Visuals {
    #[serde(default)]
    pub visuals: Vec<Visual>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Visual {
    #[serde(default)]
    pub visual_url: Option<String>,
}

impl User {
    /// 500×500 avatar URL.
    pub fn avatar_large(&self) -> Option<String> {
        self.avatar_url.as_deref().map(artwork_large)
    }

    /// 200×200 avatar URL.
    pub fn avatar_thumbnail(&self) -> Option<String> {
        self.avatar_url.as_deref().map(artwork_thumbnail)
    }

    /// The profile banner, when there is one.
    pub fn banner_url(&self) -> Option<&str> {
        self.visuals.as_ref()?.visuals.iter().find_map(|v| v.visual_url.as_deref().filter(|u| !u.is_empty()))
    }

    pub fn display_name(&self) -> &str {
        self.username.as_deref().unwrap_or("Unknown artist")
    }
}

/// The `media` object of a track, containing its available transcodings.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Media {
    #[serde(default)]
    pub transcodings: Vec<Transcoding>,
}

/// One playable representation of a track (HLS or progressive).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Transcoding {
    pub url: String,
    #[serde(default)]
    pub preset: Option<String>,
    /// `"hq"` or `"sq"`.
    #[serde(default)]
    pub quality: Option<String>,
    pub format: TranscodingFormat,
    /// Cut to a preview (tracks whose policy is `SNIP`).
    #[serde(default)]
    pub snipped: bool,
    /// Length of this representation in milliseconds.
    #[serde(default)]
    pub duration: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TranscodingFormat {
    /// `"hls"` or `"progressive"`.
    pub protocol: String,
    /// For example `"audio/mpeg"` or `"audio/mp4"`.
    pub mime_type: String,
}

/// A SoundCloud playlist (set).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Playlist {
    pub id: u64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub permalink_url: Option<String>,
    #[serde(default)]
    pub artwork_url: Option<String>,
    #[serde(default)]
    pub track_count: Option<u64>,
    #[serde(default)]
    pub duration: Option<u64>,
    #[serde(default)]
    pub user: Option<User>,
    #[serde(default)]
    pub tracks: Vec<Track>,
}

impl Playlist {
    pub fn artwork(&self) -> Option<&str> {
        self.artwork_url.as_deref().or_else(|| {
            self.user
                .as_ref()
                .and_then(|user| user.avatar_url.as_deref())
        })
    }

    /// 500×500 cover URL, with the owner's avatar as a fallback.
    pub fn artwork_large(&self) -> Option<String> {
        self.artwork().map(artwork_large)
    }

    /// 200×200 thumbnail URL, with the owner's avatar as a fallback.
    pub fn artwork_thumbnail(&self) -> Option<String> {
        self.artwork().map(artwork_thumbnail)
    }
}

/// Response of a transcoding endpoint: `{ "url": "https://cdn..." }`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct StreamResponse {
    #[serde(default)]
    pub url: Option<String>,
}

/// Result of resolving an arbitrary SoundCloud URL.
#[derive(Debug, Clone)]
pub enum ResolveResult {
    Track(Track),
    Playlist(Playlist),
    User(User),
}

impl ResolveResult {
    /// Builds a typed result from the raw `kind`-tagged JSON object.
    pub fn from_json(value: serde_json::Value) -> std::result::Result<Self, serde_json::Error> {
        use serde::de::Error as _;

        let kind = value
            .get("kind")
            .and_then(|kind| kind.as_str())
            .unwrap_or_default()
            .to_string();

        match kind.as_str() {
            "track" => serde_json::from_value(value).map(ResolveResult::Track),
            "playlist" => serde_json::from_value(value).map(ResolveResult::Playlist),
            "user" => serde_json::from_value(value).map(ResolveResult::User),
            other => Err(serde_json::Error::custom(format!(
                "unsupported SoundCloud kind: {other}"
            ))),
        }
    }
}

/// A small, serializable projection of a [`Track`] for APIs and CLIs.
#[derive(Debug, Clone, Serialize)]
pub struct TrackSummary {
    pub id: u64,
    pub title: String,
    pub artist: String,
    pub duration_ms: Option<u64>,
    /// 500×500 cover art (falls back to the artist avatar).
    pub artwork_url: Option<String>,
    /// 200×200 thumbnail (falls back to the artist avatar).
    pub artwork_url_thumbnail: Option<String>,
    pub permalink_url: Option<String>,
    pub streamable: bool,
    /// The uploader's user id (their profile: `get_user`, `get_user_tracks`).
    pub user_id: Option<u64>,
    /// Only a preview can be streamed ([`Track::is_preview`]).
    pub preview: bool,
}

impl From<&Track> for TrackSummary {
    fn from(track: &Track) -> Self {
        Self {
            id: track.id,
            title: track.display_title().to_string(),
            artist: track.artist_name().to_string(),
            duration_ms: track.duration_ms(),
            artwork_url: track.artwork_large(),
            artwork_url_thumbnail: track.artwork_thumbnail(),
            permalink_url: track.permalink_url.clone(),
            streamable: track.is_streamable(),
            user_id: track.user.as_ref().map(|user| user.id),
            preview: track.is_preview(),
        }
    }
}

/// How the resolved stream must be played.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamProtocol {
    Hls,
    Progressive,
}

impl StreamProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            StreamProtocol::Hls => "hls",
            StreamProtocol::Progressive => "progressive",
        }
    }
}

/// A resolved, ready-to-play media URL.
#[derive(Debug, Clone, Serialize)]
pub struct ResolvedStream {
    pub track_id: u64,
    /// The direct (signed, temporary) CDN URL.
    pub url: String,
    pub protocol: StreamProtocol,
    pub mime_type: Option<String>,
    pub duration_ms: Option<u64>,
    pub bitrate_kbps: Option<u32>,
    pub preset: Option<String>,
    /// When the URL was resolved. Signed URLs expire, so consumers should
    /// re-resolve after [`crate::DEFAULT_STREAM_TTL`] at the latest.
    #[serde(skip)]
    pub resolved_at: Instant,
}

impl ResolvedStream {
    pub fn age(&self) -> Duration {
        self.resolved_at.elapsed()
    }

    pub fn is_expired(&self, ttl: Duration) -> bool {
        self.age() > ttl
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track() -> Track {
        serde_json::from_value(serde_json::json!({
            "id": 42,
            "title": "Everything In Its Right Place",
            "permalink_url": "https://soundcloud.com/radiohead/everything-in-its-right-place",
            "duration": 251000,
            "full_duration": 251000,
            "user": {
                "id": 7,
                "username": "Radiohead",
                "avatar_url": "https://i1.sndcdn.com/avatars/radiohead.jpg"
            },
            "media": {
                "transcodings": [{
                    "url": "https://api-v2.soundcloud.com/media/soundcloud:tracks:42/x/hls",
                    "preset": "aac_160k",
                    "quality": "sq",
                    "format": { "protocol": "hls", "mime_type": "audio/mp4" }
                }]
            }
        }))
        .expect("valid track fixture")
    }

    #[test]
    fn summary_maps_track_fields() {
        let summary = TrackSummary::from(&sample_track());

        assert_eq!(summary.id, 42);
        assert_eq!(summary.title, "Everything In Its Right Place");
        assert_eq!(summary.artist, "Radiohead");
        assert_eq!(summary.duration_ms, Some(251_000));
        assert!(summary.streamable);
        assert_eq!(
            summary.artwork_url.as_deref(),
            Some("https://i1.sndcdn.com/avatars/radiohead.jpg")
        );
    }

    #[test]
    fn summary_upscales_artwork_and_thumbnail() {
        let track: Track = serde_json::from_value(serde_json::json!({
            "id": 9,
            "title": "Creep",
            "artwork_url": "https://i1.sndcdn.com/artworks-9-abc-large.jpg",
            "user": { "id": 1, "username": "Radiohead" }
        }))
        .expect("valid track fixture");

        let summary = TrackSummary::from(&track);

        assert_eq!(
            summary.artwork_url.as_deref(),
            Some("https://i1.sndcdn.com/artworks-9-abc-t500x500.jpg")
        );
        assert_eq!(
            summary.artwork_url_thumbnail.as_deref(),
            Some("https://i1.sndcdn.com/artworks-9-abc-t200x200.jpg")
        );
    }

    #[test]
    fn track_without_media_is_not_streamable() {
        let track: Track = serde_json::from_value(serde_json::json!({
            "id": 1,
            "title": "Preview only"
        }))
        .expect("valid track fixture");

        assert!(!track.is_streamable());
        assert_eq!(track.display_title(), "Preview only");
        assert_eq!(track.artist_name(), "Unknown artist");
    }

    #[test]
    fn resolve_result_reads_kind_tag() {
        let track_json = serde_json::json!({
            "kind": "track",
            "id": 5,
            "title": "Idioteque"
        });

        match ResolveResult::from_json(track_json).expect("valid track") {
            ResolveResult::Track(track) => {
                assert_eq!(track.id, 5);
                assert_eq!(track.title.as_deref(), Some("Idioteque"));
            }
            _ => panic!("expected a track"),
        }
    }

    #[test]
    fn resolve_result_rejects_unknown_kind() {
        let value = serde_json::json!({ "kind": "something", "id": 1 });

        assert!(ResolveResult::from_json(value).is_err());
    }
}
