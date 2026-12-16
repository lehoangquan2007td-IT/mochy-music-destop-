//! "For you" on the YouTube audio tab, built from what the user listens to
//! there — the way youtube.com itself would: someone who falls asleep to
//! Chinese audio stories gets more Chinese audio stories.
//!
//! * **For you**: youtube.com's own "up next" column of the last few videos
//!   heard (and the most heard), merged and scored — a video recommended
//!   next to several of them, or from a channel the user keeps coming back
//!   to, ranks higher. Anything already heard is left out.
//! * **Discover** (top of the page): the channels heard most, and what
//!   they put out lately — all of them mixed, or one picked.
//! * **Because you searched “…”**: long videos for the last search typed.
//! * **Series you might like**: playlists youtube.com puts next to them.
//!
//! With no history yet the tab shows starter rows instead (a few topics).
//!
//! Below all that, always: a block of **Chinese audio story** rows
//! (popular, complete series, xianxia, historical romance, rebirth…), the
//! kinds closest to what the user already heard first.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use mochy_core::models::Song;
use mochy_innertube::YtmClient;
use mochy_innertube::youtube_web::{WebChannel, WebPage, WebPlaylist, WebSearchKind, WebVideo};

use super::{parse_song_id, tag_video};

/// Clips this short aren't "something to listen to" (shorts, trailers).
pub const MIN_LISTEN_SECS: f64 = 4.0 * 60.0;
const SEEDS_RECENT: usize = 4;
const SEEDS_TOP: usize = 2;
const MAX_PER_CHANNEL: usize = 4;
/// A channel with its own "New from" row shows less in "For you".
const MAX_PER_OWN_ROW_CHANNEL: usize = 2;
const FOR_YOU_LEN: usize = 30;
/// Channels in "Discover".
const DISCOVER_CHANNELS: usize = 8;
/// Videos kept per Discover channel / in the mixed row.
const DISCOVER_PER_CHANNEL: usize = 15;
const DISCOVER_MIX_LEN: usize = 30;

/// A channel the user listens to, with its newest unheard videos.
#[derive(Debug, Clone)]
pub struct DiscoverChannel {
    pub channel: WebChannel,
    pub videos: Vec<WebVideo>,
    pub songs: Arc<Vec<Song>>,
}

/// Round-robin over the channels (most heard first), newest first in each.
pub fn interleave(channels: &[DiscoverChannel], max: usize) -> Vec<WebVideo> {
    let mut out = Vec::new();
    let longest = channels.iter().map(|c| c.videos.len()).max().unwrap_or(0);
    for i in 0..longest {
        for c in channels {
            if let Some(v) = c.videos.get(i) {
                out.push(v.clone());
                if out.len() >= max {
                    return out;
                }
            }
        }
    }
    out
}

/// One row of video cards.
#[derive(Debug, Clone)]
pub struct Shelf {
    pub key: String,
    pub title: String,
    pub subtitle: String,
    /// The channel a "New from" row opens.
    pub channel_id: Option<String>,
    pub videos: Vec<WebVideo>,
    /// `videos` as tagged songs, same order.
    pub songs: Arc<Vec<Song>>,
}

impl Shelf {
    fn new(key: impl Into<String>, title: impl Into<String>, subtitle: impl Into<String>, videos: Vec<WebVideo>) -> Self {
        let songs = Arc::new(videos.iter().map(tag_video).collect());
        Self { key: key.into(), title: title.into(), subtitle: subtitle.into(), channel_id: None, videos, songs }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Recs {
    /// The Chinese audio story block (bottom of the page).
    pub chinese: Vec<ExtraRow>,
    /// Channels heard most (most first) with their new videos.
    pub discover: Vec<DiscoverChannel>,
    /// `discover` mixed into one row.
    pub discover_mix: Option<Shelf>,
    pub shelves: Vec<Shelf>,
    /// Playlists to suggest (series).
    pub series: Vec<WebPlaylist>,
    /// Built from history (false: starter rows).
    pub personal: bool,
}

/// One row of a topic block: videos or series (playlists).
#[derive(Debug, Clone)]
pub struct ExtraRow {
    pub key: String,
    pub title: String,
    pub videos: Option<Shelf>,
    pub series: Vec<WebPlaylist>,
}

/// What to search for one row of the Chinese story block.
#[derive(Debug, Clone, Default)]
pub struct ExtraSpec {
    pub title: String,
    pub query: String,
    /// Playlists (whole series) instead of long videos.
    pub series: bool,
    /// Words in heard titles that pull this row up.
    pub keywords: Vec<String>,
}

const EXTRA_VIDEOS: usize = 20;
const EXTRA_SERIES: usize = 15;

/// Rows whose keywords show up most in the heard titles first (stable).
pub fn rank_rows(specs: &[ExtraSpec], heard_titles: &[String]) -> Vec<ExtraSpec> {
    let titles: Vec<String> = heard_titles.iter().map(|t| t.to_lowercase()).collect();
    let mut scored: Vec<(usize, usize, ExtraSpec)> = specs
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let hits = titles.iter().filter(|t| s.keywords.iter().any(|k| t.contains(&k.to_lowercase()))).count();
            (hits, i, s.clone())
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, s)| s).collect()
}

