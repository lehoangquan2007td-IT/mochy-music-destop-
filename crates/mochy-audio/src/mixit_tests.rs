//! Mix It tests (port of Android `MixItEngineTest.kt`): planning a user's
//! transition anywhere in either song, beat-phase locking, beat-match modes,
//! presets, the evaluator's curves, every effect rendered through the lane
//! renderer, stem sliders, the bass swap, chained pre-roll fitting, the
//! waveform envelope, and crossmix without tempo change.

use std::sync::OnceLock;

use mochy_core::mixit::PlaylistTransition;

use crate::crossmix::analysis::{SAMPLE_RATE, StreamingTrackAnalyzer, TrackAnalysis, WAVEFORM_RATE_HZ};
use crate::crossmix::fx::LaneFx;
use crate::crossmix::mixit::*;
use crate::crossmix::planner::{TrackInput, plan};
use crate::crossmix::styles::{FxParams, Role, Style, headroom};
use crate::mix::StretchWatch;
use crate::transition::CrossmixOptions;

/// Kick-like 55–115 Hz thumps with accented downbeats and off-beat hats
/// (`synthTrack`), mono at the analyser's rate.
fn synth_track(bpm: f64, secs: usize, quiet_intro: usize) -> Vec<f32> {
    let rate = SAMPLE_RATE as usize;
    let mut out = vec![0f32; rate * secs];
    let beat = 60.0 / bpm;
    let mut seed = 11u32;
    let mut t = 0.25;
    let mut index = 0;
    while t < secs as f64 {
        let scale = if t < quiet_intro as f64 { 0.12 } else { 1.0 };
        let start = (t * rate as f64) as usize;
        let accent = if index % 4 == 0 { 1.0 } else { 0.55 };
        for i in 0..(0.12 * rate as f64) as usize {
            let n = start + i;
            if n >= out.len() {
                break;
            }
            let env = (-(i as f64) / (0.03 * rate as f64)).exp();
            let f = 55.0 + 60.0 * (-(i as f64) / (0.01 * rate as f64)).exp();
            out[n] += (scale * accent * 0.8 * env * (2.0 * std::f64::consts::PI * f * i as f64 / rate as f64).sin()) as f32;
        }
        let hat = ((t + beat / 2.0) * rate as f64) as usize;
        for i in 0..(0.03 * rate as f64) as usize {
            let n = hat + i;
            if n >= out.len() {
                break;
            }
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let r = (seed >> 9) as f32 / (1u32 << 23) as f32 * 2.0 - 1.0;
            out[n] += (scale * 0.12 * (-(i as f64) / (0.006 * rate as f64)).exp()) as f32 * r;
        }
        t += beat;
        index += 1;
    }
    out
}

fn analyze(samples: &[f32]) -> TrackAnalysis {
    let mut a = StreamingTrackAnalyzer::new();
    for c in samples.chunks(4096) {
        a.feed(c);
    }
    a.finish(true).expect("analysis")
}

fn track(bpm: u32) -> &'static TrackAnalysis {
    static T124: OnceLock<TrackAnalysis> = OnceLock::new();
    static T128: OnceLock<TrackAnalysis> = OnceLock::new();
    static T90: OnceLock<TrackAnalysis> = OnceLock::new();
    let cell = match bpm {
        124 => &T124,
        128 => &T128,
        _ => &T90,
    };
    cell.get_or_init(|| analyze(&synth_track(bpm as f64, 180, 0)))
}

fn transition(out_start: i64, in_start: i64, dur: i64) -> PlaylistTransition {
    PlaylistTransition { duration_ms: dur, ..PlaylistTransition::new("LP_TEST", "songA", "songB", out_start, in_start) }
}

fn phase_distance(a: f64, b: f64) -> f64 {
    let d = ((a - b) % 1.0 + 1.0) % 1.0;
    d.min(1.0 - d)
}

