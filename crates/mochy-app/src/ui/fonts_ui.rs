//! Settings → Font (port of Android `CustomisationFont` + the multi-role
//! `FontCustomizerSheet`): pick a role (Heading / Sub heading / Global),
//! pick its font from the built-ins or imported fonts (each drawn in its own
//! font), toggle Light / Bold / Italic where the font has them, import a
//! .ttf / .otf, and see a live preview.

use egui::{Color32, FontId, Id, RichText, Ui};
use mochy_core::fonts::{FOLLOW_GLOBAL, FontRole, RoleWeight};
use mochy_core::settings::AppSettings;

use crate::ui::fonts::{self, FontError, FontKind};
use crate::ui::i18n::tr;
use crate::ui::{settings_search, theme};
use crate::widgets::{self, TEXT, TEXT_DIM};

const ERROR: Color32 = Color32::from_rgb(0xFF, 0x8A, 0x8A);

pub fn role_name(r: FontRole) -> &'static str {
    tr(match r {
        FontRole::Heading => "Heading",
        FontRole::Subheading => "Sub heading",
        FontRole::Global => "Global",
    })
}

fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(12.0).color(TEXT_DIM));
}

fn error_text(e: FontError) -> &'static str {
    tr(match e {
        FontError::InvalidFont => "This file isn't a supported font. Choose a .ttf or .otf file.",
        FontError::TooLarge => "The font exceeds the 32 MB limit.",
        FontError::Storage => "Couldn't open the file picker or save the font setting.",
    })
}

/// Settings → Font (one call from `pages/settings.rs`).
pub fn settings_section(ui: &mut Ui, s: &mut AppSettings) {
    settings_search::group_with_keywords(
        ui,
        tr("Font"),
        "font typeface ttf otf import heading subheading global bold italic light phông chữ kiểu chữ",
        |ui| body(ui, s),
    );
}

