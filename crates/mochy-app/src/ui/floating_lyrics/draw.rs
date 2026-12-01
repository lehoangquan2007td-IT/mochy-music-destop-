//! Drawing pieces shared by the floating lyrics layouts.

use std::sync::Arc;

use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{Color32, CornerRadius, FontId, Id, Painter, Pos2, Rect, Sense, Stroke, TextureHandle, Ui, pos2, vec2};
use mochy_lyrics::LyricLine;

use super::FloatAction;
use super::skin::{Bg, Skin};
use crate::widgets::icons::{self, Icon};

// ---------------------------------------------------------------------------
// Card
// ---------------------------------------------------------------------------

/// Outline of a rounded rectangle (clockwise), for gradient fills.
pub fn rounded_points(rect: Rect, r: f32) -> Vec<Pos2> {
    let r = r.min(rect.width() / 2.0).min(rect.height() / 2.0).max(0.0);
    let corners = [
        (pos2(rect.right() - r, rect.top() + r), -90.0f32),
        (pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (pos2(rect.left() + r, rect.bottom() - r), 90.0),
        (pos2(rect.left() + r, rect.top() + r), 180.0),
    ];
    let segs = if r < 1.0 { 1 } else { 8 };
    let mut pts = Vec::with_capacity(4 * (segs + 1));
    for (c, start) in corners {
        for k in 0..=segs {
            let ang = (start + 90.0 * k as f32 / segs as f32).to_radians();
            pts.push(pos2(c.x + r * ang.cos(), c.y + r * ang.sin()));
        }
    }
    pts
}

/// Fill a rounded rect with a colour that varies top → bottom (`t` 0..1).
pub fn gradient_rounded(p: &Painter, rect: Rect, r: f32, color: impl Fn(f32) -> Color32) {
    let pts = rounded_points(rect, r);
    let mut mesh = Mesh::default();
    let h = rect.height().max(1.0);
    let c = rect.center();
    mesh.vertices.push(Vertex { pos: c, uv: WHITE_UV, color: color(0.5) });
    for q in &pts {
        mesh.vertices.push(Vertex { pos: *q, uv: WHITE_UV, color: color((q.y - rect.top()) / h) });
    }
    let n = pts.len() as u32;
    for k in 0..n {
        mesh.indices.extend_from_slice(&[0, 1 + k, 1 + (k + 1) % n]);
    }
    p.add(mesh);
}

/// The card behind a layout: shadows, background, gloss, highlight, border.
pub fn card(p: &Painter, rect: Rect, r: f32, sk: &Skin, hover_t: f32) {
    if !sk.card {
        if hover_t > 0.0 {
            p.rect_filled(rect, CornerRadius::same(r as u8), Color32::from_rgba_unmultiplied(20, 20, 22, (110.0 * hover_t) as u8));
        }
        return;
    }
    let cr = CornerRadius::same(r.min(255.0) as u8);
    if let Some(off) = sk.hard_shadow {
        p.rect_filled(rect.translate(off), cr, Color32::from_rgb(0x11, 0x11, 0x11));
    }
    if let Some((blur, alpha, dy)) = sk.soft_shadow {
        let shadow = egui::epaint::Shadow { offset: [0, dy], blur, spread: 0, color: Color32::from_black_alpha(alpha) };
        p.add(shadow.as_shape(rect, cr));
    }
    match sk.bg {
        Bg::None => {}
        Bg::Solid(c) => {
            p.rect_filled(rect, cr, c);
        }
        Bg::Vertical(top, bottom) => gradient_rounded(p, rect, r, |t| lerp(top, bottom, t)),
    }
    if sk.gloss {
        gradient_rounded(p, rect, r, |t| Color32::from_white_alpha((90.0 * (1.0 - t / 0.5).max(0.0)) as u8));
    }
    if let Some(c) = sk.top_highlight {
        let y = rect.top() + 1.0;
        p.line_segment([pos2(rect.left() + r * 0.8, y), pos2(rect.right() - r * 0.8, y)], Stroke::new(1.0, c));
    }
    if sk.border.width > 0.0 {
        p.rect_stroke(rect, cr, sk.border, egui::StrokeKind::Inside);
    }
}

pub fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(ch(a.r(), b.r()), ch(a.g(), b.g()), ch(a.b(), b.b()), ch(a.a(), b.a()))
}

