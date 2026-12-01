//! Effects that add movement and grit (port of Android
//! `fx/plugins/colour.h`): saturation, delay, chorus / flanger / vibrato.

use super::dsp::{DelayLine, Lfo, OnePole, Smoothed, db_to_gain, undenormal};
use super::plugin::{KindInfo, Plugin, choice, log_param, param, toggle};

pub fn saturation_info() -> KindInfo {
    KindInfo {
        id: "mochy.saturation",
        name: "Saturation",
        category: "Colour",
        description: "Tape, tube or hard clipping, kept clean of aliasing",
        params: vec![
            param("drive", "Drive", "dB", 0.0, 36.0, 6.0),
            choice("type", "Type", &["Tape", "Tube", "Clip"], 0),
            param("tone", "Tone", "", -100.0, 100.0, 0.0),
            param("mix", "Mix", "%", 0.0, 100.0, 100.0),
            param("output", "Output", "dB", -18.0, 18.0, 0.0),
        ],
        meters: vec![],
        presets: vec![],
        shows_tail: false,
        stereo_only: false,
        create: || Box::new(Saturation::default()),
    }
}

const TUBE_BIAS: f32 = 0.3;

/// Curves run through their antiderivative (ADAA), which keeps the new
/// harmonics from folding back as aliasing without oversampling.
pub struct Saturation {
    drive: Smoothed,
    mix: Smoothed,
    out: Smoothed,
    tilt_l: OnePole,
    tilt_r: OnePole,
    prev_l: f32,
    prev_r: f32,
    low_gain: f32,
    high_gain: f32,
    tilting: bool,
    kind: i32,
}

impl Default for Saturation {
    fn default() -> Self {
        Saturation {
            drive: Smoothed::default(),
            mix: Smoothed::default(),
            out: Smoothed::default(),
            tilt_l: OnePole::default(),
            tilt_r: OnePole::default(),
            prev_l: 0.0,
            prev_r: 0.0,
            low_gain: 1.0,
            high_gain: 1.0,
            tilting: false,
            kind: 0,
        }
    }
}

fn log_cosh(x: f32) -> f32 {
    let a = x.abs();
    a + (-2.0 * a).exp().ln_1p() - std::f32::consts::LN_2
}

impl Saturation {
    fn curve(kind: i32, x: f32) -> f32 {
        match kind {
            1 => (x + TUBE_BIAS).tanh() - TUBE_BIAS.tanh(),
            2 => x.clamp(-1.0, 1.0),
            _ => x.tanh(),
        }
    }

    fn antiderivative(kind: i32, x: f32) -> f32 {
        match kind {
            1 => log_cosh(x + TUBE_BIAS) - x * TUBE_BIAS.tanh(),
            2 => {
                if x.abs() <= 1.0 {
                    x * x * 0.5
                } else {
                    x.abs() - 0.5
                }
            }
            _ => log_cosh(x),
        }
    }

    #[inline]
    fn shape(kind: i32, x: f32, prev: &mut f32) -> f32 {
        let dx = x - *prev;
        let y = if dx.abs() > 1e-4 {
            (Self::antiderivative(kind, x) - Self::antiderivative(kind, *prev)) / dx
        } else {
            Self::curve(kind, (x + *prev) * 0.5)
        };
        *prev = x;
        y
    }
}

impl Plugin for Saturation {
    fn prepare(&mut self, rate: f64, _: usize) {
        self.drive.prepare(rate, 20.0);
        self.mix.prepare(rate, 20.0);
        self.out.prepare(rate, 20.0);
        self.tilt_l.set_cutoff(rate, 800.0);
        self.tilt_r.set_cutoff(rate, 800.0);
        self.reset();
    }
    fn reset(&mut self) {
        self.prev_l = 0.0;
        self.prev_r = 0.0;
        self.tilt_l.reset();
        self.tilt_r.reset();
    }
    fn update(&mut self, v: &[f32]) {
        self.drive.set(db_to_gain(v[0]));
        self.kind = v[1] as i32;
        let tilt = v[2] / 100.0;
        self.low_gain = db_to_gain(-6.0 * tilt);
        self.high_gain = db_to_gain(6.0 * tilt);
        self.tilting = tilt.abs() > 0.001;
        self.mix.set(v[3] / 100.0);
        self.out.set(db_to_gain(v[4]));
    }
    fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        let kind = self.kind;
        for (x, y) in l.iter_mut().zip(r.iter_mut()) {
            let d = self.drive.next();
            // a harder drive is pulled back down, so the knob changes the colour more than the level
            let level = 1.0 / d.powf(0.6);
            let (mix, out) = (self.mix.next(), self.out.next());
            let mut wl = Self::shape(kind, *x * d, &mut self.prev_l) * level;
            let mut wr = Self::shape(kind, *y * d, &mut self.prev_r) * level;
            if self.tilting {
                let (low_l, low_r) = (self.tilt_l.lowpass(wl), self.tilt_r.lowpass(wr));
                wl = low_l * self.low_gain + (wl - low_l) * self.high_gain;
                wr = low_r * self.low_gain + (wr - low_r) * self.high_gain;
            }
            *x = (*x * (1.0 - mix) + wl * mix) * out;
            *y = (*y * (1.0 - mix) + wr * mix) * out;
        }
    }
}

