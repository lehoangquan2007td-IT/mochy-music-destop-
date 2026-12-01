//! Mochy's own room (port of Android `fx/reverb/space.h`): early
//! reflections, input diffusion, then a 16-line feedback delay network
//! (Hadamard mixed) whose bass, middle and treble each fade over their own
//! time (Jot's rule per band), with drift, ducking and freeze.

use super::dsp::{Biquad, DelayLine, FilterShape, Lfo, OnePole, Smoothed, undenormal};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpaceSettings {
    pub pre_delay_ms: f32,
    pub decay_sec: f32,
    pub bass_mul: f32,
    pub treble_mul: f32,
    pub bass_hz: f32,
    pub treble_hz: f32,
    pub size: f32,
    pub diffusion: f32,
    pub early: f32,
    pub mod_hz: f32,
    pub mod_depth: f32,
    pub low_cut_hz: f32,
    pub high_cut_hz: f32,
    pub width: f32,
    pub duck: f32,
    pub freeze: bool,
    pub mix: f32,
}

impl Default for SpaceSettings {
    fn default() -> Self {
        SpaceSettings {
            pre_delay_ms: 20.0,
            decay_sec: 2.2,
            bass_mul: 1.2,
            treble_mul: 0.55,
            bass_hz: 300.0,
            treble_hz: 4500.0,
            size: 0.55,
            diffusion: 0.75,
            early: 0.35,
            mod_hz: 0.6,
            mod_depth: 0.3,
            low_cut_hz: 120.0,
            high_cut_hz: 11000.0,
            width: 1.0,
            duck: 0.0,
            freeze: false,
            mix: 0.3,
        }
    }
}

const LINES: usize = 16;
const MIN_BASE_MS: f32 = 9.0;
const MAX_BASE_MS: f32 = 63.0;
const MIN_SCALE: f32 = 0.35;
const MAX_SCALE: f32 = 1.6;
/// A frozen room keeps ringing; a hair under one keeps the interpolation from slowly building up.
const FREEZE_GAIN: f32 = 0.99995;
/// Tuned until the measured decay matches the knob within 5% (Android tools/fx/reverb_test.cpp).
const MID_MOD_FIX: f32 = 1.05;
const TREBLE_MOD_FIX: f32 = 1.25;
const EARLY_TAPS: usize = 12;
const LATE_SCALE: f32 = 0.35;
const EARLY_MS_L: [f32; EARLY_TAPS] = [3.1, 7.9, 11.3, 15.7, 19.1, 23.9, 29.3, 33.1, 41.3, 47.9, 55.3, 63.7];
const EARLY_MS_R: [f32; EARLY_TAPS] = [4.3, 6.7, 12.9, 14.1, 21.7, 25.3, 27.1, 36.7, 39.9, 51.1, 53.9, 67.3];
const EARLY_GAIN: [f32; EARLY_TAPS] = [0.84, -0.63, 0.55, -0.47, 0.41, -0.36, 0.31, -0.27, 0.23, -0.2, 0.17, -0.14];
const IN_SIGN: [f32; LINES] = [1., 1., -1., -1., 1., -1., 1., -1., -1., 1., 1., -1., -1., -1., 1., 1.];
const OUT_L: [f32; LINES] = [1., 0., 1., 0., -1., 0., 1., 0., 1., 0., -1., 0., 1., 0., -1., 0.];
const OUT_R: [f32; LINES] = [0., 1., 0., -1., 0., 1., 0., 1., 0., -1., 0., 1., 0., 1., 0., -1.];

#[derive(Default)]
pub struct SpaceReverb {
    rate: f64,
    s: SpaceSettings,
    lines: [DelayLine; LINES],
    side_l: DelayLine,
    side_r: DelayLine,
    early_line: DelayLine,
    diff_l: [DelayLine; 4],
    diff_r: [DelayLine; 4],
    er_diff_l: [DelayLine; 2],
    er_diff_r: [DelayLine; 2],
    diff_len: [i32; 4],
    diff_gain: [f32; 4],
    er_diff_len: [i32; 2],
    early_tap_l: [i32; EARLY_TAPS],
    early_tap_r: [i32; EARLY_TAPS],
    lfo: [Lfo; LINES],
    low_split: [OnePole; LINES],
    high_split: [OnePole; LINES],
    current: [f32; LINES],
    target: [f32; LINES],
    gain_low: [f32; LINES],
    gain_mid: [f32; LINES],
    gain_high: [f32; LINES],
    glide: Smoothed,
    pre_delay: i32,
    mod_samples: f32,
    low_cut_l: Biquad,
    low_cut_r: Biquad,
    high_cut_l: Biquad,
    high_cut_r: Biquad,
    wet_norm: f32,
    dry_gain: f32,
    wet_gain: f32,
    duck_env: f32,
    duck_attack: f32,
    duck_release: f32,
}

