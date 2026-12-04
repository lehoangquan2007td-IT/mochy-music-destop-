//! Album / artist / playlist (remote and local) detail pages.

use std::sync::Arc;

use egui::{Color32, CornerRadius, FontId, Rect, RichText, Sense, Ui, pos2, vec2};
use mochy_core::models::{Album, Artist, Playlist, Shelf, ShelfItem, Song};
use mochy_core::settings::PlaylistStyle;

use crate::actions::{Action, Ctx, LoadState};
use crate::images::{ImageSrc, LARGE_PX};
use crate::ui::i18n::{self, tr};
use crate::nav::Route;
use crate::widgets::{self, RowOpts, TEXT, TEXT_DIM, icons::Icon, menus, shelves};

/// What the page wants from the app.
pub enum DetailEvent {
    Retry,
}

#[allow(clippy::too_many_arguments)]
fn header(
    ui: &mut Ui,
    cx: &mut Ctx,
    src: Option<&ImageSrc>,
    round: bool,
    kind: &str,
    title: &str,
    sub: &str,
    desc: Option<&str>,
    songs: Option<&Arc<Vec<Song>>>,
    extra: impl FnOnce(&mut Ui, &mut Ctx),
) {
    // Settings → Customisation → Playlist styles; artists keep the classic
    // layout with their round picture.
    let style = if round { PlaylistStyle::Classic } else { crate::ui::customisation::playlist_style() };
    match style {
        PlaylistStyle::Classic => {
            ui.horizontal(|ui| {
                let size = 200.0;
                let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
                let tex = src.and_then(|s| cx.images.get(s, LARGE_PX));
                widgets::paint_artwork(ui, rect, tex.as_ref(), if round { size / 2.0 } else { cx.radius * 1.4 });
                ui.add_space(20.0);
                ui.vertical(|ui| {
                    ui.add_space(28.0);
                    ui.label(RichText::new(kind).size(13.0).color(TEXT_DIM));
                    ui.label(RichText::new(title).size(32.0).strong().color(TEXT));
                    if !sub.is_empty() {
                        ui.label(RichText::new(sub).size(14.0).color(TEXT_DIM));
                    }
                    description(ui, desc);
                    ui.add_space(12.0);
                    actions_row(ui, cx, songs, extra);
                });
            });
        }
        PlaylistStyle::Flow => {
            flow_banner(ui, cx, src, kind, title, sub);
            description(ui, desc);
            ui.add_space(12.0);
            actions_row(ui, cx, songs, extra);
        }
        PlaylistStyle::Minimal => {
            // No cover: a compact title over a soft wash of the theme colour.
            let w = ui.available_width();
            let wash = Rect::from_min_size(ui.cursor().min, vec2(w, 170.0));
            if ui.is_rect_visible(wash) {
                vertical_fade(ui.painter(), wash, cx.accent.gamma_multiply(0.28), Color32::TRANSPARENT);
            }
            ui.add_space(22.0);
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new(kind).size(12.5).color(TEXT_DIM));
                    ui.label(RichText::new(title).font(crate::ui::theme::heading(ui.ctx(), 26.0)).color(TEXT));
                    if !sub.is_empty() {
                        ui.label(RichText::new(sub).size(13.0).color(TEXT_DIM));
                    }
                    description(ui, desc);
                    ui.add_space(10.0);
                    actions_row(ui, cx, songs, extra);
                });
            });
        }
    }
    ui.add_space(18.0);
}

