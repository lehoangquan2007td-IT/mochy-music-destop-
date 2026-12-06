//! The Mochy page (Android `ProfileScreen.kt`): a dark header with the dot
//! grid and the giant MOCHY column, the greeting and the profile ID card,
//! then listening time, version / about, the developers, Discord and the
//! way into Settings.
//!
//! Touch gestures become mouse ones: the card leans towards the pointer
//! and with a drag; dragging the header down (or scrolling up at the top
//! of the page) pulls it open, the card flips to its barcode, dragging over
//! the silver strip scratches it off and opens the month's recap; dragging
//! up, scrolling down or Esc folds it away again. Click the card for the
//! profile page; hold it (or right-click) for the profiles sheet.

use egui::{Align2, Color32, CornerRadius, Id, Pos2, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};

use super::card::{self, Look, Parts, Scratch, Verdict};
use super::kit::{self, Anim, Clock, Curve, Glyph, Spring, Tilt};
use super::{PageArgs, ProfileEvent, ProfileUi, RecapState};
use crate::actions::Ctx;
use crate::nav::{Route, SettingsPage};
use crate::ui::i18n::tr;

/// Where the header is in its pull-down / scratch life.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum Stage {
    #[default]
    Collapsed,
    Pulling,
    Expanding,
    Expanded,
    Scanning,
    Invalid,
}

const INSET: f32 = 24.0;
const GREETING_TOP: f32 = 22.0;
const CARD_TOP: f32 = 76.0;
const MAX_CARD_W: f32 = 380.0;
const COLUMN_W: f32 = 560.0;

pub(super) struct PageState {
    pub stage: Stage,
    expand: Anim,
    pull: f32,
    flip: Anim,
    tilt_x: Spring,
    tilt_y: Spring,
    lean_x: Spring,
    lean_y: Spring,
    press: Spring,
    drag_acc: Vec2,
    drag_dy: f32,
    long_fired: bool,
    scratching: bool,
    scratch: Scratch,
    dissolve: Anim,
    scan: Anim,
    verdict: Option<Verdict>,
    recap: Option<RecapState>,
    content_in: Anim,
    wheel_at: Option<f64>,
    wheel_acc: f32,
    scroll_y: f32,
    /// When the flip lands (Expanding → Expanded).
    flip_done_at: Option<f64>,
    dissolve_done_at: Option<f64>,
    scan_done_at: Option<f64>,
    collapse_done_at: Option<f64>,
    /// The card this frame (screen space, before its lean) and its parts.
    pub card_rect: Rect,
    pub parts: Parts,
    capsule: (String, f64),
}

impl Default for PageState {
    fn default() -> Self {
        PageState {
            stage: Stage::Collapsed,
            expand: Anim::at(0.0),
            pull: 0.0,
            flip: Anim::at(0.0),
            tilt_x: Spring::default(),
            tilt_y: Spring::default(),
            lean_x: Spring::default(),
            lean_y: Spring::default(),
            press: Spring::at(1.0),
            drag_acc: Vec2::ZERO,
            drag_dy: 0.0,
            long_fired: false,
            scratching: false,
            scratch: Scratch::default(),
            dissolve: Anim::at(0.0),
            scan: Anim::at(0.0),
            verdict: None,
            recap: None,
            content_in: Anim::at(1.0),
            wheel_at: None,
            wheel_acc: 0.0,
            scroll_y: 0.0,
            flip_done_at: None,
            dissolve_done_at: None,
            scan_done_at: None,
            collapse_done_at: None,
            card_rect: Rect::NOTHING,
            parts: Parts::default(),
            capsule: (String::new(), 0.0),
        }
    }
}

impl PageState {
    fn live(&self) -> bool {
        matches!(self.stage, Stage::Collapsed | Stage::Pulling)
    }

    fn collapse(&mut self, m: &Clock) {
        self.stage = Stage::Collapsed;
        self.pull = 0.0;
        self.drag_dy = 0.0;
        self.scratching = false;
        self.expand.go(m, 0.0, Curve::Emphasized, 0.65, 0.0);
        self.flip.go(m, 0.0, Curve::FastOutSlowIn, 0.65, 0.0);
        self.flip_done_at = None;
        self.dissolve_done_at = None;
        self.scan_done_at = None;
        self.collapse_done_at = Some(m.now + 0.65 / m.speed as f64);
    }

    fn expand_fully(&mut self, m: &Clock, recap: RecapState) {
        self.stage = Stage::Expanding;
        self.pull = 0.0;
        self.drag_acc = Vec2::ZERO;
        self.recap = Some(recap);
        self.expand.go(m, 1.0, Curve::Emphasized, 0.76, 0.0);
        self.flip.go(m, 1.0, Curve::FastOutSlowIn, 0.9, 0.14);
        self.flip_done_at = Some(m.now + if m.animate { 1.04 / m.speed as f64 } else { 0.0 });
        self.collapse_done_at = None;
    }

    /// Back to a clean collapsed header in one go (under the recap).
    fn reset_quietly(&mut self, m: &Clock) {
        *self = PageState { capsule: std::mem::take(&mut self.capsule), ..PageState::default() };
        self.content_in = Anim::at(0.0);
        self.content_in.go(m, 1.0, Curve::Emphasized, 0.9, 0.2);
    }
}

/// Back / Esc while the header is pulled down folds it away.
pub(super) fn back(p: &mut ProfileUi, m: &Clock) -> bool {
    match p.page.stage {
        Stage::Expanded | Stage::Invalid | Stage::Pulling | Stage::Expanding => {
            p.page.collapse(m);
            true
        }
        _ => false,
    }
}

