//! Audio Lab → Mixer (port of Android `ui/screens/audiolab/mixer`:
//! `MixerCard`, `MixerScreen`, `MixerStrips`, `BusScreen`, `SlotCard`,
//! `AddEffectSheet`, `DecayGraph`, `MixerMeters`): channel strips with
//! fader, meter, pan and mute/solo, saved mixes, the master's loudness, and
//! each bus's effect chain with presets, knobs, meters and a measured decay
//! picture. Built from the existing Audio Lab widgets (cards, panels,
//! slider rows, chips, toggles) so it looks like the rest of the Lab.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use egui::{Align, Color32, CornerRadius, Layout, Painter, Pos2, Rect, Response, RichText, Sense, Shape, Stroke, Ui, pos2, vec2};
use mochy_audio::mixer::{self as fx, KindInfo, Scale, Tail};
use mochy_core::mixer::{BUS_COLORS, BusFocus, MASTER, MAX_BUSES, MAX_GAIN_DB, MAX_SLOTS, MIN_GAIN_DB, MixBus, MixPreset, MixerSettings};

use super::kit::{alpha, white};
use super::{card, chip, section_label, segmented, slider_row, theme, toggle, toggle_row};
use crate::ui::i18n::tr;

/// Android `LabColors.Nodes`, the strip colours.
const BUS_COLOURS: [Color32; 8] = [
    Color32::from_rgb(0xF2, 0x8B, 0xA8),
    Color32::from_rgb(0xF2, 0xA4, 0x6B),
    Color32::from_rgb(0xF2, 0xD4, 0x6B),
    Color32::from_rgb(0x8F, 0xD9, 0x8B),
    Color32::from_rgb(0x6B, 0xD9, 0xC4),
    Color32::from_rgb(0x6B, 0xBA, 0xF2),
    Color32::from_rgb(0x8C, 0x9E, 0xF2),
    Color32::from_rgb(0xB9, 0x8C, 0xF2),
];
const MASTER_COLOUR: Color32 = Color32::from_rgb(0xF2, 0xF2, 0xF7);
const METER_GREEN: Color32 = Color32::from_rgb(0x8F, 0xD9, 0x8B);
const METER_YELLOW: Color32 = Color32::from_rgb(0xF2, 0xD4, 0x6B);
const METER_RED: Color32 = Color32::from_rgb(0xF2, 0x6B, 0x6B);
const BASS_COLOUR: Color32 = Color32::from_rgb(0xF2, 0xA4, 0x6B);
const TREBLE_COLOUR: Color32 = Color32::from_rgb(0x6B, 0xBA, 0xF2);
const METER_FLOOR: f32 = -60.0;
const METER_TOP: f32 = 6.0;
const FADER_H: f32 = 200.0;
const STRIP_W: f32 = 84.0;
const TAIL_POINTS: usize = 120;
/// The decay picture doesn't need hi-res: 24 kHz shows every tail at a quarter of the work.
const TAIL_RATE: u32 = 24_000;

pub fn bus_colour(bus: &MixBus) -> Color32 {
    if bus.is_master() { MASTER_COLOUR } else { BUS_COLOURS[(bus.color % BUS_COLORS) as usize % BUS_COLOURS.len()] }
}

/// What a channel is called on its strip and page: its own name, or its number.
pub fn bus_label(bus: &MixBus) -> String {
    if bus.is_master() {
        tr("Master").to_string()
    } else if !bus.name.trim().is_empty() {
        bus.name.clone()
    } else {
        tr("Bus {n}").replace("{n}", &(bus.id as usize + 1).to_string())
    }
}

/// The fader's travel: the top quarter is 0 to +12 dB, the rest falls off on
/// a curve to −60, so the useful range gets most of the length.
pub fn fader_position(db: f32) -> f32 {
    if db >= 0.0 { 0.75 + (db / MAX_GAIN_DB).min(1.0) * 0.25 } else { 0.75 * (1.0 - (-db / -MIN_GAIN_DB).clamp(0.0, 1.0).sqrt()) }
}

pub fn fader_db(position: f32) -> f32 {
    let p = position.clamp(0.0, 1.0);
    if p >= 0.75 {
        return (p - 0.75) / 0.25 * MAX_GAIN_DB;
    }
    let r = 1.0 - p / 0.75;
    MIN_GAIN_DB * r * r
}

pub fn db_text(db: f32) -> String {
    if db <= MIN_GAIN_DB + 0.05 {
        "−∞".into()
    } else if db > 0.0 {
        format!("+{db:.1}")
    } else {
        format!("{db:.1}").replace('-', "−")
    }
}

pub fn lufs_text(v: f32) -> String {
    if v < -150.0 { "–".into() } else { format!("{v:.1}").replace('-', "−") }
}

