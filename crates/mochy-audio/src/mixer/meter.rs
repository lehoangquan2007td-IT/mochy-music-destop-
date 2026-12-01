//! EBU R128 loudness as ITU BS.1770-4 measures it (port of Android
//! `fx/loudness.h`): momentary, short-term, gated integrated, loudness range
//! and true peak. Fixed-size state (a histogram), so a whole album fits and
//! nothing allocates while it runs.

/// "Nothing measured yet", far under anything a song reaches.
pub const NONE: f32 = -200.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub momentary: f32,
    pub short_term: f32,
    pub integrated: f32,
    pub range: f32,
    pub true_peak_db: f32,
}

impl Default for Reading {
    fn default() -> Self {
        Reading { momentary: NONE, short_term: NONE, integrated: NONE, range: NONE, true_peak_db: NONE }
    }
}

const MOMENTARY_SUBS: usize = 4; // 400 ms
const SHORT_SUBS: usize = 30; // 3 s
const HIST_LOW: f32 = -70.0;
const HIST_STEP: f32 = 0.1;
const HIST_BINS: usize = 800;
const TP_TAPS: usize = 12;
const TP_PHASES: usize = 4;
const CHANNELS: usize = 2;

pub struct LoudnessMeter {
    sub_block: usize,
    sb: [f64; 3],
    sa: [f64; 2],
    ha: [f64; 2],
    z: [[f64; 4]; CHANNELS],
    subs: [f64; SHORT_SUBS],
    sub_sum: f64,
    sub_frames: usize,
    sub_filled: usize,
    sub_head: usize,
    gate_count: [u32; HIST_BINS],
    gate_energy: [f64; HIST_BINS],
    range_count: [u32; HIST_BINS],
    tp_coeff: [[f32; TP_TAPS]; TP_PHASES],
    tp_history: [[f32; TP_TAPS]; CHANNELS],
    tp_head: [usize; CHANNELS],
    peak: f32,
    reading: Reading,
}

fn lufs_of(mean_square: f64) -> f32 {
    if !(mean_square > 1e-20) {
        return NONE;
    }
    (-0.691 + 10.0 * mean_square.log10()) as f32
}

fn bin_of(lufs: f32) -> Option<usize> {
    let bin = ((lufs - HIST_LOW) / HIST_STEP).floor();
    if bin < 0.0 { None } else { Some((bin as usize).min(HIST_BINS - 1)) }
}

impl LoudnessMeter {
    pub fn new(rate: u32) -> Box<Self> {
        let mut m = Box::new(LoudnessMeter {
            sub_block: (rate / 10).max(1) as usize,
            sb: [0.0; 3],
            sa: [0.0; 2],
            ha: [0.0; 2],
            z: [[0.0; 4]; CHANNELS],
            subs: [0.0; SHORT_SUBS],
            sub_sum: 0.0,
            sub_frames: 0,
            sub_filled: 0,
            sub_head: 0,
            gate_count: [0; HIST_BINS],
            gate_energy: [0.0; HIST_BINS],
            range_count: [0; HIST_BINS],
            tp_coeff: [[0.0; TP_TAPS]; TP_PHASES],
            tp_history: [[0.0; TP_TAPS]; CHANNELS],
            tp_head: [0; CHANNELS],
            peak: 0.0,
            reading: Reading::default(),
        });
        m.build_k_weighting(rate as f64);
        m.build_true_peak();
        m
    }

    pub fn reset(&mut self) {
        self.z = [[0.0; 4]; CHANNELS];
        self.subs = [0.0; SHORT_SUBS];
        self.gate_count.fill(0);
        self.gate_energy.fill(0.0);
        self.range_count.fill(0);
        self.tp_history = [[0.0; TP_TAPS]; CHANNELS];
        self.tp_head = [0; CHANNELS];
        self.sub_sum = 0.0;
        self.sub_frames = 0;
        self.sub_filled = 0;
        self.sub_head = 0;
        self.peak = 0.0;
        self.reading = Reading::default();
    }

    pub fn reading(&self) -> Reading {
        self.reading
    }

