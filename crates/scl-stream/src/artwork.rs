//! Artwork URL helpers.
//!
//! SoundCloud returns artwork URLs ending in `-large` (100×100) even though
//! the same asset is usually available in higher resolutions. Nuclear's
//! SoundCloud plugin rewrites that suffix to `-t500x500` for the cover and
//! `-t200x200` for thumbnails; this module does the same.

use std::sync::OnceLock;

use regex::Regex;

/// Suffix used for full-size cover art (500×500).
pub const ARTWORK_LARGE_SUFFIX: &str = "-t500x500";
/// Suffix used for list thumbnails (200×200).
pub const ARTWORK_THUMBNAIL_SUFFIX: &str = "-t200x200";

fn large_suffix_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"-large(\.[A-Za-z0-9]+)(\?.*)?$").expect("valid artwork URL regex")
    })
}

/// Replaces a `-large` suffix with `suffix`, preserving the extension and
/// query string. URLs that do not end in `-large` are returned unchanged.
pub fn resize_artwork_url(url: &str, suffix: &str) -> String {
    large_suffix_regex()
        .replace(url, |captures: &regex::Captures| {
            let extension = &captures[1];
            let query = captures.get(2).map(|query| query.as_str()).unwrap_or("");
            format!("{suffix}{extension}{query}")
        })
        .into_owned()
}

/// Returns a 500×500 cover URL when SoundCloud provided a `-large` URL.
pub fn artwork_large(url: &str) -> String {
    resize_artwork_url(url, ARTWORK_LARGE_SUFFIX)
}

/// Returns a 200×200 thumbnail URL when SoundCloud provided a `-large` URL.
pub fn artwork_thumbnail(url: &str) -> String {
    resize_artwork_url(url, ARTWORK_THUMBNAIL_SUFFIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upscales_large_jpg() {
        assert_eq!(
            artwork_large("https://i1.sndcdn.com/artworks-123-abc-large.jpg"),
            "https://i1.sndcdn.com/artworks-123-abc-t500x500.jpg"
        );
    }

    #[test]
    fn keeps_extension_and_query() {
        assert_eq!(
            artwork_thumbnail("https://i1.sndcdn.com/avatars-9-x-large.png?foo=bar"),
            "https://i1.sndcdn.com/avatars-9-x-t200x200.png?foo=bar"
        );
    }

    #[test]
    fn leaves_other_suffixes_untouched() {
        let url = "https://i1.sndcdn.com/artworks-123-abc-t500x500.jpg";
        assert_eq!(artwork_large(url), url);
    }

    #[test]
    fn leaves_urls_without_extension_untouched() {
        let url = "https://i1.sndcdn.com/artworks-123-abc-large";
        assert_eq!(artwork_large(url), url);
    }

    #[test]
    fn leaves_unrelated_urls_untouched() {
        let url = "https://example.com/image.jpg";
        assert_eq!(artwork_thumbnail(url), url);
    }
}