/// Fetch the rows of a topic block (in parallel), in `specs` order.
async fn extra_rows(client: Arc<YtmClient>, specs: Vec<ExtraSpec>, heard: HashSet<String>) -> Vec<ExtraRow> {
    let mut set = tokio::task::JoinSet::new();
    for (i, spec) in specs.iter().enumerate() {
        let (c, q, series) = (client.clone(), spec.query.clone(), spec.series);
        let kind = if series { WebSearchKind::Playlists } else { WebSearchKind::Long };
        set.spawn(async move { (i, c.web_search(&q, kind).await) });
    }
    let mut rows: Vec<(usize, ExtraRow)> = Vec::new();
    while let Some(r) = set.join_next().await {
        let Ok((i, res)) = r else { continue };
        let page = match res {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(query = %specs[i].query, "listen extra row: {e}");
                continue;
            }
        };
        let spec = &specs[i];
        let key = format!("extra:{}", spec.query);
        let row = if spec.series {
            ExtraRow { key, title: spec.title.clone(), videos: None, series: page.playlists.into_iter().take(EXTRA_SERIES).collect() }
        } else {
            let videos: Vec<WebVideo> = page.videos.into_iter().filter(|v| listenable(v, &heard)).take(EXTRA_VIDEOS).collect();
            ExtraRow { key: key.clone(), title: spec.title.clone(), videos: Some(Shelf::new(key, spec.title.clone(), String::new(), videos)), series: Vec::new() }
        };
        rows.push((i, row));
    }
    rows.sort_by_key(|(i, _)| *i);
    rows.into_iter().map(|(_, r)| r).collect()
}

/// What the recommendations grow from (read on the DB thread).
#[derive(Debug, Clone, Default)]
pub struct Input {
    /// Tab songs heard, most recent first.
    pub recent: Vec<Song>,
    /// Tab songs heard, most played first.
    pub top: Vec<Song>,
    /// Every video already heard (saved positions included).
    pub heard: HashSet<String>,
    /// Last search typed in the tab.
    pub last_search: Option<String>,
    /// Starter topics `(title, query)` for a user with no history.
    pub starters: Vec<(String, String)>,
    /// The Chinese audio story block.
    pub chinese: Vec<ExtraSpec>,
    /// Localised titles: for you / its subtitle / "New from {}" / "Because you searched “{}”".
    pub labels: Labels,
}

#[derive(Debug, Clone, Default)]
pub struct Labels {
    pub for_you: String,
    pub for_you_sub: String,
    /// `{}` = channel name.
    /// `{}` = the query.
    pub searched: String,
}

fn video_id(song: &Song) -> Option<String> {
    parse_song_id(&song.id).map(str::to_string).or_else(|| song.video_id.clone())
}

fn channel_of(song: &Song) -> Option<String> {
    song.artists.first().and_then(|a| a.id.as_deref()).map(|c| c.strip_prefix(super::CHANNEL_PREFIX).unwrap_or(c).to_string())
}

/// Seeds: the last few heard, then the most heard (no repeats).
pub fn seeds(input: &Input) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in input.recent.iter().take(SEEDS_RECENT).chain(input.top.iter().take(SEEDS_TOP)) {
        if let Some(v) = video_id(s)
            && !out.contains(&v)
        {
            out.push(v);
        }
    }
    out
}

/// How often each channel shows up in the history (recent counts double).
pub fn channel_weights(input: &Input) -> HashMap<String, f32> {
    let mut w: HashMap<String, f32> = HashMap::new();
    for (i, s) in input.recent.iter().enumerate() {
        if let Some(c) = channel_of(s) {
            *w.entry(c).or_default() += if i < 10 { 2.0 } else { 1.0 };
        }
    }
    for s in &input.top {
        if let Some(c) = channel_of(s) {
            *w.entry(c).or_default() += 1.0;
        }
    }
    w
}

