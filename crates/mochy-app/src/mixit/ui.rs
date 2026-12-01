//! Mix It on the local playlist page (Android `PlaylistModeBar.MixIt`,
//! `MixItActiveBanner`, `MixItTransitionConnectorRow`, `MixItEditorSheet`,
//! `MixItWaveformDeck`, `MixItPickers`), adapted to the desktop:
//!
//! - a "Mix It" button in the playlist header enters Mix It mode (and turns
//!   Mix It on for the playlist); a bar shows the custom count, the options
//!   (on/off, what unconfigured pairs do, reset all) and "Done";
//! - in Mix It mode a connector between every two songs shows the pair's
//!   transition (or the fallback) and opens the transition editor;
//! - the editor (a window): both songs' waveforms with the transition
//!   window, draggable cue points, presets, effects, fade curves, bass swap,
//!   beat-match mode / nudge / speed, voice / bass / instrument levels,
//!   preview in the player, save / reset / remove.

use std::collections::HashMap;
use std::sync::Arc;

use egui::{Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use mochy_audio::crossmix::TrackAnalysis;
use mochy_audio::crossmix::mixit::{
    self, MixItBeatMatchMode, MixItEffect, MixItPreset, MixItSpec, TempoSyncDirection, limits,
};
use mochy_audio::crossmix::styles::{fade_in, fade_out, ramp};
use mochy_core::mixit::{MixItFallback, PlaylistTransition};
use mochy_core::models::Song;
use mochy_core::settings::{AppSettings, TransitionMode};

use super::{EditorAnalyses, MixItStore};
use crate::actions::Ctx;
use crate::services::Services;
use crate::ui::i18n::tr;
use crate::widgets::{self, RowOpts, SURFACE, SURFACE_2, TEXT, TEXT_DIM, icons::Icon};

/// What the page asks the app to do.
pub enum MixItRequest {
    /// Play `songs` from `index`, jump to `at_secs` once it starts, with Mix
    /// It following `playlist_id`.
    Preview { playlist_id: String, songs: Arc<Vec<Song>>, index: usize, at_secs: f64 },
}

/// Page + editor state (one per app).
pub struct MixItUi {
    pub store: MixItStore,
    pub analyses: EditorAnalyses,
    svc: Option<Services>,
    /// The playlist whose page is in Mix It mode.
    mode: Option<String>,
    editor: Option<Editor>,
    requests: Vec<MixItRequest>,
    /// What "Your Transition Setting" currently means (fallback label).
    app_label: String,
    confirm_clear: bool,
}

struct Editor {
    playlist_id: String,
    songs: Arc<Vec<Song>>,
    index: usize,
    from: Song,
    to: Song,
    draft: PlaylistTransition,
    existed: bool,
    /// The user changed something (a smart draft won't replace it).
    touched: bool,
    /// The draft was seeded from analysis.
    seeded: bool,
}

impl MixItUi {
    pub fn new(svc: Option<Services>) -> Self {
        Self {
            store: MixItStore::new(svc.clone()),
            analyses: EditorAnalyses::default(),
            svc,
            mode: None,
            editor: None,
            requests: Vec::new(),
            app_label: "CrossMix".into(),
            confirm_clear: false,
        }
    }

    pub fn take_requests(&mut self) -> Vec<MixItRequest> {
        std::mem::take(&mut self.requests)
    }

    /// Keep the fallback label in step with Settings → Transitions.
    pub fn sync_settings(&mut self, s: &AppSettings) {
        self.app_label = match s.playback.transition_mode {
            TransitionMode::Crossmix => "CrossMix".into(),
            TransitionMode::AutoCrossfade => tr("Auto Crossfade").into(),
            TransitionMode::ManualCrossfade => format!("{} · {}s", tr("Crossfade"), s.playback.crossfade_duration_secs.round() as i32),
            TransitionMode::Off => tr("No transition").into(),
        };
    }

    fn fallback_label(&self, f: MixItFallback) -> String {
        match f {
            MixItFallback::AppDefault => self.app_label.clone(),
            MixItFallback::Crossmix => "CrossMix".into(),
            MixItFallback::AutoCrossfade => tr("Auto Crossfade").into(),
            MixItFallback::Off => tr("No transition").into(),
        }
    }

    pub fn in_mode(&self, playlist_id: &str) -> bool {
        self.mode.as_deref() == Some(playlist_id)
    }

    /// Header button: enter (or leave) Mix It mode.
    pub fn header_button(&mut self, ui: &mut Ui, cx: &mut Ctx, playlist_id: &str, songs: usize) {
        self.store.ensure_loaded(playlist_id);
        let on = self.in_mode(playlist_id);
        let r = widgets::accent_button(ui, Icon::AudioLab, tr("Mix It"), cx.accent, on)
            .on_hover_text(tr("Be your own DJ — customize every song transition"));
        if r.clicked() {
            if on {
                self.mode = None;
            } else if songs < 2 {
                if let Some(svc) = &self.svc {
                    svc.bus.toast(tr("Add at least 2 songs to customize transitions"));
                }
            } else {
                if !self.store.enabled(playlist_id) {
                    self.store.set_enabled(playlist_id, true);
                }
                self.mode = Some(playlist_id.to_string());
            }
        }
    }

    /// The Mix It bar (in mode) or the "Mix It active" banner, above the songs.
    pub fn bar(&mut self, ui: &mut Ui, cx: &mut Ctx, playlist_id: &str, list: &Arc<Vec<Song>>) {
        let Some(data) = self.store.get(playlist_id) else { return };
        let order: Vec<&str> = list.iter().map(|s| s.id.as_str()).collect();
        let count = data.active_count(&order);
        if self.in_mode(playlist_id) {
            egui::Frame::new().fill(SURFACE_2).corner_radius(12).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let title = if count > 0 { format!("{} · {count}", tr("Mix It")) } else { tr("Mix It").to_string() };
                    ui.label(RichText::new(title).strong().size(16.0).color(TEXT));
                    if !data.enabled {
                        ui.label(RichText::new(tr("Off")).color(TEXT_DIM));
                    }
                    ui.label(RichText::new(tr("Click a connector between two songs to craft its transition")).size(12.0).color(TEXT_DIM));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::accent_button(ui, Icon::Close, tr("Done"), cx.accent, true).clicked() {
                            self.mode = None;
                        }
                        let r = widgets::accent_button(ui, Icon::Settings, tr("Mix It Options"), cx.accent, false);
                        egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                            self.options_menu(ui, playlist_id, &data.fallback, data.enabled, count);
                        });
                    });
                });
            });
            ui.add_space(8.0);
        } else if data.enabled && list.len() >= 2 {
            let text = if count > 0 {
                format!("{} · {}", tr("Mix It active"), crate::ui::i18n::mixit_custom_count(count))
            } else {
                format!("{} · {} {}", tr("Mix It active"), tr("Unconfigured uses"), self.fallback_label(data.fallback))
            };
            egui::Frame::new().fill(SURFACE).corner_radius(10).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("◆").color(cx.accent));
                    ui.label(RichText::new(text).color(TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr("Open Mix It")).clicked() {
                            self.mode = Some(playlist_id.to_string());
                        }
                    });
                });
            });
            ui.add_space(8.0);
        }
    }

    fn options_menu(&mut self, ui: &mut Ui, playlist_id: &str, fallback: &MixItFallback, enabled: bool, count: usize) {
        ui.set_min_width(320.0);
        ui.label(RichText::new(tr("Mix It Options")).strong());
        let mut on = enabled;
        if ui.checkbox(&mut on, tr("Enable Mix It on this playlist")).changed() {
            self.store.set_enabled(playlist_id, on);
        }
        ui.label(RichText::new(tr("Turn off anytime without losing your saved custom mixes")).size(11.5).color(TEXT_DIM));
        ui.separator();
        ui.label(RichText::new(tr("Unconfigured Transitions")).strong());
        for f in MixItFallback::ALL {
            let label = if f == MixItFallback::AppDefault { format!("{} ({})", tr(f.label()), self.app_label) } else { tr(f.label()).to_string() };
            if ui.radio(*fallback == f, label).on_hover_text(tr(f.description())).clicked() {
                self.store.set_fallback(playlist_id, f);
            }
        }
        if count > 0 {
            ui.separator();
            let text = if self.confirm_clear {
                crate::ui::i18n::mixit_clear_confirm(count)
            } else {
                crate::ui::i18n::mixit_clear_all(count)
            };
            if ui.button(text).clicked() {
                if self.confirm_clear {
                    self.store.clear(playlist_id);
                    self.confirm_clear = false;
                } else {
                    self.confirm_clear = true;
                }
            }
        } else {
            self.confirm_clear = false;
        }
    }

    /// The song list; in Mix It mode with a connector between every two songs.
    pub fn song_list(&mut self, ui: &mut Ui, cx: &mut Ctx, playlist_id: &str, list: &Arc<Vec<Song>>, opts: RowOpts) {
        if !self.in_mode(playlist_id) {
            widgets::song_list(ui, cx, list, opts);
            return;
        }
        let data = self.store.get(playlist_id).unwrap_or_default();
        let by_pair: HashMap<(&str, &str), &PlaylistTransition> =
            data.transitions.iter().map(|t| ((t.from_song_id.as_str(), t.to_song_id.as_str()), t)).collect();
        let fallback = self.fallback_label(data.fallback);
        for i in 0..list.len() {
            widgets::song_row(ui, cx, list, i, opts);
            if i + 1 >= list.len() {
                continue;
            }
            let (a, b) = (&list[i], &list[i + 1]);
            let t = by_pair.get(&(a.id.as_str(), b.id.as_str())).copied();
            if connector(ui, cx, i, t, &fallback, data.enabled) {
                self.open_editor(playlist_id, list, i, t.cloned());
            }
        }
    }

    fn open_editor(&mut self, playlist_id: &str, list: &Arc<Vec<Song>>, index: usize, existing: Option<PlaylistTransition>) {
        let (from, to) = (list[index].clone(), list[index + 1].clone());
        let existed = existing.is_some();
        let draft = existing.unwrap_or_else(|| {
            let oa = self.analyses.cached(&from.id);
            let ia = self.analyses.cached(&to.id);
            mixit::default_draft(playlist_id, &from.id, &to.id, dur_ms(&from, oa.as_deref()), dur_ms(&to, ia.as_deref()), oa.as_deref(), ia.as_deref())
        });
        let seeded = existed || self.analyses.cached(&from.id).is_some_and(|a| a.is_beat_reliable());
        self.editor = Some(Editor { playlist_id: playlist_id.into(), songs: list.clone(), index, from, to, draft, existed, touched: false, seeded });
    }

    /// The transition editor window (called once per frame by the app).
    pub fn show_editor(&mut self, ctx: &egui::Context, accent: Color32) {
        let Some(mut ed) = self.editor.take() else { return };
        let svc = self.svc.clone();
        let out_a = self.analyses.get_or_start(svc.as_ref(), &ed.from);
        let in_a = self.analyses.get_or_start(svc.as_ref(), &ed.to);
        let reading = out_a.is_none() && self.analyses.busy(&ed.from.id) || in_a.is_none() && self.analyses.busy(&ed.to.id);
        if reading {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        // a fresh pair gets the smart draft once both songs are read (unless the user already moved things)
        if !ed.seeded && !ed.touched && out_a.as_ref().is_some_and(|a| a.is_beat_reliable()) {
            ed.draft = mixit::default_draft(
                &ed.playlist_id,
                &ed.from.id,
                &ed.to.id,
                dur_ms(&ed.from, out_a.as_deref()),
                dur_ms(&ed.to, in_a.as_deref()),
                out_a.as_deref(),
                in_a.as_deref(),
            );
            ed.seeded = true;
        }
        let mut open = true;
        let mut close = false;
        let title = format!("{} — {} → {}", tr("Transition Editor"), ed.from.title, ed.to.title);
        egui::Window::new(title)
            .id(egui::Id::unique("mochy_mixit_editor"))
            .collapsible(false)
            .resizable(true)
            .open(&mut open)
            .default_width(820.0)
            .default_height(640.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(ctx.content_rect().height() * 0.8).show(ui, |ui| {
                    close = self.editor_body(ui, &mut ed, out_a.as_deref(), in_a.as_deref(), reading, accent);
                });
            });
        if open && !close {
            self.editor = Some(ed);
        }
    }

    /// `true` = close the editor.
    fn editor_body(&mut self, ui: &mut Ui, ed: &mut Editor, out_a: Option<&TrackAnalysis>, in_a: Option<&TrackAnalysis>, reading: bool, accent: Color32) -> bool {
        let before = ed.draft.clone();
        let t = &mut ed.draft;
        let out_dur = dur_ms(&ed.from, out_a);
        let in_dur = dur_ms(&ed.to, in_a);
        ui.spacing_mut().item_spacing.y = 6.0;

        // tempo summary
        let mode = MixItBeatMatchMode::from_name(&t.beat_match_mode);
        let summary = mixit::describe_tempo_match(out_a, in_a, mode, t.custom_speed_ratio);
        ui.horizontal(|ui| {
            let arrow = match summary.direction {
                TempoSyncDirection::NaturalLock => "⇄",
                TempoSyncDirection::Song2ToSong1 => "←",
                TempoSyncDirection::Song1ToSong2 => "→",
                TempoSyncDirection::Gap => "≠",
                TempoSyncDirection::None => "·",
            };
            ui.label(RichText::new(format!("{arrow} {}", tr_dyn(&summary.title))).strong().color(if summary.is_locked { accent } else { TEXT }));
            if !summary.detail.is_empty() {
                ui.label(RichText::new(&summary.detail).color(TEXT_DIM));
            }
            if reading {
                ui.spinner();
                ui.label(RichText::new(tr("Reading…")).color(TEXT_DIM));
            }
        });
        ui.label(RichText::new(tr("Drag the waves to move each cue point · click the overview to jump")).size(11.5).color(TEXT_DIM));

        // decks
        let duration = t.duration_ms.clamp(limits::MIN_DURATION_MS, limits::MAX_DURATION_MS);
        let spec = MixItSpec::from_transition(t);
        let span = (duration as f64 * 2.2).max(duration as f64 + 8_000.0);
        let mut snap_needed = false;
        ui.label(RichText::new(format!("{} · {}", tr("Song 1 · Out"), ed.from.title)).color(TEXT));
        if let Some(ms) = overview(ui, ("ov1", ed.index), out_a, out_dur, t.out_start_ms, duration, accent) {
            t.out_start_ms = ms.clamp(0, (out_dur - 400).max(0));
            snap_needed = true;
        }
        let (d1, released1) = deck(ui, ("deck1", ed.index), out_a, t.out_start_ms, duration, span, accent, |p| fade_out(ramp(p, spec.out_fade_start, spec.out_fade_end)));
        if d1 != 0 {
            t.out_start_ms = (t.out_start_ms + d1).clamp(0, (out_dur - 400).max(0));
        }
        ui.add_space(4.0);
        ui.label(RichText::new(format!("{} · {}", tr("Song 2 · In"), ed.to.title)).color(TEXT));
        let (d2, released2) = deck(ui, ("deck2", ed.index), in_a, t.in_start_ms, duration, span, accent, |p| {
            if p < spec.in_fade_start { 0.0 } else { fade_in(ramp(p, spec.in_fade_start, spec.in_fade_end)) }
        });
        if d2 != 0 {
            t.in_start_ms = (t.in_start_ms + d2).clamp(0, (in_dur - 500).max(0));
        }
        if let Some(ms) = overview(ui, ("ov2", ed.index), in_a, in_dur, t.in_start_ms, duration, accent) {
            t.in_start_ms = ms.clamp(0, (in_dur - 500).max(0));
            snap_needed = true;
        }
        if t.snap_to_beat && (snap_needed || released1 || released2) {
            t.out_start_ms = mixit::snap_to_nearest_beat(t.out_start_ms, out_a, 180);
            t.in_start_ms = mixit::snap_to_nearest_beat(t.in_start_ms, in_a, 180);
        }

        // where and how long
        egui::Grid::new(("mixit_where", ed.index)).num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label(tr("Song 1 cue"));
            let mut s = t.out_start_ms as f64 / 1000.0;
            if ui.add(egui::Slider::new(&mut s, 0.0..=(out_dur as f64 / 1000.0)).custom_formatter(|v, _| widgets::fmt_time(v))).changed() {
                t.out_start_ms = (s * 1000.0) as i64;
            }
            ui.end_row();
            ui.label(tr("Song 2 entry"));
            let mut s = t.in_start_ms as f64 / 1000.0;
            if ui.add(egui::Slider::new(&mut s, 0.0..=(in_dur as f64 / 1000.0)).custom_formatter(|v, _| widgets::fmt_time(v))).changed() {
                t.in_start_ms = (s * 1000.0) as i64;
            }
            ui.end_row();
            ui.label(tr("Length"));
            let mut s = t.duration_ms as f64 / 1000.0;
            let range = limits::MIN_DURATION_MS as f64 / 1000.0..=limits::MAX_DURATION_MS as f64 / 1000.0;
            if ui.add(egui::Slider::new(&mut s, range).step_by(0.1).suffix(" s")).changed() {
                t.duration_ms = (s * 1000.0) as i64;
            }
            ui.end_row();
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut t.snap_to_beat, tr("Snap to Beat")).on_hover_text(tr("Lock drags to beats"));
            if ui.button(tr("Align Beats")).on_hover_text(tr("Lock nearest downbeats")).clicked() {
                (t.out_start_ms, t.in_start_ms) = mixit::auto_align(t.out_start_ms, t.in_start_ms, out_a, in_a);
            }
            if ui.button(tr("Snap length to beats")).clicked() {
                t.duration_ms = mixit::snap_duration_to_beats(t.duration_ms, out_a);
            }
            if ui.button(tr("Smart Auto Pick")).on_hover_text(tr("Finds a musical spot and matches beats automatically")).clicked() {
                *t = mixit::default_draft(&ed.playlist_id, &ed.from.id, &ed.to.id, out_dur, in_dur, out_a, in_a);
            }
        });

        // presets
        egui::CollapsingHeader::new(RichText::new(tr("DJ Presets")).strong()).id_salt(("mixit_presets", ed.index)).default_open(!ed.existed).show(ui, |ui| {
            ui.label(RichText::new(tr("Start from a curated DJ transition, then tweak freely")).size(11.5).color(TEXT_DIM));
            let beat_ms = out_a.and_then(|a| a.beat_ms()).map_or(500.0, |b| b as f64);
            ui.horizontal_wrapped(|ui| {
                for p in MixItPreset::ALL {
                    let sel = t.preset_name.as_deref() == Some(p.title);
                    if ui.selectable_label(sel, tr(p.title)).on_hover_text(tr(p.subtitle)).clicked() {
                        *t = p.apply_to(t, beat_ms);
                    }
                }
            });
        });

        // effects + fades
        egui::CollapsingHeader::new(RichText::new(tr("Effects")).strong()).id_salt(("mixit_fx", ed.index)).default_open(true).show(ui, |ui| {
            egui::Grid::new(("mixit_fx_grid", ed.index)).num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label(tr("Song 1 · Out"));
                effect_combo(ui, ("fx_out", ed.index), &mut t.out_effect, MixItEffect::outgoing_options());
                ui.end_row();
                ui.label(tr("Song 2 · In"));
                effect_combo(ui, ("fx_in", ed.index), &mut t.in_effect, MixItEffect::incoming_options());
                ui.end_row();
                ui.label(tr("Song 1 fades out"));
                fade_range(ui, &mut t.out_fade_start, &mut t.out_fade_end);
                ui.end_row();
                ui.label(tr("Song 2 fades in"));
                fade_range(ui, &mut t.in_fade_start, &mut t.in_fade_end);
                ui.end_row();
                ui.label(tr("Bass Swap"));
                ui.horizontal(|ui| {
                    ui.checkbox(&mut t.bass_swap, "").on_hover_text(tr("Swap kick on crossover"));
                    ui.add_enabled(t.bass_swap, egui::Slider::new(&mut t.swap_frac, 0.1..=0.95).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
                });
                ui.end_row();
            });
        });

        // beat-match
        egui::CollapsingHeader::new(RichText::new(tr("Beat-Match")).strong()).id_salt(("mixit_bm", ed.index)).default_open(false).show(ui, |ui| {
            ui.label(RichText::new(tr("Sync Mode")).color(TEXT));
            for m in MixItBeatMatchMode::ALL {
                if ui.radio(mode == m, tr(m.label())).on_hover_text(tr(m.subtitle())).clicked() {
                    t.beat_match_mode = m.name().into();
                }
            }
            ui.horizontal(|ui| {
                ui.label(tr("Beat Nudge"));
                ui.add(egui::Slider::new(&mut t.beat_nudge_ms, -limits::MAX_NUDGE_MS..=limits::MAX_NUDGE_MS).suffix(" ms"));
            });
            ui.horizontal(|ui| {
                ui.label(tr("Song 2 Speed"));
                let mut auto = t.custom_speed_ratio == 0.0;
                if ui.checkbox(&mut auto, tr("Auto")).changed() {
                    t.custom_speed_ratio = if auto { 0.0 } else { 1.0 };
                }
                if !auto {
                    ui.add(egui::Slider::new(&mut t.custom_speed_ratio, 0.80..=1.25).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
                }
            });
            if crate::controller::stretch_refused() {
                ui.label(RichText::new(tr("Crossmix now mixes without tempo changes on this PC")).size(11.5).color(TEXT_DIM));
            }
        });

        // sound mix (stems)
        egui::CollapsingHeader::new(RichText::new(tr("Sound Mix")).strong()).id_salt(("mixit_mix", ed.index)).default_open(false).show(ui, |ui| {
            egui::Grid::new(("mixit_mix_grid", ed.index)).num_columns(4).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("");
                ui.label(tr("Voice"));
                ui.label(tr("Bass & Drums"));
                ui.label(tr("Instruments"));
                ui.end_row();
                ui.label(tr("Song 1 · Out"));
                level(ui, &mut t.out_voice_level);
                level(ui, &mut t.out_bass_level);
                level(ui, &mut t.out_instrument_level);
                ui.end_row();
                ui.label(tr("Song 2 · In"));
                level(ui, &mut t.in_voice_level);
                level(ui, &mut t.in_bass_level);
                level(ui, &mut t.in_instrument_level);
                ui.end_row();
            });
            if ui.button(tr("Reset Levels")).clicked() {
                for v in [
                    &mut t.out_voice_level,
                    &mut t.out_bass_level,
                    &mut t.out_instrument_level,
                    &mut t.in_voice_level,
                    &mut t.in_bass_level,
                    &mut t.in_instrument_level,
                ] {
                    *v = 1.0;
                }
            }
        });

        // a manual edit of curves / effects drops the preset badge
        if t.preset_name.is_some() && preset_fields_changed(&before, t) && before.preset_name == t.preset_name {
            t.preset_name = None;
        }
        if *t != before {
            ed.touched = true;
        }

        ui.add_space(6.0);
        ui.label(RichText::new(mixit::display_label(&ed.draft)).color(accent));
        let mut close = false;
        ui.horizontal(|ui| {
            if widgets::accent_button(ui, Icon::Play, tr("Preview transition"), accent, false).clicked() {
                self.store.save(ed.draft.clone());
                ed.existed = true;
                let at = ((ed.draft.out_start_ms - 8_000).max(0)) as f64 / 1000.0;
                self.requests.push(MixItRequest::Preview { playlist_id: ed.playlist_id.clone(), songs: ed.songs.clone(), index: ed.index, at_secs: at });
            }
            if ui.button(tr("Reset")).clicked() {
                ed.draft = mixit::default_draft(&ed.playlist_id, &ed.from.id, &ed.to.id, out_dur, in_dur, out_a, in_a);
                if ed.existed {
                    self.store.remove(&ed.playlist_id, &ed.from.id, &ed.to.id);
                    ed.existed = false;
                    if let Some(svc) = &self.svc {
                        svc.bus.toast(tr("Transition reset to default"));
                    }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::accent_button(ui, Icon::Plus, tr("Save"), accent, true).clicked() {
                    self.store.save(ed.draft.clone());
                    if let Some(svc) = &self.svc {
                        svc.bus.toast(tr("Transition saved"));
                    }
                    close = true;
                }
                if ui.button(tr("Cancel")).clicked() {
                    close = true;
                }
            });
        });
        close
    }
}

