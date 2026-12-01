//! Share card (desktop take on Android `ui/player/share`): the playing song
//! as a card — cover, title, artist on a wash of the accent — that can be
//! copied to the clipboard as an image or saved as a PNG.
//!
//! The card is drawn by egui like everything else, then captured with a
//! viewport screenshot cropped to the card (corners made transparent), so
//! it looks exactly like what is on screen and needs no second renderer.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use egui::{Color32, ColorImage, CornerRadius, Id, Mesh, Rect, RichText, Sense, Ui, pos2, vec2};
use mochy_core::models::Song;

use crate::actions::Ctx;
use crate::ui::i18n::tr;
use crate::ui::theme;
use crate::widgets::{self, TEXT_DIM};

static OPEN: AtomicBool = AtomicBool::new(false);
static NOW: Mutex<Option<Song>> = Mutex::new(None);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Export {
    Copy,
    Save,
}

/// A captured card waiting to be copied / saved.
static CAPTURED: Mutex<Option<(Export, ColorImage)>> = Mutex::new(None);
/// "Copied" / "Saved" feedback until the dialog closes.
static STATUS: Mutex<Option<&'static str>> = Mutex::new(None);

const CARD: egui::Vec2 = egui::vec2(340.0, 450.0);
const RADIUS: f32 = 24.0;

/// Open the share card for the playing song.
pub fn open() {
    OPEN.store(true, Ordering::Relaxed);
    set_status(None);
}

/// Remember the playing song (from `begin_frame`).
pub fn note_now(song: Option<&Song>) {
    if let Ok(mut n) = NOW.lock()
        && n.as_ref().map(|s| &s.id) != song.map(|s| &s.id)
    {
        *n = song.cloned();
    }
}

fn set_status(s: Option<&'static str>) {
    if let Ok(mut st) = STATUS.lock() {
        *st = s;
    }
}

/// Draw the share dialog when open (called by the style switcher, which
/// every player style shows).
pub fn show(ctx: &egui::Context, cx: &mut Ctx) {
    // Screenshot mode: `MOCHY_SHOTS_SHARE=1` opens the card.
    static SHOT: std::sync::Once = std::sync::Once::new();
    SHOT.call_once(|| {
        if std::env::var_os("MOCHY_SHOTS").is_some() && std::env::var_os("MOCHY_SHOTS_SHARE").is_some() {
            open();
        }
    });
    if let Some((what, img)) = CAPTURED.lock().ok().and_then(|mut c| c.take()) {
        export(ctx, what, img);
    }
    if !OPEN.load(Ordering::Relaxed) {
        return;
    }
    let Some(song) = NOW.lock().ok().and_then(|n| n.clone()) else {
        OPEN.store(false, Ordering::Relaxed);
        return;
    };
    let tex = crate::images::song_src(&song).and_then(|s| cx.images.get(&s, crate::images::LARGE_PX));
    let accent = cx.accent;
    let mut card_rect = Rect::NOTHING;
    let mut want: Option<Export> = None;
    let modal = egui::Modal::new(Id::unique("mochy_share_card")).show(ctx, |ui| {
        ui.set_width(CARD.x);
        ui.spacing_mut().item_spacing.y = 12.0;
        ui.label(RichText::new(tr("Share card")).font(theme::subheading(ui.ctx(), 18.0)).strong());
        let (rect, _) = ui.allocate_exact_size(CARD, Sense::hover());
        paint_card(ui, rect, &song, tex.as_ref(), accent);
        card_rect = rect;
        ui.horizontal(|ui| {
            if ui.button(tr("Copy image")).clicked() {
                want = Some(Export::Copy);
            }
            if ui.button(tr("Save PNG…")).clicked() {
                want = Some(Export::Save);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tr("Close")).clicked() {
                    OPEN.store(false, Ordering::Relaxed);
                }
            });
        });
        if let Some(s) = STATUS.lock().ok().and_then(|s| *s) {
            ui.label(RichText::new(tr(s)).size(12.0).color(TEXT_DIM));
        }
    });
    if modal.should_close() {
        OPEN.store(false, Ordering::Relaxed);
    }
    if let Some(what) = want {
        capture(ctx, what, card_rect);
    }
}

fn paint_card(ui: &Ui, rect: Rect, song: &Song, tex: Option<&egui::TextureHandle>, accent: Color32) {
    let p = ui.painter();
    // Accent wash fading to near black, inside a rounded card.
    let top = widgets::lerp_color(accent, Color32::BLACK, 0.35);
    let bottom = Color32::from_rgb(0x0C, 0x0C, 0x0E);
    // Base (bottom colour, all corners round), a rounded top band in the top
    // colour, and a vertical gradient between them.
    p.rect_filled(rect, CornerRadius::same(RADIUS as u8), bottom);
    let band = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.min.y + RADIUS));
    p.rect_filled(band, CornerRadius { nw: RADIUS as u8, ne: RADIUS as u8, sw: 0, se: 0 }, top);
    let grad = Rect::from_min_max(pos2(rect.min.x, band.max.y - 0.5), pos2(rect.max.x, rect.max.y - RADIUS));
    let mut mesh = Mesh::default();
    mesh.colored_vertex(grad.left_top(), top);
    mesh.colored_vertex(grad.right_top(), top);
    mesh.colored_vertex(grad.right_bottom(), bottom);
    mesh.colored_vertex(grad.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(mesh);

    let pad = 28.0;
    let side = rect.width() - 2.0 * pad;
    let art = Rect::from_min_size(rect.min + vec2(pad, pad), vec2(side, side));
    p.rect_filled(art.translate(vec2(0.0, 6.0)).expand(2.0), CornerRadius::same(16), Color32::from_black_alpha(90));
    widgets::paint_artwork(ui, art, tex, 14.0);
    let mut y = art.bottom() + 18.0;
    let title = widgets::galley_trunc(ui, &song.title, theme::heading(ui.ctx(), 22.0), Color32::WHITE, side);
    p.galley(pos2(art.left(), y), title.clone(), Color32::WHITE);
    y += title.size().y + 2.0;
    let artist = widgets::galley_trunc(ui, &widgets::artists_line(song), egui::FontId::proportional(15.0), Color32::from_white_alpha(190), side);
    p.galley(pos2(art.left(), y), artist, Color32::WHITE);
    let brand = widgets::galley_trunc(ui, "Mochy Music", egui::FontId::proportional(12.0), Color32::from_white_alpha(120), side);
    p.galley(pos2(art.left(), rect.bottom() - pad + 4.0 - brand.size().y), brand, Color32::WHITE);
}

