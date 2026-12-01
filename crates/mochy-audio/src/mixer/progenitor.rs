//! Progenitor 2 reverb (port of Android `fx/reverb/progenitor.{h,cpp}`).
//!
//! From sndfilter by Sean Connelly (@voidqk), http://syntheti.cc,
//! https://github.com/voidqk/sndfilter, with James34602's changes from
//! JamesDSP; ported to C++ for Mochy (2026), then to Rust for the desktop.
//!
//! MIT License
//!
//! Copyright (c) 2016 Sean Connelly
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.
//!
//! Desktop changes: every buffer is reserved for the largest shape in
//! [`Reverb::reserve`], so `configure` (which the knobs for oversampling,
//! early size and pre-delay need) never allocates on the audio thread.

const PI: f32 = std::f32::consts::PI;

/// The knobs of the original, in its own units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub oversample: i32,
    /// How much of the early reflections feed the tail.
    pub er_to_late: f32,
    pub er_wet_db: f32,
    pub dry_db: f32,
    /// Early reflection room size.
    pub er_factor: f32,
    pub er_width: f32,
    pub width: f32,
    pub wet_db: f32,
    /// How far the tail's delays drift.
    pub wander: f32,
    pub bass_boost: f32,
    /// Drift speed, Hz.
    pub spin: f32,
    pub input_lpf: f32,
    pub bass_lpf: f32,
    pub damp_lpf: f32,
    pub output_lpf: f32,
    pub rt60: f32,
    /// Seconds the tail waits; negative delays the dry instead.
    pub delay: f32,
}

impl Default for Settings {
    fn default() -> Self {
        PRESETS[0].1
    }
}

const fn st(o: i32, v: [f32; 16]) -> Settings {
    Settings {
        oversample: o,
        er_to_late: v[0],
        er_wet_db: v[1],
        dry_db: v[2],
        er_factor: v[3],
        er_width: v[4],
        width: v[5],
        wet_db: v[6],
        wander: v[7],
        bass_boost: v[8],
        spin: v[9],
        input_lpf: v[10],
        bass_lpf: v[11],
        damp_lpf: v[12],
        output_lpf: v[13],
        rt60: v[14],
        delay: v[15],
    }
}

/// The nineteen rooms the original ships with, in its order.
// OSF, ERtoLt, ERWet, Dry, ERFac, ERWdth, Wdth, Wet, Wander, BassB, Spin, InpLP, BasLP, DmpLP, OutLP, RT60, Delay
#[rustfmt::skip]
pub const PRESETS: [(&str, Settings); 19] = [
    ("Default",        st(1, [0.40, -9.0, -7.0, 1.6, 0.7, 1.0, 0.0, 0.25, 0.15, 0.7, 17000.0, 500.0, 7000.0, 10000.0, 3.2, 0.020])),
    ("Small hall 1",   st(1, [0.30, -9.0, -7.0, 1.0, 0.7, 1.0, -8.0, 0.3, 0.25, 0.7, 18000.0, 600.0, 9000.0, 17000.0, 2.1, 0.010])),
    ("Small hall 2",   st(1, [0.30, -9.0, -7.0, 1.0, 0.7, 1.0, -8.0, 0.25, 0.20, 0.5, 18000.0, 600.0, 7000.0, 9000.0, 2.3, 0.010])),
    ("Medium hall 1",  st(1, [0.30, -9.0, -7.0, 1.2, 0.7, 1.0, -8.0, 0.25, 0.20, 0.7, 18000.0, 500.0, 8000.0, 16000.0, 2.8, 0.010])),
    ("Medium hall 2",  st(1, [0.30, -9.0, -7.0, 1.2, 0.7, 1.0, -8.0, 0.2, 0.15, 0.5, 18000.0, 500.0, 6000.0, 8000.0, 2.9, 0.010])),
    ("Large hall 1",   st(1, [0.20, -9.0, -7.0, 1.4, 0.7, 1.0, -8.0, 0.15, 0.20, 1.0, 18000.0, 400.0, 9000.0, 14000.0, 3.8, 0.018])),
    ("Large hall 2",   st(1, [0.20, -9.0, -7.0, 1.5, 0.7, 1.0, -8.0, 0.20, 0.20, 0.5, 18000.0, 400.0, 5000.0, 7000.0, 4.2, 0.018])),
    ("Small room 1",   st(1, [0.70, -8.0, -7.0, 0.7, -0.4, 0.8, -8.0, 0.20, 0.30, 1.6, 18000.0, 1000.0, 18000.0, 18000.0, 0.5, 0.005])),
    ("Small room 2",   st(1, [0.70, -8.0, -7.0, 0.8, 0.6, 0.9, -8.0, 0.30, 0.30, 0.4, 18000.0, 300.0, 10000.0, 18000.0, 0.5, 0.005])),
    ("Medium room 1",  st(1, [0.50, -8.0, -7.0, 1.2, -0.4, 0.8, -8.0, 0.20, 0.10, 1.6, 18000.0, 1000.0, 18000.0, 18000.0, 0.8, 0.008])),
    ("Medium room 2",  st(1, [0.50, -8.0, -7.0, 1.2, 0.6, 0.9, -8.0, 0.30, 0.10, 0.4, 18000.0, 300.0, 10000.0, 18000.0, 1.2, 0.016])),
    ("Large room 1",   st(1, [0.20, -8.0, -7.0, 2.2, -0.4, 0.9, -8.0, 0.20, 0.10, 1.6, 18000.0, 1000.0, 16000.0, 18000.0, 1.8, 0.010])),
    ("Large room 2",   st(1, [0.20, -8.0, -7.0, 2.2, 0.6, 0.9, -8.0, 0.30, 0.10, 0.4, 18000.0, 500.0, 9000.0, 18000.0, 1.9, 0.020])),
    ("Medium early 1", st(1, [0.50, -7.0, -6.0, 1.2, -0.4, 0.8, -70.0, 0.20, 0.10, 1.6, 18000.0, 1000.0, 18000.0, 18000.0, 0.8, 0.008])),
    ("Medium early 2", st(1, [0.50, -7.0, -6.0, 1.2, 0.6, 0.9, -70.0, 0.30, 0.10, 0.4, 18000.0, 300.0, 10000.0, 18000.0, 1.2, 0.016])),
    ("Plate high",     st(2, [0.00, -30.0, -12.0, 1.0, 1.0, 1.0, -8.0, 0.20, 0.10, 1.6, 18000.0, 1000.0, 16000.0, 18000.0, 1.8, 0.000])),
    ("Plate low",      st(2, [0.00, -30.0, -12.0, 1.0, 1.0, 1.0, -8.0, 0.30, 0.20, 0.4, 18000.0, 500.0, 9000.0, 18000.0, 1.9, 0.000])),
    ("Long reverb 1",  st(2, [0.10, -16.0, -14.0, 1.0, 0.1, 1.0, -5.0, 0.35, 0.05, 1.0, 18000.0, 100.0, 10000.0, 18000.0, 12.0, 0.000])),
    ("Long reverb 2",  st(2, [0.10, -16.0, -14.0, 1.0, 0.1, 1.0, -5.0, 0.40, 0.05, 1.0, 18000.0, 100.0, 9000.0, 18000.0, 30.0, 0.000])),
];

