//! YouTube audio pages: the tab (search, topics, home rows), a channel page
//! and a playlist (series) page.

use std::collections::HashMap;
use std::sync::Arc;

use egui::{Color32, CornerRadius, FontId, Rect, RichText, Sense, Ui, Vec2, pos2, vec2};
use mochy_core::models::Song;
use mochy_innertube::youtube_web::{WebChannel, WebPlaylist, WebVideo};

use super::recs::Shelf;
use super::{ChannelTab, ListenAction, ListenState, TOPICS, store};
use crate::actions::{Action, Ctx};
use crate::browse::Slot;
use crate::images::{ImageSrc, LARGE_PX, THUMB_PX};
use crate::nav::Route;
use crate::ui::i18n::{self, tr};
use crate::widgets::{self, RowOpts, TEXT, TEXT_DIM, TEXT_FAINT, icons, icons::Icon, menus, shelves};

fn act(cx: &mut Ctx, a: ListenAction) {
    cx.act(Action::Listen(a));
}

/// Loading / error placeholder; `true` when ready.
fn guard<T>(ui: &mut Ui, cx: &mut Ctx, slot: Option<&Slot<T>>) -> bool {
    match slot {
        None | Some(Slot::Loading) => {
            widgets::loading(ui, tr("Loading…"));
            false
        }
        Some(Slot::Failed(e)) => {
            if widgets::error_box(ui, e) {
                act(cx, ListenAction::Retry);
            }
            false
        }
        Some(Slot::Ready(_)) => true,
    }
}

const CARD: Vec2 = vec2(248.0, 139.5);
const ROW_THUMB: Vec2 = vec2(136.0, 76.5);

// ---------------------------------------------------------------------------
// Tab
// ---------------------------------------------------------------------------

pub fn tab(ui: &mut Ui, cx: &mut Ctx, st: &mut ListenState) {
    widgets::page_title(ui, tr("YouTube audio"));
    ui.label(RichText::new(tr("Audio stories, audiobooks, commentary and talks from YouTube — just listen")).size(13.5).color(TEXT_DIM));
    ui.add_space(12.0);

    // Search field.
    ui.horizontal(|ui| {
        let w = (ui.available_width() * 0.5).clamp(260.0, 480.0);
        let field = egui::TextEdit::singleline(&mut st.search_text)
            .hint_text(tr("Search YouTube…"))
            .desired_width(w)
            .margin(vec2(12.0, 8.0));
        let resp = ui.add(field);
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            act(cx, ListenAction::Search(st.search_text.clone()));
        }
        if st.search.is_some() && ui.add(egui::Button::new(RichText::new(tr("Clear search")).color(TEXT_DIM)).frame(false)).clicked() {
            act(cx, ListenAction::Search(String::new()));
        }
    });
    ui.add_space(10.0);

    // Topic chips ("For you" = the home rows).
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        let home = st.search.is_none() && st.topic.is_none();
        if widgets::pill(ui, tr("For you"), home).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            act(cx, ListenAction::Topic(None));
        }
        for (i, t) in TOPICS.iter().enumerate() {
            let selected = st.search.is_none() && st.topic == Some(i);
            if widgets::pill(ui, tr(t.label), selected).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                act(cx, ListenAction::Topic(Some(i)));
            }
        }
    });
    // Recent searches (home only): click searches again, right click removes.
    if st.feed_key().is_none() {
        let recent = store::searches();
        if !recent.is_empty() {
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                icons::paint(ui.painter(), r, Icon::History, TEXT_FAINT);
                for e in recent.iter().take(8) {
                    let resp = ui
                        .add(egui::Button::new(RichText::new(&e.q).size(12.5).color(TEXT_DIM)).corner_radius(12).fill(Color32::from_white_alpha(8)))
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if resp.clicked() {
                        st.search_text = e.q.clone();
                        act(cx, ListenAction::Search(e.q.clone()));
                    }
                    resp.context_menu(|ui| {
                        if ui.button(tr("Remove")).clicked() {
                            act(cx, ListenAction::RemoveSearch(e.q.clone()));
                            ui.close();
                        }
                    });
                }
            });
        }
    }
    ui.add_space(14.0);

    if st.feed_key().is_some() {
        feed(ui, cx, st);
    } else {
        home(ui, cx, st);
    }
    ui.add_space(24.0);
}

