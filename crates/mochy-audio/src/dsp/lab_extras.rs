//! Audio Lab extras in the output chain: Liveprog (EEL2 scripts), 3D Sims
//! (the Stage room) and 8D audio — and the plumbing that feeds them.
//!
//! These need things the `Copy` parameter ring can't carry (a compiled
//! script, a 3 MB room), so they have their own lock-free hand-off:
//!
//! - The app calls [`apply`] with the settings (cheap, deduplicated).
//! - A worker thread (`mochy-lab-extras`) compiles scripts and builds rooms
//!   for every open output ("port"), and polls which output device is open
//!   (headphones or speakers changes how the room renders).
//! - The audio thread ([`LabExtras::process_pre`] / [`LabExtras::process_post`])
//!   picks new objects up with an atomic pointer swap, reads parameters
//!   through seqlocks of atomics, and hands retired scripts back through a
//!   trash slot the worker empties: it never locks, allocates or frees.

use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering, fence};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use mochy_core::lab_extras::{EightDSettings, LiveprogSettings};
use mochy_core::stage::{KIND_COUNT, PARAM_COUNT, StageSettings};
pub use mochy_eel2 as eel2;
use mochy_eel2::{Problem, Program, Report};

use super::eight_d::{EightD, EightDParams};
use super::stage::{StageEngine, StageParams};

/// Most knobs a script can expose to the live path.
pub const MAX_KNOBS: usize = 64;
const CHUNK: usize = 512;
const SCRIPT_FADE_SECONDS: f32 = 0.02;
const WORKER_TICK: Duration = Duration::from_millis(250);

// ---------------------------------------------------------------------------
// seqlocked parameter blocks (one writer: the hub, under its state lock)
// ---------------------------------------------------------------------------

struct SeqBlock<const N: usize> {
    seq: AtomicU32,
    values: [AtomicU32; N],
}

impl<const N: usize> SeqBlock<N> {
    fn new() -> Self {
        SeqBlock { seq: AtomicU32::new(0), values: std::array::from_fn(|_| AtomicU32::new(0)) }
    }

    fn write(&self, v: &[f32]) {
        let s = self.seq.load(Ordering::Relaxed);
        self.seq.store(s.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        for (slot, x) in self.values.iter().zip(v.iter().chain(std::iter::repeat(&0.0))) {
            slot.store(x.to_bits(), Ordering::Relaxed);
        }
        self.seq.store(s.wrapping_add(2), Ordering::Release);
    }

    /// The block if it changed since `seen` and wasn't mid-write; never waits.
    fn read_if_new(&self, seen: &mut u32, out: &mut [f32; N]) -> bool {
        let s1 = self.seq.load(Ordering::Acquire);
        if s1 == *seen || s1 & 1 == 1 {
            return false;
        }
        for (o, slot) in out.iter_mut().zip(&self.values) {
            *o = f32::from_bits(slot.load(Ordering::Relaxed));
        }
        fence(Ordering::Acquire);
        if self.seq.load(Ordering::Relaxed) != s1 {
            return false;
        }
        *seen = s1;
        true
    }
}

// ---------------------------------------------------------------------------
// ports: one per open output chain
// ---------------------------------------------------------------------------

/// A compiled script (or `None`: stop the old one) for one port.
struct Compiled {
    program: Option<Program>,
    /// Knob block sequence the values were compiled with.
    knob_seq: u32,
}

struct Port {
    rate: u32,
    stage_in: AtomicPtr<StageEngine>,
    stage_built: AtomicBool,
    prog_in: AtomicPtr<Compiled>,
    prog_trash: AtomicPtr<Compiled>,
    prog_gen: AtomicU64,
}

impl Port {
    fn new(rate: u32) -> Self {
        Port {
            rate,
            stage_in: AtomicPtr::new(std::ptr::null_mut()),
            stage_built: AtomicBool::new(false),
            prog_in: AtomicPtr::new(std::ptr::null_mut()),
            prog_trash: AtomicPtr::new(std::ptr::null_mut()),
            prog_gen: AtomicU64::new(0),
        }
    }

    /// Worker side: frees what the audio thread retired.
    fn collect(&self) {
        let p = self.prog_trash.swap(std::ptr::null_mut(), Ordering::AcqRel);
        if !p.is_null() {
            // SAFETY: only Box::into_raw pointers go into the slots, and the swap took ownership.
            drop(unsafe { Box::from_raw(p) });
        }
    }

