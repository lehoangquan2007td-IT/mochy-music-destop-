//! Settings controls in the Android app's style (`SettingsGroup.kt`,
//! `MochySettingsScreen.kt`): an animated switch row, sub-options that
//! unfold instead of popping in, and the big category bubbles of the
//! settings list.

use egui::{Color32, Id, Rect, Response, Sense, Ui, UiBuilder, WidgetText, emath::easing, vec2};

use crate::widgets::icons::{self, Icon};
use crate::widgets::{TEXT, TEXT_DIM, lerp_color};

/// Bubble colours of the Android settings list.
pub const BUBBLE: Color32 = Color32::from_rgb(0x1C, 0x1C, 0x1E);
pub const BUBBLE_HOVER: Color32 = Color32::from_rgb(0x26, 0x26, 0x29);
pub const BUBBLE_SELECTED: Color32 = Color32::from_rgb(0x3A, 0x3A, 0x3E);
pub const ICON_BG: Color32 = Color32::from_rgb(0x33, 0x33, 0x38);

/// Seconds the small state animations take (switch knob, hover, unfold).
const QUICK: f32 = 0.18;

/// A switch row: label on the left, an animated switch on the right; the
/// whole row toggles. Drop-in for `ui.checkbox(&mut v, text)`.
pub fn switch(ui: &mut Ui, on: &mut bool, text: impl Into<WidgetText>) -> Response {
    let text: WidgetText = text.into();
    let width = ui.available_width();
    let track = vec2(40.0, 24.0);
    let gap = 14.0;
    let galley = text.into_galley(ui, Some(egui::TextWrapMode::Wrap), (width - track.x - gap).max(40.0), egui::TextStyle::Body);
    let h = galley.size().y.max(track.y);
    let (rect, mut resp) = ui.allocate_exact_size(vec2(width, h), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *on, galley.text()));
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let t = ui.ctx().animate_bool_with_time_and_easing(resp.id, *on, QUICK, easing::cubic_out);
        let hover = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered() && enabled, QUICK);
        let text_color = if enabled { TEXT } else { TEXT_DIM.gamma_multiply(0.6) };
        ui.painter().galley(egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0), galley, text_color);

        let tr = Rect::from_center_size(egui::pos2(rect.right() - track.x / 2.0, rect.center().y), track);
        paint_switch(ui, &resp, tr, t, hover, enabled);
    }
    resp
}

/// The switch alone (no label) in `rect` (40 × 24 looks right); click
/// toggles `on`. For switches inside cards (Settings → Customisation).
pub fn switch_at(ui: &mut Ui, id: Id, rect: Rect, on: &mut bool) -> Response {
    let mut resp = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let t = ui.ctx().animate_bool_with_time_and_easing(resp.id, *on, QUICK, easing::cubic_out);
        let hover = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered() && enabled, QUICK);
        paint_switch(ui, &resp, rect, t, hover, enabled);
    }
    resp
}

/// Track + knob of a switch `t` of the way on.
fn paint_switch(ui: &Ui, resp: &Response, tr: Rect, t: f32, hover: f32, enabled: bool) {
    let track = tr.size();
    let accent = ui.visuals().selection.bg_fill;
    let off = lerp_color(Color32::from_rgb(0x3A, 0x3A, 0x3E), Color32::from_rgb(0x48, 0x48, 0x4D), hover);
    let look = crate::ui::looks::current();
    if let (Some(a2), true) = (look.accent2, enabled) {
        // Cyber Indigo / Sakura Mist: the "on" track is a two-colour gradient
        ui.painter().rect_filled(tr, track.y / 2.0, off);
        if t > 0.0 {
            crate::ui::looks::gradient_pill(ui, tr, accent.gamma_multiply(t), a2.gamma_multiply(t));
        }
    } else {
        let mut fill = lerp_color(off, accent, t);
        if !enabled {
            fill = fill.gamma_multiply(0.45);
        }
        ui.painter().rect_filled(tr, track.y / 2.0, fill);
    }
    // The knob stretches a little while it is pressed, like iOS.
    let press = ui.ctx().animate_bool_with_time(resp.id.with("press"), resp.is_pointer_button_down_on(), 0.12);
    let r = track.y / 2.0 - 3.0;
    let stretch = press * 5.0;
    let x0 = tr.left() + 3.0 + r;
    let x1 = tr.right() - 3.0 - r;
    let cx = x0 + (x1 - x0) * t;
    let knob = Rect::from_min_max(
        egui::pos2(cx - r - stretch * t, tr.center().y - r),
        egui::pos2(cx + r + stretch * (1.0 - t), tr.center().y + r),
    );
    let knob_color = if enabled { Color32::WHITE } else { Color32::from_gray(150) };
    ui.painter().rect_filled(knob.translate(vec2(0.0, 1.0)), r, Color32::from_black_alpha(40));
    ui.painter().rect_filled(knob, r, knob_color);
}

