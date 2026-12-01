//! First-run setup (port of Android 3ba8c0ab "new onboarding without the
//! modulepack" / `ui/screens/setup`, adapted to a desktop window): welcome +
//! language, colour and font, import / sign-in shortcuts, a few switches,
//! done. Shown once, only when Mochy started without a settings file
//! (`settings.onboarding.completed == false`); Skip closes it at any step.
//!
//! The Android tutorial pages (gestures, sheets, the module pack, profile
//! card, blur benchmark, terms) are phone-specific and not ported.

use std::sync::atomic::{AtomicBool, Ordering};

use egui::{Align, Color32, CornerRadius, FontId, Id, Layout, RichText, Ui, vec2};
use mochy_core::fonts::{FontRole, RoleFont};
use mochy_core::settings::{AppSettings, Language, TransitionMode};

use crate::ui::fonts::{self, FontKind};
use crate::ui::i18n::tr;
use crate::ui::theme;
use crate::widgets::{self, TEXT, TEXT_DIM};

/// What the app should do after the setup closed a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupEvent {
    /// Open Settings with this search query (e.g. the import section).
    OpenSettings(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Step {
    #[default]
    Welcome,
    Look,
    Import,
    LastOne,
    Done,
}

impl Step {
    const ALL: [Step; 5] = [Step::Welcome, Step::Look, Step::Import, Step::LastOne, Step::Done];

    fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    fn next(self) -> Self {
        Self::ALL.get(self.index() + 1).copied().unwrap_or(Step::Done)
    }

    fn back(self) -> Self {
        Self::ALL[self.index().saturating_sub(1)]
    }
}

/// Screenshot mode can show the setup without touching the saved flag.
static FORCED: AtomicBool = AtomicBool::new(false);

/// Called once at startup: `first_run` = there was no settings file.
pub fn init(s: &mut AppSettings, first_run: bool) {
    let shots = std::env::var_os("MOCHY_SHOTS").is_some();
    if first_run && !shots {
        s.onboarding.completed = false;
    }
    if shots && std::env::var_os("MOCHY_SHOTS_ONBOARDING").is_some() {
        FORCED.store(true, Ordering::Relaxed);
    }
}

pub fn is_open(s: &AppSettings) -> bool {
    !s.onboarding.completed || FORCED.load(Ordering::Relaxed)
}

fn finish(s: &mut AppSettings) {
    s.onboarding.completed = true;
    FORCED.store(false, Ordering::Relaxed);
}

const ACCENTS: [u32; 8] = [0x8E8E8E, 0xF28BA8, 0xF2A46B, 0xF2D46B, 0x8FD98B, 0x6BBAF2, 0x8C9EF2, 0xB98CF2];

/// Draw the setup over the app when it's due. Call once per frame.
pub fn show(ctx: &egui::Context, s: &mut AppSettings) -> Option<SetupEvent> {
    if !is_open(s) {
        return None;
    }
    let step_id = Id::unique("mochy_onboarding_step");
    let mut step: Step = ctx.data(|d| d.get_temp(step_id)).unwrap_or_default();
    let mut event = None;
    let mut close = false;
    let accent = ctx.global_style().visuals.selection.bg_fill;

    let frame = egui::Frame::new()
        .fill(Color32::from_rgb(0x1C, 0x1C, 0x1E))
        .stroke(egui::Stroke::new(1.0, theme::STAGE_LINE))
        .corner_radius(CornerRadius::same(22))
        .inner_margin(28);
    egui::Modal::new(Id::unique("mochy_onboarding")).frame(frame).show(ctx, |ui| {
        ui.set_width(520.0);
        ui.spacing_mut().item_spacing.y = 10.0;
        // ---- top: progress + skip ----
        ui.horizontal(|ui| {
            for st in Step::ALL {
                let (r, _) = ui.allocate_exact_size(vec2(if st == step { 22.0 } else { 8.0 }, 8.0), egui::Sense::hover());
                let c = if st.index() <= step.index() { accent } else { widgets::SURFACE_3 };
                ui.painter().rect_filled(r, CornerRadius::same(4), c);
            }
            if step != Step::Done {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new(tr("Skip")).color(TEXT_DIM)).frame(false)).clicked() {
                        close = true;
                    }
                });
            }
        });
        ui.add_space(8.0);

        match step {
            Step::Welcome => welcome(ui, s),
            Step::Look => look(ui, s, accent),
            Step::Import => event = import(ui),
            Step::LastOne => last_one(ui, s),
            Step::Done => done(ui),
        }

        // ---- bottom: back / next ----
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            if !matches!(step, Step::Welcome | Step::Done) && ui.button(tr("Back")).clicked() {
                step = step.back();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if step == Step::Done { tr("Done") } else { tr("Next") };
                let fg = widgets::contrast_fg(accent);
                let b = egui::Button::new(RichText::new(label).strong().color(fg)).fill(accent).corner_radius(18).min_size(vec2(110.0, 36.0));
                if ui.add(b).clicked() {
                    if step == Step::Done {
                        close = true;
                    } else {
                        step = step.next();
                    }
                }
            });
        });
    });

    if event.is_some() {
        // The shortcut leads elsewhere; the setup is over.
        close = true;
    }
    if close {
        finish(s);
        ctx.data_mut(|d| d.remove::<Step>(step_id));
    } else {
        ctx.data_mut(|d| d.insert_temp(step_id, step));
    }
    event
}

fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(theme::heading(ui.ctx(), 30.0)).strong().color(TEXT));
}

fn subtitle(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(15.0).color(TEXT_DIM));
}

fn label(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(text).font(theme::subheading(ui.ctx(), 15.0)).strong().color(TEXT));
}

fn welcome(ui: &mut Ui, s: &mut AppSettings) {
    title(ui, tr("Welcome to mochy!"));
    subtitle(ui, tr("A way to listen and own your music, differently."));
    ui.add_space(12.0);
    label(ui, tr("Language"));
    ui.horizontal(|ui| {
        // Options stay in their own language.
        for (l, name) in [(Language::En, "English"), (Language::Vi, "Tiếng Việt")] {
            if widgets::pill(ui, name, s.appearance.language == l).clicked() {
                s.appearance.language = l;
            }
        }
    });
}

fn look(ui: &mut Ui, s: &mut AppSettings, accent: Color32) {
    title(ui, tr("Make it yours"));
    subtitle(ui, tr("Pick a colour and a font. You can change them anytime in Settings."));
    ui.add_space(8.0);
    label(ui, tr("Accent colour"));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        if widgets::pill(ui, tr("From artwork"), s.appearance.dynamic_theme).clicked() {
            s.appearance.dynamic_theme = true;
        }
        for c in ACCENTS {
            let col = Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
            let sel = !s.appearance.dynamic_theme && s.appearance.selected_theme_color == Some(c);
            let (r, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), egui::Sense::click());
            ui.painter().circle_filled(r.center(), 12.0, col);
            if sel {
                ui.painter().circle_stroke(r.center(), 14.0, egui::Stroke::new(2.0, Color32::WHITE));
            } else if resp.hovered() {
                ui.painter().circle_stroke(r.center(), 14.0, egui::Stroke::new(1.0, accent));
            }
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                s.appearance.dynamic_theme = false;
                s.appearance.selected_theme_color = Some(c);
            }
        }
    });
    ui.checkbox(&mut s.appearance.pure_black, tr("Pure black background"));
    label(ui, tr("Font"));
    ui.horizontal_wrapped(|ui| {
        let current = s.fonts.global.font_id.clone();
        for o in fonts::options(&s.fonts).into_iter().filter(|o| o.kind == FontKind::Builtin) {
            let font = FontId::new(15.0, theme::family(ui.ctx(), &fonts::option_family(&o.id)));
            if ui.selectable_label(current == o.id, RichText::new(&o.name).font(font)).clicked() {
                *s.fonts.role_mut(FontRole::Global) = RoleFont::with_id(&o.id);
            }
        }
    });
}

fn choice(ui: &mut Ui, head: &str, desc: &str, enabled: bool) -> bool {
    let mut clicked = false;
    egui::Frame::new().fill(widgets::SURFACE_2).corner_radius(14).inner_margin(14).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let r = ui
            .add_enabled_ui(enabled, |ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(head).size(16.0).strong().color(TEXT));
                    ui.label(RichText::new(desc).size(12.5).color(TEXT_DIM));
                })
            })
            .response;
        let r = ui.interact(r.rect.union(ui.min_rect()), ui.scope_id().with(head), egui::Sense::click());
        clicked = enabled && r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
    });
    clicked
}

