//! Settings → Customisation, laid out like the Android app's
//! `CustomisationScreen` (`ui/screens/gesture/`): sections split by hairline
//! rules, each a dark card with a live preview peeking up from its bottom
//! right — sideways-paged style cards (`StylePagerSection`), effect cards with
//! a switch in the corner (`EffectCard`) and slim slider cards under them
//! (`CustomiseSliderCard`).
//!
//! Sections (Android order): Theme (desktop: accent / pure black, where
//! Android has app icons), Font, Cover rounding, Playlist styles, Player
//! styles, Home styles, Blur, Element blur, Animation, Lyrics animation.
//! Phone-only sections (app icons, top / bottom bar, swipe gestures) are left
//! out.
//!
//! The playlist and home styles chosen here are pushed once per frame by
//! [`begin_frame`] (from `player_styles::begin_frame`), so `pages/detail.rs`
//! and `pages/home.rs` read them without new arguments.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, LazyLock};

use egui::emath::TSTransform;
use egui::{Align2, Color32, CornerRadius, FontId, Mesh, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, UiBuilder, pos2, vec2};
use mochy_core::player_look::PlayerStyle;
use mochy_core::settings::{
    self as cs, AppSettings, BlurQuality, HomeStyle, LyricsMotionStyle, PlaylistStyle, ANIMATION_SPEEDS, BLUR_STRENGTH_MAX, BLUR_STRENGTH_MIN,
    COVER_RADIUS_DEFAULT, COVER_RADIUS_MAX, DEFAULT_BLUR_STRENGTH,
};
use mochy_lyrics::{LyricLine, LyricWord, Lyrics, SyncKind};

use crate::ui::controls;
use crate::ui::i18n::tr;
use crate::ui::lyrics_view::{LyricsState, LyricsView};
use crate::ui::{fonts, settings_search as search, theme};
use crate::widgets::icons::{self, Icon};
use crate::widgets::{TEXT, TEXT_DIM, lerp_color};

// ---------------------------------------------------------------------------
// Styles read by the pages
// ---------------------------------------------------------------------------

static PLAYLIST: AtomicU8 = AtomicU8::new(1); // Classic
static HOME: AtomicU8 = AtomicU8::new(0); // Mochyy

/// Push this frame's page styles (called from `player_styles::begin_frame`).
/// Screenshot automation: `MOCHY_SHOTS_PLAYLIST_STYLE=flow|classic|minimal`,
/// `MOCHY_SHOTS_HOME_STYLE=mochyy|listen_now|hop_in` override them.
pub fn begin_frame(s: &AppSettings) {
    static SHOTS: std::sync::OnceLock<(Option<PlaylistStyle>, Option<HomeStyle>)> = std::sync::OnceLock::new();
    let (shot_pl, shot_home) = *SHOTS.get_or_init(|| {
        let shots = std::env::var_os("MOCHY_SHOTS").is_some();
        let env = |k: &str| shots.then(|| std::env::var(k).ok()).flatten();
        (
            env("MOCHY_SHOTS_PLAYLIST_STYLE").and_then(|v| PlaylistStyle::ALL.into_iter().find(|p| style_key(p) == v)),
            env("MOCHY_SHOTS_HOME_STYLE").and_then(|v| HomeStyle::ALL.into_iter().find(|h| style_key(h) == v)),
        )
    });
    let pl = shot_pl.unwrap_or(s.appearance.playlist_style);
    let home = shot_home.unwrap_or(s.appearance.home_style);
    PLAYLIST.store(PlaylistStyle::ALL.iter().position(|p| *p == pl).unwrap_or(1) as u8, Ordering::Relaxed);
    HOME.store(HomeStyle::ALL.iter().position(|h| *h == home).unwrap_or(0) as u8, Ordering::Relaxed);
}

/// The serde name of a style (`"listen_now"`).
fn style_key<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v).ok().and_then(|j| j.as_str().map(str::to_owned)).unwrap_or_default()
}

/// Album / playlist header layout in use.
pub fn playlist_style() -> PlaylistStyle {
    PlaylistStyle::ALL.get(PLAYLIST.load(Ordering::Relaxed) as usize).copied().unwrap_or_default()
}

/// Top of Home in use.
pub fn home_style() -> HomeStyle {
    HomeStyle::ALL.get(HOME.load(Ordering::Relaxed) as usize).copied().unwrap_or_default()
}

pub fn playlist_style_name(p: PlaylistStyle) -> &'static str {
    tr(match p {
        PlaylistStyle::Flow => "Flow",
        PlaylistStyle::Classic => "Classic",
        PlaylistStyle::Minimal => "Minimal",
    })
}

pub fn home_style_name(h: HomeStyle) -> &'static str {
    match h {
        HomeStyle::Mochyy => "Mochyy",
        HomeStyle::ListenNow => tr("Listen now"),
        HomeStyle::HopIn => tr("Hop in"),
    }
}

pub fn lyrics_style_name(l: LyricsMotionStyle) -> &'static str {
    tr(match l {
        LyricsMotionStyle::Motion => "Style 1",
        LyricsMotionStyle::Legacy => "Style 2",
        LyricsMotionStyle::Boring => "Boring",
        LyricsMotionStyle::Plain => "Plain",
    })
}

// ---------------------------------------------------------------------------
// Look (Android `CustomisationCards.kt` / `CustomisationPreviews.kt`)
// ---------------------------------------------------------------------------

const CARD: Color32 = controls::BUBBLE;
const CARD_HOVER: Color32 = controls::BUBBLE_HOVER;
const ROW: Color32 = theme::ROW;
const FRAME: Color32 = Color32::from_rgb(0x2B, 0x2B, 0x2D);
const ART_TOP: Color32 = Color32::from_rgb(0x63, 0x63, 0x65);
const ART_BOTTOM: Color32 = Color32::from_rgb(0x3F, 0x3F, 0x41);
const ART_LIGHT: Color32 = Color32::from_rgb(0x7C, 0x7C, 0x7E);
const SWATCH: Color32 = Color32::from_rgb(0xD9, 0xD9, 0xD9);

fn ink() -> Color32 {
    Color32::from_white_alpha(235)
}
fn bone() -> Color32 {
    Color32::from_white_alpha(51)
}
fn bone_dim() -> Color32 {
    Color32::from_white_alpha(26)
}

const CARD_H: f32 = 190.0;
const CARD_R: f32 = 22.0;
const INSET: f32 = 22.0;
const PAGE_MAX_W: f32 = 760.0;
const PAGER_GAP: f32 = 14.0;
/// The accent swatches of the Theme card.
const ACCENTS: [u32; 8] = [0x8E8E8E, 0xF28BA8, 0xF2A46B, 0xF2D46B, 0x8FD98B, 0x6BBAF2, 0x8C9EF2, 0xB98CF2];

/// What the live previews draw with this frame.
#[derive(Clone, Copy)]
struct Env {
    /// Seconds (egui clock).
    t: f64,
    /// Motion on (the Animation switch).
    motion: bool,
    speed: f32,
    accent: Color32,
    /// Cover rounding, px.
    radius: f32,
}

// ---------------------------------------------------------------------------
// The page
// ---------------------------------------------------------------------------

/// Settings → Customisation (one call from `pages/settings.rs`).
pub fn page(ui: &mut Ui, s: &mut AppSettings) {
    s.appearance.sanitize();
    let env = Env {
        t: ui.input(|i| i.time),
        motion: s.player.animations,
        speed: s.appearance.animation_speed,
        accent: ui.visuals().selection.bg_fill,
        radius: s.appearance.thumbnail_corner_radius,
    };
    let w = ui.available_width().min(PAGE_MAX_W);
    ui.allocate_ui_with_layout(vec2(w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_max_width(w);
        ui.add_space(6.0);
        shots_scroll(ui, "theme");
        search::section(ui, "cust_theme", "theme accent colour color dynamic artwork pure black chủ đề màu nhấn", |ui| theme_section(ui, s, env));
        section(ui, "cust_font", "font typeface ttf otf import heading subheading global bold italic light phông chữ kiểu chữ", |ui| font_section(ui, s, env));
        section(ui, "cust_rounding", "cover rounding corner radius square rounded art bo góc ảnh bìa", |ui| rounding_section(ui, s));
        section(ui, "cust_playlist", "playlist styles flow classic minimal header album", |ui| playlist_section(ui, s, env));
        section(ui, "cust_player", "player styles flagship turntable click wheel bedside clock now playing", |ui| player_section(ui, s, env));
        section(ui, "cust_home", "home styles mochyy listen now hop in hero", |ui| home_section(ui, s, env));
        section(ui, "cust_blur", "blur glass frosted quality low high strength px", |ui| blur_section(ui, s, env));
        section(ui, "cust_element_blur", "element blur lyrics lines soft", |ui| element_blur_section(ui, s, env));
        section(ui, "cust_animation", "animation speed motion transitions off faster slower", |ui| animation_section(ui, s, env));
        section(ui, "cust_lyrics", "lyrics animation style 1 2 boring plain glow wave romanisation translation floating", |ui| lyrics_section(ui, s, env));
    });
}

/// One searchable section, below a hairline rule (Android `SectionRule`).
fn section(ui: &mut Ui, key: &str, keywords: &str, body: impl FnOnce(&mut Ui)) {
    search::section(ui, key, keywords, |ui| {
        rule(ui);
        shots_scroll(ui, key.trim_start_matches("cust_"));
        body(ui);
    });
}

fn rule(ui: &mut Ui) {
    ui.add_space(14.0);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, Color32::from_white_alpha(26)));
    ui.add_space(16.0);
}

/// Screenshot automation: `MOCHY_SHOTS_CUSTOMISE=<section>` scrolls there.
fn shots_scroll(ui: &mut Ui, key: &str) {
    if shots_target().as_deref() == Some(key) {
        ui.scroll_to_cursor(Some(egui::Align::TOP));
    }
}

fn shots_target() -> Option<String> {
    static T: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    T.get_or_init(|| std::env::var_os("MOCHY_SHOTS").and_then(|_| std::env::var("MOCHY_SHOTS_CUSTOMISE").ok())).clone()
}

