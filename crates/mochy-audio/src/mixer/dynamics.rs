//! Effects that follow the level (port of Android `fx/plugins/dynamics.h`):
//! compressor, look-ahead limiter, gate, transient shaper.

use super::dsp::{DelayLine, OnePole, Smoothed, db_to_gain, env_coeff, gain_to_db};
use super::plugin::{KindInfo, Plugin, choice, log_param, meter, param, toggle};

pub fn compressor_info() -> KindInfo {
    KindInfo {
        id: "mochy.compressor",
        name: "Compressor",
        category: "Dynamics",
        description: "Evens out the level, with a soft knee and a parallel mix",
        params: vec![
            param("threshold", "Threshold", "dB", -60.0, 0.0, -18.0),
            log_param("ratio", "Ratio", ":1", 1.0, 20.0, 3.0),
            param("knee", "Knee", "dB", 0.0, 24.0, 6.0),
            log_param("attack", "Attack", "ms", 0.1, 100.0, 10.0),
            log_param("release", "Release", "ms", 10.0, 2000.0, 120.0),
            param("makeup", "Makeup", "dB", 0.0, 24.0, 0.0),
            toggle("autoMakeup", "Auto makeup", false),
            choice("detector", "Detector", &["Peak", "RMS"], 1),
            param("link", "Stereo link", "%", 0.0, 100.0, 100.0),
            log_param("sidechain", "Sidechain cut", "Hz", 20.0, 300.0, 20.0),
            param("mix", "Mix", "%", 0.0, 100.0, 100.0),
        ],
        meters: vec![meter("gr", "Reduction", "dB", -24.0, 0.0)],
        presets: vec![],
        shows_tail: false,
        stereo_only: false,
        create: || Box::new(Compressor::default()),
    }
}

pub struct Compressor {
    rate: f64,
    threshold: f32,
    slope: f32,
    knee: f32,
    attack: f32,
    release: f32,
    rms: f32,
    link: f32,
    rms_mode: bool,
    sidechain: bool,
    gr_l: f32,
    gr_r: f32,
    ms_l: f32,
    ms_r: f32,
    meter: f32,
    sc_l: OnePole,
    sc_r: OnePole,
    makeup: Smoothed,
    mix: Smoothed,
}

impl Default for Compressor {
    fn default() -> Self {
        Compressor {
            rate: 48_000.0,
            threshold: -18.0,
            slope: 0.66,
            knee: 6.0,
            attack: 0.0,
            release: 0.0,
            rms: 0.0,
            link: 1.0,
            rms_mode: true,
            sidechain: false,
            gr_l: 0.0,
            gr_r: 0.0,
            ms_l: 0.0,
            ms_r: 0.0,
            meter: 0.0,
            sc_l: OnePole::default(),
            sc_r: OnePole::default(),
            makeup: Smoothed::default(),
            mix: Smoothed::default(),
        }
    }
}

impl Compressor {
    /// How many dB over the knee curve the level is, soft around the threshold.
    fn reduction(&self, db: f32) -> f32 {
        let over = db - self.threshold;
        if self.knee > 0.0 && 2.0 * over.abs() <= self.knee {
            let k = over + self.knee * 0.5;
            return self.slope * k * k / (2.0 * self.knee);
        }
        if over > 0.0 { over * self.slope } else { 0.0 }
    }

    fn follow(&self, current: f32, target: f32) -> f32 {
        current + (target - current) * if target > current { self.attack } else { self.release }
    }
}

