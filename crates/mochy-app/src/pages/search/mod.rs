//! Search — port of the Android search pages (`SearchScreen.kt`,
//! `SearchDesign.kt`, `OnlineSearchResult.kt`, `SearchSidePane.kt`,
//! `RecentSearches.kt`, `GenreScreen.kt`, the search view models).
//!
//! * The page (`Route::Search`): a big "Search" title that collapses into the
//!   rounded field as the page scrolls, mood & genre tiles with covers under
//!   it. Clicking the field opens the typing view (history and recent
//!   searches; while typing, suggestions and top matches), which cross-fades
//!   over the tiles.
//! * Results (`Route::SearchResults`): filter chips (All, Music, Artist,
//!   Video, Album, Playlist, Featured) with a sliding pill; "All" shows the top
//!   result card and YouTube's sections, a filter shows its list and pages in
//!   more as it scrolls. Unreachable YouTube → what the library has.
//! * A wide window uses the tablet layout: the field and its history stay in
//!   a pane at the left, the tiles or the results change beside it.
//! * Pasted YouTube / YouTube Music links play or open directly.

pub mod content;
pub mod genre;
pub mod logic;
pub mod view;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Color32, Id, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};
use mochy_core::models::{Playlist, ShelfItem, Song};
use mochy_innertube::explore::{BrowseEndpoint, MoodGroup};
use mochy_innertube::parse::{SearchPage, SearchSection};
use mochy_storage::{AlbumEntry, ArtistEntry};

use crate::actions::{Ctx, LoadState};
use crate::browse::Slot;
use crate::services::{AppMsg, Services};
use crate::ui::i18n::tr;
use crate::ui::motion::{self, Kind, Motion};
use crate::widgets::icons::Icon;
use logic::{Entry, Link, RecentSearch, RecentSearches};

/// Typing pause before suggestions are asked for (links go at once).
pub const SUGGEST_DEBOUNCE: Duration = Duration::from_millis(300);
/// Category tiles whose covers load at the same time.
const COVER_JOBS: usize = 3;

/// The kinds of result (`SearchCategories`), in the Android order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Filter {
    All,
    Music,
    Artist,
    Video,
    Album,
    Playlist,
    Featured,
}

impl Filter {
    pub const ALL: [Filter; 7] = [Filter::All, Filter::Music, Filter::Artist, Filter::Video, Filter::Album, Filter::Playlist, Filter::Featured];

    pub fn label(self) -> &'static str {
        tr(match self {
            Filter::All => "All",
            Filter::Music => "Music",
            Filter::Artist => "Artist",
            Filter::Video => "Video",
            Filter::Album => "Album",
            Filter::Playlist => "Playlist",
            Filter::Featured => "Featured",
        })
    }

    /// YouTube Music's `params` for the filter (`None` = everything).
    pub fn params(self) -> Option<&'static str> {
        use mochy_innertube::search_filters as f;
        match self {
            Filter::All => None,
            Filter::Music => Some(f::SONG),
            Filter::Artist => Some(f::ARTIST),
            Filter::Video => Some(f::VIDEO),
            Filter::Album => Some(f::ALBUM),
            Filter::Playlist => Some(f::COMMUNITY_PLAYLIST),
            Filter::Featured => Some(f::FEATURED_PLAYLIST),
        }
    }
}

/// Library search filters (`LocalFilter`), for the results when YouTube
/// can't be reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LocalFilter {
    #[default]
    All,
    Songs,
    Albums,
    Artists,
    Playlists,
}

impl LocalFilter {
    pub const ALL: [LocalFilter; 5] = [LocalFilter::All, LocalFilter::Songs, LocalFilter::Albums, LocalFilter::Artists, LocalFilter::Playlists];
    pub fn label(self) -> &'static str {
        tr(match self {
            LocalFilter::All => "All",
            LocalFilter::Songs => "Songs",
            LocalFilter::Albums => "Albums",
            LocalFilter::Artists => "Artists",
            LocalFilter::Playlists => "Playlists",
        })
    }
}

/// A section of the "All" results.
#[derive(Debug, Clone)]
pub struct Section {
    pub title: String,
    pub entries: Vec<Entry>,
}

impl From<SearchSection> for Section {
    fn from(s: SearchSection) -> Self {
        Section { title: s.title, entries: logic::entries(s.items, s.bylines) }
    }
}

/// One filter's list, paged in as it scrolls.
#[derive(Debug, Default)]
pub struct FilterPage {
    /// The first page was asked for (a retry removes the page).
    pub started: bool,
    pub entries: Vec<Entry>,
    pub next: Option<String>,
    pub loading: bool,
    pub loading_more: bool,
    pub error: Option<String>,
}

/// Answers of background jobs (`AppMsg::SearchPage`).
pub enum SearchMsg {
    Suggestions { query: String, result: Result<(Vec<String>, Vec<ShelfItem>), String> },
    Link { query: String, result: Result<Box<Entry>, String> },
    Summary { query: String, result: Result<Vec<Section>, String> },
    Page { query: String, filter: Filter, more: bool, result: Result<SearchPage, String> },
    Covers { key: String, urls: Option<Vec<String>> },
}