/// The value with its unit, the way a knob reads.
fn knob_text(p: &fx::ParamInfo, v: f32) -> String {
    let span = p.max - p.min;
    let d = if span >= 100.0 || p.scale == Scale::Int { 0 } else if span >= 10.0 { 1 } else { 2 };
    let n = format!("{v:.d$}").replace('-', "−");
    if p.unit.is_empty() { n } else { format!("{n} {}", p.unit) }
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

struct TailSlot {
    key: Vec<u32>,
    /// The values the shown (or measuring) tail is for.
    rendered: Vec<u32>,
    tail: Option<Tail>,
    job: Option<(Vec<u32>, Receiver<Option<Tail>>)>,
    changed: Instant,
}

#[derive(Default)]
struct Meters {
    level: [[f32; 2]; MAX_BUSES + 1],
    hold: [[f32; 2]; MAX_BUSES + 1],
    hold_at: [[f32; 2]; MAX_BUSES + 1],
    history: Vec<f32>,
    history_acc: f32,
    clip_until: f32,
}

/// Persistent UI state for the mixer page.
pub struct MixerView {
    selected: u8,
    save_name: String,
    rename_bus: Option<(u8, String)>,
    rename_mix: Option<(String, String)>,
    meters: Meters,
    tails: HashMap<u64, TailSlot>,
    /// The page asked to go back to Audio FX.
    pub back: bool,
}

impl Default for MixerView {
    fn default() -> Self {
        MixerView {
            selected: 0,
            save_name: String::new(),
            rename_bus: None,
            rename_mix: None,
            meters: Meters { level: [[METER_FLOOR; 2]; MAX_BUSES + 1], hold: [[METER_FLOOR; 2]; MAX_BUSES + 1], ..Default::default() },
            tails: HashMap::new(),
            back: false,
        }
    }
}

impl Meters {
    /// Peaks from the engine, falling back slowly with a held peak line (Android `MixerMeterState`).
    fn update(&mut self, t: f32, dt: f32) {
        let (peaks, clipped) = fx::hub().take_peaks();
        for (i, p) in peaks.iter().enumerate() {
            for c in 0..2 {
                let db = if p[c] > 1e-6 { 20.0 * p[c].log10() } else { METER_FLOOR };
                let fall = self.level[i][c] - 24.0 * dt;
                self.level[i][c] = db.max(fall).max(METER_FLOOR);
                if db >= self.hold[i][c] || t - self.hold_at[i][c] > 1.5 {
                    self.hold[i][c] = db.max(METER_FLOOR);
                    self.hold_at[i][c] = t;
                }
            }
        }
        if clipped {
            self.clip_until = t + 1.5;
        }
        self.history_acc += dt;
        if self.history_acc >= 0.1 {
            self.history_acc = 0.0;
            self.history.push(fx::hub().loudness().short_term);
            if self.history.len() > 120 {
                self.history.remove(0);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The card on the Audio FX page
// ---------------------------------------------------------------------------

/// The mixer's card on Audio FX: a row of bus level bars, the switch, the
/// effect count and an "Open" link. Returns `true` when the mixer page
/// should open.
pub fn mixer_card(ui: &mut Ui, m: &mut MixerSettings, accent: Color32) -> bool {
    let mut open = false;
    card(ui, |ui| {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 96.0), Sense::click());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, CornerRadius::same(18), theme::STAGE);
        p.rect_stroke(rect, CornerRadius::same(18), Stroke::new(1.0, theme::STAGE_LINE), egui::StrokeKind::Inside);
        let (peaks, _) = if m.enabled {
            fx::hub().keep_metering();
            fx::hub().take_peaks()
        } else {
            ([[0.0; 2]; MAX_BUSES + 1], false)
        };
        let buses: Vec<&MixBus> = m.all().collect();
        let inner = rect.shrink2(vec2(20.0, 14.0));
        let slot = inner.width() / buses.len().max(1) as f32;
        let bar = (slot * 0.42).min(24.0);
        for (i, b) in buses.iter().enumerate() {
            let idx = (b.id as usize).min(MAX_BUSES);
            let level = peaks[idx][0].max(peaks[idx][1]);
            let db = if level > 1e-6 { 20.0 * level.log10() } else { METER_FLOOR };
            let id = ui.scope_id().with(("mx_card_bar", b.id));
            let fill = ui.ctx().animate_value_with_time(id, ((db - METER_FLOOR) / -METER_FLOOR).clamp(0.0, 1.0), 0.12);
            let x = inner.left() + slot * i as f32 + (slot - bar) / 2.0;
            let r = CornerRadius::same((bar / 2.0) as u8);
            p.rect_filled(Rect::from_min_size(pos2(x, inner.top()), vec2(bar, inner.height())), r, theme::STAGE_LINE);
            // a quiet bus still shows a sliver of its colour, so the row reads as buses even in silence
            let h = inner.height() * fill.max(0.04);
            let col = alpha(bus_colour(b), if m.enabled { 0.9 } else { 0.35 });
            p.rect_filled(Rect::from_min_size(pos2(x, inner.bottom() - h), vec2(bar, h)), r, col);
        }
        if resp.clicked() {
            open = true;
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        ui.add_space(4.0);
        toggle_row(ui, tr("Mixer"), Some(tr("Buses, sends and a chain of effects on each")), &mut m.enabled, accent);
        ui.horizontal(|ui| {
            let n = m.effect_count();
            let count = if n == 1 { tr("1 effect").to_string() } else { tr("{n} effects").replace("{n}", &n.to_string()) };
            ui.label(RichText::new(count).small().color(theme::TEXT_SECONDARY));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.link(RichText::new(format!("{} ›", tr("Open"))).color(accent)).clicked() {
                    open = true;
                }
            });
        });
    });
    if m.enabled {
        crate::ui::pace::animate_after(ui.ctx(), Duration::from_millis(50));
    }
    open
}

// ---------------------------------------------------------------------------
// The page
// ---------------------------------------------------------------------------

pub fn page(ui: &mut Ui, m: &mut MixerSettings, presets: &mut Vec<MixPreset>, st: &mut MixerView, accent: Color32) {
    let t = ui.input(|i| i.time) as f32;
    let dt = ui.input(|i| i.stable_dt).clamp(0.0, 0.1);
    fx::hub().keep_metering();
    st.meters.update(t, dt);
    if m.bus(st.selected).is_none() {
        st.selected = m.buses.first().map_or(MASTER, |b| b.id);
    }
    let before = m.clone();

    ui.horizontal(|ui| {
        if ui.link(RichText::new(format!("‹ {}", tr("Audio FX"))).color(theme::TEXT_SECONDARY)).clicked() {
            st.back = true;
        }
    });
    ui.label(RichText::new(tr("Mixer")).font(theme::bold(ui.ctx(), 30.0)).color(Color32::WHITE));
    ui.add_space(4.0);

    let wide = ui.available_width() >= 760.0;
    let top = |ui: &mut Ui, m: &mut MixerSettings, presets: &mut Vec<MixPreset>, st: &mut MixerView| {
        card(ui, |ui| {
            toggle_row(ui, tr("Mixer on"), Some(tr("Off, the song skips the mixer entirely")), &mut m.enabled, accent);
        });
        mixes_card(ui, m, presets, st, accent);
    };
    if wide {
        top(ui, m, presets, st);
        let dim = ui.ctx().animate_bool_with_time(ui.scope_id().with("mx_dim"), !m.enabled, 0.25);
        ui.scope(|ui| {
            ui.multiply_opacity(1.0 - 0.45 * dim);
            ui.columns(2, |cols| {
                strips_card(&mut cols[0], m, st, accent);
                loudness_card(&mut cols[0], st);
                channel_pane(&mut cols[1], m, st, accent);
            });
        });
    } else {
        top(ui, m, presets, st);
        strips_card(ui, m, st, accent);
        loudness_card(ui, st);
        channel_pane(ui, m, st, accent);
    }
    if *m != before && m.preset_id.is_some() && m.preset_id == before.preset_id && strip_preset_relevant(&before, m) {
        m.preset_id = None;
    }
    crate::ui::pace::animate_after(ui.ctx(), Duration::from_millis(33));
}

/// Whether a change takes the mix away from its saved preset (the switch doesn't).
fn strip_preset_relevant(a: &MixerSettings, b: &MixerSettings) -> bool {
    let mut a = a.clone();
    a.enabled = b.enabled;
    a != *b
}

fn mixes_card(ui: &mut Ui, m: &mut MixerSettings, presets: &mut Vec<MixPreset>, st: &mut MixerView, accent: Color32) {
    card(ui, |ui| {
        ui.horizontal(|ui| {
            section_label(ui, tr("Mixes"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.link(RichText::new(tr("Reset mix")).color(theme::TEXT_SECONDARY)).clicked() {
                    m.reset();
                }
            });
        });
        let mut load = None;
        let mut delete = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            if presets.is_empty() {
                ui.label(RichText::new(tr("No saved mixes yet")).small().color(theme::TEXT_FAINT));
            }
            for p in presets.iter() {
                let r = chip(ui, &p.name, m.preset_id.as_deref() == Some(p.id.as_str()), accent);
                if r.clicked() {
                    load = Some(p.id.clone());
                }
                r.context_menu(|ui| {
                    if ui.button(tr("Rename…")).clicked() {
                        st.rename_mix = Some((p.id.clone(), p.name.clone()));
                        ui.close();
                    }
                    if ui.button(tr("Delete")).clicked() {
                        delete = Some(p.id.clone());
                        ui.close();
                    }
                });
            }
        });
        if let Some(id) = load
            && let Some(p) = presets.iter().find(|p| p.id == id)
        {
            m.load_preset(p);
        }
        if let Some(id) = delete {
            presets.retain(|p| p.id != id);
            if m.preset_id.as_deref() == Some(id.as_str()) {
                m.preset_id = None;
            }
        }
        if let Some((id, name)) = &mut st.rename_mix {
            let mut done = false;
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(name).desired_width(200.0).char_limit(32));
                if ui.button(tr("Save")).clicked() {
                    if let Some(p) = presets.iter_mut().find(|p| p.id == *id) {
                        p.name = name.trim().to_string();
                    }
                    done = true;
                }
                if ui.button(tr("Cancel")).clicked() {
                    done = true;
                }
            });
            if done {
                st.rename_mix = None;
            }
        }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut st.save_name).hint_text(tr("Name this mix")).desired_width(200.0).char_limit(32));
            if ui.button(format!("+ {}", tr("Save mix"))).clicked() {
                let name = st.save_name.trim();
                let id = format!("mix_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()));
                let mut state = m.clone();
                state.preset_id = None;
                presets.push(MixPreset { id: id.clone(), name: if name.is_empty() { tr("Mix").to_string() } else { name.to_string() }, state });
                m.preset_id = Some(id);
                st.save_name.clear();
            }
        });
    });
}