#[cfg(debug_assertions)]
pub(super) fn debug_expand(p: &mut ProfileUi, m: &Clock) {
    let r = p.recap_now();
    p.page.expand_fully(m, r);
}

#[cfg(debug_assertions)]
pub(super) fn debug_invalid(p: &mut ProfileUi, _m: &Clock) {
    let st = &mut p.page;
    st.stage = Stage::Invalid;
    st.expand = Anim::at(1.0);
    st.flip = Anim::at(1.0);
    st.dissolve = Anim::at(1.0);
    st.scan = Anim::at(1.0);
    st.verdict = Some(Verdict::Invalid);
    st.recap = Some(RecapState::Missing(7));
}

impl ProfileUi {
    fn recap_now(&self) -> RecapState {
        match &self.stats {
            Some(s) => super::recap_state(&s.today, s.month_songs, s.prev_month_songs),
            None => RecapState::NoPlays,
        }
    }
}

/// The page's geometry this frame.
struct Geo {
    card_w: f32,
    card_h: f32,
    collapsed_h: f32,
    viewport_h: f32,
    card_top_c: f32,
    card_top_e: f32,
    pull_range: f32,
}

impl Geo {
    fn new(area: Rect) -> Geo {
        let card_w = (area.width() - 2.0 * INSET).clamp(200.0, MAX_CARD_W);
        let card_h = card_w / card::ASPECT;
        let collapsed_h = CARD_TOP + card_h + 49.0;
        let viewport_h = area.height().max(collapsed_h + 40.0);
        Geo { card_w, card_h, collapsed_h, viewport_h, card_top_c: CARD_TOP, card_top_e: viewport_h * 0.49 - card_h / 2.0, pull_range: (viewport_h - collapsed_h).max(1.0) }
    }
}

/// What the header and cards asked for this frame.
enum Act {
    OpenProfile,
    /// Clicked the card's picture / name: edit the profile right there.
    EditPhoto,
    EditName,
    OpenSheet,
    Expand,
    Event(ProfileEvent),
    Devs,
}

pub(super) fn show(p: &mut ProfileUi, ui: &mut Ui, cx: &mut Ctx, args: &PageArgs, m: &Clock) {
    let area = ui.available_rect_before_wrap();
    let morph_active = p.morph.is_active();
    let mut acts = Vec::new();
    timers(p, m, &mut acts);
    if !p.morph.covers_page() {
        let out = p.morph.page_out(m.now);
        let start = kit::mark(ui);
        let pivot = p.page.card_rect.center();
        ui.scope(|ui| {
            ui.multiply_opacity((1.0 - out * 1.15).clamp(0.0, 1.0));
            draw(p, ui, cx, args, m, area, !morph_active && !p.sheets.is_open(), &mut acts);
        });
        if out > 0.0 && pivot.is_finite() {
            kit::transform_since_clipped(ui, start, pivot, 1.0 + 0.14 * out, Vec2::ZERO, area.expand2(vec2(28.0, 0.0)));
        }
    }
    if morph_active {
        super::user_page::show(p, ui, cx, args, m, area);
    }
    let (parts, pivot) = (p.page.parts, p.page.card_rect.center());
    p.morph.debug_kick(m, parts, pivot);
    for a in acts {
        match a {
            Act::OpenProfile => p.morph.open(m, p.page.parts, p.page.card_rect.center()),
            Act::EditPhoto | Act::EditName => {
                let id = p.active().id;
                super::sheets::open_edit_focus(p, &id, if matches!(a, Act::EditPhoto) { super::sheets::EditFocus::Photo } else { super::sheets::EditFocus::Name });
            }
            Act::OpenSheet => {
                let from = p.page.card_rect;
                let tilt = Tilt { rx: p.page.tilt_x.pos + p.page.lean_x.pos, ry: p.page.tilt_y.pos + p.page.lean_y.pos, scale: p.page.press.pos };
                super::sheets::open_profiles(p, from, tilt);
            }
            Act::Expand => {
                let r = p.recap_now();
                p.page.expand_fully(m, r);
            }
            Act::Devs => super::sheets::open_devs(p),
            Act::Event(e) => p.emit(e),
        }
    }
}

