//! Settings → Modules (port of Android `ModulesScreen.kt`, `ModuleList.kt`,
//! `ModuleScreen.kt`, `ModuleCards.kt`, `ModuleOptions.kt`,
//! `AddItemsSheet.kt`, `ModuleUpdatesSheet.kt`, `ModuleTest.kt`).
//!
//! The list: a word on where modules come from, "Add a module" (a link or a
//! file, checked before anything is added), the update card, then the look,
//! effect and source modules as rounded rows (icon, name, status dot, what it
//! adds, version, update pill, switch). A row opens the module's own page,
//! which slides in over the list: banner and icon, the switch, module info,
//! updates, its options, a test, and remove. The modules that come with
//! Mochy (Monochrome, JioSaavn) have the same page, with Monochrome's server
//! list and without remove (Android `BuiltInModuleText.kt` for their text).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use egui::{Color32, CornerRadius, Id, Pos2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use mochy_core::settings::AppSettings;
use mochy_modules::builtin::{self, monochrome};
use mochy_modules::install::CheckError;
use mochy_modules::manifest::FieldKind;
use mochy_modules::registry::{Art, Feature, Installed, Section, resolve_art};

use super::{CheckState, Hub, TestState, hub};
use crate::ui::controls::{self, BUBBLE, BUBBLE_HOVER, ICON_BG};
use crate::ui::i18n::tr;
use crate::ui::motion::{Kind, Motion};
use crate::ui::settings_search as search;
use crate::widgets::icons::{self, Icon};
use crate::widgets::{TEXT, TEXT_DIM, TEXT_FAINT, lerp_color};

/// How to make a module: the guide on Mochy's wiki.
const DOCS_URL: &str = "https://realidkroo.github.io/Mochy-Music/wiki/#modules-types";
const GREEN: Color32 = Color32::from_rgb(0x34, 0xC7, 0x59);
const AMBER: Color32 = Color32::from_rgb(0xFF, 0xB3, 0x40);
const RED_SOFT: Color32 = Color32::from_rgb(0xFF, 0x8A, 0x80);
const QUICK: f32 = 0.18;

/// What the page remembers between frames.
#[derive(Default)]
pub struct UiState {
    pub link: String,
    /// The module whose page is open.
    open: Option<String>,
    /// Opening (true) or going back (false), for the slide's direction.
    forward: bool,
    motion: Motion,
    removing: Option<String>,
    test_song: HashMap<String, String>,
    /// Text settings being typed, by `module/key`.
    edits: HashMap<String, String>,
    /// Monochrome: the server link being typed.
    pub server_link: String,
}

impl UiState {
    pub fn open_module(&mut self, id: &str) {
        self.open = Some(id.to_owned());
        self.forward = true;
        self.removing = None;
    }

    fn back(&mut self) {
        self.open = None;
        self.forward = false;
        self.removing = None;
    }
}

/// Things the page asks for while drawing, done after (the registry is borrowed while drawing).
enum Act {
    Open(String),
    Back,
    Enable(String, bool),
    Nudge(String, i32),
    Raise(String),
    Update(String),
    UpdateAll,
    CheckUpdate(String),
    Ping(String),
    Test(String),
    SetValue(String, String, String, bool),
    AskRemove(Option<String>),
    Remove(String),
    SetLink(String),
    SetServerLink(String),
    AddServer(String),
    RemoveServer(String, String),
    CheckLink,
    CheckFile,
    Install,
    Dismiss,
}

// ---------------------------------------------------------------------------
// Entry
// ---------------------------------------------------------------------------

/// Settings → Modules.
pub fn page(ui: &mut Ui, s: &mut AppSettings) {
    let searching = search::active(ui.ctx());
    let mut h = hub();
    let _ = super::CTX.set(ui.ctx().clone());
    // a few times a day, when the page opens, ask the modules' sources whether anything new is out
    if !searching && !h.updates_checked {
        h.updates_checked = true;
        super::start_update_checks(&mut h, None, false);
    }
    if h.ui.open.as_ref().is_some_and(|id| h.reg.get(id).is_none()) {
        h.ui.back();
    }
    let mut acts: Vec<Act> = Vec::new();
    if searching {
        list(ui, &h, &mut acts);
    } else {
        let key = h.ui.open.clone().unwrap_or_default();
        let forward = h.ui.forward;
        h.ui.motion.track(ui.ctx(), &key, || Some(Kind::Slide { dir: if forward { 1.0 } else { -1.0 } }));
        let avail = ui.available_rect_before_wrap();
        let frame = h.ui.motion.frame(ui.ctx(), avail.width(), s.appearance.animation_speed);
        let area = Rect::from_x_y_ranges(avail.x_range(), avail.top()..=avail.top() + 100_000.0);
        let hub_ref = &mut *h;
        crate::ui::motion::apply(ui, area, frame, |ui| match hub_ref.ui.open.clone() {
            Some(id) => module_page(ui, hub_ref, &id, &mut acts),
            None => list(ui, hub_ref, &mut acts),
        });
    }
    for a in acts {
        run(&mut h, a);
    }
    if h.busy.notice.as_ref().is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(6)) {
        h.busy.notice = None;
    }
}

/// Screenshot mode (debug builds): `MOCHY_SHOTS_MODULES_AT=<name>` keeps
/// the page scrolled to the anchor of that name (`looks`, `sources`, `servers`, `options`, `test`).
fn shots_anchor(ui: &mut Ui, name: &str) {
    #[cfg(debug_assertions)]
    if std::env::var_os("MOCHY_SHOTS").is_some() && std::env::var("MOCHY_SHOTS_MODULES_AT").is_ok_and(|v| v == name) {
        ui.scroll_to_cursor(Some(egui::Align::TOP));
    }
    #[cfg(not(debug_assertions))]
    let _ = (ui, name);
}

fn run(h: &mut Hub, a: Act) {
    match a {
        Act::Open(id) => h.ui.open_module(&id),
        Act::Back => h.ui.back(),
        Act::Enable(id, on) => h.set_enabled(&id, on),
        Act::Nudge(id, d) => {
            h.reg.nudge(&id, d);
            h.changed();
        }
        Act::Raise(id) => {
            h.reg.raise(&id);
            h.changed();
        }
        Act::Update(id) => super::start_update(h, &id),
        Act::UpdateAll => {
            let ids: Vec<String> = h.reg.modules().iter().filter(|m| m.update.is_some()).map(|m| m.id.clone()).collect();
            for id in ids {
                super::start_update(h, &id);
            }
        }
        Act::CheckUpdate(id) => super::start_update_checks(h, Some(&id), true),
        Act::Ping(id) => super::start_ping(h, &id),
        Act::Test(id) => {
            let song = h.ui.test_song.get(&id).cloned().unwrap_or_default();
            if !song.trim().is_empty() {
                super::start_test(h, &id, &song);
            }
        }
        Act::SetValue(id, key, value, typed) => {
            h.reg.set_value(&id, &key, &value);
            if typed { h.changed_soon() } else { h.changed() }
        }
        Act::AskRemove(id) => h.ui.removing = id,
        Act::Remove(id) => {
            h.ui.back();
            let name = h.reg.get(&id).map(|m| m.name()).unwrap_or_default();
            h.remove(&id);
            h.notice(format!("{name} {}", tr("was removed.")));
        }
        Act::CheckLink => {
            let link = h.ui.link.trim().to_owned();
            if !link.is_empty() {
                super::start_check_link(h, link);
            }
        }
        Act::SetLink(link) => h.ui.link = link,
        Act::SetServerLink(link) => h.ui.server_link = link,
        Act::AddServer(id) => {
            let link = h.ui.server_link.trim().to_owned();
            if !link.is_empty() && !h.busy.adding_server {
                super::start_add_server(h, &id, link);
            }
        }
        Act::RemoveServer(id, url) => super::remove_server(h, &id, &url),
        Act::CheckFile => super::start_check_file(h),
        Act::Install => {
            // the sheet stays up ("Adding…") until it's in
            if let CheckState::Ready(r) = &h.busy.check
                && !h.busy.installing
            {
                let r = (**r).clone();
                super::start_install(h, r);
            }
        }
        Act::Dismiss => h.busy.check = CheckState::Idle,
    }
}

// ---------------------------------------------------------------------------
// The list
// ---------------------------------------------------------------------------