// ---------------------------------------------------------------------------
// Strips
// ---------------------------------------------------------------------------

fn strips_card(ui: &mut Ui, m: &mut MixerSettings, st: &mut MixerView, accent: Color32) {
    card(ui, |ui| {
        section_label(ui, tr("Buses"));
        egui::ScrollArea::horizontal().id_salt("mx_strips").auto_shrink([false, true]).show(ui, |ui| {
            ui.vertical(|ui| {
                let ids: Vec<u8> = m.all().map(|b| b.id).collect();
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
                    for id in &ids {
                        strip(ui, m, *id, st, accent);
                    }
                    if m.buses.len() < MAX_BUSES && add_bus_tile(ui).clicked() && let Some(id) = m.add_bus() {
                        st.selected = id;
                    }
                });
                cables(ui, m, &ids);
            });
        });
    });
}

fn strip(ui: &mut Ui, m: &mut MixerSettings, id: u8, st: &mut MixerView, _accent: Color32) {
    let Some(bus) = m.bus(id).cloned() else { return };
    let colour = bus_colour(&bus);
    let label = bus_label(&bus);
    let selected = st.selected == id;
    let frame = egui::Frame::new()
        .fill(if selected { theme::ROW_SELECTED } else { theme::ROW })
        .corner_radius(CornerRadius::same(20))
        .stroke(if selected { Stroke::new(1.5, alpha(colour, 0.85)) } else { Stroke::NONE })
        .inner_margin(egui::Margin::symmetric(6, 10));
    frame.show(ui, |ui| {
        ui.set_width(STRIP_W - 12.0);
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 6.0);
            let (r, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
            ui.painter().circle_stroke(r.center(), 13.0, Stroke::new(2.0, colour));
            let n = if bus.is_master() { "M".to_string() } else { (id as usize + 1).to_string() };
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, n, theme::bold(ui.ctx(), 12.0), Color32::WHITE);
            if resp.clicked() {
                st.selected = id;
            }
            let short: String = label.chars().take(10).collect();
            if ui.add(egui::Label::new(RichText::new(short).strong().color(Color32::WHITE)).sense(Sense::click())).on_hover_text(&label).clicked() {
                st.selected = id;
            }
            let fx_n = bus.slots.len();
            let fx_text = if fx_n > 0 { tr("{n} FX").replace("{n}", &fx_n.to_string()) } else { tr("FX").to_string() };
            let pill = egui::Button::new(RichText::new(fx_text).small().color(if fx_n > 0 { colour } else { theme::TEXT_SECONDARY }))
                .fill(if fx_n > 0 { alpha(colour, 0.2) } else { theme::PILL_CHIP })
                .corner_radius(CornerRadius::same(11));
            if ui.add(pill).clicked() {
                st.selected = id;
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.add_space(((STRIP_W - 12.0) - 26.0 - 4.0 - 14.0) / 2.0);
                let mut gain = bus.gain_db;
                if strip_fader(ui, &mut gain, colour).changed()
                    && let Some(b) = m.bus_mut(id)
                {
                    b.gain_db = gain;
                }
                let idx = (id as usize).min(MAX_BUSES);
                stereo_meter(ui, st.meters.level[idx], st.meters.hold[idx]);
            });
            ui.label(RichText::new(db_text(bus.gain_db)).small().strong().color(Color32::WHITE));
            let mut pan = bus.pan;
            ui.spacing_mut().slider_width = STRIP_W - 24.0;
            let r = ui.add(egui::Slider::new(&mut pan, -1.0..=1.0).show_value(false)).on_hover_text(pan_text(pan));
            if r.double_clicked() {
                pan = 0.0;
            }
            if (r.changed() || r.double_clicked())
                && let Some(b) = m.bus_mut(id)
            {
                b.pan = if pan.abs() < 0.03 { 0.0 } else { pan };
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let w = if bus.is_master() { 30.0 } else { 66.0 };
                ui.add_space(((STRIP_W - 12.0) - w) / 2.0);
                if round_toggle(ui, tr("M"), bus.mute, METER_RED).on_hover_text(tr("Mute")).clicked()
                    && let Some(b) = m.bus_mut(id)
                {
                    b.mute = !b.mute;
                }
                if !bus.is_master()
                    && round_toggle(ui, tr("S"), bus.solo, METER_YELLOW).on_hover_text(tr("Solo")).clicked()
                    && let Some(b) = m.bus_mut(id)
                {
                    b.solo = !b.solo;
                }
            });
            if bus.is_master() {
                let lufs = fx::hub().loudness().short_term;
                ui.label(RichText::new(lufs_text(lufs)).strong().color(Color32::WHITE));
                ui.label(RichText::new("LUFS").small().color(theme::TEXT_SECONDARY));
            } else {
                let pill = egui::Button::new(RichText::new(tr("Song")).small().color(if bus.song_in { colour } else { theme::TEXT_FAINT }))
                    .fill(if bus.song_in { alpha(colour, 0.22) } else { theme::PILL_CHIP })
                    .corner_radius(CornerRadius::same(12));
                if ui.add(pill).on_hover_text(tr("Takes the song")).clicked()
                    && let Some(b) = m.bus_mut(id)
                {
                    b.song_in = !b.song_in;
                }
            }
        });
    });
}