#[test]
fn waveform_envelope_captures_quiet_intro_vs_loud_drop() {
    assert_eq!(WAVEFORM_RATE_HZ, 32.0);
    let a = analyze(&synth_track(120.0, 40, 12));
    assert!(a.waveform.len() >= (38.0 * WAVEFORM_RATE_HZ) as usize, "{} buckets", a.waveform.len());
    let intro: f32 = (2..=10).map(|s| a.waveform_at(s * 1_000)).sum::<f32>() / 9.0;
    let drop: f32 = (18..=30).map(|s| a.waveform_at(s * 1_000)).sum::<f32>() / 13.0;
    assert!(drop > intro * 1.4, "drop {drop} vs intro {intro}");
    assert!(a.waveform.iter().all(|v| (0.0..=1.0).contains(v)));
    let (ip, ib) = a.waveform_slice(3_000, 6_000);
    let (dp, db) = a.waveform_slice(20_000, 23_000);
    assert!(ip >= ib - 1e-4 && dp >= db - 1e-4);
    assert!(dp > ip * 1.4, "drop peak {dp} vs intro peak {ip}");
    // a tail analysis placed at its real position keeps the waveform aligned
    let shifted = a.clone().shifted(10_000);
    assert!((shifted.waveform_at(30_000) - a.waveform_at(20_000)).abs() < 0.05);
}

#[test]
fn custom_transition_can_start_anywhere_in_song_1_and_enter_anywhere_in_song_2() {
    for (out_start, in_start, dur) in [(6_000, 45_000, 6_000), (88_000, 92_000, 10_000), (165_000, 0, 8_000)] {
        let t = PlaylistTransition { beat_match_mode: "OFF".into(), beat_nudge_ms: 35, ..transition(out_start, in_start, dur) };
        let p = build_plan(&t, 180_000, 180_000, Some(track(124)), Some(track(128)), true);
        assert_eq!(p.out_start_ms, out_start);
        assert!((p.in_media_at(0.0) - (in_start + 35) as f64).abs() <= 2.0, "in at {}", p.in_media_at(0.0));
        assert!((p.effective_length() as f64 * p.out_beat_ms - dur as f64).abs() <= 15.0);
        assert!(p.mix_it.is_some());
    }
}

#[test]
fn beat_matched_transitions_phase_lock_song_2_onto_song_1() {
    for (out_start, in_start, mode) in [(6_120, 45_210, "AUTO"), (88_340, 92_080, "MATCH_OUT"), (120_190, 30_410, "MATCH_IN"), (165_220, 0, "AUTO")] {
        let t = PlaylistTransition { beat_match_mode: mode.into(), beat_nudge_ms: 20, ..transition(out_start, in_start, 8_000) };
        let p = build_plan(&t, 180_000, 180_000, Some(track(124)), Some(track(128)), true);
        assert!(p.beat_matched, "{mode} not matched");
        let og = track(124).local_grid(out_start).unwrap();
        let ig = track(128).local_grid(in_start).unwrap();
        let aligned = p.in_media_at(0.0) - 20.0;
        let out_phase = (((out_start as f64 - og.first_beat_ms) / og.period_ms) % 1.0 + 1.0) % 1.0;
        let in_phase = (((aligned - ig.first_beat_ms) / p.in_media_per_beat) % 1.0 + 1.0) % 1.0;
        let err = phase_distance(out_phase, in_phase);
        assert!(err < 0.02, "{mode} at ({out_start},{in_start}): phase error {err} beats");
        assert!((aligned - in_start as f64).abs() <= p.in_media_per_beat + 5.0, "moved too far");
    }
}

