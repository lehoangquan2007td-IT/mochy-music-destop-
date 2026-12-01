//! Pulls a stereo song apart into what the room can place (Android
//! `stage/splitter.cpp`): the sub under a 90 Hz crossover, then voice,
//! punch (the rest of the centre), left, right and the ambience pair out of
//! an STFT (sqrt-Hann, quarter hop) with per-bin covariance masks that add
//! back up to the song.

use super::util::{Biquad, Fft, PI};

pub(crate) const BAND_VOCAL: usize = 0;
pub(crate) const BAND_CENTER: usize = 1;
#[allow(dead_code)]
pub(crate) const BAND_LEFT: usize = 2;
pub(crate) const BAND_RIGHT: usize = 3;
pub(crate) const BAND_AMB_L: usize = 4;
pub(crate) const BAND_AMB_R: usize = 5;
pub(crate) const BAND_COUNT: usize = 6;

const CROSSOVER: f32 = 90.0;
// how far from dead centre (on a -1..1 pan) something still counts as the middle of the mix
const CENTER_WIDTH: f32 = 0.3;
const TINY: f32 = 1e-12;

fn frame_size(fs: u32) -> usize {
    if fs <= 50_000 {
        1024
    } else if fs <= 100_000 {
        2048
    } else {
        4096
    }
}

// voice lives roughly between 150 Hz and 8 kHz, with soft edges so nothing rings
fn voice_weight(f: f32) -> f32 {
    let ramp = |x: f32| 0.5 - 0.5 * (PI * x.clamp(0.0, 1.0)).cos();
    ramp((f - 120.0) / 100.0) * (1.0 - ramp((f - 7_000.0) / 3_000.0))
}

pub(crate) struct Splitter {
    n: usize,
    hop: usize,
    pos: usize,
    fft: Fft,
    window: Vec<f32>,
    voice: Vec<f32>,
    in_l: Vec<f32>,
    in_r: Vec<f32>,
    acc: [Vec<f32>; BAND_COUNT],
    ready: [Vec<f32>; BAND_COUNT],
    p_ll: Vec<f32>,
    p_rr: Vec<f32>,
    p_lr_re: Vec<f32>,
    p_lr_im: Vec<f32>,
    g_center: Vec<f32>,
    g_amb_l: Vec<f32>,
    g_amb_r: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    out_re: [Vec<f32>; 3],
    out_im: [Vec<f32>; 3],
    alpha: f32,
    beta: f32,
    high_l: [Biquad; 2],
    high_r: [Biquad; 2],
    low: [Biquad; 2],
    sub_delay: Vec<f32>,
    sub_pos: usize,
}

impl Splitter {
    pub fn new(sample_rate: u32) -> Self {
        let n = frame_size(sample_rate);
        let hop = n / 4;
        let half = n / 2 + 1;
        let fs = sample_rate as f32;
        let hop_seconds = hop as f32 / fs;
        let bins = || vec![0.0f32; half];
        Splitter {
            n,
            hop,
            pos: 0,
            fft: Fft::new(n),
            // sqrt hann on both sides, so analysis times synthesis is a hann that sums flat at a quarter hop
            window: (0..n).map(|i| (0.5 - 0.5 * (2.0 * PI * i as f32 / n as f32).cos()).sqrt()).collect(),
            voice: (0..half).map(|k| voice_weight(k as f32 * fs / n as f32)).collect(),
            in_l: vec![0.0; n],
            in_r: vec![0.0; n],
            acc: std::array::from_fn(|_| vec![0.0; n]),
            ready: std::array::from_fn(|_| vec![0.0; hop]),
            p_ll: bins(),
            p_rr: bins(),
            p_lr_re: bins(),
            p_lr_im: bins(),
            g_center: bins(),
            g_amb_l: bins(),
            g_amb_r: bins(),
            re: vec![0.0; n],
            im: vec![0.0; n],
            out_re: std::array::from_fn(|_| vec![0.0; n]),
            out_im: std::array::from_fn(|_| vec![0.0; n]),
            alpha: (-hop_seconds / 0.04).exp(),
            beta: (-hop_seconds / 0.02).exp(),
            high_l: [Biquad::highpass(fs, CROSSOVER); 2],
            high_r: [Biquad::highpass(fs, CROSSOVER); 2],
            low: [Biquad::lowpass(fs, CROSSOVER); 2],
            sub_delay: vec![0.0; n],
            sub_pos: 0,
        }
    }

