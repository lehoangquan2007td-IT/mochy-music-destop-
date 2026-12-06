//! Built-in looks (Settings → Modules → "Look & Glass modules"), ported from
//! the Mochy-Music-Desktop (Tauri) app's built-in look modules
//! (`src/modules.rs`): Liquid Glass, OLED Obsidian, Sakura Mist and Cyber
//! Indigo. There they are CSS; here each one is a set of overrides that the
//! panels, settings cards, bubbles and switches read through [`current`].
//!
//! Several can be on at once, as in the Tauri app; later ones in the list win
//! where they set the same thing (e.g. the accent).

use std::sync::Mutex;

use egui::{Color32, CornerRadius, Frame, Rect, Response, Stroke, Ui, vec2};
use mochy_core::settings::AppSettings;

/// One built-in look as shown in its row.
pub struct Builtin {
    pub id: &'static str,
    pub name: &'static str,
    pub author: &'static str,
    pub version: &'static str,
    pub description: &'static str,
    /// The three colour pills of its row.
    pub preview: [u32; 3],
}

pub const BUILTINS: [Builtin; 4] = [
    Builtin {
        id: "builtin-liquid-glass",
        name: "Liquid Glass",
        author: "Mochy Team",
        version: "8.5.1",
        description: "Refractive frosted glass edges, specular rim highlights, and translucent floating bars.",
        preview: [0x93C5FD, 0xC4B5FD, 0x1E1B4B],
    },
    Builtin {
        id: "builtin-oled-obsidian",
        name: "OLED Obsidian",
        author: "Mochy Team",
        version: "8.5.1",
        description: "Pure #000000 ink-black surfaces with crisp hairline borders for high-contrast displays.",
        preview: [0x000000, 0x18181B, 0xFFFFFF],
    },
    Builtin {
        id: "builtin-sakura-mist",
        name: "Sakura Mist",
        author: "Mochy Community",
        version: "1.2.0",
        description: "Soft cherry-blossom rose accents, rosy glow highlights, and velvety plum surfaces.",
        preview: [0xFF8FAB, 0xFB6F92, 0x2B1220],
    },
    Builtin {
        id: "builtin-cyber-indigo",
        name: "Cyber Indigo",
        author: "Mochy Community",
        version: "1.0.4",
        description: "Electric cyan-indigo audio glow with crisp neon active indicators.",
        preview: [0x38BDF8, 0x818CF8, 0x0F172A],
    },
];

/// What the looks that are on change, merged.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    /// Pure black page, sidebar, panels and bars (OLED Obsidian).
    pub black: bool,
    /// Settings cards / bubbles fill and their hairline border.
    pub card: Option<Color32>,
    pub card_border: Option<Color32>,
    /// Frosted glass cards and bars: translucent gradient, light rim, deep shadow (Liquid Glass).
    pub glass: bool,
    /// Accent colour, and a second one for gradients on switches (Sakura / Cyber).
    pub accent: Option<Color32>,
    pub accent2: Option<Color32>,
    /// Sidebar (and side panel) top → bottom gradient (Sakura Mist).
    pub sidebar: Option<(Color32, Color32)>,
}

fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

impl Look {
    /// The merge of the looks whose ids are in `on`, in [`BUILTINS`] order.
    pub fn from_ids(on: &[String]) -> Look {
        let mut l = Look::default();
        for b in BUILTINS.iter().filter(|b| on.iter().any(|x| x == b.id)) {
            match b.id {
                "builtin-liquid-glass" => l.glass = true,
                "builtin-oled-obsidian" => {
                    l.black = true;
                    l.card = Some(rgb(0x0A0A0C));
                    l.card_border = Some(Color32::from_white_alpha(28));
                }
                "builtin-sakura-mist" => {
                    l.accent = Some(rgb(0xFF8FAB));
                    l.accent2 = Some(rgb(0xFB6F92));
                    l.sidebar = Some((Color32::from_rgb(36, 16, 28), Color32::from_rgb(14, 8, 14)));
                }
                "builtin-cyber-indigo" => {
                    l.accent = Some(rgb(0x38BDF8));
                    l.accent2 = Some(rgb(0x818CF8));
                }
                _ => {}
            }
        }
        l
    }