// ---------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------

/// Shadow / glow behind a galley, following the text's own alpha.
fn halo(p: &Painter, galley: &Arc<egui::Galley>, at: Pos2, alpha: u8, sk: &Skin) {
    if let Some(g) = sk.glow {
        let c = Color32::from_rgba_unmultiplied(g.r(), g.g(), g.b(), (g.a() as f32 * alpha as f32 / 255.0) as u8);
        for off in [vec2(1.5, 0.0), vec2(-1.5, 0.0), vec2(0.0, 1.5), vec2(0.0, -1.5)] {
            p.galley_with_override_text_color(at + off, galley.clone(), c);
        }
    }
    if sk.text_shadow {
        let c = Color32::from_black_alpha((alpha as f32 * 0.45) as u8);
        for off in [vec2(0.0, 2.0), vec2(1.0, 1.0), vec2(-1.0, 1.0), vec2(0.0, 1.0)] {
            p.galley_with_override_text_color(at + off, galley.clone(), c);
        }
    }
}

/// One line of text inside `width`, shrunk a little if needed (then clipped).
pub fn text_line(p: &Painter, text: &str, at: Pos2, font: FontId, color: Color32, width: f32, sk: &Skin) {
    if text.is_empty() {
        return;
    }
    let galley = p.layout_no_wrap(text.to_owned(), font.clone(), color);
    let scale = if galley.size().x > width { (width / galley.size().x).max(0.72) } else { 1.0 };
    let galley = if scale < 1.0 { p.layout_no_wrap(text.to_owned(), FontId::new(font.size * scale, font.family), color) } else { galley };
    let at = pos2(at.x, at.y + (font.size - font.size * scale) * 0.5);
    // never spill out of `width` (long titles on small screens)
    let clip = Rect::from_min_max(pos2(at.x - 4.0, f32::NEG_INFINITY), pos2(at.x + width + 1.0, f32::INFINITY)).intersect(p.clip_rect());
    let p = p.with_clip_rect(clip);
    halo(&p, &galley, at, color.a(), sk);
    p.galley(at, galley, color);
}

/// Same, centred on `cx`.
pub fn text_line_centered(p: &Painter, text: &str, cx: f32, y: f32, font: FontId, color: Color32, width: f32, sk: &Skin) {
    let w = p.layout_no_wrap(text.to_owned(), font.clone(), color).size().x.min(width);
    text_line(p, text, pos2(cx - w / 2.0, y), font, color, width, sk);
}