fn db2lin(db: f32) -> f32 {
    10f32.powf(0.05 * db)
}

fn is_prime(v: i32) -> bool {
    let v = v.abs();
    if v < 2 {
        return false;
    }
    if v <= 3 {
        return true;
    }
    if v % 2 == 0 || v % 3 == 0 {
        return false;
    }
    let max = (v as f64).sqrt() as i32;
    let mut i = 5;
    while i <= max {
        if v % i == 0 || v % (i + 2) == 0 {
            return false;
        }
        i += 6;
    }
    true
}

fn next_prime(mut v: i32) -> i32 {
    while !is_prime(v) {
        v += 1;
    }
    v
}

/// Resizes within the reserved capacity (no allocation once reserved).
fn remake(buf: &mut Vec<f32>, size: usize) {
    buf.clear();
    buf.resize(size.max(1), 0.0);
}

#[derive(Default, Clone)]
struct Delay {
    buf: Vec<f32>,
    pos: usize,
}

impl Delay {
    fn make(&mut self, size: i32) {
        remake(&mut self.buf, size.max(1) as usize);
        self.pos = 0;
    }
    #[inline]
    fn step(&mut self, v: f32) -> f32 {
        let out = self.buf[self.pos];
        self.buf[self.pos] = v;
        self.pos = (self.pos + 1) % self.buf.len();
        out
    }
    #[inline]
    fn get(&self, offset: i32) -> f32 {
        get_at(&self.buf, self.pos, offset)
    }
    #[inline]
    fn last(&self) -> f32 {
        self.buf[self.pos]
    }
}

#[inline]
fn get_at(buf: &[f32], pos: usize, offset: i32) -> f32 {
    let size = buf.len() as i32;
    if offset > size {
        return buf[pos];
    }
    let offset = offset.max(1);
    let mut p = pos as i32 - offset;
    if p < 0 {
        p += size;
    }
    buf[p as usize]
}

#[derive(Default, Clone, Copy)]
struct Iir1 {
    a2: f32,
    b1: f32,
    b2: f32,
    y1: f32,
}

impl Iir1 {
    fn lpf(&mut self, rate: i32, freq: f32) {
        let freq = freq.clamp(0.0, rate as f32 * 0.5);
        let t = (PI * freq / rate as f32).tan();
        self.b1 = t / (1.0 + t);
        self.b2 = self.b1;
        self.a2 = (1.0 - t) / (1.0 + t);
        self.y1 = 0.0;
    }
    fn hpf(&mut self, rate: i32, freq: f32) {
        let freq = freq.clamp(0.0, rate as f32 * 0.5);
        let t = (PI * freq / rate as f32).tan();
        self.b1 = 1.0 / (1.0 + t);
        self.b2 = -self.b1;
        self.a2 = (1.0 - t) / (1.0 + t);
        self.y1 = 0.0;
    }
    fn retune_lpf(&mut self, rate: i32, freq: f32) {
        let keep = self.y1;
        self.lpf(rate, freq);
        self.y1 = keep;
    }
    #[inline]
    fn step(&mut self, v: f32) -> f32 {
        let out = v * self.b1 + self.y1;
        self.y1 = out * self.a2 + v * self.b2;
        out
    }
}

#[derive(Clone, Copy)]
struct Bq {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    xn1: f32,
    xn2: f32,
    yn1: f32,
    yn2: f32,
}

impl Default for Bq {
    fn default() -> Self {
        Bq { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0, xn1: 0.0, xn2: 0.0, yn1: 0.0, yn2: 0.0 }
    }
}

