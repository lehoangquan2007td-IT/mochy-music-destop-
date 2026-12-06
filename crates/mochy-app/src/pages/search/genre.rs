//! A mood / genre page opened from the search tiles (`GenreScreen.kt`):
//! a tall header with the page's first cover blurred behind the title and a
//! few lines about the genre, then each shelf as a row of cards, and after
//! the first one "From the community" — big cards fanning out the songs of
//! the page's playlists.

use egui::epaint::RectShape;
use egui::{Color32, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use mochy_core::models::{Playlist, ShelfItem, Song};
use mochy_innertube::explore::BrowsePage;

use super::logic;
use super::view::{self, PRIMARY, SECONDARY, TILE_HIGH};
use crate::actions::{Action, Ctx};
use crate::browse::{BrowseMsg, PageSlot, Slot};
use crate::nav::Route;
use crate::services::{AppMsg, Services};
use crate::ui::i18n::{self, tr};
use crate::widgets::{self, galley_trunc, lerp_color, menus};

const GENRE_ID: &str = "FEmusic_moods_and_genres_category";

/// "From the community" of a page: each playlist with its first songs
/// (`None` while loading).
pub type Community = Option<Vec<(Playlist, Vec<Song>)>>;

/// A browse route that is a mood / genre page.
pub fn is_genre(route: &Route) -> bool {
    matches!(route, Route::Browse { id, .. } if id == GENRE_ID)
}

/// A browse page key (`crate::browse::page_key`) of a mood / genre page.
pub fn is_genre_key(key: &str) -> bool {
    key.starts_with(&format!("b:{GENRE_ID}:"))
}

/// Fetch the songs of the page's first three playlists (`loadCommunity`).
pub fn load_community(svc: &Services, key: String, page: &BrowsePage) {
    let mut picks: Vec<Playlist> = Vec::new();
    for item in page.sections.iter().flat_map(|s| s.items.iter()) {
        if let ShelfItem::Playlist(p) = item
            && !picks.iter().any(|x| x.id == p.id)
        {
            picks.push(p.clone());
            if picks.len() == 3 {
                break;
            }
        }
    }
    let svc2 = svc.clone();
    svc.spawn(async move {
        let mut cards = Vec::new();
        if !picks.is_empty()
            && let Ok(client) = svc2.ytm().await
        {
            let mut set = tokio::task::JoinSet::new();
            for (i, p) in picks.into_iter().enumerate() {
                let c = client.clone();
                set.spawn(async move {
                    let id = p.browse_id.clone().unwrap_or_else(|| p.id.clone());
                    let r = c.playlist(&id).await.ok();
                    (i, p, r)
                });
            }
            let mut got = Vec::new();
            while let Some(Ok((i, mut p, r))) = set.join_next().await {
                if let Some((detail, songs)) = r
                    && !songs.is_empty()
                {
                    if p.song_count == 0 {
                        p.song_count = detail.song_count.max(songs.len() as u32);
                    }
                    got.push((i, p, songs.into_iter().take(6).collect::<Vec<Song>>()));
                }
            }
            got.sort_by_key(|(i, _, _)| *i);
            cards = got.into_iter().map(|(_, p, s)| (p, s)).collect();
        }
        svc2.bus.send(AppMsg::Browse(BrowseMsg::Community { key, cards }));
    });
}

/// The genre page in the page's scroll area.
pub fn page(ui: &mut Ui, cx: &mut Ctx, slot: &PageSlot, community: Option<&Community>, bg: Color32, retry: impl FnOnce(&mut Ctx)) {
    let p = &slot.page;
    let art = p.sections.iter().flat_map(|s| s.items.iter()).find_map(logic::item_thumb).map(str::to_owned);
    header(ui, cx, &p.title, art.as_deref(), bg);
    match &slot.status {
        Slot::Loading => {
            view::loading_dots(ui, 240.0);
            return;
        }
        Slot::Failed(e) => {
            if widgets::error_box(ui, e) {
                retry(cx);
            }
            return;
        }
        Slot::Ready(()) => {}
    }
    let sections: Vec<_> = p.sections.iter().filter(|s| !s.items.is_empty()).collect();
    if sections.is_empty() {
        view::note(ui, tr("Nothing here yet"), 200.0);
        return;
    }
    for (i, s) in sections.iter().enumerate() {
        if i == 0 {
            ui.add_space(10.0);
        }
        let title = if s.title.is_empty() { tr("Featured") } else { s.title.as_str() };
        view::section_header(ui, title, false, false, false);
        egui::ScrollArea::horizontal().id_salt(("genre_row", i)).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.add_space(view::PAD);
                ui.spacing_mut().item_spacing.x = 14.0;
                for (k, item) in s.items.iter().enumerate() {
                    let sub = s.subtitles.get(k).filter(|t| !t.trim().is_empty()).cloned().unwrap_or_else(|| card_subtitle(item));
                    card(ui, cx, Id::unique(("genre_card", i, k)), item, &sub);
                }
            });
        });
        ui.add_space(26.0);
        if i == 0 {
            match community {
                Some(Some(cards)) if cards.is_empty() => {}
                Some(Some(cards)) => {
                    view::section_header(ui, tr("From the community"), false, false, false);
                    egui::ScrollArea::horizontal().id_salt("genre_community").show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.add_space(view::PAD);
                            ui.spacing_mut().item_spacing.x = 14.0;
                            for (k, (pl, songs)) in cards.iter().enumerate() {
                                if community_card(ui, cx, Id::unique(("community", k)), pl, songs, bg).clicked() {
                                    cx.act(Action::Navigate(menus::playlist_route(pl)));
                                }
                            }
                        });
                    });
                    ui.add_space(26.0);
                }
                _ => {
                    view::section_header(ui, tr("From the community"), false, false, false);
                    view::loading_dots(ui, 300.0);
                    ui.add_space(26.0);
                }
            }
        }
    }
}

