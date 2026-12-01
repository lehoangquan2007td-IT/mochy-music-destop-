//! Small DSP pieces every mixer effect shares (port of Android `fx/dsp.h`):
//! level maths, smoothing, one-pole and RBJ biquad filters, delay lines, an
//! LFO and cheap noise. All allocation happens in `prepare`.

pub const PI: f32 = std::f32::consts::PI;
pub const TWO_PI: f32 = std::f32::consts::TAU;

#[inline]
pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db * 0.05)
}

#[inline]
pub fn gain_to_db(gain: f32) -> f32 {
    if gain > 1e-9 { 20.0 * gain.log10() } else { -180.0 }
}

/// Tiny numbers left in a decaying filter make some cores run many times slower.
#[inline]
pub fn undenormal(v: f32) -> f32 {
    if v.abs() < 1e-20 { 0.0 } else { v }
}

/// Glides a value to its target over a fixed time, so a knob never zips.
#[derive(Debug, Clone, Copy, Default)]
pub struct Smoothed {
    pub value: f32,
    pub target: f32,
    pub coeff: f32,
    primed: bool,
}

impl Smoothed {
    pub fn prepare(&mut self, rate: f64, ms: f32) {
        self.coeff = 1.0 - (-1.0 / (rate as f32 * ms * 0.001)).exp();
    }
    pub fn snap(&mut self, v: f32) {
        self.value = v;
        self.target = v;
        self.primed = true;
    }
    /// The first value lands at once, so a new effect doesn't fade up from silence.
    pub fn set(&mut self, v: f32) {
        if !self.primed {
            self.snap(v);
        }
        self.target = v;
    }
    #[inline]
    pub fn next(&mut self) -> f32 {
        self.value += (self.target - self.value) * self.coeff;
        self.value
    }
}

/// One-pole low pass, used for envelopes, damping and tone.
#[derive(Debug, Clone, Copy, Default)]
pub struct OnePole {
    pub a: f32,
    pub z: f32,
}

impl OnePole {
    pub fn set_cutoff(&mut self, rate: f64, hz: f32) {
        self.a = 1.0 - (-TWO_PI * hz / rate as f32).exp();
    }
    #[inline]
    pub fn lowpass(&mut self, x: f32) -> f32 {
        self.z += self.a * (x - self.z);
        self.z = undenormal(self.z);
        self.z
    }
    #[inline]
    pub fn highpass(&mut self, x: f32) -> f32 {
        x - self.lowpass(x)
    }
    pub fn reset(&mut self) {
        self.z = 0.0;
    }
}

/// Q of a 2nd-order Butterworth section (1/√2).
pub const BUTTERWORTH_Q: f32 = std::f32::consts::FRAC_1_SQRT_2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterShape {
    LowPass,
    HighPass,
    BandPass,
    Notch,
    Peak,
    LowShelf,
    HighShelf,
    AllPass,
}

/// RBJ cookbook biquad in transposed direct form 2, which keeps its precision in float.
#[derive(Debug, Clone, Copy)]
pub struct Biquad {
    pub b0: f32,
    pub b1: f32,
    pub b2: f32,
    pub a1: f32,
    pub a2: f32,
    pub z1: f32,
    pub z2: f32,
}

impl Default for Biquad {
    fn default() -> Self {
        Biquad { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0, z1: 0.0, z2: 0.0 }
    }
}