// ---------------------------------------------------------------------------
// Theme (desktop; Android has app icons here)
// ---------------------------------------------------------------------------

fn theme_section(ui: &mut Ui, s: &mut AppSettings, env: Env) {
    let a = &mut s.appearance;
    let mut dynamic = a.dynamic_theme;
    let changed = !a.dynamic_theme || a.pure_black;
    let reset = effect_card(
        ui,
        "cust_theme_card",
        tr("Theme"),
        &mut dynamic,
        Some(changed),
        None,
        |p, f, _fill| theme_preview(p, f, env),
        |ui| caption(ui, tr("Accent from the artwork. Off, pick one below.")),
    );
    if reset {
        a.dynamic_theme = true;
        a.selected_theme_color = None;
        a.pure_black = false;
        dynamic = true;
    }
    a.dynamic_theme = dynamic;
    ui.add_space(11.0);
    panel(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            ui.label(egui::RichText::new(tr("Accent")).color(TEXT));
            ui.add_space(4.0);
            for c in ACCENTS {
                let col = rgb(c);
                let selected = !a.dynamic_theme && a.selected_theme_color == Some(c);
                if swatch(ui, col, selected).clicked() {
                    a.dynamic_theme = false;
                    a.selected_theme_color = Some(c);
                }
            }
            // A colour of one's own.
            let custom = a.selected_theme_color.filter(|c| !ACCENTS.contains(c));
            let mut rgb3 = custom.map_or([0x8E, 0x8E, 0x8E], |c| [(c >> 16) as u8, (c >> 8) as u8, c as u8]);
            if ui.color_edit_button_srgb(&mut rgb3).on_hover_text(tr("Custom accent color")).changed() {
                a.dynamic_theme = false;
                a.selected_theme_color = Some(((rgb3[0] as u32) << 16) | ((rgb3[1] as u32) << 8) | rgb3[2] as u32);
            }
        });
        controls::switch(ui, &mut a.pure_black, tr("Pure black background"));
    });
}

fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn swatch(ui: &mut Ui, col: Color32, selected: bool) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    let sel = anim(ui.ctx(), resp.id.with("sel"), selected, 0.18);
    let hover = anim(ui.ctx(), resp.id.with("hover"), resp.hovered(), 0.12);
    ui.painter().circle_filled(r.center(), 9.0 + hover * 1.0, col);
    if sel > 0.0 {
        ui.painter().circle_stroke(r.center(), 11.5, Stroke::new(2.0, Color32::from_white_alpha((sel * 230.0) as u8)));
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A mini player bar wearing the accent.
fn theme_preview(p: &Painter, f: Rect, env: Env) {
    let k = f.width() / 150.0;
    let x = f.left() + 12.0 * k;
    let art = Rect::from_min_size(pos2(x, f.top() + 14.0 * k), vec2(44.0, 44.0) * k);
    vgrad(p, art, lerp_color(env.accent, Color32::WHITE, 0.25), lerp_color(env.accent, Color32::BLACK, 0.45));
    bar(p, pos2(art.right() + 8.0 * k, art.top() + 10.0 * k), 50.0 * k, 5.0 * k, ink());
    bar(p, pos2(art.right() + 8.0 * k, art.top() + 21.0 * k), 34.0 * k, 4.0 * k, bone());
    // Seek line with the accent part moving along.
    let y = art.bottom() + 16.0 * k;
    let w = f.width() - 24.0 * k;
    let prog = if env.motion { ((env.t * 0.08) % 1.0) as f32 } else { 0.42 };
    bar(p, pos2(x, y), w, 3.0 * k, bone());
    bar(p, pos2(x, y), (w * prog).max(3.0 * k), 3.0 * k, env.accent);
    p.circle_filled(pos2(x + w * prog, y + 1.5 * k), 4.5 * k, Color32::WHITE);
    let cy = y + 24.0 * k;
    p.circle_filled(pos2(f.center().x - 30.0 * k, cy), 5.0 * k, bone());
    p.circle_filled(pos2(f.center().x, cy), 11.0 * k, env.accent);
    let tri = [pos2(f.center().x - 3.0 * k, cy - 5.0 * k), pos2(f.center().x + 5.0 * k, cy), pos2(f.center().x - 3.0 * k, cy + 5.0 * k)];
    p.add(Shape::convex_polygon(tri.to_vec(), theme::on_color(env.accent), Stroke::NONE));
    p.circle_filled(pos2(f.center().x + 30.0 * k, cy), 5.0 * k, bone());
    // An accent pill (a selected tab).
    bar(p, pos2(x, cy + 22.0 * k), 40.0 * k, 12.0 * k, env.accent.gamma_multiply(0.85));
    bar(p, pos2(x + 46.0 * k, cy + 22.0 * k), 34.0 * k, 12.0 * k, bone_dim());
}

// ---------------------------------------------------------------------------
// Font (Android `CustomisationFont.FontSection`)
// ---------------------------------------------------------------------------

fn font_section(ui: &mut Ui, s: &mut AppSettings, env: Env) {
    let id = ui.make_persistent_id("cust_font_open");
    // (`MOCHY_SHOTS_CUSTOMISE=font` shows it open.)
    let shots_open = shots_target().as_deref() == Some("font");
    let open: bool = ui.ctx().data(|d| d.get_temp(id)).unwrap_or(shots_open);
    let opts = fonts::options(&s.fonts);
    let global = opts.iter().find(|o| o.id == s.fonts.global.font_id).map(|o| o.name.clone()).unwrap_or_else(|| "Inter".into());
    let custom_roles = [mochy_core::fonts::FontRole::Heading, mochy_core::fonts::FontRole::Subheading].iter().any(|r| !s.fonts.role(*r).is_default_for(*r));
    let summary = if custom_roles { format!("{global} · {}", tr("custom roles")) } else { global };

    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 104.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        ui.ctx().data_mut(|d| d.insert_temp(id, !open));
    }
    if ui.is_rect_visible(rect) {
        let ctx = ui.ctx().clone();
        let hover = anim(&ctx, resp.id.with("hover"), resp.hovered(), 0.15);
        let press = anim(&ctx, resp.id.with("press"), resp.is_pointer_button_down_on(), 0.1);
        let turn = anim(&ctx, resp.id.with("open"), open, 0.22);
        let r = rect.shrink(press * 2.0);
        let p = ui.painter();
        p.rect_filled(r, CARD_R, lerp_color(CARD, CARD_HOVER, hover));
        // "Aa" in one font after another (Android `AnimatedFontSpecimen`).
        let spec = Rect::from_min_size(pos2(r.left() + INSET, r.center().y - 32.0), vec2(96.0, 64.0));
        let families: Vec<egui::FontFamily> = opts.iter().map(|o| theme::family(&ctx, &fonts::option_family(&o.id))).collect();
        specimen(ui, spec, &families, env);
        let p = ui.painter();
        let tx = spec.right() + 18.0;
        let max_w = (r.right() - 70.0 - tx).max(40.0);
        let title = crate::widgets::galley_trunc(ui, tr("Open font customizer"), theme::subheading(&ctx, 16.0), Color32::WHITE, max_w);
        p.galley(pos2(tx, r.center().y - 20.0), title, Color32::WHITE);
        let sub = crate::widgets::galley_trunc(ui, &summary, FontId::proportional(12.0), TEXT_DIM, max_w);
        p.galley(pos2(tx, r.center().y + 4.0), sub, TEXT_DIM);
        let c = pos2(r.right() - INSET - 17.0, r.center().y);
        p.circle_filled(c, 17.0, Color32::from_white_alpha(20));
        let chevron = Rect::from_center_size(c, vec2(16.0, 16.0));
        // The chevron turns down while the customizer is open.
        let painter = p.clone();
        let start = ui.ctx().graphics_mut(|g| g.entry(painter.layer_id()).next_idx());
        icons::paint(&painter, chevron, Icon::Forward, Color32::from_white_alpha(204));
        let rot = egui::emath::Rot2::from_angle(turn * std::f32::consts::FRAC_PI_2);
        let center = c.to_vec2();
        ui.ctx().graphics_mut(|g| {
            let list = g.entry(painter.layer_id());
            let end = list.next_idx();
            for i in start.0..end.0 {
                list.mutate_shape(egui::layers::ShapeIdx(i), |cs| rotate_shape(&mut cs.shape, rot, center));
            }
        });
    }
    controls::reveal(ui, "cust_font_body", open, |ui| {
        ui.add_space(11.0);
        panel(ui, |ui| crate::ui::fonts_ui::body(ui, s));
    });
}

/// Rotate a painted shape around `center` (paths and lines only — what the
/// icons are made of).
fn rotate_shape(shape: &mut Shape, rot: egui::emath::Rot2, center: egui::Vec2) {
    let f = |p: &mut Pos2| *p = (center + rot * (*p - center.to_pos2())).to_pos2();
    match shape {
        Shape::Vec(v) => v.iter_mut().for_each(|s| rotate_shape(s, rot, center)),
        Shape::LineSegment { points, .. } => points.iter_mut().for_each(f),
        Shape::Path(path) => path.points.iter_mut().for_each(f),
        Shape::Circle(c) => f(&mut c.center),
        _ => {}
    }
}

fn specimen(ui: &Ui, r: Rect, families: &[egui::FontFamily], env: Env) {
    if families.is_empty() {
        return;
    }
    const STEP: f64 = 1.8;
    const FADE: f64 = 0.32;
    let n = families.len();
    let (idx, phase) = if env.motion && n > 1 { (((env.t / STEP) as usize) % n, env.t % STEP) } else { (0, STEP) };
    let p = ui.painter().with_clip_rect(r.expand2(vec2(4.0, 2.0)).intersect(ui.clip_rect()));
    let draw = |fam: &egui::FontFamily, dy: f32, alpha: f32| {
        let g = p.layout_no_wrap("Aa".into(), FontId::new(50.0, fam.clone()), Color32::WHITE);
        let pos = pos2(r.left(), r.center().y - g.size().y / 2.0 + dy);
        p.galley(pos, g, Color32::WHITE.gamma_multiply(alpha));
    };
    if phase < FADE {
        let e = crate::ui::motion::fast_out_slow_in((phase / FADE) as f32);
        let prev = &families[(idx + n - 1) % n];
        draw(prev, -r.height() / 4.0 * e, 1.0 - e);
        draw(&families[idx], r.height() / 4.0 * (1.0 - e), e);
        crate::ui::pace::transition(ui.ctx());
    } else {
        draw(&families[idx], 0.0, 1.0);
        if env.motion && n > 1 {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(STEP - phase));
        }
    }
}

