//! youtube.com (not YouTube Music) for spoken-word listening: audio stories,
//! audiobooks, talk / politics channels — videos YouTube Music doesn't list.
//!
//! Anonymous `WEB` client calls on www.youtube.com: `search` (videos, long
//! videos, playlists, channels), `next` (the "up next" / related column —
//! what YouTube itself recommends after a video), `browse` of a channel's
//! videos tab and of a playlist (`VL…`), and their continuations.
//!
//! youtube.com now renders nearly every list item as a `lockupViewModel`
//! (video or playlist); search still uses `videoRenderer` / `channelRenderer`.
//! One collector handles all of them. Songs come back with the plain video
//! id; callers tag them for their own use.

use std::time::Duration;

use mochy_core::models::{ArtistRef, Song};
use serde_json::{Value, json};

use crate::{YtmClient, YtmResult, clients, parse};

/// Search filters (`sp=` protobufs of youtube.com's filter menu).
pub mod filters {
    /// Videos only.
    pub const VIDEOS: &str = "EgIQAQ%3D%3D";
    /// Videos longer than 20 minutes.
    pub const LONG: &str = "EgQQARgC";
    /// Videos of 4–20 minutes.
    pub const MEDIUM: &str = "EgQQARgD";
    pub const PLAYLISTS: &str = "EgIQAw%3D%3D";
    pub const CHANNELS: &str = "EgIQAg%3D%3D";
}

/// A channel's "Videos" tab (newest first).
pub const CHANNEL_VIDEOS_PARAMS: &str = "EgZ2aWRlb3PyBgQKAjoA";
/// A channel's "Playlists" tab.
pub const CHANNEL_PLAYLISTS_PARAMS: &str = "EglwbGF5bGlzdHPyBgoKCEIGCgIQaCIA";

/// What to search for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WebSearchKind {
    /// youtube.com's mixed results (videos, playlists, channels).
    #[default]
    All,
    Videos,
    /// Videos over 20 minutes (full stories, talks).
    Long,
    Playlists,
    Channels,
}

impl WebSearchKind {
    pub fn params(self) -> Option<&'static str> {
        match self {
            WebSearchKind::All => None,
            WebSearchKind::Videos => Some(filters::VIDEOS),
            WebSearchKind::Long => Some(filters::LONG),
            WebSearchKind::Playlists => Some(filters::PLAYLISTS),
            WebSearchKind::Channels => Some(filters::CHANNELS),
        }
    }
}

/// One video. `song.id` = `song.video_id` = the video id; the channel is
/// the song's single artist (`id` = channel id `UC…` when known).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WebVideo {
    pub song: Song,
    pub channel: String,
    pub channel_id: Option<String>,
    /// "248.627 lượt xem" / "32 N".
    pub views: Option<String>,
    /// "1 tháng trước".
    pub published: Option<String>,
}

/// A playlist (often a whole story / series, episode by episode).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WebPlaylist {
    /// `PL…` (no `VL`).
    pub id: String,
    pub title: String,
    pub channel: Option<String>,
    pub channel_id: Option<String>,
    pub thumbnail: Option<String>,
    /// "164 video".
    pub count: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WebChannel {
    /// `UC…`.
    pub id: String,
    pub title: String,
    /// "@dudutrongsinh".
    pub handle: Option<String>,
    pub thumbnail: Option<String>,
    pub subscribers: Option<String>,
    pub video_count: Option<String>,
}

/// One page of results; `continuation` fetches the next.
#[derive(Debug, Clone, Default)]
pub struct WebPage {
    pub videos: Vec<WebVideo>,
    pub playlists: Vec<WebPlaylist>,
    pub channels: Vec<WebChannel>,
    pub continuation: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct WebChannelPage {
    pub channel: WebChannel,
    pub page: WebPage,
}

#[derive(Debug, Clone, Default)]
pub struct WebPlaylistPage {
    pub playlist: WebPlaylist,
    pub page: WebPage,
}

// ---------------------------------------------------------------------------
// Parsing helpers
// ---------------------------------------------------------------------------

fn walk<'a>(v: &'a Value, f: &mut impl FnMut(&'a str, &'a Value) -> bool) {
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                if !f(k, child) {
                    walk(child, f);
                }
            }
        }
        Value::Array(a) => {
            for child in a {
                walk(child, f);
            }
        }
        _ => {}
    }
}