    /// Worker side: offers a new script, freeing one the audio thread never took.
    fn offer(&self, c: Compiled) {
        let old = self.prog_in.swap(Box::into_raw(Box::new(c)), Ordering::AcqRel);
        if !old.is_null() {
            drop(unsafe { Box::from_raw(old) });
        }
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        for slot in [&self.prog_in, &self.prog_trash] {
            let p = slot.swap(std::ptr::null_mut(), Ordering::AcqRel);
            if !p.is_null() {
                drop(unsafe { Box::from_raw(p) });
            }
        }
        let s = self.stage_in.swap(std::ptr::null_mut(), Ordering::AcqRel);
        if !s.is_null() {
            drop(unsafe { Box::from_raw(s) });
        }
    }
}

// ---------------------------------------------------------------------------
// the hub
// ---------------------------------------------------------------------------

/// What the editor shows about the running script.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LiveprogStatus {
    /// A script is applied, switched on and built.
    pub running: bool,
    /// The applied script didn't build: EEL's message.
    pub error: Option<String>,
    /// It stopped itself while playing.
    pub problem: Option<Problem>,
}

#[derive(Default)]
struct HubState {
    stage: Option<StageSettings>,
    eight_d: Option<EightDSettings>,
    liveprog: Option<LiveprogSettings>,
    /// Parsed knobs of the applied script.
    knobs: Vec<mochy_eel2::Knob>,
    has_slider: bool,
    values: Vec<f32>,
    device: Option<String>,
    last_stage_params: Option<Vec<f32>>,
    error: Option<String>,
}

pub(crate) struct Hub {
    state: Mutex<HubState>,
    ports: Mutex<Vec<Weak<Port>>>,
    jobs: Mutex<Option<Sender<()>>>,
    stage: SeqBlock<PARAM_COUNT>,
    eight_d: SeqBlock<4>,
    knobs: SeqBlock<MAX_KNOBS>,
    stage_wanted: AtomicBool,
    liveprog_on: AtomicBool,
    prog_gen: AtomicU64,
    levels: [AtomicU32; KIND_COUNT],
    phase: AtomicU32,
    report: Arc<Report>,
}

