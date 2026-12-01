//! Mix It (port of Android `mixit/MixItModels.kt` + `mixit/MixItEngine.kt`):
//! the effects, presets and beat-match modes of a user-crafted playlist
//! transition, the per-block evaluator that turns one into [`FxParams`],
//! and the planner that turns a [`PlaylistTransition`] into a beat-locked
//! crossmix [`Plan`] starting exactly where the user put it — anywhere in
//! Song 1, entering anywhere in Song 2.

use std::f32::consts::PI;

use mochy_core::mixit::PlaylistTransition;

use super::analysis::TrackAnalysis;
use super::planner::{Plan, TrackInput, plan};
use super::styles::{Deck, FxParams, OPEN_HZ, Role, Style, cut_at, entry_high_pass, fade_in, fade_out, ramp, smooth, sweep};
use crate::transition::CrossmixOptions;

/// Effects for Song 1 (outgoing) or Song 2 (incoming) (`MixItEffect`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MixItEffect {
    None,
    #[default]
    Crossfade,
    Echo,
    DubEcho,
    Reverb,
    LowPass,
    HighPass,
    Backspin,
    TapeStop,
    LoopRoll,
    StutterGate,
    Riser,
    Phaser,
    LofiMelt,
    Orbit,
    Dampen,
}

impl MixItEffect {
    pub const ALL: [MixItEffect; 16] = [
        MixItEffect::None,
        MixItEffect::Crossfade,
        MixItEffect::Echo,
        MixItEffect::DubEcho,
        MixItEffect::Reverb,
        MixItEffect::LowPass,
        MixItEffect::HighPass,
        MixItEffect::Backspin,
        MixItEffect::TapeStop,
        MixItEffect::LoopRoll,
        MixItEffect::StutterGate,
        MixItEffect::Riser,
        MixItEffect::Phaser,
        MixItEffect::LofiMelt,
        MixItEffect::Orbit,
        MixItEffect::Dampen,
    ];

    /// Android enum name (stored in [`PlaylistTransition`]).
    pub fn name(self) -> &'static str {
        match self {
            MixItEffect::None => "NONE",
            MixItEffect::Crossfade => "CROSSFADE",
            MixItEffect::Echo => "ECHO",
            MixItEffect::DubEcho => "DUB_ECHO",
            MixItEffect::Reverb => "REVERB",
            MixItEffect::LowPass => "LOW_PASS",
            MixItEffect::HighPass => "HIGH_PASS",
            MixItEffect::Backspin => "BACKSPIN",
            MixItEffect::TapeStop => "TAPE_STOP",
            MixItEffect::LoopRoll => "LOOP_ROLL",
            MixItEffect::StutterGate => "STUTTER_GATE",
            MixItEffect::Riser => "RISER",
            MixItEffect::Phaser => "PHASER",
            MixItEffect::LofiMelt => "LOFI_MELT",
            MixItEffect::Orbit => "ORBIT",
            MixItEffect::Dampen => "DAMPEN",
        }
    }

    /// Unknown names fall back to `Crossfade` (Android `fromName`).
    pub fn from_name(name: &str) -> Self {
        Self::ALL.into_iter().find(|e| e.name() == name).unwrap_or(MixItEffect::Crossfade)
    }

    pub fn label(self) -> &'static str {
        match self {
            MixItEffect::None => "None",
            MixItEffect::Crossfade => "Crossfade",
            MixItEffect::Echo => "Echo",
            MixItEffect::DubEcho => "Dub Echo",
            MixItEffect::Reverb => "Reverb Wash",
            MixItEffect::LowPass => "Low-Pass Sweep",
            MixItEffect::HighPass => "High-Pass Lift",
            MixItEffect::Backspin => "Vinyl Backspin",
            MixItEffect::TapeStop => "Tape Stop",
            MixItEffect::LoopRoll => "Loop Roll",
            MixItEffect::StutterGate => "Stutter Gate",
            MixItEffect::Riser => "Energy Riser",
            MixItEffect::Phaser => "Phaser Glide",
            MixItEffect::LofiMelt => "Lo-Fi Melt",
            MixItEffect::Orbit => "3D Orbit",
            MixItEffect::Dampen => "Fade to Far",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            MixItEffect::None => "Clean volume curve only, no extra audio effect",
            MixItEffect::Crossfade => "Smooth, natural blend with gentle top-end softening",
            MixItEffect::Echo => "Beat-synced echo repeats that trail smoothly into the next track",
            MixItEffect::DubEcho => "Bouncing left-right stereo echo with warm dark repeats",
            MixItEffect::Reverb => "Spacious hall tail that melts the track into the atmosphere",
            MixItEffect::LowPass => "Warm muffled sweep like music playing from behind a club wall",
            MixItEffect::HighPass => "Airy sweep that lifts the bass out so the next drop hits hard",
            MixItEffect::Backspin => "Classic DJ turntable pull-back right before the next song hits",
            MixItEffect::TapeStop => "Slows the track down to a stop like turning off a vinyl deck",
            MixItEffect::LoopRoll => "Beat repeats faster and faster (1 → 1/2 → 1/4 → 1/8) into the drop",
            MixItEffect::StutterGate => "Rhythmic beat-synced chopper pulsing in time with the groove",
            MixItEffect::Riser => "Sweeping white-noise swell that builds hype into the next track",
            MixItEffect::Phaser => "Swooshing jet-plane stereo swirl across the transition",
            MixItEffect::LofiMelt => "Warm retro bit-crushed texture that dissolves across the mix",
            MixItEffect::Orbit => "Circling spatial stereo movement wrapping around your ears",
            MixItEffect::Dampen => "Softly pulls the song into the distance behind the incoming track",
        }
    }

    pub fn for_outgoing(self) -> bool {
        true
    }

    pub fn for_incoming(self) -> bool {
        !matches!(
            self,
            MixItEffect::DubEcho
                | MixItEffect::Backspin
                | MixItEffect::TapeStop
                | MixItEffect::LoopRoll
                | MixItEffect::StutterGate
                | MixItEffect::Riser
                | MixItEffect::Dampen
        )
    }

    /// Beats the outgoing effect keeps ringing after the window (echo / reverb tails).
    pub fn tail_beats(self) -> u32 {
        match self {
            MixItEffect::Echo => 10,
            MixItEffect::DubEcho | MixItEffect::Reverb => 12,
            MixItEffect::Riser => 4,
            MixItEffect::Orbit | MixItEffect::Dampen => 6,
            _ => 0,
        }
    }

    /// Plays from the deck's recording (the lane must keep one).
    pub fn uses_deck(self) -> bool {
        matches!(self, MixItEffect::Backspin | MixItEffect::TapeStop | MixItEffect::LoopRoll)
    }

    pub fn outgoing_options() -> impl Iterator<Item = MixItEffect> {
        Self::ALL.into_iter().filter(|e| e.for_outgoing())
    }

    pub fn incoming_options() -> impl Iterator<Item = MixItEffect> {
        Self::ALL.into_iter().filter(|e| e.for_incoming())
    }
}

