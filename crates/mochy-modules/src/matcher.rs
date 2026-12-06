//! Finds the catalog song that is the same recording as the one asked for
//! (port of the Android module API's `TrackMatcher.kt`): accents and
//! fullwidth forms folded away, titles compared without decorations
//! ("feat.", "Remastered", "Official Video") by token overlap, bigrams and
//! edit distance, every credited artist split out (the lead weighs most),
//! durations scored on a gentle curve, and the words that make it another
//! recording (remix, live, sped up…) counted against it.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

use crate::web::{CatalogTrack, TrackQuery};

/// A candidate needs at least this score to count as the song.
pub const MIN_SCORE: f32 = 0.68;

// words that mark a genuinely different recording rather than catalog decoration
const VERSION_WORDS: [&str; 32] = [
    "remix", "live", "acoustic", "instrumental", "karaoke", "sped up", "speed up", "slowed", "nightcore", "demo", "cover", "edit", "mix", "version",
    "unplugged", "orchestral", "piano", "acapella", "a cappella", "mashup", "reverb", "8d", "lofi", "lo-fi", "stripped", "commentary", "interview",
    "intro", "outro", "skit", "extended", "radio edit",
];
// subtle release-edition words carry a much smaller penalty than a full remix/live mismatch
const EDITION_WORDS: [&str; 5] = ["clean", "explicit", "censored", "single", "deluxe"];
const STOP_WORDS: [&str; 4] = ["the", "and", "a", "an"];

fn word_patterns(words: &[&str]) -> Vec<Regex> {
    words.iter().filter_map(|w| Regex::new(&format!(r"\b{}\b", regex::escape(w))).ok()).collect()
}

static VERSION_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| word_patterns(&VERSION_WORDS));
static EDITION_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| word_patterns(&EDITION_WORDS));
static ARTIST_SPLIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s*(?:,|&|\+|/|×|\bx\b|\bfeat\.?\b|\bft\.?\b|\bfeaturing\b|\bwith\b|\band\b)\s*").unwrap());
static FEAT_EXTRACT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)[(\[](?:feat|ft|featuring|with)\.?\s+([^)\]]+)[)\]]|\b(?:feat|ft|featuring)\.?\s+(.+)$").unwrap());
static TOPIC_TAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*-\s*topic$").unwrap());
static FEAT_BRACKET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[(\[](?:feat|ft|featuring|with|prod)\.?\s[^)\]]*[)\]]").unwrap());
static DASH_TAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\s[-–—]\s.*\b(?:remaster(?:ed)?|official|video|audio|lyrics?|visuali[sz]er|mv|m/v|hd|4k|hq|topic)\b.*$").unwrap()
});
static DECOR_BRACKET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"[(\[][^)\]]*\b(?:remaster(?:ed)?|official|video|audio|lyrics?|visuali[sz]er|mv|m/v|explicit|clean|hd|4k|hq|bonus\s+track|deluxe(?:\s+edition)?)\b[^)\]]*[)\]]",
    )
    .unwrap()
});
static FEAT_TAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:feat|ft|featuring)\.?\s.*$").unwrap());

/// Accents stripped, fullwidth forms and smart quotes made plain, lowercase.
pub fn fold_text(text: &str) -> String {
    let folded: String = text
        .nfkd()
        // `\p{InCombiningDiacriticalMarks}` = U+0300‥U+036F
        .filter(|c| !('\u{0300}'..='\u{036F}').contains(c))
        .map(|c| match c {
            '\u{2018}' | '\u{2019}' => '\'',
            '\u{201C}' | '\u{201D}' => '"',
            '\u{2013}' | '\u{2014}' => '-',
            '\u{00A0}' => ' ',
            other => other,
        })
        .collect();
    folded.to_lowercase().trim().to_owned()
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty() && !STOP_WORDS.contains(w)).map(str::to_owned).collect()
}

/// The title without what catalogs hang on it ("feat. …", "Remastered", "Official Video").
pub fn core(title: &str) -> String {
    let t = fold_text(title);
    let t = FEAT_BRACKET.replace_all(&t, " ");
    let t = DASH_TAIL.replace_all(&t, " ");
    let t = DECOR_BRACKET.replace_all(&t, " ");
    let t = FEAT_TAIL.replace_all(&t, " ");
    words(&t).join(" ")
}

