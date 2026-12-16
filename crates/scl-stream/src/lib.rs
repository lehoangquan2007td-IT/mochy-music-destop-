//! Standalone SoundCloud streaming core in Rust.
//!
//! This crate is a Rust port of the architecture Nuclear uses to play
//! SoundCloud tracks through plugins:
//!
//! 1. Scrape a fresh `client_id` from SoundCloud's public JS bundles.
//! 2. Search tracks and fetch track details through the public v2 API.
//! 3. Resolve a track's HLS (or progressive) CDN URL from its transcodings.
//! 4. Optionally proxy media through a local HTTP server that fixes CORS,
//!    forwards `Range` headers and rewrites HLS playlists.
//!
//! The core is library-first: the CLI and demo server are thin wrappers.

pub mod api;
pub mod artwork;
pub mod client_id;
pub mod client_id_cache;
pub mod discover;
pub mod error;
pub mod home;
pub mod hls;
pub mod hls_file;
pub mod hydration;
pub mod server;
pub mod stream;
pub mod types;

pub use api::{SoundCloudClient, BROWSER_USER_AGENT, DEFAULT_API_BASE};
pub use artwork::{
    artwork_large, artwork_thumbnail, resize_artwork_url, ARTWORK_LARGE_SUFFIX,
    ARTWORK_THUMBNAIL_SUFFIX,
};
pub use discover::{fetch_set, mixed_selections, related_tracks, Selection, SetPage, SetSummary};
pub use error::{Error, Result};
pub use hls::{download_hls, HlsAudio, HlsContainer};
pub use hls_file::{HlsFileServer, OpenedFile};
pub use home::{fetch_home, HomeFeed, HomeSection, HomeSectionSpec, HOME_SECTIONS, HOME_TTL};
pub use hydration::{extract_api_client_id, extract_hydration, extract_resolve_result};
pub use server::{
    decode_proxy_url, encode_proxy_url, serve_in_background, StreamServer, DEFAULT_PORT_END,
    DEFAULT_PORT_START, DEFAULT_STREAM_TTL,
};
pub use stream::{
    choose_transcoding, estimate_bitrate_kbps, ordered_transcodings, resolve_stream,
    resolve_stream_for_track, resolve_stream_for_track_preferred, resolve_stream_preferred,
    StreamPreference,
};
pub use types::{
    Collection, Media, Playlist, PublisherMetadata, ResolveResult, ResolvedStream, StreamProtocol, StreamResponse,
    Track, TrackSummary, Transcoding, TranscodingFormat, User,
};