#[test]
fn beat_match_modes_and_custom_speed() {
    let base = transition(90_000, 30_000, 8_000);
    let with = |mode: &str| PlaylistTransition { beat_match_mode: mode.into(), ..base.clone() };
    let (t124, t128, t90) = (Some(track(124)), Some(track(128)), Some(track(90)));

    let auto = build_plan(&with("AUTO"), 180_000, 180_000, t124, t128, true);
    assert!(auto.beat_matched);
    assert!((auto.out_speed as f64 - 128.0 / 124.0).abs() < 0.02, "out speed {}", auto.out_speed);
    assert!((auto.in_speed - 1.0).abs() < 0.001);

    let far = build_plan(&with("AUTO"), 180_000, 180_000, t124, t90, true);
    assert!(!far.beat_matched);
    assert_eq!((far.in_speed, far.out_speed), (1.0, 1.0));

    let mo = build_plan(&with("MATCH_OUT"), 180_000, 180_000, t124, t128, true);
    assert!(mo.beat_matched);
    assert!((mo.in_speed as f64 - 124.0 / 128.0).abs() < 0.02);
    assert!((mo.out_speed - 1.0).abs() < 0.001);

    let mi_up = build_plan(&with("MATCH_IN"), 180_000, 180_000, t124, t128, true);
    assert!(mi_up.beat_matched);
    assert!((mi_up.out_speed as f64 - 128.0 / 124.0).abs() < 0.02);
    let mi_down = build_plan(&with("MATCH_IN"), 180_000, 180_000, t128, t124, true);
    assert!(mi_down.beat_matched);
    assert!((mi_down.out_speed as f64 - 124.0 / 128.0).abs() < 0.02);
    assert!((mi_down.in_speed - 1.0).abs() < 0.001);

    let off = build_plan(&with("OFF"), 180_000, 180_000, t124, t128, true);
    assert!(!off.beat_matched);
    assert_eq!((off.in_speed, off.out_speed), (1.0, 1.0));

    let custom = build_plan(&PlaylistTransition { custom_speed_ratio: 1.06, ..base.clone() }, 180_000, 180_000, t124, t90, true);
    assert!(custom.beat_matched);
    assert!((custom.in_speed - 1.06).abs() < 0.001);
}

#[test]
fn without_tempo_change_only_songs_at_one_tempo_lock() {
    let base = transition(90_000, 30_000, 8_000);
    let close = build_plan(&base, 180_000, 180_000, Some(track(124)), Some(track(128)), false);
    assert!(!close.beat_matched, "124 → 128 needs a stretch");
    assert_eq!((close.in_speed, close.out_speed), (1.0, 1.0));
    let same = build_plan(&base, 180_000, 180_000, Some(track(124)), Some(track(124)), false);
    assert!(same.beat_matched);
    assert_eq!((same.in_speed, same.out_speed), (1.0, 1.0));
    let custom = build_plan(&PlaylistTransition { custom_speed_ratio: 1.06, ..base }, 180_000, 180_000, Some(track(124)), Some(track(90)), false);
    assert_eq!(custom.in_speed, 1.0, "a manual speed is never applied without stretching");

    // the automatic crossmix planner never asks for another speed either
    let opts = CrossmixOptions { stretches: false, ..CrossmixOptions::default() };
    let p = plan(TrackInput { duration_ms: 180_000, analysis: Some(track(124)) }, TrackInput { duration_ms: 180_000, analysis: Some(track(128)) }, &opts);
    assert_eq!((p.in_speed, p.out_speed), (1.0, 1.0), "{:?}", p.style);
    let stretched = plan(TrackInput { duration_ms: 180_000, analysis: Some(track(124)) }, TrackInput { duration_ms: 180_000, analysis: Some(track(128)) }, &CrossmixOptions::default());
    assert!(stretched.beat_matched, "with stretching the pair locks");
}

#[test]
fn stretch_watch_gives_up_once_when_stretching_cant_keep_up() {
    let mut w = StretchWatch::default();
    // light load over several windows: never
    for _ in 0..100 {
        assert!(!w.observe(0.001, 0.05));
    }
    // heavy load: refused exactly once
    let mut refused = 0;
    for _ in 0..100 {
        if w.observe(0.04, 0.05) {
            refused += 1;
        }
    }
    assert_eq!(refused, 1);
}

