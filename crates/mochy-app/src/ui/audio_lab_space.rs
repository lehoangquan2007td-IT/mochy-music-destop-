//! Audio Lab → 3D Sims, 8D Audio and Liveprog (ports of Android
//! `ui/screens/audiolab/stage/*`, `EightDAudioCard.kt` and
//! `mixer/LiveprogEditorScreen.kt`). Cards on the Audio FX page in the same
//! look as the other effect cards; "Open the room" leads to the 3D Sims page
//! (a top-down room you drag the parts around in, plus the exact controls).

use egui::{Align, Align2, Color32, CornerRadius, FontId, Layout, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, pos2, vec2};
use mochy_audio::dsp::lab_extras::{self, eel2};
use mochy_core::lab_extras::{EightDSettings, LiveprogSettings};
use mochy_core::settings::AudioLab;
use mochy_core::stage::{COPIES, PRESETS, StageBox, StageObject, StageSettings, StageSource, StageSpeakers, StageWalls};

use super::kit::{self, alpha, white};
use super::{card, chip, dot_chip, percent_row, section_label, segmented, slider_row, theme, toggle_row};
use crate::ui::i18n::tr;

/// What the room page has picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pick {
    Object(u32),
    Listener,
}

/// UI-only state for these cards and the room page.
#[derive(Default)]
pub struct SpaceState {
    room_open: bool,
    pick: Option<Pick>,
    dragging: Option<Pick>,
    orbit: f32,
    levels: [f32; 6],
    lp_init: bool,
    lp_text: String,
    lp_name: String,
    lp_verdict: Option<Result<(), String>>,
    lp_console: String,
    lp_message: Option<String>,
}

impl SpaceState {
    /// `MOCHY_SHOTS_LAB_TAB=stage` opens the room (screenshots).
    pub fn from_env() -> Self {
        let stage = matches!(std::env::var("MOCHY_SHOTS_LAB_TAB").unwrap_or_default().as_str(), "stage" | "3d");
        SpaceState { room_open: stage, ..Default::default() }
    }

    pub fn room_open(&self) -> bool {
        self.room_open
    }

    pub fn set_room_open(&mut self, open: bool) {
        self.room_open = open;
    }
}

/// Android `StageScene.sourceColor`.
fn source_color(s: StageSource) -> Color32 {
    match s {
        StageSource::Vocal => Color32::from_rgb(0xF2, 0xD4, 0x6B),
        StageSource::Center => Color32::from_rgb(0xF2, 0xA4, 0x6B),
        StageSource::Left => Color32::from_rgb(0x6B, 0xBA, 0xF2),
        StageSource::Right => Color32::from_rgb(0xF2, 0x8B, 0xA8),
        StageSource::Ambience => Color32::from_rgb(0x6B, 0xD9, 0xC4),
        StageSource::Sub => Color32::from_rgb(0xB9, 0x8C, 0xF2),
    }
}

fn source_name(s: StageSource) -> &'static str {
    tr(s.name())
}

/// "Vocal", "Vocal 2", … in list order (Android `labelsOf`).
fn labels(objects: &[StageObject]) -> Vec<String> {
    let mut seen = [0usize; 6];
    objects
        .iter()
        .map(|o| {
            seen[o.source.index()] += 1;
            let n = seen[o.source.index()];
            if n == 1 { source_name(o.source).to_string() } else { format!("{} {n}", source_name(o.source)) }
        })
        .collect()
}

fn preset_name(id: &str) -> &'static str {
    tr(PRESETS.iter().find(|p| p.0 == id).map_or("Custom", |p| p.1))
}

/// The picture stage on top of an effect card (same look as Audio FX's cards).
fn picture_card(ui: &mut Ui, picture: impl FnOnce(&Painter, Rect), body: impl FnOnce(&mut Ui)) {
    card(ui, |ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 132.0), Sense::hover());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, CornerRadius::same(18), theme::STAGE);
        p.rect_stroke(rect, CornerRadius::same(18), Stroke::new(1.0, theme::STAGE_LINE), egui::StrokeKind::Inside);
        picture(&p, rect);
        ui.add_space(4.0);
        body(ui);
    });
}

fn panel(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new().fill(theme::ROW).corner_radius(CornerRadius::same(14)).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).small().color(theme::TEXT_SECONDARY));
}

fn folded(ui: &mut Ui, id: &str, expanded: bool, add: impl FnOnce(&mut Ui)) {
    let open = ui.ctx().animate_bool_with_time(ui.scope_id().with(("space_open", id)), expanded, 0.2);
    if open > 0.01 {
        ui.scope(|ui| {
            ui.multiply_opacity(open);
            add(ui);
        });
    }
}

fn link_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(Color32::WHITE)).fill(theme::PILL_CHIP).corner_radius(CornerRadius::same(12)))
}

// ---------------------------------------------------------------------------
// Audio FX cards
// ---------------------------------------------------------------------------

