//! Frameless main window: no OS title bar (that black / white strip), the
//! minimise / maximise / close buttons drawn inside the app's top-right corner,
//! a drag strip along the top of each panel, and resize handles on the edges.
//!
//! The window is created with `with_decorations(false)`; on Windows winit keeps
//! the caption / sizing styles (Aero snap, the drop shadow, Win11 rounded
//! corners) but the whole window is client area, so moving and resizing are
//! started from here with `StartDrag` / `BeginResize`.

use egui::{Color32, Context, CursorIcon, Id, Pos2, Rect, ResizeDirection, Sense, Stroke, Ui, ViewportCommand, pos2, vec2};

/// One caption button.
const BTN: egui::Vec2 = vec2(44.0, 36.0);
/// Gap from the window's top / right edge to the buttons.
const INSET_TOP: f32 = 10.0;
const INSET_RIGHT: f32 = 8.0;
/// Height of the draggable strip at the top of each panel.
pub const DRAG_H: f32 = 56.0;
/// Width of the invisible resize band along the window edges.
const EDGE: f32 = 5.0;
const CORNER: f32 = 14.0;

/// Horizontal room the caption buttons take at the top-right (what content in
/// that corner should leave free).
pub fn reserved_width() -> f32 {
    BTN.x * 3.0 + INSET_RIGHT + 6.0
}

fn maximized(ctx: &Context) -> bool {
    ctx.input(|i| i.viewport().maximized.unwrap_or(false))
}

fn fullscreen(ctx: &Context) -> bool {
    ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
}

/// A strip that moves the window when dragged and maximises / restores it on a
/// double click. Call it *before* drawing the widgets on top of `rect`, so
/// buttons there still win the hit test (only the empty space drags).
pub fn drag_area(ui: &Ui, rect: Rect, salt: &str) {
    let resp = ui.interact(rect, Id::unique(("window_drag", salt)), Sense::click_and_drag());
    if resp.double_clicked() {
        let max = maximized(ui.ctx());
        ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!max));
    } else if resp.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

/// The minimise / maximise / close buttons, top-right, above everything.
pub fn caption_buttons(ctx: &Context) {
    let screen = ctx.content_rect();
    let top_right = pos2(screen.right() - INSET_RIGHT, screen.top() + INSET_TOP);
    let origin = top_right - vec2(BTN.x * 3.0, 0.0);
    egui::Area::new(Id::unique("window_caption_buttons"))
        .order(egui::Order::Foreground)
        .fixed_pos(origin)
        .interactable(true)
        .show(ctx, |ui| {
            ui.set_min_size(vec2(BTN.x * 3.0, BTN.y));
            let max = maximized(ctx);
            let r0 = Rect::from_min_size(origin, BTN);
            if button(ui, r0, "min", false, |p, c, s| {
                p.hline((c.x - 5.0)..=(c.x + 5.0), c.y, s);
            })
            .on_hover_text(crate::ui::i18n::tr("Minimise"))
            .clicked()
            {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            }
            let r1 = r0.translate(vec2(BTN.x, 0.0));
            let tip = if max { crate::ui::i18n::tr("Restore") } else { crate::ui::i18n::tr("Maximise") };
            if button(ui, r1, "max", false, |p, c, s| {
                if max {
                    // restore: two overlapping squares
                    let back = Rect::from_center_size(c + vec2(1.5, -1.5), vec2(8.0, 8.0));
                    let front = Rect::from_center_size(c + vec2(-1.0, 1.0), vec2(8.0, 8.0));
                    p.line_segment([pos2(back.left(), front.top()), back.left_top()], s);
                    p.line_segment([back.left_top(), back.right_top()], s);
                    p.line_segment([back.right_top(), back.right_bottom()], s);
                    p.line_segment([back.right_bottom(), pos2(front.right(), back.bottom())], s);
                    p.rect_stroke(front, 1.5, s, egui::StrokeKind::Middle);
                } else {
                    p.rect_stroke(Rect::from_center_size(c, vec2(10.0, 10.0)), 1.5, s, egui::StrokeKind::Middle);
                }
            })
            .on_hover_text(tip)
            .clicked()
            {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
            }
            let r2 = r1.translate(vec2(BTN.x, 0.0));
            if button(ui, r2, "close", true, |p, c, s| {
                p.line_segment([c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)], s);
                p.line_segment([c + vec2(-5.0, 5.0), c + vec2(5.0, -5.0)], s);
            })
            .on_hover_text(crate::ui::i18n::tr("Close"))
            .clicked()
            {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        });
}