fn pan_text(pan: f32) -> String {
    if pan.abs() < 0.01 {
        "C".into()
    } else if pan < 0.0 {
        format!("L{}", (-pan * 100.0).round())
    } else {
        format!("R{}", (pan * 100.0).round())
    }
}

/// Vertical fader on the Android curve; unity is sticky, double-click resets.
fn strip_fader(ui: &mut Ui, db: &mut f32, colour: Color32) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(26.0, FADER_H), Sense::click_and_drag());
    let thumb_h = 14.0;
    let y_of = |p: f32| rect.top() + thumb_h / 2.0 + (1.0 - p) * (rect.height() - thumb_h);
    if resp.dragged()
        && let Some(p) = resp.interact_pointer_pos()
    {
        let pos = 1.0 - (p.y - rect.top() - thumb_h / 2.0) / (rect.height() - thumb_h);
        let mut next = fader_db(pos);
        if next.abs() < 0.6 {
            next = 0.0;
        }
        if next != *db {
            *db = next;
            resp.mark_changed();
        }
    }
    if resp.double_clicked() && *db != 0.0 {
        *db = 0.0;
        resp.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        for mark in [12.0, 6.0, 0.0, -6.0, -12.0, -24.0, -48.0] {
            let y = y_of(fader_position(mark));
            let col = white(if mark == 0.0 { 0.45 } else { 0.18 });
            p.hline(rect.left()..=rect.left() + 5.0, y, Stroke::new(1.0, col));
            p.hline(rect.right() - 5.0..=rect.right(), y, Stroke::new(1.0, col));
        }
        let track = Rect::from_center_size(rect.center(), vec2(6.0, rect.height()));
        p.rect_filled(track, CornerRadius::same(3), theme::PILL_TRACK);
        let ty = y_of(fader_position(*db));
        p.rect_filled(Rect::from_x_y_ranges(track.x_range(), ty..=track.bottom()), CornerRadius::same(3), alpha(colour, 0.85));
        let thumb = Rect::from_center_size(pos2(rect.center().x, ty), vec2(rect.width(), thumb_h));
        p.rect_filled(thumb, CornerRadius::same(5), Color32::from_rgb(0x3A, 0x3A, 0x40));
        p.hline(thumb.left() + 5.0..=thumb.right() - 5.0, ty, Stroke::new(2.5, colour));
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    resp.on_hover_text(db_text(*db))
}

/// Two segmented bars with a held peak line.
fn stereo_meter(ui: &mut Ui, level: [f32; 2], hold: [f32; 2]) {
    let (rect, _) = ui.allocate_exact_size(vec2(14.0, FADER_H), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    let gap = 2.0;
    let bar = (rect.width() - gap) / 2.0;
    let seg = 3.0;
    let pitch = 4.0;
    let y_of = |db: f32| rect.bottom() - rect.height() * ((db - METER_FLOOR) / (METER_TOP - METER_FLOOR)).clamp(0.0, 1.0);
    for side in 0..2 {
        let x = rect.left() + side as f32 * (bar + gap);
        let lit_from = y_of(level[side]);
        let mut top = rect.bottom() - seg;
        while top > rect.top() {
            let db = METER_FLOOR + (rect.bottom() - top) / rect.height() * (METER_TOP - METER_FLOOR);
            let col = if db > 0.0 {
                METER_RED
            } else if db > -6.0 {
                METER_YELLOW
            } else {
                METER_GREEN
            };
            p.rect_filled(Rect::from_min_size(pos2(x, top), vec2(bar, seg)), CornerRadius::ZERO, if top >= lit_from { col } else { theme::STAGE });
            top -= pitch;
        }
        if hold[side] > METER_FLOOR + 1.0 {
            let hy = y_of(hold[side]);
            p.rect_filled(Rect::from_min_size(pos2(x, hy), vec2(bar, 1.5)), CornerRadius::ZERO, if hold[side] > 0.0 { METER_RED } else { Color32::WHITE });
        }
    }
}

fn round_toggle(ui: &mut Ui, text: &str, on: bool, colour: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if on {
            colour
        } else if resp.hovered() {
            theme::PILL_SELECTED
        } else {
            theme::PILL_CHIP
        };
        ui.painter().circle_filled(rect.center(), 15.0, fill);
        let fg = if on { Color32::BLACK } else { theme::TEXT_SECONDARY };
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text, theme::bold(ui.ctx(), 12.0), fg);
    }
    resp
}