/// Sub-options that unfold / fold over ~0.2 s instead of popping in
/// (Compose `expandVertically + fadeIn`). Returns the body's value while it
/// is at least partly shown.
pub fn reveal<R>(ui: &mut Ui, id_salt: impl std::hash::Hash + std::fmt::Debug, open: bool, body: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let id = ui.scope_id().with(("reveal", id_salt));
    let animate = crate::ui::motion::enabled();
    let t = if animate { ui.ctx().animate_bool_with_time_and_easing(id, open, 0.22, easing::cubic_out) } else if open { 1.0 } else { 0.0 };
    if t <= 0.0 {
        return None;
    }
    let h_id = id.with("h");
    let known: Option<f32> = ui.ctx().data(|d| d.get_temp(h_id));
    if t >= 1.0 || known.is_none() {
        let r = ui.scope(body);
        ui.ctx().data_mut(|d| d.insert_temp(h_id, r.response.rect.height()));
        if t < 1.0 {
            ui.ctx().request_repaint();
        }
        return Some(r.inner);
    }
    let full = known.unwrap_or(0.0);
    let avail = ui.available_rect_before_wrap();
    let mut child = ui.new_child(UiBuilder::new().max_rect(avail).layout(*ui.layout()).id_salt(id.with("child")));
    let shown = Rect::from_min_size(avail.min, vec2(avail.width(), full * t));
    child.set_clip_rect(child.clip_rect().intersect(shown));
    child.multiply_opacity(t);
    let r = body(&mut child);
    let used = child.min_rect();
    ui.ctx().data_mut(|d| d.insert_temp(h_id, used.height()));
    ui.advance_cursor_after_rect(Rect::from_min_size(used.min, vec2(used.width(), used.height() * t)));
    Some(r)
}

/// One category of the settings list: a 64 px rounded bubble with a round
/// icon badge and the title (`CategoryBubble` in `MochySettingsScreen.kt`).
pub fn category_bubble(ui: &mut Ui, id: Id, icon: Icon, title: &str, selected: bool, chevron: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let ctx = ui.ctx();
        let hover = ctx.animate_bool_with_time(id.with("hover"), resp.hovered(), QUICK);
        let sel = ctx.animate_bool_with_time(id.with("sel"), selected, 0.22);
        let press = ctx.animate_bool_with_time(id.with("press"), resp.is_pointer_button_down_on(), 0.1);
        let base = crate::ui::looks::card_fill(BUBBLE);
        let fill = lerp_color(lerp_color(base, lerp_color(base, Color32::WHITE, 0.06), hover), BUBBLE_SELECTED, sel);
        // Pressed: the bubble sinks in by a hair.
        let r = rect.shrink(press * 2.0);
        ui.painter().rect_filled(r, 22.0, fill);
        let look = crate::ui::looks::current();
        if look.glass {
            ui.painter().rect_stroke(r, 22.0, egui::Stroke::new(1.0, Color32::from_white_alpha(36)), egui::StrokeKind::Inside);
            crate::ui::looks::rim(ui, r, 22.0);
        } else if let Some(b) = look.card_border {
            ui.painter().rect_stroke(r, 22.0, egui::Stroke::new(1.0, b), egui::StrokeKind::Inside);
        }
        let badge = egui::pos2(r.left() + 16.0 + 20.0, r.center().y);
        ui.painter().circle_filled(badge, 20.0, ICON_BG);
        icons::paint(ui.painter(), Rect::from_center_size(badge, vec2(20.0, 20.0)), icon, Color32::WHITE);
        let font = crate::ui::theme::subheading(ctx, 17.0);
        let g = ui.painter().layout_no_wrap(title.to_owned(), font, TEXT);
        ui.painter().galley(egui::pos2(badge.x + 20.0 + 12.0, r.center().y - g.size().y / 2.0), g, TEXT);
        if chevron {
            let c = Rect::from_center_size(egui::pos2(r.right() - 26.0 + hover * 3.0, r.center().y), vec2(16.0, 16.0));
            icons::paint(ui.painter(), c, Icon::Forward, Color32::from_white_alpha(128));
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}
