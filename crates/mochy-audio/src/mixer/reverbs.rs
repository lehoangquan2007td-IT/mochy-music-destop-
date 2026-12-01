//! The two reverbs (port of Android `fx/plugins/reverbs.h`): Mochy's own
//! Space, and Progenitor 2 from JamesDSP (MIT, see `progenitor.rs`).

use super::plugin::{KindInfo, Plugin, choice, log_param, param, preset, toggle};
use super::progenitor::{self, Reverb as ProgReverb, Settings as ProgSettings};
use super::space::{SpaceReverb, SpaceSettings};

pub mod space_idx {
    pub const PRE_DELAY: usize = 0;
    pub const DECAY: usize = 1;
    pub const BASS_MUL: usize = 2;
    pub const TREBLE_MUL: usize = 3;
    pub const BASS_HZ: usize = 4;
    pub const TREBLE_HZ: usize = 5;
    pub const SIZE: usize = 6;
    pub const DIFFUSION: usize = 7;
    pub const EARLY: usize = 8;
    pub const MOD_RATE: usize = 9;
    pub const MOD_DEPTH: usize = 10;
    pub const LOW_CUT: usize = 11;
    pub const HIGH_CUT: usize = 12;
    pub const WIDTH: usize = 13;
    pub const DUCK: usize = 14;
    pub const FREEZE: usize = 15;
    pub const MIX: usize = 16;
    pub const COUNT: usize = 17;
}

pub mod prog_idx {
    pub const OVERSAMPLE: usize = 0;
    pub const ER_TO_LATE: usize = 1;
    pub const ER_WET: usize = 2;
    pub const DRY: usize = 3;
    pub const ER_FACTOR: usize = 4;
    pub const ER_WIDTH: usize = 5;
    pub const WIDTH: usize = 6;
    pub const WET: usize = 7;
    pub const WANDER: usize = 8;
    pub const BASS_BOOST: usize = 9;
    pub const SPIN: usize = 10;
    pub const INPUT_LPF: usize = 11;
    pub const BASS_LPF: usize = 12;
    pub const DAMP_LPF: usize = 13;
    pub const OUTPUT_LPF: usize = 14;
    pub const RT60: usize = 15;
    pub const DELAY_MS: usize = 16;
    pub const COUNT: usize = 17;
}

pub fn space_info() -> KindInfo {
    KindInfo {
        id: "mochy.space",
        name: "Space",
        category: "Reverb",
        description: "A room whose bass, middle and treble each fade over their own time",
        params: vec![
            param("preDelay", "Pre-delay", "ms", 0.0, 250.0, 20.0),
            log_param("decay", "Decay", "s", 0.2, 20.0, 2.2),
            param("bassMul", "Bass decay", "×", 0.3, 2.5, 1.2),
            param("trebleMul", "Treble decay", "×", 0.1, 1.2, 0.55),
            log_param("bassHz", "Bass split", "Hz", 80.0, 800.0, 300.0),
            log_param("trebleHz", "Treble split", "Hz", 1500.0, 12000.0, 4500.0),
            param("size", "Size", "%", 0.0, 100.0, 55.0),
            param("diffusion", "Diffusion", "%", 0.0, 100.0, 75.0),
            param("early", "Early", "%", 0.0, 100.0, 35.0),
            log_param("modRate", "Drift rate", "Hz", 0.05, 4.0, 0.6),
            param("modDepth", "Drift", "%", 0.0, 100.0, 30.0),
            log_param("lowCut", "Low cut", "Hz", 20.0, 1000.0, 120.0),
            log_param("highCut", "High cut", "Hz", 1000.0, 20000.0, 11000.0),
            param("width", "Width", "%", 0.0, 200.0, 100.0),
            param("duck", "Duck", "%", 0.0, 100.0, 0.0),
            toggle("freeze", "Freeze", false),
            param("mix", "Mix", "%", 0.0, 100.0, 30.0),
        ],
        meters: vec![],
        presets: vec![
            preset("Room", &[8., 0.7, 1.1, 0.6, 250., 5000., 30., 70., 45., 0.5, 20., 100., 12000., 100., 0., 0., 25.]),
            preset("Studio booth", &[2., 0.35, 1.0, 0.5, 300., 6000., 15., 60., 60., 0.4, 10., 150., 14000., 80., 0., 0., 20.]),
            preset("Chamber", &[12., 1.4, 1.2, 0.55, 300., 4500., 45., 80., 40., 0.6, 25., 120., 11000., 100., 0., 0., 28.]),
            preset("Concert hall", &[25., 2.4, 1.3, 0.5, 300., 4000., 70., 80., 30., 0.5, 30., 100., 10000., 110., 0., 0., 30.]),
            preset("Cathedral", &[40., 6.0, 1.4, 0.45, 250., 3500., 100., 90., 20., 0.3, 35., 80., 9000., 120., 0., 0., 32.]),
            preset("Plate", &[0., 1.8, 0.8, 0.9, 400., 7000., 40., 95., 0., 0.9, 25., 200., 16000., 120., 0., 0., 25.]),
            preset("Vocal plate", &[15., 1.6, 0.7, 0.8, 500., 6500., 35., 90., 5., 0.8, 30., 250., 14000., 110., 40., 0., 22.]),
            preset("Ambience", &[5., 0.9, 1.0, 0.7, 300., 6000., 50., 60., 70., 0.4, 15., 120., 12000., 140., 0., 0., 18.]),
            preset("Dreamy", &[35., 8.0, 1.2, 0.6, 250., 4000., 90., 95., 10., 0.25, 70., 150., 8000., 150., 50., 0., 40.]),
            preset("Infinite", &[0., 20., 1., 1., 300., 5000., 80., 90., 0., 0.3, 40., 100., 10000., 130., 0., 1., 35.]),
        ],
        shows_tail: true,
        stereo_only: false,
        create: || Box::new(SpacePlugin::default()),
    }
}

