//! The profile page and its morph out of the ID card (Android
//! `UserProfilePage.kt` + `ProfileMorph.kt`).
//!
//! The Mochy page zooms towards you around the card and fades while the
//! profile page's dotted black comes up behind it, and copies of the card's
//! picture, name and number fly to the spots the page keeps for them — on
//! the container-open spring (damping 0.88, stiffness 150). When they land,
//! the page's own ones take over and the rest of the page rises in row by
//! row. Back plays it the other way on the 560 ms container-close ease.
//! Everything is measured live on both ends, so a scrolled page or a long
//! name still lines up on the first and last frame.

use std::sync::Arc;

use egui::{Align2, Color32, CornerRadius, Id, Pos2, Rect, Sense, Ui, Vec2, pos2, vec2};
use mochy_core::models::Song;

use super::card::{self, Parts};
use super::kit::{self, Anim, Clock, Curve};
use super::{PageArgs, ProfileEvent, ProfileUi};
use crate::actions::{Action, Ctx};
use crate::images::ImageSrc;
use crate::nav::{LibTab, Route};
use crate::ui::i18n::{songs_count, tr};
use crate::widgets;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum Phase {
    #[default]
    Closed,
    /// Laid out unseen for a frame first, so the flight's targets are known.
    Preparing,
    Opening,
    Open,
    Closing,
}

/// Where the flying copies land (screen space).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Targets {
    photo: Rect,
    name: (Pos2, f32),
    number: (Pos2, f32),
}

/// How much the Mochy page grows as it fades away behind the profile page.
const PAGE_ZOOM: f32 = 0.14;
const INSET: f32 = 24.0;
const PHOTO: f32 = 98.0;
const NAME_SIZE: f32 = 60.0;
const MIN_NAME_SIZE: f32 = 34.0;
const NAME_SPACING: f32 = -0.05;
const TAG_SIZE: f32 = 11.0;
const TAG_GREY: Color32 = Color32::from_rgb(0xB5, 0xB5, 0xB5);

pub(super) struct Morph {
    phase: Phase,
    page_out: Anim,
    backdrop: Anim,
    photo: Anim,
    name: Anim,
    number: Anim,
    content: Anim,
    from: Parts,
    pivot: Pos2,
    target: Option<Targets>,
    done_at: f64,
    /// Debug screenshots: open as soon as the card was drawn (frozen at this progress).
    debug: Option<Option<f32>>,
    frozen: Option<f32>,
}

impl Default for Morph {
    fn default() -> Self {
        Morph {
            phase: Phase::Closed,
            page_out: Anim::at(0.0),
            backdrop: Anim::at(0.0),
            photo: Anim::at(0.0),
            name: Anim::at(0.0),
            number: Anim::at(0.0),
            content: Anim::at(0.0),
            from: Parts::default(),
            pivot: Pos2::ZERO,
            target: None,
            done_at: 0.0,
            debug: None,
            frozen: None,
        }
    }
}

impl Morph {
    pub fn is_active(&self) -> bool {
        self.phase != Phase::Closed
    }

    /// The page fully covers the Mochy page (which then isn't drawn at all).
    pub fn covers_page(&self) -> bool {
        self.phase == Phase::Open && self.frozen.is_none()
    }

    /// The card's own picture, name and number are hidden (copies or the page show them).
    pub fn covers_card(&self) -> bool {
        matches!(self.phase, Phase::Opening | Phase::Open | Phase::Closing)
    }

    /// The Mochy page zooming / fading out: 0 untouched … 1 gone.
    pub fn page_out(&self, now: f64) -> f32 {
        match self.frozen {
            Some(f) => f,
            None => self.page_out.value(now),
        }
    }

    pub fn open(&mut self, _m: &Clock, from: Parts, pivot: Pos2) {
        if self.phase != Phase::Closed {
            return;
        }
        self.from = from;
        self.pivot = pivot;
        self.target = None;
        self.phase = Phase::Preparing;
    }

