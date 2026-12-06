//! What the search page lists: the category tiles (`SearchBrowseContent`),
//! the typing view (`SearchActiveContent` + recent searches), the results
//! (`OnlineSearchResult`) and the library results when YouTube can't be
//! reached (`LocalSearchScreen`).

use std::sync::Arc;

use egui::{Id, Rect, Sense, Ui, pos2, vec2};
use mochy_core::models::{ShelfItem, Song};

use super::logic::{self, Entry, RecentKind};
use super::view::{self, DOT, PAD, PRIMARY, SECONDARY};
use super::{Env, Filter, LocalFilter, SearchEvent, SearchState};
use crate::actions::{Action, Ctx, LoadState};
use crate::browse::{BrowseAction, Slot};
use crate::nav::Route;
use crate::ui::i18n::{self, tr};
use crate::widgets::icons::Icon;
use crate::widgets::{self, RowOpts, menus};

// ---------------------------------------------------------------------------
// Opening results
// ---------------------------------------------------------------------------

/// Open a result like Android: a song plays with its radio (or pauses /
/// resumes when it is the one playing), the rest open their page. Kept in
/// recent searches when `remember`.
pub fn open(cx: &mut Ctx, st: &mut SearchState, e: &Entry, remember: bool) {
    if remember {
        st.remember(e);
    }
    match &e.item {
        ShelfItem::Song(s) => {
            if cx.current_id == Some(s.id.as_str()) {
                cx.act(Action::Toggle);
            } else {
                cx.act(Action::PlaySong(s.clone()));
            }
        }
        ShelfItem::Album(a) => cx.act(Action::Navigate(Route::Album(a.id.clone()))),
        ShelfItem::Artist(a) => cx.act(Action::Navigate(Route::Artist(a.id.clone()))),
        ShelfItem::Playlist(p) => cx.act(Action::Navigate(menus::playlist_route(p))),
    }
}

/// The item's menu (the Android long-press menus).
pub fn menu(ui: &mut Ui, cx: &mut Ctx, e: &Entry) {
    match &e.item {
        ShelfItem::Song(s) => {
            widgets::song_menu(ui, cx, s, None);
            menus::song_menu_extra(ui, cx, s, &RowOpts::default());
        }
        ShelfItem::Album(a) => menus::album_menu(ui, cx, a, &[]),
        ShelfItem::Artist(a) => menus::artist_menu(ui, cx, a),
        ShelfItem::Playlist(p) => menus::playlist_menu(ui, cx, p),
    }
}

fn is_active(cx: &Ctx, e: &Entry) -> bool {
    matches!(&e.item, ShelfItem::Song(s) if cx.current_id == Some(s.id.as_str()))
}

/// A result row with its menu (dots and right click) and click.
fn result_row(ui: &mut Ui, cx: &mut Ctx, st: &mut SearchState, id: Id, e: &Entry, rule: bool) {
    let sub = view::result_subtitle(e);
    let out = view::item_row(ui, cx, id, e, 46.0, is_active(cx, e), &sub, true, rule);
    if out.resp.clicked() {
        open(cx, st, e, true);
    }
    if let Some(d) = &out.dots {
        egui::Popup::menu(d).show(|ui| menu(ui, cx, e));
    }
    out.resp.context_menu(|ui| menu(ui, cx, e));
}

