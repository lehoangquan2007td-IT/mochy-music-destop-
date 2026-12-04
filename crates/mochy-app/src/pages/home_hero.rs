//! Home hero: the "radio" card (what is playing, on the turntable of the
//! Turntable player style) next to a recommendations card, plus the page's
//! artwork-coloured backdrop and the listening line under the greeting.
//!
//! Nothing plays → no radio card (the recommendations take the whole row)
//! and no backdrop tint. A song plays → the card and the backdrop take the
//! colours of its artwork, fading between songs.

use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, CornerRadius, FontId, Id, Mesh, Painter, Pos2, Rect, Sense, Shape, Ui, Vec2, pos2, vec2};
use mochy_core::models::{ShelfItem, Song};

use super::{Data, NowInfo};
use crate::actions::{Action, Ctx};
use crate::browse::{BrowseState, Slot};
use crate::images::THUMB_PX;
use crate::pages::art_field::{self, ArtField, COLS, ROWS};
use crate::pages::player_styles;
use crate::ui::i18n::tr;
use crate::widgets::{self, TEXT, TEXT_DIM, TEXT_FAINT, icons, icons::Icon, lerp_color};

const HERO_H: f32 = 250.0;
const GAP: f32 = 16.0;
/// Below this width the two cards stack.
const STACK_W: f32 = 760.0;

// ---------------------------------------------------------------------------
// Backdrop
// ---------------------------------------------------------------------------

/// Paint the artwork-coloured backdrop over the top of the page (`panel` =
/// the whole central panel, top bar included). `field` = the colour map of
/// the current cover (`None` when nothing plays): each part of the page takes
/// the colour of the same part of the picture, fading out downward. Colours
/// ease between songs and fade in / out.
pub fn backdrop(ui: &Ui, panel: Rect, bg: Color32, field: Option<&ArtField>) {
    let ctx = ui.ctx();
    let id = Id::unique("home_backdrop_field");
    let mut st: Backdrop = ctx.data(|d| d.get_temp(id)).unwrap_or(Backdrop { table: vec![bg; COLS * ROWS], intensity: 0.0 });
    let dt = ctx.input(|i| i.stable_dt).clamp(0.0, 0.1);
    let t = (1.0 - (-dt * 4.0).exp()).max(0.03);
    let mut moving = false;
    if let Some(f) = field {
        for (cur, c) in st.table.iter_mut().zip(&f.cells) {
            let target = art_field::tone(*c, 0.30, 0.30, 0.62);
            let n = lerp_color(*cur, target, t);
            let close = |a: u8, b: u8| a.abs_diff(b) <= 2;
            *cur = if n == *cur || (close(n.r(), target.r()) && close(n.g(), target.g()) && close(n.b(), target.b())) {
                target
            } else {
                moving = true;
                n
            };
        }
    }
    let want = if field.is_some() { 1.0 } else { 0.0 };
    if (st.intensity - want).abs() > 0.005 {
        st.intensity += (want - st.intensity) * t.max(0.06);
        moving = true;
    } else {
        st.intensity = want;
    }
    if moving {
        crate::ui::pace::animate(ctx);
    }
    let intensity = st.intensity;
    let table = st.table.clone();
    ctx.data_mut(|d| d.insert_temp(id, st));
    if intensity <= 0.0 {
        return;
    }
    // Colour map over the top, gone a little below the hero row.
    let h = (HERO_H + 360.0).min(panel.height());
    let top = Rect::from_min_size(panel.min, vec2(panel.width(), h));
    let fade = |y: f32| {
        let stops = [(0.0, 1.0), (0.4, 0.88), (0.72, 0.45), (1.0, 0.0)];
        let mut out = 0.0;
        for w in stops.windows(2) {
            let ((y0, a0), (y1, a1)) = (w[0], w[1]);
            if y >= y0 && y <= y1 {
                out = a0 + (a1 - a0) * (y - y0) / (y1 - y0);
            }
        }
        out
    };
    let (nx, ny) = (28usize, 14usize);
    let mut m = Mesh::default();
    for j in 0..ny {
        let fy = j as f32 / (ny - 1) as f32;
        // The picture spans the solid part; below that its bottom row fades out.
        let v = (fy / 0.7).min(1.0);
        let a = fade(fy) * intensity;
        for i in 0..nx {
            let u = i as f32 / (nx - 1) as f32;
            let c = lerp_color(bg, ArtField::sample_table(&table, u, v), a);
            m.colored_vertex(pos2(top.left() + top.width() * u, top.top() + top.height() * fy), c);
        }
    }
    grid_triangles(&mut m, nx, ny);
    Painter::new(ctx.clone(), ui.layer_id(), panel).add(Shape::mesh(m));
}

