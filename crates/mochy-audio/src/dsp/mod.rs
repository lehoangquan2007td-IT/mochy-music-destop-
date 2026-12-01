//! Pure-Rust DSP. All constants come from spec §4.5/§4.6 and the Android
//! processors they port. Everything here is allocation-free once
//! constructed (except the rate-changing stages, which run on the decode
//! thread), so it can run inside the real-time output callback.

mod biquad;
pub mod fade;
pub(crate) mod chain;
mod gain;
mod limiter;
mod loudness;
mod resampler;
mod reverb;
// ---- Audio Lab FX engine: Space / Progenitor rooms for the reverb card ----
mod reverb_engines;
pub(crate) mod spatial;
// ---- 3D Sims (Stage), 8D audio, Liveprog ----
pub mod eight_d;
pub mod lab_extras;
pub mod stage;
mod stretch;

pub use biquad::{Biquad, EqDesign, EqProcessor};
pub use chain::{ChainParams, LoudnessParams, OutputChain};
pub use fade::Fader;
pub use gain::{parse_replay_gain_number, replay_gain_factor, track_level_factor, volume_curve_gain};
pub use limiter::PeakLimiter;
pub use loudness::LoudnessProcessor;
pub use resampler::SincResampler;
pub use reverb::{Reverb, ReverbParams};
pub use reverb_engines::ReverbEngines;
pub use spatial::{Spatial, SpatialParams};
pub use stretch::TimeStretch;
pub use eight_d::{EightD, EightDParams};
pub use stage::StageEngine;
