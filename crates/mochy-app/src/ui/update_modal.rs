//! The "new update" sheet (iOS-style): centered app icon and title, the
//! release notes in an inset grouped card, full-width capsule buttons.
//!
//! Pure UI: it draws the current `UpdateState` and returns what the user
//! picked; `app.rs` owns the state machine and the download.

use egui::text::LayoutJob;
use egui::{Color32, CornerRadius, FontId, Id, Margin, RichText, Stroke, TextFormat, TextureHandle, Ui, vec2};

use crate::ui::i18n::tr;
use crate::ui::theme;
use crate::updater::{CURRENT_VERSION, ReleaseInfo, UpdateState};

/// iOS dark-mode palette (elevated sheet on a dimmed app).
mod ios {
    use egui::Color32;
    /// Sheet background (systemGray6, elevated).
    pub const SHEET: Color32 = Color32::from_rgb(0x1C, 0x1C, 0x1E);
    /// Grouped inset card (secondarySystemGroupedBackground).
    pub const CARD: Color32 = Color32::from_rgb(0x2C, 0x2C, 0x2E);
    /// Secondary button fill (tertiarySystemFill on dark).
    pub const FILL: Color32 = Color32::from_rgb(0x3A, 0x3A, 0x3C);
    /// Hairline separator.
    pub const SEPARATOR: Color32 = Color32::from_rgb(0x38, 0x38, 0x3A);
    pub const LABEL: Color32 = Color32::WHITE;
    /// secondaryLabel (#EBEBF5 at 60 %).
    pub const SECONDARY: Color32 = Color32::from_rgb(0x9C, 0x9C, 0xA3);
    /// tertiaryLabel (#EBEBF5 at 30 %).
    pub const TERTIARY: Color32 = Color32::from_rgb(0x63, 0x63, 0x68);
    /// Body text inside the notes card.
    pub const BODY: Color32 = Color32::from_rgb(0xD1, 0xD1, 0xD6);
    pub const RED: Color32 = Color32::from_rgb(0xFF, 0x45, 0x3A);
}

const SHEET_WIDTH: f32 = 404.0;
const SHEET_RADIUS: u8 = 28;
const CARD_RADIUS: u8 = 16;
const BUTTON_HEIGHT: f32 = 46.0;
const ICON_SIZE: f32 = 68.0;

/// What the user did in the sheet this frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModalAction {
    None,
    /// "Update & Restart" / "Retry".
    Download(ReleaseInfo),
    /// Cancel the running download.
    Cancel,
    /// Dismiss and don't offer this version again automatically.
    Skip(String),
    /// "Later" / "Close" / Esc / click outside.
    Close,
}

/// Draw the sheet for `state`. `accent` tints the primary button and highlights.
pub fn show(ctx: &egui::Context, state: &UpdateState, accent: Color32, logo: Option<&TextureHandle>) -> ModalAction {
    let mut action = ModalAction::None;

    let frame = egui::Frame::new()
        .fill(ios::SHEET)
        // faint top-lit edge, like the iOS material border
        .stroke(Stroke::new(1.0, Color32::from_white_alpha(14)))
        .corner_radius(SHEET_RADIUS)
        .inner_margin(Margin { left: 24, right: 24, top: 28, bottom: 20 })
        .shadow(egui::epaint::Shadow { offset: [0, 24], blur: 64, spread: 0, color: Color32::from_black_alpha(150) });

    let modal = egui::Modal::new(Id::unique("mochy_update_modal"))
        .frame(frame)
        .backdrop_color(Color32::from_black_alpha(140))
        .show(ctx, |ui| {
            ui.set_width(SHEET_WIDTH);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            match state {
                UpdateState::Available(info) => available(ui, info, accent, logo, &mut action),
                UpdateState::Downloading { info, downloaded, total } => {
                    downloading(ui, info, *downloaded, *total, accent, logo, &mut action)
                }
                UpdateState::Error { info, message } => error(ui, info.as_ref(), message, accent, &mut action),
                UpdateState::Idle | UpdateState::Checking => action = ModalAction::Close,
            }
        });

    // Esc / click outside dismisses, except while downloading (use Cancel).
    let downloading = matches!(state, UpdateState::Downloading { .. });
    if action == ModalAction::None && !downloading && modal.should_close() {
        action = ModalAction::Close;
    }
    action
}