/// The 3D Sims, 8D Audio and Liveprog cards under the other effects.
/// Returns true when "Open the room" was clicked.
pub fn fx_cards(ui: &mut Ui, lab: &mut AudioLab, st: &mut SpaceState, accent: Color32, dt: f32) -> bool {
    let mut open = false;
    let live = lab_extras::stage_levels();
    for (shown, l) in st.levels.iter_mut().zip(live) {
        *shown = if l > *shown { l } else { *shown + (l - *shown) * (dt * 6.0).min(1.0) };
    }
    if ui.available_width() >= 760.0 {
        ui.columns(2, |cols| {
            open = stage_card(&mut cols[0], lab, st, accent);
            eight_d_card(&mut cols[1], &mut lab.eight_d, st, accent, dt);
        });
    } else {
        open = stage_card(ui, lab, st, accent);
        eight_d_card(ui, &mut lab.eight_d, st, accent, dt);
    }
    liveprog_card(ui, &mut lab.liveprog, st, accent);
    open
}

fn stage_card(ui: &mut Ui, lab: &mut AudioLab, st: &SpaceState, accent: Color32) -> bool {
    let mut open = false;
    let on = ui.ctx().animate_bool_with_time(ui.scope_id().with("stage_on"), lab.stage.enabled, 0.4);
    let stage = lab.stage.clone();
    let levels = st.levels;
    picture_card(
        ui,
        |p, rect| {
            let inner = rect.shrink2(vec2(rect.width() * 0.2, 14.0));
            room_sketch(p, inner, &stage, &levels, on);
        },
        |ui| {
            toggle_row(ui, tr("3D Sims"), Some(tr("Pulls the song apart and places each part around you in a room you shape.")), &mut lab.stage.enabled, accent);
            ui.horizontal(|ui| {
                if link_button(ui, tr("Open the room")).clicked() {
                    open = true;
                }
                let preset = lab.stage.preset_id.as_deref().map_or(tr("Custom"), preset_name);
                ui.label(RichText::new(preset).small().color(theme::TEXT_SECONDARY));
            });
            if lab.stage.enabled && (lab.spatial.crossfeed_enabled || lab.spatial.virtual_speakers) {
                note(ui, tr("3D Sims is on, so it places the sound instead."));
            }
        },
    );
    open
}

/// The room from above, its dots sized by how loud each part is.
fn room_sketch(p: &Painter, rect: Rect, s: &StageSettings, levels: &[f32; 6], on: f32) {
    let b = s.room_box();
    let scale = (rect.width() / b.width).min(rect.height() / b.depth);
    let room = Rect::from_center_size(rect.center(), vec2(b.width * scale, b.depth * scale));
    p.rect_stroke(room, CornerRadius::same(6), Stroke::new(1.0, white(0.18 + 0.2 * on)), egui::StrokeKind::Middle);
    let at = |x: f32, z: f32| pos2(room.center().x + x * room.width() / 2.0, room.center().y - z * room.height() / 2.0);
    for o in &s.objects {
        let lvl = levels[o.source.index()];
        let c = at(o.x, o.z);
        let col = source_color(o.source);
        let a = if o.muted { 0.25 } else { 0.45 + 0.55 * on };
        if on > 0.0 && lvl > 0.0 {
            p.circle_filled(c, 4.0 + 10.0 * lvl, alpha(col, 0.18 * on));
        }
        p.circle_filled(c, 4.0, alpha(col, a));
    }
    let you = at(s.listener.x, s.listener.z);
    p.circle_filled(you, 4.5, white(0.6 + 0.4 * on));
    let yaw = s.listener.yaw.to_radians();
    p.line_segment([you, you + vec2(yaw.sin(), -yaw.cos()) * 12.0], Stroke::new(1.5, white(0.6 + 0.4 * on)));
}

fn eight_d_card(ui: &mut Ui, e: &mut EightDSettings, st: &mut SpaceState, accent: Color32, dt: f32) {
    if e.enabled {
        st.orbit = (st.orbit + dt * e.rotation_speed_hz) % 1.0;
    } else {
        st.orbit = 0.0;
    }
    let on = ui.ctx().animate_bool_with_time(ui.scope_id().with("eight_on"), e.enabled, 0.4);
    let (angle, depth) = (st.orbit, e.depth);
    picture_card(
        ui,
        |p, rect| orbit_picture(p, rect, angle, depth, on),
        |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(tr("8D Audio")).color(Color32::WHITE));
                    ui.label(RichText::new(tr("Rotating spatial sound that moves around you")).small().color(theme::TEXT_SECONDARY));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    super::toggle(ui, &mut e.enabled, accent);
                    if ui.small_button("↺").on_hover_text(tr("Reset 8D Audio settings")).clicked() {
                        *e = EightDSettings { enabled: e.enabled, ..EightDSettings::default() };
                    }
                });
            });
            folded(ui, "eight_d", e.enabled, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    for (name, preset) in
                        [("Chill", EightDSettings::CHILL), ("Balanced", EightDSettings::BALANCED), ("Extreme", EightDSettings::EXTREME)]
                    {
                        if chip(ui, tr(name), e.matches(&preset), accent).clicked() {
                            *e = preset;
                        }
                    }
                });
                panel(ui, |ui| {
                    if slider_row(ui, tr("Rotation speed"), &mut e.rotation_speed_hz, 0.05..=0.5, " Hz", 2, false).changed() {
                        e.rotation_speed_hz = (e.rotation_speed_hz * 20.0).round() / 20.0;
                    }
                    note(ui, &tr("~{s}s per turn").replace("{s}", &format!("{:.1}", 1.0 / e.rotation_speed_hz.max(0.05))));
                    percent_row(ui, tr("Spatial depth"), &mut e.depth);
                    percent_row(ui, tr("Room reverb"), &mut e.reverb_level);
                    let space = if e.reverb_level < 0.4 {
                        "Small"
                    } else if e.reverb_level < 0.75 {
                        "Medium"
                    } else {
                        "Large"
                    };
                    note(ui, tr(space));
                });
            });
        },
    );
    *e = e.normalized();
}

