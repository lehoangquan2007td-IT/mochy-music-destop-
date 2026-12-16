//! How much of real time the Stage room costs: on music-like sound, then on
//! the silence after it (where decaying filters used to fall into denormals).
//!
//! `cargo run -p mochy-audio --release --example stage_bench [-- raw]`
//! (`raw`: without `no_denormals`, the way the output callback ran before)

use std::time::Instant;

use mochy_audio::dsp::StageEngine;
use mochy_core::stage::StageSettings;

fn main() {
    if std::env::args().nth(1).as_deref() != Some("raw") {
        mochy_audio::dsp::no_denormals();
    }
    let fs = 48_000u32;
    let mut e = StageEngine::new(fs);
    let s = StageSettings { enabled: true, ..StageSettings::default() };
    e.set_params(&s.to_params(false));
    let block = 480usize; // 10 ms, like the output callback
    let mut seed = 0x1234_5678u32;
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed as f32 / u32::MAX as f32 - 0.5) * 0.4
    };
    let mut buf = vec![0.0f32; block * 2];
    for (what, secs, loud) in [("sound", 5, true), ("silence", 40, false)] {
        for sec in 0..secs {
            let t = Instant::now();
            for _ in 0..(fs as usize / block) {
                for x in buf.iter_mut() {
                    *x = if loud { noise() } else { 0.0 };
                }
                e.process(&mut buf);
            }
            let load = t.elapsed().as_secs_f64() * 100.0;
            if loud || sec % 4 == 3 || load > 50.0 {
                println!("{what} second {sec}: {load:.1} % of real time");
            }
        }
    }
}