#[test]
fn tempo_summary_directions_without_key_codes() {
    let s = describe_tempo_match(Some(track(124)), Some(track(128)), MixItBeatMatchMode::Auto, 0.0);
    assert!(s.is_locked);
    assert_eq!(s.direction, TempoSyncDirection::Song1ToSong2);
    let text = format!("{} {}", s.title, s.detail);
    assert!(text.contains("BPM"), "{text}");
    assert!(!text.split(|c: char| !c.is_alphanumeric()).any(|w| w.len() >= 2 && w.len() <= 3 && w.ends_with(['A', 'B']) && w[..w.len() - 1].chars().all(|c| c.is_ascii_digit())));
    assert_eq!(describe_tempo_match(Some(track(124)), Some(track(128)), MixItBeatMatchMode::MatchOut, 0.0).direction, TempoSyncDirection::Song2ToSong1);
    assert_eq!(describe_tempo_match(Some(track(128)), Some(track(124)), MixItBeatMatchMode::MatchIn, 0.0).direction, TempoSyncDirection::Song1ToSong2);
    assert_eq!(describe_tempo_match(Some(track(124)), Some(track(124)), MixItBeatMatchMode::Auto, 0.0).direction, TempoSyncDirection::NaturalLock);
    assert_eq!(describe_tempo_match(Some(track(124)), Some(track(90)), MixItBeatMatchMode::Auto, 0.0).direction, TempoSyncDirection::Gap);
    assert_eq!(describe_tempo_match(Some(track(124)), Some(track(128)), MixItBeatMatchMode::Off, 0.0).direction, TempoSyncDirection::None);
}

#[test]
fn snap_and_auto_align_lock_cue_points_onto_the_grid() {
    let g = track(128).local_grid(60_000).unwrap();
    let beat = g.snap(60_000);
    assert!((snap_to_nearest_beat(beat + 55, Some(track(128)), 180) - beat).abs() <= 2);
    let (o, i) = auto_align(60_040, 30_045, Some(track(124)), Some(track(128)));
    assert!(o >= 0 && i >= 0);
    // durations round to a musical beat count
    let d = snap_duration_to_beats(7_700, Some(track(124)));
    assert!(d >= limits::MIN_DURATION_MS && d <= limits::MAX_DURATION_MS);
    assert_eq!(snap_duration_to_beats(3_900, None), 4_000);
}

#[test]
fn presets_produce_valid_curves_and_specs() {
    let base = PlaylistTransition::new("LP1", "a", "b", 60_000, 15_000);
    for preset in MixItPreset::ALL {
        let t = preset.apply_to(&base, 500.0);
        assert!((limits::MIN_DURATION_MS..=limits::MAX_DURATION_MS).contains(&t.duration_ms), "{}", preset.title);
        assert!(t.out_fade_start < t.out_fade_end && t.in_fade_start < t.in_fade_end, "{}", preset.title);
        let s = MixItSpec::from_transition(&t);
        assert_eq!(s.out_effect, preset.out_effect);
        assert_eq!(s.in_effect, preset.in_effect);
        assert_eq!((s.out_voice, s.out_bass, s.out_instrument), (1.0, 1.0, 1.0));
        assert_eq!(t.preset_name.as_deref(), Some(preset.title));
        assert!(display_label(&t).starts_with(preset.title));
    }
    // names round-trip; unknown names fall back to crossfade
    for e in MixItEffect::ALL {
        assert_eq!(MixItEffect::from_name(e.name()), e);
    }
    assert_eq!(MixItEffect::from_name("NOPE"), MixItEffect::Crossfade);
    assert!(MixItEffect::incoming_options().all(|e| e.for_incoming()));
    assert!(!MixItEffect::incoming_options().any(|e| e == MixItEffect::Backspin));
}