// ---------------------------------------------------------------------------
// Cover rounding (Android `CoverRoundingSection`)
// ---------------------------------------------------------------------------

fn rounding_section(ui: &mut Ui, s: &mut AppSettings) {
    let a = &mut s.appearance;
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 186.0), Sense::hover());
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    p.rect_filled(rect, CARD_R, CARD);
    rounding_swatch(&p, rect, a.thumbnail_corner_radius);
    let can_reset = (a.thumbnail_corner_radius - COVER_RADIUS_DEFAULT).abs() >= 0.5;
    if card_title(ui, rect, "cust_rounding_reset", tr("Cover rounding"), Some(can_reset)) {
        a.thumbnail_corner_radius = COVER_RADIUS_DEFAULT;
    }
    let value = format!("{}px", a.thumbnail_corner_radius.round() as i32);
    p.text(pos2(rect.left() + INSET, rect.bottom() - 24.0), Align2::LEFT_BOTTOM, value, theme::heading(ui.ctx(), 32.0), Color32::WHITE);
    ui.add_space(11.0);
    if let Some(f) = slider_card(ui, "cust_rounding_slider", tr("customize it"), None, tr("square"), tr("more rounded"), a.thumbnail_corner_radius / COVER_RADIUS_MAX, true) {
        a.thumbnail_corner_radius = (f * COVER_RADIUS_MAX).round();
    }
}

/// The big cover corner tucked into the card's top right, with the white arc
/// hugging its bend (Android `RoundingSwatch`).
fn rounding_swatch(p: &Painter, card: Rect, radius: f32) {
    // Drawn bigger than a cover, so the bend reads at a glance.
    let r = (radius * 1.4).clamp(0.0, 45.0);
    let left = card.right() - 146.0;
    let bottom = card.top() + 135.0;
    let mut pts = vec![pos2(left, card.top()), pos2(card.right() - CARD_R, card.top())];
    arc(&mut pts, pos2(card.right() - CARD_R, card.top() + CARD_R), CARD_R, -90.0, 0.0);
    pts.push(pos2(card.right(), bottom));
    if r > 0.5 {
        arc(&mut pts, pos2(left + r, bottom - r), r, 90.0, 180.0);
    } else {
        pts.push(pos2(left, bottom));
    }
    p.add(Shape::convex_polygon(pts, SWATCH, Stroke::NONE));

    let gap = 19.0;
    let tail = 12.0;
    let arc_r = r + gap;
    let x = left - gap;
    let y = bottom + gap;
    let mut line = vec![pos2(x, y - arc_r - tail), pos2(x, y - arc_r)];
    arc(&mut line, pos2(x + arc_r, y - arc_r), arc_r, 180.0, 90.0);
    line.push(pos2(x + arc_r + tail, y));
    let stroke = Stroke::new(4.5, Color32::WHITE);
    p.circle_filled(line[0], 2.25, Color32::WHITE);
    p.circle_filled(*line.last().unwrap_or(&line[0]), 2.25, Color32::WHITE);
    p.add(Shape::line(line, stroke));
}

/// Points along a circle from `a0` to `a1` degrees (y down: 90° is straight down).
fn arc(out: &mut Vec<Pos2>, c: Pos2, r: f32, a0: f32, a1: f32) {
    let n = ((a1 - a0).abs() / 6.0).ceil().max(2.0) as usize;
    for i in 0..=n {
        let a = (a0 + (a1 - a0) * i as f32 / n as f32).to_radians();
        out.push(c + vec2(a.cos(), a.sin()) * r);
    }
}

// ---------------------------------------------------------------------------
// Style pagers (playlist / player / home / lyrics)
// ---------------------------------------------------------------------------

fn playlist_section(ui: &mut Ui, s: &mut AppSettings, env: Env) {
    let sel = s.appearance.playlist_style;
    let picked = style_pager(ui, "cust_playlist_pager", tr("Playlist styles"), &PlaylistStyle::ALL, sel, |p| playlist_style_name(p).to_owned(), |ui, p, f, _, st| {
        let _ = ui;
        playlist_preview(p, f, st, env)
    });
    if let Some(p) = picked {
        s.appearance.playlist_style = p;
    }
}

fn player_section(ui: &mut Ui, s: &mut AppSettings, env: Env) {
    let sel = s.player.style;
    let look = s.player.clone();
    let picked = style_pager(ui, "cust_player_pager", tr("Player styles"), &PlayerStyle::ALL, sel, |p| crate::pages::player_styles::style_name(p).to_owned(), |ui, p, f, _, st| {
        let _ = ui;
        player_preview(p, f, st, &look, env)
    });
    if let Some(p) = picked {
        s.player.style = p;
    }
    caption(ui, tr("Backgrounds, covers and the rest are in Settings → Now playing."));
}

fn home_section(ui: &mut Ui, s: &mut AppSettings, env: Env) {
    let sel = s.appearance.home_style;
    let picked = style_pager(ui, "cust_home_pager", tr("Home styles"), &HomeStyle::ALL, sel, |h| home_style_name(h).to_owned(), |ui, p, f, _, st| {
        let _ = ui;
        home_preview(p, f, st, env)
    });
    if let Some(h) = picked {
        s.appearance.home_style = h;
    }
}

fn lyrics_section(ui: &mut Ui, s: &mut AppSettings, env: Env) {
    let x = &s.lyrics.extras;
    let sel = x.motion_style;
    let opts = PreviewOpts { blur: x.blur_inactive, translate: x.translate_auto };
    let picked = style_pager(ui, "cust_lyrics_pager", tr("Lyrics animation"), &LyricsMotionStyle::ALL, sel, |l| lyrics_style_name(l).to_owned(), |ui, _p, f, clip, st| {
        lyrics_preview(ui, f, clip, st, opts, env)
    });
    if let Some(l) = picked {
        s.lyrics.extras.motion_style = l;
    }
    ui.add_space(11.0);
    panel(ui, |ui| {
        let x = &mut s.lyrics.extras;
        toggle_row(ui, &mut x.romanize, true, tr("Romanization"), tr("Readings for Japanese, Korean, Chinese, Hindi and Cyrillic lyrics"));
        let rom = x.romanize;
        toggle_row(ui, &mut x.romanize_as_main, rom, tr("Show the romanization as the line, original underneath"), "");
        toggle_row(ui, &mut x.translate_auto, true, tr("Translation"), tr("Translates every song's lyrics as it plays"));
        toggle_row(ui, &mut s.lyrics.floating.enabled, true, tr("Floating lyrics"), tr("Lyrics over your other windows, on the desktop"));
    });
}

/// A switch row with a line under it (Android `LabToggleRow`).
fn toggle_row(ui: &mut Ui, on: &mut bool, enabled: bool, title: &str, sub: &str) {
    ui.add_enabled_ui(enabled, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        controls::switch(ui, on, egui::RichText::new(title).color(TEXT));
        if !sub.is_empty() {
            let c = if enabled { TEXT_DIM } else { TEXT_DIM.gamma_multiply(0.6) };
            ui.label(egui::RichText::new(sub).size(12.0).color(c));
        }
    });
}

/// Card width and how far the row scrolls, for `n` cards in `avail` px:
/// all side by side when each can be at least 300 px wide, else one big card
/// with the next peeking in from the right.
fn pager_layout(avail: f32, n: usize) -> (f32, f32) {
    let n_f = n.max(1) as f32;
    let fit = (avail - PAGER_GAP * (n_f - 1.0)) / n_f;
    let card_w = if fit >= 300.0 { fit.min(460.0) } else { (avail - 56.0).clamp(240.0, 440.0).min(avail.max(1.0)) };
    let content = card_w * n_f + PAGER_GAP * (n_f - 1.0);
    (card_w, (content - avail).max(0.0))
}

/// The resting place nearest to `x` (a card's left edge, the last one at the end).
fn snap(x: f32, step: f32, n: usize, max: f32) -> f32 {
    (0..n.max(1)).map(|i| (i as f32 * step).min(max)).min_by(|a, b| (a - x).abs().total_cmp(&(b - x).abs())).unwrap_or(0.0)
}

#[derive(Clone, Copy, Default)]
struct PagerState {
    scroll: f32,
    target: f32,
    init: bool,
}

