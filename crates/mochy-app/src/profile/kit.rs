//! Shared pieces of the profile screens: the Android palette, small
//! time-based animations, the 3D tilt/flip of the ID card (a perspective
//! projection of the card's tessellated shapes), the dot grid and the giant
//! "MOCHY" column, passcode boxes, pills and a few icons drawn here.

use std::sync::Arc;

use egui::epaint::{ClippedShape, Primitive, Tessellator, TextShape};
use egui::layers::ShapeIdx;
use egui::text::{LayoutJob, TextFormat};
use egui::{Align2, Color32, CornerRadius, FontFamily, FontId, Galley, Id, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};

use crate::ui::motion::{cubic_bezier, fast_out_slow_in, spring};

// ---------------------------------------------------------------------------
// Palette (Android `RecapStory.kt`, `ProfileScreen.kt`, `Onb`, `ProfileLook`)
// ---------------------------------------------------------------------------

pub const HEADER_GREY: Color32 = Color32::from_rgb(0x1C, 0x1C, 0x1C);
pub const HEADER_DOTS: Color32 = Color32::from_rgb(0x26, 0x26, 0x26);
pub const HEADER_TEXT: Color32 = Color32::from_rgb(0x27, 0x27, 0x27);
pub const STORY_DARK: Color32 = Color32::from_rgb(0x0C, 0x0C, 0x0C);
pub const STORY_DOTS: Color32 = Color32::from_rgb(0x17, 0x17, 0x17);
pub const STORY_TEXT: Color32 = Color32::from_rgb(0x11, 0x11, 0x11);
pub const PROFILE_DOTS: Color32 = Color32::from_rgb(0x18, 0x18, 0x18);
/// The Mochy page's cards.
pub const PAGE_CARD: Color32 = Color32::from_rgb(0x0F, 0x0F, 0x0F);
pub const PHOTO_GREY: Color32 = Color32::from_rgb(0x4F, 0x4F, 0x4F);
/// Sheets (Android `Onb.Page`).
pub const SHEET: Color32 = Color32::from_rgb(0x1C, 0x1C, 0x1C);
pub const FIELD: Color32 = Color32::from_rgb(0x2C, 0x2C, 0x2C);
pub const SUBTITLE: Color32 = Color32::from_rgb(0xBD, 0xBD, 0xBD);
pub const MUTED: Color32 = Color32::from_rgb(0x8C, 0x8C, 0x8C);
pub const FAINT: Color32 = Color32::from_rgb(0x6A, 0x6A, 0x6A);
pub const BUTTON_PRIMARY: Color32 = Color32::from_rgb(0x5E, 0x5E, 0x5E);
pub const BUTTON_SECONDARY: Color32 = Color32::from_rgb(0x35, 0x35, 0x35);
pub const PILL: Color32 = Color32::from_rgb(0x2C, 0x2C, 0x2C);
pub const CIRCLE: Color32 = Color32::from_rgb(0xD9, 0xD9, 0xD9);
pub const CIRCLE_INK: Color32 = Color32::from_rgb(0x1C, 0x1C, 0x1C);
pub const CODE_BOX: Color32 = Color32::from_rgb(0x4A, 0x4A, 0x4A);
pub const ERROR: Color32 = Color32::from_rgb(0xFF, 0x8A, 0x80);

// ---------------------------------------------------------------------------
// Animation
// ---------------------------------------------------------------------------

/// Material "emphasized" easing, cubic-bezier(0.2, 0, 0, 1).
pub fn emphasized(x: f32) -> f32 {
    cubic_bezier(0.2, 0.0, 0.0, 1.0, x)
}

pub fn ease_out_cubic(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    1.0 - (1.0 - x).powi(3)
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub fn lerp_pos(a: Pos2, b: Pos2, t: f32) -> Pos2 {
    pos2(lerp(a.x, b.x, t), lerp(a.y, b.y, t))
}

pub fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    Rect::from_min_max(lerp_pos(a.min, b.min, t), lerp_pos(a.max, b.max, t))
}

