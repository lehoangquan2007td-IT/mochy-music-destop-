//! The profile ID card (Android `ProfileIdCard.kt` + `IdCardBack.kt`): the
//! dark front with the picture, name, card number and the sliding side
//! strip, and the back with a real Code 128 barcode under a silver
//! scratch-off strip, the scanner sweep and its VERIFIED / INVALID stamp.

use egui::epaint::{RectShape, TextShape};
use egui::{Align2, Color32, ColorImage, CornerRadius, Painter, Pos2, Rect, Stroke, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2};

use super::kit::{self, Glyph};
use crate::ui::i18n::tr;

/// Width : height of the card (the mock's 332 × 176).
pub const ASPECT: f32 = 1.89;

const FACE: Color32 = Color32::from_rgb(0x2F, 0x2F, 0x2F);
const BACK: Color32 = Color32::from_rgb(0x30, 0x30, 0x30);
const MUTED_TEXT: Color32 = Color32::from_rgb(0xB5, 0xB5, 0xB5);
const SCAN_GREEN: Color32 = Color32::from_rgb(0x52, 0xFF, 0x7A);
const SCAN_RED: Color32 = Color32::from_rgb(0xFF, 0x4D, 0x4D);

/// The name the card shows (shared with the profile page).
pub fn card_name(name: &str) -> String {
    let n = name.trim();
    if n.is_empty() { "{username}".to_string() } else { n.to_string() }
}

/// What the front shows.
pub struct Look<'a> {
    pub name: &'a str,
    pub number: &'a str,
    pub joined: &'a str,
    pub photo: Option<&'a TextureHandle>,
}

/// Where the front's picture, name and number were painted, for the morph
/// into the profile page (screen space, before any tilt).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Parts {
    pub photo: Rect,
    /// Left end of the name's baseline and its font size.
    pub name: (Pos2, f32),
    pub number: (Pos2, f32),
    /// The name with its pencil: clicking it edits the name.
    pub name_rect: Rect,
}

impl Default for Parts {
    fn default() -> Self {
        Parts { photo: Rect::NOTHING, name: (Pos2::ZERO, 0.0), number: (Pos2::ZERO, 0.0), name_rect: Rect::NOTHING }
    }
}

/// One pass of the side strip's text takes this long.
const MARQUEE_SECS: f64 = 5.2;