#[test]
fn evaluator_respects_custom_fade_curves() {
    let spec = MixItSpec {
        out_effect: MixItEffect::None,
        in_effect: MixItEffect::None,
        out_fade_start: 0.5,
        out_fade_end: 0.8,
        in_fade_start: 0.4,
        in_fade_end: 0.7,
        bass_swap: false,
        swap_frac: 0.6,
        ..MixItSpec::default()
    };
    let mut p = FxParams::default();
    spec.evaluate(Role::Outgoing, 4.0, 10.0, 6.0, &mut p);
    assert!((p.gain - 1.0).abs() < 1e-4);
    spec.evaluate(Role::Outgoing, 8.5, 10.0, 6.0, &mut p);
    assert!(p.gain.abs() < 1e-4);
    spec.evaluate(Role::Incoming, 3.5, 10.0, 6.0, &mut p);
    assert_eq!(p.gain, 0.0);
    spec.evaluate(Role::Incoming, 7.5, 10.0, 6.0, &mut p);
    assert!((p.gain - 1.0).abs() < 1e-4);
}

#[test]
fn early_and_ultra_short_transitions_never_start_before_zero() {
    for (out_start, in_start, dur) in [(0, 45_000, 2_000), (500, 60_000, 1_000), (1_000, 81_000, 500)] {
        let t = PlaylistTransition { beat_match_mode: "OFF".into(), ..transition(out_start, in_start, dur) };
        let p = build_plan(&t, 180_000, 180_000, Some(track(124)), Some(track(128)), true);
        assert!(p.out_media_at(p.in_start_beat) >= -0.01, "starts at {}", p.out_media_at(p.in_start_beat));
        assert_eq!(p.out_start_ms, out_start);
        assert!((p.in_media_at(0.0) - in_start as f64).abs() <= 2.0);
    }
}

#[test]
fn chained_short_transitions_fit_their_pre_roll() {
    let (t1_in, t2_out, t2_in) = (212_000i64, 216_000i64, 81_000i64);
    let t2 = PlaylistTransition { beat_match_mode: "OFF".into(), ..transition(t2_out, t2_in, 4_000) };
    let raw = build_plan(&t2, 240_000, 240_000, None, None, true);
    assert!((raw.in_start_beat + 4.0).abs() < 0.01, "4 beats of run-up, got {}", raw.in_start_beat);

    let fit2 = fit_custom_pre_roll(raw, 210_000, Some((t1_in + 2_000) as f64));
    assert!((fit2.in_start_beat + 4.0).abs() < 0.01);
    assert!((fit2.out_media_at(fit2.in_start_beat) - 214_000.0).abs() <= 1.0);
    assert!((fit2.in_media_at(0.0) - t2_in as f64).abs() <= 1.0);

    let fit3 = fit_custom_pre_roll(raw, 210_000, Some((t1_in + 3_000) as f64));
    assert!((fit3.in_start_beat + 2.0).abs() < 0.01);
    assert!((fit3.out_media_at(fit3.in_start_beat) - 215_000.0).abs() <= 1.0);

    for t1_dur in [4_000, 8_000] {
        let tight = fit_custom_pre_roll(raw, 210_000, Some((t1_in + t1_dur) as f64));
        assert!(tight.in_start_beat.abs() < 0.01, "no run-up after a {t1_dur} ms T1");
        assert!((tight.out_media_at(tight.in_start_beat) - t2_out as f64).abs() <= 1.0);
        assert_eq!(tight.in_start_ms(), t2_in);
    }
    // a seek to just before the cue shrinks the run-up instead of dropping the mix
    let seek = fit_custom_pre_roll(raw, t2_out - 1_000, None);
    assert!(seek.out_media_at(seek.in_start_beat) >= (t2_out - 401) as f64);

    assert_eq!(custom_analysis_budget_ms(t2_out, 210_000, 1.0), 1_500);
    assert!(custom_analysis_budget_ms(143_000, 0, 1.0) > 100_000);
}