/// Backdrop colours as shown (eased toward the current cover).
#[derive(Clone)]
struct Backdrop {
    table: Vec<Color32>,
    intensity: f32,
}

/// The backdrop's current colours, brightened for the radio card.
fn card_table(ui: &Ui) -> Option<Vec<Color32>> {
    let st: Backdrop = ui.ctx().data(|d| d.get_temp(Id::unique("home_backdrop_field")))?;
    if st.intensity < 0.05 {
        return None;
    }
    Some(
        st.table
            .iter()
            .map(|c| {
                let mut h = egui::ecolor::HsvaGamma::from(*c);
                h.v = (h.v * 1.1 + 0.13).min(0.62);
                h.s = (h.s * 0.95).min(0.6);
                Color32::from(h)
            })
            .collect(),
    )
}

fn grid_triangles(m: &mut Mesh, nx: usize, ny: usize) {
    for j in 0..ny - 1 {
        for i in 0..nx - 1 {
            let a = (j * nx + i) as u32;
            let b = a + 1;
            let c = a + nx as u32;
            let d = c + 1;
            m.add_triangle(a, b, c);
            m.add_triangle(b, d, c);
        }
    }
}

// ---------------------------------------------------------------------------
// Listening line under the greeting
// ---------------------------------------------------------------------------

/// "Today 1.2 h listened · This week: <top artist>" from the recent history
/// (last 500 plays). `None` with no plays this week.
pub fn listening_line(st: &BrowseState) -> Option<String> {
    let off = st.lib.utc_offset_secs * 1000;
    let now = crate::browse::now_ms();
    let day_start = (now + off).div_euclid(86_400_000) * 86_400_000 - off;
    let week_start = now - 7 * 86_400_000;
    let mut today = 0i64;
    let mut by_artist: Vec<(String, i64)> = Vec::new();
    for e in st.lib.history.iter() {
        if e.timestamp >= day_start {
            today += e.play_time_ms.max(0);
        }
        if e.timestamp >= week_start
            && let Some(a) = e.song.artists.first().map(|a| a.name.trim()).filter(|n| !n.is_empty())
        {
            match by_artist.iter_mut().find(|(n, _)| n == a) {
                Some((_, t)) => *t += e.play_time_ms.max(1),
                None => by_artist.push((a.to_owned(), e.play_time_ms.max(1))),
            }
        }
    }
    let top = by_artist.into_iter().max_by_key(|(_, t)| *t).map(|(n, _)| n);
    let mut parts = Vec::new();
    if today >= 360_000 {
        parts.push(tr("Today you've listened {h} h").replace("{h}", &super::stats::hours_decimal(today)));
    }
    if let Some(a) = top {
        parts.push(tr("This week sounds like {artist}").replace("{artist}", &a));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The line, with a small headphones-ish note icon in front.
pub fn listening_label(ui: &mut Ui, text: &str) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
        icons::paint(ui.painter(), r, Icon::Note, TEXT_DIM);
        ui.add_space(2.0);
        ui.label(egui::RichText::new(text).size(13.0).color(TEXT_DIM));
    });
    ui.add_space(12.0);
}

// ---------------------------------------------------------------------------
// The hero row
// ---------------------------------------------------------------------------

