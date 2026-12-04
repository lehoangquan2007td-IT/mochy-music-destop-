//! Search logic without UI: pasted links (`YouTubeUrlParser`), the top
//! result pick (`pickTopResult` / `matchScore`), recent searches
//! (`RecentSearches.kt`), history matching and the genre descriptions
//! (`GenreDescriptions.kt`).

use mochy_core::models::{ArtistRef, ShelfItem, Song};
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Links
// ---------------------------------------------------------------------------

/// A YouTube / YouTube Music link pasted into the field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// `watch?v=`, `youtu.be/`, `shorts/` — plays with its radio.
    Video(String),
    /// `music.youtube.com/channel/…`
    Artist(String),
    /// `music.youtube.com/browse/MPRE…` (an album page).
    Album(String),
}

fn id_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// The 11-character video id at the start of `s`, if there is one.
fn video_id(s: &str) -> Option<String> {
    let id: String = s.chars().take(11).collect();
    (id.chars().count() == 11 && id.chars().all(id_char)).then_some(id)
}

/// Text after `marker` in `text`, when `text` has `host` right before it
/// (with or without `https://`, `www.`, `music.`).
fn after<'a>(text: &'a str, host_and_path: &str) -> Option<&'a str> {
    let lower = text.to_ascii_lowercase();
    let at = lower.find(host_and_path)?;
    Some(&text[at + host_and_path.len()..])
}