/// How tempos align across a transition (`MixItBeatMatchMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MixItBeatMatchMode {
    #[default]
    Auto,
    MatchOut,
    MatchIn,
    Off,
}

impl MixItBeatMatchMode {
    pub const ALL: [MixItBeatMatchMode; 4] = [MixItBeatMatchMode::Auto, MixItBeatMatchMode::MatchOut, MixItBeatMatchMode::MatchIn, MixItBeatMatchMode::Off];

    pub fn name(self) -> &'static str {
        match self {
            MixItBeatMatchMode::Auto => "AUTO",
            MixItBeatMatchMode::MatchOut => "MATCH_OUT",
            MixItBeatMatchMode::MatchIn => "MATCH_IN",
            MixItBeatMatchMode::Off => "OFF",
        }
    }

    pub fn from_name(name: &str) -> Self {
        Self::ALL.into_iter().find(|m| m.name() == name).unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            MixItBeatMatchMode::Auto => "Smart Auto",
            MixItBeatMatchMode::MatchOut => "Match Song 1",
            MixItBeatMatchMode::MatchIn => "Match Song 2",
            MixItBeatMatchMode::Off => "Original Speeds",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            MixItBeatMatchMode::Auto => "Automatically locks beats when tempos are close",
            MixItBeatMatchMode::MatchOut => "Adjusts Song 2 to match Song 1's beat during the mix",
            MixItBeatMatchMode::MatchIn => "Gently ramps Song 1 up to Song 2's beat before mixing",
            MixItBeatMatchMode::Off => "Never changes either song's playback speed",
        }
    }
}

/// Limits of the editor and the planner (`MixItLimits`).
pub mod limits {
    pub const MIN_DURATION_MS: i64 = 500;
    pub const MAX_DURATION_MS: i64 = 28_000;
    pub const DEFAULT_DURATION_MS: i64 = 8_000;
    pub const MIN_TRACK_MS: i64 = 2_000;
    pub const MAX_AUTO_SPEED_UP: f32 = 0.15;
    pub const MAX_MANUAL_SPEED_SHIFT: f32 = 0.25;
    pub const MAX_NUDGE_MS: i32 = 200;
}

/// One-tap DJ presets (`MixItPreset`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MixItPreset {
    pub title: &'static str,
    pub subtitle: &'static str,
    pub duration_beats: u32,
    pub out_effect: MixItEffect,
    pub in_effect: MixItEffect,
    pub out_fade: (f32, f32),
    pub in_fade: (f32, f32),
    pub bass_swap: bool,
    pub swap_frac: f32,
}

impl MixItPreset {
    pub const ALL: [MixItPreset; 10] = [
        MixItPreset {
            title: "Smooth Blend",
            subtitle: "Effortless, balanced fade with clean bass hand-off",
            duration_beats: 12,
            out_effect: MixItEffect::Crossfade,
            in_effect: MixItEffect::Crossfade,
            out_fade: (0.20, 0.95),
            in_fade: (0.05, 0.80),
            bass_swap: true,
            swap_frac: 0.50,
        },
        MixItPreset {
            title: "Club Bass Swap",
            subtitle: "Both tracks ride together, then the kick swaps dead on the beat",
            duration_beats: 16,
            out_effect: MixItEffect::Crossfade,
            in_effect: MixItEffect::HighPass,
            out_fade: (0.52, 0.98),
            in_fade: (0.02, 0.48),
            bass_swap: true,
            swap_frac: 0.50,
        },
        MixItPreset {
            title: "Echo Drop",
            subtitle: "Song 1 echoes out on the beat as Song 2 hits clean",
            duration_beats: 8,
            out_effect: MixItEffect::Echo,
            in_effect: MixItEffect::None,
            out_fade: (0.55, 0.82),
            in_fade: (0.72, 0.92),
            bass_swap: false,
            swap_frac: 0.78,
        },
        MixItPreset {
            title: "Filter Ride",
            subtitle: "Warm low-pass melt out while Song 2 opens up bright",
            duration_beats: 16,
            out_effect: MixItEffect::LowPass,
            in_effect: MixItEffect::HighPass,
            out_fade: (0.35, 0.98),
            in_fade: (0.05, 0.65),
            bass_swap: true,
            swap_frac: 0.50,
        },
        MixItPreset {
            title: "Dreamy Reverb",
            subtitle: "Floating hall wash that melts two vibes together",
            duration_beats: 16,
            out_effect: MixItEffect::Reverb,
            in_effect: MixItEffect::Reverb,
            out_fade: (0.15, 0.88),
            in_fade: (0.25, 0.92),
            bass_swap: true,
            swap_frac: 0.55,
        },
        MixItPreset {
            title: "Vinyl Backspin",
            subtitle: "Quick DJ turntable spin-back straight into the next track",
            duration_beats: 6,
            out_effect: MixItEffect::Backspin,
            in_effect: MixItEffect::None,
            out_fade: (0.75, 0.88),
            in_fade: (0.82, 0.92),
            bass_swap: false,
            swap_frac: 0.85,
        },
        MixItPreset {
            title: "Tape Stop",
            subtitle: "Deck powers down to a halt, then Song 2 drops in hard",
            duration_beats: 6,
            out_effect: MixItEffect::TapeStop,
            in_effect: MixItEffect::None,
            out_fade: (0.72, 0.88),
            in_fade: (0.84, 0.93),
            bass_swap: false,
            swap_frac: 0.86,
        },
        MixItPreset {
            title: "Hype Loop Roll",
            subtitle: "Rapid-fire beat roll build-up straight into the drop",
            duration_beats: 8,
            out_effect: MixItEffect::LoopRoll,
            in_effect: MixItEffect::None,
            out_fade: (0.82, 0.94),
            in_fade: (0.88, 0.95),
            bass_swap: false,
            swap_frac: 0.90,
        },
        MixItPreset {
            title: "Lo-Fi Melt",
            subtitle: "Retro crushed shimmer dissolving into the next song",
            duration_beats: 12,
            out_effect: MixItEffect::LofiMelt,
            in_effect: MixItEffect::LofiMelt,
            out_fade: (0.22, 0.95),
            in_fade: (0.12, 0.82),
            bass_swap: true,
            swap_frac: 0.50,
        },
        MixItPreset {
            title: "3D Orbit",
            subtitle: "Songs swirl around your head as they trade places",
            duration_beats: 16,
            out_effect: MixItEffect::Orbit,
            in_effect: MixItEffect::Orbit,
            out_fade: (0.25, 0.95),
            in_fade: (0.10, 0.80),
            bass_swap: true,
            swap_frac: 0.50,
        },
    ];

