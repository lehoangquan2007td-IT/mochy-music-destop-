//! YouTube audio tab (sidebar, under Podcasts): things on youtube.com that
//! are only meant to be heard — audio stories (Chinese novels, xianxia…),
//! audiobooks, political commentary, talk shows — which YouTube Music
//! doesn't carry.
//!
//! * Search field + topic chips; results are long videos, series
//!   (playlists) and channels from youtube.com (`mochy_innertube::youtube_web`).
//! * Home: "Continue listening" (long videos resume where they were left,
//!   [`store`]), the series the user follows, and "For you" rows grown from
//!   their listening ([`recs`]).
//! * Channel and playlist pages; a playlist plays as a series, in order.
//!
//! Tab songs get the id `ytl:<video id>` (the video id stays in
//! `video_id`, so they stream like any YouTube song) and their channel the
//! artist id `ytc:<channel id>`. That keeps them apart: their radio is
//! youtube.com's "up next" ([`radio`]), they stay out of the music taste
//! profile, and "go to artist" opens the channel ([`reroute`]).

pub mod recs;
pub mod store;
pub mod ui;

use std::collections::HashMap;
use std::sync::Arc;

use mochy_core::models::Song;
use mochy_innertube::youtube_web::{WebChannel, WebPage, WebPlaylist, WebSearchKind, WebVideo};

use crate::actions::Action;
use crate::browse::Slot;
use crate::nav::Route;
use crate::services::{AppMsg, Services};
use crate::ui::i18n::{is_vi, tr};

pub const PREFIX: &str = "ytl:";
pub const CHANNEL_PREFIX: &str = "ytc:";

/// The video id of a tab song.
pub fn parse_song_id(id: &str) -> Option<&str> {
    id.strip_prefix(PREFIX).filter(|v| !v.is_empty())
}

pub fn is_listen(song: &Song) -> bool {
    parse_song_id(&song.id).is_some()
}

/// A song as a tab song (`ytl:` id, `ytc:` channel).
pub fn tag(mut song: Song) -> Song {
    if !song.id.starts_with(PREFIX) {
        let vid = song.video_id.clone().unwrap_or_else(|| song.id.clone());
        song.id = format!("{PREFIX}{vid}");
        song.video_id = Some(vid);
    }
    for a in &mut song.artists {
        if let Some(c) = &a.id
            && !c.starts_with(CHANNEL_PREFIX)
        {
            a.id = Some(format!("{CHANNEL_PREFIX}{c}"));
        }
    }
    song
}

pub fn tag_video(v: &WebVideo) -> Song {
    tag(v.song.clone())
}

fn songs_of(videos: &[WebVideo]) -> Arc<Vec<Song>> {
    Arc::new(videos.iter().map(tag_video).collect())
}

/// "Go to artist" of a tab song opens its channel page.
pub fn reroute(r: Route) -> Route {
    match &r {
        Route::Artist(id) | Route::LibraryArtist(id) if id.starts_with(CHANNEL_PREFIX) => Route::ListenChannel(id[CHANNEL_PREFIX.len()..].to_string()),
        _ => r,
    }
}

/// A tab song's radio: youtube.com's "up next" column (long videos only).
pub fn radio(page: WebPage) -> Vec<Song> {
    page.videos.iter().filter(|v| v.song.duration_secs.unwrap_or(0.0) >= recs::MIN_LISTEN_SECS).take(20).map(tag_video).collect()
}

/// A topic chip: label key (`tr`) + search query per UI language.
pub struct Topic {
    pub label: &'static str,
    pub query_vi: &'static str,
    pub query_en: &'static str,
}

pub const TOPICS: &[Topic] = &[
    Topic { label: "Audio stories", query_vi: "truyện audio full", query_en: "audio story full" },
    Topic { label: "Chinese novels", query_vi: "truyện audio trung quốc", query_en: "chinese novel audiobook" },
    Topic { label: "Xianxia & fantasy", query_vi: "truyện tiên hiệp audio", query_en: "xianxia audiobook" },
    Topic { label: "Romance", query_vi: "truyện ngôn tình audio", query_en: "romance audiobook" },
    Topic { label: "Ghost stories", query_vi: "truyện ma audio", query_en: "scary stories audio" },
    Topic { label: "Audiobooks", query_vi: "sách nói", query_en: "audiobook full length" },
    Topic { label: "Political commentary", query_vi: "bình luận chính trị", query_en: "political commentary" },
    Topic { label: "World affairs", query_vi: "bình luận thời sự quốc tế", query_en: "world news analysis" },
    Topic { label: "History", query_vi: "kể chuyện lịch sử", query_en: "history stories" },
    Topic { label: "Late-night stories", query_vi: "kể chuyện đêm khuya", query_en: "bedtime stories for adults" },
    Topic { label: "Sleep stories", query_vi: "truyện audio dễ ngủ", query_en: "sleep stories" },
    Topic { label: "Buddhist talks", query_vi: "pháp thoại", query_en: "dharma talk" },
    Topic { label: "Economics", query_vi: "phân tích kinh tế", query_en: "economics explained" },
    Topic { label: "Science & space", query_vi: "khoa học vũ trụ thuyết minh", query_en: "space documentary" },
];