/// The front. `parts_alpha` hides the picture / name / number while their
/// flying copies are out; `lit` 0..1 lights the card while pressed.
pub fn paint_front(ui: &Ui, rect: Rect, look: &Look, parts_alpha: f32, seconds: f64, lit: f32, edit_hint: bool) -> Parts {
    let painter = ui.painter();
    let ctx = ui.ctx();
    let u = rect.width() / 332.0;
    let radius = 22.0 * u;
    painter.rect_filled(rect, CornerRadius::same(radius.min(255.0) as u8), FACE);
    let strip_w = 40.0 * u;
    let body = Rect::from_min_max(rect.min, pos2(rect.right() - strip_w, rect.bottom()));
    let strip = Rect::from_min_max(pos2(body.right(), rect.top()), rect.max);
    let cr = (radius.min(255.0)) as u8;
    painter.rect_filled(strip, CornerRadius { nw: 0, sw: 0, ne: cr, se: cr }, Color32::from_rgb(0x1B, 0x1B, 0x1B));
    let strip_text = format!("{}`s CARD", look.name);
    marquee(painter, ctx, strip, &strip_text, Color32::from_rgb(0x8A, 0x8A, 0x8A), 17.0 * u, seconds);

    let a = parts_alpha.clamp(0.0, 1.0);
    let inner = Rect::from_min_max(body.min + vec2(22.0 * u, 20.0 * u), body.max - vec2(12.0 * u, 18.0 * u));
    // card number, top left
    let number_font = kit::mono(11.0 * u);
    let number_text = format!("PROFILE USR#{}", look.number);
    let ng = painter.layout_no_wrap(number_text, number_font.clone(), MUTED_TEXT);
    let number_base = inner.top() + kit::first_baseline(&ng);
    painter.galley_with_override_text_color(inner.min, ng.clone(), MUTED_TEXT.gamma_multiply(a));
    if edit_hint {
        let s = 10.0 * u;
        let r = Rect::from_min_size(pos2(inner.left() + ng.size().x + s / 3.0, inner.top() + (ng.size().y - s) / 2.0), Vec2::splat(s));
        kit::glyph(painter, r, Glyph::Pencil, MUTED_TEXT.gamma_multiply(a));
    }
    // picture + who it is, centred in what's left
    let photo_d = 96.0 * u;
    let free_top = inner.top() + ng.size().y;
    let row_top = free_top + ((inner.bottom() - free_top) - photo_d) / 2.0;
    let photo = Rect::from_min_size(pos2(inner.left(), row_top), Vec2::splat(photo_d));
    kit::photo(painter, photo, look.photo, kit::PHOTO_GREY, None, a);
    let col_left = photo.right() + 18.0 * u;
    let col_w = (inner.right() - col_left).max(10.0);
    let of = painter.layout_no_wrap("ID CARD OF".to_owned(), kit::mono(10.0 * u), MUTED_TEXT);
    let name_font = crate::ui::theme::bold(ctx, 21.0 * u);
    let pencil = 12.0 * u;
    let name_g = kit::trunc(painter, look.name, name_font.clone(), Color32::WHITE, col_w - if edit_hint { pencil * 1.4 } else { 0.0 });
    let joined_g = kit::trunc(painter, look.joined, crate::ui::theme::semibold(ctx, 10.5 * u), Color32::WHITE, col_w);
    let col_h = of.size().y + name_g.size().y + joined_g.size().y;
    let mut y = photo.center().y - col_h / 2.0;
    painter.galley_with_override_text_color(pos2(col_left, y), of.clone(), MUTED_TEXT);
    y += of.size().y;
    let name_base = y + kit::first_baseline(&name_g);
    let name_rect = Rect::from_min_size(pos2(col_left, y), vec2(name_g.size().x + if edit_hint { pencil * 1.4 } else { 0.0 }, name_g.size().y));
    painter.galley_with_override_text_color(pos2(col_left, y), name_g.clone(), Color32::WHITE.gamma_multiply(a));
    if edit_hint && !name_g.elided {
        let r = Rect::from_min_size(pos2(col_left + name_g.size().x + pencil / 3.0, y + (name_g.size().y - pencil) / 2.0), Vec2::splat(pencil));
        kit::glyph(painter, r, Glyph::Pencil, Color32::from_white_alpha(178).gamma_multiply(a));
    }
    y += name_g.size().y;
    painter.galley_with_override_text_color(pos2(col_left, y), joined_g, Color32::from_white_alpha(217));
    if lit > 0.0 {
        painter.rect_filled(rect, CornerRadius::same(radius.min(255.0) as u8), Color32::from_white_alpha((36.0 * lit) as u8));
    }
    Parts { photo, name: (pos2(col_left, name_base), name_font.size), number: (pos2(inner.left(), number_base), number_font.size), name_rect }
}

/// Vertical text turned a quarter and sliding downward forever.
fn marquee(painter: &Painter, ctx: &egui::Context, strip: Rect, text: &str, color: Color32, size: f32, seconds: f64) {
    let font = crate::ui::theme::bold(ctx, size);
    let g = kit::spaced(painter, &format!("{text}   ·   "), font, color, 0.03);
    let step = g.size().x.max(1.0);
    let progress = ((seconds / MARQUEE_SECS) % 1.0) as f32;
    let clip = painter.with_clip_rect(painter.clip_rect().intersect(strip.shrink2(vec2(0.0, 4.0))));
    let x = strip.center().x + g.size().y / 2.0;
    let mut y = strip.top() - step + progress * step;
    while y < strip.bottom() {
        clip.add(TextShape::new(pos2(x, y), g.clone(), color).with_angle(std::f32::consts::FRAC_PI_2));
        y += step;
    }
}

// ---------------------------------------------------------------------------
// Back
// ---------------------------------------------------------------------------

