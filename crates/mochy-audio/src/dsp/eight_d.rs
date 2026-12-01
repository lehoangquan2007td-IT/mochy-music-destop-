//! 8D audio (port of Android `EightDAudioProcessor.kt`, commits 293cbf31 /
//! 258fe29d): the song panned slowly around the head with an equal-power
//! law, depth and on/off smoothed per sample over 10 ms, trig worked out
//! every 16 frames. Android adds the platform `PresetReverb` (small room /
//! medium room / large hall by the room level) while 8D is on; here the
//! chain's own Freeverb plays that part. Allocation-free once built.

use super::reverb::{Reverb, ReverbParams};

const TRIG_BLOCK_FRAMES: usize = 16;
const SMOOTHING_SECONDS: f32 = 0.01;
const TWO_PI: f64 = std::f64::consts::TAU;

/// Copyable 8D parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EightDParams {
    pub enabled: bool,
    pub rotation_speed_hz: f32,
    pub depth: f32,
    pub reverb_level: f32,
}

impl Default for EightDParams {
    fn default() -> Self {
        Self::from_settings(&mochy_core::lab_extras::EightDSettings::default())
    }
}

impl EightDParams {
    pub fn from_settings(s: &mochy_core::lab_extras::EightDSettings) -> Self {
        let n = s.normalized();
        EightDParams { enabled: n.enabled, rotation_speed_hz: n.rotation_speed_hz, depth: n.depth, reverb_level: n.reverb_level }
    }

    /// The room under the rotation (Android: PresetReverb small room / medium room / large hall).
    fn room(&self) -> ReverbParams {
        let level = self.reverb_level.clamp(0.0, 1.0);
        let (room_size, damping, wet, pre_delay_ms, mix) = if level < 0.4 {
            (0.35, 0.55, 0.45, 5.0, 0.25)
        } else if level < 0.75 {
            (0.6, 0.45, 0.55, 12.0, 0.32)
        } else {
            (0.85, 0.3, 0.65, 25.0, 0.4)
        };
        ReverbParams {
            enabled: self.enabled && level > 0.0,
            mix,
            room_size,
            damping,
            wet,
            dry: 1.0,
            width: 1.0,
            pre_delay_ms,
            low_cut_hz: 150.0,
            // The classic Freeverb plays the 8D room. Filled in place (not
            // `..Default::default()`, which allocates) since this can run on
            // the audio thread; the Space/Progenitor knobs are unused here.
            engine: mochy_core::settings::ReverbEngine::Classic,
            space: [0.0; crate::mixer::reverbs::space_idx::COUNT],
            progenitor: [0.0; crate::mixer::reverbs::prog_idx::COUNT],
        }
    }
}

pub struct EightD {
    sample_rate: u32,
    params: EightDParams,
    phase: f64,
    smoothed_enabled: f32,
    smoothed_depth: f32,
    room: Reverb,
}

impl EightD {
    pub fn new(sample_rate: u32, params: EightDParams) -> Self {
        EightD {
            sample_rate: sample_rate.max(1),
            params,
            phase: 0.0,
            smoothed_enabled: 0.0,
            smoothed_depth: params.depth,
            room: Reverb::new(sample_rate, params.room()),
        }
    }

    pub fn set_params(&mut self, params: EightDParams) {
        self.params = params;
        self.room.set_params(params.room());
    }

    /// Off and faded out, room tail included.
    pub fn is_bypassed(&self) -> bool {
        !self.params.enabled && self.smoothed_enabled == 0.0 && self.room.is_bypassed()
    }

    /// The pan angle now, 0..1 of a turn (for the UI's orbit dot).
    pub fn phase(&self) -> f32 {
        (self.phase / TWO_PI) as f32
    }

    /// Seek / new track: start the turn again.
    pub fn reset(&mut self) {
        self.phase = 0.0;
        // like Android onFlush: fade back in over 10 ms
        self.smoothed_enabled = 0.0;
        self.smoothed_depth = self.params.depth;
        self.room.reset();
    }

    /// Stereo interleaved, in place.
    pub fn process(&mut self, buf: &mut [f32]) {
        let target_enabled = if self.params.enabled { 1.0 } else { 0.0 };
        if !(target_enabled == 0.0 && self.smoothed_enabled == 0.0) {
            self.pan(buf, target_enabled);
        }
        self.room.process(buf);
    }