impl Topic {
    pub fn query(&self) -> &'static str {
        if is_vi() { self.query_vi } else { self.query_en }
    }
}

/// A row of the Chinese audio story block (bottom of the tab).
pub struct ChineseRow {
    pub label: &'static str,
    pub query_vi: &'static str,
    pub query_en: &'static str,
    /// Whole series (playlists) instead of long videos.
    pub series: bool,
    /// Words in heard titles that move the row up.
    pub keywords: &'static [&'static str],
}

pub const CHINESE_ROWS: &[ChineseRow] = &[
    ChineseRow { label: "Popular Chinese audio stories", query_vi: "truyện audio trung quốc hay nhất", query_en: "chinese novel audiobook", series: false, keywords: &[] },
    ChineseRow { label: "Complete Chinese series", query_vi: "truyện trung quốc trọn bộ audio", query_en: "chinese novel audiobook full series", series: true, keywords: &["trọn bộ", "tập "] },
    ChineseRow { label: "Xianxia & cultivation", query_vi: "truyện tiên hiệp tu tiên audio", query_en: "xianxia cultivation audiobook", series: false, keywords: &["tiên hiệp", "tu tiên", "tu luyện", "huyền huyễn", "xianxia"] },
    ChineseRow { label: "Historical romance", query_vi: "ngôn tình cổ đại audio full", query_en: "chinese historical romance audiobook", series: false, keywords: &["ngôn tình", "cổ đại", "cổ trang", "cung đấu", "hoàng hậu"] },
    ChineseRow { label: "Rebirth & time travel", query_vi: "truyện audio trọng sinh xuyên không full", query_en: "rebirth transmigration audiobook", series: false, keywords: &["trọng sinh", "trùng sinh", "xuyên không", "xuyên sách"] },
    ChineseRow { label: "Urban & system", query_vi: "truyện đô thị hệ thống audio", query_en: "urban system novel audiobook", series: false, keywords: &["đô thị", "hệ thống", "tổng tài", "hào môn"] },
    ChineseRow { label: "Chinese mystery & ghost stories", query_vi: "truyện linh dị trung quốc audio", query_en: "chinese ghost story audio", series: false, keywords: &["linh dị", "truyện ma", "kinh dị", "trinh thám", "đạo mộ"] },
    ChineseRow { label: "Wuxia series", query_vi: "truyện kiếm hiệp audio trọn bộ", query_en: "wuxia audiobook series", series: true, keywords: &["kiếm hiệp", "kim dung", "võ hiệp"] },
];

/// Topics shown as rows to a user with no history yet.
const STARTERS: &[usize] = &[0, 2, 6, 9];