/// How a value moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    /// The container-open spring (damping 0.88, stiffness 150).
    Open,
    /// The container-close ease, cubic-bezier(0.4, 0, 0.1, 1).
    Close,
    Emphasized,
    FastOutSlowIn,
    Linear,
}

impl Curve {
    /// Progress `t` seconds into a `dur`-second move.
    fn eval(self, t: f32, dur: f32) -> f32 {
        let x = (t / dur.max(1e-3)).clamp(0.0, 1.0);
        match self {
            Curve::Open => spring(t, 150f32.sqrt(), 0.88),
            Curve::Close => cubic_bezier(0.4, 0.0, 0.1, 1.0, x),
            Curve::Emphasized => emphasized(x),
            Curve::FastOutSlowIn => fast_out_slow_in(x),
            Curve::Linear => x,
        }
    }
}

/// A value moving from one number to another over time (seconds of
/// `ctx.input(|i| i.time)`), restartable from wherever it is.
#[derive(Clone, Copy, Debug)]
pub struct Anim {
    from: f32,
    to: f32,
    start: f64,
    delay: f32,
    dur: f32,
    curve: Curve,
    speed: f32,
}

impl Anim {
    pub const fn at(v: f32) -> Self {
        Anim { from: v, to: v, start: 0.0, delay: 0.0, dur: 0.0, curve: Curve::Linear, speed: 1.0 }
    }

    pub fn value(&self, now: f64) -> f32 {
        let t = (now - self.start) as f32 * self.speed - self.delay;
        if t <= 0.0 {
            self.from
        } else if t >= self.dur {
            self.to
        } else {
            self.from + (self.to - self.from) * self.curve.eval(t, self.dur)
        }
    }

    pub fn target(&self) -> f32 {
        self.to
    }

    pub fn running(&self, now: f64) -> bool {
        ((now - self.start) as f32 * self.speed - self.delay) < self.dur && self.from != self.to
    }

    /// Head for `to` from where it is now. `m` = the motion settings.
    pub fn go(&mut self, m: &Clock, to: f32, curve: Curve, dur: f32, delay: f32) {
        let from = self.value(m.now);
        if !m.animate {
            *self = Anim::at(to);
            return;
        }
        *self = Anim { from, to, start: m.now, delay, dur: dur.max(0.0), curve, speed: m.speed };
    }

    pub fn snap(&mut self, v: f32) {
        *self = Anim::at(v);
    }
}

/// This frame's time and the motion settings.
#[derive(Clone, Copy, Debug)]
pub struct Clock {
    pub now: f64,
    /// Settings → Animation speed.
    pub speed: f32,
    /// Settings → Motion → Animations.
    pub animate: bool,
}

impl Clock {
    pub fn new(ctx: &egui::Context, speed: f32) -> Self {
        let speed = if speed.is_finite() { speed.clamp(0.25, 4.0) } else { 1.0 };
        Clock { now: ctx.input(|i| i.time), speed, animate: crate::ui::motion::enabled() }
    }
}

/// A value chasing a target that keeps changing (the card following the
/// pointer): a damped spring with velocity, like Compose `animateTo` on a
/// moving target.
#[derive(Clone, Copy, Debug, Default)]
pub struct Spring {
    pub pos: f32,
    vel: f32,
}

impl Spring {
    /// At rest on `pos`.
    pub const fn at(pos: f32) -> Self {
        Spring { pos, vel: 0.0 }
    }

    /// Advance `dt` seconds towards `target`; true while still moving.
    pub fn step(&mut self, m: &Clock, dt: f32, target: f32, damping: f32, stiffness: f32) -> bool {
        if !m.animate {
            *self = Spring { pos: target, vel: 0.0 };
            return false;
        }
        let dt = dt.clamp(0.0, 0.05) * m.speed;
        let w = stiffness.max(1.0).sqrt();
        let n = ((dt / (1.0 / 240.0)).ceil() as usize).max(1);
        let h = dt / n as f32;
        for _ in 0..n {
            let acc = w * w * (target - self.pos) - 2.0 * damping * w * self.vel;
            self.vel += acc * h;
            self.pos += self.vel * h;
        }
        let moving = (self.pos - target).abs() > 0.002 || self.vel.abs() > 0.02;
        if !moving {
            *self = Spring { pos: target, vel: 0.0 };
        }
        moving
    }
}