/// What the page asks the app for.
pub enum SearchEvent {
    /// Search for this (or open the link): history, then the results page.
    Submit(String),
    DeleteHistory(String),
    /// The results page's back arrow.
    Back,
}

pub struct SearchState {
    pub query: String,
    pub edited_at: Option<Instant>,
    /// Query the suggestions belong to.
    pub suggestions_for: String,
    pub suggestions: Vec<String>,
    /// Top matches under the suggestions.
    pub suggestion_items: Vec<Entry>,
    /// Suggestions couldn't be fetched (offline): show library matches.
    pub suggest_failed: bool,
    /// A pasted link and what it points at (`None` while loading / failed).
    pub link: Option<(String, Option<Entry>)>,
    /// The typing view is open (Android `active`).
    pub active: bool,
    pub focus_request: bool,
    pub submitted: Option<String>,
    pub summary: Option<LoadState<Vec<Section>>>,
    pub filter: Filter,
    pub pages: HashMap<Filter, FilterPage>,
    /// Ask for the next page of the current filter.
    pub want_more: bool,
    /// Ask for the summary again (after a failure).
    pub want_retry: bool,
    /// Library matches of the submitted query, cached by a key of the query and the lists.
    pub offline: Option<(u64, Arc<Vec<Song>>)>,
    pub local_filter: LocalFilter,
    pub recent: RecentSearches,
    recent_loaded: bool,
    /// Covers of the category tiles (two per tile, by `cover_key`).
    pub covers: HashMap<String, Vec<String>>,
    cover_asked: HashSet<String>,
    cover_queue: Vec<(String, BrowseEndpoint)>,
    covers_in_flight: usize,
    /// The right pane's page motion on a wide window.
    pub pane: Motion,
    /// Bumped when the list should start from the top again (new search,
    /// other filter — Android `scrollToItem(0)`).
    pub scroll_gen: u64,
    /// Take the cursor out of the field (results opened).
    pub blur_field: bool,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            query: String::new(),
            edited_at: None,
            suggestions_for: String::new(),
            suggestions: Vec::new(),
            suggestion_items: Vec::new(),
            suggest_failed: false,
            link: None,
            active: false,
            focus_request: false,
            submitted: None,
            summary: None,
            filter: Filter::All,
            pages: HashMap::new(),
            want_more: false,
            want_retry: false,
            offline: None,
            local_filter: LocalFilter::All,
            recent: RecentSearches::default(),
            recent_loaded: false,
            covers: HashMap::new(),
            cover_asked: HashSet::new(),
            cover_queue: Vec::new(),
            covers_in_flight: 0,
            pane: Motion::default(),
            scroll_gen: 0,
            blur_field: false,
        }
    }
}

pub fn cover_key(ep: &BrowseEndpoint) -> String {
    format!("{}|{}", ep.browse_id, ep.params.as_deref().unwrap_or(""))
}

fn recent_path() -> std::path::PathBuf {
    mochy_storage::data_dir().join("recent_searches.json")
}

impl SearchState {
    /// Query that needs suggestions now (debounce elapsed), if any.
    pub fn due_suggestions(&mut self) -> Option<String> {
        let t = self.edited_at?;
        let q = self.query.trim().to_string();
        let link = logic::parse_link(&q).is_some();
        if !link && t.elapsed() < SUGGEST_DEBOUNCE {
            return None;
        }
        self.edited_at = None;
        if q.is_empty() || q == self.suggestions_for {
            return None;
        }
        Some(q)
    }

    /// The text changed: suggestions follow after the pause.
    pub fn edited(&mut self) {
        self.edited_at = Some(Instant::now());
        if self.query.trim().is_empty() {
            self.clear_suggestions();
        }
    }

    pub fn clear_suggestions(&mut self) {
        self.suggestions.clear();
        self.suggestion_items.clear();
        self.suggestions_for.clear();
        self.suggest_failed = false;
        self.link = None;
    }

    /// Show the results of `q` from scratch.
    pub fn begin(&mut self, q: &str) {
        self.submitted = Some(q.to_owned());
        self.query = q.to_owned();
        self.summary = Some(LoadState::Loading);
        self.pages.clear();
        self.filter = Filter::All;
        self.local_filter = LocalFilter::All;
        self.active = false;
        self.want_more = false;
        self.want_retry = false;
        self.scroll_gen += 1;
        self.blur_field = true;
        // The pane beside the results lists the suggestions of these words.
        if self.suggestions_for != q {
            self.edited_at = Some(Instant::now() - SUGGEST_DEBOUNCE);
        }
    }

    /// Remember an opened result (recent searches).
    pub fn remember(&mut self, e: &Entry) {
        self.ensure_recent();
        self.recent.add(RecentSearch::from_entry(e));
        self.save_recent();
    }