/// What a card says under its title when YouTube gave no line.
fn card_subtitle(item: &ShelfItem) -> String {
    match item {
        ShelfItem::Song(s) => widgets::artists_line(s),
        ShelfItem::Album(_) => tr("Album").into(),
        ShelfItem::Artist(_) => tr("Artist").into(),
        ShelfItem::Playlist(_) => tr("Playlist").into(),
    }
}

/// The header (`GenreHeader`): 300 px, the cover blurred and dimmed into
/// the page, the title and the genre's description at the bottom.
fn header(ui: &mut Ui, cx: &mut Ctx, title: &str, art: Option<&str>, bg: Color32) {
    let w = ui.available_width();
    let (full, _) = ui.allocate_exact_size(vec2(w, 300.0), Sense::hover());
    let rect = full.shrink2(vec2(view::PAD, 0.0));
    if !ui.is_rect_visible(rect) {
        return;
    }
    let radius = 20.0;
    let drawn = art.is_some_and(|u| view::blurred_backdrop(ui, cx, rect, u, radius, 1.0));
    if !drawn {
        view::gradient_rrect(ui.painter(), rect, radius, |p| {
            let t = ((p.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
            if t < 0.5 {
                lerp_color(Color32::from_rgb(0x3A, 0x3A, 0x44), Color32::from_rgb(0x1A, 0x1A, 0x1F), t * 2.0)
            } else {
                lerp_color(Color32::from_rgb(0x1A, 0x1A, 0x1F), bg, (t - 0.5) * 2.0)
            }
        });
    }
    // Into the page colour: a little at the top, clear in the middle, solid at the bottom.
    view::gradient_rrect(ui.painter(), rect, radius, |p| {
        let t = ((p.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        let a = if t < 0.35 {
            0.55 + (0.25 - 0.55) * t / 0.35
        } else if t < 0.72 {
            0.25 + (0.85 - 0.25) * (t - 0.35) / 0.37
        } else {
            0.85 + 0.15 * (t - 0.72) / 0.28
        };
        bg.gamma_multiply(a)
    });
    let pad = 24.0;
    let text_w = (rect.width() - 2.0 * pad).max(60.0);
    let desc = if title.is_empty() { String::new() } else { logic::genre_description(title).map(str::to_owned).unwrap_or_else(|| i18n::genre_featured_in(title)) };
    let mut y = rect.bottom() - 28.0;
    if !desc.is_empty() {
        let mut job = egui::text::LayoutJob::simple(desc, FontId::proportional(12.5), SECONDARY, text_w.min(720.0));
        job.wrap.max_rows = 5;
        job.wrap.overflow_character = Some('…');
        let g = ui.painter().layout_job(job);
        y -= g.size().y;
        ui.painter().galley(pos2(rect.left() + pad, y), g, SECONDARY);
        y -= 8.0;
    }
    let mut job = egui::text::LayoutJob::simple(title.to_owned(), crate::ui::theme::heading(ui.ctx(), 36.0), PRIMARY, text_w);
    job.wrap.max_rows = 2;
    job.wrap.overflow_character = Some('…');
    let g = ui.painter().layout_job(job);
    y -= g.size().y;
    ui.painter().galley(pos2(rect.left() + pad, y), g, PRIMARY);
    ui.add_space(4.0);
}

/// A 146 px card (`GenreItemCard`): cover, title, one line under it.
fn card(ui: &mut Ui, cx: &mut Ctx, id: Id, item: &ShelfItem, subtitle: &str) {
    let size = vec2(146.0, 146.0 + 44.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let lift = if crate::ui::motion::enabled() { ui.ctx().animate_bool_with_time(id.with("lift"), resp.hovered(), 0.12) } else { 0.0 };
        let art = Rect::from_min_size(rect.min - vec2(0.0, 3.0 * lift), Vec2::splat(146.0));
        let round = matches!(item, ShelfItem::Artist(_));
        view::artwork(ui, cx, art, logic::item_thumb(item), round, 10.0);
        if resp.hovered() {
            ui.painter().rect_filled(art, if round { 73.0 } else { 10.0 }, Color32::from_black_alpha(50));
        }
        let ty = rect.top() + 146.0 + 8.0;
        let g = galley_trunc(ui, logic::item_title(item), FontId::proportional(13.5), PRIMARY, 146.0);
        ui.painter().galley(pos2(rect.left(), ty), g, PRIMARY);
        let g2 = galley_trunc(ui, subtitle, FontId::proportional(11.5), SECONDARY, 146.0);
        ui.painter().galley(pos2(rect.left(), ty + 18.0), g2, SECONDARY);
    }
    if resp.clicked() {
        match item {
            ShelfItem::Song(s) => cx.act(Action::PlaySong(s.clone())),
            ShelfItem::Album(a) => cx.act(Action::Navigate(Route::Album(a.id.clone()))),
            ShelfItem::Artist(a) => cx.act(Action::Navigate(Route::Artist(a.id.clone()))),
            ShelfItem::Playlist(p) => cx.act(Action::Navigate(menus::playlist_route(p))),
        }
    }
    let e = logic::Entry::new(item.clone(), None);
    resp.context_menu(|ui| super::content::menu(ui, cx, &e));
}

/// Fill the square corners of `rect` outside its rounding with `color`
/// (so shapes clipped to the rect still look rounded).
fn mask_corners(painter: &egui::Painter, rect: Rect, r: f32, color: Color32) {
    let corners = [
        (rect.left_top(), pos2(rect.left() + r, rect.top() + r), 180.0f32),
        (rect.right_top(), pos2(rect.right() - r, rect.top() + r), 270.0),
        (rect.right_bottom(), pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (rect.left_bottom(), pos2(rect.left() + r, rect.bottom() - r), 90.0),
    ];
    for (corner, c, start) in corners {
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(corner, color);
        for k in 0..=8 {
            let a = (start + 90.0 * k as f32 / 8.0).to_radians();
            mesh.colored_vertex(c + vec2(a.cos(), a.sin()) * r, color);
        }
        for k in 1..9u32 {
            mesh.add_triangle(0, k, k + 1);
        }
        painter.add(mesh);
    }
}

/// A "From the community" card (`GenreCommunityCard`): 268 × 320, the
/// playlist's covers in two tilted rows, dark at the bottom where the
/// title and song count sit.
fn community_card(ui: &mut Ui, cx: &mut Ctx, id: Id, pl: &Playlist, songs: &[Song], bg: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(268.0, 320.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let hover = if crate::ui::motion::enabled() { ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.25) } else { 0.0 };
    let card_bg = Color32::from_rgb(0x15, 0x15, 0x19);
    ui.painter().rect_filled(rect, 20.0, card_bg);
    let clip = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    // Covers on a grid turned 35°, scaled 1.3, nudged right and up.
    let box_c = pos2(rect.center().x, rect.top() + 98.0);
    let angle = (35.0f32 + hover * 3.0).to_radians();
    let (sin, cos) = angle.sin_cos();
    let scale = 1.3 + 0.04 * hover;
    let cell = 82.0;
    let gap = 8.0;
    let rows: [&[Song]; 2] = [&songs[..songs.len().min(3)], songs.get(3..songs.len().min(5)).unwrap_or(&[])];
    for (ri, row) in rows.iter().enumerate() {
        let n = row.len() as f32;
        let y = (ri as f32 - 0.5) * (cell + gap);
        for (k, s) in row.iter().enumerate() {
            let x = (k as f32 - (n - 1.0) / 2.0) * (cell + gap);
            let local = vec2(x, y) * scale;
            let rot = vec2(local.x * cos - local.y * sin, local.x * sin + local.y * cos);
            let c: Pos2 = box_c + rot + vec2(40.0, -26.0);
            let r = Rect::from_center_size(c, Vec2::splat(cell * scale));
            let tex = crate::images::song_src(s).and_then(|src| cx.images.get(&src, 256));
            let shape = match &tex {
                Some(t) => RectShape::filled(r, 12.0 * scale, Color32::WHITE).with_texture(t.id(), widgets::cover_uv(t.size_vec2(), r.size())),
                None => RectShape::filled(r, 12.0 * scale, TILE_HIGH),
            }
            .with_angle(angle);
            clip.add(shape);
        }
    }
    // Dark from the middle down so the title reads.
    view::gradient_rrect(&clip, rect, 20.0, |p| {
        let t = ((p.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        let a = if t < 0.45 {
            0.0
        } else if t < 0.75 {
            0.72 * (t - 0.45) / 0.30
        } else {
            0.72 + 0.20 * (t - 0.75) / 0.25
        };
        Color32::from_black_alpha((a * 255.0) as u8)
    });
    mask_corners(&clip, rect, 20.0, bg);
    ui.painter().rect_stroke(rect, 20.0, Stroke::new(1.0, Color32::from_white_alpha(13 + (10.0 * hover) as u8)), StrokeKind::Inside);
    let tw = rect.width() - 36.0;
    let count = (pl.song_count > 0).then(|| i18n::songs_count(pl.song_count as usize));
    let mut y = rect.bottom() - 22.0;
    if let Some(c) = &count {
        let g = galley_trunc(ui, c, FontId::proportional(12.5), Color32::from_white_alpha(190), tw);
        y -= g.size().y;
        ui.painter().galley(pos2(rect.left() + 20.0, y), g, Color32::WHITE);
    }
    let mut job = egui::text::LayoutJob::simple(pl.name.clone(), crate::ui::theme::heading(ui.ctx(), 26.0), Color32::WHITE, tw);
    job.wrap.max_rows = 2;
    job.wrap.overflow_character = Some('…');
    let g = ui.painter().layout_job(job);
    y -= g.size().y;
    ui.painter().galley(pos2(rect.left() + 20.0, y), g, Color32::WHITE);
    resp
}
