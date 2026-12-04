//! The profile sheets (Android `ProfilesSheet.kt`, `EditProfileSheet.kt`,
//! `PasscodeSheets.kt`, `ProfilePages.kt`, `ProfilePieces.kt`,
//! `ProfileSheetHost.kt`): one stack of bottom sheets rising on the Now
//! Playing sheet's critically damped spring. A sheet pushed on top makes
//! the one under it recede, and it comes forward again when that closes.
//! Holding the ID card morphs the card into the open profile's row of the
//! profiles sheet (and back when it closes).

use egui::emath::TSTransform;
use egui::{Align2, Color32, CornerRadius, Id, LayerId, Order, Rect, Sense, TextureHandle, Ui, Vec2, pos2, vec2};
use mochy_storage::profiles::{self as store, LockCheck, Profile, Secret};

use super::card::{self, Look};
use super::kit::{self, Anim, Clock, Curve, Glyph, Tilt};
use super::{ProfileEvent, ProfileUi, Task};
use crate::actions::Ctx;
use crate::ui::i18n::tr;
use crate::ui::sheet::Sheet;

// ---------------------------------------------------------------------------
// Stack
// ---------------------------------------------------------------------------

#[derive(Default)]
pub(super) struct Sheets {
    stack: Vec<Entry>,
    next_id: u64,
    /// The ID card flying into / out of the profiles sheet's row.
    fly: Option<CardFly>,
    export: Option<std::time::Instant>,
}

struct Entry {
    kind: Kind,
    motion: Sheet,
    closing: bool,
    /// Busy (saving, restarting): can't be dismissed.
    locked: bool,
    id: u64,
    height: f32,
}

enum Kind {
    Profiles { busy: Option<String> },
    Edit(Edit),
    Passcode(PassFlow),
    Backup(Backup),
    Unlock(Unlock),
    Delete(Delete),
    Create(Create),
    Devs,
}

struct CardFly {
    from: Rect,
    tilt: Tilt,
    /// The open profile's row at rest (screen space), from the last frame.
    row: Option<Rect>,
    /// The profiles sheet's presence and whether something covers it.
    presence: f32,
    covered: bool,
}

impl Sheets {
    pub fn is_open(&self) -> bool {
        !self.stack.is_empty()
    }

    /// The Mochy page's card is hidden: its copy is the profiles sheet's row.
    pub fn card_hidden(&self) -> bool {
        self.fly.is_some()
    }

    fn push(&mut self, kind: Kind) {
        self.next_id += 1;
        self.stack.push(Entry { kind, motion: Sheet::default(), closing: false, locked: false, id: self.next_id, height: 420.0 });
    }

    /// Back / Esc: close the top sheet.
    pub fn back(&mut self, _m: &Clock) -> bool {
        match self.stack.iter_mut().rev().find(|e| !e.closing) {
            Some(e) => {
                if !e.locked {
                    e.closing = true;
                }
                true
            }
            None => false,
        }
    }
}

pub(super) fn open_profiles(p: &mut ProfileUi, from: Rect, tilt: Tilt) {
    if p.sheets.stack.iter().any(|e| matches!(e.kind, Kind::Profiles { .. }) && !e.closing) {
        return;
    }
    p.sheets.fly = from.is_positive().then_some(CardFly { from, tilt, row: None, presence: 0.0, covered: false });
    p.sheets.push(Kind::Profiles { busy: None });
}

pub(super) fn open_edit(p: &mut ProfileUi, id: &str) {
    open_edit_focus(p, id, EditFocus::None);
}

/// What the edit sheet starts on when opened from the ID card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EditFocus {
    None,
    /// The name field, with the cursor in it.
    Name,
    /// The picture: the file picker opens right away.
    Photo,
}

pub(super) fn open_edit_focus(p: &mut ProfileUi, id: &str, focus: EditFocus) {
    let Some(prof) = p.reg.get(id).cloned() else { return };
    p.sheets.push(Kind::Edit(Edit { id: prof.id.clone(), name: prof.name.clone(), photo: None, picking: None, saving: false, focus }));
}

pub(super) fn open_devs(p: &mut ProfileUi) {
    p.sheets.push(Kind::Devs);
}

#[cfg(debug_assertions)]
pub(super) fn debug_open(p: &mut ProfileUi, what: &str) {
    let id = p.active().id;
    match what {
        "edit" => open_edit(p, &id),
        "profiles" => open_profiles(p, Rect::NOTHING, Tilt::FLAT),
        "passcode" => p.sheets.push(Kind::Passcode(PassFlow::new(id, Mode::Set))),
        "create" => p.sheets.push(Kind::Create(Create::default())),
        "devs" => open_devs(p),
        _ => {}
    }
}

/// What a sheet asked for this frame.
enum Out {
    Close,
    Lock(bool),
    Push(Kind),
    Switch(String),
    Edit(String),
    Event(ProfileEvent),
    Restart(bool),
    Reload,
    Export,
}