fn is_prime(v: i32) -> bool {
    if v < 2 {
        return false;
    }
    if v % 2 == 0 {
        return v == 2;
    }
    let mut d = 3;
    while d * d <= v {
        if v % d == 0 {
            return false;
        }
        d += 2;
    }
    true
}

fn next_prime(v: i32) -> i32 {
    let mut v = v.max(3);
    while !is_prime(v) {
        v += 1;
    }
    v
}

#[inline]
fn allpass(line: &mut DelayLine, x: f32, delay: i32, g: f32) -> f32 {
    let delayed = line.read(delay);
    let v = x + g * delayed;
    line.write(undenormal(v));
    delayed - g * v
}

/// Walsh–Hadamard mixing: every line feeds every other with no loss.
#[inline]
fn hadamard16(x: &mut [f32; LINES]) {
    let mut span = 1;
    while span < LINES {
        let mut i = 0;
        while i < LINES {
            for j in i..i + span {
                let (a, b) = (x[j], x[j + span]);
                x[j] = a + b;
                x[j + span] = a - b;
            }
            i += span << 1;
        }
        span <<= 1;
    }
    for v in x.iter_mut() {
        *v *= 0.25;
    }
}

impl SpaceReverb {
    pub fn prepare(&mut self, rate: f64) {
        self.rate = rate;
        let max_line_ms = MAX_BASE_MS * MAX_SCALE + 4.0;
        for line in &mut self.lines {
            line.prepare((max_line_ms as f64 * 0.001 * rate) as usize + 8);
        }
        self.side_l.prepare((0.26 * rate) as usize + 8);
        self.side_r.prepare((0.26 * rate) as usize + 8);
        self.early_line.prepare((0.12 * rate) as usize + 8);
        for i in 0..4 {
            self.diff_l[i].prepare((0.03 * rate) as usize + 8);
            self.diff_r[i].prepare((0.03 * rate) as usize + 8);
        }
        for i in 0..2 {
            self.er_diff_l[i].prepare((0.01 * rate) as usize + 8);
            self.er_diff_r[i].prepare((0.01 * rate) as usize + 8);
        }
        for i in 0..LINES {
            self.lfo[i].phase = i as f32 / LINES as f32;
            self.current[i] = 0.0;
            self.target[i] = 0.0;
        }
        self.glide.prepare(rate, 120.0);
        self.duck_env = 0.0;
        let s = self.s;
        self.apply(&s, true);
        self.reset();
    }

    pub fn reset(&mut self) {
        for line in &mut self.lines {
            line.reset();
        }
        self.side_l.reset();
        self.side_r.reset();
        self.early_line.reset();
        for i in 0..4 {
            self.diff_l[i].reset();
            self.diff_r[i].reset();
        }
        for i in 0..2 {
            self.er_diff_l[i].reset();
            self.er_diff_r[i].reset();
        }
        for i in 0..LINES {
            self.low_split[i].reset();
            self.high_split[i].reset();
            self.current[i] = self.target[i];
        }
        self.low_cut_l.reset();
        self.low_cut_r.reset();
        self.high_cut_l.reset();
        self.high_cut_r.reset();
        self.duck_env = 0.0;
    }