    pub fn close(&mut self, m: &Clock) {
        match self.phase {
            Phase::Closed | Phase::Closing => {}
            Phase::Preparing => self.phase = Phase::Closed,
            Phase::Opening | Phase::Open => {
                self.frozen = None;
                self.phase = Phase::Closing;
                self.content.go(m, 0.0, Curve::Close, 0.24, 0.0);
                self.number.go(m, 0.0, Curve::Close, 0.56, 0.04);
                self.name.go(m, 0.0, Curve::Close, 0.56, 0.07);
                self.photo.go(m, 0.0, Curve::Close, 0.56, 0.09);
                self.page_out.go(m, 0.0, Curve::Close, 0.56, 0.11);
                self.backdrop.go(m, 0.0, Curve::FastOutSlowIn, 0.48, 0.17);
                self.done_at = m.now + if m.animate { 0.67 / m.speed as f64 } else { 0.0 };
            }
        }
    }

    fn start_flight(&mut self, m: &Clock) {
        self.phase = Phase::Opening;
        self.page_out.go(m, 1.0, Curve::Open, 0.8, 0.0);
        self.backdrop.go(m, 1.0, Curve::FastOutSlowIn, 0.46, 0.0);
        self.photo.go(m, 1.0, Curve::Open, 0.8, 0.0);
        self.name.go(m, 1.0, Curve::Open, 0.8, 0.04);
        self.number.go(m, 1.0, Curve::Open, 0.8, 0.11);
        self.content.go(m, 1.0, Curve::Linear, 0.9, 0.32);
        self.done_at = m.now + if m.animate { 0.92 / m.speed as f64 } else { 0.0 };
    }

    /// How far row `row` (and card `order` in it) has risen in, 0..1.
    fn reveal(&self, now: f64, row: usize, order: usize) -> f32 {
        let c = match self.frozen {
            Some(f) => ((f - 0.4) / 0.6).clamp(0.0, 1.0),
            None => self.content.value(now),
        };
        let begin = row as f32 * 0.08 + order.min(3) as f32 * 0.03;
        kit::emphasized(((c - begin) / 0.5).clamp(0.0, 1.0))
    }

    fn value(&self, a: &Anim, now: f64) -> f32 {
        self.frozen.unwrap_or_else(|| a.value(now))
    }

    #[cfg(debug_assertions)]
    pub fn debug_open(&mut self, freeze: Option<f32>) {
        self.debug = Some(freeze);
    }

    /// Debug screenshots: open once the card has been drawn.
    pub fn debug_kick(&mut self, m: &Clock, from: Parts, pivot: Pos2) {
        if let Some(freeze) = self.debug
            && from.photo.width() > 0.0
            && self.phase == Phase::Closed
        {
            self.debug = None;
            self.open(m, from, pivot);
            self.frozen = freeze;
        }
    }
}

/// Bends a straight line into a soft curve: one axis gets most of the way first.
fn lead(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powf(1.35)
}