fn find_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    let mut out = None;
    walk(v, &mut |k, child| {
        if out.is_none() && k == key && child.is_string() {
            out = child.as_str();
        }
        out.is_some()
    });
    out
}

/// First `browseEndpoint.browseId` that is a channel (`UC…`).
fn find_channel_id(v: &Value) -> Option<String> {
    let mut out = None;
    walk(v, &mut |k, child| {
        if out.is_none()
            && k == "browseId"
            && let Some(s) = child.as_str()
            && s.starts_with("UC")
        {
            out = Some(s.to_string());
        }
        out.is_some()
    });
    out
}

/// Largest image of a `sources` / `thumbnails` array.
fn best_image(arr: &Value) -> Option<String> {
    let list = arr.as_array()?;
    list.iter()
        .max_by_key(|t| t["width"].as_u64().unwrap_or(0))
        .and_then(|t| t["url"].as_str())
        .map(|u| if u.starts_with("//") { format!("https:{u}") } else { u.to_string() })
}

fn clean(s: &str) -> String {
    s.replace('\u{a0}', " ").trim().to_string()
}

fn nonempty(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

/// "1:24:49" (digits and colons only).
fn is_clock(s: &str) -> bool {
    s.contains(':') && s.chars().all(|c| c.is_ascii_digit() || c == ':')
}

/// The metadata rows of a lockup as plain text parts.
fn lockup_rows(md: &Value) -> Vec<Vec<&Value>> {
    md["metadata"]["contentMetadataViewModel"]["metadataRows"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|r| r["metadataParts"].as_array().map(|p| p.iter().collect()).unwrap_or_default())
                .filter(|p: &Vec<&Value>| !p.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn part_text(p: &Value) -> Option<String> {
    p["text"]["content"].as_str().map(clean).and_then(nonempty)
}

fn video_song(id: &str, title: &str, channel: &str, channel_id: Option<&str>, duration: Option<f64>, thumb: Option<String>) -> Song {
    Song {
        id: id.to_string(),
        video_id: Some(id.to_string()),
        title: title.to_string(),
        artists: vec![ArtistRef { id: channel_id.map(str::to_string), name: channel.to_string() }],
        duration_secs: duration,
        // hqdefault is always there (4:3 with bars); the lockup's own is 16:9 but signed
        thumbnail_url: thumb.or_else(|| Some(format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"))),
        is_video: true,
        ..Default::default()
    }
}

/// Views / age parts: "32 N", "1,3 N lượt xem", "1 tháng trước".
fn views_and_age(parts: &[&Value]) -> (Option<String>, Option<String>) {
    let texts: Vec<String> = parts.iter().filter_map(|p| part_text(p)).collect();
    match texts.as_slice() {
        [] => (None, None),
        [one] => (Some(one.clone()), None),
        [v, a, ..] => (Some(v.clone()), Some(a.clone())),
    }
}

/// `lockupViewModel` (video) → video. Live streams / premieres (no
/// duration) are skipped: nothing to listen to from the start.
fn lockup_video(l: &Value, page_channel: Option<&WebChannel>) -> Option<WebVideo> {
    let id = l["contentId"].as_str()?;
    let md = &l["metadata"]["lockupMetadataViewModel"];
    let title = clean(md["title"]["content"].as_str()?);
    let mut duration = None;
    walk(&l["contentImage"], &mut |k, child| {
        if duration.is_none()
            && k == "text"
            && let Some(s) = child.as_str()
            && is_clock(s)
        {
            duration = parse::parse_duration(s);
        }
        duration.is_some()
    });
    duration?;
    let rows = lockup_rows(md);
    // Rows: [channel] [views, age] — on a channel's own page just [views, age].
    let has_channel_row = rows.len() >= 2 || (rows.len() == 1 && rows[0].len() == 1 && page_channel.is_none());
    let (channel, channel_id, stats) = if has_channel_row {
        let name = part_text(rows[0][0]).unwrap_or_default();
        let cid = find_channel_id(&md["image"]).or_else(|| find_channel_id(rows[0][0]));
        (name, cid, rows.get(1))
    } else {
        let pc = page_channel.cloned().unwrap_or_default();
        (pc.title, nonempty(pc.id), rows.first())
    };
    let (views, published) = stats.map(|p| views_and_age(p)).unwrap_or_default();
    let thumb = best_image(&l["contentImage"]["thumbnailViewModel"]["image"]["sources"]);
    let song = video_song(id, &title, &channel, channel_id.as_deref(), duration, thumb);
    Some(WebVideo { song, channel, channel_id, views, published })
}

/// `lockupViewModel` (playlist) → playlist. Mixes (`RD…`) are left out.
fn lockup_playlist(l: &Value) -> Option<WebPlaylist> {
    let id = l["contentId"].as_str()?;
    if id.starts_with("RD") {
        return None;
    }
    let md = &l["metadata"]["lockupMetadataViewModel"];
    let title = clean(md["title"]["content"].as_str()?);
    let rows = lockup_rows(md);
    let first = rows.first();
    let channel = first.and_then(|r| r.first()).and_then(|p| part_text(p));
    let channel_id = first.and_then(|r| r.first()).and_then(|p| find_channel_id(p));
    let thumbs = &l["contentImage"]["collectionThumbnailViewModel"]["primaryThumbnail"]["thumbnailViewModel"];
    let mut count = None;
    walk(&thumbs["overlays"], &mut |k, child| {
        if count.is_none()
            && k == "text"
            && let Some(s) = child.as_str()
            && s.chars().any(|c| c.is_ascii_digit())
        {
            count = Some(clean(s));
        }
        count.is_some()
    });
    Some(WebPlaylist { id: id.to_string(), title, channel, channel_id, thumbnail: best_image(&thumbs["image"]["sources"]), count })
}

/// Classic search `videoRenderer`.
fn video_renderer(v: &Value) -> Option<WebVideo> {
    let id = v["videoId"].as_str()?;
    let title = clean(&parse::nav_text(&v["title"]));
    let owner = if v["ownerText"].is_object() { &v["ownerText"] } else { &v["longBylineText"] };
    let channel = clean(&parse::nav_text(owner));
    if title.is_empty() {
        return None;
    }
    let duration = v["lengthText"]["simpleText"].as_str().and_then(parse::parse_duration)?;
    let channel_id = owner["runs"][0]["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str().map(str::to_string);
    let text = |k: &str| v[k]["simpleText"].as_str().map(clean).or_else(|| nonempty(clean(&parse::nav_text(&v[k]))));
    let song = video_song(id, &title, &channel, channel_id.as_deref(), Some(duration), best_image(&v["thumbnail"]["thumbnails"]));
    Some(WebVideo { song, channel, channel_id, views: text("shortViewCountText").or_else(|| text("viewCountText")), published: text("publishedTimeText") })
}

/// Search `channelRenderer`.
fn channel_renderer(c: &Value) -> Option<WebChannel> {
    let id = c["channelId"].as_str()?.to_string();
    let title = clean(&parse::nav_text(&c["title"]));
    let text = |k: &str| c[k]["simpleText"].as_str().map(clean).or_else(|| nonempty(clean(&parse::nav_text(&c[k]))));
    // youtube.com puts the @handle in subscriberCountText and the subscribers in videoCountText
    let (a, b) = (text("subscriberCountText"), text("videoCountText"));
    let (handle, subscribers) = match (a, b) {
        (Some(h), s) if h.starts_with('@') => (Some(h), s),
        (s, v) => (None, s.or(v)),
    };
    Some(WebChannel { id, title, handle, thumbnail: best_image(&c["thumbnail"]["thumbnails"]), subscribers, video_count: None })
}

fn continuation_token(v: &Value) -> Option<&str> {
    v["continuationEndpoint"]["continuationCommand"]["token"]
        .as_str()
        .or_else(|| v["continuationCommand"]["innertubeCommand"]["continuationCommand"]["token"].as_str())
        .or_else(|| find_str(v, "token"))
}

/// Collect every video / playlist / channel under `root` (document order,
/// no duplicates) and the list's continuation token.
fn collect(root: &Value, page_channel: Option<&WebChannel>) -> WebPage {
    let mut page = WebPage::default();
    walk(root, &mut |k, child| match k {
        "lockupViewModel" => {
            match child["contentType"].as_str() {
                Some("LOCKUP_CONTENT_TYPE_VIDEO") => {
                    if let Some(v) = lockup_video(child, page_channel)
                        && !page.videos.iter().any(|x| x.song.id == v.song.id)
                    {
                        page.videos.push(v);
                    }
                }
                Some("LOCKUP_CONTENT_TYPE_PLAYLIST") => {
                    if let Some(p) = lockup_playlist(child)
                        && !page.playlists.iter().any(|x| x.id == p.id)
                    {
                        page.playlists.push(p);
                    }
                }
                _ => {}
            }
            true
        }
        "videoRenderer" => {
            if let Some(v) = video_renderer(child)
                && !page.videos.iter().any(|x| x.song.id == v.song.id)
            {
                page.videos.push(v);
            }
            true
        }
        "channelRenderer" => {
            if let Some(c) = channel_renderer(child)
                && !page.channels.iter().any(|x| x.id == c.id)
            {
                page.channels.push(c);
            }
            true
        }
        // the first one continues the list; later ones belong to other sections
        "continuationItemRenderer" | "continuationItemViewModel" => {
            if page.continuation.is_none()
                && let Some(t) = continuation_token(child)
            {
                page.continuation = Some(t.to_string());
            }
            true
        }
        // side columns, menus, comments: not results
        "header" | "engagementPanels" | "playlistSidebarRenderer" | "menu" | "chipBarViewModel" | "feedFilterChipBarRenderer" => true,
        _ => false,
    });
    page
}

/// The part of a response that holds results: `contents` for a first page,
/// the `onResponseReceived…` actions for a continuation.
fn results_root(resp: &Value) -> &Value {
    let secondary = &resp["contents"]["twoColumnWatchNextResults"]["secondaryResults"];
    if !secondary.is_null() {
        return secondary;
    }
    // (a continuation answer also carries an empty `contents`). Signed in, a
    // channel page also has `onResponseReceivedActions`, but holding only a
    // `resetChannelUnreadCountCommand` — the videos stay in `contents`.
    for k in ["onResponseReceivedActions", "onResponseReceivedCommands", "onResponseReceivedEndpoints"] {
        if has_continuation_items(&resp[k]) {
            return &resp[k];
        }
    }
    if !resp["contents"].is_null() {
        return &resp["contents"];
    }
    resp
}

/// Whether an `onResponseReceived*` list carries items (a continuation /
/// reload), not just side commands.
fn has_continuation_items(v: &Value) -> bool {
    v.as_array().is_some_and(|a| {
        a.iter().any(|x| {
            ["appendContinuationItemsAction", "reloadContinuationItemsCommand"]
                .iter()
                .any(|k| x[*k]["continuationItems"].as_array().is_some_and(|i| !i.is_empty()))
        })
    })
}

/// A search / continuation response → page.
pub fn page_response(resp: &Value) -> WebPage {
    collect(results_root(resp), None)
}

/// Channel header (`pageHeaderViewModel`) + `channelMetadataRenderer`.
pub fn channel_header(resp: &Value, id: &str) -> WebChannel {
    let mut ch = WebChannel { id: id.to_string(), ..Default::default() };
    let meta = &resp["metadata"]["channelMetadataRenderer"];
    if let Some(t) = meta["title"].as_str() {
        ch.title = clean(t);
    }
    ch.thumbnail = best_image(&meta["avatar"]["thumbnails"]);
    let mut vm = None;
    walk(&resp["header"], &mut |k, child| {
        if vm.is_none() && k == "pageHeaderViewModel" {
            vm = Some(child);
        }
        vm.is_some()
    });
    if let Some(h) = vm {
        if ch.title.is_empty()
            && let Some(t) = h["title"]["dynamicTextViewModel"]["text"]["content"].as_str()
        {
            ch.title = clean(t);
        }
        if let Some(img) = best_image(&h["image"]["decoratedAvatarViewModel"]["avatar"]["avatarViewModel"]["image"]["sources"]) {
            ch.thumbnail = Some(img);
        }
        for row in lockup_rows(h) {
            for p in row {
                let Some(t) = part_text(p) else { continue };
                if t.starts_with('@') {
                    ch.handle = Some(t);
                } else if ch.subscribers.is_none() {
                    ch.subscribers = Some(t);
                } else if ch.video_count.is_none() {
                    ch.video_count = Some(t);
                }
            }
        }
    }
    ch
}

/// Playlist header (`pageHeaderViewModel`).
pub fn playlist_header(resp: &Value, id: &str) -> WebPlaylist {
    let mut pl = WebPlaylist { id: id.to_string(), ..Default::default() };
    if let Some(t) = resp["metadata"]["playlistMetadataRenderer"]["title"].as_str() {
        pl.title = clean(t);
    }
    let mut vm = None;
    walk(&resp["header"], &mut |k, child| {
        if vm.is_none() && k == "pageHeaderViewModel" {
            vm = Some(child);
        }
        vm.is_some()
    });
    if let Some(h) = vm {
        if pl.title.is_empty()
            && let Some(t) = h["title"]["dynamicTextViewModel"]["text"]["content"].as_str()
        {
            pl.title = clean(t);
        }
        let rows = lockup_rows(&h["metadata"]);
        let rows = if rows.is_empty() { lockup_rows(h) } else { rows };
        if let Some(first) = rows.first().and_then(|r| r.first()) {
            pl.channel = part_text(first).map(|t| t.strip_prefix("của ").or_else(|| t.strip_prefix("by ")).unwrap_or(&t).to_string());
            pl.channel_id = find_channel_id(first);
        }
        for row in rows.iter().skip(1) {
            for p in row {
                if let Some(t) = part_text(p)
                    && t.chars().next().is_some_and(|c| c.is_ascii_digit())
                    && pl.count.is_none()
                {
                    pl.count = Some(t);
                }
            }
        }
        pl.thumbnail = best_image(&h["heroImage"]["contentPreviewImageViewModel"]["image"]["sources"]);
    }
    pl
}

// ---------------------------------------------------------------------------
// Client calls
// ---------------------------------------------------------------------------

impl YtmClient {
    /// Raw `WEB` call on www.youtube.com (`search`, `next`, `browse`).
    pub async fn web_raw(&self, endpoint: &str, extra: Value) -> YtmResult<Value> {
        let visitor = self.visitor_data();
        let mut client = clients::WEB;
        client.api_origin = clients::ORIGIN_YOUTUBE;
        let mut body = json!({ "context": self.context(&client, Some(&visitor)) });
        if let (Some(b), Some(e)) = (body.as_object_mut(), extra.as_object()) {
            for (k, v) in e {
                b.insert(k.clone(), v.clone());
            }
        }
        self.post_api(&client, endpoint, body, Some(&visitor), Duration::from_secs(20)).await
    }

    /// Search youtube.com.
    pub async fn web_search(&self, query: &str, kind: WebSearchKind) -> YtmResult<WebPage> {
        let mut extra = json!({ "query": query });
        if let Some(p) = kind.params() {
            extra["params"] = json!(p);
        }
        Ok(page_response(&self.web_raw("search", extra).await?))
    }

    /// Next page of a search.
    pub async fn web_search_more(&self, token: &str) -> YtmResult<WebPage> {
        Ok(page_response(&self.web_raw("search", json!({ "continuation": token })).await?))
    }

    /// What youtube.com recommends next to a video ("up next" column).
    pub async fn web_related(&self, video_id: &str) -> YtmResult<WebPage> {
        Ok(page_response(&self.web_raw("next", json!({ "videoId": video_id })).await?))
    }

    /// More of the related column.
    pub async fn web_related_more(&self, token: &str) -> YtmResult<WebPage> {
        Ok(page_response(&self.web_raw("next", json!({ "continuation": token })).await?))
    }

    /// A channel's newest videos (+ its header).
    pub async fn web_channel(&self, channel_id: &str) -> YtmResult<WebChannelPage> {
        let resp = self.web_raw("browse", json!({ "browseId": channel_id, "params": CHANNEL_VIDEOS_PARAMS })).await?;
        let channel = channel_header(&resp, channel_id);
        let page = collect(results_root(&resp), Some(&channel));
        Ok(WebChannelPage { channel, page })
    }

    /// A channel's playlists (series / whole stories).
    pub async fn web_channel_playlists(&self, channel_id: &str) -> YtmResult<WebPage> {
        let resp = self.web_raw("browse", json!({ "browseId": channel_id, "params": CHANNEL_PLAYLISTS_PARAMS })).await?;
        let channel = channel_header(&resp, channel_id);
        let mut page = collect(results_root(&resp), Some(&channel));
        // (their only metadata row is "Playlist")
        for p in &mut page.playlists {
            p.channel = Some(channel.title.clone());
            p.channel_id = Some(channel.id.clone());
        }
        Ok(page)
    }

    /// More of a channel's videos; `channel` fills in the items' channel.
    pub async fn web_channel_more(&self, token: &str, channel: &WebChannel) -> YtmResult<WebPage> {
        let resp = self.web_raw("browse", json!({ "continuation": token })).await?;
        Ok(collect(results_root(&resp), Some(channel)))
    }

    /// A playlist's videos in order (100 per page).
    pub async fn web_playlist(&self, playlist_id: &str) -> YtmResult<WebPlaylistPage> {
        let id = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        let resp = self.web_raw("browse", json!({ "browseId": format!("VL{id}") })).await?;
        let mut playlist = playlist_header(&resp, id);
        let page = collect(results_root(&resp), None);
        if let Some(first) = page.videos.first() {
            if playlist.thumbnail.is_none() {
                playlist.thumbnail = first.song.thumbnail_url.clone();
            }
            if playlist.channel.is_none() && first.channel_id == playlist.channel_id {
                playlist.channel = Some(first.channel.clone());
            }
        }
        Ok(WebPlaylistPage { playlist, page })
    }

    /// More of a playlist.
    pub async fn web_playlist_more(&self, token: &str) -> YtmResult<WebPage> {
        Ok(page_response(&self.web_raw("browse", json!({ "continuation": token })).await?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_commands_do_not_hide_contents() {
        // signed-in channel page: a lone unread-count reset next to the videos
        let resp = json!({
            "contents": { "x": 1 },
            "onResponseReceivedActions": [{ "resetChannelUnreadCountCommand": { "channelId": "UCx" } }],
        });
        assert_eq!(results_root(&resp), &resp["contents"]);
        // a real continuation answer still wins over its empty `contents`
        let more = json!({
            "contents": {},
            "onResponseReceivedActions": [{ "appendContinuationItemsAction": { "continuationItems": [{ "y": 1 }] } }],
        });
        assert_eq!(results_root(&more), &more["onResponseReceivedActions"]);
    }

    fn video_lockup(id: &str, title: &str, rows: Value, dur: Option<&str>) -> Value {
        let badges = match dur {
            Some(d) => json!([{ "thumbnailBottomOverlayViewModel": { "badges": [{ "thumbnailBadgeViewModel": { "text": d } }] } }]),
            None => json!([]),
        };
        json!({ "lockupViewModel": {
            "contentId": id,
            "contentType": "LOCKUP_CONTENT_TYPE_VIDEO",
            "contentImage": { "thumbnailViewModel": { "image": { "sources": [{ "url": "https://i.ytimg.com/x.jpg", "width": 336 }] }, "overlays": badges } },
            "metadata": { "lockupMetadataViewModel": {
                "title": { "content": title },
                "image": { "decoratedAvatarViewModel": { "rendererContext": { "commandContext": { "onTap": { "innertubeCommand": { "browseEndpoint": { "browseId": "UCabc" } } } } } } },
                "metadata": { "contentMetadataViewModel": { "metadataRows": rows } }
            } }
        } })
    }

    fn row(parts: &[&str]) -> Value {
        json!({ "metadataParts": parts.iter().map(|p| json!({ "text": { "content": p } })).collect::<Vec<_>>() })
    }

    #[test]
    fn related_lockups_parse() {
        let resp = json!({ "contents": { "twoColumnWatchNextResults": { "secondaryResults": { "results": [
            video_lockup("aaaaaaaaaaa", "[Audio Full] Truyện", json!([row(&["DuDu Audio"]), row(&["32\u{a0}N", "1 tháng trước"])]), Some("1:48:15")),
            video_lockup("bbbbbbbbbbb", "Live now", json!([row(&["X"]), row(&["1 N"])]), None),
            { "continuationItemRenderer": { "continuationEndpoint": { "continuationCommand": { "token": "TOK" } } } }
        ] } } } });
        let page = page_response(&resp);
        assert_eq!(page.videos.len(), 1, "live (no duration) skipped");
        let v = &page.videos[0];
        assert_eq!(v.song.id, "aaaaaaaaaaa");
        assert_eq!(v.channel, "DuDu Audio");
        assert_eq!(v.channel_id.as_deref(), Some("UCabc"));
        assert_eq!(v.song.duration_secs, Some(6495.0));
        assert_eq!(v.views.as_deref(), Some("32 N"));
        assert_eq!(v.published.as_deref(), Some("1 tháng trước"));
        assert_eq!(page.continuation.as_deref(), Some("TOK"));
    }

    #[test]
    fn channel_page_items_take_the_channel() {
        let ch = WebChannel { id: "UCx".into(), title: "Kênh".into(), ..Default::default() };
        let root = json!([video_lockup("ccccccccccc", "Tập 1", json!([row(&["1,3 N lượt xem", "4 giờ trước"])]), Some("33:38"))]);
        let page = collect(&root, Some(&ch));
        let v = &page.videos[0];
        assert_eq!(v.channel, "Kênh");
        assert_eq!(v.channel_id.as_deref(), Some("UCx"));
        assert_eq!(v.views.as_deref(), Some("1,3 N lượt xem"));
        assert_eq!(v.song.artists[0].name, "Kênh");
    }

    #[test]
    fn search_renderers_parse() {
        let resp = json!({ "contents": { "x": [
            { "videoRenderer": {
                "videoId": "ddddddddddd",
                "title": { "runs": [{ "text": "Bình luận" }] },
                "ownerText": { "runs": [{ "text": "Luận Chính Sự", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCluan" } } }] },
                "lengthText": { "simpleText": "12:05" },
                "viewCountText": { "simpleText": "1.000 lượt xem" },
                "publishedTimeText": { "simpleText": "2 ngày trước" }
            } },
            { "channelRenderer": {
                "channelId": "UCluan",
                "title": { "simpleText": "Luận Chính Sự" },
                "subscriberCountText": { "simpleText": "@luanchinhsu" },
                "videoCountText": { "simpleText": "394 N người đăng ký" },
                "thumbnail": { "thumbnails": [{ "url": "//yt3.ggpht.com/a", "width": 88 }] }
            } },
            { "lockupViewModel": {
                "contentId": "PL123", "contentType": "LOCKUP_CONTENT_TYPE_PLAYLIST",
                "contentImage": { "collectionThumbnailViewModel": { "primaryThumbnail": { "thumbnailViewModel": {
                    "image": { "sources": [{ "url": "https://i.ytimg.com/p.jpg", "width": 360 }] },
                    "overlays": [{ "thumbnailOverlayBadgeViewModel": { "thumbnailBadges": [{ "thumbnailBadgeViewModel": { "text": "164 video" } }] } }]
                } } } },
                "metadata": { "lockupMetadataViewModel": { "title": { "content": "Vô Tận Đan Điền" },
                    "metadata": { "contentMetadataViewModel": { "metadataRows": [row(&["MC Thu Lệ", "Danh sách phát"])] } } } }
            } },
            { "lockupViewModel": { "contentId": "RDxyz", "contentType": "LOCKUP_CONTENT_TYPE_PLAYLIST" } }
        ] } });
        let page = page_response(&resp);
        assert_eq!(page.videos[0].song.duration_secs, Some(725.0));
        assert_eq!(page.videos[0].channel_id.as_deref(), Some("UCluan"));
        assert_eq!(page.channels[0].handle.as_deref(), Some("@luanchinhsu"));
        assert_eq!(page.channels[0].subscribers.as_deref(), Some("394 N người đăng ký"));
        assert_eq!(page.channels[0].thumbnail.as_deref(), Some("https://yt3.ggpht.com/a"));
        assert_eq!(page.playlists.len(), 1, "mixes skipped");
        assert_eq!(page.playlists[0].count.as_deref(), Some("164 video"));
        assert_eq!(page.playlists[0].channel.as_deref(), Some("MC Thu Lệ"));
    }
}
