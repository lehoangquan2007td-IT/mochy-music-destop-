use thiserror::Error;

/// All errors produced by this crate.
#[derive(Debug, Error)]
pub enum Error {
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("SoundCloud API returned HTTP {status} for `{endpoint}`")]
    Api { status: u16, endpoint: String },

    #[error("failed to obtain SoundCloud client_id: {0}")]
    ClientId(String),

    #[error("failed to resolve SoundCloud URL: {0}")]
    Resolve(String),

    #[error("invalid URL: {0}")]
    Url(#[from] url::ParseError),

    #[error("invalid proxy URL: {0}")]
    InvalidProxyUrl(String),

    #[error("no playable transcoding found for this track")]
    NoTranscoding,

    #[error("SoundCloud returned no stream URL")]
    MissingStreamUrl,

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