/// Rings, a cross and the turning sound around a headphone (Android `OrbitIndicator`).
fn orbit_picture(p: &Painter, rect: Rect, turn: f32, depth: f32, on: f32) {
    let c = rect.center();
    let radius = (rect.width() * 0.34).min(rect.height() * 0.43);
    let line = theme::STAGE_LINE;
    for i in 1..=3 {
        p.circle_stroke(c, radius * i as f32 / 3.0, Stroke::new(1.0, line));
    }
    p.line_segment([c - vec2(radius, 0.0), c + vec2(radius, 0.0)], Stroke::new(1.0, line));
    p.line_segment([c - vec2(0.0, radius), c + vec2(0.0, radius)], Stroke::new(1.0, line));
    let a = (turn * 360.0 - 90.0).to_radians();
    let orbit = radius * (0.25 + depth * 0.75);
    let src = c + vec2(a.cos(), a.sin()) * orbit;
    p.line_segment([c, src], Stroke::new(1.0, white(0.12 + 0.2 * on)));
    p.circle_filled(src, 5.0, white(0.35 + 0.65 * on));
    let head = Rect::from_center_size(c, vec2(radius * 0.9, radius * 0.6));
    kit::headphone_sketch(p, head.translate(vec2(head.width() * 0.75 + 10.0 - head.width() / 2.0 - radius * 0.22, 0.0)), on > 0.5);
}

// ---------------------------------------------------------------------------
// Liveprog
// ---------------------------------------------------------------------------

fn liveprog_card(ui: &mut Ui, lp: &mut LiveprogSettings, st: &mut SpaceState, accent: Color32) {
    if !st.lp_init {
        st.lp_init = true;
        st.lp_text = lp.script.clone();
        st.lp_name = lp.name.clone();
    }
    let console = lab_extras::liveprog_take_console();
    if !console.is_empty() {
        st.lp_console.push_str(&console);
        if st.lp_console.len() > 16 * 1024 {
            let mut cut = st.lp_console.len() - 8 * 1024;
            while !st.lp_console.is_char_boundary(cut) {
                cut += 1;
            }
            st.lp_console.drain(..cut);
        }
    }
    card(ui, |ui| {
        toggle_row(ui, tr("Liveprog"), Some(tr("Run a JamesDSP EEL2 script on the music")), &mut lp.enabled, accent);
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if link_button(ui, tr("Open .eel file…")).clicked() {
                load_script(st, lp);
            }
            if link_button(ui, tr("Export…")).clicked() {
                export_script(st);
            }
            if link_button(ui, tr("Check")).clicked() {
                st.lp_verdict = Some(eel2::check(&st.lp_text).map_err(|e| e.to_string()));
            }
            let dirty = st.lp_text != lp.script || st.lp_name != lp.name;
            if ui.add_enabled(dirty, egui::Button::new(RichText::new(tr("Apply")).color(Color32::WHITE)).fill(accent).corner_radius(CornerRadius::same(12))).clicked() {
                lp.script = st.lp_text.clone();
                lp.name = st.lp_name.trim().to_string();
                if !lp.script.trim().is_empty() {
                    lp.enabled = true;
                }
            }
            if dirty {
                ui.label(RichText::new(tr("Unsaved")).small().color(theme::TEXT_SECONDARY));
            }
        });
        if let Some(m) = &st.lp_message {
            note(ui, m);
        }
        module_scripts(ui, lp, st, accent);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Script name")).color(theme::TEXT_SECONDARY));
            ui.add(egui::TextEdit::singleline(&mut st.lp_name).char_limit(40).desired_width(260.0).hint_text("liveprog"));
        });
        let parsed = eel2::parse(&st.lp_text);
        let knobs_text = match parsed.knobs.len() {
            0 => tr("No knobs").to_string(),
            1 => tr("1 knob").to_string(),
            n => tr("{n} knobs").replace("{n}", &n.to_string()),
        };
        ui.label(RichText::new(knobs_text).small().color(theme::TEXT_SECONDARY));
        code_editor(ui, &mut st.lp_text, &mut st.lp_verdict);
        if let Some(v) = &st.lp_verdict {
            let (text, col) = match v {
                Ok(()) => (tr("OK").to_string(), Color32::from_rgb(0x8F, 0xD9, 0x8B)),
                Err(e) => (tr("Compile error: {e}").replace("{e}", e), Color32::from_rgb(0xF2, 0x8B, 0x8B)),
            };
            ui.label(RichText::new(text).color(col));
        }

        // what the applied script is doing
        let status = lab_extras::liveprog_status();
        if let Some(e) = &status.error {
            ui.label(RichText::new(tr("Compile error: {e}").replace("{e}", e)).color(Color32::from_rgb(0xF2, 0x8B, 0x8B)));
        }
        if let Some(problem) = status.problem {
            ui.horizontal(|ui| {
                let text = match problem {
                    eel2::Problem::TooSlow => tr("Paused (CPU limit)"),
                    eel2::Problem::BadNumbers => tr("Muted invalid output"),
                };
                ui.label(RichText::new(text).color(Color32::from_rgb(0xF2, 0xA4, 0x6B)));
                if link_button(ui, tr("Resume")).clicked() {
                    lab_extras::liveprog_resume();
                }
            });
        }

        // the applied script's knobs
        let applied = eel2::parse(&lp.script);
        if !applied.knobs.is_empty() {
            ui.add_space(4.0);
            section_label(ui, tr("Knobs"));
            panel(ui, |ui| {
                for k in applied.knobs.iter().take(lab_extras::MAX_KNOBS) {
                    let mut v = lp.value_of(&k.variable).unwrap_or(k.default);
                    let changed = if !k.choices.is_empty() {
                        let mut i = (v.round() - k.min).clamp(0.0, (k.choices.len() - 1) as f32) as usize;
                        let mut c = false;
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&k.name).color(theme::TEXT_SECONDARY));
                            for (n, name) in k.choices.iter().enumerate() {
                                if chip(ui, name, n == i, accent).clicked() {
                                    i = n;
                                    c = true;
                                }
                            }
                        });
                        v = k.min + i as f32;
                        c
                    } else {
                        let decimals = match k.step {
                            Some(s) if s >= 1.0 => 0,
                            Some(s) if s >= 0.1 => 1,
                            _ => 2,
                        };
                        let r = knob_row(ui, &k.name, &mut v, k.min..=k.max, decimals);
                        if r.double_clicked() {
                            v = k.default;
                        }
                        r.changed() || r.double_clicked()
                    };
                    if changed {
                        lp.set_value(&k.variable, k.snap(v));
                    }
                }
            });
        }
        if !st.lp_console.is_empty() {
            egui::CollapsingHeader::new(RichText::new(tr("Console")).color(theme::TEXT_SECONDARY)).id_salt("lp_console").show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(140.0).stick_to_bottom(true).show(ui, |ui| {
                    ui.label(RichText::new(&st.lp_console).monospace().size(11.5).color(theme::TEXT_SECONDARY));
                });
                if ui.small_button(tr("Clear")).clicked() {
                    st.lp_console.clear();
                }
            });
        }
        note(ui, tr("Scripts run code made by other people. Mochy leaves out EEL's file, folder, thread and sleep functions, so a script can only work on audio."));
    });
}

