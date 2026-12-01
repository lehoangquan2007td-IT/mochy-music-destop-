//! Effects that shape level, stereo and tone (port of Android
//! `fx/plugins/tone.h`): utility, stereo, parametric EQ, filter.

use super::dsp::{Biquad, DelayLine, FilterShape, OnePole, PI, Smoothed, db_to_gain, undenormal};
use super::plugin::{KindInfo, Plugin, choice, log_param, param, toggle};

pub fn utility_info() -> KindInfo {
    KindInfo {
        id: "mochy.utility",
        name: "Utility",
        category: "Utility",
        description: "Gain, pan, width, polarity and channel swap",
        params: vec![
            param("gain", "Gain", "dB", -36.0, 24.0, 0.0),
            param("pan", "Pan", "", -100.0, 100.0, 0.0),
            param("width", "Width", "%", 0.0, 200.0, 100.0),
            toggle("invertL", "Flip left", false),
            toggle("invertR", "Flip right", false),
            toggle("swap", "Swap sides", false),
        ],
        meters: vec![],
        presets: vec![],
        shows_tail: false,
        stereo_only: false,
        create: || Box::new(Utility::default()),
    }
}

#[derive(Default)]
pub struct Utility {
    gain_l: Smoothed,
    gain_r: Smoothed,
    width: Smoothed,
    swap: bool,
}

impl Plugin for Utility {
    fn prepare(&mut self, rate: f64, _: usize) {
        self.gain_l.prepare(rate, 20.0);
        self.gain_r.prepare(rate, 20.0);
        self.width.prepare(rate, 20.0);
    }
    fn reset(&mut self) {
        self.gain_l.snap(self.gain_l.target);
        self.gain_r.snap(self.gain_r.target);
        self.width.snap(self.width.target);
    }
    fn update(&mut self, v: &[f32]) {
        let gain = db_to_gain(v[0]);
        let pan = v[1] / 100.0;
        // constant power, so a centred pan sits where it was before panning
        let angle = (pan + 1.0) * PI * 0.25;
        let flip = |on: f32| if on > 0.5 { -1.0 } else { 1.0 };
        self.gain_l.set(gain * angle.cos() * std::f32::consts::SQRT_2 * flip(v[3]));
        self.gain_r.set(gain * angle.sin() * std::f32::consts::SQRT_2 * flip(v[4]));
        self.width.set(v[2] / 100.0);
        self.swap = v[5] > 0.5;
    }
    fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        for (x, y) in l.iter_mut().zip(r.iter_mut()) {
            let (a, b) = if self.swap { (*y, *x) } else { (*x, *y) };
            let w = self.width.next();
            let mid = (a + b) * 0.5;
            let side = (a - b) * 0.5 * w;
            *x = (mid + side) * self.gain_l.next();
            *y = (mid - side) * self.gain_r.next();
        }
    }
}

pub fn stereo_info() -> KindInfo {
    KindInfo {
        id: "mochy.stereo",
        name: "Stereo",
        category: "Utility",
        description: "Width, mid and side levels, mono bass and a haas widener",
        params: vec![
            param("width", "Width", "%", 0.0, 200.0, 100.0),
            param("mid", "Mid", "dB", -18.0, 12.0, 0.0),
            param("side", "Side", "dB", -18.0, 12.0, 0.0),
            log_param("bassMono", "Mono bass", "Hz", 20.0, 400.0, 20.0),
            param("haas", "Haas", "ms", 0.0, 30.0, 0.0),
            param("balance", "Balance", "", -100.0, 100.0, 0.0),
        ],
        meters: vec![],
        presets: vec![],
        shows_tail: false,
        stereo_only: true,
        create: || Box::new(Stereo::default()),
    }
}

pub struct Stereo {
    rate: f64,
    haas: DelayLine,
    bass_l: OnePole,
    bass_r: OnePole,
    mid: Smoothed,
    side: Smoothed,
    mono_bass: bool,
    haas_samples: i32,
    bal_l: f32,
    bal_r: f32,
}

impl Default for Stereo {
    fn default() -> Self {
        Stereo {
            rate: 48_000.0,
            haas: DelayLine::default(),
            bass_l: OnePole::default(),
            bass_r: OnePole::default(),
            mid: Smoothed::default(),
            side: Smoothed::default(),
            mono_bass: false,
            haas_samples: 0,
            bal_l: 1.0,
            bal_r: 1.0,
        }
    }
}