fn home(ui: &mut Ui, cx: &mut Ctx, st: &ListenState) {
    // Discover: the channels heard most, and what they put out lately.
    if let Some(Slot::Ready(recs)) = &st.recs {
        discover(ui, cx, st, recs);
    }

    // Continue listening: long videos left part-way.
    let cont = store::continue_listening(20);
    if !cont.is_empty() {
        let songs: Arc<Vec<Song>> = Arc::new(cont.iter().map(|p| p.song.clone()).collect());
        row_header(ui, cx, tr("Continue listening"), tr("Picks up where you stopped"), None);
        egui::ScrollArea::horizontal().id_salt("listen_continue").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                for (i, s) in songs.iter().enumerate() {
                    let left = cont[i].dur - cont[i].pos;
                    let sub = format!("{} · {}", s.artist_name(), time_left(left));
                    video_card(ui, cx, s, &sub, None, true);
                }
            });
        });
        ui.add_space(18.0);
    }

    // Series the user plays.
    let series = store::series();
    if !series.is_empty() {
        row_header(ui, cx, tr("Your series"), tr("Stories you follow episode by episode"), None);
        egui::ScrollArea::horizontal().id_salt("listen_series").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                for s in &series {
                    let p = WebPlaylist {
                        id: s.id.clone(),
                        title: s.title.clone(),
                        channel: s.channel.clone(),
                        channel_id: None,
                        thumbnail: s.thumbnail.clone(),
                        count: s.count.clone(),
                    };
                    let resp = playlist_card(ui, cx, &p);
                    resp.context_menu(|ui| {
                        if ui.button(tr("Remove from Your series")).clicked() {
                            act(cx, ListenAction::RemoveSeries(s.id.clone()));
                            ui.close();
                        }
                    });
                }
            });
        });
        ui.add_space(18.0);
    }

    // Recommendations.
    if !guard(ui, cx, st.recs.as_ref()) {
        return;
    }
    let Some(Slot::Ready(recs)) = &st.recs else { return };
    if !recs.personal {
        ui.label(RichText::new(tr("Listen to something and this page learns what you like.")).size(13.0).color(TEXT_DIM));
        ui.add_space(10.0);
    }
    for (i, shelf) in recs.shelves.iter().enumerate() {
        shelf_row(ui, cx, shelf, i == 0 && recs.personal);
        // series after the first row
        if i == 0 && !recs.series.is_empty() {
            row_header(ui, cx, tr("Series you might like"), tr("Whole stories, episode by episode"), None);
            playlist_cards(ui, cx, &recs.series, "listen_rec_series");
            ui.add_space(18.0);
        }
    }
    // The Chinese audio story block.
    if !recs.chinese.is_empty() {
        ui.add_space(14.0);
        ui.label(RichText::new(tr("Chinese audio stories")).font(crate::ui::theme::heading(ui.ctx(), 26.0)).strong().color(TEXT));
        ui.label(RichText::new(tr("Xianxia, romance, rebirth, mystery… the kinds you listen to come first")).size(13.0).color(TEXT_DIM));
        ui.add_space(14.0);
        for row in &recs.chinese {
            match &row.videos {
                Some(shelf) => shelf_row(ui, cx, shelf, false),
                None => {
                    row_header(ui, cx, &row.title, tr("Whole stories, episode by episode"), None);
                    playlist_cards(ui, cx, &row.series, ("listen_cn", &row.key));
                    ui.add_space(18.0);
                }
            }
        }
    }
    if recs.shelves.is_empty() && recs.series.is_empty() && recs.chinese.is_empty() {
        ui.label(RichText::new(tr("No results")).color(TEXT_DIM));
    }
}

/// "Discover": a row of channel bubbles ("All" + the channels heard most),
/// then their new videos — mixed, or the picked channel's.
fn discover(ui: &mut Ui, cx: &mut Ctx, st: &ListenState, recs: &super::recs::Recs) {
    if recs.discover.is_empty() {
        return;
    }
    let pick = st.discover_pick.as_deref().and_then(|id| recs.discover.iter().find(|c| c.channel.id == id));
    let open = pick.map(|c| c.channel.id.clone());
    let mut extra = |ui: &mut Ui, cx: &mut Ctx| {
        if let Some(id) = &open
            && widgets::accent_button(ui, Icon::Forward, tr("Open channel"), cx.accent, false).clicked()
        {
            cx.act(Action::Navigate(Route::ListenChannel(id.clone())));
        }
    };
    let subtitle = match pick {
        Some(c) => c.channel.subscribers.clone().unwrap_or_default(),
        None => tr("New from the channels you listen to most").to_string(),
    };
    row_header(ui, cx, tr("Discover"), &subtitle, if pick.is_some() { Some(&mut extra) } else { None });

    // channel bubbles
    egui::ScrollArea::horizontal().id_salt("listen_discover_channels").show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if channel_bubble(ui, cx, None, tr("All"), pick.is_none()).clicked() {
                act(cx, ListenAction::DiscoverPick(None));
            }
            for c in &recs.discover {
                let selected = pick.is_some_and(|p| p.channel.id == c.channel.id);
                let resp = channel_bubble(ui, cx, c.channel.thumbnail.as_deref(), &c.channel.title, selected);
                if resp.clicked() {
                    act(cx, ListenAction::DiscoverPick((!selected).then(|| c.channel.id.clone())));
                }
                resp.context_menu(|ui| {
                    if ui.button(tr("Open channel")).clicked() {
                        cx.act(Action::Navigate(Route::ListenChannel(c.channel.id.clone())));
                        ui.close();
                    }
                });
            }
        });
    });
    ui.add_space(10.0);

    // their videos
    let (videos, songs, with_channel, key) = match (pick, &recs.discover_mix) {
        (Some(c), _) => (&c.videos, &c.songs, false, c.channel.id.as_str()),
        (None, Some(mix)) => (&mix.videos, &mix.songs, true, "all"),
        (None, None) => return,
    };
    let fr = store::fractions(songs.iter().map(|s| s.id.as_str()));
    egui::ScrollArea::horizontal().id_salt(("listen_discover", key)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            for (i, s) in songs.iter().enumerate() {
                video_card(ui, cx, s, &video_sub(&videos[i], with_channel), fr.get(&s.id).copied(), false);
            }
        });
    });
    ui.add_space(22.0);
}