impl Plugin for Compressor {
    fn prepare(&mut self, rate: f64, _: usize) {
        self.rate = rate;
        self.rms = env_coeff(rate, 10.0);
        self.makeup.prepare(rate, 20.0);
        self.mix.prepare(rate, 20.0);
        self.reset();
    }
    fn reset(&mut self) {
        self.gr_l = 0.0;
        self.gr_r = 0.0;
        self.ms_l = 0.0;
        self.ms_r = 0.0;
        self.sc_l.reset();
        self.sc_r.reset();
    }
    fn update(&mut self, v: &[f32]) {
        self.threshold = v[0];
        self.slope = 1.0 - 1.0 / v[1].max(1.0);
        self.knee = v[2];
        self.attack = env_coeff(self.rate, v[3]);
        self.release = env_coeff(self.rate, v[4]);
        let auto_gain = if v[6] > 0.5 { -self.threshold * self.slope * 0.5 } else { 0.0 };
        self.makeup.set(db_to_gain(v[5] + auto_gain));
        self.rms_mode = v[7] > 0.5;
        self.link = v[8] / 100.0;
        self.sidechain = v[9] > 21.0;
        self.sc_l.set_cutoff(self.rate, v[9]);
        self.sc_r.set_cutoff(self.rate, v[9]);
        self.mix.set(v[10] / 100.0);
    }
    fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        let mut deepest = 0.0f32;
        for (a, b) in l.iter_mut().zip(r.iter_mut()) {
            let dl = if self.sidechain { self.sc_l.highpass(*a) } else { *a };
            let dr = if self.sidechain { self.sc_r.highpass(*b) } else { *b };
            let (mut level_l, mut level_r) = if self.rms_mode {
                self.ms_l += (dl * dl - self.ms_l) * self.rms;
                self.ms_r += (dr * dr - self.ms_r) * self.rms;
                (self.ms_l.sqrt(), self.ms_r.sqrt())
            } else {
                (dl.abs(), dr.abs())
            };
            let linked = level_l.max(level_r);
            level_l = linked * self.link + level_l * (1.0 - self.link);
            level_r = linked * self.link + level_r * (1.0 - self.link);
            self.gr_l = self.follow(self.gr_l, self.reduction(gain_to_db(level_l)));
            self.gr_r = self.follow(self.gr_r, self.reduction(gain_to_db(level_r)));
            let (makeup, mix) = (self.makeup.next(), self.mix.next());
            *a = *a * (1.0 - mix) + *a * db_to_gain(-self.gr_l) * makeup * mix;
            *b = *b * (1.0 - mix) + *b * db_to_gain(-self.gr_r) * makeup * mix;
            deepest = deepest.max(self.gr_l.max(self.gr_r));
        }
        self.meter = -deepest;
    }
    fn read_meters(&self, out: &mut [f32]) {
        if let Some(o) = out.first_mut() {
            *o = self.meter;
        }
    }
}

/// Looks ahead so the gain is already down when a peak arrives: nothing ever passes the ceiling.
pub const LOOKAHEAD_MS: f32 = 1.5;

pub fn limiter_info() -> KindInfo {
    KindInfo {
        id: "mochy.limiter",
        name: "Limiter",
        category: "Dynamics",
        description: "A brickwall that looks ahead, so no sample goes past the ceiling",
        params: vec![
            param("input", "Input", "dB", 0.0, 24.0, 0.0),
            param("ceiling", "Ceiling", "dB", -12.0, 0.0, -1.0),
            log_param("release", "Release", "ms", 1.0, 1000.0, 80.0),
        ],
        meters: vec![meter("gr", "Reduction", "dB", -24.0, 0.0)],
        presets: vec![],
        shows_tail: false,
        stereo_only: false,
        create: || Box::new(Limiter::default()),
    }
}

pub struct Limiter {
    rate: f64,
    look: usize,
    gains: Vec<f32>,
    mins: Vec<f32>,
    sum: f32,
    out: f32,
    ceiling: f32,
    release: f32,
    meter: f32,
    gain_pos: usize,
    min_pos: usize,
    delay_l: DelayLine,
    delay_r: DelayLine,
    input: Smoothed,
}

impl Default for Limiter {
    fn default() -> Self {
        Limiter {
            rate: 48_000.0,
            look: 72,
            gains: Vec::new(),
            mins: Vec::new(),
            sum: 0.0,
            out: 1.0,
            ceiling: 0.89,
            release: 0.0,
            meter: 0.0,
            gain_pos: 0,
            min_pos: 0,
            delay_l: DelayLine::default(),
            delay_r: DelayLine::default(),
            input: Smoothed::default(),
        }
    }
}

