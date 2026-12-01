//! The three floating lyrics layouts: bar, wide (landscape) and tall (portrait,
//! optionally inside a phone or a pocket player).

use egui::{Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use mochy_core::settings::{FloatingArtwork, FloatingDevice, FloatingTheme};

use super::draw::{self, Glyph};
use super::skin::Skin;
use super::{FloatAction, Rows, Snapshot};
use crate::widgets::icons::Icon;

/// What a layout draws from.
pub struct View<'a> {
    pub snap: &'a Snapshot,
    pub now: f64,
    pub rows: Rows<'a>,
    pub sk: Skin,
    pub hover_t: f32,
    /// Seconds the record has turned (vinyl).
    pub spin: f64,
}

impl View<'_> {
    fn scale(&self) -> f32 {
        self.snap.cfg.font_size / 24.0
    }

    fn song_t(&self) -> f64 {
        self.now + self.snap.offset_ms as f64 / 1000.0
    }

    fn meta(&self, s: &str) -> String {
        if self.sk.meta_caps { s.to_uppercase() } else { s.to_string() }
    }

    fn frac(&self) -> f32 {
        if self.snap.duration > 0.0 { (self.now / self.snap.duration) as f32 } else { 0.0 }
    }
}

/// The animated row index: new lines slide up into place.
fn slide(ui: &Ui, v: &View) -> f32 {
    let idx_f = v.rows.index.map_or(-1.0, |i| i as f32);
    let shown = ui.ctx().animate_value_with_time(ui.scope_id().with("fl_line"), idx_f, super::SLIDE_SECS);
    (idx_f - shown).clamp(0.0, 1.0)
}