/// A search or topic: long videos (paged), series and channels.
pub struct Feed {
    pub videos: Slot<()>,
    pub list: Vec<WebVideo>,
    pub songs: Arc<Vec<Song>>,
    pub continuation: Option<String>,
    pub loading_more: bool,
    pub playlists: Slot<Vec<WebPlaylist>>,
    pub channels: Slot<Vec<WebChannel>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChannelTab {
    #[default]
    Videos,
    Playlists,
}

pub struct ChannelSlot {
    pub status: Slot<()>,
    pub channel: WebChannel,
    pub list: Vec<WebVideo>,
    pub songs: Arc<Vec<Song>>,
    pub continuation: Option<String>,
    pub loading_more: bool,
    pub tab: ChannelTab,
    pub playlists: Option<Slot<Vec<WebPlaylist>>>,
}

pub struct PlaylistSlot {
    pub status: Slot<()>,
    pub playlist: WebPlaylist,
    pub list: Vec<WebVideo>,
    pub songs: Arc<Vec<Song>>,
    pub continuation: Option<String>,
    pub loading_more: bool,
}

#[derive(Debug, Clone)]
pub enum ListenAction {
    /// Pick a topic chip (`None` = back to the home rows).
    Topic(Option<usize>),
    /// Search for the text typed (empty → back to the home rows).
    Search(String),
    /// Next page of the feed on screen / a channel / a playlist.
    FeedMore,
    ChannelMore(String),
    PlaylistMore(String),
    ChannelTab(String, ChannelTab),
    /// Play a playlist page from `start`, in order (and remember the series).
    PlaySeries { id: String, start: usize },
    /// Rebuild "For you".
    RefreshRecs,
    /// Pick a channel in "Discover" (`None` = all).
    DiscoverPick(Option<String>),
    /// Remove a video from "Continue listening".
    ForgetProgress(String),
    RemoveSeries(String),
    RemoveSearch(String),
    /// Reload what failed on screen.
    Retry,
}

pub enum ListenMsg {
    Videos { key: String, more: bool, result: Result<WebPage, String> },
    Playlists { key: String, result: Result<WebPage, String> },
    Channels { key: String, result: Result<WebPage, String> },
    Channel { id: String, result: Result<mochy_innertube::youtube_web::WebChannelPage, String> },
    ChannelMore { id: String, result: Result<WebPage, String> },
    ChannelPlaylists { id: String, result: Result<WebPage, String> },
    Playlist { id: String, result: Result<mochy_innertube::youtube_web::WebPlaylistPage, String> },
    PlaylistMore { id: String, result: Result<WebPage, String> },
    Recs(Result<recs::Recs, String>),
}

#[derive(Default)]
pub struct ListenState {
    pub search_text: String,
    /// The user's search (replaces topic / home while set).
    pub search: Option<String>,
    pub topic: Option<usize>,
    pub feeds: HashMap<String, Feed>,
    pub channels: HashMap<String, ChannelSlot>,
    pub playlists: HashMap<String, PlaylistSlot>,
    /// `None` until the tab is first opened.
    pub recs: Option<Slot<recs::Recs>>,
    /// Channel picked in "Discover" (`None` = all of them mixed).
    pub discover_pick: Option<String>,
}

/// Append the videos of `more` not listed yet; how many were new.
fn extend_unique(list: &mut Vec<WebVideo>, more: Vec<WebVideo>) -> usize {
    let before = list.len();
    for v in more {
        if !list.iter().any(|x| x.song.id == v.song.id) {
            list.push(v);
        }
    }
    list.len() - before
}

fn msg(m: ListenMsg) -> AppMsg {
    AppMsg::Listen(m)
}

impl ListenState {
    /// Key of the feed on screen (`None` = the home rows).
    pub fn feed_key(&self) -> Option<String> {
        match (&self.search, self.topic) {
            (Some(q), _) => Some(format!("q:{q}")),
            (None, Some(t)) => Some(format!("t:{}", TOPICS.get(t)?.query())),
            _ => None,
        }
    }

    pub fn feed(&self) -> Option<&Feed> {
        self.feeds.get(&self.feed_key()?)
    }

    /// Start the loads `route` needs (called every frame; cheap).
    pub fn ensure(&mut self, route: &Route, svc: &Services) {
        match route {
            Route::Listen => match self.feed_key() {
                Some(key) if !self.feeds.contains_key(&key) => self.load_feed(key, svc),
                Some(_) => {}
                None if self.recs.is_none() => self.load_recs(svc),
                None => {}
            },
            Route::ListenChannel(id) if !self.channels.contains_key(id) => self.load_channel(id.clone(), svc),
            Route::ListenPlaylist(id) if !self.playlists.contains_key(id) => self.load_playlist(id.clone(), svc),
            _ => {}
        }
    }

    fn load_feed(&mut self, key: String, svc: &Services) {
        let search = key.starts_with("q:");
        let query = key[2..].to_string();
        self.feeds.insert(
            key.clone(),
            Feed {
                videos: Slot::Loading,
                list: Vec::new(),
                songs: Arc::new(Vec::new()),
                continuation: None,
                loading_more: false,
                playlists: Slot::Loading,
                channels: if search { Slot::Loading } else { Slot::Ready(Vec::new()) },
            },
        );
        // a search finds everything; a topic is about long listens
        let kind = if search { WebSearchKind::Videos } else { WebSearchKind::Long };
        let (k, q) = (key.clone(), query.clone());
        svc.ytm_call("listen_videos", move |c| async move { c.web_search(&q, kind).await }, move |result| msg(ListenMsg::Videos { key: k, more: false, result }));
        let (k, q) = (key.clone(), query.clone());
        svc.ytm_call(
            "listen_playlists",
            move |c| async move { c.web_search(&q, WebSearchKind::Playlists).await },
            move |result| msg(ListenMsg::Playlists { key: k, result }),
        );
        if search {
            svc.ytm_call(
                "listen_channels",
                move |c| async move { c.web_search(&query, WebSearchKind::Channels).await },
                move |result| msg(ListenMsg::Channels { key, result }),
            );
        }
    }