pub(super) fn show(p: &mut ProfileUi, ui: &mut Ui, cx: &mut Ctx, args: &PageArgs, m: &Clock, area: Rect) {
    let ctx = ui.ctx().clone();
    // ---- phases ----
    match p.morph.phase {
        Phase::Preparing if p.morph.target.is_some() => {
            if p.morph.frozen.is_some() {
                p.morph.phase = Phase::Opening;
            } else {
                p.morph.start_flight(m);
            }
        }
        Phase::Opening if p.morph.frozen.is_none() && m.now >= p.morph.done_at => p.morph.phase = Phase::Open,
        Phase::Closing if m.now >= p.morph.done_at => {
            p.morph.phase = Phase::Closed;
            return;
        }
        _ => {}
    }
    let morph = &p.morph;
    let now = m.now;
    let backdrop = morph.value(&morph.backdrop, now).clamp(0.0, 1.0);
    let preparing = morph.phase == Phase::Preparing;
    let landed = morph.phase == Phase::Open && morph.frozen.is_none();

    // ---- the backdrop, and every pointer kept off the Mochy page under it ----
    let full = area.expand2(vec2(28.0, 0.0));
    ui.painter().rect_filled(full, 0.0, Color32::BLACK.gamma_multiply(backdrop));
    kit::paint_dots(ui.painter(), full, kit::PROFILE_DOTS, backdrop * backdrop);
    let _ = ui.interact(full, Id::unique("profile_page_block"), Sense::click_and_drag());

    // ---- what the page shows ----
    let me = p.active();
    let name = card::card_name(&p.display_name());
    let photo = p.photo_tex(cx, &me);
    let tag = format!("PROFILE USR#{}", me.card);
    let stats = p.stats.clone();
    let mut edit = false;
    let mut target = None;
    let content_alpha = if preparing { 0.0 } else { 1.0 };

    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area).id_salt("profile_page_ui"));
    child.multiply_opacity(content_alpha);
    egui::ScrollArea::vertical().id_salt("profile_page").auto_shrink([false, false]).show(&mut child, |ui| {
        let width = ui.available_width();
        let left = ui.max_rect().left() + INSET;
        let max_w = width - 2.0 * INSET;
        ui.add_space(36.0);
        // picture
        let (row, _) = ui.allocate_exact_size(vec2(width, PHOTO), Sense::hover());
        let photo_rect = Rect::from_min_size(pos2(left, row.top()), Vec2::splat(PHOTO));
        let presp = ui.interact(photo_rect, Id::unique("profile_page_photo"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tr("Edit profile"));
        if landed {
            kit::photo(ui.painter(), photo_rect, photo.as_ref(), kit::PHOTO_GREY, None, 1.0);
        }
        edit |= presp.clicked();
        ui.add_space(12.0);
        // the big name with the card number on its baseline (or under it)
        let painter = ui.painter().clone();
        let base_font = crate::ui::theme::heading(&ctx, NAME_SIZE);
        let measured = kit::spaced(&painter, &name, base_font, Color32::WHITE, NAME_SPACING);
        let size = if measured.size().x <= max_w { NAME_SIZE } else { (NAME_SIZE * max_w / measured.size().x * 0.98).max(MIN_NAME_SIZE) };
        let name_font = crate::ui::theme::heading(&ctx, size);
        let ng = kit::spaced(&painter, &name, name_font, Color32::WHITE, NAME_SPACING);
        let ng = if ng.size().x > max_w { kit::trunc(&painter, &name, crate::ui::theme::heading(&ctx, size), Color32::WHITE, max_w) } else { ng };
        let tg = painter.layout_no_wrap(tag.clone(), kit::mono(TAG_SIZE), TAG_GREY);
        let beside = ng.size().x + 10.0 + tg.size().x <= max_w;
        let h = if beside { ng.size().y } else { ng.size().y + tg.size().y };
        let (line, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
        let name_base = line.top() + kit::first_baseline(&ng);
        let (tag_left, tag_base) = if beside { (left + ng.size().x + 10.0, name_base) } else { (left, line.top() + ng.size().y + kit::first_baseline(&tg)) };
        if landed {
            painter.galley_with_override_text_color(pos2(left, line.top()), ng.clone(), Color32::WHITE);
            painter.galley_with_override_text_color(kit::baseline_pos(&tg, tag_left, tag_base), tg.clone(), TAG_GREY);
        }
        let nt = (pos2(left, name_base), size);
        let tt = (pos2(tag_left, tag_base), TAG_SIZE);
        target = Some(Targets { photo: photo_rect, name: nt, number: tt });
        ui.add_space(18.0);
        // Edit profile
        reveal(ui, &p.morph, now, 0, 0, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(INSET);
                let font = crate::ui::theme::semibold(&ctx, 12.5);
                let g = ui.painter().layout_no_wrap(tr("Edit profile").to_owned(), font, Color32::WHITE);
                let (r, resp) = ui.allocate_exact_size(g.size() + vec2(30.0, 16.0), Sense::click());
                let hover = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.12);
                let k = 1.0 - 0.05 * kit::press(ui, &resp);
                let rr = Rect::from_center_size(r.center(), r.size() * k);
                ui.painter().rect_filled(rr, CornerRadius::same(255), widgets::lerp_color(Color32::from_rgb(0x2E, 0x2E, 0x2E), Color32::from_rgb(0x3C, 0x3C, 0x3C), hover));
                ui.painter().galley_with_override_text_color(rr.center() - g.size() / 2.0, g, Color32::WHITE);
                edit |= resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
            });
        });
        ui.add_space(40.0);
        reveal(ui, &p.morph, now, 1, 0, |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(width, 1.0), Sense::hover());
            ui.painter().rect_filled(Rect::from_min_max(pos2(r.left() + 30.0, r.top()), pos2(r.right() - 30.0, r.bottom())), 0.0, Color32::from_rgb(0x26, 0x26, 0x26));
        });
        ui.add_space(24.0);
        // total listens: the next card peeks in from the right so it's clear the row scrolls
        let card_w = (width - INSET - 66.0).clamp(240.0, 380.0);
        egui::ScrollArea::horizontal().id_salt("profile_listens").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(INSET);
                ui.spacing_mut().item_spacing.x = 14.0;
                let totals = stats.as_ref().map(|s| s.totals.clone()).unwrap_or_default();
                let labels = ["ALL TIME", "THIS MONTH", "THIS WEEK"];
                for i in 0..3 {
                    let t = &totals[i];
                    reveal(ui, &p.morph, now, 2, i, |ui| {
                        if listens_card(ui, Id::unique(("profile_listens", i)), card_w, labels[i], t.songs, t.ms) {
                            cx.act(Action::Navigate(Route::Stats));
                        }
                    });
                }
                ui.add_space(INSET);
            });
        });
        ui.add_space(30.0);
        // what you've been playing
        let recent: Arc<Vec<Song>> = Arc::new(args.history.iter().take(20).cloned().collect());
        section(ui, &p.morph, now, 3, tr("Listening to"), recent.is_empty().then(|| tr("Songs you play will show up here.")), |ui, k| {
            for i in 0..recent.len() {
                reveal(ui, &p.morph, now, k, i, |ui| recent_card(ui, cx, &recent, i));
            }
        });
        ui.add_space(24.0);
        // your playlists, Liked first
        section(ui, &p.morph, now, 4, tr("Your playlists"), None, |ui, k| {
            reveal(ui, &p.morph, now, k, 0, |ui| {
                let resp = widgets::card(ui, cx, None, tr("Liked songs"), &songs_count(args.liked_count), false);
                let art = Rect::from_min_size(resp.rect.min, Vec2::splat(widgets::CARD_W));
                widgets::icons::paint(ui.painter(), Rect::from_center_size(art.center(), Vec2::splat(56.0)), widgets::icons::Icon::HeartFilled, Color32::from_white_alpha(200));
                if resp.clicked() {
                    cx.act(Action::Navigate(Route::Library(LibTab::Liked)));
                }
            });
            for (i, pl) in args.playlists.iter().enumerate() {
                reveal(ui, &p.morph, now, k, i + 1, |ui| widgets::playlist_card(ui, cx, pl));
            }
        });
        ui.add_space(24.0);
        // the artists you play most
        let artists = stats.as_ref().map(|s| s.top_artists.clone()).unwrap_or_default();
        section(ui, &p.morph, now, 5, tr("Top artists"), artists.is_empty().then(|| tr("The artists you play the most will show up here.")), |ui, k| {
            for (i, a) in artists.iter().enumerate() {
                reveal(ui, &p.morph, now, k, i, |ui| widgets::artist_card(ui, cx, a));
            }
        });
        ui.add_space(140.0);
    });
    if let Some(t) = target {
        p.morph.target = Some(t);
    }
    if edit && landed {
        let id = me.id.clone();
        super::sheets::open_edit(p, &id);
    }

    // ---- the flying copies ----
    let morph = &p.morph;
    if matches!(morph.phase, Phase::Opening | Phase::Closing)
        && let Some(to) = morph.target
    {
        let s = 1.0 + PAGE_ZOOM * morph.page_out(now);
        let pivot = morph.pivot;
        let zoom = |q: Pos2| pivot + (q - pivot) * s;
        let painter = ui.painter();
        // the picture: rising first, then settling to the left
        let tp = morph.value(&morph.photo, now);
        let fp = Rect::from_min_max(zoom(morph.from.photo.min), zoom(morph.from.photo.max));
        let w = kit::lerp(fp.width(), to.photo.width(), tp);
        let min = pos2(kit::lerp(fp.left(), to.photo.left(), tp), kit::lerp(fp.top(), to.photo.top(), lead(tp)));
        kit::photo(painter, Rect::from_min_size(min, Vec2::splat(w)), photo.as_ref(), kit::PHOTO_GREY, None, 1.0);
        // the name, pinned by its baseline's left end, growing on the way
        let tn = morph.value(&morph.name, now);
        let (fa, fs) = (zoom(morph.from.name.0), morph.from.name.1 * s);
        let size = kit::lerp(fs, to.name.1, tn);
        let g = kit::spaced(painter, &name, crate::ui::theme::heading(&ctx, size.max(4.0)), Color32::WHITE, NAME_SPACING * tn);
        let at = pos2(kit::lerp(fa.x, to.name.0.x, lead(tn)), kit::lerp(fa.y, to.name.0.y, tn));
        painter.galley_with_override_text_color(kit::baseline_pos(&g, at.x, at.y), g, Color32::WHITE);
        // the number
        let tt = morph.value(&morph.number, now);
        let (fa, fs) = (zoom(morph.from.number.0), morph.from.number.1 * s);
        let size = kit::lerp(fs, to.number.1, tt);
        let g = painter.layout_no_wrap(tag, kit::mono(size.max(4.0)), TAG_GREY);
        let at = pos2(kit::lerp(fa.x, to.number.0.x, tt), kit::lerp(fa.y, to.number.0.y, tt));
        painter.galley_with_override_text_color(kit::baseline_pos(&g, at.x, at.y), g, TAG_GREY);
    }
    let moving = matches!(p.morph.phase, Phase::Preparing | Phase::Opening | Phase::Closing) || p.morph.content.running(now);
    kit::keep_moving(&ctx, moving);
    let _ = ProfileEvent::Toast(String::new());
}