fn list(ui: &mut Ui, h: &Hub, acts: &mut Vec<Act>) {
    search::section(ui, "modules_intro", "modules third party documentation make your own wiki", intro_card);
    if let Some((text, _)) = &h.busy.notice {
        ui.add_space(10.0);
        notice_line(ui, text);
    }
    search::section(ui, "modules_add", "add a module link github zip file install manifest", |ui| add_card(ui, h, acts));
    let updates: Vec<&Installed> = h.reg.modules().iter().filter(|m| m.update.is_some()).collect();
    if !updates.is_empty() {
        search::section(ui, "modules_updates", "module updates update all", |ui| updates_card(ui, h, &updates, acts));
    }
    let looks: Vec<&Installed> = h.reg.modules().iter().filter(|m| m.section() == Section::Looks).collect();
    let effects: Vec<&Installed> = h.reg.modules().iter().filter(|m| m.section() == Section::Effects).collect();
    let sources: Vec<&Installed> = h.reg.modules().iter().filter(|m| m.section() == Section::Sources).collect();

    search::section(ui, "modules_looks", "look modules theme accent font colors", |ui| {
        shots_anchor(ui, "looks");
        section_title(ui, tr("Look modules"), None);
        if looks.is_empty() {
            dashed_slot(ui, tr("Nothing here yet. Paste a link or pick a .zip above."));
        } else {
            rows(ui, h, &looks, acts);
        }
    });
    if !effects.is_empty() {
        search::section(ui, "modules_effects", "audio effect modules liveprog eel mixer", |ui| {
            section_title(ui, tr("Audio effect modules"), Some(tr("Their scripts show up in Audio Lab → Liveprog while they're on.")));
            rows(ui, h, &effects, acts);
        });
    }
    search::section(ui, "modules_sources", "source modules songs lyrics song info metadata provider", |ui| {
        shots_anchor(ui, "sources");
        section_title(ui, tr("Song, lyrics & info modules"), Some(tr("The order here is the order they're asked in.")));
        if sources.is_empty() {
            dashed_slot(ui, tr("No song, lyrics or song info modules yet."));
        } else {
            rows(ui, h, &sources, acts);
        }
    });
    ui.add_space(20.0);
}

/// The note that modules come from other people, with the way to the guide.
fn intro_card(ui: &mut Ui) {
    ui.add_space(6.0);
    let w = ui.available_width();
    let text_w = (w - 150.0).max(120.0);
    let galley = ui.painter().layout(
        format!("{} ", tr("Modules add song sources, lyrics, song info, audio effects and looks to Mochy. They're made by other people, so report problems to their makers. Want to make your own?")),
        egui::FontId::proportional(13.0),
        TEXT_DIM,
        text_w,
    );
    let h = (galley.size().y + 40.0).max(92.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered(), QUICK);
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 26.0, lerp_color(BUBBLE, BUBBLE_HOVER, hover));
    two_phones(&p, Rect::from_min_size(rect.min + vec2(24.0, 14.0), vec2(84.0, h - 14.0)));
    let tx = rect.left() + 126.0;
    let ty = rect.top() + 18.0;
    let gh = galley.size().y;
    p.galley(pos2(tx, ty), galley, TEXT_DIM);
    p.text(pos2(tx, ty + gh + 4.0), egui::Align2::LEFT_TOP, tr("See the documentation"), egui::FontId::proportional(13.0), Color32::WHITE);
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(DOCS_URL));
    }
}

/// The mock's two phones leaning on each other, cut off by the card's bottom edge.
fn two_phones(p: &egui::Painter, area: Rect) {
    let phone = vec2(area.width() * 0.58, area.height() * 1.25);
    let back = Rect::from_min_size(area.min + vec2(0.0, area.height() * 0.16), phone);
    let front = Rect::from_min_size(pos2(area.right() - phone.x, area.top()), phone);
    let quad = |r: Rect, deg: f32, pivot: Pos2| -> Vec<Pos2> {
        let (s, c) = deg.to_radians().sin_cos();
        [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()]
            .into_iter()
            .map(|q| {
                let d = q - pivot;
                pivot + vec2(d.x * c - d.y * s, d.x * s + d.y * c)
            })
            .collect()
    };
    let clip = p.clip_rect();
    let p = p.with_clip_rect(clip.intersect(Rect::from_min_max(area.min - vec2(30.0, 30.0), pos2(area.right() + 30.0, area.bottom()))));
    p.add(egui::Shape::convex_polygon(quad(back, -7.0, pos2(back.left() + phone.x * 0.4, area.bottom())), Color32::from_rgb(0x33, 0x33, 0x36), Stroke::NONE));
    let fq = quad(front, 5.0, pos2(area.left() + area.width() * 0.7, area.bottom()));
    p.add(egui::Shape::convex_polygon(fq.clone(), Color32::from_rgb(0x16, 0x16, 0x18), Stroke::new(1.0, Color32::from_white_alpha(40))));
}

fn notice_line(ui: &mut Ui, text: &str) {
    egui::Frame::new().fill(Color32::from_rgb(0x22, 0x2B, 0x24)).corner_radius(14).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(text).size(13.0).color(TEXT));
    });
}

/// A rounded dark card like the Android module pages' cards.
fn card<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(BUBBLE)
        .corner_radius(22)
        .inner_margin(egui::Margin::symmetric(18, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui)
        })
        .inner
}

fn small_title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(11.5).strong().color(TEXT_DIM));
}

fn section_title(ui: &mut Ui, title: &str, subtitle: Option<&str>) {
    ui.add_space(26.0);
    ui.label(RichText::new(title).font(crate::ui::theme::subheading(ui.ctx(), 19.0)).strong().color(TEXT));
    if let Some(s) = subtitle {
        ui.label(RichText::new(s).size(12.0).color(TEXT_DIM));
    }
    ui.add_space(8.0);
}

/// A round-ended button; `filled` is the one thing to do next.
fn pill(ui: &mut Ui, text: &str, filled: bool, busy: bool, width: Option<f32>) -> egui::Response {
    let font = egui::FontId::proportional(13.5);
    let g = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), TEXT);
    let w = width.unwrap_or(g.size().x + 34.0 + if busy { 22.0 } else { 0.0 });
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 38.0), if busy { Sense::hover() } else { Sense::click() });
    if ui.is_rect_visible(rect) {
        let hover = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered(), QUICK);
        let press = ui.ctx().animate_bool_with_time(resp.id.with("press"), resp.is_pointer_button_down_on(), 0.1);
        let r = rect.shrink(press * 1.5);
        let (fill, ink) = if filled {
            (lerp_color(Color32::WHITE, Color32::from_gray(225), hover), Color32::BLACK)
        } else {
            (lerp_color(ICON_BG, Color32::from_rgb(0x42, 0x42, 0x48), hover), Color32::WHITE)
        };
        ui.painter().rect_filled(r, 19.0, fill);
        let mut x = r.center().x - g.size().x / 2.0;
        if busy {
            x += 11.0;
            spinner(ui, pos2(x - 16.0, r.center().y), 6.0, ink);
        }
        ui.painter().text(pos2(x, r.center().y), egui::Align2::LEFT_CENTER, text, font, ink);
    }
    resp.on_hover_cursor(if busy { egui::CursorIcon::Default } else { egui::CursorIcon::PointingHand })
}

fn spinner(ui: &Ui, center: Pos2, r: f32, color: Color32) {
    let t = ui.input(|i| i.time) as f32;
    let start = t * 6.0;
    let pts: Vec<Pos2> = (0..=20).map(|i| {
        let a = start + i as f32 / 20.0 * 4.4;
        center + vec2(a.cos(), a.sin()) * r
    }).collect();
    ui.painter().add(egui::Shape::line(pts, Stroke::new(2.0, color)));
    ui.ctx().request_repaint();
}

fn dashed_slot(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::hover());
    let p = ui.painter();
    let c = Color32::from_white_alpha(60);
    let r = 22.0;
    let st = Stroke::new(1.2, c);
    let (l, t, rt, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    for (a, z) in [(pos2(l + r, t), pos2(rt - r, t)), (pos2(l + r, b), pos2(rt - r, b)), (pos2(l, t + r), pos2(l, b - r)), (pos2(rt, t + r), pos2(rt, b - r))] {
        p.extend(egui::Shape::dashed_line(&[a, z], st, 6.0, 5.0));
    }
    for (cx, cy, a0) in [(l + r, t + r, 180.0f32), (rt - r, t + r, 270.0), (rt - r, b - r, 0.0), (l + r, b - r, 90.0)] {
        let pts: Vec<Pos2> = (0..=8).map(|i| {
            let a = (a0 + i as f32 * 90.0 / 8.0).to_radians();
            pos2(cx + r * a.cos(), cy + r * a.sin())
        }).collect();
        p.add(egui::Shape::line(pts, st));
    }
    p.text(rect.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(13.0), TEXT_DIM);
}