    /// `snap` jumps the delay lengths instead of gliding, for a fresh start.
    pub fn apply(&mut self, s: &SpaceSettings, snap: bool) {
        self.s = *s;
        if self.rate <= 0.0 {
            return;
        }
        let rate = self.rate;
        let scale = MIN_SCALE + (MAX_SCALE - MIN_SCALE) * s.size.clamp(0.0, 1.0);
        for i in 0..LINES {
            // log-spaced, then nudged to a prime so no two lines ring at the same pitch
            let ms = MIN_BASE_MS * (MAX_BASE_MS / MIN_BASE_MS).powf(i as f32 / (LINES - 1) as f32) * scale;
            self.target[i] = next_prime((ms as f64 * 0.001 * rate) as i32) as f32;
            if snap {
                self.current[i] = self.target[i];
            }
            self.lfo[i].set(rate, s.mod_hz * (0.75 + 0.5 * i as f32 / (LINES - 1) as f32));
            self.low_split[i].set_cutoff(rate, s.bass_hz);
            self.high_split[i].set_cutoff(rate, s.treble_hz);
        }
        let decay = s.decay_sec.max(0.05);
        // the moving read loses a little treble on every pass, so a modulated room is given that back
        let moving = s.mod_depth > 0.0;
        let mid_fix = if moving { MID_MOD_FIX } else { 1.0 };
        let treble_fix = if moving { TREBLE_MOD_FIX } else { 1.0 };
        for i in 0..LINES {
            // jot's rule: each pass through a line loses its share of 60 dB over the band's own decay time
            let seconds = self.target[i] / rate as f32;
            let band = |t: f32| if s.freeze { FREEZE_GAIN } else { 10f32.powf(-3.0 * seconds / t) };
            self.gain_low[i] = band(decay * s.bass_mul);
            self.gain_mid[i] = band(decay * mid_fix);
            self.gain_high[i] = band(decay * s.treble_mul * treble_fix);
        }
        let diff_scale = 0.5 + 0.5 * s.size.clamp(0.0, 1.0);
        const DIFF_MS: [f32; 4] = [4.7, 3.6, 12.7, 9.3];
        for i in 0..4 {
            self.diff_len[i] = ((DIFF_MS[i] * diff_scale) as f64 * 0.001 * rate).max(1.0) as i32;
        }
        self.diff_gain[0] = 0.75 * s.diffusion;
        self.diff_gain[1] = 0.75 * s.diffusion;
        self.diff_gain[2] = 0.625 * s.diffusion;
        self.diff_gain[3] = 0.625 * s.diffusion;
        const ER_DIFF_MS: [f32; 2] = [1.3, 2.9];
        for i in 0..2 {
            self.er_diff_len[i] = (ER_DIFF_MS[i] as f64 * 0.001 * rate).max(1.0) as i32;
        }
        let er_scale = 0.35 + 0.9 * s.size.clamp(0.0, 1.0);
        for t in 0..EARLY_TAPS {
            self.early_tap_l[t] = ((EARLY_MS_L[t] * er_scale) as f64 * 0.001 * rate).max(1.0) as i32;
            self.early_tap_r[t] = ((EARLY_MS_R[t] * er_scale) as f64 * 0.001 * rate).max(1.0) as i32;
        }
        self.pre_delay = (s.pre_delay_ms.clamp(0.0, 250.0) * 0.001 * rate as f32) as i32;
        self.mod_samples = s.mod_depth.clamp(0.0, 1.0) * 0.0015 * rate as f32;
        // only the coefficients change, so the filters keep their memory
        let (z_lc, z_hc) = ((self.low_cut_l.z1, self.low_cut_l.z2, self.low_cut_r.z1, self.low_cut_r.z2), (self.high_cut_l.z1, self.high_cut_l.z2, self.high_cut_r.z1, self.high_cut_r.z2));
        self.low_cut_l.set(FilterShape::HighPass, rate, s.low_cut_hz, crate::mixer::dsp::BUTTERWORTH_Q, 0.0);
        self.low_cut_r = self.low_cut_l;
        self.high_cut_l.set(FilterShape::LowPass, rate, s.high_cut_hz, crate::mixer::dsp::BUTTERWORTH_Q, 0.0);
        self.high_cut_r = self.high_cut_l;
        (self.low_cut_l.z1, self.low_cut_l.z2, self.low_cut_r.z1, self.low_cut_r.z2) = z_lc;
        (self.high_cut_l.z1, self.high_cut_l.z2, self.high_cut_r.z1, self.high_cut_r.z2) = z_hc;
        // a longer tail carries more energy, so it's levelled to sound about as loud as a medium room
        self.wet_norm = (1.5 / decay).sqrt().clamp(0.3, 1.4);
        let mix = s.mix.clamp(0.0, 1.0);
        self.dry_gain = (2.0 * (1.0 - mix)).min(1.0);
        self.wet_gain = (2.0 * mix).min(1.0);
        self.duck_release = 1.0 - (-1.0 / (0.3 * rate as f32)).exp();
        self.duck_attack = 1.0 - (-1.0 / (0.005 * rate as f32)).exp();
    }