impl Plugin for Stereo {
    fn prepare(&mut self, rate: f64, _: usize) {
        self.rate = rate;
        self.haas.prepare((0.032 * rate) as usize + 4);
        self.mid.prepare(rate, 20.0);
        self.side.prepare(rate, 20.0);
    }
    fn reset(&mut self) {
        self.haas.reset();
        self.bass_l.reset();
        self.bass_r.reset();
    }
    fn update(&mut self, v: &[f32]) {
        let width = v[0] / 100.0;
        self.mid.set(db_to_gain(v[1]));
        self.side.set(db_to_gain(v[2]) * width);
        // 20 Hz is the knob's off position
        self.mono_bass = v[3] > 21.0;
        self.bass_l.set_cutoff(self.rate, v[3]);
        self.bass_r.set_cutoff(self.rate, v[3]);
        self.haas_samples = (v[4] * 0.001 * self.rate as f32) as i32;
        let bal = v[5] / 100.0;
        self.bal_l = if bal > 0.0 { 1.0 - bal } else { 1.0 };
        self.bal_r = if bal < 0.0 { 1.0 + bal } else { 1.0 };
    }
    fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        for (x, y) in l.iter_mut().zip(r.iter_mut()) {
            let (mut a, mut b) = (*x, *y);
            if self.mono_bass {
                // the lows of each side go to the middle and the highs keep their place
                let (low_a, low_b) = (self.bass_l.lowpass(a), self.bass_r.lowpass(b));
                let low_mid = (low_a + low_b) * 0.5;
                a = a - low_a + low_mid;
                b = b - low_b + low_mid;
            }
            let mid = (a + b) * 0.5 * self.mid.next();
            let side = (a - b) * 0.5 * self.side.next();
            a = mid + side;
            b = mid - side;
            self.haas.write(b);
            if self.haas_samples > 0 {
                b = self.haas.read(self.haas_samples);
            }
            *x = a * self.bal_l;
            *y = b * self.bal_r;
        }
    }
}

const BANDS: usize = 7;

pub fn eq_info() -> KindInfo {
    KindInfo {
        id: "mochy.eq",
        name: "Parametric EQ",
        category: "EQ & filter",
        description: "Low and high cut, two shelves and three bells",
        params: vec![
            log_param("lowCut", "Low cut", "Hz", 10.0, 1000.0, 10.0),
            log_param("lowShelfHz", "Low shelf", "Hz", 30.0, 500.0, 100.0),
            param("lowShelfDb", "Low gain", "dB", -18.0, 18.0, 0.0),
            log_param("p1Hz", "Bell 1", "Hz", 40.0, 2000.0, 250.0),
            param("p1Db", "Bell 1 gain", "dB", -18.0, 18.0, 0.0),
            log_param("p1Q", "Bell 1 Q", "", 0.2, 10.0, 1.0),
            log_param("p2Hz", "Bell 2", "Hz", 150.0, 8000.0, 1000.0),
            param("p2Db", "Bell 2 gain", "dB", -18.0, 18.0, 0.0),
            log_param("p2Q", "Bell 2 Q", "", 0.2, 10.0, 1.0),
            log_param("p3Hz", "Bell 3", "Hz", 600.0, 18000.0, 4000.0),
            param("p3Db", "Bell 3 gain", "dB", -18.0, 18.0, 0.0),
            log_param("p3Q", "Bell 3 Q", "", 0.2, 10.0, 1.0),
            log_param("highShelfHz", "High shelf", "Hz", 1500.0, 18000.0, 8000.0),
            param("highShelfDb", "High gain", "dB", -18.0, 18.0, 0.0),
            log_param("highCut", "High cut", "Hz", 1000.0, 22000.0, 22000.0),
            param("output", "Output", "dB", -18.0, 18.0, 0.0),
        ],
        meters: vec![],
        presets: vec![],
        shows_tail: false,
        stereo_only: false,
        create: || Box::new(Eq::default()),
    }
}

pub struct Eq {
    rate: f64,
    left: [Biquad; BANDS],
    right: [Biquad; BANDS],
    active: [bool; BANDS],
    out: Smoothed,
}

impl Default for Eq {
    fn default() -> Self {
        Eq { rate: 48_000.0, left: [Biquad::default(); BANDS], right: [Biquad::default(); BANDS], active: [false; BANDS], out: Smoothed::default() }
    }
}

impl Eq {
    fn configure(&mut self, band: usize, shape: FilterShape, hz: f32, q: f32, db: f32) {
        // only the coefficients change, so a moving knob keeps the filter's memory and never clicks
        let (z1l, z2l, z1r, z2r) = (self.left[band].z1, self.left[band].z2, self.right[band].z1, self.right[band].z2);
        self.left[band].set(shape, self.rate, hz, q, db);
        self.right[band] = self.left[band];
        (self.left[band].z1, self.left[band].z2, self.right[band].z1, self.right[band].z2) = (z1l, z2l, z1r, z2r);
    }
}

