//! "Who's listening?" (Android `WhosListening.kt`): with more than one
//! profile, the app starts behind a black cover and this page slides up
//! with its circles rising in one after another. Picking the open profile
//! slides it back down; anyone else restarts the app into them. A profile
//! with a passcode asks for it first (with its backup question when
//! forgotten), and a new profile can be made from here.

use egui::emath::TSTransform;
use egui::{Align2, Color32, CornerRadius, Id, LayerId, Order, Rect, Sense, Ui, Vec2, pos2, vec2};
use mochy_storage::profiles::{self as store, Profile};

use super::kit::{self, Anim, Clock, Curve, Glyph};
use super::sheets::{self, Create, EntryOut, EntryState, Forgot};
use super::{ProfileEvent, ProfileUi};
use crate::actions::Ctx;
use crate::ui::i18n::tr;

enum Page {
    Pick,
    Unlock { id: String, entry: EntryState },
    Create(Box<Create>),
    Forgot { id: String, f: Forgot },
}

impl Page {
    fn depth(&self) -> u8 {
        match self {
            Page::Pick => 0,
            Page::Unlock { .. } | Page::Create(_) => 1,
            Page::Forgot { .. } => 2,
        }
    }
}

pub(super) struct Who {
    page: Page,
    presence: Anim,
    reveal: Anim,
    started: bool,
    leaving: bool,
    opening: Option<String>,
    /// The page change slide: 0 just changed … 1 settled; +1 forward, −1 back.
    slide: Anim,
    dir: f32,
}

impl Default for Who {
    fn default() -> Self {
        Who { page: Page::Pick, presence: Anim::at(0.0), reveal: Anim::at(0.0), started: false, leaving: false, opening: None, slide: Anim::at(1.0), dir: 1.0 }
    }
}

impl Who {
    fn go(&mut self, m: &Clock, page: Page) {
        self.dir = if page.depth() >= self.page.depth() { 1.0 } else { -1.0 };
        self.page = page;
        self.slide = Anim::at(0.0);
        self.slide.go(m, 1.0, Curve::Emphasized, 0.4, 0.0);
    }

    #[cfg(debug_assertions)]
    pub fn debug_unlock(&mut self, id: String) {
        self.page = Page::Unlock { id, entry: EntryState::default() };
    }
}

/// Esc / Back: one page back (the circles themselves can't be skipped).
pub(super) fn back(p: &mut ProfileUi) -> bool {
    let Some(w) = &mut p.who else { return false };
    if w.opening.is_some() {
        return true;
    }
    let m = Clock { now: 0.0, speed: 1.0, animate: false };
    match &w.page {
        Page::Forgot { id, .. } => {
            let id = id.clone();
            w.go(&m, Page::Unlock { id, entry: EntryState::default() });
        }
        Page::Unlock { .. } | Page::Create(_) => w.go(&m, Page::Pick),
        Page::Pick => {}
    }
    true
}

/// "1 + index" stagger of the content rising in (760 ms total, 480 ms each, 70 ms apart).
fn reveal_at(progress: f32, order: usize) -> f32 {
    let ms = progress * 760.0 - order as f32 * 70.0;
    kit::emphasized((ms / 480.0).clamp(0.0, 1.0))
}

enum Act {
    Open(String),
    Go(Page),
    Restart,
    Toast(String),
}

pub(super) fn show(p: &mut ProfileUi, ctx: &egui::Context, cx: &mut Ctx, m: &Clock) {
    let Some(mut w) = p.who.take() else { return };
    if !w.started {
        w.started = true;
        w.presence.go(m, 1.0, Curve::Emphasized, 0.56, 0.05);
        w.reveal.go(m, 1.0, Curve::Linear, 0.76, 0.17);
    }
    if w.leaving && !w.presence.running(m.now) {
        store::clear_must_pick();
        return; // gone: the app shows
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        p.who = Some(w);
        back(p);
        w = p.who.take().unwrap_or_default();
    }
    let screen = ctx.content_rect();
    let presence = w.presence.value(m.now);
    let mut acts = Vec::new();

    // black over the app until someone is picked, so a locked profile never shows through
    let cover_id = Id::unique("whos_listening_cover");
    egui::Area::new(cover_id).order(Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
        let (r, _) = ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
        let a = if w.leaving { presence } else { 1.0 };
        ui.painter().rect_filled(r, 0.0, Color32::BLACK.gamma_multiply(a));
    });
    ctx.move_to_top(LayerId::new(Order::Foreground, cover_id));

    let panel_id = Id::unique("whos_listening_panel");
    let layer = LayerId::new(Order::Foreground, panel_id);
    ctx.set_transform_layer(layer, TSTransform::from_translation(vec2(0.0, (1.0 - presence) * screen.height())));
    let reg = p.reg.clone();
    egui::Area::new(panel_id).order(Order::Foreground).fixed_pos(screen.min).interactable(w.opening.is_none() && !w.leaving).show(ctx, |ui| {
        ui.set_clip_rect(screen);
        ui.painter().rect_filled(screen, 0.0, kit::SHEET);
        let col_w = (screen.width() - 60.0).min(560.0);
        let col = Rect::from_min_max(pos2(screen.center().x - col_w / 2.0, screen.top() + 52.0), pos2(screen.center().x + col_w / 2.0, screen.bottom() - 22.0));
        // the page change: in from the side it's going, a touch small, fading in
        let s = w.slide.value(m.now);
        let start = kit::mark(ui);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(col).id_salt(("whos_page", w.page.depth())));
        child.multiply_opacity(crate::ui::motion::fast_out_slow_in(s / 0.75));
        child.spacing_mut().item_spacing.y = 0.0;
        page(p, &mut child, cx, m, &mut w, &reg, col, &mut acts);
        if s < 1.0 {
            kit::transform_since(ui, start, col.center(), 0.97 + 0.03 * s, vec2(w.dir * col_w / 3.0 * (1.0 - s), 0.0));
            crate::ui::pace::transition(ui.ctx());
        }
    });
    ctx.move_to_top(layer);
    if w.presence.running(m.now) || w.reveal.running(m.now) {
        crate::ui::pace::transition(ctx);
    }
    for a in acts {
        match a {
            Act::Open(id) => {
                w.opening = Some(id.clone());
                if id == p.reg.active {
                    w.leaving = true;
                    w.presence.go(m, 0.0, Curve::Close, 0.42, 0.0);
                } else if p.update_registry(|r| r.active = id.clone()) {
                    p.restart(true);
                }
            }
            Act::Go(pg) => w.go(m, pg),
            Act::Restart => p.restart(true),
            Act::Toast(t) => p.emit(ProfileEvent::Toast(t)),
        }
    }
    p.who = Some(w);
}