/// The Liveprog scripts audio-effect modules bring (Settings → Modules), as
/// chips: one tap loads and runs it; a module script's presets set its knobs.
fn module_scripts(ui: &mut Ui, lp: &mut LiveprogSettings, st: &mut SpaceState, accent: Color32) {
    let scripts = crate::modules::scripts();
    if scripts.is_empty() {
        return;
    }
    ui.add_space(4.0);
    section_label(ui, tr("From modules"));
    ui.horizontal_wrapped(|ui| {
        for s in scripts.iter() {
            let on = lp.script == s.script;
            let mut r = chip(ui, &s.name, on, accent);
            let tip = match &s.description {
                Some(d) => format!("{} · {d}", s.category),
                None => s.category.clone(),
            };
            r = r.on_hover_text(tip);
            if r.clicked() && !on {
                st.lp_verdict = Some(eel2::check(&s.script).map_err(|e| e.to_string()));
                st.lp_text = s.script.clone();
                st.lp_name = s.name.chars().take(40).collect();
                lp.script = s.script.clone();
                lp.name = st.lp_name.clone();
                lp.enabled = true;
                st.lp_message = None;
            }
        }
    });
    if let Some(active) = scripts.iter().find(|s| s.script == lp.script && !s.presets.is_empty()) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr("Presets")).small().color(theme::TEXT_SECONDARY));
            for (name, values) in &active.presets {
                if link_button(ui, name).clicked() {
                    // only the script's own knobs, kept in their range
                    let knobs = eel2::parse(&lp.script).knobs;
                    for (knob, v) in values {
                        if let Some(k) = knobs.iter().find(|k| &k.variable == knob) {
                            lp.set_value(knob, k.snap(v.clamp(k.min, k.max)));
                        }
                    }
                }
            }
        });
    }
}

fn knob_row(ui: &mut Ui, label: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, decimals: usize) -> egui::Response {
    ui.horizontal(|ui| {
        let label_w = 104.0;
        ui.allocate_ui_with_layout(vec2(label_w, 22.0), Layout::left_to_right(Align::Center), |ui| {
            ui.set_width(label_w);
            ui.add(egui::Label::new(RichText::new(label).color(theme::TEXT_SECONDARY)).truncate());
        });
        ui.spacing_mut().slider_width = (ui.available_width() - 86.0).max(60.0);
        ui.add(egui::Slider::new(value, range).fixed_decimals(decimals).clamping(egui::SliderClamping::Always))
    })
    .inner
}