    #[cfg(test)]
    pub fn is_plain(&self) -> bool {
        *self == Look::default()
    }
}

static CURRENT: Mutex<Look> = Mutex::new(Look { black: false, card: None, card_border: None, glass: false, accent: None, accent2: None, sidebar: None });

/// Recompute from the settings (once per frame, before drawing).
pub fn update(s: &AppSettings) {
    let mut l = Look::from_ids(&s.appearance.looks);
    // Debug screenshots: `MOCHY_SHOTS_LOOKS=builtin-oled-obsidian,…` forces looks on.
    if cfg!(debug_assertions)
        && let Ok(v) = std::env::var("MOCHY_SHOTS_LOOKS")
    {
        l = Look::from_ids(&v.split(',').map(|x| x.trim().to_string()).collect::<Vec<_>>());
    }
    if let Ok(mut c) = CURRENT.lock() {
        *c = l;
    }
}

pub fn current() -> Look {
    CURRENT.lock().map(|c| *c).unwrap_or_default()
}

/// The fill of a settings card / bubble (`default` when no look changes it).
pub fn card_fill(default: Color32) -> Color32 {
    let l = current();
    if l.glass {
        // translucent so the page's colour (or the art backdrop) shows through
        Color32::from_rgba_unmultiplied(24, 26, 35, 200)
    } else {
        l.card.unwrap_or(default)
    }
}

/// A settings card frame dressed by the looks that are on.
pub fn card_frame(default_fill: Color32, radius: u8) -> Frame {
    let l = current();
    let mut f = Frame::new().fill(card_fill(default_fill)).corner_radius(radius);
    if l.glass {
        f = f
            .stroke(Stroke::new(1.0, Color32::from_white_alpha(40)))
            .shadow(egui::epaint::Shadow { offset: [0, 14], blur: 36, spread: 0, color: Color32::from_black_alpha(150) });
    } else if let Some(b) = l.card_border {
        f = f.stroke(Stroke::new(1.0, b));
    }
    f
}

/// After a card is drawn: Liquid Glass's lit rim along its top edge.
pub fn card_finish(ui: &Ui, rect: Rect, radius: f32) {
    if current().glass {
        rim(ui, rect, radius);
    }
}

/// The specular rim: a light line just inside the top edge, fading at the corners.
pub fn rim(ui: &Ui, rect: Rect, radius: f32) {
    let y = rect.top() + 1.0;
    let x0 = rect.left() + radius * 0.8;
    let x1 = rect.right() - radius * 0.8;
    if x1 <= x0 {
        return;
    }
    let mut mesh = egui::Mesh::default();
    let mid = (x0 + x1) / 2.0;
    let hi = Color32::from_white_alpha(56);
    for (x, c) in [(x0, Color32::TRANSPARENT), (mid, hi), (x1, Color32::TRANSPARENT)] {
        mesh.colored_vertex(egui::pos2(x, y - 0.6), c);
        mesh.colored_vertex(egui::pos2(x, y + 0.6), c);
    }
    for i in 0..2u32 {
        let b = i * 2;
        mesh.add_triangle(b, b + 1, b + 2);
        mesh.add_triangle(b + 1, b + 3, b + 2);
    }
    ui.painter().add(mesh);
}

/// A vertical two-colour gradient over `rect` (sidebar backgrounds).
pub fn vertical_gradient(ui: &Ui, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    ui.painter().add(mesh);
}