// ---- add a module ----

fn add_card(ui: &mut Ui, h: &Hub, acts: &mut Vec<Act>) {
    section_title(ui, tr("Add a module"), None);
    let checking = matches!(h.busy.check, CheckState::Checking);
    card(ui, |ui| {
        ui.label(RichText::new(tr("Paste a module's link, a GitHub project or a link to its manifest.json, or pick a .zip someone sent you.")).size(12.5).color(TEXT_DIM));
        ui.add_space(8.0);
        let mut link = h.ui.link.clone();
        let mut submit = false;
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 270.0).max(160.0);
            let r = ui.add(egui::TextEdit::singleline(&mut link).hint_text(tr("https://… or a GitHub project")).desired_width(w).margin(vec2(10.0, 7.0)));
            submit = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(4.0);
            if pill(ui, if checking { tr("Checking…") } else { tr("Check the link") }, !link.trim().is_empty(), checking, None).clicked() {
                submit = true;
            }
            if pill(ui, tr("From a file…"), false, false, None).clicked() && !checking {
                acts.push(Act::CheckFile);
            }
        });
        if link != h.ui.link {
            // typed: the page owns the text box, write it back after drawing
            acts.push(Act::SetLink(link));
        }
        if submit && !checking {
            acts.push(Act::CheckLink);
        }
        match &h.busy.check {
            CheckState::Failed(e) => {
                ui.add_space(6.0);
                ui.label(RichText::new(check_error_text(e)).size(12.5).color(RED_SOFT));
            }
            CheckState::Ready(r) => {
                ui.add_space(10.0);
                confirm(ui, h, r, acts);
            }
            _ => {}
        }
    });
}

/// What the link or zip turned out to be, before anything is added.
fn confirm(ui: &mut Ui, h: &Hub, r: &mochy_modules::Ready, acts: &mut Vec<Act>) {
    let already = h.reg.get(&r.id).is_some();
    egui::Frame::new().fill(Color32::from_rgb(0x26, 0x26, 0x29)).corner_radius(18).inner_margin(14).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let (ir, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
            letter_icon(ui, ir, &r.id, &r.name);
            ui.vertical(|ui| {
                ui.label(RichText::new(&r.name).font(crate::ui::theme::subheading(ui.ctx(), 17.0)).strong().color(TEXT));
                let mut line = r.from.clone();
                if !r.version.is_empty() {
                    line = format!("v{} · {line}", r.version);
                }
                ui.label(RichText::new(line).size(12.0).color(TEXT_DIM));
            });
        });
        ui.add_space(6.0);
        chips(ui, &r.features);
        if !r.android_only.is_empty() {
            ui.add_space(4.0);
            ui.label(RichText::new(android_only_text(&r.android_only)).size(12.0).color(AMBER));
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new(if already {
                tr("You already have this one. Adding it again updates it to what this says now.")
            } else {
                tr("It starts switched off, so nothing changes until you turn it on from its page.")
            })
            .size(12.0)
            .color(TEXT_DIM),
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let label = if h.busy.installing { tr("Adding…").to_owned() } else { format!("{} {}", tr("Add"), r.name) };
            if pill(ui, &label, true, h.busy.installing, None).clicked() {
                acts.push(Act::Install);
            }
            if !h.busy.installing && pill(ui, tr("Not now"), false, false, None).clicked() {
                acts.push(Act::Dismiss);
            }
        });
    });
}

/// Why a link or a file couldn't be added, in plain words.
pub fn check_error_text(e: &CheckError) -> String {
    match e {
        CheckError::NotALink => tr("That doesn't look like a link Mochy can use. It should start with https:// and point at a public site.").into(),
        CheckError::Unreachable(why) => format!("{} ({why})", tr("Couldn't reach that link. Check it and your connection, then try again.")),
        CheckError::NotAModule => tr("That answered, but it isn't a module Mochy can use.").into(),
        CheckError::Website => tr("That's a website, not a module.").into(),
        CheckError::NotAZip => tr("That file isn't a module. A module's .zip has a manifest.json inside it.").into(),
        CheckError::NeedsUrl => tr("This module plays songs or lyrics, but its .zip doesn't say where from. Its manifest.json needs a \"url\" pointing at its service.").into(),
        CheckError::HasCode => tr("This module brings its own Android code, which only runs in the Android app.").into(),
        CheckError::NoRelease => tr("That GitHub project has no published release yet.").into(),
        CheckError::NoModuleInRelease => tr("The newest release has no .zip with \"mochyymodule\" in its name.").into(),
        CheckError::TooBig => tr("That's too big to be a module.").into(),
        CheckError::WrongId => tr("The new copy says it's a different module, so it wasn't put in place of this one.").into(),
        CheckError::Storage(why) => format!("{} ({why})", tr("Couldn't save the module.")),
    }
}

fn updates_card(ui: &mut Ui, h: &Hub, updates: &[&Installed], acts: &mut Vec<Act>) {
    ui.add_space(14.0);
    card(ui, |ui| {
        let n = updates.len();
        let title = if n == 1 { tr("1 module has an update").to_owned() } else { tr("{n} modules have updates").replace("{n}", &n.to_string()) };
        ui.label(RichText::new(title).font(crate::ui::theme::subheading(ui.ctx(), 16.0)).strong().color(TEXT));
        ui.label(RichText::new(tr("Bring them up to date one by one from their rows, or all at once.")).size(12.0).color(TEXT_DIM));
        ui.add_space(8.0);
        let busy = h.busy.updating.is_some();
        if pill(ui, if busy { tr("Updating…") } else { tr("Update all") }, true, busy, None).clicked() {
            acts.push(Act::UpdateAll);
        }
    });
}

// ---- rows ----

fn rows(ui: &mut Ui, h: &Hub, list: &[&Installed], acts: &mut Vec<Act>) {
    ui.spacing_mut().item_spacing.y = 10.0;
    let n = list.len();
    for (i, m) in list.iter().enumerate() {
        row(ui, h, m, i > 0, i + 1 < n, acts);
    }
}

fn status_color(h: &Hub, m: &Installed) -> Color32 {
    if !m.enabled {
        return Color32::from_gray(110);
    }
    let nothing_here = m.features() == [Feature::Look] && !m.restyles();
    let down = m.builtin && mochy_modules::SongSource::of(m).is_some_and(|s| s.down_reason().is_some());
    if nothing_here || down || h.busy.ping.get(&m.id).is_some_and(|r| r.is_err()) { AMBER } else { GREEN }
}

// ---- the built-in modules' text (Android BuiltInModuleText.kt): translated on screen, ids and picks stay ----

/// A built-in module's description, translated.
fn builtin_description(m: &Installed) -> Option<&'static str> {
    if !m.builtin {
        return None;
    }
    Some(match m.id.as_str() {
        builtin::MONOCHROME => tr("Lossless FLAC for every song Monochrome has, no account needed, with every Audio Lab effect"),
        builtin::JIOSAAVN => tr("JioSaavn's catalog in AAC up to 320 kbps, no account needed. Strongest on Indian music"),
        _ => return None,
    })
}

fn description_of(m: &Installed) -> String {
    builtin_description(m).map(str::to_owned).unwrap_or_else(|| m.manifest.description.clone())
}

/// A built-in module's choice label / option description, translated (codec names stay as they are).
fn builtin_choice_text(m: &Installed, text: &str) -> String {
    if !m.builtin {
        return text.to_owned();
    }
    match text {
        "Stream" => tr("Stream"),
        "JioSaavn's best, 160 for the songs that don't have it" => tr("JioSaavn's best, 160 for the songs that don't have it"),
        "Half the data, still clear" => tr("Half the data, still clear"),
        "For slow or metered networks" => tr("For slow or metered networks"),
        other => return other.to_owned(),
    }
    .to_owned()
}

/// Why a pasted Monochrome server link wasn't added, in plain words.
pub fn server_problem_text(p: monochrome::ServerProblem) -> &'static str {
    match p {
        monochrome::ServerProblem::NotALink => tr("That doesn't look like a link Mochy can use. It should start with https:// and point at a public site."),
        monochrome::ServerProblem::Unreachable => tr("Couldn't reach that link. Check it and your connection, then try again."),
        monochrome::ServerProblem::NotAServer => tr("That isn't a Monochrome server, and no server was found on that site."),
        monochrome::ServerProblem::AlreadyAdded => tr("That server is already on the list."),
    }
}