/// The script with line numbers in a gutter (Android `CodeEditor`).
fn code_editor(ui: &mut Ui, text: &mut String, verdict: &mut Option<Result<(), String>>) {
    let lines = text.matches('\n').count() + 1;
    let numbers: String = (1..=lines.max(14)).map(|n| format!("{n}\n")).collect();
    egui::Frame::new().fill(theme::STAGE).corner_radius(CornerRadius::same(16)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::ScrollArea::vertical().id_salt("lp_editor").max_height(420.0).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.add(
                    egui::Label::new(RichText::new(numbers).monospace().size(12.5).color(theme::TEXT_FAINT))
                        .selectable(false),
                );
                let r = ui.add(
                    egui::TextEdit::multiline(text)
                        .code_editor()
                        .font(FontId::monospace(12.5))
                        .frame(egui::Frame::NONE)
                        .desired_rows(14)
                        .desired_width(f32::INFINITY)
                        .hint_text("@sample\nspl0 = spl0;\nspl1 = spl1;"),
                );
                if r.changed() {
                    *verdict = None;
                }
            });
        });
    });
}

fn load_script(st: &mut SpaceState, lp: &mut LiveprogSettings) {
    let Some(path) = rfd::FileDialog::new().set_title(tr("Open .eel file…")).add_filter("EEL2 / Liveprog", &["eel", "txt"]).pick_file() else {
        return;
    };
    match std::fs::read(&path) {
        Ok(bytes) if bytes.len() <= 1024 * 1024 => {
            let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
            let name = path.file_stem().map(|s| s.to_string_lossy().chars().take(40).collect()).unwrap_or_default();
            st.lp_verdict = Some(eel2::check(&text).map_err(|e| e.to_string()));
            st.lp_text = text.clone();
            st.lp_name = name;
            lp.script = text;
            lp.name = st.lp_name.clone();
            lp.enabled = true;
            st.lp_message = None;
        }
        _ => st.lp_message = Some(tr("Couldn't open .eel file").to_string()),
    }
}

fn export_script(st: &mut SpaceState) {
    let name = if st.lp_name.trim().is_empty() { "liveprog".to_string() } else { st.lp_name.trim().to_string() };
    let Some(path) = rfd::FileDialog::new().set_title(tr("Export…")).set_file_name(format!("{name}.eel")).add_filter("EEL2 / Liveprog", &["eel"]).save_file() else {
        return;
    };
    st.lp_message = Some(match std::fs::write(&path, st.lp_text.as_bytes()) {
        Ok(()) => tr("Saved").to_string(),
        Err(e) => e.to_string(),
    });
}

// ---------------------------------------------------------------------------
// The 3D Sims page
// ---------------------------------------------------------------------------

/// The room page. Returns true when "back" was clicked.
pub fn stage_page(ui: &mut Ui, lab: &mut AudioLab, st: &mut SpaceState, accent: Color32, dt: f32) -> bool {
    let live = lab_extras::stage_levels();
    for (shown, l) in st.levels.iter_mut().zip(live) {
        *shown = if l > *shown { l } else { *shown + (l - *shown) * (dt * 6.0).min(1.0) };
    }
    let mut back = false;
    let s = &mut lab.stage;
    if let Some(Pick::Object(id)) = st.pick
        && !s.objects.iter().any(|o| o.id == id)
    {
        st.pick = None;
    }
    if st.pick.is_none() {
        st.pick = s.objects.first().map(|o| Pick::Object(o.id));
    }
    ui.horizontal(|ui| {
        if link_button(ui, &format!("‹ {}", tr("Audio FX"))).clicked() {
            back = true;
        }
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new("3D").font(theme::semibold(ui.ctx(), 34.0)).color(theme::TEXT_SECONDARY));
        ui.label(RichText::new(tr("Sims")).font(theme::bold(ui.ctx(), 56.0)).color(Color32::WHITE));
    });

    card(ui, |ui| room_view(ui, s, st));

    card(ui, |ui| {
        toggle_row(ui, tr("3D Sims"), Some(tr("Vocals, bass and the rest of the mix, each where you put it. Best on headphones.")), &mut s.enabled, accent);
        ui.add_space(6.0);
        source_chips(ui, s, st);
        ui.add_space(6.0);
        match st.pick {
            Some(Pick::Listener) => listener_controls(ui, s),
            Some(Pick::Object(id)) => object_controls(ui, s, id, accent),
            None => {}
        }
    });

    card(ui, |ui| {
        section_label(ui, tr("Rooms"));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (id, name) in PRESETS {
                if chip(ui, tr(name), s.preset_id.as_deref() == Some(id), accent).clicked() {
                    s.apply_preset(id);
                }
            }
        });
    });

    card(ui, |ui| {
        section_label(ui, tr("Room"));
        let walls = StageWalls::ALL.iter().position(|w| *w == s.walls).unwrap_or(1);
        if let Some(i) = segmented(ui, &[tr("Soft"), tr("Wood"), tr("Concrete")], walls) {
            s.walls = StageWalls::ALL[i];
            s.preset_id = None;
        }
        panel(ui, |ui| {
            let before = (s.room_size, s.room_amount);
            percent_row(ui, tr("Size"), &mut s.room_size);
            let b = s.room_box();
            note(ui, &format!("{:.0} × {:.0} m", b.width, b.depth));
            percent_row(ui, tr("Room sound"), &mut s.room_amount);
            if (s.room_size, s.room_amount) != before {
                s.preset_id = None;
            }
            if slider_row(ui, tr("Output level"), &mut s.level_db, -12.0..=6.0, " dB", 1, false).changed() {
                s.level_db = (s.level_db * 2.0).round() / 2.0;
            }
        });
    });

    card(ui, |ui| output_controls(ui, s));

    note(ui, tr("Surround songs are folded to stereo first on the desktop, so the room pulls their stereo mix apart."));
    note(ui, tr("Ear measurements from the MIT Media Lab KEMAR set by Bill Gardner and Keith Martin."));
    if s.enabled || st.dragging.is_some() {
        crate::ui::pace::animate_after(ui.ctx(), std::time::Duration::from_millis(33));
    }
    back
}