fn import(ui: &mut Ui) -> Option<SetupEvent> {
    title(ui, tr("Importing music"));
    subtitle(
        ui,
        tr("Do you want to import music from other platforms like Spotify, Apple Music, Tidal or SoundCloud, or sync your data with YouTube Music?"),
    );
    ui.add_space(6.0);
    let mut ev = None;
    let signed_in = crate::account::signed_in();
    let head = if signed_in { tr("Signed in to YouTube Music") } else { tr("Sign in to YouTube Music") };
    if choice(ui, head, tr("Liked music and playlists · also supports sync"), !signed_in) {
        if cfg!(windows) {
            crate::account::start_sign_in();
        } else {
            ev = Some(SetupEvent::OpenSettings("YouTube"));
        }
    }
    if choice(ui, tr("Import playlists"), tr("Spotify, Apple Music, YouTube, Deezer or SoundCloud links, or a playlist .csv"), true) {
        ev = Some(SetupEvent::OpenSettings("import"));
    }
    ui.label(RichText::new(tr("You can do this later in Settings too.")).size(12.0).color(TEXT_DIM));
    ev
}

fn last_one(ui: &mut Ui, s: &mut AppSettings) {
    title(ui, tr("Last one"));
    subtitle(ui, tr("Disable anything that you don't like"));
    ui.add_space(6.0);
    let mut smart = s.playback.transition_mode != TransitionMode::Off;
    toggle_row(ui, &mut smart, tr("Auto Crossfade"), tr("Automatically crossfades, analysing the pitch, tempo and more to pick the perfect moment"));
    if smart != (s.playback.transition_mode != TransitionMode::Off) {
        s.playback.transition_mode = if smart { TransitionMode::Crossmix } else { TransitionMode::Off };
    }
    toggle_row(ui, &mut s.misc.run_in_background, tr("Run in background"), tr("Closing the window keeps the music playing"));
    toggle_row(ui, &mut s.updates.auto_check, tr("Check for updates"), tr("Automatically check for updates on startup"));
}

fn toggle_row(ui: &mut Ui, on: &mut bool, head: &str, desc: &str) {
    egui::Frame::new().fill(widgets::SURFACE_2).corner_radius(14).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.checkbox(on, "");
            ui.vertical(|ui| {
                ui.label(RichText::new(head).size(15.0).strong().color(TEXT));
                ui.label(RichText::new(desc).size(12.5).color(TEXT_DIM));
            });
        });
    });
}

fn done(ui: &mut Ui) {
    title(ui, tr("Hello!"));
    subtitle(ui, tr("welcome to mochy!"));
    ui.add_space(6.0);
    ui.label(RichText::new(tr("You're good to go")).size(16.0).color(TEXT));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_first_runs_see_it() {
        let mut s = AppSettings::default();
        init(&mut s, false);
        assert!(!is_open(&s));
        init(&mut s, true);
        // (No MOCHY_SHOTS in tests.)
        assert!(is_open(&s));
        finish(&mut s);
        assert!(!is_open(&s));
    }

    #[test]
    fn steps_walk_forward_and_back() {
        assert_eq!(Step::Welcome.next(), Step::Look);
        assert_eq!(Step::LastOne.next(), Step::Done);
        assert_eq!(Step::Done.next(), Step::Done);
        assert_eq!(Step::Welcome.back(), Step::Welcome);
        assert_eq!(Step::Import.back(), Step::Look);
    }

    #[test]
    fn every_step_draws_and_skip_finishes() {
        let ctx = egui::Context::default();
        let mut s = AppSettings::default();
        s.onboarding.completed = false;
        let id = Id::unique("mochy_onboarding_step");
        for st in Step::ALL {
            ctx.data_mut(|d| d.insert_temp(id, st));
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let _ = show(ui.ctx(), &mut s);
            });
            out.textures_delta.clear();
        }
        assert!(is_open(&s));
        finish(&mut s);
        assert!(s.onboarding.completed);
    }
}