/// A row of style cards to page through sideways (drag, sideways scroll, or
/// the arrows); clicking a card puts it to use and outlines it (Android
/// `StylePagerSection`). Returns the style clicked.
#[allow(clippy::too_many_arguments)]
fn style_pager<T: Copy + PartialEq>(
    ui: &mut Ui,
    salt: &str,
    category: &str,
    styles: &[T],
    selected: T,
    name: impl Fn(T) -> String,
    mut preview: impl FnMut(&mut Ui, &Painter, Rect, Rect, T),
) -> Option<T> {
    let id = ui.make_persistent_id(salt);
    let avail = ui.available_width();
    let n = styles.len();
    let (card_w, max) = pager_layout(avail, n);
    let step = card_w + PAGER_GAP;
    let sel_idx = styles.iter().position(|s| *s == selected).unwrap_or(0);
    let mut st: PagerState = ui.ctx().data(|d| d.get_temp(id)).unwrap_or_default();
    if !st.init {
        st.init = true;
        st.target = snap(sel_idx as f32 * step, step, n, max);
        st.scroll = st.target;
    }
    let (strip, resp) = ui.allocate_exact_size(vec2(avail, CARD_H), if max > 0.0 { Sense::drag() } else { Sense::hover() });
    let motion = crate::ui::motion::enabled();
    if resp.dragged() {
        st.scroll = (st.scroll - resp.drag_delta().x).clamp(-40.0, max + 40.0);
        st.target = st.scroll;
    }
    if resp.drag_stopped() {
        let v = ui.input(|i| i.pointer.velocity().x);
        st.target = snap(st.scroll - v * 0.18, step, n, max);
    }
    if max > 0.0 && ui.rect_contains_pointer(strip) {
        let dx = ui.input(|i| i.smooth_scroll_delta.x);
        if dx != 0.0 {
            st.target = (st.target - dx).clamp(0.0, max);
            st.scroll = st.target;
            ui.input_mut(|i| i.smooth_scroll_delta.x = 0.0);
        }
    }
    st.target = st.target.clamp(0.0, max);
    if !resp.dragged() {
        if motion {
            let dt = ui.input(|i| i.stable_dt).clamp(0.0, 0.1);
            st.scroll += (st.target - st.scroll) * (1.0 - (-dt * 14.0).exp());
            if (st.target - st.scroll).abs() < 0.3 {
                st.scroll = st.target;
            } else {
                crate::ui::pace::transition(ui.ctx());
            }
        } else {
            st.scroll = st.target;
        }
    }

    let mut picked = None;
    let clip = strip.expand2(vec2(0.0, 3.0)).intersect(ui.clip_rect());
    for (i, &style) in styles.iter().enumerate() {
        let x = strip.left() + i as f32 * step - st.scroll;
        let rect = Rect::from_min_size(pos2(x, strip.top()), vec2(card_w, CARD_H));
        if !rect.intersects(clip) {
            continue;
        }
        let cid = id.with(i);
        let hit = ui.interact(rect.intersect(strip), cid, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        if hit.clicked() {
            if style != selected {
                picked = Some(style);
            }
            st.target = snap(i as f32 * step, step, n, max);
        }
        if !ui.is_rect_visible(rect) {
            continue;
        }
        let ctx = ui.ctx().clone();
        let hover = anim(&ctx, cid.with("hover"), hit.hovered(), 0.15);
        let press = anim(&ctx, cid.with("press"), hit.is_pointer_button_down_on(), 0.1);
        let ring = anim(&ctx, cid.with("sel"), style == selected || picked == Some(style), 0.22);
        let r = rect.shrink(press * 0.015 * card_w);
        let fill = lerp_color(CARD, CARD_HOVER, hover);
        let p = ui.painter().with_clip_rect(clip);
        p.rect_filled(r, CARD_R, fill);
        let pw = preview_width(card_w);
        let frame = Rect::from_min_max(pos2(r.right() - 18.0 - pw, r.top() + 23.0), pos2(r.right() - 18.0, r.bottom()));
        let fclip = frame.intersect(clip);
        let fp = p.with_clip_rect(fclip);
        fp.rect_filled(frame, CornerRadius { nw: 15, ne: 15, sw: 0, se: 0 }, FRAME);
        preview(ui, &fp, frame, fclip, style);
        sinking_foot(&fp, frame, fill);
        p.text(r.left_top() + vec2(INSET, INSET), Align2::LEFT_TOP, category, theme::subheading(&ctx, 15.0), Color32::from_white_alpha(230));
        let max_w = (frame.left() - r.left() - INSET - 10.0).max(30.0);
        let title = fit_text(&p, &name(style), &ctx, 32.0, 18.0, max_w);
        p.galley(pos2(r.left() + INSET, r.bottom() - 24.0 - title.size().y), title, Color32::WHITE);
        if ring > 0.0 {
            p.rect_stroke(r, CARD_R, Stroke::new(2.0, Color32::from_white_alpha((ring * 230.0) as u8)), egui::StrokeKind::Inside);
        }
    }

    // Caption + arrows under the row.
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let text = if max > 0.0 { tr("drag or scroll sideways, then click one to use it") } else { tr("click one to use it") };
        ui.label(egui::RichText::new(text).size(11.0).color(Color32::from_white_alpha(115)));
        if max > 0.0 {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if round_button(ui, Icon::Forward, st.target < max - 0.5).clicked() {
                    st.target = snap(st.target + step, step, n, max);
                }
                if round_button(ui, Icon::Back, st.target > 0.5).clicked() {
                    st.target = snap(st.target - step, step, n, max);
                }
            });
        }
    });
    ui.ctx().data_mut(|d| d.insert_temp(id, st));
    picked
}

fn preview_width(card_w: f32) -> f32 {
    (card_w * 0.42).clamp(116.0, 168.0)
}

fn round_button(ui: &mut Ui, icon: Icon, enabled: bool) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), if enabled { Sense::click() } else { Sense::hover() });
    let hover = anim(ui.ctx(), resp.id.with("hover"), resp.hovered() && enabled, 0.12);
    ui.painter().circle_filled(r.center(), 14.0, lerp_color(Color32::from_white_alpha(14), Color32::from_white_alpha(34), hover));
    let col = if enabled { Color32::from_white_alpha(210) } else { Color32::from_white_alpha(60) };
    icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(14.0, 14.0)), icon, col);
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

/// A long name shrinks to fit beside the preview instead of breaking.
fn fit_text(p: &Painter, text: &str, ctx: &egui::Context, max_size: f32, min_size: f32, max_w: f32) -> Arc<egui::Galley> {
    let mut size = max_size;
    loop {
        let g = p.layout_no_wrap(text.to_owned(), theme::heading(ctx, size), Color32::WHITE);
        if g.size().x <= max_w || size <= min_size {
            return g;
        }
        size -= 2.0;
    }
}

/// The preview frame sinks into the card at its foot.
fn sinking_foot(p: &Painter, frame: Rect, card: Color32) {
    let top = frame.top() + frame.height() * 0.72;
    vgrad(p, Rect::from_min_max(pos2(frame.left(), top), frame.max), Color32::TRANSPARENT, card);
}

// ---- playlist previews ------------------------------------------------------

/// The real cover rounding shrunk to the preview's size (Android `scaledRadius`).
fn scaled_radius(radius: f32, scale: f32) -> f32 {
    (radius * 1.4 * scale).clamp(0.0, 14.0)
}

fn playlist_preview(p: &Painter, f: Rect, style: PlaylistStyle, env: Env) {
    let k = f.width() / 150.0;
    let x = f.left() + 12.0 * k;
    let rows_from = |p: &Painter, mut y: f32, n: usize| {
        for _ in 0..n {
            track_row(p, pos2(x, y), k, env.radius);
            y += 21.0 * k;
        }
    };
    match style {
        PlaylistStyle::Flow => {
            // The cover across the top, fading into the page, the title on its foot.
            let band = Rect::from_min_size(f.min, vec2(f.width(), 78.0 * k));
            p.rect_filled(band, CornerRadius { nw: 15, ne: 15, sw: 0, se: 0 }, ART_TOP);
            vgrad(p, Rect::from_min_max(pos2(band.left(), band.top() + 20.0 * k), band.max), ART_TOP, ART_BOTTOM);
            vgrad(p, Rect::from_min_max(pos2(band.left(), band.bottom() - 26.0 * k), band.max), Color32::TRANSPARENT, FRAME);
            title_bars(p, pos2(x, band.bottom() - 30.0 * k), k);
            buttons(p, pos2(x, band.bottom() + 6.0 * k), k);
            rows_from(p, band.bottom() + 26.0 * k, 3);
        }
        PlaylistStyle::Classic => {
            let art = Rect::from_min_size(pos2(x, f.top() + 14.0 * k), vec2(54.0, 54.0) * k);
            p.rect_filled(art, scaled_radius(env.radius, 0.5), ART_LIGHT);
            let tx = art.right() + 9.0 * k;
            bar(p, pos2(tx, art.top() + 6.0 * k), 24.0 * k, 3.5 * k, bone_dim());
            bar(p, pos2(tx, art.top() + 15.0 * k), 52.0 * k, 7.0 * k, ink());
            bar(p, pos2(tx, art.top() + 27.0 * k), 36.0 * k, 3.5 * k, bone());
            buttons(p, pos2(tx, art.top() + 38.0 * k), k * 0.85);
            rows_from(p, art.bottom() + 14.0 * k, 4);
        }
        PlaylistStyle::Minimal => {
            // No cover: the theme colour washes down from the top.
            let wash = Rect::from_min_size(f.min, vec2(f.width(), 70.0 * k));
            vgrad(p, wash, env.accent.gamma_multiply(0.45), Color32::TRANSPARENT);
            bar(p, pos2(x, f.top() + 18.0 * k), 64.0 * k, 8.0 * k, ink());
            bar(p, pos2(x, f.top() + 31.0 * k), 34.0 * k, 4.0 * k, bone());
            buttons(p, pos2(x, f.top() + 42.0 * k), k);
            rows_from(p, f.top() + 64.0 * k, 4);
        }
    }
}

/// Play pill + two round buttons.
fn buttons(p: &Painter, at: Pos2, k: f32) {
    bar(p, at, 30.0 * k, 11.0 * k, ink());
    p.circle_filled(at + vec2(39.0, 5.5) * k, 5.5 * k, bone());
    p.circle_filled(at + vec2(53.0, 5.5) * k, 5.5 * k, bone());
}

fn track_row(p: &Painter, at: Pos2, k: f32, radius: f32) {
    p.rect_filled(Rect::from_min_size(at, vec2(16.0, 16.0) * k), scaled_radius(radius, 0.25), bone());
    bar(p, at + vec2(22.0, 3.0) * k, 52.0 * k, 4.0 * k, ink());
    bar(p, at + vec2(22.0, 10.0) * k, 32.0 * k, 3.0 * k, bone_dim());
}

/// A title and the line under it.
fn title_bars(p: &Painter, at: Pos2, k: f32) {
    bar(p, at, 46.0 * k, 5.0 * k, ink());
    bar(p, at + vec2(0.0, 9.0 * k), 32.0 * k, 4.5 * k, ink());
}

// ---- player previews ----------------------------------------------------------