    /// How many samples late every band comes out.
    #[allow(dead_code)]
    pub fn latency(&self) -> usize {
        self.n
    }

    /// One stereo frame in; the bands and sub of the frame `latency()` samples ago out.
    #[inline]
    pub fn push(&mut self, l: f32, r: f32, bands: &mut [f32; BAND_COUNT]) -> f32 {
        let hl = self.high_l[0].run(l);
        let hl = self.high_l[1].run(hl);
        let hr = self.high_r[0].run(r);
        let hr = self.high_r[1].run(hr);
        let lo = self.low[0].run((l + r) * 0.5);
        let lo = self.low[1].run(lo);
        let at = self.n - self.hop + self.pos;
        self.in_l[at] = hl;
        self.in_r[at] = hr;
        for (b, out) in bands.iter_mut().enumerate() {
            *out = self.ready[b][self.pos];
        }
        // the sub waits exactly as long as the fft path, so the two line up again
        let sub = self.sub_delay[self.sub_pos];
        self.sub_delay[self.sub_pos] = lo;
        self.sub_pos = if self.sub_pos + 1 == self.n { 0 } else { self.sub_pos + 1 };
        self.pos += 1;
        if self.pos == self.hop {
            self.frame();
            self.pos = 0;
        }
        sub
    }