    /// A recent search opened again moves to the top.
    pub fn reopen_recent(&mut self, r: RecentSearch) {
        self.recent.add(r);
        self.save_recent();
    }

    pub fn forget_recent(&mut self, id: &str) {
        self.recent.remove(id);
        self.save_recent();
    }

    pub fn clear_recent(&mut self) {
        self.recent.clear();
        self.save_recent();
    }

    fn ensure_recent(&mut self) {
        if !self.recent_loaded {
            self.recent_loaded = true;
            self.recent = RecentSearches::load(&recent_path());
        }
    }

    fn save_recent(&self) {
        if let Err(e) = self.recent.save(&recent_path()) {
            tracing::warn!("recent searches: {e}");
        }
    }

    /// The tile's covers, asking for them once it has been seen.
    pub fn want_covers(&mut self, ep: &BrowseEndpoint) -> Vec<String> {
        let key = cover_key(ep);
        if let Some(c) = self.covers.get(&key) {
            return c.clone();
        }
        if self.cover_asked.insert(key.clone()) {
            self.cover_queue.push((key, ep.clone()));
        }
        Vec::new()
    }

    pub fn on_msg(&mut self, msg: SearchMsg) {
        match msg {
            SearchMsg::Suggestions { query, result } => {
                if query != self.query.trim() {
                    return;
                }
                self.suggestions_for = query;
                match result {
                    Ok((s, items)) => {
                        self.suggest_failed = false;
                        self.suggestions = s;
                        let mut seen = HashSet::new();
                        self.suggestion_items =
                            items.into_iter().filter(|i| seen.insert(logic::item_id(i).to_owned())).map(|i| Entry::new(i, None)).collect();
                    }
                    Err(_) => {
                        self.suggest_failed = true;
                        self.suggestions.clear();
                        self.suggestion_items.clear();
                    }
                }
            }
            SearchMsg::Link { query, result } => {
                if let Some((q, slot)) = &mut self.link
                    && *q == query
                {
                    *slot = result.ok().map(|b| *b);
                }
            }
            SearchMsg::Summary { query, result } => {
                if self.submitted.as_deref() == Some(query.as_str()) {
                    self.summary = Some(LoadState::from_result(result));
                }
            }
            SearchMsg::Page { query, filter, more, result } => {
                if self.submitted.as_deref() != Some(query.as_str()) {
                    return;
                }
                let page = self.pages.entry(filter).or_default();
                page.loading = false;
                page.loading_more = false;
                match result {
                    Ok(p) => {
                        let fresh = logic::entries(p.items, p.bylines);
                        if !more {
                            page.entries.clear();
                        }
                        for e in fresh {
                            if !page.entries.iter().any(|x| x.id() == e.id()) {
                                page.entries.push(e);
                            }
                        }
                        page.next = p.next;
                        page.error = None;
                    }
                    Err(e) if !more => page.error = Some(e),
                    // A failed next page just stops paging.
                    Err(_) => page.next = None,
                }
            }
            SearchMsg::Covers { key, urls } => {
                self.covers_in_flight = self.covers_in_flight.saturating_sub(1);
                match urls {
                    Some(u) if !u.is_empty() => {
                        self.covers.insert(key, u);
                    }
                    Some(_) => {}
                    // Failed: may be asked again later.
                    None => {
                        self.cover_asked.remove(&key);
                    }
                }
            }
        }
    }
}

fn send(svc: &Services, m: SearchMsg) {
    svc.bus.send(AppMsg::SearchPage(m));
}