fn body(ui: &mut Ui, s: &mut AppSettings) {
    let ctx = ui.ctx().clone();
    let role_key = Id::unique("mochy_font_role");
    let mut role: FontRole = ctx.data(|d| d.get_temp(role_key)).unwrap_or_default();

    ui.horizontal(|ui| {
        for r in FontRole::ALL {
            if widgets::pill(ui, role_name(r), r == role).clicked() {
                role = r;
            }
        }
    });
    ctx.data_mut(|d| d.insert_temp(role_key, role));

    let opts = fonts::options(&s.fonts);
    let name_of = |id: &str| opts.iter().find(|o| o.id == id).map(|o| o.name.clone()).unwrap_or_else(|| "Inter".into());
    let global_name = name_of(&s.fonts.global.font_id);
    let customised = FontRole::ALL.iter().filter(|r| **r != FontRole::Global).any(|r| !s.fonts.role(*r).is_default_for(*r));
    hint(ui, &if customised { format!("{global_name} · {}", tr("custom roles")) } else { global_name.clone() });

    // ---- font list -------------------------------------------------------
    let current = s.fonts.role(role).font_id.clone();
    let mut pick: Option<String> = None;
    let mut delete: Option<String> = None;
    egui::Frame::new().fill(widgets::SURFACE_2).corner_radius(10).inner_margin(6).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 2.0;
        if role != FontRole::Global {
            let label = format!("{} · {global_name}", tr("Same as Global"));
            let sel = current == FOLLOW_GLOBAL;
            if ui.selectable_label(sel, RichText::new(label).size(15.0)).clicked() && !sel {
                pick = Some(FOLLOW_GLOBAL.into());
            }
        }
        for o in &opts {
            ui.horizontal(|ui| {
                let sel = current == o.id;
                let font = FontId::new(16.0, theme::family(ui.ctx(), &fonts::option_family(&o.id)));
                if ui.selectable_label(sel, RichText::new(&o.name).font(font)).clicked() && !sel {
                    pick = Some(o.id.clone());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if o.kind != FontKind::Builtin && ui.small_button(tr("Delete")).clicked() {
                        delete = Some(o.id.clone());
                    }
                    let kind = match o.kind {
                        FontKind::Builtin => tr("Built-in"),
                        FontKind::Custom => tr("Custom"),
                        FontKind::Variable => tr("Variable"),
                    };
                    let styles = if o.caps.has_any_style() { String::new() } else { format!(" · {}", tr("Regular only")) };
                    ui.label(RichText::new(format!("{kind}{styles}")).size(12.0).color(TEXT_DIM));
                });
            });
        }
    });
    if let Some(id) = pick {
        let r = s.fonts.role_mut(role);
        r.font_id = id;
        r.weight = RoleWeight::Auto;
        r.italic = None;
        s.fonts.sanitize(fonts::builtin_caps);
    }
    if let Some(id) = delete {
        s.fonts.remove_custom(&id);
    }

    // ---- styles ------------------------------------------------------------
    let eff = s.fonts.effective_font_id(role).to_owned();
    let caps = s.fonts.custom(&eff).map(|f| f.capabilities()).or_else(|| fonts::builtin_caps(&eff)).unwrap_or_default();
    let follows = role != FontRole::Global && s.fonts.role(role).font_id == FOLLOW_GLOBAL;
    ui.horizontal(|ui| {
        ui.label(tr("Style"));
        let weight = s.fonts.role(role).weight;
        if caps.light && ui.selectable_label(weight == RoleWeight::Light, tr("Light")).clicked() {
            s.fonts.role_mut(role).weight = if weight == RoleWeight::Light { RoleWeight::Auto } else { RoleWeight::Light };
        }
        if caps.bold && ui.selectable_label(weight == RoleWeight::Bold, RichText::new(tr("Bold")).strong()).clicked() {
            s.fonts.role_mut(role).weight = if weight == RoleWeight::Bold { RoleWeight::Auto } else { RoleWeight::Bold };
        }
        if caps.italic {
            let on = s.fonts.effective_italic(role);
            if ui.selectable_label(on, RichText::new(tr("Italic")).italics()).clicked() {
                s.fonts.role_mut(role).italic = if on {
                    if follows { Some(false) } else { None }
                } else {
                    Some(true)
                };
            }
        }
        if !caps.has_any_style() {
            ui.label(RichText::new(tr("Regular only")).color(TEXT_DIM));
        }
    });

    // ---- import / reset ------------------------------------------------------
    ui.horizontal(|ui| {
        let busy = fonts::importing();
        if ui.add_enabled(!busy, egui::Button::new(tr("Import font"))).clicked() {
            fonts::start_import(&ctx, role);
        }
        if busy {
            ui.spinner();
        }
        if !s.fonts.role(role).is_default_for(role) && ui.button(tr("Reset to default")).clicked() {
            *s.fonts.role_mut(role) = if role == FontRole::Global {
                mochy_core::fonts::RoleFont::with_id(mochy_core::fonts::BUILTIN_INTER)
            } else {
                mochy_core::fonts::RoleFont::default()
            };
        }
    });
    hint(ui, tr("Choose a .ttf or .otf file up to 32 MB."));
    if let Some(e) = fonts::last_error() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(error_text(e)).color(ERROR));
            if ui.small_button("✕").clicked() {
                fonts::clear_error();
            }
        });
    }
    if fonts::missing_notice() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("The imported font is unavailable on this device. Import a font to use it again.")).color(ERROR));
            if ui.small_button("✕").clicked() {
                fonts::dismiss_missing_notice();
            }
        });
    }

    // ---- preview ---------------------------------------------------------------
    egui::Frame::new().fill(theme::STAGE).corner_radius(12).inner_margin(14).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.label(RichText::new(tr("Hello")).font(theme::heading(ui.ctx(), 30.0)).color(TEXT));
        ui.label(RichText::new(tr("Recently played")).font(theme::subheading(ui.ctx(), 18.0)).color(TEXT));
        ui.add_space(4.0);
        for (i, (title, artist)) in [("Midnight Echoes", "Mochy Mix"), ("Velvet Horizon", "Night Drive"), ("Soft Static", "Lo-Fi Sessions")]
            .into_iter()
            .enumerate()
        {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
                let shade = [0x5A, 0x46, 0x34][i];
                ui.painter().rect_filled(r, 6, Color32::from_rgb(shade, shade / 2 + 20, 0x70));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new(title).size(14.0).color(TEXT));
                    ui.label(RichText::new(artist).size(12.0).color(TEXT_DIM));
                });
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_draws_and_picks_nothing_by_itself() {
        let ctx = egui::Context::default();
        let mut s = AppSettings::default();
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| settings_section(ui, &mut s));
            out.textures_delta.clear();
        }
        assert_eq!(s.fonts, mochy_core::fonts::FontSettings::default());
    }
}
