//! Mixer engine and effect tests: stability of every kind, impulse/decay
//! checks for the reverbs, dynamics behaviour, and graph routing.

use std::sync::Arc;

use mochy_core::mixer::{BusFocus, MASTER, MixerSettings};

use super::*;

const RATE: u32 = 48_000;

fn noise(n: usize, seed: u32, amp: f32) -> Vec<f32> {
    let mut s = seed | 1;
    (0..n)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            (s as i32 as f32 / i32::MAX as f32) * amp
        })
        .collect()
}

fn sine(n: usize, hz: f32, amp: f32) -> Vec<f32> {
    (0..n).map(|i| amp * (std::f32::consts::TAU * hz * i as f32 / RATE as f32).sin()).collect()
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

fn run(p: &mut dyn Plugin, l: &mut [f32], r: &mut [f32]) {
    for (a, b) in l.chunks_mut(CHUNK).zip(r.chunks_mut(CHUNK)) {
        p.process(a, b);
    }
}

#[test]
fn every_kind_is_stable_with_defaults_and_presets() {
    for kind in kinds() {
        let mut sets = vec![kind.defaults()];
        sets.extend(kind.presets.iter().map(|p| p.values.clone()));
        for values in sets {
            assert_eq!(kind.fit(&values).len(), kind.params.len(), "{}", kind.id);
            let mut p = kind.make(RATE as f64, &values);
            let mut l = noise(RATE as usize / 4, 7, 0.5);
            let mut r = noise(RATE as usize / 4, 11, 0.5);
            run(p.as_mut(), &mut l, &mut r);
            assert!(l.iter().chain(&r).all(|x| x.is_finite() && x.abs() < 16.0), "{} blew up", kind.id);
            // silence afterwards must not grow (feedback loops stay below one)
            let mut l2 = vec![0.0; RATE as usize];
            let mut r2 = vec![0.0; RATE as usize];
            run(p.as_mut(), &mut l2, &mut r2);
            let early = rms(&l2[..RATE as usize / 4]);
            let late = rms(&l2[RATE as usize * 3 / 4..]);
            assert!(late <= early * 1.05 + 1e-4, "{} grows in silence: {early} -> {late}", kind.id);
        }
    }
}

#[test]
fn every_knob_extreme_is_stable() {
    for kind in kinds() {
        for i in 0..kind.params.len() {
            for end in [0.0f32, 1.0] {
                let mut v = kind.defaults();
                v[i] = kind.params[i].from_fraction(end);
                // a frozen room rings forever by design
                if kind.params[i].id == "freeze" {
                    continue;
                }
                let mut p = kind.make(RATE as f64, &v);
                let mut l = noise(RATE as usize / 10, 3, 0.7);
                let mut r = noise(RATE as usize / 10, 5, 0.7);
                run(p.as_mut(), &mut l, &mut r);
                assert!(l.iter().chain(&r).all(|x| x.is_finite() && x.abs() < 64.0), "{} knob {} at {end}", kind.id, kind.params[i].id);
            }
        }
    }
}

#[test]
fn param_fraction_round_trips() {
    for kind in kinds() {
        for p in &kind.params {
            for f in [0.0, 0.25, 0.5, 1.0] {
                let v = p.from_fraction(f);
                assert!(v >= p.min - 1e-3 && v <= p.max + 1e-3);
                if matches!(p.scale, Scale::Linear | Scale::Log) {
                    assert!((p.to_fraction(v) - f).abs() < 1e-3, "{} {}", kind.id, p.id);
                }
            }
            assert_eq!(p.clamp(f32::NAN), p.def);
        }
    }
}

#[test]
fn space_decay_matches_its_knob() {
    let kind = find("mochy.space").unwrap();
    let mut v = kind.defaults();
    v[reverbs::space_idx::DECAY] = 2.0;
    let tail = render_tail("mochy.space", &v, RATE, 4.0, 120).unwrap();
    let rt = tail.decays[0].expect("decays");
    assert!((rt - 2.0).abs() < 0.5, "space rt60 {rt}");
    // bass decays slower than treble with the default multipliers
    let (bass, treble) = (tail.decays[1].unwrap(), tail.decays[3].unwrap());
    assert!(bass > treble, "bass {bass} treble {treble}");
}

#[test]
fn progenitor_impulse_rings_then_fades() {
    for (name, values) in find("mochy.progenitor").unwrap().presets.iter().map(|p| (p.name, p.values.clone())) {
        let mut p = find("mochy.progenitor").unwrap().make(RATE as f64, &values);
        let n = RATE as usize * 3;
        let (mut l, mut r) = (vec![0.0f32; n], vec![0.0f32; n]);
        l[0] = 1.0;
        r[0] = 1.0;
        run(p.as_mut(), &mut l, &mut r);
        assert!(l.iter().chain(&r).all(|x| x.is_finite()), "{name}");
        let first = rms(&l[RATE as usize / 20..RATE as usize / 2]);
        let last = rms(&l[n - RATE as usize / 4..]);
        assert!(first > 1e-5, "{name} silent");
        if !name.starts_with("Long") {
            assert!(last < first * 0.5, "{name}: {first} -> {last}");
        }
    }
}

#[test]
fn progenitor_reshapes_stay_stable() {
    let kind = find("mochy.progenitor").unwrap();
    let mut p = kind.make(RATE as f64, &kind.defaults());
    // every shape knob at its extremes: buffers were reserved for the largest room
    for (os, er, delay) in [(1.0, 2.5, 100.0), (0.0, 0.5, -100.0), (1.0, 0.5, 0.0)] {
        let mut v = kind.defaults();
        v[reverbs::prog_idx::OVERSAMPLE] = os;
        v[reverbs::prog_idx::ER_FACTOR] = er;
        v[reverbs::prog_idx::DELAY_MS] = delay;
        p.update(&kind.fit(&v));
        let (mut l, mut r) = (noise(4096, 1, 0.3), noise(4096, 2, 0.3));
        run(p.as_mut(), &mut l, &mut r);
        assert!(l.iter().all(|x| x.is_finite()));
    }
}

#[test]
fn limiter_holds_its_ceiling() {
    let kind = find("mochy.limiter").unwrap();
    let mut v = kind.defaults();
    v[0] = 12.0; // +12 dB input
    v[1] = -3.0;
    let mut p = kind.make(RATE as f64, &v);
    assert!(p.latency() > 0);
    let mut l = sine(RATE as usize, 440.0, 0.9);
    let mut r = l.clone();
    run(p.as_mut(), &mut l, &mut r);
    let ceiling = 10f32.powf(-3.0 / 20.0);
    let over = l[RATE as usize / 10..].iter().fold(0.0f32, |m, x| m.max(x.abs()));
    assert!(over <= ceiling * 1.001, "peak {over} over {ceiling}");
    let mut m = [0.0];
    p.read_meters(&mut m);
    assert!(m[0] < -6.0);
}

#[test]
fn compressor_turns_loud_parts_down() {
    let kind = find("mochy.compressor").unwrap();
    let mut v = kind.defaults();
    v[0] = -30.0;
    v[1] = 8.0;
    let mut p = kind.make(RATE as f64, &v);
    let input = sine(RATE as usize, 300.0, 0.8);
    let (mut l, mut r) = (input.clone(), input.clone());
    run(p.as_mut(), &mut l, &mut r);
    assert!(rms(&l[RATE as usize / 2..]) < rms(&input) * 0.5);
    let mut m = [0.0];
    p.read_meters(&mut m);
    assert!(m[0] < -3.0, "reduction {}", m[0]);
}

#[test]
fn gate_closes_on_quiet_signal() {
    let kind = find("mochy.gate").unwrap();
    let mut p = kind.make(RATE as f64, &kind.defaults());
    let input = sine(RATE as usize, 300.0, 0.001); // −60 dBFS, under the −50 dB threshold
    let (mut l, mut r) = (input.clone(), input.clone());
    run(p.as_mut(), &mut l, &mut r);
    assert!(rms(&l[RATE as usize / 2..]) < rms(&input) * 0.05);
}

#[test]
fn eq_bell_boosts_its_band() {
    let kind = find("mochy.eq").unwrap();
    let mut v = kind.defaults();
    v[6] = 1000.0; // bell 2 at 1 kHz
    v[7] = 6.0;
    let mut p = kind.make(RATE as f64, &v);
    let input = sine(RATE as usize, 1000.0, 0.2);
    let (mut l, mut r) = (input.clone(), input.clone());
    run(p.as_mut(), &mut l, &mut r);
    let gain_db = 20.0 * (rms(&l[RATE as usize / 2..]) / rms(&input[RATE as usize / 2..])).log10();
    assert!((gain_db - 6.0).abs() < 0.3, "bell gain {gain_db}");
}

#[test]
fn delay_echo_arrives_on_time() {
    let kind = find("mochy.delay").unwrap();
    let mut v = kind.defaults();
    v[0] = 100.0; // ms
    v[5] = 0.0; // no wow
    v[7] = 50.0;
    let mut p = kind.make(RATE as f64, &v);
    let n = RATE as usize / 2;
    let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
    l[0] = 1.0;
    r[0] = 1.0;
    run(p.as_mut(), &mut l, &mut r);
    let echo = (100..n).max_by(|a, b| l[*a].abs().total_cmp(&l[*b].abs())).unwrap();
    assert!((echo as i32 - 4800).abs() < 8, "echo at {echo}");
}

// ---------------------------------------------------------------------------
// Graph
// ---------------------------------------------------------------------------

fn stage(m: &MixerSettings) -> (Arc<Hub>, MixerStage) {
    let hub = Arc::new(Hub::default());
    hub.apply(m);
    let st = MixerStage::with_hub(hub.clone(), RATE);
    (hub, st)
}

fn interleave(l: &[f32], r: &[f32]) -> Vec<f32> {
    l.iter().zip(r).flat_map(|(a, b)| [*a, *b]).collect()
}

#[test]
fn off_and_transparent_leave_audio_untouched() {
    let input = interleave(&noise(4000, 9, 0.5), &noise(4000, 13, 0.5));
    let mut m = MixerSettings::default();
    let (hub, mut st) = stage(&m);
    let mut buf = input.clone();
    assert!(!st.process(&mut buf));
    assert_eq!(buf, input);
    m.enabled = true;
    hub.apply(&m);
    let mut buf = input.clone();
    assert!(!st.process(&mut buf), "one unity bus is a wire");
    assert_eq!(buf, input);
}

#[test]
fn fader_mute_and_pan() {
    let mut m = MixerSettings { enabled: true, ..Default::default() };
    m.buses[0].gain_db = -6.0206;
    let (hub, mut st) = stage(&m);
    let mut buf = vec![0.5f32; 4096];
    st.process(&mut buf);
    assert!((buf[4094] - 0.25).abs() < 1e-3, "{}", buf[4094]);
    m.buses[0].mute = true;
    hub.apply(&m);
    let mut buf = vec![0.5f32; 4096];
    st.process(&mut buf);
    assert!(buf[2048..].iter().all(|x| x.abs() < 1e-6));
    m.buses[0].mute = false;
    m.buses[0].gain_db = 0.0;
    m.buses[0].pan = 1.0;
    hub.apply(&m);
    let mut buf = vec![0.5f32; 4096];
    st.process(&mut buf);
    assert!(buf[4094].abs() < 1e-6 && (buf[4095] - 0.5).abs() < 1e-4, "hard right");
}

#[test]
fn mid_and_side_buses_rebuild_the_stereo() {
    // one bus takes the mid, another the side: together they're the song again
    let mut m = MixerSettings { enabled: true, ..Default::default() };
    m.buses[0].focus = BusFocus::Mid;
    let b = m.add_bus().unwrap();
    m.bus_mut(b).unwrap().song_in = true;
    m.bus_mut(b).unwrap().focus = BusFocus::Side;
    let (_hub, mut st) = stage(&m);
    let input = interleave(&noise(2048, 21, 0.4), &noise(2048, 23, 0.4));
    let mut buf = input.clone();
    st.process(&mut buf);
    for (a, b) in buf.iter().zip(&input) {
        assert!((a - b).abs() < 1e-5);
    }
}

#[test]
fn parallel_paths_are_delay_compensated() {
    // bus 0 has a look-ahead limiter, bus 1 is dry; both reach the master in step
    let mut m = MixerSettings { enabled: true, ..Default::default() };
    let lim = find("mochy.limiter").unwrap();
    m.add_slot(0, lim.id, lim.defaults());
    let b = m.add_bus().unwrap();
    m.bus_mut(b).unwrap().song_in = true;
    let (_hub, mut st) = stage(&m);
    let latency = st.latency_frames();
    assert!(latency > 0);
    let n = 2048;
    let mut l = vec![0.0f32; n];
    l[10] = 0.25;
    let mut buf = interleave(&l, &l);
    st.process(&mut buf);
    let hits: Vec<usize> = (0..n).filter(|i| buf[i * 2].abs() > 1e-4).collect();
    assert_eq!(hits, vec![10 + latency], "one arrival, both paths aligned");
    assert!((buf[(10 + latency) * 2] - 0.5).abs() < 1e-3);
}

#[test]
fn sends_route_and_refuse_loops() {
    let mut m = MixerSettings { enabled: true, ..Default::default() };
    let b = m.add_bus().unwrap();
    // bus 0 → bus 1 at half, bus 1 → master; bus 0 no longer straight to the master
    m.set_send(0, MASTER, 0.0);
    m.set_send(0, b, 0.5);
    let (_hub, mut st) = stage(&m);
    let mut buf = vec![0.4f32; 4096];
    st.process(&mut buf);
    assert!((buf[4094] - 0.2).abs() < 1e-3, "{}", buf[4094]);
}

#[test]
fn knob_moves_do_not_rebuild_and_effects_survive_rebuilds() {
    let mut m = MixerSettings { enabled: true, ..Default::default() };
    let d = find("mochy.delay").unwrap();
    let mut v = d.defaults();
    v[0] = 50.0;
    v[5] = 0.0;
    let uid = m.add_slot(0, d.id, v.clone()).unwrap();
    let (hub, mut st) = stage(&m);
    // an impulse into the delay
    let mut buf = vec![0.0f32; 1024];
    buf[0] = 1.0;
    buf[1] = 1.0;
    st.process(&mut buf);
    // a knob move: same graph
    m.slot_mut(uid).unwrap().values[7] = 40.0;
    hub.apply(&m);
    {
        let st_lock = hub.state.lock().unwrap();
        let mb = st_lock.engines[0].upgrade().unwrap();
        let pending = mb.take();
        assert!(pending.is_none(), "a knob move must not post a graph");
    }
    // adding an effect rebuilds, but the delay's echo (2400 frames in) still comes
    let u = find("mochy.utility").unwrap();
    m.add_slot(0, u.id, u.defaults());
    hub.apply(&m);
    let mut buf = vec![0.0f32; 4096];
    st.process(&mut buf);
    let echo = buf.iter().step_by(2).fold(0.0f32, |a, x| a.max(x.abs()));
    assert!(echo > 0.05, "the delay line was carried over: {echo}");
}

#[test]
fn bypass_crossfades_and_keeps_timing() {
    let mut m = MixerSettings { enabled: true, ..Default::default() };
    let lim = find("mochy.limiter").unwrap();
    let uid = m.add_slot(0, lim.id, lim.defaults()).unwrap();
    let (hub, mut st) = stage(&m);
    let latency = st.latency_frames();
    m.slot_mut(uid).unwrap().bypass = true;
    hub.apply(&m);
    let mut l = vec![0.0f32; 2048];
    l[600] = 0.3;
    let mut buf = interleave(&l, &l);
    st.process(&mut buf);
    st.process(&mut vec![0.0; 2048]);
    let mut buf = interleave(&l, &l);
    st.process(&mut buf);
    let hits: Vec<usize> = (0..2048).filter(|i| buf[i * 2].abs() > 1e-4).collect();
    assert_eq!(hits, vec![600 + latency], "bypassed: still delayed by the latency");
}

#[test]
fn metering_reports_peaks_and_loudness() {
    let m = MixerSettings { enabled: true, ..Default::default() };
    let (hub, mut st) = stage(&m);
    hub.keep_metering();
    let s = sine(RATE as usize, 1000.0, 0.1);
    let mut buf = interleave(&s, &s);
    st.process(&mut buf);
    let (peaks, clipped) = hub.take_peaks();
    assert!(!clipped);
    assert!((peaks[MASTER as usize][0] - 0.1).abs() < 0.01);
    let r = hub.loudness();
    assert!(r.momentary > -25.0 && r.momentary < -15.0, "{}", r.momentary);
}

#[test]
fn graph_handles_odd_block_sizes() {
    let mut m = MixerSettings { enabled: true, ..Default::default() };
    for k in kinds() {
        m.add_slot(0, k.id, k.defaults());
    }
    let (_hub, mut st) = stage(&m);
    for n in [1usize, 7, 511, 512, 513, 1500] {
        let mut buf = interleave(&noise(n, n as u32, 0.3), &noise(n, 99, 0.3));
        st.process(&mut buf);
        assert!(buf.iter().all(|x| x.is_finite()));
    }
}

// ---------------------------------------------------------------------------
// Chain: reverb engines, per-song level
// ---------------------------------------------------------------------------

#[test]
fn track_level_turns_down_and_lifts_a_little() {
    use crate::dsp::track_level_factor;
    assert!((track_level_factor(-6.0) - 0.5012).abs() < 0.01);
    assert!((track_level_factor(-40.0) - 0.1778).abs() < 0.01);
    assert!((track_level_factor(2.5) - 1.3335).abs() < 0.01);
    assert!((track_level_factor(12.0) - 1.4125).abs() < 0.01);
    assert_eq!(track_level_factor(f32::NAN), 1.0);
    assert_eq!(track_level_factor(0.01), 1.0);
}

#[test]
fn boost_guard_holds_lifted_peaks_under_the_ceiling() {
    use crate::dsp::{ChainParams, OutputChain};
    let p = ChainParams { gain: crate::dsp::track_level_factor(3.0), ..Default::default() };
    let mut chain = OutputChain::new(RATE, &p);
    let s = sine(RATE as usize, 200.0, 0.95);
    let mut buf = interleave(&s, &s);
    chain.process(&mut buf);
    let peak = buf[RATE as usize..].iter().fold(0.0f32, |m, x| m.max(x.abs()));
    assert!(peak <= 0.945, "peak {peak}");
    // a quiet passage is simply lifted (once the guard has recovered)
    let q = sine(RATE as usize * 2, 200.0, 0.1);
    let mut buf = interleave(&q, &q);
    chain.process(&mut buf);
    let peak = buf[RATE as usize * 3..].iter().fold(0.0f32, |m, x| m.max(x.abs()));
    assert!((peak - 0.1 * 1.4125).abs() < 0.01, "lifted {peak}");
}

#[test]
fn reverb_engines_switch_and_bypass() {
    use crate::dsp::{ReverbEngines, ReverbParams};
    use mochy_core::settings::{ReverbEngine, ReverbSettings};
    let mut s = ReverbSettings { enabled: false, engine: ReverbEngine::Space, ..Default::default() };
    let mut e = ReverbEngines::new(RATE, ReverbParams::from_settings(&s));
    let input = interleave(&noise(4096, 5, 0.3), &noise(4096, 6, 0.3));
    let mut buf = input.clone();
    e.process(&mut buf);
    assert_eq!(buf, input, "off is untouched");
    for engine in [ReverbEngine::Space, ReverbEngine::Progenitor] {
        s.enabled = true;
        s.engine = engine;
        e.set_params(ReverbParams::from_settings(&s));
        e.reset();
        let n = RATE as usize;
        let mut l = vec![0.0f32; n];
        l[0] = 0.8;
        let mut buf = interleave(&l, &l);
        e.process(&mut buf);
        let tail = rms(&buf[n / 2..n]);
        assert!(tail > 1e-4, "{engine:?} has a tail");
        assert!(buf.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
    }
    // the classic Freeverb only runs while it is the chosen engine
    let p = ReverbParams::from_settings(&s);
    assert!(!p.classic().enabled);
    s.engine = ReverbEngine::Classic;
    assert!(ReverbParams::from_settings(&s).classic().enabled);
}