/// Parse a pasted link (Kotlin `YouTubeUrlParser.parse`). Artist and album
/// links count only on music.youtube.com, as on Android.
pub fn parse_link(text: &str) -> Option<Link> {
    let t = text.trim();
    if t.contains(char::is_whitespace) {
        return None;
    }
    // youtube.com/watch?…v=ID (any host variant), youtu.be/ID, youtube.com/shorts/ID
    if let Some(rest) = after(t, "youtube.com/watch?") {
        let mut from = 0;
        while let Some(i) = rest[from..].find("v=") {
            let at = from + i;
            let starts_param = at == 0 || rest[..at].ends_with('&');
            if starts_param && let Some(id) = video_id(&rest[at + 2..]) {
                return Some(Link::Video(id));
            }
            from = at + 2;
        }
    }
    for prefix in ["youtu.be/", "youtube.com/shorts/"] {
        if let Some(rest) = after(t, prefix)
            && let Some(id) = video_id(rest)
        {
            return Some(Link::Video(id));
        }
    }
    if t.to_ascii_lowercase().contains("music.youtube.com") {
        let take_id = |s: &str| -> String { s.chars().take_while(|c| id_char(*c)).collect() };
        if let Some(rest) = after(t, "music.youtube.com/channel/") {
            let id = take_id(rest);
            if !id.is_empty() {
                return Some(Link::Artist(id));
            }
        }
        if let Some(rest) = after(t, "music.youtube.com/browse/") {
            let id = take_id(rest);
            if id.starts_with("MPRE") {
                return Some(Link::Album(id));
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Words, items, the top result
// ---------------------------------------------------------------------------

/// Lower case without accents, so "Beyoncé" finds "beyonce" and
/// "Sơn Tùng" finds "son tung".
pub fn fold(s: &str) -> String {
    const GROUPS: [(&str, char); 9] = [
        ("àáạảãâầấậẩẫăằắặẳẵäåāą", 'a'),
        ("èéẹẻẽêềếệểễëēęě", 'e'),
        ("ìíịỉĩîïī", 'i'),
        ("òóọỏõôồốộổỗơờớợởỡöøō", 'o'),
        ("ùúụủũưừứựửữûüūů", 'u'),
        ("ỳýỵỷỹÿ", 'y'),
        ("đď", 'd'),
        ("çćč", 'c'),
        ("ñńň", 'n'),
    ];
    s.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .map(|c| if c.is_ascii() { c } else { GROUPS.iter().find(|(g, _)| g.contains(c)).map(|(_, b)| *b).unwrap_or(c) })
        .collect()
}

/// The folded words of `text` (letters and digits; everything else breaks).
pub fn search_words(text: &str) -> Vec<String> {
    fold(text).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

pub fn item_id(item: &ShelfItem) -> &str {
    match item {
        ShelfItem::Song(s) => &s.id,
        ShelfItem::Album(a) => &a.id,
        ShelfItem::Artist(a) => &a.id,
        ShelfItem::Playlist(p) => &p.id,
    }
}

pub fn item_title(item: &ShelfItem) -> &str {
    match item {
        ShelfItem::Song(s) => &s.title,
        ShelfItem::Album(a) => &a.title,
        ShelfItem::Artist(a) => &a.name,
        ShelfItem::Playlist(p) => &p.name,
    }
}

pub fn item_thumb(item: &ShelfItem) -> Option<&str> {
    match item {
        ShelfItem::Song(s) => s.thumbnail_url.as_deref(),
        ShelfItem::Album(a) => a.thumbnail_url.as_deref(),
        ShelfItem::Artist(a) => a.thumbnail_url.as_deref(),
        ShelfItem::Playlist(p) => p.thumbnail_url.as_deref(),
    }
}

/// A search result with its byline (the artists of a song or album, the
/// maker of a playlist; songs carry theirs, the rest come from the row).
#[derive(Debug, Clone)]
pub struct Entry {
    pub item: ShelfItem,
    pub byline: Option<String>,
}

impl Entry {
    pub fn new(item: ShelfItem, byline: Option<String>) -> Self {
        Self { item, byline }
    }

    pub fn id(&self) -> &str {
        item_id(&self.item)
    }

    /// "A, B": a song's artists, else the byline from its row.
    pub fn byline(&self) -> Option<String> {
        if let ShelfItem::Song(s) = &self.item {
            let n: Vec<&str> = s.artists.iter().map(|a| a.name.as_str()).filter(|n| !n.is_empty()).collect();
            if !n.is_empty() {
                return Some(n.join(", "));
            }
        }
        self.byline.clone().filter(|b| !b.trim().is_empty())
    }
}

/// Entries from parallel item / byline lists.
pub fn entries(items: Vec<ShelfItem>, bylines: Vec<Option<String>>) -> Vec<Entry> {
    let mut b = bylines.into_iter();
    items.into_iter().map(|i| Entry::new(i, b.next().flatten())).collect()
}

/// How well an item covers the typed words: all of them beats some, the
/// exact title beats both, and a music video gives way to the song.
fn match_score(entry: &Entry, words: &[String], typed: &str) -> i32 {
    let item = &entry.item;
    let title = search_words(item_title(item));
    let credits: Vec<String> = entry.byline().map(|b| search_words(&b)).unwrap_or_default();
    let found = words.iter().filter(|w| title.contains(w) || credits.contains(w)).count();
    if found == 0 {
        return 0;
    }
    let mut score = (found * 100 / words.len()) as i32;
    if title.join(" ") == typed {
        score += 100;
    } else if found == words.len() {
        score += 40;
    }
    if matches!(item, ShelfItem::Song(s) if s.is_video) {
        score -= 5;
    }
    score.max(1)
}

/// YouTube's own first pick, unless another result matches the typed words
/// clearly better (an artist whose name is exactly the query wins outright;
/// otherwise the best score, ties to the earlier one). Index into `items`.
pub fn pick_top_result(items: &[Entry], query: &str) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    let words = search_words(query);
    if words.is_empty() {
        return Some(0);
    }
    let typed = words.join(" ");
    if let Some(i) = items.iter().position(|e| matches!(&e.item, ShelfItem::Artist(a) if search_words(&a.name).join(" ") == typed)) {
        return Some(i);
    }
    let mut best = None;
    let mut best_score = 0;
    for (i, item) in items.iter().enumerate() {
        let s = match_score(item, &words, &typed);
        if s > best_score {
            best = Some(i);
            best_score = s;
        }
    }
    Some(best.unwrap_or(0))
}

// ---------------------------------------------------------------------------
// History
// ---------------------------------------------------------------------------

/// Past searches containing what's typed (newest first, at most 3).
pub fn history_matches(history: &[String], query: &str) -> Vec<String> {
    let q = fold(query.trim());
    if q.is_empty() {
        return Vec::new();
    }
    history.iter().filter(|h| fold(h).contains(&q)).take(3).cloned().collect()
}

/// Suggestions without the ones already listed from the history, and
/// without repeats (a repeated suggestion gave two rows one id).
pub fn fresh_suggestions(suggestions: &[String], shown_history: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in suggestions {
        if !shown_history.contains(s) && !out.contains(s) {
            out.push(s.clone());
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Recent searches
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecentKind {
    Song,
    Album,
    Artist,
    Playlist,
}

/// Something opened from search, kept so it opens again with one click.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecentSearch {
    pub id: String,
    pub kind: RecentKind,
    pub title: String,
    /// The artist, the album's artist or the playlist's maker.
    #[serde(default)]
    pub byline: Option<String>,
    #[serde(default)]
    pub thumb: Option<String>,
    /// A video (not a song), so it reads "Video".
    #[serde(default)]
    pub video: bool,
}

impl RecentSearch {
    pub fn from_entry(entry: &Entry) -> Self {
        let item = &entry.item;
        let kind = match item {
            ShelfItem::Song(_) => RecentKind::Song,
            ShelfItem::Album(_) => RecentKind::Album,
            ShelfItem::Artist(_) => RecentKind::Artist,
            ShelfItem::Playlist(_) => RecentKind::Playlist,
        };
        // Playlists open by their browse id (`VL…`).
        let id = match item {
            ShelfItem::Playlist(p) => p.browse_id.clone().unwrap_or_else(|| p.id.clone()),
            i => item_id(i).to_owned(),
        };
        Self {
            id,
            kind,
            title: item_title(item).to_owned(),
            byline: entry.byline(),
            thumb: item_thumb(item).map(str::to_owned),
            video: matches!(item, ShelfItem::Song(s) if s.is_video),
        }
    }

    /// The song to play for a song entry (its radio follows).
    pub fn song(&self) -> Song {
        let mut s = Song::remote(self.id.clone(), self.title.clone());
        if let Some(b) = &self.byline {
            s.artists = b.split(", ").map(ArtistRef::new).collect();
        }
        s.thumbnail_url = self.thumb.clone();
        s.is_video = self.video;
        s
    }
}

/// The songs, albums, artists and playlists opened from search, newest
/// first (Spotify's "recent searches"), kept in `recent_searches.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RecentSearches {
    pub items: Vec<RecentSearch>,
}

impl RecentSearches {
    pub const MAX: usize = 30;

    pub fn add(&mut self, entry: RecentSearch) {
        self.items.retain(|r| r.id != entry.id);
        self.items.insert(0, entry);
        self.items.truncate(Self::MAX);
    }

    pub fn remove(&mut self, id: &str) {
        self.items.retain(|r| r.id != id);
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Read the saved list (missing or broken file → empty).
    pub fn load(path: &std::path::Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_string(self).unwrap_or_else(|_| "{}".into()))
    }
}

// ---------------------------------------------------------------------------
// Genre descriptions
// ---------------------------------------------------------------------------

const DESCRIPTIONS: [(&str, &str); 31] = [
    ("chill", "Low-tempo, low-pressure listening — downtempo electronica, soft indie, quiet soul and lo-fi beats. The idea grew out of 90s club chill-out rooms, where DJs kept a second, slower room running beside the dancefloor, and it has been shorthand for unhurried music ever since."),
    ("commute", "Music built for the trip in between: steady tempos, strong hooks and songs that survive traffic noise and a pair of cheap earbuds. Leans on pop, hip-hop and familiar catalogue rather than anything that needs close attention."),
    ("energize", "High-tempo, high-drive tracks for when you need lifting — dance, pop-punk, big-room electronic and up-tempo hip-hop. Chosen for momentum: fast tempos, bright production and choruses that arrive early."),
    ("feel good", "Warm, major-key, unironically happy music, drawn from soul, funk, disco and bright pop across every decade. Less about a genre than about a guarantee — nothing here is going to bring the mood down."),
    ("focus", "Music engineered to stay in the background: ambient, modern classical, instrumental hip-hop and minimal electronica. Largely wordless on purpose, since lyrics compete with reading and writing for the same part of your attention."),
    ("gaming", "Long-session listening for play — electronic, synthwave, metal, phonk and orchestral game scores. Built to hold up over hours without either dropping the intensity or demanding you follow it."),
    ("party", "Dancefloor music: house, hip-hop, Latin, Afrobeats and pop that everyone already knows the words to. Sequenced for a room rather than for headphones — familiar, loud and relentless."),
    ("romance", "Slow songs about wanting someone, from classic soul and quiet storm through to contemporary R&B and singer-songwriter ballads. The lineage runs from 50s doo-wop and Motown straight into modern bedroom pop."),
    ("sad", "Music for sitting with it rather than shaking it off — ballads, breakup songs, slowcore, torch songs and melancholy indie. Minor keys, slow tempos and lyrics that do not resolve."),
    ("sleep", "Quiet, slow and mostly beatless: ambient drones, piano, soft strings and nature-adjacent textures. Descends from Brian Eno's Music for Airports (1978) and the idea that music can be as ignorable as it is interesting."),
    ("workout", "Tempo-driven music for training — typically 120–150 BPM, where most people's running cadence sits. Hip-hop, EDM, hard rock and drill, picked for a steady pulse and a constant push."),
    ("african", "The music of a continent, not a single sound: Afrobeats from Lagos and Accra, amapiano from South Africa, highlife, soukous, and Afrobeat proper — the horn-driven, politically charged style Fela Kuti built in 1970s Nigeria."),
    ("arabic", "From the orchestral tarab of Umm Kulthum and Abdel Halim Hafez to modern Khaleeji pop and Egyptian mahraganat. Built on maqam — a modal system with intervals smaller than the Western semitone, which is why it can sound unplaceable at first."),
    ("blues", "Born in the Mississippi Delta around 1900 out of work songs, field hollers and spirituals. Its twelve-bar form, blue notes and call-and-response are the direct foundation of jazz, R&B, rock and roll and almost everything after."),
    ("bollywood & indian", "Film music as the mainstream: playback singers, huge arrangements and songs written for the screen, alongside classical Hindustani and Carnatic traditions, bhangra, and independent Indian pop."),
    ("country", "American vernacular music out of the rural South, tracing to 1920s string bands and the 1927 Bristol sessions that recorded Jimmie Rodgers and the Carter Family. Narrative lyrics, plain language, and a straight line from honky-tonk to today's stadium country."),
    ("dance & electronic", "Music made from machines for rooms full of people — Chicago house and Detroit techno in the 80s, then rave, trance, garage, dubstep and everything the festival circuit has produced since."),
    ("decades", "The catalogue by era. Each decade collects what actually charted and what outlasted it — useful both as nostalgia and as a way of hearing how quickly the mainstream moves."),
    ("family", "Music for listening together with children in the room: soundtracks, sing-alongs and pop chosen for being genuinely all-ages rather than merely inoffensive."),
    ("folk & acoustic", "Songs carried by voice and unamplified instruments, from traditional ballads through the 60s revival — Dylan, Baez, Nick Drake — to contemporary singer-songwriters. Words first, arrangement second."),
    ("hip hop", "From block parties in the 1970s Bronx, where DJ Kool Herc looped the breaks off funk records, into the dominant popular music on earth. Four elements — MCing, DJing, breaking and graffiti — of which the first two became the record industry."),
    ("indie & alternative", "What sat outside the majors, then became its own mainstream: post-punk, college rock, 90s alternative, and the 2000s indie wave. Defined originally by who released it, and later by a sound."),
    ("j pop", "Japanese popular music as a self-contained ecosystem — idol groups, anime and drama tie-ins, city pop's 80s revival, and a domestic market big enough that it has never needed to sound like anywhere else."),
    ("jazz", "New Orleans, early 1900s: blues and ragtime meeting brass-band instrumentation. Improvisation is the point, and the tradition runs through swing, bebop, modal, free and fusion without ever settling."),
    ("k pop", "South Korean pop built on an intensive training and A&R system, fusing Western pop, hip-hop and R&B with heavy choreography and visual production. A global export industry since roughly 2010."),
    ("latin", "Reggaeton, salsa, bachata, cumbia, regional Mexican and Latin pop — Caribbean, South American and Mexican traditions that now sit permanently in the global charts."),
    ("metal", "Heavier, louder and faster than the blues rock it came from: Black Sabbath in 1970 downtuning into something genuinely menacing, then splintering into thrash, death, black, doom and metalcore."),
    ("pop", "Whatever the mainstream currently is. Defined by intent rather than instruments — written for maximum reach, built on hooks, and constantly absorbing whatever is working in other genres."),
    ("r&b & soul", "Rhythm and blues out of the 1940s, then soul as gospel technique applied to secular songs — Motown, Stax, Philadelphia. Contemporary R&B keeps the vocal tradition over slower, more electronic production."),
    ("reggae", "Jamaica, late 1960s: ska and rocksteady slowed down, the emphasis moved to the offbeat, the bass pushed to the front. Also the birthplace of dub, and through it, of remix culture itself."),
    ("rock", "The electric guitar as the centre of popular music, from 50s rock and roll through the British Invasion, hard rock, punk, and alternative. Broad enough to be almost meaningless and specific enough to be unmistakable."),
];

fn genre_key(title: &str) -> String {
    title.to_lowercase().replace("&amp;", "&").replace('-', " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A few lines about a mood or genre page; `None` when it isn't one we
/// know (the caller shows a generic line instead).
pub fn genre_description(title: &str) -> Option<&'static str> {
    if title.trim().is_empty() {
        return None;
    }
    let key = genre_key(title);
    if let Some((_, d)) = DESCRIPTIONS.iter().find(|(k, _)| *k == key) {
        return Some(d);
    }
    // "Soundtracks & musicals" lives here too, plus prefixes ("Pop hits" → pop).
    if key.starts_with("soundtracks") {
        return Some(
            "Music written to serve something else — film scores, stage musicals and game soundtracks. Composed to picture and to plot, which is why it works differently on its own.",
        );
    }
    DESCRIPTIONS.iter().find(|(k, _)| key.starts_with(k) || k.starts_with(key.as_str())).map(|(_, d)| *d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mochy_core::models::{Album, Artist, Playlist};

    fn e(item: ShelfItem) -> Entry {
        Entry::new(item, None)
    }

    #[test]
    fn links_are_recognised() {
        let v = |id: &str| Some(Link::Video(id.into()));
        assert_eq!(parse_link("https://music.youtube.com/watch?v=Kx7B-XvmFtE&list=RDAMVM"), v("Kx7B-XvmFtE"));
        assert_eq!(parse_link("youtube.com/watch?feature=share&v=7wtfhZwyrcc"), v("7wtfhZwyrcc"));
        assert_eq!(parse_link("https://www.youtube.com/watch?v=7wtfhZwyrcc"), v("7wtfhZwyrcc"));
        assert_eq!(parse_link("  https://youtu.be/7wtfhZwyrcc?si=abc  "), v("7wtfhZwyrcc"));
        assert_eq!(parse_link("https://youtube.com/shorts/abcdefghijk"), v("abcdefghijk"));
        assert_eq!(parse_link("https://music.youtube.com/channel/UC0aXrjVxG5pZr99v77wZdPQ?si=x"), Some(Link::Artist("UC0aXrjVxG5pZr99v77wZdPQ".into())));
        assert_eq!(parse_link("https://music.youtube.com/browse/MPREb_q16Gzaa1WK8"), Some(Link::Album("MPREb_q16Gzaa1WK8".into())));
        // Channel links only count on YouTube Music; plain words never do.
        assert_eq!(parse_link("https://www.youtube.com/channel/UC0aXrjVxG5pZr99v77wZdPQ"), None);
        assert_eq!(parse_link("son tung mtp"), None);
        assert_eq!(parse_link("https://youtu.be/short"), None);
        assert_eq!(parse_link("https://youtube.com/watch?vv=7wtfhZwyrcc"), None);
    }

    fn song(id: &str, title: &str, artist: &str, video: bool) -> Entry {
        e(ShelfItem::Song(Song { artists: vec![ArtistRef::new(artist)], is_video: video, ..Song::remote(id, title) }))
    }

    #[test]
    fn top_result_prefers_better_matches() {
        let artist = e(ShelfItem::Artist(Artist { id: "UC1".into(), name: "Sơn Tùng M-TP".into(), ..Default::default() }));
        let items = vec![song("v1", "Muộn Rồi Mà Sao Còn", "Sơn Tùng M-TP", true), song("s1", "Lạc Trôi", "Sơn Tùng M-TP", false), artist];
        // The artist's exact name wins outright, accents or not.
        assert_eq!(pick_top_result(&items, "son tung m-tp"), Some(2));
        // The exact title beats a partial match; the song beats its video.
        assert_eq!(pick_top_result(&items, "lạc trôi"), Some(1));
        let twins = vec![song("v", "Believer", "Imagine Dragons", true), song("s", "Believer", "Imagine Dragons", false)];
        assert_eq!(pick_top_result(&twins, "believer"), Some(1));
        // Nothing matches: YouTube's first.
        assert_eq!(pick_top_result(&items, "zzz"), Some(0));
        assert_eq!(pick_top_result(&[], "x"), None);
        // Credits count: album by the typed artist.
        let album = Entry::new(ShelfItem::Album(Album { id: "MPRE1".into(), title: "Evolve".into(), ..Default::default() }), Some("Imagine Dragons".into()));
        let pl = e(ShelfItem::Playlist(Playlist { id: "PL1".into(), name: "Gym".into(), ..Default::default() }));
        assert_eq!(pick_top_result(&[pl, album], "evolve imagine dragons"), Some(1));
    }

    #[test]
    fn words_fold_accents_and_punctuation() {
        assert_eq!(search_words("Beyoncé — Halo (Live)"), ["beyonce", "halo", "live"]);
        assert_eq!(search_words("Sơn Tùng M-TP"), ["son", "tung", "m", "tp"]);
        assert_eq!(fold("ĐÔNG"), "dong");
    }

    #[test]
    fn history_filtering() {
        let h: Vec<String> = ["sơn tùng", "son tung lac troi", "believer", "Sơn Tùng MTP", "son"].iter().map(|s| s.to_string()).collect();
        assert_eq!(history_matches(&h, "son tung"), ["sơn tùng", "son tung lac troi", "Sơn Tùng MTP"]);
        assert!(history_matches(&h, "  ").is_empty());
        let sugg: Vec<String> = ["sơn tùng", "son tung mtp", "son tung mtp", "son tung live"].iter().map(|s| s.to_string()).collect();
        assert_eq!(fresh_suggestions(&sugg, &["sơn tùng".to_string()]), ["son tung mtp", "son tung live"]);
    }

    #[test]
    fn recent_searches_newest_first_unique_capped() {
        let mut r = RecentSearches::default();
        for i in 0..35 {
            r.add(RecentSearch::from_entry(&song(&format!("s{i}"), "T", "A", false)));
        }
        assert_eq!(r.items.len(), RecentSearches::MAX);
        assert_eq!(r.items[0].id, "s34");
        r.add(RecentSearch::from_entry(&song("s20", "T", "A", false)));
        assert_eq!(r.items[0].id, "s20");
        assert_eq!(r.items.iter().filter(|i| i.id == "s20").count(), 1);
        r.remove("s20");
        assert!(r.items.iter().all(|i| i.id != "s20"));

        let pl = Entry::new(ShelfItem::Playlist(Playlist { id: "PLx".into(), browse_id: Some("VLPLx".into()), name: "Mix".into(), ..Default::default() }), Some("Me".into()));
        let r2 = RecentSearch::from_entry(&pl);
        assert_eq!((r2.id.as_str(), r2.kind, r2.byline.as_deref()), ("VLPLx", RecentKind::Playlist, Some("Me")));
        let v = RecentSearch::from_entry(&song("v9", "Clip", "X, Y", true));
        let s = v.song();
        assert!(s.is_video && s.video_id.as_deref() == Some("v9") && s.artists.len() == 2);

        let dir = std::env::temp_dir().join(format!("mochy_recent_{}", std::process::id()));
        let path = dir.join("recent_searches.json");
        r.save(&path).unwrap();
        assert_eq!(RecentSearches::load(&path), r);
        std::fs::write(&path, "not json").unwrap();
        assert!(RecentSearches::load(&path).items.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn genre_descriptions_match_titles() {
        assert!(genre_description("Chill").unwrap().starts_with("Low-tempo"));
        assert!(genre_description("Dance &amp; Electronic").unwrap().starts_with("Music made from machines"));
        assert!(genre_description("K-Pop").unwrap().starts_with("South Korean"));
        assert!(genre_description("Soundtracks & musicals").unwrap().starts_with("Music written"));
        assert!(genre_description("Pop hits").unwrap().starts_with("Whatever"));
        assert_eq!(genre_description("Nhạc Việt"), None);
        assert_eq!(genre_description(" "), None);
    }
}
