//! Crossmix styles (port of `CrossmixStyles.kt`): each fills [`FxParams`]
//! for one side of the hand-over from the beat position alone, so the same
//! two songs always mix the same way.
//!
//! Desktop renders gain, high/low cuts (with resonance), low/mid/high bands,
//! the vocal / instrument separator, the bass hand-off cut, echo, reverb,
//! pan and width, plus the deck (spin-back, tape stop, loop roll), gate,
//! flanger, bit-crush, orbit and noise riser the stunt styles and Mix It
//! effects are built on.

use std::f32::consts::PI;

pub const OPEN_HZ: f32 = 20_000.0;

/// Every renderer knob at one moment (defaults = untouched track).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxParams {
    pub gain: f32,
    pub low_cut_hz: f32,
    pub high_cut_hz: f32,
    pub resonance: f32,
    pub low_band: f32,
    pub mid_band: f32,
    pub high_band: f32,
    /// 0 bass present, 1 gone behind a steep 200 Hz cut.
    pub bass_cut: f32,
    pub echo_send: f32,
    pub echo_beats: f32,
    pub echo_feedback: f32,
    /// 0 dark (dub), 1 bright repeats.
    pub echo_tone: f32,
    pub echo_ping_pong: bool,
    pub reverb_send: f32,
    pub reverb_size: f32,
    /// 1 holds the tail forever.
    pub reverb_freeze: f32,
    pub pan: f32,
    pub width: f32,
    // --- deck / gate / flanger / crush / orbit / noise (stunt styles, Mix It) ---
    /// 0 untouched, 1 strips centred vocal energy in the mid band.
    pub vocal_center_cut: f32,
    /// 0 untouched, 1 strips wide stereo accompaniment in the mid band.
    pub side_cut: f32,
    pub gate_depth: f32,
    /// Gate steps per beat (2 eighths, 4 sixteenths).
    pub gate_division: f32,
    pub gate_duty: f32,
    pub flanger_mix: f32,
    pub flanger_rate_hz: f32,
    pub crush: f32,
    /// 0..1 how far the sound circles the listener; one turn per `orbit_beats`.
    pub orbit: f32,
    pub orbit_beats: f32,
    pub noise_level: f32,
    pub noise_hz: f32,
    pub deck: Deck,
    /// Spin-back / tape stop: 0..1 through the move. Loop roll: loop length in beats.
    pub deck_amount: f32,
    /// Loop roll: the transition beat the current loop started on.
    pub deck_mark: f32,
}

/// What the lane's deck plays: the live track, or a recording of what just
/// played (looped, spun back, or slowing to a stop).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Deck {
    #[default]
    Live,
    Loop,
    SpinBack,
    TapeStop,
}

impl Default for FxParams {
    fn default() -> Self {
        FxParams {
            gain: 1.0,
            low_cut_hz: 0.0,
            high_cut_hz: OPEN_HZ,
            resonance: 0.707,
            low_band: 1.0,
            mid_band: 1.0,
            high_band: 1.0,
            bass_cut: 0.0,
            echo_send: 0.0,
            echo_beats: 0.75,
            echo_feedback: 0.45,
            echo_tone: 0.6,
            echo_ping_pong: false,
            reverb_send: 0.0,
            reverb_size: 0.84,
            reverb_freeze: 0.0,
            pan: 0.0,
            width: 1.0,
            vocal_center_cut: 0.0,
            side_cut: 0.0,
            gate_depth: 0.0,
            gate_division: 4.0,
            gate_duty: 0.5,
            flanger_mix: 0.0,
            flanger_rate_hz: 0.3,
            crush: 0.0,
            orbit: 0.0,
            orbit_beats: 8.0,
            noise_level: 0.0,
            noise_hz: 1_000.0,
            deck: Deck::Live,
            deck_amount: 0.0,
            deck_mark: 0.0,
        }
    }
}

impl FxParams {
    pub fn reset(&mut self) {
        *self = FxParams::default();
    }