fn listenable(v: &WebVideo, heard: &HashSet<String>) -> bool {
    v.song.duration_secs.unwrap_or(0.0) >= MIN_LISTEN_SECS && !heard.contains(&v.song.id) && !heard.contains(&format!("{}{}", super::PREFIX, v.song.id))
}

/// Merge the related columns of the seeds: earlier seeds and higher places
/// weigh more, a video next to several seeds adds up, liked channels get a
/// bonus; at most [`MAX_PER_CHANNEL`] per channel (fewer for the channels
/// in `own_rows`, which get a row of their own).
pub fn merge_related(pages: &[(usize, WebPage)], heard: &HashSet<String>, channels: &HashMap<String, f32>, own_rows: &HashSet<String>) -> Vec<WebVideo> {
    let mut score: HashMap<String, (f32, usize, WebVideo)> = HashMap::new();
    let mut order = 0usize;
    for (seed_rank, page) in pages {
        let w = 0.85f32.powi(*seed_rank as i32);
        for (rank, v) in page.videos.iter().enumerate() {
            if !listenable(v, heard) {
                continue;
            }
            let add = w / (1.0 + rank as f32 * 0.15);
            let e = score.entry(v.song.id.clone()).or_insert_with(|| {
                order += 1;
                (0.0, order, v.clone())
            });
            e.0 += add;
        }
    }
    let mut list: Vec<(f32, usize, WebVideo)> = score
        .into_values()
        .map(|(s, o, v)| {
            let bonus = v.channel_id.as_ref().and_then(|c| channels.get(c)).map_or(0.0, |w| 0.15 * w.min(4.0));
            (s + bonus, o, v)
        })
        .collect();
    list.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut per_channel: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    for (_, _, v) in list {
        let key = v.channel_id.clone().unwrap_or_else(|| v.channel.clone());
        let cap = if own_rows.contains(&key) { MAX_PER_OWN_ROW_CHANNEL } else { MAX_PER_CHANNEL };
        let n = per_channel.entry(key).or_default();
        if *n >= cap {
            continue;
        }
        *n += 1;
        out.push(v);
        if out.len() >= FOR_YOU_LEN {
            break;
        }
    }
    out
}

/// Build the tab's rows (network; requests in parallel): the personal
/// (or starter) rows, then the Chinese story block under them, without
/// repeating a video already shown higher up.
pub async fn build(client: Arc<YtmClient>, input: Input) -> Result<Recs, String> {
    let mut heard = input.heard.clone();
    let mut titles = Vec::new();
    for s in input.recent.iter().chain(&input.top) {
        if let Some(v) = video_id(s) {
            heard.insert(v);
        }
        titles.push(s.title.clone());
    }
    let specs = rank_rows(&input.chinese, &titles);
    let extra = tokio::spawn(extra_rows(client.clone(), specs, heard));
    let main = build_main(client, input).await;
    let rows = extra.await.unwrap_or_default();
    let mut recs = match main {
        Ok(r) => r,
        Err(e) if rows.is_empty() => return Err(e),
        Err(e) => {
            tracing::warn!("listen recs: {e}");
            Recs::default()
        }
    };
    let mut shown: HashSet<String> = recs.shelves.iter().chain(recs.discover_mix.as_ref()).flat_map(|s| s.videos.iter().map(|v| v.song.id.clone())).collect();
    let mut seen_series: HashSet<String> = recs.series.iter().map(|p| p.id.clone()).collect();
    for mut row in rows {
        if let Some(shelf) = row.videos.take() {
            let videos: Vec<WebVideo> = shelf.videos.into_iter().filter(|v| shown.insert(v.song.id.clone())).collect();
            if videos.is_empty() {
                continue;
            }
            row.videos = Some(Shelf::new(shelf.key, shelf.title, shelf.subtitle, videos));
        }
        row.series.retain(|p| seen_series.insert(p.id.clone()));
        if row.videos.is_none() && row.series.is_empty() {
            continue;
        }
        recs.chinese.push(row);
    }
    Ok(recs)
}