fn feature_name(f: Feature) -> &'static str {
    tr(match f {
        Feature::Songs => "Songs",
        Feature::Lyrics => "Lyrics",
        Feature::Metadata => "Song info",
        Feature::Look => "Look",
        Feature::Audio => "Audio effects",
    })
}

fn row(ui: &mut Ui, h: &Hub, m: &Installed, can_up: bool, can_down: bool, acts: &mut Vec<Act>) {
    let id = Id::unique(("module_row", &m.id));
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 70.0), Sense::click());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let ctx = ui.ctx().clone();
    let hovered = ui.rect_contains_pointer(rect);
    let hover = ctx.animate_bool_with_time(id.with("hover"), hovered, QUICK);
    let press = ctx.animate_bool_with_time(id.with("press"), resp.is_pointer_button_down_on(), 0.1);
    let r = rect.shrink(press * 2.0);
    ui.painter().rect_filled(r, 22.0, lerp_color(BUBBLE, BUBBLE_HOVER, hover));

    let icon = Rect::from_min_size(pos2(r.left() + 13.0, r.center().y - 22.0), vec2(44.0, 44.0));
    module_icon(ui, icon, m, h);

    // right side: switch, update pill, reorder arrows
    let sw = Rect::from_center_size(pos2(r.right() - 34.0, r.center().y), vec2(40.0, 24.0));
    let sw_resp = ui.interact(sw.expand(6.0), id.with("switch"), Sense::click());
    knob_switch(ui, sw, m.enabled, id.with("knob"), sw_resp.hovered(), sw_resp.is_pointer_button_down_on());
    if sw_resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        acts.push(Act::Enable(m.id.clone(), !m.enabled));
    }
    let mut right = sw.left() - 12.0;
    if m.update.is_some() {
        let busy = h.busy.updating.as_deref() == Some(m.id.as_str());
        let text = if busy { tr("Updating…") } else { tr("Update") };
        let g = ui.painter().layout_no_wrap(text.to_owned(), egui::FontId::proportional(12.5), Color32::BLACK);
        let pr = Rect::from_min_max(pos2(right - g.size().x - 24.0, r.center().y - 14.0), pos2(right, r.center().y + 14.0));
        let pr_resp = ui.interact(pr, id.with("update"), Sense::click());
        let ph = ctx.animate_bool_with_time(id.with("upd_hover"), pr_resp.hovered(), QUICK);
        ui.painter().rect_filled(pr, 14.0, lerp_color(Color32::WHITE, Color32::from_gray(220), ph));
        ui.painter().galley(pos2(pr.center().x - g.size().x / 2.0, pr.center().y - g.size().y / 2.0), g, Color32::BLACK);
        if !busy && pr_resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            acts.push(Act::Update(m.id.clone()));
        }
        right = pr.left() - 10.0;
    }
    let arrows = ctx.animate_bool_with_time(id.with("arrows"), hovered && (can_up || can_down), QUICK);
    if arrows > 0.01 {
        for (k, (dir, enabled)) in [(-1, can_up), (1, can_down)].into_iter().enumerate() {
            let ar = Rect::from_center_size(pos2(right - 12.0, r.center().y + if k == 0 { -11.0 } else { 11.0 }), vec2(24.0, 20.0));
            let a_resp = ui.interact(ar, id.with(("nudge", dir)), if enabled { Sense::click() } else { Sense::hover() });
            let col = if !enabled { Color32::from_white_alpha(30) } else if a_resp.hovered() { Color32::WHITE } else { Color32::from_white_alpha(140) };
            let c = ar.center();
            let s = if dir < 0 { -1.0 } else { 1.0 };
            let tri = vec![c + vec2(-5.0, -2.5 * s), c + vec2(5.0, -2.5 * s), c + vec2(0.0, 3.5 * s)];
            ui.painter().add(egui::Shape::convex_polygon(tri, col.gamma_multiply(arrows), Stroke::NONE));
            if enabled && a_resp.on_hover_text(if dir < 0 { tr("Move up") } else { tr("Move down") }).clicked() {
                acts.push(Act::Nudge(m.id.clone(), dir));
            }
        }
        right -= 30.0 * arrows;
    }

    // name, dot, what it adds
    let tx = icon.right() + 14.0;
    let max_w = (right - tx - 8.0).max(40.0);
    let name_font = crate::ui::theme::subheading(&ctx, 16.0);
    let name_g = crate::widgets::galley_trunc(ui, &m.name(), name_font, TEXT, max_w - 16.0);
    let name_pos = pos2(tx, r.center().y - name_g.size().y - 1.0);
    let name_w = name_g.size().x;
    let name_h = name_g.size().y;
    ui.painter().galley(name_pos, name_g, TEXT);
    ui.painter().circle_filled(pos2(name_pos.x + name_w + 9.0, name_pos.y + name_h / 2.0 + 1.0), 4.0, status_color(h, m));
    let mut what: Vec<String> = m.features().into_iter().map(|f| feature_name(f).to_owned()).collect();
    if m.builtin {
        what.push(tr("Built in").to_owned());
    }
    what.push(format!("v{}", m.version()));
    crate::widgets::paint_text(ui, pos2(tx, r.center().y + 3.0), &what.join(" · "), egui::FontId::proportional(12.5), TEXT_DIM, max_w);

    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        acts.push(Act::Open(m.id.clone()));
    }
}

/// `lerp_color` keeping alpha (premultiplied channels).
fn lerp_rgba(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// The switch alone (same look as `controls::switch`).
fn knob_switch(ui: &Ui, track: Rect, on: bool, id: Id, hovered: bool, pressed: bool) {
    let ctx = ui.ctx();
    let t = ctx.animate_bool_with_time_and_easing(id, on, QUICK, egui::emath::easing::cubic_out);
    let hover = ctx.animate_bool_with_time(id.with("hover"), hovered, QUICK);
    let accent = ui.visuals().selection.bg_fill;
    let off = lerp_color(Color32::from_rgb(0x3A, 0x3A, 0x3E), Color32::from_rgb(0x48, 0x48, 0x4D), hover);
    ui.painter().rect_filled(track, track.height() / 2.0, lerp_color(off, accent, t));
    let press = ctx.animate_bool_with_time(id.with("press"), pressed, 0.12);
    let r = track.height() / 2.0 - 3.0;
    let stretch = press * 5.0;
    let x0 = track.left() + 3.0 + r;
    let x1 = track.right() - 3.0 - r;
    let cx = x0 + (x1 - x0) * t;
    let knob = Rect::from_min_max(pos2(cx - r - stretch * t, track.center().y - r), pos2(cx + r + stretch * (1.0 - t), track.center().y + r));
    ui.painter().rect_filled(knob.translate(vec2(0.0, 1.0)), r, Color32::from_black_alpha(40));
    ui.painter().rect_filled(knob, r, Color32::WHITE);
}

fn chips(ui: &mut Ui, features: &[Feature]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for f in features {
            let text = feature_name(*f);
            let g = ui.painter().layout_no_wrap(text.to_owned(), egui::FontId::proportional(12.0), TEXT);
            let (r, _) = ui.allocate_exact_size(g.size() + vec2(20.0, 10.0), Sense::hover());
            ui.painter().rect_filled(r, r.height() / 2.0, ICON_BG);
            ui.painter().galley(r.center() - g.size() / 2.0, g, TEXT);
        }
    });
}

