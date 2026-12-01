//! The measured ear responses the room places sounds with (Android
//! `stage/hrtf.cpp`): the MIT Media Lab KEMAR compact set by Bill Gardner
//! and Keith Martin, evened out and packed by Android `tools/stage/make_hrtf.py`
//! into `assets/stage_hrtf.bin` ("MHRT" v1: 44.1 kHz, 160 taps, int16 per
//! direction, right-side azimuths only — the dummy head is symmetric).
//!
//! Built per sample rate once (windowed-sinc resample) and shared; the
//! build allocates, so it runs off the audio thread.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use super::util::PI;

static ASSET: &[u8] = include_bytes!("../../../assets/stage_hrtf.bin");

const SINC_HALF: i32 = 16;
const MAX_TAPS: usize = 1024;

/// One rate's set: a unit vector per direction in head terms (x right, y up,
/// z ahead) and taps per direction stored back to front, so a convolution
/// reads the taps and the history forward together.
pub(crate) struct HrtfSet {
    pub taps: usize,
    pub dirs: Vec<[f32; 3]>,
    left: Vec<f32>,
    right: Vec<f32>,
}

impl HrtfSet {
    pub fn nearest(&self, x: f32, y: f32, z: f32) -> usize {
        let mut best = 0;
        let mut best_dot = -2.0;
        for (i, d) in self.dirs.iter().enumerate() {
            let dot = d[0] * x + d[1] * y + d[2] * z;
            if dot > best_dot {
                best_dot = dot;
                best = i;
            }
        }
        best
    }

    #[inline]
    pub fn left_of(&self, dir: usize) -> &[f32] {
        &self.left[dir * self.taps..(dir + 1) * self.taps]
    }

    #[inline]
    pub fn right_of(&self, dir: usize) -> &[f32] {
        &self.right[dir * self.taps..(dir + 1) * self.taps]
    }
}

/// The asset as measured, both sides, taps front to back.
struct Measured {
    rate: u32,
    taps: usize,
    dirs: Vec<[f32; 3]>,
    left: Vec<f32>,
    right: Vec<f32>,
}

fn rd_i16(d: &[u8], at: usize) -> i16 {
    i16::from_le_bytes([d[at], d[at + 1]])
}

fn rd_i32(d: &[u8], at: usize) -> i32 {
    i32::from_le_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]])
}

fn parse(data: &[u8]) -> Option<Measured> {
    if data.len() < 24 || &data[..4] != b"MHRT" {
        return None;
    }
    let version = rd_i32(data, 4);
    let rate = rd_i32(data, 8);
    let taps = rd_i32(data, 12);
    let count = rd_i32(data, 16);
    let scale = f32::from_le_bytes([data[20], data[21], data[22], data[23]]);
    if version != 1 || rate <= 0 || taps <= 0 || count <= 0 {
        return None;
    }
    let (taps, count) = (taps as usize, count as usize);
    let entry = 4 + taps * 4;
    if data.len() < 24 + entry * count {
        return None;
    }
    let mut m = Measured { rate: rate as u32, taps, dirs: Vec::new(), left: Vec::new(), right: Vec::new() };
    let add = |m: &mut Measured, el: f32, az: f32, l: &[f32], r: &[f32]| {
        let (el, az) = (el * PI / 180.0, az * PI / 180.0);
        m.dirs.push([el.cos() * az.sin(), el.sin(), el.cos() * az.cos()]);
        m.left.extend_from_slice(l);
        m.right.extend_from_slice(r);
    };
    let mut l = vec![0.0f32; taps];
    let mut r = vec![0.0f32; taps];
    for i in 0..count {
        let p = 24 + i * entry;
        let elevation = rd_i16(data, p) as f32;
        let azimuth = rd_i16(data, p + 2) as f32;
        for t in 0..taps {
            l[t] = rd_i16(data, p + 4 + t * 2) as f32 * scale;
            r[t] = rd_i16(data, p + 4 + (taps + t) * 2) as f32 * scale;
        }
        add(&mut m, elevation, azimuth, &l, &r);
        // only the right side is measured; the left is the same with the ears swapped
        if azimuth > 0.0 && azimuth < 180.0 {
            add(&mut m, elevation, -azimuth, &r, &l);
        }
    }
    Some(m)
}

