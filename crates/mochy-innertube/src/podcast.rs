//! Podcasts on YouTube Music: shows (`MPSP…` browse pages) and episodes
//! (`MUSIC_VIDEO_TYPE_PODCAST_EPISODE` videos).
//!
//! YTM's own podcast landing page (`FEmusic_podcasts`) is not served to
//! anonymous clients, so discovery goes through the search filters for
//! podcasts / episodes; a show page lists its episodes with continuation.
//! Episodes are returned as playable [`Song`]s (the show as the "artist").

use mochy_core::models::{ArtistRef, Song};
use serde_json::{Value, json};

use crate::{YtmClient, YtmResult, parse};

/// Search filter: podcast shows.
pub const FILTER_PODCASTS: &str = "EgWKAQJQAWoMEA4QChADEAQQCRAF";
/// Search filter: podcast episodes.
pub const FILTER_EPISODES: &str = "EgWKAQJIAWoMEA4QChADEAQQCRAF";

/// A podcast show card.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PodcastShow {
    /// Browse id of the show page (`MPSP…`).
    pub id: String,
    pub title: String,
    /// Channel / host name.
    pub author: String,
    pub author_id: Option<String>,
    pub thumbnail: Option<String>,
}

/// One episode: a playable song plus the podcast-specific lines.
#[derive(Debug, Clone, Default)]
pub struct Episode {
    pub song: Song,
    /// Show page of the episode, when known (`MPSP…`).
    pub show_id: Option<String>,
    pub show_title: Option<String>,
    /// Publish date as YTM prints it ("28 thg 11", "5 days ago").
    pub date: String,
    /// Duration as YTM prints it ("30 min"); `song.duration_secs` when parseable.
    pub duration_text: String,
    pub description: String,
}

/// A show page.
#[derive(Debug, Clone, Default)]
pub struct ShowPage {
    pub show: PodcastShow,
    pub description: String,
    pub episodes: Vec<Episode>,
    pub continuation: Option<String>,
}