/// A round channel avatar with its name under it; the picked one gets an
/// accent ring. `avatar: None` = the "All" bubble.
fn channel_bubble(ui: &mut Ui, cx: &mut Ctx, avatar: Option<&str>, name: &str, selected: bool) -> egui::Response {
    const W: f32 = 84.0;
    const D: f32 = 62.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(W, D + 30.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let lift = ui.ctx().animate_bool_with_time(resp.id.with("lift"), resp.hovered(), 0.12);
        let c = pos2(rect.center().x, rect.top() + 4.0 + D / 2.0 - 2.0 * lift);
        let circle = Rect::from_center_size(c, Vec2::splat(D));
        match avatar {
            Some(url) => {
                let tex = cx.images.get(&ImageSrc::Url(url.to_string()), THUMB_PX);
                widgets::paint_artwork(ui, circle, tex.as_ref(), D / 2.0);
            }
            None => {
                ui.painter().circle_filled(c, D / 2.0, Color32::from_white_alpha(if selected { 26 } else { 14 }));
                icons::paint(ui.painter(), Rect::from_center_size(c, Vec2::splat(24.0)), Icon::Grid, if selected { TEXT } else { TEXT_DIM });
            }
        }
        if selected {
            ui.painter().circle_stroke(c, D / 2.0 + 3.5, egui::Stroke::new(2.5, cx.accent));
        } else if resp.hovered() {
            ui.painter().circle_filled(c, D / 2.0, Color32::from_black_alpha(50));
        }
        let color = if selected { TEXT } else { TEXT_DIM };
        let g = ui.painter().layout_no_wrap(name.to_string(), FontId::proportional(12.0), color);
        let g = if g.size().x > W { widgets::galley_trunc(ui, name, FontId::proportional(12.0), color, W) } else { g };
        ui.painter().galley(pos2(rect.center().x - g.size().x / 2.0, circle.bottom() + 8.0), g, color);
    }
    resp.on_hover_text(name)
}

/// Title + subtitle; optional "Refresh" (first personal row) or channel link.
/// Buttons drawn at the right end of a row header.
type HeaderExtra<'a> = &'a mut dyn FnMut(&mut Ui, &mut Ctx);

fn row_header(ui: &mut Ui, cx: &mut Ctx, title: &str, subtitle: &str, extra: Option<HeaderExtra>) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(title).font(crate::ui::theme::subheading(ui.ctx(), 20.0)).strong().color(TEXT));
            if !subtitle.is_empty() {
                ui.label(RichText::new(subtitle).size(12.5).color(TEXT_DIM));
            }
        });
        if let Some(f) = extra {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                f(ui, cx);
            });
        }
    });
    ui.add_space(6.0);
}

fn shelf_row(ui: &mut Ui, cx: &mut Ctx, shelf: &Shelf, refresh: bool) {
    let channel = shelf.channel_id.clone();
    let mut extra = |ui: &mut Ui, cx: &mut Ctx| {
        if refresh && widgets::accent_button(ui, Icon::Radio, tr("Refresh"), cx.accent, false).clicked() {
            act(cx, ListenAction::RefreshRecs);
        }
        if let Some(cid) = &channel
            && widgets::accent_button(ui, Icon::Forward, tr("Open channel"), cx.accent, false).clicked()
        {
            cx.act(Action::Navigate(Route::ListenChannel(cid.clone())));
        }
    };
    let has_extra = refresh || channel.is_some();
    row_header(ui, cx, &shelf.title, &shelf.subtitle, if has_extra { Some(&mut extra) } else { None });
    let fr = store::fractions(shelf.songs.iter().map(|s| s.id.as_str()));
    egui::ScrollArea::horizontal().id_salt(("listen_shelf", &shelf.key)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            for (i, s) in shelf.songs.iter().enumerate() {
                let sub = video_sub(&shelf.videos[i], true);
                video_card(ui, cx, s, &sub, fr.get(&s.id).copied(), false);
            }
        });
    });
    ui.add_space(18.0);
}

/// A search / topic: channels, series, then long videos (infinite scroll).
fn feed(ui: &mut Ui, cx: &mut Ctx, st: &ListenState) {
    if let Some(q) = &st.search {
        ui.label(RichText::new(results_for(q)).size(13.0).color(TEXT_DIM));
        ui.add_space(6.0);
    }
    let Some(f) = st.feed() else {
        widgets::loading(ui, tr("Loading…"));
        return;
    };
    if let Slot::Ready(chs) = &f.channels
        && !chs.is_empty()
    {
        shelves::section_header(ui, cx, tr("Channels"), None, None, false);
        channel_cards(ui, cx, chs, ("listen_feed_ch", st.feed_key()));
        ui.add_space(14.0);
    }
    if let Slot::Ready(pls) = &f.playlists
        && !pls.is_empty()
    {
        shelves::section_header(ui, cx, tr("Series & playlists"), None, None, false);
        playlist_cards(ui, cx, pls, ("listen_feed_pl", st.feed_key()));
        ui.add_space(14.0);
    }
    shelves::section_header(ui, cx, if st.search.is_some() { tr("Videos") } else { tr("Long listens") }, None, None, false);
    if !guard(ui, cx, Some(&f.videos)) {
        return;
    }
    if f.list.is_empty() {
        ui.label(RichText::new(tr("No results")).color(TEXT_DIM));
        return;
    }
    let fr = store::fractions(f.songs.iter().map(|s| s.id.as_str()));
    for (i, v) in f.list.iter().enumerate() {
        video_row(ui, cx, v, &f.songs, i, &fr, RowMode::Single);
    }
    if f.continuation.is_some() && shelves::load_more_sentinel(ui, f.loading_more) {
        act(cx, ListenAction::FeedMore);
    }
}

// ---------------------------------------------------------------------------
// Cards
// ---------------------------------------------------------------------------