/// Draws `body` faded and lifted by how far its row has risen in.
fn reveal(ui: &mut Ui, morph: &Morph, now: f64, row: usize, order: usize, body: impl FnOnce(&mut Ui)) {
    let shown = morph.reveal(now, row, order);
    let start = kit::mark(ui);
    ui.scope(|ui| {
        ui.multiply_opacity(shown);
        body(ui);
    });
    if shown < 1.0 {
        kit::transform_since(ui, start, Pos2::ZERO, 1.0, vec2(0.0, (1.0 - shown) * 44.0));
    }
}

/// A titled row of covers, the same cards and spacing as Home.
fn section(ui: &mut Ui, morph: &Morph, now: f64, row: usize, title: &str, empty: Option<&str>, cards: impl FnOnce(&mut Ui, usize)) {
    reveal(ui, morph, now, row, 0, |ui| {
        ui.horizontal(|ui| {
            ui.add_space(INSET);
            ui.label(egui::RichText::new(title).font(crate::ui::theme::subheading(ui.ctx(), 20.0)).strong().color(widgets::TEXT));
        });
    });
    ui.add_space(8.0);
    if let Some(e) = empty {
        reveal(ui, morph, now, row, 1, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(INSET);
                ui.label(egui::RichText::new(e).font(crate::ui::theme::semibold(ui.ctx(), 13.0)).color(Color32::from_white_alpha(115)));
            });
        });
        return;
    }
    egui::ScrollArea::horizontal().id_salt(("profile_row", row)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.add_space(INSET);
            ui.spacing_mut().item_spacing.x = 16.0;
            cards(ui, row);
            ui.add_space(INSET);
        });
    });
}