/// Keep repainting while something moves.
pub fn keep_moving(ctx: &egui::Context, moving: bool) {
    if moving {
        crate::ui::pace::transition(ctx);
    }
}

// ---------------------------------------------------------------------------
// Shape transforms
// ---------------------------------------------------------------------------

/// Where the shapes painted from now on start, on `ui`'s layer.
pub fn mark(ui: &Ui) -> ShapeIdx {
    let layer = ui.layer_id();
    ui.ctx().graphics(|g| g.get(layer).map_or(ShapeIdx(0), |l| l.next_idx()))
}

/// Scale the shapes painted since `start` by `scale` around `pivot`, then
/// move them by `offset` (visual only, like `ui::motion::apply`).
pub fn transform_since(ui: &Ui, start: ShapeIdx, pivot: Pos2, scale: f32, offset: Vec2) {
    if scale == 1.0 && offset == Vec2::ZERO {
        return;
    }
    let layer = ui.layer_id();
    let tf = egui::emath::TSTransform::new(pivot.to_vec2() * (1.0 - scale) + offset, scale);
    ui.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        let end = list.next_idx();
        list.transform_range(start, end, tf);
    });
}

/// [`transform_since`], kept inside `clip` (a zooming page never paints
/// over the sidebar or the top bar).
pub fn transform_since_clipped(ui: &Ui, start: ShapeIdx, pivot: Pos2, scale: f32, offset: Vec2, clip: Rect) {
    transform_since(ui, start, pivot, scale, offset);
    let layer = ui.layer_id();
    ui.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        let end = list.next_idx();
        for i in start.0..end.0 {
            list.mutate_shape(ShapeIdx(i), |cs| cs.clip_rect = cs.clip_rect.intersect(clip));
        }
    });
}

/// A card's lean: rotations around its horizontal (`rx`) and vertical
/// (`ry`) axes in degrees, a press `scale`, seen from `camera` px away.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tilt {
    pub rx: f32,
    pub ry: f32,
    pub scale: f32,
}

impl Tilt {
    pub const FLAT: Tilt = Tilt { rx: 0.0, ry: 0.0, scale: 1.0 };
}

/// Android `cameraDistance = 14 * density` (Compose multiplies by 72).
const CAMERA: f32 = 14.0 * 72.0;

/// The point `p` of a card centred on `center`, leaned by `t`, in perspective.
pub fn project(center: Pos2, t: Tilt, p: Pos2) -> Pos2 {
    let (sx, cx) = t.rx.to_radians().sin_cos();
    let (sy, cy) = t.ry.to_radians().sin_cos();
    let x = (p.x - center.x) * t.scale;
    let y = (p.y - center.y) * t.scale;
    // around the vertical axis, then the horizontal one
    let x1 = x * cy;
    let z1 = x * sy;
    let y1 = y * cx - z1 * sx;
    let z2 = y * sx + z1 * cx;
    let k = CAMERA / (CAMERA - z2).max(CAMERA * 0.2);
    pos2(center.x + x1 * k, center.y + y1 * k)
}