impl Plugin for Limiter {
    fn prepare(&mut self, rate: f64, _: usize) {
        self.rate = rate;
        self.look = ((LOOKAHEAD_MS as f64 * 0.001 * rate) as usize).max(1);
        self.gains = vec![1.0; self.look + 1];
        self.mins = vec![1.0; self.look];
        self.delay_l.prepare(self.look + 2);
        self.delay_r.prepare(self.look + 2);
        self.input.prepare(rate, 20.0);
        self.reset();
    }
    fn reset(&mut self) {
        self.gains.fill(1.0);
        self.mins.fill(1.0);
        self.sum = self.look as f32;
        self.gain_pos = 0;
        self.min_pos = 0;
        self.out = 1.0;
        self.delay_l.reset();
        self.delay_r.reset();
    }
    fn update(&mut self, v: &[f32]) {
        self.input.set(db_to_gain(v[0]));
        self.ceiling = db_to_gain(v[1]);
        self.release = env_coeff(self.rate, v[2]);
    }
    fn latency(&self) -> usize {
        self.look
    }
    fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        let mut deepest = 1.0f32;
        let look = self.look as i32;
        for (x, y) in l.iter_mut().zip(r.iter_mut()) {
            let g_in = self.input.next();
            let (a, b) = (*x * g_in, *y * g_in);
            let peak = a.abs().max(b.abs());
            self.gains[self.gain_pos] = if peak > self.ceiling { self.ceiling / peak } else { 1.0 };
            self.gain_pos = (self.gain_pos + 1) % self.gains.len();
            let lowest = self.gains.iter().fold(1.0f32, |m, g| m.min(*g));
            // a running average of the held minimum ramps the gain down over exactly the lookahead
            self.sum += lowest - self.mins[self.min_pos];
            self.mins[self.min_pos] = lowest;
            self.min_pos = (self.min_pos + 1) % self.look;
            let ramp = self.sum / self.look as f32;
            self.out = if ramp < self.out { ramp } else { self.out + (ramp - self.out) * self.release };
            let gain = self.out.min(ramp);
            let (held_l, held_r) = (self.delay_l.read(look), self.delay_r.read(look));
            self.delay_l.write(a);
            self.delay_r.write(b);
            *x = held_l * gain;
            *y = held_r * gain;
            deepest = deepest.min(gain);
        }
        self.meter = gain_to_db(deepest);
    }
    fn read_meters(&self, out: &mut [f32]) {
        if let Some(o) = out.first_mut() {
            *o = self.meter;
        }
    }
}

pub fn gate_info() -> KindInfo {
    KindInfo {
        id: "mochy.gate",
        name: "Gate",
        category: "Dynamics",
        description: "Turns down whatever falls under the threshold",
        params: vec![
            param("threshold", "Threshold", "dB", -80.0, 0.0, -50.0),
            param("range", "Range", "dB", -80.0, 0.0, -40.0),
            log_param("attack", "Attack", "ms", 0.1, 50.0, 1.0),
            param("hold", "Hold", "ms", 0.0, 500.0, 50.0),
            log_param("release", "Release", "ms", 5.0, 2000.0, 150.0),
        ],
        meters: vec![meter("gr", "Reduction", "dB", -80.0, 0.0)],
        presets: vec![],
        shows_tail: false,
        stereo_only: false,
        create: || Box::new(Gate::default()),
    }
}

pub struct Gate {
    rate: f64,
    env: f32,
    gain: f32,
    open_at: f32,
    close_at: f32,
    floor: f32,
    attack: f32,
    release: f32,
    follow: f32,
    fall: f32,
    meter: f32,
    hold: i32,
    hold_left: i32,
    open: bool,
}

impl Default for Gate {
    fn default() -> Self {
        Gate {
            rate: 48_000.0,
            env: 0.0,
            gain: 1.0,
            open_at: 0.003,
            close_at: 0.002,
            floor: 0.01,
            attack: 0.0,
            release: 0.0,
            follow: 0.0,
            fall: 0.0,
            meter: 0.0,
            hold: 0,
            hold_left: 0,
            open: false,
        }
    }
}