async fn build_main(client: Arc<YtmClient>, input: Input) -> Result<Recs, String> {
    let seeds = seeds(&input);
    if seeds.is_empty() {
        return starters(client, &input).await;
    }
    let channels = channel_weights(&input);
    let mut heard = input.heard.clone();
    for s in input.recent.iter().chain(&input.top) {
        if let Some(v) = video_id(s) {
            heard.insert(v);
        }
    }

    // related columns of the seeds + newest uploads of the top channels
    let mut top_channels: Vec<(&String, &f32)> = channels.iter().collect();
    top_channels.sort_by(|a, b| b.1.total_cmp(a.1).then(a.0.cmp(b.0)));
    let top_channels: Vec<String> = top_channels.into_iter().take(DISCOVER_CHANNELS).map(|(c, _)| c.clone()).collect();

    let mut related = tokio::task::JoinSet::new();
    for (i, vid) in seeds.iter().enumerate() {
        let (c, vid) = (client.clone(), vid.clone());
        related.spawn(async move { (i, c.web_related(&vid).await) });
    }
    let mut uploads = tokio::task::JoinSet::new();
    for (i, cid) in top_channels.iter().enumerate() {
        let (c, cid) = (client.clone(), cid.clone());
        uploads.spawn(async move { (i, c.web_channel(&cid).await) });
    }
    let searched = input.last_search.clone().map(|q| {
        let c = client.clone();
        tokio::spawn(async move { (q.clone(), c.web_search(&q, WebSearchKind::Long).await) })
    });

    let mut pages: Vec<(usize, WebPage)> = Vec::new();
    let mut last_err = None;
    while let Some(r) = related.join_next().await {
        match r {
            Ok((i, Ok(p))) => pages.push((i, p)),
            Ok((_, Err(e))) => last_err = Some(e.to_string()),
            Err(e) => last_err = Some(e.to_string()),
        }
    }
    pages.sort_by_key(|(i, _)| *i);

    let mut recs = Recs { personal: true, ..Default::default() };

    // Discover: the top channels' newest unheard videos
    let mut found: Vec<(usize, DiscoverChannel)> = Vec::new();
    while let Some(r) = uploads.join_next().await {
        let Ok((i, Ok(ch))) = r else { continue };
        let videos: Vec<WebVideo> = ch.page.videos.into_iter().filter(|v| listenable(v, &heard)).take(DISCOVER_PER_CHANNEL).collect();
        if videos.is_empty() {
            continue;
        }
        let songs = Arc::new(videos.iter().map(tag_video).collect());
        found.push((i, DiscoverChannel { channel: ch.channel, videos, songs }));
    }
    found.sort_by_key(|(i, _)| *i);
    recs.discover = found.into_iter().map(|(_, c)| c).collect();
    let mix = interleave(&recs.discover, DISCOVER_MIX_LEN);
    let mut shown: HashSet<String> = mix.iter().map(|v| v.song.id.clone()).collect();
    if !mix.is_empty() {
        recs.discover_mix = Some(Shelf::new("discover", String::new(), String::new(), mix));
    }

    // For you: up next of the seeds, minus what Discover already shows
    let own_rows: HashSet<String> = recs.discover.iter().map(|c| c.channel.id.clone()).collect();
    let for_you: Vec<WebVideo> =
        merge_related(&pages, &heard, &channels, &own_rows).into_iter().filter(|v| !shown.contains(&v.song.id)).collect();
    shown.extend(for_you.iter().map(|v| v.song.id.clone()));
    if !for_you.is_empty() {
        recs.shelves.push(Shelf::new("for_you", input.labels.for_you.clone(), input.labels.for_you_sub.clone(), for_you));
    }
    // series next to the seeds
    for (_, p) in &pages {
        for pl in &p.playlists {
            if !recs.series.iter().any(|x| x.id == pl.id) {
                recs.series.push(pl.clone());
            }
        }
    }

    if let Some(h) = searched
        && let Ok((q, Ok(page))) = h.await
    {
        let videos: Vec<WebVideo> = page.videos.into_iter().filter(|v| listenable(v, &heard) && !shown.contains(&v.song.id)).take(20).collect();
        if !videos.is_empty() {
            recs.shelves.push(Shelf::new(format!("search:{q}"), input.labels.searched.replace("{}", &q), String::new(), videos));
        }
        for pl in page.playlists {
            if !recs.series.iter().any(|x| x.id == pl.id) {
                recs.series.push(pl);
            }
        }
    }

    if recs.shelves.is_empty() && recs.discover.is_empty() {
        // the history's videos are gone / nothing came back: starter rows
        if let Some(e) = last_err {
            tracing::warn!("listen recs: {e}");
        }
        return starters(client, &input).await;
    }
    Ok(recs)
}