/// Re-draws the shapes painted since `start` leaned by `tilt` around
/// `center`: they are tessellated here and every vertex is projected.
pub fn tilt_since(ui: &Ui, start: ShapeIdx, card: Rect, tilt: Tilt) {
    let center = card.center();
    if tilt == Tilt::FLAT {
        return;
    }
    let ctx = ui.ctx().clone();
    let layer = ui.layer_id();
    let ppp = ctx.pixels_per_point();
    let options = ctx.tessellation_options(|o| *o);
    let font_tex = ctx.fonts(|f| f.font_image_size());
    ctx.graphics_mut(|g| {
        let list = g.entry(layer);
        let end = list.next_idx();
        if end.0 <= start.0 {
            return;
        }
        let mut tess = Tessellator::new(ppp, options, font_tex, Vec::new());
        let mut prims = Vec::new();
        for i in start.0..end.0 {
            list.mutate_shape(ShapeIdx(i), |cs| {
                let shape = std::mem::replace(&mut cs.shape, Shape::Noop);
                if matches!(shape, Shape::Noop) {
                    return;
                }
                // each keeps its own clip (the side strip's sliding text stays inside the strip)
                tess.tessellate_clipped_shape(ClippedShape { clip_rect: cs.clip_rect, shape, transform_after_tessellation: egui::emath::TSTransform::IDENTITY }, &mut prims);
            });
        }
        // re-added in the same order, after the emptied originals
        for p in prims {
            if let Primitive::Mesh(mut m) = p.primitive {
                for v in &mut m.vertices {
                    v.pos = project(center, tilt, v.pos);
                }
                // a clip inside the card (the side strip) leans with it
                let clip = if card.expand(2.0).contains_rect(p.clip_rect) {
                    let pts = [p.clip_rect.left_top(), p.clip_rect.right_top(), p.clip_rect.left_bottom(), p.clip_rect.right_bottom()].map(|q| project(center, tilt, q));
                    Rect::from_points(&pts)
                } else {
                    p.clip_rect
                };
                list.add(clip, Shape::mesh(m));
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Backdrops
// ---------------------------------------------------------------------------

/// The square dot grid behind the header and the profile page (17 px apart).
pub fn paint_dots(painter: &Painter, rect: Rect, color: Color32, alpha: f32) {
    if alpha <= 0.004 {
        return;
    }
    let c = color.gamma_multiply(alpha.clamp(0.0, 1.0));
    let step = 17.0;
    let clip = painter.clip_rect().intersect(rect);
    if !clip.is_positive() {
        return;
    }
    let x0 = rect.left() + step / 2.0;
    let y0 = rect.top() + step / 2.0;
    let i0 = ((clip.left() - x0) / step).floor().max(0.0) as i32;
    let j0 = ((clip.top() - y0) / step).floor().max(0.0) as i32;
    let mut mesh = egui::Mesh::default();
    let r = 1.2;
    let mut j = j0;
    loop {
        let y = y0 + j as f32 * step;
        if y > clip.bottom() + step {
            break;
        }
        let mut i = i0;
        loop {
            let x = x0 + i as f32 * step;
            if x > clip.right() + step {
                break;
            }
            mesh.add_colored_rect(Rect::from_center_size(pos2(x, y), Vec2::splat(r * 2.0)), c);
            i += 1;
        }
        j += 1;
    }
    painter.add(Shape::mesh(mesh));
}

/// The giant "MOCHY" column: the word turned a quarter, repeated and
/// sliding up along `x` (Android `GiantTextState`, row 0 only).
pub fn paint_giant_column(painter: &Painter, ctx: &egui::Context, rect: Rect, x: f32, color: Color32, seconds: f64) {
    let size = 178.0;
    let font = crate::ui::theme::bold(ctx, size);
    let galley = painter.layout_no_wrap("MOCHY".to_owned(), font, color);
    let tile = galley.size().x + size * 0.22;
    let speed = 22.0;
    let phase = ((seconds * speed) % tile as f64) as f32;
    // rotated 90° clockwise: the text's x runs down the column, its top faces right
    let column_x = x + galley.size().y / 2.0;
    let mut y = rect.top() - tile + (tile - phase);
    let painter = painter.with_clip_rect(painter.clip_rect().intersect(rect));
    while y < rect.bottom() + tile {
        painter.add(TextShape::new(pos2(column_x, y), galley.clone(), color).with_angle(std::f32::consts::FRAC_PI_2));
        y += tile;
    }
}

// ---------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------

/// A galley with letter spacing (`spacing` in em, Compose `letterSpacing`).
pub fn spaced(painter: &Painter, text: &str, font: FontId, color: Color32, spacing_em: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(
        text.to_owned(),
        TextFormat { font_id: font.clone(), color, extra_letter_spacing: spacing_em * font.size, ..Default::default() },
    );
    job.wrap.max_rows = 1;
    painter.layout_job(job)
}

/// A galley cut to `max_w` with an ellipsis.
pub fn trunc(painter: &Painter, text: &str, font: FontId, color: Color32, max_w: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_w.max(1.0));
    painter.layout_job(job)
}

pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

/// Top-left of a galley placed so its first baseline sits at `baseline`.
pub fn baseline_pos(g: &Galley, left: f32, baseline: f32) -> Pos2 {
    pos2(left, baseline - first_baseline(g))
}

/// Distance from a galley's top to its first baseline.
pub fn first_baseline(g: &Galley) -> f32 {
    g.rows.first().map_or(g.size().y * 0.8, |r| r.pos.y + r.row.glyphs.first().map_or(g.size().y * 0.8, |gl| gl.pos.y))
}

/// A number whose digits roll when it changes (Android `OdometerNumber`):
/// the old digit slides up and out as the new one comes up from below.
/// Starts by rolling up from zeros. Paints with its top-left at `pos`;
/// returns the size.
pub fn odometer(ui: &Ui, id: Id, pos: Pos2, text: &str, font: FontId, color: Color32, spacing_em: f32) -> Vec2 {
    let now = ui.input(|i| i.time);
    let key = id.with("odometer");
    let (prev, since): (String, f64) = ui.ctx().data_mut(|d| {
        let e = d.get_temp_mut_or_insert_with(key, || (text.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect::<String>(), text.to_string(), now));
        if e.1 != text {
            e.0 = e.1.clone();
            e.1 = text.to_string();
            e.2 = now;
        }
        (e.0.clone(), e.2)
    });
    let t = ((now - since) as f32 / 0.55).clamp(0.0, 1.0);
    let k = emphasized(t);
    let painter = ui.painter();
    let full = spaced(painter, text, font.clone(), color, spacing_em);
    let h = full.size().y;
    let clip = painter.with_clip_rect(painter.clip_rect().intersect(Rect::from_min_size(pos, vec2(full.size().x + font.size, h))));
    let mut x = pos.x;
    let old: Vec<char> = prev.chars().collect();
    let new: Vec<char> = text.chars().collect();
    let pad = new.len().saturating_sub(old.len());
    for (i, c) in new.iter().enumerate() {
        let g = spaced(painter, &c.to_string(), font.clone(), color, spacing_em);
        let was = if i >= pad { old.get(i - pad).copied() } else { None };
        if t < 1.0 && was != Some(*c) {
            clip.galley_with_override_text_color(pos2(x, pos.y + (1.0 - k) * h * 0.9), g.clone(), color.gamma_multiply(k));
            if let Some(w) = was {
                let og = spaced(painter, &w.to_string(), font.clone(), color, spacing_em);
                clip.galley_with_override_text_color(pos2(x, pos.y - k * h * 0.9), og, color.gamma_multiply(1.0 - k));
            }
        } else {
            clip.galley_with_override_text_color(pos2(x, pos.y), g.clone(), color);
        }
        x += g.size().x;
    }
    if t < 1.0 {
        ui.ctx().request_repaint();
    }
    vec2(x - pos.x, h)
}

// ---------------------------------------------------------------------------
// Pictures and icons
// ---------------------------------------------------------------------------

/// A round picture, or the grey circle (with the first letter of `name`
/// when there is one, like `ProfileCircle`).
pub fn photo(painter: &Painter, rect: Rect, tex: Option<&egui::TextureHandle>, fill: Color32, letter: Option<char>, alpha: f32) {
    let r = rect.width().min(rect.height()) / 2.0;
    if let Some(t) = tex {
        let uv = crate::widgets::cover_uv(t.size_vec2(), rect.size());
        let mut shape = egui::epaint::RectShape::filled(rect, CornerRadius::same(r.min(255.0) as u8), Color32::WHITE.gamma_multiply(alpha));
        shape = shape.with_texture(t.id(), uv);
        painter.add(shape);
        return;
    }
    painter.circle_filled(rect.center(), r, fill.gamma_multiply(alpha));
    if let Some(c) = letter {
        painter.text(rect.center(), Align2::CENTER_CENTER, c.to_uppercase().to_string(), FontId::proportional(r * 0.76), CIRCLE_INK.gamma_multiply(alpha));
    }
}

/// Icons the shared icon set doesn't have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Glyph {
    Person,
    Lock,
    Pencil,
    ChevronDown,
    Share,
}

pub fn glyph(painter: &Painter, rect: Rect, g: Glyph, color: Color32) {
    let s = rect.width().min(rect.height());
    let r = Rect::from_center_size(rect.center(), Vec2::splat(s));
    let p = |x: f32, y: f32| pos2(r.left() + x * s, r.top() + y * s);
    let st = Stroke::new((s * 0.09).max(1.2), color);
    match g {
        Glyph::Person => {
            painter.circle_filled(p(0.5, 0.33), s * 0.19, color);
            let mut pts = Vec::new();
            for i in 0..=16 {
                let a = std::f32::consts::PI * (i as f32 / 16.0);
                pts.push(pos2(r.center().x - (s * 0.33) * a.cos(), r.top() + s * 0.9 - (s * 0.3) * a.sin()));
            }
            painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Glyph::Lock => {
            painter.rect_filled(Rect::from_min_max(p(0.2, 0.45), p(0.8, 0.9)), CornerRadius::same((s * 0.1) as u8), color);
            let mut pts = Vec::new();
            for i in 0..=12 {
                let a = std::f32::consts::PI * (i as f32 / 12.0);
                pts.push(pos2(r.center().x - (s * 0.19) * a.cos(), r.top() + s * 0.36 - (s * 0.22) * a.sin()));
            }
            pts.insert(0, p(0.31, 0.46));
            pts.push(p(0.69, 0.46));
            painter.add(Shape::line(pts, st));
        }
        Glyph::Pencil => {
            let a = p(0.22, 0.78);
            let b = p(0.74, 0.26);
            painter.line_segment([a, b], Stroke::new(s * 0.16, color));
            painter.add(Shape::convex_polygon(vec![p(0.12, 0.88), p(0.17, 0.7), p(0.3, 0.83)], color, Stroke::NONE));
        }
        Glyph::ChevronDown => {
            painter.add(Shape::line(vec![p(0.24, 0.4), p(0.5, 0.64), p(0.76, 0.4)], Stroke::new(s * 0.1, color)));
        }
        Glyph::Share => {
            painter.add(Shape::line(vec![p(0.3, 0.42), p(0.2, 0.42), p(0.2, 0.86), p(0.8, 0.86), p(0.8, 0.42), p(0.7, 0.42)], st));
            painter.line_segment([p(0.5, 0.14), p(0.5, 0.62)], st);
            painter.add(Shape::line(vec![p(0.34, 0.3), p(0.5, 0.14), p(0.66, 0.3)], st));
        }
    }
}

// ---------------------------------------------------------------------------
// Controls
// ---------------------------------------------------------------------------

/// The press "dip" of a control, 0 at rest … 1 held (a quick spring-ish ease).
pub fn press(ui: &Ui, resp: &Response) -> f32 {
    ui.ctx().animate_bool_with_time(resp.id.with("press"), resp.is_pointer_button_down_on(), 0.1)
}

/// A dark pill with bold text (`ProfilePill`): at least 160 × 42.
pub fn pill(ui: &mut Ui, text: &str, enabled: bool, text_color: Color32, width: Option<f32>) -> Response {
    let font = crate::ui::theme::bold(ui.ctx(), 13.0);
    let g = ui.painter().layout_no_wrap(text.to_owned(), font, text_color);
    let w = width.unwrap_or_else(|| (g.size().x + 48.0).max(160.0));
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 42.0), if enabled { Sense::click() } else { Sense::hover() });
    let k = 1.0 - 0.05 * press(ui, &resp);
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered() && enabled, 0.12);
    let r = Rect::from_center_size(rect.center(), rect.size() * k);
    let alpha = if enabled { 1.0 } else { 0.35 };
    let fill = crate::widgets::lerp_color(PILL, Color32::from_rgb(0x38, 0x38, 0x38), hover);
    ui.painter().rect_filled(r, CornerRadius::same(21), fill.gamma_multiply(alpha));
    ui.painter().galley_with_override_text_color(r.center() - g.size() / 2.0, g, text_color.gamma_multiply(alpha));
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

/// "or", then a pill under it (how every profile page ends).
pub fn or_pill(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    ui.vertical_centered(|ui| {
        ui.label(egui::RichText::new(crate::ui::i18n::tr("or")).font(crate::ui::theme::semibold(ui.ctx(), 11.0)).color(FAINT));
        ui.add_space(8.0);
        pill(ui, text, enabled, Color32::WHITE, None)
    })
    .inner
}

/// A full-width onboarding button (`OnbButton`), primary or secondary.
pub fn wide_button(ui: &mut Ui, text: &str, enabled: bool, primary: bool) -> Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 50.0), if enabled { Sense::click() } else { Sense::hover() });
    let k = 1.0 - 0.03 * press(ui, &resp);
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered() && enabled, 0.12);
    let base = if primary { BUTTON_PRIMARY } else { BUTTON_SECONDARY };
    let fill = crate::widgets::lerp_color(base, Color32::from_rgb(0x6A, 0x6A, 0x6A), hover * 0.4);
    let r = Rect::from_center_size(rect.center(), rect.size() * k);
    let alpha = if enabled { 1.0 } else { 0.4 };
    ui.painter().rect_filled(r, CornerRadius::same(25), fill.gamma_multiply(alpha));
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, crate::ui::theme::bold(ui.ctx(), 15.0), Color32::WHITE.gamma_multiply(alpha));
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

