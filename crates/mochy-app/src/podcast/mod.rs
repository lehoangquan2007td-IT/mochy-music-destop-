//! Podcasts tab (sidebar, right under Home): talk shows and podcast
//! episodes from YouTube Music.
//!
//! YTM's own podcast landing page isn't served to anonymous clients, so the
//! tab is built from topic searches (podcast shows + episodes filters, see
//! `mochy_innertube::podcast`); a show opens its own page with every
//! episode (infinite scroll). Episodes play as normal songs (the show is
//! the "artist"), in list order, without a music radio after them.
//!
//! [`PodcastState`] owns everything; `app.rs` forwards [`PodcastAction`]s,
//! [`PodcastMsg`]s and calls [`PodcastState::ensure`] for the two routes.

pub mod ui;

use std::collections::HashMap;
use std::sync::Arc;

use mochy_core::models::Song;
use mochy_innertube::podcast::{Episode, EpisodePage, PodcastShow, ShowPage};

use crate::browse::Slot;
use crate::nav::Route;
use crate::services::{AppMsg, Services};

/// A topic chip: label key (`tr`) + search query per UI language.
pub struct Topic {
    pub label: &'static str,
    pub query_vi: &'static str,
    pub query_en: &'static str,
}

pub const TOPICS: &[Topic] = &[
    Topic { label: "Featured", query_vi: "podcast", query_en: "podcast" },
    Topic { label: "Life stories", query_vi: "podcast tâm sự cuộc sống", query_en: "life stories podcast" },
    Topic { label: "Self-improvement", query_vi: "podcast phát triển bản thân", query_en: "self improvement podcast" },
    Topic { label: "News", query_vi: "podcast tin tức", query_en: "news podcast" },
    Topic { label: "Business & money", query_vi: "podcast kinh doanh tài chính", query_en: "business finance podcast" },
    Topic { label: "Technology", query_vi: "podcast công nghệ", query_en: "technology podcast" },
    Topic { label: "Learn English", query_vi: "learning english podcast", query_en: "learning english podcast" },
    Topic { label: "History", query_vi: "podcast lịch sử", query_en: "history podcast" },
    Topic { label: "Comedy", query_vi: "podcast hài", query_en: "comedy podcast" },
    Topic { label: "Health", query_vi: "podcast sức khỏe", query_en: "health podcast" },
    Topic { label: "Stories & audiobooks", query_vi: "podcast kể chuyện sách nói", query_en: "storytelling audiobook podcast" },
    Topic { label: "Sleep & relax", query_vi: "podcast ngủ ngon thư giãn", query_en: "sleep relaxing podcast" },
];

impl Topic {
    pub fn query(&self) -> &'static str {
        if crate::ui::i18n::is_vi() { self.query_vi } else { self.query_en }
    }
}

/// Shows + episodes of one query (a topic or the user's own search).
pub struct Feed {
    pub shows: Slot<Vec<PodcastShow>>,
    pub episodes: Slot<()>,
    pub eps: Vec<Episode>,
    /// `eps` as songs, same order (row playback list).
    pub songs: Arc<Vec<Song>>,
    pub continuation: Option<String>,
    pub loading_more: bool,
}

/// A show page being loaded / paged.
pub struct ShowSlot {
    pub status: Slot<()>,
    pub page: ShowPage,
    pub songs: Arc<Vec<Song>>,
    pub loading_more: bool,
    /// Description expanded.
    pub expanded: bool,
}

#[derive(Debug, Clone)]
pub enum PodcastAction {
    /// Pick a topic chip (clears the search).
    Topic(usize),
    /// Search podcasts for the text typed in the field (empty → back to topics).
    Search(String),
    /// Next page of the current feed's episodes.
    EpisodesMore,
    /// Next page of a show's episodes.
    ShowMore(String),
    /// Show / hide a show's full description.
    ToggleDescription(String),
    /// Reload the current feed / a failed show.
    Retry,
}