fn preset_fields_changed(a: &PlaylistTransition, b: &PlaylistTransition) -> bool {
    a.out_effect != b.out_effect
        || a.in_effect != b.in_effect
        || a.out_fade_start != b.out_fade_start
        || a.out_fade_end != b.out_fade_end
        || a.in_fade_start != b.in_fade_start
        || a.in_fade_end != b.in_fade_end
        || a.bass_swap != b.bass_swap
        || a.swap_frac != b.swap_frac
}

/// The song's length in ms: the playlist's, else a complete analysis', else 4 min.
fn dur_ms(song: &Song, a: Option<&TrackAnalysis>) -> i64 {
    song.duration_secs
        .map(|d| (d * 1000.0) as i64)
        .filter(|d| *d > 0)
        .or_else(|| a.filter(|a| a.complete).map(|a| a.analyzed_ms))
        .unwrap_or(240_000)
}

/// Translate a summary title built from fixed phrases ("Match → Song 1"…);
/// titles with numbers in them pass through.
fn tr_dyn(s: &str) -> String {
    for k in ["Match → Song 1", "Match → Song 2", "Free Sync", "Sync Off", "Beat-Match"] {
        if s == k {
            return tr(k).to_string();
        }
    }
    s.replace("Synced", tr("Synced")).replace("Speed", tr("Speed"))
}