    /// Wet only when `wet_only` (for drawing the decay); otherwise the blended signal.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32], wet_only: bool) {
        let s = self.s;
        let input_gain = if s.freeze { 0.0 } else { 0.5 };
        let early_level = s.early.clamp(0.0, 1.0);
        let width = s.width.clamp(0.0, 2.0);
        let modulate = self.mod_samples > 0.05;
        let n = left.len().min(right.len());
        for f in 0..n {
            let (dry_l, dry_r) = (left[f], right[f]);

            // the pre-delay holds each side apart, so the room keeps the song's stereo
            self.side_l.write(dry_l);
            self.side_r.write(dry_r);
            let in_l = if self.pre_delay > 0 { self.side_l.read(self.pre_delay) } else { dry_l };
            let in_r = if self.pre_delay > 0 { self.side_r.read(self.pre_delay) } else { dry_r };

            // early reflections: a sparse pattern off nearby walls, then a little smearing
            self.early_line.write(in_l + in_r);
            let (mut er_l, mut er_r) = (0.0f32, 0.0f32);
            for t in 0..EARLY_TAPS {
                er_l += EARLY_GAIN[t] * self.early_line.read(self.early_tap_l[t]);
                er_r += EARLY_GAIN[t] * self.early_line.read(self.early_tap_r[t]);
            }
            for i in 0..2 {
                er_l = allpass(&mut self.er_diff_l[i], er_l, self.er_diff_len[i], 0.6);
                er_r = allpass(&mut self.er_diff_r[i], er_r, self.er_diff_len[i], 0.6);
            }
            er_l *= 0.35;
            er_r *= 0.35;

            // input diffusion turns each hit into a cloud before it reaches the tail
            let (mut d_l, mut d_r) = (in_l + er_l * 0.5, in_r + er_r * 0.5);
            for i in 0..4 {
                d_l = allpass(&mut self.diff_l[i], d_l, self.diff_len[i], self.diff_gain[i]);
                d_r = allpass(&mut self.diff_r[i], d_r, self.diff_len[i] + 7, self.diff_gain[i]);
            }

            let mut reads = [0.0f32; LINES];
            for i in 0..LINES {
                self.current[i] += (self.target[i] - self.current[i]) * self.glide.coeff;
                let wobble = if modulate { self.lfo[i].next() * self.mod_samples } else { 0.0 };
                reads[i] = self.lines[i].read_cubic((self.current[i] + wobble).max(2.0));
            }

            let (mut late_l, mut late_r) = (0.0f32, 0.0f32);
            for i in 0..LINES {
                late_l += OUT_L[i] * reads[i];
                late_r += OUT_R[i] * reads[i];
            }

            // each line fades its bass, middle and treble at their own rates
            for i in 0..LINES {
                let x = reads[i];
                if s.freeze {
                    reads[i] = x * FREEZE_GAIN;
                    continue;
                }
                let low = self.low_split[i].lowpass(x);
                let rest = x - low;
                let mid = self.high_split[i].lowpass(rest);
                let high = rest - mid;
                reads[i] = low * self.gain_low[i] + mid * self.gain_mid[i] + high * self.gain_high[i];
            }
            hadamard16(&mut reads);
            for i in 0..LINES {
                let input = if i & 1 == 1 { d_r } else { d_l } * IN_SIGN[i] * input_gain;
                self.lines[i].write(undenormal(reads[i] + input));
            }

            let mut wet_l = (late_l * LATE_SCALE + er_l * early_level * 2.0) * self.wet_norm;
            let mut wet_r = (late_r * LATE_SCALE + er_r * early_level * 2.0) * self.wet_norm;
            wet_l = self.high_cut_l.process(self.low_cut_l.process(wet_l));
            wet_r = self.high_cut_r.process(self.low_cut_r.process(wet_r));
            let mid = (wet_l + wet_r) * 0.5;
            let side = (wet_l - wet_r) * 0.5 * width;
            wet_l = mid + side;
            wet_r = mid - side;

            let mut duck_gain = 1.0;
            if s.duck > 0.0 {
                let level = dry_l.abs().max(dry_r.abs());
                let k = if level > self.duck_env { self.duck_attack } else { self.duck_release };
                self.duck_env += (level - self.duck_env) * k;
                duck_gain = 1.0 / (1.0 + s.duck * 6.0 * self.duck_env);
            }

            if wet_only {
                left[f] = wet_l;
                right[f] = wet_r;
            } else {
                left[f] = dry_l * self.dry_gain + wet_l * self.wet_gain * duck_gain;
                right[f] = dry_r * self.dry_gain + wet_r * self.wet_gain * duck_gain;
            }
        }
    }
}