pub enum PodcastMsg {
    Shows { query: String, result: Result<Vec<PodcastShow>, String> },
    Episodes { query: String, more: bool, result: Result<EpisodePage, String> },
    Show { id: String, result: Result<ShowPage, String> },
    ShowMore { id: String, result: Result<EpisodePage, String> },
}

#[derive(Default)]
pub struct PodcastState {
    pub topic: usize,
    /// The user's search (replaces the topic while set).
    pub search: Option<String>,
    /// Text of the search field.
    pub search_text: String,
    pub feeds: HashMap<String, Feed>,
    pub shows: HashMap<String, ShowSlot>,
}

fn songs_of(eps: &[Episode]) -> Arc<Vec<Song>> {
    Arc::new(eps.iter().map(|e| e.song.clone()).collect())
}

/// Append `more` to `eps`, skipping episodes already listed.
fn extend_unique(eps: &mut Vec<Episode>, more: Vec<Episode>) -> usize {
    let before = eps.len();
    for e in more {
        if !eps.iter().any(|x| x.song.id == e.song.id) {
            eps.push(e);
        }
    }
    eps.len() - before
}

impl PodcastState {
    /// Query of the feed on screen.
    pub fn query(&self) -> String {
        match &self.search {
            Some(q) => q.clone(),
            None => TOPICS.get(self.topic).unwrap_or(&TOPICS[0]).query().to_string(),
        }
    }

    pub fn feed(&self) -> Option<&Feed> {
        self.feeds.get(&self.query())
    }

    /// Start the loads `route` needs (called every frame; cheap).
    pub fn ensure(&mut self, route: &Route, svc: &Services) {
        match route {
            Route::Podcasts => {
                let q = self.query();
                if !self.feeds.contains_key(&q) {
                    self.load_feed(q, svc);
                }
            }
            Route::PodcastShow(id) if !self.shows.contains_key(id) => self.load_show(id.clone(), svc),
            _ => {}
        }
    }

    fn load_feed(&mut self, query: String, svc: &Services) {
        self.feeds.insert(
            query.clone(),
            Feed {
                shows: Slot::Loading,
                episodes: Slot::Loading,
                eps: Vec::new(),
                songs: Arc::new(Vec::new()),
                continuation: None,
                loading_more: false,
            },
        );
        let q = query.clone();
        svc.ytm_call(
            "podcast_shows",
            move |c| async move { c.search_podcasts(&q).await },
            move |result| AppMsg::Podcast(PodcastMsg::Shows { query, result }),
        );
        let query = self.query();
        let q = query.clone();
        svc.ytm_call(
            "podcast_episodes",
            move |c| async move { c.search_episodes(&q).await },
            move |result| AppMsg::Podcast(PodcastMsg::Episodes { query, more: false, result }),
        );
    }

    fn load_show(&mut self, id: String, svc: &Services) {
        self.shows.insert(
            id.clone(),
            ShowSlot { status: Slot::Loading, page: ShowPage::default(), songs: Arc::new(Vec::new()), loading_more: false, expanded: false },
        );
        let i2 = id.clone();
        svc.ytm_call(
            "podcast_show",
            move |c| async move { c.podcast_show(&i2).await },
            move |result| AppMsg::Podcast(PodcastMsg::Show { id, result }),
        );
    }