    fn load_channel(&mut self, id: String, svc: &Services) {
        self.channels.insert(
            id.clone(),
            ChannelSlot {
                status: Slot::Loading,
                channel: WebChannel { id: id.clone(), ..Default::default() },
                list: Vec::new(),
                songs: Arc::new(Vec::new()),
                continuation: None,
                loading_more: false,
                tab: ChannelTab::Videos,
                playlists: None,
            },
        );
        let i2 = id.clone();
        svc.ytm_call("listen_channel", move |c| async move { c.web_channel(&i2).await }, move |result| msg(ListenMsg::Channel { id, result }));
    }

    fn load_playlist(&mut self, id: String, svc: &Services) {
        self.playlists.insert(
            id.clone(),
            PlaylistSlot {
                status: Slot::Loading,
                playlist: WebPlaylist { id: id.clone(), ..Default::default() },
                list: Vec::new(),
                songs: Arc::new(Vec::new()),
                continuation: None,
                loading_more: false,
            },
        );
        let i2 = id.clone();
        svc.ytm_call("listen_playlist", move |c| async move { c.web_playlist(&i2).await }, move |result| msg(ListenMsg::Playlist { id, result }));
    }

    /// History from the DB, then the network rows.
    fn load_recs(&mut self, svc: &Services) {
        self.recs = Some(Slot::Loading);
        let svc2 = svc.clone();
        let labels = recs::Labels {
            for_you: tr("For you").into(),
            for_you_sub: tr("Picked from what you listen to here").into(),
            searched: if is_vi() { "Vì bạn đã tìm “{}”".into() } else { "Because you searched “{}”".into() },
        };
        let starters = STARTERS.iter().filter_map(|i| TOPICS.get(*i)).map(|t| (tr(t.label).to_string(), t.query().to_string())).collect();
        let last_search = store::searches().into_iter().next().map(|e| e.q);
        let chinese = CHINESE_ROWS
            .iter()
            .map(|r| recs::ExtraSpec {
                title: tr(r.label).to_string(),
                query: (if is_vi() { r.query_vi } else { r.query_en }).to_string(),
                series: r.series,
                keywords: r.keywords.iter().map(|k| k.to_string()).collect(),
            })
            .collect();
        let heard = store::heard_ids();
        svc.db.run(move |db| {
            let recent = crate::db::log_err("listen recent", db.recent_with_prefix(PREFIX, 40)).unwrap_or_default();
            let top = crate::db::log_err("listen top", db.most_played_with_prefix(PREFIX, 40)).unwrap_or_default();
            let input = recs::Input { recent, top, heard, last_search, starters, chinese, labels };
            let svc = svc2.clone();
            svc2.rt.spawn(async move {
                let result = match svc.ytm().await {
                    Ok(c) => recs::build(c, input).await,
                    Err(e) => Err(format!("offline: {e}")),
                };
                svc.bus.send(msg(ListenMsg::Recs(result)));
            });
        });
    }