impl Bq {
    fn clear(&mut self) {
        self.xn1 = 0.0;
        self.xn2 = 0.0;
        self.yn1 = 0.0;
        self.yn2 = 0.0;
    }
    fn lpf(&mut self, rate: i32, freq: f32, bw: f32) {
        let freq = freq.clamp(0.0, rate as f32 * 0.5);
        let omega = 2.0 * PI * freq / rate as f32;
        let (cs, sn) = (omega.cos(), omega.sin());
        let alpha = sn * (std::f32::consts::LN_2 * 0.5 * bw * omega / sn).sinh();
        let a0inv = 1.0 / (1.0 + alpha);
        self.b0 = a0inv * (1.0 - cs) * 0.5;
        self.b1 = 2.0 * self.b0;
        self.b2 = self.b0;
        self.a1 = a0inv * -2.0 * cs;
        self.a2 = a0inv * (1.0 - alpha);
        self.clear();
    }
    fn lpfq(&mut self, rate: i32, freq: f32, bw: f32) {
        let freq = freq.clamp(0.0, rate as f32 * 0.5);
        let omega = 2.0 * PI * freq / rate as f32;
        let cs = omega.cos();
        let alpha = omega.sin() * 2.0 * bw;
        let a0inv = 1.0 / (1.0 + alpha);
        self.b0 = a0inv * (1.0 - cs) * 0.5;
        self.b1 = 2.0 * self.b0;
        self.b2 = self.b0;
        self.a1 = a0inv * -2.0 * cs;
        self.a2 = a0inv * (1.0 - alpha);
        self.clear();
    }
    fn apf(&mut self, rate: i32, freq: f32, bw: f32) {
        let freq = freq.clamp(0.0, rate as f32 * 0.5);
        let omega = 2.0 * PI * freq / rate as f32;
        let sn = omega.sin();
        let alpha = sn * (std::f32::consts::LN_2 * 0.5 * bw * omega / sn).sinh();
        let a0inv = 1.0 / (1.0 + alpha);
        self.b0 = a0inv * (1.0 - alpha);
        self.b1 = a0inv * -2.0 * omega.cos();
        self.b2 = a0inv * (1.0 + alpha);
        self.a1 = self.b1;
        self.a2 = self.b0;
        self.clear();
    }
    fn retune_lpf(&mut self, rate: i32, freq: f32, bw: f32) {
        let (k1, k2, k3, k4) = (self.xn1, self.xn2, self.yn1, self.yn2);
        self.lpf(rate, freq, bw);
        (self.xn1, self.xn2, self.yn1, self.yn2) = (k1, k2, k3, k4);
    }
    #[inline]
    fn step(&mut self, v: f32) -> f32 {
        let out = v * self.b0 + self.xn1 * self.b1 + self.xn2 * self.b2 - self.yn1 * self.a1 - self.yn2 * self.a2;
        self.xn2 = self.xn1;
        self.xn1 = v;
        self.yn2 = self.yn1;
        self.yn1 = out;
        out
    }
}

#[derive(Default)]
struct Early {
    tbl_l: [i32; 18],
    tbl_r: [i32; 18],
    pw_l: Delay,
    pw_r: Delay,
    rl: Delay,
    lr: Delay,
    ap_xl: Bq,
    ap_xr: Bq,
    ap_l: Bq,
    ap_r: Bq,
    lp_l: Iir1,
    lp_r: Iir1,
    hp_l: Iir1,
    hp_r: Iir1,
    wet1: f32,
    wet2: f32,
}

const EARLY_DEL_L: [f32; 18] = [
    0.0043, 0.0215, 0.0225, 0.0268, 0.0270, 0.0298, 0.0458, 0.0485, 0.0572, 0.0587, 0.0595, 0.0612, 0.0707, 0.0708, 0.0726, 0.0741, 0.0753, 0.0797,
];
const EARLY_DEL_R: [f32; 18] = [
    0.0053, 0.0225, 0.0235, 0.0278, 0.0290, 0.0288, 0.0468, 0.0475, 0.0582, 0.0577, 0.0575, 0.0622, 0.0697, 0.0718, 0.0736, 0.0751, 0.0763, 0.0817,
];
const EARLY_GAIN_L: [f32; 18] =
    [0.841, 0.504, 0.491, 0.379, 0.380, 0.346, 0.289, 0.272, 0.192, 0.193, 0.217, 0.181, 0.180, 0.181, 0.176, 0.142, 0.167, 0.134];
const EARLY_GAIN_R: [f32; 18] =
    [0.842, 0.506, 0.489, 0.382, 0.300, 0.346, 0.290, 0.271, 0.193, 0.192, 0.217, 0.195, 0.192, 0.166, 0.186, 0.131, 0.168, 0.133];

impl Early {
    fn make(&mut self, rate: i32, factor: f32, width: f32) {
        self.wet1 = width * 0.5 + 0.5;
        self.wet2 = (1.0 - width) * 0.5;
        let lr_delay = (0.0002 * rate as f32) as i32;
        self.rl.make(lr_delay);
        self.lr.make(lr_delay);
        self.ap_xl.apf(rate, 740.0, 4.0);
        self.ap_xr = self.ap_xl;
        self.ap_l.apf(rate, 150.0, 4.0);
        self.ap_r = self.ap_l;
        let factor = factor * rate as f32;
        for i in 0..18 {
            self.tbl_l[i] = (EARLY_DEL_L[i] * factor) as i32;
            self.tbl_r[i] = (EARLY_DEL_R[i] * factor) as i32;
        }
        self.pw_l.make(self.tbl_l[17] + 10);
        self.pw_r.make(self.tbl_r[17] + 10);
        self.lp_l.lpf(rate, 20000.0);
        self.lp_r = self.lp_l;
        self.hp_l.hpf(rate, 4.0);
        self.hp_r = self.hp_l;
    }

    #[inline]
    fn step(&mut self, in_l: f32, in_r: f32) -> (f32, f32) {
        let (mut wet_l, mut wet_r) = (0.0f32, 0.0f32);
        self.pw_l.step(in_l);
        self.pw_r.step(in_r);
        for i in 0..18 {
            wet_l += EARLY_GAIN_L[i] * self.pw_l.get(self.tbl_l[i]);
            wet_r += EARLY_GAIN_R[i] * self.pw_r.get(self.tbl_r[i]);
        }
        let mut l = self.rl.step(in_r + wet_r);
        l = self.ap_xl.step(l);
        l = self.ap_l.step(self.wet1 * wet_l + self.wet2 * l);
        l = self.lp_l.step(self.hp_l.step(l));
        let mut r = self.lr.step(in_l + wet_l);
        r = self.ap_xr.step(r);
        r = self.ap_r.step(self.wet1 * wet_r + self.wet2 * r);
        r = self.lp_r.step(self.hp_r.step(r));
        (l, r)
    }
}