fn add_bus_tile(ui: &mut Ui) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(STRIP_W, FADER_H + 190.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let stroke = Stroke::new(1.0, if resp.hovered() { theme::TEXT_SECONDARY } else { theme::STAGE_LINE });
        p.rect_stroke(rect, CornerRadius::same(20), stroke, egui::StrokeKind::Inside);
        p.text(rect.center() - vec2(0.0, 12.0), egui::Align2::CENTER_CENTER, "+", theme::bold(ui.ctx(), 26.0), Color32::WHITE);
        p.text(rect.center() + vec2(0.0, 16.0), egui::Align2::CENTER_CENTER, tr("Add bus"), theme::semibold(ui.ctx(), 12.0), Color32::WHITE);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Each route as a cable hanging under the strips, as thick as it's loud.
fn cables(ui: &mut Ui, m: &MixerSettings, ids: &[u8]) {
    let count = ids.len();
    let w = (STRIP_W + 10.0) * (count as f32 + 1.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w, 44.0), Sense::hover());
    let p = ui.painter_at(rect);
    let x_of = |i: usize| rect.left() + i as f32 * (STRIP_W + 10.0) + STRIP_W / 2.0;
    for (i, id) in ids.iter().enumerate() {
        let Some(bus) = m.bus(*id) else { continue };
        if bus.is_master() {
            continue;
        }
        for (to, level) in &bus.sends {
            let Some(j) = ids.iter().position(|x| x == to) else { continue };
            if *level <= 0.0 {
                continue;
            }
            let from = pos2(x_of(i), rect.top());
            let dest = pos2(x_of(j), rect.top());
            let sag = (rect.top() + rect.height() * 0.35 + (j as f32 - i as f32).abs() * 6.0).min(rect.bottom() - 4.0);
            let pts = [from, pos2(from.x, sag), pos2(dest.x, sag), dest];
            let stroke = Stroke::new(1.5 + 2.5 * level, alpha(bus_colour(bus), 0.35 + 0.6 * level));
            p.add(egui::epaint::CubicBezierShape::from_points_stroke(pts, false, Color32::TRANSPARENT, stroke));
        }
    }
}

// ---------------------------------------------------------------------------
// Loudness
// ---------------------------------------------------------------------------

fn loudness_card(ui: &mut Ui, st: &mut MixerView) {
    card(ui, |ui| {
        ui.horizontal(|ui| {
            section_label(ui, tr("Loudness"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.link(RichText::new(tr("Reset")).color(theme::TEXT_SECONDARY)).clicked() {
                    fx::hub().reset_loudness();
                    st.meters.history.clear();
                }
            });
        });
        let r = fx::hub().loudness();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(22.0, 8.0);
            for (name, v, unit) in [
                (tr("Momentary"), r.momentary, "LUFS"),
                (tr("Short-term"), r.short_term, "LUFS"),
                (tr("Integrated"), r.integrated, "LUFS"),
                (tr("Range"), r.range, "LU"),
                (tr("True peak"), r.true_peak_db, "dBTP"),
            ] {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new(name).small().color(theme::TEXT_SECONDARY));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(lufs_text(v)).font(theme::bold(ui.ctx(), 18.0)).color(Color32::WHITE));
                        ui.label(RichText::new(unit).small().color(theme::TEXT_SECONDARY));
                    });
                });
            }
        });
        if st.meters.clip_until > ui.input(|i| i.time) as f32 {
            ui.label(RichText::new(tr("The master clipped")).small().color(METER_RED));
        }
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 84.0), Sense::hover());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, CornerRadius::same(14), theme::STAGE);
        let inner = rect.shrink(10.0);
        let y_of = |l: f32| inner.bottom() - inner.height() * ((l + 36.0) / 30.0).clamp(0.0, 1.0);
        // −14 LUFS: where the streaming services level songs to
        p.hline(inner.x_range(), y_of(-14.0), Stroke::new(1.0, theme::STAGE_LINE));
        let h = &st.meters.history;
        let pts: Vec<Pos2> = h
            .iter()
            .enumerate()
            .filter(|(_, v)| **v > -150.0)
            .map(|(i, v)| pos2(inner.left() + i as f32 / 119.0 * inner.width(), y_of(*v)))
            .collect();
        if pts.len() > 1 {
            p.add(Shape::line(pts, Stroke::new(2.0, MASTER_COLOUR)));
        }
    });
}

// ---------------------------------------------------------------------------
// Channel: effect chain + bus settings
// ---------------------------------------------------------------------------

fn channel_pane(ui: &mut Ui, m: &mut MixerSettings, st: &mut MixerView, accent: Color32) {
    let id = st.selected;
    let Some(bus) = m.bus(id).cloned() else { return };
    let colour = bus_colour(&bus);
    card(ui, |ui| {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 6.0, colour);
            ui.label(RichText::new(bus_label(&bus)).font(theme::semibold(ui.ctx(), 18.0)).color(Color32::WHITE));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(bus.slots.len() < MAX_SLOTS, |ui| {
                    ui.menu_button(format!("+ {}", tr("Add effect")), |ui| {
                        add_effect_menu(ui, m, id);
                    });
                });
            });
        });
    });
    if bus.slots.is_empty() {
        card(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(tr("No effects on this bus yet")).color(theme::TEXT_SECONDARY));
                ui.menu_button(format!("+ {}", tr("Add effect")), |ui| {
                    add_effect_menu(ui, m, id);
                });
            });
        });
    }
    let uids: Vec<u64> = bus.slots.iter().map(|s| s.uid).collect();
    let count = uids.len();
    for (pos, uid) in uids.iter().enumerate() {
        slot_card(ui, m, id, *uid, pos, count, colour, st, accent);
    }
    if !bus.is_master() {
        bus_settings(ui, m, id, st, accent);
    }
    // forget decay pictures of slots that left
    let live: Vec<u64> = m.all().flat_map(|b| b.slots.iter().map(|s| s.uid)).collect();
    st.tails.retain(|k, _| live.contains(k));
}