/// Start what the page needs (called every frame; cheap): suggestions after
/// the typing pause, the results of the route's query, a filter's first or
/// next page, the tiles' covers. `results_for` is `Route::SearchResults`' query.
pub fn tick(ctx: &egui::Context, st: &mut SearchState, svc: &Services, results_for: Option<&str>) {
    st.ensure_recent();
    if let Some(q) = st.due_suggestions() {
        match logic::parse_link(&q) {
            Some(link) => {
                st.suggestions.clear();
                st.suggestion_items.clear();
                st.suggestions_for = q.clone();
                st.link = Some((q.clone(), None));
                let q2 = q.clone();
                svc.ytm_call(
                    "link",
                    move |c| async move {
                        Ok(Box::new(match link {
                            Link::Video(id) => Entry::new(ShelfItem::Song(c.song(&id).await?), None),
                            Link::Artist(id) => Entry::new(ShelfItem::Artist(c.artist(&id).await?.0), None),
                            Link::Album(id) => Entry::new(ShelfItem::Album(c.album(&id).await?.0), None),
                        }))
                    },
                    move |result| AppMsg::SearchPage(SearchMsg::Link { query: q2, result }),
                );
            }
            None => {
                st.link = None;
                let q2 = q.clone();
                svc.ytm_call(
                    "suggestions",
                    move |c| async move { c.suggestions_with_items(&q2).await },
                    move |result| AppMsg::SearchPage(SearchMsg::Suggestions { query: q, result }),
                );
            }
        }
    } else if st.edited_at.is_some() {
        ctx.request_repaint_after(SUGGEST_DEBOUNCE);
    }

    if let Some(q) = results_for
        && st.submitted.as_deref() != Some(q)
    {
        st.begin(q);
        spawn_summary(st, svc);
    }
    if st.want_retry {
        st.want_retry = false;
        st.summary = Some(LoadState::Loading);
        spawn_summary(st, svc);
    }
    let want_more = std::mem::take(&mut st.want_more);
    if let Some(q) = st.submitted.clone()
        && let Some(params) = st.filter.params()
    {
        let filter = st.filter;
        let page = st.pages.entry(filter).or_default();
        if !page.started {
            page.started = true;
            page.loading = true;
            let q2 = q.clone();
            svc.ytm_call(
                "search_filter",
                move |c| async move { c.search_page(&q2, params).await },
                move |result| AppMsg::SearchPage(SearchMsg::Page { query: q, filter, more: false, result }),
            );
        } else if want_more
            && !page.loading
            && !page.loading_more
            && let Some(token) = page.next.clone()
        {
            page.loading_more = true;
            svc.ytm_call(
                "search_more",
                move |c| async move { c.search_more(&token).await },
                move |result| AppMsg::SearchPage(SearchMsg::Page { query: q, filter, more: true, result }),
            );
        }
    }
    while st.covers_in_flight < COVER_JOBS
        && let Some((key, ep)) = st.cover_queue.pop()
    {
        st.covers_in_flight += 1;
        let svc2 = svc.clone();
        svc.spawn(async move {
            let urls = match svc2.ytm().await {
                Ok(c) => c.browse_page(&ep).await.ok().map(|p| {
                    let mut out: Vec<String> = Vec::new();
                    for item in p.sections.iter().flat_map(|s| s.items.iter()) {
                        if let Some(u) = logic::item_thumb(item)
                            && !out.iter().any(|x| x == u)
                        {
                            out.push(u.to_owned());
                            if out.len() == 2 {
                                break;
                            }
                        }
                    }
                    out
                }),
                Err(_) => None,
            };
            send(&svc2, SearchMsg::Covers { key, urls });
        });
    }
}

fn spawn_summary(st: &SearchState, svc: &Services) {
    let Some(q) = st.submitted.clone() else { return };
    let q2 = q.clone();
    svc.ytm_call(
        "search",
        move |c| async move { c.search_summary(&q2).await.map(|v| v.into_iter().map(Section::from).collect::<Vec<_>>()) },
        move |result| AppMsg::SearchPage(SearchMsg::Summary { query: q, result }),
    );
}

// ---------------------------------------------------------------------------
// Offline search (Android 4c69a6dc "offline search plays from the phone")
// ---------------------------------------------------------------------------

/// Songs of the library (`sources`: library songs, liked, local files,
/// downloads…) matching every word of `query` in the title, artists or
/// album. Deduplicated; songs that play from this computer (local files,
/// `offline(song)`: downloaded) come first, then title matches.
pub fn library_matches(query: &str, sources: &[&[Song]], offline: impl Fn(&Song) -> bool) -> Vec<Song> {
    let words = logic::search_words(query);
    if words.is_empty() {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let mut out: Vec<(u8, usize, Song)> = Vec::new();
    for s in sources.iter().flat_map(|l| l.iter()) {
        if !seen.insert(s.id.as_str()) {
            continue;
        }
        let title = logic::fold(&s.title);
        let rest = logic::fold(&format!(
            "{} {}",
            s.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(" "),
            s.album_name.as_deref().unwrap_or("")
        ));
        if !words.iter().all(|w| title.contains(w.as_str()) || rest.contains(w.as_str())) {
            continue;
        }
        let local = !(s.is_local() || offline(s)) as u8;
        let in_title = !words.iter().all(|w| title.contains(w.as_str())) as usize;
        out.push((local, in_title, s.clone()));
    }
    // Stable: keeps the library order inside each group.
    out.sort_by_key(|(l, t, _)| (*l, *t));
    out.into_iter().map(|(_, _, s)| s).collect()
}

/// Is a finished download of `song` played instead of streaming it?
fn downloaded(song: &Song) -> bool {
    !song.is_local() && crate::downloads::offline_file(song).is_some()
}

/// The library matches of `q`, cached in `st`.
pub fn offline_matches(st: &mut SearchState, q: &str, library: &[&Arc<Vec<Song>>]) -> Arc<Vec<Song>> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    q.hash(&mut h);
    for l in library {
        (Arc::as_ptr(l) as usize, l.len()).hash(&mut h);
    }
    let key = h.finish();
    if let Some((k, v)) = &st.offline
        && *k == key
    {
        return v.clone();
    }
    // Finished downloads are searched too (they may not be library songs).
    let done: Vec<Song> = crate::downloads::snapshot()
        .1
        .into_iter()
        .filter(|i| i.status == crate::downloads::Status::Done)
        .map(|i| i.song)
        .collect();
    let mut sources: Vec<&[Song]> = library.iter().map(|l| l.as_slice()).collect();
    sources.push(&done);
    let v = Arc::new(library_matches(q, &sources, downloaded));
    st.offline = Some((key, v.clone()));
    v
}