pub fn space_settings(v: &[f32]) -> SpaceSettings {
    use space_idx::*;
    SpaceSettings {
        pre_delay_ms: v[PRE_DELAY],
        decay_sec: v[DECAY],
        bass_mul: v[BASS_MUL],
        treble_mul: v[TREBLE_MUL],
        bass_hz: v[BASS_HZ],
        treble_hz: v[TREBLE_HZ],
        size: v[SIZE] / 100.0,
        diffusion: v[DIFFUSION] / 100.0,
        early: v[EARLY] / 100.0,
        mod_hz: v[MOD_RATE],
        mod_depth: v[MOD_DEPTH] / 100.0,
        low_cut_hz: v[LOW_CUT],
        high_cut_hz: v[HIGH_CUT],
        width: v[WIDTH] / 100.0,
        duck: v[DUCK] / 100.0,
        freeze: v[FREEZE] > 0.5,
        mix: v[MIX] / 100.0,
    }
}

#[derive(Default)]
pub struct SpacePlugin {
    reverb: SpaceReverb,
    started: bool,
}

impl Plugin for SpacePlugin {
    fn prepare(&mut self, rate: f64, _max_block: usize) {
        self.reverb.prepare(rate);
    }
    fn reset(&mut self) {
        self.reverb.reset();
    }
    fn update(&mut self, v: &[f32]) {
        if v.len() < space_idx::COUNT {
            return;
        }
        self.reverb.apply(&space_settings(v), !self.started);
        self.started = true;
    }
    fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        self.reverb.process(l, r, false);
    }
}

const OVERSAMPLE: &[&str] = &["1x", "2x"];