fn android_only_text(parts: &[&'static str]) -> String {
    let names: Vec<&str> = parts
        .iter()
        .map(|p| match *p {
            "player" | "players" => tr("players"),
            "glass" => tr("glass"),
            "bar" => tr("nav bar"),
            "mini" => tr("mini player"),
            "pages" | "actions" => tr("pages"),
            "floating" => tr("floating lyrics skin"),
            "background" | "appBackground" => tr("app background"),
            "sheet" | "sheets" | "menu" => tr("sheets & menus"),
            other => other,
        })
        .fold(Vec::new(), |mut v, n| {
            if !v.contains(&n) {
                v.push(n);
            }
            v
        });
    format!("{} {}", tr("Some of it only shows in the Android app:"), names.join(", "))
}

// ---------------------------------------------------------------------------
// A module's page
// ---------------------------------------------------------------------------

fn module_page(ui: &mut Ui, h: &mut Hub, id: &str, acts: &mut Vec<Act>) {
    let Some(m) = h.reg.get(id).cloned() else { return };
    let ctx = ui.ctx().clone();
    // back
    let r = ui
        .horizontal(|ui| {
            let (b, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
            icons::paint(ui.painter(), b, Icon::Back, TEXT_DIM);
            ui.label(RichText::new(tr("Modules")).size(14.0).color(TEXT_DIM));
        })
        .response
        .interact(Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if r.clicked() || (ui.input(|i| i.key_pressed(egui::Key::Escape)) && !ctx.egui_wants_keyboard_input()) {
        acts.push(Act::Back);
    }
    ui.add_space(8.0);

    // banner + icon + name
    let files = h.reg.files_of(&m.id);
    let icon_art = resolve_art(m.manifest.icon.as_deref(), files.as_deref(), m.base.as_deref());
    let banner_art = resolve_art(m.manifest.banner.as_deref(), files.as_deref(), m.base.as_deref());
    let icon_tex = icon_art.as_ref().and_then(|a| texture(&ctx, a, 256));
    let banner_tex = banner_art.as_ref().and_then(|a| texture(&ctx, a, 900));
    let w = ui.available_width();
    let (banner, _) = ui.allocate_exact_size(vec2(w, 150.0), Sense::hover());
    let tint = icon_tex.as_ref().map(|t| t.1).or(banner_tex.as_ref().map(|t| t.1)).unwrap_or_else(|| seed_color(&m.id));
    paint_banner(ui, banner, banner_tex.as_ref().map(|t| &t.0), tint);
    let icon_rect = Rect::from_min_size(pos2(banner.left() + 20.0, banner.bottom() - 70.0), vec2(88.0, 88.0));
    match &icon_tex {
        Some((t, _)) => paint_rounded_image(ui, icon_rect, t, 20.0),
        None => letter_icon(ui, icon_rect, &m.id, &m.name()),
    }
    ui.add_space(30.0);
    ui.horizontal(|ui| {
        ui.add_space(4.0);
        ui.label(RichText::new(m.name()).font(crate::ui::theme::heading(&ctx, 30.0)).strong().color(TEXT));
        let (d, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
        ui.painter().circle_filled(d.center(), 7.0, status_color(h, &m));
    });
    let description = description_of(&m);
    if !description.is_empty() {
        ui.label(RichText::new(description).size(14.5).color(Color32::from_white_alpha(225)));
    }
    ui.add_space(6.0);
    chips(ui, &m.features());
    ui.add_space(16.0);
    let line = ui.available_rect_before_wrap();
    ui.painter().hline((line.left() + 4.0)..=(line.right() - 4.0), ui.cursor().top(), Stroke::new(1.0, Color32::from_white_alpha(60)));
    ui.add_space(16.0);
    ui.spacing_mut().item_spacing.y = 10.0;

    enable_card(ui, h, &m, acts);
    if !m.manifest.android_only.is_empty() {
        card(ui, |ui| {
            ui.label(RichText::new(android_only_text(&m.manifest.android_only)).size(12.5).color(TEXT_DIM));
        });
    }
    info_card(ui, h, &m, acts);
    update_card(ui, h, &m, acts);
    if m.base.is_some() || m.builtin {
        server_card(ui, h, &m, acts);
    }
    if m.builtin && m.id == builtin::MONOCHROME {
        servers_card(ui, h, &m, acts);
    }
    options(ui, h, &m, acts);
    if m.adds(Feature::Audio) {
        effects_card(ui, h, &m);
    }
    if m.adds(Feature::Songs) || m.adds(Feature::Lyrics) || m.adds(Feature::Metadata) {
        test_card(ui, h, &m, acts);
    }
    ui.add_space(8.0);
    if m.builtin {
        card(ui, |ui| {
            ui.label(RichText::new(tr("This module comes with Mochy, so it can't be removed. Turn it off to stop using it.")).size(12.5).color(TEXT_DIM));
        });
    } else {
        remove_card(ui, h, &m, acts);
    }
    ui.add_space(30.0);
}

fn paint_banner(ui: &Ui, rect: Rect, tex: Option<&egui::TextureHandle>, tint: Color32) {
    let p = ui.painter_at(rect);
    // a soft wash in the module's colour, fading into the page
    let top = Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 150);
    let mut mesh = egui::Mesh::default();
    let mid_y = rect.top() + rect.height() * 0.45;
    let pts = [(rect.left_top(), top), (rect.right_top(), top), (pos2(rect.right(), mid_y), top.gamma_multiply(0.7)), (pos2(rect.left(), mid_y), top.gamma_multiply(0.7)), (rect.right_bottom(), Color32::TRANSPARENT), (rect.left_bottom(), Color32::TRANSPARENT)];
    for (pos, c) in pts {
        mesh.colored_vertex(pos, c);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    mesh.add_triangle(3, 2, 4);
    mesh.add_triangle(3, 4, 5);
    p.add(mesh);
    if let Some(t) = tex {
        // the banner itself, opaque at the top and melting away at the bottom
        let uv = crate::widgets::cover_uv(t.size_vec2(), rect.size());
        let mut m = egui::Mesh::with_texture(t.id());
        let rows = [(0.0f32, 255u8), (0.55, 255), (1.0, 0)];
        for (fy, a) in rows {
            let y = rect.top() + rect.height() * fy;
            let v = uv.top() + uv.height() * fy;
            let c = Color32::from_white_alpha(a);
            m.vertices.push(egui::epaint::Vertex { pos: pos2(rect.left(), y), uv: pos2(uv.left(), v), color: c });
            m.vertices.push(egui::epaint::Vertex { pos: pos2(rect.right(), y), uv: pos2(uv.right(), v), color: c });
        }
        for k in 0..2u32 {
            let b = k * 2;
            m.add_triangle(b, b + 1, b + 3);
            m.add_triangle(b, b + 3, b + 2);
        }
        p.add(m);
    }
}

fn paint_rounded_image(ui: &Ui, rect: Rect, t: &egui::TextureHandle, radius: f32) {
    egui::Image::from_texture(t)
        .uv(crate::widgets::cover_uv(t.size_vec2(), rect.size()))
        .corner_radius(CornerRadius::same(radius as u8))
        .paint_at(ui, rect);
}

fn seed_color(seed: &str) -> Color32 {
    let mut x: u32 = 2166136261;
    for b in seed.bytes() {
        x = (x ^ b as u32).wrapping_mul(16777619);
    }
    let hue = (x % 360) as f32 / 360.0;
    egui::ecolor::Hsva::new(hue, 0.45, 0.62, 1.0).into()
}

/// The first letter on a colour, when a module has no icon.
fn letter_icon(ui: &Ui, rect: Rect, seed: &str, name: &str) {
    let radius = rect.width() * 0.23;
    ui.painter().rect_filled(rect, radius, seed_color(seed));
    let letter: String = name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into());
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, letter, crate::ui::theme::heading(ui.ctx(), rect.height() * 0.46), Color32::WHITE);
}

fn module_icon(ui: &Ui, rect: Rect, m: &Installed, h: &Hub) {
    let files = h.reg.files_of(&m.id);
    let art = resolve_art(m.manifest.icon.as_deref(), files.as_deref(), m.base.as_deref());
    match art.as_ref().and_then(|a| texture(ui.ctx(), a, 128)) {
        Some((t, _)) => paint_rounded_image(ui, rect, &t, rect.width() * 0.23),
        None => letter_icon(ui, rect, &m.id, &m.name()),
    }
}

/// The one switch, and what turning it on does.
fn enable_card(ui: &mut Ui, h: &Hub, m: &Installed, acts: &mut Vec<Act>) {
    let _ = h;
    card(ui, |ui| {
        let mut on = m.enabled;
        let resp = ui
            .horizontal(|ui| {
                let (c, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                let t = ui.ctx().animate_bool_with_time(Id::unique(("enable_check", &m.id)), on, QUICK);
                ui.painter().circle_filled(c.center(), 12.0, Color32::from_white_alpha((90.0 + 140.0 * t) as u8));
                if t > 0.05 {
                    let k = c.center();
                    let pts = vec![k + vec2(-5.0, 0.5), k + vec2(-1.5, 4.0), k + vec2(5.5, -3.5)];
                    ui.painter().add(egui::Shape::line(pts, Stroke::new(2.0, Color32::BLACK.gamma_multiply(t))));
                }
                ui.add_space(6.0);
                controls::switch(ui, &mut on, RichText::new(tr("Enable")).size(15.0).strong())
            })
            .inner;
        if resp.changed() {
            acts.push(Act::Enable(m.id.clone(), on));
        }
        let mut what: Vec<String> = Vec::new();
        for f in m.features() {
            what.push(match f {
                Feature::Songs if m.builtin => format!(
                    "{} {}",
                    tr("Songs you play are looked for here first and play from it when it has them; YouTube plays the rest. The order of the song modules on the Modules page is the order they're asked in."),
                    tr("Its songs also show up in Search under \"From modules\"."),
                ),
                Feature::Songs => format!("{} {}", tr("Its songs show up in Search under \"From modules\", and play from"), m.name()),
                Feature::Lyrics => tr("Its lyrics join your lyrics sources, asked first.").into(),
                Feature::Metadata => tr("It can tell Mochy about a song (try it with the test below).").into(),
                Feature::Look => tr("Its look replaces your look settings while it's on, and yours come back when you turn it off.").into(),
                Feature::Audio => tr("Its effects show up under Audio Lab → Liveprog while it's on.").into(),
            });
        }
        if !what.is_empty() {
            ui.add_space(4.0);
            ui.label(RichText::new(what.join(" ")).size(12.0).color(TEXT_DIM));
        }
    });
}

fn info_line(ui: &mut Ui, label: &str, value: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(RichText::new(label).size(14.0).strong().color(TEXT));
        ui.label(RichText::new(value).size(14.0).color(Color32::from_white_alpha(205)));
    });
}

fn date_label(ms: i64) -> String {
    // days since the epoch → y-m-d (civil-from-days, no time zone)
    let days = ms.div_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if mo <= 2 { 1 } else { 0 };
    format!("{y}-{mo:02}-{d:02}")
}

fn info_card(ui: &mut Ui, h: &Hub, m: &Installed, acts: &mut Vec<Act>) {
    card(ui, |ui| {
        small_title(ui, tr("Module info"));
        ui.add_space(2.0);
        if m.added_at > 0 {
            info_line(ui, tr("Added"), &date_label(m.added_at));
        }
        let source = if m.builtin {
            tr("Built into Mochy").to_owned()
        } else if m.from.is_empty() {
            m.base.clone().unwrap_or_default()
        } else {
            m.from.clone()
        };
        info_line(ui, tr("Source:"), &source);
        if let Some(url) = builtin::source_url(&m.id).filter(|_| m.builtin) {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new(tr("Code")).size(14.0).strong().color(TEXT));
                ui.hyperlink_to(RichText::new(url.trim_start_matches("https://")).size(14.0), url);
            });
        }
        info_line(ui, tr("Version"), &m.version());
        if let Some(a) = &m.manifest.author {
            info_line(ui, tr("Author"), a);
        }
        let status = if m.enabled { tr("On") } else { tr("Off") };
        info_line(ui, tr("Status"), status);
        info_line(ui, "ID", &m.id);
        if m.enabled
            && let Some(above) = h.reg.covered_by(&m.id)
        {
            ui.add_space(4.0);
            ui.label(RichText::new(tr("{name} is on above this look, so where both change the same thing, {name} wins.").replace("{name}", &above)).size(12.0).color(TEXT_DIM));
            if pill(ui, tr("Put this look on top"), true, false, None).clicked() {
                acts.push(Act::Raise(m.id.clone()));
            }
        }
    });
}