fn player_preview(p: &Painter, f: Rect, style: PlayerStyle, look: &mochy_core::player_look::PlayerLook, env: Env) {
    let k = f.width() / 150.0;
    let spin = if env.motion && look.spin_records { (env.t * 0.9) as f32 } else { 0.4 };
    match style {
        PlayerStyle::Flagship => {
            // Cover on the left, the song under it, lyrics beside it.
            let tint = Rect::from_min_size(f.min, vec2(f.width(), f.height()));
            vgrad(p, Rect::from_min_max(pos2(tint.left(), tint.top() + 15.0), tint.max), Color32::from_rgb(0x4A, 0x40, 0x48), FRAME);
            let art = Rect::from_min_size(pos2(f.left() + 12.0 * k, f.top() + 16.0 * k), vec2(64.0, 64.0) * k);
            p.rect_filled(art.translate(vec2(0.0, 3.0 * k)), (look.artwork_radius * 0.3).clamp(0.0, 12.0), Color32::from_black_alpha(60));
            vgrad_rounded(p, art, (look.artwork_radius * 0.3).clamp(0.0, 12.0), ART_LIGHT);
            bar(p, pos2(art.left(), art.bottom() + 8.0 * k), 44.0 * k, 5.0 * k, ink());
            bar(p, pos2(art.left(), art.bottom() + 17.0 * k), 30.0 * k, 4.0 * k, bone());
            let prog = if env.motion { ((env.t * 0.06) % 1.0) as f32 } else { 0.35 };
            bar(p, pos2(art.left(), art.bottom() + 28.0 * k), art.width(), 2.5 * k, bone());
            bar(p, pos2(art.left(), art.bottom() + 28.0 * k), (art.width() * prog).max(2.5 * k), 2.5 * k, ink());
            let cy = art.bottom() + 42.0 * k;
            for (dx, r, c) in [(-18.0, 4.0, bone()), (0.0, 7.0, ink()), (18.0, 4.0, bone())] {
                p.circle_filled(pos2(art.center().x + dx * k, cy), r * k, c);
            }
            let lx = art.right() + 12.0 * k;
            for (i, w) in [40.0, 50.0, 44.0, 30.0, 44.0].into_iter().enumerate() {
                let c = if i == 1 { ink() } else { bone_dim() };
                bar(p, pos2(lx, f.top() + (22.0 + i as f32 * 13.0) * k), w * k, 6.0 * k, c);
            }
        }
        PlayerStyle::Turntable => {
            let c = pos2(f.left() + 62.0 * k, f.top() + 60.0 * k);
            p.circle_filled(c + vec2(0.0, 3.0 * k), 46.0 * k, Color32::from_black_alpha(70));
            p.circle_filled(c, 46.0 * k, Color32::from_rgb(0x15, 0x15, 0x17));
            for g in [38.0, 31.0, 24.0] {
                p.circle_stroke(c, g * k, Stroke::new(0.8, Color32::from_white_alpha(18)));
            }
            // The sheen turns with the record.
            for d in [0.0f32, std::f32::consts::PI] {
                let a = spin + d;
                p.line_segment([c + vec2(a.cos(), a.sin()) * 18.0 * k, c + vec2(a.cos(), a.sin()) * 42.0 * k], Stroke::new(2.0 * k, Color32::from_white_alpha(22)));
            }
            p.circle_filled(c, 14.0 * k, ART_LIGHT);
            p.circle_filled(c, 2.0 * k, FRAME);
            let pivot = pos2(f.right() - 22.0 * k, f.top() + 16.0 * k);
            p.circle_filled(pivot, 5.0 * k, bone());
            p.line_segment([pivot, c + vec2(26.0, 18.0) * k], Stroke::new(3.0 * k, ink()));
            bar(p, pos2(f.left() + 16.0 * k, f.top() + 116.0 * k), 50.0 * k, 5.0 * k, ink());
            bar(p, pos2(f.left() + 16.0 * k, f.top() + 125.0 * k), 34.0 * k, 4.0 * k, bone());
        }
        PlayerStyle::ClickWheel => {
            let (body_c, wheel_c) = match look.wheel_theme {
                mochy_core::player_look::WheelTheme::Silver => (Color32::from_gray(0xD9), Color32::WHITE),
                mochy_core::player_look::WheelTheme::Black => (Color32::from_gray(0x2A), Color32::from_gray(0x50)),
                mochy_core::player_look::WheelTheme::TrueDark => (Color32::from_gray(0x10), Color32::from_gray(0x2C)),
                mochy_core::player_look::WheelTheme::Red => (Color32::from_rgb(0xC8, 0x2A, 0x2E), Color32::from_gray(0xF0)),
            };
            let body = Rect::from_center_size(pos2(f.center().x, f.top() + 72.0 * k), vec2(70.0, 124.0) * k);
            p.rect_filled(body, 10.0 * k, body_c);
            let screen = Rect::from_min_size(body.min + vec2(7.0, 8.0) * k, vec2(56.0, 44.0) * k);
            p.rect_filled(screen, 4.0 * k, Color32::from_white_alpha(225));
            let prog = if env.motion { ((env.t * 0.06) % 1.0) as f32 } else { 0.35 };
            bar(p, screen.min + vec2(6.0, 9.0) * k, 30.0 * k, 4.0 * k, Color32::from_gray(0x50));
            bar(p, screen.min + vec2(6.0, 17.0) * k, 20.0 * k, 3.0 * k, Color32::from_gray(0x90));
            bar(p, screen.min + vec2(6.0, 34.0) * k, 44.0 * k, 3.0 * k, Color32::from_gray(0xB0));
            bar(p, screen.min + vec2(6.0, 34.0) * k, (44.0 * prog).max(3.0) * k, 3.0 * k, Color32::from_gray(0x40));
            let wc = pos2(body.center().x, body.bottom() - 34.0 * k);
            p.circle_filled(wc, 25.0 * k, wheel_c);
            p.circle_filled(wc, 9.0 * k, body_c.gamma_multiply(0.9));
        }
        PlayerStyle::Bedside => {
            p.rect_filled(f, CornerRadius { nw: 15, ne: 15, sw: 0, se: 0 }, Color32::BLACK);
            let now = crate::pages::player_styles::clock::now();
            let time = format!("{}:{:02}", now.hours_text(look.bedside_24h), now.minute);
            let ink_c = if look.bedside_warm { Color32::from_rgb(0xE8, 0xD8, 0xC8) } else { Color32::from_gray(0xD8) };
            p.text(pos2(f.center().x, f.top() + 26.0 * k), Align2::CENTER_CENTER, format!("{:02}/{:02}", now.day, now.month), FontId::proportional(10.0 * k), Color32::from_gray(0x70));
            p.text(pos2(f.center().x, f.top() + 62.0 * k), Align2::CENTER_CENTER, time, FontId::proportional(40.0 * k), ink_c);
            let art = Rect::from_min_size(pos2(f.left() + 16.0 * k, f.top() + 100.0 * k), vec2(24.0, 24.0) * k);
            p.rect_filled(art, 4.0 * k, Color32::from_gray(0x40));
            bar(p, pos2(art.right() + 8.0 * k, art.top() + 5.0 * k), 50.0 * k, 4.5 * k, Color32::from_gray(0x80));
            bar(p, pos2(art.right() + 8.0 * k, art.top() + 14.0 * k), 32.0 * k, 3.5 * k, Color32::from_gray(0x50));
        }
    }
}

// ---- home previews ----------------------------------------------------------------

fn home_preview(p: &Painter, f: Rect, style: HomeStyle, env: Env) {
    let k = f.width() / 150.0;
    let x = f.left() + 10.0 * k;
    let inner = f.width() - 20.0 * k;
    let shelf = |p: &Painter, y: f32| {
        bar(p, pos2(x, y), 44.0 * k, 5.0 * k, ink());
        for i in 0..4 {
            p.rect_filled(Rect::from_min_size(pos2(x + i as f32 * 40.0 * k, y + 11.0 * k), vec2(34.0, 34.0) * k), scaled_radius(env.radius, 0.35), bone());
        }
    };
    // The greeting.
    bar(p, pos2(x, f.top() + 14.0 * k), 62.0 * k, 7.0 * k, ink());
    match style {
        HomeStyle::Mochyy => {
            // Radio card (a turning record) + recommendations card.
            let top = f.top() + 30.0 * k;
            let w = (inner - 6.0 * k) / 2.0;
            let radio = Rect::from_min_size(pos2(x, top), vec2(w, 62.0 * k));
            let recs = Rect::from_min_size(pos2(x + w + 6.0 * k, top), vec2(w, 62.0 * k));
            p.rect_filled(radio, 8.0 * k, lerp_color(env.accent, FRAME, 0.55));
            let c = pos2(radio.center().x, radio.center().y - 4.0 * k);
            p.circle_filled(c, 20.0 * k, Color32::from_rgb(0x15, 0x15, 0x17));
            let a = if env.motion { (env.t * 0.9) as f32 } else { 0.4 };
            p.line_segment([c + vec2(a.cos(), a.sin()) * 8.0 * k, c + vec2(a.cos(), a.sin()) * 18.0 * k], Stroke::new(1.5 * k, Color32::from_white_alpha(30)));
            p.circle_filled(c, 6.0 * k, ART_LIGHT);
            bar(p, pos2(radio.left() + 6.0 * k, radio.bottom() - 9.0 * k), 30.0 * k, 3.5 * k, ink());
            vgrad_rounded(p, recs, 8.0 * k, ART_TOP);
            bar(p, pos2(recs.left() + 6.0 * k, recs.bottom() - 16.0 * k), 34.0 * k, 4.5 * k, ink());
            bar(p, pos2(recs.left() + 6.0 * k, recs.bottom() - 9.0 * k), 22.0 * k, 3.5 * k, bone());
            shelf(p, radio.bottom() + 12.0 * k);
        }
        HomeStyle::ListenNow => {
            bar(p, pos2(x, f.top() + 30.0 * k), 48.0 * k, 5.0 * k, bone());
            let col_w = (inner - 8.0 * k) / 2.0;
            for i in 0..6 {
                let (cx, cy) = ((i % 2) as f32 * (col_w + 8.0 * k), (i / 2) as f32 * 20.0 * k);
                let at = pos2(x + cx, f.top() + 42.0 * k + cy);
                p.rect_filled(Rect::from_min_size(at, vec2(15.0, 15.0) * k), scaled_radius(env.radius, 0.2), bone());
                bar(p, at + vec2(20.0, 3.0) * k, (col_w / k - 26.0) * k, 3.5 * k, ink());
                bar(p, at + vec2(20.0, 9.5) * k, 22.0 * k, 3.0 * k, bone_dim());
            }
            shelf(p, f.top() + 108.0 * k);
        }
        HomeStyle::HopIn => {
            bar(p, pos2(x, f.top() + 30.0 * k), 34.0 * k, 5.0 * k, bone());
            let tile_w = (inner - 6.0 * k) / 2.0;
            for i in 0..4 {
                let at = pos2(x + (i % 2) as f32 * (tile_w + 6.0 * k), f.top() + 42.0 * k + (i / 2) as f32 * 30.0 * k);
                let tile = Rect::from_min_size(at, vec2(tile_w, 24.0 * k));
                let rr = scaled_radius(env.radius, 0.25);
                p.rect_filled(tile, rr, bone_dim());
                p.rect_filled(Rect::from_min_size(at, vec2(24.0, 24.0) * k), CornerRadius { nw: rr as u8, sw: rr as u8, ne: 0, se: 0 }, bone());
                bar(p, at + vec2(29.0, 7.0) * k, 26.0 * k, 3.5 * k, ink());
                bar(p, at + vec2(29.0, 14.0) * k, 16.0 * k, 3.0 * k, bone_dim());
            }
            shelf(p, f.top() + 108.0 * k);
        }
    }
}

