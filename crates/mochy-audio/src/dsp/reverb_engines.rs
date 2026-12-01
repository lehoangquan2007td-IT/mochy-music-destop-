//! The Audio FX reverb card's newer rooms (Android `fx/reverb`): Space and
//! Progenitor 2 beside the classic Freeverb. Both are built when the chain
//! is (off the audio thread) and only run while chosen or fading out, so an
//! idle engine costs nothing; switching crossfades over 0.15 s like the
//! classic room's on/off.

use mochy_core::settings::ReverbEngine;

use super::loudness::soft_knee;
use super::reverb::ReverbParams;
use crate::mixer::reverbs::{ProgenitorPlugin, SpacePlugin, prog_idx, space_idx};
use crate::mixer::{CHUNK, KindInfo, Plugin};

const TOGGLE_SECONDS: f32 = 0.15;
const KNEE: f32 = 0.89;

/// Saved knob values fitted to a kind's ranges, as a fixed array.
pub(crate) fn fitted<const N: usize>(kind: &KindInfo, values: &[f32]) -> [f32; N] {
    let v = kind.fit(values);
    let mut out = [0.0; N];
    for (o, x) in out.iter_mut().zip(v) {
        *o = x;
    }
    out
}

struct Engine<P: Plugin, const N: usize> {
    plugin: P,
    values: [f32; N],
    amount: f32,
    /// Its room was emptied after it went quiet.
    empty: bool,
}

impl<P: Plugin, const N: usize> Engine<P, N> {
    fn new(mut plugin: P, rate: u32, values: [f32; N]) -> Self {
        plugin.prepare(rate as f64, CHUNK);
        plugin.update(&values);
        Engine { plugin, values, amount: 0.0, empty: true }
    }

    fn set(&mut self, values: &[f32; N]) {
        if *values != self.values {
            self.values = *values;
            self.plugin.update(values);
        }
    }

    fn process(&mut self, on: bool, step: f32, buf: &mut [f32], l: &mut [f32], r: &mut [f32]) {
        let target = if on { 1.0 } else { 0.0 };
        if target == 0.0 && self.amount == 0.0 {
            if !self.empty {
                self.plugin.reset();
                self.empty = true;
            }
            return;
        }
        self.empty = false;
        for chunk in buf.chunks_mut(CHUNK * 2) {
            let n = chunk.len() / 2;
            for (i, f) in chunk.chunks_exact(2).enumerate() {
                l[i] = f[0];
                r[i] = f[1];
            }
            self.plugin.process(&mut l[..n], &mut r[..n]);
            for (i, f) in chunk.chunks_exact_mut(2).enumerate() {
                self.amount = if target > self.amount { (self.amount + step).min(target) } else { (self.amount - step).max(target) };
                let g = self.amount;
                f[0] = soft_knee(f[0] + (l[i] - f[0]) * g, KNEE);
                f[1] = soft_knee(f[1] + (r[i] - f[1]) * g, KNEE);
            }
        }
    }

    fn reset(&mut self, on: bool) {
        self.amount = if on { 1.0 } else { 0.0 };
        if on || !self.empty {
            self.plugin.reset();
        }
        self.empty = !on;
    }
}

pub struct ReverbEngines {
    space: Box<Engine<SpacePlugin, { space_idx::COUNT }>>,
    progenitor: Box<Engine<ProgenitorPlugin, { prog_idx::COUNT }>>,
    params: ReverbParams,
    step: f32,
    l: Vec<f32>,
    r: Vec<f32>,
}

impl ReverbEngines {
    pub fn new(sample_rate: u32, params: ReverbParams) -> Self {
        let mut e = ReverbEngines {
            space: Box::new(Engine::new(SpacePlugin::default(), sample_rate, params.space)),
            progenitor: Box::new(Engine::new(ProgenitorPlugin::default(), sample_rate, params.progenitor)),
            params,
            step: 1.0 / (sample_rate.max(1) as f32 * TOGGLE_SECONDS),
            l: vec![0.0; CHUNK],
            r: vec![0.0; CHUNK],
        };
        e.reset();
        e
    }

    pub fn set_params(&mut self, p: ReverbParams) {
        self.params = p;
        self.space.set(&p.space);
        self.progenitor.set(&p.progenitor);
    }

    fn wants(&self, engine: ReverbEngine) -> bool {
        self.params.enabled && self.params.engine == engine
    }

    /// Seek / new track: the old tail belongs to music that's gone.
    pub fn reset(&mut self) {
        let (s, p) = (self.wants(ReverbEngine::Space), self.wants(ReverbEngine::Progenitor));
        self.space.reset(s);
        self.progenitor.reset(p);
    }

    pub fn is_bypassed(&self) -> bool {
        !self.wants(ReverbEngine::Space)
            && !self.wants(ReverbEngine::Progenitor)
            && self.space.amount == 0.0
            && self.progenitor.amount == 0.0
            && self.space.empty
            && self.progenitor.empty
    }

    /// Stereo interleaved, in place.
    pub fn process(&mut self, buf: &mut [f32]) {
        if self.is_bypassed() {
            return;
        }
        let (space_on, prog_on) = (self.wants(ReverbEngine::Space), self.wants(ReverbEngine::Progenitor));
        self.space.process(space_on, self.step, buf, &mut self.l, &mut self.r);
        self.progenitor.process(prog_on, self.step, buf, &mut self.l, &mut self.r);
    }
}