pub const DELAY_MAX_MS: f32 = 2000.0;

pub fn delay_info() -> KindInfo {
    KindInfo {
        id: "mochy.delay",
        name: "Delay",
        category: "Time",
        description: "Echoes that darken as they repeat, with ping-pong and ducking",
        params: vec![
            log_param("time", "Time", "ms", 1.0, DELAY_MAX_MS, 350.0),
            param("feedback", "Feedback", "%", 0.0, 95.0, 35.0),
            toggle("pingPong", "Ping-pong", false),
            log_param("lowCut", "Low cut", "Hz", 20.0, 2000.0, 150.0),
            log_param("highCut", "High cut", "Hz", 1000.0, 20000.0, 6000.0),
            param("wow", "Wow", "%", 0.0, 100.0, 10.0),
            param("duck", "Duck", "%", 0.0, 100.0, 0.0),
            param("mix", "Mix", "%", 0.0, 100.0, 25.0),
        ],
        meters: vec![],
        presets: vec![],
        shows_tail: true,
        stereo_only: false,
        create: || Box::new(Delay::default()),
    }
}

pub struct Delay {
    rate: f64,
    line_l: DelayLine,
    line_r: DelayLine,
    low_l: OnePole,
    low_r: OnePole,
    high_l: OnePole,
    high_r: OnePole,
    time: Smoothed,
    mix: Smoothed,
    wow: Lfo,
    feedback: f32,
    wow_depth: f32,
    duck: f32,
    duck_env: f32,
    duck_attack: f32,
    duck_release: f32,
    ping_pong: bool,
}

impl Default for Delay {
    fn default() -> Self {
        Delay {
            rate: 48_000.0,
            line_l: DelayLine::default(),
            line_r: DelayLine::default(),
            low_l: OnePole::default(),
            low_r: OnePole::default(),
            high_l: OnePole::default(),
            high_r: OnePole::default(),
            time: Smoothed::default(),
            mix: Smoothed::default(),
            wow: Lfo::default(),
            feedback: 0.35,
            wow_depth: 0.0,
            duck: 0.0,
            duck_env: 0.0,
            duck_attack: 0.0,
            duck_release: 0.0,
            ping_pong: false,
        }
    }
}

impl Plugin for Delay {
    fn prepare(&mut self, rate: f64, _: usize) {
        self.rate = rate;
        let len = ((DELAY_MAX_MS + 20.0) as f64 * 0.001 * rate) as usize;
        self.line_l.prepare(len);
        self.line_r.prepare(len);
        self.time.prepare(rate, 150.0);
        self.mix.prepare(rate, 20.0);
        self.wow.set(rate, 0.4);
        self.duck_attack = 1.0 - (-1.0 / (0.005 * rate as f32)).exp();
        self.duck_release = 1.0 - (-1.0 / (0.25 * rate as f32)).exp();
        self.reset();
    }
    fn reset(&mut self) {
        self.line_l.reset();
        self.line_r.reset();
        self.low_l.reset();
        self.low_r.reset();
        self.high_l.reset();
        self.high_r.reset();
        self.duck_env = 0.0;
        self.time.snap(self.time.target);
    }
    fn update(&mut self, v: &[f32]) {
        let rate = self.rate;
        self.time.set(v[0] * 0.001 * rate as f32);
        if self.time.value <= 0.0 {
            self.time.snap(self.time.target);
        }
        self.feedback = v[1] / 100.0;
        self.ping_pong = v[2] > 0.5;
        self.low_l.set_cutoff(rate, v[3]);
        self.low_r.set_cutoff(rate, v[3]);
        self.high_l.set_cutoff(rate, v[4]);
        self.high_r.set_cutoff(rate, v[4]);
        self.wow_depth = v[5] / 100.0 * 0.002 * rate as f32;
        self.duck = v[6] / 100.0;
        self.mix.set(v[7] / 100.0);
    }
    fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        let max_delay = (self.line_l.capacity() - 4) as f32;
        for (x, y) in l.iter_mut().zip(r.iter_mut()) {
            let wobble = self.wow.next() * self.wow_depth;
            let delay = (self.time.next() + wobble).clamp(1.0, max_delay);
            let echo_l = self.line_l.read_cubic(delay);
            let echo_r = self.line_r.read_cubic(delay);
            // each repeat loses its lows and highs, the way tape and old units did
            let fb_l = self.high_l.lowpass(self.low_l.highpass(echo_l)) * self.feedback;
            let fb_r = self.high_r.lowpass(self.low_r.highpass(echo_r)) * self.feedback;
            if self.ping_pong {
                self.line_l.write(undenormal((*x + *y) * 0.5 + fb_r));
                self.line_r.write(undenormal(fb_l));
            } else {
                self.line_l.write(undenormal(*x + fb_l));
                self.line_r.write(undenormal(*y + fb_r));
            }
            let mut duck_gain = 1.0;
            if self.duck > 0.0 {
                let level = x.abs().max(y.abs());
                let k = if level > self.duck_env { self.duck_attack } else { self.duck_release };
                self.duck_env += (level - self.duck_env) * k;
                duck_gain = 1.0 / (1.0 + self.duck * 8.0 * self.duck_env);
            }
            let mix = self.mix.next();
            let dry = (2.0 * (1.0 - mix)).min(1.0);
            let wet = (2.0 * mix).min(1.0) * duck_gain;
            *x = *x * dry + echo_l * wet;
            *y = *y * dry + echo_r * wet;
        }
    }
}