    /// Apply a tab intent; returns app actions to run after it.
    pub fn apply(&mut self, a: ListenAction, route: &Route, svc: &Services) -> Vec<Action> {
        let mut out = Vec::new();
        match a {
            ListenAction::Topic(t) => {
                self.topic = t.filter(|i| *i < TOPICS.len());
                self.search = None;
                self.search_text.clear();
            }
            ListenAction::Search(text) => {
                let t = text.trim();
                self.search = if t.is_empty() { None } else { Some(t.to_string()) };
                if let Some(q) = &self.search {
                    store::add_search(q);
                    // a fresh search always reloads (results change over time)
                    self.feeds.remove(&format!("q:{q}"));
                }
            }
            ListenAction::FeedMore => {
                let Some(key) = self.feed_key() else { return out };
                let Some(feed) = self.feeds.get_mut(&key) else { return out };
                if feed.loading_more || !matches!(feed.videos, Slot::Ready(_)) {
                    return out;
                }
                let Some(token) = feed.continuation.clone() else { return out };
                feed.loading_more = true;
                svc.ytm_call(
                    "listen_more",
                    move |c| async move { c.web_search_more(&token).await },
                    move |result| msg(ListenMsg::Videos { key, more: true, result }),
                );
            }
            ListenAction::ChannelMore(id) => {
                let Some(s) = self.channels.get_mut(&id) else { return out };
                if s.loading_more || !matches!(s.status, Slot::Ready(_)) {
                    return out;
                }
                let Some(token) = s.continuation.clone() else { return out };
                s.loading_more = true;
                let ch = s.channel.clone();
                svc.ytm_call(
                    "listen_channel_more",
                    move |c| async move { c.web_channel_more(&token, &ch).await },
                    move |result| msg(ListenMsg::ChannelMore { id, result }),
                );
            }
            ListenAction::PlaylistMore(id) => {
                let Some(s) = self.playlists.get_mut(&id) else { return out };
                if s.loading_more || !matches!(s.status, Slot::Ready(_)) {
                    return out;
                }
                let Some(token) = s.continuation.clone() else { return out };
                s.loading_more = true;
                svc.ytm_call(
                    "listen_playlist_more",
                    move |c| async move { c.web_playlist_more(&token).await },
                    move |result| msg(ListenMsg::PlaylistMore { id, result }),
                );
            }
            ListenAction::ChannelTab(id, tab) => {
                let Some(s) = self.channels.get_mut(&id) else { return out };
                s.tab = tab;
                if tab == ChannelTab::Playlists && s.playlists.is_none() {
                    s.playlists = Some(Slot::Loading);
                    let i2 = id.clone();
                    svc.ytm_call(
                        "listen_channel_playlists",
                        move |c| async move { c.web_channel_playlists(&i2).await },
                        move |result| msg(ListenMsg::ChannelPlaylists { id, result }),
                    );
                }
            }
            ListenAction::PlaySeries { id, start } => {
                if let Some(s) = self.playlists.get(&id)
                    && !s.songs.is_empty()
                {
                    let p = &s.playlist;
                    store::touch_series(store::Series {
                        id: p.id.clone(),
                        title: p.title.clone(),
                        channel: p.channel.clone(),
                        thumbnail: p.thumbnail.clone(),
                        count: p.count.clone(),
                        at: 0,
                    });
                    out.push(Action::PlayList { songs: s.songs.clone(), start: start.min(s.songs.len() - 1), shuffle: false });
                }
            }
            ListenAction::RefreshRecs => self.recs = None,
            ListenAction::DiscoverPick(c) => self.discover_pick = c,
            ListenAction::ForgetProgress(id) => store::forget_progress(&id),
            ListenAction::RemoveSeries(id) => store::remove_series(&id),
            ListenAction::RemoveSearch(q) => store::remove_search(&q),
            ListenAction::Retry => match route {
                Route::ListenChannel(id) => {
                    self.channels.remove(id);
                }
                Route::ListenPlaylist(id) => {
                    self.playlists.remove(id);
                }
                _ => match self.feed_key() {
                    Some(k) => {
                        self.feeds.remove(&k);
                    }
                    None => self.recs = None,
                },
            },
        }
        self.ensure(route, svc);
        out
    }