    /// Drift away: quieter, darker, narrower, to one side, into a room.
    pub fn recede(&mut self, distance: f32, side: f32, room: f32) {
        let d = distance.clamp(0.0, 1.0);
        if d <= 0.0 {
            return;
        }
        self.gain *= 10f32.powf(-12.0 * d.powf(1.25) / 20.0);
        self.high_cut_hz = self.high_cut_hz.min(sweep(d.powf(0.85), OPEN_HZ, 950.0));
        self.resonance += (0.62 - self.resonance) * d;
        self.mid_band *= 1.0 - 0.4 * d;
        self.width *= 1.0 - 0.8 * d;
        self.pan = (self.pan + side * 0.6 * d).clamp(-1.0, 1.0);
        self.reverb_send = self.reverb_send.max(0.3 * room * d);
    }
}

/// Which side of the transition a renderer plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Outgoing,
    Incoming,
}

/// When the planner may pick a style by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleUse {
    Everyday,
    Lift,
    Fall,
    Flavour,
}

/// The transitions desktop crossmix can play.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Style {
    SilkBlend,
    BassSwap,
    FilterSweep,
    HighPassLift,
    EchoOut,
    DubThrow,
    ReverbWash,
    VocalHandoff,
    DropCut,
    HarmonicGlide,
    BreakdownBridge,
    ThunderDrop,
    FarAway,
    Dampen,
    // --- styles built on the deck / gate / flanger / crush / orbit / noise ---
    Backspin,
    RewindWash,
    TapeStop,
    PowerDown,
    LoopRoll,
    StutterGate,
    RiserBuild,
    Downlifter,
    PhaserGlide,
    LofiMelt,
    SpatialOrbit,
    DopplerPass,
    GateFade,
    /// Desktop/Android plain crossfade (Auto / Manual): equal-power ramps.
    PlainFade,
}

