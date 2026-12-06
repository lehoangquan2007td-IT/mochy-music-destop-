//! The search page's look (`SearchDesign.kt`): colours, the rounded field,
//! section headers with hairline rules, plain / pill rows, result rows,
//! the top-result card, the sliding filter chips, mood tiles with layered
//! covers, and the three pulsing loading dots.

use egui::epaint::RectShape;
use egui::{Color32, CornerRadius, FontId, Id, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use mochy_core::models::ShelfItem;

use super::logic::{Entry, item_thumb, item_title};
use crate::actions::Ctx;
use crate::images::ImageSrc;
use crate::ui::i18n::{self, tr};
use crate::widgets::icons::{self, Icon};
use crate::widgets::{fmt_time, galley_trunc, lerp_color};

// ---- colours (Android `SearchColors`) ----
pub const FIELD: Color32 = Color32::from_rgb(0x14, 0x14, 0x16);
pub const FIELD_FOCUSED: Color32 = Color32::from_rgb(0x1E, 0x1E, 0x21);
pub const TILE: Color32 = Color32::from_rgb(0x12, 0x12, 0x14);
pub const TILE_HIGH: Color32 = Color32::from_rgb(0x1C, 0x1C, 0x1F);
pub const DIVIDER: Color32 = Color32::from_rgb(0x23, 0x23, 0x26);
pub const PRIMARY: Color32 = Color32::WHITE;
pub const SECONDARY: Color32 = Color32::from_rgb(0x9A, 0x9A, 0xA0);
pub const PLACEHOLDER: Color32 = Color32::from_rgb(0x77, 0x77, 0x7D);
/// Title of the row that is playing.
pub const ACTIVE_TITLE: Color32 = Color32::from_rgb(0x7F, 0xD1, 0xFF);

/// Side padding of rows / headers inside the page.
pub const PAD: f32 = 8.0;
pub const FIELD_H: f32 = 48.0;
/// Title block that collapses into the field.
pub const TITLE_BLOCK: f32 = 62.0;
/// Seconds of the small state animations (hover, press, fades).
pub const QUICK: f32 = 0.18;

/// " • " between the parts of a subtitle, as in the Android rows.
pub const DOT: &str = "  •  ";

fn animate(ui: &Ui, id: Id, on: bool, secs: f32) -> f32 {
    if crate::ui::motion::enabled() { ui.ctx().animate_bool_with_time(id, on, secs) } else if on { 1.0 } else { 0.0 }
}

// ---------------------------------------------------------------------------
// Headers, rules, loading
// ---------------------------------------------------------------------------

/// Hairline across the page.
pub fn rule(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(Rect::from_min_max(pos2(r.left() + PAD, r.top()), pos2(r.right() - PAD, r.bottom())), 0.0, DIVIDER);
}

/// A section title (22 px, or 18 px when `large` is off) with optional rules
/// above / below (`SearchSectionHeader`).
pub fn section_header(ui: &mut Ui, title: &str, large: bool, rule_above: bool, rule_below: bool) {
    if rule_above {
        rule(ui);
        ui.add_space(18.0);
    }
    header_text(ui, title, large);
    ui.add_space(if rule_below { 12.0 } else { 14.0 });
    if rule_below {
        rule(ui);
        ui.add_space(14.0);
    }
}

pub fn header_text(ui: &mut Ui, title: &str, large: bool) -> Rect {
    let font = crate::ui::theme::subheading(ui.ctx(), if large { 22.0 } else { 18.0 });
    let g = galley_trunc(ui, title, font, PRIMARY, ui.available_width() - 2.0 * PAD);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y), Sense::hover());
    ui.painter().galley(pos2(r.left() + PAD, r.top()), g, PRIMARY);
    r
}