/// The connector between rows `i` and `i + 1`; `true` = open the editor.
fn connector(ui: &mut Ui, cx: &mut Ctx, i: usize, t: Option<&PlaylistTransition>, fallback: &str, enabled: bool) -> bool {
    let h = 30.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let hovered = resp.hovered();
    let p = ui.painter();
    let x = rect.left() + 28.0;
    let col = if t.is_some() && enabled { cx.accent } else { TEXT_DIM };
    p.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(2.0, col.gamma_multiply(0.6)));
    p.circle_filled(pos2(x, rect.center().y), 5.0, col);
    let pill = Rect::from_min_size(pos2(x + 16.0, rect.top() + 4.0), vec2((rect.width() - 60.0).min(460.0), h - 8.0));
    p.rect_filled(pill, CornerRadius::same(11), if hovered { Color32::from_white_alpha(18) } else { Color32::from_white_alpha(8) });
    let label = match t {
        Some(t) => mixit::display_label(t),
        None => format!("{} · {}", fallback, tr("Edit transition")),
    };
    p.text(pos2(pill.left() + 12.0, pill.center().y), Align2::LEFT_CENTER, label, FontId::proportional(12.5), if t.is_some() { TEXT } else { TEXT_DIM });
    let tag = if t.is_some() { tr("Customised") } else { tr("Edit") };
    p.text(pos2(pill.right() - 12.0, pill.center().y), Align2::RIGHT_CENTER, tag, FontId::proportional(11.5), col);
    let _ = i;
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn effect_combo(ui: &mut Ui, id: (&str, usize), name: &mut String, options: impl Iterator<Item = MixItEffect>) {
    let current = MixItEffect::from_name(name);
    egui::ComboBox::from_id_salt(id).selected_text(tr(current.label())).width(200.0).show_ui(ui, |ui| {
        for e in options {
            if ui.selectable_label(e == current, tr(e.label())).on_hover_text(tr(e.description())).clicked() {
                *name = e.name().to_string();
            }
        }
    });
    ui.label(RichText::new(tr(current.description())).size(11.0).color(TEXT_DIM));
}