/// "Channel · 32 N lượt xem · 1 tháng trước".
fn video_sub(v: &WebVideo, with_channel: bool) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if with_channel && !v.channel.is_empty() {
        parts.push(&v.channel);
    }
    if let Some(x) = &v.views {
        parts.push(x);
    }
    if let Some(x) = &v.published {
        parts.push(x);
    }
    parts.join(" · ")
}

fn time_left(secs: f64) -> String {
    let m = (secs / 60.0).round().max(1.0) as u64;
    let t = if m >= 60 { format!("{}h{:02}", m / 60, m % 60) } else { format!("{m} min") };
    if i18n::is_vi() { format!("còn {t}") } else { format!("{t} left") }
}

/// Duration badge at the thumbnail's bottom-right, progress line under it.
fn paint_thumb_extras(ui: &Ui, thumb: Rect, song: &Song, fraction: Option<f32>, accent: Color32) {
    if let Some(d) = song.duration_secs {
        let g = ui.painter().layout_no_wrap(widgets::fmt_time(d), FontId::proportional(11.0), Color32::WHITE);
        let br = Rect::from_min_size(pos2(thumb.right() - g.size().x - 10.0, thumb.bottom() - g.size().y - 9.0), g.size() + vec2(6.0, 3.0));
        ui.painter().rect_filled(br, CornerRadius::same(4), Color32::from_black_alpha(190));
        ui.painter().galley(br.min + vec2(3.0, 1.5), g, Color32::WHITE);
    }
    if let Some(f) = fraction.filter(|f| *f > 0.0) {
        let bar = Rect::from_min_max(pos2(thumb.left(), thumb.bottom() - 3.0), thumb.right_bottom());
        ui.painter().rect_filled(bar, CornerRadius::ZERO, Color32::from_white_alpha(60));
        let done = Rect::from_min_max(bar.min, pos2(bar.left() + bar.width() * f, bar.bottom()));
        ui.painter().rect_filled(done, CornerRadius::ZERO, accent);
    }
}

/// A 16:9 video card: click plays it (then youtube.com's "up next"); the
/// channel line opens the channel; right click → menu.
fn video_card(ui: &mut Ui, cx: &mut Ctx, song: &Song, subtitle: &str, fraction: Option<f32>, resumable: bool) {
    let size = vec2(CARD.x, CARD.y + 50.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let lift = ui.ctx().animate_bool_with_time(resp.id.with("lift"), resp.hovered(), 0.12);
        let thumb = Rect::from_min_size(rect.min - vec2(0.0, 3.0 * lift), CARD);
        let tex = crate::images::song_src(song).and_then(|s| cx.images.get(&s, THUMB_PX));
        let radius = (cx.radius * 0.8).max(8.0);
        widgets::paint_artwork(ui, thumb, tex.as_ref(), radius);
        let is_current = cx.current_id == Some(song.id.as_str());
        if resp.hovered() || is_current {
            ui.painter().rect_filled(thumb, CornerRadius::same(radius as u8), Color32::from_black_alpha(90));
            let c = thumb.center();
            ui.painter().circle_filled(c, 20.0, Color32::from_black_alpha(150));
            let icon = if is_current && cx.playing { Icon::Pause } else { Icon::Play };
            icons::paint(ui.painter(), Rect::from_center_size(c, Vec2::splat(18.0)), icon, Color32::WHITE);
        }
        let fr = fraction.or_else(|| resumable.then(|| store::progress(&song.id).map(|p| p.fraction())).flatten());
        paint_thumb_extras(ui, thumb, song, fr, cx.accent);
        let ty = thumb.bottom() + 8.0;
        let color = if is_current { widgets::accent_light(cx.accent) } else { TEXT };
        widgets::paint_text(ui, pos2(rect.left(), ty), &song.title, FontId::proportional(14.0), color, CARD.x);
        widgets::paint_text(ui, pos2(rect.left(), ty + 20.0), subtitle, FontId::proportional(12.0), TEXT_DIM, CARD.x);
    }
    if resp.clicked() {
        if cx.current_id == Some(song.id.as_str()) {
            cx.act(Action::Toggle);
        } else {
            cx.act(Action::PlaySong(song.clone()));
        }
    }
    resp.context_menu(|ui| video_menu(ui, cx, song, resumable));
}

fn video_menu(ui: &mut Ui, cx: &mut Ctx, song: &Song, resumable: bool) {
    if let Some(cid) = song.artists.first().and_then(|a| a.id.clone())
        && ui.button(format!("{}: {}", tr("Go to channel"), song.artist_name())).clicked()
    {
        cx.act(Action::Navigate(super::reroute(Route::Artist(cid))));
        ui.close();
    }
    if resumable && ui.button(tr("Remove from Continue listening")).clicked() {
        act(cx, ListenAction::ForgetProgress(song.id.clone()));
        ui.close();
    }
    if let Some(vid) = &song.video_id
        && ui.button(tr("Copy link")).clicked()
    {
        cx.act(Action::CopyText(format!("https://www.youtube.com/watch?v={vid}")));
        ui.close();
    }
    ui.separator();
    widgets::song_menu(ui, cx, song, None);
    menus::song_menu_extra(ui, cx, song, &RowOpts::default());
}