/// How the scanner's sweep ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Valid,
    Invalid,
}

/// What the barcode says: the recap's month, short so the bars stay wide.
pub fn barcode_payload(month: Option<(i32, u32)>) -> String {
    match month {
        Some((y, m)) => format!("MFY{y:04}-{m:02}"),
        None => "MFY-NOTYET".to_string(),
    }
}

/// The line under the bars, spaced out like the mock's.
pub fn barcode_caption(payload: &str, card_number: &str) -> String {
    let spaced: Vec<String> = payload.chars().map(|c| c.to_string()).collect();
    let tail: Vec<char> = card_number.chars().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect();
    let groups: Vec<String> = tail.chunks(4).map(|c| c.iter().collect()).collect();
    format!("{}  {}", spaced.join(" "), groups.join(" "))
}

/// Where the silver strip sits on the back's body (over the bars and caption).
pub fn strip_rect(body: Rect) -> Rect {
    let u = body.width() / 292.0;
    Rect::from_min_max(body.min + vec2(18.0 * u, 36.0 * u), pos2(body.right() - 18.0 * u, (body.bottom() - 14.0 * u).min(body.top() + 142.0 * u)))
}

/// The back's body (the card without its side strip).
pub fn back_body(rect: Rect) -> Rect {
    let u = rect.width() / 332.0;
    Rect::from_min_max(rect.min, pos2(rect.right() - 40.0 * u, rect.bottom()))
}

/// The back, upright. `scan` 0..1 runs the scanner; `coating_alpha` and
/// `coating_scale` show the scratch strip (painted by [`Scratch::paint`]).
#[allow(clippy::too_many_arguments)]
pub fn paint_back(ui: &Ui, rect: Rect, name: &str, modules: &[bool], caption: &str, scan: f32, verdict: Option<Verdict>, seconds: f64) {
    let painter = ui.painter();
    let ctx = ui.ctx();
    let u = rect.width() / 332.0;
    let radius = (22.0 * u).min(255.0) as u8;
    painter.rect_filled(rect, CornerRadius::same(radius), BACK);
    let body = back_body(rect);
    let strip = Rect::from_min_max(pos2(body.right(), rect.top()), rect.max);
    painter.rect_filled(strip, CornerRadius { nw: 0, sw: 0, ne: radius, se: radius }, Color32::from_rgb(0x13, 0x13, 0x13));
    marquee(painter, ctx, strip, &format!("{name}`s CARD"), Color32::from_rgb(0x4B, 0x4B, 0x4B), 17.0 * u, seconds);
    let bu = body.width() / 292.0;
    let bars = Rect::from_min_max(body.min + vec2(30.0 * bu, 46.0 * bu), pos2(body.right() - 30.0 * bu, body.top() + 118.0 * bu));
    draw_bars(painter, modules, bars, Color32::from_rgb(0xD9, 0xD9, 0xD9));
    painter.text(pos2(body.center().x, bars.bottom() + 6.0 * bu), Align2::CENTER_TOP, caption, kit::mono(8.6 * bu), Color32::from_rgb(0xD9, 0xD9, 0xD9));
    if scan > 0.0 {
        draw_scanner(painter, ctx, modules, bars, scan, verdict, bu);
    }
}