#[test]
fn default_draft_seeds_from_the_crossmix_planner() {
    let d = default_draft("LP", "a", "b", 180_000, 180_000, Some(track(124)), Some(track(128)));
    assert!(d.out_start_ms > 100_000 && d.out_start_ms < 180_000, "starts at {}", d.out_start_ms);
    assert!((limits::MIN_DURATION_MS..=limits::MAX_DURATION_MS).contains(&d.duration_ms));
    assert!(d.out_fade_start < d.out_fade_end);
    let plain = default_draft("LP", "a", "b", 180_000, 180_000, None, None);
    assert_eq!(plain.duration_ms, limits::DEFAULT_DURATION_MS);
    assert_eq!(plain.out_start_ms, 180_000 - 8_000 - 2_000);
}

// ---------------------------------------------------------------------------
// rendering through the lane renderer
// ---------------------------------------------------------------------------

const RATE: u32 = 44_100;
const BEAT_MS: f64 = 500.0;
const ANCHOR_S: f64 = 2.0;
const BLOCK: usize = 128;

struct Rendered {
    input: Vec<f32>,
    output: Vec<f32>,
}

/// One side of a Mix It transition through [`LaneFx`] the way the decode
/// thread runs it: beat 0 at 2 s, 500 ms beats, parameters per 128 frames.
fn render(spec: MixItSpec, role: Role, length: f32, hz: f64, side_only: bool) -> Rendered {
    let end_beat = if role == Role::Outgoing { length + spec.tail_beats() as f32 + 2.0 } else { length + 8.0 };
    let secs = ANCHOR_S + end_beat as f64 * BEAT_MS / 1000.0 + 1.0;
    let frames = (secs * RATE as f64) as usize;
    let mut fx = LaneFx::new(RATE);
    if role == Role::Outgoing && spec.out_effect.uses_deck() {
        fx.enable_deck();
    }
    fx.set_gain(if role == Role::Outgoing { 1.0 } else { 0.0 });
    let swap = length * spec.swap_frac;
    let (mut p, mut other) = (FxParams::default(), FxParams::default());
    let mut input = Vec::with_capacity(frames);
    let mut output = Vec::with_capacity(frames);
    let mut block = vec![0f32; BLOCK * 2];
    let beat_step = (1000.0 / RATE as f64 / BEAT_MS) as f32;
    let mut f0 = 0;
    while f0 < frames {
        let n = BLOCK.min(frames - f0);
        for i in 0..n {
            let v = (0.5 * (2.0 * std::f64::consts::PI * hz * (f0 + i) as f64 / RATE as f64).sin()) as f32;
            input.push(v);
            block[2 * i] = v;
            block[2 * i + 1] = if side_only { -v } else { v };
        }
        let beat = ((f0 as f64 / RATE as f64 - ANCHOR_S) * 1000.0 / BEAT_MS) as f32;
        let mid = beat + beat_step * n as f32 * 0.5;
        spec.evaluate(role, mid, length, swap, &mut p);
        let other_role = if role == Role::Outgoing { Role::Incoming } else { Role::Outgoing };
        spec.evaluate(other_role, mid, length, swap, &mut other);
        let room = headroom(p.gain, other.gain);
        fx.process_at(&mut block[..n * 2], &p, room, BEAT_MS, beat, beat_step);
        for i in 0..n {
            output.push(block[2 * i]);
        }
        f0 += n;
    }
    Rendered { input, output }
}

fn rms(r: &Rendered, from_s: f64, to_s: f64) -> f64 {
    let (a, b) = ((from_s * RATE as f64) as usize, (to_s * RATE as f64) as usize);
    ((a..b).map(|i| (r.output[i] as f64).powi(2)).sum::<f64>() / (b - a) as f64).sqrt()
}

fn at_beat(beat: f32) -> usize {
    ((ANCHOR_S + beat as f64 * BEAT_MS / 1000.0) * RATE as f64) as usize
}

fn spec_with(out: MixItEffect, inc: MixItEffect) -> MixItSpec {
    MixItSpec { out_effect: out, in_effect: inc, ..MixItSpec::default() }
}