    /// `base` with this preset's curves and effects, sized to `beat_ms`.
    pub fn apply_to(&self, base: &PlaylistTransition, beat_ms: f64) -> PlaylistTransition {
        let duration = ((self.duration_beats as f64 * beat_ms) as i64).clamp(limits::MIN_DURATION_MS, limits::MAX_DURATION_MS);
        PlaylistTransition {
            duration_ms: duration,
            out_effect: self.out_effect.name().into(),
            in_effect: self.in_effect.name().into(),
            out_fade_start: self.out_fade.0,
            out_fade_end: self.out_fade.1,
            in_fade_start: self.in_fade.0,
            in_fade_end: self.in_fade.1,
            bass_swap: self.bass_swap,
            swap_frac: self.swap_frac,
            beat_match_mode: MixItBeatMatchMode::Auto.name().into(),
            preset_name: Some(self.title.into()),
            ..base.clone()
        }
    }
}

/// The DSP side of a transition, carried by [`Plan::mix_it`] (`MixItSpec`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MixItSpec {
    pub out_effect: MixItEffect,
    pub in_effect: MixItEffect,
    pub out_fade_start: f32,
    pub out_fade_end: f32,
    pub in_fade_start: f32,
    pub in_fade_end: f32,
    pub bass_swap: bool,
    pub swap_frac: f32,
    pub out_voice: f32,
    pub out_bass: f32,
    pub out_instrument: f32,
    pub in_voice: f32,
    pub in_bass: f32,
    pub in_instrument: f32,
}

impl Default for MixItSpec {
    fn default() -> Self {
        MixItSpec {
            out_effect: MixItEffect::Crossfade,
            in_effect: MixItEffect::Crossfade,
            out_fade_start: 0.2,
            out_fade_end: 0.95,
            in_fade_start: 0.05,
            in_fade_end: 0.85,
            bass_swap: true,
            swap_frac: 0.5,
            out_voice: 1.0,
            out_bass: 1.0,
            out_instrument: 1.0,
            in_voice: 1.0,
            in_bass: 1.0,
            in_instrument: 1.0,
        }
    }
}

fn finite_in(v: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if v.is_finite() { v.clamp(min, max.max(min)) } else { fallback }
}

impl MixItSpec {
    pub fn tail_beats(&self) -> u32 {
        self.out_effect.tail_beats()
    }

    pub fn from_transition(t: &PlaylistTransition) -> Self {
        let o_start = finite_in(t.out_fade_start, 0.0, 0.95, 0.2);
        let o_end = finite_in(t.out_fade_end, o_start + 0.03, 1.0, 0.95);
        let i_start = finite_in(t.in_fade_start, 0.0, 0.95, 0.05);
        let i_end = finite_in(t.in_fade_end, i_start + 0.03, 1.0, 0.8);
        MixItSpec {
            out_effect: MixItEffect::from_name(&t.out_effect),
            in_effect: MixItEffect::from_name(&t.in_effect),
            out_fade_start: o_start,
            out_fade_end: o_end,
            in_fade_start: i_start,
            in_fade_end: i_end,
            bass_swap: t.bass_swap,
            swap_frac: finite_in(t.swap_frac, 0.1, 0.95, 0.5),
            out_voice: finite_in(t.out_voice_level, 0.0, 1.0, 1.0),
            out_bass: finite_in(t.out_bass_level, 0.0, 1.0, 1.0),
            out_instrument: finite_in(t.out_instrument_level, 0.0, 1.0, 1.0),
            in_voice: finite_in(t.in_voice_level, 0.0, 1.0, 1.0),
            in_bass: finite_in(t.in_bass_level, 0.0, 1.0, 1.0),
            in_instrument: finite_in(t.in_instrument_level, 0.0, 1.0, 1.0),
        }
    }

    /// Fill `out` for one side at transition `beat` (`MixItScriptEvaluator`):
    /// untouched before beat 0 (outgoing), silent before it (incoming),
    /// quiet after `length` + tail (outgoing), dry once settled (incoming).
    pub fn evaluate(&self, role: Role, beat: f32, length: f32, swap: f32, out: &mut FxParams) {
        out.reset();
        let len = length.max(0.5);
        let p = (beat / len).clamp(0.0, 1.0);
        let outgoing = role == Role::Outgoing;
        if !outgoing && beat < 0.0 {
            out.gain = 0.0;
            return;
        }
        if outgoing && beat <= 0.0 {
            out.gain = 1.0;
            return;
        }
        if outgoing {
            let fade = ramp(p, self.out_fade_start, self.out_fade_end);
            out.gain = fade_out(fade);
            apply_outgoing(self.out_effect, beat, len, p, fade, self.out_fade_end, out);
            // the stem sliders engage over the first 15% so beat 0 never clicks
            let env = smooth(ramp(p, 0.0, 0.15));
            stem_mix(self.out_voice, self.out_bass, self.out_instrument, env, out);
            // a beat after the window nothing new goes into the echoes and room
            let feed = cut_at(beat, len + 1.0);
            out.echo_send *= feed;
            out.reverb_send *= feed;
            out.noise_level *= feed;
            if beat >= len + 0.1 {
                out.gain = 0.0;
                out.deck = Deck::Live;
            }
        } else {
            let fade = ramp(p, self.in_fade_start, self.in_fade_end);
            out.gain = if p < self.in_fade_start { 0.0 } else { fade_in(fade) };
            if beat <= len + 4.0 {
                apply_incoming(self.in_effect, beat, len, p, fade, self.in_fade_start, self.in_fade_end, out);
                // hold the incoming stem mix across the blend, then release back to the dry song
                let release = 1.0 - smooth(ramp(beat, len * 0.85, len + 2.0));
                if p >= self.in_fade_start && release > 0.001 {
                    stem_mix(self.in_voice, self.in_bass, self.in_instrument, release, out);
                }
            }
        }
        // a 24 dB/oct bass hand-off over half a beat ending on the swap
        if self.bass_swap && beat >= 0.0 && beat <= len + 1.0 {
            let handed = ramp(beat, swap - 0.5, swap);
            let cut = if outgoing { handed } else { 1.0 - handed };
            out.bass_cut = out.bass_cut.max(cut);
        }
        if !outgoing && beat > len + 0.5 {
            out.bass_cut = 0.0;
        }
        if outgoing && beat >= len {
            out.bass_cut = 0.0;
        }
    }
}

