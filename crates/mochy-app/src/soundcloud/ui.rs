//! The SoundCloud page (search field, then the home feed or the search
//! results) and an uploader's profile page.

use std::sync::Arc;

use egui::{Color32, CornerRadius, Rect, RichText, Sense, Ui, Vec2, pos2, vec2};
use mochy_core::models::Song;

use scl_stream::User;

use super::{SclAction, SoundCloudState};
use crate::actions::{Action, Ctx};
use crate::browse::Slot;
use crate::images::{ImageSrc, LARGE_PX};
use crate::nav::Route;
use crate::ui::i18n::{self, tr};
use crate::widgets::{self, RowOpts, TEXT_DIM, icons, icons::Icon, menus, shelves};

fn act(cx: &mut Ctx, a: SclAction) {
    cx.act(Action::SoundCloud(a));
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
                act(cx, SclAction::Retry);
            }
            false
        }
        Some(Slot::Ready(_)) => true,
    }
}

pub fn page(ui: &mut Ui, cx: &mut Ctx, st: &mut SoundCloudState) {
    widgets::page_title(ui, "SoundCloud");
    ui.label(RichText::new(tr("Tracks, remixes and covers from SoundCloud")).size(13.5).color(TEXT_DIM));
    ui.add_space(12.0);

    // Search field.
    ui.horizontal(|ui| {
        let w = (ui.available_width() * 0.5).clamp(260.0, 480.0);
        let field = egui::TextEdit::singleline(&mut st.search_text)
            .hint_text(tr("Search SoundCloud…"))
            .desired_width(w)
            .margin(vec2(12.0, 8.0));
        let resp = ui.add(field);
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            act(cx, SclAction::Search(st.search_text.clone()));
        }
        if st.search.is_some() && ui.add(egui::Button::new(RichText::new(tr("Clear search")).color(TEXT_DIM)).frame(false)).clicked() {
            st.search_text.clear();
            act(cx, SclAction::Search(String::new()));
        }
    });
    ui.add_space(14.0);

    match st.search.clone() {
        Some(q) => results(ui, cx, st, &q),
        None => home(ui, cx, st),
    }
    ui.add_space(24.0);
}

fn home(ui: &mut Ui, cx: &mut Ctx, st: &SoundCloudState) {
    // the SoundCloud songs played most (shown once there are some)
    if !st.top.is_empty() {
        shelf_row(ui, cx, "top", tr("Your most played"), tr("The SoundCloud tracks you play the most"), &st.top);
    }
    if !guard(ui, cx, st.home.as_ref()) {
        return;
    }
    let Some(Slot::Ready(shelves)) = &st.home else { return };
    for shelf in shelves {
        shelf_row(ui, cx, &shelf.id, &shelf.title, &shelf.subtitle, &shelf.songs);
    }
}

/// Title + subtitle, Play / Shuffle, then a scrolling row of track cards.
fn shelf_row(ui: &mut Ui, cx: &mut Ctx, id: &str, title: &str, subtitle: &str, songs: &Arc<Vec<Song>>) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(title).size(20.0).strong().color(widgets::TEXT));
            if !subtitle.is_empty() {
                ui.label(RichText::new(subtitle).size(12.5).color(TEXT_DIM));
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            if widgets::accent_button(ui, Icon::Shuffle, tr("Shuffle"), cx.accent, false).clicked() {
                cx.act(Action::PlayList { songs: songs.clone(), start: 0, shuffle: true });
            }
            if widgets::accent_button(ui, Icon::Play, tr("Play"), cx.accent, true).clicked() {
                cx.act(Action::PlayList { songs: songs.clone(), start: 0, shuffle: false });
            }
        });
    });
    ui.add_space(6.0);
    egui::ScrollArea::horizontal().id_salt(("scl_shelf", id)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            for i in 0..songs.len() {
                track_card(ui, cx, songs, i);
            }
        });
    });
    ui.add_space(18.0);
}

fn results(ui: &mut Ui, cx: &mut Ctx, st: &SoundCloudState, q: &str) {
    ui.label(RichText::new(results_for(q)).size(13.0).color(TEXT_DIM));
    ui.add_space(6.0);
    let slot = st.results.get(q);
    if !guard(ui, cx, slot) {
        return;
    }
    let Some(Slot::Ready(found)) = slot else { return };
    if found.songs.is_empty() && found.users.is_empty() {
        ui.label(RichText::new(tr("No results")).color(TEXT_DIM));
        return;
    }
    if !found.users.is_empty() {
        shelves::section_header(ui, cx, tr("Artists"), None, None, false);
        user_cards(ui, cx, &found.users, ("scl_found_users", q));
        ui.add_space(14.0);
    }
    if !found.songs.is_empty() {
        shelves::section_header(ui, cx, tr("Tracks"), None, None, false);
        widgets::song_list(ui, cx, &found.songs, RowOpts::default());
    }
}