pub(super) fn show(p: &mut ProfileUi, ctx: &egui::Context, cx: &mut Ctx, m: &Clock) {
    poll_export(p);
    if p.sheets.stack.is_empty() {
        p.sheets.fly = None;
        return;
    }
    let screen = ctx.content_rect();
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        p.sheets.back(m);
        ctx.memory_mut(|mem| {
            if let Some(f) = mem.focused() {
                mem.surrender_focus(f);
            }
        });
    }
    let mut stack = std::mem::take(&mut p.sheets.stack);
    // presences first: the dim and the recede depend on the ones above
    let pres: Vec<f32> = stack.iter_mut().map(|e| e.motion.step(ctx, !e.closing, m.speed, m.animate)).collect();
    let dim = pres.iter().cloned().fold(0.0f32, f32::max);
    let top_locked = stack.iter().rev().find(|e| !e.closing).is_some_and(|e| e.locked);

    // ---- the dim behind them; a click on it closes the top sheet ----
    let dim_id = Id::unique("profile_sheets_dim");
    egui::Area::new(dim_id).order(Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
        let (r, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
        ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha((150.0 * dim) as u8));
        if resp.clicked() && !top_locked {
            p.sheets.back(m);
            if let Some(e) = stack.iter_mut().rev().find(|e| !e.closing) {
                e.closing = true;
            }
        }
    });
    ctx.move_to_top(LayerId::new(Order::Foreground, dim_id));

    let mut outs: Vec<(usize, Out)> = Vec::new();
    let n = stack.len();
    for i in 0..n {
        let s = pres[i];
        let above: f32 = pres[i + 1..].iter().sum::<f32>().min(1.0);
        let e = &mut stack[i];
        let w = (screen.width() - 32.0).min(560.0);
        let h = e.height.min(screen.height() * 0.92);
        let rest = Rect::from_min_size(pos2(screen.center().x - w / 2.0, screen.bottom() - h), vec2(w, h));
        let area_id = Id::unique(("profile_sheet", e.id));
        let layer = LayerId::new(Order::Foreground, area_id);
        // slide up from below; recede (smaller, a little up) under the next one
        let k = 1.0 - 0.06 * above;
        let slide = (1.0 - s) * (h + 24.0) - 14.0 * above;
        let pivot = rest.center_top();
        ctx.set_transform_layer(layer, TSTransform::new(pivot.to_vec2() * (1.0 - k) + vec2(0.0, slide), k));
        let interactive = above < 0.01 && !e.closing;
        let mut measured = None;
        egui::Area::new(area_id).order(Order::Foreground).fixed_pos(rest.min).interactable(interactive).show(ctx, |ui| {
            ui.set_clip_rect(Rect::from_min_size(rest.min, vec2(w, screen.height())));
            let painter = ui.painter();
            let panel = Rect::from_min_size(rest.min, vec2(w, h + 40.0));
            painter.rect_filled(panel, CornerRadius { nw: 32, ne: 32, sw: 0, se: 0 }, kit::SHEET);
            if above > 0.0 {
                painter.rect_filled(panel, CornerRadius { nw: 32, ne: 32, sw: 0, se: 0 }, Color32::from_black_alpha((90.0 * above) as u8));
            }
            painter.rect_filled(Rect::from_center_size(pos2(rest.center().x, rest.top() + 12.0), vec2(36.0, 4.0)), CornerRadius::same(2), Color32::from_white_alpha(70));
            let inner = Rect::from_min_max(rest.min + vec2(22.0, 30.0), pos2(rest.right() - 22.0, rest.bottom() - 18.0));
            let mut cu = ui.new_child(egui::UiBuilder::new().max_rect(inner).id_salt(("profile_sheet_body", e.id)));
            let out = egui::ScrollArea::vertical().id_salt(("profile_sheet_scroll", e.id)).max_height(inner.height()).auto_shrink([false, true]).show(&mut cu, |ui| {
                ui.set_width(inner.width());
                let mut local = Vec::new();
                body(p, ui, cx, m, e, &mut local);
                local
            });
            measured = Some(out.content_size.y + 48.0);
            for o in out.inner {
                outs.push((i, o));
            }
            if above > 0.0 && above < 0.999 || s < 0.999 {
                crate::ui::pace::transition(ui.ctx());
            }
        });
        ctx.move_to_top(layer);
        if let Some(mh) = measured {
            e.height = mh.max(160.0);
        }
    }
    // the card's flight into the row
    let profiles_idx = stack.iter().position(|e| matches!(e.kind, Kind::Profiles { .. }));
    if let (Some(fly), Some(pi)) = (&mut p.sheets.fly, profiles_idx) {
        fly.presence = pres[pi];
        fly.covered = pres[pi + 1..].iter().any(|v| *v > 0.001);
    }
    // apply what the sheets asked for
    for (i, o) in outs {
        match o {
            Out::Close => stack[i].closing = true,
            Out::Lock(l) => stack[i].locked = l,
            Out::Push(k) => p.sheets.push(k),
            Out::Switch(id) => {
                if p.update_registry(|r| r.active = id.clone()) {
                    lock_all(&mut stack);
                    p.restart(true);
                }
            }
            Out::Edit(id) => open_edit(p, &id),
            Out::Event(e) => p.emit(e),
            Out::Restart(picked) => {
                lock_all(&mut stack);
                p.restart(picked);
            }
            Out::Reload => p.set_registry(store::load()),
            Out::Export => export(p),
        }
    }
    // drop the ones that slid away
    let mut keep = Vec::new();
    for (i, e) in stack.into_iter().enumerate() {
        if e.closing && pres[i] <= 0.001 {
            if matches!(e.kind, Kind::Profiles { .. }) {
                p.sheets.fly = None;
            }
            continue;
        }
        keep.push(e);
    }
    keep.append(&mut p.sheets.stack);
    p.sheets.stack = keep;
    fly_card(p, ctx, cx, m);
}

fn lock_all(stack: &mut [Entry]) {
    for e in stack {
        e.locked = true;
    }
}

fn body(p: &mut ProfileUi, ui: &mut Ui, cx: &mut Ctx, m: &Clock, e: &mut Entry, out: &mut Vec<Out>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    match &mut e.kind {
        Kind::Profiles { busy } => profiles_body(p, ui, cx, busy, out),
        Kind::Edit(s) => edit_body(p, ui, cx, s, out),
        Kind::Passcode(s) => passcode_body(p, ui, cx, m, s, out),
        Kind::Backup(s) => backup_body(p, ui, cx, m, s, out),
        Kind::Unlock(s) => unlock_body(p, ui, cx, m, s, out),
        Kind::Delete(s) => delete_body(p, ui, cx, m, s, out),
        Kind::Create(s) => create_body(p, ui, cx, s, out),
        Kind::Devs => devs_body(p, ui),
    }
}

// ---------------------------------------------------------------------------
// The profiles sheet
// ---------------------------------------------------------------------------

/// The row the ID card turns into: picture, name and card number, with
/// the card's side strip on the right.
fn row_face(ui: &Ui, rect: Rect, p: &Profile, photo: Option<&TextureHandle>, busy: bool, alpha: f32, hover: f32) {
    let painter = ui.painter();
    let ctx = ui.ctx();
    let fill = crate::widgets::lerp_color(Color32::from_rgb(0x2F, 0x2F, 0x2F), Color32::from_rgb(0x38, 0x38, 0x38), hover);
    painter.rect_filled(rect, CornerRadius::same(22), fill.gamma_multiply(alpha));
    let strip = Rect::from_min_max(pos2(rect.right() - 22.0, rect.top()), rect.max);
    painter.rect_filled(strip, CornerRadius { nw: 0, sw: 0, ne: 22, se: 22 }, kit::PHOTO_GREY.gamma_multiply(alpha));
    let c = pos2(rect.left() + 16.0 + 25.0, rect.center().y);
    let letter = p.name.trim().chars().next();
    kit::photo(painter, Rect::from_center_size(c, Vec2::splat(50.0)), photo, kit::CIRCLE, letter, alpha);
    if busy {
        egui::Spinner::new().size(22.0).paint_at(ui, Rect::from_center_size(c, Vec2::splat(22.0)));
    }
    let x = c.x + 25.0 + 20.0;
    let max_w = strip.left() - x - if p.has_passcode() { 40.0 } else { 12.0 };
    let name = if p.name.trim().is_empty() { tr("No name yet").to_string() } else { p.name.clone() };
    let ng = kit::trunc(painter, &name, crate::ui::theme::bold(ctx, 16.0), Color32::WHITE, max_w);
    let num = if p.card.is_empty() { p.id.to_uppercase() } else { p.card.clone() };
    let cg = kit::spaced(painter, &num, crate::ui::theme::semibold(ctx, 10.0), kit::MUTED, 0.06);
    let top = rect.center().y - (ng.size().y + cg.size().y) / 2.0;
    painter.galley_with_override_text_color(pos2(x, top), ng.clone(), Color32::WHITE.gamma_multiply(alpha));
    painter.galley_with_override_text_color(pos2(x, top + ng.size().y), cg, kit::MUTED.gamma_multiply(alpha));
    if p.has_passcode() {
        kit::glyph(painter, Rect::from_center_size(pos2(strip.left() - 20.0, rect.center().y), Vec2::splat(16.0)), Glyph::Lock, kit::MUTED.gamma_multiply(alpha));
    }
}