impl Plugin for Eq {
    fn prepare(&mut self, rate: f64, _: usize) {
        self.rate = rate;
        self.out.prepare(rate, 20.0);
    }
    fn reset(&mut self) {
        for b in self.left.iter_mut().chain(self.right.iter_mut()) {
            b.reset();
        }
    }
    fn update(&mut self, v: &[f32]) {
        // 10 Hz and 22 kHz are the cuts' off positions; a flat band costs nothing
        self.active = [
            v[0] > 10.5,
            v[2].abs() > 0.01,
            v[4].abs() > 0.01,
            v[7].abs() > 0.01,
            v[10].abs() > 0.01,
            v[13].abs() > 0.01,
            v[14] < 21900.0,
        ];
        self.configure(0, FilterShape::HighPass, v[0], crate::mixer::dsp::BUTTERWORTH_Q, 0.0);
        self.configure(1, FilterShape::LowShelf, v[1], crate::mixer::dsp::BUTTERWORTH_Q, v[2]);
        self.configure(2, FilterShape::Peak, v[3], v[5], v[4]);
        self.configure(3, FilterShape::Peak, v[6], v[8], v[7]);
        self.configure(4, FilterShape::Peak, v[9], v[11], v[10]);
        self.configure(5, FilterShape::HighShelf, v[12], crate::mixer::dsp::BUTTERWORTH_Q, v[13]);
        self.configure(6, FilterShape::LowPass, v[14], crate::mixer::dsp::BUTTERWORTH_Q, 0.0);
        self.out.set(db_to_gain(v[15]));
    }
    fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        for b in 0..BANDS {
            if !self.active[b] {
                continue;
            }
            let (fl, fr) = (&mut self.left[b], &mut self.right[b]);
            for (x, y) in l.iter_mut().zip(r.iter_mut()) {
                *x = fl.process(*x);
                *y = fr.process(*y);
            }
        }
        for (x, y) in l.iter_mut().zip(r.iter_mut()) {
            let g = self.out.next();
            *x *= g;
            *y *= g;
        }
    }
}

pub fn filter_info() -> KindInfo {
    KindInfo {
        id: "mochy.filter",
        name: "Filter",
        category: "EQ & filter",
        description: "A resonant low, high, band or notch filter that sweeps smoothly",
        params: vec![
            choice("type", "Type", &["Low pass", "High pass", "Band pass", "Notch"], 0),
            log_param("cutoff", "Cutoff", "Hz", 20.0, 20000.0, 2000.0),
            param("resonance", "Resonance", "%", 0.0, 100.0, 20.0),
            choice("slope", "Slope", &["12 dB", "24 dB"], 0),
            param("drive", "Drive", "dB", 0.0, 24.0, 0.0),
            param("mix", "Mix", "%", 0.0, 100.0, 100.0),
        ],
        meters: vec![],
        presets: vec![],
        shows_tail: false,
        stereo_only: false,
        create: || Box::new(Filter::default()),
    }
}

#[derive(Default, Clone, Copy)]
struct Svf {
    ic1: f32,
    ic2: f32,
}

/// A state-variable filter in Zavalishin's trapezoidal form, which stays stable while its cutoff sweeps.
pub struct Filter {
    rate: f64,
    state: [Svf; 4],
    cutoff: Smoothed,
    mix: Smoothed,
    k: f32,
    drive: f32,
    kind: i32,
    stages: usize,
}

impl Default for Filter {
    fn default() -> Self {
        Filter { rate: 48_000.0, state: [Svf::default(); 4], cutoff: Smoothed::default(), mix: Smoothed::default(), k: 1.4, drive: 1.0, kind: 0, stages: 1 }
    }
}

impl Filter {
    #[inline]
    fn tick(k: f32, kind: i32, s: &mut Svf, x: f32, g: f32, a1: f32) -> f32 {
        let v1 = a1 * (s.ic1 + g * (x - s.ic2));
        let v2 = s.ic2 + g * v1;
        s.ic1 = undenormal(2.0 * v1 - s.ic1);
        s.ic2 = undenormal(2.0 * v2 - s.ic2);
        let (low, band, high) = (v2, v1, x - k * v1 - v2);
        match kind {
            1 => high,
            2 => band * k,
            3 => low + high,
            _ => low,
        }
    }
}

impl Plugin for Filter {
    fn prepare(&mut self, rate: f64, _: usize) {
        self.rate = rate;
        self.cutoff.prepare(rate, 30.0);
        self.mix.prepare(rate, 20.0);
    }
    fn reset(&mut self) {
        self.state = [Svf::default(); 4];
    }
    fn update(&mut self, v: &[f32]) {
        self.kind = v[0] as i32;
        self.cutoff.set(v[1]);
        if self.cutoff.value <= 0.0 {
            self.cutoff.snap(v[1]);
        }
        self.k = 2.0 - 1.95 * (v[2] / 100.0);
        self.stages = if v[3] > 0.5 { 2 } else { 1 };
        self.drive = db_to_gain(v[4]);
        self.mix.set(v[5] / 100.0);
    }
    fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        let rate = self.rate as f32;
        for (xl, xr) in l.iter_mut().zip(r.iter_mut()) {
            let hz = self.cutoff.next().clamp(20.0, rate * 0.45);
            let g = (PI * hz / rate).tan();
            let a1 = 1.0 / (1.0 + g * (g + self.k));
            let mix = self.mix.next();
            let mut x = [*xl, *xr];
            for (c, xc) in x.iter_mut().enumerate() {
                let mut y = if self.drive > 1.001 { (*xc * self.drive).tanh() / self.drive.tanh() } else { *xc };
                for s in 0..self.stages {
                    y = Self::tick(self.k, self.kind, &mut self.state[c * 2 + s], y, g, a1);
                }
                *xc = *xc * (1.0 - mix) + y * mix;
            }
            *xl = x[0];
            *xr = x[1];
        }
    }
}