pub fn chorus_info() -> KindInfo {
    KindInfo {
        id: "mochy.chorus",
        name: "Chorus",
        category: "Time",
        description: "Chorus, flanger or vibrato from one moving delay per side",
        params: vec![
            choice("mode", "Mode", &["Chorus", "Flanger", "Vibrato"], 0),
            log_param("rate", "Rate", "Hz", 0.05, 10.0, 0.8),
            param("depth", "Depth", "%", 0.0, 100.0, 40.0),
            log_param("delay", "Delay", "ms", 0.5, 30.0, 12.0),
            param("feedback", "Feedback", "%", -95.0, 95.0, 0.0),
            param("phase", "Stereo", "°", 0.0, 180.0, 90.0),
            param("mix", "Mix", "%", 0.0, 100.0, 50.0),
        ],
        meters: vec![],
        presets: vec![],
        shows_tail: false,
        stereo_only: false,
        create: || Box::new(Chorus::default()),
    }
}

pub struct Chorus {
    rate: f64,
    line_l: DelayLine,
    line_r: DelayLine,
    lfo_l: Lfo,
    lfo_r: Lfo,
    mix: Smoothed,
    base: Smoothed,
    depth: f32,
    feedback: f32,
    phase: f32,
    mode: i32,
}

impl Default for Chorus {
    fn default() -> Self {
        Chorus {
            rate: 48_000.0,
            line_l: DelayLine::default(),
            line_r: DelayLine::default(),
            lfo_l: Lfo::default(),
            lfo_r: Lfo::default(),
            mix: Smoothed::default(),
            base: Smoothed::default(),
            depth: 0.4,
            feedback: 0.0,
            phase: -1.0,
            mode: 0,
        }
    }
}

impl Plugin for Chorus {
    fn prepare(&mut self, rate: f64, _: usize) {
        self.rate = rate;
        self.line_l.prepare((0.05 * rate) as usize + 8);
        self.line_r.prepare((0.05 * rate) as usize + 8);
        self.mix.prepare(rate, 20.0);
        self.base.prepare(rate, 80.0);
        self.reset();
    }
    fn reset(&mut self) {
        self.line_l.reset();
        self.line_r.reset();
    }
    fn update(&mut self, v: &[f32]) {
        self.mode = v[0] as i32;
        self.lfo_l.set(self.rate, v[1]);
        self.lfo_r.set(self.rate, v[1]);
        let phase = v[5] / 360.0;
        if phase != self.phase {
            self.lfo_r.phase = self.lfo_l.phase + phase;
            if self.lfo_r.phase >= 1.0 {
                self.lfo_r.phase -= 1.0;
            }
            self.phase = phase;
        }
        let ms = if self.mode == 1 { v[3].min(5.0) } else { v[3] };
        self.base.set(ms * 0.001 * self.rate as f32);
        if self.base.value <= 0.0 {
            self.base.snap(self.base.target);
        }
        self.depth = v[2] / 100.0;
        self.feedback = if self.mode == 1 { v[4] / 100.0 } else { v[4] / 200.0 };
        self.mix.set(if self.mode == 2 { 1.0 } else { v[6] / 100.0 });
    }
    fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        for (x, y) in l.iter_mut().zip(r.iter_mut()) {
            let base = self.base.next();
            let swing = base * 0.9 * self.depth;
            let dl = (base + self.lfo_l.next() * swing).max(1.0);
            let dr = (base + self.lfo_r.next() * swing).max(1.0);
            let (wet_l, wet_r) = (self.line_l.read_cubic(dl), self.line_r.read_cubic(dr));
            self.line_l.write(undenormal(*x + wet_l * self.feedback));
            self.line_r.write(undenormal(*y + wet_r * self.feedback));
            let mix = self.mix.next();
            *x = *x * (1.0 - mix) + wet_l * mix;
            *y = *y * (1.0 - mix) + wet_r * mix;
        }
    }
}