/// Playlist style "Flow": the cover as a wide banner fading to dark at its
/// foot, the title over it (Android `PlaylistStyle.FLOW`).
fn flow_banner(ui: &mut Ui, cx: &mut Ctx, src: Option<&ImageSrc>, kind: &str, title: &str, sub: &str) {
    let w = ui.available_width();
    let h = (w * 0.32).clamp(220.0, 340.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let radius = (cx.radius * 1.4).clamp(0.0, 40.0);
    let cr = CornerRadius::same(radius as u8);
    match src.and_then(|s| cx.images.get(s, LARGE_PX)) {
        Some(t) => {
            egui::Image::from_texture(&t).uv(widgets::cover_uv(t.size_vec2(), rect.size())).corner_radius(cr).paint_at(ui, rect);
        }
        None => {
            ui.painter().rect_filled(rect, cr, widgets::SURFACE_2);
        }
    }
    // Dark at the foot so the title reads; the last `radius` px are a rounded strip.
    let fade_top = rect.top() + rect.height() * 0.3;
    let foot = (rect.bottom() - radius).max(fade_top);
    let dark = Color32::from_black_alpha(215);
    vertical_fade(ui.painter(), Rect::from_min_max(pos2(rect.left(), fade_top), pos2(rect.right(), foot)), Color32::TRANSPARENT, dark);
    let strip = Rect::from_min_max(pos2(rect.left(), foot), rect.max);
    ui.painter().rect_filled(strip, CornerRadius { nw: 0, ne: 0, sw: radius as u8, se: radius as u8 }, dark);
    let max_w = rect.width() - 48.0;
    let x = rect.left() + 24.0;
    let mut y = rect.bottom() - 22.0;
    let line = |y: &mut f32, text: &str, font: FontId, color: Color32, gap: f32| {
        let g = widgets::galley_trunc(ui, text, font, color, max_w);
        *y -= g.size().y + gap;
        ui.painter().galley(pos2(x, *y), g, color);
    };
    if !sub.is_empty() {
        line(&mut y, sub, FontId::proportional(14.0), Color32::from_white_alpha(200), 0.0);
    }
    line(&mut y, title, crate::ui::theme::heading(ui.ctx(), 38.0), Color32::WHITE, 4.0);
    line(&mut y, kind, FontId::proportional(13.0), Color32::from_white_alpha(190), 2.0);
}

fn vertical_fade(p: &egui::Painter, r: Rect, top: Color32, bottom: Color32) {
    let mut m = egui::Mesh::default();
    m.colored_vertex(r.left_top(), top);
    m.colored_vertex(r.right_top(), top);
    m.colored_vertex(r.right_bottom(), bottom);
    m.colored_vertex(r.left_bottom(), bottom);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(egui::Shape::mesh(m));
}

fn description(ui: &mut Ui, desc: Option<&str>) {
    if let Some(d) = desc.filter(|d| !d.trim().is_empty()) {
        let short: String = d.chars().take(220).collect();
        ui.label(RichText::new(if d.chars().count() > 220 { format!("{short}…") } else { short }).size(12.5).color(TEXT_DIM))
            .on_hover_text(d);
    }
}

/// Play / shuffle / queue / download, then the page's own buttons.
fn actions_row(ui: &mut Ui, cx: &mut Ctx, songs: Option<&Arc<Vec<Song>>>, extra: impl FnOnce(&mut Ui, &mut Ctx)) {
    ui.horizontal(|ui| {
        if let Some(list) = songs.filter(|l| !l.is_empty()) {
            if widgets::accent_button(ui, Icon::Play, tr("Play"), cx.accent, true).clicked() {
                cx.act(Action::PlayList { songs: list.clone(), start: 0, shuffle: false });
            }
            if widgets::accent_button(ui, Icon::Shuffle, tr("Shuffle"), cx.accent, false).clicked() {
                cx.act(Action::PlayList { songs: list.clone(), start: 0, shuffle: true });
            }
            if widgets::accent_button(ui, Icon::Queue, tr("Add to queue"), cx.accent, false).clicked() {
                cx.act(Action::AddToQueue(list.as_ref().clone()));
            }
            crate::downloads::ui::download_all_button(ui, cx, list);
        }
        extra(ui, cx);
    });
}

fn total_duration(songs: &[Song]) -> String {
    let t: f64 = songs.iter().filter_map(|s| s.duration_secs).sum();
    if t <= 0.0 {
        return String::new();
    }
    let m = (t / 60.0).round() as u64;
    i18n::duration_label(m)
}

fn state_guard<T>(ui: &mut Ui, st: Option<&LoadState<T>>) -> Result<Arc<T>, Option<DetailEvent>> {
    match st {
        None | Some(LoadState::Loading) => {
            widgets::loading(ui, tr("Loading…"));
            Err(None)
        }
        Some(LoadState::Failed(e)) => Err(widgets::error_box(ui, e).then_some(DetailEvent::Retry)),
        Some(LoadState::Ready(v)) => Ok(v.clone()),
    }
}

pub fn album(ui: &mut Ui, cx: &mut Ctx, st: Option<&LoadState<(Album, Vec<Song>)>>, songs_arc: &mut Option<(String, Arc<Vec<Song>>)>) -> Option<DetailEvent> {
    let data = match state_guard(ui, st) {
        Ok(d) => d,
        Err(e) => return e,
    };
    let (al, songs) = data.as_ref();
    let list = cached_arc(songs_arc, &al.id, songs);
    let artists: Vec<String> = songs.first().map(|s| s.artists.iter().map(|a| a.name.clone()).collect()).unwrap_or_default();
    let mut sub = artists.join(", ");
    if let Some(y) = al.year {
        sub.push_str(&format!(" · {y}"));
    }
    sub.push_str(&format!(" · {}", i18n::songs_count(songs.len())));
    let d = total_duration(songs);
    if !d.is_empty() {
        sub.push_str(&format!(" · {d}"));
    }
    let src = al.thumbnail_url.clone().map(ImageSrc::Url);
    let album_artists: Vec<mochy_core::models::ArtistRef> = songs.first().map(|s| s.artists.clone()).unwrap_or_default();
    header(ui, cx, src.as_ref(), false, tr("Album"), &al.title, &sub, al.description.as_deref(), Some(&list), |ui, cx| {
        menus::save_button(ui, cx, menus::SaveTarget::Album(al, &album_artists));
        menus::more_button(ui, cx, |ui, cx| menus::album_menu(ui, cx, al, &album_artists));
    });
    widgets::song_list(ui, cx, &list, RowOpts { numbered: true, ..Default::default() });
    None
}

pub fn artist(ui: &mut Ui, cx: &mut Ctx, st: Option<&LoadState<(Artist, Vec<Shelf>)>>, songs_arc: &mut Option<(String, Arc<Vec<Song>>)>) -> Option<DetailEvent> {
    let data = match state_guard(ui, st) {
        Ok(d) => d,
        Err(e) => return e,
    };
    let (ar, shelves) = data.as_ref();
    // First all-song shelf = "Top songs".
    let top: Vec<Song> = shelves
        .iter()
        .find(|s| !s.items.is_empty() && s.items.iter().all(|i| matches!(i, ShelfItem::Song(_))))
        .map(|s| s.items.iter().filter_map(|i| if let ShelfItem::Song(s) = i { Some(s.clone()) } else { None }).collect())
        .unwrap_or_default();
    let list = cached_arc(songs_arc, &ar.id, &top);
    let src = ar.thumbnail_url.clone().map(ImageSrc::Url);
    let radio_seed = top.first().cloned();
    header(ui, cx, src.as_ref(), true, tr("Artist"), &ar.name, "", None, Some(&list), |ui, cx| {
        if let Some(seed) = radio_seed
            && widgets::accent_button(ui, Icon::Radio, tr("Radio"), cx.accent, false).clicked()
        {
            cx.act(Action::StartRadio(seed));
        }
        menus::save_button(ui, cx, menus::SaveTarget::Artist(ar));
        menus::more_button(ui, cx, |ui, cx| menus::artist_menu(ui, cx, ar));
    });
    let mut shown_top = false;
    for (i, shelf) in shelves.iter().enumerate() {
        if shelf.items.is_empty() {
            continue;
        }
        let all_songs = shelf.items.iter().all(|i| matches!(i, ShelfItem::Song(_)));
        if all_songs && !shown_top {
            shown_top = true;
            if shelves::section_header(ui, cx, &shelf.title, None, None, true) {
                cx.act(Action::Navigate(Route::ArtistMore { artist: ar.id.clone(), title: shelf.title.clone() }));
            }
            for idx in 0..list.len().min(10) {
                widgets::song_row(ui, cx, &list, idx, RowOpts { show_album: true, ..Default::default() });
            }
            ui.add_space(12.0);
        } else {
            // "See all" resolves the shelf's endpoint on the artist page (ArtistItemsScreen).
            if shelves::section_header(ui, cx, &shelf.title, None, None, true) {
                cx.act(Action::Navigate(Route::ArtistMore { artist: ar.id.clone(), title: shelf.title.clone() }));
            }
            shelves::cards_row(ui, cx, &shelf.items, &[], ("artist", &ar.id, i));
            ui.add_space(12.0);
        }
    }
    None
}

pub fn playlist(ui: &mut Ui, cx: &mut Ctx, st: Option<&LoadState<(Playlist, Vec<Song>)>>, songs_arc: &mut Option<(String, Arc<Vec<Song>>)>) -> Option<DetailEvent> {
    let data = match state_guard(ui, st) {
        Ok(d) => d,
        Err(e) => return e,
    };
    let (pl, songs) = data.as_ref();
    let list = cached_arc(songs_arc, &pl.id, songs);
    let mut sub = i18n::songs_count(songs.len());
    let d = total_duration(songs);
    if !d.is_empty() {
        sub.push_str(&format!(" · {d}"));
    }
    let src = pl.thumbnail_url.clone().or_else(|| songs.first().and_then(|s| s.thumbnail_url.clone())).map(ImageSrc::Url);
    header(ui, cx, src.as_ref(), false, tr("Playlist"), &pl.name, &sub, pl.description.as_deref(), Some(&list), |ui, cx| {
        menus::save_button(ui, cx, menus::SaveTarget::Playlist(pl));
        menus::more_button(ui, cx, |ui, cx| menus::playlist_menu(ui, cx, pl));
    });
    widgets::song_list(ui, cx, &list, RowOpts { show_album: true, ..Default::default() });
    None
}

/// The playlist's songs in the order the page shows (custom order, date
/// added, …), cached across frames. Asks for the "date added" order once
/// per song list when that sort is on.
fn ordered_playlist(cx: &mut Ctx, st: &mut crate::browse::BrowseState, id: &str, list: &Arc<Vec<Song>>) -> Arc<Vec<Song>> {
    use crate::pages::playlist_sort::{self, PlaylistSongSort};
    use std::hash::{Hash, Hasher};
    let view = st.lib_view.playlist_songs;
    if view.sort == PlaylistSongSort::Custom {
        return list.clone();
    }
    let mut added = None;
    if view.sort == PlaylistSongSort::Added {
        let key = Arc::as_ptr(list) as usize;
        match st.playlist_added.get(id) {
            Some((k, order)) if *k == key => added = order.clone(),
            _ => {
                st.playlist_added.insert(id.to_string(), (key, None));
                cx.act(Action::Browse(crate::browse::BrowseAction::LoadPlaylistAdded(id.to_string())));
            }
        }
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (id, Arc::as_ptr(list) as usize, list.len(), view.sort, view.ascending, added.as_ref().map(|a| Arc::as_ptr(a) as usize)).hash(&mut h);
    let key = h.finish();
    if let Some((k, cached)) = st.view_cache.get("playlist_songs")
        && *k == key
    {
        return cached.clone();
    }
    let out = Arc::new(playlist_sort::sorted(list, added.as_deref().map(|v| v.as_slice()), view));
    st.view_cache.insert("playlist_songs", (key, out.clone()));
    out
}

/// Sort control of a playlist page (same look as the library toolbar).
fn playlist_sort_bar(ui: &mut Ui, st: &mut crate::browse::BrowseState) {
    use crate::pages::playlist_sort::PlaylistSongSort;
    let view = &mut st.lib_view.playlist_songs;
    ui.horizontal(|ui| {
        let mut pick = view.sort;
        egui::ComboBox::from_id_salt("playlist_song_sort").selected_text(format!("{}: {}", tr("Sort"), view.sort.label())).show_ui(ui, |ui| {
            for s in PlaylistSongSort::ALL {
                ui.selectable_value(&mut pick, s, s.label());
            }
        });
        if pick != view.sort {
            view.select(pick);
        }
        if view.sort.has_direction() {
            let txt = if view.ascending { "↓" } else { "↑" };
            if ui.button(txt).on_hover_text(tr("Reverse order")).clicked() {
                view.ascending = !view.ascending;
            }
        }
    });
    ui.add_space(8.0);
}

/// Local (DB) playlist page (sort bar + Mix It mode).
pub fn local_playlist(ui: &mut Ui, cx: &mut Ctx, pl: Option<&Playlist>, songs: Option<&Arc<Vec<Song>>>, st: &mut crate::browse::BrowseState, mixit: &mut crate::mixit::ui::MixItUi) {
    let Some(pl) = pl else {
        ui.label(RichText::new(tr("Playlist not found")).color(TEXT_DIM));
        return;
    };
    let Some(stored) = songs else {
        widgets::loading(ui, tr("Loading playlist…"));
        return;
    };
    let list = &ordered_playlist(cx, st, &pl.id, stored);
    let mut sub = i18n::songs_count(list.len());
    let d = total_duration(list);
    if !d.is_empty() {
        sub.push_str(&format!(" · {d}"));
    }
    // A cover the user picked (file://) or got from an import, else the first song's art.
    let src = pl.thumbnail_url.clone().filter(|u| !u.is_empty()).map(ImageSrc::Url).or_else(|| list.first().and_then(crate::images::song_src));
    let id = pl.id.clone();
    let cover_editable = crate::playlist_cover::can_edit(pl);
    let custom_cover = crate::playlist_cover::has_custom(pl);
    let song_count = list.len();
    header(ui, cx, src.as_ref(), false, tr("Your playlist"), &pl.name, &sub, pl.description.as_deref(), Some(list), |ui, cx| {
        // Mix It: craft the transitions between this playlist's songs
        mixit.header_button(ui, cx, &id, song_count);
        if widgets::accent_button(ui, Icon::More, tr("Rename"), cx.accent, false).clicked() {
            cx.act(Action::RenamePlaylist(id.clone()));
        }
        if widgets::accent_button(ui, Icon::Trash, tr("Delete"), cx.accent, false).clicked() {
            cx.act(Action::DeletePlaylist(id.clone()));
        }
        if cover_editable {
            menus::more_button(ui, cx, |ui, cx| {
                ui.set_min_width(180.0);
                if ui.button(tr("Change cover…")).clicked() {
                    ui.close();
                    cx.act(Action::ChangePlaylistCover(id.clone()));
                }
                if custom_cover && ui.button(tr("Remove custom cover")).clicked() {
                    ui.close();
                    cx.act(Action::RemovePlaylistCover(id.clone()));
                }
                ui.separator();
                menus::taste_exclude_item(ui, cx, &id);
            });
        }
    });
    if list.is_empty() {
        ui.label(RichText::new(tr("This playlist is empty. Add songs from their ⋯ menu.")).color(TEXT_DIM));
        return;
    }
    playlist_sort_bar(ui, st);
    mixit.bar(ui, cx, &pl.id, list);
    // Moving songs edits the custom order, so only while it's the one shown.
    // Mix It connectors follow the order on screen, which is also the play order.
    let reorder = cover_editable && st.lib_view.playlist_songs.reorderable() && list.len() > 1;
    mixit.song_list(ui, cx, &pl.id, list, RowOpts { show_album: true, playlist_ctx: Some(&pl.id), reorder, ..Default::default() });
}

/// Reuse an `Arc<Vec<Song>>` across frames for the same page id.
fn cached_arc(slot: &mut Option<(String, Arc<Vec<Song>>)>, id: &str, songs: &[Song]) -> Arc<Vec<Song>> {
    if let Some((k, a)) = slot
        && k == id
        && a.len() == songs.len()
    {
        return a.clone();
    }
    let a = Arc::new(songs.to_vec());
    *slot = Some((id.to_string(), a.clone()));
    a
}