// ---------------------------------------------------------------------------
// The page
// ---------------------------------------------------------------------------

/// What the library holds, for offline matches.
pub struct Library<'a> {
    pub songs: [&'a Arc<Vec<Song>>; 3],
    pub albums: &'a [AlbumEntry],
    pub artists: &'a [ArtistEntry],
    pub playlists: &'a [Playlist],
}

/// Everything the page reads besides its own state.
pub struct Env<'a> {
    pub history: &'a [String],
    pub library: Library<'a>,
    pub moods: Option<&'a Slot<Vec<MoodGroup>>>,
    /// Page colour (bar scrims fade into it).
    pub bg: Color32,
    /// Settings → Animation speed.
    pub speed: f32,
    /// `Route::SearchResults`' query (`None` on the search page).
    pub results_for: Option<&'a str>,
}

/// Screenshot runs: scroll the page this far (f32 bits; 0 = leave it).
pub static SHOT_SCROLL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Space above the title (the app's back / forward row is right above).
const CLEARANCE: f32 = 4.0;
const CHIPS_H: f32 = 34.0;

/// A wide window uses the tablet layout (the same width the settings switch at).
pub fn is_wide(width: f32) -> bool {
    crate::pages::settings::is_wide(width)
}

/// The left pane's width on a wide window (`searchPaneWidth`).
pub fn pane_width(width: f32) -> f32 {
    (width * 0.4).clamp(300.0, 420.0)
}

fn collapse_ease(t: f32) -> f32 {
    motion::cubic_bezier(0.57, 0.53, 0.0, 1.0, t)
}

/// 0 → 1 as the title collapses into the field: scrolled past 24 px it
/// collapses, back under 6 px it opens again (latched between), eased over
/// 900 ms so it finishes even after the scroll stops.
fn collapse(ui: &Ui, id: Id, offset: f32) -> f32 {
    let latch = id.with("latch");
    let was: bool = ui.ctx().data(|d| d.get_temp(latch)).unwrap_or(false);
    let now = if offset > 24.0 {
        true
    } else if offset < 6.0 {
        false
    } else {
        was
    };
    ui.ctx().data_mut(|d| d.insert_temp(latch, now));
    eased(ui, id, now)
}

fn eased(ui: &Ui, id: Id, on: bool) -> f32 {
    if motion::enabled() { ui.ctx().animate_bool_with_time_and_easing(id, on, 0.9, collapse_ease) } else if on { 1.0 } else { 0.0 }
}

fn last_offset(ui: &Ui, id: Id) -> f32 {
    ui.ctx().data(|d| d.get_temp::<f32>(id.with("offset"))).unwrap_or(0.0)
}

/// A scrolling column filling `rect`, its content starting `top` px down
/// (under the bar). Remembers the offset for the bar's collapse.
fn scroller(ui: &mut Ui, rect: Rect, id: Id, top: f32, alpha: f32, body: impl FnOnce(&mut Ui)) {
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).id_salt(id));
    if alpha < 1.0 {
        child.multiply_opacity(alpha);
    }
    let mut area = egui::ScrollArea::vertical().id_salt(id.with("scroll")).auto_shrink([false, false]);
    let shot = f32::from_bits(SHOT_SCROLL.load(std::sync::atomic::Ordering::Relaxed));
    if shot > 0.0 {
        area = area.vertical_scroll_offset(shot);
    }
    let out = area.show(&mut child, |ui| {
        ui.set_max_width(rect.width() - 10.0);
        ui.add_space(top);
        body(ui);
        ui.add_space(24.0);
    });
    let off = out.state.clamped_offset().y;
    ui.ctx().data_mut(|d| d.insert_temp(id.with("offset"), off));
}

struct BarOut {
    field: view::FieldOut,
}