impl Hub {
    fn new() -> Self {
        Hub {
            state: Mutex::new(HubState::default()),
            ports: Mutex::new(Vec::new()),
            jobs: Mutex::new(None),
            stage: SeqBlock::new(),
            eight_d: SeqBlock::new(),
            knobs: SeqBlock::new(),
            stage_wanted: AtomicBool::new(false),
            liveprog_on: AtomicBool::new(false),
            prog_gen: AtomicU64::new(0),
            levels: std::array::from_fn(|_| AtomicU32::new(0)),
            phase: AtomicU32::new(0),
            report: Report::new(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HubState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn apply(&self, stage: &StageSettings, eight_d: &EightDSettings, liveprog: &LiveprogSettings) {
        let mut st = self.lock();
        let mut wake = false;
        if st.stage.as_ref() != Some(stage) {
            st.stage = Some(stage.clone());
            self.stage_wanted.store(stage.enabled, Ordering::Release);
            self.publish_stage(&mut st);
            wake |= stage.enabled;
        }
        if st.eight_d.as_ref() != Some(eight_d) {
            st.eight_d = Some(eight_d.clone());
            let p = EightDParams::from_settings(eight_d);
            self.eight_d.write(&[if p.enabled { 1.0 } else { 0.0 }, p.rotation_speed_hz, p.depth, p.reverb_level]);
        }
        if st.liveprog.as_ref() != Some(liveprog) {
            let script_changed = st.liveprog.as_ref().is_none_or(|l| l.script != liveprog.script);
            if script_changed {
                let info = mochy_eel2::parse(&liveprog.script);
                st.knobs = info.knobs.into_iter().take(MAX_KNOBS).collect();
                st.has_slider = info.has_slider;
                st.error = None;
                self.report.resume();
                let _ = self.report.take_console();
            }
            let values: Vec<f32> =
                st.knobs.iter().map(|k| k.snap(liveprog.value_of(&k.variable).unwrap_or(k.default))).collect();
            let values_changed = values != st.values;
            st.values = values;
            if values_changed || script_changed {
                self.knobs.write(&st.values);
            }
            // without @slider a script only takes new knob values from @init: build it again
            if script_changed || (values_changed && !st.has_slider) {
                self.prog_gen.fetch_add(1, Ordering::AcqRel);
                wake = true;
            }
            self.liveprog_on.store(liveprog.enabled && !liveprog.script.trim().is_empty(), Ordering::Release);
            st.liveprog = Some(liveprog.clone());
        }
        drop(st);
        if wake {
            self.wake();
        }
    }

    fn publish_stage(&self, st: &mut HubState) {
        let Some(stage) = st.stage.as_ref() else { return };
        let speaker = st.device.as_deref().is_some_and(|d| stage.is_speaker(d));
        let params = stage.to_params(speaker).to_vec();
        if st.last_stage_params.as_ref() != Some(&params) {
            self.stage.write(&params);
            st.last_stage_params = Some(params);
        }
    }

    fn register(&self, rate: u32) -> Arc<Port> {
        let port = Arc::new(Port::new(rate));
        if let Ok(mut ports) = self.ports.lock() {
            ports.retain(|w| w.strong_count() > 0);
            ports.push(Arc::downgrade(&port));
        }
        if self.stage_wanted.load(Ordering::Acquire) || self.lock().liveprog.as_ref().is_some_and(|l| !l.script.trim().is_empty()) {
            self.wake();
        }
        port
    }

    fn wake(&self) {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tx) = jobs.as_ref()
            && tx.send(()).is_ok()
        {
            return;
        }
        let (tx, rx) = channel();
        let _ = tx.send(());
        if let Some(hub) = HUB.get().cloned()
            && std::ptr::eq(Arc::as_ptr(&hub), self)
            && std::thread::Builder::new().name("mochy-lab-extras".into()).spawn(move || worker(hub, rx)).is_ok()
        {
            *jobs = Some(tx);
        }
    }

    /// One pass of the worker: device, rooms, scripts, trash.
    fn service(&self, device: Option<String>) {
        {
            let mut st = self.lock();
            if st.device != device {
                st.device = device;
                self.publish_stage(&mut st);
            }
        }
        let ports: Vec<Arc<Port>> = match self.ports.lock() {
            Ok(mut p) => {
                p.retain(|w| w.strong_count() > 0);
                p.iter().filter_map(Weak::upgrade).collect()
            }
            Err(_) => return,
        };
        let generation = self.prog_gen.load(Ordering::Acquire);
        for port in &ports {
            port.collect();
            if self.stage_wanted.load(Ordering::Acquire) && !port.stage_built.load(Ordering::Acquire) {
                let engine = Box::new(StageEngine::new(port.rate));
                let old = port.stage_in.swap(Box::into_raw(engine), Ordering::AcqRel);
                if !old.is_null() {
                    drop(unsafe { Box::from_raw(old) });
                }
                port.stage_built.store(true, Ordering::Release);
            }
            if port.prog_gen.load(Ordering::Acquire) != generation {
                let (script, vars, values, knob_seq) = {
                    let st = self.lock();
                    let script = st.liveprog.as_ref().map(|l| l.script.clone()).unwrap_or_default();
                    let vars: Vec<String> = st.knobs.iter().map(|k| k.variable.clone()).collect();
                    (script, vars, st.values.clone(), self.knobs.seq.load(Ordering::Acquire))
                };
                let program = if script.trim().is_empty() {
                    None
                } else {
                    match Program::compile(&script, &vars, &values, port.rate as f64, self.report.clone()) {
                        Ok(p) => {
                            self.lock().error = None;
                            Some(p)
                        }
                        Err(e) => {
                            self.lock().error = Some(e.to_string());
                            None
                        }
                    }
                };
                port.offer(Compiled { program, knob_seq });
                port.prog_gen.store(generation, Ordering::Release);
            }
        }
    }

    fn status(&self) -> LiveprogStatus {
        let st = self.lock();
        let applied = st.liveprog.as_ref().is_some_and(|l| l.enabled && !l.script.trim().is_empty());
        LiveprogStatus { running: applied && st.error.is_none(), error: st.error.clone(), problem: self.report.problem() }
    }
}

fn worker(hub: Arc<Hub>, rx: Receiver<()>) {
    loop {
        match rx.recv_timeout(WORKER_TICK) {
            Ok(()) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        while rx.try_recv().is_ok() {}
        let device = crate::output_info::current_output().map(|o| o.device);
        hub.service(device);
    }
}

static HUB: OnceLock<Arc<Hub>> = OnceLock::new();

fn hub() -> &'static Arc<Hub> {
    HUB.get_or_init(|| Arc::new(Hub::new()))
}

// ---------------------------------------------------------------------------
// public API for the app
// ---------------------------------------------------------------------------

/// Push the 3D Sims / 8D / Liveprog settings (startup and on change; cheap when nothing changed).
pub fn apply(stage: &StageSettings, eight_d: &EightDSettings, liveprog: &LiveprogSettings) {
    hub().apply(stage, eight_d, liveprog);
}

/// How loud each part in the room is right now, 0..1 (Vocal, Center, Left, Right, Ambience, Sub).
pub fn stage_levels() -> [f32; KIND_COUNT] {
    std::array::from_fn(|i| f32::from_bits(hub().levels[i].load(Ordering::Relaxed)))
}

/// Where the 8D rotation is, 0..1 of a turn.
pub fn eight_d_phase() -> f32 {
    f32::from_bits(hub().phase.load(Ordering::Relaxed))
}

pub fn liveprog_status() -> LiveprogStatus {
    hub().status()
}

/// Everything the script printed since the last call.
pub fn liveprog_take_console() -> String {
    hub().report.take_console()
}

/// Lets a script that paused itself (too slow) run again.
pub fn liveprog_resume() {
    hub().report.resume();
}

// ---------------------------------------------------------------------------
// the audio-thread side
// ---------------------------------------------------------------------------

/// The extras inside one [`super::OutputChain`]. Built off the audio thread.
pub(crate) struct LabExtras {
    hub: Arc<Hub>,
    port: Arc<Port>,
    stage: Option<Box<StageEngine>>,
    stage_seen: u32,
    stage_params: StageParams,
    stage_idle: bool,
    eight_d: EightD,
    eight_seen: u32,
    eight_vals: [f32; 4],
    // liveprog
    current: *mut Compiled,
    fading_out: *mut Compiled,
    fade: f32,
    fade_step: f32,
    wet: f32,
    knob_seen: u32,
    knob_vals: [f32; MAX_KNOBS],
    dry: Vec<f32>,
    old: Vec<f32>,
}

// SAFETY: the raw pointers are owned boxes moved between threads only through the port's atomics.
unsafe impl Send for LabExtras {}

impl LabExtras {
    pub(crate) fn new(sample_rate: u32) -> Self {
        Self::with_hub(hub().clone(), sample_rate)
    }

    fn with_hub(hub: Arc<Hub>, sample_rate: u32) -> Self {
        let port = hub.register(sample_rate);
        let mut eight_vals = [0.0; 4];
        let mut eight_seen = 0;
        hub.eight_d.read_if_new(&mut eight_seen, &mut eight_vals);
        let p = eight_params(&eight_vals);
        LabExtras {
            port,
            stage: None,
            stage_seen: 0,
            stage_params: [0.0; PARAM_COUNT],
            stage_idle: true,
            eight_d: EightD::new(sample_rate, p),
            eight_seen,
            eight_vals,
            current: std::ptr::null_mut(),
            fading_out: std::ptr::null_mut(),
            fade: 1.0,
            fade_step: 1.0 / (sample_rate.max(1) as f32 * SCRIPT_FADE_SECONDS),
            wet: 0.0,
            knob_seen: 0,
            knob_vals: [0.0; MAX_KNOBS],
            dry: vec![0.0; CHUNK * 2],
            old: vec![0.0; CHUNK * 2],
            hub,
        }
    }

    /// True while the room is playing (Spatial's crossfeed / virtual speakers stand aside then).
    pub(crate) fn stage_active(&self) -> bool {
        self.stage.is_some() && !self.stage_idle
    }

    /// Seek / new track.
    pub(crate) fn reset(&mut self) {
        if let Some(s) = self.stage.as_mut() {
            s.clear();
        }
        self.eight_d.reset();
    }

    /// Liveprog, then the room. Stereo interleaved, in place.
    pub(crate) fn process_pre(&mut self, buf: &mut [f32]) {
        self.liveprog(buf);
        self.stage(buf);
    }

    /// 8D, after the rest of the chain (Android runs it last too).
    pub(crate) fn process_post(&mut self, buf: &mut [f32]) {
        if self.hub.eight_d.read_if_new(&mut self.eight_seen, &mut self.eight_vals) {
            self.eight_d.set_params(eight_params(&self.eight_vals));
        }
        if self.eight_d.is_bypassed() {
            return;
        }
        self.eight_d.process(buf);
        self.hub.phase.store(self.eight_d.phase().to_bits(), Ordering::Relaxed);
    }

    fn stage(&mut self, buf: &mut [f32]) {
        if self.stage.is_none() {
            let p = self.port.stage_in.swap(std::ptr::null_mut(), Ordering::AcqRel);
            if p.is_null() {
                return;
            }
            // SAFETY: the worker put a Box::into_raw pointer there; the swap made it ours.
            let mut engine = unsafe { Box::from_raw(p) };
            self.stage_seen = 0;
            if self.hub.stage.read_if_new(&mut self.stage_seen, &mut self.stage_params) {
                engine.set_params(&self.stage_params);
            }
            self.stage = Some(engine);
        }
        let Some(engine) = self.stage.as_mut() else { return };
        if self.hub.stage.read_if_new(&mut self.stage_seen, &mut self.stage_params) {
            engine.set_params(&self.stage_params);
        }
        if self.stage_idle && !engine.wants() {
            return;
        }
        self.stage_idle = engine.process(buf);
        let levels = engine.levels();
        for (slot, l) in self.hub.levels.iter().zip(levels) {
            slot.store(if self.stage_idle { 0f32 } else { l }.to_bits(), Ordering::Relaxed);
        }
    }

    fn liveprog(&mut self, buf: &mut [f32]) {
        // a new script: swap it in (crossfading from the old one) once the trash slot is free
        if self.fading_out.is_null() && self.port.prog_trash.load(Ordering::Acquire).is_null() {
            let incoming = self.port.prog_in.swap(std::ptr::null_mut(), Ordering::AcqRel);
            if !incoming.is_null() {
                // SAFETY: owned box pointer from the worker.
                let knob_seq = unsafe { (*incoming).knob_seq };
                self.knob_seen = knob_seq;
                self.fading_out = self.current;
                self.current = incoming;
                self.fade = if self.fading_out.is_null() { 1.0 } else { 0.0 };
            }
        }
        // new knob values for a script that works them out live
        if !self.current.is_null() && self.hub.knobs.read_if_new(&mut self.knob_seen, &mut self.knob_vals) {
            // SAFETY: `current` is owned by this struct.
            if let Some(p) = unsafe { (*self.current).program.as_mut() }
                && p.has_slider()
            {
                p.set_values(&self.knob_vals);
            }
        }
        let has_program = !self.current.is_null() && unsafe { (*self.current).program.is_some() };
        let has_old = !self.fading_out.is_null() && unsafe { (*self.fading_out).program.is_some() };
        let target = if self.hub.liveprog_on.load(Ordering::Acquire) && (has_program || has_old) { 1.0 } else { 0.0 };
        if target == 0.0 && self.wet == 0.0 {
            self.finish_fade_if_idle();
            return;
        }
        let wet_step = self.fade_step;
        for chunk in buf.chunks_mut(CHUNK * 2) {
            let n = chunk.len();
            self.dry[..n].copy_from_slice(chunk);
            if !self.fading_out.is_null() {
                self.old[..n].copy_from_slice(chunk);
                if let Some(p) = unsafe { (*self.fading_out).program.as_mut() } {
                    p.process(&mut self.old[..n]);
                }
            }
            if let Some(p) = unsafe { self.current.as_mut() }.and_then(|c| c.program.as_mut()) {
                p.process(chunk);
            }
            for i in (0..n).step_by(2) {
                let (mut l, mut r) = (chunk[i], chunk[i + 1]);
                if !self.fading_out.is_null() {
                    self.fade = (self.fade + self.fade_step).min(1.0);
                    l = self.old[i] + (l - self.old[i]) * self.fade;
                    r = self.old[i + 1] + (r - self.old[i + 1]) * self.fade;
                }
                self.wet = if self.wet < target { (self.wet + wet_step).min(target) } else { (self.wet - wet_step).max(target) };
                chunk[i] = self.dry[i] + (l - self.dry[i]) * self.wet;
                chunk[i + 1] = self.dry[i + 1] + (r - self.dry[i + 1]) * self.wet;
            }
            if !self.fading_out.is_null() && self.fade >= 1.0 {
                self.retire_old();
            }
        }
    }

    fn finish_fade_if_idle(&mut self) {
        if !self.fading_out.is_null() {
            self.fade = 1.0;
            self.retire_old();
        }
    }

    fn retire_old(&mut self) {
        // the worker frees it; the slot was checked empty before the swap, and only this thread fills it
        if self
            .port
            .prog_trash
            .compare_exchange(std::ptr::null_mut(), self.fading_out, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            self.fading_out = std::ptr::null_mut();
        }
    }
}

impl Drop for LabExtras {
    // runs when the output stream is torn down, not on the real-time path
    fn drop(&mut self) {
        for p in [self.current, self.fading_out] {
            if !p.is_null() {
                drop(unsafe { Box::from_raw(p) });
            }
        }
    }
}

fn eight_params(v: &[f32; 4]) -> EightDParams {
    EightDParams { enabled: v[0] > 0.5, rotation_speed_hz: v[1], depth: v[2], reverb_level: v[3] }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAIN: &str = "dB:0<-30,15,1>Volume\n@init\ngain = 10^(dB/20);\n@slider\ngain = 10^(dB/20);\n@sample\nspl0 *= gain;\nspl1 *= gain;\n";
    const HALF_NO_SLIDER: &str = "g:0.5<0,1,0.01>Gain\n@init\ng = 0.5;\n@sample\nspl0 *= g;\nspl1 *= g;\n";

    fn setup() -> (Arc<Hub>, LabExtras) {
        let hub = Arc::new(Hub::new());
        let ex = LabExtras::with_hub(hub.clone(), 48_000);
        (hub, ex)
    }

    fn run(ex: &mut LabExtras, frames: usize, value: f32) -> Vec<f32> {
        let mut buf = vec![value; frames * 2];
        ex.process_pre(&mut buf);
        ex.process_post(&mut buf);
        buf
    }

    #[test]
    fn seqblock_round_trips_and_reports_changes_once() {
        let b = SeqBlock::<4>::new();
        let mut seen = 0;
        let mut out = [0.0; 4];
        assert!(!b.read_if_new(&mut seen, &mut out));
        b.write(&[1.0, 2.0, 3.0]);
        assert!(b.read_if_new(&mut seen, &mut out));
        assert_eq!(out, [1.0, 2.0, 3.0, 0.0]);
        assert!(!b.read_if_new(&mut seen, &mut out));
    }

    #[test]
    fn nothing_on_passes_through() {
        let (hub, mut ex) = setup();
        hub.apply(&StageSettings::default(), &EightDSettings::default(), &LiveprogSettings::default());
        hub.service(None);
        let out = run(&mut ex, 1_000, 0.25);
        assert!(out.iter().all(|s| *s == 0.25));
        assert!(!ex.stage_active());
    }

    #[test]
    fn liveprog_script_runs_follows_knobs_and_turns_off() {
        let (hub, mut ex) = setup();
        let mut lp = LiveprogSettings { enabled: true, name: "gain".into(), script: GAIN.into(), values: vec![] };
        lp.set_value("dB", -6.0);
        hub.apply(&StageSettings::default(), &EightDSettings::default(), &lp);
        hub.service(None);
        assert!(hub.status().running, "{:?}", hub.status());
        let out = run(&mut ex, 4_800, 1.0);
        assert!((out[out.len() - 2] - 0.501_187).abs() < 1e-3, "{}", out[out.len() - 2]);
        // a live knob (the script has @slider): no rebuild, the new value lands at once
        let generation = hub.prog_gen.load(Ordering::Relaxed);
        lp.set_value("dB", 0.0);
        hub.apply(&StageSettings::default(), &EightDSettings::default(), &lp);
        assert_eq!(hub.prog_gen.load(Ordering::Relaxed), generation);
        let out = run(&mut ex, 512, 1.0);
        assert!((out[out.len() - 2] - 1.0).abs() < 1e-3);
        // switched off: glides back to the dry song
        lp.enabled = false;
        hub.apply(&StageSettings::default(), &EightDSettings::default(), &lp);
        lp.set_value("dB", -20.0);
        hub.apply(&StageSettings::default(), &EightDSettings::default(), &lp);
        let out = run(&mut ex, 4_800, 1.0);
        assert!((out[out.len() - 2] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn knob_without_slider_rebuilds_and_crossfades() {
        let (hub, mut ex) = setup();
        let mut lp = LiveprogSettings { enabled: true, script: HALF_NO_SLIDER.into(), ..Default::default() };
        hub.apply(&StageSettings::default(), &EightDSettings::default(), &lp);
        hub.service(None);
        let out = run(&mut ex, 4_800, 1.0);
        assert!((out[out.len() - 2] - 0.5).abs() < 1e-4);
        lp.set_value("g", 0.25);
        hub.apply(&StageSettings::default(), &EightDSettings::default(), &lp);
        hub.service(None);
        let out = run(&mut ex, 4_800, 1.0);
        // smooth from 0.5 to 0.25, no jump
        let max_step = out.windows(3).map(|w| (w[2] - w[0]).abs()).fold(0.0f32, f32::max);
        assert!(max_step < 0.01, "{max_step}");
        assert!((out[out.len() - 2] - 0.25).abs() < 1e-4);
        // the old script went to the trash, and the worker frees it
        hub.service(None);
        assert!(ex.port.prog_trash.load(Ordering::Acquire).is_null());
    }

    #[test]
    fn a_broken_script_reports_and_stays_dry() {
        let (hub, mut ex) = setup();
        let lp = LiveprogSettings { enabled: true, script: "@sample\nspl0 = (;\n".into(), ..Default::default() };
        hub.apply(&StageSettings::default(), &EightDSettings::default(), &lp);
        hub.service(None);
        let st = hub.status();
        assert!(!st.running && st.error.is_some(), "{st:?}");
        let out = run(&mut ex, 1_000, 0.3);
        assert!(out.iter().all(|s| *s == 0.3));
    }

    #[test]
    fn stage_is_built_by_the_worker_and_follows_the_output() {
        let (hub, mut ex) = setup();
        let stage = StageSettings { enabled: true, ..StageSettings::default() };
        hub.apply(&stage, &EightDSettings::default(), &LiveprogSettings::default());
        // nothing built until the worker runs: the song passes through
        let out = run(&mut ex, 256, 0.1);
        assert!(out.iter().all(|s| *s == 0.1));
        hub.service(Some("Headphones (USB)".into()));
        let mut buf: Vec<f32> = (0..48_000).flat_map(|i| {
            let x = 0.3 * (i as f32 * 0.05).sin();
            [x, x]
        }).collect();
        ex.process_pre(&mut buf);
        assert!(ex.stage_active());
        assert!(buf.iter().all(|s| s.is_finite()));
        assert!(stage_levels_of(&hub).iter().any(|l| *l > 0.0));
        // a speaker output with "Off on speakers" stops the room
        let off = StageSettings { on_speakers: mochy_core::stage::StageSpeakers::Off, ..stage };
        hub.apply(&off, &EightDSettings::default(), &LiveprogSettings::default());
        hub.service(Some("LG TV (HDMI)".into()));
        let mut buf = vec![0.2f32; 9_600 * 2];
        ex.process_pre(&mut buf);
        assert!(!ex.stage_active());
        assert!((buf[buf.len() - 1] - 0.2).abs() < 1e-6);
    }

    fn stage_levels_of(hub: &Hub) -> [f32; KIND_COUNT] {
        std::array::from_fn(|i| f32::from_bits(hub.levels[i].load(Ordering::Relaxed)))
    }

    #[test]
    fn eight_d_moves_the_song() {
        let (hub, mut ex) = setup();
        let e = EightDSettings { enabled: true, rotation_speed_hz: 0.5, depth: 1.0, reverb_level: 0.0 };
        hub.apply(&StageSettings::default(), &e, &LiveprogSettings::default());
        let out = run(&mut ex, 24_000, 0.5);
        let (l, r) = (out[out.len() - 2], out[out.len() - 1]);
        assert!(r > 0.45 && l < 0.05, "{l} {r}");
    }
}