/// The sung line: word-synced lines fill word by word (dim → bright); others
/// light up whole, fading in over a quarter second. A line wider than the
/// space scrolls so the sung part stays in view. `center` centres short lines.
#[allow(clippy::too_many_arguments)]
pub fn sung_line(p: &Painter, line: &LyricLine, t: f64, word_fill: bool, at: Pos2, width: f32, font: FontId, alpha: f32, sk: &Skin, center: bool) {
    let tokens = word_tokens(line, t, word_fill);
    let fs = font.size;
    let mut font = font;
    let measure = |s: &str, f: &FontId| p.layout_no_wrap(s.to_owned(), f.clone(), Color32::WHITE).size().x;
    // A trailing space isn't measured by the layout, so word gaps are added explicitly.
    let space_w = |f: &FontId| (measure("a a", f) - measure("aa", f)).max(f.size * 0.25);
    let widths = |f: &FontId| -> Vec<(f32, f32)> {
        let sp = space_w(f);
        tokens.iter().map(|tk| (measure(&tk.text, f), if tk.space_after { sp } else { 0.0 })).collect()
    };
    let mut ws = widths(&font);
    let mut total: f32 = ws.iter().map(|(w, s)| w + s).sum();
    if total > width {
        let s = (width / total).max(0.8);
        font = FontId::new(fs * s, font.family.clone());
        ws = widths(&font);
        total = ws.iter().map(|(w, s)| w + s).sum();
    }
    let sung_x: f32 = tokens.iter().zip(&ws).map(|(tk, (w, s))| if tk.fill >= 1.0 { w + s } else { tk.fill * w }).sum();
    let scroll = if total > width { (sung_x - width * 0.65).clamp(0.0, total - width) } else { 0.0 };
    let y = at.y + (fs - font.size) * 0.5;
    let x0 = if center && total < width { at.x + (width - total) / 2.0 } else { at.x - scroll };

    let age = (t - line.time).max(0.0) as f32;
    let fade_in = if word_fill { 1.0 } else { (age / 0.25).clamp(0.0, 1.0) };
    let bright = scale_alpha(sk.text, alpha * (0.45 + 0.55 * fade_in));
    let dim = scale_alpha(sk.dim, alpha);
    let mut x = x0;
    for (tk, (w, sp)) in tokens.iter().zip(&ws) {
        let galley = p.layout_no_wrap(tk.text.clone(), font.clone(), Color32::WHITE);
        let pos = pos2(x, y);
        halo(p, &galley, pos, if tk.fill > 0.0 { bright.a() } else { dim.a() }, sk);
        if tk.fill >= 1.0 {
            p.galley_with_override_text_color(pos, galley, bright);
        } else if tk.fill <= 0.0 {
            p.galley_with_override_text_color(pos, galley, dim);
        } else {
            p.galley_with_override_text_color(pos, galley.clone(), dim);
            let cut = Rect::from_min_max(pos2(x - 2.0, y - fs), pos2(x + w * tk.fill, y + fs * 2.0)).intersect(p.clip_rect());
            p.with_clip_rect(cut).galley_with_override_text_color(pos, galley, bright);
        }
        x += w + sp;
    }
}

/// One word of a sung line and how much of it has been sung.
#[derive(Debug, Clone, PartialEq)]
pub struct WordToken {
    pub text: String,
    /// 0 = not yet, 1 = sung.
    pub fill: f32,
    /// A space follows this word.
    pub space_after: bool,
}

/// The words of `line` with their fill at song time `t`. Word texts often
/// carry no spaces of their own, so the gaps come from the line's full text
/// (like the main lyrics view); CJK lines without spaces stay joined.
pub fn word_tokens(line: &LyricLine, t: f64, word_fill: bool) -> Vec<WordToken> {
    if !word_fill || line.words.is_empty() {
        return vec![WordToken { text: line.text.trim().to_string(), fill: 1.0, space_after: false }];
    }
    let text = line.text.as_str();
    let mut cursor = 0usize;
    let mut out: Vec<WordToken> = Vec::new();
    for (k, w) in line.words.iter().enumerate() {
        let trimmed = w.text.trim();
        if trimmed.is_empty() {
            if let Some(last) = out.last_mut() {
                last.space_after = true;
            }
            continue;
        }
        let mut space = w.text.ends_with(char::is_whitespace) || line.words.get(k + 1).is_some_and(|n| n.text.starts_with(char::is_whitespace));
        if let Some(found) = text.get(cursor..).and_then(|s| s.find(trimmed)) {
            cursor += found + trimmed.len();
            space |= text[cursor..].starts_with(char::is_whitespace);
        }
        let dur = (w.end - w.start).max(0.05);
        out.push(WordToken { text: trimmed.to_string(), fill: ((t - w.start) / dur).clamp(0.0, 1.0) as f32, space_after: space });
    }
    if let Some(last) = out.last_mut() {
        last.space_after = false;
    }
    out
}