impl Biquad {
    pub fn set(&mut self, shape: FilterShape, rate: f64, hz: f32, q: f32, gain_db: f32) {
        let freq = hz.clamp(10.0, rate as f32 * 0.49);
        let w = TWO_PI * freq / rate as f32;
        let (cw, sw) = (w.cos(), w.sin());
        let alpha = sw / (2.0 * q.max(0.025));
        let amp = 10f32.powf(gain_db / 40.0);
        let (nb0, nb1, nb2, na0, na1, na2);
        match shape {
            FilterShape::LowPass => {
                nb0 = (1.0 - cw) * 0.5;
                nb1 = 1.0 - cw;
                nb2 = nb0;
                na0 = 1.0 + alpha;
                na1 = -2.0 * cw;
                na2 = 1.0 - alpha;
            }
            FilterShape::HighPass => {
                nb0 = (1.0 + cw) * 0.5;
                nb1 = -(1.0 + cw);
                nb2 = nb0;
                na0 = 1.0 + alpha;
                na1 = -2.0 * cw;
                na2 = 1.0 - alpha;
            }
            FilterShape::BandPass => {
                nb0 = alpha;
                nb1 = 0.0;
                nb2 = -alpha;
                na0 = 1.0 + alpha;
                na1 = -2.0 * cw;
                na2 = 1.0 - alpha;
            }
            FilterShape::Notch => {
                nb0 = 1.0;
                nb1 = -2.0 * cw;
                nb2 = 1.0;
                na0 = 1.0 + alpha;
                na1 = -2.0 * cw;
                na2 = 1.0 - alpha;
            }
            FilterShape::Peak => {
                nb0 = 1.0 + alpha * amp;
                nb1 = -2.0 * cw;
                nb2 = 1.0 - alpha * amp;
                na0 = 1.0 + alpha / amp;
                na1 = -2.0 * cw;
                na2 = 1.0 - alpha / amp;
            }
            FilterShape::LowShelf => {
                let s = 2.0 * amp.sqrt() * alpha;
                nb0 = amp * ((amp + 1.0) - (amp - 1.0) * cw + s);
                nb1 = 2.0 * amp * ((amp - 1.0) - (amp + 1.0) * cw);
                nb2 = amp * ((amp + 1.0) - (amp - 1.0) * cw - s);
                na0 = (amp + 1.0) + (amp - 1.0) * cw + s;
                na1 = -2.0 * ((amp - 1.0) + (amp + 1.0) * cw);
                na2 = (amp + 1.0) + (amp - 1.0) * cw - s;
            }
            FilterShape::HighShelf => {
                let s = 2.0 * amp.sqrt() * alpha;
                nb0 = amp * ((amp + 1.0) + (amp - 1.0) * cw + s);
                nb1 = -2.0 * amp * ((amp - 1.0) + (amp + 1.0) * cw);
                nb2 = amp * ((amp + 1.0) + (amp - 1.0) * cw - s);
                na0 = (amp + 1.0) - (amp - 1.0) * cw + s;
                na1 = 2.0 * ((amp - 1.0) - (amp + 1.0) * cw);
                na2 = (amp + 1.0) - (amp - 1.0) * cw - s;
            }
            FilterShape::AllPass => {
                nb0 = 1.0 - alpha;
                nb1 = -2.0 * cw;
                nb2 = 1.0 + alpha;
                na0 = 1.0 + alpha;
                na1 = -2.0 * cw;
                na2 = 1.0 - alpha;
            }
        }
        self.b0 = nb0 / na0;
        self.b1 = nb1 / na0;
        self.b2 = nb2 / na0;
        self.a1 = na1 / na0;
        self.a2 = na2 / na0;
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = undenormal(self.b1 * x - self.a1 * y + self.z2);
        self.z2 = undenormal(self.b2 * x - self.a2 * y);
        y
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    /// The filter's gain at `hz`, for drawing response curves.
    pub fn magnitude(&self, rate: f64, hz: f32) -> f32 {
        let w = std::f64::consts::TAU * hz as f64 / rate;
        let (cr, ci, c2r, c2i) = (w.cos(), -w.sin(), (2.0 * w).cos(), -(2.0 * w).sin());
        let (b0, b1, b2, a1, a2) = (self.b0 as f64, self.b1 as f64, self.b2 as f64, self.a1 as f64, self.a2 as f64);
        let (nr, ni) = (b0 + b1 * cr + b2 * c2r, b1 * ci + b2 * c2i);
        let (dr, di) = (1.0 + a1 * cr + a2 * c2r, a1 * ci + a2 * c2i);
        ((nr * nr + ni * ni) / (dr * dr + di * di)).sqrt() as f32
    }
}

/// A power-of-two ring read at whole or fractional delays.
#[derive(Debug, Clone, Default)]
pub struct DelayLine {
    buffer: Vec<f32>,
    mask: u32,
    pos: u32,
}

impl DelayLine {
    pub fn prepare(&mut self, max_samples: usize) {
        let mut size = 4usize;
        while size < max_samples + 4 {
            size <<= 1;
        }
        self.buffer = vec![0.0; size];
        self.mask = (size - 1) as u32;
        self.pos = 0;
    }

    pub fn reset(&mut self) {
        self.buffer.fill(0.0);
        self.pos = 0;
    }

    #[inline]
    pub fn write(&mut self, x: f32) {
        self.buffer[self.pos as usize] = x;
        self.pos = (self.pos + 1) & self.mask;
    }

    /// The sample written `delay` writes ago; read before the next write and
    /// that's exactly `delay` samples back.
    #[inline]
    pub fn read(&self, delay: i32) -> f32 {
        self.buffer[(self.pos.wrapping_sub(delay as u32) & self.mask) as usize]
    }

    /// Hermite between samples, so a moving delay doesn't buzz.
    #[inline]
    pub fn read_cubic(&self, delay: f32) -> f32 {
        let whole = delay as i32;
        let frac = delay - whole as f32;
        let xm1 = self.read(if whole - 1 < 1 { 1 } else { whole - 1 });
        let x0 = self.read(if whole < 1 { 1 } else { whole });
        let x1 = self.read(whole + 1);
        let x2 = self.read(whole + 2);
        let c1 = 0.5 * (x1 - xm1);
        let c2 = xm1 - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
        let c3 = 0.5 * (x2 - xm1) + 1.5 * (x0 - x1);
        ((c3 * frac + c2) * frac + c1) * frac + x0
    }

    pub fn capacity(&self) -> i32 {
        self.mask as i32 - 3
    }
}

/// A free-running sine, phase kept in 0..1 so it never loses precision over a long song.
#[derive(Debug, Clone, Copy, Default)]
pub struct Lfo {
    pub phase: f32,
    pub step: f32,
}

impl Lfo {
    pub fn set(&mut self, rate: f64, hz: f32) {
        self.step = hz / rate as f32;
    }
    #[inline]
    pub fn next(&mut self) -> f32 {
        let v = (TWO_PI * self.phase).sin();
        self.phase += self.step;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        v
    }
}

/// Envelope coefficient for a time constant in milliseconds.
#[inline]
pub fn env_coeff(rate: f64, ms: f32) -> f32 {
    1.0 - (-1.0 / (rate as f32 * ms.max(0.01) * 0.001)).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_reads_exactly_back() {
        let mut d = DelayLine::default();
        d.prepare(16);
        for i in 0..10 {
            d.write(i as f32);
        }
        assert_eq!(d.read(1), 9.0);
        assert_eq!(d.read(5), 5.0);
        assert!((d.read_cubic(3.0) - 7.0).abs() < 1e-6);
    }

    #[test]
    fn biquad_peak_gain_matches_knob() {
        let mut b = Biquad::default();
        b.set(FilterShape::Peak, 48_000.0, 1000.0, 1.0, 6.0);
        assert!((gain_to_db(b.magnitude(48_000.0, 1000.0)) - 6.0).abs() < 0.05);
        b.set(FilterShape::LowPass, 48_000.0, 1000.0, BUTTERWORTH_Q, 0.0);
        assert!(b.magnitude(48_000.0, 10_000.0) < 0.05);
    }
}