#[allow(clippy::too_many_arguments)]
fn page(p: &mut ProfileUi, ui: &mut Ui, cx: &mut Ctx, m: &Clock, w: &mut Who, reg: &store::Registry, col: Rect, acts: &mut Vec<Act>) {
    let reveal = w.reveal.value(m.now);
    match &mut w.page {
        Page::Pick => {
            let opening = w.opening.clone();
            pick_page(p, ui, cx, reg, col, reveal, opening.as_deref(), acts);
        }
        Page::Unlock { id, entry } => {
            let Some(prof) = reg.get(id).cloned() else {
                acts.push(Act::Go(Page::Pick));
                return;
            };
            ui.add_space(40.0);
            let photo = p.photo_tex(cx, &prof);
            match sheets::passcode_entry(ui, m, entry, &prof, photo.as_ref(), tr("Enter passcode"), true, true) {
                EntryOut::Unlocked => acts.push(Act::Open(prof.id.clone())),
                EntryOut::Forgot => acts.push(Act::Go(Page::Forgot { id: prof.id.clone(), f: Forgot::new() })),
                EntryOut::None => {}
            }
            ui.add_space(24.0);
            if kit::pill(ui, tr("Back"), true, Color32::WHITE, None).clicked() {
                acts.push(Act::Go(Page::Pick));
            }
        }
        Page::Forgot { id, f } => {
            let Some(prof) = reg.get(id).cloned() else {
                acts.push(Act::Go(Page::Pick));
                return;
            };
            ui.add_space(40.0);
            let photo = p.photo_tex(cx, &prof);
            let mut toast = None;
            if sheets::forgot_page(ui, &prof, photo.as_ref(), f, &mut toast) {
                acts.push(Act::Open(prof.id.clone()));
            }
            if let Some(t) = toast {
                acts.push(Act::Toast(t));
            }
            ui.add_space(14.0);
            if kit::pill(ui, tr("Back"), true, Color32::WHITE, None).clicked() {
                acts.push(Act::Go(Page::Unlock { id: prof.id.clone(), entry: EntryState::default() }));
            }
        }
        Page::Create(c) => {
            ui.add_space(20.0);
            let mut toast = None;
            let made = egui::ScrollArea::vertical().id_salt("whos_create").show(ui, |ui| sheets::create_page(ui, c, &mut toast)).inner;
            if let Some(t) = toast {
                acts.push(Act::Toast(t));
            }
            if made.is_some() {
                p.set_registry(store::load());
                acts.push(Act::Restart);
            } else if c.busy.is_none() {
                ui.add_space(14.0);
                if kit::pill(ui, tr("Back"), true, Color32::WHITE, None).clicked() {
                    acts.push(Act::Go(Page::Pick));
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn pick_page(p: &ProfileUi, ui: &mut Ui, cx: &mut Ctx, reg: &store::Registry, col: Rect, reveal: f32, opening: Option<&str>, acts: &mut Vec<Act>) {
    let ctx = ui.ctx().clone();
    let n = reg.profiles.len();
    let size = if n <= 4 { 132.0 } else { 112.0 };
    let gap = if n <= 4 { 22.0 } else { 18.0 };
    // the title, centred on two lines
    let t = reveal_at(reveal, 0);
    let start = kit::mark(ui);
    ui.scope(|ui| {
        ui.multiply_opacity(t);
        kit::title(ui, tr("Who's\nListening?"), true);
    });
    kit::transform_since(ui, start, col.center(), 1.0, vec2(0.0, (1.0 - t) * 26.0));
    // the circles, centred between the title and the pill
    let item_w = size + 8.0;
    let per_row = (((col.width() + gap) / (item_w + gap)).floor() as usize).max(1);
    let rows = n.div_ceil(per_row);
    let item_h = size + 8.0 + 10.0 + 20.0;
    let block_h = rows as f32 * item_h + (rows.saturating_sub(1)) as f32 * 24.0;
    let free_top = ui.cursor().top();
    let free_bottom = col.bottom() - 70.0;
    let top = free_top + ((free_bottom - free_top - block_h) / 2.0).max(24.0);
    for (i, prof) in reg.profiles.iter().enumerate() {
        let row = i / per_row;
        let in_row = (n - row * per_row).min(per_row);
        let k = i % per_row;
        let row_w = in_row as f32 * item_w + (in_row as f32 - 1.0) * gap;
        let x = col.center().x - row_w / 2.0 + k as f32 * (item_w + gap);
        let y = top + row as f32 * (item_h + 24.0);
        let rect = Rect::from_min_size(pos2(x, y), vec2(item_w, item_h));
        if circle(p, ui, cx, rect, size, prof, reveal_at(reveal, (1 + i).min(5)), opening, i) {
            if prof.has_passcode() {
                acts.push(Act::Go(Page::Unlock { id: prof.id.clone(), entry: EntryState::default() }));
            } else {
                acts.push(Act::Open(prof.id.clone()));
            }
        }
    }
    // "or" + create
    let b = reveal_at(reveal, (1 + n).min(5));
    let pill_rect = Rect::from_min_max(pos2(col.left(), col.bottom() - 64.0), col.max);
    let start = kit::mark(ui);
    let mut pu = ui.new_child(egui::UiBuilder::new().max_rect(pill_rect).id_salt("whos_create_pill"));
    pu.multiply_opacity(b);
    if kit::or_pill(&mut pu, tr("Create new profile"), opening.is_none()).clicked() {
        acts.push(Act::Go(Page::Create(Box::default())));
    }
    kit::transform_since(ui, start, col.center(), 1.0, vec2(0.0, (1.0 - b) * 22.0));
    let _ = ctx;
}

/// A profile's circle with their name under it and a little lock for one
/// with a passcode; true when clicked.
#[allow(clippy::too_many_arguments)]
fn circle(p: &ProfileUi, ui: &mut Ui, cx: &mut Ctx, rect: Rect, size: f32, prof: &Profile, r: f32, opening: Option<&str>, i: usize) -> bool {
    let ctx = ui.ctx().clone();
    let enabled = opening.is_none();
    let resp = ui.interact(rect, Id::unique(("whos_circle", i)), if enabled { Sense::click() } else { Sense::hover() });
    let press = kit::press(ui, &resp);
    let hover = ctx.animate_bool_with_time(resp.id.with("hover"), resp.hovered() && enabled, 0.15);
    let s = (1.0 - 0.07 * press) * (0.86 + 0.14 * r) * (1.0 + 0.03 * hover);
    let start = kit::mark(ui);
    ui.scope(|ui| {
        ui.multiply_opacity(r);
        let c = pos2(rect.center().x, rect.top() + 4.0 + size / 2.0);
        let photo = p.photo_tex(cx, prof);
        kit::photo(ui.painter(), Rect::from_center_size(c, Vec2::splat(size)), photo.as_ref(), kit::CIRCLE, prof.name.trim().chars().next(), 1.0);
        if opening == Some(prof.id.as_str()) {
            egui::Spinner::new().size(size * 0.36).color(Color32::WHITE).paint_at(ui, Rect::from_center_size(c, Vec2::splat(size * 0.36)));
        }
        if prof.has_passcode() {
            let b = c + Vec2::splat(size * 0.5 * std::f32::consts::FRAC_1_SQRT_2);
            ui.painter().circle_filled(b, 15.0, kit::SHEET);
            ui.painter().circle_filled(b, 11.0, kit::PILL);
            kit::glyph(ui.painter(), Rect::from_center_size(b, Vec2::splat(13.0)), Glyph::Lock, Color32::WHITE);
        }
        let name = if prof.name.trim().is_empty() { tr("No name yet").to_string() } else { prof.name.clone() };
        let g = kit::trunc(ui.painter(), &name, crate::ui::theme::bold(&ctx, 14.0), kit::SUBTITLE, rect.width());
        ui.painter().galley_with_override_text_color(pos2(rect.center().x - g.size().x / 2.0, c.y + size / 2.0 + 10.0), g, kit::SUBTITLE);
        if hover > 0.0 {
            ui.painter().circle_stroke(c, size / 2.0 + 3.0, egui::Stroke::new(2.0, Color32::from_white_alpha((120.0 * hover) as u8)));
        }
    });
    kit::transform_since(ui, start, rect.center(), s, vec2(0.0, (1.0 - r) * 34.0));
    let _ = (Align2::CENTER_CENTER, CornerRadius::ZERO);
    enabled && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}