/// Radio card (when a song is current) + recommendations card.
pub fn show(ui: &mut Ui, cx: &mut Ctx, now: &NowInfo, grad: (Color32, Color32), data: &Data, st: &BrowseState) {
    let picks = picks(ui, st, data);
    let playing = now.song.is_some();
    if !playing && picks.is_none() {
        return;
    }
    let w = ui.available_width();
    let stacked = w < STACK_W;
    let (radio_w, recs_w) = match (playing, picks.is_some()) {
        (true, false) => (w, 0.0),
        (false, _) => (0.0, w),
        (true, true) if stacked => (w, w),
        (true, true) => {
            let r = (w * 0.5).clamp(440.0, 620.0);
            (r, w - r - GAP)
        }
    };
    let total_h = if stacked && playing && picks.is_some() { HERO_H * 2.0 + GAP } else { HERO_H };
    let (row, _) = ui.allocate_exact_size(vec2(w, total_h), Sense::hover());
    let mut x = row.left();
    let mut y = row.top();
    if playing {
        let r = Rect::from_min_size(pos2(x, y), vec2(radio_w, HERO_H));
        radio_card(ui, cx, now, grad, r);
        if stacked {
            y += HERO_H + GAP;
        } else {
            x += radio_w + GAP;
        }
    }
    if let Some(p) = &picks {
        let r = Rect::from_min_size(pos2(x, y), vec2(recs_w, HERO_H));
        recs_card(ui, cx, p, r);
    }
    ui.add_space(18.0);
}

// ---- radio -----------------------------------------------------------------