struct RoomMap {
    room: Rect,
}

impl RoomMap {
    fn new(area: Rect, b: StageBox) -> Self {
        let scale = (area.width() / b.width).min(area.height() / b.depth);
        RoomMap { room: Rect::from_center_size(area.center(), vec2(b.width * scale, b.depth * scale)) }
    }

    fn at(&self, x: f32, z: f32) -> Pos2 {
        pos2(self.room.center().x + x * self.room.width() / 2.0, self.room.center().y - z * self.room.height() / 2.0)
    }

    fn back(&self, p: Pos2) -> (f32, f32) {
        let x = (p.x - self.room.center().x) / (self.room.width() / 2.0);
        let z = -(p.y - self.room.center().y) / (self.room.height() / 2.0);
        (x.clamp(-1.0, 1.0), z.clamp(-1.0, 1.0))
    }
}

/// The room from above: front is up. Drag a dot to move it; a click picks it.
fn room_view(ui: &mut Ui, s: &mut StageSettings, st: &mut SpaceState) {
    let w = ui.available_width();
    let h = (w * 0.62).clamp(240.0, 420.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click_and_drag());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::same(18), theme::STAGE);
    p.rect_stroke(rect, CornerRadius::same(18), Stroke::new(1.0, theme::STAGE_LINE), egui::StrokeKind::Inside);
    let map = RoomMap::new(rect.shrink2(vec2(24.0, 30.0)), s.room_box());
    let on = ui.ctx().animate_bool_with_time(resp.id.with("on"), s.enabled, 0.4);

    // the floor: a metre grid
    let b = s.room_box();
    let grid = Stroke::new(1.0, alpha(theme::STAGE_LINE, 0.7));
    let mut m = 1.0;
    while m < b.width / 2.0 {
        for side in [-1.0, 1.0] {
            let x = side * m / (b.width / 2.0);
            p.line_segment([map.at(x, -1.0), map.at(x, 1.0)], grid);
        }
        m += 1.0;
    }
    let mut m = 1.0;
    while m < b.depth / 2.0 {
        for side in [-1.0, 1.0] {
            let z = side * m / (b.depth / 2.0);
            p.line_segment([map.at(-1.0, z), map.at(1.0, z)], grid);
        }
        m += 1.0;
    }
    p.rect_stroke(map.room, CornerRadius::same(4), Stroke::new(1.5, white(0.25 + 0.25 * on)), egui::StrokeKind::Middle);
    p.text(pos2(map.room.center().x, map.room.top() - 4.0), Align2::CENTER_BOTTOM, tr("Front"), FontId::proportional(11.0), theme::TEXT_FAINT);

    let names = labels(&s.objects);
    let mut hits: Vec<(Pick, Pos2)> = s.objects.iter().map(|o| (Pick::Object(o.id), map.at(o.x, o.z))).collect();
    hits.push((Pick::Listener, map.at(s.listener.x, s.listener.z)));

    // picking and dragging
    if resp.drag_started() || resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let near = hits.iter().map(|(k, c)| (*k, c.distance(pos))).filter(|(_, d)| *d < 16.0).min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((k, _)) = near {
                st.pick = Some(k);
                if resp.drag_started() {
                    st.dragging = Some(k);
                }
            }
        }
    }
    if resp.dragged()
        && let (Some(k), Some(pos)) = (st.dragging, resp.interact_pointer_pos())
    {
        let (x, z) = map.back(pos);
        match k {
            Pick::Listener => {
                s.listener.x = x;
                s.listener.z = z;
            }
            Pick::Object(id) => {
                if let Some(o) = s.objects.iter_mut().find(|o| o.id == id) {
                    o.x = x;
                    o.z = z;
                }
            }
        }
        s.preset_id = None;
    }
    if resp.drag_stopped() {
        st.dragging = None;
    }
    if resp.hovered() && hits.iter().any(|(_, c)| resp.hover_pos().is_some_and(|h| c.distance(h) < 16.0)) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }

    // the parts, quietest first so the loud ones sit on top
    for (i, o) in s.objects.iter().enumerate() {
        let c = map.at(o.x, o.z);
        let col = source_color(o.source);
        let lvl = st.levels[o.source.index()];
        let picked = st.pick == Some(Pick::Object(o.id));
        let a = if o.muted { 0.3 } else { 0.55 + 0.45 * on };
        if on > 0.0 && lvl > 0.0 && !o.muted {
            p.circle_filled(c, 7.0 + 18.0 * lvl, alpha(col, 0.16 * on));
        }
        // height as a size cue: higher dots are a touch bigger
        let r = 6.0 + 3.0 * o.y;
        p.circle_filled(c, r, alpha(col, a));
        if picked {
            p.circle_stroke(c, r + 4.0, Stroke::new(1.5, Color32::WHITE));
        }
        if o.source == StageSource::Ambience {
            // the pair spreads sideways by its width
            let spread = o.width * (b.width * 0.35).min(3.0) / (b.width / 2.0);
            for side in [-1.0, 1.0] {
                let q = map.at((o.x + side * spread).clamp(-1.0, 1.0), o.z);
                p.circle_stroke(q, 4.0, Stroke::new(1.0, alpha(col, 0.5 * a)));
            }
        }
        p.text(c + vec2(0.0, r + 3.0), Align2::CENTER_TOP, &names[i], FontId::proportional(11.0), alpha(Color32::WHITE, 0.4 + 0.5 * a));
    }
    // you, and the way you face
    let you = map.at(s.listener.x, s.listener.z);
    let yaw = s.listener.yaw.to_radians();
    let dir = vec2(yaw.sin(), -yaw.cos());
    let tip = you + dir * 16.0;
    let side = vec2(-dir.y, dir.x) * 6.0;
    p.add(Shape::convex_polygon(vec![tip, you + side, you - side], white(0.25 + 0.3 * on), Stroke::NONE));
    p.circle_filled(you, 7.0, Color32::WHITE);
    if st.pick == Some(Pick::Listener) {
        p.circle_stroke(you, 11.0, Stroke::new(1.5, Color32::WHITE));
    }
    p.text(you + vec2(0.0, 10.0), Align2::CENTER_TOP, tr("You"), FontId::proportional(11.0), Color32::WHITE);
    p.text(
        pos2(rect.center().x, rect.bottom() - 6.0),
        Align2::CENTER_BOTTOM,
        tr("Drag a dot to move it; pick one to set its height"),
        FontId::proportional(11.0),
        theme::TEXT_FAINT,
    );
}