/// Rows `cols` to a line (wide panes show two, so rows aren't mostly empty).
fn result_rows(ui: &mut Ui, cx: &mut Ctx, st: &mut SearchState, salt: &str, entries: &[Entry], cols: usize) {
    let cols = cols.max(1);
    for (ci, chunk) in entries.chunks(cols).enumerate() {
        if cols == 1 {
            result_row(ui, cx, st, Id::unique((salt, ci, chunk[0].id())), &chunk[0], true);
            continue;
        }
        let w = ui.available_width();
        let cw = (w - 8.0 * (cols - 1) as f32) / cols as f32;
        let h = 46.0 + 16.0 + 1.0;
        let (line, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        for (k, e) in chunk.iter().enumerate() {
            let r = Rect::from_min_size(pos2(line.left() + k as f32 * (cw + 8.0), line.top()), vec2(cw, h));
            let mut cu = ui.new_child(egui::UiBuilder::new().max_rect(r).id_salt((salt, ci, k)));
            result_row(&mut cu, cx, st, Id::unique((salt, e.id())), e, true);
        }
    }
}

/// Results fade in and rise 20 px over 160 ms when they arrive. `slot`
/// names the place (tiles, typing view, results); `key` what is shown there.
fn arrive(ui: &mut Ui, slot: &str, key: &str, body: impl FnOnce(&mut Ui)) {
    let id = Id::unique(("search_arrive", slot));
    let now = ui.input(|i| i.time);
    let (k, start): (String, f64) = ui.ctx().data(|d| d.get_temp(id)).unwrap_or_default();
    let start = if k != key {
        ui.ctx().data_mut(|d| d.insert_temp(id, (key.to_owned(), now)));
        now
    } else {
        start
    };
    let t = (now - start) as f32;
    if !crate::ui::motion::enabled() || t >= 0.16 {
        body(ui);
        return;
    }
    let e = crate::ui::motion::fast_out_slow_in(t / 0.16);
    let frame = crate::ui::motion::Frame { offset: vec2(0.0, 20.0 * (1.0 - e)), scale: 1.0, alpha: e };
    let clip = ui.clip_rect();
    crate::ui::motion::apply(ui, clip, Some(frame), body);
    crate::ui::pace::transition(ui.ctx());
}

// ---------------------------------------------------------------------------
// Category tiles
// ---------------------------------------------------------------------------

/// Mood & genre tiles, `cols` to a row, under their group titles.
pub fn browse(ui: &mut Ui, cx: &mut Ctx, st: &mut SearchState, env: &Env, cols: usize) {
    match env.moods {
        None | Some(Slot::Loading) => view::loading_dots(ui, 220.0),
        Some(Slot::Failed(e)) => {
            ui.add_space(8.0);
            if widgets::error_box(ui, e) {
                cx.act(Action::Browse(BrowseAction::Retry("moods".into())));
            }
        }
        Some(Slot::Ready(groups)) => {
            arrive(ui, "browse", "moods", |ui| {
                for (gi, g) in groups.iter().enumerate() {
                    view::section_header(ui, &g.title, true, false, true);
                    for (ri, row) in g.items.chunks(cols).enumerate() {
                        let w = ui.available_width() - 2.0 * PAD;
                        let tw = ((w - 10.0 * (cols - 1) as f32) / cols as f32).floor();
                        ui.horizontal(|ui| {
                            ui.add_space(PAD);
                            ui.spacing_mut().item_spacing.x = 10.0;
                            for (k, m) in row.iter().enumerate() {
                                // Covers are asked for once a tile is on screen.
                                let visible = ui.is_rect_visible(Rect::from_min_size(ui.cursor().min, vec2(tw, 76.0)));
                                let covers = if visible { st.want_covers(&m.endpoint) } else { st.covers.get(&super::cover_key(&m.endpoint)).cloned().unwrap_or_default() };
                                let id = Id::unique(("mood_tile", gi, ri, k));
                                if view::mood_tile(ui, cx, id, &m.title, m.color, &covers, tw).clicked() {
                                    cx.act(Action::Navigate(crate::browse::route_for_endpoint(&m.endpoint)));
                                }
                            }
                        });
                        ui.add_space(10.0);
                    }
                    ui.add_space(22.0);
                }
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Typing view
// ---------------------------------------------------------------------------

/// Put `text` in the field to keep typing (the ↖ glyph).
fn fill(st: &mut SearchState, text: &str) {
    st.query = text.to_owned();
    st.edited();
    st.focus_request = true;
}

/// The typing view: recent searches and history while empty; history
/// matches, suggestions and top matches while typing.
pub fn typing(ui: &mut Ui, cx: &mut Ctx, st: &mut SearchState, env: &Env, ev: &mut Vec<SearchEvent>) {
    let q = st.query.trim().to_owned();
    if q.is_empty() {
        recent_searches(ui, cx, st);
        if !env.history.is_empty() {
            view::section_header(ui, tr("Search history"), true, !st.recent.items.is_empty(), false);
            for h in env.history.iter().take(30) {
                let out = view::simple_row(ui, Id::unique(("history", h)), h, Some(Icon::History), false, &[Icon::Close, Icon::ArrowUpLeft]);
                match out.glyph {
                    Some(0) => ev.push(SearchEvent::DeleteHistory(h.clone())),
                    Some(_) => fill(st, h),
                    None if out.clicked => ev.push(SearchEvent::Submit(h.clone())),
                    None => {}
                }
            }
        }
        if env.history.is_empty() && st.recent.items.is_empty() {
            view::note(ui, tr("Your searches will show up here"), 120.0);
        }
        return;
    }

    let history = logic::history_matches(env.history, &q);
    for h in &history {
        let out = view::simple_row(ui, Id::unique(("history_match", h)), h, Some(Icon::History), false, &[Icon::Close, Icon::ArrowUpLeft]);
        match out.glyph {
            Some(0) => ev.push(SearchEvent::DeleteHistory(h.clone())),
            Some(_) => fill(st, h),
            None if out.clicked => ev.push(SearchEvent::Submit(h.clone())),
            None => {}
        }
    }
    let fresh = st.suggestions_for == q;
    let suggestions = if fresh { logic::fresh_suggestions(&st.suggestions, &history) } else { Vec::new() };
    let link: Option<Option<Entry>> = st.link.as_ref().filter(|(lq, _)| *lq == q).map(|(_, e)| e.clone());
    let from_link = matches!(link, Some(Some(_)));
    let mut items: Vec<Entry> = Vec::new();
    if let Some(Some(e)) = &link {
        items.push(e.clone());
    }
    if fresh {
        items.extend(st.suggestion_items.iter().filter(|e| !items.iter().any(|x| x.id() == e.id())).cloned().collect::<Vec<_>>());
    }
    // Offline: the library is all there is to search.
    let offline = fresh && st.suggest_failed;
    let library: Vec<Song> = if offline {
        let list = super::offline_matches(st, &q, &env.library.songs);
        list.iter().take(8).cloned().collect()
    } else {
        Vec::new()
    };

    arrive(ui, "typing", &st.suggestions_for.clone(), |ui| {
        if !suggestions.is_empty() {
            if !history.is_empty() {
                ui.add_space(10.0);
            }
            view::section_header(ui, tr("Suggestions"), true, !history.is_empty(), false);
            for s in &suggestions {
                let out = view::simple_row(ui, Id::unique(("suggestion", s)), s, None, true, &[Icon::ArrowUpLeft]);
                if out.glyph.is_some() {
                    fill(st, s);
                } else if out.clicked {
                    ev.push(SearchEvent::Submit(s.clone()));
                }
            }
        }
        if !items.is_empty() {
            ui.add_space(10.0);
            view::section_header(ui, if from_link { tr("From link") } else { tr("Top result") }, true, true, false);
            for (i, e) in items.iter().enumerate() {
                let sub = typing_subtitle(e);
                let out = view::item_row(ui, cx, Id::unique(("typing_item", i, e.id())), e, 44.0, is_active(cx, e), &sub, false, false);
                if out.resp.clicked() {
                    open(cx, st, e, false);
                }
                out.resp.context_menu(|ui| menu(ui, cx, e));
            }
        }
        if !library.is_empty() {
            view::section_header(ui, tr("From your library"), true, true, false);
            let list = Arc::new(library.clone());
            for i in 0..list.len() {
                widgets::song_row(ui, cx, &list, i, RowOpts::default());
            }
        }
    });
    if suggestions.is_empty() && items.is_empty() && library.is_empty() && history.is_empty() {
        if offline {
            view::note(ui, tr("Offline: nothing in your library matches"), 180.0);
        } else {
            view::loading_dots(ui, 180.0);
        }
    }
}

/// Subtitle of a top match in the typing view (`SuggestionResultRow`).
fn typing_subtitle(e: &Entry) -> String {
    match &e.item {
        ShelfItem::Song(_) => e.byline().unwrap_or_default(),
        ShelfItem::Artist(_) => tr("Artist").into(),
        item => {
            let mut s = view::kind_label(item).to_owned();
            if let Some(b) = e.byline() {
                s.push_str(DOT);
                s.push_str(&b);
            }
            s
        }
    }
}

/// "Recent searches": a header with Clear, then each one with its cover,
/// what it is and an × (`recentSearchItems`).
fn recent_searches(ui: &mut Ui, cx: &mut Ctx, st: &mut SearchState) {
    if st.recent.items.is_empty() {
        return;
    }
    let head = view::header_text(ui, tr("Recent searches"), true);
    let clear_g = widgets::galley_trunc(ui, tr("Clear"), egui::FontId::proportional(14.0), SECONDARY, 120.0);
    let cr = Rect::from_center_size(pos2(head.right() - PAD - clear_g.size().x / 2.0 - 10.0, head.center().y), clear_g.size() + vec2(20.0, 10.0));
    let c = ui.interact(cr, Id::unique("recent_clear"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    if c.hovered() {
        ui.painter().rect_filled(cr, cr.height() / 2.0, egui::Color32::from_white_alpha(14));
    }
    ui.painter().galley(cr.center() - clear_g.size() / 2.0, clear_g, if c.hovered() { PRIMARY } else { SECONDARY });
    ui.add_space(10.0);
    let clear = c.clicked();
    let mut remove = None;
    let mut open_it = None;
    for (i, r) in st.recent.items.iter().enumerate() {
        let byline = r.byline.clone().unwrap_or_default();
        let kind = match r.kind {
            RecentKind::Song if r.video => tr("Video"),
            RecentKind::Song => tr("Song"),
            RecentKind::Album => tr("Album"),
            RecentKind::Artist => tr("Artist"),
            RecentKind::Playlist => tr("Playlist"),
        };
        let sub = if byline.is_empty() || r.kind == RecentKind::Artist { kind.to_owned() } else { format!("{kind} · {byline}") };
        let item = match r.kind {
            RecentKind::Artist => ShelfItem::Artist(mochy_core::models::Artist { id: r.id.clone(), name: r.title.clone(), thumbnail_url: r.thumb.clone(), ..Default::default() }),
            _ => ShelfItem::Song(Song { thumbnail_url: r.thumb.clone(), ..Song::remote(r.id.clone(), r.title.clone()) }),
        };
        let e = Entry::new(item, None);
        let id = Id::unique(("recent", &r.id));
        let out = view::item_row(ui, cx, id, &e, 48.0, false, &sub, false, false);
        // The × at the end of the row.
        let xr = Rect::from_center_size(pos2(out.resp.rect.right() - 22.0, out.resp.rect.center().y), vec2(30.0, 30.0));
        let x = ui.interact(xr, id.with("x"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tr("Remove from recent searches"));
        if x.hovered() {
            ui.painter().circle_filled(xr.center(), 15.0, egui::Color32::from_white_alpha(18));
        }
        crate::widgets::icons::paint(ui.painter(), Rect::from_center_size(xr.center(), vec2(16.0, 16.0)), Icon::Close, if x.hovered() { PRIMARY } else { SECONDARY });
        if x.clicked() {
            remove = Some(r.id.clone());
        } else if out.resp.clicked() {
            open_it = Some(i);
        }
        if i == 9 {
            break;
        }
    }
    ui.add_space(16.0);
    if let Some(i) = open_it {
        let r = st.recent.items[i].clone();
        match r.kind {
            RecentKind::Song => {
                let s = r.song();
                if cx.current_id == Some(s.id.as_str()) {
                    cx.act(Action::Toggle);
                } else {
                    cx.act(Action::PlaySong(s));
                }
            }
            RecentKind::Album => cx.act(Action::Navigate(Route::Album(r.id.clone()))),
            RecentKind::Artist => cx.act(Action::Navigate(Route::Artist(r.id.clone()))),
            RecentKind::Playlist => cx.act(Action::Navigate(Route::Playlist(r.id.clone()))),
        }
        // Opened again: it moves to the top.
        st.reopen_recent(r);
    }
    if let Some(id) = remove {
        st.forget_recent(&id);
    }
    if clear {
        st.clear_recent();
    }
}

// ---------------------------------------------------------------------------
// Results
// ---------------------------------------------------------------------------

/// The results of the submitted query for the selected filter.
pub fn results(ui: &mut Ui, cx: &mut Ctx, st: &mut SearchState, env: &Env, cols: usize, ev: &mut Vec<SearchEvent>) {
    let _ = ev;
    let Some(q) = st.submitted.clone() else {
        view::loading_dots(ui, 220.0);
        return;
    };
    if st.filter == Filter::All {
        match st.summary.clone() {
            None | Some(LoadState::Loading) => view::loading_dots(ui, 220.0),
            Some(LoadState::Failed(e)) => {
                // Offline (or YouTube unreachable): what the library has.
                library_results(ui, cx, st, env, &q);
                ui.add_space(12.0);
                if widgets::error_box(ui, &e) {
                    st.want_retry = true;
                }
            }
            Some(LoadState::Ready(sections)) => {
                arrive(ui, "results", &format!("all:{q}"), |ui| summary(ui, cx, st, &q, &sections, cols));
            }
        }
        // Songs from song-source modules that are on (Settings → Modules).
        crate::modules::ui::search_section(ui, cx, Some(&q));
        return;
    }
    let filter = st.filter;
    let Some(page) = st.pages.get(&filter) else {
        view::loading_dots(ui, 220.0);
        return;
    };
    if let Some(e) = page.error.clone() {
        if widgets::error_box(ui, &e) {
            st.pages.remove(&filter);
        }
        return;
    }
    if page.loading {
        view::loading_dots(ui, 220.0);
        return;
    }
    if page.entries.is_empty() {
        view::note(ui, tr("No results"), 220.0);
        return;
    }
    let entries = page.entries.clone();
    let (has_more, loading_more) = (page.next.is_some(), page.loading_more);
    arrive(ui, "results", &format!("{filter:?}:{q}"), |ui| result_rows(ui, cx, st, &format!("{filter:?}"), &entries, cols));
    if (has_more || loading_more) && crate::widgets::shelves::load_more_sentinel(ui, loading_more) {
        st.want_more = true;
    }
}

/// "All": the top result card, then YouTube's sections (the first one as
/// "Exact matches"), without the top result repeated.
fn summary(ui: &mut Ui, cx: &mut Ctx, st: &mut SearchState, q: &str, sections: &[super::Section], cols: usize) {
    let all: Vec<Entry> = sections.iter().flat_map(|s| s.entries.iter().cloned()).collect();
    if all.is_empty() {
        view::note(ui, tr("No results"), 220.0);
        return;
    }
    let top = logic::pick_top_result(&all, q).map(|i| all[i].clone());
    if let Some(t) = &top {
        view::section_header(ui, tr("Top Results"), true, false, false);
        let playing_this = is_active(cx, t) && cx.playing;
        let out = view::top_card(ui, cx, Id::unique(("top_card", t.id())), t, playing_this);
        if out.play || out.resp.clicked() {
            open(cx, st, t, true);
        }
        out.resp.context_menu(|ui| menu(ui, cx, t));
        ui.add_space(22.0);
    }
    let mut rendered = false;
    for (i, s) in sections.iter().enumerate() {
        let rows: Vec<Entry> = s.entries.iter().filter(|e| top.as_ref().is_none_or(|t| t.id() != e.id())).cloned().collect();
        if rows.is_empty() {
            continue;
        }
        // A row's own rule already closes the section before.
        let title = if i == 0 { tr("Exact matches").to_owned() } else { section_title(&s.title) };
        view::section_header(ui, &title, true, !rendered, false);
        rendered = true;
        result_rows(ui, cx, st, &format!("sum{i}"), &rows, cols);
        ui.add_space(18.0);
    }
}

/// YouTube's English section names, in the app's language.
fn section_title(t: &str) -> String {
    match t {
        "Songs" => tr("Songs").into(),
        "Videos" => tr("Videos").into(),
        "Albums" => tr("Albums").into(),
        "Artists" => tr("Artists").into(),
        "Playlists" => tr("Playlists").into(),
        "Top result" => tr("Top result").into(),
        "Other results" => tr("Other results").into(),
        t => t.to_owned(),
    }
}

// ---------------------------------------------------------------------------
// Library results (offline)
// ---------------------------------------------------------------------------

/// What the library has for `q` (`LocalSearchScreen`): filter chips, then
/// songs, albums, artists and playlists — three of each under "All", with a
/// header that opens the full kind. Songs play as a list from this computer.
fn library_results(ui: &mut Ui, cx: &mut Ctx, st: &mut SearchState, env: &Env, q: &str) {
    let songs = super::offline_matches(st, q, &env.library.songs);
    let words = logic::search_words(q);
    let hit = |text: &str| {
        let f = logic::fold(text);
        !words.is_empty() && words.iter().all(|w| f.contains(w.as_str()))
    };
    let albums: Vec<_> = env.library.albums.iter().filter(|a| hit(&format!("{} {}", a.album.title, a.artists))).collect();
    let artists: Vec<_> = env.library.artists.iter().filter(|a| hit(&a.artist.name)).collect();
    let playlists: Vec<_> = env.library.playlists.iter().filter(|p| hit(&p.name)).collect();

    view::section_header(ui, tr("From your library"), true, false, false);
    ui.label(egui::RichText::new(tr("Downloaded songs and local files play from this computer.")).color(SECONDARY));
    ui.add_space(8.0);
    let labels: Vec<&str> = LocalFilter::ALL.iter().map(|f| f.label()).collect();
    let sel = LocalFilter::ALL.iter().position(|f| *f == st.local_filter).unwrap_or(0);
    if let Some(i) = view::chips(ui, Id::unique("search_local_chips"), &labels, sel) {
        st.local_filter = LocalFilter::ALL[i];
    }
    ui.add_space(10.0);
    if songs.is_empty() && albums.is_empty() && artists.is_empty() && playlists.is_empty() {
        view::note(ui, tr("No results found"), 120.0);
        return;
    }
    let all = st.local_filter == LocalFilter::All;
    let n = |len: usize| if all { len.min(3) } else { len };
    let header = |ui: &mut Ui, st: &mut SearchState, f: LocalFilter| {
        if !all {
            return;
        }
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.hovered() {
            ui.painter().rect_filled(r, 10.0, egui::Color32::from_white_alpha(8));
        }
        let g = widgets::galley_trunc(ui, f.label(), crate::ui::theme::subheading(ui.ctx(), 19.0), PRIMARY, r.width() - 60.0);
        ui.painter().galley(pos2(r.left() + PAD + 4.0, r.center().y - g.size().y / 2.0), g, PRIMARY);
        crate::widgets::icons::paint(ui.painter(), Rect::from_center_size(pos2(r.right() - 22.0, r.center().y), vec2(16.0, 16.0)), Icon::Forward, SECONDARY);
        if resp.clicked() {
            st.local_filter = f;
        }
    };
    if (all || st.local_filter == LocalFilter::Songs) && !songs.is_empty() {
        header(ui, st, LocalFilter::Songs);
        for i in 0..n(songs.len()) {
            widgets::song_row(ui, cx, &songs, i, RowOpts { show_album: true, ..Default::default() });
        }
        ui.add_space(8.0);
    }
    if (all || st.local_filter == LocalFilter::Albums) && !albums.is_empty() {
        header(ui, st, LocalFilter::Albums);
        for a in albums.iter().take(n(albums.len())) {
            let e = Entry::new(ShelfItem::Album(a.album.clone()), Some(a.artists.clone()));
            let sub = format!("{}{DOT}{}", tr("Album"), a.artists);
            if view::item_row(ui, cx, Id::unique(("lib_album", &a.album.id)), &e, 46.0, false, &sub, false, false).resp.clicked() {
                cx.act(Action::Navigate(Route::LibraryAlbum(a.album.id.clone())));
            }
        }
        ui.add_space(8.0);
    }
    if (all || st.local_filter == LocalFilter::Artists) && !artists.is_empty() {
        header(ui, st, LocalFilter::Artists);
        for a in artists.iter().take(n(artists.len())) {
            let e = Entry::new(ShelfItem::Artist(a.artist.clone()), None);
            let sub = format!("{}{DOT}{}", tr("Artist"), i18n::songs_count(a.song_count as usize));
            if view::item_row(ui, cx, Id::unique(("lib_artist", &a.artist.id)), &e, 46.0, false, &sub, false, false).resp.clicked() {
                cx.act(Action::Navigate(Route::LibraryArtist(a.artist.id.clone())));
            }
        }
        ui.add_space(8.0);
    }
    if (all || st.local_filter == LocalFilter::Playlists) && !playlists.is_empty() {
        header(ui, st, LocalFilter::Playlists);
        for p in playlists.iter().take(n(playlists.len())) {
            let e = Entry::new(ShelfItem::Playlist((*p).clone()), None);
            let sub = format!("{}{DOT}{}", tr("Playlist"), i18n::songs_count(p.song_count as usize));
            if view::item_row(ui, cx, Id::unique(("lib_playlist", &p.id)), &e, 46.0, false, &sub, false, false).resp.clicked() {
                cx.act(Action::Navigate(menus::playlist_route(p)));
            }
        }
    }
}