    /// Feeds planar stereo.
    pub fn process(&mut self, left: &[f32], right: &[f32]) {
        for (l, r) in left.iter().zip(right) {
            let mut sum = 0.0;
            for (c, x) in [*l, *r].into_iter().enumerate() {
                self.true_peak(c, x);
                let y = self.k_weight(c, x);
                sum += y * y;
            }
            self.sub_sum += sum;
            self.sub_frames += 1;
            if self.sub_frames >= self.sub_block {
                self.close_sub_block();
            }
        }
        self.reading.true_peak_db = if self.peak > 1e-9 { 20.0 * self.peak.log10() } else { NONE };
    }

    /// The two K-weighting stages, worked out for any rate from BS.1770's analog prototype.
    fn build_k_weighting(&mut self, fs: f64) {
        use std::f64::consts::PI;
        {
            let (f0, gain, q) = (1681.974450955533, 3.999843853973347, 0.7071752369554196);
            let k = (PI * f0 / fs).tan();
            let vh = 10f64.powf(gain / 20.0);
            let vb = vh.powf(0.4996667741545416);
            let a0 = 1.0 + k / q + k * k;
            self.sb = [(vh + vb * k / q + k * k) / a0, 2.0 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0];
            self.sa = [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0];
        }
        {
            let (f0, q) = (38.13547087602444, 0.5003270373238773);
            let k = (PI * f0 / fs).tan();
            let a0 = 1.0 + k / q + k * k;
            self.ha = [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0];
        }
    }

    #[inline]
    fn k_weight(&mut self, c: usize, x: f32) -> f64 {
        let x = x as f64;
        let z = &mut self.z[c];
        let y1 = self.sb[0] * x + z[0];
        z[0] = self.sb[1] * x - self.sa[0] * y1 + z[1];
        z[1] = self.sb[2] * x - self.sa[1] * y1;
        let y2 = y1 + z[2];
        z[2] = -2.0 * y1 - self.ha[0] * y2 + z[3];
        z[3] = y1 - self.ha[1] * y2;
        y2
    }

    /// A windowed sinc for 4× interpolation; peaks between samples are what clip a DAC.
    fn build_true_peak(&mut self) {
        use std::f64::consts::PI;
        let taps = TP_TAPS * TP_PHASES;
        for i in 0..taps {
            let n = i as f64 - (taps - 1) as f64 / 2.0;
            let x = n / TP_PHASES as f64;
            let sinc = if x.abs() < 1e-9 { 1.0 } else { (PI * x).sin() / (PI * x) };
            let window = 0.5 - 0.5 * (2.0 * PI * (i as f64 + 0.5) / taps as f64).cos();
            self.tp_coeff[i % TP_PHASES][i / TP_PHASES] = (sinc * window) as f32;
        }
    }

    #[inline]
    fn true_peak(&mut self, c: usize, x: f32) {
        let h = &mut self.tp_history[c];
        let head = &mut self.tp_head[c];
        h[*head] = x;
        *head = (*head + 1) % TP_TAPS;
        for p in 0..TP_PHASES {
            let mut acc = 0.0f32;
            for t in 0..TP_TAPS {
                acc += self.tp_coeff[p][t] * h[(*head + TP_TAPS - 1 - t) % TP_TAPS];
            }
            let acc = acc.abs();
            if acc > self.peak {
                self.peak = acc;
            }
        }
    }

    fn close_sub_block(&mut self) {
        // a NaN from upstream would sit in the filters for good, and silence decays into slow denormals
        if !self.sub_sum.is_finite() {
            self.sub_sum = 0.0;
        }
        for zc in &mut self.z {
            for v in zc.iter_mut() {
                if !v.is_finite() || v.abs() < 1e-30 {
                    *v = 0.0;
                }
            }
        }
        self.subs[self.sub_head] = self.sub_sum / self.sub_frames as f64;
        self.sub_head = (self.sub_head + 1) % SHORT_SUBS;
        if self.sub_filled < SHORT_SUBS {
            self.sub_filled += 1;
        }
        self.sub_sum = 0.0;
        self.sub_frames = 0;

        if self.sub_filled >= MOMENTARY_SUBS {
            let m = self.mean_of_last(MOMENTARY_SUBS);
            self.reading.momentary = lufs_of(m);
            if let Some(bin) = bin_of(self.reading.momentary) {
                self.gate_count[bin] += 1;
                self.gate_energy[bin] += m;
            }
            self.reading.integrated = self.integrated();
        }
        if self.sub_filled >= SHORT_SUBS {
            let s = self.mean_of_last(SHORT_SUBS);
            self.reading.short_term = lufs_of(s);
            if let Some(bin) = bin_of(self.reading.short_term) {
                self.range_count[bin] += 1;
            }
            self.reading.range = self.range();
        }
    }