// ---- lyrics previews --------------------------------------------------------------

#[derive(Clone, Copy)]
struct PreviewOpts {
    blur: bool,
    translate: bool,
}

/// Lines from the Android design, timed word by word so every style has
/// something to sing (`PreviewLyrics`).
static PREVIEW_LYRICS: LazyLock<LyricsState> = LazyLock::new(|| {
    let line = |start: f64, end: f64, text: &str, agent: &str| {
        let words: Vec<&str> = text.split(' ').collect();
        let each = (end - start) / words.len() as f64;
        LyricLine {
            time: start,
            text: text.into(),
            words: words.iter().enumerate().map(|(i, w)| LyricWord { start: start + each * i as f64, end: start + each * (i + 1) as f64, text: (*w).into() }).collect(),
            bg: false,
            agent: Some(agent.into()),
        }
    };
    LyricsState::Loaded(Lyrics {
        provider: String::new(),
        sync: SyncKind::Word,
        lines: vec![
            line(0.0, 1.6, "if i am a stone", "v1"),
            line(1.7, 3.7, "would you still love me?", "v1"),
            // The answer comes from the other side, like a duet.
            line(3.9, 6.4, "of course, what do you mean my love", "v2"),
        ],
        plain: None,
    })
});

const LYRICS_LOOP: f64 = 7.4;
const LYRICS_SCALE: f32 = 0.5;

thread_local! {
    /// One real lyrics view per style card, with the loop position it last drew.
    static LYRIC_VIEWS: RefCell<HashMap<usize, (LyricsView, f64)>> = RefCell::new(HashMap::new());
}

/// The real lyrics view drawn small, singing on a loop in `style` (Android
/// `LyricsStylePreview`): drawn at twice the size into a virtual rect, then
/// scaled down into the frame.
fn lyrics_preview(ui: &mut Ui, frame: Rect, clip: Rect, style: LyricsMotionStyle, opts: PreviewOpts, env: Env) {
    let key = LyricsMotionStyle::ALL.iter().position(|s| *s == style).unwrap_or(0);
    let pos = if env.motion { env.t % LYRICS_LOOP } else { 2.6 };
    let virt = Rect::from_min_size(frame.min + vec2(8.0, 6.0), (frame.size() - vec2(12.0, 6.0)) / LYRICS_SCALE);
    let layer = ui.layer_id();
    let start = ui.ctx().graphics_mut(|g| g.entry(layer).next_idx());
    LYRIC_VIEWS.with(|views| {
        let mut views = views.borrow_mut();
        let (view, last) = views.entry(key).or_insert_with(|| (LyricsView::default(), f64::NAN));
        if pos < *last {
            view.reset(); // the loop starts over: snap back to the top
        }
        *last = pos;
        view.passive = true;
        view.font_size = 26.0;
        view.blur = opts.blur;
        view.extras.opts.motion_style = style;
        if opts.translate != view.extras.translated.is_some() {
            view.extras.translated = opts.translate.then(|| Arc::new(vec![Some("si je suis une pierre".to_owned()), None, None]));
        }
        let mut child = ui.new_child(UiBuilder::new().max_rect(virt).id_salt(("cust_lyrics_preview", key)));
        child.set_clip_rect(virt);
        let _ = view.show(&mut child, &PREVIEW_LYRICS, pos, 0, Color32::WHITE);
    });
    let origin = frame.min + vec2(8.0, 6.0);
    let tf = TSTransform::new(origin.to_vec2() * (1.0 - LYRICS_SCALE), LYRICS_SCALE);
    ui.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        let end = list.next_idx();
        list.transform_range(start, end, tf);
        for i in start.0..end.0 {
            list.mutate_shape(egui::layers::ShapeIdx(i), |cs| cs.clip_rect = cs.clip_rect.intersect(clip));
        }
    });
    if !env.motion {
        // Nothing moves: one more frame lets the view settle on its line.
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(400));
    }
}

// ---------------------------------------------------------------------------
// Blur, element blur, animation (Android `CustomisationEffects.kt`)
// ---------------------------------------------------------------------------

fn blur_section(ui: &mut Ui, s: &mut AppSettings, env: Env) {
    let a = &mut s.appearance;
    let mut on = !a.disable_blur;
    let changed = a.disable_blur || a.blur_quality != BlurQuality::High || (a.blur_strength - DEFAULT_BLUR_STRENGTH).abs() >= 0.5;
    let (strength, high) = (a.blur_strength, a.blur_quality == BlurQuality::High);
    let mut quality = a.blur_quality;
    let was_on = on;
    let reset = effect_card(
        ui,
        "cust_blur_card",
        tr("Blur"),
        &mut on,
        Some(changed),
        None,
        move |p, f, _| blur_preview(p, f, was_on, strength, high),
        |ui| {
            caption(ui, tr("Frosted cover backgrounds in the player"));
            ui.add_space(8.0);
            ui.add_enabled_ui(was_on, |ui| {
                pill_frame(ui, |ui| {
                    ui.label(egui::RichText::new(tr("Blur quality")).size(11.0).strong().color(Color32::WHITE));
                    ui.add_space(5.0);
                    let idx = mini_segmented(ui, "cust_blur_quality", &[tr("Low"), tr("High")], if quality == BlurQuality::Low { 0 } else { 1 });
                    quality = if idx == 0 { BlurQuality::Low } else { BlurQuality::High };
                });
            });
        },
    );
    a.blur_quality = quality;
    a.disable_blur = !on;
    if reset {
        a.disable_blur = false;
        a.blur_quality = BlurQuality::High;
        a.blur_strength = DEFAULT_BLUR_STRENGTH;
    }
    ui.add_space(11.0);
    let span = BLUR_STRENGTH_MAX - BLUR_STRENGTH_MIN;
    let value = format!("{}px", a.blur_strength.round() as i32);
    let ends = (format!("{}px", BLUR_STRENGTH_MIN as i32), format!("{}px", BLUR_STRENGTH_MAX as i32));
    if let Some(f) = slider_card(ui, "cust_blur_strength", tr("Blur strength"), Some(&value), &ends.0, &ends.1, (a.blur_strength - BLUR_STRENGTH_MIN) / span, !a.disable_blur) {
        a.blur_strength = (BLUR_STRENGTH_MIN + f * span).round();
    }
    let _ = env;
}

/// A little screen under a frosted top bar and pill: the frost is drawn the
/// way the player's blurred cover is, so strength and quality show here.
fn blur_preview(p: &Painter, f: Rect, on: bool, strength: f32, high: bool) {
    let k = f.width() / 150.0;
    let side = 9.0 * k;
    let art = Rect::from_min_size(pos2(f.left() + side, f.top() + 12.0 * k), vec2(f.width() - side * 2.0, 48.0 * k));
    let draw_page = |p: &Painter, off: egui::Vec2, alpha: f32| {
        hgrad3(p, art.translate(off), [Color32::from_rgb(0xF2, 0x8B, 0xA8), Color32::from_rgb(0x8C, 0x9E, 0xF2), Color32::from_rgb(0xF2, 0xA4, 0x6B)], alpha);
        let mut y = art.bottom() + 10.0 * k;
        for row in 0..3 {
            let tile = Rect::from_min_size(pos2(f.left() + side, y) + off, vec2(14.0, 14.0) * k);
            if row == 1 {
                hgrad3(p, tile, [Color32::from_rgb(0x6B, 0xD9, 0xC4), Color32::from_rgb(0x93, 0xB2, 0xDB), Color32::from_rgb(0xB9, 0x8C, 0xF2)], alpha);
            } else {
                p.rect_filled(tile, 3.0 * k, bone().gamma_multiply(alpha));
            }
            bar(p, tile.min + vec2(19.0, 2.0) * k, 38.0 * k, 4.0 * k, ink().gamma_multiply(0.6 * alpha));
            bar(p, tile.min + vec2(19.0, 8.0) * k, 24.0 * k, 3.0 * k, bone_dim().gamma_multiply(alpha));
            y += 20.0 * k;
        }
    };
    draw_page(p, egui::Vec2::ZERO, 1.0);
    // The glass: a top bar and a floating pill, each showing the page under it frosted.
    let bar_rect = Rect::from_min_size(f.min, vec2(f.width(), 30.0 * k));
    let pill = Rect::from_center_size(pos2(f.center().x, art.bottom() + 30.0 * k), vec2(84.0, 22.0) * k);
    let (n, spread) = crate::pages::player_styles::frost_layers(on, strength, high);
    let pill_r = (11.0 * k) as u8;
    for (glass, round, frost) in [
        // (The frost stays clear of the frame's rounded top corners.)
        (bar_rect, CornerRadius { nw: 15, ne: 15, sw: 0, se: 0 }, Rect::from_min_max(pos2(bar_rect.left(), bar_rect.top() + 8.0), bar_rect.max)),
        (pill, CornerRadius::same(pill_r), pill.shrink2(vec2(pill_r as f32 * 0.6, 0.0))),
    ] {
        let gp = p.with_clip_rect(frost.intersect(p.clip_rect()));
        if on {
            p.rect_filled(glass, round, FRAME);
            for i in 0..n {
                let ang = i as f32 / n as f32 * std::f32::consts::TAU;
                let off = vec2(ang.cos(), ang.sin()) * spread * 0.35 * k;
                draw_page(&gp, off, 1.6 / n as f32);
            }
            p.rect_filled(glass, round, Color32::from_black_alpha(40));
        } else {
            p.rect_filled(glass, round, Color32::from_rgb(0x3A, 0x3A, 0x3D));
        }
    }
    p.circle_filled(pos2(f.left() + 15.0 * k, f.top() + 15.0 * k), 6.0 * k, ink().gamma_multiply(0.7));
    bar(p, pos2(f.right() - 25.0 * k, f.top() + 13.0 * k), 16.0 * k, 4.0 * k, ink().gamma_multiply(0.7));
}