/// The small pills under a row ("ed", "dl", export).
fn icon_pill(ui: &mut Ui, id: Id, enabled: bool, tip: &str, paint: impl FnOnce(&egui::Painter, Rect, Color32)) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(42.0, 30.0), if enabled { Sense::click() } else { Sense::hover() });
    let k = 1.0 - 0.08 * kit::press(ui, &resp);
    let hover = ui.ctx().animate_bool_with_time(id.with("hover"), resp.hovered() && enabled, 0.12);
    let r = Rect::from_center_size(rect.center(), rect.size() * k);
    let a = if enabled { 1.0 } else { 0.35 };
    ui.painter().rect_filled(r, CornerRadius::same(15), crate::widgets::lerp_color(kit::PILL, Color32::from_rgb(0x3A, 0x3A, 0x3A), hover).gamma_multiply(a));
    paint(ui.painter(), Rect::from_center_size(r.center(), Vec2::splat(16.0)), Color32::WHITE.gamma_multiply(a));
    let resp = resp.on_hover_text(tip);
    enabled && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn profiles_body(p: &mut ProfileUi, ui: &mut Ui, cx: &mut Ctx, busy: &mut Option<String>, out: &mut Vec<Out>) {
    let ctx = ui.ctx().clone();
    ui.label(egui::RichText::new(tr("Profile")).font(crate::ui::theme::bold(&ctx, 20.0)).color(Color32::WHITE));
    ui.add_space(14.0);
    let active_id = p.reg.active.clone();
    let ordered: Vec<Profile> = p.reg.ordered().into_iter().cloned().collect();
    let real_row_shown = p.sheets.fly.as_ref().is_none_or(|f| f.covered || f.presence >= 0.998 || f.row.is_none());
    for (n, prof) in ordered.iter().enumerate() {
        let open = prof.id == active_id;
        let w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(vec2(w, 84.0), if open || busy.is_some() { Sense::hover() } else { Sense::click() });
        let hover = ctx.animate_bool_with_time(resp.id.with("hover"), resp.hovered() && !open, 0.12);
        let k = 1.0 - 0.02 * kit::press(ui, &resp);
        let r = Rect::from_center_size(rect.center(), rect.size() * k);
        let photo = p.photo_tex(cx, prof);
        if open && let Some(f) = &mut p.sheets.fly {
            f.row = Some(rect);
        }
        if !open || real_row_shown {
            row_face(ui, r, prof, photo.as_ref(), busy.as_deref() == Some(prof.id.as_str()), 1.0, hover);
        }
        if resp.clicked() {
            if prof.has_passcode() {
                out.push(Out::Push(Kind::Unlock(Unlock::new(prof.id.clone(), Then::Switch))));
            } else {
                *busy = Some(prof.id.clone());
                out.push(Out::Lock(true));
                out.push(Out::Switch(prof.id.clone()));
            }
        }
        if !open {
            resp.on_hover_text(tr("Switch to this profile"));
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let en = busy.is_none();
            if icon_pill(ui, Id::unique(("pill_edit", n)), en, tr("Edit profile"), |pt, r, c| kit::glyph(pt, r, Glyph::Pencil, c)) {
                if !open && prof.has_passcode() {
                    out.push(Out::Push(Kind::Unlock(Unlock::new(prof.id.clone(), Then::Edit))));
                } else {
                    out.push(Out::Edit(prof.id.clone()));
                }
            }
            if icon_pill(ui, Id::unique(("pill_delete", n)), en, tr("Delete profile"), |pt, r, _| crate::widgets::icons::paint(pt, r, crate::widgets::icons::Icon::Trash, kit::ERROR)) {
                out.push(Out::Push(Kind::Delete(Delete::new(prof.id.clone()))));
            }
            if open {
                let exporting = p.sheets.export.is_some();
                if exporting {
                    let (r, _) = ui.allocate_exact_size(vec2(42.0, 30.0), Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius::same(15), kit::PILL);
                    egui::Spinner::new().size(14.0).paint_at(ui, Rect::from_center_size(r.center(), Vec2::splat(14.0)));
                } else if icon_pill(ui, Id::unique(("pill_export", n)), en, tr("Export profile"), |pt, r, c| kit::glyph(pt, r, Glyph::Share, c)) {
                    out.push(Out::Export);
                }
            }
        });
        ui.add_space(18.0);
    }
    ui.add_space(14.0);
    if kit::or_pill(ui, tr("Create new profile"), busy.is_none()).clicked() {
        out.push(Out::Push(Kind::Create(Create::default())));
    }
    ui.add_space(6.0);
}

fn export(p: &mut ProfileUi) {
    let name = p.active().name;
    let slug: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' }).collect();
    let slug = slug.trim_matches('-').to_string();
    let slug = if slug.is_empty() { "profile".to_string() } else { slug };
    let file = format!("mochy-{slug}-{}.zip", p.stats.as_ref().map(|s| s.today.clone()).unwrap_or_default());
    let Some(dest) = rfd::FileDialog::new().set_title(tr("Export profile")).set_file_name(file).add_filter("zip", &["zip"]).save_file() else { return };
    if crate::backup::export_profile(dest) {
        p.sheets.export = Some(std::time::Instant::now());
    } else {
        p.emit(ProfileEvent::Toast(tr("Another backup is still running").to_string()));
    }
}

fn poll_export(p: &mut ProfileUi) {
    if let Some(t) = p.sheets.export
        && !crate::backup::job_running()
        && t.elapsed().as_millis() > 300
    {
        p.sheets.export = None;
        match crate::backup::job_result() {
            Some(Ok(_)) => p.emit(ProfileEvent::Toast(tr("Profile exported").to_string())),
            Some(Err(e)) => p.emit(ProfileEvent::Toast(format!("{}: {e}", tr("Couldn't export the profile")))),
            None => {}
        }
    }
}

