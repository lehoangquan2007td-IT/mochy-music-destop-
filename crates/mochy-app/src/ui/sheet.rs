//! The Now Playing sheet's motion: a critically damped spring, like the
//! iOS / macOS sheet presentations — quick start, soft landing, no bounce,
//! and a reversal mid-way (open → close) carries its momentum smoothly.

/// Spring state: `pos` 0 = hidden, 1 = fully open.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sheet {
    pos: f32,
    vel: f32,
}

/// Natural frequency (rad/s): ~0.4 s to look settled at speed 1.
const OMEGA: f32 = 13.0;

impl Sheet {
    /// Advance by this frame's `dt` toward `open` and return the position.
    /// `speed` = the app's animation speed setting (1 = normal); `animate`
    /// false jumps straight there.
    pub fn step(&mut self, ctx: &egui::Context, open: bool, speed: f32, animate: bool) -> f32 {
        let target = if open { 1.0 } else { 0.0 };
        // Debug screenshots: `MOCHY_SHOTS_SHEET=0.5` freezes an open sheet mid-slide.
        if cfg!(debug_assertions)
            && open
            && let Some(f) = std::env::var("MOCHY_SHOTS_SHEET").ok().and_then(|v| v.parse::<f32>().ok())
        {
            return f.clamp(0.0, 1.0);
        }
        if !animate {
            *self = Sheet { pos: target, vel: 0.0 };
            return self.pos;
        }
        // A slow frame (a page building) mustn't make the sheet jump: cap one step at 1/30 s.
        let dt = ctx.input(|i| i.stable_dt).clamp(0.0, 1.0 / 30.0);
        self.advance(target, dt, speed);
        if !self.settled(target) {
            crate::ui::pace::transition(ctx);
        }
        self.pos
    }

    fn advance(&mut self, target: f32, dt: f32, speed: f32) {
        let w = OMEGA * speed.clamp(0.25, 4.0);
        // Small fixed sub-steps keep the integration stable at low frame rates.
        let n = ((dt / (1.0 / 240.0)).ceil() as usize).max(1);
        let h = dt / n as f32;
        for _ in 0..n {
            let acc = w * w * (target - self.pos) - 2.0 * w * self.vel;
            self.vel += acc * h;
            self.pos += self.vel * h;
        }
        // Never past the ends (the sheet must not lift off the bottom / top).
        if self.pos > 1.0 || self.pos < 0.0 {
            self.pos = self.pos.clamp(0.0, 1.0);
            self.vel = 0.0;
        }
        if self.settled(target) {
            *self = Sheet { pos: target, vel: 0.0 };
        }
    }

    fn settled(&self, target: f32) -> bool {
        (self.pos - target).abs() < 0.0025 && self.vel.abs() < 0.05
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &mut Sheet, target: f32, secs: f32) -> Vec<f32> {
        let mut out = Vec::new();
        let frames = (secs * 60.0) as usize;
        for _ in 0..frames {
            s.advance(target, 1.0 / 60.0, 1.0);
            out.push(s.pos);
        }
        out
    }

    #[test]
    fn opens_fast_then_lands_softly() {
        let mut s = Sheet::default();
        let p = run(&mut s, 1.0, 1.0);
        // Most of the way in ~0.25 s, settled within ~0.6 s, never overshoots.
        assert!(p[15] > 0.8, "{}", p[15]);
        assert_eq!(p[45], 1.0);
        assert!(p.iter().all(|v| (0.0..=1.0).contains(v)));
        // Monotonic: no bounce.
        assert!(p.windows(2).all(|w| w[1] >= w[0]));
        // Soft landing: the last steps before settling are tiny.
        let first = p[1] - p[0];
        let late = p[20] - p[19];
        assert!(late < first / 5.0);
    }

    #[test]
    fn closes_the_same_way_and_reverses_smoothly() {
        let mut s = Sheet { pos: 1.0, vel: 0.0 };
        let p = run(&mut s, 0.0, 1.0);
        assert!(p.windows(2).all(|w| w[1] <= w[0]));
        assert_eq!(*p.last().unwrap(), 0.0);
        // Reverse half-way through opening: no jump in position.
        let mut s = Sheet::default();
        run(&mut s, 1.0, 0.1);
        let before = s.pos;
        s.advance(0.0, 1.0 / 60.0, 1.0);
        assert!((s.pos - before).abs() < 0.08, "jumped {before} -> {}", s.pos);
    }
}