fn draw_bars(painter: &Painter, modules: &[bool], area: Rect, color: Color32) {
    if modules.is_empty() {
        return;
    }
    let m = area.width() / modules.len() as f32;
    let mut i = 0;
    while i < modules.len() {
        if !modules[i] {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < modules.len() && modules[j] {
            j += 1;
        }
        painter.rect_filled(Rect::from_min_size(pos2(area.left() + i as f32 * m, area.top()), vec2((j - i) as f32 * m, area.height())), 0.0, color);
        i = j;
    }
}

/// Corner brackets close in, a laser sweeps the bars down and back up
/// lighting them, then the code flashes and the stamp lands.
fn draw_scanner(painter: &Painter, ctx: &egui::Context, modules: &[bool], bars: Rect, s: f32, verdict: Option<Verdict>, u: f32) {
    let tint = if verdict == Some(Verdict::Invalid) && s > 0.74 { SCAN_RED } else { SCAN_GREEN };
    let frame = Rect::from_min_max(bars.min - vec2(10.0 * u, 10.0 * u), bars.max + vec2(10.0 * u, 22.0 * u));
    let bp = kit::ease_out_cubic(s / 0.15);
    let grow = (1.0 - bp) * 14.0 * u;
    let arm = 16.0 * u;
    let st = Stroke::new(3.0 * u, tint.gamma_multiply(bp));
    for (c, d) in [
        (frame.left_top() + vec2(-grow, -grow), vec2(1.0, 1.0)),
        (frame.right_top() + vec2(grow, -grow), vec2(-1.0, 1.0)),
        (frame.left_bottom() + vec2(-grow, grow), vec2(1.0, -1.0)),
        (frame.right_bottom() + vec2(grow, grow), vec2(-1.0, -1.0)),
    ] {
        painter.line_segment([c, c + vec2(arm * d.x, 0.0)], st);
        painter.line_segment([c, c + vec2(0.0, arm * d.y)], st);
    }
    if (0.15..=0.76).contains(&s) {
        let t = (s - 0.15) / 0.61;
        let ease = |x: f32| if x < 0.5 { 4.0 * x * x * x } else { 1.0 - (-2.0 * x + 2.0).powi(3) / 2.0 };
        let pass = if t < 0.5 { ease(t * 2.0) } else { 1.0 - ease((t - 0.5) * 2.0) };
        let y = kit::lerp(frame.top(), frame.bottom(), pass);
        let lit = if t < 0.5 { Rect::from_min_max(bars.min, pos2(bars.right(), y.min(bars.bottom()))) } else { bars };
        if lit.height() > 0.0 {
            draw_bars(&painter.with_clip_rect(painter.clip_rect().intersect(lit)), modules, bars, tint);
        }
        let trail = 26.0 * u * if t < 0.5 { -1.0 } else { 1.0 };
        let glow = Rect::from_min_max(pos2(frame.left(), y.min(y + trail)), pos2(frame.right(), y.max(y + trail)));
        let mut m = egui::Mesh::default();
        let (top_c, bot_c) = if trail < 0.0 { (tint.gamma_multiply(0.0), tint.gamma_multiply(0.35)) } else { (tint.gamma_multiply(0.35), tint.gamma_multiply(0.0)) };
        m.colored_vertex(glow.left_top(), top_c);
        m.colored_vertex(glow.right_top(), top_c);
        m.colored_vertex(glow.left_bottom(), bot_c);
        m.colored_vertex(glow.right_bottom(), bot_c);
        m.add_triangle(0, 1, 2);
        m.add_triangle(1, 3, 2);
        painter.add(egui::Shape::mesh(m));
        painter.line_segment([pos2(frame.left() - 6.0 * u, y), pos2(frame.right() + 6.0 * u, y)], Stroke::new(2.5 * u, tint));
        painter.line_segment([pos2(frame.left(), y), pos2(frame.right(), y)], Stroke::new(0.8 * u, Color32::from_white_alpha(204)));
    } else if s > 0.76 {
        let flash = (1.0 - (s - 0.76) / 0.24).clamp(0.0, 1.0);
        draw_bars(painter, modules, bars, tint.gamma_multiply(0.4 + 0.6 * flash));
    }
    if let Some(v) = verdict
        && s >= 0.86
    {
        let x = ((s - 0.86) / 0.14).clamp(0.0, 1.0);
        // ease-out-back: lands a touch past its size and settles
        let c1 = 1.70158;
        let p = 1.0 + (c1 + 1.0) * (x - 1.0).powi(3) + c1 * (x - 1.0).powi(2);
        let label = if v == Verdict::Valid { tr("VERIFIED") } else { tr("INVALID") };
        let color = if v == Verdict::Valid { SCAN_GREEN } else { SCAN_RED };
        let scale = 1.6 - 0.6 * p;
        let font = egui::FontId::new(22.0 * u * scale, egui::FontFamily::Monospace);
        let g = kit::spaced(painter, label, font, color, 0.14);
        let center = bars.center();
        let angle = -8f32.to_radians();
        let half = g.size() / 2.0 + vec2(10.0, 4.0) * u * scale;
        let rot = |v: Vec2| center + vec2(v.x * angle.cos() - v.y * angle.sin(), v.x * angle.sin() + v.y * angle.cos());
        let corners = [rot(vec2(-half.x, -half.y)), rot(vec2(half.x, -half.y)), rot(vec2(half.x, half.y)), rot(vec2(-half.x, half.y))];
        let alpha = p.clamp(0.0, 1.0);
        painter.add(egui::Shape::convex_polygon(corners.to_vec(), Color32::from_rgb(0x15, 0x15, 0x15).gamma_multiply(0.92 * alpha), Stroke::new(2.0 * u, color.gamma_multiply(alpha))));
        let origin = rot(-g.size() / 2.0);
        painter.add(TextShape::new(origin, g, color.gamma_multiply(alpha)).with_angle(angle));
    }
    let _ = ctx;
}

// ---------------------------------------------------------------------------
// Scratch-off strip
// ---------------------------------------------------------------------------

const GRID_COLS: usize = 28;
const GRID_ROWS: usize = 8;
/// Mask pixels per point.
const MASK_SCALE: f32 = 1.0;

/// The silver coating over the barcode: what has been scratched off so
/// far (a mask and a coarse grid that measures it) and the flakes flying
/// off the pointer.
pub struct Scratch {
    w: usize,
    h: usize,
    /// 255 = coating left.
    mask: Vec<u8>,
    cells: [bool; GRID_COLS * GRID_ROWS],
    cleared: usize,
    last: Option<Pos2>,
    tex: Option<TextureHandle>,
    /// x, y (strip space), vx, vy, birth (s), size.
    flakes: Vec<[f32; 6]>,
    seed: u32,
}

impl Default for Scratch {
    fn default() -> Self {
        Scratch { w: 0, h: 0, mask: Vec::new(), cells: [false; GRID_COLS * GRID_ROWS], cleared: 0, last: None, tex: None, flakes: Vec::new(), seed: 7 }
    }
}

impl Scratch {
    /// 0..1 of the strip scratched clear.
    pub fn revealed(&self) -> f32 {
        self.cleared as f32 / (GRID_COLS * GRID_ROWS) as f32
    }

    fn ensure(&mut self, size: Vec2) {
        let w = ((size.x * MASK_SCALE).round() as usize).clamp(8, 1024);
        let h = ((size.y * MASK_SCALE).round() as usize).clamp(4, 512);
        if (w, h) != (self.w, self.h) {
            self.w = w;
            self.h = h;
            self.mask = vec![255; w * h];
            self.cells = [false; GRID_COLS * GRID_ROWS];
            self.cleared = 0;
        }
    }

    /// The pointer pressed / moved to `p` (strip space, points); `brush` =
    /// stroke width. Marks the cells along the segment so fast strokes count fully.
    pub fn stroke(&mut self, p: Pos2, size: Vec2, brush: f32, now: f32, down: bool) {
        self.ensure(size);
        let from = if down { p } else { self.last.unwrap_or(p) };
        let dist = (p - from).length();
        let steps = ((dist / (brush * 0.25)).ceil() as usize).clamp(1, 80);
        for s in 0..=steps {
            let q = from + (p - from) * (s as f32 / steps as f32);
            self.dab(q, size, brush / 2.0);
        }
        let n = if down { 3 } else { 1 + (self.rand() % 2) as usize };
        for _ in 0..n {
            let vx = (self.randf() - 0.5) * 260.0;
            let vy = -self.randf() * 160.0;
            let sz = 2.5 + self.randf() * 4.0;
            self.flakes.push([p.x, p.y, vx, vy, now, sz]);
        }
        if self.flakes.len() > 60 {
            let extra = self.flakes.len() - 60;
            self.flakes.drain(0..extra);
        }
        self.last = Some(p);
    }

    pub fn end(&mut self) {
        self.last = None;
    }

    fn dab(&mut self, p: Pos2, size: Vec2, r: f32) {
        // the mask, with a soft edge
        let (sx, sy) = (self.w as f32 / size.x.max(1.0), self.h as f32 / size.y.max(1.0));
        let (cx, cy, rr) = (p.x * sx, p.y * sy, r * sx);
        let x0 = (cx - rr - 1.0).floor().max(0.0) as usize;
        let x1 = ((cx + rr + 1.0).ceil() as usize).min(self.w);
        let y0 = (cy - rr - 1.0).floor().max(0.0) as usize;
        let y1 = ((cy + rr + 1.0).ceil() as usize).min(self.h);
        for y in y0..y1 {
            for x in x0..x1 {
                let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                let keep = ((d - rr + 1.0) / 1.5).clamp(0.0, 1.0);
                let i = y * self.w + x;
                self.mask[i] = self.mask[i].min((keep * 255.0) as u8);
            }
        }
        // the grid that says how much is gone
        let cw = size.x / GRID_COLS as f32;
        let ch = size.y / GRID_ROWS as f32;
        let c0 = ((p.x - r) / cw).floor().clamp(0.0, (GRID_COLS - 1) as f32) as usize;
        let c1 = ((p.x + r) / cw).floor().clamp(0.0, (GRID_COLS - 1) as f32) as usize;
        let r0 = ((p.y - r) / ch).floor().clamp(0.0, (GRID_ROWS - 1) as f32) as usize;
        let r1 = ((p.y + r) / ch).floor().clamp(0.0, (GRID_ROWS - 1) as f32) as usize;
        for row in r0..=r1 {
            for col in c0..=c1 {
                let c = pos2((col as f32 + 0.5) * cw, (row as f32 + 0.5) * ch);
                if (c - p).length() <= r + cw.min(ch) * 0.5 {
                    let i = row * GRID_COLS + col;
                    if !self.cells[i] {
                        self.cells[i] = true;
                        self.cleared += 1;
                    }
                }
            }
        }
    }

    fn rand(&mut self) -> u32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        self.seed
    }

    fn randf(&mut self) -> f32 {
        (self.rand() % 10_000) as f32 / 10_000.0
    }

    /// Paints the coating over `strip`: brushed silver with a drifting
    /// highlight, minus what was scratched; `dissolve` 0..1 fades it away.
    pub fn paint(&mut self, ui: &Ui, strip: Rect, seconds: f64, dissolve: f32) {
        self.ensure(strip.size());
        let (w, h) = (self.w, self.h);
        let stops: [(f32, [f32; 3]); 5] = [
            (0.0, [0xB9 as f32, 0xBB as f32, 0xC1 as f32]),
            (0.35, [0xE6 as f32, 0xE7 as f32, 0xEB as f32]),
            (0.55, [0xA6 as f32, 0xA8 as f32, 0xAF as f32]),
            (0.8, [0xD5 as f32, 0xD7 as f32, 0xDC as f32]),
            (1.0, [0x9A as f32, 0x9C as f32, 0xA3 as f32]),
        ];
        let grad = |t: f32| -> [f32; 3] {
            let t = t.clamp(0.0, 1.0);
            for k in 1..stops.len() {
                if t <= stops[k].0 {
                    let (a, b) = (stops[k - 1], stops[k]);
                    let f = (t - a.0) / (b.0 - a.0);
                    return [kit::lerp(a.1[0], b.1[0], f), kit::lerp(a.1[1], b.1[1], f), kit::lerp(a.1[2], b.1[2], f)];
                }
            }
            stops[4].1
        };
        let (fw, fh) = (w as f32, h as f32);
        let sweep = (((seconds * 0.45) % 1.6) as f32 - 0.3) * fw;
        let (ax, ay) = (sweep - fw * 0.25, 0.0);
        let (bx, by) = (sweep + fw * 0.1, fh);
        let (dx, dy) = (bx - ax, by - ay);
        let dd = dx * dx + dy * dy;
        let mut pixels = Vec::with_capacity(w * h);
        for y in 0..h {
            // fine horizontal grain: what makes it read as metal
            let grain = if y % 3 == 0 { 10.0 } else { 0.0 };
            for x in 0..w {
                let (fx, fy) = (x as f32, y as f32);
                let t = (fx * fw + fy * fh) / (fw * fw + fh * fh);
                let mut c = grad(t);
                let s = ((fx - ax) * dx + (fy - ay) * dy) / dd;
                let hl = (1.0 - (s - 0.5).abs() * 2.0).clamp(0.0, 1.0) * 0.5;
                for ch in &mut c {
                    *ch = (*ch + grain + hl * (255.0 - *ch)).min(255.0);
                }
                let a = self.mask[y * w + x];
                pixels.push(Color32::from_rgba_unmultiplied(c[0] as u8, c[1] as u8, c[2] as u8, a));
            }
        }
        let img = ColorImage::new([w, h], pixels);
        match &mut self.tex {
            Some(t) => t.set(img, TextureOptions::LINEAR),
            None => self.tex = Some(ui.ctx().load_texture("mochy_scratch_coating", img, TextureOptions::LINEAR)),
        }
        let Some(tex) = &self.tex else { return };
        let u = strip.width() / 256.0;
        let r = Rect::from_center_size(strip.center(), strip.size() * (1.0 + dissolve * 0.06));
        let shape = RectShape::filled(r, CornerRadius::same((12.0 * u).min(255.0) as u8), Color32::WHITE.gamma_multiply(1.0 - dissolve)).with_texture(tex.id(), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)));
        ui.painter().add(shape);
        // "SCRATCH" stamped faintly on the coating, fading where it's scratched
        if dissolve < 1.0 && self.revealed() < 0.3 {
            let a = (1.0 - self.revealed() / 0.3) * (1.0 - dissolve) * 0.55;
            ui.painter().text(strip.center(), Align2::CENTER_CENTER, "SCRATCH · MOCHY", kit::mono(9.0 * u.max(0.8)), Color32::from_rgb(0x8E, 0x90, 0x96).gamma_multiply(a));
        }
        // flakes falling away from the pointer
        let now = seconds as f32;
        self.flakes.retain(|f| {
            let age = now - f[4];
            (0.0..0.7).contains(&age)
        });
        for f in &self.flakes {
            let age = now - f[4];
            let x = f[0] + f[2] * age;
            let y = f[1] + f[3] * age + 0.5 * 1400.0 * age * age;
            let alpha = (1.0 - age / 0.7).clamp(0.0, 1.0);
            ui.painter().rect_filled(Rect::from_min_size(strip.min + vec2(x, y), vec2(f[5], f[5] * 0.7)), 0.0, Color32::from_rgb(0xC9, 0xCB, 0xD0).gamma_multiply(alpha));
        }
    }
}

