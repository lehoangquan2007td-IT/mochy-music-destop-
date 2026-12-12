//! Podcast pages: the tab (search field, topic chips, shows, latest
//! episodes) and a show page (header + every episode).

use std::sync::Arc;

use egui::{Color32, CornerRadius, FontId, Rect, RichText, Sense, Ui, Vec2, pos2, vec2};
use mochy_core::models::Song;
use mochy_innertube::podcast::{Episode, PodcastShow};

use super::{PodcastAction, PodcastState, TOPICS};
use crate::actions::{Action, Ctx};
use crate::browse::Slot;
use crate::images::{ImageSrc, LARGE_PX, THUMB_PX};
use crate::nav::Route;
use crate::ui::i18n::{self, tr};
use crate::widgets::{self, RowOpts, TEXT, TEXT_DIM, TEXT_FAINT, icons, icons::Icon, menus, shelves};

fn act(cx: &mut Ctx, a: PodcastAction) {
    cx.act(Action::Podcast(a));
}

/// Loading / error placeholder; `true` when ready.
fn guard<T>(ui: &mut Ui, cx: &mut Ctx, slot: &Slot<T>) -> bool {
    match slot {
        Slot::Loading => {
            widgets::loading(ui, tr("Loading…"));
            false
        }
        Slot::Failed(e) => {
            if widgets::error_box(ui, e) {
                act(cx, PodcastAction::Retry);
            }
            false
        }
        Slot::Ready(_) => true,
    }
}

// ---------------------------------------------------------------------------
// Tab
// ---------------------------------------------------------------------------

pub fn tab(ui: &mut Ui, cx: &mut Ctx, st: &mut PodcastState) {
    widgets::page_title(ui, tr("Podcasts"));
    ui.label(RichText::new(tr("Talk shows and podcasts from YouTube")).size(13.5).color(TEXT_DIM));
    ui.add_space(12.0);

    // Search field.
    ui.horizontal(|ui| {
        let w = (ui.available_width() * 0.5).clamp(260.0, 480.0);
        let field = egui::TextEdit::singleline(&mut st.search_text)
            .hint_text(tr("Search podcasts…"))
            .desired_width(w)
            .margin(vec2(12.0, 8.0));
        let resp = ui.add(field);
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            act(cx, PodcastAction::Search(st.search_text.clone()));
        }
        if st.search.is_some() && ui.add(egui::Button::new(RichText::new(tr("Clear search")).color(TEXT_DIM)).frame(false)).clicked() {
            act(cx, PodcastAction::Search(String::new()));
        }
    });
    ui.add_space(10.0);

    // Topic chips.
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        for (i, t) in TOPICS.iter().enumerate() {
            let selected = st.search.is_none() && st.topic == i;
            if widgets::pill(ui, tr(t.label), selected).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                act(cx, PodcastAction::Topic(i));
            }
        }
    });
    ui.add_space(14.0);

    if let Some(q) = &st.search {
        ui.label(RichText::new(results_for(q)).size(13.0).color(TEXT_DIM));
        ui.add_space(6.0);
    }

    let Some(feed) = st.feed() else {
        widgets::loading(ui, tr("Loading…"));
        return;
    };

    // Shows.
    shelves::section_header(ui, cx, tr("Shows"), None, None, false);
    if guard(ui, cx, &feed.shows)
        && let Slot::Ready(shows) = &feed.shows
    {
        if shows.is_empty() {
            ui.label(RichText::new(tr("No shows found")).color(TEXT_DIM));
        } else {
            egui::ScrollArea::horizontal().id_salt(("podcast_shows", st.query())).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    for s in shows {
                        show_card(ui, cx, s);
                    }
                });
            });
        }
    }
    ui.add_space(14.0);

    // Episodes.
    shelves::section_header(ui, cx, tr("Latest episodes"), None, None, false);
    if !guard(ui, cx, &feed.episodes) {
        return;
    }
    if feed.eps.is_empty() {
        ui.label(RichText::new(tr("No episodes found")).color(TEXT_DIM));
        return;
    }
    let songs = feed.songs.clone();
    for (i, e) in feed.eps.iter().enumerate() {
        episode_row(ui, cx, e, &songs, i, true);
    }
    if feed.continuation.is_some() && shelves::load_more_sentinel(ui, feed.loading_more) {
        act(cx, PodcastAction::EpisodesMore);
    }
    ui.add_space(24.0);
}