    pub fn on_msg(&mut self, m: ListenMsg, svc: &Services) {
        match m {
            ListenMsg::Videos { key, more, result } => {
                let Some(f) = self.feeds.get_mut(&key) else { return };
                f.loading_more = false;
                match result {
                    Ok(page) => {
                        let added = extend_unique(&mut f.list, page.videos);
                        // stop paging when a page brings nothing new
                        f.continuation = if more && added == 0 { None } else { page.continuation };
                        f.songs = songs_of(&f.list);
                        f.videos = Slot::Ready(());
                    }
                    Err(e) if !more => f.videos = Slot::Failed(e),
                    Err(_) => f.continuation = None,
                }
            }
            ListenMsg::Playlists { key, result } => {
                if let Some(f) = self.feeds.get_mut(&key) {
                    f.playlists = match result {
                        Ok(p) => Slot::Ready(p.playlists),
                        Err(e) => Slot::Failed(e),
                    };
                }
            }
            ListenMsg::Channels { key, result } => {
                if let Some(f) = self.feeds.get_mut(&key) {
                    f.channels = match result {
                        Ok(p) => Slot::Ready(p.channels),
                        Err(e) => Slot::Failed(e),
                    };
                }
            }
            ListenMsg::Channel { id, result } => {
                let Some(s) = self.channels.get_mut(&id) else { return };
                match result {
                    Ok(page) => {
                        s.channel = page.channel;
                        s.list = page.page.videos;
                        s.songs = songs_of(&s.list);
                        s.continuation = page.page.continuation;
                        s.status = Slot::Ready(());
                    }
                    Err(e) => s.status = Slot::Failed(e),
                }
            }
            ListenMsg::ChannelMore { id, result } => {
                let Some(s) = self.channels.get_mut(&id) else { return };
                s.loading_more = false;
                match result {
                    Ok(page) => {
                        let added = extend_unique(&mut s.list, page.videos);
                        s.continuation = if added == 0 { None } else { page.continuation };
                        s.songs = songs_of(&s.list);
                    }
                    Err(e) => {
                        s.continuation = None;
                        svc.bus.toast(e);
                    }
                }
            }
            ListenMsg::ChannelPlaylists { id, result } => {
                if let Some(s) = self.channels.get_mut(&id) {
                    s.playlists = Some(match result {
                        Ok(p) => Slot::Ready(p.playlists),
                        Err(e) => Slot::Failed(e),
                    });
                }
            }
            ListenMsg::Playlist { id, result } => {
                let Some(s) = self.playlists.get_mut(&id) else { return };
                match result {
                    Ok(page) => {
                        s.playlist = page.playlist;
                        s.list = page.page.videos;
                        s.songs = songs_of(&s.list);
                        s.continuation = page.page.continuation;
                        s.status = Slot::Ready(());
                    }
                    Err(e) => s.status = Slot::Failed(e),
                }
            }
            ListenMsg::PlaylistMore { id, result } => {
                let Some(s) = self.playlists.get_mut(&id) else { return };
                s.loading_more = false;
                match result {
                    Ok(page) => {
                        let added = extend_unique(&mut s.list, page.videos);
                        s.continuation = if added == 0 { None } else { page.continuation };
                        s.songs = songs_of(&s.list);
                    }
                    Err(e) => {
                        s.continuation = None;
                        svc.bus.toast(e);
                    }
                }
            }
            ListenMsg::Recs(result) => {
                self.recs = Some(match result {
                    Ok(r) => Slot::Ready(r),
                    Err(e) => Slot::Failed(e),
                });
            }
        }
    }

    /// Where "Continue" on a playlist page starts: the latest episode heard
    /// (left part-way) or the one after it (finished). `None`: nothing heard.
    pub fn series_resume(&self, id: &str) -> Option<usize> {
        let s = self.playlists.get(id)?;
        let fr = store::fractions(s.songs.iter().map(|x| x.id.as_str()));
        let last = s.songs.iter().rposition(|x| fr.contains_key(&x.id))?;
        let done = fr.get(&s.songs[last].id).is_some_and(|f| *f >= 1.0);
        Some(if done { (last + 1).min(s.songs.len() - 1) } else { last })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mochy_core::models::ArtistRef;

    #[test]
    fn tagging_and_reroute() {
        let s = Song {
            id: "abc".into(),
            video_id: Some("abc".into()),
            artists: vec![ArtistRef { id: Some("UCx".into()), name: "Kênh".into() }],
            ..Default::default()
        };
        let t = tag(s);
        assert_eq!(t.id, "ytl:abc");
        assert_eq!(t.video_id.as_deref(), Some("abc"));
        assert_eq!(t.artists[0].id.as_deref(), Some("ytc:UCx"));
        assert_eq!(tag(t.clone()), t, "idempotent");
        assert_eq!(parse_song_id(&t.id), Some("abc"));
        assert_eq!(reroute(Route::Artist("ytc:UCx".into())), Route::ListenChannel("UCx".into()));
        assert_eq!(reroute(Route::Artist("UCy".into())), Route::Artist("UCy".into()));
    }

    #[test]
    fn topics_have_queries() {
        assert!(TOPICS.iter().all(|t| !t.query_vi.is_empty() && !t.query_en.is_empty()));
        assert!(STARTERS.iter().all(|i| *i < TOPICS.len()));
        let mut st = ListenState::default();
        assert_eq!(st.feed_key(), None);
        st.topic = Some(1);
        assert!(st.feed_key().unwrap().starts_with("t:"));
        st.search = Some("x".into());
        assert_eq!(st.feed_key().as_deref(), Some("q:x"));
    }
}