/// A series card: 16:9 cover with a stack edge and the episode count.
fn playlist_card(ui: &mut Ui, cx: &mut Ctx, p: &WebPlaylist) -> egui::Response {
    let size = vec2(CARD.x, CARD.y + 56.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let lift = ui.ctx().animate_bool_with_time(resp.id.with("lift"), resp.hovered(), 0.12);
        let thumb = Rect::from_min_size(rect.min + vec2(0.0, 6.0 - 3.0 * lift), CARD);
        let radius = (cx.radius * 0.8).max(8.0);
        // stack edges behind
        for (i, a) in [(2.0f32, 40u8), (1.0, 70)] {
            let r = Rect::from_min_max(pos2(thumb.left() + 10.0 * i, thumb.top() - 3.0 * i), pos2(thumb.right() - 10.0 * i, thumb.top() + 8.0));
            ui.painter().rect_filled(r, CornerRadius::same(6), Color32::from_white_alpha(a));
        }
        let tex = p.thumbnail.clone().map(ImageSrc::Url).and_then(|s| cx.images.get(&s, THUMB_PX));
        widgets::paint_artwork(ui, thumb, tex.as_ref(), radius);
        if let Some(n) = &p.count {
            let g = ui.painter().layout_no_wrap(n.clone(), FontId::proportional(11.5), Color32::WHITE);
            let br = Rect::from_min_size(pos2(thumb.right() - g.size().x - 26.0, thumb.bottom() - g.size().y - 10.0), g.size() + vec2(22.0, 4.0));
            ui.painter().rect_filled(br, CornerRadius::same(5), Color32::from_black_alpha(200));
            icons::paint(ui.painter(), Rect::from_min_size(br.min + vec2(4.0, 2.0), Vec2::splat(g.size().y)), Icon::Playlist, Color32::WHITE);
            ui.painter().galley(br.min + vec2(19.0, 2.0), g, Color32::WHITE);
        }
        if resp.hovered() {
            ui.painter().rect_filled(thumb, CornerRadius::same(radius as u8), Color32::from_black_alpha(60));
        }
        let ty = thumb.bottom() + 8.0;
        widgets::paint_text(ui, pos2(rect.left(), ty), &p.title, FontId::proportional(14.0), TEXT, CARD.x);
        let sub = p.channel.clone().unwrap_or_else(|| tr("Playlist").into());
        widgets::paint_text(ui, pos2(rect.left(), ty + 20.0), &sub, FontId::proportional(12.0), TEXT_DIM, CARD.x);
    }
    if resp.clicked() {
        cx.act(Action::Navigate(Route::ListenPlaylist(p.id.clone())));
    }
    resp
}

fn playlist_cards(ui: &mut Ui, cx: &mut Ctx, list: &[WebPlaylist], salt: impl std::hash::Hash + std::fmt::Debug) {
    egui::ScrollArea::horizontal().id_salt(salt).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            for p in list {
                let resp = playlist_card(ui, cx, p);
                resp.context_menu(|ui| {
                    if let Some(cid) = &p.channel_id
                        && ui.button(tr("Open channel")).clicked()
                    {
                        cx.act(Action::Navigate(Route::ListenChannel(cid.clone())));
                        ui.close();
                    }
                    if ui.button(tr("Copy link")).clicked() {
                        cx.act(Action::CopyText(format!("https://www.youtube.com/playlist?list={}", p.id)));
                        ui.close();
                    }
                });
            }
        });
    });
}

fn channel_cards(ui: &mut Ui, cx: &mut Ctx, list: &[WebChannel], salt: impl std::hash::Hash + std::fmt::Debug) {
    egui::ScrollArea::horizontal().id_salt(salt).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            for c in list {
                let src = c.thumbnail.clone().map(ImageSrc::Url);
                let sub = c.subscribers.clone().or_else(|| c.handle.clone()).unwrap_or_default();
                if widgets::card(ui, cx, src.as_ref(), &c.title, &sub, true).clicked() {
                    cx.act(Action::Navigate(Route::ListenChannel(c.id.clone())));
                }
            }
        });
    });
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum RowMode {
    /// Search / topic: a click plays that video (then "up next").
    Single,
    /// Playlist page: numbered, a click plays the series from there.
    Series,
}

