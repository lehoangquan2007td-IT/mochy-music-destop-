//! What every mixer effect is (port of Android `fx/plugin.h`,
//! `plugins/info.h`, `plugins/builtin.cpp`): a knob list the UI draws and
//! saves, and a processor the engine runs. Built-in effects only — the
//! Android module/plugin (dlopen) system and Liveprog scripts are not here.

use std::sync::LazyLock;

/// How a knob moves between its ends; the UI draws and steps it the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scale {
    Linear,
    Log,
    Int,
    Choice,
    Toggle,
}

#[derive(Debug, Clone)]
pub struct ParamInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub unit: &'static str,
    pub min: f32,
    pub max: f32,
    pub def: f32,
    pub scale: Scale,
    /// Choice names, in value order.
    pub choices: &'static [&'static str],
}

impl ParamInfo {
    pub fn clamp(&self, v: f32) -> f32 {
        if !v.is_finite() {
            return self.def;
        }
        let v = v.clamp(self.min, self.max);
        match self.scale {
            Scale::Int | Scale::Choice | Scale::Toggle => (v + 0.5).floor(),
            _ => v,
        }
    }

    /// 0..1 along the knob's travel; log knobs spread evenly by octave.
    pub fn to_fraction(&self, value: f32) -> f32 {
        let f = if self.scale == Scale::Log && self.min > 0.0 {
            (value / self.min).ln() / (self.max / self.min).ln()
        } else {
            (value - self.min) / (self.max - self.min)
        };
        if f.is_finite() { f.clamp(0.0, 1.0) } else { 0.0 }
    }

    pub fn from_fraction(&self, fraction: f32) -> f32 {
        let f = fraction.clamp(0.0, 1.0);
        let raw = if self.scale == Scale::Log && self.min > 0.0 {
            self.min * (f * (self.max / self.min).ln()).exp()
        } else {
            self.min + f * (self.max - self.min)
        };
        self.clamp(raw)
    }
}

/// A value an effect reports back while it plays (a compressor's reduction…).
#[derive(Debug, Clone)]
pub struct MeterInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub unit: &'static str,
    pub min: f32,
    pub max: f32,
}

/// A starting point that sets every knob at once; values follow the params' order.
#[derive(Debug, Clone)]
pub struct PresetInfo {
    pub name: &'static str,
    pub values: Vec<f32>,
}

/// Everything the mixer needs to show an effect and run it.
pub struct KindInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub params: Vec<ParamInfo>,
    pub meters: Vec<MeterInfo>,
    pub presets: Vec<PresetInfo>,
    /// The UI shows a decay picture for effects with a tail worth looking at.
    pub shows_tail: bool,
    /// Reshapes left and right against each other.
    pub stereo_only: bool,
    pub create: fn() -> Box<dyn Plugin>,
}

impl std::fmt::Debug for KindInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KindInfo").field("id", &self.id).finish()
    }
}

impl KindInfo {
    pub fn defaults(&self) -> Vec<f32> {
        self.params.iter().map(|p| p.def).collect()
    }

    /// A saved slot's values fitted to these knobs: missing ones take their
    /// default, extra ones are dropped.
    pub fn fit(&self, values: &[f32]) -> Vec<f32> {
        self.params.iter().enumerate().map(|(i, p)| values.get(i).map_or(p.def, |v| p.clamp(*v))).collect()
    }

    /// Index of the preset these values match, if any.
    pub fn matching_preset(&self, values: &[f32]) -> Option<usize> {
        let fitted = self.fit(values);
        self.presets.iter().position(|p| {
            let pv = self.fit(&p.values);
            pv.iter().zip(&fitted).all(|(a, b)| (a - b).abs() < 1e-3)
        })
    }

    pub fn param_index(&self, id: &str) -> Option<usize> {
        self.params.iter().position(|p| p.id == id)
    }

    /// A ready processor at `rate` (allocates; never call on the audio thread).
    pub fn make(&self, rate: f64, values: &[f32]) -> Box<dyn Plugin> {
        let mut p = (self.create)();
        p.prepare(rate, super::CHUNK);
        p.update(&self.fit(values));
        p
    }
}

pub trait Plugin: Send {
    /// Called off the playback thread before the first block, may allocate.
    fn prepare(&mut self, rate: f64, max_block: usize);
    /// Forgets everything it was holding: delay lines, envelopes, filter memory.
    fn reset(&mut self);
    /// Every knob's value in the info's order, already clamped; only called
    /// when one of them moved. Must not allocate.
    fn update(&mut self, values: &[f32]);
    fn process(&mut self, left: &mut [f32], right: &mut [f32]);
    /// Samples the output trails the input by; the engine lines every other path up with it.
    fn latency(&self) -> usize {
        0
    }
    /// Fills one value per MeterInfo.
    fn read_meters(&self, _out: &mut [f32]) {}
}

pub(crate) fn param(id: &'static str, name: &'static str, unit: &'static str, min: f32, max: f32, def: f32) -> ParamInfo {
    ParamInfo { id, name, unit, min, max, def, scale: Scale::Linear, choices: &[] }
}

pub(crate) fn log_param(id: &'static str, name: &'static str, unit: &'static str, min: f32, max: f32, def: f32) -> ParamInfo {
    ParamInfo { scale: Scale::Log, ..param(id, name, unit, min, max, def) }
}

pub(crate) fn toggle(id: &'static str, name: &'static str, def: bool) -> ParamInfo {
    ParamInfo { scale: Scale::Toggle, ..param(id, name, "", 0.0, 1.0, if def { 1.0 } else { 0.0 }) }
}

pub(crate) fn choice(id: &'static str, name: &'static str, choices: &'static [&'static str], def: usize) -> ParamInfo {
    ParamInfo { scale: Scale::Choice, choices, ..param(id, name, "", 0.0, (choices.len() - 1) as f32, def as f32) }
}

pub(crate) fn preset(name: &'static str, values: &[f32]) -> PresetInfo {
    PresetInfo { name, values: values.to_vec() }
}

pub(crate) fn meter(id: &'static str, name: &'static str, unit: &'static str, min: f32, max: f32) -> MeterInfo {
    MeterInfo { id, name, unit, min, max }
}

static KINDS: LazyLock<Vec<KindInfo>> = LazyLock::new(|| {
    use super::{colour, dynamics, reverbs, tone};
    vec![
        reverbs::space_info(),
        reverbs::progenitor_info(),
        tone::eq_info(),
        tone::filter_info(),
        dynamics::compressor_info(),
        dynamics::limiter_info(),
        dynamics::gate_info(),
        dynamics::transient_info(),
        colour::saturation_info(),
        colour::delay_info(),
        colour::chorus_info(),
        tone::stereo_info(),
        tone::utility_info(),
    ]
});

/// Every built-in kind, in the order the add sheet lists them.
pub fn kinds() -> &'static [KindInfo] {
    &KINDS
}

pub fn find(id: &str) -> Option<&'static KindInfo> {
    KINDS.iter().find(|k| k.id == id)
}