fn ago(ms: i64) -> String {
    let minutes = ((mochy_modules::registry::now_ms() - ms).max(0) / 60_000) as u64;
    crate::ui::i18n::ago_label(minutes)
}

fn update_card(ui: &mut Ui, h: &Hub, m: &Installed, acts: &mut Vec<Act>) {
    let Some(source) = &m.source else { return };
    card(ui, |ui| {
        small_title(ui, tr("Updates"));
        ui.add_space(2.0);
        let headline = match (&m.update, m.checked_at) {
            (Some(u), _) => match &u.version {
                Some(v) => tr("A newer version is out: {v}").replace("{v}", v),
                None => tr("Something new was published for it.").into(),
            },
            (None, Some(t)) => tr("You're on the newest one. Checked {ago}.").replace("{ago}", &ago(t)),
            (None, None) => tr("Mochy looks for a newer one a few times a day.").into(),
        };
        ui.label(RichText::new(headline).size(15.0).strong().color(TEXT));
        ui.label(RichText::new(format!("{} {}", tr("From"), source.label())).size(12.0).color(TEXT_DIM));
        ui.add_space(6.0);
        if let Some(u) = &m.update {
            let busy = h.busy.updating.as_deref() == Some(m.id.as_str());
            let label = if busy {
                tr("Updating…").to_owned()
            } else {
                u.version.as_ref().map(|v| tr("Update to {v}").replace("{v}", v)).unwrap_or_else(|| tr("Update now").into())
            };
            if pill(ui, &label, true, busy, None).clicked() {
                acts.push(Act::Update(m.id.clone()));
            }
        } else {
            let busy = h.busy.checking_update.contains(&m.id);
            if pill(ui, if busy { tr("Checking…") } else { tr("Check for updates") }, false, busy, None).clicked() {
                acts.push(Act::CheckUpdate(m.id.clone()));
            }
        }
    });
}

fn server_card(ui: &mut Ui, h: &Hub, m: &Installed, acts: &mut Vec<Act>) {
    let busy = h.busy.pinging.contains(&m.id);
    ui.horizontal(|ui| {
        if pill(ui, if busy { tr("Checking…") } else { tr("Check server") }, false, busy, None).clicked() {
            acts.push(Act::Ping(m.id.clone()));
        }
        match h.busy.ping.get(&m.id) {
            Some(Ok(note)) if !note.is_empty() => {
                ui.label(RichText::new(tr("{n} servers answer.").replace("{n}", note)).size(12.5).color(GREEN));
            }
            Some(Ok(_)) => {
                ui.label(RichText::new(tr("The server answers.")).size(12.5).color(GREEN));
            }
            Some(Err(e)) => {
                ui.label(RichText::new(format!("{} ({e})", tr("The server didn't answer."))).size(12.5).color(AMBER));
            }
            None => {}
        }
    });
    if m.builtin
        && let Some(why) = mochy_modules::SongSource::of(m).and_then(|s| s.down_reason())
    {
        ui.label(RichText::new(format!("{} ({why})", tr("Passed over for a few minutes because it didn't answer."))).size(12.0).color(AMBER));
    }
}

/// Monochrome's servers: its own track streamer, and ones people add off a Monochrome site.
fn servers_card(ui: &mut Ui, h: &Hub, m: &Installed, acts: &mut Vec<Act>) {
    shots_anchor(ui, "servers");
    section_title(ui, tr("Servers"), Some(tr("Songs are looked for on the servers you add first, then on Monochrome's own.")));
    card(ui, |ui| {
        let added = monochrome::added_servers(&m.values);
        for server in monochrome::servers(&m.values) {
            let is_added = added.iter().any(|a| a.url == server.url);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    let name = if server.name.is_empty() { server.url.clone() } else { server.name.clone() };
                    ui.label(RichText::new(name).size(14.0).strong().color(TEXT));
                    let kind = match server.kind {
                        monochrome::Kind::Streamer => tr("Track streamer"),
                        monochrome::Kind::Relay => tr("Audio relay"),
                    };
                    let mut line = format!("{} · {kind}", server.url.trim_start_matches("https://"));
                    if !is_added {
                        line.push_str(&format!(" · {}", tr("Built in")));
                    }
                    ui.label(RichText::new(line).size(12.0).color(TEXT_DIM));
                });
                if is_added {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if pill(ui, tr("Remove"), false, false, None).clicked() {
                            acts.push(Act::RemoveServer(m.id.clone(), server.url.clone()));
                        }
                    });
                }
            });
            ui.add_space(4.0);
        }
        ui.add_space(4.0);
        ui.label(RichText::new(tr("Add a server: paste the link of a Monochrome server, or of a Monochrome site and Mochy finds the server it plays from.")).size(12.0).color(TEXT_DIM));
        ui.add_space(4.0);
        let busy = h.busy.adding_server;
        let mut link = h.ui.server_link.clone();
        let mut submit = false;
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 150.0).max(140.0);
            let r = ui.add(egui::TextEdit::singleline(&mut link).hint_text("https://…").desired_width(w).margin(vec2(10.0, 7.0)));
            submit = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if pill(ui, if busy { tr("Checking…") } else { tr("Add server") }, !link.trim().is_empty(), busy, None).clicked() {
                submit = true;
            }
        });
        if link != h.ui.server_link {
            acts.push(Act::SetServerLink(link));
        }
        if submit && !busy {
            acts.push(Act::AddServer(m.id.clone()));
        }
        if let Some(e) = &h.busy.server_error {
            ui.label(RichText::new(e).size(12.5).color(RED_SOFT));
        }
    });
}