pub fn scale_alpha(c: Color32, k: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (c.a() as f32 * k.clamp(0.0, 1.0)) as u8)
}

/// "1:05".
pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

// ---------------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub enum Glyph {
    Icon(Icon),
    Text(&'static str, f32),
    Lock,
}

/// A themed round (or square) button; returns true when clicked.
pub fn button(ui: &mut Ui, rect: Rect, id: Id, sk: &Skin, glyph: Glyph, t: f32, primary: bool) -> bool {
    let resp = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let ht = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.12);
    let p = ui.painter();
    let (fill, icon) = match (primary, sk.play) {
        (true, Some((f, i))) => (f, i),
        _ => (lerp(sk.button_fill, sk.button_hover, ht), sk.icon),
    };
    let fill = scale_alpha(fill, t);
    let r = if sk.button_square { CornerRadius::same((rect.width() * 0.22) as u8) } else { CornerRadius::same(255) };
    if let Some(stroke) = sk.button_border {
        // neo brutalism: a hard offset shadow under the button
        if sk.hard_shadow.is_some() {
            p.rect_filled(rect.translate(vec2(2.5, 2.5)), r, scale_alpha(stroke.color, t));
        }
    }
    if fill.a() > 0 {
        p.rect_filled(rect, r, fill);
    }
    if primary && sk.play.is_some() && ht > 0.0 {
        p.rect_filled(rect, r, Color32::from_white_alpha((40.0 * ht * t) as u8));
    }
    if let Some(stroke) = sk.button_border {
        p.rect_stroke(rect, r, Stroke::new(stroke.width, scale_alpha(stroke.color, t)), egui::StrokeKind::Inside);
    }
    let color = scale_alpha(icon, t);
    let g = rect.width() * 0.5;
    match glyph {
        Glyph::Icon(i) => icons::paint(p, Rect::from_center_size(rect.center(), vec2(g, g)), i, color),
        Glyph::Text(s, size) => {
            p.text(rect.center(), egui::Align2::CENTER_CENTER, s, crate::ui::theme::bold(ui.ctx(), size), color);
        }
        Glyph::Lock => lock_glyph(p, rect.center(), color),
    }
    resp.clicked()
}

/// ⏮ ⏯ ⏭ centred at `c` (the play button `size`, the others smaller).
pub fn transport(ui: &mut Ui, c: Pos2, size: f32, sk: &Skin, playing: bool, actions: &mut Vec<FloatAction>) {
    let small = size * 0.78;
    let gap = size * 0.35;
    let items = [
        (FloatAction::Prev, Icon::Prev, small, false, -(size / 2.0 + gap + small / 2.0)),
        (FloatAction::Toggle, if playing { Icon::Pause } else { Icon::Play }, size, true, 0.0),
        (FloatAction::Next, Icon::Next, small, false, size / 2.0 + gap + small / 2.0),
    ];
    for (k, (action, icon, s, primary, dx)) in items.into_iter().enumerate() {
        let r = Rect::from_center_size(pos2(c.x + dx, c.y), vec2(s, s));
        let id = ui.scope_id().with(("fl_tr", k));
        if button(ui, r, id, sk, Glyph::Icon(icon), 1.0, primary) {
            actions.push(action);
        }
    }
}