/// Voice / bass / instrument reduction, smoothly (`applyStemMix`).
fn stem_mix(voice: f32, bass: f32, instrument: f32, envelope: f32, out: &mut FxParams) {
    let env = envelope.clamp(0.0, 1.0);
    if env <= 0.001 {
        return;
    }
    let voice_cut = (1.0 - voice.clamp(0.0, 1.0)) * env;
    let bass_cut = (1.0 - bass.clamp(0.0, 1.0)) * env;
    let inst_cut = (1.0 - instrument.clamp(0.0, 1.0)) * env;
    if voice_cut > 0.001 {
        out.vocal_center_cut = out.vocal_center_cut.max(voice_cut);
        out.mid_band *= 1.0 - 0.55 * voice_cut;
    }
    if bass_cut > 0.001 {
        out.low_band *= 1.0 - bass_cut;
        if bass_cut > 0.65 {
            out.bass_cut = out.bass_cut.max(((bass_cut - 0.65) / 0.35).clamp(0.0, 1.0));
        }
    }
    if inst_cut > 0.001 {
        out.high_band *= 1.0 - 0.85 * inst_cut;
        out.side_cut = out.side_cut.max(inst_cut);
        // keep the low end a little lower too when isolating the voice with the bass kept
        if bass > 0.85 && inst_cut > 0.4 {
            out.low_band *= 1.0 - 0.35 * inst_cut;
        }
    }
}