fn add_effect_menu(ui: &mut Ui, m: &mut MixerSettings, bus: u8) {
    ui.set_min_width(240.0);
    let mut last_cat = "";
    for k in fx::kinds() {
        if k.category != last_cat {
            if !last_cat.is_empty() {
                ui.separator();
            }
            ui.label(RichText::new(tr(k.category).to_uppercase()).small().strong().color(theme::TEXT_FAINT));
            last_cat = k.category;
        }
        if ui.button(tr(k.name)).on_hover_text(tr(k.description)).clicked() {
            m.add_slot(bus, k.id, k.defaults());
            ui.close();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn slot_card(ui: &mut Ui, m: &mut MixerSettings, bus: u8, uid: u64, pos: usize, count: usize, colour: Color32, st: &mut MixerView, accent: Color32) {
    let Some(slot) = m.slot(uid).cloned() else { return };
    let kind = fx::find(&slot.kind);
    card(ui, |ui| {
        let mut on = !slot.bypass;
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 12.0, if on { colour } else { theme::ROW });
            let fg = if on { Color32::BLACK } else { theme::TEXT_SECONDARY };
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, (pos + 1).to_string(), theme::bold(ui.ctx(), 12.0), fg);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let name = kind.map_or(tr("Missing effect"), |k| tr(k.name));
                ui.label(RichText::new(name).font(theme::semibold(ui.ctx(), 16.0)).color(Color32::WHITE));
                if let Some(k) = kind {
                    ui.label(RichText::new(tr(k.category)).small().color(theme::TEXT_SECONDARY));
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if toggle(ui, &mut on, accent).changed()
                    && let Some(s) = m.slot_mut(uid)
                {
                    s.bypass = !on;
                }
                if ui.small_button("✕").on_hover_text(tr("Remove effect")).clicked() {
                    m.remove_slot(uid);
                }
                if ui.add_enabled(pos + 1 < count, egui::Button::new("↓").small()).on_hover_text(tr("Move down")).clicked() {
                    m.move_slot(bus, pos, pos + 1);
                }
                if ui.add_enabled(pos > 0, egui::Button::new("↑").small()).on_hover_text(tr("Move up")).clicked() {
                    m.move_slot(bus, pos, pos - 1);
                }
            });
        });
        let Some(kind) = kind else {
            ui.label(RichText::new(tr("This effect isn't available on this computer.")).small().color(theme::TEXT_SECONDARY));
            return;
        };
        let Some(slot) = m.slot(uid).cloned() else { return };
        let mut values = kind.fit(&slot.values);
        let before = values.clone();
        ui.scope(|ui| {
            if slot.bypass {
                ui.multiply_opacity(0.5);
            }
            if kind.shows_tail {
                decay_graph(ui, kind, &values, uid, st, colour);
            }
            if !kind.meters.is_empty() {
                slot_meters(ui, kind, uid, colour);
            }
            effect_controls(ui, kind, &mut values, accent);
        });
        if values != before
            && let Some(s) = m.slot_mut(uid)
        {
            s.values = values;
        }
    });
}

/// Preset chips, then the effect's knobs in its own order: a picker for the
/// choices, a switch for the toggles, a slider row for the rest. Shared with
/// the Audio FX reverb card's Space / Progenitor rooms. Returns `true` on a change.
pub fn effect_controls(ui: &mut Ui, kind: &KindInfo, values: &mut Vec<f32>, accent: Color32) -> bool {
    let before = values.clone();
    if values.len() != kind.params.len() {
        *values = kind.fit(values);
    }
    if !kind.presets.is_empty() {
        let picked = kind.matching_preset(values);
        let mut chosen = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (i, p) in kind.presets.iter().enumerate() {
                if chip(ui, tr(p.name), picked == Some(i), accent).clicked() {
                    chosen = Some(i);
                }
            }
        });
        if let Some(i) = chosen {
            *values = kind.fit(&kind.presets[i].values);
        }
    }
    super::fx::panel(ui, |ui| {
        for (i, p) in kind.params.iter().enumerate() {
            let v = &mut values[i];
            match p.scale {
                Scale::Toggle => {
                    let mut on = *v > 0.5;
                    if toggle_row(ui, tr(p.name), None, &mut on, accent).changed() {
                        *v = if on { 1.0 } else { 0.0 };
                    }
                }
                Scale::Choice => {
                    ui.horizontal(|ui| {
                        let label_w = 104.0;
                        ui.allocate_ui_with_layout(vec2(label_w, 22.0), Layout::left_to_right(Align::Center), |ui| {
                            ui.set_width(label_w);
                            ui.label(RichText::new(tr(p.name)).color(theme::TEXT_SECONDARY));
                        });
                        let names: Vec<&str> = p.choices.iter().map(|c| tr(c)).collect();
                        let sel = (*v as usize).min(names.len().saturating_sub(1));
                        if names.len() <= 3 {
                            if let Some(n) = segmented(ui, &names, sel) {
                                *v = n as f32;
                            }
                        } else {
                            egui::ComboBox::from_id_salt(("mx_choice", kind.id, p.id, ui.scope_id())).selected_text(names[sel]).show_ui(ui, |ui| {
                                for (n, name) in names.iter().enumerate() {
                                    if ui.selectable_label(n == sel, *name).clicked() {
                                        *v = n as f32;
                                    }
                                }
                            });
                        }
                    });
                }
                Scale::Linear | Scale::Log | Scale::Int => {
                    let span = p.max - p.min;
                    let d = if span >= 100.0 || p.scale == Scale::Int { 0 } else if span >= 10.0 { 1 } else { 2 };
                    let suffix = if p.unit.is_empty() { String::new() } else { format!(" {}", p.unit) };
                    let r = slider_row(ui, tr(p.name), v, p.min..=p.max, &suffix, d, p.scale == Scale::Log && p.min > 0.0);
                    let (reset, changed) = (r.double_clicked(), r.changed());
                    r.on_hover_text(knob_text(p, *v));
                    if reset {
                        *v = p.def;
                    }
                    if changed {
                        *v = p.clamp(*v);
                    }
                }
            }
        }
    });
    *values != before
}