fn source_chips(ui: &mut Ui, s: &mut StageSettings, st: &mut SpaceState) {
    let names = labels(&s.objects);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (o, name) in s.objects.iter().zip(&names) {
            if dot_chip(ui, name, source_color(o.source), st.pick == Some(Pick::Object(o.id))).clicked() {
                st.pick = Some(Pick::Object(o.id));
            }
        }
        if dot_chip(ui, tr("You"), Color32::WHITE, st.pick == Some(Pick::Listener)).clicked() {
            st.pick = Some(Pick::Listener);
        }
        ui.menu_button(format!("+ {}", tr("Add a sound")), |ui| {
            for src in StageSource::ALL {
                let n = s.objects.iter().filter(|o| o.source == src).count();
                let text = format!("{}  ·  {}", source_name(src), tr("{n} of {m} in the room").replace("{n}", &n.to_string()).replace("{m}", &COPIES.to_string()));
                if ui.add_enabled(n < COPIES, egui::Button::new(text)).clicked() {
                    if let Some(id) = s.add_object(src) {
                        st.pick = Some(Pick::Object(id));
                    }
                    ui.close();
                }
            }
        });
    });
}

fn metres_row(ui: &mut Ui, label: &str, norm: &mut f32, lo: f32, half: f32) -> bool {
    let mut m = *norm * half;
    let shown = (m * 10.0).round() / 10.0;
    let r = slider_row(ui, label, &mut m, lo * half..=half, " m", 1, false);
    // the slider rounds to its one decimal every frame; only a real move counts
    let moved = r.changed() && (m - shown).abs() > 1e-4;
    if moved {
        *norm = (m / half).clamp(lo, 1.0);
    }
    moved
}

fn object_controls(ui: &mut Ui, s: &mut StageSettings, id: u32, accent: Color32) {
    let b = s.room_box();
    let removable = s.objects.iter().find(|o| o.id == id).is_some_and(|t| s.objects.iter().filter(|o| o.source == t.source).count() > 1);
    let Some(o) = s.objects.iter_mut().find(|o| o.id == id) else { return };
    let mut moved = false;
    panel(ui, |ui| {
        moved |= metres_row(ui, tr("Left to right"), &mut o.x, -1.0, b.width / 2.0);
        moved |= metres_row(ui, tr("Height"), &mut o.y, 0.0, b.height);
        moved |= metres_row(ui, tr("Back to front"), &mut o.z, -1.0, b.depth / 2.0);
        if slider_row(ui, tr("Level"), &mut o.level_db, -24.0..=6.0, " dB", 1, false).changed() {
            o.level_db = (o.level_db * 2.0).round() / 2.0;
            moved = true;
        }
        if o.source == StageSource::Ambience {
            moved |= percent_row(ui, tr("Width"), &mut o.width).changed();
        }
    });
    ui.add_space(6.0);
    let mut remove = false;
    ui.horizontal(|ui| {
        if chip(ui, tr("Mute"), o.muted, accent).clicked() {
            o.muted = !o.muted;
            moved = true;
        }
        if chip(ui, tr("Solo"), o.solo, accent).clicked() {
            o.solo = !o.solo;
            moved = true;
        }
        if removable {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if link_button(ui, tr("Remove")).clicked() {
                    remove = true;
                }
            });
        }
    });
    if moved {
        s.preset_id = None;
    }
    if remove {
        s.remove_object(id);
    }
}

