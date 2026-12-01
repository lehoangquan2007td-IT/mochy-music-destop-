//! The small pieces every part of the 3D room shares (Android `stage/dsp.h`):
//! an FFT, a biquad, a one-pole and a ring of past samples.

pub(crate) const PI: f32 = std::f32::consts::PI;
pub(crate) const SPEED_OF_SOUND: f32 = 343.0;

/// In-place radix-2 FFT for one power-of-two size; twiddles and bit order
/// worked out once. The inverse is left unscaled.
pub(crate) struct Fft {
    n: usize,
    order: Vec<usize>,
    cos: Vec<f32>,
    sin: Vec<f32>,
}

impl Fft {
    pub fn new(n: usize) -> Self {
        let bits = n.trailing_zeros();
        let order = (0..n).map(|i| if bits == 0 { 0 } else { i.reverse_bits() >> (usize::BITS - bits) }).collect();
        let cos = (0..n / 2).map(|k| (2.0 * std::f64::consts::PI * k as f64 / n as f64).cos() as f32).collect();
        let sin = (0..n / 2).map(|k| (2.0 * std::f64::consts::PI * k as f64 / n as f64).sin() as f32).collect();
        Fft { n, order, cos, sin }
    }

    pub fn run(&self, re: &mut [f32], im: &mut [f32], inverse: bool) {
        let n = self.n;
        for i in 0..n {
            let j = self.order[i];
            if j > i {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let half = len / 2;
            let step = n / len;
            let mut start = 0;
            while start < n {
                for k in 0..half {
                    let wr = self.cos[k * step];
                    let wi = if inverse { self.sin[k * step] } else { -self.sin[k * step] };
                    let a = start + k;
                    let b = a + half;
                    let tr = re[b] * wr - im[b] * wi;
                    let ti = re[b] * wi + im[b] * wr;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
                start += len;
            }
            len <<= 1;
        }
    }
}

/// Transposed direct form II Butterworth half, enough for the crossover.
#[derive(Clone, Copy)]
pub(crate) struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Default for Biquad {
    fn default() -> Self {
        Biquad { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0, z1: 0.0, z2: 0.0 }
    }
}

impl Biquad {
    pub fn lowpass(fs: f32, fc: f32) -> Self {
        Self::design(fs, fc, true)
    }

    pub fn highpass(fs: f32, fc: f32) -> Self {
        Self::design(fs, fc, false)
    }

    fn design(fs: f32, fc: f32, low: bool) -> Self {
        let w = 2.0 * PI * fc / fs;
        let c = w.cos();
        let alpha = w.sin() / (2.0 * std::f32::consts::FRAC_1_SQRT_2);
        let a0 = 1.0 + alpha;
        let edge = if low { (1.0 - c) / 2.0 } else { (1.0 + c) / 2.0 };
        Biquad {
            b0: edge / a0,
            b1: (if low { 1.0 - c } else { -(1.0 + c) }) / a0,
            b2: edge / a0,
            a1: -2.0 * c / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    pub fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    pub fn clear(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

/// How far a one-pole lowpass moves toward its input each sample for a cutoff.
#[inline]
pub(crate) fn one_pole(fs: f32, fc: f32) -> f32 {
    1.0 - (-2.0 * PI * fc.min(fs * 0.45) / fs).exp()
}

/// A power-of-two ring of past samples, readable at any fractional delay.
pub(crate) struct Ring {
    data: Vec<f32>,
    mask: usize,
    write: usize,
}

impl Ring {
    pub fn new(min_size: usize) -> Self {
        let n = min_size.max(2).next_power_of_two();
        Ring { data: vec![0.0; n], mask: n - 1, write: 0 }
    }

    pub fn size(&self) -> usize {
        self.mask + 1
    }

    #[inline]
    pub fn push(&mut self, x: f32) {
        self.data[self.write] = x;
        self.write = (self.write + 1) & self.mask;
    }

    /// Delay 0 is the sample pushed last.
    #[inline]
    pub fn read(&self, delay: f32) -> f32 {
        // kept positive so a plain cast floors it
        let pos = (self.write + self.size()) as f32 - 1.0 - delay;
        let i = pos as usize;
        let f = pos - i as f32;
        let a = self.data[i & self.mask];
        let b = self.data[(i + 1) & self.mask];
        a + (b - a) * f
    }

    pub fn clear(&mut self) {
        self.data.fill(0.0);
    }
}

/// Two dot products of `a` and `b` against `x`; eight lanes so it vectorises.
#[inline]
pub(crate) fn dot2(a: &[f32], b: &[f32], x: &[f32]) -> (f32, f32) {
    let n = a.len().min(b.len()).min(x.len());
    let (a, b, x) = (&a[..n], &b[..n], &x[..n]);
    let mut sa = [0.0f32; 8];
    let mut sb = [0.0f32; 8];
    let chunks = n / 8;
    for c in 0..chunks {
        let o = c * 8;
        for k in 0..8 {
            sa[k] += a[o + k] * x[o + k];
            sb[k] += b[o + k] * x[o + k];
        }
    }
    let mut ta: f32 = sa.iter().sum();
    let mut tb: f32 = sb.iter().sum();
    for i in chunks * 8..n {
        ta += a[i] * x[i];
        tb += b[i] * x[i];
    }
    (ta, tb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_round_trips() {
        let n = 64;
        let fft = Fft::new(n);
        let orig: Vec<f32> = (0..n).map(|i| ((i * 7 % 13) as f32 - 6.0) / 6.0).collect();
        let mut re = orig.clone();
        let mut im = vec![0.0; n];
        fft.run(&mut re, &mut im, false);
        fft.run(&mut re, &mut im, true);
        for i in 0..n {
            assert!((re[i] / n as f32 - orig[i]).abs() < 1e-4);
            assert!(im[i].abs() / (n as f32) < 1e-4);
        }
    }

    #[test]
    fn fft_finds_a_tone() {
        let n = 32;
        let fft = Fft::new(n);
        let mut re: Vec<f32> = (0..n).map(|i| (2.0 * PI * 3.0 * i as f32 / n as f32).cos()).collect();
        let mut im = vec![0.0; n];
        fft.run(&mut re, &mut im, false);
        assert!((re[3] - n as f32 / 2.0).abs() < 1e-3);
        assert!(re[5].abs() < 1e-3);
    }

    #[test]
    fn ring_reads_fractional_delays() {
        let mut r = Ring::new(8);
        for i in 0..10 {
            r.push(i as f32);
        }
        assert_eq!(r.read(0.0), 9.0);
        assert_eq!(r.read(3.0), 6.0);
        assert!((r.read(1.5) - 7.5).abs() < 1e-6);
    }

    #[test]
    fn dot2_matches_plain_sums() {
        let a: Vec<f32> = (0..37).map(|i| i as f32 * 0.1).collect();
        let b: Vec<f32> = (0..37).map(|i| 1.0 - i as f32 * 0.05).collect();
        let x: Vec<f32> = (0..37).map(|i| (i as f32).sin()).collect();
        let (da, db) = dot2(&a, &b, &x);
        let ea: f32 = a.iter().zip(&x).map(|(p, q)| p * q).sum();
        let eb: f32 = b.iter().zip(&x).map(|(p, q)| p * q).sum();
        assert!((da - ea).abs() < 1e-4 && (db - eb).abs() < 1e-4);
    }

    #[test]
    fn crossover_halves_split_low_and_high() {
        let fs = 48_000.0;
        let mut lo = Biquad::lowpass(fs, 90.0);
        let mut hi = Biquad::highpass(fs, 90.0);
        let mut peak_lo = 0.0f32;
        let mut peak_hi = 0.0f32;
        for i in 0..48_000 {
            let x = (2.0 * PI * 5_000.0 * i as f32 / fs).sin();
            let (l, h) = (lo.run(x), hi.run(x));
            if i > 4_800 {
                peak_lo = peak_lo.max(l.abs());
                peak_hi = peak_hi.max(h.abs());
            }
        }
        assert!(peak_lo < 0.01 && peak_hi > 0.95, "{peak_lo} {peak_hi}");
    }
}