fn sinc(x: f32) -> f32 {
    if x.abs() < 1e-6 { 1.0 } else { (PI * x).sin() / (PI * x) }
}

/// Windowed sinc from the measured rate to another, scaled so each response keeps its loudness.
fn resample(input: &[f32], ratio: f32, out: &mut [f32]) {
    let cut = (1.0 / ratio).min(1.0);
    let last = input.len() as i32 - 1;
    for (t, o) in out.iter_mut().enumerate() {
        let p = t as f32 / ratio;
        let base = p.floor() as i32;
        let from = (base - SINC_HALF).max(0);
        let to = (base + SINC_HALF).min(last);
        let mut sum = 0.0;
        for k in from..=to {
            let d = p - k as f32;
            let w = 0.5 + 0.5 * (PI * d / (SINC_HALF + 1) as f32).cos();
            sum += input[k as usize] * cut * sinc(cut * d) * w;
        }
        *o = sum / ratio;
    }
}

fn build(m: &Measured, sample_rate: u32) -> HrtfSet {
    let ratio = sample_rate as f32 / m.rate as f32;
    let count = m.dirs.len();
    let taps = ((m.taps as f32 * ratio).ceil() as usize).clamp(1, MAX_TAPS);
    let mut left = vec![0.0; count * taps];
    let mut right = vec![0.0; count * taps];
    let mut scratch = vec![0.0; taps];
    for d in 0..count {
        for (src_all, dst_all) in [(&m.left, &mut left), (&m.right, &mut right)] {
            let src = &src_all[d * m.taps..(d + 1) * m.taps];
            if sample_rate == m.rate {
                scratch.copy_from_slice(&src[..taps]);
            } else {
                resample(src, ratio, &mut scratch);
            }
            let dst = &mut dst_all[d * taps..(d + 1) * taps];
            for t in 0..taps {
                dst[t] = scratch[taps - 1 - t];
            }
        }
    }
    HrtfSet { taps, dirs: m.dirs.clone(), left, right }
}

fn measured() -> Option<&'static Measured> {
    static M: OnceLock<Option<Measured>> = OnceLock::new();
    M.get_or_init(|| parse(ASSET)).as_ref()
}

/// The set brought to `sample_rate`, built once per rate and shared. Allocates (first call per rate).
pub(crate) fn hrtf_for(sample_rate: u32) -> Option<Arc<HrtfSet>> {
    static BY_RATE: OnceLock<Mutex<HashMap<u32, Arc<HrtfSet>>>> = OnceLock::new();
    let m = measured()?;
    let map = BY_RATE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = map.lock().unwrap_or_else(|e| e.into_inner());
    Some(map.entry(sample_rate).or_insert_with(|| Arc::new(build(m, sample_rate))).clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_parses_and_mirrors() {
        let m = parse(ASSET).expect("asset");
        assert_eq!(m.rate, 44_100);
        assert_eq!(m.taps, 160);
        // more directions than entries: the right side was mirrored to the left
        assert!(m.dirs.len() > 368, "{}", m.dirs.len());
        for d in &m.dirs {
            let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            assert!((len - 1.0).abs() < 1e-4);
        }
    }

    #[test]
    fn rejects_other_files() {
        assert!(parse(b"RIFF....").is_none());
        let mut bad = ASSET[..64].to_vec();
        bad[4] = 2;
        assert!(parse(&bad).is_none());
    }

    #[test]
    fn right_side_is_louder_in_the_right_ear() {
        let set = hrtf_for(48_000).unwrap();
        assert_eq!(set.taps, 175);
        let dir = set.nearest(1.0, 0.0, 0.0);
        let e = |s: &[f32]| s.iter().map(|v| v * v).sum::<f32>();
        assert!(e(set.right_of(dir)) > 2.0 * e(set.left_of(dir)));
        let left = set.nearest(-1.0, 0.0, 0.0);
        assert!(e(set.left_of(left)) > 2.0 * e(set.right_of(left)));
        // the same rate is shared, not rebuilt
        assert!(Arc::ptr_eq(&set, &hrtf_for(48_000).unwrap()));
    }
}