/// The top bar (`SearchGlassTopBar`): the title fades, shrinks and rises as
/// `p` goes to 1 while the field moves up into its place; a scrim of the page
/// colour fades in behind so scrolled content stays readable.
#[allow(clippy::too_many_arguments)]
fn bar(ui: &mut Ui, st: &mut SearchState, area: Rect, p: f32, bg: Color32, title: bool, leading: Option<Icon>, focused_look: bool, chips: Option<&mut Filter>, placeholder: &str) -> BarOut {
    let travel = if title { view::TITLE_BLOCK } else { 0.0 };
    let top = area.top() + CLEARANCE;
    let field_y = top + travel - p * travel;
    let extra = if chips.is_some() { 16.0 + CHIPS_H } else { 0.0 };
    let bottom = field_y + view::FIELD_H + extra + 20.0;
    // Scrim, then a blocker so clicks on the bar don't reach rows under it.
    let bar_rect = Rect::from_min_max(area.min, pos2(area.right(), bottom));
    view::scrim(ui, bar_rect, bg, if title { p } else { 1.0 });
    ui.interact(Rect::from_min_max(area.min, pos2(area.right(), bottom - 12.0)), ui.scope_id().with("search_bar_block"), Sense::hover());
    if title {
        let a = (1.0 - p * 1.6).clamp(0.0, 1.0);
        if a > 0.0 {
            let size = 34.0 * (1.0 - p * 0.18);
            let font = crate::ui::theme::heading(ui.ctx(), size);
            let g = ui.painter().layout_no_wrap(tr("Search").to_owned(), font, view::PRIMARY);
            let cy = top + view::TITLE_BLOCK / 2.0 - p * travel;
            ui.painter().galley(pos2(area.left() + view::PAD, cy - g.size().y / 2.0), g, view::PRIMARY.gamma_multiply(a));
        }
    }
    let frect = Rect::from_min_size(pos2(area.left() + view::PAD, field_y), vec2(area.width() - 2.0 * view::PAD, view::FIELD_H));
    let id = Id::unique("mochy_search_field");
    let field = view::field(ui, frect, id, &mut st.query, placeholder, focused_look, leading);
    if st.focus_request {
        st.focus_request = false;
        field.resp.request_focus();
    } else if std::mem::take(&mut st.blur_field) {
        field.resp.surrender_focus();
    }
    if let Some(f) = chips {
        let labels: Vec<&str> = Filter::ALL.iter().map(|f| f.label()).collect();
        let sel = Filter::ALL.iter().position(|x| x == f).unwrap_or(0);
        let crect = Rect::from_min_size(pos2(area.left(), frect.bottom() + 16.0), vec2(area.width(), CHIPS_H));
        let mut cu = ui.new_child(UiBuilder::new().max_rect(crect).id_salt("search_chips_row"));
        if let Some(i) = view::chips(&mut cu, Id::unique("search_chips"), &labels, sel) {
            *f = Filter::ALL[i];
        }
    }
    BarOut { field }
}

/// Field events shared by the layouts.
fn field_events(ui: &Ui, st: &mut SearchState, out: &view::FieldOut, ev: &mut Vec<SearchEvent>) {
    if out.resp.changed() || out.cleared {
        st.edited();
    }
    if out.submitted {
        ev.push(SearchEvent::Submit(st.query.trim().to_owned()));
    }
    if (out.resp.has_focus() || out.resp.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        out.resp.surrender_focus();
        st.active = false;
    }
}

pub fn show(ui: &mut Ui, cx: &mut Ctx, st: &mut SearchState, env: &Env) -> Vec<SearchEvent> {
    let full = ui.available_rect_before_wrap();
    let mut ev = Vec::new();
    if is_wide(full.width()) {
        wide(ui, cx, st, env, full, &mut ev);
    } else {
        narrow(ui, cx, st, env, full, &mut ev);
    }
    ui.advance_cursor_after_rect(full);
    ev
}

/// Phone layout: the page with tiles / typing view, or the results.
fn narrow(ui: &mut Ui, cx: &mut Ctx, st: &mut SearchState, env: &Env, full: Rect, ev: &mut Vec<SearchEvent>) {
    let bar_full = CLEARANCE + view::TITLE_BLOCK + view::FIELD_H + 24.0;
    if let Some(q) = env.results_for {
        let id = Id::unique(("search_results_narrow", q, st.scroll_gen));
        let p = collapse(ui, id.with("collapse"), last_offset(ui, id));
        let top = bar_full + 16.0 + CHIPS_H + 8.0;
        let cols = if full.width() >= 600.0 { 2 } else { 1 };
        scroller(ui, full, id, top, 1.0, |ui| content::results(ui, cx, st, env, cols, ev));
        let mut filter = st.filter;
        let bar_area = full.with_max_x(full.right() - 10.0);
        let out = bar(ui, st, bar_area, p, env.bg, true, Some(Icon::Back), false, Some(&mut filter), tr("Search for any tracks, albums, lyrics…"));
        set_filter(st, filter);
        if out.field.leading_clicked {
            ev.push(SearchEvent::Back);
        }
        let mut sub = Vec::new();
        field_events(ui, st, &out.field, &mut sub);
        for e in sub {
            match e {
                // Searching the same words again does nothing (Android).
                SearchEvent::Submit(t) if st.submitted.as_deref() == Some(t.as_str()) => {}
                e => ev.push(e),
            }
        }
        return;
    }

    // The search page: tiles, and the typing view over them.
    let active_t = eased(ui, Id::unique("search_active"), st.active);
    let browse_id = Id::unique("search_browse");
    let active_id = Id::unique("search_typing");
    let p = collapse(ui, browse_id.with("collapse"), last_offset(ui, browse_id)).max(active_t);
    let cols = if full.width() >= 760.0 { 3 } else { 2 };
    let draw_browse = |ui: &mut Ui, cx: &mut Ctx, st: &mut SearchState| {
        if active_t < 0.995 {
            scroller(ui, full, browse_id, bar_full + 4.0, 1.0 - active_t, |ui| content::browse(ui, cx, st, env, cols));
        }
    };
    let mut typing_ev = Vec::new();
    let mut draw_active = |ui: &mut Ui, cx: &mut Ctx, st: &mut SearchState| {
        if active_t > 0.005 {
            let top = CLEARANCE + view::FIELD_H + 24.0;
            scroller(ui, full, active_id, top, active_t, |ui| content::typing(ui, cx, st, env, &mut typing_ev));
        }
    };
    // The one being shown is drawn last, so it takes the clicks.
    if st.active {
        draw_browse(ui, cx, st);
        draw_active(ui, cx, st);
    } else {
        draw_active(ui, cx, st);
        draw_browse(ui, cx, st);
    }
    ev.extend(typing_ev);
    let leading = st.active.then_some(Icon::Back);
    let out = bar(ui, st, full.with_max_x(full.right() - 10.0), p, env.bg, true, leading, st.active, None, tr("Search for tracks, albums, lyrics…"));
    if out.field.resp.gained_focus() || out.field.resp.has_focus() {
        st.active = true;
    }
    if out.field.leading_clicked {
        st.active = false;
        out.field.resp.surrender_focus();
    }
    field_events(ui, st, &out.field, ev);
}