fn element_blur_section(ui: &mut Ui, s: &mut AppSettings, env: Env) {
    let x = &mut s.lyrics.extras;
    let mut on = x.blur_inactive;
    let was_on = on;
    effect_card(
        ui,
        "cust_element_blur_card",
        tr("Element blur"),
        &mut on,
        None,
        None,
        move |p, f, _| element_blur_preview(p, f, was_on, env),
        |ui| caption(ui, tr("Lyric lines away from the one being sung go soft")),
    );
    x.blur_inactive = on;
}

/// A dot coming into focus and drifting back out, soft on the way like a lyric
/// line (Android `ElementBlurPreview`).
fn element_blur_preview(p: &Painter, f: Rect, on: bool, env: Env) {
    let focus = if env.motion {
        // 0.7 s in, 0.9 s held, 0.7 s out, 0.5 s rest.
        let t = (env.t * env.speed as f64) % 2.8;
        let e = |x: f64| crate::ui::motion::fast_out_slow_in(x as f32);
        if t < 0.7 {
            e(t / 0.7)
        } else if t < 1.6 {
            1.0
        } else if t < 2.3 {
            1.0 - e((t - 1.6) / 0.7)
        } else {
            0.0
        }
    } else {
        1.0
    };
    let c = pos2(f.center().x, f.top() + (f.height() - 14.0) * 0.45);
    let zoom = 0.62 + 0.38 * focus;
    let r = 13.0 * zoom * f.width() / 150.0;
    let alpha = 0.35 + 0.65 * focus;
    let soft = if on { (1.0 - focus) * 10.0 } else { 0.0 };
    if soft > 0.3 {
        // A cheap blur: rings fading outwards.
        for i in 0..6 {
            let t = i as f32 / 5.0;
            p.circle_filled(c, r + soft * t, Color32::from_white_alpha((alpha * 60.0 * (1.0 - t)) as u8));
        }
        p.circle_filled(c, (r - soft * 0.4).max(2.0), Color32::from_white_alpha((alpha * 170.0) as u8));
    } else {
        p.circle_filled(c, r, Color32::from_white_alpha((alpha * 255.0) as u8));
    }
}

fn animation_section(ui: &mut Ui, s: &mut AppSettings, env: Env) {
    let mut on = s.player.animations;
    let was_on = on;
    let speed = s.appearance.animation_speed;
    let value = if on { cs::animation_speed_label(speed) } else { tr("Off").to_owned() };
    effect_card(
        ui,
        "cust_animation_card",
        tr("Animation"),
        &mut on,
        None,
        Some(&value),
        move |p, f, _| animation_preview(p, f, was_on, speed, env),
        |ui| caption(ui, tr("Page changes, the player sheet, switches and fold-outs")),
    );
    s.player.animations = on;
    ui.add_space(11.0);
    let stops = ANIMATION_SPEEDS.len() - 1;
    let idx = cs::animation_speed_stop(speed);
    let label = cs::animation_speed_label(speed);
    if let Some(f) = slider_card(ui, "cust_animation_speed", tr("Animation speed"), Some(&label), tr("slower"), tr("faster"), idx as f32 / stops as f32, on) {
        s.appearance.animation_speed = ANIMATION_SPEEDS[(f * stops as f32).round() as usize];
    }
}

/// A dot hopping from side to side at the animation speed; with animations
/// off it just jumps (Android `AnimationPreview`).
fn animation_preview(p: &Painter, f: Rect, on: bool, speed: f32, env: Env) {
    let k = f.width() / 150.0;
    let y = f.top() + (f.height() - 14.0) * 0.45;
    p.line_segment([pos2(f.left() + 16.0 * k, y), pos2(f.right() - 16.0 * k, y)], Stroke::new(2.0 * k, bone_dim()));
    let dot = 13.0 * k;
    let (x0, x1) = (f.left() + 10.0 * k + dot, f.right() - 10.0 * k - dot);
    // One hop: the spring (damping 0.62, low stiffness) then a 0.65 s rest.
    let hop = 1.6;
    let t = env.t * if on { speed.clamp(0.25, 4.0) as f64 } else { 1.0 };
    let n = (t / hop) as u64;
    let local = (t % hop) as f32;
    let (from, to) = if n.is_multiple_of(2) { (0.0, 1.0) } else { (1.0, 0.0) };
    let x = if on && env.motion { from + (to - from) * crate::ui::motion::spring(local, 200f32.sqrt(), 0.62) } else { to };
    p.circle_filled(pos2(x0 + (x1 - x0) * x, y), dot, Color32::WHITE);
}

// ---------------------------------------------------------------------------
// Building blocks
// ---------------------------------------------------------------------------

/// A card with a switch in its corner, what it controls on the left and a live
/// preview peeking up on the right (Android `EffectCard`). `reset`: whether
/// the reset button is lit (`None` = no button). Returns `true` when reset
/// was clicked.
#[allow(clippy::too_many_arguments)]
fn effect_card(
    ui: &mut Ui,
    salt: &str,
    title: &str,
    on: &mut bool,
    reset: Option<bool>,
    value: Option<&str>,
    preview: impl FnOnce(&Painter, Rect, Color32),
    content: impl FnOnce(&mut Ui),
) -> bool {
    let id = ui.make_persistent_id(salt);
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, CARD_H), Sense::hover());
    let clip = rect.intersect(ui.clip_rect());
    let pw = (preview_width(w) * 0.82).max(104.0);
    let mut reset_clicked = false;
    if ui.is_rect_visible(rect) {
        let p = ui.painter().with_clip_rect(clip);
        p.rect_filled(rect, CARD_R, CARD);
        let frame = Rect::from_min_max(pos2(rect.right() - 18.0 - pw, rect.top() + 58.0), pos2(rect.right() - 18.0, rect.bottom()));
        let fp = p.with_clip_rect(frame.intersect(clip));
        fp.rect_filled(frame, CornerRadius { nw: 15, ne: 15, sw: 0, se: 0 }, FRAME);
        preview(&fp, frame, CARD);
        sinking_foot(&fp, frame, CARD);
        if let Some(v) = value {
            p.text(pos2(rect.left() + INSET, rect.bottom() - 24.0), Align2::LEFT_BOTTOM, v, theme::heading(ui.ctx(), 32.0), Color32::WHITE);
        }
    }
    reset_clicked |= card_title(ui, rect, &format!("{salt}_reset"), title, reset);
    let sw = Rect::from_min_size(pos2(rect.right() - 18.0 - 46.0, rect.top() + 16.0), vec2(46.0, 28.0));
    controls::switch_at(ui, id.with("switch"), sw, on);
    let body = Rect::from_min_max(pos2(rect.left() + INSET, rect.top() + 52.0), pos2(rect.right() - pw - 30.0, rect.bottom() - if value.is_some() { 62.0 } else { 14.0 }));
    let mut child = ui.new_child(UiBuilder::new().max_rect(body).id_salt((salt, "body")));
    child.set_clip_rect(body.intersect(ui.clip_rect()));
    content(&mut child);
    reset_clicked
}

/// A big card's title in its top left, with a small reset after it that fades
/// while everything is at its default (Android `CardTitle`). Returns `true`
/// when reset was clicked.
fn card_title(ui: &mut Ui, card: Rect, salt: &str, title: &str, reset: Option<bool>) -> bool {
    let font = theme::subheading(ui.ctx(), 15.0);
    let g = ui.painter().layout_no_wrap(title.to_owned(), font, Color32::WHITE);
    let at = card.left_top() + vec2(INSET, INSET);
    let tw = g.size().x;
    ui.painter().with_clip_rect(card.intersect(ui.clip_rect())).galley(at, g, Color32::from_white_alpha(230));
    let Some(can) = reset else { return false };
    let r = Rect::from_center_size(pos2(at.x + tw + 18.0, at.y + 8.0), vec2(26.0, 26.0));
    let resp = ui.interact(r, ui.make_persistent_id(salt), if can { Sense::click() } else { Sense::hover() });
    let lit = anim(ui.ctx(), resp.id.with("lit"), can, 0.2);
    let hover = anim(ui.ctx(), resp.id.with("hover"), resp.hovered() && can, 0.12);
    if hover > 0.0 {
        ui.painter().circle_filled(r.center(), 13.0, Color32::from_white_alpha((hover * 22.0) as u8));
    }
    let col = Color32::from_white_alpha((44.0 + lit * 160.0) as u8);
    reset_glyph(ui.painter(), r.center(), 6.5, col);
    let resp = if can { resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tr("Reset to default")) } else { resp };
    resp.clicked()
}

/// A circular "reset" arrow.
fn reset_glyph(p: &Painter, c: Pos2, r: f32, col: Color32) {
    let mut pts = Vec::new();
    arc(&mut pts, c, r, -60.0, 230.0);
    let end = pts[pts.len() - 1];
    p.add(Shape::line(pts, Stroke::new(1.6, col)));
    let a = 230f32.to_radians();
    let tangent = vec2(-a.sin(), a.cos());
    let normal = vec2(a.cos(), a.sin());
    let tip = end + tangent * 3.2;
    p.add(Shape::convex_polygon(vec![tip, end - tangent * 0.8 + normal * 3.0, end - tangent * 0.8 - normal * 3.0], col, Stroke::NONE));
}