/// A page of episodes (search / show continuation).
#[derive(Debug, Clone, Default)]
pub struct EpisodePage {
    pub episodes: Vec<Episode>,
    pub continuation: Option<String>,
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

fn arr(v: &Value) -> &[Value] {
    v.as_array().map(|a| a.as_slice()).unwrap_or(&[])
}

fn runs(v: &Value) -> &[Value] {
    arr(&v["runs"])
}

fn text_of(v: &Value) -> String {
    parse::nav_text(v).trim().to_string()
}

fn is_sep(t: &str) -> bool {
    matches!(t.trim(), "•" | "·" | "")
}

fn run_browse(run: &Value) -> Option<&str> {
    run["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str()
}

fn thumb(r: &Value) -> Option<String> {
    parse::thumbnail_url(&r["thumbnail"]["musicThumbnailRenderer"]["thumbnail"])
}

/// "1 giờ 5 phút", "30 phút", "1 hr 5 min", "45 min", "1:02:30" → seconds.
pub fn parse_episode_duration(text: &str) -> Option<f64> {
    if let Some(d) = parse::parse_duration(text) {
        return Some(d);
    }
    let lower = text.to_lowercase();
    let tokens: Vec<&str> = lower.split(|c: char| c.is_whitespace() || c == ',').filter(|s| !s.is_empty()).collect();
    let mut total = 0.0;
    let mut found = false;
    for (i, tok) in tokens.iter().enumerate() {
        // "30min" / "1h" glued forms, or a number followed by its unit.
        let digits: String = tok.chars().take_while(|c| c.is_ascii_digit()).collect();
        let Ok(n) = digits.parse::<f64>() else { continue };
        let rest = &tok[digits.len()..];
        let unit = if rest.is_empty() { tokens.get(i + 1).copied().unwrap_or("") } else { rest };
        let mult = if unit.starts_with('h') || unit.starts_with("giờ") || unit.starts_with("tiếng") {
            3600.0
        } else if unit.starts_with("min") || unit.starts_with("phút") || unit == "m" {
            60.0
        } else if unit.starts_with("sec") || unit.starts_with("giây") || unit == "s" {
            1.0
        } else {
            continue;
        };
        total += n * mult;
        found = true;
    }
    (found && total > 0.0).then_some(total)
}

/// A podcast show row of a search result (`musicResponsiveListItemRenderer`).
pub fn show_from_list_item(r: &Value) -> Option<PodcastShow> {
    let r = r.get("musicResponsiveListItemRenderer").unwrap_or(r);
    let id = r["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str()?;
    if !id.starts_with("MPSP") {
        return None;
    }
    let col = |i: usize| &r["flexColumns"][i]["musicResponsiveListItemFlexColumnRenderer"]["text"];
    let title = text_of(col(0));
    if title.is_empty() {
        return None;
    }
    let author_run = runs(col(1)).iter().find(|x| !is_sep(x["text"].as_str().unwrap_or("")));
    Some(PodcastShow {
        id: id.to_string(),
        title,
        author: text_of(col(1)),
        author_id: author_run.and_then(run_browse).map(str::to_string),
        thumbnail: thumb(r),
    })
}

/// Video id of a list row / multi-row item (play button or tap endpoint).
fn episode_video_id(r: &Value) -> Option<String> {
    r["playlistItemData"]["videoId"]
        .as_str()
        .or_else(|| r["onTap"]["watchEndpoint"]["videoId"].as_str())
        .or_else(|| {
            r["overlay"]["musicItemThumbnailOverlayRenderer"]["content"]["musicPlayButtonRenderer"]["playNavigationEndpoint"]["watchEndpoint"]
                ["videoId"]
                .as_str()
        })
        .map(str::to_string)
}

fn make_song(video_id: String, title: String, show: Option<(&str, Option<&str>)>, thumbnail: Option<String>, duration: Option<f64>) -> Song {
    let mut s = Song::remote(video_id, title);
    if let Some((name, id)) = show {
        s.artists = vec![match id {
            Some(id) => ArtistRef::with_id(id, name),
            None => ArtistRef { id: None, name: name.to_string() },
        }];
    }
    s.thumbnail_url = thumbnail;
    s.duration_secs = duration;
    s
}

/// An episode row of a search result: title / "date • show".
pub fn episode_from_list_item(r: &Value) -> Option<Episode> {
    let r = r.get("musicResponsiveListItemRenderer").unwrap_or(r);
    let vid = episode_video_id(r)?;
    let col = |i: usize| &r["flexColumns"][i]["musicResponsiveListItemFlexColumnRenderer"]["text"];
    let title = text_of(col(0));
    if title.is_empty() {
        return None;
    }
    let mut date = String::new();
    let mut show_title = None;
    let mut show_id = None;
    for run in runs(col(1)) {
        let t = run["text"].as_str().unwrap_or("").trim();
        if is_sep(t) {
            continue;
        }
        match run_browse(run) {
            Some(b) if b.starts_with("MPSP") => {
                show_title = Some(t.to_string());
                show_id = Some(b.to_string());
            }
            _ if show_title.is_none() && date.is_empty() => date = t.to_string(),
            _ if show_title.is_none() => show_title = Some(t.to_string()),
            _ => {}
        }
    }
    let duration_text = text_of(&r["fixedColumns"][0]["musicResponsiveListItemFixedColumnRenderer"]["text"]);
    let song = make_song(
        vid,
        title,
        show_title.as_deref().map(|n| (n, show_id.as_deref())),
        thumb(r),
        parse_episode_duration(&duration_text),
    );
    Some(Episode { song, show_id, show_title, date, duration_text, description: String::new() })
}

/// An episode of a show page (`musicMultiRowListItemRenderer`).
pub fn episode_from_multi_row(r: &Value, show: &PodcastShow) -> Option<Episode> {
    let r = r.get("musicMultiRowListItemRenderer").unwrap_or(r);
    let vid = episode_video_id(r)?;
    let title = text_of(&r["title"]);
    if title.is_empty() {
        return None;
    }
    // Subtitle: "249 N views • 14 Mar 2025" — the date is the last part.
    let date = runs(&r["subtitle"])
        .iter()
        .filter_map(|x| x["text"].as_str())
        .rfind(|t| !is_sep(t))
        .unwrap_or("")
        .trim()
        .to_string();
    let prog = &r["playbackProgress"]["musicPlaybackProgressRenderer"];
    let duration_text = runs(&prog["durationText"])
        .iter()
        .filter_map(|x| x["text"].as_str())
        .filter(|t| !is_sep(t))
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string();
    let show_id = (!show.id.is_empty()).then(|| show.id.clone());
    let song = make_song(
        vid,
        title,
        (!show.title.is_empty()).then_some((show.title.as_str(), show_id.as_deref())),
        thumb(r).or_else(|| show.thumbnail.clone()),
        parse_episode_duration(&duration_text),
    );
    Some(Episode {
        song,
        show_id,
        show_title: (!show.title.is_empty()).then(|| show.title.clone()),
        date,
        duration_text,
        description: text_of(&r["description"]),
    })
}

/// Rows of a (filtered) search response or of its continuation, + next token.
fn search_rows(json: &Value) -> (Vec<&Value>, Option<String>) {
    fn take_shelf<'a>(sh: &'a Value, rows: &mut Vec<&'a Value>, next: &mut Option<String>) {
        for c in arr(&sh["contents"]) {
            if let Some(r) = c.get("musicResponsiveListItemRenderer") {
                rows.push(r);
            }
        }
        if next.is_none() {
            *next = sh["continuations"][0]["nextContinuationData"]["continuation"].as_str().map(str::to_string);
        }
    }
    let mut rows = Vec::new();
    let mut next = None;
    let tabs = &json["contents"]["tabbedSearchResultsRenderer"]["tabs"];
    for tab in arr(tabs) {
        for sec in arr(&tab["tabRenderer"]["content"]["sectionListRenderer"]["contents"]) {
            if let Some(sh) = sec.get("musicShelfRenderer") {
                take_shelf(sh, &mut rows, &mut next);
            }
        }
    }
    if let Some(sh) = json["continuationContents"].get("musicShelfContinuation") {
        take_shelf(sh, &mut rows, &mut next);
    }
    (rows, next)
}

/// Shows of a podcast-filtered search.
pub fn shows_response(json: &Value) -> Vec<PodcastShow> {
    let mut out: Vec<PodcastShow> = Vec::new();
    for r in search_rows(json).0 {
        if let Some(s) = show_from_list_item(r)
            && !out.iter().any(|x| x.id == s.id)
        {
            out.push(s);
        }
    }
    out
}

/// Episodes of an episode-filtered search (first page or continuation).
pub fn episodes_response(json: &Value) -> EpisodePage {
    let (rows, next) = search_rows(json);
    let episodes: Vec<Episode> = rows.into_iter().filter_map(episode_from_list_item).collect();
    let continuation = if episodes.is_empty() { None } else { next };
    EpisodePage { episodes, continuation }
}

fn show_shelf(json: &Value) -> &Value {
    let sl = &json["contents"]["twoColumnBrowseResultsRenderer"]["secondaryContents"]["sectionListRenderer"];
    arr(&sl["contents"]).iter().find_map(|c| c.get("musicShelfRenderer")).unwrap_or(&Value::Null)
}

fn shelf_episodes(items: &[Value], show: &PodcastShow) -> Vec<Episode> {
    items.iter().filter_map(|c| c.get("musicMultiRowListItemRenderer")).filter_map(|r| episode_from_multi_row(r, show)).collect()
}

fn continuation_token(items: &[Value]) -> Option<String> {
    items.iter().rev().find_map(|c| c["continuationItemRenderer"]["continuationEndpoint"]["continuationCommand"]["token"].as_str().map(str::to_string))
}

/// A show page (`MPSP…`): header + first page of episodes.
pub fn show_response(json: &Value, browse_id: &str) -> ShowPage {
    let tab_list = &json["contents"]["twoColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"];
    let header = arr(&tab_list["contents"]).iter().find_map(|c| c.get("musicResponsiveHeaderRenderer")).unwrap_or(&Value::Null);
    let author_runs = runs(&header["straplineTextOne"]);
    let show = PodcastShow {
        id: browse_id.to_string(),
        title: text_of(&header["title"]),
        author: text_of(&header["straplineTextOne"]),
        author_id: author_runs.iter().find_map(run_browse).map(str::to_string),
        thumbnail: thumb(header),
    };
    let description = text_of(&header["description"]["musicDescriptionShelfRenderer"]["description"]);
    let shelf = show_shelf(json);
    let items = arr(&shelf["contents"]);
    let episodes = shelf_episodes(items, &show);
    let continuation = shelf["continuations"][0]["nextContinuationData"]["continuation"]
        .as_str()
        .map(str::to_string)
        .or_else(|| continuation_token(items));
    ShowPage { show, description, episodes, continuation }
}

/// Next page of a show's episodes.
pub fn show_continuation_response(json: &Value, show: &PodcastShow) -> EpisodePage {
    let mut items: Vec<Value> = Vec::new();
    let mut next = None;
    let shelf = &json["continuationContents"]["musicShelfContinuation"];
    if shelf.is_object() {
        items.extend(arr(&shelf["contents"]).iter().cloned());
        next = shelf["continuations"][0]["nextContinuationData"]["continuation"].as_str().map(str::to_string);
    }
    for action in arr(&json["onResponseReceivedActions"]) {
        let a = arr(&action["appendContinuationItemsAction"]["continuationItems"]);
        items.extend(a.iter().cloned());
        next = next.or_else(|| continuation_token(a));
    }
    if next.is_none() {
        next = continuation_token(&items);
    }
    let episodes = shelf_episodes(&items, show);
    let continuation = if episodes.is_empty() { None } else { next };
    EpisodePage { episodes, continuation }
}

// ---------------------------------------------------------------------------
// Client calls
// ---------------------------------------------------------------------------

impl YtmClient {
    /// Raw search response, optionally filtered (diagnostics).
    pub async fn search_raw(&self, query: &str, params: Option<&str>) -> YtmResult<Value> {
        let mut body = json!({ "query": query });
        if let Some(p) = params {
            body["params"] = json!(p);
        }
        self.remix("search", body).await
    }

    /// Podcast shows matching `query`.
    pub async fn search_podcasts(&self, query: &str) -> YtmResult<Vec<PodcastShow>> {
        let json = self.search_raw(query, Some(FILTER_PODCASTS)).await?;
        Ok(shows_response(&json))
    }

    /// Podcast episodes matching `query` (first page).
    pub async fn search_episodes(&self, query: &str) -> YtmResult<EpisodePage> {
        let json = self.search_raw(query, Some(FILTER_EPISODES)).await?;
        Ok(episodes_response(&json))
    }

    /// Next page of [`Self::search_episodes`].
    pub async fn search_episodes_more(&self, token: &str) -> YtmResult<EpisodePage> {
        let endpoint = crate::search_continuation_endpoint(token);
        let json = self.remix(&endpoint, json!({})).await?;
        Ok(episodes_response(&json))
    }

    /// A show page (`MPSP…`; a bare `PL…` id is accepted too).
    pub async fn podcast_show(&self, browse_id: &str) -> YtmResult<ShowPage> {
        let bid = if browse_id.starts_with("MPSP") { browse_id.to_string() } else { format!("MPSP{browse_id}") };
        let json = self.browse(Some(&bid), None, None).await?;
        let page = show_response(&json, &bid);
        if page.show.title.is_empty() && page.episodes.is_empty() {
            return Err(crate::YtmError::Parse(format!("podcast {bid}: unrecognised response")));
        }
        Ok(page)
    }

    /// Next page of a show's episodes.
    pub async fn podcast_show_more(&self, token: &str, show: &PodcastShow) -> YtmResult<EpisodePage> {
        let json = self.browse(None, None, Some(token)).await?;
        Ok(show_continuation_response(&json, show))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_episode_duration("30 phút"), Some(1800.0));
        assert_eq!(parse_episode_duration("1 giờ 5 phút"), Some(3900.0));
        assert_eq!(parse_episode_duration("1 hr 5 min"), Some(3900.0));
        assert_eq!(parse_episode_duration("45 min"), Some(2700.0));
        assert_eq!(parse_episode_duration("1:02:30"), Some(3750.0));
        assert_eq!(parse_episode_duration("Đã phát hết"), None);
        assert_eq!(parse_episode_duration(""), None);
    }

    #[test]
    fn search_episode_row() {
        let row = json!({
            "flexColumns": [
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Ep 1"}]}}},
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [
                    {"text": "28 thg 11"}, {"text": " • "},
                    {"text": "Show", "navigationEndpoint": {"browseEndpoint": {"browseId": "MPSPPLabc"}}}
                ]}}}
            ],
            "playlistItemData": {"videoId": "vid123"},
            "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [{"url": "https://i.ytimg.com/vi/x/hq.jpg", "width": 400}]}}}
        });
        let e = episode_from_list_item(&row).unwrap();
        assert_eq!(e.song.id, "vid123");
        assert_eq!(e.song.title, "Ep 1");
        assert_eq!(e.date, "28 thg 11");
        assert_eq!(e.show_id.as_deref(), Some("MPSPPLabc"));
        assert_eq!(e.song.artists[0].name, "Show");
    }

    #[test]
    fn show_row() {
        let row = json!({
            "navigationEndpoint": {"browseEndpoint": {"browseId": "MPSPPLxyz"}},
            "flexColumns": [
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Talk"}]}}},
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Host", "navigationEndpoint": {"browseEndpoint": {"browseId": "UC1"}}}]}}}
            ]
        });
        let s = show_from_list_item(&row).unwrap();
        assert_eq!((s.id.as_str(), s.title.as_str(), s.author.as_str()), ("MPSPPLxyz", "Talk", "Host"));
        assert_eq!(s.author_id.as_deref(), Some("UC1"));
        // Albums / artists are not shows.
        let not = json!({"navigationEndpoint": {"browseEndpoint": {"browseId": "MPREb_x"}}, "flexColumns": []});
        assert!(show_from_list_item(&not).is_none());
    }
}