/// Tablet layout: the field and its history in a pane at the left, the
/// tiles or the results beside it (`SearchSidePane`).
fn wide(ui: &mut Ui, cx: &mut Ctx, st: &mut SearchState, env: &Env, full: Rect, ev: &mut Vec<SearchEvent>) {
    let pw = pane_width(full.width());
    let pane = Rect::from_min_size(full.min, vec2(pw, full.height()));
    let pane_id = Id::unique("search_pane");
    let p = collapse(ui, pane_id.with("collapse"), last_offset(ui, pane_id));
    let bar_full = CLEARANCE + view::TITLE_BLOCK + view::FIELD_H + 24.0;
    scroller(ui, pane, pane_id, bar_full, 1.0, |ui| content::typing(ui, cx, st, env, ev));
    let out = bar(ui, st, pane.with_max_x(pane.right() - 10.0), p, env.bg, true, None, true, None, tr("Search for tracks, albums, lyrics…"));
    field_events(ui, st, &out.field, ev);
    // A hairline between the pane and the page beside it, like the settings list's.
    ui.painter().vline(pane.right() + 6.0, full.y_range(), Stroke::new(0.8, Color32::from_white_alpha(26)));

    let right = Rect::from_min_max(pos2(pane.right() + 24.0, full.top()), full.max);
    let key = match env.results_for {
        Some(q) => format!("results:{q}"),
        None => "browse".to_owned(),
    };
    st.pane.track(ui.ctx(), &key, || Some(Kind::Slide { dir: if env.results_for.is_some() { 1.0 } else { -1.0 } }));
    let frame = st.pane.frame(ui.ctx(), right.width(), env.speed);
    let mut ru = ui.new_child(UiBuilder::new().max_rect(right).id_salt("search_right"));
    motion::apply(&mut ru, right.expand2(vec2(0.0, 0.0)), frame, |ui| {
        if let Some(q) = env.results_for {
            let id = Id::unique(("search_results_wide", q, st.scroll_gen));
            let cols = if right.width() >= 600.0 { 2 } else { 1 };
            scroller(ui, right, id, CLEARANCE + CHIPS_H + 18.0, 1.0, |ui| content::results(ui, cx, st, env, cols, ev));
            // Only the kinds of result sit over the list (the field is in the pane).
            let band = Rect::from_min_max(right.min, pos2(right.right(), right.top() + CLEARANCE + CHIPS_H + 18.0));
            view::scrim(ui, band.expand2(vec2(0.0, 0.0)).with_max_y(band.bottom() + 10.0), env.bg, 1.0);
            ui.interact(band, ui.scope_id().with("chips_block"), Sense::hover());
            let labels: Vec<&str> = Filter::ALL.iter().map(|f| f.label()).collect();
            let sel = Filter::ALL.iter().position(|x| *x == st.filter).unwrap_or(0);
            let crect = Rect::from_min_size(pos2(right.left() - view::PAD, right.top() + CLEARANCE + 6.0), vec2(right.width() + view::PAD, CHIPS_H));
            let mut cu = ui.new_child(UiBuilder::new().max_rect(crect).id_salt("search_chips_wide"));
            if let Some(i) = view::chips(&mut cu, Id::unique("search_chips"), &labels, sel) {
                set_filter(st, Filter::ALL[i]);
            }
        } else {
            let cols = if right.width() >= 640.0 { 3 } else { 2 };
            scroller(ui, right, Id::unique("search_browse_wide"), CLEARANCE + 14.0, 1.0, |ui| content::browse(ui, cx, st, env, cols));
        }
    });
}