    pub fn apply(&mut self, a: PodcastAction, route: &Route, svc: &Services) {
        match a {
            PodcastAction::Topic(i) => {
                self.topic = i.min(TOPICS.len() - 1);
                self.search = None;
                self.search_text.clear();
            }
            PodcastAction::Search(text) => {
                let t = text.trim();
                self.search = if t.is_empty() { None } else { Some(t.to_string()) };
                // A fresh search always reloads (results change over time).
                if let Some(q) = &self.search {
                    self.feeds.remove(q);
                }
            }
            PodcastAction::EpisodesMore => {
                let q = self.query();
                let Some(feed) = self.feeds.get_mut(&q) else { return };
                if feed.loading_more || !matches!(feed.episodes, Slot::Ready(_)) {
                    return;
                }
                let Some(token) = feed.continuation.clone() else { return };
                feed.loading_more = true;
                svc.ytm_call(
                    "podcast_episodes_more",
                    move |c| async move { c.search_episodes_more(&token).await },
                    move |result| AppMsg::Podcast(PodcastMsg::Episodes { query: q, more: true, result }),
                );
            }
            PodcastAction::ShowMore(id) => {
                let Some(slot) = self.shows.get_mut(&id) else { return };
                if slot.loading_more || !matches!(slot.status, Slot::Ready(_)) {
                    return;
                }
                let Some(token) = slot.page.continuation.clone() else { return };
                slot.loading_more = true;
                let show = slot.page.show.clone();
                svc.ytm_call(
                    "podcast_show_more",
                    move |c| async move { c.podcast_show_more(&token, &show).await },
                    move |result| AppMsg::Podcast(PodcastMsg::ShowMore { id, result }),
                );
            }
            PodcastAction::ToggleDescription(id) => {
                if let Some(s) = self.shows.get_mut(&id) {
                    s.expanded = !s.expanded;
                }
            }
            PodcastAction::Retry => match route {
                Route::PodcastShow(id) => {
                    self.shows.remove(id);
                }
                _ => {
                    self.feeds.remove(&self.query());
                }
            },
        }
        self.ensure(route, svc);
    }

    pub fn on_msg(&mut self, m: PodcastMsg, svc: &Services) {
        match m {
            PodcastMsg::Shows { query, result } => {
                if let Some(f) = self.feeds.get_mut(&query) {
                    f.shows = match result {
                        Ok(v) => Slot::Ready(v),
                        Err(e) => Slot::Failed(e),
                    };
                }
            }
            PodcastMsg::Episodes { query, more, result } => {
                let Some(f) = self.feeds.get_mut(&query) else { return };
                f.loading_more = false;
                match result {
                    Ok(page) => {
                        let added = extend_unique(&mut f.eps, page.episodes);
                        // Stop paging when a page brings nothing new.
                        f.continuation = if more && added == 0 { None } else { page.continuation };
                        f.songs = songs_of(&f.eps);
                        f.episodes = Slot::Ready(());
                    }
                    Err(e) if !more => f.episodes = Slot::Failed(e),
                    Err(_) => f.continuation = None,
                }
            }
            PodcastMsg::Show { id, result } => {
                let Some(s) = self.shows.get_mut(&id) else { return };
                match result {
                    Ok(page) => {
                        s.songs = songs_of(&page.episodes);
                        s.page = page;
                        s.status = Slot::Ready(());
                    }
                    Err(e) => s.status = Slot::Failed(e),
                }
            }
            PodcastMsg::ShowMore { id, result } => {
                let Some(s) = self.shows.get_mut(&id) else { return };
                s.loading_more = false;
                match result {
                    Ok(page) => {
                        let added = extend_unique(&mut s.page.episodes, page.episodes);
                        s.page.continuation = if added == 0 { None } else { page.continuation };
                        s.songs = songs_of(&s.page.episodes);
                    }
                    Err(e) => {
                        s.page.continuation = None;
                        svc.bus.toast(e);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ep(id: &str) -> Episode {
        Episode { song: Song::remote(id, id), ..Default::default() }
    }

    #[test]
    fn extend_skips_duplicates() {
        let mut v = vec![ep("a"), ep("b")];
        assert_eq!(extend_unique(&mut v, vec![ep("b"), ep("c")]), 1);
        assert_eq!(v.iter().map(|e| e.song.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
    }

    #[test]
    fn topics_have_queries() {
        assert!(TOPICS.iter().all(|t| !t.query_vi.is_empty() && !t.query_en.is_empty()));
        let st = PodcastState::default();
        assert!(!st.query().is_empty());
    }
}