fn capture(ctx: &egui::Context, what: Export, card: Rect) {
    let ppp = ctx.pixels_per_point();
    let ctx2 = ctx.clone();
    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
        let px = [(card.min.x * ppp).round() as usize, (card.min.y * ppp).round() as usize, (card.width() * ppp).round() as usize, (card.height() * ppp).round() as usize];
        if let Some(mut out) = crop(&img, px) {
            round_corners(&mut out, (RADIUS * ppp).round() as usize);
            if let Ok(mut c) = CAPTURED.lock() {
                *c = Some((what, out));
            }
        }
        ctx2.request_repaint();
    })));
}

fn export(ctx: &egui::Context, what: Export, img: ColorImage) {
    match what {
        Export::Copy => {
            ctx.copy_image(img);
            set_status(Some("Copied to the clipboard"));
        }
        Export::Save => {
            let name = NOW.lock().ok().and_then(|n| n.as_ref().map(|s| file_name(&s.title))).unwrap_or_else(|| "mochy-card.png".into());
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let Some(path) = rfd::FileDialog::new().set_file_name(&name).add_filter("PNG", &["png"]).save_file() else { return };
                let [w, h] = img.size;
                let raw: Vec<u8> = img.pixels.iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
                let ok = image::RgbaImage::from_raw(w as u32, h as u32, raw).is_some_and(|b| b.save(&path).is_ok());
                set_status(Some(if ok { "Saved" } else { "Couldn't save the image" }));
                ctx.request_repaint();
            });
        }
    }
}

/// `mochy-<title>.png` with characters files can't have dropped.
pub fn file_name(title: &str) -> String {
    let clean: String = title.chars().filter(|c| !r#"\/:*?"<>|"#.contains(*c) && !c.is_control()).collect::<String>().trim().chars().take(80).collect();
    if clean.is_empty() { "mochy-card.png".into() } else { format!("mochy-{clean}.png") }
}

/// The `[x, y, w, h]` (pixels) part of `img`, clamped; `None` when empty.
pub fn crop(img: &ColorImage, [x, y, w, h]: [usize; 4]) -> Option<ColorImage> {
    let [iw, ih] = img.size;
    let (x, y) = (x.min(iw), y.min(ih));
    let (w, h) = (w.min(iw - x), h.min(ih - y));
    if w == 0 || h == 0 {
        return None;
    }
    let mut pixels = Vec::with_capacity(w * h);
    for row in y..y + h {
        pixels.extend_from_slice(&img.pixels[row * iw + x..row * iw + x + w]);
    }
    Some(ColorImage::new([w, h], pixels))
}

/// Make the pixels outside rounded corners of radius `r` transparent.
pub fn round_corners(img: &mut ColorImage, r: usize) {
    let [w, h] = img.size;
    let r = r.min(w / 2).min(h / 2);
    let rf = r as f32;
    for y in 0..r {
        for x in 0..r {
            let (dx, dy) = (rf - x as f32 - 0.5, rf - y as f32 - 0.5);
            if dx * dx + dy * dy > rf * rf {
                for (cx, cy) in [(x, y), (w - 1 - x, y), (x, h - 1 - y), (w - 1 - x, h - 1 - y)] {
                    img.pixels[cy * w + cx] = Color32::TRANSPARENT;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crops_and_rounds() {
        let img = ColorImage::new([10, 8], (0..80).map(|i| Color32::from_gray(i as u8)).collect());
        let c = crop(&img, [2, 3, 4, 2]).unwrap();
        assert_eq!(c.size, [4, 2]);
        assert_eq!(c.pixels[0], Color32::from_gray(32));
        assert_eq!(c.pixels[7], Color32::from_gray(45));
        // Clamped at the edges, empty when outside.
        assert_eq!(crop(&img, [8, 6, 10, 10]).unwrap().size, [2, 2]);
        assert!(crop(&img, [10, 0, 3, 3]).is_none());

        let mut sq = ColorImage::new([20, 20], vec![Color32::WHITE; 400]);
        round_corners(&mut sq, 6);
        assert_eq!(sq.pixels[0], Color32::TRANSPARENT);
        assert_eq!(sq.pixels[19], Color32::TRANSPARENT);
        assert_eq!(sq.pixels[399], Color32::TRANSPARENT);
        assert_eq!(sq.pixels[10 * 20 + 10], Color32::WHITE);
        assert_eq!(sq.pixels[6], Color32::WHITE);
    }

    #[test]
    fn safe_file_names() {
        assert_eq!(file_name("AC/DC: Back in Black?"), "mochy-ACDC Back in Black.png");
        assert_eq!(file_name("  "), "mochy-card.png");
    }
}