/// The header's scheduled steps: the flip landing, the scratch dissolving,
/// the scanner ending, the collapse finishing.
fn timers(p: &mut ProfileUi, m: &Clock, acts: &mut Vec<Act>) {
    let st = &mut p.page;
    if let Some(t) = st.flip_done_at
        && m.now >= t
    {
        st.flip_done_at = None;
        if st.stage == Stage::Expanding {
            st.stage = Stage::Expanded;
        }
    }
    if let Some(t) = st.dissolve_done_at
        && m.now >= t
    {
        st.dissolve_done_at = None;
        match st.recap.clone() {
            Some(RecapState::Ready { previous_month, .. }) => {
                acts.push(Act::Event(ProfileEvent::OpenRecap { previous_month }));
                st.reset_quietly(m);
            }
            _ => {
                st.verdict = Some(Verdict::Invalid);
                st.scan.go(m, 1.0, Curve::Linear, 1.95, 0.0);
                st.scan_done_at = Some(m.now + if m.animate { 1.95 / m.speed as f64 } else { 0.0 });
            }
        }
    }
    if let Some(t) = st.scan_done_at
        && m.now >= t
    {
        st.scan_done_at = None;
        if st.stage == Stage::Scanning {
            st.stage = Stage::Invalid;
        }
    }
    if let Some(t) = st.collapse_done_at
        && m.now >= t
    {
        // a fresh coating for next time
        st.collapse_done_at = None;
        st.scratch = Scratch::default();
        st.scan.snap(0.0);
        st.dissolve.snap(0.0);
        st.verdict = None;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw(p: &mut ProfileUi, ui: &mut Ui, cx: &mut Ctx, args: &PageArgs, m: &Clock, area: Rect, interactive: bool, acts: &mut Vec<Act>) {
    let ctx = ui.ctx().clone();
    let geo = Geo::new(area);
    // everything the header shows, gathered before the state is borrowed
    let me = p.active();
    let name = p.display_name();
    let card_name = card::card_name(&name);
    let photo = p.photo_tex(cx, &me);
    let joined = p.joined_text();
    let greeting = super::greeting_text(p.greeting, &name);
    let recap_waiting = matches!(p.recap_now(), RecapState::Ready { .. });
    let stats = p.stats.clone();
    let parts_hidden = p.morph.covers_card();
    let card_hidden = p.sheets.card_hidden();
    let art = p.art.as_ref();
    let st = &mut p.page;

    // ---- wheel: pull the header open at the top, fold it with a scroll down ----
    let e = st.expand.value(m.now);
    let header_h_now = kit::lerp(geo.collapsed_h, geo.viewport_h, e);
    let header_screen = Rect::from_min_size(area.min - vec2(0.0, st.scroll_y), vec2(area.width(), header_h_now));
    let hovered = ui.rect_contains_pointer(header_screen) && interactive;
    let wheel = ui.input(|i| i.smooth_scroll_delta.y);
    if hovered && wheel != 0.0 {
        match st.stage {
            Stage::Collapsed | Stage::Pulling if st.scroll_y <= 0.5 && (wheel > 0.0 || st.stage == Stage::Pulling) => {
                st.stage = Stage::Pulling;
                st.pull = (st.pull + wheel).max(0.0);
                st.expand.snap((st.pull * 0.62 / geo.pull_range).clamp(0.0, 0.8));
                st.wheel_at = Some(m.now);
                if st.pull <= 0.0 {
                    st.stage = Stage::Collapsed;
                    st.wheel_at = None;
                }
                ui.ctx().input_mut(|i| i.smooth_scroll_delta.y = 0.0);
            }
            Stage::Expanded | Stage::Invalid => {
                st.wheel_acc += wheel;
                if st.wheel_acc < -40.0 {
                    st.wheel_acc = 0.0;
                    st.collapse(m);
                }
                ui.ctx().input_mut(|i| i.smooth_scroll_delta.y = 0.0);
            }
            _ => {}
        }
    }
    if let Some(t) = st.wheel_at
        && m.now - t > 0.18
        && st.stage == Stage::Pulling
        && !ui.input(|i| i.pointer.any_down())
    {
        st.wheel_at = None;
        if st.expand.value(m.now) > 0.16 {
            acts.push(Act::Expand);
        } else {
            st.collapse(m);
        }
    }

    let scroll_ok = st.stage == Stage::Collapsed && interactive;
    let mut sa = egui::ScrollArea::vertical()
        .id_salt("mochy_page")
        .auto_shrink([false, false])
        .scroll_source(if scroll_ok { egui::scroll_area::ScrollSource::default() } else { egui::scroll_area::ScrollSource::NONE });
    if !matches!(st.stage, Stage::Collapsed) {
        sa = sa.vertical_scroll_offset(0.0);
    }
    let out = sa.show(ui, |ui| {
        let width = ui.available_width();
        let e = st.expand.value(m.now);
        let header_h = kit::lerp(geo.collapsed_h, geo.viewport_h, e);
        let (header, hresp) = ui.allocate_exact_size(vec2(width, header_h), if interactive { Sense::click_and_drag() } else { Sense::hover() });
        header_paint(ui, header, e, m);
        // greeting (its scrolled-away twin lives in the top bar)
        let collapse = (st.scroll_y / 120.0).clamp(0.0, 1.0);
        let content_in = st.content_in.value(m.now);
        let ga = ((1.0 - e * 3.0) * (1.0 - collapse * 1.6)).clamp(0.0, 1.0) * content_in;
        if ga > 0.0 {
            let g = kit::spaced(ui.painter(), &greeting, crate::ui::theme::heading(&ctx, 23.0), Color32::WHITE, -0.026);
            let g = if g.size().x > width - 2.0 * INSET { kit::trunc(ui.painter(), &greeting, crate::ui::theme::heading(&ctx, 23.0), Color32::WHITE, width - 2.0 * INSET) } else { g };
            ui.painter().galley_with_override_text_color(header.min + vec2(INSET, GREETING_TOP + (1.0 - content_in) * 24.0), g, Color32::WHITE.gamma_multiply(ga));
        }
        header_card(st, ui, cx, m, &geo, header, &hresp, interactive, &CardInfo { name: &card_name, number: &me.card, joined: &joined, photo: photo.as_ref(), parts_hidden, hidden: card_hidden, recap_waiting }, acts);
        ui.add_space(24.0);
        let ca = content_in * (1.0 - e * 2.0).clamp(0.0, 1.0);
        if ca > 0.0 {
            let col_w = (width - 40.0).min(COLUMN_W);
            let left = ui.max_rect().left() + (width - col_w) / 2.0;
            let start = kit::mark(ui);
            ui.scope(|ui| {
                ui.multiply_opacity(ca);
                let top = ui.cursor().top();
                let r = Rect::from_min_size(pos2(left, top), vec2(col_w, 10_000.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
                    ui.set_width(col_w);
                    content(st, ui, art, args, stats.as_deref(), m, interactive, acts);
                });
            });
            let lift = (1.0 - content_in) * 60.0;
            if lift > 0.0 {
                kit::transform_since(ui, start, ui.max_rect().center(), 1.0, vec2(0.0, lift));
            }
        } else {
            ui.add_space(600.0);
        }
    });
    let st = &mut p.page;
    st.scroll_y = out.state.clamped_offset().y;
    // ---- the top bar once the header scrolls away ----
    let collapse = (st.scroll_y / 120.0).clamp(0.0, 1.0);
    if collapse > 0.005 && st.stage == Stage::Collapsed {
        let bar = Rect::from_min_size(area.min, vec2(area.width() - 10.0, 64.0));
        let mut mesh = egui::Mesh::default();
        let top = Color32::from_black_alpha((255.0 * collapse) as u8);
        let mid = Color32::from_black_alpha((215.0 * collapse) as u8);
        let half = Rect::from_min_max(bar.min, pos2(bar.right(), bar.center().y + 8.0));
        mesh.add_colored_rect(half, top);
        let fade = Rect::from_min_max(pos2(bar.left(), half.bottom()), bar.max);
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(fade.left_top(), mid);
        mesh.colored_vertex(fade.right_top(), mid);
        mesh.colored_vertex(fade.left_bottom(), Color32::TRANSPARENT);
        mesh.colored_vertex(fade.right_bottom(), Color32::TRANSPARENT);
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 3, i + 2);
        ui.painter().add(egui::Shape::mesh(mesh));
        let t = kit::ease_out_cubic((collapse - 0.35) / 0.65);
        if t > 0.0 {
            let g = kit::trunc(ui.painter(), &greeting, crate::ui::theme::heading(&ctx, 18.0), Color32::WHITE, bar.width() - 2.0 * INSET);
            ui.painter().galley_with_override_text_color(bar.min + vec2(INSET, 16.0 + (1.0 - t) * 12.0), g, Color32::WHITE.gamma_multiply(t));
        }
    }
    // the card's drift, the strip's text and the giant column never stop
    crate::ui::pace::animate(&ctx);
}

/// Header background: grey turning story-dark as it fills the page, the
/// giant column and the dots.
fn header_paint(ui: &Ui, header: Rect, e: f32, m: &Clock) {
    let painter = ui.painter();
    let r = (26.0 * (1.0 - e)).round().clamp(0.0, 255.0) as u8;
    let bg = crate::widgets::lerp_color(kit::HEADER_GREY, kit::STORY_DARK, e);
    painter.rect_filled(header, CornerRadius { nw: 0, ne: 0, sw: r, se: r }, bg);
    let clip = painter.with_clip_rect(painter.clip_rect().intersect(header.shrink2(vec2(0.0, 0.0))));
    let giant = crate::widgets::lerp_color(kit::HEADER_TEXT, kit::STORY_TEXT, e);
    kit::paint_giant_column(&clip, ui.ctx(), header.shrink2(vec2(0.0, r as f32 * 0.4)), header.left() + header.width() * 0.86, giant, m.now);
    kit::paint_dots(&clip, header.shrink2(vec2(0.0, r as f32 * 0.3)), crate::widgets::lerp_color(kit::HEADER_DOTS, kit::STORY_DOTS, e), 1.0);
}

struct CardInfo<'a> {
    name: &'a str,
    number: &'a str,
    joined: &'a str,
    photo: Option<&'a egui::TextureHandle>,
    parts_hidden: bool,
    hidden: bool,
    recap_waiting: bool,
}