#[derive(Default, Clone, Copy)]
struct Oversample {
    factor: usize,
    up: Bq,
    down: Bq,
}

impl Oversample {
    fn make(&mut self, f: i32) {
        self.factor = f.clamp(1, 2) as usize;
        self.up.lpfq(2 * self.factor as i32, 1.0, 0.577_350_26);
        self.down = self.up;
    }
    #[inline]
    fn step_up(&mut self, input: f32, out: &mut [f32; 2]) {
        if self.factor == 1 {
            out[0] = input;
            return;
        }
        out[0] = self.up.step(input * self.factor as f32);
        for o in out.iter_mut().take(self.factor).skip(1) {
            *o = self.up.step(0.0);
        }
    }
    #[inline]
    fn step_down(&mut self, input: &[f32; 2]) -> f32 {
        if self.factor == 1 {
            return input[0];
        }
        for v in input.iter().take(self.factor) {
            self.down.step(*v);
        }
        input[0]
    }
}

#[derive(Default, Clone, Copy)]
struct DcCut {
    gain: f32,
    y1: f32,
    y2: f32,
}

impl DcCut {
    fn make(&mut self, rate: i32, freq: f32) {
        let freq = freq.clamp(0.0, rate as f32 * 0.5);
        let ang = 2.0 * PI * freq / rate as f32;
        let sn = ang.sin();
        let sqrt3 = 1.732_050_8_f32;
        self.gain = (sqrt3 - 2.0 * sn) / (sn + sqrt3 * ang.cos());
        self.y1 = 0.0;
        self.y2 = 0.0;
    }
    #[inline]
    fn step(&mut self, v: f32) -> f32 {
        let out = v - self.y1 + self.gain * self.y2;
        self.y1 = v;
        self.y2 = out;
        out
    }
}

struct FractalNoise {
    buf: Vec<f32>,
    pos: usize,
    seed: u32,
    counter: u32,
}

impl Default for FractalNoise {
    fn default() -> Self {
        FractalNoise { buf: Vec::new(), pos: 0, seed: 123, counter: 456 }
    }
}

impl FractalNoise {
    fn make(&mut self) {
        remake(&mut self.buf, 1 << 11);
        self.pos = self.buf.len();
    }
    fn random(&mut self) -> f32 {
        let m: u32 = 0x5bd1_e995;
        let k = self.counter.wrapping_mul(m);
        self.counter = self.counter.wrapping_add(1);
        self.seed = (k ^ (k >> 24) ^ self.seed.wrapping_mul(m)).wrapping_mul(m);
        let bits = (self.seed ^ (self.seed >> 13)) & 0x007F_FFFF;
        f32::from_bits(0x3F80_0000 | bits) - 1.0
    }
    #[inline]
    fn step(&mut self) -> f32 {
        let size = self.buf.len();
        if self.pos >= size {
            // midpoint displacement, so the drift wanders instead of hissing
            self.pos = 0;
            let (mut len, mut tot) = (size, 1usize);
            let mut r = 0.8f32;
            self.buf[0] = 0.0;
            while len > 1 {
                let mut left = 0.0f32;
                for i in (0..tot).rev() {
                    let right = left;
                    left = self.buf[i * len];
                    let mid = (left + right) * 0.5;
                    let rnd = self.random();
                    self.buf[i * len + len / 2] = (mid + r * (2.0 * rnd - 1.0)).clamp(-1.0, 1.0);
                }
                len /= 2;
                tot *= 2;
                r *= std::f32::consts::FRAC_1_SQRT_2;
            }
        }
        let v = self.buf[self.pos];
        self.pos += 1;
        v
    }
}

#[derive(Clone, Copy)]
struct Osc {
    re: f32,
    im: f32,
    sn: f32,
    co: f32,
    count: i32,
}

impl Default for Osc {
    fn default() -> Self {
        Osc { re: 1.0, im: 0.0, sn: 0.0, co: 1.0, count: 0 }
    }
}

impl Osc {
    fn make(&mut self, rate: i32, freq: f32) {
        self.count = 0;
        self.re = 1.0;
        self.im = 0.0;
        self.retune(rate, freq);
    }
    fn retune(&mut self, rate: i32, freq: f32) {
        let theta = 2.0 * PI * freq / rate as f32;
        self.sn = theta.sin();
        self.co = theta.cos();
    }
    #[inline]
    fn step(&mut self) -> f32 {
        let v = self.im;
        let mut nre = self.re * self.co - self.im * self.sn;
        let mut nim = self.re * self.sn + self.im * self.co;
        self.count += 1;
        if self.count > 100_000 {
            // a long run of rotations drifts off the unit circle, so pull it back now and then
            self.count = 0;
            let inv = 1.0 / (nre * nre + nim * nim).sqrt();
            nre *= inv;
            nim *= inv;
        }
        self.re = nre;
        self.im = nim;
        v
    }
}

#[derive(Default)]
struct Allpass {
    buf: Vec<f32>,
    pos: usize,
    feedback: f32,
    decay: f32,
}

impl Allpass {
    fn make(&mut self, size: i32, fb: f32, dc: f32) {
        remake(&mut self.buf, size.max(1) as usize);
        self.pos = 0;
        self.feedback = fb;
        self.decay = dc;
    }
    #[inline]
    fn step(&mut self, v: f32) -> f32 {
        let v = v + self.feedback * self.buf[self.pos];
        let out = self.decay * self.buf[self.pos] - self.feedback * v;
        self.buf[self.pos] = v;
        self.pos = (self.pos + 1) % self.buf.len();
        out
    }
}