/// Token overlap, bigram dice and edit distance, combined.
pub fn title_similarity(a: &str, b: &str) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let token = token_f1(a, b);
    let dice = bigram_dice(a, b);
    let edit = levenshtein_similarity(a, b);
    let (la, lb) = (a.chars().count(), b.chars().count());
    // one title holding the other (a short subtitle) scores well without beating an exact match
    let containment = if la >= 4 && lb >= 4 && (a.contains(b) || b.contains(a)) { la.min(lb) as f32 / la.max(lb) as f32 * 0.94 } else { 0.0 };
    (0.55 * token + 0.25 * dice + 0.20 * edit).max(containment).max(0.7 * dice + 0.3 * edit)
}

/// Artist agreement with extra weight on the lead artist and partial credit for featured ones.
pub fn artist_similarity(query: &[String], candidate: &[String]) -> f32 {
    let Some(lead) = query.first() else { return 0.0 };
    if candidate.is_empty() {
        return 0.0;
    }
    let best = |q: &str| candidate.iter().map(|c| single_artist_similarity(q, c)).fold(0.0f32, f32::max);
    let best_lead = best(lead);
    if query.len() == 1 {
        return best_lead;
    }
    let others: Vec<f32> = query[1..].iter().map(|q| best(q)).collect();
    let avg = others.iter().sum::<f32>() / others.len() as f32;
    (0.72 * best_lead + 0.28 * avg).clamp(0.0, 1.0)
}

fn single_artist_similarity(a: &str, b: &str) -> f32 {
    if a == b {
        return 1.0;
    }
    let (wa, wb) = (words(a), words(b));
    if wa.is_empty() || wb.is_empty() {
        return 0.0;
    }
    let sa: HashSet<&String> = wa.iter().collect();
    let sb: HashSet<&String> = wb.iter().collect();
    let overlap = sa.intersection(&sb).count() as f32;
    let (ra, rb) = (overlap / sa.len() as f32, overlap / sb.len() as f32);
    let f1 = if ra + rb == 0.0 { 0.0 } else { 2.0 * ra * rb / (ra + rb) };
    let edit = levenshtein_similarity(&wa.join(" "), &wb.join(" "));
    f1.max(edit * 0.92)
}

fn push_parts(out: &mut Vec<String>, text: &str) {
    for part in ARTIST_SPLIT.split(text) {
        let norm = words(part).join(" ");
        if !norm.is_empty() && !out.contains(&norm) {
            out.push(norm);
        }
    }
}

/// Every credited artist, from the artist lines and a "feat." in the title.
fn extract_artists(raw_artists: &[String], raw_title: &str) -> Vec<String> {
    let mut out = Vec::new();
    for a in raw_artists {
        let cleaned = TOPIC_TAIL.replace(&fold_text(a), "").into_owned();
        push_parts(&mut out, &cleaned);
    }
    let title = fold_text(raw_title);
    for m in FEAT_EXTRACT.captures_iter(&title) {
        if let Some(featured) = m.get(1).or_else(|| m.get(2)) {
            push_parts(&mut out, featured.as_str());
        }
    }
    out
}

// a tight tolerance around 0‥2.5 s, smoothly rejecting 25 s+ differences
fn duration_score(want_ms: Option<u64>, have_ms: Option<u64>) -> f32 {
    let (Some(w), Some(h)) = (want_ms.filter(|w| *w > 0), have_ms.filter(|h| *h > 0)) else { return 0.65 };
    let diff = (w as f64 - h as f64).abs() / 1000.0;
    if diff <= 2.5 {
        return 1.0;
    }
    if diff >= 25.0 {
        return 0.0;
    }
    let shifted = diff - 2.5;
    (-(shifted * shifted) / (2.0 * 7.5 * 7.5)).exp() as f32
}

fn album_bonus(want: Option<&str>, have: Option<&str>) -> f32 {
    let (Some(w), Some(h)) = (want.filter(|s| !s.trim().is_empty()), have.filter(|s| !s.trim().is_empty())) else { return 0.5 };
    let (a, b) = (core(w), core(h));
    if a.is_empty() || b.is_empty() {
        return 0.5;
    }
    title_similarity(&a, &b)
}