/// A horizontal two-colour gradient pill (switch tracks with Cyber Indigo / Sakura Mist).
pub fn gradient_pill(ui: &Ui, rect: Rect, left: Color32, right: Color32) {
    // a rounded track: the gradient body plus a cap of each colour
    let r = rect.height() / 2.0;
    ui.painter().circle_filled(egui::pos2(rect.left() + r, rect.center().y), r, left);
    ui.painter().circle_filled(egui::pos2(rect.right() - r, rect.center().y), r, right);
    let body = Rect::from_min_max(egui::pos2(rect.left() + r, rect.top()), egui::pos2(rect.right() - r, rect.bottom()));
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(body.left_top(), left);
    mesh.colored_vertex(body.right_top(), right);
    mesh.colored_vertex(body.left_bottom(), left);
    mesh.colored_vertex(body.right_bottom(), right);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    ui.painter().add(mesh);
}

/// Settings → Modules: the built-in looks, one row each (colour pills, name,
/// version, description, author, switch). `true` when one was switched.
pub fn modules_section(ui: &mut Ui, s: &mut AppSettings) -> bool {
    use crate::ui::i18n::tr;
    use crate::widgets::{TEXT, TEXT_DIM};
    let mut changed = false;
    crate::ui::settings_search::group_with_keywords(ui, tr("Look & Glass modules"), "liquid glass oled obsidian sakura mist cyber indigo theme look", |ui| {
        ui.label(egui::RichText::new(tr("Built-in looks. Turn one or more on; your own settings come back when you turn them off.")).size(12.5).color(TEXT_DIM));
        ui.add_space(4.0);
        for b in &BUILTINS {
            let mut on = s.appearance.looks.iter().any(|x| x == b.id);
            let row = Frame::new().fill(Color32::from_white_alpha(6)).corner_radius(CornerRadius::same(18)).inner_margin(14).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    // three colour pills
                    let (pills, _) = ui.allocate_exact_size(vec2(66.0, 40.0), egui::Sense::hover());
                    for (i, c) in b.preview.iter().enumerate() {
                        let r = Rect::from_min_size(pills.min + vec2(i as f32 * 22.0, 0.0), vec2(16.0, 40.0));
                        ui.painter().rect_filled(r, 8.0, rgb(*c));
                        if *c == 0 {
                            ui.painter().rect_stroke(r, 8.0, Stroke::new(1.0, Color32::from_white_alpha(30)), egui::StrokeKind::Inside);
                        }
                    }
                    ui.add_space(10.0);
                    let text_w = (ui.available_width() - 60.0).max(120.0);
                    ui.vertical(|ui| {
                        ui.set_width(text_w);
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(b.name).font(crate::ui::theme::subheading(ui.ctx(), 16.0)).strong().color(TEXT));
                            ui.label(egui::RichText::new(format!("v{}", b.version)).size(12.0).color(TEXT_DIM));
                        });
                        ui.label(egui::RichText::new(tr(b.description)).size(12.5).color(TEXT_DIM));
                        ui.label(egui::RichText::new(format!("{} {}", tr("by"), b.author)).size(11.5).color(crate::widgets::TEXT_FAINT));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(44.0, 26.0), egui::Sense::hover());
                        let resp: Response = crate::ui::controls::switch_at(ui, egui::Id::unique(("look_switch", b.id)), r, &mut on);
                        if resp.changed() {
                            if on {
                                s.appearance.looks.push(b.id.to_string());
                            } else {
                                s.appearance.looks.retain(|x| x != b.id);
                            }
                            changed = true;
                        }
                    });
                });
            });
            let _ = row;
            ui.add_space(2.0);
        }
    });
    if changed {
        update(s);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_on_is_plain() {
        assert!(Look::from_ids(&[]).is_plain());
        assert!(Look::from_ids(&["unknown".into()]).is_plain());
    }

    #[test]
    fn looks_merge_and_later_accent_wins() {
        let l = Look::from_ids(&["builtin-cyber-indigo".into(), "builtin-sakura-mist".into(), "builtin-oled-obsidian".into()]);
        assert!(l.black && l.card.is_some());
        // BUILTINS order (Sakura before Cyber), not the order they were switched on
        assert_eq!(l.accent, Some(rgb(0x38BDF8)));
        assert!(l.sidebar.is_some());
        assert!(Look::from_ids(&["builtin-liquid-glass".into()]).glass);
    }
}