fn fade_range(ui: &mut Ui, start: &mut f32, end: &mut f32) {
    ui.horizontal(|ui| {
        let pct = |v: f64, _| format!("{:.0}%", v * 100.0);
        ui.add(egui::Slider::new(start, 0.0..=0.95).custom_formatter(pct).text(tr("from")));
        ui.add(egui::Slider::new(end, 0.03..=1.0).custom_formatter(pct).text(tr("to")));
        if *end < *start + 0.03 {
            *end = (*start + 0.03).min(1.0);
        }
    });
}

fn level(ui: &mut Ui, v: &mut f32) {
    ui.add(egui::Slider::new(v, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
}

fn bar_color(accent: Color32, inside: bool) -> Color32 {
    if inside { accent } else { Color32::from_gray(110) }
}

/// The whole song as a thin strip with the window marked; a click / drag
/// jumps the cue there.
fn overview(ui: &mut Ui, id: (&str, usize), a: Option<&TrackAnalysis>, dur: i64, cue: i64, window: i64, accent: Color32) -> Option<i64> {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click_and_drag());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::same(4), SURFACE);
    let dur = dur.max(1) as f32;
    let bars = (rect.width() / 3.0) as usize;
    for b in 0..bars {
        let (t0, t1) = (b as f32 / bars as f32 * dur, (b + 1) as f32 / bars as f32 * dur);
        let (peak, _) = a.map_or((0.25, 0.2), |a| a.waveform_slice(t0 as i64, t1 as i64));
        let x = rect.left() + b as f32 * 3.0 + 1.0;
        let h = (rect.height() - 4.0) * peak.clamp(0.08, 1.0);
        let inside = t1 >= cue as f32 && t0 <= (cue + window) as f32;
        p.line_segment([pos2(x, rect.center().y - h / 2.0), pos2(x, rect.center().y + h / 2.0)], Stroke::new(2.0, bar_color(accent, inside).gamma_multiply(0.7)));
    }
    let wx0 = rect.left() + cue as f32 / dur * rect.width();
    let wx1 = rect.left() + (cue + window) as f32 / dur * rect.width();
    p.rect_stroke(Rect::from_x_y_ranges(wx0..=wx1.max(wx0 + 2.0), rect.y_range()), CornerRadius::same(2), Stroke::new(1.5, accent), egui::StrokeKind::Inside);
    let _ = id;
    if (resp.clicked() || resp.dragged())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let ms = ((pos.x - rect.left()) / rect.width() * dur) as i64 - window / 2;
        return Some(ms.max(0));
    }
    None
}