/// The card flying into the open profile's row while the sheet rises, and
/// back while it falls.
fn fly_card(p: &mut ProfileUi, ctx: &egui::Context, cx: &mut Ctx, m: &Clock) {
    let Some(f) = &p.sheets.fly else { return };
    let Some(row) = f.row else { return };
    if f.covered || f.presence >= 0.998 {
        return;
    }
    let t = f.presence.clamp(0.0, 1.0);
    let rect = kit::lerp_rect(f.from, row, t);
    let tilt = Tilt { rx: f.tilt.rx * (1.0 - t), ry: f.tilt.ry * (1.0 - t), scale: kit::lerp(f.tilt.scale, 1.0, t) };
    let me = p.active();
    let name = card::card_name(&p.display_name());
    let photo = p.photo_tex(cx, &me);
    let joined = p.joined_text();
    let id = Id::unique("profile_card_fly");
    let screen = ctx.content_rect();
    egui::Area::new(id).order(Order::Foreground).fixed_pos(screen.min).interactable(false).show(ctx, |ui| {
        ui.set_clip_rect(screen);
        let start = kit::mark(ui);
        // one dark shape morphing from the card's into the row's …
        let u = f.from.width() / 332.0;
        let radius = kit::lerp(22.0 * u, 22.0, t).clamp(0.0, 255.0) as u8;
        ui.painter().rect_filled(rect, CornerRadius::same(radius), Color32::from_rgb(0x2F, 0x2F, 0x2F));
        // … the card's face fading out of it, the row's fading in
        let face = 1.0 - kit::ease_out_cubic(t * 1.4);
        if face > 0.0 {
            let card_rect = Rect::from_center_size(rect.center(), vec2(rect.width(), rect.width() / card::ASPECT));
            let s0 = kit::mark(ui);
            ui.scope(|ui| {
                ui.multiply_opacity(face);
                card::paint_front(ui, card_rect, &Look { name: &name, number: &me.card, joined: &joined, photo: photo.as_ref() }, 1.0, m.now, 0.0, true);
            });
            // squeezed to fit the morphing shape
            kit::transform_since(ui, s0, rect.center(), (rect.height() / card_rect.height()).min(1.0), Vec2::ZERO);
        }
        row_face(ui, rect, &me, photo.as_ref(), false, (t * 1.6 - 0.2).clamp(0.0, 1.0), 0.0);
        kit::tilt_since(ui, start, rect, tilt);
    });
    ctx.move_to_top(LayerId::new(Order::Foreground, id));
}

// ---------------------------------------------------------------------------
// Passcode entry (shared)
// ---------------------------------------------------------------------------

#[derive(Default)]
pub(super) struct EntryState {
    code: String,
    check: Option<Task<LockCheck>>,
    tries_left: Option<u32>,
    wait_until: i64,
    shake: Option<Anim>,
}