fn button(ui: &mut Ui, rect: Rect, salt: &str, close: bool, glyph: impl FnOnce(&egui::Painter, Pos2, Stroke)) -> egui::Response {
    let resp = ui.interact(rect, Id::unique(("window_caption", salt)), Sense::click());
    let hot = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
    let pressed = resp.is_pointer_button_down_on();
    let p = ui.painter_at(rect);
    let hit = rect.shrink2(vec2(3.0, 2.0));
    if hot > 0.0 {
        let fill = if close {
            Color32::from_rgb(0xE8, 0x11, 0x23).gamma_multiply(if pressed { 0.75 } else { hot })
        } else {
            Color32::from_white_alpha(if pressed { 34 } else { 22 }).gamma_multiply(hot)
        };
        p.rect_filled(hit, 8.0, fill);
    }
    let idle = Color32::from_gray(205);
    let color = if close { crate::widgets::lerp_color(idle, Color32::WHITE, hot) } else { crate::widgets::lerp_color(idle, Color32::WHITE, hot * 0.8) };
    glyph(&p, rect.center(), Stroke::new(1.1, color));
    resp
}

/// Resize handles along the window edges (invisible; they only change the
/// cursor and start an OS resize). Call once per frame, after the UI.
pub fn resize_edges(ctx: &Context) {
    if maximized(ctx) || fullscreen(ctx) {
        return;
    }
    let screen = ctx.content_rect();
    let Some(p) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    if !screen.contains(p) {
        return;
    }
    let left = p.x - screen.left() <= EDGE;
    let right = screen.right() - p.x <= EDGE;
    let top = p.y - screen.top() <= EDGE;
    let bottom = screen.bottom() - p.y <= EDGE;
    // A slightly larger grab area at the corners.
    let near_l = p.x - screen.left() <= CORNER;
    let near_r = screen.right() - p.x <= CORNER;
    let near_t = p.y - screen.top() <= CORNER;
    let near_b = screen.bottom() - p.y <= CORNER;
    let dir = if (top && near_l) || (left && near_t) {
        ResizeDirection::NorthWest
    } else if (top && near_r) || (right && near_t) {
        ResizeDirection::NorthEast
    } else if (bottom && near_l) || (left && near_b) {
        ResizeDirection::SouthWest
    } else if (bottom && near_r) || (right && near_b) {
        ResizeDirection::SouthEast
    } else if top {
        ResizeDirection::North
    } else if bottom {
        ResizeDirection::South
    } else if left {
        ResizeDirection::West
    } else if right {
        ResizeDirection::East
    } else {
        return;
    };
    // Don't fight a drag that's already going on (a slider, a panel splitter).
    if ctx.dragged_id().is_some() {
        return;
    }
    ctx.set_cursor_icon(match dir {
        ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
        ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
        ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
        ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
    });
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
    }
}

/// Windows 11: ask DWM for rounded corners on the frameless window (the
/// default for captioned windows, not always applied to undecorated ones).
#[cfg(windows)]
pub fn round_corners(hwnd: *mut std::ffi::c_void) {
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
    let pref: i32 = DWMWCP_ROUND;
    // SAFETY: valid HWND of our own window; the attribute is a 4-byte enum.
    // Fails harmlessly (E_INVALIDARG) on Windows 10.
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd as _, DWMWA_WINDOW_CORNER_PREFERENCE as u32, (&pref as *const i32).cast(), std::mem::size_of::<i32>() as u32);
    }
}

#[cfg(not(windows))]
pub fn round_corners(_hwnd: *mut std::ffi::c_void) {}