/// The module's own settings (text, toggle, choice, slider).
fn options(ui: &mut Ui, h: &mut Hub, m: &Installed, acts: &mut Vec<Act>) {
    // a built-in module's quality is its own choice (Android shows it as "Stream")
    let settings = if m.builtin { m.manifest.settings.iter().collect() } else { m.manifest.page_settings() };
    if settings.is_empty() {
        return;
    }
    shots_anchor(ui, "options");
    section_title(ui, tr("Options"), None);
    let now = m.manifest.current_values(&m.values);
    for s in settings {
        let value = now.get(&s.key).cloned().unwrap_or_default();
        card(ui, |ui| match s.kind {
            FieldKind::Toggle => {
                let mut on = value.eq_ignore_ascii_case("true");
                if controls::switch(ui, &mut on, RichText::new(&s.label).size(14.5)).changed() {
                    acts.push(Act::SetValue(m.id.clone(), s.key.clone(), on.to_string(), false));
                }
                if !s.description.is_empty() {
                    ui.label(RichText::new(&s.description).size(12.0).color(TEXT_DIM));
                }
            }
            FieldKind::Select => {
                ui.label(RichText::new(builtin_choice_text(m, &s.label)).size(14.5).strong().color(TEXT));
                if !s.description.is_empty() {
                    ui.label(RichText::new(&s.description).size(12.0).color(TEXT_DIM));
                }
                ui.add_space(2.0);
                for o in &s.options {
                    let picked = o.value == value;
                    if option_row(ui, Id::unique(("module_opt", &m.id, &s.key, &o.value)), &o.label, picked).clicked() && !picked {
                        acts.push(Act::SetValue(m.id.clone(), s.key.clone(), o.value.clone(), false));
                    }
                }
                if let Some(o) = s.options.iter().find(|o| o.value == value && !o.description.is_empty()) {
                    ui.label(RichText::new(builtin_choice_text(m, &o.description)).size(12.0).color(TEXT_DIM));
                }
            }
            FieldKind::Text => {
                ui.label(RichText::new(&s.label).size(14.5).strong().color(TEXT));
                let key = format!("{}/{}", m.id, s.key);
                let buf = h.ui.edits.entry(key).or_insert_with(|| value.clone());
                let hint = if s.hint.is_empty() { tr("Type here").to_owned() } else { s.hint.clone() };
                let r = ui.add(egui::TextEdit::singleline(buf).hint_text(hint).desired_width(ui.available_width()).margin(vec2(10.0, 7.0)));
                if r.changed() {
                    acts.push(Act::SetValue(m.id.clone(), s.key.clone(), buf.clone(), true));
                } else if !r.has_focus() && *buf != value {
                    *buf = value.clone();
                }
                if !s.description.is_empty() {
                    ui.label(RichText::new(&s.description).size(12.0).color(TEXT_DIM));
                }
            }
            FieldKind::Slider => {
                ui.label(RichText::new(&s.label).size(14.5).strong().color(TEXT));
                let mut v: f32 = value.parse().unwrap_or(s.min).clamp(s.min, s.max);
                ui.spacing_mut().slider_width = (ui.available_width() - 80.0).max(80.0);
                let decimals = match s.step { Some(st) if st >= 1.0 => 0, Some(st) if st >= 0.1 => 1, _ => 2 };
                let mut slider = egui::Slider::new(&mut v, s.min..=s.max).clamping(egui::SliderClamping::Always).fixed_decimals(decimals);
                if let Some(step) = s.step {
                    slider = slider.step_by(step as f64);
                }
                let r = ui.add(slider);
                if r.changed() {
                    acts.push(Act::SetValue(m.id.clone(), s.key.clone(), format!("{v}"), r.dragged()));
                }
                if !s.description.is_empty() {
                    ui.label(RichText::new(&s.description).size(12.0).color(TEXT_DIM));
                }
            }
        });
    }
}

/// One option of a choice: a round row with a radio dot.
fn option_row(ui: &mut Ui, id: Id, label: &str, picked: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    let ctx = ui.ctx();
    let sel = ctx.animate_bool_with_time(id.with("sel"), picked, 0.2);
    let hover = ctx.animate_bool_with_time(id.with("hover"), resp.hovered(), QUICK);
    let fill = lerp_rgba(lerp_rgba(Color32::TRANSPARENT, Color32::from_white_alpha(10), hover), Color32::from_white_alpha(22), sel);
    ui.painter().rect_filled(rect, 14.0, fill);
    let c = pos2(rect.left() + 20.0, rect.center().y);
    let accent = ui.visuals().selection.bg_fill;
    ui.painter().circle_stroke(c, 8.0, Stroke::new(1.5, lerp_color(Color32::from_white_alpha(110), accent, sel)));
    if sel > 0.01 {
        ui.painter().circle_filled(c, 4.5 * sel, accent);
    }
    ui.painter().text(pos2(rect.left() + 38.0, rect.center().y), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(14.0), TEXT);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn effects_card(ui: &mut Ui, h: &Hub, m: &Installed) {
    section_title(ui, tr("Effects"), Some(tr("Pick them in Audio Lab → Audio FX → Liveprog → From modules.")));
    card(ui, |ui| {
        for p in &m.manifest.audio {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&p.name).size(14.0).strong().color(TEXT));
                if let Some(c) = &p.category {
                    ui.label(RichText::new(c).size(12.0).color(TEXT_DIM));
                }
                if p.native {
                    ui.label(RichText::new(tr("Android only")).size(12.0).color(AMBER));
                }
            });
            if let Some(d) = &p.description {
                ui.label(RichText::new(d).size(12.0).color(TEXT_DIM));
            }
        }
        if !m.enabled {
            ui.label(RichText::new(tr("Turn the module on to use them.")).size(12.0).color(TEXT_FAINT));
        }
        let _ = h;
    });
}

fn test_card(ui: &mut Ui, h: &mut Hub, m: &Installed, acts: &mut Vec<Act>) {
    shots_anchor(ui, "test");
    section_title(ui, tr("Test the module"), Some(tr("Type a song as \"Artist - Title\" and see what this module answers.")));
    let running = matches!(h.busy.tests.get(&m.id), Some(TestState::Running));
    card(ui, |ui| {
        let mut run_now = false;
        ui.horizontal(|ui| {
            let buf = h.ui.test_song.entry(m.id.clone()).or_default();
            let r = ui.add(egui::TextEdit::singleline(buf).hint_text("Artist - Title").desired_width((ui.available_width() - 150.0).max(120.0)).margin(vec2(10.0, 7.0)));
            run_now = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if pill(ui, if running { tr("Checking…") } else { tr("Run the test") }, true, running, None).clicked() {
                run_now = true;
            }
        });
        if run_now && !running {
            acts.push(Act::Test(m.id.clone()));
        }
        if let Some(TestState::Done(rep)) = h.busy.tests.get(&m.id) {
            let rep: &super::TestReport = rep;
            ui.add_space(4.0);
            if let Some(l) = &rep.lyrics {
                test_line(ui, tr("Lyrics"), match l {
                    Ok(Some(raw)) => {
                        let (lines, sync) = mochy_lyrics::parse_lrc(raw);
                        let kind = match sync {
                            mochy_lyrics::SyncKind::Word => tr("word synced"),
                            mochy_lyrics::SyncKind::Line => tr("line synced"),
                            _ => tr("plain"),
                        };
                        let first: Vec<&str> = lines.iter().map(|l| l.text.as_str()).filter(|t| !t.trim().is_empty()).take(2).collect();
                        Ok(format!("{kind} · {} {} — “{}”", lines.len(), tr("lines"), first.join(" / ")))
                    }
                    Ok(None) => Err(tr("No lyrics for that song.").to_owned()),
                    Err(e) => Err(e.clone()),
                });
            }
            if let Some(md) = &rep.metadata {
                test_line(ui, tr("Song info"), match md {
                    Ok(Some(i)) => {
                        let mut facts: Vec<String> = Vec::new();
                        if !i.genres.is_empty() {
                            facts.push(i.genres.join(", "));
                        }
                        if let Some(d) = &i.release_date {
                            facts.push(d.clone());
                        }
                        if let Some(a) = &i.album {
                            facts.push(a.clone());
                        }
                        if !i.writers.is_empty() {
                            facts.push(format!("{} {}", tr("Written by"), i.writers.join(", ")));
                        }
                        if let Some(l) = &i.label {
                            facts.push(l.clone());
                        }
                        if let Some(a) = &i.about {
                            facts.push(a.chars().take(140).collect());
                        }
                        Ok(facts.join(" · "))
                    }
                    Ok(None) => Err(tr("It doesn't know that song.").to_owned()),
                    Err(e) => Err(e.clone()),
                });
            }
            if let Some(songs) = &rep.songs {
                test_line(ui, tr("Search"), match songs {
                    Ok(list) if !list.is_empty() => Ok(list.iter().take(3).map(|t| format!("{} · {}", t.title, t.artist)).collect::<Vec<_>>().join("  |  ")),
                    Ok(_) => Err(tr("No songs found.").to_owned()),
                    Err(e) => Err(e.clone()),
                });
            }
            if let Some(st) = &rep.stream {
                test_line(ui, tr("Stream"), match st {
                    Ok(Some(s)) if s.kind == mochy_modules::StreamKind::File => Ok(s.quality_label.clone()),
                    Ok(Some(s)) => Err(format!("{} — {}", s.quality_label, tr("HLS/DASH streams can't be played on the desktop yet."))),
                    Ok(None) => Err(tr("No stream Mochy can play.").to_owned()),
                    Err(e) => Err(e.clone()),
                });
            }
        }
    });
}