#[derive(PartialEq)]
pub(super) enum EntryOut {
    None,
    Unlocked,
    Forgot,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// "1:05", or "40 s" under a minute.
fn wait_text(ms: i64) -> String {
    let s = ((ms + 999) / 1000).max(0);
    if s < 60 { tr("{n} s").replace("{n}", &s.to_string()) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// "Enter passcode" for `prof`: six boxes that check themselves once full.
/// A wrong code shakes and clears; too many wrong ones make it wait.
#[allow(clippy::too_many_arguments)]
pub(super) fn passcode_entry(ui: &mut Ui, m: &Clock, e: &mut EntryState, prof: &Profile, photo: Option<&TextureHandle>, title: &str, header: bool, forgot: bool) -> EntryOut {
    let ctx = ui.ctx().clone();
    let mut result = EntryOut::None;
    if let Some(t) = &e.check
        && let Some(r) = t.poll()
    {
        e.check = None;
        match r {
            LockCheck::Right => result = EntryOut::Unlocked,
            LockCheck::Wrong { tries_left } => {
                e.tries_left = Some(tries_left);
                e.code.clear();
                let mut a = Anim::at(0.0);
                a.go(m, 1.0, Curve::Linear, 0.42, 0.0);
                e.shake = Some(a);
            }
            LockCheck::Waiting { until_ms } => {
                e.code.clear();
                e.wait_until = until_ms;
            }
        }
    }
    let now = now_ms();
    let waiting = e.wait_until.max(prof.locked_until) > now;
    if header {
        let letter = prof.name.trim().chars().next();
        let (r, _) = ui.allocate_exact_size(vec2(62.0, 62.0), Sense::hover());
        kit::photo(ui.painter(), r, photo, kit::CIRCLE, letter, 1.0);
        ui.add_space(20.0);
        kit::title(ui, title, false);
        ui.add_space(18.0);
    }
    let shake = e.shake.as_ref().map_or(0.0, |a| a.value(m.now));
    let changed = kit::code_boxes(ui, Id::unique(("passcode_entry", &prof.id)), &mut e.code, true, e.check.is_none() && !waiting, shake);
    if changed && store::valid_passcode(&e.code) && e.check.is_none() {
        let id = prof.id.clone();
        let code = e.code.clone();
        e.check = Some(Task::spawn(&ctx, move || store::check_saved(&id, Secret::Passcode, &code)));
    }
    ui.add_space(14.0);
    let until = e.wait_until.max(prof.locked_until);
    let note = if waiting {
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
        Some(tr("Too many tries. Try again in {time}.").replace("{time}", &wait_text(until - now)))
    } else {
        e.tries_left.map(|n| if n == 1 { tr("Wrong passcode. 1 try left.").to_string() } else { tr("Wrong passcode. {n} tries left.").replace("{n}", &n.to_string()) })
    };
    let (nr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    if let Some(n) = note {
        ui.painter().text(nr.left_center(), Align2::LEFT_CENTER, n, crate::ui::theme::semibold(&ctx, 13.0), kit::ERROR);
    }
    if e.check.is_some() {
        egui::Spinner::new().size(14.0).paint_at(ui, Rect::from_center_size(nr.right_center() - vec2(10.0, 0.0), Vec2::splat(14.0)));
    }
    if forgot && prof.has_backup_question() {
        ui.add_space(10.0);
        let r = ui.add(egui::Label::new(egui::RichText::new(tr("Forgot passcode?")).font(crate::ui::theme::bold(&ctx, 14.0)).color(kit::SUBTITLE)).sense(Sense::click()));
        if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            result = EntryOut::Forgot;
        }
    }
    if e.shake.as_ref().is_some_and(|a| a.running(m.now)) {
        ctx.request_repaint();
    }
    result
}

// ---------------------------------------------------------------------------
// Setting / changing / removing a passcode
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Set,
    Change,
    Remove,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Current,
    New,
    Repeat,
}

struct PassFlow {
    id: String,
    change: Mode,
    step: Step,
    entry: EntryState,
    code: String,
    first: String,
    mismatch: bool,
    saving: Option<Task<std::io::Result<()>>>,
    saved_text: &'static str,
}

impl PassFlow {
    fn new(id: String, change: Mode) -> Self {
        PassFlow { id, change, step: if change == Mode::Set { Step::New } else { Step::Current }, entry: EntryState::default(), code: String::new(), first: String::new(), mismatch: false, saving: None, saved_text: "" }
    }
}

fn passcode_body(p: &mut ProfileUi, ui: &mut Ui, cx: &mut Ctx, m: &Clock, s: &mut PassFlow, out: &mut Vec<Out>) {
    let ctx = ui.ctx().clone();
    let Some(prof) = p.reg.get(&s.id).cloned() else {
        out.push(Out::Close);
        return;
    };
    if let Some(t) = &s.saving
        && let Some(r) = t.poll()
    {
        s.saving = None;
        out.push(Out::Lock(false));
        out.push(Out::Reload);
        match r {
            Ok(()) => {
                out.push(Out::Event(ProfileEvent::Toast(tr(s.saved_text).to_string())));
                out.push(Out::Close);
            }
            Err(e) => out.push(Out::Event(ProfileEvent::Toast(format!("{}: {e}", tr("Couldn't save the profile"))))),
        }
    }
    if s.saving.is_some() {
        ui.add_space(30.0);
        ui.vertical_centered(|ui| ui.spinner());
        ui.add_space(30.0);
        return;
    }
    match s.step {
        Step::Current => {
            let photo = p.photo_tex(cx, &prof);
            if passcode_entry(ui, m, &mut s.entry, &prof, photo.as_ref(), tr("Enter your current passcode"), true, false) == EntryOut::Unlocked {
                out.push(Out::Reload);
                if s.change == Mode::Remove {
                    let id = s.id.clone();
                    s.saved_text = "Passcode removed";
                    out.push(Out::Lock(true));
                    s.saving = Some(Task::spawn(&ctx, move || {
                        store::update(|r| {
                            if let Some(p) = r.get_mut(&id) {
                                p.passcode = None;
                                p.question = None;
                                p.answer = None;
                                p.failed_tries = 0;
                                p.locked_until = 0;
                            }
                        })
                        .map(|_| ())
                    }));
                } else {
                    s.step = Step::New;
                }
            }
        }
        Step::New | Step::Repeat => {
            let title = if s.step == Step::New { tr("Choose a 6-digit passcode") } else { tr("Type it again") };
            kit::title(ui, title, false);
            ui.add_space(18.0);
            let changed = kit::code_boxes(ui, Id::unique(("passcode_new", s.step == Step::New)), &mut s.code, false, true, 0.0);
            ui.add_space(14.0);
            let (nr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
            if s.mismatch && s.step == Step::New {
                ui.painter().text(nr.left_center(), Align2::LEFT_CENTER, tr("Those didn't match. Try again."), crate::ui::theme::semibold(&ctx, 13.0), kit::ERROR);
            }
            if changed && store::valid_passcode(&s.code) {
                let code = std::mem::take(&mut s.code);
                if s.step == Step::New {
                    s.first = code;
                    s.step = Step::Repeat;
                } else if code != s.first {
                    s.mismatch = true;
                    s.step = Step::New;
                } else {
                    let id = s.id.clone();
                    s.saved_text = "Passcode saved";
                    out.push(Out::Lock(true));
                    s.saving = Some(Task::spawn(&ctx, move || {
                        let hash = store::hash_secret(&code, store::HASH_ROUNDS);
                        store::update(|r| {
                            if let Some(p) = r.get_mut(&id) {
                                p.passcode = Some(hash);
                                p.failed_tries = 0;
                                p.locked_until = 0;
                            }
                        })
                        .map(|_| ())
                    }));
                }
            }
        }
    }
    ui.add_space(8.0);
}

// ---------------------------------------------------------------------------
// The backup question
// ---------------------------------------------------------------------------

struct Backup {
    id: String,
    unlocked: bool,
    entry: EntryState,
    question: String,
    answer: String,
    saving: Option<Task<std::io::Result<()>>>,
}

fn backup_body(p: &mut ProfileUi, ui: &mut Ui, cx: &mut Ctx, m: &Clock, s: &mut Backup, out: &mut Vec<Out>) {
    let ctx = ui.ctx().clone();
    let Some(prof) = p.reg.get(&s.id).cloned() else {
        out.push(Out::Close);
        return;
    };
    if let Some(t) = &s.saving
        && let Some(r) = t.poll()
    {
        s.saving = None;
        out.push(Out::Lock(false));
        out.push(Out::Reload);
        match r {
            Ok(()) => {
                out.push(Out::Event(ProfileEvent::Toast(tr("Backup question saved").to_string())));
                out.push(Out::Close);
            }
            Err(e) => out.push(Out::Event(ProfileEvent::Toast(format!("{}: {e}", tr("Couldn't save the profile"))))),
        }
    }
    // it asks for the passcode first, or anyone could set their own
    if !s.unlocked && prof.has_passcode() {
        let photo = p.photo_tex(cx, &prof);
        if passcode_entry(ui, m, &mut s.entry, &prof, photo.as_ref(), tr("Enter your current passcode"), true, false) == EntryOut::Unlocked {
            s.unlocked = true;
            out.push(Out::Reload);
        }
        return;
    }
    kit::title(ui, tr("Backup question"), false);
    ui.add_space(10.0);
    ui.label(egui::RichText::new(tr("If you forget your passcode, the right answer lets you back in.")).font(crate::ui::theme::semibold(&ctx, 15.0)).color(kit::SUBTITLE));
    ui.add_space(20.0);
    kit::text_field(ui, Id::unique(("backup_q", &s.id)), &mut s.question, tr("A question only you can answer"), 120);
    ui.add_space(10.0);
    kit::text_field(ui, Id::unique(("backup_a", &s.id)), &mut s.answer, tr("Your answer"), 80);
    ui.add_space(20.0);
    let ready = !s.question.trim().is_empty() && !s.answer.trim().is_empty() && s.saving.is_none();
    if kit::wide_button(ui, tr("Save"), ready, false).clicked() {
        let (id, q, a) = (s.id.clone(), s.question.trim().to_string(), s.answer.clone());
        out.push(Out::Lock(true));
        s.saving = Some(Task::spawn(&ctx, move || {
            let hash = store::hash_secret(&store::normalize_answer(&a), store::HASH_ROUNDS);
            store::update(|r| {
                if let Some(p) = r.get_mut(&id) {
                    p.question = Some(q);
                    p.answer = Some(hash);
                }
            })
            .map(|_| ())
        }));
    }
    ui.add_space(8.0);
}

// ---------------------------------------------------------------------------
// Unlocking someone else (and "forgot passcode?")
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Then {
    Switch,
    Edit,
}

pub(super) struct Forgot {
    pub answer: String,
    pub check: Option<Task<LockCheck>>,
    pub problem: Option<&'static str>,
    pub removing: Option<Task<std::io::Result<()>>>,
}

impl Forgot {
    pub fn new() -> Self {
        Forgot { answer: String::new(), check: None, problem: None, removing: None }
    }
}

struct Unlock {
    id: String,
    then: Then,
    entry: EntryState,
    forgot: Option<Forgot>,
}

impl Unlock {
    fn new(id: String, then: Then) -> Self {
        Unlock { id, then, entry: EntryState::default(), forgot: None }
    }
}

/// The backup question page; true once the right answer took the passcode off.
pub(super) fn forgot_page(ui: &mut Ui, prof: &Profile, photo: Option<&TextureHandle>, f: &mut Forgot, toast: &mut Option<String>) -> bool {
    let ctx = ui.ctx().clone();
    if let Some(t) = &f.removing
        && let Some(r) = t.poll()
    {
        f.removing = None;
        if r.is_ok() {
            *toast = Some(tr("Passcode removed. You can set a new one in Edit profile.").to_string());
            return true;
        }
    }
    if let Some(t) = &f.check
        && let Some(r) = t.poll()
    {
        f.check = None;
        match r {
            LockCheck::Right => {
                let id = prof.id.clone();
                f.removing = Some(Task::spawn(&ctx, move || {
                    store::update(|r| {
                        if let Some(p) = r.get_mut(&id) {
                            p.passcode = None;
                            p.question = None;
                            p.answer = None;
                            p.failed_tries = 0;
                            p.locked_until = 0;
                        }
                    })
                    .map(|_| ())
                }));
            }
            LockCheck::Wrong { .. } => f.problem = Some("That answer doesn't match."),
            LockCheck::Waiting { .. } => f.problem = Some("Too many tries. Wait a little, then try again."),
        }
    }
    let (r, _) = ui.allocate_exact_size(vec2(60.0, 60.0), Sense::hover());
    kit::photo(ui.painter(), r, photo, kit::CIRCLE, prof.name.trim().chars().next(), 1.0);
    ui.add_space(20.0);
    kit::title(ui, tr("Forgot passcode?"), false);
    ui.add_space(12.0);
    ui.label(egui::RichText::new(prof.question.clone().unwrap_or_default()).font(crate::ui::theme::bold(&ctx, 18.0)).color(kit::SUBTITLE));
    ui.add_space(18.0);
    kit::text_field(ui, Id::unique(("forgot_answer", &prof.id)), &mut f.answer, tr("Your answer"), 80);
    ui.add_space(12.0);
    let (nr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    if let Some(pr) = f.problem {
        ui.painter().text(nr.left_center(), Align2::LEFT_CENTER, tr(pr), crate::ui::theme::semibold(&ctx, 13.0), kit::ERROR);
    }
    ui.add_space(12.0);
    let busy = f.check.is_some() || f.removing.is_some();
    if kit::wide_button(ui, tr("Continue"), !f.answer.trim().is_empty() && !busy, true).clicked() {
        let (id, a) = (prof.id.clone(), f.answer.clone());
        f.problem = None;
        f.check = Some(Task::spawn(&ctx, move || store::check_saved(&id, Secret::Answer, &a)));
    }
    false
}

fn unlock_body(p: &mut ProfileUi, ui: &mut Ui, cx: &mut Ctx, m: &Clock, s: &mut Unlock, out: &mut Vec<Out>) {
    let Some(prof) = p.reg.get(&s.id).cloned() else {
        out.push(Out::Close);
        return;
    };
    let photo = p.photo_tex(cx, &prof);
    let mut unlocked = false;
    if let Some(f) = &mut s.forgot {
        let mut toast = None;
        unlocked = forgot_page(ui, &prof, photo.as_ref(), f, &mut toast);
        if let Some(t) = toast {
            out.push(Out::Event(ProfileEvent::Toast(t)));
        }
        ui.add_space(10.0);
        if kit::pill(ui, tr("Back"), true, Color32::WHITE, Some(ui.available_width())).clicked() {
            s.forgot = None;
        }
    } else {
        match passcode_entry(ui, m, &mut s.entry, &prof, photo.as_ref(), tr("Enter passcode"), true, true) {
            EntryOut::Unlocked => unlocked = true,
            EntryOut::Forgot => s.forgot = Some(Forgot::new()),
            EntryOut::None => {}
        }
        ui.add_space(16.0);
        if kit::pill(ui, tr("Cancel"), true, Color32::WHITE, None).clicked() {
            out.push(Out::Close);
        }
    }
    if unlocked {
        out.push(Out::Reload);
        out.push(Out::Close);
        match s.then {
            Then::Switch => out.push(Out::Switch(s.id.clone())),
            Then::Edit => out.push(Out::Edit(s.id.clone())),
        }
    }
    ui.add_space(8.0);
}

// ---------------------------------------------------------------------------
// Deleting a profile
// ---------------------------------------------------------------------------

struct Delete {
    id: String,
    entry: EntryState,
    confirmed: bool,
}

impl Delete {
    fn new(id: String) -> Self {
        Delete { id, entry: EntryState::default(), confirmed: false }
    }
}

fn delete_body(p: &mut ProfileUi, ui: &mut Ui, cx: &mut Ctx, m: &Clock, s: &mut Delete, out: &mut Vec<Out>) {
    let ctx = ui.ctx().clone();
    let Some(prof) = p.reg.get(&s.id).cloned() else {
        out.push(Out::Close);
        return;
    };
    let photo = p.photo_tex(cx, &prof);
    let is_last = p.reg.profiles.len() == 1;
    let (r, _) = ui.allocate_exact_size(vec2(60.0, 60.0), Sense::hover());
    kit::photo(ui.painter(), r, photo.as_ref(), kit::CIRCLE, prof.name.trim().chars().next(), 1.0);
    ui.add_space(20.0);
    let who = if prof.name.trim().is_empty() { tr("No name yet").to_string() } else { prof.name.clone() };
    kit::title(ui, &tr("Delete {name}?").replace("{name}", &who), false);
    ui.add_space(10.0);
    let body = if is_last {
        tr("This is the last profile. Everything is deleted and Mochy starts fresh with setup. This can't be undone.")
    } else {
        tr("Their library, history, settings, sign-ins and downloads are deleted from this PC. This can't be undone.")
    };
    ui.label(egui::RichText::new(body).font(crate::ui::theme::semibold(&ctx, 15.0)).color(kit::SUBTITLE));
    ui.add_space(22.0);
    if s.confirmed {
        ui.vertical_centered(|ui| ui.spinner());
        return;
    }
    let mut go = false;
    if prof.has_passcode() {
        ui.label(egui::RichText::new(tr("Enter their passcode to delete")).font(crate::ui::theme::bold(&ctx, 13.0)).color(kit::MUTED));
        ui.add_space(10.0);
        go = passcode_entry(ui, m, &mut s.entry, &prof, None, "", false, false) == EntryOut::Unlocked;
    } else if kit::pill(ui, tr("Delete"), true, kit::ERROR, Some(ui.available_width())).clicked() {
        go = true;
    }
    if go {
        s.confirmed = true;
        out.push(Out::Lock(true));
        let base = mochy_storage::base_data_dir();
        let cache = mochy_storage::base_cache_dir();
        if prof.id != p.reg.active {
            // a closed profile just goes
            let id = prof.id.clone();
            if p.update_registry(|r| {
                r.remove(&id);
            }) {
                store::throw_out_profile(&base, &cache, &prof);
                out.push(Out::Event(ProfileEvent::Toast(tr("Profile deleted").to_string())));
            }
            out.push(Out::Lock(false));
            out.push(Out::Close);
        } else {
            // the open one hands over (to a brand new one when it was the last) and the app restarts
            let next = p.reg.profiles.iter().find(|q| q.id != prof.id).map(|q| q.id.clone());
            let mut target = None;
            let ok = p.update_registry(|r| target = r.delete_active(next.as_deref(), now_ms()));
            if ok {
                out.push(Out::Restart(!target.is_some_and(|t| t.has_passcode())));
            }
        }
        return;
    }
    ui.add_space(10.0);
    if kit::pill(ui, tr("Cancel"), true, Color32::WHITE, Some(ui.available_width())).clicked() {
        out.push(Out::Close);
    }
    ui.add_space(8.0);
}

// ---------------------------------------------------------------------------
// Pictures
// ---------------------------------------------------------------------------

/// A picked picture, cropped square and ready to save.
pub(super) struct Picked {
    pub jpeg: Vec<u8>,
    pub tex: TextureHandle,
}

pub(super) type PickTask = Task<Option<Result<(Vec<u8>, egui::ColorImage), String>>>;

/// The file dialog (off the UI thread); the picture comes back cropped square.
pub(super) fn pick_photo(ctx: &egui::Context) -> PickTask {
    Task::spawn(ctx, || {
        let path = rfd::FileDialog::new().set_title(tr("Choose a profile picture")).add_filter(tr("Pictures"), &["png", "jpg", "jpeg", "webp", "bmp", "gif"]).pick_file()?;
        Some((|| {
            let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
            let cover = mochy_download::cover::prepare_cover(&bytes).ok_or_else(|| tr("Not a picture").to_string())?;
            let img = image::load_from_memory(&cover.jpeg).map_err(|e| e.to_string())?.to_rgba8();
            let (w, h) = img.dimensions();
            Ok((cover.jpeg, egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &img)))
        })())
    })
}

/// Polls a pick; a new picture becomes `slot`.
pub(super) fn poll_pick(ctx: &egui::Context, task: &mut Option<PickTask>, slot: &mut Option<Picked>, toast: &mut Option<String>) {
    if let Some(t) = task
        && let Some(r) = t.poll()
    {
        *task = None;
        match r {
            Some(Ok((jpeg, img))) => *slot = Some(Picked { jpeg, tex: ctx.load_texture("mochy_profile_pick", img, egui::TextureOptions::LINEAR) }),
            Some(Err(e)) => *toast = Some(format!("{}: {e}", tr("Couldn't use that picture"))),
            None => {}
        }
    }
}

/// Writes a picked picture as `id`'s new one; returns its file name.
pub(super) fn save_avatar(id: &str, jpeg: &[u8]) -> Result<String, String> {
    let base = mochy_storage::base_data_dir();
    let dir = store::avatars_dir(&base);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = store::new_avatar_name(id, now_ms());
    std::fs::write(dir.join(&name), jpeg).map_err(|e| e.to_string())?;
    Ok(name)
}

/// The picture as it will be saved; click picks a new one, it dips while pressed.
pub(super) fn editable_photo(ui: &mut Ui, id: Id, tex: Option<&TextureHandle>, letter: Option<char>) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(100.0, 100.0), Sense::click());
    let k = 1.0 - 0.05 * kit::press(ui, &resp);
    let hover = ui.ctx().animate_bool_with_time(id.with("hover"), resp.hovered(), 0.12);
    let r = Rect::from_center_size(rect.center(), rect.size() * k);
    kit::photo(ui.painter(), r, tex, kit::PHOTO_GREY, letter, 1.0);
    if tex.is_none() && letter.is_none() {
        crate::widgets::icons::paint(ui.painter(), Rect::from_center_size(r.center(), Vec2::splat(30.0)), crate::widgets::icons::Icon::Plus, Color32::from_white_alpha(178));
    }
    if hover > 0.0 {
        ui.painter().circle_filled(r.center(), r.width() / 2.0, Color32::from_black_alpha((60.0 * hover) as u8));
        kit::glyph(ui.painter(), Rect::from_center_size(r.center(), Vec2::splat(24.0)), Glyph::Pencil, Color32::from_white_alpha((230.0 * hover) as u8));
    }
    resp.on_hover_text(tr("Choose a profile picture")).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

// ---------------------------------------------------------------------------
// Edit profile
// ---------------------------------------------------------------------------

struct Edit {
    id: String,
    name: String,
    photo: Option<Picked>,
    picking: Option<PickTask>,
    saving: bool,
    /// Consumed on the first frame: focus the name or open the picker.
    focus: EditFocus,
}

fn edit_body(p: &mut ProfileUi, ui: &mut Ui, cx: &mut Ctx, s: &mut Edit, out: &mut Vec<Out>) {
    let ctx = ui.ctx().clone();
    let Some(prof) = p.reg.get(&s.id).cloned() else {
        out.push(Out::Close);
        return;
    };
    let mut toast = None;
    poll_pick(&ctx, &mut s.picking, &mut s.photo, &mut toast);
    if let Some(t) = toast {
        out.push(Out::Event(ProfileEvent::Toast(t)));
    }
    // badge + title, like the onboarding's profile step
    let (b, _) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
    ui.painter().circle_filled(b.center(), 22.0, kit::CIRCLE);
    kit::glyph(ui.painter(), Rect::from_center_size(b.center(), Vec2::splat(22.0)), Glyph::Person, kit::CIRCLE_INK);
    ui.add_space(14.0);
    kit::title(ui, tr("Edit profile"), false);
    ui.add_space(22.0);
    ui.label(egui::RichText::new(tr("username")).font(crate::ui::theme::bold(&ctx, 18.0)).color(kit::MUTED));
    ui.add_space(10.0);
    let name_resp = kit::text_field(ui, Id::unique(("edit_name", &s.id)), &mut s.name, tr("username"), store::NAME_MAX);
    match std::mem::replace(&mut s.focus, EditFocus::None) {
        EditFocus::Name => name_resp.request_focus(),
        EditFocus::Photo if s.picking.is_none() => s.picking = Some(pick_photo(&ctx)),
        _ => {}
    }
    ui.add_space(24.0);
    ui.label(egui::RichText::new(tr("profile picture")).font(crate::ui::theme::bold(&ctx, 18.0)).color(kit::MUTED));
    ui.add_space(12.0);
    let current = p.photo_tex(cx, &prof);
    let shown = s.photo.as_ref().map(|x| x.tex.clone()).or(current);
    if editable_photo(ui, Id::unique(("edit_photo", &s.id)), shown.as_ref(), None) && s.picking.is_none() {
        s.picking = Some(pick_photo(&ctx));
    }
    ui.add_space(24.0);
    // "Set passcode", or change / backup question / remove once there is one
    ui.label(egui::RichText::new(tr("Passcode")).font(crate::ui::theme::bold(&ctx, 18.0)).color(kit::MUTED));
    ui.add_space(12.0);
    if !prof.has_passcode() {
        if kit::wide_button(ui, tr("Set passcode"), true, false).clicked() {
            out.push(Out::Push(Kind::Passcode(PassFlow::new(s.id.clone(), Mode::Set))));
        }
    } else {
        if kit::wide_button(ui, tr("Change passcode"), true, false).clicked() {
            out.push(Out::Push(Kind::Passcode(PassFlow::new(s.id.clone(), Mode::Change))));
        }
        ui.add_space(10.0);
        let q = if prof.has_backup_question() { tr("Change backup question") } else { tr("Add a backup question") };
        if kit::wide_button(ui, q, true, false).clicked() {
            out.push(Out::Push(Kind::Backup(Backup { id: s.id.clone(), unlocked: false, entry: EntryState::default(), question: prof.question.clone().unwrap_or_default(), answer: String::new(), saving: None })));
        }
        ui.add_space(10.0);
        if kit::wide_button(ui, tr("Remove passcode"), true, false).clicked() {
            out.push(Out::Push(Kind::Passcode(PassFlow::new(s.id.clone(), Mode::Remove))));
        }
    }
    ui.add_space(26.0);
    ui.label(egui::RichText::new(tr("Mochy will never store your data online!")).font(crate::ui::theme::bold(&ctx, 12.0)).color(kit::FAINT));
    ui.add_space(10.0);
    // A new picture alone can be saved too (the name may still be unset).
    let ready = (!s.name.trim().is_empty() || s.photo.is_some()) && !s.saving;
    if kit::wide_button(ui, tr("Done"), ready, true).clicked() {
        s.saving = true;
        let name = store::clean_name(&s.name);
        let picture = match &s.photo {
            Some(x) => match save_avatar(&s.id, &x.jpeg) {
                Ok(n) => Some(n),
                Err(e) => {
                    out.push(Out::Event(ProfileEvent::Toast(format!("{}: {e}", tr("Couldn't use that picture")))));
                    None
                }
            },
            None => None,
        };
        let id = s.id.clone();
        let pic2 = picture.clone();
        if p.update_registry(|r| {
            if let Some(q) = r.get_mut(&id) {
                q.name = name;
                if let Some(n) = pic2 {
                    q.avatar = Some(n);
                }
            }
        }) && let Some(n) = picture
        {
            store::delete_avatars(&mochy_storage::base_data_dir(), &s.id, Some(&n));
        }
        out.push(Out::Close);
    }
    ui.add_space(8.0);
}

// ---------------------------------------------------------------------------
// Create a new profile
// ---------------------------------------------------------------------------

#[derive(Default)]
pub(super) struct Create {
    pub name: String,
    pub code: String,
    pub photo: Option<Picked>,
    pub picking: Option<PickTask>,
    pub busy: Option<Task<Result<String, String>>>,
}

/// "Create a new profile": a picture, a name and an optional passcode.
/// Returns the new profile's id once it's saved (the caller restarts into it).
pub(super) fn create_page(ui: &mut Ui, s: &mut Create, toast: &mut Option<String>) -> Option<String> {
    let ctx = ui.ctx().clone();
    poll_pick(&ctx, &mut s.picking, &mut s.photo, toast);
    if let Some(t) = &s.busy
        && let Some(r) = t.poll()
    {
        s.busy = None;
        match r {
            Ok(id) => return Some(id),
            Err(e) => *toast = Some(format!("{}: {e}", tr("Couldn't save the profile"))),
        }
    }
    kit::title(ui, tr("Create a new profile"), false);
    ui.add_space(22.0);
    let tex = s.photo.as_ref().map(|x| x.tex.clone());
    if editable_photo(ui, Id::unique("create_photo"), tex.as_ref(), s.name.trim().chars().next()) && s.picking.is_none() && s.busy.is_none() {
        s.picking = Some(pick_photo(&ctx));
    }
    ui.add_space(24.0);
    kit::field_label(ui, tr("Username"));
    kit::text_field(ui, Id::unique("create_name"), &mut s.name, tr("What should we call you?"), store::NAME_MAX);
    ui.add_space(20.0);
    kit::field_label(ui, tr("Passcode"));
    kit::code_boxes(ui, Id::unique("create_code"), &mut s.code, false, s.busy.is_none(), 0.0);
    ui.add_space(10.0);
    ui.label(egui::RichText::new(tr("Optional, 6 digits. Leave it empty if you don't want one.")).font(crate::ui::theme::semibold(&ctx, 12.0)).color(kit::FAINT));
    ui.add_space(22.0);
    if s.busy.is_some() {
        ui.vertical_centered(|ui| ui.spinner());
        return None;
    }
    let ready = !s.name.trim().is_empty() && (s.code.is_empty() || store::valid_passcode(&s.code));
    if kit::or_pill(ui, tr("Create profile"), ready).clicked() {
        let name = store::clean_name(&s.name);
        let code = s.code.clone();
        let jpeg = s.photo.as_ref().map(|x| x.jpeg.clone());
        s.busy = Some(Task::spawn(&ctx, move || {
            let mut fresh = store::new_profile(&name, now_ms());
            if let Some(j) = jpeg {
                fresh.avatar = Some(save_avatar(&fresh.id, &j)?);
            }
            if store::valid_passcode(&code) {
                fresh.passcode = Some(store::hash_secret(&code, store::HASH_ROUNDS));
            }
            let id = fresh.id.clone();
            store::update(|r| {
                r.profiles.push(fresh);
                r.active = id.clone();
            })
            .map_err(|e| e.to_string())?;
            Ok(id)
        }));
    }
    None
}

fn create_body(p: &mut ProfileUi, ui: &mut Ui, _cx: &mut Ctx, s: &mut Create, out: &mut Vec<Out>) {
    let mut toast = None;
    let was_busy = s.busy.is_some();
    let made = create_page(ui, s, &mut toast);
    if let Some(t) = toast {
        out.push(Out::Event(ProfileEvent::Toast(t)));
    }
    if !was_busy && s.busy.is_some() {
        out.push(Out::Lock(true));
    }
    if made.is_some() {
        p.set_registry(store::load());
        out.push(Out::Restart(true));
    }
    ui.add_space(8.0);
}

// ---------------------------------------------------------------------------
// The developers (Android's developer space)
// ---------------------------------------------------------------------------

fn devs_body(p: &mut ProfileUi, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    kit::title(ui, tr("Meet the developers"), false);
    ui.add_space(8.0);
    ui.label(egui::RichText::new(tr("Mochy Music is made by these people. This desktop app is a port of it.")).font(crate::ui::theme::semibold(&ctx, 14.0)).color(kit::SUBTITLE));
    ui.add_space(18.0);
    for (i, d) in super::DEV_PEOPLE.iter().enumerate() {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
            kit::photo(ui.painter(), r, p.art.as_ref().map(|a| &a.devs[i]), kit::CIRCLE, d.name.chars().next(), 1.0);
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.label(egui::RichText::new(d.name).font(crate::ui::theme::bold(&ctx, 17.0)).color(Color32::WHITE));
                ui.label(egui::RichText::new(d.bio).size(13.0).color(kit::SUBTITLE));
                if !d.links.is_empty() {
                    ui.horizontal(|ui| {
                        for (label, url) in d.links {
                            ui.hyperlink_to(*label, *url);
                        }
                    });
                }
            });
        });
        ui.add_space(16.0);
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new(tr("Source code and every contributor:")).size(13.0).color(kit::MUTED));
        ui.hyperlink_to("github.com/realidkroo/mochy-music", super::MOCHY_REPO);
    });
    ui.add_space(8.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait_text_reads_minutes_and_seconds() {
        // the minutes form has no words in it, so it's language-free
        assert_eq!(wait_text(65_000), "1:05");
        assert_eq!(wait_text(900_000), "15:00");
    }
}
