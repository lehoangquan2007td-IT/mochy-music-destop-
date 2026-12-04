//! Finds the catalog song that is the same recording as the one asked for
//! (port of the Android module API's `TrackMatcher.kt`): titles compared
//! without decorations ("feat.", "Remastered", "Official Video"), while the
//! words that make it another recording (remix, live, sped up…) count
//! against it.

use std::sync::LazyLock;

use regex::Regex;

use crate::web::{CatalogTrack, TrackQuery};

const VERSION_WORDS: [&str; 16] = [
    "remix", "live", "acoustic", "instrumental", "karaoke", "sped up", "slowed", "nightcore", "demo", "cover", "edit", "mix", "version", "unplugged",
    "orchestral", "piano",
];

static VERSION_PATTERNS: LazyLock<Vec<Regex>> =
    LazyLock::new(|| VERSION_WORDS.iter().filter_map(|w| Regex::new(&format!(r"\b{}\b", regex::escape(w))).ok()).collect());
static FEAT_BRACKET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[(\[](?:feat|ft|with|prod)\.?\s[^)\]]*[)\]]").unwrap());
static DASH_TAIL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s[-–]\s.*\b(?:remaster(?:ed)?|official|video|audio|lyrics?|visuali[sz]er|mv)\b.*$").unwrap());
static DECOR_BRACKET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[(\[][^)\]]*\b(?:remaster(?:ed)?|official|video|audio|lyrics?|visuali[sz]er|mv|explicit|clean)\b[^)\]]*[)\]]").unwrap()
});
static FEAT_TAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:feat|ft)\.?\s.*$").unwrap());

fn words(text: &str) -> Vec<String> {
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty() && *w != "the" && *w != "and").map(str::to_owned).collect()
}

/// The title without what sources hang on it.
pub fn core(title: &str) -> String {
    let t = title.to_lowercase();
    let t = FEAT_BRACKET.replace_all(&t, " ");
    let t = DASH_TAIL.replace_all(&t, " ");
    let t = DECOR_BRACKET.replace_all(&t, " ");
    let t = FEAT_TAIL.replace_all(&t, " ");
    words(&t).join(" ")
}

fn similarity(a: &str, b: &str) -> f32 {
    if a == b {
        return 1.0;
    }
    let wa: std::collections::HashSet<&str> = a.split(' ').filter(|w| !w.is_empty()).collect();
    let wb: std::collections::HashSet<&str> = b.split(' ').filter(|w| !w.is_empty()).collect();
    if wa.is_empty() || wb.is_empty() {
        return 0.0;
    }
    wa.intersection(&wb).count() as f32 / wa.union(&wb).count() as f32
}

/// 0‥1, how sure it is that `song` is the recording `q` asks for.
pub fn score(q: &TrackQuery, song: &CatalogTrack) -> f32 {
    let title = similarity(&core(&q.title), &core(&song.title));
    if title < 0.55 {
        return 0.0;
    }
    let song_artists = words(&song.artist);
    let artist = q
        .artists
        .iter()
        .map(|a| {
            let w = words(a);
            if w.is_empty() { 0.0 } else { w.iter().filter(|x| song_artists.contains(x)).count() as f32 / w.len() as f32 }
        })
        .fold(0.0f32, f32::max);
    if artist < 0.5 {
        return 0.0;
    }
    let duration = match (q.duration_secs, song.duration_ms) {
        (Some(want), Some(have)) => {
            let diff = (want as f32 - have as f32 / 1000.0).abs();
            if diff <= 2.0 {
                1.0
            } else if diff >= 15.0 {
                0.0
            } else {
                1.0 - (diff - 2.0) / 13.0
            }
        }
        _ => 0.6,
    };
    let (qr, sr) = (q.title.to_lowercase(), song.title.to_lowercase());
    let mismatch = VERSION_PATTERNS.iter().filter(|p| p.is_match(&qr) != p.is_match(&sr)).count();
    (0.5 * title + 0.3 * artist + 0.2 * duration - 0.25 * mismatch as f32).clamp(0.0, 1.0)
}

/// Every acceptable match (score ≥ 0.7, or the same ISRC), best first.
pub fn ranked(q: &TrackQuery, candidates: &[CatalogTrack]) -> Vec<CatalogTrack> {
    let mut scored: Vec<(f32, &CatalogTrack)> = candidates
        .iter()
        .map(|c| {
            let same_isrc = q.isrc.as_deref().is_some_and(|i| c.isrc.as_deref().is_some_and(|ci| ci.eq_ignore_ascii_case(i)));
            (if same_isrc { 1.0 } else { score(q, c) }, c)
        })
        .filter(|(s, _)| *s >= 0.7)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.into_iter().map(|(_, c)| c.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, title: &str, artist: &str, secs: u64) -> CatalogTrack {
        CatalogTrack { id: id.into(), title: title.into(), artist: artist.into(), duration_ms: Some(secs * 1000), ..Default::default() }
    }

    #[test]
    fn core_drops_decorations() {
        assert_eq!(core("Eastside (feat. Halsey & Khalid)"), "eastside");
        assert_eq!(core("Song - Remastered 2011"), "song");
        assert_eq!(core("Song (Official Video)"), "song");
        assert_eq!(core("Song ft. Someone"), "song");
        assert_eq!(core("The Song (Live)"), "song live");
    }

    #[test]
    fn picks_the_studio_recording() {
        let q = TrackQuery { title: "Eastside".into(), artists: vec!["benny blanco".into()], duration_secs: Some(173), ..Default::default() };
        let cands = vec![
            track("remix", "Eastside (Remix)", "benny blanco", 180),
            track("studio", "Eastside", "benny blanco, Halsey, Khalid", 173),
            track("other", "Westside", "Someone Else", 173),
        ];
        let r = ranked(&q, &cands);
        assert_eq!(r.first().map(|t| t.id.as_str()), Some("studio"));
        assert!(r.iter().all(|t| t.id != "other"));
    }

    #[test]
    fn isrc_wins() {
        let q = TrackQuery { title: "X".into(), artists: vec!["Y".into()], isrc: Some("USAAA".into()), ..Default::default() };
        let mut c = track("a", "Totally different", "Nobody", 10);
        c.isrc = Some("usaaa".into());
        assert_eq!(ranked(&q, &[c]).len(), 1);
    }
}