// ---------------------------------------------------------------------------
// States
// ---------------------------------------------------------------------------

fn available(ui: &mut Ui, info: &ReleaseInfo, accent: Color32, logo: Option<&TextureHandle>, action: &mut ModalAction) {
    let tint = theme::readable_on_black(accent);
    ui.vertical_centered(|ui| {
        app_icon(ui, logo);
        ui.add_space(16.0);
        ui.label(RichText::new(tr("New update available")).font(theme::bold(ui.ctx(), 22.0)).color(ios::LABEL));
        ui.add_space(10.0);
        version_chip(ui, info, tint);
    });

    ui.add_space(22.0);
    let notes = if info.notes.is_empty() { tr("No release notes provided.") } else { info.notes.as_str() };
    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("What's New")).font(theme::semibold(ui.ctx(), 15.0)).color(ios::LABEL));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(&info.tag).size(12.5).color(ios::SECONDARY));
            });
        });
        ui.add_space(10.0);
        separator(ui);
        ui.add_space(10.0);
        egui::ScrollArea::vertical()
            .id_salt("update_release_notes")
            .max_height(notes_height(ui.ctx()))
            .auto_shrink([false, true])
            .show(ui, |ui| render_release_notes(ui, notes, tint));
    });

    ui.add_space(12.0);
    ui.vertical_centered(|ui| {
        ui.add(
            egui::Label::new(
                RichText::new(tr("Updating only replaces the app executable; your login session and Audio Lab settings are preserved."))
                    .size(12.0)
                    .color(ios::TERTIARY),
            )
            .halign(egui::Align::Center)
            .wrap(),
        );
    });

    ui.add_space(20.0);
    if primary_button(ui, tr("Update & Restart"), accent).clicked() {
        *action = ModalAction::Download(info.clone());
    }
    ui.add_space(10.0);
    if secondary_button(ui, tr("Later")).clicked() {
        *action = ModalAction::Close;
    }
    ui.add_space(8.0);
    ui.vertical_centered(|ui| {
        if text_button(ui, tr("Skip this version")).clicked() {
            *action = ModalAction::Skip(info.version.clone());
        }
    });
}

fn downloading(
    ui: &mut Ui,
    info: &ReleaseInfo,
    downloaded: u64,
    total: Option<u64>,
    accent: Color32,
    logo: Option<&TextureHandle>,
    action: &mut ModalAction,
) {
    ui.vertical_centered(|ui| {
        app_icon(ui, logo);
        ui.add_space(16.0);
        ui.label(RichText::new(tr("Downloading update…")).font(theme::bold(ui.ctx(), 20.0)).color(ios::LABEL));
        ui.add_space(6.0);
        ui.label(RichText::new(format!("Mochy Music {}", info.version)).size(13.5).color(ios::SECONDARY));
    });

    ui.add_space(24.0);
    let frac = total.filter(|t| *t > 0).map(|t| (downloaded as f32 / t as f32).clamp(0.0, 1.0));
    progress_bar(ui, frac, accent);
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        let done = match total {
            Some(t) if t > 0 => format!("{} / {}", mb(downloaded), mb(t)),
            _ => mb(downloaded),
        };
        ui.label(RichText::new(done).size(12.5).color(ios::SECONDARY));
        if let Some(f) = frac {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("{:.0}%", f * 100.0)).font(theme::semibold(ui.ctx(), 12.5)).color(ios::SECONDARY));
            });
        }
    });

    ui.add_space(24.0);
    if secondary_button(ui, tr("Cancel")).clicked() {
        *action = ModalAction::Cancel;
    }
}