    fn frame(&mut self) {
        let n = self.n;
        let half = n / 2;
        // both channels in one complex fft: left in the real part, right in the imaginary
        for i in 0..n {
            self.re[i] = self.in_l[i] * self.window[i];
            self.im[i] = self.in_r[i] * self.window[i];
        }
        self.fft.run(&mut self.re, &mut self.im, false);

        let (a, b) = (self.alpha, self.beta);
        for k in 0..=half {
            let j = (n - k) & (n - 1);
            let (re, im) = (&self.re, &self.im);
            let lr = (re[k] + re[j]) * 0.5;
            let li = (im[k] - im[j]) * 0.5;
            let rr = (im[k] + im[j]) * 0.5;
            let ri = (re[j] - re[k]) * 0.5;

            self.p_ll[k] = a * self.p_ll[k] + (1.0 - a) * (lr * lr + li * li);
            self.p_rr[k] = a * self.p_rr[k] + (1.0 - a) * (rr * rr + ri * ri);
            self.p_lr_re[k] = a * self.p_lr_re[k] + (1.0 - a) * (lr * rr + li * ri);
            self.p_lr_im[k] = a * self.p_lr_im[k] + (1.0 - a) * (li * rr - lr * ri);

            // the smaller eigenvalue of the channels' covariance is what the two sides don't share: the ambience
            let (pll, prr) = (self.p_ll[k], self.p_rr[k]);
            let sum = pll + prr;
            let diff = pll - prr;
            let cross = self.p_lr_re[k] * self.p_lr_re[k] + self.p_lr_im[k] * self.p_lr_im[k];
            let ambient = ((sum - (diff * diff + 4.0 * cross).sqrt()) * 0.5).max(0.0);
            let amb_l = (ambient / (pll + TINY)).min(1.0);
            let amb_r = (ambient / (prr + TINY)).min(1.0);
            // where the shared part sits: 0 hard left, pi/4 the middle, pi/2 hard right
            let theta = 0.5 * (2.0 * self.p_lr_re[k]).atan2(diff);
            let pan = ((theta - PI / 4.0) / (PI / 4.0)).abs();
            let center = if pan < CENTER_WIDTH { 0.5 + 0.5 * (PI * pan / CENTER_WIDTH).cos() } else { 0.0 };

            self.g_center[k] = b * self.g_center[k] + (1.0 - b) * center;
            self.g_amb_l[k] = b * self.g_amb_l[k] + (1.0 - b) * amb_l;
            self.g_amb_r[k] = b * self.g_amb_r[k] + (1.0 - b) * amb_r;
            let (gc, gal, gar, v) = (self.g_center[k], self.g_amb_l[k], self.g_amb_r[k], self.voice[k]);

            // the masks add back up to the song: primary plus ambience is each channel, centre plus sides is the primary
            let (pl_r, pl_i) = ((1.0 - gal) * lr, (1.0 - gal) * li);
            let (pr_r, pr_i) = ((1.0 - gar) * rr, (1.0 - gar) * ri);
            let c_r = gc * (pl_r + pr_r) * 0.5;
            let c_i = gc * (pl_i + pr_i) * 0.5;
            let spectra: [[f32; 2]; BAND_COUNT] = [
                [c_r * v, c_i * v],
                [c_r * (1.0 - v), c_i * (1.0 - v)],
                [pl_r - c_r, pl_i - c_i],
                [pr_r - c_r, pr_i - c_i],
                [gal * lr, gal * li],
                [gar * rr, gar * ri],
            ];
            // two real bands per inverse fft: first in the real part, second in the imaginary
            for p in 0..3 {
                let [ar, ai] = spectra[p * 2];
                let [br, bi] = spectra[p * 2 + 1];
                if k == 0 || k == half {
                    self.out_re[p][k] = ar;
                    self.out_im[p][k] = br;
                } else {
                    self.out_re[p][k] = ar - bi;
                    self.out_im[p][k] = ai + br;
                    self.out_re[p][n - k] = ar + bi;
                    self.out_im[p][n - k] = br - ai;
                }
            }
        }

        // 1/n for the inverse fft, and a half because the hann windows overlap to two
        let gain = 0.5 / n as f32;
        for p in 0..3 {
            self.fft.run(&mut self.out_re[p], &mut self.out_im[p], true);
            let (first, second) = {
                let (lo, hi) = self.acc.split_at_mut(p * 2 + 1);
                (&mut lo[p * 2], &mut hi[0])
            };
            for i in 0..n {
                let w = self.window[i] * gain;
                first[i] += self.out_re[p][i] * w;
                second[i] += self.out_im[p][i] * w;
            }
        }
        let hop = self.hop;
        for b in 0..BAND_COUNT {
            self.ready[b].copy_from_slice(&self.acc[b][..hop]);
            self.acc[b].copy_within(hop.., 0);
            self.acc[b][n - hop..].fill(0.0);
        }
        self.in_l.copy_within(hop.., 0);
        self.in_r.copy_within(hop.., 0);
    }

