//! Audio Lab mixer and its effects — port of the Android native FX engine
//! (`app/src/main/cpp/fx`, commits 2dd95d71 "mixer engine, reverbs and
//! loudness", 5f0b55d0 "mixer pages", c51a5bed "audio lab skips the effects
//! that are off").
//!
//! - [`plugin`]: the built-in effect kinds (Space and Progenitor 2 reverbs,
//!   parametric EQ, filter, compressor, limiter, gate, transient shaper,
//!   saturation, delay, chorus, stereo, utility) with their knob lists.
//! - [`hub()`]: the mix the UI last set (bus faders, sends, knobs in atomics),
//!   shared by every output chain; [`Hub::apply`] pushes a
//!   [`mochy_core::mixer::MixerSettings`].
//! - `MixerStage`: one output chain's graph, run in the real-time callback
//!   (no locks, no allocation; graphs are swapped in through a lock-free
//!   mailbox and freed off the audio thread). Switched off it costs one
//!   atomic swap per callback.
//! - [`render_tail`]: an effect's measured impulse response for the decay picture.
//! - [`LoudnessMeter`]: EBU R128 / BS.1770-4 metering of the master.

pub mod colour;
pub mod dsp;
pub mod dynamics;
pub(crate) mod graph;
pub mod hub;
pub mod meter;
pub mod plugin;
pub mod progenitor;
pub mod reverbs;
pub mod space;
mod tail;
pub mod tone;

#[cfg(test)]
mod tests;

use std::sync::Arc;

pub use hub::{Hub, MAX_METERS, hub};
pub use meter::{LoudnessMeter, NONE as LOUDNESS_NONE, Reading as LoudnessReading};
pub use plugin::{KindInfo, MeterInfo, ParamInfo, Plugin, PresetInfo, Scale, find, kinds};
pub use tail::{Tail, render_tail, span_for};

/// The engine works in pieces this long, so every buffer it owns has a fixed size.
pub const CHUNK: usize = 512;

/// Pushes the UI's mix to the shared hub (see [`Hub::apply`]).
pub fn apply(m: &mochy_core::mixer::MixerSettings) {
    hub().apply(m);
}

/// The mixer in one output chain.
pub(crate) struct MixerStage {
    hub: Arc<Hub>,
    mailbox: Arc<hub::Mailbox>,
    trash: rtrb::Producer<Box<graph::Graph>>,
    current: Box<graph::Graph>,
    work: graph::Work,
}

impl MixerStage {
    /// Attaches to the app's hub (builds the first graph here: call off the audio thread).
    pub fn new(rate: u32) -> Self {
        Self::with_hub(hub().clone(), rate)
    }

    pub fn with_hub(hub: Arc<Hub>, rate: u32) -> Self {
        let (tx, rx) = rtrb::RingBuffer::new(64);
        let mailbox = Arc::new(hub::Mailbox::new(rate, rx));
        let current = hub.attach(&mailbox);
        MixerStage { hub, mailbox, trash: tx, current, work: graph::Work::new(rate) }
    }

    #[inline]
    fn adopt(&mut self) {
        if let Some(mut fresh) = self.mailbox.take() {
            fresh.adopt_from(Some(&mut self.current));
            let old = std::mem::replace(&mut self.current, fresh);
            // the builder frees it; if it's far behind, freeing here once beats holding it forever
            if let Err(rtrb::PushError::Full(old)) = self.trash.push(old) {
                drop(old);
            }
        }
    }

    /// Interleaved stereo in place; `false` when it went through untouched.
    pub fn process(&mut self, buf: &mut [f32]) -> bool {
        self.adopt();
        self.current.process(&self.hub, &mut self.work, buf)
    }

    /// Seek / new track: every delay line and tail starts silent.
    pub fn reset(&mut self) {
        self.adopt();
        self.current.reset();
    }

    /// Frames the mix trails its input by (look-ahead effects).
    pub fn latency_frames(&self) -> usize {
        if self.current.enabled { self.current.latency } else { 0 }
    }
}