fn error(ui: &mut Ui, info: Option<&ReleaseInfo>, message: &str, accent: Color32, action: &mut ModalAction) {
    ui.vertical_centered(|ui| {
        // red "!" badge
        let (rect, _) = ui.allocate_exact_size(vec2(56.0, 56.0), egui::Sense::hover());
        let p = ui.painter();
        p.circle_filled(rect.center(), 28.0, ios::RED.gamma_multiply(0.18));
        p.text(rect.center(), egui::Align2::CENTER_CENTER, "!", theme::bold(ui.ctx(), 28.0), ios::RED);
        ui.add_space(14.0);
        ui.label(RichText::new(tr("Update failed")).font(theme::bold(ui.ctx(), 20.0)).color(ios::LABEL));
    });

    ui.add_space(18.0);
    card(ui, |ui| {
        egui::ScrollArea::vertical().id_salt("update_error_msg").max_height(140.0).auto_shrink([false, true]).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(message).size(13.0).color(ios::BODY)).wrap());
        });
    });

    ui.add_space(20.0);
    if let Some(rel) = info {
        if primary_button(ui, tr("Retry"), accent).clicked() {
            *action = ModalAction::Download(rel.clone());
        }
        ui.add_space(10.0);
    }
    if secondary_button(ui, tr("Close")).clicked() {
        *action = ModalAction::Close;
    }
}

// ---------------------------------------------------------------------------
// Pieces
// ---------------------------------------------------------------------------

/// App icon as an iOS squircle (~22 % corner radius) with a soft drop shadow.
fn app_icon(ui: &mut Ui, logo: Option<&TextureHandle>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ICON_SIZE, ICON_SIZE), egui::Sense::hover());
    let radius = CornerRadius::same((ICON_SIZE * 0.225) as u8);
    let shadow = egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(110) };
    ui.painter().add(shadow.as_shape(rect, radius));
    ui.painter().rect_filled(rect, radius, ios::CARD);
    if let Some(tex) = logo {
        egui::Image::new((tex.id(), rect.size())).corner_radius(radius).paint_at(ui, rect);
    }
}

/// "v0.1.8 → v0.1.9 · 38.5 MB" in an accent-tinted capsule.
fn version_chip(ui: &mut Ui, info: &ReleaseInfo, tint: Color32) {
    let font = FontId::proportional(13.0);
    let strong = theme::semibold(ui.ctx(), 13.0);
    let fmt = |font: FontId, color: Color32| TextFormat { font_id: font, color, ..Default::default() };
    let mut job = LayoutJob::default();
    job.append(&format!("v{CURRENT_VERSION}"), 0.0, fmt(font.clone(), ios::SECONDARY));
    job.append("→", 6.0, fmt(font.clone(), ios::SECONDARY));
    job.append(&format!("v{}", info.version), 6.0, fmt(strong, tint));
    if info.size_bytes > 0 {
        job.append(&format!("·  {}", mb(info.size_bytes)), 8.0, fmt(font, ios::SECONDARY));
    }
    let galley = ui.painter().layout_job(job);
    let pad = vec2(12.0, 5.0);
    // in a centered layout this lands in the middle and hugs the text
    let (rect, _) = ui.allocate_exact_size(galley.size() + pad * 2.0, egui::Sense::hover());
    ui.painter().rect_filled(rect, 255, tint.gamma_multiply(0.14));
    ui.painter().galley(rect.min + pad, galley, ios::LABEL);
}

/// Inset grouped card.
fn card(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    egui::Frame::new().fill(ios::CARD).corner_radius(CARD_RADIUS).inner_margin(Margin::same(16)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        body(ui);
    });
}

fn separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0, ios::SEPARATOR);
}

/// Full-width capsule button. Hovering brightens it smoothly (`hover_lift`
/// towards white) and, with `glow`, adds a soft halo in its own colour;
/// pressing dims it a little.
fn capsule(ui: &mut Ui, text: RichText, fill: Color32, hover_lift: f32, glow: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), BUTTON_HEIGHT), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let t = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.15);
    let mut color = mix(fill, Color32::WHITE, hover_lift * t);
    if resp.is_pointer_button_down_on() {
        color = mix(color, Color32::BLACK, 0.10);
    }
    let painter = ui.painter();
    if glow && t > 0.0 {
        let halo = egui::epaint::Shadow { offset: [0, 4], blur: 22, spread: 0, color: fill.gamma_multiply(0.45 * t) };
        painter.add(halo.as_shape(rect, CornerRadius::same(255)));
    }
    painter.rect_filled(rect, 255, color);
    let galley = egui::WidgetText::from(text).into_galley(ui, Some(egui::TextWrapMode::Truncate), rect.width() - 24.0, egui::TextStyle::Button);
    painter.galley(rect.center() - galley.size() / 2.0, galley, ios::LABEL);
    resp
}