    fn mean_of_last(&self, count: usize) -> f64 {
        (1..=count).map(|i| self.subs[(self.sub_head + SHORT_SUBS - i) % SHORT_SUBS]).sum::<f64>() / count as f64
    }

    /// Blocks above −70 LUFS, then only those within 10 LU of their own average.
    fn integrated(&self) -> f32 {
        let energy: f64 = self.gate_energy.iter().sum();
        let count: u64 = self.gate_count.iter().map(|c| *c as u64).sum();
        if count == 0 {
            return NONE;
        }
        let relative = lufs_of(energy / count as f64) - 10.0;
        let from = bin_of(relative).unwrap_or(0);
        let energy: f64 = self.gate_energy[from..].iter().sum();
        let count: u64 = self.gate_count[from..].iter().map(|c| *c as u64).sum();
        if count == 0 { NONE } else { lufs_of(energy / count as f64) }
    }

    /// EBU Tech 3342: short-term values within 20 LU of their average, 10th to 95th percentile.
    fn range(&self) -> f32 {
        let mut energy = 0.0f64;
        let mut count = 0u64;
        for (b, c) in self.range_count.iter().enumerate() {
            if *c == 0 {
                continue;
            }
            let lufs = HIST_LOW + (b as f32 + 0.5) * HIST_STEP;
            energy += *c as f64 * 10f64.powf((lufs as f64 + 0.691) / 10.0);
            count += *c as u64;
        }
        if count == 0 {
            return NONE;
        }
        let from = bin_of(lufs_of(energy / count as f64) - 20.0).unwrap_or(0);
        let total: u64 = self.range_count[from..].iter().map(|c| *c as u64).sum();
        if total == 0 {
            return NONE;
        }
        let (low_rank, high_rank) = ((total as f64 * 0.10) as u64, (total as f64 * 0.95) as u64);
        let mut seen = 0u64;
        let (mut low, mut high) = (None, None);
        for b in from..HIST_BINS {
            seen += self.range_count[b] as u64;
            if low.is_none() && seen > low_rank {
                low = Some(HIST_LOW + b as f32 * HIST_STEP);
            }
            if high.is_none() && seen > high_rank {
                high = Some(HIST_LOW + b as f32 * HIST_STEP);
                break;
            }
        }
        match (low, high) {
            (Some(l), Some(h)) => h - l,
            _ => NONE,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 1 kHz sine at −20 dBFS on both channels reads about −20 LUFS
    /// (BS.1770: a 0 dBFS 1 kHz sine in one channel is −3.01 LUFS; two
    /// channels add 3 dB).
    #[test]
    fn sine_reads_its_level() {
        let rate = 48_000;
        let mut m = LoudnessMeter::new(rate);
        let amp = 10f32.powf(-20.0 / 20.0);
        let n = rate as usize * 4;
        let s: Vec<f32> = (0..n).map(|i| amp * (std::f32::consts::TAU * 1000.0 * i as f32 / rate as f32).sin()).collect();
        for c in s.chunks(512) {
            m.process(c, c);
        }
        let r = m.reading();
        assert!((r.momentary + 20.0).abs() < 0.3, "momentary {}", r.momentary);
        assert!((r.integrated + 20.0).abs() < 0.3, "integrated {}", r.integrated);
        assert!((r.short_term + 20.0).abs() < 0.3, "short {}", r.short_term);
        assert!((r.true_peak_db + 20.0).abs() < 0.3, "tp {}", r.true_peak_db);
        assert!(r.range >= 0.0 && r.range < 1.0, "range {}", r.range);
    }

    #[test]
    fn silence_reads_none() {
        let mut m = LoudnessMeter::new(44_100);
        let z = vec![0.0f32; 44_100];
        m.process(&z, &z);
        assert_eq!(m.reading().integrated, NONE);
    }
}