/// The slim card under a big one: title (and value), a bare slider line and
/// what each end means (Android `CustomiseSliderCard`). Returns the new
/// fraction while it is dragged / clicked.
#[allow(clippy::too_many_arguments)]
fn slider_card(ui: &mut Ui, salt: &str, title: &str, value: Option<&str>, start: &str, end: &str, fraction: f32, enabled: bool) -> Option<f32> {
    let mut out = None;
    egui::Frame::new().fill(CARD).corner_radius(20).inner_margin(egui::Margin { left: INSET as i8, right: INSET as i8, top: 14, bottom: 10 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if !enabled {
            ui.disable();
        }
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.horizontal(|ui| {
            let font = theme::subheading(ui.ctx(), 13.0);
            ui.label(egui::RichText::new(title).font(font.clone()).strong().color(Color32::WHITE));
            if let Some(v) = value {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(v).font(font).color(Color32::from_white_alpha(180)));
                });
            }
        });
        out = bare_slider(ui, salt, fraction, enabled);
        ui.horizontal(|ui| {
            let c = Color32::from_white_alpha(128);
            ui.label(egui::RichText::new(start).size(10.0).color(c));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(end).size(10.0).color(c));
            });
        });
    });
    out
}

/// A bare line like the mock: the bright part is how far along it is; click or
/// drag anywhere on it. A small knob shows up under the mouse.
fn bare_slider(ui: &mut Ui, salt: &str, fraction: f32, enabled: bool) -> Option<f32> {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 22.0), if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let id = ui.make_persistent_id(salt);
    let mut out = None;
    let stroke = 3.0;
    let (x0, x1) = (rect.left() + stroke / 2.0, rect.right() - stroke / 2.0);
    if enabled
        && (resp.dragged() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        out = Some(((pos.x - x0) / (x1 - x0)).clamp(0.0, 1.0));
    }
    let shown = out.unwrap_or(fraction).clamp(0.0, 1.0);
    // The bright part glides to a new value instead of jumping (clicks).
    let shown_anim = if crate::ui::motion::enabled() && !resp.dragged() { ui.ctx().animate_value_with_time(id.with("v"), shown, 0.15) } else {
        ui.ctx().animate_value_with_time(id.with("v"), shown, 0.0)
    };
    let hover = anim(ui.ctx(), id.with("hover"), enabled && (resp.hovered() || resp.dragged()), 0.12);
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let y = rect.center().y;
        let a = if enabled { 1.0 } else { 0.45 };
        p.line_segment([pos2(x0, y), pos2(x1, y)], Stroke::new(stroke, Color32::from_white_alpha((51.0 * a) as u8)));
        let xe = x0 + (x1 - x0) * shown_anim;
        p.line_segment([pos2(x0, y), pos2(xe.max(x0 + 0.1), y)], Stroke::new(stroke, Color32::WHITE.gamma_multiply(a)));
        p.circle_filled(pos2(x0, y), stroke / 2.0, Color32::WHITE.gamma_multiply(a));
        if hover > 0.0 {
            p.circle_filled(pos2(xe, y), 4.0 + 3.0 * hover, Color32::WHITE.gamma_multiply(hover));
        }
    }
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    out
}

/// A dark pill holding a small setting inside a card.
fn pill_frame(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    egui::Frame::new().fill(ROW).corner_radius(14).inner_margin(egui::Margin { left: 12, right: 12, top: 8, bottom: 9 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        body(ui);
    });
}

/// A small picker with a white pill sliding to the chosen option (Android
/// `MiniSegmented`). Returns the index chosen now.
fn mini_segmented(ui: &mut Ui, salt: &str, options: &[&str], selected: usize) -> usize {
    let id = ui.make_persistent_id(salt);
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
    let n = options.len().max(1);
    let seg = (rect.width() - 4.0) / n as f32;
    let mut chosen = selected;
    for (i, _) in options.iter().enumerate() {
        let r = Rect::from_min_size(pos2(rect.left() + 2.0 + i as f32 * seg, rect.top() + 2.0), vec2(seg, 20.0));
        let resp = ui.interact(r, id.with(i), Sense::click());
        if resp.clicked() && ui.is_enabled() {
            chosen = i;
        }
        if ui.is_enabled() {
            resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
    }
    let x = if crate::ui::motion::enabled() { ui.ctx().animate_value_with_time(id.with("x"), chosen as f32, 0.2) } else { chosen as f32 };
    let p = ui.painter();
    p.rect_filled(rect, 12.0, CARD);
    p.rect_filled(Rect::from_min_size(pos2(rect.left() + 2.0 + x * seg, rect.top() + 2.0), vec2(seg, 20.0)), 10.0, Color32::WHITE);
    for (i, label) in options.iter().enumerate() {
        let near = 1.0 - (x - i as f32).abs().min(1.0);
        let col = lerp_color(Color32::WHITE, Color32::BLACK, near);
        p.text(pos2(rect.left() + 2.0 + (i as f32 + 0.5) * seg, rect.center().y), Align2::CENTER_CENTER, *label, theme::semibold(ui.ctx(), 11.0), col);
    }
    chosen
}

/// A plain dark card holding rows (Android `LabCard`).
fn panel(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    egui::Frame::new().fill(CARD).corner_radius(CARD_R as u8).inner_margin(egui::Margin::symmetric(20, 16)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 10.0;
        body(ui);
    });
}

fn caption(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(11.5).color(Color32::from_white_alpha(128)));
}

/// A small state animation (hover, press, selection) that jumps with
/// animations off.
fn anim(ctx: &egui::Context, id: egui::Id, on: bool, secs: f32) -> f32 {
    ctx.animate_bool_with_time(id, on, if crate::ui::motion::enabled() { secs } else { 0.0 })
}

fn bar(p: &Painter, at: Pos2, w: f32, h: f32, c: Color32) {
    p.rect_filled(Rect::from_min_size(at, vec2(w.max(0.0), h)), h / 2.0, c);
}

/// A vertical gradient over a rect (square corners).
fn vgrad(p: &Painter, r: Rect, top: Color32, bottom: Color32) {
    let mut m = Mesh::default();
    m.colored_vertex(r.left_top(), top);
    m.colored_vertex(r.right_top(), top);
    m.colored_vertex(r.right_bottom(), bottom);
    m.colored_vertex(r.left_bottom(), bottom);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(Shape::mesh(m));
}

/// A rounded "cover": a flat fill with a soft light at its top.
fn vgrad_rounded(p: &Painter, r: Rect, radius: f32, c: Color32) {
    p.rect_filled(r, radius, lerp_color(c, Color32::BLACK, 0.25));
    let inner = Rect::from_min_max(pos2(r.left(), r.top() + radius), pos2(r.right(), r.center().y));
    p.rect_filled(Rect::from_min_max(r.min, pos2(r.right(), r.top() + radius * 2.0 + 0.1)), radius, c);
    vgrad(p, inner, c, lerp_color(c, Color32::BLACK, 0.25));
}

/// A three-stop horizontal gradient (the colourful art of the blur preview).
fn hgrad3(p: &Painter, r: Rect, c: [Color32; 3], alpha: f32) {
    let c = c.map(|x| x.gamma_multiply(alpha.clamp(0.0, 1.0)));
    let mut m = Mesh::default();
    let xs = [r.left(), r.center().x, r.right()];
    for (i, x) in xs.iter().enumerate() {
        m.colored_vertex(pos2(*x, r.top()), c[i]);
        m.colored_vertex(pos2(*x, r.bottom()), c[i]);
    }
    for i in 0..2u32 {
        let b = i * 2;
        m.add_triangle(b, b + 1, b + 2);
        m.add_triangle(b + 1, b + 3, b + 2);
    }
    p.add(Shape::mesh(m));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pager_fits_or_pages() {
        // Wide: three cards side by side, nothing to scroll.
        let (w, max) = pager_layout(1000.0, 3);
        assert!(w >= 300.0 && max == 0.0, "{w} {max}");
        // Narrow: one big card, the next peeking in.
        let (w, max) = pager_layout(600.0, 4);
        assert!((w - 440.0).abs() < 1e-3, "{w}");
        assert!((max - (4.0 * 440.0 + 3.0 * PAGER_GAP - 600.0)).abs() < 1e-3);
        // Very narrow: the card never overflows the row.
        let (w, _) = pager_layout(200.0, 3);
        assert!(w <= 200.0);
    }

    #[test]
    fn snapping_lands_on_cards_and_the_end() {
        let step = 454.0;
        let max = 4.0 * 440.0 + 3.0 * PAGER_GAP - 600.0;
        assert_eq!(snap(10.0, step, 4, max), 0.0);
        assert_eq!(snap(400.0, step, 4, max), step);
        // The last card rests at the end of the row, not past it.
        assert_eq!(snap(5000.0, step, 4, max), max);
        assert_eq!(snap(-80.0, step, 4, max), 0.0);
    }

    #[test]
    fn page_styles_follow_the_settings() {
        let mut s = AppSettings::default();
        s.appearance.playlist_style = PlaylistStyle::Minimal;
        s.appearance.home_style = HomeStyle::ListenNow;
        begin_frame(&s);
        assert_eq!(playlist_style(), PlaylistStyle::Minimal);
        assert_eq!(home_style(), HomeStyle::ListenNow);
        s.appearance.playlist_style = PlaylistStyle::Classic;
        s.appearance.home_style = HomeStyle::Mochyy;
        begin_frame(&s);
        assert_eq!(playlist_style(), PlaylistStyle::Classic);
        assert_eq!(home_style(), HomeStyle::Mochyy);
        assert_eq!(style_key(&HomeStyle::HopIn), "hop_in");
    }

    #[test]
    fn page_draws_without_changing_anything() {
        let ctx = egui::Context::default();
        let mut s = AppSettings::default();
        s.appearance.sanitize();
        let before = s.clone();
        for _ in 0..3 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| page(ui, &mut s));
            });
            out.textures_delta.clear();
        }
        assert_eq!(s, before);
    }
}