// ---------------------------------------------------------------------------
// Code 128 (set B)
// ---------------------------------------------------------------------------

const START_B: usize = 104;
const STOP: u32 = 0b1100011101011;
const PATTERNS: [u32; 106] = [
    0b11011001100, 0b11001101100, 0b11001100110, 0b10010011000, 0b10010001100, 0b10001001100, 0b10011001000, 0b10011000100,
    0b10001100100, 0b11001001000, 0b11001000100, 0b11000100100, 0b10110011100, 0b10011011100, 0b10011001110, 0b10111001100,
    0b10011101100, 0b10011100110, 0b11001110010, 0b11001011100, 0b11001001110, 0b11011100100, 0b11001110100, 0b11101101110,
    0b11101001100, 0b11100101100, 0b11100100110, 0b11101100100, 0b11100110100, 0b11100110010, 0b11011011000, 0b11011000110,
    0b11000110110, 0b10100011000, 0b10001011000, 0b10001000110, 0b10110001000, 0b10001101000, 0b10001100010, 0b11010001000,
    0b11000101000, 0b11000100010, 0b10110111000, 0b10110001110, 0b10001101110, 0b10111011000, 0b10111000110, 0b10001110110,
    0b11101110110, 0b11010001110, 0b11000101110, 0b11011101000, 0b11011100010, 0b11011101110, 0b11101011000, 0b11101000110,
    0b11100010110, 0b11101101000, 0b11101100010, 0b11100011010, 0b11101111010, 0b11001000010, 0b11110001010, 0b10100110000,
    0b10100001100, 0b10010110000, 0b10010000110, 0b10000101100, 0b10000100110, 0b10110010000, 0b10110000100, 0b10011010000,
    0b10011000010, 0b10000110100, 0b10000110010, 0b11000010010, 0b11001010000, 0b11110111010, 0b11000010100, 0b10001111010,
    0b10100111100, 0b10010111100, 0b10010011110, 0b10111100100, 0b10011110100, 0b10011110010, 0b11110100100, 0b11110010100,
    0b11110010010, 0b11011011110, 0b11011110110, 0b11110110110, 0b10101111000, 0b10100011110, 0b10001011110, 0b10111101000,
    0b10111100010, 0b11110101000, 0b11110100010, 0b10111011110, 0b10111101110, 0b11101011110, 0b11110101110, 0b11010000100,
    0b11010010000, 0b11010011100,
];