/// Text size / lock / close, top-right of a large layout (fades in on hover).
pub fn corner_controls(ui: &mut Ui, card: Rect, sk: &Skin, t: f32, actions: &mut Vec<FloatAction>) {
    if t <= 0.01 {
        return;
    }
    let size = 26.0;
    let items: [(FloatAction, Glyph); 4] = [
        (FloatAction::Smaller, Glyph::Text("A", 10.0)),
        (FloatAction::Bigger, Glyph::Text("A", 14.0)),
        (FloatAction::Lock, Glyph::Lock),
        (FloatAction::Close, Glyph::Icon(Icon::Close)),
    ];
    let step = size + 6.0;
    let right = card.right() - 12.0;
    let top = card.top() + 12.0;
    // a plate so the buttons read over artwork and light themes alike
    let plate = Rect::from_min_max(pos2(right - step * items.len() as f32 - 4.0, top - 4.0), pos2(right + 4.0, top + size + 4.0));
    ui.painter().rect_filled(plate, 255, Color32::from_black_alpha((110.0 * t) as u8));
    let mut light = sk.clone();
    light.icon = Color32::WHITE;
    light.button_fill = Color32::TRANSPARENT;
    light.button_hover = Color32::from_white_alpha(40);
    light.button_border = None;
    light.hard_shadow = None;
    for (k, (action, glyph)) in items.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(right - step * (items.len() - k) as f32 + 3.0, top), vec2(size, size));
        let id = ui.scope_id().with(("fl_corner", k));
        if button(ui, r, id, &light, glyph, t, false) {
            actions.push(action);
        }
    }
}

/// A small padlock: rounded body and a shackle.
pub fn lock_glyph(p: &Painter, c: Pos2, color: Color32) {
    let body = Rect::from_center_size(c + vec2(0.0, 2.5), vec2(11.0, 8.0));
    p.rect_filled(body, 2, color);
    let r = 3.6;
    let top = pos2(c.x, body.top());
    let pts: Vec<Pos2> = (0..=12)
        .map(|i| {
            let a = std::f32::consts::PI * (i as f32 / 12.0);
            pos2(top.x - r * a.cos(), top.y - r * a.sin() + 0.5)
        })
        .collect();
    p.add(egui::Shape::line(pts, Stroke::new(1.6, color)));
}

/// macOS window buttons: red closes, yellow locks, green makes the text bigger.
pub fn traffic_lights(ui: &mut Ui, at: Pos2, actions: &mut Vec<FloatAction>) {
    let colors = [(0xFF5F57u32, FloatAction::Close), (0xFEBC2E, FloatAction::Lock), (0x28C840, FloatAction::Bigger)];
    let any_hover = ui.rect_contains_pointer(Rect::from_min_size(at, vec2(60.0, 14.0)));
    for (k, (hex, action)) in colors.into_iter().enumerate() {
        let c = pos2(at.x + 6.0 + k as f32 * 20.0, at.y + 6.0);
        let r = Rect::from_center_size(c, vec2(14.0, 14.0));
        let resp = ui.interact(r, ui.scope_id().with(("fl_tl", k)), Sense::click());
        let p = ui.painter();
        let col = Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8);
        p.circle_filled(c, 6.0, col);
        p.circle_stroke(c, 6.0, Stroke::new(0.6, Color32::from_black_alpha(60)));
        if any_hover {
            let g = Color32::from_black_alpha(140);
            match k {
                0 => {
                    p.line_segment([c + vec2(-2.5, -2.5), c + vec2(2.5, 2.5)], Stroke::new(1.2, g));
                    p.line_segment([c + vec2(-2.5, 2.5), c + vec2(2.5, -2.5)], Stroke::new(1.2, g));
                }
                1 => {
                    p.line_segment([c + vec2(-3.0, 0.0), c + vec2(3.0, 0.0)], Stroke::new(1.2, g));
                }
                _ => {
                    p.line_segment([c + vec2(-3.0, 0.0), c + vec2(3.0, 0.0)], Stroke::new(1.2, g));
                    p.line_segment([c + vec2(0.0, -3.0), c + vec2(0.0, 3.0)], Stroke::new(1.2, g));
                }
            }
        }
        if resp.clicked() {
            actions.push(action);
        }
    }
}