    fn pan(&mut self, buf: &mut [f32], target_enabled: f32) {
        let fs = self.sample_rate as f32;
        let target_depth = self.params.depth.clamp(0.0, 1.0);
        let speed = self.params.rotation_speed_hz.clamp(0.05, 0.5) as f64;
        let step = 1.0 / (fs * SMOOTHING_SECONDS).max(1.0);
        let phase_step = TWO_PI * speed / self.sample_rate as f64;
        for block in buf.chunks_mut(TRIG_BLOCK_FRAMES * 2) {
            let pan = self.phase.sin() * self.smoothed_depth as f64;
            let theta = (pan + 1.0) * std::f64::consts::FRAC_PI_4;
            let (gain_left, gain_right) = (theta.cos() as f32, theta.sin() as f32);
            for frame in block.chunks_exact_mut(2) {
                self.smoothed_enabled = approach(self.smoothed_enabled, target_enabled, step);
                self.smoothed_depth = approach(self.smoothed_depth, target_depth, step);
                let (l, r) = (frame[0], frame[1]);
                frame[0] = l + (l * gain_left - l) * self.smoothed_enabled;
                frame[1] = r + (r * gain_right - r) * self.smoothed_enabled;
            }
            self.phase = (self.phase + phase_step * (block.len() / 2) as f64) % TWO_PI;
        }
    }
}

fn approach(current: f32, target: f32, step: f32) -> f32 {
    if current < target {
        (current + step).min(target)
    } else if current > target {
        (current - step).max(target)
    } else {
        current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(speed: f32, depth: f32, reverb: f32) -> EightDParams {
        EightDParams { enabled: true, rotation_speed_hz: speed, depth, reverb_level: reverb }
    }

    #[test]
    fn off_is_untouched() {
        let mut e = EightD::new(48_000, EightDParams::default());
        let mut buf: Vec<f32> = (0..2_000).map(|i| (i as f32 * 0.01).sin() * 0.5).collect();
        let input = buf.clone();
        assert!(e.is_bypassed());
        e.process(&mut buf);
        assert_eq!(buf, input);
    }

    #[test]
    fn swings_from_side_to_side_at_the_rotation_speed() {
        let fs = 48_000;
        let mut e = EightD::new(fs, on(0.5, 1.0, 0.0));
        let frames = fs as usize * 2; // one full turn at 0.5 Hz
        let mut buf = vec![0.5f32; frames * 2];
        e.process(&mut buf);
        // a quarter turn in: hard right; three quarters: hard left
        let q = frames / 4;
        let (l1, r1) = (buf[q * 2], buf[q * 2 + 1]);
        let (l3, r3) = (buf[3 * q * 2], buf[3 * q * 2 + 1]);
        assert!(r1 > 0.49 && l1 < 0.01, "{l1} {r1}");
        assert!(l3 > 0.49 && r3 < 0.01, "{l3} {r3}");
        // equal power in the middle (half a turn in)
        let h = frames / 2;
        assert!((buf[h * 2] - 0.5 * std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01, "{}", buf[h * 2]);
        assert!((buf[h * 2 + 1] - 0.5 * std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01);
        assert!((e.phase() - 0.0).abs() < 0.01 || (e.phase() - 1.0).abs() < 0.01);
    }

    #[test]
    fn turning_off_glides_back_without_clicks() {
        let fs = 48_000;
        let mut e = EightD::new(fs, on(0.5, 1.0, 0.0));
        let mut buf = vec![0.5f32; 24_000 * 2];
        e.process(&mut buf);
        e.set_params(EightDParams { enabled: false, ..on(0.5, 1.0, 0.0) });
        let mut buf = vec![0.5f32; 4_800 * 2];
        e.process(&mut buf);
        let max_step = buf.chunks_exact(2).collect::<Vec<_>>().windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0f32, f32::max);
        assert!(max_step < 0.01, "{max_step}");
        assert!((buf[buf.len() - 2] - 0.5).abs() < 1e-6);
        assert!(e.is_bypassed());
    }

    #[test]
    fn the_room_adds_a_tail() {
        let fs = 48_000;
        let mut e = EightD::new(fs, on(0.15, 0.0, 0.9));
        let mut buf = vec![0.0f32; 48_000 * 2];
        for s in buf[..200].iter_mut() {
            *s = 0.8;
        }
        e.process(&mut buf);
        let late: f32 = buf[20_000..30_000].iter().map(|s| s.abs()).sum();
        assert!(late > 0.01, "{late}");
        assert!(buf.iter().all(|s| s.is_finite()));
    }
}