/// Three dots breathing in turn (`SearchLoadingDots`), centred in a band
/// `height` tall.
pub fn loading_dots(ui: &mut Ui, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let t = ui.input(|i| i.time) as f32;
    for i in 0..3 {
        // 900 ms each way, the next dot 150 ms behind (RepeatMode.Reverse).
        let x = ((t - i as f32 * 0.15) / 0.9).rem_euclid(2.0);
        let x = if x > 1.0 { 2.0 - x } else { x };
        let phase = crate::ui::motion::fast_out_slow_in(x);
        let c = pos2(rect.center().x + (i as f32 - 1.0) * 13.0, rect.center().y);
        ui.painter().circle_filled(c, 3.5 * (0.75 + 0.25 * phase), Color32::WHITE.gamma_multiply(0.3 + 0.7 * phase));
    }
    crate::ui::pace::animate(ui.ctx());
}

/// A quiet line of text centred in a band (`No results`, offline notes).
pub fn note(ui: &mut Ui, text: &str, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let g = galley_trunc(ui, text, FontId::proportional(14.0), SECONDARY, rect.width() - 2.0 * PAD);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, SECONDARY);
}

// ---------------------------------------------------------------------------
// Artwork
// ---------------------------------------------------------------------------

/// Cover in `rect` (round for artists), a note on `TILE_HIGH` until it loads.
pub fn artwork(ui: &Ui, cx: &mut Ctx, rect: Rect, url: Option<&str>, circle: bool, corner: f32) {
    let radius = if circle { rect.width() / 2.0 } else { corner };
    let px = ((rect.width().max(rect.height()) * ui.ctx().pixels_per_point()) as u32).next_multiple_of(64).clamp(64, 544);
    let tex = url.and_then(|u| cx.images.get(&ImageSrc::Url(u.to_owned()), px));
    match tex {
        Some(t) => {
            egui::Image::from_texture(&t)
                .uv(crate::widgets::cover_uv(t.size_vec2(), rect.size()))
                .corner_radius(CornerRadius::same(radius.clamp(0.0, 255.0) as u8))
                .paint_at(ui, rect);
        }
        None => {
            ui.painter().rect_filled(rect, radius, TILE_HIGH);
            let s = rect.width().min(rect.height()) * 0.4;
            icons::paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(s)), Icon::Note, SECONDARY);
        }
    }
}

/// A blurred-looking backdrop: the cover decoded tiny and stretched (the
/// GPU's smoothing does the blur), centre-cropped into `rect`.
pub fn blurred_backdrop(ui: &Ui, cx: &mut Ctx, rect: Rect, url: &str, radius: f32, alpha: f32) -> bool {
    let Some(t) = cx.images.get(&ImageSrc::Url(url.to_owned()), 16) else { return false };
    let uv = crate::widgets::cover_uv(t.size_vec2(), rect.size());
    let uv = uv.shrink2(uv.size() * 0.14); // the edges of a tiny image smear: crop them
    // A few copies a texel apart, averaged (each over the ones before at
    // 1/k), smooth out the creases of stretching a tiny image.
    let texel = vec2(1.0 / t.size_vec2().x.max(1.0), 1.0 / t.size_vec2().y.max(1.0)) * 0.6;
    let offsets = [vec2(0.0, 0.0), vec2(-1.0, -1.0), vec2(1.0, 1.0), vec2(1.0, -1.0), vec2(-1.0, 1.0)];
    for (k, o) in offsets.iter().enumerate() {
        let a = 1.0 / (k as f32 + 1.0);
        let shifted = uv.translate(vec2(o.x * texel.x, o.y * texel.y));
        ui.painter().add(RectShape::filled(rect, radius, Color32::WHITE.gamma_multiply(a)).with_texture(t.id(), shifted));
    }
    // Then down to `alpha` over the page.
    if alpha < 1.0 {
        ui.painter().rect_filled(rect, radius, TILE.gamma_multiply(1.0 - alpha));
    }
    true
}

// ---------------------------------------------------------------------------
// The field
// ---------------------------------------------------------------------------

pub struct FieldOut {
    pub resp: Response,
    pub leading_clicked: bool,
    pub cleared: bool,
    /// Enter pressed with text in it.
    pub submitted: bool,
}