#[test]
fn every_effect_renders_cleanly_and_respects_boundaries() {
    for fx in MixItEffect::outgoing_options() {
        let r = render(spec_with(fx, MixItEffect::Crossfade), Role::Outgoing, 8.0, 440.0, false);
        let mut max_jump = 0f32;
        for i in 1..r.output.len() {
            let v = r.output[i];
            assert!(v.is_finite(), "out {fx:?} not finite at {i}");
            // desktop: the output stage's limiter catches summed tails; the lane itself stays sane
            assert!(v.abs() <= 1.5, "out {fx:?} at {v} ({i})");
            max_jump = max_jump.max((v - r.output[i - 1]).abs());
        }
        assert!(max_jump < 0.6, "out {fx:?} click {max_jump}");
        // untouched before beat 0
        for i in 0..at_beat(-1.0) {
            assert!((r.input[i] - r.output[i]).abs() < 2e-4, "out {fx:?} touched at {i}");
        }
        // nearly quiet by the end of the mix, where the decode thread drops the lane
        let end = at_beat(8.0 + fx.tail_beats().max(4) as f32 + 1.0).min(r.output.len());
        let tail_peak = r.output[end - (RATE as usize / 4)..end].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(tail_peak < 0.05, "out {fx:?} still at {tail_peak} where the mix ends");
    }
    for fx in MixItEffect::incoming_options() {
        let r = render(spec_with(MixItEffect::Crossfade, fx), Role::Incoming, 8.0, 440.0, false);
        let mut max_jump = 0f32;
        for i in 1..r.output.len() {
            let v = r.output[i];
            assert!(v.is_finite() && v.abs() <= 1.5, "in {fx:?} at {v} ({i})");
            max_jump = max_jump.max((v - r.output[i - 1]).abs());
        }
        assert!(max_jump < 0.6, "in {fx:?} click {max_jump}");
        for i in 0..at_beat(-1.0) {
            assert!(r.output[i].abs() < 1e-3, "in {fx:?} heard at {i}");
        }
        for i in at_beat(8.0 + 9.0)..r.output.len() {
            assert!((r.input[i] - r.output[i]).abs() < 2e-4, "in {fx:?} not dry at {i}: {} vs {}", r.output[i], r.input[i]);
        }
    }
}