impl Style {
    /// Styles the planner and the settings picker know (not `PlainFade`).
    /// In Android's `CrossmixStyle` order (the planner breaks ties on it).
    pub const ALL: [Style; 27] = [
        Style::SilkBlend,
        Style::BassSwap,
        Style::FilterSweep,
        Style::HighPassLift,
        Style::EchoOut,
        Style::DubThrow,
        Style::ReverbWash,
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
        Style::VocalHandoff,
        Style::DropCut,
        Style::GateFade,
        Style::HarmonicGlide,
        Style::BreakdownBridge,
        Style::ThunderDrop,
        Style::FarAway,
        Style::Dampen,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Style::SilkBlend => "Silk blend",
            Style::BassSwap => "Bass swap",
            Style::FilterSweep => "Filter sweep",
            Style::HighPassLift => "High-pass lift",
            Style::EchoOut => "Echo out",
            Style::DubThrow => "Dub throw",
            Style::ReverbWash => "Reverb wash",
            Style::VocalHandoff => "Vocal hand-off",
            Style::DropCut => "Drop cut",
            Style::HarmonicGlide => "Harmonic glide",
            Style::BreakdownBridge => "Breakdown bridge",
            Style::ThunderDrop => "Thunder drop",
            Style::FarAway => "Fade to far",
            Style::Dampen => "Dampen",
            Style::Backspin => "Backspin",
            Style::RewindWash => "Rewind wash",
            Style::TapeStop => "Tape stop",
            Style::PowerDown => "Power down",
            Style::LoopRoll => "Loop roll",
            Style::StutterGate => "Stutter gate",
            Style::RiserBuild => "Riser build",
            Style::Downlifter => "Downlifter",
            Style::PhaserGlide => "Phaser glide",
            Style::LofiMelt => "Lo-fi melt",
            Style::SpatialOrbit => "Spatial orbit",
            Style::DopplerPass => "Doppler pass",
            Style::GateFade => "Gate fade",
            Style::PlainFade => "Crossfade",
        }
    }

    /// Stable id for settings (`CrossmixStyle.name`).
    pub fn id(self) -> &'static str {
        match self {
            Style::SilkBlend => "SilkBlend",
            Style::BassSwap => "BassSwap",
            Style::FilterSweep => "FilterSweep",
            Style::HighPassLift => "HighPassLift",
            Style::EchoOut => "EchoOut",
            Style::DubThrow => "DubThrow",
            Style::ReverbWash => "ReverbWash",
            Style::VocalHandoff => "VocalHandoff",
            Style::DropCut => "DropCut",
            Style::HarmonicGlide => "HarmonicGlide",
            Style::BreakdownBridge => "BreakdownBridge",
            Style::ThunderDrop => "ThunderDrop",
            Style::FarAway => "FarAway",
            Style::Dampen => "Dampen",
            Style::Backspin => "Backspin",
            Style::RewindWash => "RewindWash",
            Style::TapeStop => "TapeStop",
            Style::PowerDown => "PowerDown",
            Style::LoopRoll => "LoopRoll",
            Style::StutterGate => "StutterGate",
            Style::RiserBuild => "RiserBuild",
            Style::Downlifter => "Downlifter",
            Style::PhaserGlide => "PhaserGlide",
            Style::LofiMelt => "LofiMelt",
            Style::SpatialOrbit => "SpatialOrbit",
            Style::DopplerPass => "DopplerPass",
            Style::GateFade => "GateFade",
            Style::PlainFade => "PlainFade",
        }
    }

    pub fn from_id(id: &str) -> Option<Style> {
        Style::ALL.into_iter().find(|s| s.id() == id)
    }

    /// Plays from a recording of the outgoing song (spin-back, tape stop, loop roll).
    pub fn uses_deck(self) -> bool {
        matches!(self, Style::Backspin | Style::RewindWash | Style::TapeStop | Style::PowerDown | Style::LoopRoll)
    }

    /// Overlaps on the beat.
    pub fn needs_beat_match(self) -> bool {
        matches!(self, Style::BassSwap | Style::DropCut | Style::HarmonicGlide | Style::StutterGate | Style::GateFade)
    }

    /// Brings the next song in after the outgoing one is gone (a drop).
    pub fn enters_at_end(self) -> bool {
        matches!(
            self,
            Style::HighPassLift
                | Style::EchoOut
                | Style::DubThrow
                | Style::VocalHandoff
                | Style::DropCut
                | Style::ThunderDrop
                | Style::Backspin
                | Style::RewindWash
                | Style::TapeStop
                | Style::PowerDown
                | Style::LoopRoll
                | Style::RiserBuild
        )
    }

    /// Lengths that suit it, in beats.
    pub fn lengths(self) -> &'static [u32] {
        match self {
            Style::SilkBlend | Style::FilterSweep | Style::HighPassLift | Style::DropCut | Style::ThunderDrop => &[8, 16],
            Style::FarAway | Style::Dampen => &[8, 16],
            Style::BassSwap => &[8, 16, 32],
            Style::EchoOut | Style::VocalHandoff => &[4, 8],
            Style::DubThrow => &[8],
            Style::ReverbWash | Style::BreakdownBridge => &[16, 24],
            Style::HarmonicGlide => &[16, 32],
            Style::Backspin | Style::TapeStop => &[4, 8],
            Style::RewindWash | Style::PowerDown => &[8],
            Style::LoopRoll | Style::Downlifter | Style::DopplerPass => &[8, 16],
            Style::StutterGate | Style::RiserBuild | Style::PhaserGlide | Style::SpatialOrbit | Style::GateFade => &[16, 32],
            Style::LofiMelt => &[16, 24],
            Style::PlainFade => &[16],
        }
    }

    /// Beats the outgoing side keeps ringing after the hand-over.
    pub fn tail_beats(self) -> u32 {
        match self {
            Style::EchoOut | Style::ThunderDrop | Style::RewindWash => 12,
            Style::DubThrow | Style::ReverbWash => 16,
            Style::VocalHandoff | Style::FarAway | Style::PowerDown | Style::Downlifter | Style::SpatialOrbit => 8,
            Style::Dampen => 6,
            Style::BreakdownBridge | Style::RiserBuild => 4,
            _ => 0,
        }
    }

    pub fn style_use(self) -> StyleUse {
        match self {
            Style::SilkBlend
            | Style::BassSwap
            | Style::FilterSweep
            | Style::EchoOut
            | Style::VocalHandoff
            | Style::DropCut
            | Style::HarmonicGlide
            | Style::FarAway
            | Style::Dampen => StyleUse::Everyday,
            Style::HighPassLift | Style::ThunderDrop | Style::Backspin | Style::LoopRoll | Style::RiserBuild => StyleUse::Lift,
            Style::TapeStop | Style::PowerDown | Style::Downlifter => StyleUse::Fall,
            _ => StyleUse::Flavour,
        }
    }

    /// The beat the low end changes hands and the next song lands.
    pub fn swap_at(self, length: u32) -> u32 {
        if self.enters_at_end() { length } else { length - 8.min(length / 2) }
    }

    /// Both songs really play together.
    pub fn blends_both(self) -> bool {
        !self.enters_at_end() && self != Style::FarAway && self != Style::Dampen
    }

    /// Fill `out` for one side at transition beat `beat`.
    pub fn evaluate(self, role: Role, beat: f32, length: f32, swap: f32, variation: u32, out: &mut FxParams) {
        out.reset();
        let p = (beat / length).clamp(0.0, 1.0);
        let swap_share = (swap / length).clamp(0.1, 1.0);
        let outgoing = role == Role::Outgoing;
        match self {
            Style::SilkBlend => {
                if outgoing {
                    out.gain = if beat <= swap { 1.0 } else { fade_out(ramp(beat, swap, length)) };
                    out.high_cut_hz = sweep(ramp(beat, swap, length).powf(0.8), OPEN_HZ, 1_600.0);
                } else {
                    out.gain = fade_in(ramp(beat, 0.0, swap));
                    out.low_cut_hz = entry_high_pass(p, 900.0, 0.8 * swap_share);
                }
            }
            Style::BassSwap => {
                if outgoing {
                    out.gain = if beat <= swap { 1.0 } else { fade_out(ramp(beat, swap, length)) };
                    out.high_cut_hz = sweep(ramp(p, 0.3, 1.0), OPEN_HZ, 2_200.0);
                } else {
                    out.gain = fade_in(ramp(beat, 0.0, swap));
                    out.low_cut_hz = entry_high_pass(p, 520.0, 0.9 * swap_share);
                }
            }
            Style::FilterSweep => {
                if outgoing {
                    out.high_cut_hz = sweep(p.powf(0.6), OPEN_HZ, 300.0);
                    out.resonance = 0.707 + 0.15 * (PI * p).sin();
                    out.gain = fade_out(ramp(p, 0.6, 1.0));
                } else {
                    out.low_cut_hz = entry_high_pass(p, 1_200.0, 0.6);
                    out.gain = fade_in(ramp(p, 0.0, 0.5));
                }
            }
            Style::HighPassLift => {
                if outgoing {
                    out.low_cut_hz = sweep(ramp(p, 0.0, 1.0).powf(1.4), 20.0, 1_900.0);
                    out.resonance = 0.9;
                    out.reverb_send = 0.25 * p;
                    out.gain = cut_at(beat, length);
                } else {
                    out.gain = entry(beat, length, 0.25);
                }
            }
            Style::EchoOut => {
                if outgoing {
                    out.echo_beats = 1.0;
                    out.echo_send = ramp(beat, length - 1.0, length - 0.05) * cut_at(beat, length + 0.01).max(0.0);
                    out.echo_feedback = 0.45;
                    out.echo_tone = 0.55;
                    out.high_cut_hz = sweep(ramp(beat, length - 1.0, length), OPEN_HZ, 9_000.0);
                    out.gain = cut_at(beat, length);
                } else {
                    out.gain = entry(beat, length, 0.5);
                    out.low_cut_hz = sweep(ramp(beat, length, length + 2.0), 420.0, 0.0);
                }
            }
            Style::DubThrow => {
                if outgoing {
                    out.echo_beats = 0.5;
                    out.echo_ping_pong = true;
                    out.echo_send = ramp(beat, length - 6.0, length - 1.0) * cut_at(beat, length + 0.01).max(0.0);
                    out.echo_feedback = 0.72;
                    out.echo_tone = 0.25;
                    out.reverb_send = 0.18 * ramp(beat, length - 4.0, length);
                    out.high_cut_hz = sweep(ramp(beat, length - 4.0, length), OPEN_HZ, 1_800.0);
                    out.gain = cut_at(beat, length);
                } else {
                    out.gain = entry(beat, length, 1.0);
                    out.high_cut_hz = sweep(ramp(beat, length, length + 4.0), 900.0, OPEN_HZ);
                }
            }
            Style::ReverbWash => {
                if outgoing {
                    out.reverb_send = 0.95 * smooth(p);
                    out.reverb_size = 0.9;
                    out.reverb_freeze = ramp(p, 0.8, 1.0) * 0.6;
                    out.high_cut_hz = sweep(ramp(p, 0.3, 1.0), OPEN_HZ, 2_200.0);
                    out.gain = fade_out(ramp(p, 0.15, 0.9));
                    out.reverb_send *= cut_at(beat, length + 0.01).max(0.0);
                } else {
                    out.gain = fade_in(ramp(p, 0.35, 1.0));
                    out.high_cut_hz = sweep(ramp(p, 0.35, 1.0), 1_200.0, OPEN_HZ);
                    out.reverb_send = 0.3 * (1.0 - ramp(p, 0.6, 1.0));
                }
            }
            Style::VocalHandoff => {
                if outgoing {
                    out.reverb_send = 0.7 * ramp(beat, length - 1.0, length) * cut_at(beat, length + 1.0).max(0.0);
                    out.reverb_size = 0.88;
                    out.gain = cut_at(beat, length + 0.5);
                    out.high_cut_hz = sweep(ramp(beat, length - 1.0, length + 0.5), OPEN_HZ, 3_000.0);
                } else {
                    out.gain = entry(beat, length, 1.0);
                    out.low_cut_hz = sweep(ramp(beat, length, length + 2.0), 300.0, 0.0);
                }
            }
            Style::DropCut => {
                if outgoing {
                    out.low_cut_hz = sweep(ramp(beat, length - 2.0, length), 20.0, 650.0);
                    out.gain = cut_at(beat, length);
                } else {
                    out.gain = entry(beat, length, 0.03);
                }
            }
            Style::HarmonicGlide => {
                if outgoing {
                    out.mid_band = 1.0 - 0.4 * ramp(p, 0.3, 0.7);
                    out.high_cut_hz = sweep(ramp(p, 0.4, 1.0), OPEN_HZ, 8_000.0);
                    out.gain = if beat <= swap { 1.0 } else { fade_out(ramp(beat, swap, length)) };
                } else {
                    out.mid_band = 0.5 + 0.5 * ramp(p, 0.3, 0.7);
                    out.gain = fade_in(ramp(beat, 0.0, swap));
                    out.low_cut_hz = entry_high_pass(p, 320.0, 0.8 * swap_share);
                }
            }
            Style::BreakdownBridge => {
                if outgoing {
                    out.high_cut_hz = sweep(ramp(p, 0.0, 0.35), OPEN_HZ, 480.0);
                    out.resonance = 0.85;
                    out.reverb_send = 0.3 * ramp(p, 0.2, 0.7);
                    out.gain = fade_out(ramp(p, 0.4, 0.85));
                } else {
                    out.high_cut_hz = sweep(ramp(p, 0.6, 1.0), 480.0, OPEN_HZ);
                    out.resonance = 0.85 - 0.15 * ramp(p, 0.6, 1.0);
                    out.gain = fade_in(ramp(p, 0.15, 0.55));
                }
            }
            Style::ThunderDrop => {
                if outgoing {
                    out.low_band = 1.0 - ramp(beat, length - 2.0, length - 1.0);
                    out.echo_beats = 0.75;
                    out.echo_send = 0.7 * ramp(beat, length - 2.0, length - 0.5) * cut_at(beat, length + 0.01).max(0.0);
                    out.echo_feedback = 0.55;
                    out.reverb_send = 0.45 * ramp(beat, length - 2.0, length) * cut_at(beat, length + 0.01).max(0.0);
                    out.gain = cut_at(beat, length);
                } else {
                    out.gain = entry(beat, length, 0.03);
                    out.low_band = 1.0 + 0.25 * (1.0 - ramp(beat, length, length + 1.0));
                }
            }
            Style::FarAway => {
                if outgoing {
                    out.recede(smooth(ramp(p, 0.0, 0.8)), if variation % 2 == 0 { -1.0 } else { 1.0 }, 1.0);
                    out.gain *= fade_out(ramp(p, 0.55, 1.0));
                } else {
                    out.gain = fade_in(ramp(p, 0.0, 0.3));
                    out.low_cut_hz = entry_high_pass(p, 700.0, 0.5);
                }
            }
            Style::Dampen => {
                if outgoing {
                    out.recede(0.85 * smooth(ramp(p, 0.0, 0.35)), 0.0, 0.6);
                    out.gain *= fade_out(ramp(p, 0.4, 1.0));
                } else {
                    out.gain = fade_in(ramp(p, 0.0, 0.3));
                    out.low_cut_hz = entry_high_pass(p, 500.0, 0.4);
                }
            }
            Style::Backspin => {
                if outgoing {
                    let spin = if variation % 2 == 0 { 2.0 } else { 1.5 };
                    let t = ramp(beat, length - spin, length);
                    if t > 0.0 {
                        out.deck = Deck::SpinBack;
                        out.deck_amount = t;
                    }
                    out.high_cut_hz = sweep(t, OPEN_HZ, 2_400.0);
                    out.gain = cut_at(beat, length);
                } else {
                    out.gain = entry(beat, length, 0.12);
                }
            }
            Style::RewindWash => {
                if outgoing {
                    let t = ramp(beat, length - 2.0, length);
                    if t > 0.0 {
                        out.deck = Deck::SpinBack;
                        out.deck_amount = t;
                    }
                    out.reverb_send = 0.75 * ramp(beat, length - 3.0, length - 1.0) * cut_at(beat, length + 0.01).max(0.0);
                    out.reverb_size = 0.92;
                    out.gain = cut_at(beat, length);
                } else {
                    out.gain = entry(beat, length, 0.25);
                    out.high_cut_hz = sweep(ramp(beat, length, length + 4.0), 700.0, OPEN_HZ);
                }
            }
            Style::TapeStop => {
                if outgoing {
                    let stop = if variation % 2 == 0 { 2.0 } else { 3.0 };
                    let t = ramp(beat, length - stop, length);
                    if t > 0.0 {
                        out.deck = Deck::TapeStop;
                        out.deck_amount = t;
                    }
                    out.high_cut_hz = sweep(t, OPEN_HZ, 1_600.0);
                    out.gain = cut_at(beat, length);
                } else {
                    out.gain = entry(beat, length, 0.12);
                }
            }
            Style::PowerDown => {
                if outgoing {
                    let t = ramp(beat, length - 4.0, length);
                    if t > 0.0 {
                        out.deck = Deck::TapeStop;
                        out.deck_amount = t;
                    }
                    out.high_cut_hz = sweep(t, OPEN_HZ, 900.0);
                    out.reverb_send = 0.5 * t * cut_at(beat, length + 0.01).max(0.0);
                    out.gain = cut_at(beat, length);
                } else {
                    out.gain = entry(beat, length, 2.0);
                    out.low_cut_hz = sweep(ramp(beat, length, length + 4.0), 650.0, 0.0);
                }
            }
            Style::LoopRoll => {
                if outgoing {
                    // a beat, then half, quarter and eighth beats: the roll speeds up into the drop
                    let roll_start = length - 4.0;
                    if beat >= roll_start {
                        let step = ((beat - roll_start) as i32).clamp(0, 3);
                        out.deck = Deck::Loop;
                        out.deck_amount = 1.0 / (1 << step) as f32;
                        out.deck_mark = roll_start + step as f32;
                    }
                    out.low_cut_hz = sweep(ramp(beat, roll_start - 4.0, length), 20.0, 1_300.0);
                    out.gain = cut_at(beat, length);
                } else {
                    out.gain = entry(beat, length, 0.06);
                }
            }
            Style::StutterGate => {
                if outgoing {
                    out.gate_division = if variation % 2 == 0 { 4.0 } else { 2.0 };
                    out.gate_depth = 0.9 * smooth(ramp(p, 0.1, 0.8));
                    out.gate_duty = 0.55 - 0.3 * p;
                    out.echo_send = 0.18 * ramp(p, 0.5, 1.0);
                    out.echo_beats = 0.25;
                    out.gain = fade_out(ramp(p, 0.75, 1.0));
                } else {
                    out.gain = fade_in(ramp(p, 0.35, 0.85));
                }
            }
            Style::RiserBuild => {
                if outgoing {
                    out.noise_level = 0.3 * ramp(p, 0.2, 1.0).powf(1.6) * cut_at(beat, length);
                    out.noise_hz = sweep(ramp(p, 0.2, 1.0), 350.0, 9_000.0);
                    out.low_cut_hz = sweep(ramp(p, 0.3, 1.0), 20.0, 850.0);
                    out.reverb_send = 0.35 * ramp(p, 0.4, 1.0) * cut_at(beat, length + 0.01).max(0.0);
                    out.gain = cut_at(beat, length);
                } else {
                    out.gain = entry(beat, length, 0.03);
                    out.low_band = 1.0 + 0.18 * (1.0 - ramp(beat, length, length + 1.0));
                }
            }
            Style::Downlifter => {
                if outgoing {
                    out.noise_level = 0.22 * (1.0 - ramp(p, 0.05, 0.6)) * ramp(p, 0.0, 0.05);
                    out.noise_hz = sweep(ramp(p, 0.0, 0.6), 7_000.0, 280.0);
                    out.high_cut_hz = sweep(ramp(p, 0.0, 0.8), OPEN_HZ, 600.0);
                    out.reverb_send = 0.45 * ramp(p, 0.1, 0.7);
                    out.gain = fade_out(ramp(p, 0.2, 1.0));
                } else {
                    out.gain = fade_in(ramp(p, 0.3, 1.0));
                    out.high_cut_hz = sweep(ramp(p, 0.3, 1.0), 1_800.0, OPEN_HZ);
                }
            }
            Style::PhaserGlide => {
                if outgoing {
                    out.flanger_mix = 0.65 * smooth(ramp(p, 0.0, 0.6));
                    out.flanger_rate_hz = 0.2 + 0.3 * p;
                    out.gain = fade_out(ramp(p, 0.2, 1.0));
                } else {
                    out.flanger_mix = 0.5 * (1.0 - ramp(p, 0.4, 1.0));
                    out.flanger_rate_hz = 0.35;
                    out.gain = fade_in(ramp(p, 0.0, 0.8));
                }
            }
            Style::LofiMelt => {
                if outgoing {
                    out.crush = 0.85 * smooth(ramp(p, 0.0, 0.8));
                    out.high_cut_hz = sweep(ramp(p, 0.0, 1.0), OPEN_HZ, 2_800.0);
                    out.width = 1.0 - 0.6 * p;
                    out.gain = fade_out(ramp(p, 0.25, 1.0));
                } else {
                    out.gain = fade_in(ramp(p, 0.1, 0.9));
                    out.high_cut_hz = sweep(ramp(p, 0.1, 1.0), 2_800.0, OPEN_HZ);
                    out.crush = 0.35 * (1.0 - ramp(p, 0.2, 0.7));
                }
            }
            Style::SpatialOrbit => {
                if outgoing {
                    out.orbit = smooth(ramp(p, 0.0, 0.8));
                    out.orbit_beats = if variation % 2 == 0 { 8.0 } else { 16.0 };
                    out.width = 1.0 + 0.6 * p;
                    out.reverb_send = 0.55 * ramp(p, 0.2, 1.0) * cut_at(beat, length + 0.01).max(0.0);
                    out.gain = fade_out(ramp(p, 0.3, 1.0));
                } else {
                    // arrives from the other side and settles in the middle, narrow to wide
                    out.pan = -0.75 * (1.0 - smooth(ramp(p, 0.2, 1.0)));
                    out.width = 0.3 + 0.7 * ramp(p, 0.3, 1.0);
                    out.gain = fade_in(ramp(p, 0.15, 0.9));
                }
            }
            Style::DopplerPass => {
                if outgoing {
                    out.pan = 0.85 * smooth(p);
                    out.high_cut_hz = sweep(ramp(p, 0.3, 1.0), OPEN_HZ, 1_500.0);
                    out.gain = fade_out(ramp(p, 0.2, 1.0));
                } else {
                    out.pan = -0.85 * (1.0 - smooth(p));
                    out.high_cut_hz = sweep(ramp(p, 0.0, 0.7), 1_500.0, OPEN_HZ);
                    out.gain = fade_in(ramp(p, 0.0, 0.8));
                }
            }
            Style::GateFade => {
                if outgoing {
                    out.gate_division = 2.0;
                    out.gate_depth = smooth(ramp(p, 0.0, 0.4));
                    out.gate_duty = 0.9 - 0.75 * p;
                    out.gain = fade_out(ramp(p, 0.6, 1.0));
                } else {
                    out.gain = fade_in(ramp(p, 0.0, 0.6));
                }
            }
            Style::PlainFade => {
                let (o, i) = crate::transition::equal_power(p);
                out.gain = if outgoing { o } else { i };
                // a plain crossfade keeps both songs whole
                if beat < 0.0 && !outgoing {
                    out.gain = 0.0;
                }
                return;
            }
        }
        // only one kick at a time: the low end changes hands over half a beat
        if !self.enters_at_end() {
            let handed = ramp(beat, swap - 0.5, swap);
            out.bass_cut = if outgoing { handed } else { 1.0 - handed };
        }
        if outgoing {
            let feed = cut_at(beat, length + 1.0);
            out.echo_send *= feed;
            out.reverb_send *= feed;
            out.noise_level *= feed;
        } else if beat < 0.0 {
            out.gain = 0.0;
            out.echo_send = 0.0;
            out.reverb_send = 0.0;
            out.noise_level = 0.0;
        }
    }

    /// Give two singing voices bands of their own (`yieldVocals`).
    pub fn yield_vocals(self, role: Role, beat: f32, length: f32, swap: f32, amount: f32, out: &mut FxParams) {
        let a = amount.clamp(0.0, 1.0);
        if a <= 0.0 {
            return;
        }
        let p = (beat / length).clamp(0.0, 1.0);
        if role == Role::Outgoing {
            out.high_cut_hz = out.high_cut_hz.min(sweep(a * smooth(ramp(p, 0.05, 0.5)), OPEN_HZ, 1_600.0));
            out.gain *= 1.0 - 0.25 * a * smooth(ramp(p, 0.1, 0.6));
            out.gain *= 1.0 - a * smooth(ramp(beat, swap, swap + (length - swap) * 0.5));
        } else if beat >= 0.0 {
            let open_by = (swap / length).clamp(0.1, 1.0);
            let top = 700.0 + 1_700.0 * a;
            out.low_cut_hz = out.low_cut_hz.max(sweep(ramp(p, open_by * (0.3 + 0.4 * a), open_by), top, 0.0));
        }
    }
}