/// Thumbnail with duration + progress, title, "channel · views · age".
/// `true` when the row asks to start playing (playlist pages play the series).
fn video_row(ui: &mut Ui, cx: &mut Ctx, v: &WebVideo, songs: &Arc<Vec<Song>>, idx: usize, fr: &HashMap<String, f32>, mode: RowMode) -> bool {
    let h = ROW_THUMB.y + 14.0;
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, h), Sense::click());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let song = &songs[idx];
    let id = ui.scope_id().with(("lrow", idx, &song.id));
    let is_current = cx.current_id == Some(song.id.as_str());
    let hovered = resp.hovered() || resp.context_menu_opened();
    if hovered || is_current {
        ui.painter().rect_filled(rect, CornerRadius::same(10), Color32::from_white_alpha(if hovered { 12 } else { 6 }));
    }
    let mut x = rect.left() + 8.0;
    if mode == RowMode::Series {
        let n = ui.painter().layout_no_wrap(format!("{}", idx + 1), FontId::proportional(13.0), TEXT_FAINT);
        ui.painter().galley(pos2(x + 24.0 - n.size().x, rect.center().y - n.size().y / 2.0), n, TEXT_FAINT);
        x += 34.0;
    }
    let thumb = Rect::from_min_size(pos2(x, rect.center().y - ROW_THUMB.y / 2.0), ROW_THUMB);
    let tex = crate::images::song_src(song).and_then(|s| cx.images.get(&s, THUMB_PX));
    let radius = (cx.radius * 0.6).max(6.0);
    widgets::paint_artwork(ui, thumb, tex.as_ref(), radius);
    let thumb_resp = ui.interact(thumb, id.with("thumb"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    if hovered || thumb_resp.hovered() || is_current {
        ui.painter().rect_filled(thumb, CornerRadius::same(radius as u8), Color32::from_black_alpha(110));
        let c = Rect::from_center_size(thumb.center(), Vec2::splat(30.0));
        ui.painter().circle_filled(c.center(), 17.0, Color32::from_black_alpha(140));
        icons::paint(ui.painter(), c.shrink(7.0), if is_current && cx.playing { Icon::Pause } else { Icon::Play }, Color32::WHITE);
    }
    paint_thumb_extras(ui, thumb, song, fr.get(&song.id).copied(), cx.accent);

    // trailing "more"
    let cy = rect.center().y;
    let more_rect = Rect::from_center_size(pos2(rect.right() - 22.0, cy), Vec2::splat(28.0));
    let more_resp = ui.interact(more_rect, id.with("more"), Sense::click());
    if hovered || more_resp.hovered() {
        if more_resp.hovered() {
            ui.painter().circle_filled(more_rect.center(), 13.0, Color32::from_white_alpha(18));
        }
        icons::paint(ui.painter(), more_rect.shrink(6.0), Icon::More, TEXT);
    }

    let tx = thumb.right() + 14.0;
    let text_w = (more_rect.left() - 10.0 - tx).max(60.0);
    let title_color = if is_current { widgets::accent_light(cx.accent) } else { TEXT };
    widgets::paint_text(ui, pos2(tx, cy - 20.0), &song.title, FontId::proportional(14.5), title_color, text_w);
    let mut sx = tx;
    if !v.channel.is_empty() {
        let nr = widgets::paint_text(ui, pos2(sx, cy + 2.0), &v.channel, FontId::proportional(12.5), TEXT_DIM, (text_w * 0.5).max(60.0));
        if let Some(cid) = &v.channel_id {
            let r = ui.interact(nr, id.with("ch"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            if r.hovered() {
                ui.painter().line_segment([nr.left_bottom(), nr.right_bottom()], egui::Stroke::new(1.0, TEXT_DIM));
            }
            if r.clicked() {
                cx.act(Action::Navigate(Route::ListenChannel(cid.clone())));
            }
        }
        sx = nr.right();
    }
    let meta = video_sub(v, false);
    if !meta.is_empty() {
        let prefix = if sx > tx { " · " } else { "" };
        widgets::paint_text(ui, pos2(sx, cy + 2.0), &format!("{prefix}{meta}"), FontId::proportional(12.5), TEXT_DIM, (tx + text_w - sx).max(20.0));
    }

    egui::Popup::menu(&more_resp).show(|ui| video_menu(ui, cx, song, false));
    resp.context_menu(|ui| video_menu(ui, cx, song, false));

    if resp.double_clicked() || thumb_resp.clicked() {
        if is_current {
            cx.act(Action::Toggle);
        } else {
            match mode {
                RowMode::Single => cx.act(Action::PlaySong(song.clone())),
                RowMode::Series => return true,
            }
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Video grid (channel page)
// ---------------------------------------------------------------------------

const GRID_GAP: Vec2 = vec2(16.0, 22.0);
/// Narrowest grid card; sets how many columns fit (2–4).
const GRID_MIN_CARD: f32 = 270.0;

/// Columns for a grid `width` wide: 4 on wide windows, 3 on medium, 2 on narrow.
fn grid_cols(width: f32) -> usize {
    ((width + GRID_GAP.x) / (GRID_MIN_CARD + GRID_GAP.x)).floor().clamp(2.0, 4.0) as usize
}

/// Text wrapped to at most `rows` lines, the last one ending in "…".
fn galley_rows(ui: &Ui, text: &str, font: FontId, color: Color32, max_w: f32, rows: usize) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, max_w.max(8.0));
    job.wrap.max_rows = rows;
    job.wrap.overflow_character = Some('…');
    ui.painter().layout_job(job)
}

/// YouTube-style grid of the channel's videos: as many columns as fit, cards
/// fill the width; a click plays the channel list from that video.
fn video_grid(ui: &mut Ui, cx: &mut Ctx, list: &[WebVideo], songs: &Arc<Vec<Song>>, fr: &HashMap<String, f32>) {
    let width = ui.available_width();
    let cols = grid_cols(width);
    let card_w = ((width - GRID_GAP.x * (cols - 1) as f32) / cols as f32).floor();
    let thumb_h = (card_w * 9.0 / 16.0).round();
    let title_font = FontId::proportional(14.5);
    let meta_font = FontId::proportional(12.5);
    let title_row = ui.painter().fonts_mut(|f| f.row_height(&title_font));
    let meta_row = ui.painter().fonts_mut(|f| f.row_height(&meta_font));
    let card_h = thumb_h + 10.0 + title_row * 2.0 + 4.0 + meta_row;
    let n = list.len().min(songs.len());
    let prev_spacing = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = GRID_GAP.y;
    for row in 0..n.div_ceil(cols) {
        let (row_rect, _) = ui.allocate_exact_size(vec2(width, card_h), Sense::hover());
        // off-screen rows: no painting, no thumbnail requests
        if !ui.is_rect_visible(row_rect) {
            continue;
        }
        for c in 0..cols {
            let idx = row * cols + c;
            if idx >= n {
                break;
            }
            let x = row_rect.left() + c as f32 * (card_w + GRID_GAP.x);
            let rect = Rect::from_min_size(pos2(x, row_rect.top()), vec2(card_w, card_h));
            grid_card(ui, cx, rect, thumb_h, &list[idx], songs, idx, fr.get(&songs[idx].id).copied());
        }
    }
    ui.spacing_mut().item_spacing.y = prev_spacing;
}

/// One grid card: 16:9 thumbnail (duration, resume bar), a two-line title,
/// "views · age". Same click / menu behaviour as a channel `video_row`.
#[allow(clippy::too_many_arguments)]
fn grid_card(ui: &mut Ui, cx: &mut Ctx, rect: Rect, thumb_h: f32, v: &WebVideo, songs: &Arc<Vec<Song>>, idx: usize, fraction: Option<f32>) {
    let song = &songs[idx];
    let id = ui.scope_id().with(("lgrid", idx, &song.id));
    let resp = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    // "more" button beside the title (shown on hover), like the row's trailing one
    let ty = rect.top() + thumb_h + 10.0;
    let more_rect = Rect::from_min_size(pos2(rect.right() - 26.0, ty - 4.0), Vec2::splat(26.0));
    let more_resp = ui.interact(more_rect, id.with("more"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let more_open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&more_resp));
    let is_current = cx.current_id == Some(song.id.as_str());
    let hovered = resp.hovered() || resp.context_menu_opened() || more_resp.hovered() || more_open;

    // hover / now-playing backdrop
    let bg_a = if hovered { 12 } else if is_current { 6 } else { 0 };
    if bg_a > 0 {
        ui.painter().rect_filled(rect.expand(6.0), CornerRadius::same(12), Color32::from_white_alpha(bg_a));
    }
    let lift = ui.ctx().animate_bool_with_time(id.with("lift"), hovered, 0.12);
    let thumb = Rect::from_min_size(rect.min - vec2(0.0, 3.0 * lift), vec2(rect.width(), thumb_h));
    let tex = crate::images::song_src(song).and_then(|s| cx.images.get(&s, THUMB_PX));
    let radius = (cx.radius * 0.8).max(8.0);
    widgets::paint_artwork(ui, thumb, tex.as_ref(), radius);
    if hovered || is_current {
        ui.painter().rect_filled(thumb, CornerRadius::same(radius as u8), Color32::from_black_alpha(90));
        let c = thumb.center();
        ui.painter().circle_filled(c, 22.0, Color32::from_black_alpha(150));
        let icon = if is_current && cx.playing { Icon::Pause } else { Icon::Play };
        icons::paint(ui.painter(), Rect::from_center_size(c, Vec2::splat(20.0)), icon, Color32::WHITE);
    }
    paint_thumb_extras(ui, thumb, song, fraction, cx.accent);

    if hovered {
        if more_resp.hovered() || more_open {
            ui.painter().circle_filled(more_rect.center(), 13.0, Color32::from_white_alpha(18));
        }
        icons::paint(ui.painter(), more_rect.shrink(6.0), Icon::More, TEXT);
    }

    let text_w = rect.width() - 30.0;
    let title_color = if is_current { widgets::accent_light(cx.accent) } else { TEXT };
    let title = galley_rows(ui, &song.title, FontId::proportional(14.5), title_color, text_w, 2);
    let title_h = title.size().y;
    ui.painter().galley(pos2(rect.left(), ty), title, title_color);
    let meta = video_sub(v, false);
    if !meta.is_empty() {
        widgets::paint_text(ui, pos2(rect.left(), ty + title_h + 4.0), &meta, FontId::proportional(12.5), TEXT_DIM, text_w);
    }

    egui::Popup::menu(&more_resp).show(|ui| video_menu(ui, cx, song, false));
    resp.context_menu(|ui| video_menu(ui, cx, song, false));

    if resp.clicked() {
        if is_current {
            cx.act(Action::Toggle);
        } else {
            cx.act(Action::PlayList { songs: songs.clone(), start: idx, shuffle: false });
        }
    }
}

// ---------------------------------------------------------------------------
// Channel page
// ---------------------------------------------------------------------------

pub fn channel_page(ui: &mut Ui, cx: &mut Ctx, st: &ListenState, id: &str) {
    let Some(slot) = st.channels.get(id) else {
        widgets::loading(ui, tr("Loading…"));
        return;
    };
    if !guard(ui, cx, Some(&slot.status)) {
        return;
    }
    let ch = &slot.channel;
    ui.horizontal(|ui| {
        let size = 140.0;
        let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
        let tex = ch.thumbnail.clone().map(ImageSrc::Url).and_then(|s| cx.images.get(&s, LARGE_PX));
        widgets::paint_artwork(ui, rect, tex.as_ref(), size / 2.0);
        ui.add_space(20.0);
        ui.vertical(|ui| {
            ui.add_space(10.0);
            ui.label(RichText::new(tr("YouTube channel")).size(13.0).color(TEXT_DIM));
            ui.label(RichText::new(&ch.title).size(30.0).strong().color(TEXT));
            let sub: Vec<&str> = [ch.handle.as_deref(), ch.subscribers.as_deref(), ch.video_count.as_deref()].into_iter().flatten().collect();
            if !sub.is_empty() {
                ui.label(RichText::new(sub.join(" · ")).size(13.0).color(TEXT_DIM));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if !slot.songs.is_empty() && widgets::accent_button(ui, Icon::Play, tr("Play newest"), cx.accent, true).clicked() {
                    cx.act(Action::PlayList { songs: slot.songs.clone(), start: 0, shuffle: false });
                }
                let cid = ch.id.clone();
                menus::more_button(ui, cx, |ui, cx| {
                    if ui.button(tr("Copy link")).clicked() {
                        cx.act(Action::CopyText(format!("https://www.youtube.com/channel/{cid}")));
                        ui.close();
                    }
                });
            });
        });
    });
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (tab, label) in [(ChannelTab::Videos, tr("Videos")), (ChannelTab::Playlists, tr("Series & playlists"))] {
            if widgets::pill(ui, label, slot.tab == tab).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                act(cx, ListenAction::ChannelTab(id.to_string(), tab));
            }
        }
    });
    ui.add_space(10.0);
    match slot.tab {
        ChannelTab::Videos => {
            if slot.list.is_empty() {
                ui.label(RichText::new(tr("No results")).color(TEXT_DIM));
                return;
            }
            let fr = store::fractions(slot.songs.iter().map(|s| s.id.as_str()));
            video_grid(ui, cx, &slot.list, &slot.songs, &fr);
            if slot.continuation.is_some() && shelves::load_more_sentinel(ui, slot.loading_more) {
                act(cx, ListenAction::ChannelMore(id.to_string()));
            }
        }
        ChannelTab::Playlists => {
            if !guard(ui, cx, slot.playlists.as_ref()) {
                return;
            }
            let Some(Slot::Ready(pls)) = &slot.playlists else { return };
            if pls.is_empty() {
                ui.label(RichText::new(tr("No results")).color(TEXT_DIM));
                return;
            }
            // a wrapping grid of series cards
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(16.0, 16.0);
                for p in pls {
                    playlist_card(ui, cx, p);
                }
            });
        }
    }
    ui.add_space(24.0);
}