/// A big white page title (`ProfileTitle`, 30 sp bold, tight tracking).
pub fn title(ui: &mut Ui, text: &str, center: bool) {
    let font = crate::ui::theme::heading(ui.ctx(), 30.0);
    let mut job = LayoutJob::default();
    for (i, line) in text.split('\n').enumerate() {
        job.append(
            &if i > 0 { format!("\n{line}") } else { line.to_owned() },
            0.0,
            TextFormat { font_id: font.clone(), color: Color32::WHITE, extra_letter_spacing: -0.04 * 30.0, ..Default::default() },
        );
    }
    job.wrap.max_width = ui.available_width();
    if center {
        job.halign = egui::Align::Center;
    }
    let g = ui.painter().layout_job(job);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y), Sense::hover());
    let x = if center { rect.center().x } else { rect.left() };
    ui.painter().galley_with_override_text_color(pos2(x, rect.top()), g, Color32::WHITE);
}

/// A field label (13 sp bold, muted).
pub fn field_label(ui: &mut Ui, text: &str) {
    ui.add_space(2.0);
    ui.label(egui::RichText::new(text).font(crate::ui::theme::bold(ui.ctx(), 13.0)).color(MUTED));
    ui.add_space(4.0);
}

/// A rounded text field (`OnbTextField`).
pub fn text_field(ui: &mut Ui, id: Id, value: &mut String, hint: &str, max: usize) -> Response {
    let w = ui.available_width();
    egui::Frame::new()
        .fill(FIELD)
        .corner_radius(CornerRadius::same(16))
        .inner_margin(egui::Margin::symmetric(16, 13))
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(value)
                    .id(id)
                    .frame(egui::Frame::NONE)
                    .hint_text(egui::RichText::new(hint).color(FAINT))
                    .char_limit(max)
                    .font(crate::ui::theme::semibold(ui.ctx(), 15.0))
                    .text_color(Color32::WHITE)
                    .desired_width(w - 32.0),
            )
        })
        .inner
}