/// The next song's body lifted out while it comes in, gone by `open_by`.
pub fn entry_high_pass(p: f32, top_hz: f32, open_by: f32) -> f32 {
    let remaining = 1.0 - ramp(p, 0.0, open_by);
    if remaining <= 0.0 {
        return 0.0;
    }
    20.0 * (top_hz / 20.0).powf(remaining.powf(0.35))
}

/// Two loud songs at once are brought down to the loudness of one.
pub fn headroom(own: f32, other: f32) -> f32 {
    let power = own * own + other * other;
    if power > 1.0 { 1.0 / power.sqrt() } else { 1.0 }
}

/// A 0..1 ramp from `a` to `b`.
#[inline]
pub fn ramp(x: f32, a: f32, b: f32) -> f32 {
    if b <= a {
        if x >= b { 1.0 } else { 0.0 }
    } else {
        ((x - a) / (b - a)).clamp(0.0, 1.0)
    }
}

#[inline]
pub fn smooth(x: f32) -> f32 {
    x * x * (3.0 - 2.0 * x)
}

/// Equal-power fades.
#[inline]
pub fn fade_out(x: f32) -> f32 {
    (x.clamp(0.0, 1.0) * PI / 2.0).cos()
}
#[inline]
pub fn fade_in(x: f32) -> f32 {
    (x.clamp(0.0, 1.0) * PI / 2.0).sin()
}

/// Full until `at`, gone 1/16 beat later.
#[inline]
pub fn cut_at(beat: f32, at: f32) -> f32 {
    1.0 - ramp(beat, at - 0.0625, at)
}

/// Silent until `at`, then in over `over_beats`.
#[inline]
pub fn entry(beat: f32, at: f32, over_beats: f32) -> f32 {
    fade_in(ramp(beat, at, at + over_beats))
}

/// Exponential filter sweep; a sweep to 0 Hz ends exactly there.
pub fn sweep(t: f32, from: f32, to: f32) -> f32 {
    if t <= 0.0 {
        return from;
    }
    if t >= 1.0 {
        return to;
    }
    let a = from.max(20.0);
    let b = to.max(20.0);
    let v = a * (b / a).powf(t);
    if to <= 0.0 && t >= 0.98 { 0.0 } else { v }
}