/// 0‥1, how sure it is that `song` is the recording `q` asks for.
pub fn score(q: &TrackQuery, song: &CatalogTrack) -> f32 {
    let title = title_similarity(&core(&q.title), &core(&song.title));
    if title < 0.52 {
        return 0.0;
    }
    let artist = artist_similarity(&extract_artists(&q.artists, &q.title), &extract_artists(std::slice::from_ref(&song.artist), &song.title));
    if artist < 0.45 {
        return 0.0;
    }
    let duration = duration_score(q.duration_secs.map(|s| s as u64 * 1000), song.duration_ms);
    let album = album_bonus(q.album.as_deref(), song.album.as_deref());
    let (qr, sr) = (fold_text(&q.title), fold_text(&song.title));
    let mismatch = |ps: &[Regex]| ps.iter().filter(|p| p.is_match(&qr) != p.is_match(&sr)).count() as f32;
    let penalty = 0.24 * mismatch(&VERSION_PATTERNS) + 0.04 * mismatch(&EDITION_PATTERNS);
    (0.48 * title + 0.30 * artist + 0.18 * duration + 0.04 * album - penalty).clamp(0.0, 1.0)
}

/// Every acceptable match with its score (≥ [`MIN_SCORE`], or the same ISRC), best first.
pub fn ranked_scored(q: &TrackQuery, candidates: &[CatalogTrack]) -> Vec<(f32, CatalogTrack)> {
    let isrc = q.isrc.as_deref().map(str::trim).filter(|i| !i.is_empty());
    let mut scored: Vec<(f32, &CatalogTrack)> = candidates
        .iter()
        .map(|c| {
            let same_isrc = isrc.is_some_and(|i| c.isrc.as_deref().is_some_and(|ci| ci.trim().eq_ignore_ascii_case(i)));
            (if same_isrc { 1.0 } else { score(q, c) }, c)
        })
        .filter(|(s, _)| *s >= MIN_SCORE)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.into_iter().map(|(s, c)| (s, c.clone())).collect()
}

/// Every acceptable match, best first.
pub fn ranked(q: &TrackQuery, candidates: &[CatalogTrack]) -> Vec<CatalogTrack> {
    ranked_scored(q, candidates).into_iter().map(|(_, c)| c).collect()
}

fn token_f1(a: &str, b: &str) -> f32 {
    let wa: HashSet<&str> = a.split(' ').filter(|w| !w.is_empty()).collect();
    let wb: HashSet<&str> = b.split(' ').filter(|w| !w.is_empty()).collect();
    if wa.is_empty() || wb.is_empty() {
        return 0.0;
    }
    2.0 * wa.intersection(&wb).count() as f32 / (wa.len() + wb.len()) as f32
}

fn bigram_dice(a: &str, b: &str) -> f32 {
    let ca: Vec<char> = a.chars().filter(|c| *c != ' ').collect();
    let cb: Vec<char> = b.chars().filter(|c| *c != ' ').collect();
    if ca.len() < 2 || cb.len() < 2 {
        return if ca == cb { 1.0 } else { 0.0 };
    }
    let mut grams: HashMap<(char, char), usize> = HashMap::new();
    for w in ca.windows(2) {
        *grams.entry((w[0], w[1])).or_default() += 1;
    }
    let mut shared = 0usize;
    for w in cb.windows(2) {
        if let Some(n) = grams.get_mut(&(w[0], w[1]))
            && *n > 0
        {
            shared += 1;
            *n -= 1;
        }
    }
    2.0 * shared as f32 / ((ca.len() - 1) + (cb.len() - 1)) as f32
}