/// Bottom-right corner grip; dragging it resizes the window.
pub fn resize_grip(ui: &mut Ui, card: Rect, color: Color32, t: f32) {
    if t <= 0.01 {
        return;
    }
    let r = Rect::from_min_max(card.max - vec2(22.0, 22.0), card.max);
    let resp = ui.interact(r, ui.scope_id().with("fl_resize"), Sense::drag()).on_hover_cursor(egui::CursorIcon::ResizeNwSe);
    if resp.drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::BeginResize(egui::ResizeDirection::SouthEast));
    }
    let p = ui.painter();
    let c = scale_alpha(color, t * 0.8);
    for k in 0..3 {
        let o = 5.0 + k as f32 * 4.0;
        p.line_segment([pos2(card.right() - 6.0, card.bottom() - o), pos2(card.right() - o, card.bottom() - 6.0)], Stroke::new(1.4, c));
    }
}

/// Thin progress bar.
pub fn progress(p: &Painter, rect: Rect, frac: f32, sk: &Skin) {
    let frac = frac.clamp(0.0, 1.0);
    let r = if sk.button_square { CornerRadius::same(1) } else { CornerRadius::same(255) };
    p.rect_filled(rect, r, sk.track);
    if frac > 0.0 {
        let mut f = rect;
        f.set_width((rect.width() * frac).max(rect.height()));
        p.rect_filled(f, r, sk.progress);
    }
    if let Some(stroke) = sk.button_border.filter(|_| sk.hard_shadow.is_some()) {
        p.rect_stroke(rect, r, Stroke::new(1.5, stroke.color), egui::StrokeKind::Outside);
    }
}

// ---------------------------------------------------------------------------
// Artwork
// ---------------------------------------------------------------------------

/// The cover in `rect` (placeholder note when there is none).
pub fn cover(ui: &Ui, rect: Rect, tex: Option<&TextureHandle>, sk: &Skin) {
    let cr = CornerRadius::same((rect.width() * sk.art_radius).min(255.0) as u8);
    let p = ui.painter();
    if let Some(off) = sk.hard_shadow {
        p.rect_filled(rect.translate(off * 0.6), cr, Color32::from_rgb(0x11, 0x11, 0x11));
    } else if sk.card {
        let shadow = egui::epaint::Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(90) };
        p.add(shadow.as_shape(rect, cr));
    }
    match tex {
        Some(t) => {
            egui::Image::new((t.id(), rect.size())).corner_radius(cr).paint_at(ui, rect);
        }
        None => {
            p.rect_filled(rect, cr, Color32::from_rgb(0x2C, 0x2C, 0x2E));
            icons::paint(p, rect.shrink(rect.width() * 0.3), Icon::Note, Color32::from_white_alpha(150));
        }
    }
    if let Some(stroke) = sk.art_border {
        p.rect_stroke(rect, cr, stroke, egui::StrokeKind::Inside);
    }
}