pub fn progenitor_info() -> KindInfo {
    KindInfo {
        id: "mochy.progenitor",
        name: "Progenitor",
        category: "Reverb",
        description: "Progenitor 2, the dense hall from JamesDSP, with every knob open",
        params: vec![
            choice("oversample", "Oversample", OVERSAMPLE, 0),
            param("erToLate", "Early to tail", "%", 0.0, 100.0, 40.0),
            param("erWet", "Early level", "dB", -70.0, 0.0, -9.0),
            param("dry", "Dry", "dB", -70.0, 6.0, -7.0),
            param("erFactor", "Early size", "", 0.5, 2.5, 1.6),
            param("erWidth", "Early width", "", -1.0, 1.0, 0.7),
            param("width", "Width", "", 0.0, 1.0, 1.0),
            param("wet", "Wet", "dB", -70.0, 6.0, 0.0),
            param("wander", "Wander", "", 0.05, 0.6, 0.25),
            param("bassBoost", "Bass boost", "", 0.0, 0.6, 0.15),
            log_param("spin", "Spin", "Hz", 0.1, 5.0, 0.7),
            log_param("inputLpf", "Input cut", "Hz", 1000.0, 20000.0, 17000.0),
            log_param("bassLpf", "Bass cut", "Hz", 50.0, 1500.0, 500.0),
            log_param("dampLpf", "Damping", "Hz", 1000.0, 20000.0, 7000.0),
            log_param("outputLpf", "Output cut", "Hz", 1000.0, 20000.0, 10000.0),
            log_param("rt60", "Decay", "s", 0.1, 30.0, 3.2),
            param("delay", "Delay", "ms", -100.0, 100.0, 20.0),
        ],
        meters: vec![],
        presets: progenitor::PRESETS
            .iter()
            .map(|(name, s)| {
                preset(
                    name,
                    &[
                        (s.oversample - 1) as f32,
                        s.er_to_late * 100.0,
                        s.er_wet_db,
                        s.dry_db,
                        s.er_factor,
                        s.er_width,
                        s.width,
                        s.wet_db,
                        s.wander,
                        s.bass_boost,
                        s.spin,
                        s.input_lpf,
                        s.bass_lpf,
                        s.damp_lpf,
                        s.output_lpf,
                        s.rt60,
                        s.delay * 1000.0,
                    ],
                )
            })
            .collect(),
        shows_tail: true,
        stereo_only: false,
        create: || Box::new(ProgenitorPlugin::default()),
    }
}

pub fn progenitor_settings(v: &[f32]) -> ProgSettings {
    use prog_idx::*;
    ProgSettings {
        oversample: v[OVERSAMPLE] as i32 + 1,
        er_to_late: v[ER_TO_LATE] / 100.0,
        er_wet_db: v[ER_WET],
        dry_db: v[DRY],
        er_factor: v[ER_FACTOR],
        er_width: v[ER_WIDTH],
        width: v[WIDTH],
        wet_db: v[WET],
        wander: v[WANDER],
        bass_boost: v[BASS_BOOST],
        spin: v[SPIN],
        input_lpf: v[INPUT_LPF],
        bass_lpf: v[BASS_LPF],
        damp_lpf: v[DAMP_LPF],
        output_lpf: v[OUTPUT_LPF],
        rt60: v[RT60],
        delay: v[DELAY_MS] / 1000.0,
    }
}

pub struct ProgenitorPlugin {
    reverb: Box<ProgReverb>,
    settings: ProgSettings,
    rate: i32,
    configured: bool,
}

impl Default for ProgenitorPlugin {
    fn default() -> Self {
        ProgenitorPlugin { reverb: Box::default(), settings: ProgSettings::default(), rate: 48_000, configured: false }
    }
}

impl Plugin for ProgenitorPlugin {
    fn prepare(&mut self, rate: f64, _max_block: usize) {
        self.rate = rate as i32;
        // the early size reaches 2.5 and the pre-delay ±100 ms: reserve for the largest room once
        self.reverb.reserve(self.rate, 2.5, 0.1);
        self.reverb.configure(self.rate, &self.settings);
        self.configured = true;
    }
    fn reset(&mut self) {
        self.reverb.configure(self.rate, &self.settings);
    }
    fn update(&mut self, v: &[f32]) {
        if v.len() < prog_idx::COUNT {
            return;
        }
        let s = progenitor_settings(v);
        let reshape = !self.configured || !ProgReverb::same_shape(&s, &self.settings);
        self.settings = s;
        if reshape {
            self.reverb.configure(self.rate, &self.settings);
        } else {
            self.reverb.retune(self.rate, &self.settings);
        }
        self.configured = true;
    }
    fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        for (a, b) in l.iter_mut().zip(r.iter_mut()) {
            (*a, *b) = self.reverb.process(*a, *b);
        }
    }
}

/// The registered Space kind (for the Audio FX reverb card).
pub fn space_info_ref() -> &'static KindInfo {
    super::plugin::find("mochy.space").expect("space is built in")
}

/// The registered Progenitor kind (for the Audio FX reverb card).
pub fn progenitor_info_ref() -> &'static KindInfo {
    super::plugin::find("mochy.progenitor").expect("progenitor is built in")
}