#[derive(Default)]
struct Allpass2 {
    buf1: Vec<f32>,
    buf2: Vec<f32>,
    pos1: usize,
    pos2: usize,
    fb1: f32,
    fb2: f32,
    dc1: f32,
    dc2: f32,
}

impl Allpass2 {
    #[allow(clippy::too_many_arguments)]
    fn make(&mut self, size1: i32, size2: i32, f1: f32, f2: f32, d1: f32, d2: f32) {
        remake(&mut self.buf1, size1.max(1) as usize);
        remake(&mut self.buf2, size2.max(1) as usize);
        self.pos1 = 0;
        self.pos2 = 0;
        (self.fb1, self.fb2, self.dc1, self.dc2) = (f1, f2, d1, d2);
    }
    #[inline]
    fn step(&mut self, v: f32) -> f32 {
        let mut v = v + self.fb2 * self.buf2[self.pos2];
        let out = self.dc2 * self.buf2[self.pos2] - v * self.fb2;
        v += self.fb1 * self.buf1[self.pos1];
        self.buf2[self.pos2] = self.dc1 * self.buf1[self.pos1] - v * self.fb1;
        self.buf1[self.pos1] = v;
        self.pos1 = (self.pos1 + 1) % self.buf1.len();
        self.pos2 = (self.pos2 + 1) % self.buf2.len();
        out
    }
    fn get1(&self, o: i32) -> f32 {
        get_at(&self.buf1, self.pos1, o)
    }
    fn get2(&self, o: i32) -> f32 {
        get_at(&self.buf2, self.pos2, o)
    }
}

#[derive(Default)]
struct Allpass3 {
    buf1: Vec<f32>,
    buf2: Vec<f32>,
    buf3: Vec<f32>,
    rpos1: usize,
    wpos1: usize,
    pos2: usize,
    pos3: usize,
    msize1: i32,
    fb1: f32,
    fb2: f32,
    fb3: f32,
    dc1: f32,
    dc2: f32,
    dc3: f32,
}

impl Allpass3 {
    #[allow(clippy::too_many_arguments)]
    fn make(&mut self, size1: i32, msize: i32, size2: i32, size3: i32, f: [f32; 3], d: [f32; 3]) {
        let size1 = size1.max(1);
        let msize = msize.min(size1).max(1);
        let total = size1 + msize;
        self.rpos1 = ((msize * 2) % total) as usize;
        self.wpos1 = 0;
        self.pos2 = 0;
        self.pos3 = 0;
        self.msize1 = msize;
        remake(&mut self.buf1, total as usize);
        remake(&mut self.buf2, size2.max(1) as usize);
        remake(&mut self.buf3, size3.max(1) as usize);
        (self.fb1, self.fb2, self.fb3) = (f[0], f[1], f[2]);
        (self.dc1, self.dc2, self.dc3) = (d[0], d[1], d[2]);
    }
    #[inline]
    fn step(&mut self, v: f32, m: f32) -> f32 {
        let size1 = self.buf1.len() as i32;
        let m = (m + 1.0) * self.msize1 as f32;
        let floor_mod = m.floor();
        let frac = m - floor_mod;
        let mut r1 = self.rpos1 as i32 - floor_mod as i32;
        if r1 < 0 {
            r1 += size1;
        }
        let mut r2 = r1 - 1;
        if r2 < 0 {
            r2 += size1;
        }
        let mut v = v + self.fb3 * self.buf3[self.pos3];
        let out = self.dc3 * self.buf3[self.pos3] - self.fb3 * v;
        v += self.fb2 * self.buf2[self.pos2];
        self.buf3[self.pos3] = self.dc2 * self.buf2[self.pos2] - self.fb2 * v;
        let tmp = self.buf1[r2 as usize] * frac + self.buf1[r1 as usize] * (1.0 - frac);
        v += self.fb1 * tmp;
        self.buf2[self.pos2] = self.dc1 * tmp - self.fb1 * v;
        self.buf1[self.wpos1] = v;
        self.wpos1 = (self.wpos1 + 1) % size1 as usize;
        self.rpos1 = (self.rpos1 + 1) % size1 as usize;
        self.pos2 = (self.pos2 + 1) % self.buf2.len();
        self.pos3 = (self.pos3 + 1) % self.buf3.len();
        out
    }
    fn get1(&self, o: i32) -> f32 {
        get_at(&self.buf1, self.rpos1, o)
    }
    fn get2(&self, o: i32) -> f32 {
        get_at(&self.buf2, self.pos2, o)
    }
    fn get3(&self, o: i32) -> f32 {
        get_at(&self.buf3, self.pos3, o)
    }
}

#[derive(Default)]
struct AllpassM {
    buf: Vec<f32>,
    rpos: usize,
    wpos: usize,
    msize: i32,
    feedback: f32,
    decay: f32,
    z1: f32,
}

impl AllpassM {
    fn make(&mut self, size: i32, ms: i32, fb: f32, dc: f32) {
        let size = size.max(1);
        let ms = ms.min(size).max(1);
        let total = size + ms;
        self.rpos = ((ms * 2) % total) as usize;
        self.wpos = 0;
        self.msize = ms;
        self.feedback = fb;
        self.decay = dc;
        self.z1 = 0.0;
        remake(&mut self.buf, total as usize);
    }
    #[inline]
    fn step(&mut self, v: f32, m: f32, fbmod: f32) -> f32 {
        let size = self.buf.len() as i32;
        let mfb = self.feedback + fbmod;
        let m = (m + 1.0) * self.msize as f32;
        let floor_mod = m.floor();
        let frac = 1.0 - m + floor_mod;
        let mut r1 = self.rpos as i32 - floor_mod as i32;
        if r1 < 0 {
            r1 += size;
        }
        let mut r2 = r1 - 1;
        if r2 < 0 {
            r2 += size;
        }
        self.z1 = self.buf[r2 as usize] + frac * (self.buf[r1 as usize] - self.z1);
        self.rpos = (self.rpos + 1) % size as usize;
        self.buf[self.wpos] = v + self.z1 * mfb;
        let v = self.decay * self.z1 - self.buf[self.wpos] * mfb;
        self.wpos = (self.wpos + 1) % size as usize;
        v
    }
}

