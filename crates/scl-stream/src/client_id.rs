//! Extraction of SoundCloud's public `client_id`.
//!
//! SoundCloud's web player does not ship a documented public API, but every
//! page load embeds a freshly generated `client_id` inside its JavaScript
//! bundles. The approach here mirrors what Nuclear's SoundCloud plugin does:
//!
//! 1. Fetch <https://soundcloud.com>.
//! 2. Collect every `sndcdn.com` script URL from the HTML.
//! 3. Fetch the bundles newest-first.
//! 4. Regex out `client_id:"..."` and cache it.
//!
//! Callers should refresh the id when the API answers 401/403; the
//! [`crate::SoundCloudClient`] handles that automatically.

use std::sync::OnceLock;

use regex::Regex;

pub const SOUNDCLOUD_HOME: &str = "https://soundcloud.com";

const SCRIPT_URL_PATTERN: &str = r#"https?://[^\s"']*sndcdn\.com[^\s"']*\.js"#;
const CLIENT_ID_PATTERN: &str = r#"[{,]client_id:"(\w+)""#;

fn script_url_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(SCRIPT_URL_PATTERN).expect("valid script URL regex"))
}

fn client_id_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(CLIENT_ID_PATTERN).expect("valid client_id regex"))
}

/// Extracts every `sndcdn.com` JavaScript bundle URL found in an HTML page.
pub fn extract_script_urls(html: &str) -> Vec<String> {
    script_url_regex()
        .find_iter(html)
        .map(|matched| matched.as_str().to_string())
        .collect()
}

/// Extracts `client_id:"..."` from a JavaScript bundle body.
pub fn extract_client_id_from_js(js: &str) -> Option<String> {
    client_id_regex()
        .captures(js)
        .and_then(|captures| captures.get(1))
        .map(|matched| matched.as_str().to_string())
}

/// Scans a list of JavaScript bundles and returns the first `client_id`.
pub fn find_client_id_in_bundles<'a, I>(bundles: I) -> Option<String>
where
    I: IntoIterator<Item = &'a str>,
{
    bundles.into_iter().find_map(extract_client_id_from_js)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_script_urls_in_html() {
        let html = r#"
            <script crossorigin src="https://a-v2.sndcdn.com/assets/0-abc.js"></script>
            <script src='https://a-v2.sndcdn.com/assets/1-def.js'></script>
            <script src="https://example.com/app.js"></script>
        "#;

        let urls = extract_script_urls(html);

        assert_eq!(
            urls,
            vec![
                "https://a-v2.sndcdn.com/assets/0-abc.js",
                "https://a-v2.sndcdn.com/assets/1-def.js",
            ]
        );
    }

    #[test]
    fn extracts_client_id_after_comma() {
        assert_eq!(
            extract_client_id_from_js(r#"a,client_id:"abc123DEF_456",b"#),
            Some("abc123DEF_456".to_string())
        );
    }

    #[test]
    fn extracts_client_id_after_brace() {
        assert_eq!(
            extract_client_id_from_js(r#"{"foo":1,client_id:"xyz789"}"#),
            Some("xyz789".to_string())
        );
    }

    #[test]
    fn ignores_irrelevant_bundles() {
        assert_eq!(extract_client_id_from_js("console.log('nope')"), None);
    }

    #[test]
    fn first_bundle_with_id_wins() {
        let bundles = [
            "no id here",
            r#"x,client_id:"from_second""#,
            r#",client_id:"from_third""#,
        ];

        assert_eq!(
            find_client_id_in_bundles(bundles),
            Some("from_second".to_string())
        );
    }
}