impl Plugin for Gate {
    fn prepare(&mut self, rate: f64, _: usize) {
        self.rate = rate;
        self.reset();
    }
    fn reset(&mut self) {
        self.env = 0.0;
        self.gain = 1.0;
        self.hold_left = 0;
        self.open = false;
    }
    fn update(&mut self, v: &[f32]) {
        self.open_at = db_to_gain(v[0]);
        // three dB of hysteresis, so a level hovering at the threshold doesn't chatter
        self.close_at = db_to_gain(v[0] - 3.0);
        self.floor = db_to_gain(v[1]);
        self.attack = env_coeff(self.rate, v[2]);
        self.release = env_coeff(self.rate, v[4]);
        self.hold = (v[3] * 0.001 * self.rate as f32) as i32;
        self.follow = env_coeff(self.rate, 0.5);
        self.fall = env_coeff(self.rate, 30.0);
    }
    fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        let mut lowest = 1.0f32;
        for (a, b) in l.iter_mut().zip(r.iter_mut()) {
            let level = a.abs().max(b.abs());
            self.env += (level - self.env) * if level > self.env { self.follow } else { self.fall };
            if self.env >= self.open_at {
                self.open = true;
                self.hold_left = self.hold;
            } else if self.env < self.close_at {
                if self.hold_left > 0 {
                    self.hold_left -= 1;
                } else {
                    self.open = false;
                }
            }
            let target = if self.open { 1.0 } else { self.floor };
            self.gain += (target - self.gain) * if target > self.gain { self.attack } else { self.release };
            *a *= self.gain;
            *b *= self.gain;
            lowest = lowest.min(self.gain);
        }
        self.meter = gain_to_db(lowest);
    }
    fn read_meters(&self, out: &mut [f32]) {
        if let Some(o) = out.first_mut() {
            *o = self.meter;
        }
    }
}

pub fn transient_info() -> KindInfo {
    KindInfo {
        id: "mochy.transient",
        name: "Transient shaper",
        category: "Dynamics",
        description: "Brings hits forward or tucks them in, and stretches or shortens their tail",
        params: vec![
            param("attack", "Attack", "%", -100.0, 100.0, 0.0),
            param("sustain", "Sustain", "%", -100.0, 100.0, 0.0),
            param("output", "Output", "dB", -18.0, 18.0, 0.0),
        ],
        meters: vec![],
        presets: vec![],
        shows_tail: false,
        stereo_only: false,
        create: || Box::new(Transient::default()),
    }
}

/// A fast and a slow follower: where the fast one leads it's an attack, where it trails it's the sustain.
#[derive(Default)]
pub struct Transient {
    fast: f32,
    slow: f32,
    gain_db: f32,
    attack: f32,
    sustain: f32,
    fast_up: f32,
    fast_down: f32,
    slow_up: f32,
    slow_down: f32,
    smooth: f32,
    output: Smoothed,
}

impl Plugin for Transient {
    fn prepare(&mut self, rate: f64, _: usize) {
        self.fast_up = env_coeff(rate, 0.5);
        self.fast_down = env_coeff(rate, 30.0);
        self.slow_up = env_coeff(rate, 25.0);
        self.slow_down = env_coeff(rate, 250.0);
        self.smooth = env_coeff(rate, 2.0);
        self.output.prepare(rate, 20.0);
        self.reset();
    }
    fn reset(&mut self) {
        self.fast = 0.0;
        self.slow = 0.0;
        self.gain_db = 0.0;
    }
    fn update(&mut self, v: &[f32]) {
        self.attack = v[0] / 100.0;
        self.sustain = v[1] / 100.0;
        self.output.set(db_to_gain(v[2]));
    }
    fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        for (a, b) in l.iter_mut().zip(r.iter_mut()) {
            let level = a.abs().max(b.abs());
            self.fast += (level - self.fast) * if level > self.fast { self.fast_up } else { self.fast_down };
            self.slow += (level - self.slow) * if level > self.slow { self.slow_up } else { self.slow_down };
            let diff = gain_to_db(self.fast + 1e-9) - gain_to_db(self.slow + 1e-9);
            let target = if diff > 0.0 { self.attack * diff.min(12.0) * 1.5 } else { self.sustain * (-diff).min(12.0) * 1.5 };
            self.gain_db += (target - self.gain_db) * self.smooth;
            let g = db_to_gain(self.gain_db) * self.output.next();
            *a *= g;
            *b *= g;
        }
    }
}