/// Linear blend of `a` towards `b` by `t` (0..1), keeping `a`'s alpha.
fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(ch(a.r(), b.r()), ch(a.g(), b.g()), ch(a.b(), b.b()), a.a())
}

fn primary_button(ui: &mut Ui, label: &str, accent: Color32) -> egui::Response {
    let text = RichText::new(label).font(theme::semibold(ui.ctx(), 15.0)).color(theme::on_color(accent));
    capsule(ui, text, accent, 0.16, true)
}

fn secondary_button(ui: &mut Ui, label: &str) -> egui::Response {
    let text = RichText::new(label).font(theme::semibold(ui.ctx(), 15.0)).color(ios::LABEL);
    capsule(ui, text, ios::FILL, 0.08, false)
}

fn text_button(ui: &mut Ui, label: &str) -> egui::Response {
    let resp = ui.add(egui::Button::new(RichText::new(label).size(13.0).color(ios::SECONDARY)).frame(false));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Thin iOS progress bar; `None` = unknown size (a sliding segment).
fn progress_bar(ui: &mut Ui, frac: Option<f32>, accent: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 255, ios::FILL);
    let fill = match frac {
        Some(f) => {
            let mut r = rect;
            r.set_width((rect.width() * f).max(rect.height()));
            r
        }
        None => {
            let t = ui.input(|i| i.time) as f32;
            let seg = rect.width() * 0.3;
            let x = rect.left() + (t * 0.6).fract() * (rect.width() + seg) - seg;
            let r = egui::Rect::from_min_max(egui::pos2(x.max(rect.left()), rect.top()), egui::pos2((x + seg).min(rect.right()), rect.bottom()));
            ui.ctx().request_repaint();
            r
        }
    };
    if fill.width() > 0.0 {
        p.rect_filled(fill, 255, accent);
    }
}

/// Room for the release notes: up to 220 px, less in a short window so the
/// whole sheet (≈ 500 px without notes) keeps a margin on screen.
fn notes_height(ctx: &egui::Context) -> f32 {
    (ctx.content_rect().height() - 540.0).clamp(60.0, 220.0)
}

fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

/// Lightweight markdown for GitHub release notes: `#` headings, `-`/`*`
/// bullets, plain paragraphs; inline backticks are dropped.
pub fn render_release_notes(ui: &mut Ui, notes: &str, tint: Color32) {
    let mut first_block = true;
    ui.spacing_mut().item_spacing.y = 7.0;

    for raw_line in notes.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if first_block && line.starts_with("# ") {
            // The release title duplicates the sheet header.
            continue;
        }
        let heading = line
            .strip_prefix("### ")
            .map(|h| (h, 13.5))
            .or_else(|| line.strip_prefix("## ").map(|h| (h, 14.5)))
            .or_else(|| line.strip_prefix("# ").map(|h| (h, 15.5)));
        if let Some((h, size)) = heading {
            if !first_block {
                ui.add_space(6.0);
            }
            ui.label(RichText::new(h.trim()).font(theme::semibold(ui.ctx(), size)).color(ios::LABEL));
        } else if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            let clean = item.replace('`', "");
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(RichText::new("•").size(13.5).color(tint));
                ui.add(egui::Label::new(RichText::new(clean).size(13.5).color(ios::BODY)).wrap());
            });
        } else {
            let clean = line.replace('`', "");
            ui.add(egui::Label::new(RichText::new(clean).size(13.5).color(ios::BODY)).wrap());
        }
        first_block = false;
    }
}

// ---------------------------------------------------------------------------
// Debug-only preview: `mochy-app --update-modal-demo <dir>` renders each state
// to PNGs in an empty window (no settings, database or network touched).
// ---------------------------------------------------------------------------

