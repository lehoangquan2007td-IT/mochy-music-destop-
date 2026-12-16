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

/// Make this thread treat denormal floats as zero (x86 `FTZ` + `DAZ`).
///
/// Filters, reverbs and the Stage room decay towards zero on silence (the
/// end of a song, a pause, a quiet intro); the values pass through the
/// denormal range, where every multiply traps to microcode and costs ~100×.
/// Measured on the Stage room: 6 % of real time on music, 160–1770 % on
/// silence — the output callback then can't keep up, nothing is heard and the
/// engine never reaches the next song. Call it at the start of every thread
/// that runs DSP (and in the output callback itself: the OS owns that thread).
#[inline]
pub fn no_denormals() {
    #[cfg(target_arch = "x86_64")]
    {
        const FTZ_DAZ: u32 = 0x8040;
        let mut csr: u32 = 0;
        // SAFETY: stmxcsr / ldmxcsr only read and write the calling thread's
        // SSE control register through a valid pointer to a local.
        unsafe {
            core::arch::asm!("stmxcsr [{p}]", p = in(reg) &mut csr, options(nostack, preserves_flags));
            if csr & FTZ_DAZ != FTZ_DAZ {
                csr |= FTZ_DAZ;
                core::arch::asm!("ldmxcsr [{p}]", p = in(reg) &csr, options(nostack, preserves_flags, readonly));
            }
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: sets the flush-to-zero bit of this thread's FPCR.
        unsafe {
            let mut fpcr: u64;
            core::arch::asm!("mrs {r}, fpcr", r = out(reg) fpcr, options(nomem, nostack, preserves_flags));
            fpcr |= 1 << 24;
            core::arch::asm!("msr fpcr, {r}", r = in(reg) fpcr, options(nomem, nostack, preserves_flags));
        }
    }
}

#[cfg(test)]
mod denormal_tests {
    /// On a fresh thread (so other tests keep the default float mode).
    #[test]
    fn denormals_are_flushed_to_zero() {
        std::thread::spawn(|| {
            let tiny = std::hint::black_box(1.0e-30f32);
            let scale = std::hint::black_box(1.0e-10f32);
            assert!(tiny * scale != 0.0, "by default a denormal result is kept");
            super::no_denormals();
            assert_eq!(std::hint::black_box(tiny) * std::hint::black_box(scale), 0.0);
            // a denormal input counts as zero too
            let denormal = std::hint::black_box(f32::from_bits(1));
            assert_eq!(denormal * std::hint::black_box(1.0e10f32), 0.0);
        })
        .join()
        .unwrap();
    }
}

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