/// Pick a filter; the list starts from the top (Android `scrollToItem(0)`).
fn set_filter(st: &mut SearchState, f: Filter) {
    if st.filter != f {
        st.filter = f;
        st.scroll_gen += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_search_finds_library_songs_local_first() {
        use mochy_core::models::ArtistRef;
        let song = |id: &str, title: &str, artist: &str| Song { artists: vec![ArtistRef::new(artist)], ..Song::remote(id, title) };
        let local = Song { local_path: Some("C:/m/lac troi.mp3".into()), video_id: None, ..song("f1", "Lạc Trôi (Live)", "Sơn Tùng") };
        let library = vec![song("v1", "Lạc Trôi", "Sơn Tùng M-TP"), song("v2", "Nơi Này Có Anh", "Sơn Tùng M-TP"), song("v3", "Other", "Lạc Trôi Band")];
        let liked = vec![song("v1", "Lạc Trôi", "Sơn Tùng M-TP"), song("v4", "Downloaded lạc trôi", "X")];
        let downloaded = |s: &Song| s.id == "v4";
        let ids = |v: Vec<Song>| v.into_iter().map(|s| s.id).collect::<Vec<_>>();
        let found = library_matches("lạc trôi", &[&library, &liked, std::slice::from_ref(&local)], downloaded);
        // Plays-from-disk first (download, local file), then title matches, then artist matches; no duplicates.
        assert_eq!(ids(found), ["v4", "f1", "v1", "v3"]);
        // Every word must match somewhere (title / artist / album), accents or not.
        assert_eq!(ids(library_matches("son anh", &[&library], |_| false)), ["v2"]);
        assert!(library_matches("   ", &[&library], |_| false).is_empty());
        assert!(library_matches("nothing like this", &[&library], |_| false).is_empty());
    }

    #[test]
    fn suggestions_wait_for_the_pause_but_links_go_at_once() {
        let mut st = SearchState { query: "son tung".into(), ..Default::default() };
        st.edited();
        assert_eq!(st.due_suggestions(), None, "still typing");
        st.edited_at = Some(Instant::now() - SUGGEST_DEBOUNCE);
        assert_eq!(st.due_suggestions().as_deref(), Some("son tung"));
        assert_eq!(st.due_suggestions(), None, "asked once");
        st.query = "https://youtu.be/7wtfhZwyrcc".into();
        st.edited();
        assert_eq!(st.due_suggestions().as_deref(), Some("https://youtu.be/7wtfhZwyrcc"));
        // Clearing the field drops what was shown.
        st.suggestions = vec!["x".into()];
        st.query.clear();
        st.edited();
        assert!(st.suggestions.is_empty() && st.due_suggestions().is_none());
    }

    #[test]
    fn answers_for_old_queries_are_dropped_and_pages_append() {
        use mochy_core::models::Song;
        let song = |id: &str| ShelfItem::Song(Song::remote(id, id));
        let mut st = SearchState::default();
        st.begin("believer");
        st.on_msg(SearchMsg::Summary { query: "other".into(), result: Ok(vec![]) });
        assert!(matches!(st.summary, Some(LoadState::Loading)));
        st.on_msg(SearchMsg::Summary { query: "believer".into(), result: Ok(vec![]) });
        assert!(matches!(st.summary, Some(LoadState::Ready(_))));

        let page = |ids: &[&str], next: Option<&str>| SearchPage { items: ids.iter().map(|i| song(i)).collect(), bylines: vec![None; ids.len()], next: next.map(str::to_owned) };
        st.on_msg(SearchMsg::Page { query: "believer".into(), filter: Filter::Music, more: false, result: Ok(page(&["a", "b"], Some("t"))) });
        st.on_msg(SearchMsg::Page { query: "believer".into(), filter: Filter::Music, more: true, result: Ok(page(&["b", "c"], None)) });
        let p = &st.pages[&Filter::Music];
        assert_eq!(p.entries.iter().map(|e| e.id()).collect::<Vec<_>>(), ["a", "b", "c"]);
        assert!(p.next.is_none());
        // A failed next page stops paging instead of showing an error.
        st.pages.get_mut(&Filter::Music).unwrap().next = Some("t2".into());
        st.on_msg(SearchMsg::Page { query: "believer".into(), filter: Filter::Music, more: true, result: Err("x".into()) });
        let p = &st.pages[&Filter::Music];
        assert!(p.error.is_none() && p.next.is_none() && p.entries.len() == 3);
        // A new search starts clean.
        st.begin("lac troi");
        assert!(st.pages.is_empty() && st.filter == Filter::All);
    }

    #[test]
    fn filters_map_to_youtube_params_in_android_order() {
        use mochy_innertube::search_filters as f;
        let labels: Vec<Option<&str>> = Filter::ALL.iter().map(|x| x.params()).collect();
        assert_eq!(labels, [None, Some(f::SONG), Some(f::ARTIST), Some(f::VIDEO), Some(f::ALBUM), Some(f::COMMUNITY_PLAYLIST), Some(f::FEATURED_PLAYLIST)]);
    }
}