/// The rounded search field (`SearchField`): 48 px pill, darker until it is
/// focused, an optional leading glyph (back) and a clear button.
pub fn field(ui: &mut Ui, rect: Rect, id: Id, text: &mut String, placeholder: &str, focused_look: bool, leading: Option<Icon>) -> FieldOut {
    let focus_t = animate(ui, id.with("look"), focused_look, QUICK);
    let hover = ui.rect_contains_pointer(rect);
    let hover_t = animate(ui, id.with("hover"), hover, QUICK);
    let fill = lerp_color(lerp_color(FIELD, Color32::from_rgb(0x19, 0x19, 0x1B), hover_t), FIELD_FOCUSED, focus_t);
    ui.painter().rect_filled(rect, rect.height() / 2.0, fill);
    let mut x = rect.left() + 16.0;
    let mut leading_clicked = false;
    if let Some(icon) = leading {
        let r = Rect::from_center_size(pos2(x + 10.0, rect.center().y), vec2(28.0, 28.0));
        let resp = ui.interact(r, id.with("lead"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.hovered() {
            ui.painter().circle_filled(r.center(), 14.0, Color32::from_white_alpha(14));
        }
        icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(18.0, 18.0)), icon, SECONDARY);
        leading_clicked = resp.clicked();
        x += 30.0;
    } else {
        let r = Rect::from_center_size(pos2(x + 9.0, rect.center().y), vec2(18.0, 18.0));
        icons::paint(ui.painter(), r, Icon::Search, PLACEHOLDER);
        x += 28.0;
    }
    let clear_w = if text.is_empty() { 0.0 } else { 34.0 };
    // (a hair low: the font's line box sits high)
    let edit_rect = Rect::from_min_max(pos2(x, rect.top() + 2.0), pos2(rect.right() - 14.0 - clear_w, rect.bottom() + 2.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(edit_rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
    let resp = child.add(
        egui::TextEdit::singleline(text)
            .id(id)
            .hint_text(egui::RichText::new(placeholder).color(PLACEHOLDER))
            .font(FontId::proportional(15.0))
            .text_color(PRIMARY)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .desired_width(edit_rect.width()),
    );
    // A click anywhere on the pill puts the cursor in it.
    let pill = ui.interact(rect, id.with("pill"), Sense::click());
    if pill.clicked() && !leading_clicked {
        resp.request_focus();
    }
    let mut cleared = false;
    if !text.is_empty() {
        let r = Rect::from_center_size(pos2(rect.right() - 14.0 - 14.0, rect.center().y), vec2(28.0, 28.0));
        let c = ui.interact(r, id.with("clear"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let ht = animate(ui, id.with("clear_h"), c.hovered(), QUICK);
        if ht > 0.0 {
            ui.painter().circle_filled(r.center(), 14.0, Color32::from_white_alpha((14.0 * ht) as u8));
        }
        icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(16.0, 16.0)), Icon::Close, SECONDARY);
        if c.clicked() {
            text.clear();
            cleared = true;
            resp.request_focus();
        }
    }
    let submitted = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !text.trim().is_empty();
    FieldOut { resp, leading_clicked, cleared, submitted }
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

/// Hover / press feedback shared by the rows: a soft pill that lights up.
fn row_feedback(ui: &Ui, rect: Rect, resp: &Response, radius: f32, base: Option<Color32>) {
    let hover = animate(ui, resp.id.with("hover"), resp.hovered() || resp.context_menu_opened(), QUICK);
    let press = animate(ui, resp.id.with("press"), resp.is_pointer_button_down_on(), 0.1);
    let alpha = 9.0 * hover + 10.0 * press;
    match base {
        Some(fill) => {
            let f = lerp_color(fill, Color32::from_rgb(0x24, 0x24, 0x28), hover * 0.8 + press * 0.4);
            ui.painter().rect_filled(rect.shrink(press * 1.5), radius, f);
        }
        None if alpha > 0.5 => {
            ui.painter().rect_filled(rect, radius, Color32::from_white_alpha(alpha as u8));
        }
        None => {}
    }
}

pub struct SimpleRowOut {
    pub clicked: bool,
    /// Index of the trailing glyph clicked.
    pub glyph: Option<usize>,
}

/// A history / suggestion row (`SearchSimpleRow`): optional leading icon,
/// the text, round glyph buttons at the end. `pill` gives it a tile.
pub fn simple_row(ui: &mut Ui, id: Id, text: &str, leading: Option<Icon>, pill: bool, glyphs: &[Icon]) -> SimpleRowOut {
    let outer = ui.available_width();
    ui.add_space(4.0);
    let (full, _) = ui.allocate_exact_size(vec2(outer, 48.0), Sense::hover());
    let rect = Rect::from_min_max(pos2(full.left() + PAD, full.top()), pos2(full.right() - PAD, full.bottom()));
    let resp = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    row_feedback(ui, rect, &resp, 14.0, pill.then_some(TILE));
    let inner_x = rect.left() + if pill { 16.0 } else { 10.0 };
    let mut x = inner_x;
    if let Some(icon) = leading {
        icons::paint(ui.painter(), Rect::from_center_size(pos2(x + 10.0, rect.center().y), vec2(20.0, 20.0)), icon, SECONDARY);
        x += 34.0;
    }
    let glyph_w = glyphs.len() as f32 * 32.0;
    let g = galley_trunc(ui, text, FontId::proportional(15.0), PRIMARY, rect.right() - x - glyph_w - 16.0);
    ui.painter().galley(pos2(x, rect.center().y - g.size().y / 2.0), g, PRIMARY);
    let mut glyph = None;
    let mut gx = rect.right() - if pill { 8.0 } else { 2.0 } - 14.0;
    for (i, icon) in glyphs.iter().enumerate().rev() {
        let r = Rect::from_center_size(pos2(gx, rect.center().y), vec2(28.0, 28.0));
        let gr = ui.interact(r, id.with(("glyph", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let h = animate(ui, gr.id.with("h"), gr.hovered(), QUICK);
        if h > 0.0 {
            ui.painter().circle_filled(r.center(), 14.0, Color32::from_white_alpha((18.0 * h) as u8));
        }
        icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(16.0, 16.0)), *icon, lerp_color(SECONDARY, PRIMARY, h));
        if gr.clicked() {
            glyph = Some(i);
        }
        gx -= 32.0;
    }
    SimpleRowOut { clicked: resp.clicked() && glyph.is_none(), glyph }
}

/// Kind label of an item ("Song", "Video", "Album", …).
pub fn kind_label(item: &ShelfItem) -> &'static str {
    match item {
        ShelfItem::Song(s) if s.is_video => tr("Video"),
        ShelfItem::Song(_) => tr("Song"),
        ShelfItem::Album(_) => tr("Album"),
        ShelfItem::Artist(_) => tr("Artist"),
        ShelfItem::Playlist(_) => tr("Playlist"),
    }
}

/// Subtitle of a result row: a song's artists and length, "Album • artists",
/// "Artist", "Playlist • maker".
pub fn result_subtitle(e: &Entry) -> String {
    let mut parts: Vec<String> = Vec::new();
    match &e.item {
        ShelfItem::Song(s) => {
            parts.extend(e.byline());
            parts.extend(s.duration_secs.map(fmt_time));
        }
        ShelfItem::Artist(_) => parts.push(tr("Artist").into()),
        item => {
            parts.push(kind_label(item).into());
            parts.extend(e.byline());
        }
    }
    parts.join(DOT)
}

/// The top result card's line: kind, "by …", then length / year / songs.
pub fn top_detail(e: &Entry) -> String {
    let mut parts: Vec<String> = vec![kind_label(&e.item).into()];
    if !matches!(e.item, ShelfItem::Artist(_))
        && let Some(b) = e.byline()
    {
        parts.push(i18n::search_by(&b));
    }
    match &e.item {
        ShelfItem::Song(s) => parts.extend(s.duration_secs.map(fmt_time)),
        ShelfItem::Album(a) => parts.extend(a.year.map(|y| y.to_string())),
        ShelfItem::Playlist(p) if p.song_count > 0 => parts.push(i18n::songs_count(p.song_count as usize)),
        _ => {}
    }
    parts.join(DOT)
}

pub struct ItemRowOut {
    pub resp: Response,
    pub dots: Option<Response>,
}

/// A result row (`ResultRow` / `SuggestionResultRow`): cover (round for an
/// artist), title (tinted while it plays), subtitle, optional "⋯" and a rule
/// under it. `width` lets two sit side by side.
#[allow(clippy::too_many_arguments)]
pub fn item_row(ui: &mut Ui, cx: &mut Ctx, id: Id, e: &Entry, art: f32, active: bool, subtitle: &str, dots: bool, rule_below: bool) -> ItemRowOut {
    let w = ui.available_width();
    let h = art + 16.0;
    let (full, _) = ui.allocate_exact_size(vec2(w, h + if rule_below { 1.0 } else { 0.0 }), Sense::hover());
    let rect = Rect::from_min_max(pos2(full.left() + PAD, full.top()), pos2(full.right() - PAD, full.top() + h));
    let resp = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(full) {
        return ItemRowOut { resp, dots: None };
    }
    // Pressing lights a pill from one side to the other (`RoundedHighlight`).
    row_feedback(ui, rect.expand2(vec2(4.0, 0.0)), &resp, rect.height() / 2.0, None);
    let x = rect.left() + 8.0;
    let a = Rect::from_min_size(pos2(x, rect.center().y - art / 2.0), Vec2::splat(art));
    artwork(ui, cx, a, item_thumb(&e.item), matches!(e.item, ShelfItem::Artist(_)), 6.0);
    let right = rect.right() - if dots { 44.0 } else { 8.0 };
    let tx = a.right() + 14.0;
    let tw = (right - tx).max(30.0);
    let title_color = if active { ACTIVE_TITLE } else { PRIMARY };
    let mut title = item_title(&e.item).to_owned();
    if matches!(&e.item, ShelfItem::Song(s) if s.explicit) {
        title.push_str("  🅴");
    }
    let g = galley_trunc(ui, &title, FontId::proportional(15.0), title_color, tw);
    let g2 = galley_trunc(ui, subtitle, FontId::proportional(12.5), SECONDARY, tw);
    let total = g.size().y + 2.0 + g2.size().y;
    let ty = rect.center().y - total / 2.0;
    ui.painter().galley(pos2(tx, ty), g.clone(), title_color);
    ui.painter().galley(pos2(tx, ty + g.size().y + 2.0), g2, SECONDARY);
    let mut dots_resp = None;
    if dots {
        let r = Rect::from_center_size(pos2(rect.right() - 22.0, rect.center().y), vec2(32.0, 32.0));
        let d = ui.interact(r, id.with("dots"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let hv = animate(ui, d.id.with("h"), d.hovered(), QUICK);
        if hv > 0.0 {
            ui.painter().circle_filled(r.center(), 16.0, Color32::from_white_alpha((18.0 * hv) as u8));
        }
        icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(18.0, 18.0)), Icon::More, lerp_color(SECONDARY, PRIMARY, hv));
        dots_resp = Some(d);
    }
    if rule_below {
        let y = full.bottom() - 0.5;
        ui.painter().line_segment([pos2(full.left() + PAD, y), pos2(full.right() - PAD, y)], Stroke::new(1.0, DIVIDER));
    }
    ItemRowOut { resp, dots: dots_resp }
}

pub struct TopCardOut {
    pub resp: Response,
    pub play: bool,
}

/// The top result (`TopResultCard`): a tile with the cover blurred behind,
/// a 108 px cover, the title, its line and a white play button.
pub fn top_card(ui: &mut Ui, cx: &mut Ctx, id: Id, e: &Entry, playing_this: bool) -> TopCardOut {
    let w = ui.available_width();
    let h = 16.0 + 108.0 + 14.0 + 44.0 + 16.0;
    let (full, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let rect = Rect::from_min_max(pos2(full.left() + PAD, full.top()), pos2(full.right() - PAD, full.bottom()));
    let resp = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(full) {
        return TopCardOut { resp, play: false };
    }
    let hover = animate(ui, id.with("hover"), resp.hovered(), QUICK);
    let press = animate(ui, id.with("press"), resp.is_pointer_button_down_on(), 0.1);
    let r = rect.shrink(press * 2.0);
    ui.painter().rect_filled(r, 16.0, TILE);
    let thumb = item_thumb(&e.item);
    if let Some(u) = thumb
        && blurred_backdrop(ui, cx, r, u, 16.0, 0.55 + 0.1 * hover)
    {
        // Darker towards the bottom so the text reads (vertical gradient).
        gradient_rrect(ui.painter(), r, 16.0, |p| {
            let t = ((p.y - r.top()) / r.height()).clamp(0.0, 1.0);
            let a = if t < 0.55 { 0.35 + (0.62 - 0.35) * t / 0.55 } else { 0.62 + (0.88 - 0.62) * (t - 0.55) / 0.45 };
            Color32::from_black_alpha((a * 255.0) as u8)
        });
    }
    ui.painter().rect_stroke(r, 16.0, Stroke::new(1.0, Color32::from_white_alpha(13)), StrokeKind::Inside);
    let art = Rect::from_min_size(r.min + vec2(16.0, 16.0), Vec2::splat(108.0));
    artwork(ui, cx, art, thumb, matches!(e.item, ShelfItem::Artist(_)), 8.0);
    let has_play = !matches!(e.item, ShelfItem::Artist(_));
    let text_right = r.right() - 16.0 - if has_play { 58.0 } else { 0.0 };
    let ty = art.bottom() + 14.0;
    let g = galley_trunc(ui, item_title(&e.item), FontId::proportional(17.5), PRIMARY, text_right - art.left());
    ui.painter().galley(pos2(art.left(), ty), g, PRIMARY);
    let g2 = galley_trunc(ui, &top_detail(e), FontId::proportional(12.5), SECONDARY, text_right - art.left());
    ui.painter().galley(pos2(art.left(), ty + 24.0), g2, SECONDARY);
    let mut play = false;
    if has_play {
        let c = pos2(r.right() - 16.0 - 23.0, ty + 20.0);
        let pr = Rect::from_center_size(c, vec2(46.0, 46.0));
        let p = ui.interact(pr, id.with("play"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let ph = animate(ui, p.id.with("h"), p.hovered(), QUICK);
        let pp = animate(ui, p.id.with("p"), p.is_pointer_button_down_on(), 0.1);
        ui.painter().circle_filled(c, 23.0 * (1.0 + 0.05 * ph - 0.06 * pp), Color32::WHITE);
        let icon = if playing_this { Icon::Pause } else { Icon::Play };
        icons::paint(ui.painter(), Rect::from_center_size(c, vec2(22.0, 22.0)), icon, Color32::BLACK);
        play = p.clicked();
    }
    TopCardOut { resp, play }
}

// ---------------------------------------------------------------------------
// Filter chips
// ---------------------------------------------------------------------------

/// A row of filter chips (`SearchCategoryRow`) where the white pill slides
/// from the old choice to the new one. Returns the index clicked.
pub fn chips(ui: &mut Ui, id: Id, labels: &[&str], selected: usize) -> Option<usize> {
    let font = FontId::proportional(14.0);
    let widths: Vec<f32> = labels.iter().map(|l| ui.painter().layout_no_wrap((*l).to_owned(), font.clone(), PRIMARY).size().x + 32.0).collect();
    let total: f32 = widths.iter().sum::<f32>() + 8.0 * (labels.len().saturating_sub(1)) as f32 + 2.0 * PAD;
    let mut picked = None;
    egui::ScrollArea::horizontal().id_salt(id.with("scroll")).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
        let (row, _) = ui.allocate_exact_size(vec2(total.max(ui.available_width()), 34.0), Sense::hover());
        let mut rects = Vec::with_capacity(labels.len());
        let mut x = row.left() + PAD;
        for w in &widths {
            rects.push(Rect::from_min_size(pos2(x, row.top()), vec2(*w, 34.0)));
            x += w + 8.0;
        }
        for (i, r) in rects.iter().enumerate() {
            let resp = ui.interact(*r, id.with(("chip", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let h = animate(ui, resp.id.with("h"), resp.hovered(), QUICK);
            ui.painter().rect_filled(*r, 17.0, lerp_color(TILE, Color32::from_rgb(0x22, 0x22, 0x26), h));
            if resp.clicked() {
                picked = Some(i);
            }
        }
        // The pill, sliding (positions relative to the row so scrolling doesn't drag it).
        let target = rects.get(selected).copied().unwrap_or(rects[0]);
        let (tx, tw) = (target.left() - row.left(), target.width());
        let (px, pw) = if crate::ui::motion::enabled() {
            let ctx = ui.ctx();
            (ctx.animate_value_with_time(id.with("pill_x"), tx, 0.28), ctx.animate_value_with_time(id.with("pill_w"), tw, 0.28))
        } else {
            (tx, tw)
        };
        let pill = Rect::from_min_size(pos2(row.left() + px, row.top()), vec2(pw, 34.0));
        ui.painter().rect_filled(pill, 17.0, Color32::WHITE);
        for (i, r) in rects.iter().enumerate() {
            // Text turns black as far as the pill covers it.
            let cover = ((pill.right().min(r.right()) - pill.left().max(r.left())) / r.width()).clamp(0.0, 1.0);
            let color = lerp_color(PRIMARY, Color32::BLACK, cover);
            let g = ui.painter().layout_no_wrap(labels[i].to_owned(), font.clone(), color);
            ui.painter().galley(r.center() - g.size() / 2.0, g, color);
        }
    });
    picked
}

// ---------------------------------------------------------------------------
// Mood tiles
// ---------------------------------------------------------------------------

/// Tint of a tile from its stripe colour, lifted towards grey (`moodTint`).
pub fn mood_tint(argb: u32) -> Color32 {
    let (r, g, b) = ((argb >> 16) & 0xFF, (argb >> 8) & 0xFF, argb & 0xFF);
    if r == 0 && g == 0 && b == 0 {
        return Color32::from_rgb(0x3A, 0x3A, 0x44);
    }
    let lift = |c: u32| ((c as f32 + (170.0 - c as f32) * 0.45) as i32).clamp(40, 220) as u8;
    Color32::from_rgb(lift(r), lift(g), lift(b))
}

fn blend_over(top: Color32, a: f32, bottom: Color32) -> Color32 {
    lerp_color(bottom, top, a)
}

/// One category tile (`MoodTile`): 76 px, the tint fading across it, two
/// covers leaning on each other at the right, the title at the left.
pub fn mood_tile(ui: &mut Ui, cx: &mut Ctx, id: Id, title: &str, argb: u32, covers: &[String], width: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 76.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let hover = animate(ui, id.with("hover"), resp.hovered(), QUICK);
    let press = animate(ui, id.with("press"), resp.is_pointer_button_down_on(), 0.1);
    let r = rect.shrink(press * 2.0);
    let tint = mood_tint(argb);
    let a = blend_over(tint, 0.55 + 0.08 * hover, TILE);
    let b = blend_over(tint, 0.16 + 0.06 * hover, TILE);
    // Diagonal gradient (Brush.linearGradient, top-left → bottom-right).
    ui.painter().rect_filled(r, 14.0, lerp_color(a, b, 0.5));
    let span = r.width() + r.height();
    gradient_rrect(ui.painter(), r.shrink(0.6), 13.4, |p| lerp_color(a, b, ((p.x - r.left()) + (p.y - r.top())) / span));
    // Two layered covers, the back one turned further (`LayeredCover`), lifting a little on hover.
    let box_min = pos2(r.right() - 2.0 - 84.0, r.top());
    let lift = 3.0 * hover;
    let back = Rect::from_min_size(box_min + vec2(-2.0, 76.0 / 2.0 - 22.0 + 2.0 - lift * 0.5), vec2(44.0, 44.0));
    let front = Rect::from_min_size(box_min + vec2(28.0, 76.0 / 2.0 - 24.0 + 13.0 - lift), vec2(48.0, 48.0));
    let tile_clip = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    for (rc, url, angle) in [(back, covers.get(1), -24f32), (front, covers.first(), -6f32)] {
        let angle = (angle - hover * 3.0).to_radians();
        let tex = url.and_then(|u| cx.images.get(&ImageSrc::Url(u.clone()), 128));
        let shape = match &tex {
            Some(t) => RectShape::filled(rc, 8.0, Color32::WHITE).with_texture(t.id(), crate::widgets::cover_uv(t.size_vec2(), rc.size())),
            None => RectShape::filled(rc, 8.0, TILE_HIGH),
        }
        .with_angle(angle);
        tile_clip.add(shape);
    }
    // Title (two lines at most), with room kept for the covers.
    let font = crate::ui::theme::subheading(ui.ctx(), 15.0);
    let wrap_w = r.width() - 14.0 - 70.0;
    let mut job = egui::text::LayoutJob::simple(title.to_owned(), font, PRIMARY, wrap_w);
    job.wrap.max_rows = 2;
    job.wrap.break_anywhere = false;
    job.wrap.overflow_character = Some('…');
    let g = ui.painter().layout_job(job);
    let gp = pos2(r.left() + 14.0, r.center().y - g.size().y / 2.0);
    ui.painter().galley(gp, g, PRIMARY);
    resp
}

/// A rounded rectangle filled with a colour that depends on the position
/// (a triangle fan, so any gradient keeps the rounded corners).
pub fn gradient_rrect(painter: &egui::Painter, rect: Rect, radius: f32, color_at: impl Fn(Pos2) -> Color32) {
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    let corners = [
        (pos2(rect.right() - r, rect.top() + r), -90.0f32),
        (pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (pos2(rect.left() + r, rect.bottom() - r), 90.0),
        (pos2(rect.left() + r, rect.top() + r), 180.0),
    ];
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.center(), color_at(rect.center()));
    for (c, start) in corners {
        for k in 0..=8 {
            let ang = (start + 90.0 * k as f32 / 8.0).to_radians();
            let p = c + vec2(ang.cos(), ang.sin()) * r;
            mesh.colored_vertex(p, color_at(p));
        }
    }
    let n = mesh.vertices.len() as u32 - 1;
    for i in 1..=n {
        mesh.add_triangle(0, i, if i == n { 1 } else { i + 1 });
    }
    painter.add(mesh);
}

/// Vertical gradient band from `top` colour to transparent (bar scrims).
pub fn scrim(ui: &Ui, rect: Rect, color: Color32, alpha: f32) {
    if alpha <= 0.01 {
        return;
    }
    let stops = [(0.0, 0.95), (0.45, 0.72), (0.78, 0.34), (1.0, 0.0)];
    let mut mesh = egui::Mesh::default();
    for (t, a) in stops {
        let y = rect.top() + rect.height() * t;
        let c = color.gamma_multiply((a * alpha).min(1.0));
        mesh.colored_vertex(Pos2::new(rect.left(), y), c);
        mesh.colored_vertex(Pos2::new(rect.right(), y), c);
    }
    for i in 0..3u32 {
        let b = i * 2;
        mesh.add_triangle(b, b + 1, b + 2);
        mesh.add_triangle(b + 1, b + 3, b + 2);
    }
    ui.painter().add(mesh);
}