fn levenshtein_similarity(a: &str, b: &str) -> f32 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let max_len = a.len().max(b.len());
    if max_len == 0 {
        return 1.0;
    }
    if max_len > 120 {
        return 0.0;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        curr[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            curr[j] = (curr[j - 1] + 1).min(prev[j] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    (1.0 - prev[b.len()] as f32 / max_len as f32).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, title: &str, artist: &str, secs: u64) -> CatalogTrack {
        CatalogTrack { id: id.into(), title: title.into(), artist: artist.into(), duration_ms: Some(secs * 1000), ..Default::default() }
    }

    fn query(title: &str, artists: &[&str], secs: Option<u32>) -> TrackQuery {
        TrackQuery { title: title.into(), artists: artists.iter().map(|a| a.to_string()).collect(), duration_secs: secs, ..Default::default() }
    }

    #[test]
    fn core_drops_decorations() {
        assert_eq!(core("Eastside (feat. Halsey & Khalid)"), "eastside");
        assert_eq!(core("Song - Remastered 2011"), "song");
        assert_eq!(core("Song (Official Video)"), "song");
        assert_eq!(core("Song ft. Someone"), "song");
        assert_eq!(core("The Song (Live)"), "song live");
        assert_eq!(core("Déjà Vu (Official Music Video)"), "deja vu");
        assert_eq!(core("Nơi Này Có Anh"), "noi nay co anh");
    }

    #[test]
    fn folds_accents_and_quotes() {
        assert_eq!(fold_text("  Beyoncé’s “Song” – Ｆｕｌｌ "), "beyonce's \"song\" - full");
    }

    #[test]
    fn picks_the_studio_recording() {
        let q = query("Eastside", &["benny blanco"], Some(173));
        let cands = vec![
            track("remix", "Eastside (Remix)", "benny blanco", 180),
            track("studio", "Eastside", "benny blanco, Halsey, Khalid", 173),
            track("other", "Westside", "Someone Else", 173),
        ];
        let r = ranked(&q, &cands);
        assert_eq!(r.first().map(|t| t.id.as_str()), Some("studio"));
        assert!(r.iter().all(|t| t.id != "other"));
    }

    // Android TrackMatcherTest.matchesAccentedAndDecoratedTitles
    #[test]
    fn matches_accented_and_decorated_titles() {
        let q = TrackQuery {
            title: "Déjà Vu (Official Music Video)".into(),
            artists: vec!["Beyoncé".into(), "JAY-Z".into()],
            album: Some("B'Day".into()),
            duration_secs: Some(240),
            isrc: None,
        };
        let studio = CatalogTrack { album: Some("B'Day".into()), ..track("studio", "Deja Vu (feat. Jay-Z)", "Beyonce", 239) };
        let remix = track("remix", "Deja Vu (Club Remix)", "Beyonce", 310);
        let best = ranked_scored(&q, &[remix, studio]);
        assert_eq!(best.first().map(|(_, t)| t.id.as_str()), Some("studio"));
        assert!(best[0].0 > 0.85, "score {}", best[0].0);
    }

    // Android TrackMatcherTest.prefersIsrcExactMatch
    #[test]
    fn isrc_wins() {
        let q = TrackQuery { title: "Different Title".into(), artists: vec!["Artist".into()], isrc: Some("USUM71703861".into()), ..Default::default() };
        let mut c = track("exact", "Completely Localized Name", "Other", 10);
        c.isrc = Some("usum71703861".into());
        let r = ranked_scored(&q, &[c]);
        assert_eq!(r.len(), 1);
        assert!((r[0].0 - 1.0).abs() < 1e-3);
    }

    // Android TrackMatcherTest.rejectsLiveAndSlowedForStudioQuery
    #[test]
    fn rejects_slowed_for_a_studio_query() {
        let q = query("Blinding Lights", &["The Weeknd"], Some(200));
        let slowed = track("slow", "Blinding Lights (Slowed + Reverb)", "The Weeknd", 245);
        assert!(score(&q, &slowed) < 0.65);
    }

    #[test]
    fn youtube_names_match_catalog_names() {
        // YouTube: no "(with Halsey & Khalid)", a second off; the catalog lists every artist
        let q = query("Eastside", &["benny blanco", "Halsey", "Khalid"], Some(173));
        let c = track("1", "Eastside (with Halsey & Khalid)", "benny blanco, Halsey, Khalid", 174);
        assert!(score(&q, &c) >= MIN_SCORE, "score {}", score(&q, &c));
        // a different song by the same artist doesn't pass
        let other = track("2", "I Can’t Get Enough (benny blanco, Selena Gomez, J Balvin, Tainy)", "benny blanco, Selena Gomez", 158);
        assert!(score(&q, &other) < MIN_SCORE);
        // nor the same title by someone else
        let cover = track("3", "Eastside", "Some Cover Band", 173);
        assert!(score(&q, &cover) < MIN_SCORE);
    }

    #[test]
    fn similarity_helpers() {
        assert_eq!(levenshtein_similarity("abc", "abc"), 1.0);
        assert!((levenshtein_similarity("kitten", "sitting") - (1.0 - 3.0 / 7.0)).abs() < 1e-5);
        assert_eq!(bigram_dice("night", "night"), 1.0);
        assert_eq!(bigram_dice("a", "b"), 0.0);
        assert_eq!(duration_score(None, Some(1)), 0.65);
        assert_eq!(duration_score(Some(200_000), Some(202_000)), 1.0);
        assert_eq!(duration_score(Some(200_000), Some(230_000)), 0.0);
        assert_eq!(extract_artists(&["Coldplay - Topic".into()], "Hymn (feat. Beyoncé)"), vec!["coldplay", "beyonce"]);
    }
}