/// A vinyl record in `rect` (square): grooves, a sheen, the cover as a
/// spinning label (33⅓ rpm while playing) and a tonearm.
pub fn vinyl(ui: &Ui, rect: Rect, tex: Option<&TextureHandle>, spin_secs: f64, sk: &Skin) {
    let p = ui.painter();
    let c = rect.center();
    let r = rect.width().min(rect.height()) / 2.0 * 0.92;
    if let Some(off) = sk.hard_shadow {
        p.circle_filled(c + off * 0.6, r, Color32::from_rgb(0x11, 0x11, 0x11));
    } else {
        let shadow = egui::epaint::Shadow { offset: [0, 5], blur: 18, spread: 0, color: Color32::from_black_alpha(110) };
        p.add(shadow.as_shape(Rect::from_center_size(c, vec2(r * 2.0, r * 2.0)), CornerRadius::same(255)));
    }
    p.circle_filled(c, r, Color32::from_rgb(0x0E, 0x0E, 0x10));
    for k in 0..14 {
        let rr = r * (0.42 + 0.56 * k as f32 / 14.0);
        p.circle_stroke(c, rr, Stroke::new(0.8, Color32::from_white_alpha(if k % 3 == 0 { 16 } else { 8 })));
    }
    // sheen: two faint wedges of light
    let angle = (spin_secs * 33.333 / 60.0 * std::f64::consts::TAU) as f32;
    for base in [0.6f32, 0.6 + std::f32::consts::PI] {
        let mut mesh = Mesh::default();
        mesh.vertices.push(Vertex { pos: c, uv: WHITE_UV, color: Color32::from_white_alpha(0) });
        let steps = 10;
        for s in 0..=steps {
            let a = base - 0.35 + 0.7 * s as f32 / steps as f32;
            let alpha = (22.0 * (1.0 - ((s as f32 / steps as f32) - 0.5).abs() * 2.0)) as u8;
            mesh.vertices.push(Vertex { pos: c + vec2(a.cos(), a.sin()) * r * 0.98, uv: WHITE_UV, color: Color32::from_white_alpha(alpha) });
        }
        for s in 0..steps as u32 {
            mesh.indices.extend_from_slice(&[0, 1 + s, 2 + s]);
        }
        p.add(mesh);
    }
    // label: the cover on a rotating textured disc
    let lr = r * 0.38;
    match tex {
        Some(t) => {
            let mut mesh = Mesh::with_texture(t.id());
            mesh.vertices.push(Vertex { pos: c, uv: pos2(0.5, 0.5), color: Color32::WHITE });
            let n = 48;
            for k in 0..=n {
                let a = std::f32::consts::TAU * k as f32 / n as f32;
                let ua = a - angle;
                mesh.vertices.push(Vertex {
                    pos: c + vec2(a.cos(), a.sin()) * lr,
                    uv: pos2(0.5 + 0.5 * ua.cos(), 0.5 + 0.5 * ua.sin()),
                    color: Color32::WHITE,
                });
            }
            for k in 0..n as u32 {
                mesh.indices.extend_from_slice(&[0, 1 + k, 2 + k]);
            }
            p.add(mesh);
        }
        None => {
            p.circle_filled(c, lr, Color32::from_rgb(0xC8, 0x3A, 0x3A));
        }
    }
    p.circle_stroke(c, lr, Stroke::new(1.0, Color32::from_black_alpha(90)));
    p.circle_filled(c, r * 0.035, Color32::from_rgb(0x0E, 0x0E, 0x10));
    // tonearm from the top right
    let pivot = pos2(rect.right() - r * 0.08, rect.top() + r * 0.12);
    let head = c + vec2(r * 0.42, -r * 0.55);
    p.circle_filled(pivot, r * 0.09, Color32::from_rgb(0xB8, 0xB8, 0xBE));
    p.line_segment([pivot, head], Stroke::new((r * 0.035).max(2.0), Color32::from_rgb(0xD0, 0xD0, 0xD6)));
    let hd = (head - pivot).normalized();
    let hr = Rect::from_center_size(head + hd * r * 0.06, vec2(r * 0.1, r * 0.14));
    p.rect_filled(hr, 2, Color32::from_rgb(0x9A, 0x9A, 0xA0));
}

/// The cover filling `rect` (cropped to its aspect), darkened for text.
pub fn backdrop(ui: &Ui, rect: Rect, r: f32, tex: Option<&TextureHandle>) {
    let cr = CornerRadius::same(r.min(255.0) as u8);
    let p = ui.painter();
    if let Some(t) = tex {
        let aspect = rect.width() / rect.height().max(1.0);
        let uv = if aspect >= 1.0 {
            let f = 1.0 / aspect;
            Rect::from_min_max(pos2(0.0, 0.5 - f / 2.0), pos2(1.0, 0.5 + f / 2.0))
        } else {
            Rect::from_min_max(pos2(0.5 - aspect / 2.0, 0.0), pos2(0.5 + aspect / 2.0, 1.0))
        };
        egui::Image::new((t.id(), rect.size())).uv(uv).corner_radius(cr).paint_at(ui, rect);
        gradient_rounded(p, rect, r, |t| Color32::from_black_alpha((110.0 + 90.0 * t) as u8));
    } else {
        p.rect_filled(rect, cr, Color32::from_rgb(0x1C, 0x1C, 0x1E));
    }
}
