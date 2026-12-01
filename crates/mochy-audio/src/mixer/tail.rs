//! An effect's real impulse response, measured for the decay picture (port
//! of Android `fx/tail.cpp`): the level over time in three bands, and how
//! long each takes to fade (Schroeder backward integration).

use super::dsp::{Biquad, FilterShape};
use super::plugin;

/// A measured tail: per time slice (whole, bass, middle, treble) in dB under
/// the loudest slice, then the four decay times in seconds (`None` when it
/// never fades enough to tell).
#[derive(Debug, Clone, PartialEq)]
pub struct Tail {
    pub levels: Vec<[f32; 4]>,
    pub decays: [Option<f32>; 4],
    pub seconds: f32,
}

/// RT60 from Schroeder's backward energy sum: the time from −5 to −25 dB, times three.
fn decay_time(ir: &[f32], rate: f64) -> Option<f32> {
    let mut energy = vec![0.0f64; ir.len()];
    let mut sum = 0.0f64;
    for i in (0..ir.len()).rev() {
        sum += ir[i] as f64 * ir[i] as f64;
        energy[i] = sum;
    }
    if sum <= 1e-20 {
        return None;
    }
    let (mut t5, mut t15, mut t25) = (None, None, None);
    for (i, e) in energy.iter().enumerate() {
        let db = 10.0 * (e / sum + 1e-30).log10();
        let t = i as f64 / rate;
        if t5.is_none() && db <= -5.0 {
            t5 = Some(t);
        }
        if t15.is_none() && db <= -15.0 {
            t15 = Some(t);
        }
        if t25.is_none() && db <= -25.0 {
            t25 = Some(t);
            break;
        }
    }
    match (t5, t15, t25) {
        (Some(a), _, Some(c)) if c > a => Some(((c - a) * 3.0) as f32),
        // a tail longer than what was rendered: guess from the first 10 dB
        (Some(a), Some(b), _) if b > a => Some(((b - a) * 6.0) as f32),
        _ => None,
    }
}

/// Renders `kind`'s impulse response with `values` (mix fully wet, dry
/// down, so the picture shows the effect alone). Takes a few ms to a few
/// hundred ms: call off the UI thread.
pub fn render_tail(kind: &str, values: &[f32], rate: u32, seconds: f32, points: usize) -> Option<Tail> {
    let info = plugin::find(kind)?;
    let total = ((seconds * rate as f32) as usize).max(super::CHUNK);
    let points = points.max(8);
    let mut knobs = info.fit(values);
    for (i, p) in info.params.iter().enumerate() {
        if p.id == "mix" {
            knobs[i] = p.max;
        }
        if p.id == "dry" {
            knobs[i] = p.min;
        }
    }
    let mut plugin = info.make(rate as f64, &knobs);
    plugin.reset();
    plugin.update(&knobs);
    let mut left = vec![0.0f32; total];
    let mut right = vec![0.0f32; total];
    left[0] = 1.0;
    right[0] = 1.0;
    for (l, r) in left.chunks_mut(super::CHUNK).zip(right.chunks_mut(super::CHUNK)) {
        plugin.process(l, r);
    }

    let mut bands: [Vec<f32>; 4] = Default::default();
    for b in &mut bands {
        b.resize(total, 0.0);
    }
    let (mut low, mut mid_high, mut mid_low, mut high) = (Biquad::default(), Biquad::default(), Biquad::default(), Biquad::default());
    let rate_f = rate as f64;
    low.set(FilterShape::LowPass, rate_f, 250.0, crate::mixer::dsp::BUTTERWORTH_Q, 0.0);
    mid_high.set(FilterShape::HighPass, rate_f, 250.0, crate::mixer::dsp::BUTTERWORTH_Q, 0.0);
    mid_low.set(FilterShape::LowPass, rate_f, 4000.0, crate::mixer::dsp::BUTTERWORTH_Q, 0.0);
    high.set(FilterShape::HighPass, rate_f, 4000.0, crate::mixer::dsp::BUTTERWORTH_Q, 0.0);
    for i in 0..total {
        let mut x = (left[i] + right[i]) * 0.5;
        if !x.is_finite() {
            x = 0.0;
        }
        bands[0][i] = x;
        bands[1][i] = low.process(x);
        bands[2][i] = mid_low.process(mid_high.process(x));
        bands[3][i] = high.process(x);
    }

    // the level in each slice of time, in dB under the loudest slice of the whole response
    let window = (total / points).max(1);
    let mut energy = vec![[0.0f64; 4]; points];
    let mut loudest = 1e-30f64;
    for (b, band) in bands.iter().enumerate() {
        for (p, e) in energy.iter_mut().enumerate() {
            let from = (p * window).min(total);
            let to = (from + window).min(total);
            let sum: f64 = band[from..to].iter().map(|x| *x as f64 * *x as f64).sum();
            e[b] = sum / (to - from).max(1) as f64;
            if b == 0 {
                loudest = loudest.max(e[b]);
            }
        }
    }
    let levels = energy.iter().map(|e| e.map(|v| ((10.0 * (v / loudest + 1e-30).log10()) as f32).max(-120.0))).collect();
    let decays = [0, 1, 2, 3].map(|b| decay_time(&bands[b], rate_f));
    Some(Tail { levels, decays, seconds })
}

/// Long enough to watch a tail fade, short enough to render in a blink
/// (Android `spanFor`).
pub fn span_for(kind: &str, values: &[f32]) -> f32 {
    let Some(info) = plugin::find(kind) else { return 2.5 };
    let Some(i) = info.params.iter().position(|p| matches!(p.id, "decay" | "rt60" | "time")) else { return 2.5 };
    let v = info.fit(values)[i];
    let ms = info.params[i].unit == "ms";
    let decay = if ms { v / 1000.0 } else { v };
    let repeats = if ms { 8.0 } else { 1.4 };
    (decay * repeats + 0.4).clamp(0.6, 24.0)
}