fn apply_outgoing(effect: MixItEffect, beat: f32, length: f32, p: f32, fade: f32, fade_end: f32, out: &mut FxParams) {
    let cut_beat = (length * fade_end).clamp(0.5, length);
    match effect {
        MixItEffect::None => {}
        MixItEffect::Crossfade => {
            out.high_cut_hz = sweep(fade.powf(0.9), OPEN_HZ, 2_200.0);
        }
        MixItEffect::Echo => {
            out.echo_beats = 0.75;
            out.echo_feedback = 0.48;
            out.echo_tone = 0.58;
            let send = ramp(beat, (cut_beat - 2.0).max(0.0), cut_beat - 0.05);
            out.echo_send = 0.85 * send * cut_at(beat, cut_beat + 0.05);
            out.high_cut_hz = sweep(fade, OPEN_HZ, 6_500.0);
        }
        MixItEffect::DubEcho => {
            out.echo_beats = 0.5;
            out.echo_ping_pong = true;
            out.echo_feedback = 0.68;
            out.echo_tone = 0.28;
            let send = ramp(beat, (cut_beat - 4.0).max(0.0), cut_beat - 0.1);
            out.echo_send = 0.9 * send * cut_at(beat, cut_beat + 0.05);
            out.reverb_send = 0.2 * send * cut_at(beat, cut_beat + 0.05);
            out.high_cut_hz = sweep(fade, OPEN_HZ, 1_900.0);
        }
        MixItEffect::Reverb => {
            out.reverb_size = 0.90;
            out.reverb_freeze = ramp(p, 0.75, 1.0) * 0.55;
            out.reverb_send = 0.9 * smooth(p) * cut_at(beat, cut_beat + 0.1);
            out.high_cut_hz = sweep(ramp(p, 0.2, 1.0), OPEN_HZ, 2_200.0);
        }
        MixItEffect::LowPass => {
            out.high_cut_hz = sweep(p.powf(0.65), OPEN_HZ, 280.0);
            out.resonance = 0.75 + 0.35 * (PI * p).sin();
        }
        MixItEffect::HighPass => {
            out.low_cut_hz = sweep(p.powf(1.25), 20.0, 2_200.0);
            out.resonance = 0.95;
            out.reverb_send = 0.22 * p * cut_at(beat, cut_beat + 0.1);
        }
        MixItEffect::Backspin => {
            let spin = (cut_beat * 0.6).min(2.0).max(0.75);
            let t = ramp(beat, cut_beat - spin, cut_beat);
            if t > 0.0 && beat < cut_beat + 0.05 {
                out.deck = Deck::SpinBack;
                out.deck_amount = t;
            }
            out.high_cut_hz = sweep(t, OPEN_HZ, 2_400.0);
            out.gain = out.gain.min(cut_at(beat, cut_beat));
        }
        MixItEffect::TapeStop => {
            let stop = (cut_beat * 0.65).min(2.5).max(0.75);
            let t = ramp(beat, cut_beat - stop, cut_beat);
            if t > 0.0 && beat < cut_beat + 0.05 {
                out.deck = Deck::TapeStop;
                out.deck_amount = t;
            }
            out.high_cut_hz = sweep(t, OPEN_HZ, 1_400.0);
            out.gain = out.gain.min(cut_at(beat, cut_beat));
        }
        MixItEffect::LoopRoll => {
            let window = (cut_beat * 0.75).min(4.0).max(1.0);
            let start = cut_beat - window;
            if beat >= start && beat < cut_beat {
                let step = ((((beat - start) / window) * 4.0) as i32).clamp(0, 3);
                out.deck = Deck::Loop;
                out.deck_amount = 1.0 / (1 << step) as f32;
                out.deck_mark = start + step as f32 * (window / 4.0);
            }
            out.low_cut_hz = sweep(ramp(beat, (start - 2.0).max(0.0), cut_beat), 20.0, 1_300.0);
            out.gain = out.gain.min(cut_at(beat, cut_beat));
        }
        MixItEffect::StutterGate => {
            out.gate_division = 4.0;
            out.gate_depth = 0.88 * smooth(ramp(p, 0.05, 0.65));
            out.gate_duty = 0.58 - 0.32 * p;
            out.echo_beats = 0.25;
            out.echo_send = 0.2 * ramp(p, 0.4, 1.0) * cut_at(beat, cut_beat + 0.1);
        }
        MixItEffect::Riser => {
            out.noise_level = 0.28 * ramp(p, 0.15, 1.0).powf(1.5) * cut_at(beat, cut_beat);
            out.noise_hz = sweep(ramp(p, 0.15, 1.0), 350.0, 8_800.0);
            out.low_cut_hz = sweep(ramp(p, 0.25, 1.0), 20.0, 900.0);
            out.reverb_send = 0.32 * ramp(p, 0.35, 1.0) * cut_at(beat, cut_beat + 0.1);
        }
        MixItEffect::Phaser => {
            out.flanger_mix = 0.68 * smooth(ramp(p, 0.0, 0.55));
            out.flanger_rate_hz = 0.22 + 0.32 * p;
        }
        MixItEffect::LofiMelt => {
            out.crush = 0.85 * smooth(ramp(p, 0.0, 0.8));
            out.high_cut_hz = sweep(p, OPEN_HZ, 2_600.0);
            out.width = 1.0 - 0.55 * p;
        }
        MixItEffect::Orbit => {
            out.orbit = smooth(ramp(p, 0.0, 0.75));
            out.orbit_beats = 8.0;
            out.width = 1.0 + 0.5 * p;
            out.reverb_send = 0.45 * ramp(p, 0.2, 1.0) * cut_at(beat, cut_beat + 0.1);
        }
        MixItEffect::Dampen => {
            out.recede(0.88 * smooth(ramp(p, 0.0, 0.45)), 0.0, 0.65);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_incoming(effect: MixItEffect, beat: f32, length: f32, p: f32, fade: f32, fade_start: f32, fade_end: f32, out: &mut FxParams) {
    if p < fade_start {
        return;
    }
    let settle = ramp(beat, length, length + 2.0);
    let open = fade.clamp(0.0, 1.0);
    match effect {
        MixItEffect::Crossfade => {
            let open_by = fade_end.clamp(0.25, 0.95);
            out.low_cut_hz = entry_high_pass(ramp(p, fade_start, open_by), 650.0, 0.85) * (1.0 - settle);
        }
        MixItEffect::Echo => {
            out.echo_beats = 0.5;
            out.echo_feedback = 0.38;
            out.echo_tone = 0.65;
            out.echo_send = 0.45 * (1.0 - open) * (1.0 - settle);
        }
        MixItEffect::Reverb => {
            out.reverb_size = 0.86;
            out.reverb_send = 0.55 * (1.0 - open) * (1.0 - settle);
            out.high_cut_hz = sweep(open, 1_400.0, OPEN_HZ);
        }
        MixItEffect::LowPass => {
            out.high_cut_hz = sweep(open.powf(0.8), 420.0, OPEN_HZ);
            out.resonance = 0.72 + 0.3 * (PI * open).sin() * (1.0 - settle);
        }
        MixItEffect::HighPass => {
            out.low_cut_hz = sweep(open.powf(0.75), 1_600.0, 0.0) * (1.0 - settle);
            out.resonance = 0.88 - 0.17 * open;
        }
        MixItEffect::Phaser => {
            out.flanger_mix = 0.55 * (1.0 - open) * (1.0 - settle);
            out.flanger_rate_hz = 0.34;
        }
        MixItEffect::LofiMelt => {
            out.crush = 0.55 * (1.0 - open) * (1.0 - settle);
            out.high_cut_hz = sweep(open, 2_400.0, OPEN_HZ);
        }
        MixItEffect::Orbit => {
            let env = (1.0 - smooth(open)) * (1.0 - settle);
            out.pan = -0.78 * env;
            out.width = 0.35 + 0.65 * (1.0 - env);
        }
        _ => {}
    }
}

/// Which way the tempos sync (editor diagram, `TempoSyncDirection`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TempoSyncDirection {
    None,
    NaturalLock,
    Song2ToSong1,
    Song1ToSong2,
    Gap,
}

/// Beat-match summary for the editor (`TempoMatchSummary`).
#[derive(Debug, Clone, PartialEq)]
pub struct TempoMatchSummary {
    pub title: String,
    pub detail: String,
    pub is_locked: bool,
    pub out_bpm: Option<f32>,
    pub in_bpm: Option<f32>,
    pub in_speed: f32,
    pub out_speed: f32,
    pub direction: TempoSyncDirection,
    pub synced_bpm: Option<f32>,
}

/// 120 BPM when a song has no steady beat.
const DEFAULT_BEAT_MS: f64 = 500.0;
const MUSICAL_BEAT_COUNTS: [u32; 9] = [1, 2, 4, 6, 8, 12, 16, 24, 32];
/// Just under the 0.3 % a lock takes up by itself (`NoStretchSpeedUp`).
pub const NO_STRETCH_SPEED_UP: f32 = 0.0029;
/// A custom transition's silent run-up never starts closer than this to
/// the playhead (`CustomPreRollHeadroomMs`).
pub const CUSTOM_PRE_ROLL_HEADROOM_MS: f64 = 600.0;
/// Room kept for buffering when analysis competes with a near cue point.
pub const CUSTOM_ANALYSIS_RESERVE_MS: i64 = 4_500;

#[derive(Debug, Clone, Copy)]
struct Speeds {
    in_media_per_beat: f64,
    in_speed: f32,
    out_speed: f32,
    beat_matched: bool,
}

fn positive_mod(v: f64, m: f64) -> f64 {
    let r = v % m;
    if r < 0.0 { r + m } else { r }
}

fn resolve_speeds(out_beat_ms: f64, in_beat_raw: Option<f64>, out_reliable: bool, in_reliable: bool, mode: MixItBeatMatchMode, custom: f32, stretches: bool) -> Speeds {
    let free = Speeds { in_media_per_beat: out_beat_ms, in_speed: 1.0, out_speed: 1.0, beat_matched: false };
    // an explicit speed from the user
    if (0.80..=1.25).contains(&custom) && (custom - 1.0).abs() > 0.002 && stretches {
        return Speeds { in_media_per_beat: out_beat_ms * custom as f64, in_speed: custom, out_speed: 1.0, beat_matched: true };
    }
    let Some(base_in) = in_beat_raw else { return free };
    if mode == MixItBeatMatchMode::Off || !out_reliable || !in_reliable {
        return free;
    }
    // fold half / double time so 85 and 170 BPM match cleanly
    let mut best_in = base_in;
    let mut best_diff = (base_in / out_beat_ms - 1.0).abs();
    for factor in [0.5, 2.0] {
        let c = base_in * factor;
        let d = (c / out_beat_ms - 1.0).abs();
        if d < best_diff {
            best_diff = d;
            best_in = c;
        }
    }
    let ratio = (best_in / out_beat_ms) as f32;
    // a device / setting that can't change speed: only songs already at one tempo lock
    if !stretches {
        return if (ratio - 1.0).abs() <= NO_STRETCH_SPEED_UP {
            Speeds { in_media_per_beat: best_in, in_speed: 1.0, out_speed: 1.0, beat_matched: true }
        } else {
            free
        };
    }
    let (min_r, max_r) = (1.0 - limits::MAX_MANUAL_SPEED_SHIFT, 1.0 + limits::MAX_MANUAL_SPEED_SHIFT);
    match mode {
        MixItBeatMatchMode::Off => free,
        MixItBeatMatchMode::Auto => {
            if (ratio - 1.0).abs() < 0.003 {
                Speeds { in_media_per_beat: best_in, in_speed: 1.0, out_speed: 1.0, beat_matched: true }
            } else if ratio > 1.0 && ratio - 1.0 <= limits::MAX_AUTO_SPEED_UP {
                // Song 2 is slightly slower: speed it up during the overlap
                Speeds { in_media_per_beat: best_in, in_speed: ratio, out_speed: 1.0, beat_matched: true }
            } else if ratio < 1.0 && 1.0 / ratio - 1.0 <= limits::MAX_AUTO_SPEED_UP {
                // Song 1 is slightly slower: ramp it up before the mix
                Speeds { in_media_per_beat: best_in, in_speed: 1.0, out_speed: 1.0 / ratio, beat_matched: true }
            } else {
                free
            }
        }
        MixItBeatMatchMode::MatchOut => {
            if ratio < min_r - 0.03 || ratio > max_r + 0.03 {
                free
            } else {
                let speed = if (ratio - 1.0).abs() < 0.003 { 1.0 } else { ratio.clamp(min_r, max_r) };
                Speeds { in_media_per_beat: best_in, in_speed: speed, out_speed: 1.0, beat_matched: true }
            }
        }
        MixItBeatMatchMode::MatchIn => {
            let target = 1.0 / ratio;
            if target < min_r - 0.03 || target > max_r + 0.03 {
                free
            } else {
                let speed = if (target - 1.0).abs() < 0.003 { 1.0 } else { target.clamp(min_r, max_r) };
                Speeds { in_media_per_beat: best_in, in_speed: 1.0, out_speed: speed, beat_matched: true }
            }
        }
    }
}

fn clamp_in_start(ms: i64, in_duration_ms: i64) -> i64 {
    if in_duration_ms > 1_000 { ms.clamp(0, (in_duration_ms - 500).max(0)) } else { ms.max(0) }
}

fn beat_ms_of(a: Option<&TrackAnalysis>) -> Option<f64> {
    a.and_then(|a| a.beat_ms()).map(|b| b as f64).filter(|b| (250.0..=1_200.0).contains(b))
}

/// Turn a transition into an executable plan starting exactly where the user
/// dragged it (`MixItPlanner.buildPlan`). `stretches` = false never asks for
/// another speed (only songs already at one tempo lock).
pub fn build_plan(
    t: &PlaylistTransition,
    out_duration_ms: i64,
    in_duration_ms: i64,
    out_a: Option<&TrackAnalysis>,
    in_a: Option<&TrackAnalysis>,
    stretches: bool,
) -> Plan {
    let duration = t.duration_ms.clamp(limits::MIN_DURATION_MS, limits::MAX_DURATION_MS);
    let safe_out = if out_duration_ms > 0 { out_duration_ms } else { t.out_start_ms + duration + 5_000 };
    let out_start = t.out_start_ms.clamp(0, (safe_out - 400).max(0));
    let effective = duration.min((safe_out - out_start - 100).max(400));
    let raw_in = clamp_in_start(t.in_start_ms, in_duration_ms);

    let out_grid = out_a.filter(|a| a.is_beat_reliable()).and_then(|a| a.local_grid(out_start));
    let out_beat = out_grid.map(|g| g.period_ms).or_else(|| beat_ms_of(out_a)).unwrap_or(DEFAULT_BEAT_MS);
    let in_grid = in_a.filter(|a| a.is_beat_reliable()).and_then(|a| a.local_grid(raw_in));
    let in_beat_raw = in_grid.map(|g| g.period_ms).or_else(|| beat_ms_of(in_a));

    let mode = MixItBeatMatchMode::from_name(&t.beat_match_mode);
    let speeds = resolve_speeds(
        out_beat,
        in_beat_raw,
        out_a.is_some_and(|a| a.is_beat_reliable()),
        in_a.is_some_and(|a| a.is_beat_reliable()),
        mode,
        t.custom_speed_ratio,
        stretches,
    );

    // true phase lock: Song 2 moves by at most ±½ beat so its kicks land on Song 1's
    let aligned_in = match (out_grid, in_grid) {
        (Some(og), Some(ig)) if speeds.beat_matched && t.custom_speed_ratio == 0.0 => {
            let out_phase = positive_mod((out_start as f64 - og.first_beat_ms) / og.period_ms, 1.0);
            let period = speeds.in_media_per_beat;
            let in_phase = positive_mod((raw_in as f64 - ig.first_beat_ms) / period, 1.0);
            let mut delta = in_phase - out_phase;
            if delta > 0.5 {
                delta -= 1.0;
            }
            if delta < -0.5 {
                delta += 1.0;
            }
            let mut aligned = raw_in as f64 - delta * period;
            if aligned < 0.0 {
                aligned += period;
            }
            if in_duration_ms > 1_000 && aligned > (in_duration_ms - 500) as f64 {
                aligned -= period;
            }
            (aligned as i64).max(0)
        }
        _ => raw_in,
    };
    let nudged = clamp_in_start(aligned_in + t.beat_nudge_ms as i64, in_duration_ms);

    let exact_len = ((effective as f64 / out_beat) as f32).clamp(0.5, 128.0);
    let len_int = (exact_len.round() as u32).max(1);
    let swap_frac = t.swap_frac.clamp(0.1, 0.95);
    let exact_swap = (exact_len * swap_frac).clamp(0.5f32.min(exact_len * 0.5), exact_len);
    let swap_int = (exact_swap.round() as u32).clamp(1, len_int);
    let per_beat = speeds.in_media_per_beat;
    // Song 2 sits at in_cue on the swap, so in_media_at(0) == nudged
    let in_cue = ((nudged as f64 + exact_swap as f64 * per_beat) as i64).max(0);
    // up to 4 beats of silent run-up when both songs have room before beat 0
    let pre_roll = 4f32.min((nudged as f64 / per_beat) as f32).min((out_start as f64 / out_beat) as f32).max(0.0);

    Plan {
        style: Style::SilkBlend,
        variation: 0,
        length_beats: len_int,
        swap_beat: swap_int,
        out_start_ms: out_start,
        out_beat_ms: out_beat,
        in_cue_ms: in_cue,
        in_media_per_beat: per_beat,
        in_speed: speeds.in_speed,
        out_speed: speeds.out_speed,
        beat_matched: speeds.beat_matched,
        in_start_beat: -pre_roll,
        yield_amount: 0.0,
        mix_it: Some(MixItSpec::from_transition(t)),
        exact_length_beats: Some(exact_len),
        exact_swap_beat: Some(exact_swap),
    }
}

/// Shrink a custom plan's silent run-up so it never starts behind the
/// playhead nor cuts into a previous transition still blending
/// (`CrossmixDirector.fitCustomPreRoll`).
pub fn fit_custom_pre_roll(p: Plan, current_pos_ms: i64, prev_incoming_end_ms: Option<f64>) -> Plan {
    let min_start = current_pos_ms as f64 + CUSTOM_PRE_ROLL_HEADROOM_MS;
    let earliest = prev_incoming_end_ms.map_or(min_start, |e| e.max(min_start));
    let avail = (p.out_start_ms as f64 - earliest).max(0.0);
    p.with_max_pre_roll_beats((avail / p.out_beat_ms) as f32)
}

/// How long a custom transition may wait for analysis before planning with
/// what exists (`customAnalysisBudgetMs`).
pub fn custom_analysis_budget_ms(out_start_ms: i64, current_pos_ms: i64, speed: f32) -> i64 {
    let media_room = (out_start_ms - current_pos_ms).max(0);
    let wall = (media_room as f64 / speed.max(0.25) as f64) as i64;
    (wall - CUSTOM_ANALYSIS_RESERVE_MS).max(0)
}

/// A smart starting draft for an unconfigured pair, seeded from crossmix's
/// own analysis (`defaultDraft`).
pub fn default_draft(
    playlist_id: &str,
    from: &str,
    to: &str,
    out_duration_ms: i64,
    in_duration_ms: i64,
    out_a: Option<&TrackAnalysis>,
    in_a: Option<&TrackAnalysis>,
) -> PlaylistTransition {
    let safe_out = out_duration_ms.max(15_000);
    if let Some(oa) = out_a.filter(|a| a.is_beat_reliable()) {
        let smart = plan(
            TrackInput { duration_ms: safe_out, analysis: Some(oa) },
            TrackInput { duration_ms: in_duration_ms, analysis: in_a },
            &CrossmixOptions::default(),
        );
        let dur = ((smart.length_beats as f64 * smart.out_beat_ms) as i64).clamp(limits::MIN_DURATION_MS, limits::MAX_DURATION_MS);
        let in_start = (smart.in_media_at(0.0) as i64).max(0);
        let at_end = smart.style.enters_at_end();
        return PlaylistTransition {
            out_start_ms: smart.out_start_ms.clamp(0, (safe_out - 1_500).max(0)),
            in_start_ms: in_start,
            duration_ms: dur,
            out_effect: style_out_effect(smart.style).name().into(),
            in_effect: style_in_effect(smart.style).name().into(),
            out_fade_start: if at_end { 0.72 } else { 0.20 },
            out_fade_end: 0.96,
            in_fade_start: if at_end { 0.78 } else { 0.06 },
            in_fade_end: if at_end { 0.95 } else { 0.76 },
            beat_match_mode: MixItBeatMatchMode::Auto.name().into(),
            snap_to_beat: true,
            bass_swap: !at_end,
            swap_frac: (smart.swap_beat as f32 / smart.length_beats.max(1) as f32).clamp(0.25, 0.85),
            preset_name: None,
            ..PlaylistTransition::new(playlist_id, from, to, 0, 0)
        };
    }
    let fallback = limits::DEFAULT_DURATION_MS.min(((safe_out as f32 * 0.35) as i64).max(limits::MIN_DURATION_MS));
    let out_start = (safe_out - fallback - 2_000).max(0);
    let in_start = in_a.map_or(0, |a| a.leading_silence_end_ms.min(30_000));
    PlaylistTransition { duration_ms: fallback, ..PlaylistTransition::new(playlist_id, from, to, out_start, in_start) }
}

/// Snap `ms` onto the nearest detected beat within `max_snap_ms`.
pub fn snap_to_nearest_beat(ms: i64, a: Option<&TrackAnalysis>, max_snap_ms: i64) -> i64 {
    let Some(a) = a.filter(|a| a.is_beat_reliable()) else { return ms.max(0) };
    if let Some(g) = a.local_grid(ms) {
        let s = g.snap(ms);
        if (s - ms).abs() <= max_snap_ms {
            return s.max(0);
        }
    }
    match a.beats_ms.iter().min_by_key(|b| (**b - ms).abs()) {
        Some(&n) if (n - ms).abs() <= max_snap_ms => n.max(0),
        _ => ms.max(0),
    }
}

/// Snap `ms` to the closest bar downbeat (within 1.8 s), else the closest beat.
pub fn snap_to_strong_beat(ms: i64, a: Option<&TrackAnalysis>) -> i64 {
    let Some(a) = a.filter(|a| a.is_beat_reliable()) else { return ms.max(0) };
    let grid = a.local_grid(ms);
    if let Some(&bar) = a.bar_starts_ms().iter().min_by_key(|b| (**b - ms).abs())
        && (bar - ms).abs() <= 1_800
    {
        return grid.map_or(bar, |g| g.snap(bar)).max(0);
    }
    grid.map_or(ms, |g| g.snap(ms)).max(0)
}

/// Land both cue points on downbeats / beats (`autoAlignAtRegion`).
pub fn auto_align(out_start_ms: i64, in_start_ms: i64, out_a: Option<&TrackAnalysis>, in_a: Option<&TrackAnalysis>) -> (i64, i64) {
    (snap_to_strong_beat(out_start_ms, out_a), snap_to_strong_beat(in_start_ms, in_a))
}

/// Round a window to a musical beat count (1, 2, 4, 6, 8, 12, 16, 24, 32).
pub fn snap_duration_to_beats(duration_ms: i64, a: Option<&TrackAnalysis>) -> i64 {
    let beat = beat_ms_of(a).unwrap_or(DEFAULT_BEAT_MS);
    let raw = duration_ms as f64 / beat;
    let target = MUSICAL_BEAT_COUNTS.iter().copied().min_by(|x, y| (*x as f64 - raw).abs().total_cmp(&(*y as f64 - raw).abs())).unwrap_or(8);
    ((target as f64 * beat) as i64).clamp(limits::MIN_DURATION_MS, limits::MAX_DURATION_MS)
}

/// Plain-words beat-match summary for the editor (no key codes).
pub fn describe_tempo_match(out_a: Option<&TrackAnalysis>, in_a: Option<&TrackAnalysis>, mode: MixItBeatMatchMode, custom: f32) -> TempoMatchSummary {
    let out_bpm = out_a.filter(|a| a.is_beat_reliable()).and_then(|a| a.bpm);
    let in_bpm = in_a.filter(|a| a.is_beat_reliable()).and_then(|a| a.bpm);
    let out_beat = out_bpm.map_or(DEFAULT_BEAT_MS, |b| 60_000.0 / b as f64);
    let in_beat = in_bpm.map(|b| 60_000.0 / b as f64);
    let r = resolve_speeds(out_beat, in_beat, out_bpm.is_some(), in_bpm.is_some(), mode, custom, true);
    let has_custom = (0.75..=1.30).contains(&custom) && (custom - 1.0).abs() > 0.002;
    let direction = if has_custom {
        TempoSyncDirection::Song2ToSong1
    } else if mode == MixItBeatMatchMode::Off || out_bpm.is_none() || in_bpm.is_none() {
        TempoSyncDirection::None
    } else if !r.beat_matched {
        TempoSyncDirection::Gap
    } else if (r.in_speed - 1.0).abs() < 0.005 && (r.out_speed - 1.0).abs() < 0.005 {
        TempoSyncDirection::NaturalLock
    } else if r.in_speed != 1.0 {
        TempoSyncDirection::Song2ToSong1
    } else {
        TempoSyncDirection::Song1ToSong2
    };
    let synced_bpm = match direction {
        TempoSyncDirection::NaturalLock | TempoSyncDirection::Song2ToSong1 => out_bpm,
        TempoSyncDirection::Song1ToSong2 => in_bpm,
        _ => None,
    };
    let b = |v: Option<f32>| v.map_or_else(|| "?".to_string(), |x| format!("{}", x.round() as i32));
    let title = match direction {
        TempoSyncDirection::NaturalLock => format!("{} BPM · Synced", out_bpm.map_or(120, |x| x.round() as i32)),
        TempoSyncDirection::Song2ToSong1 if has_custom => format!("{}% Speed", (custom * 100.0).round() as i32),
        TempoSyncDirection::Song2ToSong1 => "Match → Song 1".into(),
        TempoSyncDirection::Song1ToSong2 => "Match → Song 2".into(),
        TempoSyncDirection::Gap => "Free Sync".into(),
        TempoSyncDirection::None => if mode == MixItBeatMatchMode::Off { "Sync Off" } else { "Beat-Match" }.into(),
    };
    let detail = match direction {
        TempoSyncDirection::NaturalLock => format!("{} BPM", b(out_bpm)),
        TempoSyncDirection::Song2ToSong1 => format!("{} → {} BPM", b(in_bpm), b(out_bpm)),
        TempoSyncDirection::Song1ToSong2 => format!("{} → {} BPM", b(out_bpm), b(in_bpm)),
        TempoSyncDirection::Gap => format!("{} / {} BPM", b(out_bpm), b(in_bpm)),
        TempoSyncDirection::None => String::new(),
    };
    TempoMatchSummary { title, detail, is_locked: r.beat_matched, out_bpm, in_bpm, in_speed: r.in_speed, out_speed: r.out_speed, direction, synced_bpm }
}

/// The connector label between two tracks: name · seconds.
pub fn display_label(t: &PlaylistTransition) -> String {
    let sec = t.duration_ms as f32 / 1000.0;
    let secs = if (sec - sec.round()).abs() < 0.15 { format!("{}s", sec.round() as i32) } else { format!("{sec:.1}s") };
    let name = match t.preset_name.as_deref().filter(|n| !n.trim().is_empty()) {
        Some(n) => n.to_string(),
        None => {
            let o = MixItEffect::from_name(&t.out_effect);
            let i = MixItEffect::from_name(&t.in_effect);
            if o != MixItEffect::Crossfade && o != MixItEffect::None {
                o.label().into()
            } else if i != MixItEffect::Crossfade && i != MixItEffect::None {
                i.label().into()
            } else if t.bass_swap {
                "Bass Swap".into()
            } else {
                "Custom Fade".into()
            }
        }
    };
    format!("{name} · {secs}")
}

fn style_out_effect(s: Style) -> MixItEffect {
    match s {
        Style::EchoOut | Style::ThunderDrop => MixItEffect::Echo,
        Style::DubThrow => MixItEffect::DubEcho,
        Style::ReverbWash | Style::VocalHandoff => MixItEffect::Reverb,
        Style::FilterSweep | Style::BreakdownBridge => MixItEffect::LowPass,
        Style::HighPassLift => MixItEffect::HighPass,
        Style::Backspin | Style::RewindWash => MixItEffect::Backspin,
        Style::TapeStop | Style::PowerDown => MixItEffect::TapeStop,
        Style::LoopRoll => MixItEffect::LoopRoll,
        Style::StutterGate | Style::GateFade => MixItEffect::StutterGate,
        Style::RiserBuild => MixItEffect::Riser,
        Style::PhaserGlide => MixItEffect::Phaser,
        Style::LofiMelt => MixItEffect::LofiMelt,
        Style::SpatialOrbit | Style::DopplerPass => MixItEffect::Orbit,
        Style::FarAway | Style::Dampen => MixItEffect::Dampen,
        _ => MixItEffect::Crossfade,
    }
}

fn style_in_effect(s: Style) -> MixItEffect {
    match s {
        Style::FilterSweep | Style::BassSwap | Style::SilkBlend | Style::HarmonicGlide => MixItEffect::HighPass,
        Style::ReverbWash => MixItEffect::Reverb,
        Style::PhaserGlide => MixItEffect::Phaser,
        Style::LofiMelt => MixItEffect::LofiMelt,
        Style::SpatialOrbit | Style::DopplerPass => MixItEffect::Orbit,
        Style::BreakdownBridge => MixItEffect::LowPass,
        _ => MixItEffect::Crossfade,
    }
}