fn listener_controls(ui: &mut Ui, s: &mut StageSettings) {
    let b = s.room_box();
    let l = &mut s.listener;
    let mut moved = false;
    panel(ui, |ui| {
        moved |= metres_row(ui, tr("Left to right"), &mut l.x, -1.0, b.width / 2.0);
        moved |= metres_row(ui, tr("Height"), &mut l.y, 0.0, b.height);
        moved |= metres_row(ui, tr("Back to front"), &mut l.z, -1.0, b.depth / 2.0);
        if slider_row(ui, tr("Facing"), &mut l.yaw, -180.0..=180.0, "°", 0, false).changed() {
            l.yaw = l.yaw.round();
            moved = true;
        }
    });
    if moved {
        s.preset_id = None;
    }
}

fn output_controls(ui: &mut Ui, s: &mut StageSettings) {
    let device = mochy_audio::output_info::current_output().map(|o| o.device);
    ui.label(RichText::new(tr("Playing on")).small().color(theme::TEXT_SECONDARY));
    ui.label(RichText::new(device.as_deref().unwrap_or(tr("No output open"))).font(theme::semibold(ui.ctx(), 17.0)).color(Color32::WHITE));
    if let Some(dev) = device.as_deref() {
        let chosen = s.output_kinds.get(dev).copied();
        let speaker = s.is_speaker(dev);
        if let Some(i) = segmented(ui, &[tr("Headphones"), tr("Speaker")], usize::from(speaker)) {
            s.output_kinds.insert(dev.to_string(), i == 1);
        }
        if chosen.is_none() {
            note(ui, tr("Mochy guessed this from the device name. Wrong? Pick the right one."));
        } else {
            ui.horizontal(|ui| {
                note(ui, tr("You picked this for this device."));
                if ui.small_button(tr("Let Mochy guess")).clicked() {
                    s.output_kinds.remove(dev);
                }
            });
        }
    }
    ui.add_space(8.0);
    section_label(ui, tr("On speakers"));
    let cur = match s.on_speakers {
        StageSpeakers::Off => 0,
        StageSpeakers::Stereo => 1,
        StageSpeakers::Keep3D => 2,
    };
    if let Some(i) = segmented(ui, &[tr("Off"), tr("Plain stereo"), tr("Keep 3D")], cur) {
        s.on_speakers = [StageSpeakers::Off, StageSpeakers::Stereo, StageSpeakers::Keep3D][i];
    }
    note(ui, tr("3D sound is made for two ears. On a speaker, plain stereo keeps your layout as left and right, and the room stays."));
}

/// Clamp the extras' settings (called from the Audio Lab sanitize).
pub fn sanitize(lab: &mut AudioLab) {
    lab.stage.sanitize();
    lab.eight_d = lab.eight_d.normalized();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_number_copies() {
        let mut s = StageSettings::default();
        s.add_object(StageSource::Vocal);
        let l = labels(&s.objects);
        assert_eq!(l[0], "Vocal");
        assert_eq!(l.last().unwrap(), "Vocal 2");
    }

    #[test]
    fn room_map_round_trips() {
        let map = RoomMap::new(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0)), StageSettings::default().room_box());
        let (x, z) = map.back(map.at(0.3, -0.6));
        assert!((x - 0.3).abs() < 1e-4 && (z + 0.6).abs() < 1e-4);
        // front is up
        assert!(map.at(0.0, 1.0).y < map.at(0.0, -1.0).y);
    }

    #[test]
    fn cards_and_page_draw_headless_without_changing_anything() {
        let ctx = egui::Context::default();
        let mut lab = AudioLab::default();
        lab.stage.enabled = true;
        lab.eight_d.enabled = true;
        lab.liveprog.script = "x:1<0,2,1>X\n@sample\nspl0 *= x;\n".into();
        let before = lab.clone();
        let mut st = SpaceState::default();
        for _ in 0..3 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    assert!(!fx_cards(ui, &mut lab, &mut st, Color32::RED, 0.016));
                    assert!(!stage_page(ui, &mut lab, &mut st, Color32::RED, 0.016));
                });
            });
            out.textures_delta.clear();
        }
        assert_eq!(lab.stage, before.stage);
        assert_eq!(lab.liveprog, before.liveprog);
        assert_eq!(lab.eight_d.enabled, before.eight_d.enabled);
    }
}