/// A zoomed deck: `span` ms around the window, which sits fixed in the
/// middle; dragging the wave shifts the cue. Returns (ms moved, released).
#[allow(clippy::too_many_arguments)]
fn deck(ui: &mut Ui, id: (&str, usize), a: Option<&TrackAnalysis>, cue: i64, window: i64, span: f64, accent: Color32, gain: impl Fn(f32) -> f32) -> (i64, bool) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 72.0), Sense::drag());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::same(8), SURFACE);
    let ms_per_px = span / rect.width() as f64;
    let view0 = cue as f64 - (span - window as f64) / 2.0;
    let to_x = |ms: f64| rect.left() + ((ms - view0) / ms_per_px) as f32;
    // the window
    let (wx0, wx1) = (to_x(cue as f64), to_x((cue + window) as f64));
    p.rect_filled(Rect::from_x_y_ranges(wx0..=wx1, rect.y_range()), CornerRadius::same(4), accent.gamma_multiply(0.12));
    // beats (bars brighter)
    if let Some(a) = a.filter(|a| a.is_beat_reliable()) {
        let bars: std::collections::HashSet<usize> = a.bar_beats.iter().copied().collect();
        for (i, &b) in a.beats_ms.iter().enumerate() {
            let x = to_x(b as f64);
            if x < rect.left() || x > rect.right() {
                continue;
            }
            let c = if bars.contains(&i) { Color32::from_white_alpha(46) } else { Color32::from_white_alpha(16) };
            p.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0, c));
        }
    }
    // the wave
    let step = 3.0f32;
    let bars_n = (rect.width() / step) as usize;
    for b in 0..bars_n {
        let x = rect.left() + b as f32 * step + 1.0;
        let t0 = view0 + (b as f64 * step as f64) * ms_per_px;
        let t1 = t0 + step as f64 * ms_per_px;
        if t1 < 0.0 {
            continue;
        }
        let (peak, body) = a.map_or((0.3, 0.2), |a| a.waveform_slice(t0 as i64, t1 as i64));
        let inside = t1 >= cue as f64 && t0 <= (cue + window) as f64;
        let col = bar_color(accent, inside);
        let hp = (rect.height() - 8.0) * peak.clamp(0.03, 1.0);
        let hb = (rect.height() - 8.0) * body.clamp(0.02, peak.max(0.02));
        let cy = rect.center().y;
        p.line_segment([pos2(x, cy - hp / 2.0), pos2(x, cy + hp / 2.0)], Stroke::new(2.0, col.gamma_multiply(0.45)));
        p.line_segment([pos2(x, cy - hb / 2.0), pos2(x, cy + hb / 2.0)], Stroke::new(2.0, col));
    }
    // the volume curve across the window
    let pts: Vec<egui::Pos2> = (0..=40)
        .map(|k| {
            let f = k as f32 / 40.0;
            pos2(wx0 + (wx1 - wx0) * f, rect.bottom() - 4.0 - gain(f) * (rect.height() - 8.0))
        })
        .collect();
    p.add(egui::Shape::line(pts, Stroke::new(1.6, Color32::from_rgb(0xFF, 0xD2, 0x4A))));
    p.text(pos2(wx0 + 4.0, rect.top() + 3.0), Align2::LEFT_TOP, widgets::fmt_time(cue as f64 / 1000.0), FontId::proportional(11.0), TEXT);
    let _ = id;
    let moved = if resp.dragged() { (-(resp.drag_delta().x as f64) * ms_per_px) as i64 } else { 0 };
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
    (moved, resp.drag_stopped())
}