#[derive(Default)]
struct Comb {
    buf: Vec<f32>,
    pos: usize,
}

impl Comb {
    fn make(&mut self, size: i32) {
        remake(&mut self.buf, size.max(1) as usize);
        self.pos = 0;
    }
    #[inline]
    fn step(&mut self, v: f32, feedback: f32) -> f32 {
        let v = self.buf[self.pos] * feedback + v;
        self.buf[self.pos] = v;
        self.pos = (self.pos + 1) % self.buf.len();
        v
    }
}

#[derive(Default)]
pub struct Reverb {
    early: Early,
    os_l: Oversample,
    os_r: Oversample,
    dc_l: DcCut,
    dc_r: DcCut,
    noise: FractalNoise,
    lfo1: Osc,
    lfo2: Osc,
    lfo1_lpf: Iir1,
    lfo2_lpf: Iir1,
    diff_l: [AllpassM; 10],
    diff_r: [AllpassM; 10],
    cross_l: [Allpass; 4],
    cross_r: [Allpass; 4],
    clpf_l: Iir1,
    clpf_r: Iir1,
    cdelay_l: Delay,
    cdelay_r: Delay,
    bass_ap_l: Bq,
    bass_ap_r: Bq,
    bass_lp_l: Bq,
    bass_lp_r: Bq,
    damp_lp_l: Iir1,
    damp_lp_r: Iir1,
    damp_ap1_l: AllpassM,
    damp_ap1_r: AllpassM,
    damp_ap2_l: AllpassM,
    damp_ap2_r: AllpassM,
    damp_d_l: Delay,
    damp_d_r: Delay,
    cbass_d1_l: Delay,
    cbass_d1_r: Delay,
    cbass_d2_l: Delay,
    cbass_d2_r: Delay,
    cbass_ap1_l: Allpass2,
    cbass_ap1_r: Allpass2,
    cbass_ap2_l: Allpass3,
    cbass_ap2_r: Allpass3,
    comb_l: Comb,
    comb_r: Comb,
    last_lpf_l: Bq,
    last_lpf_r: Bq,
    last_delay_l: Delay,
    last_delay_r: Delay,
    in_delay_l: Delay,
    in_delay_r: Delay,
    outco: [i32; 32],
    loop_decay: f32,
    wet1: f32,
    wet2: f32,
    wander: f32,
    bass_b: f32,
    er_to_late: f32,
    er_wet: f32,
    dry: f32,
}

const DIFF_LC: [i32; 10] = [617, 535, 434, 347, 218, 162, 144, 122, 109, 74];
const DIFF_RC: [i32; 10] = [603, 547, 416, 364, 236, 162, 140, 131, 111, 79];
const CROSS_LC: [i32; 4] = [430, 341, 264, 174];
const CROSS_RC: [i32; 4] = [447, 324, 247, 191];
const OUTCO: [i32; 32] =
    [1, 40, 192, 276, 321, 110, 468, 1572, 121, 480, 103, 26, 780, 1200, 310, 780, 625, 468, 312, 24, 36, 790, 189, 8, 10, 359, 30, 10, 109, 1310, 800, 10];

impl Reverb {
    /// The knobs only `configure` can change: oversampling, early size and pre-delay.
    pub fn same_shape(a: &Settings, b: &Settings) -> bool {
        a.oversample == b.oversample && a.er_factor == b.er_factor && a.delay == b.delay
    }

    /// Reserves every buffer for the largest shape the knobs allow at `rate`
    /// (call off the audio thread); afterwards `configure` never allocates.
    pub fn reserve(&mut self, rate: i32, max_er_factor: f32, max_delay: f32) {
        let mut s = Settings { oversample: 2, er_factor: max_er_factor, delay: max_delay, ..Settings::default() };
        self.configure(rate, &s);
        s.delay = -max_delay;
        self.configure(rate, &s);
    }