/// The effect's own readings, like a compressor's reduction, as bars.
fn slot_meters(ui: &mut Ui, kind: &KindInfo, uid: u64, colour: Color32) {
    let Some((readings, _)) = fx::hub().slot_meters(uid) else { return };
    for (i, meter) in kind.meters.iter().enumerate().take(fx::MAX_METERS) {
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(vec2(84.0, 16.0), Layout::left_to_right(Align::Center), |ui| {
                ui.set_width(84.0);
                ui.label(RichText::new(tr(meter.name)).small().color(theme::TEXT_SECONDARY));
            });
            let (rect, _) = ui.allocate_exact_size(vec2((ui.available_width() - 70.0).max(40.0), 8.0), Sense::hover());
            let v = readings[i];
            let span = meter.max - meter.min;
            // a reduction meter fills from the right, the way a compressor's needle drops
            let fraction = if span == 0.0 { 0.0 } else { ((meter.max - v) / span).clamp(0.0, 1.0) };
            let p = ui.painter();
            p.rect_filled(rect, CornerRadius::same(4), theme::STAGE_LINE);
            p.rect_filled(Rect::from_min_max(pos2(rect.right() - rect.width() * fraction, rect.top()), rect.max), CornerRadius::same(4), colour);
            ui.label(RichText::new(format!("{v:.1} {}", meter.unit).replace('-', "−")).small().strong().color(Color32::WHITE));
        });
    }
}

/// The measured decay picture with bass and treble lines and the three decay times.
fn decay_graph(ui: &mut Ui, kind: &KindInfo, values: &[f32], uid: u64, st: &mut MixerView, colour: Color32) {
    let key: Vec<u32> = values.iter().map(|v| v.to_bits()).collect();
    let slot = st.tails.entry(uid).or_insert_with(|| TailSlot { key: Vec::new(), rendered: Vec::new(), tail: None, job: None, changed: Instant::now() });
    if slot.key != key {
        slot.key = key.clone();
        slot.changed = Instant::now();
    }
    if let Some((_, rx)) = &slot.job
        && let Ok(t) = rx.try_recv()
    {
        slot.job = None;
        if let Some(t) = t {
            slot.tail = Some(t);
        }
    }
    // a knob being dragged waits for a pause before the tail is measured again
    let settled = slot.tail.is_none() || slot.changed.elapsed() >= Duration::from_millis(160);
    if slot.job.is_none() && slot.rendered != slot.key && settled {
        let (tx, rx) = channel();
        let (id, vals) = (kind.id, values.to_vec());
        let seconds = fx::span_for(id, &vals);
        if std::thread::Builder::new()
            .name("mochy-fx-tail".into())
            .spawn(move || {
                let _ = tx.send(fx::render_tail(id, &vals, TAIL_RATE, seconds, TAIL_POINTS));
            })
            .is_ok()
        {
            slot.rendered = key.clone();
            slot.job = Some((key, rx));
        }
    }
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 140.0), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::same(14), theme::STAGE);
    p.rect_stroke(rect, CornerRadius::same(14), Stroke::new(1.0, theme::STAGE_LINE), egui::StrokeKind::Inside);
    let inner = rect.shrink2(vec2(10.0, 12.0));
    let floor = -72.0;
    let y_of = |db: f32| inner.top() + (db / floor).clamp(0.0, 1.0) * inner.height();
    for db in [-24.0, -48.0] {
        p.hline(inner.x_range(), y_of(db), Stroke::new(1.0, theme::STAGE_LINE));
    }
    if let Some(t) = &slot.tail {
        let n = t.levels.len().max(2);
        let line = |band: usize| -> Vec<Pos2> {
            t.levels.iter().enumerate().map(|(i, l)| pos2(inner.left() + i as f32 / (n - 1) as f32 * inner.width(), y_of(l[band]))).collect()
        };
        let whole = line(0);
        draw_fill(&p, &whole, inner.bottom(), colour);
        p.add(Shape::line(line(1), Stroke::new(1.5, alpha(BASS_COLOUR, 0.85))));
        p.add(Shape::line(line(3), Stroke::new(1.5, alpha(TREBLE_COLOUR, 0.85))));
        p.add(Shape::line(whole, Stroke::new(2.2, colour)));
        // the pre-delay and decay knobs as markers on the time axis
        let x_of = |s: f32| inner.left() + (s / t.seconds).clamp(0.0, 1.0) * inner.width();
        if let Some(i) = kind.params.iter().position(|p| p.id == "preDelay" || (p.id == "delay" && p.unit == "ms")) {
            let x = x_of(values[i].max(0.0) / 1000.0);
            p.vline(x, inner.y_range(), Stroke::new(1.0, alpha(colour, 0.45)));
            p.circle_stroke(pos2(x, inner.top() + 6.0), 6.0, Stroke::new(2.0, colour));
        }
        if let Some(i) = kind.params.iter().position(|p| matches!(p.id, "decay" | "rt60" | "time")) {
            let s = if kind.params[i].unit == "ms" { values[i] / 1000.0 } else { values[i] };
            let x = x_of(s);
            p.vline(x, inner.y_range(), Stroke::new(1.0, alpha(colour, 0.45)));
            p.circle_filled(pos2(x, inner.top() + 6.0), 6.0, colour);
        }
    }
    let decays = slot.tail.as_ref().map(|t| t.decays);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        for (name, band, col) in [(tr("Whole"), 0, colour), (tr("Bass"), 1, BASS_COLOUR), (tr("Treble"), 3, TREBLE_COLOUR)] {
            let value = match decays {
                None => "…".to_string(),
                Some(d) => match d[band] {
                    None => tr("long").to_string(),
                    Some(s) if s < 1.0 => format!("{} ms", (s * 1000.0) as i32),
                    Some(s) => format!("{s:.1} s"),
                },
            };
            ui.label(RichText::new(name).small().color(col));
            ui.label(RichText::new(value).small().strong().color(Color32::WHITE));
        }
    });
}