#[test]
fn stem_sliders_cut_their_bands_and_release_to_dry() {
    let base = MixItSpec {
        out_effect: MixItEffect::None,
        in_effect: MixItEffect::None,
        out_fade_start: 0.85,
        out_fade_end: 0.99,
        in_fade_start: 0.01,
        in_fade_end: 0.15,
        bass_swap: false,
        ..MixItSpec::default()
    };
    let dry = rms(&render(base, Role::Outgoing, 16.0, 1_000.0, false), 4.5, 6.0);
    let cut = rms(&render(MixItSpec { out_voice: 0.0, ..base }, Role::Outgoing, 16.0, 1_000.0, false), 4.5, 6.0);
    assert!(cut < dry * 0.25, "voice cut {cut} vs dry {dry}");

    let dry = rms(&render(base, Role::Outgoing, 16.0, 60.0, false), 4.5, 6.0);
    let cut = rms(&render(MixItSpec { out_bass: 0.0, ..base }, Role::Outgoing, 16.0, 60.0, false), 4.5, 6.0);
    assert!(cut < dry * 0.12, "bass cut {cut} vs dry {dry}");

    let dry = rms(&render(base, Role::Outgoing, 16.0, 1_200.0, true), 4.5, 6.0);
    let cut = rms(&render(MixItSpec { out_instrument: 0.0, ..base }, Role::Outgoing, 16.0, 1_200.0, true), 4.5, 6.0);
    assert!(cut < dry * 0.25, "instrument cut {cut} vs dry {dry}");

    let inc = render(MixItSpec { in_voice: 0.0, in_bass: 0.0, in_instrument: 0.0, ..base }, Role::Incoming, 8.0, 1_000.0, false);
    assert!(inc.output.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
    let during = rms(&inc, 3.0, 4.2);
    let after = rms(&inc, 9.0, 10.0);
    assert!(during < after * 0.25, "incoming voice cut {during} vs dry {after}");
    for i in at_beat(8.0 + 9.0)..inc.output.len() {
        assert!((inc.input[i] - inc.output[i]).abs() < 2e-4, "not dry at {i}");
    }
}

#[test]
fn bass_swap_hands_the_kick_from_song_1_to_song_2() {
    let spec = MixItSpec { out_fade_start: 0.55, out_fade_end: 0.98, in_fade_start: 0.02, in_fade_end: 0.45, bass_swap: true, swap_frac: 0.5, ..MixItSpec::default() };
    // 16 beats from 2 s → swap on beat 8 = 6 s
    let out = render(spec, Role::Outgoing, 16.0, 60.0, false);
    let inc = render(spec, Role::Incoming, 16.0, 60.0, false);
    assert!(rms(&out, 4.4, 5.4) > 0.2, "out bass before the swap");
    assert!(rms(&out, 6.2, 6.8) < 0.02, "out bass after the swap: {}", rms(&out, 6.2, 6.8));
    assert!(rms(&inc, 4.4, 5.4) < 0.02, "in bass before the swap: {}", rms(&inc, 4.4, 5.4));
    assert!(rms(&inc, 6.2, 6.8) > 0.2, "in bass after the swap");
}

#[test]
fn deck_effects_move_the_record() {
    // a spin-back / tape stop / loop roll changes what's heard right before the cut
    for fx in [MixItEffect::Backspin, MixItEffect::TapeStop, MixItEffect::LoopRoll] {
        let spec = MixItSpec { out_fade_start: 0.9, out_fade_end: 0.99, ..spec_with(fx, MixItEffect::None) };
        let r = render(spec, Role::Outgoing, 8.0, 440.0, false);
        let (a, b) = (at_beat(6.5), at_beat(7.5));
        let diff: f32 = (a..b).map(|i| (r.output[i] - r.input[i]).abs()).sum::<f32>() / (b - a) as f32;
        assert!(diff > 0.02, "{fx:?} left the record alone ({diff})");
    }
}

#[test]
fn new_crossmix_styles_render_cleanly() {
    let new = [
        Style::Backspin,
        Style::RewindWash,
        Style::TapeStop,
        Style::PowerDown,
        Style::LoopRoll,
        Style::StutterGate,
        Style::RiserBuild,
        Style::Downlifter,
        Style::PhaserGlide,
        Style::LofiMelt,
        Style::SpatialOrbit,
        Style::DopplerPass,
        Style::GateFade,
    ];
    for style in new {
        let len = style.lengths()[0] as f32;
        let swap = style.swap_at(len as u32) as f32;
        let mut fx = LaneFx::new(RATE);
        if style.uses_deck() {
            fx.enable_deck();
        }
        let mut p = FxParams::default();
        let beat_step = (1000.0 / RATE as f64 / BEAT_MS) as f32;
        let total = at_beat(len + style.tail_beats() as f32 + 1.0);
        let mut block = vec![0f32; BLOCK * 2];
        let mut prev = 0f32;
        let mut f0 = 0;
        while f0 < total {
            for i in 0..BLOCK {
                let v = (0.5 * (2.0 * std::f64::consts::PI * 220.0 * (f0 + i) as f64 / RATE as f64).sin()) as f32;
                block[2 * i] = v;
                block[2 * i + 1] = v;
            }
            let beat = ((f0 as f64 / RATE as f64 - ANCHOR_S) * 1000.0 / BEAT_MS) as f32;
            style.evaluate(Role::Outgoing, beat + beat_step * 64.0, len, swap, 0, &mut p);
            fx.process_at(&mut block, &p, 1.0, BEAT_MS, beat, beat_step);
            for i in 0..BLOCK {
                let v = block[2 * i];
                assert!(v.is_finite() && v.abs() < 2.0, "{style:?} at {v}");
                assert!((v - prev).abs() < 0.8, "{style:?} click");
                prev = v;
            }
            f0 += BLOCK;
        }
        assert!(Style::from_id(style.id()) == Some(style));
    }
}