#[cfg(debug_assertions)]
pub mod demo {
    use super::*;

    pub fn sample() -> ReleaseInfo {
        ReleaseInfo {
            version: "0.1.9".into(),
            tag: "v0.1.9".into(),
            title: "Mochy Music Desktop v0.1.9".into(),
            notes: "# Mochy Music Desktop v0.1.9\n\n## Tính năng mới\n\
- Audio Lab: Mixer với bus, send và chuỗi hiệu ứng; reverb Space và Progenitor.\n\
- 3D Sims, 8D Audio và Liveprog (script EEL2).\n\
- Mix It: tự tay chỉnh từng đoạn chuyển bài trong playlist.\n\
- ListenBrainz, sao lưu & khôi phục (zip / WebDAV).\n\
- Font tuỳ chỉnh, tìm kiếm trong Cài đặt, zoom ảnh bìa.\n\n\
## Cải thiện & sửa lỗi\n\
- Thống kê chỉ đếm bài đã thật sự nghe.\n\
- Lyrics luôn nét khi cuộn; romaji cho kanji dị thể."
                .into(),
            download_url: String::new(),
            asset_name: "mochy-music-desktop-v0.1.9-windows-x64.zip".into(),
            size_bytes: 40_404_992,
            sha256: None,
        }
    }

    struct Demo {
        dir: std::path::PathBuf,
        logo: Option<TextureHandle>,
        step: usize,
        frames: u32,
    }

    impl eframe::App for Demo {
        fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
            let ctx = ui.ctx().clone();
            let accent = Color32::from_rgb(0xE9, 0x4B, 0x8A);
            theme::apply(&ctx, accent, false);
            let states = [
                ("available", UpdateState::Available(sample())),
                ("downloading", UpdateState::Downloading { info: sample(), downloaded: 15_204_352, total: Some(40_404_992) }),
                (
                    "error",
                    UpdateState::Error {
                        info: Some(sample()),
                        message: "SHA-256 mismatch (expected A1D8…CF6D, got 03B2…9E10)".into(),
                    },
                ),
            ];
            egui::CentralPanel::default().show(ui, |ui| {
                ui.heading("Mochy Music");
                ui.label("Background content behind the sheet.");
            });
            let Some((name, state)) = states.get(self.step) else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            };
            let _ = show(&ctx, state, accent, self.logo.as_ref());
            self.frames += 1;
            ctx.request_repaint();
            if self.frames == 20 {
                let path = self.dir.join(format!("update_{name}.png"));
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let [w, h] = img.size;
                    let buf: Vec<u8> = img.pixels.iter().flat_map(|p| p.to_array()).collect();
                    if let Some(rgba) = image::RgbaImage::from_raw(w as u32, h as u32, buf) {
                        let _ = rgba.save(&path);
                    }
                })));
            } else if self.frames >= 30 {
                self.step += 1;
                self.frames = 0;
            }
        }
    }

    pub fn run(dir: std::path::PathBuf, logo_png: &'static [u8]) {
        let _ = std::fs::create_dir_all(&dir);
        let en = std::env::var("MOCHY_DEMO_LANG").is_ok_and(|l| l == "en");
        crate::ui::i18n::set_lang(if en { mochy_core::settings::Language::En } else { mochy_core::settings::Language::Vi });
        let height = std::env::var("MOCHY_DEMO_HEIGHT").ok().and_then(|h| h.parse().ok()).unwrap_or(820.0);
        let options = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([1100.0, height]).with_title("update modal demo"),
            ..Default::default()
        };
        let _ = eframe::run_native(
            "update modal demo",
            options,
            Box::new(move |cc| {
                let logo = image::load_from_memory(logo_png).ok().map(|i| {
                    let i = i.to_rgba8();
                    let img = egui::ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], &i);
                    cc.egui_ctx.load_texture("demo_logo", img, egui::TextureOptions::LINEAR)
                });
                Ok(Box::new(Demo { dir, logo, step: 0, frames: 0 }))
            }),
        );
    }
}