#[allow(clippy::too_many_arguments)]
fn header_card(st: &mut PageState, ui: &mut Ui, _cx: &mut Ctx, m: &Clock, geo: &Geo, header: Rect, hresp: &egui::Response, interactive: bool, info: &CardInfo, acts: &mut Vec<Act>) {
    let ctx = ui.ctx().clone();
    let dt = ctx.input(|i| i.stable_dt);
    let e = st.expand.value(m.now);
    let card_top = kit::lerp(geo.card_top_c, geo.card_top_e, e);
    let card = Rect::from_min_size(pos2(header.center().x - geo.card_w / 2.0, header.top() + card_top), vec2(geo.card_w, geo.card_h));
    st.card_rect = card;
    let flip = st.flip.value(m.now);
    let show_back = flip >= 0.5;
    let strip = card::strip_rect(card::back_body(card));

    // ---- pointer ----
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let origin = ui.input(|i| i.pointer.press_origin());
    let on_card_press = origin.is_some_and(|o| card.contains(o));
    let down = hresp.is_pointer_button_down_on();
    if !down {
        st.long_fired = false;
    }
    let travel = ui.input(|i| i.pointer.total_drag_delta()).map_or(0.0, |d| d.length());
    let mut pressed = false;
    if interactive && st.stage == Stage::Collapsed && e <= 0.001 {
        if down && on_card_press && travel < 6.0 {
            pressed = true;
            let held = ui.input(|i| i.pointer.press_start_time()).map_or(0.0, |t| m.now - t);
            if held >= 0.5 && !st.long_fired {
                st.long_fired = true;
                acts.push(Act::OpenSheet);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        if hresp.clicked() && on_card_press && !st.long_fired {
            let at = pointer.unwrap_or(Pos2::ZERO);
            acts.push(if st.parts.photo.expand(4.0).contains(at) {
                Act::EditPhoto
            } else if st.parts.name_rect.expand(4.0).contains(at) {
                Act::EditName
            } else {
                Act::OpenProfile
            });
        }
        if hresp.secondary_clicked() && pointer.is_some_and(|p| card.contains(p)) {
            acts.push(Act::OpenSheet);
        }
        if pointer.is_some_and(|p| card.contains(p)) && !info.hidden {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
    // ---- drags: tilt + pull (collapsed), swipe up / scratch (expanded) ----
    if interactive {
        let d = hresp.drag_delta();
        if hresp.dragged() {
            match st.stage {
                Stage::Collapsed | Stage::Pulling => {
                    st.drag_acc += d;
                    if (d.y > 0.0 && st.scroll_y <= 0.5) || st.stage == Stage::Pulling {
                        st.stage = Stage::Pulling;
                        st.pull = (st.pull + d.y).max(0.0);
                        st.expand.snap((st.pull * 0.62 / geo.pull_range).clamp(0.0, 0.8));
                        if st.pull <= 0.0 {
                            st.stage = Stage::Collapsed;
                        }
                    }
                }
                Stage::Expanded if st.scratching || (on_card_press && origin.is_some_and(|o| strip.contains(o)) && st.dissolve.target() == 0.0) => {
                    if let Some(pp) = pointer {
                        let local = (pp - strip.min).to_pos2();
                        let first = !st.scratching;
                        st.scratching = true;
                        st.scratch.stroke(local, strip.size(), 26.0 * (geo.card_w / 332.0).max(0.7), m.now as f32, first);
                        if st.scratch.revealed() >= 0.55 && st.dissolve.target() == 0.0 {
                            st.stage = Stage::Scanning;
                            st.scratching = false;
                            st.scratch.end();
                            st.dissolve.go(m, 1.0, Curve::FastOutSlowIn, 0.48, 0.0);
                            st.dissolve_done_at = Some(m.now + if m.animate { 0.48 / m.speed as f64 } else { 0.0 });
                        }
                    }
                }
                Stage::Expanded | Stage::Invalid => {
                    st.drag_dy += d.y;
                    st.expand.snap((1.0 + st.drag_dy.min(0.0) / geo.pull_range * 0.8).clamp(0.4, 1.0));
                }
                _ => {}
            }
        }
        if hresp.drag_stopped() {
            st.drag_acc = Vec2::ZERO;
            match st.stage {
                Stage::Pulling => {
                    let v = ui.input(|i| i.pointer.velocity().y);
                    if st.expand.value(m.now) > 0.16 || v > 1600.0 {
                        acts.push(Act::Expand);
                    } else {
                        st.collapse(m);
                    }
                }
                Stage::Expanded if st.scratching => {
                    st.scratching = false;
                    st.scratch.end();
                }
                Stage::Expanded | Stage::Invalid => {
                    if st.drag_dy < -64.0 {
                        st.collapse(m);
                    } else {
                        st.drag_dy = 0.0;
                        st.expand.go(m, 1.0, Curve::Emphasized, 0.3, 0.0);
                    }
                }
                _ => {}
            }
        }
        if st.stage == Stage::Expanded && pointer.is_some_and(|p| strip.contains(p)) && st.dissolve.target() == 0.0 {
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        }
    }

    // ---- the lean: the drag, the pointer hovering it, a slow drift ----
    let live = st.live();
    let (tx, ty) = if hresp.dragged() && live { ((-st.drag_acc.y * 0.07).clamp(-18.0, 18.0), (st.drag_acc.x * 0.09).clamp(-26.0, 26.0)) } else { (0.0, 0.0) };
    let (damp, stiff) = if tx == 0.0 && ty == 0.0 { (0.42, 200.0) } else { (1.0, 400.0) };
    let mut moving = st.tilt_x.step(m, dt, tx, damp, stiff);
    moving |= st.tilt_y.step(m, dt, ty, damp, stiff);
    let hover = pointer.filter(|p| live && interactive && card.expand(40.0).contains(*p) && !hresp.dragged());
    let (lx, ly) = match hover {
        Some(p) => {
            let d = (p - card.center()) / (card.size() / 2.0);
            ((-d.y * 5.0).clamp(-6.0, 6.0), (d.x * 7.0).clamp(-8.0, 8.0))
        }
        None => (0.0, 0.0),
    };
    moving |= st.lean_x.step(m, dt, lx, 1.0, 120.0);
    moving |= st.lean_y.step(m, dt, ly, 1.0, 120.0);
    moving |= st.press.step(m, dt, if pressed { 0.965 } else { 1.0 }, 0.72, 500.0);
    kit::keep_moving(&ctx, moving);
    let sway = if live && m.animate { 1.0 } else { 0.0 };
    let t = m.now as f32;
    let lean = if show_back { 0.5 } else { 1.0 };
    let rx = st.tilt_x.pos + st.lean_x.pos * lean + sway * (t * 0.7).cos() * 2.0 - if st.stage == Stage::Pulling { e * 14.0 } else { 0.0 };
    let ry_base = st.tilt_y.pos + st.lean_y.pos * lean + sway * (t * 0.9).sin() * 3.0;
    let ry = if show_back { flip * 180.0 - 180.0 + ry_base } else { flip * 180.0 + ry_base };

    // ---- the card ----
    if !info.hidden {
        let start = kit::mark(ui);
        if show_back {
            let payload = match &st.recap {
                Some(RecapState::Ready { year, month, .. }) => card::barcode_payload(Some((*year, *month))),
                _ => card::barcode_payload(None),
            };
            let modules = card::code128(&payload);
            let caption = card::barcode_caption(&payload, info.number);
            card::paint_back(ui, card, info.name, &modules, &caption, st.scan.value(m.now), st.verdict, m.now);
            let dissolve = st.dissolve.value(m.now);
            if dissolve < 1.0 && matches!(st.stage, Stage::Expanding | Stage::Expanded | Stage::Scanning) {
                st.scratch.paint(ui, strip, m.now, dissolve);
            }
        } else {
            let look = Look { name: info.name, number: info.number, joined: info.joined, photo: info.photo };
            st.parts = card::paint_front(ui, card, &look, if info.parts_hidden { 0.0 } else { 1.0 }, m.now, (1.0 - st.press.pos) / 0.035, true);
            // Hovering the picture or the name lights it: both can be edited from the card.
            if !info.parts_hidden && st.stage == Stage::Collapsed {
                let hover_at = ui.input(|i| i.pointer.hover_pos());
                let on_photo = hover_at.is_some_and(|p| st.parts.photo.expand(4.0).contains(p));
                let on_name = hover_at.is_some_and(|p| st.parts.name_rect.expand(4.0).contains(p));
                let hp = ctx.animate_bool_with_time(egui::Id::unique("idcard_photo_hover"), on_photo, 0.15);
                let hn = ctx.animate_bool_with_time(egui::Id::unique("idcard_name_hover"), on_name, 0.15);
                if hp > 0.0 {
                    let r = st.parts.photo;
                    ui.painter().circle_filled(r.center(), r.width() / 2.0, Color32::from_black_alpha((120.0 * hp) as u8));
                    kit::glyph(ui.painter(), Rect::from_center_size(r.center(), Vec2::splat(r.width() * 0.26)), Glyph::Pencil, Color32::WHITE.gamma_multiply(hp));
                }
                if hn > 0.0 {
                    let r = st.parts.name_rect;
                    ui.painter().hline(r.x_range(), r.bottom() - 1.0, egui::Stroke::new(1.5, Color32::WHITE.gamma_multiply(0.7 * hn)));
                }
            }
        }
        kit::tilt_since(ui, start, card, Tilt { rx, ry, scale: st.press.pos });
    }

    // ---- pull hint: a chevron that, with a recap waiting, turns into words now and then ----
    let content_in = st.content_in.value(m.now);
    let ha = (1.0 - e * 4.0).clamp(0.0, 1.0) * content_in;
    if ha > 0.0 {
        let bob = ((t * 2.4).sin() + 1.0) / 2.0 * 4.0;
        let c = pos2(header.center().x, header.top() + geo.card_top_c + geo.card_h + 14.0 + 15.0 + bob);
        let w = if info.recap_waiting && st.stage == Stage::Collapsed { hint_words(m.now) } else { 0.0 };
        let cs = 30.0 * (1.0 - 0.3 * w);
        kit::glyph(ui.painter(), Rect::from_center_size(c, Vec2::splat(cs)), Glyph::ChevronDown, Color32::from_white_alpha((89.0 * ha * (1.0 - w)) as u8));
        if w > 0.0 {
            let size = 13.0 * (0.85 + 0.15 * w);
            ui.painter().text(c, Align2::CENTER_CENTER, tr("pull down here!!"), kit::mono(size), Color32::from_white_alpha((153.0 * ha * w) as u8));
        }
        if interactive && st.stage == Stage::Collapsed {
            let hint_rect = Rect::from_center_size(c, vec2(200.0, 30.0));
            ui.interact(hint_rect, Id::unique("mochy_pull_hint"), Sense::hover()).on_hover_text(tr("Drag the card down, or scroll up here, for your recap"));
        }
    }

    // ---- under the expanded card: "scratch!", or why the code didn't scan ----
    let ta = ((e - 0.75) / 0.25).clamp(0.0, 1.0);
    if ta > 0.0 {
        let invalid = st.stage == Stage::Invalid;
        let y = header.top() + geo.card_top_e + geo.card_h + 34.0 + (1.0 - e) * 40.0;
        let x = header.center().x;
        let title_font = crate::ui::theme::heading(&ctx, 20.0);
        let title = if invalid { tr("come back later") } else { tr("scratch!") };
        let alpha = if invalid { 1.0 } else { 1.0 - st.dissolve.value(m.now) };
        ui.painter().text(pos2(x, y), Align2::CENTER_TOP, title, title_font, Color32::WHITE.gamma_multiply(ta * alpha));
        if invalid {
            let why = st.recap.as_ref().map(super::recap_not_yet_text).unwrap_or_default();
            ui.painter().text(pos2(x, y + 32.0), Align2::CENTER_TOP, why, crate::ui::theme::semibold(&ctx, 14.0), Color32::from_white_alpha((153.0 * ta) as u8));
            ui.painter().text(pos2(x, y + 80.0), Align2::CENTER_TOP, tr("drag up or press Esc to close"), kit::mono(12.0), Color32::from_white_alpha((90.0 * ta) as u8));
        } else if st.stage == Stage::Expanded {
            ui.painter().text(pos2(x, y + 34.0), Align2::CENTER_TOP, tr("drag over the silver strip with the mouse"), kit::mono(12.0), Color32::from_white_alpha((90.0 * ta * alpha) as u8));
        }
    }
}

/// 0 = the chevron, 1 = "pull down here!!": it turns into the words every
/// few seconds and back (3.6 s rest, 0.52 s in, 2.4 s hold, 0.52 s out).
fn hint_words(now: f64) -> f32 {
    let t = (now % 7.04) as f32;
    if t < 3.6 {
        0.0
    } else if t < 4.12 {
        crate::ui::motion::fast_out_slow_in((t - 3.6) / 0.52)
    } else if t < 6.52 {
        1.0
    } else {
        1.0 - crate::ui::motion::fast_out_slow_in((t - 6.52) / 0.52)
    }
}

// ---------------------------------------------------------------------------
// The cards under the header
// ---------------------------------------------------------------------------

/// A clickable dark card; returns the click and paints its hover.
fn page_card(ui: &mut Ui, id: Id, height: f32, interactive: bool) -> (Rect, egui::Response) {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, height), if interactive { Sense::click() } else { Sense::hover() });
    let hover = ui.ctx().animate_bool_with_time(id.with("hover"), resp.hovered(), 0.12);
    let k = kit::press(ui, &resp);
    let r = rect.shrink(k * 2.0);
    let fill = crate::widgets::lerp_color(kit::PAGE_CARD, Color32::from_rgb(0x1A, 0x1A, 0x1A), hover);
    ui.painter().rect_filled(r, CornerRadius::same(22), fill);
    (rect, if interactive { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp })
}

#[allow(clippy::too_many_arguments)]
fn content(st: &mut PageState, ui: &mut Ui, art: Option<&super::Art>, args: &PageArgs, stats: Option<&super::ProfileStats>, m: &Clock, interactive: bool, acts: &mut Vec<Act>) {
    let ctx = ui.ctx().clone();
    let id = Id::unique("mochy_page_cards");
    let grey = Color32::from_rgb(0x8A, 0x8A, 0x8A);
    ui.spacing_mut().item_spacing.y = 0.0;

    // ---- total listening time ----
    let total_ms = stats.map_or(0, |s| s.totals[0].ms);
    let minutes = (total_ms / 60_000).max(0);
    let hours = minutes / 60;
    let k = (ui.available_width() / 360.0).clamp(0.85, 1.2) * if hours >= 1000 { 0.8 } else if hours >= 100 { 0.9 } else { 1.0 };
    let (r, resp) = page_card(ui, id.with("time"), 136.0 * k.max(1.0), interactive);
    {
        let painter = ui.painter();
        let inner = r.shrink(20.0);
        let big = crate::ui::theme::bold(&ctx, 44.0 * k);
        let unit = crate::ui::theme::bold(&ctx, 18.0 * k);
        let mut x = inner.left();
        let top = inner.top();
        let s = kit::odometer(ui, id.with("hours"), pos2(x, top), &hours.to_string(), big.clone(), Color32::WHITE, -0.045);
        x += s.x + 1.0;
        let ug = painter.layout_no_wrap(tr("h").to_owned(), unit.clone(), Color32::WHITE);
        painter.galley_with_override_text_color(pos2(x, top + s.y - ug.size().y - 6.0 * k), ug.clone(), Color32::WHITE);
        x += ug.size().x + 14.0 * k;
        painter.rect_filled(Rect::from_min_size(pos2(x, top + (s.y - 34.0 * k) / 2.0), vec2(1.0, 34.0 * k)), 0.0, Color32::from_white_alpha(102));
        x += 1.0 + 14.0 * k;
        let s2 = kit::odometer(ui, id.with("minutes"), pos2(x, top), &(minutes % 60).to_string(), big, Color32::WHITE, -0.045);
        x += s2.x + 1.0;
        let mg = painter.layout_no_wrap(tr("m").to_owned(), unit, Color32::WHITE);
        painter.galley_with_override_text_color(pos2(x, top + s2.y - mg.size().y - 6.0 * k), mg, Color32::WHITE);
        let label = painter.layout(tr("Total Listening\ntime").to_owned(), kit::mono(14.0), grey, inner.right() - x - 40.0);
        painter.galley_with_override_text_color(pos2(inner.right() - label.size().x, top + (s.y - label.size().y) / 2.0), label, grey);
        let line_y = top + s.y + 14.0;
        painter.rect_filled(Rect::from_min_size(pos2(inner.left(), line_y), vec2(inner.width(), 1.0)), 0.0, Color32::from_rgb(0x47, 0x47, 0x47));
        painter.text(pos2(inner.left(), line_y + 12.0), Align2::LEFT_TOP, tr("View Stats  >"), crate::ui::theme::semibold(&ctx, 13.0), grey);
    }
    if resp.clicked() {
        acts.push(Act::Event(ProfileEvent::Navigate(Route::Stats)));
    }
    ui.add_space(16.0);

    // ---- version & about ----
    let update = args.update.clone();
    let (r, resp) = page_card(ui, id.with("version"), if update.is_some() { 128.0 } else { 110.0 }, interactive);
    let label = if update.is_some() { tr("Update") } else { tr("About app") };
    let capsule = {
        let painter = ui.painter();
        let inner = r.shrink(20.0);
        painter.text(inner.left_top(), Align2::LEFT_TOP, tr("Version & about app"), crate::ui::theme::semibold(&ctx, 13.0), Color32::from_rgb(0x9A, 0x9A, 0x9A));
        let vg = kit::spaced(painter, crate::updater::CURRENT_VERSION, crate::ui::theme::bold(&ctx, 44.0 * k.min(1.1)), Color32::WHITE, -0.045);
        let vy = inner.top() + 18.0;
        painter.galley_with_override_text_color(pos2(inner.left(), vy), vg.clone(), Color32::WHITE);
        if let Some(u) = &update {
            painter.text(pos2(inner.left(), vy + vg.size().y), Align2::LEFT_TOP, u, egui::FontId::proportional(12.0), Color32::from_rgb(0x88, 0xFF, 0x76));
        }
        // the capsule pops when its word changes
        if st.capsule.0 != label {
            let first = st.capsule.0.is_empty();
            st.capsule = (label.to_string(), if first { -10.0 } else { m.now });
        }
        let since = (m.now - st.capsule.1) as f32 * m.speed;
        let pop = if !m.animate || since > 1.5 {
            1.0
        } else if since < 0.09 {
            kit::lerp(1.0, 0.86, crate::ui::motion::fast_out_slow_in(since / 0.09))
        } else {
            0.86 + 0.14 * crate::ui::motion::spring(since - 0.09, 520f32.sqrt(), 0.38)
        };
        if since < 1.5 {
            ctx.request_repaint();
        }
        let lg = painter.layout_no_wrap(label.to_owned(), crate::ui::theme::semibold(&ctx, 13.0), Color32::WHITE);
        Rect::from_center_size(pos2(inner.right() - (lg.size().x + 32.0) / 2.0, r.center().y), (lg.size() + vec2(32.0, 16.0)) * pop)
    };
    let cap_resp = ui.interact(capsule, id.with("capsule"), if interactive { Sense::click() } else { Sense::hover() });
    {
        let hover = ctx.animate_bool_with_time(id.with("cap_hover"), cap_resp.hovered(), 0.12);
        let painter = ui.painter();
        painter.rect_filled(capsule, CornerRadius::same(255), crate::widgets::lerp_color(Color32::from_rgb(0x4D, 0x4D, 0x4D), Color32::from_rgb(0x5E, 0x5E, 0x5E), hover));
        painter.text(capsule.center(), Align2::CENTER_CENTER, label, crate::ui::theme::semibold(&ctx, 13.0 * (capsule.height() / 33.0).clamp(0.8, 1.2)), Color32::WHITE);
    }
    if cap_resp.clicked() {
        acts.push(Act::Event(if update.is_some() { ProfileEvent::ShowUpdate } else { ProfileEvent::Navigate(Route::SettingsPage(SettingsPage::About)) }));
    } else if resp.clicked() {
        acts.push(Act::Event(ProfileEvent::CheckUpdates));
    }
    ui.add_space(16.0);

    // ---- meet the developers ----
    let (r, resp) = page_card(ui, id.with("devs"), 54.0, interactive);
    let spread = ctx.animate_bool_with_time(id.with("spread"), resp.hovered() || resp.is_pointer_button_down_on(), 0.25);
    let spread = crate::ui::motion::spring(spread * 0.6, 420f32.sqrt(), 0.55).min(1.15);
    let face = 30.0;
    let x0 = r.left() + 16.0;
    for i in 0..2 {
        let c = pos2(x0 + face / 2.0 + i as f32 * face * (0.4 + 0.35 * spread), r.center().y);
        ui.painter().circle_filled(c, face / 2.0 + 1.5, kit::PAGE_CARD);
        let rr = Rect::from_center_size(c, Vec2::splat(face));
        kit::photo(ui.painter(), rr, art.map(|a| &a.devs[i]), kit::CIRCLE, None, 1.0);
    }
    let tx = x0 + face + face * 0.4 + 12.0;
    let g = kit::trunc(ui.painter(), tr("meet da dev and contributors :3"), crate::ui::theme::bold(&ctx, 15.0), Color32::from_rgb(0x9A, 0x9A, 0x9A), r.right() - tx - 16.0);
    ui.painter().galley_with_override_text_color(pos2(tx, r.center().y - g.size().y / 2.0), g, Color32::from_rgb(0x9A, 0x9A, 0x9A));
    if resp.clicked() {
        acts.push(Act::Devs);
    }
    ui.add_space(16.0);

    // ---- Discord ----
    let (r, resp) = page_card(ui, id.with("discord"), 54.0, interactive);
    let c = pos2(r.left() + 16.0 + face / 2.0, r.center().y);
    ui.painter().circle_filled(c, face / 2.0, Color32::WHITE);
    kit::photo(ui.painter(), Rect::from_center_size(c, Vec2::splat(face)), art.map(|a| &a.discord), Color32::WHITE, None, 1.0);
    let g = kit::trunc(ui.painter(), tr("Join mochy’s discord server!"), crate::ui::theme::bold(&ctx, 15.0), Color32::WHITE, r.right() - c.x - 40.0);
    ui.painter().galley_with_override_text_color(pos2(c.x + face / 2.0 + 12.0, r.center().y - g.size().y / 2.0), g, Color32::WHITE);
    if resp.clicked() {
        ctx.open_url(egui::OpenUrl::new_tab(super::DISCORD_URL));
    }
    resp.on_hover_text(super::DISCORD_URL);
    ui.add_space(28.0);

    // ---- settings ----
    ui.label(egui::RichText::new(tr("Settings")).font(crate::ui::theme::heading(&ctx, 15.0)).color(Color32::WHITE));
    ui.add_space(10.0);
    let (r, resp) = page_card(ui, id.with("settings"), 64.0, interactive);
    let c = pos2(r.left() + 16.0 + 18.0, r.center().y);
    ui.painter().circle_filled(c, 18.0, Color32::from_rgb(0xD9, 0xD9, 0xD9));
    crate::widgets::icons::paint(ui.painter(), Rect::from_center_size(c, Vec2::splat(18.0)), crate::widgets::icons::Icon::Settings, Color32::from_rgb(0x23, 0x23, 0x23));
    ui.painter().text(pos2(c.x + 18.0 + 14.0, r.center().y), Align2::LEFT_CENTER, tr("Open settings"), crate::ui::theme::semibold(&ctx, 17.0), Color32::WHITE);
    if resp.clicked() {
        acts.push(Act::Event(ProfileEvent::Navigate(Route::Settings)));
    }
    ui.add_space(120.0);
    let _ = (m, Stroke::NONE, Pos2::ZERO);
}