fn radio_card(ui: &mut Ui, cx: &mut Ctx, now: &NowInfo, grad: (Color32, Color32), r: Rect) {
    let Some(song) = &now.song else { return };
    if !ui.is_rect_visible(r) {
        return;
    }
    // Card colours: the backdrop's colour map, brighter (one colour when the
    // backdrop has none yet).
    let table = card_table(ui).unwrap_or_else(|| vec![muted(grad.0, 0.56, 0.5); COLS * ROWS]);
    let base = ArtField::sample_table(&table, 0.12, 0.85);
    let p = ui.painter().clone();
    p.add(egui::epaint::Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(70) }.as_shape(r, CornerRadius::same(24)));
    field_rounded(&p, r, 24.0, &table);
    p.rect_stroke(r, CornerRadius::same(24), egui::Stroke::new(1.0, Color32::from_white_alpha(18)), egui::StrokeKind::Inside);

    // Turntable on the right (its arm seeks, clicking the record toggles).
    let side = r.height() - 50.0;
    let art = Rect::from_min_size(pos2(r.right() - 22.0 - side, r.top() + 18.0), Vec2::splat(side));
    let tex = song_tex(cx, song, crate::images::LARGE_PX);
    let spin = player_styles::look().player.spin_records;
    player_styles::turntable::show(ui, cx, now, art, tex.as_ref(), spin);

    // Text column on the left.
    let pad = 24.0;
    let left = r.left() + pad;
    let text_w = (art.left() - 18.0 - left).max(60.0);
    let ink = Color32::WHITE;
    let soft = Color32::from_white_alpha(200);
    let mut y = r.top() + pad;
    // "▮▮▮ NOW PLAYING" with bars that dance while playing.
    let bars = Rect::from_min_size(pos2(left, y + 1.0), vec2(12.0, 10.0));
    eq_bars(ui, &p, bars, now.playing, soft);
    let label = spaced(&tr("Now playing").to_uppercase(), FontId::proportional(10.5), soft, 1.4);
    let g = p.layout_job(label);
    p.galley(pos2(bars.right() + 7.0, y), g, soft);
    y += 32.0;
    if let Some(album) = song.album_name.as_deref().filter(|a| !a.trim().is_empty()) {
        let g = widgets::galley_trunc(ui, album, FontId::proportional(12.5), soft, text_w);
        p.galley(pos2(left, y), g, soft);
    }
    y += 20.0;
    let title_font = crate::ui::theme::heading(ui.ctx(), 26.0);
    let g = widgets::galley_trunc(ui, &song.title, title_font, ink, text_w);
    let title_rect = Rect::from_min_size(pos2(left, y), g.size());
    p.galley(title_rect.min, g, ink);
    y += title_rect.height() + 2.0;
    let g = widgets::galley_trunc(ui, &widgets::artists_line(song), FontId::proportional(14.0), soft, text_w);
    let artist_rect = Rect::from_min_size(pos2(left, y), g.size());
    p.galley(artist_rect.min, g, soft);
    // Title / artist open the full player.
    let open = ui.interact(title_rect.union(artist_rect), ui.scope_id().with("home_radio_open"), Sense::click());
    if open.clicked() {
        cx.act(Action::SetNowPlaying(true));
    }
    open.on_hover_cursor(egui::CursorIcon::PointingHand);

    // Bottom: play / pause, next, and the stream format.
    let btn_c = pos2(left + 23.0, r.bottom() - pad - 23.0);
    let btn = Rect::from_center_size(btn_c, Vec2::splat(46.0));
    let resp = ui.interact(btn, ui.scope_id().with("home_radio_toggle"), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
    let fill = lerp_color(base, Color32::WHITE, 0.72 + 0.1 * hover);
    p.circle_filled(btn_c, 23.0 + 1.5 * hover, fill);
    let icon = if now.playing { Icon::Pause } else { Icon::Play };
    icons::paint(&p, Rect::from_center_size(btn_c, Vec2::splat(20.0)), icon, lerp_color(base, Color32::BLACK, 0.35));
    if resp.clicked() {
        cx.act(Action::Toggle);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let next_c = btn_c + vec2(46.0, 0.0);
    let next = ui.interact(Rect::from_center_size(next_c, Vec2::splat(32.0)), ui.scope_id().with("home_radio_next"), Sense::click());
    if next.hovered() {
        p.circle_filled(next_c, 16.0, Color32::from_white_alpha(28));
    }
    icons::paint(&p, Rect::from_center_size(next_c, Vec2::splat(18.0)), Icon::Next, soft);
    if next.clicked() {
        cx.act(Action::Next);
    }
    next.on_hover_text(tr("Next"));
    if let Some(b) = player_styles::badge(now) {
        let max = (art.left() - 18.0 - (next_c.x + 26.0)).max(30.0);
        let g = widgets::galley_trunc(ui, &b, FontId::proportional(12.0), soft, max);
        p.galley(pos2(next_c.x + 26.0, btn_c.y - g.size().y / 2.0), g, soft);
    }
}

/// Three little level bars; they bounce while playing.
fn eq_bars(ui: &Ui, p: &Painter, r: Rect, playing: bool, color: Color32) {
    let t = ui.input(|i| i.time) as f32;
    let anim = playing && player_styles::animations();
    for k in 0..3 {
        let h = if anim {
            0.35 + 0.65 * (0.5 + 0.5 * (t * (5.0 + k as f32 * 1.7) + k as f32 * 1.3).sin())
        } else {
            [0.5, 0.85, 0.65][k]
        };
        let x = r.left() + k as f32 * 4.5;
        let bar = Rect::from_min_max(pos2(x, r.bottom() - r.height() * h), pos2(x + 2.5, r.bottom()));
        p.rect_filled(bar, CornerRadius::same(1), color);
    }
    if anim {
        crate::ui::pace::animate(ui.ctx());
    }
}

// ---- recommendations -------------------------------------------------------

struct Picks {
    title: String,
    subtitle: String,
    songs: Arc<Vec<Song>>,
}

/// What to recommend: the "Discover for you" taste mix (songs you have not
/// played yet), else a daily mix, else YouTube Music's quick picks, else your
/// own quick picks / most played.
fn picks(ui: &Ui, st: &BrowseState, data: &Data) -> Option<Picks> {
    if let Some(set) = crate::taste::mixes::current() {
        let mut best = None;
        for m in set.mixes.iter().filter(|m| !m.songs.is_empty()) {
            let rank = match m.kind {
                crate::taste::mixes::MixKind::Discover => 0,
                crate::taste::mixes::MixKind::Daily(_) => 1,
                crate::taste::mixes::MixKind::Daypart(_) => 2,
            };
            if best.as_ref().is_none_or(|(r, _)| rank < *r) {
                best = Some((rank, m));
            }
        }
        if let Some((_, m)) = best {
            return Some(Picks { title: m.title(), subtitle: m.subtitle(), songs: m.songs.clone() });
        }
    }
    if matches!(st.home.status, Some(Slot::Ready(()))) {
        let sec = st.home.sections.iter().take(3).find(|s| {
            s.rows && !s.items.is_empty() && s.items.iter().all(|i| matches!(i, ShelfItem::Song(_)))
        });
        if let Some(sec) = sec {
            // Keep one Arc per section so "play" hands the queue a stable list.
            let key = Id::unique(("home_hero_yt", &sec.title, sec.items.len()));
            let songs: Arc<Vec<Song>> = ui.ctx().data_mut(|d| {
                d.get_temp_mut_or_insert_with(key, || {
                    Arc::new(
                        sec.items
                            .iter()
                            .filter_map(|i| match i {
                                ShelfItem::Song(s) => Some(s.clone()),
                                _ => None,
                            })
                            .collect::<Vec<_>>(),
                    )
                })
                .clone()
            });
            return Some(Picks { title: sec.title.clone(), subtitle: tr("From YouTube Music").into(), songs });
        }
    }
    if !st.lib.quick_picks.is_empty() {
        return Some(Picks { title: tr("Quick picks").into(), subtitle: tr("What you play most lately").into(), songs: st.lib.quick_picks.clone() });
    }
    if !data.most_played.is_empty() {
        return Some(Picks { title: tr("Most played").into(), subtitle: tr("What you play most lately").into(), songs: data.most_played.clone() });
    }
    None
}

fn recs_card(ui: &mut Ui, cx: &mut Ctx, picks: &Picks, r: Rect) {
    if !ui.is_rect_visible(r) {
        return;
    }
    let p = ui.painter().clone();
    p.rect_filled(r, CornerRadius::same(24), Color32::from_rgba_unmultiplied(0x10, 0x10, 0x12, 150));
    p.rect_stroke(r, CornerRadius::same(24), egui::Stroke::new(1.0, Color32::from_white_alpha(14)), egui::StrokeKind::Inside);
    let pad = 20.0;
    let inner = r.shrink(pad);
    let id = ui.scope_id().with("home_recs");

    // Buttons, right to left: next page, previous page, play, shuffle.
    let n = picks.songs.len();
    let card_art = (inner.height() - 58.0 - 42.0).clamp(80.0, 150.0);
    let step = card_art + 14.0;
    let per_page = ((inner.width() + 14.0) / step).floor().max(1.0) as usize;
    let max_first = n.saturating_sub(per_page);
    let first: usize = ui.ctx().data(|d| d.get_temp(id)).unwrap_or(0).min(max_first);
    let mut new_first = first;
    let size = 34.0;
    let cy = inner.top() + 17.0;
    let mut x = inner.right() - size / 2.0;
    let accent = cx.accent;
    let round_btn = |ui: &mut Ui, c: Pos2, icon: Icon, filled: bool, enabled: bool, tip: &str, key: &str| -> bool {
        let rect = Rect::from_center_size(c, Vec2::splat(size));
        let resp = ui.interact(rect, id.with(key), if enabled { Sense::click() } else { Sense::hover() });
        let hover = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() && enabled, 0.12);
        let (fill, ink) = if filled {
            (lerp_color(widgets::accent_light(accent), Color32::WHITE, 0.25 + 0.15 * hover), Color32::from_rgb(0x1A, 0x1A, 0x1C))
        } else {
            (Color32::from_white_alpha((20.0 + 22.0 * hover) as u8), if enabled { TEXT } else { TEXT_FAINT })
        };
        p.circle_filled(c, size / 2.0, fill);
        icons::paint(&p, Rect::from_center_size(c, Vec2::splat(16.0)), icon, ink);
        let clicked = enabled && resp.clicked();
        resp.on_hover_text(tip);
        clicked
    };
    if round_btn(ui, pos2(x, cy), Icon::Forward, false, first < max_first, tr("Next"), "next") {
        new_first = (first + per_page).min(max_first);
    }
    x -= size + 8.0;
    if round_btn(ui, pos2(x, cy), Icon::Back, false, first > 0, tr("Previous"), "prev") {
        new_first = first.saturating_sub(per_page);
    }
    x -= size + 8.0;
    if round_btn(ui, pos2(x, cy), Icon::Play, true, n > 0, tr("Play"), "play") {
        cx.act(Action::PlayList { songs: picks.songs.clone(), start: 0, shuffle: false });
    }
    x -= size + 8.0;
    if round_btn(ui, pos2(x, cy), Icon::Shuffle, false, n > 0, tr("Shuffle"), "shuffle") {
        cx.act(Action::PlayList { songs: picks.songs.clone(), start: 0, shuffle: true });
    }
    if new_first != first {
        ui.ctx().data_mut(|d| d.insert_temp(id, new_first));
    }

    // Title + subtitle, left of the buttons.
    let text_w = (x - size / 2.0 - 12.0 - inner.left()).max(40.0);
    let g = widgets::galley_trunc(ui, &picks.title, crate::ui::theme::heading(ui.ctx(), 19.0), TEXT, text_w);
    let th = g.size().y;
    p.galley(inner.left_top(), g, TEXT);
    let g = widgets::galley_trunc(ui, &picks.subtitle, FontId::proportional(12.5), TEXT_DIM, text_w);
    p.galley(inner.left_top() + vec2(0.0, th + 2.0), g, TEXT_DIM);

    // Cards, sliding a page at a time.
    let row = Rect::from_min_max(pos2(inner.left(), inner.top() + 58.0), inner.right_bottom());
    let off = ui.ctx().animate_value_with_time(id.with("off"), first as f32 * step, 0.28);
    let clip = Painter::new(ui.ctx().clone(), ui.layer_id(), row.intersect(ui.clip_rect()));
    for (i, s) in picks.songs.iter().enumerate() {
        let cx0 = row.left() + i as f32 * step - off;
        if cx0 + card_art < row.left() - step || cx0 > row.right() + step {
            continue;
        }
        let card = Rect::from_min_size(pos2(cx0, row.top()), vec2(card_art, row.height()));
        let hit = card.intersect(row);
        if hit.width() <= 1.0 {
            continue;
        }
        let resp = ui.interact(hit, id.with(("card", i)), Sense::click());
        let lift = ui.ctx().animate_bool_with_time(resp.id.with("lift"), resp.hovered(), 0.12);
        let art = Rect::from_min_size(card.min - vec2(0.0, 3.0 * lift), Vec2::splat(card_art));
        let tex = song_tex(cx, s, THUMB_PX);
        paint_art(&clip, art, tex.as_ref(), cx.radius.min(14.0));
        if resp.hovered() {
            clip.rect_filled(art, CornerRadius::same(cx.radius.min(14.0) as u8), Color32::from_black_alpha(60));
            clip.circle_filled(art.center(), 18.0, Color32::from_black_alpha(140));
            icons::paint(&clip, Rect::from_center_size(art.center(), Vec2::splat(16.0)), Icon::Play, Color32::WHITE);
        }
        let playing_now = cx.current_id == Some(s.id.as_str());
        let tcol = if playing_now { widgets::accent_light(cx.accent) } else { TEXT };
        let g = widgets::galley_trunc(ui, &s.title, FontId::proportional(13.5), tcol, card_art);
        clip.galley(pos2(card.left(), art.bottom() + 8.0), g, tcol);
        let g = widgets::galley_trunc(ui, &widgets::artists_line(s), FontId::proportional(12.0), TEXT_DIM, card_art);
        clip.galley(pos2(card.left(), art.bottom() + 26.0), g, TEXT_DIM);
        if resp.clicked() {
            cx.act(Action::PlayList { songs: picks.songs.clone(), start: i, shuffle: false });
        }
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        resp.context_menu(|ui| {
            widgets::song_menu(ui, cx, s, None);
            widgets::menus::song_menu_extra(ui, cx, s, &widgets::RowOpts::default());
        });
    }
    // Horizontal wheel / shift+wheel over the row pages too.
    if ui.rect_contains_pointer(row) {
        let d = ui.input(|i| i.smooth_scroll_delta);
        let dx = if d.x.abs() > d.y.abs() { d.x } else if ui.input(|i| i.modifiers.shift) { d.y } else { 0.0 };
        let acc_id = id.with("wheel");
        if dx != 0.0 {
            let acc: f32 = ui.ctx().data(|dd| dd.get_temp(acc_id)).unwrap_or(0.0) + dx;
            let mut f = new_first;
            let mut a = acc;
            if a <= -step {
                f = (f + 1).min(max_first);
                a = 0.0;
            } else if a >= step {
                f = f.saturating_sub(1);
                a = 0.0;
            }
            ui.ctx().data_mut(|dd| {
                dd.insert_temp(acc_id, a);
                dd.insert_temp(id, f);
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn song_tex(cx: &mut Ctx, song: &Song, px: u32) -> Option<egui::TextureHandle> {
    crate::images::song_src(song).and_then(|s| cx.images.get(&s, px))
}

/// Artwork painted through `p` (so it is clipped to the card row).
fn paint_art(p: &Painter, rect: Rect, tex: Option<&egui::TextureHandle>, radius: f32) {
    let cr = CornerRadius::same(radius.clamp(0.0, 255.0) as u8);
    match tex {
        Some(t) => {
            let uv = widgets::cover_uv(t.size_vec2(), rect.size());
            let mut shape = egui::epaint::RectShape::filled(rect, cr, Color32::WHITE);
            shape.brush = Some(Arc::new(egui::epaint::Brush { fill_texture_id: t.id(), uv }));
            p.add(shape);
        }
        None => {
            p.rect_filled(rect, cr, widgets::SURFACE_2);
            icons::paint(p, Rect::from_center_size(rect.center(), Vec2::splat(rect.width() * 0.36)), Icon::Note, TEXT_FAINT);
        }
    }
}

/// Rounded rect filled with the colour map `table` (the picture's layout
/// stretched over the card), a little darker toward the bottom. A grid mesh
/// whose outer vertices are pulled onto the rounded outline, over an
/// anti-aliased base so the edge stays smooth.
fn field_rounded(p: &Painter, r: Rect, radius: f32, table: &[Color32]) {
    let shade = |c: Color32, v: f32| lerp_color(c, Color32::BLACK, 0.22 * v);
    p.rect_filled(r, CornerRadius::same(radius as u8), shade(ArtField::sample_table(table, 0.5, 0.5), 0.5));
    let inner = r.shrink(0.5);
    let core = inner.shrink(radius);
    let (nx, ny) = (20usize, 10usize);
    let mut m = Mesh::default();
    for j in 0..ny {
        let v = j as f32 / (ny - 1) as f32;
        for i in 0..nx {
            let u = i as f32 / (nx - 1) as f32;
            let mut q = pos2(inner.left() + inner.width() * u, inner.top() + inner.height() * v);
            // Into the rounded shape: corners onto their arc.
            let c = pos2(q.x.clamp(core.left(), core.right()), q.y.clamp(core.top(), core.bottom()));
            let d = q - c;
            if d.length() > radius {
                q = c + d.normalized() * radius;
            }
            m.colored_vertex(q, shade(ArtField::sample_table(table, u, v), v));
        }
    }
    grid_triangles(&mut m, nx, ny);
    p.add(Shape::mesh(m));
}

/// The artwork colour toned down for large areas: brightness `value`,
/// saturation at most `max_sat` (neon covers stay pleasant).
fn muted(c: Color32, value: f32, max_sat: f32) -> Color32 {
    let mut h = egui::ecolor::HsvaGamma::from(c);
    h.s = h.s.min(max_sat);
    h.v = value;
    h.a = 1.0;
    Color32::from(h)
}

/// Single-line text with extra letter spacing.
fn spaced(text: &str, font: FontId, color: Color32, spacing: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.append(text, 0.0, TextFormat { font_id: font, color, extra_letter_spacing: spacing, ..Default::default() });
    job
}