    /// Also how it's emptied: configuring again starts every line silent.
    pub fn configure(&mut self, rate: i32, s: &Settings) {
        self.retune_levels(s);
        self.early.make(rate, s.er_factor, s.er_width);
        self.os_l.make(s.oversample);
        self.os_r = self.os_l;
        let os_rate = rate * self.os_l.factor as i32;
        self.dc_l.make(os_rate, 5.0);
        self.dc_r = self.dc_l;
        self.noise.make();
        self.lfo1.make(os_rate, s.spin);
        self.lfo1_lpf.lpf(os_rate, 20.0);
        self.lfo2.make(os_rate, lfo2_freq(s.spin));
        self.lfo2_lpf.lpf(os_rate, 12.0);
        // the original's lengths were tuned at 34125 Hz; below that its whole-number factor rounded to zero
        let f = (os_rate / 34125).max(1);
        let msize = next_prime((10 * os_rate / 34125).max(1));
        for i in 0..10 {
            self.diff_l[i].make(next_prime(DIFF_LC[i] * f), msize, -0.78, 1.0);
            self.diff_r[i].make(next_prime(DIFF_RC[i] * f), msize, -0.78, 1.0);
        }
        for i in 0..4 {
            self.cross_l[i].make(next_prime(CROSS_LC[i] * f), 0.78, 1.0);
            self.cross_r[i].make(next_prime(CROSS_RC[i] * f), 0.78, 1.0);
        }
        self.clpf_l.lpf(os_rate, s.input_lpf);
        self.clpf_r = self.clpf_l;
        self.cdelay_l.make(next_prime(1572 * f));
        self.cdelay_r.make(next_prime(16 * f));
        self.damp_d_l.make(next_prime(2 * f));
        self.damp_d_r.make(next_prime(f));
        self.cbass_d1_l.make(next_prime(1055 * f));
        self.cbass_d1_r.make(next_prime(1460 * f));
        self.cbass_d2_l.make(next_prime(344 * f));
        self.cbass_d2_r.make(next_prime(500 * f));
        self.bass_ap_l.apf(os_rate, 150.0, 4.0);
        self.bass_ap_r = self.bass_ap_l;
        self.bass_lp_l.lpf(os_rate, s.bass_lpf, 2.0);
        self.bass_lp_r = self.bass_lp_l;
        self.damp_lp_l.lpf(os_rate, s.damp_lpf);
        self.damp_lp_r = self.damp_lp_l;
        let (d0, d1, d2, d3) = decays(s.rt60);
        self.loop_decay = d0;
        let msize = next_prime(32 * f);
        self.damp_ap1_l.make(next_prime(239 * f), msize, 0.375, d2);
        self.damp_ap1_r.make(next_prime(205 * f), msize, 0.375, d2);
        self.damp_ap2_l.make(next_prime(392 * f), msize, 0.312, d3);
        self.damp_ap2_r.make(next_prime(329 * f), msize, 0.312, d3);
        self.cbass_ap1_l.make(next_prime(1944 * f), next_prime(612 * f), 0.250, 0.406, d1, d2);
        self.cbass_ap1_r.make(next_prime(2032 * f), next_prime(368 * f), 0.250, 0.406, d1, d2);
        self.cbass_ap2_l.make(
            next_prime(1212 * f),
            next_prime(121 * f),
            next_prime(816 * f),
            next_prime(1264 * f),
            [0.250, 0.250, 0.406],
            [d1, d1, d2],
        );
        self.cbass_ap2_r.make(
            next_prime(1452 * f),
            next_prime(5 * f),
            next_prime(688 * f),
            next_prime(1340 * f),
            [0.250, 0.250, 0.406],
            [d1, d1, d2],
        );
        for i in 0..32 {
            self.outco[i] = OUTCO[i] * f;
        }
        self.comb_l.make(next_prime(22 * os_rate / 1000));
        self.comb_r.make(next_prime(22 * os_rate / 1000));
        self.last_lpf_l.lpf(os_rate, s.output_lpf, 1.0);
        self.last_lpf_r = self.last_lpf_l;
        let delay_samples = (os_rate as f32 * s.delay) as i32;
        if delay_samples >= 0 {
            self.in_delay_l.make(0);
            self.in_delay_r.make(0);
            self.last_delay_l.make(delay_samples);
            self.last_delay_r.make(delay_samples);
        } else {
            self.in_delay_l.make(-delay_samples);
            self.in_delay_r.make(-delay_samples);
            self.last_delay_l.make(0);
            self.last_delay_r.make(0);
        }
    }

    fn retune_levels(&mut self, s: &Settings) {
        self.er_to_late = s.er_to_late;
        self.er_wet = db2lin(s.er_wet_db);
        self.dry = db2lin(s.dry_db);
        let wet = db2lin(s.wet_db);
        self.wet1 = wet * (s.width * 0.5 + 0.5);
        self.wet2 = wet * ((1.0 - s.width) * 0.5);
        self.wander = s.wander;
        self.bass_b = s.bass_boost;
    }

    /// Changes everything but the room's dimensions in place, so the tail
    /// rings on while a knob moves.
    pub fn retune(&mut self, rate: i32, s: &Settings) {
        self.retune_levels(s);
        self.early.wet1 = s.er_width * 0.5 + 0.5;
        self.early.wet2 = (1.0 - s.er_width) * 0.5;
        let os_rate = rate * self.os_l.factor.max(1) as i32;
        self.lfo1.retune(os_rate, s.spin);
        self.lfo2.retune(os_rate, lfo2_freq(s.spin));
        self.clpf_l.retune_lpf(os_rate, s.input_lpf);
        self.clpf_r.retune_lpf(os_rate, s.input_lpf);
        self.bass_lp_l.retune_lpf(os_rate, s.bass_lpf, 2.0);
        self.bass_lp_r.retune_lpf(os_rate, s.bass_lpf, 2.0);
        self.damp_lp_l.retune_lpf(os_rate, s.damp_lpf);
        self.damp_lp_r.retune_lpf(os_rate, s.damp_lpf);
        self.last_lpf_l.retune_lpf(os_rate, s.output_lpf, 1.0);
        self.last_lpf_r.retune_lpf(os_rate, s.output_lpf, 1.0);
        let (d0, d1, d2, d3) = decays(s.rt60);
        self.loop_decay = d0;
        self.damp_ap1_l.decay = d2;
        self.damp_ap1_r.decay = d2;
        self.damp_ap2_l.decay = d3;
        self.damp_ap2_r.decay = d3;
        for a in [&mut self.cbass_ap1_l, &mut self.cbass_ap1_r] {
            a.dc1 = d1;
            a.dc2 = d2;
        }
        for a in [&mut self.cbass_ap2_l, &mut self.cbass_ap2_r] {
            a.dc1 = d1;
            a.dc2 = d1;
            a.dc3 = d2;
        }
    }