fn show_card(ui: &mut Ui, cx: &mut Ctx, s: &PodcastShow) {
    let src = s.thumbnail.clone().map(ImageSrc::Url);
    let resp = widgets::card(ui, cx, src.as_ref(), &s.title, &s.author, false);
    if resp.clicked() {
        cx.act(Action::Navigate(Route::PodcastShow(s.id.clone())));
    }
    resp.context_menu(|ui| {
        if ui.button(tr("Open show")).clicked() {
            cx.act(Action::Navigate(Route::PodcastShow(s.id.clone())));
            ui.close();
        }
        if let Some(aid) = &s.author_id
            && ui.button(format!("{}: {}", tr("Go to channel"), s.author)).clicked()
        {
            cx.act(Action::Navigate(Route::Artist(aid.clone())));
            ui.close();
        }
        if ui.button(tr("Copy link")).clicked() {
            let pl = s.id.strip_prefix("MPSP").unwrap_or(&s.id);
            cx.act(Action::CopyText(format!("https://music.youtube.com/playlist?list={pl}")));
            ui.close();
        }
    });
}

// ---------------------------------------------------------------------------
// Episode row
// ---------------------------------------------------------------------------

const EP_THUMB: Vec2 = vec2(128.0, 72.0);

/// One episode: 16:9 thumbnail, title, "show • date • duration" (+ a line of
/// the description on show pages). Click the thumbnail or double-click the
/// row to play `songs` from `idx`.
fn episode_row(ui: &mut Ui, cx: &mut Ctx, e: &Episode, songs: &Arc<Vec<Song>>, idx: usize, show_name: bool) {
    let desc = (!show_name && !e.description.is_empty()).then(|| e.description.lines().find(|l| !l.trim().is_empty()).unwrap_or(""));
    let h = EP_THUMB.y + 16.0;
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, h), Sense::click());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let song = &e.song;
    let id = ui.scope_id().with(("ep", idx, &song.id));
    let is_current = cx.current_id == Some(song.id.as_str());
    let hovered = resp.hovered() || resp.context_menu_opened();
    if hovered || is_current {
        ui.painter().rect_filled(rect, CornerRadius::same(10), Color32::from_white_alpha(if hovered { 12 } else { 6 }));
    }

    // Thumbnail.
    let thumb = Rect::from_min_size(pos2(rect.left() + 8.0, rect.center().y - EP_THUMB.y / 2.0), EP_THUMB);
    let tex = crate::images::song_src(song).and_then(|s| cx.images.get(&s, THUMB_PX));
    widgets::paint_artwork(ui, thumb, tex.as_ref(), (cx.radius * 0.6).max(6.0));
    let thumb_resp = ui.interact(thumb, id.with("thumb"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    if hovered || thumb_resp.hovered() || is_current {
        let playing_now = is_current && cx.playing;
        ui.painter().rect_filled(thumb, CornerRadius::same((cx.radius * 0.6).max(6.0) as u8), Color32::from_black_alpha(110));
        let c = Rect::from_center_size(thumb.center(), Vec2::splat(30.0));
        ui.painter().circle_filled(c.center(), 17.0, Color32::from_black_alpha(140));
        icons::paint(ui.painter(), c.shrink(7.0), if playing_now { Icon::Pause } else { Icon::Play }, Color32::WHITE);
    }
    // Duration badge.
    let dur = song.duration_secs.map(widgets::fmt_time).unwrap_or_else(|| e.duration_text.clone());
    if !dur.is_empty() {
        let g = ui.painter().layout_no_wrap(dur, FontId::proportional(11.0), Color32::WHITE);
        let br = Rect::from_min_size(pos2(thumb.right() - g.size().x - 10.0, thumb.bottom() - g.size().y - 8.0), g.size() + vec2(6.0, 3.0));
        ui.painter().rect_filled(br, CornerRadius::same(4), Color32::from_black_alpha(190));
        ui.painter().galley(br.min + vec2(3.0, 1.5), g, Color32::WHITE);
    }

    // Trailing "more".
    let cy = rect.center().y;
    let more_rect = Rect::from_center_size(pos2(rect.right() - 22.0, cy), Vec2::splat(28.0));
    let more_resp = ui.interact(more_rect, id.with("more"), Sense::click());
    if hovered || more_resp.hovered() {
        if more_resp.hovered() {
            ui.painter().circle_filled(more_rect.center(), 13.0, Color32::from_white_alpha(18));
        }
        icons::paint(ui.painter(), more_rect.shrink(6.0), Icon::More, TEXT);
    }

    // Text.
    let x = thumb.right() + 14.0;
    let text_w = (more_rect.left() - 10.0 - x).max(60.0);
    let lines = if desc.is_some() { 3.0 } else { 2.0 };
    let mut y = cy - lines * 10.0;
    let title_color = if is_current { widgets::accent_light(cx.accent) } else { TEXT };
    widgets::paint_text(ui, pos2(x, y), &song.title, FontId::proportional(14.5), title_color, text_w);
    y += 22.0;

    // "Show • date • duration" — the show name links to its page.
    let mut sx = x;
    if show_name && let Some(name) = &e.show_title {
        let nr = widgets::paint_text(ui, pos2(sx, y), name, FontId::proportional(12.5), TEXT_DIM, (text_w * 0.55).max(60.0));
        if let Some(sid) = &e.show_id {
            let r = ui.interact(nr, id.with("show"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            if r.hovered() {
                ui.painter().line_segment([nr.left_bottom(), nr.right_bottom()], egui::Stroke::new(1.0, TEXT_DIM));
            }
            if r.clicked() {
                cx.act(Action::Navigate(Route::PodcastShow(sid.clone())));
            }
        }
        sx = nr.right();
    }
    let mut meta: Vec<&str> = Vec::new();
    if !e.date.is_empty() {
        meta.push(&e.date);
    }
    // (the duration is the badge on the thumbnail)
    if !meta.is_empty() {
        let prefix = if sx > x { " • " } else { "" };
        let txt = format!("{prefix}{}", meta.join(" • "));
        widgets::paint_text(ui, pos2(sx, y), &txt, FontId::proportional(12.5), TEXT_DIM, (x + text_w - sx).max(20.0));
    }
    if let Some(d) = desc {
        y += 20.0;
        widgets::paint_text(ui, pos2(x, y), d, FontId::proportional(12.0), TEXT_FAINT, text_w);
    }
    crate::downloads::ui::row_badge(ui, Rect::from_center_size(pos2(thumb.left() + 12.0, thumb.top() + 12.0), Vec2::splat(14.0)), &song.id, cx.accent);

    let menu = |ui: &mut Ui, cx: &mut Ctx| {
        if let Some(sid) = &e.show_id
            && show_name
            && ui.button(tr("Open show")).clicked()
        {
            cx.act(Action::Navigate(Route::PodcastShow(sid.clone())));
            ui.close();
        }
        widgets::song_menu(ui, cx, song, None);
        menus::song_menu_extra(ui, cx, song, &RowOpts::default());
    };
    egui::Popup::menu(&more_resp).show(|ui| menu(ui, cx));
    resp.context_menu(|ui| menu(ui, cx));

    if resp.double_clicked() || thumb_resp.clicked() {
        if is_current {
            cx.act(Action::Toggle);
        } else {
            cx.act(Action::PlayList { songs: songs.clone(), start: idx, shuffle: false });
        }
    }
    if let Some(full) = (!e.description.is_empty() && !show_name).then_some(&e.description) {
        let short: String = full.chars().take(600).collect();
        resp.on_hover_text_at_pointer(if full.chars().count() > 600 { format!("{short}…") } else { short });
    }
}

// ---------------------------------------------------------------------------
// Show page
// ---------------------------------------------------------------------------

pub fn show_page(ui: &mut Ui, cx: &mut Ctx, st: &PodcastState, id: &str) {
    let Some(slot) = st.shows.get(id) else {
        widgets::loading(ui, tr("Loading…"));
        return;
    };
    if !guard(ui, cx, &slot.status) {
        return;
    }
    let page = &slot.page;
    let show = &page.show;

    // Header: square cover, kind, title, host, description, buttons.
    ui.horizontal(|ui| {
        let size = 200.0;
        let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
        let tex = show.thumbnail.clone().map(ImageSrc::Url).and_then(|s| cx.images.get(&s, LARGE_PX));
        widgets::paint_artwork(ui, rect, tex.as_ref(), cx.radius * 1.4);
        ui.add_space(20.0);
        ui.vertical(|ui| {
            ui.add_space(20.0);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                icons::paint(ui.painter(), r, Icon::Mic, TEXT_DIM);
                ui.label(RichText::new(tr("Podcast")).size(13.0).color(TEXT_DIM));
            });
            ui.label(RichText::new(&show.title).size(30.0).strong().color(TEXT));
            if !show.author.is_empty() {
                let r = ui.add(egui::Label::new(RichText::new(&show.author).size(14.5).color(TEXT_DIM)).sense(Sense::click()));
                if let Some(aid) = &show.author_id {
                    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
                    if r.clicked() {
                        cx.act(Action::Navigate(Route::Artist(aid.clone())));
                    }
                }
            }
            let mut sub = episodes_count(page.episodes.len(), page.continuation.is_some());
            let mins: f64 = slot.songs.iter().filter_map(|s| s.duration_secs).sum::<f64>() / 60.0;
            if mins > 0.0 && page.continuation.is_none() {
                sub.push_str(&format!(" · {}", i18n::duration_label(mins.round() as u64)));
            }
            ui.label(RichText::new(sub).size(13.0).color(TEXT_DIM));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if !slot.songs.is_empty() {
                    if widgets::accent_button(ui, Icon::Play, tr("Play latest"), cx.accent, true).clicked() {
                        cx.act(Action::PlayList { songs: slot.songs.clone(), start: 0, shuffle: false });
                    }
                    if widgets::accent_button(ui, Icon::Queue, tr("Add to queue"), cx.accent, false).clicked() {
                        cx.act(Action::AddToQueue(slot.songs.as_ref().clone()));
                    }
                }
                let pl = show.id.strip_prefix("MPSP").unwrap_or(&show.id).to_string();
                menus::more_button(ui, cx, |ui, cx| {
                    if ui.button(tr("Copy link")).clicked() {
                        cx.act(Action::CopyText(format!("https://music.youtube.com/playlist?list={pl}")));
                        ui.close();
                    }
                    if let Some(aid) = &show.author_id
                        && ui.button(format!("{}: {}", tr("Go to channel"), show.author)).clicked()
                    {
                        cx.act(Action::Navigate(Route::Artist(aid.clone())));
                        ui.close();
                    }
                });
            });
        });
    });
    ui.add_space(14.0);

    // Description (collapsed to a few lines).
    if !page.description.trim().is_empty() {
        let full = page.description.trim();
        let long = full.chars().count() > 280 || full.lines().count() > 3;
        let text = if slot.expanded || !long {
            full.to_string()
        } else {
            let short: String = full.lines().take(3).collect::<Vec<_>>().join("\n").chars().take(280).collect();
            format!("{short}…")
        };
        egui::Frame::new().fill(Color32::from_white_alpha(8)).corner_radius(12).inner_margin(14).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).size(13.0).color(TEXT_DIM));
            if long {
                let label = if slot.expanded { tr("Show less") } else { tr("Show more") };
                if ui.add(egui::Button::new(RichText::new(label).size(12.5).color(TEXT)).frame(false)).clicked() {
                    act(cx, PodcastAction::ToggleDescription(id.to_string()));
                }
            }
        });
        ui.add_space(14.0);
    }

    widgets::section_title(ui, tr("Episodes"));
    if page.episodes.is_empty() {
        ui.label(RichText::new(tr("No episodes found")).color(TEXT_DIM));
        return;
    }
    for (i, e) in page.episodes.iter().enumerate() {
        episode_row(ui, cx, e, &slot.songs, i, false);
    }
    if page.continuation.is_some() && shelves::load_more_sentinel(ui, slot.loading_more) {
        act(cx, PodcastAction::ShowMore(id.to_string()));
    }
    ui.add_space(24.0);
}

/// "Results for “q”"
fn results_for(q: &str) -> String {
    if i18n::is_vi() { format!("Kết quả cho “{q}”") } else { format!("Results for “{q}”") }
}

/// "{n} episodes" ("{n}+ episodes" while more pages exist).
fn episodes_count(n: usize, more: bool) -> String {
    let plus = if more { "+" } else { "" };
    if i18n::is_vi() { format!("{n}{plus} tập") } else if n == 1 && !more { "1 episode".into() } else { format!("{n}{plus} episodes") }
}