fn test_line(ui: &mut Ui, what: &str, r: Result<String, String>) {
    ui.horizontal_wrapped(|ui| {
        let (ok, text) = match r {
            Ok(t) => (true, t),
            Err(t) => (false, t),
        };
        let (d, _) = ui.allocate_exact_size(vec2(10.0, 18.0), Sense::hover());
        ui.painter().circle_filled(d.center(), 4.0, if ok { GREEN } else { AMBER });
        ui.label(RichText::new(what).size(13.5).strong().color(TEXT));
        ui.label(RichText::new(text).size(13.0).color(TEXT_DIM));
    });
}

fn remove_card(ui: &mut Ui, h: &Hub, m: &Installed, acts: &mut Vec<Act>) {
    let asking = h.ui.removing.as_deref() == Some(m.id.as_str());
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(Id::unique(("remove_hover", &m.id)), resp.hovered(), QUICK);
    ui.painter().rect_filled(rect, 22.0, lerp_rgba(Color32::from_rgba_unmultiplied(0xFF, 0x45, 0x3A, 0x33), Color32::from_rgba_unmultiplied(0xFF, 0x45, 0x3A, 0x4D), hover));
    let ic = Rect::from_center_size(pos2(rect.left() + 28.0, rect.center().y), vec2(18.0, 18.0));
    icons::paint(ui.painter(), ic, Icon::Trash, RED_SOFT);
    ui.painter().text(pos2(rect.left() + 48.0, rect.center().y), egui::Align2::LEFT_CENTER, tr("Remove this module"), egui::FontId::proportional(15.0), RED_SOFT);
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        acts.push(Act::AskRemove(if asking { None } else { Some(m.id.clone()) }));
    }
    controls::reveal(ui, ("remove_confirm", &m.id), asking, |ui| {
        ui.add_space(4.0);
        card(ui, |ui| {
            ui.label(RichText::new(tr("Remove {name}?").replace("{name}", &m.name())).size(15.0).strong().color(TEXT));
            ui.label(RichText::new(tr("Its settings, pictures and anything it added go with it, and its look gives your settings back. You can add it again any time.")).size(12.5).color(TEXT_DIM));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if pill(ui, tr("Remove"), true, false, None).clicked() {
                    acts.push(Act::Remove(m.id.clone()));
                }
                if pill(ui, tr("Not now"), false, false, None).clicked() {
                    acts.push(Act::AskRemove(None));
                }
            });
        });
    });
}

// ---------------------------------------------------------------------------
// Search → "From modules"
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ModuleSearch {
    query: String,
    loading: bool,
    /// Per module (name, songs), in the order of the Modules page.
    results: Vec<(String, std::sync::Arc<Vec<mochy_core::models::Song>>)>,
}

static MODULE_SEARCH: LazyLock<Mutex<ModuleSearch>> = LazyLock::new(Default::default);

/// Under the search results: what the song-source modules that are on found
/// for the same query. Their rows play through the module's stream.
pub fn search_section(ui: &mut Ui, cx: &mut crate::actions::Ctx, query: Option<&str>) {
    let Some(q) = query.map(str::trim).filter(|q| !q.is_empty()) else { return };
    let sources: Vec<(String, String)> = {
        let h = hub();
        h.reg.enabled().filter(|m| m.adds(Feature::Songs)).map(|m| (m.id.clone(), m.name())).collect()
    };
    if sources.is_empty() {
        return;
    }
    let Ok(mut st) = MODULE_SEARCH.lock() else { return };
    if st.query != q {
        st.query = q.to_owned();
        st.loading = true;
        st.results.clear();
        let query = q.to_owned();
        let ctx = ui.ctx().clone();
        super::rt().spawn(async move {
            let found = super::search(query.clone()).await;
            let names: HashMap<String, String> = hub().reg.modules().iter().map(|m| (m.id.clone(), m.name())).collect();
            let results = found
                .into_iter()
                .filter(|(_, list)| !list.is_empty())
                .map(|(id, list)| {
                    let songs: Vec<mochy_core::models::Song> = list.iter().take(10).map(|t| super::to_song(&id, t)).collect();
                    (names.get(&id).cloned().unwrap_or(id), std::sync::Arc::new(songs))
                })
                .collect();
            if let Ok(mut st) = MODULE_SEARCH.lock()
                && st.query == query
            {
                st.loading = false;
                st.results = results;
            }
            ctx.request_repaint();
        });
    }
    let loading = st.loading;
    let results = st.results.clone();
    drop(st);
    if !loading && results.is_empty() {
        return;
    }
    ui.add_space(16.0);
    crate::widgets::section_title(ui, tr("From modules"));
    if loading {
        crate::widgets::loading(ui, tr("Asking your modules…"));
        return;
    }
    for (name, songs) in results {
        ui.label(RichText::new(name).size(13.0).strong().color(TEXT_DIM));
        ui.add_space(4.0);
        crate::widgets::song_list(ui, cx, &songs, crate::widgets::RowOpts { show_album: true, ..Default::default() });
        ui.add_space(10.0);
    }
}

// ---------------------------------------------------------------------------
// Pictures (icons, banners) — loaded off the UI thread, cached
// ---------------------------------------------------------------------------

enum Slot {
    Loading,
    Ready(egui::TextureHandle, Color32),
    Failed,
}

static TEXTURES: LazyLock<Mutex<HashMap<String, Slot>>> = LazyLock::new(Default::default);

/// A module picture as a texture (with its average colour), `None` while loading.
fn texture(ctx: &egui::Context, art: &Art, px: u32) -> Option<(egui::TextureHandle, Color32)> {
    let key = match art {
        Art::File(p) => format!("{}@{px}", p.display()),
        Art::Url(u) => format!("{u}@{px}"),
    };
    let mut map = TEXTURES.lock().ok()?;
    match map.get(&key) {
        Some(Slot::Ready(t, c)) => return Some((t.clone(), *c)),
        Some(_) => return None,
        None => {}
    }
    map.insert(key.clone(), Slot::Loading);
    drop(map);
    let art = art.clone();
    let ctx = ctx.clone();
    super::rt().spawn(async move {
        const MAX: usize = 8 * 1024 * 1024;
        let bytes = match &art {
            Art::File(p) => std::fs::read(p).ok().filter(|b| b.len() <= MAX),
            Art::Url(u) => mochy_modules::guard::get_capped(u, "image/*", MAX, Duration::from_secs(20)).await.ok().filter(|(s, _)| (200..300).contains(s)).map(|(_, b)| b),
        };
        let decoded = tokio::task::spawn_blocking(move || {
            let img = image::load_from_memory(&bytes?).ok()?;
            let img = img.thumbnail(px, px).to_rgba8();
            let (w, h) = img.dimensions();
            let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
            for p in img.pixels().step_by(7) {
                if p[3] > 128 {
                    r += p[0] as u64;
                    g += p[1] as u64;
                    b += p[2] as u64;
                    n += 1;
                }
            }
            let avg = match (r.checked_div(n), g.checked_div(n), b.checked_div(n)) {
                (Some(r), Some(g), Some(b)) => Color32::from_rgb(r as u8, g as u8, b as u8),
                _ => Color32::from_gray(90),
            };
            Some((egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw()), avg))
        })
        .await
        .ok()
        .flatten();
        let slot = match decoded {
            Some((img, avg)) => Slot::Ready(ctx.load_texture(format!("module-art:{key}"), img, egui::TextureOptions::LINEAR), avg),
            None => Slot::Failed,
        };
        if let Ok(mut map) = TEXTURES.lock() {
            map.insert(key, slot);
        }
        ctx.request_repaint();
    });
    None
}
