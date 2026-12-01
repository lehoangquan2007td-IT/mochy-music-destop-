//! The room's late tail (Android `stage/tail.cpp`): eight damped delay lines
//! mixed through a Hadamard matrix, sized and timed from the room's walls.

use super::util::{Ring, SPEED_OF_SOUND, one_pole};

const LINES: usize = 8;
// spread so no two lines share a pattern and the tail never rings on one note
const SPREAD: [f32; LINES] = [1.000, 1.137, 1.271, 1.414, 1.553, 1.693, 1.836, 1.972];
const MAX_SECONDS: f32 = 0.6;

pub(crate) struct Tail {
    fs: f32,
    lines: Vec<Ring>,
    pre: Ring,
    length: [f32; LINES],
    length_target: [f32; LINES],
    feedback: [f32; LINES],
    feedback_target: [f32; LINES],
    damp: [f32; LINES],
    damp_coef: f32,
    damp_target: f32,
    pre_delay: f32,
    pre_target: f32,
    norm: f32,
    norm_target: f32,
    primed: bool,
}

impl Tail {
    pub fn new(fs: f32) -> Self {
        Tail {
            fs,
            lines: (0..LINES).map(|_| Ring::new((MAX_SECONDS * fs) as usize + 8)).collect(),
            pre: Ring::new((0.15 * fs) as usize + 8),
            length: [0.0; LINES],
            length_target: [0.0; LINES],
            feedback: [0.0; LINES],
            feedback_target: [0.0; LINES],
            damp: [0.0; LINES],
            damp_coef: 0.5,
            damp_target: 0.5,
            pre_delay: 0.0,
            pre_target: 0.0,
            norm: 0.0,
            norm_target: 0.0,
            primed: false,
        }
    }

    /// The room in metres and its walls; glided toward over the next blocks.
    pub fn set_room(&mut self, width: f32, depth: f32, height: f32, absorption: f32, damping: f32) {
        let volume = width * depth * height;
        let surface = 2.0 * (width * depth + width * height + depth * height);
        let free_path = 4.0 * volume / surface;
        // sabine, held to what still sounds like a room and not a cave
        let rt60 = (0.161 * volume / (surface * absorption.max(0.02))).clamp(0.15, 3.5);
        let base = 0.025 + 3.0 * free_path / SPEED_OF_SOUND;
        let mut mean_square = 0.0;
        for i in 0..LINES {
            let seconds = (base * SPREAD[i]).min(MAX_SECONDS - 0.01);
            self.length_target[i] = seconds * self.fs;
            self.feedback_target[i] = 10f32.powf(-3.0 * seconds / rt60);
            mean_square += self.feedback_target[i] * self.feedback_target[i] / LINES as f32;
        }
        // a loop that keeps more of itself piles up more energy, so the level follows how long it rings
        self.norm_target = (1.0 - mean_square).max(0.0).sqrt();
        self.damp_target = one_pole(self.fs, 12_000.0 - 9_500.0 * damping);
        self.pre_target = (free_path / SPEED_OF_SOUND).min(0.14) * self.fs;
        if !self.primed {
            self.length = self.length_target;
            self.feedback = self.feedback_target;
            self.norm = self.norm_target;
            self.damp_coef = self.damp_target;
            self.pre_delay = self.pre_target;
            self.primed = true;
        }
    }

    pub fn step(&mut self, frames: usize) {
        let k = 1.0 - (-(frames as f32) / (0.08 * self.fs)).exp();
        for i in 0..LINES {
            self.length[i] += (self.length_target[i] - self.length[i]) * k;
            self.feedback[i] += (self.feedback_target[i] - self.feedback[i]) * k;
        }
        self.norm += (self.norm_target - self.norm) * k;
        self.damp_coef += (self.damp_target - self.damp_coef) * k;
        self.pre_delay += (self.pre_target - self.pre_delay) * k;
    }

    /// One sample in, the tail's two sides out.
    #[inline]
    pub fn run(&mut self, input: f32) -> (f32, f32) {
        self.pre.push(input);
        let x = self.pre.read(self.pre_delay);
        let mut y = [0.0f32; LINES];
        for i in 0..LINES {
            let raw = self.lines[i].read(self.length[i]);
            self.damp[i] += (raw - self.damp[i]) * self.damp_coef;
            y[i] = self.damp[i] * self.feedback[i];
        }
        // an eight point hadamard in three butterfly passes, scaled to keep the loop's energy
        let mut h = y;
        let mut span = 1;
        while span < LINES {
            let mut i = 0;
            while i < LINES {
                for j in i..i + span {
                    let (a, b) = (h[j], h[j + span]);
                    h[j] = a + b;
                    h[j + span] = a - b;
                }
                i += span * 2;
            }
            span <<= 1;
        }
        const SCALE: f32 = 0.353_553_39;
        // a tiny offset keeps the decaying loop out of denormals
        for i in 0..LINES {
            self.lines[i].push(x + h[i] * SCALE + 1e-20);
        }
        let left = (y[0] - y[2] + y[4] - y[6] + y[1] * 0.5) * self.norm;
        let right = (y[1] + y[3] - y[5] - y[7] + y[2] * 0.5) * self.norm;
        (left, right)
    }

    pub fn clear(&mut self) {
        self.lines.iter_mut().for_each(Ring::clear);
        self.pre.clear();
        self.damp = [0.0; LINES];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn energy_after(abs: f32) -> f32 {
        let fs = 48_000.0;
        let mut t = Tail::new(fs);
        t.set_room(8.0, 10.0, 3.0, abs, 0.4);
        let mut e = 0.0;
        for i in 0..(fs as usize) {
            let (l, r) = t.run(if i == 0 { 1.0 } else { 0.0 });
            if i > 24_000 {
                e += l * l + r * r;
            }
        }
        e
    }

    #[test]
    fn decays_and_harder_walls_ring_longer() {
        let soft = energy_after(0.45);
        let hard = energy_after(0.08);
        assert!(hard > soft * 2.0, "{hard} {soft}");
        assert!(hard.is_finite() && hard < 1.0);
    }
}