// ---------------------------------------------------------------------------
// Playlist (series) page
// ---------------------------------------------------------------------------

pub fn playlist_page(ui: &mut Ui, cx: &mut Ctx, st: &ListenState, id: &str) {
    let Some(slot) = st.playlists.get(id) else {
        widgets::loading(ui, tr("Loading…"));
        return;
    };
    if !guard(ui, cx, Some(&slot.status)) {
        return;
    }
    let p = &slot.playlist;
    let resume = st.series_resume(id);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(320.0, 180.0), Sense::hover());
        let tex = p.thumbnail.clone().map(ImageSrc::Url).and_then(|s| cx.images.get(&s, LARGE_PX));
        widgets::paint_artwork(ui, rect, tex.as_ref(), cx.radius * 1.2);
        ui.add_space(20.0);
        ui.vertical(|ui| {
            ui.add_space(14.0);
            ui.label(RichText::new(tr("Series")).size(13.0).color(TEXT_DIM));
            ui.label(RichText::new(&p.title).size(26.0).strong().color(TEXT));
            if let Some(c) = &p.channel {
                let r = ui.add(egui::Label::new(RichText::new(c).size(14.5).color(TEXT_DIM)).sense(Sense::click()));
                if let Some(cid) = &p.channel_id
                    && r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
                {
                    cx.act(Action::Navigate(Route::ListenChannel(cid.clone())));
                }
            }
            let mut sub = p.count.clone().unwrap_or_else(|| format!("{} video", slot.list.len()));
            let hours: f64 = slot.songs.iter().filter_map(|s| s.duration_secs).sum::<f64>() / 3600.0;
            if hours >= 1.0 && slot.continuation.is_none() {
                sub.push_str(&format!(" · {}", i18n::duration_label((hours * 60.0).round() as u64)));
            }
            ui.label(RichText::new(sub).size(13.0).color(TEXT_DIM));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if !slot.songs.is_empty() {
                    if let Some(i) = resume {
                        let label = if i18n::is_vi() { format!("Nghe tiếp tập {}", i + 1) } else { format!("Continue: episode {}", i + 1) };
                        if widgets::accent_button(ui, Icon::Play, &label, cx.accent, true).clicked() {
                            act(cx, ListenAction::PlaySeries { id: id.to_string(), start: i });
                        }
                        if widgets::accent_button(ui, Icon::Repeat, tr("From the start"), cx.accent, false).clicked() {
                            act(cx, ListenAction::PlaySeries { id: id.to_string(), start: 0 });
                        }
                    } else if widgets::accent_button(ui, Icon::Play, tr("Play from episode 1"), cx.accent, true).clicked() {
                        act(cx, ListenAction::PlaySeries { id: id.to_string(), start: 0 });
                    }
                }
                let pid = p.id.clone();
                menus::more_button(ui, cx, |ui, cx| {
                    if ui.button(tr("Copy link")).clicked() {
                        cx.act(Action::CopyText(format!("https://www.youtube.com/playlist?list={pid}")));
                        ui.close();
                    }
                });
            });
        });
    });
    ui.add_space(16.0);
    widgets::section_title(ui, tr("Episodes"));
    if slot.list.is_empty() {
        ui.label(RichText::new(tr("No episodes found")).color(TEXT_DIM));
        return;
    }
    let fr = store::fractions(slot.songs.iter().map(|s| s.id.as_str()));
    for (i, v) in slot.list.iter().enumerate() {
        // an episode plays the series from there (and remembers it)
        if video_row(ui, cx, v, &slot.songs, i, &fr, RowMode::Series) {
            act(cx, ListenAction::PlaySeries { id: id.to_string(), start: i });
        }
    }
    if slot.continuation.is_some() && shelves::load_more_sentinel(ui, slot.loading_more) {
        act(cx, ListenAction::PlaylistMore(id.to_string()));
    }
    ui.add_space(24.0);
}

/// "Results for “q”"
fn results_for(q: &str) -> String {
    if i18n::is_vi() { format!("Kết quả cho “{q}”") } else { format!("Results for “{q}”") }
}