    pub fn clear(&mut self) {
        self.pos = 0;
        self.sub_pos = 0;
        self.in_l.fill(0.0);
        self.in_r.fill(0.0);
        for b in 0..BAND_COUNT {
            self.acc[b].fill(0.0);
            self.ready[b].fill(0.0);
        }
        for v in [&mut self.p_ll, &mut self.p_rr, &mut self.p_lr_re, &mut self.p_lr_im, &mut self.g_center, &mut self.g_amb_l, &mut self.g_amb_r] {
            v.fill(0.0);
        }
        self.sub_delay.fill(0.0);
        for f in self.high_l.iter_mut().chain(self.high_r.iter_mut()).chain(self.low.iter_mut()) {
            f.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(sp: &mut Splitter, frames: usize, f: impl Fn(usize) -> (f32, f32)) -> (Vec<[f32; BAND_COUNT]>, Vec<f32>) {
        let mut bands = Vec::with_capacity(frames);
        let mut subs = Vec::with_capacity(frames);
        let mut b = [0.0; BAND_COUNT];
        for i in 0..frames {
            let (l, r) = f(i);
            subs.push(sp.push(l, r, &mut b));
            bands.push(b);
        }
        (bands, subs)
    }

    fn rms(v: impl Iterator<Item = f32>) -> f32 {
        let (s, n) = v.fold((0.0, 0usize), |(s, n), x| (s + x * x, n + 1));
        (s / n.max(1) as f32).sqrt()
    }

    #[test]
    fn bands_sum_back_to_the_song() {
        let fs = 48_000;
        let mut sp = Splitter::new(fs);
        let lat = sp.latency();
        let sig = |i: usize| {
            let t = i as f32 / fs as f32;
            let l = 0.4 * (2.0 * PI * 440.0 * t).sin() + 0.2 * (2.0 * PI * 1_250.0 * t).sin();
            let r = 0.4 * (2.0 * PI * 440.0 * t).sin() + 0.3 * (2.0 * PI * 3_100.0 * t).cos();
            (l, r)
        };
        let (bands, subs) = run(&mut sp, 24_000, sig);
        // the reference goes through the same crossover (its two halves sum to an all-pass, not to the input)
        let fsf = fs as f32;
        let mut hp = [Biquad::highpass(fsf, CROSSOVER); 2];
        let mut lp = [Biquad::lowpass(fsf, CROSSOVER); 2];
        let reference: Vec<f32> = (0..24_000)
            .map(|i| {
                let (l, r) = sig(i);
                let h0 = hp[0].run(l);
                let h = hp[1].run(h0);
                let m0 = lp[0].run((l + r) * 0.5);
                let m = lp[1].run(m0);
                h + m
            })
            .collect();
        // the masks add up: left = vocal + center + left + ambL, plus the sub
        let mut err = 0.0;
        let mut total = 0.0;
        for i in 8_000..24_000 {
            let b = &bands[i];
            let l = reference[i - lat];
            let rebuilt = b[BAND_VOCAL] + b[BAND_CENTER] + b[BAND_LEFT] + b[BAND_AMB_L] + subs[i];
            err += (rebuilt - l).powi(2);
            total += l * l;
        }
        assert!(err / total < 0.01, "{}", err / total);
    }

    #[test]
    fn centred_mono_goes_to_the_middle_and_wide_noise_to_ambience() {
        let fs = 48_000;
        let mut sp = Splitter::new(fs);
        let (bands, _) = run(&mut sp, 24_000, |i| {
            let x = 0.5 * (2.0 * PI * 1_000.0 * i as f32 / fs as f32).sin();
            (x, x)
        });
        let mid = rms(bands[12_000..].iter().map(|b| b[BAND_VOCAL] + b[BAND_CENTER]));
        let side = rms(bands[12_000..].iter().map(|b| b[BAND_LEFT] + b[BAND_AMB_L]));
        assert!(mid > 0.3 && side < 0.05, "{mid} {side}");

        let mut sp = Splitter::new(fs);
        let mut seed = 1u32;
        let mut noise = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        let pairs: Vec<(f32, f32)> = (0..24_000).map(|_| (noise(), noise())).collect();
        let (bands, _) = run(&mut sp, 24_000, |i| pairs[i]);
        let amb = rms(bands[12_000..].iter().map(|b| b[BAND_AMB_L]));
        let mid = rms(bands[12_000..].iter().map(|b| b[BAND_VOCAL] + b[BAND_CENTER]));
        assert!(amb > mid * 2.0, "{amb} {mid}");
    }

    #[test]
    fn bass_goes_to_the_sub() {
        let fs = 48_000;
        let mut sp = Splitter::new(fs);
        let (bands, subs) = run(&mut sp, 24_000, |i| {
            let x = 0.5 * (2.0 * PI * 40.0 * i as f32 / fs as f32).sin();
            (x, x)
        });
        let sub = rms(subs[12_000..].iter().copied());
        let rest = rms(bands[12_000..].iter().map(|b| b.iter().sum::<f32>()));
        assert!(sub > 0.25 && rest < sub * 0.3, "{sub} {rest}");
    }
}