/// The bars (true = black module) of `text` in Code 128 set B, with its
/// checksum and stop pattern — a phone camera reads it.
pub fn code128(text: &str) -> Vec<bool> {
    let mut values = vec![START_B];
    let mut checksum = START_B;
    for (i, ch) in text.chars().filter(|c| (' '..='~').contains(c)).enumerate() {
        let v = ch as usize - 32;
        values.push(v);
        checksum += (i + 1) * v;
    }
    values.push(checksum % 103);
    let mut bits = Vec::with_capacity(values.len() * 11 + 13);
    for v in values {
        let p = PATTERNS[v];
        for b in (0..11).rev() {
            bits.push((p >> b) & 1 == 1);
        }
    }
    for b in (0..13).rev() {
        bits.push((STOP >> b) & 1 == 1);
    }
    bits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code128_has_start_check_and_stop() {
        let bits = code128("MFY2026-12");
        // start + 10 chars + checksum = 12 symbols of 11, stop is 13
        assert_eq!(bits.len(), 12 * 11 + 13);
        let start: String = bits[..11].iter().map(|b| if *b { '1' } else { '0' }).collect();
        assert_eq!(start, "11010010000");
        let stop: String = bits[bits.len() - 13..].iter().map(|b| if *b { '1' } else { '0' }).collect();
        assert_eq!(stop, "1100011101011");
        // checksum of "A" in set B: (104 + 1*33) % 103 = 34
        let a = code128("A");
        let check: String = a[22..33].iter().map(|b| if *b { '1' } else { '0' }).collect();
        assert_eq!(check, format!("{:011b}", PATTERNS[34]));
    }

    #[test]
    fn payload_and_caption() {
        assert_eq!(barcode_payload(Some((2026, 3))), "MFY2026-03");
        assert_eq!(barcode_payload(None), "MFY-NOTYET");
        assert_eq!(barcode_caption("MFY", "12345678901"), "M F Y  4567 8901");
        assert_eq!(card_name("  "), "{username}");
        assert_eq!(card_name(" Linh "), "Linh");
    }

    #[test]
    fn scratching_clears_the_strip() {
        let mut s = Scratch::default();
        let size = vec2(280.0, 90.0);
        assert_eq!(s.revealed(), 0.0);
        // a zig-zag across the whole strip
        let mut down = true;
        for row in 0..6 {
            let y = 8.0 + row as f32 * 15.0;
            for x in (0..=28).map(|i| i as f32 * 10.0) {
                let x = if row % 2 == 0 { x } else { 280.0 - x };
                s.stroke(pos2(x, y), size, 26.0, 0.0, down);
                down = false;
            }
        }
        s.end();
        assert!(s.revealed() > 0.9, "{}", s.revealed());
        assert!(s.mask.iter().filter(|a| **a < 128).count() > s.mask.len() / 2);
    }
}