    #[inline]
    pub fn process(&mut self, in_l: f32, in_r: f32) -> (f32, f32) {
        const MOD_NOISE1: f32 = 0.09;
        const MOD_NOISE2: f32 = 0.06;
        const CROSSFEED: f32 = 0.4;
        let mut os_l = [0.0f32; 2];
        let mut os_r = [0.0f32; 2];
        let (er_l, er_r) = self.early.step(in_l, in_r);
        self.os_l.step_up(er_l * self.er_to_late + in_l, &mut os_l);
        self.os_r.step_up(er_r * self.er_to_late + in_r, &mut os_r);
        let o = self.outco;
        for k in 0..self.os_l.factor {
            let mut out_l = self.dc_l.step(os_l[k]);
            let mut out_r = self.dc_r.step(os_r[k]);
            let mut mnoise = self.noise.step();
            let mut lfo = (self.lfo1.step() + MOD_NOISE1 * mnoise) * self.wander;
            lfo = self.lfo1_lpf.step(lfo);
            mnoise *= MOD_NOISE2;
            let mut s = -1.0f32;
            for i in 0..10 {
                out_l = self.diff_l[i].step(out_l, lfo * s, mnoise);
                out_r = self.diff_r[i].step(out_r, lfo, mnoise * s);
                s = -s;
            }
            let (mut cross_l, mut cross_r) = (out_l, out_r);
            for i in 0..4 {
                cross_l = self.cross_l[i].step(cross_l);
                cross_r = self.cross_r[i].step(cross_r);
            }
            out_l = self.clpf_l.step(out_l + CROSSFEED * cross_r);
            out_r = self.clpf_r.step(out_r + CROSSFEED * cross_l);
            cross_l = self.cdelay_l.last();
            cross_r = self.cdelay_r.last();
            out_l += self.loop_decay * (cross_r + self.bass_b * self.bass_lp_l.step(self.bass_ap_l.step(cross_r)));
            out_r += self.loop_decay * (cross_l + self.bass_b * self.bass_lp_r.step(self.bass_ap_r.step(cross_l)));
            let t = self.damp_ap1_l.step(self.damp_lp_l.step(out_l), lfo, mnoise);
            out_l = self.damp_ap2_l.step(self.damp_d_l.step(t), -lfo, -mnoise);
            let t = self.damp_ap1_r.step(self.damp_lp_r.step(out_r), -lfo, -mnoise);
            out_r = self.damp_ap2_r.step(self.damp_d_r.step(t), lfo, mnoise);
            let t = self.cbass_ap1_l.step(self.cbass_d1_l.step(out_l));
            let t = self.cbass_ap2_l.step(self.cbass_d2_l.step(t), lfo);
            self.cdelay_l.step(t);
            let t = self.cbass_ap1_r.step(self.cbass_d1_r.step(out_r));
            let t = self.cbass_ap2_r.step(self.cbass_d2_r.step(t), -lfo);
            self.cdelay_r.step(t);
            let d1 = self.cbass_d1_l.get(o[0]);
            let d2 = self.cbass_d2_l.get(o[1]) - self.cbass_d2_r.get(o[2]) + self.cbass_d2_l.get(o[3])
                - self.cdelay_r.get(o[4])
                - self.cbass_d1_r.get(o[5])
                - self.cbass_d2_r.get(o[6]);
            let d3 = self.cdelay_l.get(o[7]) + self.cbass_ap1_l.get1(o[8]) + self.cbass_ap1_l.get2(o[9]) - self.cbass_ap1_r.get2(o[10])
                + self.cbass_ap2_l.get1(o[11])
                + self.cbass_ap2_l.get2(o[12])
                + self.cbass_ap2_l.get3(o[13])
                - self.cbass_ap2_r.get2(o[14]);
            let d4 = self.cdelay_l.get(o[15]);
            let b1 = self.cbass_d1_r.get(o[16]);
            let b2 = self.cbass_d2_r.get(o[17]) - self.cbass_d2_l.get(o[18]) + self.cbass_d2_r.get(o[19])
                - self.cdelay_l.get(o[20])
                - self.cbass_d1_l.get(o[21])
                - self.cbass_d2_l.get(o[22]);
            let b3 = self.cdelay_r.get(o[23]) + self.cbass_ap1_r.get1(o[24]) + self.cbass_ap1_r.get2(o[25]) - self.cbass_ap1_l.get2(o[26])
                + self.cbass_ap2_r.get1(o[27])
                + self.cbass_ap2_r.get2(o[28])
                + self.cbass_ap2_r.get3(o[29])
                - self.cbass_ap2_l.get2(o[30]);
            let b4 = self.cdelay_r.get(o[31]);
            let d = d1 * 0.469 + d2 * 0.219 + d3 * 0.064 + d4 * 0.045;
            let b = b1 * 0.469 + b2 * 0.219 + b3 * 0.064 + b4 * 0.045;
            lfo = self.lfo2_lpf.step(self.lfo2.step() * self.wander);
            out_l = self.comb_l.step(d, lfo);
            out_r = self.comb_r.step(b, -lfo);
            out_l = self.last_delay_l.step(self.last_lpf_l.step(out_l));
            out_r = self.last_delay_r.step(self.last_lpf_r.step(out_r));
            os_l[k] = out_l * self.wet1 + out_r * self.wet2 + self.in_delay_l.step(os_l[k]) * self.dry;
            os_r[k] = out_r * self.wet1 + out_l * self.wet2 + self.in_delay_r.step(os_r[k]) * self.dry;
        }
        (self.os_l.step_down(&os_l) + er_l * self.er_wet + in_l * self.dry, self.os_r.step_down(&os_r) + er_r * self.er_wet + in_r * self.dry)
    }
}

fn lfo2_freq(spin: f32) -> f32 {
    (100.0 - (10.0 - spin) * (10.0 - spin)).max(0.0).sqrt() * 0.5
}

fn decays(rt60: f32) -> (f32, f32, f32, f32) {
    let rt60 = rt60.max(0.05);
    let d = |x: f32| 10f32.powf(x.log10() / rt60);
    (d(0.237), d(0.938), d(0.844), d(0.906))
}