fn draw_fill(p: &Painter, line: &[Pos2], bottom: f32, colour: Color32) {
    if line.len() < 2 {
        return;
    }
    let mut mesh = egui::Mesh::default();
    for (i, pt) in line.iter().enumerate() {
        let top = alpha(colour, 0.35 * (1.0 - (pt.y - line[0].y).abs() / (bottom - line[0].y).abs().max(1.0)).max(0.05));
        mesh.colored_vertex(*pt, top);
        mesh.colored_vertex(pos2(pt.x, bottom), alpha(colour, 0.02));
        if i > 0 {
            let b = (i as u32) * 2;
            mesh.add_triangle(b - 2, b - 1, b);
            mesh.add_triangle(b - 1, b + 1, b);
        }
    }
    p.add(Shape::mesh(mesh));
}

fn bus_settings(ui: &mut Ui, m: &mut MixerSettings, id: u8, st: &mut MixerView, accent: Color32) {
    let Some(bus) = m.bus(id).cloned() else { return };
    card(ui, |ui| {
        let open_id = ui.scope_id().with(("mx_bus_settings", id));
        let mut open = ui.data_mut(|d| *d.get_temp_mut_or(open_id, false));
        ui.horizontal(|ui| {
            let r = ui.add(
                egui::Label::new(RichText::new(format!("{} {}", if open { "▾" } else { "▸" }, tr("Bus settings"))).font(theme::semibold(ui.ctx(), 15.0)).color(Color32::WHITE))
                    .sense(Sense::click()),
            );
            if r.clicked() {
                open = !open;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(tr(bus.focus.label())).small().color(theme::TEXT_SECONDARY));
            });
        });
        ui.data_mut(|d| d.insert_temp(open_id, open));
        if !open {
            return;
        }
        let mut song = bus.song_in;
        if toggle_row(ui, tr("Takes the song"), None, &mut song, accent).changed()
            && let Some(b) = m.bus_mut(id)
        {
            b.song_in = song;
        }
        section_label(ui, tr("Works on"));
        let items: Vec<(&str, &str)> = BusFocus::ALL.iter().map(|f| (focus_key(*f), tr(f.label()))).collect();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (f, (_, label)) in BusFocus::ALL.iter().zip(&items) {
                if chip(ui, label, bus.focus == *f, accent).clicked()
                    && let Some(b) = m.bus_mut(id)
                {
                    b.focus = *f;
                }
            }
        });
        section_label(ui, tr("Routing"));
        super::fx::panel(ui, |ui| {
            let targets: Vec<(u8, String)> = std::iter::once((MASTER, tr("Master").to_string()))
                .chain(m.buses.iter().filter(|b| b.id != id).map(|b| (b.id, bus_label(b))))
                .collect();
            for (to, name) in targets {
                let level = m.bus(id).map_or(0.0, |b| b.send(to));
                if to != MASTER && level <= 0.0 && !m.can_send(id, to) {
                    continue;
                }
                let mut pct = level * 100.0;
                let label = tr("To {bus}").replace("{bus}", &name);
                if slider_row(ui, &label, &mut pct, 0.0..=100.0, "%", 0, false).changed() {
                    m.set_send(id, to, pct / 100.0);
                }
            }
        });
        section_label(ui, tr("Colour"));
        ui.horizontal(|ui| {
            for c in 0..BUS_COLORS {
                let (r, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                let col = BUS_COLOURS[c as usize];
                ui.painter().circle_filled(r.center(), 9.0, col);
                if bus.color == c {
                    ui.painter().circle_stroke(r.center(), 11.5, Stroke::new(2.0, Color32::WHITE));
                }
                if resp.clicked()
                    && let Some(b) = m.bus_mut(id)
                {
                    b.color = c;
                }
            }
        });
        ui.horizontal(|ui| {
            match &mut st.rename_bus {
                Some((bid, name)) if *bid == id => {
                    ui.add(egui::TextEdit::singleline(name).desired_width(160.0).char_limit(24));
                    if ui.button(tr("Save")).clicked() {
                        if let Some(b) = m.bus_mut(id) {
                            b.name = name.trim().chars().take(24).collect();
                        }
                        st.rename_bus = None;
                    }
                }
                _ => {
                    if ui.button(format!("✎ {}", tr("Name"))).clicked() {
                        st.rename_bus = Some((id, bus.name.clone()));
                    }
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(m.buses.len() > 1, egui::Button::new(format!("🗑 {}", tr("Remove bus")))).clicked() {
                    m.remove_bus(id);
                    st.selected = m.buses.first().map_or(MASTER, |b| b.id);
                }
            });
        });
    });
}

fn focus_key(f: BusFocus) -> &'static str {
    match f {
        BusFocus::All => "all",
        BusFocus::Mid => "mid",
        BusFocus::Side => "side",
        BusFocus::Left => "left",
        BusFocus::Right => "right",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fader_curve_round_trips() {
        for db in [-60.0, -48.0, -24.0, -6.0, 0.0, 6.0, 12.0] {
            assert!((fader_db(fader_position(db)) - db).abs() < 0.01, "{db}");
        }
        assert_eq!(fader_position(0.0), 0.75);
        assert_eq!(db_text(-60.0), "−∞");
        assert_eq!(db_text(3.0), "+3.0");
        assert_eq!(lufs_text(-200.0), "–");
    }

    #[test]
    fn knob_text_uses_units() {
        let k = fx::find("mochy.compressor").unwrap();
        assert_eq!(knob_text(&k.params[0], -18.0), "−18.0 dB");
    }

    #[test]
    fn mixer_page_draws_headless() {
        let ctx = egui::Context::default();
        let mut m = MixerSettings::default();
        m.add_slot(0, "mochy.space", fx::find("mochy.space").unwrap().defaults());
        m.add_slot(0, "mochy.compressor", fx::find("mochy.compressor").unwrap().defaults());
        let mut presets = Vec::new();
        let mut st = MixerView::default();
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    page(ui, &mut m, &mut presets, &mut st, Color32::from_rgb(0x6B, 0xBA, 0xF2));
                    mixer_card(ui, &mut m, Color32::WHITE);
                });
            });
            out.textures_delta.clear();
        }
        assert!(!st.back);
    }
}