/// No history: one row per starter topic (long videos) + a few series.
async fn starters(client: Arc<YtmClient>, input: &Input) -> Result<Recs, String> {
    let mut set = tokio::task::JoinSet::new();
    for (i, (_, q)) in input.starters.iter().enumerate() {
        let (c, q) = (client.clone(), q.clone());
        set.spawn(async move { (i, c.web_search(&q, WebSearchKind::Long).await) });
    }
    let series_q = input.starters.first().map(|(_, q)| q.clone());
    let series = series_q.map(|q| {
        let c = client.clone();
        tokio::spawn(async move { c.web_search(&q, WebSearchKind::Playlists).await })
    });
    let mut rows: Vec<(usize, Shelf)> = Vec::new();
    let mut last_err = None;
    while let Some(r) = set.join_next().await {
        match r {
            Ok((i, Ok(page))) => {
                let videos: Vec<WebVideo> = page.videos.into_iter().filter(|v| listenable(v, &input.heard)).take(20).collect();
                if !videos.is_empty() {
                    let (title, q) = &input.starters[i];
                    rows.push((i, Shelf::new(format!("starter:{q}"), title.clone(), String::new(), videos)));
                }
            }
            Ok((_, Err(e))) => last_err = Some(e.to_string()),
            Err(e) => last_err = Some(e.to_string()),
        }
    }
    rows.sort_by_key(|(i, _)| *i);
    let mut recs = Recs { shelves: rows.into_iter().map(|(_, s)| s).collect(), ..Default::default() };
    if let Some(h) = series
        && let Ok(Ok(page)) = h.await
    {
        recs.series = page.playlists;
    }
    if recs.shelves.is_empty()
        && let Some(e) = last_err
    {
        return Err(e);
    }
    Ok(recs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mochy_core::models::ArtistRef;

    fn wv(id: &str, ch: &str, dur: f64) -> WebVideo {
        WebVideo {
            song: Song { id: id.into(), video_id: Some(id.into()), duration_secs: Some(dur), ..Default::default() },
            channel: ch.into(),
            channel_id: Some(format!("UC{ch}")),
            ..Default::default()
        }
    }

    fn heard_song(id: &str, ch: &str) -> Song {
        Song {
            id: format!("ytl:{id}"),
            video_id: Some(id.into()),
            artists: vec![ArtistRef { id: Some(format!("ytc:UC{ch}")), name: ch.into() }],
            ..Default::default()
        }
    }

    #[test]
    fn seeds_recent_then_top_without_repeats() {
        let input = Input {
            recent: vec![heard_song("a", "x"), heard_song("b", "x")],
            top: vec![heard_song("b", "x"), heard_song("c", "y"), heard_song("d", "y")],
            ..Default::default()
        };
        assert_eq!(seeds(&input), ["a", "b", "c"]);
        let w = channel_weights(&input);
        assert_eq!(w.get("UCx"), Some(&5.0));
        assert_eq!(w.get("UCy"), Some(&2.0));
    }

    #[test]
    fn merge_scores_and_filters() {
        let p1 = WebPage { videos: vec![wv("v1", "a", 3000.0), wv("v2", "b", 3000.0), wv("short", "a", 60.0), wv("old", "a", 3000.0)], ..Default::default() };
        let p2 = WebPage { videos: vec![wv("v2", "b", 3000.0), wv("v3", "c", 3000.0)], ..Default::default() };
        let heard: HashSet<String> = ["ytl:old".to_string()].into();
        let out = merge_related(&[(0, p1), (1, p2)], &heard, &HashMap::new(), &HashSet::new());
        let ids: Vec<&str> = out.iter().map(|v| v.song.id.as_str()).collect();
        assert_eq!(ids[0], "v2", "next to both seeds");
        assert!(!ids.contains(&"short") && !ids.contains(&"old"));
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn rows_follow_what_was_heard() {
        let spec = |t: &str, k: &[&str]| ExtraSpec { title: t.into(), keywords: k.iter().map(|s| s.to_string()).collect(), ..Default::default() };
        let specs = [spec("popular", &[]), spec("xianxia", &["tiên hiệp"]), spec("rebirth", &["trọng sinh", "trùng sinh"])];
        let heard = ["[Truyện Audio] Trùng Sinh Tôi Mặc Kệ…".to_string(), "Trọng Sinh Vạch Mặt…".to_string(), "Vạn Cổ Tà Đế - Tiên Hiệp".to_string()];
        let order: Vec<String> = rank_rows(&specs, &heard).into_iter().map(|s| s.title).collect();
        assert_eq!(order, ["rebirth", "xianxia", "popular"]);
        let order: Vec<String> = rank_rows(&specs, &[]).into_iter().map(|s| s.title).collect();
        assert_eq!(order, ["popular", "xianxia", "rebirth"], "no history: as listed");
    }

    #[test]
    fn interleave_round_robin() {
        let ch = |id: &str, n: usize| DiscoverChannel {
            channel: WebChannel { id: id.into(), ..Default::default() },
            videos: (0..n).map(|i| wv(&format!("{id}{i}"), id, 3000.0)).collect(),
            songs: Arc::new(Vec::new()),
        };
        let mix = interleave(&[ch("a", 3), ch("b", 1), ch("c", 2)], 10);
        let ids: Vec<&str> = mix.iter().map(|v| v.song.id.as_str()).collect();
        assert_eq!(ids, ["a0", "b0", "c0", "a1", "c1", "a2"]);
        assert_eq!(interleave(&[ch("a", 3), ch("b", 3)], 4).len(), 4);
    }

    #[test]
    fn merge_caps_each_channel() {
        let page = WebPage { videos: (0..10).map(|i| wv(&format!("v{i}"), "same", 3000.0)).collect(), ..Default::default() };
        assert_eq!(merge_related(&[(0, page.clone())], &HashSet::new(), &HashMap::new(), &HashSet::new()).len(), MAX_PER_CHANNEL);
        let own: HashSet<String> = ["UCsame".to_string()].into();
        assert_eq!(merge_related(&[(0, page)], &HashSet::new(), &HashMap::new(), &own).len(), MAX_PER_OWN_ROW_CHANNEL);
    }

    /// `cargo test -p mochy-app live_listen_recs -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "network"]
    async fn live_listen_recs() {
        let c = Arc::new(YtmClient::new().await.expect("client"));
        c.set_locale("vi", "VN");
        // someone who fell asleep to two Chinese audio stories
        let page = c.web_search("truyện audio trung quốc", WebSearchKind::Long).await.expect("search");
        let recent: Vec<Song> = page.videos.iter().take(2).map(tag_video).collect();
        for s in &recent {
            println!("heard: {} — {}", s.title, s.artist_name());
        }
        let input = Input {
            recent: recent.clone(),
            top: recent,
            last_search: Some("truyện tiên hiệp".into()),
            chinese: crate::listen::CHINESE_ROWS
                .iter()
                .map(|r| ExtraSpec { title: r.label.into(), query: r.query_vi.into(), series: r.series, keywords: r.keywords.iter().map(|k| k.to_string()).collect() })
                .collect(),
            labels: Labels { for_you: "For you".into(), searched: "Because you searched “{}”".into(), ..Default::default() },
            ..Default::default()
        };
        let recs = build(c, input).await.expect("recs");
        assert!(recs.personal);
        for d in &recs.discover {
            println!("discover: {} ({:?}) {} videos, avatar={}", d.channel.title, d.channel.subscribers, d.videos.len(), d.channel.thumbnail.is_some());
        }
        if let Some(m) = &recs.discover_mix {
            println!("== discover mix ({})", m.videos.len());
            for v in m.videos.iter().take(6) {
                println!("   {} | {}", v.song.title, v.channel);
            }
        }
        for sh in &recs.shelves {
            println!("== {} ({})", sh.title, sh.videos.len());
            for v in sh.videos.iter().take(5) {
                println!("   {} | {} | {:.0} min", v.song.title, v.channel, v.song.duration_secs.unwrap_or(0.0) / 60.0);
            }
        }
        for r in &recs.chinese {
            println!("== [cn] {} ({} videos, {} series)", r.title, r.videos.as_ref().map_or(0, |s| s.videos.len()), r.series.len());
            if let Some(v) = r.videos.as_ref().and_then(|s| s.videos.first()) {
                println!("   {} | {}", v.song.title, v.channel);
            }
            if let Some(p) = r.series.first() {
                println!("   {} | {:?}", p.title, p.count);
            }
        }
        println!("== series: {}", recs.series.len());
        for p in recs.series.iter().take(4) {
            println!("   {} | {:?}", p.title, p.channel);
        }
        assert!(!recs.shelves.is_empty());
    }
}