/// A scrolling row of round artist cards; a click opens the profile.
fn user_cards(ui: &mut Ui, cx: &mut Ctx, users: &[User], salt: impl std::hash::Hash + std::fmt::Debug) {
    egui::ScrollArea::horizontal().id_salt(salt).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            for u in users {
                let src = u.avatar_large().map(ImageSrc::Url);
                let sub = u.followers_count.map(followers).unwrap_or_default();
                if widgets::card(ui, cx, src.as_ref(), u.display_name(), &sub, true).clicked() {
                    cx.act(Action::Navigate(Route::SoundCloudUser(u.id)));
                }
            }
        });
    });
}

/// A track card: click plays `songs` from `idx`; the uploader's name under
/// it opens their profile; right click → song menu.
fn track_card(ui: &mut Ui, cx: &mut Ctx, songs: &Arc<Vec<Song>>, idx: usize) {
    let s = &songs[idx];
    let src = crate::images::song_src(s);
    let artist = widgets::artists_line(s);
    let resp = widgets::card(ui, cx, src.as_ref(), &s.title, &artist, false);
    let font = egui::FontId::proportional(12.5);
    let w = widgets::galley_trunc(ui, &artist, font, TEXT_DIM, widgets::CARD_W).size().x;
    let name = Rect::from_min_size(pos2(resp.rect.left(), resp.rect.top() + widgets::CARD_W + 26.0), vec2(w, 18.0));
    if let Some(aid) = s.artists.iter().find_map(|a| a.id.clone()) {
        let r = ui.interact(name, resp.id.with("uploader"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        if r.hovered() {
            ui.painter().line_segment([name.left_bottom() + vec2(0.0, -2.0), name.right_bottom() + vec2(0.0, -2.0)], egui::Stroke::new(1.0, TEXT_DIM));
        }
        if r.clicked() {
            cx.act(Action::Navigate(Route::Artist(aid)));
        }
    }
    if resp.clicked() {
        cx.act(Action::PlayList { songs: songs.clone(), start: idx, shuffle: false });
    }
    resp.context_menu(|ui| {
        widgets::song_menu(ui, cx, s, None);
        menus::song_menu_extra(ui, cx, s, &RowOpts::default());
    });
}

// ---------------------------------------------------------------------------
// Profile page
// ---------------------------------------------------------------------------

pub fn user_page(ui: &mut Ui, cx: &mut Ctx, st: &SoundCloudState, id: u64) {
    let slot = st.users.get(&id);
    if !guard(ui, cx, slot) {
        return;
    }
    let Some(Slot::Ready(page)) = slot else { return };
    let u = &page.user;

    // Banner (when the user has one), the avatar overlapping its bottom edge.
    let width = ui.available_width();
    let avatar = 168.0;
    let has_banner = u.banner_url().is_some();
    if let Some(banner) = u.banner_url() {
        let h = (width * 0.22).clamp(140.0, 240.0);
        let (rect, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
        let tex = cx.images.get(&ImageSrc::Url(banner.to_owned()), LARGE_PX);
        widgets::paint_artwork(ui, rect, tex.as_ref(), cx.radius * 1.4);
        // darker towards the bottom, where the avatar sits
        let fade = Rect::from_min_max(pos2(rect.left(), rect.bottom() - h * 0.6), rect.max);
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(fade.left_top(), Color32::TRANSPARENT);
        mesh.colored_vertex(fade.right_top(), Color32::TRANSPARENT);
        mesh.colored_vertex(fade.right_bottom(), Color32::from_black_alpha(150));
        mesh.colored_vertex(fade.left_bottom(), Color32::from_black_alpha(150));
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        ui.painter().add(mesh);
        ui.add_space(-avatar * 0.45);
    }

    ui.horizontal(|ui| {
        ui.add_space(if has_banner { 24.0 } else { 0.0 });
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(avatar), Sense::hover());
        if has_banner {
            ui.painter().circle_filled(rect.center(), avatar / 2.0 + 4.0, ui.visuals().panel_fill);
        }
        let tex = u.avatar_large().map(ImageSrc::Url).and_then(|s| cx.images.get(&s, LARGE_PX));
        widgets::paint_artwork(ui, rect, tex.as_ref(), avatar / 2.0);
        ui.add_space(20.0);
        ui.vertical(|ui| {
            ui.add_space(if has_banner { avatar * 0.45 + 6.0 } else { 28.0 });
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                icons::paint(ui.painter(), r, Icon::Cloud, TEXT_DIM);
                ui.label(RichText::new("SoundCloud").size(13.0).color(TEXT_DIM));
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new(u.display_name()).size(30.0).strong().color(widgets::TEXT));
                if u.verified == Some(true) {
                    ui.label(RichText::new("✔").size(16.0).color(widgets::accent_light(cx.accent))).on_hover_text(tr("Verified"));
                }
            });
            let place = [u.full_name.as_deref(), u.city.as_deref()]
                .into_iter()
                .flatten()
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != u.display_name())
                .collect::<Vec<_>>()
                .join(" · ");
            if !place.is_empty() {
                ui.label(RichText::new(place).size(14.0).color(TEXT_DIM));
            }
            let stats = [u.followers_count.map(followers), u.track_count.map(tracks_count)].into_iter().flatten().collect::<Vec<_>>().join(" · ");
            if !stats.is_empty() {
                ui.label(RichText::new(stats).size(13.0).color(TEXT_DIM));
            }
        });
    });
    ui.add_space(14.0);

    // Play / Shuffle / more.
    ui.horizontal(|ui| {
        let all = if page.tracks.is_empty() { &page.popular } else { &page.tracks };
        if !all.is_empty() {
            if widgets::accent_button(ui, Icon::Play, tr("Play"), cx.accent, true).clicked() {
                cx.act(Action::PlayList { songs: all.clone(), start: 0, shuffle: false });
            }
            if widgets::accent_button(ui, Icon::Shuffle, tr("Shuffle"), cx.accent, false).clicked() {
                cx.act(Action::PlayList { songs: all.clone(), start: 0, shuffle: true });
            }
        }
        if let Some(link) = u.permalink_url.clone() {
            menus::more_button(ui, cx, |ui, cx| {
                if ui.button(tr("Open on SoundCloud")).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(&link));
                    ui.close();
                }
                if ui.button(tr("Copy link")).clicked() {
                    cx.act(Action::CopyText(link.clone()));
                    ui.close();
                }
            });
        }
    });
    ui.add_space(14.0);

    // About (a few lines; "Show more" expands it).
    if let Some(desc) = u.description.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        let open_id = ui.scope_id().with(("scl_about", id));
        let open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
        let long = desc.chars().count() > 280 || desc.lines().count() > 4;
        let text = if open || !long {
            desc.to_owned()
        } else {
            let short: String = desc.lines().take(4).collect::<Vec<_>>().join("\n").chars().take(280).collect();
            format!("{short}…")
        };
        egui::Frame::new().fill(Color32::from_white_alpha(8)).corner_radius(CornerRadius::same(12)).inner_margin(14).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).size(13.0).color(TEXT_DIM));
            if long {
                let label = if open { tr("Show less") } else { tr("Show more") };
                if ui.add(egui::Button::new(RichText::new(label).size(12.5).color(widgets::TEXT)).frame(false)).clicked() {
                    ui.data_mut(|d| d.insert_temp(open_id, !open));
                }
            }
        });
        ui.add_space(16.0);
    }

    if !page.popular.is_empty() {
        shelves::section_header(ui, cx, tr("Popular"), None, None, false);
        widgets::song_list(ui, cx, &page.popular, RowOpts { numbered: true, ..Default::default() });
        ui.add_space(16.0);
    }
    if !page.tracks.is_empty() {
        shelf_row(ui, cx, &format!("user_tracks_{id}"), tr("Tracks"), "", &page.tracks);
    } else if page.popular.is_empty() {
        ui.label(RichText::new(tr("No tracks yet")).color(TEXT_DIM));
        ui.add_space(16.0);
    }
    if !page.related.is_empty() {
        shelves::section_header(ui, cx, tr("Fans also like"), None, None, false);
        user_cards(ui, cx, &page.related, ("scl_related", id));
    }
    ui.add_space(24.0);
}

/// "930 followers" / "930 người theo dõi" (1.2K, 3.4M for big numbers).
fn followers(n: u64) -> String {
    let n = compact(n);
    if i18n::is_vi() { format!("{n} người theo dõi") } else { format!("{n} followers") }
}

fn tracks_count(n: u64) -> String {
    if i18n::is_vi() {
        format!("{n} bài hát")
    } else if n == 1 {
        "1 track".into()
    } else {
        format!("{n} tracks")
    }
}

fn compact(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}K", n as f64 / 1e3).replace(".0K", "K"),
        _ => format!("{:.1}M", n as f64 / 1e6).replace(".0M", "M"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn compact_numbers() {
        assert_eq!(super::compact(930), "930");
        assert_eq!(super::compact(1_000), "1K");
        assert_eq!(super::compact(12_345), "12.3K");
        assert_eq!(super::compact(2_500_000), "2.5M");
    }
}


/// "Results for “q”"
fn results_for(q: &str) -> String {
    if i18n::is_vi() { format!("Kết quả cho “{q}”") } else { format!("Results for “{q}”") }
}