/// A recently played song: click plays it with its radio, or pauses /
/// resumes it when it's the one playing; right click → the song menu.
fn recent_card(ui: &mut Ui, cx: &mut Ctx, list: &Arc<Vec<Song>>, i: usize) {
    let s = &list[i];
    let src = crate::images::song_src(s);
    let active = cx.current_id == Some(s.id.as_str());
    let resp = widgets::card(ui, cx, src.as_ref(), &s.title, &widgets::artists_line(s), false);
    if active {
        let art = Rect::from_min_size(resp.rect.min, Vec2::splat(widgets::CARD_W));
        let c = art.right_bottom() - vec2(22.0, 22.0);
        ui.painter().circle_filled(c, 15.0, Color32::from_black_alpha(170));
        widgets::icons::paint(ui.painter(), Rect::from_center_size(c, Vec2::splat(14.0)), if cx.playing { widgets::icons::Icon::Pause } else { widgets::icons::Icon::Play }, Color32::WHITE);
    }
    if resp.clicked() {
        cx.act(if active { Action::Toggle } else { Action::PlaySong(s.clone()) });
    }
    resp.context_menu(|ui| widgets::song_menu(ui, cx, s, None));
}

/// One "Total listens" card; true when clicked.
fn listens_card(ui: &mut Ui, id: Id, w: f32, label: &'static str, songs: u32, ms: i64) -> bool {
    let ctx = ui.ctx().clone();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 112.0), Sense::click());
    let hover = ctx.animate_bool_with_time(id.with("hover"), resp.hovered(), 0.12);
    let k = kit::press(ui, &resp);
    let r = rect.shrink(k * 2.0);
    ui.painter().rect_filled(r, CornerRadius::same(18), widgets::lerp_color(Color32::from_rgb(0x11, 0x11, 0x11), Color32::from_rgb(0x1B, 0x1B, 0x1B), hover));
    let painter = ui.painter();
    let head = kit::spaced(painter, tr("Total listens"), crate::ui::theme::bold(&ctx, 17.0), Color32::WHITE, -0.04);
    let top = r.top() + 18.0;
    let left = r.left() + 22.0;
    let base = top + kit::first_baseline(&head);
    painter.galley_with_override_text_color(pos2(left, top), head.clone(), Color32::WHITE);
    let lg = painter.layout_no_wrap(tr(label).to_owned(), kit::mono(9.5), Color32::from_rgb(0x8A, 0x8A, 0x8A));
    painter.galley_with_override_text_color(kit::baseline_pos(&lg, left + head.size().x + 6.0, base), lg, Color32::from_rgb(0x8A, 0x8A, 0x8A));
    let grey = Color32::from_rgb(0x70, 0x70, 0x70);
    let half = (r.right() - 16.0 - left) / 2.0;
    let fig_top = top + head.size().y + 4.0;
    let (tv, tu) = super::time_figure(ms);
    let song_unit = if songs == 1 { tr("Song") } else { tr("Songs") };
    for (j, (value, unit)) in [(songs.to_string(), song_unit), (tv, tr(tu))].into_iter().enumerate() {
        let kk = match value.len() {
            0..=2 => 1.0,
            3 => 0.9,
            4 => 0.8,
            _ => 0.7,
        };
        let x = left + j as f32 * half;
        let s = kit::odometer(ui, id.with(j), pos2(x, fig_top), &value, crate::ui::theme::bold(&ctx, 46.0 * kk), grey, -0.045);
        let ug = ui.painter().layout_no_wrap(unit.to_owned(), crate::ui::theme::bold(&ctx, 19.0 * kk), grey);
        ui.painter().galley_with_override_text_color(pos2(x + s.x + 4.0, fig_top + s.y - ug.size().y - 7.0 * kk), ug, grey);
    }
    let _ = (Align2::LEFT_TOP, ImageSrc::Url(String::new()));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}