/// Current line (karaoke) in `width` at `at`, or the fallback / an interlude.
fn current_line(ui: &Ui, p: &egui::Painter, v: &View, at: Pos2, width: f32, fs: f32, alpha: f32, center: bool) {
    let font = v.sk.line_font.id(ui.ctx(), fs);
    match v.rows.line {
        Some(line) if !line.text.trim().is_empty() || !line.words.is_empty() => {
            draw::sung_line(p, line, v.song_t(), v.rows.word_fill, at, width, font, alpha, &v.sk, center);
        }
        Some(_) => {
            let t = ui.input(|i| i.time) as f32;
            let lit = (t * 2.0) as usize % 3 + 1;
            let dots: String = (0..3).map(|k| if k < lit { "• " } else { "· " }).collect();
            let c = draw::scale_alpha(v.sk.text, alpha * 0.8);
            if center {
                draw::text_line_centered(p, &dots, at.x + width / 2.0, at.y, font, c, width, &v.sk);
            } else {
                draw::text_line(p, &dots, at, font, c, width, &v.sk);
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
        None => {
            let c = draw::scale_alpha(v.sk.text, alpha * 0.92);
            if center {
                draw::text_line_centered(p, &v.rows.fallback.0, at.x + width / 2.0, at.y, font, c, width, &v.sk);
            } else {
                draw::text_line(p, &v.rows.fallback.0, at, font, c, width, &v.sk);
            }
        }
    }
}

/// A stack of lyric rows in `area`: optional previous line, the sung line,
/// then `next` upcoming lines; vertically centred, clipped to `area`.
fn lyric_block(ui: &Ui, v: &View, area: Rect, fs: f32, next: usize, prev: bool, center: bool) {
    let fs2 = fs * 0.62;
    let gap = fs * 0.18;
    let row = |f: f32| f * 1.32;
    let upcoming: Vec<String> = {
        let mut u: Vec<String> = v.rows.upcoming.iter().take(next).map(|s| s.to_string()).collect();
        if v.rows.line.is_none() && u.is_empty() && !v.rows.fallback.1.is_empty() {
            u.push(v.rows.fallback.1.clone());
        }
        u
    };
    let mut h = row(fs);
    if prev {
        h += row(fs2) + gap;
    }
    h += upcoming.len() as f32 * (row(fs2) + gap);
    let mut y = (area.center().y - h / 2.0).max(area.top());
    let s = slide(ui, v);
    let p = ui.painter().with_clip_rect(area);
    let w = area.width();
    let dim = |a: f32| draw::scale_alpha(v.sk.dim, a);
    let meta_font = v.sk.line_font.id(ui.ctx(), fs2);
    let draw_small = |p: &egui::Painter, text: &str, y: f32, alpha: f32| {
        if center {
            draw::text_line_centered(p, text, area.center().x, y, meta_font.clone(), dim(alpha), w, &v.sk);
        } else {
            draw::text_line(p, text, pos2(area.left(), y), meta_font.clone(), dim(alpha), w, &v.sk);
        }
    };
    if prev {
        if let Some(t) = v.rows.prev {
            draw_small(&p, t, y + s * row(fs2) * 0.5, 0.55 * (1.0 - s * 0.5));
        }
        y += row(fs2) + gap;
    }
    current_line(ui, &p, v, pos2(area.left(), y + s * (row(fs) + gap) * 0.6), w, fs, 1.0 - s * 0.5, center);
    y += row(fs) + gap;
    for (k, t) in upcoming.iter().enumerate() {
        let a = if k == 0 { 1.0 } else { 0.6 };
        draw_small(&p, t, y + s * row(fs2) * 0.5, a * (1.0 - s * 0.6));
        y += row(fs2) + gap;
    }
}

/// "Title · Artist" (or the two on their own rows when `stacked`).
fn meta_line(ui: &Ui, v: &View, at: Pos2, width: f32, size: f32, center: bool) {
    let p = ui.painter();
    let font = v.sk.meta_font.id(ui.ctx(), size);
    let text = match (v.snap.title.is_empty(), v.snap.artist.is_empty()) {
        (true, _) => "Mochy Music".to_string(),
        (false, true) => v.snap.title.clone(),
        (false, false) => format!("{}  ·  {}", v.snap.title, v.snap.artist),
    };
    let text = v.meta(&text);
    if center {
        draw::text_line_centered(p, &text, at.x + width / 2.0, at.y, font, v.sk.meta, width, &v.sk);
    } else {
        draw::text_line(p, &text, at, font, v.sk.meta, width, &v.sk);
    }
}

/// Progress bar with the times at its ends, across `row` (a thin rect).
fn progress_row(ui: &Ui, v: &View, row: Rect, size: f32) {
    let p = ui.painter();
    let font = v.sk.meta_font.id(ui.ctx(), size);
    let tw = size * 3.0;
    let bar_h = if v.sk.hard_shadow.is_some() { 7.0 } else { 4.0 };
    let bar = Rect::from_center_size(pos2(row.center().x, row.center().y), vec2((row.width() - tw * 2.0 - 12.0).max(20.0), bar_h));
    draw::progress(p, bar, v.frac(), &v.sk);
    let y = row.center().y - size * 0.6;
    draw::text_line(p, &draw::clock(v.now), pos2(row.left(), y), font.clone(), v.sk.meta, tw, &v.sk);
    let total = draw::clock(v.snap.duration);
    let w = p.layout_no_wrap(total.clone(), font.clone(), v.sk.meta).size().x;
    draw::text_line(p, &total, pos2(row.right() - w, y), font, v.sk.meta, tw, &v.sk);
}

/// Editorial: the song title set vertically along `x`, from the top.
fn vertical_title(ui: &Ui, v: &View, x: f32, top: f32, size: f32) {
    let Some(color) = v.sk.rule else { return };
    let p = ui.painter();
    let text = v.meta(if v.snap.title.is_empty() { "Mochy Music" } else { &v.snap.title });
    let galley = p.layout_no_wrap(text, v.sk.meta_font.id(ui.ctx(), size), color);
    let mut shape = egui::epaint::TextShape::new(pos2(x + galley.size().y, top), galley, color);
    shape.angle = std::f32::consts::FRAC_PI_2;
    p.add(shape);
}

// ---------------------------------------------------------------------------
// Bar
// ---------------------------------------------------------------------------

pub fn bar(ui: &mut Ui, v: &View, card: Rect, actions: &mut Vec<FloatAction>) {
    let sk = &v.sk;
    let cfg = &v.snap.cfg;
    let radius = if sk.capsule_bar { (card.height() / 2.0).min(30.0) } else { sk.radius.min(card.height() / 2.0) };
    draw::card(ui.painter(), card, radius, sk, v.hover_t);

    let pad = 12.0;
    let mut left = card.left() + if sk.card { 22.0 } else { 14.0 };
    if let Some(rule) = sk.rule {
        ui.painter().line_segment([pos2(card.left() + 16.0, card.top() + 12.0), pos2(card.left() + 16.0, card.bottom() - 12.0)], Stroke::new(2.0, rule));
        left += 8.0;
    }
    if sk.card && cfg.show_cover {
        let side = (card.height() - pad * 2.0).min(64.0);
        let r = Rect::from_min_size(pos2(left - 8.0, card.center().y - side / 2.0), vec2(side, side));
        draw::cover(ui, r, v.snap.cover.as_ref(), sk);
        left = r.right() + 14.0;
    }
    let right = card.right() - if sk.card { 22.0 } else { 14.0 };
    let fs = cfg.font_size;
    let fs2 = fs * 0.66;
    let gap = 4.0;
    let row1 = fs * 1.3;
    let row2 = if cfg.two_lines { fs2 * 1.35 } else { 0.0 };
    let block = row1 + if cfg.two_lines { gap + row2 } else { 0.0 };
    let top = card.center().y - block / 2.0;
    let s = slide(ui, v);
    let clip = Rect::from_min_max(pos2(left, card.top() + 2.0), pos2(right, card.bottom() - 2.0));
    let p = ui.painter().with_clip_rect(clip);
    current_line(ui, &p, v, pos2(left, top + s * (row1 + gap) * 0.6), right - left, fs, 1.0 - s * 0.5, false);
    if cfg.two_lines {
        let second = v.rows.upcoming.first().map(|s| s.to_string()).unwrap_or_else(|| if v.rows.line.is_none() { v.rows.fallback.1.clone() } else { String::new() });
        let a = (1.0 - s * 0.7) * (1.0 - 0.75 * v.hover_t);
        let font = v.sk.line_font.id(ui.ctx(), fs2);
        let font = if matches!(sk.line_font, super::skin::Font::Bold) { super::skin::Font::Semibold.id(ui.ctx(), fs2) } else { font };
        draw::text_line(&p, &second, pos2(left, top + row1 + gap + s * row2 * 0.5), font, draw::scale_alpha(sk.dim, a * 1.4), right - left, sk);
    }
    if v.hover_t > 0.01 {
        bar_controls(ui, v, card, actions);
    }
}

/// Bar: a pill of round controls on the right while hovered.
fn bar_controls(ui: &mut Ui, v: &View, card: Rect, actions: &mut Vec<FloatAction>) {
    let t = v.hover_t;
    let items: [(FloatAction, Glyph); 7] = [
        (FloatAction::Smaller, Glyph::Text("A", 11.0)),
        (FloatAction::Bigger, Glyph::Text("A", 15.0)),
        (FloatAction::Prev, Glyph::Icon(Icon::Prev)),
        (FloatAction::Toggle, Glyph::Icon(if v.snap.playing { Icon::Pause } else { Icon::Play })),
        (FloatAction::Next, Glyph::Icon(Icon::Next)),
        (FloatAction::Lock, Glyph::Lock),
        (FloatAction::Close, Glyph::Icon(Icon::Close)),
    ];
    let size = 28.0;
    let step = size + 4.0;
    let pill_w = step * items.len() as f32 + 8.0;
    let pill = Rect::from_center_size(pos2(card.right() - 14.0 - pill_w / 2.0, card.center().y), vec2(pill_w, size + 8.0));
    let p = ui.painter();
    p.rect_filled(pill, 255, Color32::from_rgba_unmultiplied(44, 44, 46, (240.0 * t) as u8));
    p.rect_stroke(pill, 255, Stroke::new(1.0, Color32::from_white_alpha((16.0 * t) as u8)), egui::StrokeKind::Inside);
    let mut sk = Skin::of(FloatingTheme::Ios, 1.0, Color32::WHITE);
    sk.button_fill = Color32::TRANSPARENT;
    sk.button_hover = Color32::from_white_alpha(36);
    for (k, (action, glyph)) in items.into_iter().enumerate() {
        let c = pos2(pill.left() + 4.0 + step * k as f32 + step / 2.0, pill.center().y);
        let id = ui.scope_id().with(("fl_btn", k));
        if draw::button(ui, Rect::from_center_size(c, vec2(size, size)), id, &sk, glyph, t, false) {
            actions.push(action);
        }
    }
}

// ---------------------------------------------------------------------------
// Wide (landscape)
// ---------------------------------------------------------------------------

pub fn wide(ui: &mut Ui, v: &mut View, card: Rect, actions: &mut Vec<FloatAction>) {
    let art_kind = v.snap.cfg.artwork;
    let radius = v.sk.radius.min(card.height() / 2.0);
    draw::card(ui.painter(), card, radius, &v.sk, v.hover_t);
    if art_kind == FloatingArtwork::Backdrop && v.sk.card {
        draw::backdrop(ui, card.shrink(v.sk.border.width), radius, v.snap.cover.as_ref());
        if v.sk.border.width > 0.0 {
            ui.painter().rect_stroke(card, CornerRadius::same(radius as u8), v.sk.border, egui::StrokeKind::Inside);
        }
        v.sk = v.sk.clone().on_backdrop();
    }
    let k = v.scale();
    let pad = (card.height() * 0.09).clamp(14.0, 28.0);
    let inner = card.shrink(pad);
    let mut x0 = inner.left();
    if v.sk.card && matches!(art_kind, FloatingArtwork::Cover | FloatingArtwork::Vinyl) {
        let side = inner.height();
        let art = Rect::from_min_size(inner.left_top(), vec2(side, side));
        if art_kind == FloatingArtwork::Vinyl {
            draw::vinyl(ui, art, v.snap.cover.as_ref(), v.spin, &v.sk);
        } else {
            draw::cover(ui, art, v.snap.cover.as_ref(), &v.sk);
        }
        x0 = art.right() + pad;
    }
    if let Some(rule) = v.sk.rule {
        ui.painter().line_segment([pos2(x0, inner.top()), pos2(x0, inner.bottom())], Stroke::new(2.0, rule));
        x0 += 14.0;
    }
    let x1 = inner.right();
    let w = (x1 - x0).max(40.0);
    let base = (card.height() * 0.13).clamp(16.0, 54.0) * k;
    let meta = (base * 0.46).clamp(11.0, 18.0);

    let mut meta_x = x0;
    if v.sk.traffic_lights {
        draw::traffic_lights(ui, pos2(x0, inner.top() + 1.0), actions);
        meta_x += 70.0;
    }
    meta_line(ui, v, pos2(meta_x, inner.top()), x1 - meta_x, meta, false);

    let ctl = (card.height() * 0.16).clamp(30.0, 52.0);
    let ctl_y = inner.bottom() - ctl / 2.0;
    draw::transport(ui, pos2(x0 + w / 2.0, ctl_y), ctl, &v.sk, v.snap.playing, actions);
    let prog = Rect::from_min_max(pos2(x0, ctl_y - ctl / 2.0 - meta * 2.0), pos2(x1, ctl_y - ctl / 2.0 - 4.0));
    progress_row(ui, v, prog, meta * 0.9);

    let lyrics = Rect::from_min_max(pos2(x0, inner.top() + meta * 1.8), pos2(x1, prog.top() - 4.0));
    lyric_block(ui, v, lyrics, base, 1, false, false);

    draw::corner_controls(ui, card, &v.sk, v.hover_t, actions);
    draw::resize_grip(ui, card, v.sk.icon, v.hover_t);
}

// ---------------------------------------------------------------------------
// Tall (portrait)
// ---------------------------------------------------------------------------

pub fn tall(ui: &mut Ui, v: &mut View, outer: Rect, actions: &mut Vec<FloatAction>) {
    match v.snap.cfg.device {
        FloatingDevice::Pod => pod(ui, v, outer, actions),
        FloatingDevice::Phone => {
            let screen = phone_body(ui, outer);
            tall_screen(ui, v, screen, 34.0, 30.0, actions);
            draw::corner_controls(ui, screen, &v.sk, v.hover_t, actions);
            draw::resize_grip(ui, outer, Color32::WHITE, v.hover_t);
        }
        FloatingDevice::Plain => {
            let r = v.sk.radius;
            tall_screen(ui, v, outer, r, 0.0, actions);
            draw::corner_controls(ui, outer, &v.sk, v.hover_t, actions);
            draw::resize_grip(ui, outer, v.sk.icon, v.hover_t);
        }
    }
}

/// Phone body (bezel, island, side buttons); returns the screen rect.
fn phone_body(ui: &Ui, outer: Rect) -> Rect {
    let p = ui.painter();
    let body = outer.shrink2(vec2(3.0, 0.0));
    let shadow = egui::epaint::Shadow { offset: [0, 10], blur: 30, spread: 0, color: Color32::from_black_alpha(130) };
    p.add(shadow.as_shape(body, CornerRadius::same(48)));
    // side buttons
    let btn = Color32::from_rgb(0x2A, 0x2A, 0x2E);
    p.rect_filled(Rect::from_min_size(pos2(outer.left(), body.top() + body.height() * 0.18), vec2(4.0, 26.0)), 2, btn);
    p.rect_filled(Rect::from_min_size(pos2(outer.left(), body.top() + body.height() * 0.26), vec2(4.0, 44.0)), 2, btn);
    p.rect_filled(Rect::from_min_size(pos2(outer.right() - 4.0, body.top() + body.height() * 0.22), vec2(4.0, 64.0)), 2, btn);
    p.rect_filled(body, 48, Color32::from_rgb(0x0B, 0x0B, 0x0C));
    p.rect_stroke(body, 48, Stroke::new(1.5, Color32::from_rgb(0x3A, 0x3A, 0x3E)), egui::StrokeKind::Inside);
    let screen = body.shrink(10.0);
    p.rect_filled(screen, 38, Color32::BLACK);
    screen
}

/// Portrait content in `screen`: artwork, title, lyrics, progress, controls.
/// `top_inset` leaves room for a phone's island.
fn tall_screen(ui: &mut Ui, v: &mut View, screen: Rect, radius: f32, top_inset: f32, actions: &mut Vec<FloatAction>) {
    let art_kind = v.snap.cfg.artwork;
    draw::card(ui.painter(), screen, radius, &v.sk, v.hover_t);
    if art_kind == FloatingArtwork::Backdrop && v.sk.card {
        draw::backdrop(ui, screen.shrink(v.sk.border.width), radius, v.snap.cover.as_ref());
        v.sk = v.sk.clone().on_backdrop();
    }
    if top_inset > 0.0 {
        // the island
        let island = Rect::from_center_size(pos2(screen.center().x, screen.top() + 18.0), vec2(screen.width() * 0.32, 24.0));
        ui.painter().rect_filled(island, 255, Color32::BLACK);
    }
    let k = v.scale();
    let pad = (screen.width() * 0.07).clamp(14.0, 28.0);
    let inner = Rect::from_min_max(pos2(screen.left() + pad, screen.top() + pad + top_inset), pos2(screen.right() - pad, screen.bottom() - pad));
    let base = (screen.width() * 0.075).clamp(15.0, 40.0) * k;
    let meta = (base * 0.55).clamp(11.0, 17.0);
    let mut y = inner.top();
    if v.sk.traffic_lights && top_inset == 0.0 {
        draw::traffic_lights(ui, pos2(inner.left(), y), actions);
        y += 22.0;
    }
    if let Some(rule) = v.sk.rule {
        ui.painter().line_segment([pos2(inner.left(), y), pos2(inner.right(), y)], Stroke::new(2.0, rule));
        y += 10.0;
        vertical_title(ui, v, screen.right() - pad * 0.8, y + 6.0, meta * 0.9);
    }
    if v.sk.card && matches!(art_kind, FloatingArtwork::Cover | FloatingArtwork::Vinyl) {
        let side = inner.width().min(screen.height() * 0.42);
        let art = Rect::from_min_size(pos2(inner.center().x - side / 2.0, y), vec2(side, side));
        if art_kind == FloatingArtwork::Vinyl {
            draw::vinyl(ui, art, v.snap.cover.as_ref(), v.spin, &v.sk);
        } else {
            draw::cover(ui, art, v.snap.cover.as_ref(), &v.sk);
        }
        y = art.bottom() + pad * 0.8;
    }
    // title + artist
    let title_font = v.sk.line_font.id(ui.ctx(), base * 0.72);
    let title = if v.snap.title.is_empty() { "Mochy Music".to_string() } else { v.snap.title.clone() };
    draw::text_line_centered(ui.painter(), &title, inner.center().x, y, title_font, v.sk.text, inner.width(), &v.sk);
    y += base * 0.72 * 1.3;
    let artist = v.meta(&v.snap.artist);
    draw::text_line_centered(ui.painter(), &artist, inner.center().x, y, v.sk.meta_font.id(ui.ctx(), meta), v.sk.meta, inner.width(), &v.sk);
    y += meta * 1.6;

    let ctl = (screen.width() * 0.16).clamp(34.0, 60.0);
    let ctl_y = inner.bottom() - ctl / 2.0;
    draw::transport(ui, pos2(inner.center().x, ctl_y), ctl, &v.sk, v.snap.playing, actions);
    let prog = Rect::from_min_max(pos2(inner.left(), ctl_y - ctl / 2.0 - meta * 2.2), pos2(inner.right(), ctl_y - ctl / 2.0 - 6.0));
    progress_row(ui, v, prog, meta * 0.85);

    let lyrics = Rect::from_min_max(pos2(inner.left(), y), pos2(inner.right(), prog.top() - 6.0));
    if lyrics.height() > base {
        let next = if lyrics.height() > base * 4.0 { 2 } else { 1 };
        lyric_block(ui, v, lyrics, base, next, lyrics.height() > base * 3.2, true);
    }
}

/// A pocket music player: body, screen with the lyrics, and a click wheel
/// (top: show Mochy, sides: previous / next, bottom and centre: play/pause).
fn pod(ui: &mut Ui, v: &mut View, outer: Rect, actions: &mut Vec<FloatAction>) {
    let light = v.sk.light || matches!(v.snap.cfg.theme, FloatingTheme::Glass);
    let (body_top, body_bottom, wheel, center, label) = if light {
        (Color32::from_rgb(0xF4, 0xF4, 0xF6), Color32::from_rgb(0xCB, 0xCB, 0xD0), Color32::WHITE, Color32::from_rgb(0xDE, 0xDE, 0xE2), Color32::from_rgb(0x9A, 0x9A, 0xA0))
    } else {
        (Color32::from_rgb(0x2A, 0x2A, 0x2D), Color32::from_rgb(0x11, 0x11, 0x13), Color32::from_rgb(0x34, 0x34, 0x38), Color32::from_rgb(0x1E, 0x1E, 0x21), Color32::from_rgb(0x9A, 0x9A, 0xA0))
    };
    let p = ui.painter();
    let shadow = egui::epaint::Shadow { offset: [0, 10], blur: 28, spread: 0, color: Color32::from_black_alpha(120) };
    p.add(shadow.as_shape(outer, CornerRadius::same(30)));
    draw::gradient_rounded(p, outer, 30.0, |t| draw::lerp(body_top, body_bottom, t));
    p.rect_stroke(outer, 30, Stroke::new(1.0, Color32::from_black_alpha(70)), egui::StrokeKind::Inside);

    // screen
    let m = outer.width() * 0.08;
    let screen = Rect::from_min_size(outer.min + vec2(m, m), vec2(outer.width() - m * 2.0, outer.height() * 0.46));
    ui.painter().rect_filled(screen.expand(3.0), 10, Color32::from_black_alpha(160));
    let mut sk = v.sk.clone();
    sk.radius = 8.0;
    sk.soft_shadow = None;
    sk.hard_shadow = None;
    if !sk.card {
        sk = Skin::of(FloatingTheme::Ios, 1.0, Color32::WHITE);
    }
    draw::card(ui.painter(), screen, 8.0, &sk, 0.0);
    if v.snap.cfg.artwork == FloatingArtwork::Backdrop {
        draw::backdrop(ui, screen, 8.0, v.snap.cover.as_ref());
        sk = sk.on_backdrop();
    }
    v.sk = sk;
    let pad = (screen.width() * 0.06).clamp(8.0, 16.0);
    let inner = screen.shrink(pad);
    let base = (screen.width() * 0.085).clamp(14.0, 32.0) * v.scale();
    let meta = (base * 0.7).clamp(11.0, 16.0);
    // header: small art + title / artist
    let side = (inner.height() * 0.34).min(inner.width() * 0.3);
    let mut text_x = inner.left();
    if matches!(v.snap.cfg.artwork, FloatingArtwork::Cover | FloatingArtwork::Vinyl) {
        let art = Rect::from_min_size(inner.min, vec2(side, side));
        if v.snap.cfg.artwork == FloatingArtwork::Vinyl {
            draw::vinyl(ui, art, v.snap.cover.as_ref(), v.spin, &v.sk);
        } else {
            draw::cover(ui, art, v.snap.cover.as_ref(), &v.sk);
        }
        text_x = art.right() + pad * 0.8;
    }
    let title = if v.snap.title.is_empty() { "Mochy Music".to_string() } else { v.snap.title.clone() };
    let tw = inner.right() - text_x;
    draw::text_line(ui.painter(), &title, pos2(text_x, inner.top() + 2.0), v.sk.line_font.id(ui.ctx(), meta * 1.25), v.sk.text, tw, &v.sk);
    draw::text_line(ui.painter(), &v.meta(&v.snap.artist), pos2(text_x, inner.top() + meta * 1.85), v.sk.meta_font.id(ui.ctx(), meta), v.sk.meta, tw, &v.sk);
    let header_bottom = inner.top() + side.max(meta * 3.2) + pad * 0.6;
    let bar = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 4.0), pos2(inner.right(), inner.bottom()));
    draw::progress(ui.painter(), bar, v.frac(), &v.sk);
    let lyrics = Rect::from_min_max(pos2(inner.left(), header_bottom), pos2(inner.right(), bar.top() - 6.0));
    if lyrics.height() > base {
        lyric_block(ui, v, lyrics, base, 1, false, true);
    }

    // click wheel
    let area_top = screen.bottom() + m;
    let c = pos2(outer.center().x, area_top + (outer.bottom() - area_top) / 2.0);
    let r = (outer.width() * 0.38).min((outer.bottom() - area_top) * 0.44);
    let p = ui.painter();
    p.circle_filled(c, r, wheel);
    p.circle_stroke(c, r, Stroke::new(1.0, Color32::from_black_alpha(40)));
    p.circle_filled(c, r * 0.38, center);
    p.circle_stroke(c, r * 0.38, Stroke::new(1.0, Color32::from_black_alpha(40)));
    let font = crate::ui::theme::bold(ui.ctx(), (r * 0.16).clamp(9.0, 14.0));
    p.text(c - vec2(0.0, r * 0.7), egui::Align2::CENTER_CENTER, "MENU", font, label);
    let g = (r * 0.2).clamp(10.0, 18.0);
    crate::widgets::icons::paint(p, Rect::from_center_size(c + vec2(r * 0.7, 0.0), vec2(g, g)), Icon::Next, label);
    crate::widgets::icons::paint(p, Rect::from_center_size(c - vec2(r * 0.7, 0.0), vec2(g, g)), Icon::Prev, label);
    crate::widgets::icons::paint(p, Rect::from_center_size(c + vec2(0.0, r * 0.7), vec2(g, g)), if v.snap.playing { Icon::Pause } else { Icon::Play }, label);
    let resp = ui.interact(Rect::from_center_size(c, vec2(r * 2.0, r * 2.0)), ui.scope_id().with("fl_wheel"), Sense::click());
    if resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let d = pos - c;
        if d.length() <= r {
            actions.push(if d.length() < r * 0.38 {
                FloatAction::Toggle
            } else if d.y.abs() > d.x.abs() {
                if d.y < 0.0 { FloatAction::ShowApp } else { FloatAction::Toggle }
            } else if d.x > 0.0 {
                FloatAction::Next
            } else {
                FloatAction::Prev
            });
        }
    }
    draw::corner_controls(ui, outer, &v.sk, v.hover_t, actions);
    draw::resize_grip(ui, outer, label, v.hover_t);
}