/// Six passcode boxes (three, a gap, three) that take digits typed while
/// they have keyboard focus. `masked` shows dots; `shake` 0..1 plays the
/// "no" shake. Returns true when the code changed this frame.
pub fn code_boxes(ui: &mut Ui, id: Id, code: &mut String, masked: bool, enabled: bool, shake: f32) -> bool {
    let n = mochy_storage::profiles::PASSCODE_LEN;
    let (bw, bh, gap, split) = (44.0, 54.0, 8.0, 14.0);
    let total = n as f32 * bw + (n as f32 - 1.0) * gap + split;
    let (rect, _) = ui.allocate_exact_size(vec2(total.min(ui.available_width()), bh), Sense::hover());
    let resp = ui.interact(rect, id, Sense::click());
    if resp.clicked() || (enabled && ui.memory(|m| m.focused().is_none())) {
        resp.request_focus();
    }
    let focused = resp.has_focus() && enabled;
    let mut changed = false;
    if focused {
        let events = ui.input(|i| i.events.clone());
        for e in events {
            match e {
                egui::Event::Text(t) => {
                    for c in t.chars().filter(|c| c.is_ascii_digit()) {
                        if code.len() < n {
                            code.push(c);
                            changed = true;
                        }
                    }
                }
                egui::Event::Key { key: egui::Key::Backspace, pressed: true, .. } => {
                    changed |= code.pop().is_some();
                }
                _ => {}
            }
        }
    }
    let dx = if shake > 0.001 && shake < 0.999 { (shake * 6.0 * std::f32::consts::PI).sin() * (1.0 - shake) * 14.0 } else { 0.0 };
    let painter = ui.painter();
    let blink = (ui.input(|i| i.time) * 2.0).fract() < 0.6;
    for i in 0..n {
        let x = rect.left() + dx + i as f32 * (bw + gap) + if i >= 3 { split } else { 0.0 };
        let b = Rect::from_min_size(pos2(x, rect.top()), vec2(bw, bh));
        let alpha = if enabled { 1.0 } else { 0.45 };
        painter.rect_filled(b, CornerRadius::same(12), CODE_BOX.gamma_multiply(alpha));
        let current = focused && i == code.len().min(n - 1) && code.len() < n;
        if current {
            painter.rect_stroke(b, CornerRadius::same(12), Stroke::new(1.5, Color32::from_white_alpha(170)), egui::StrokeKind::Inside);
        }
        if let Some(c) = code.chars().nth(i) {
            if masked {
                painter.circle_filled(b.center(), 6.0, Color32::WHITE.gamma_multiply(alpha));
            } else {
                painter.text(b.center(), Align2::CENTER_CENTER, c, crate::ui::theme::bold(ui.ctx(), 24.0), Color32::WHITE.gamma_multiply(alpha));
            }
        } else if current && blink {
            painter.line_segment([b.center() - vec2(0.0, 11.0), b.center() + vec2(0.0, 11.0)], Stroke::new(1.5, Color32::WHITE));
        }
    }
    if focused {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anim_moves_and_lands() {
        let m0 = Clock { now: 10.0, speed: 1.0, animate: true };
        let mut a = Anim::at(0.0);
        a.go(&m0, 1.0, Curve::Close, 0.56, 0.0);
        assert_eq!(a.value(10.0), 0.0);
        let mid = a.value(10.28);
        assert!(mid > 0.5 && mid < 1.0, "{mid}");
        assert_eq!(a.value(11.0), 1.0);
        // reversing mid-way starts from where it is
        let m1 = Clock { now: 10.28, ..m0 };
        a.go(&m1, 0.0, Curve::Open, 0.8, 0.0);
        assert!((a.value(10.28) - mid).abs() < 1e-5);
        assert_eq!(a.value(12.0), 0.0);
        // motion off: jumps
        let off = Clock { animate: false, ..m0 };
        a.go(&off, 1.0, Curve::Open, 0.8, 0.0);
        assert_eq!(a.value(10.0), 1.0);
        // twice the speed lands in half the time
        let fast = Clock { speed: 2.0, ..m0 };
        let mut b = Anim::at(0.0);
        b.go(&fast, 1.0, Curve::Linear, 1.0, 0.0);
        assert!((b.value(10.25) - 0.5).abs() < 1e-4);
    }

    #[test]
    fn flat_projection_is_identity_and_tilt_foreshortens() {
        let c = pos2(100.0, 100.0);
        let p = pos2(180.0, 60.0);
        let q = project(c, Tilt::FLAT, p);
        assert!((q - p).length() < 1e-4);
        // half a flip: the card is edge-on, every point on the vertical axis
        let edge = project(c, Tilt { rx: 0.0, ry: 90.0, scale: 1.0 }, p);
        assert!((edge.x - c.x).abs() < 1e-3);
        // a press scale shrinks around the centre
        let s = project(c, Tilt { rx: 0.0, ry: 0.0, scale: 0.5 }, p);
        assert!((s - pos2(140.0, 80.0)).length() < 1e-4);
    }
}
