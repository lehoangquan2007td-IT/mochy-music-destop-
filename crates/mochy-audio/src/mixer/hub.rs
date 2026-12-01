//! The mix as the UI last set it, shared by every output chain (port of
//! Android `fx/model.{h,cpp}`): bus faders, sends, effect knobs and bypass
//! live in atomics the audio thread reads without locking; a change of
//! shape (buses, routing, effects added or moved) builds a new graph off the
//! audio thread and hands it over through a lock-free mailbox.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::Instant;

use mochy_core::mixer::{BusFocus, MASTER, MAX_BUSES, MixerSettings};

use super::graph::Graph;
use super::meter::{NONE, Reading};
use super::plugin::{self, KindInfo};

pub const MAX_METERS: usize = 8;
const PEAKS: usize = (MAX_BUSES + 1) * 2;

#[inline]
pub(crate) fn load_f(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Ordering::Relaxed))
}

#[inline]
pub(crate) fn store_f(a: &AtomicU32, v: f32) {
    a.store(v.to_bits(), Ordering::Relaxed);
}

/// Keeps the larger of two non-negative floats (their bit patterns order the same way).
#[inline]
pub(crate) fn max_f(a: &AtomicU32, v: f32) {
    if v.is_finite() && v > 0.0 {
        a.fetch_max(v.to_bits(), Ordering::Relaxed);
    }
}

/// One effect slot's knobs and readings, shared by the UI and every engine's copy.
pub struct SlotControl {
    pub uid: u64,
    values: Box<[AtomicU32]>,
    pub(crate) version: AtomicU32,
    pub(crate) bypass: AtomicBool,
    pub(crate) meters: [AtomicU32; MAX_METERS],
    pub(crate) peak: AtomicU32,
}

impl SlotControl {
    fn new(uid: u64, values: &[f32]) -> Self {
        SlotControl {
            uid,
            values: values.iter().map(|v| AtomicU32::new(v.to_bits())).collect(),
            version: AtomicU32::new(1),
            bypass: AtomicBool::new(false),
            meters: Default::default(),
            peak: AtomicU32::new(0),
        }
    }

    pub fn count(&self) -> usize {
        self.values.len()
    }

    #[inline]
    pub(crate) fn value(&self, i: usize) -> f32 {
        load_f(&self.values[i])
    }

    fn set(&self, values: &[f32]) {
        let mut changed = false;
        for (a, v) in self.values.iter().zip(values) {
            if load_f(a) != *v {
                store_f(a, *v);
                changed = true;
            }
        }
        if changed {
            self.version.fetch_add(1, Ordering::Release);
        }
    }
}

#[derive(Default)]
pub(crate) struct BusControl {
    pub gain_db: AtomicU32,
    pub pan: AtomicU32,
    pub mute: AtomicBool,
    pub solo: AtomicBool,
}

/// The parts of the mix only a rebuild can change.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Spec {
    pub enabled: bool,
    pub buses: Vec<BusSpec>,
    pub master: BusSpec,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct BusSpec {
    pub id: u8,
    pub song_in: bool,
    pub focus: BusFocus,
    /// A bit per destination bus id, bit [`MASTER`] for the master.
    pub sends: u32,
    pub slots: Vec<SlotSpec>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SlotSpec {
    pub uid: u64,
    pub kind: &'static str,
}

/// A slot the builder already made a processor for, so the next graph can
/// take it over instead of starting cold.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LiveSlot {
    pub uid: u64,
    pub latency: usize,
}

/// One output chain's inbox: the next graph (single producer / single
/// consumer by atomic swap), and the old graphs the audio thread put down.
pub(crate) struct Mailbox {
    pub rate: u32,
    pending: AtomicPtr<Graph>,
    pub trash: Mutex<rtrb::Consumer<Box<Graph>>>,
    pub live: Mutex<Vec<LiveSlot>>,
}

impl Mailbox {
    pub fn new(rate: u32, trash: rtrb::Consumer<Box<Graph>>) -> Self {
        Mailbox { rate, pending: AtomicPtr::new(std::ptr::null_mut()), trash: Mutex::new(trash), live: Mutex::new(Vec::new()) }
    }

    /// Audio thread: the graph waiting to go live, if any.
    #[inline]
    pub fn take(&self) -> Option<Box<Graph>> {
        let p = self.pending.swap(std::ptr::null_mut(), Ordering::AcqRel);
        // SAFETY: every non-null pointer stored here came from Box::into_raw and
        // the swap hands it to exactly one taker.
        if p.is_null() { None } else { Some(unsafe { Box::from_raw(p) }) }
    }

    /// Builder: hands a graph over, getting back one that wasn't taken yet.
    pub fn post(&self, g: Box<Graph>) -> Option<Box<Graph>> {
        let p = self.pending.swap(Box::into_raw(g), Ordering::AcqRel);
        // SAFETY: as in `take`.
        if p.is_null() { None } else { Some(unsafe { Box::from_raw(p) }) }
    }

    /// Frees what the audio thread put down.
    pub fn collect(&self) {
        if let Ok(mut t) = self.trash.lock() {
            while t.pop().is_ok() {}
        }
    }
}

impl Drop for Mailbox {
    fn drop(&mut self) {
        drop(self.take());
    }
}

pub(crate) struct HubState {
    pub spec: Spec,
    pub controls: HashMap<u64, Arc<SlotControl>>,
    pub engines: Vec<Weak<Mailbox>>,
}

pub struct Hub {
    pub(crate) bus: [BusControl; MAX_BUSES + 1],
    /// Post-fader send levels 0..1, from a mix bus to a bus or the master.
    pub(crate) send: [[AtomicU32; MAX_BUSES + 1]; MAX_BUSES],
    pub(crate) peaks: [AtomicU32; PEAKS],
    pub(crate) clipped: AtomicBool,
    pub(crate) loudness: [AtomicU32; 5],
    pub(crate) loudness_reset: AtomicU32,
    meter_until_ms: AtomicU64,
    start: Instant,
    pub(crate) state: Mutex<HubState>,
}

impl Default for Hub {
    fn default() -> Self {
        let hub = Hub {
            bus: Default::default(),
            send: Default::default(),
            peaks: std::array::from_fn(|_| AtomicU32::new(0)),
            clipped: AtomicBool::new(false),
            loudness: Default::default(),
            loudness_reset: AtomicU32::new(0),
            meter_until_ms: AtomicU64::new(0),
            start: Instant::now(),
            state: Mutex::new(HubState { spec: Spec::default(), controls: HashMap::new(), engines: Vec::new() }),
        };
        for l in &hub.loudness {
            store_f(l, NONE);
        }
        hub
    }
}

static HUB: LazyLock<Arc<Hub>> = LazyLock::new(|| Arc::new(Hub::default()));

/// The app's mixer, shared by every output the engine opens.
pub fn hub() -> &'static Arc<Hub> {
    &HUB
}

fn shape_of(m: &MixerSettings) -> Spec {
    let bus = |b: &mochy_core::mixer::MixBus, master: bool| BusSpec {
        id: if master { MASTER } else { b.id },
        song_in: !master && b.song_in,
        focus: if master { BusFocus::All } else { b.focus },
        sends: if master { 0 } else { b.send_mask() },
        slots: b.slots.iter().filter_map(|s| plugin::find(&s.kind).map(|k| SlotSpec { uid: s.uid, kind: k.id })).collect(),
    };
    Spec {
        enabled: m.enabled,
        buses: m.buses.iter().filter(|b| (b.id as usize) < MAX_BUSES).map(|b| bus(b, false)).collect(),
        master: bus(&m.master, true),
    }
}

impl Hub {
    /// Pushes the UI's mix: knobs and faders at once, a new graph only when
    /// the shape changed. Cheap enough to call on every drag frame.
    pub fn apply(&self, m: &MixerSettings) {
        let mut m = m.clone();
        m.sanitize();
        for b in m.all() {
            let c = &self.bus[(b.id as usize).min(MAX_BUSES)];
            store_f(&c.gain_db, b.gain_db);
            store_f(&c.pan, b.pan);
            c.mute.store(b.mute, Ordering::Relaxed);
            c.solo.store(b.solo && !b.is_master(), Ordering::Relaxed);
        }
        for (from, row) in self.send.iter().enumerate() {
            let bus = m.buses.iter().find(|b| b.id as usize == from);
            for (to, s) in row.iter().enumerate() {
                store_f(s, bus.map_or(0.0, |b| b.send(to as u8)));
            }
        }
        let Ok(mut st) = self.state.lock() else { return };
        for b in m.all() {
            for s in &b.slots {
                let Some(kind) = plugin::find(&s.kind) else { continue };
                let values = kind.fit(&s.values);
                let control = st.controls.entry(s.uid).or_insert_with(|| Arc::new(SlotControl::new(s.uid, &values)));
                if control.count() != values.len() {
                    *control = Arc::new(SlotControl::new(s.uid, &values));
                }
                control.set(&values);
                control.bypass.store(s.bypass, Ordering::Relaxed);
            }
        }
        let spec = shape_of(&m);
        if spec != st.spec {
            st.spec = spec;
            // controls for slots that left the mix go once nothing points at them
            let used: Vec<u64> = st.spec.buses.iter().chain(std::iter::once(&st.spec.master)).flat_map(|b| b.slots.iter().map(|s| s.uid)).collect();
            st.controls.retain(|uid, _| used.contains(uid));
            st.engines.retain(|w| w.strong_count() > 0);
            let engines: Vec<Arc<Mailbox>> = st.engines.iter().filter_map(Weak::upgrade).collect();
            for mb in engines {
                self.rebuild(&st, &mb);
            }
        }
        for mb in st.engines.iter().filter_map(Weak::upgrade) {
            mb.collect();
        }
    }

    pub(crate) fn control(st: &HubState, uid: u64) -> Option<Arc<SlotControl>> {
        st.controls.get(&uid).cloned()
    }

    /// Builds a graph for `mb` and posts it; a stale one that never went live
    /// gives its processors to the new one.
    fn rebuild(&self, st: &HubState, mb: &Mailbox) {
        let mut fresh = Graph::build(self, st, mb, false);
        if let Some(mut stale) = mb.take_stale() {
            fresh.take_instances_from(&mut stale);
        }
        *mb.live.lock().unwrap_or_else(|e| e.into_inner()) = fresh.live_slots();
        if let Some(mut stale) = mb.post(fresh) {
            // raced with nothing (the builder is the only poster), but stay safe
            stale.clear_instances();
        }
    }

    /// Registers an output chain; returns its first graph, built right here so
    /// the song starts with its effects instead of a dry moment.
    pub(crate) fn attach(&self, mb: &Arc<Mailbox>) -> Box<Graph> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.engines.retain(|w| w.strong_count() > 0);
        st.engines.push(Arc::downgrade(mb));
        let g = Graph::build(self, &st, mb, true);
        *mb.live.lock().unwrap_or_else(|e| e.into_inner()) = g.live_slots();
        g
    }

    /// Whether the mixer is switched on (whatever is attached).
    pub fn enabled(&self) -> bool {
        self.state.lock().map(|s| s.spec.enabled).unwrap_or(false)
    }

    /// Peaks and loudness are only worked out while someone looks: call
    /// every frame the meters are on screen.
    pub fn keep_metering(&self) {
        let now = self.start.elapsed().as_millis() as u64;
        self.meter_until_ms.store(now + 600, Ordering::Relaxed);
    }

    #[inline]
    pub(crate) fn metering(&self) -> bool {
        let until = self.meter_until_ms.load(Ordering::Relaxed);
        until != 0 && (self.start.elapsed().as_millis() as u64) < until
    }

    /// `[peak_l, peak_r]` per bus id (master at index [`MASTER`]) since the
    /// last read, then whether anything clipped.
    pub fn take_peaks(&self) -> ([[f32; 2]; MAX_BUSES + 1], bool) {
        let mut out = [[0.0; 2]; MAX_BUSES + 1];
        for (i, o) in out.iter_mut().enumerate() {
            o[0] = f32::from_bits(self.peaks[i * 2].swap(0, Ordering::Relaxed));
            o[1] = f32::from_bits(self.peaks[i * 2 + 1].swap(0, Ordering::Relaxed));
        }
        (out, self.clipped.swap(false, Ordering::Relaxed))
    }

    /// Momentary, short-term, integrated, range and true peak of the master.
    pub fn loudness(&self) -> Reading {
        Reading {
            momentary: load_f(&self.loudness[0]),
            short_term: load_f(&self.loudness[1]),
            integrated: load_f(&self.loudness[2]),
            range: load_f(&self.loudness[3]),
            true_peak_db: load_f(&self.loudness[4]),
        }
    }

    pub fn reset_loudness(&self) {
        self.loudness_reset.fetch_add(1, Ordering::Relaxed);
        for l in &self.loudness {
            store_f(l, NONE);
        }
    }

    /// An effect's own readings (a compressor's reduction…) and its output
    /// peak since the last read.
    pub fn slot_meters(&self, uid: u64) -> Option<([f32; MAX_METERS], f32)> {
        let st = self.state.lock().ok()?;
        let c = st.controls.get(&uid)?;
        let mut m = [0.0; MAX_METERS];
        for (o, a) in m.iter_mut().zip(&c.meters) {
            *o = load_f(a);
        }
        Some((m, f32::from_bits(c.peak.swap(0, Ordering::Relaxed))))
    }
}

impl Mailbox {
    /// Builder: takes back a graph that was posted but not adopted yet.
    fn take_stale(&self) -> Option<Box<Graph>> {
        self.take()
    }
}

/// The kind list (for the UI): every built-in effect.
pub fn kind(id: &str) -> Option<&'static KindInfo> {
    plugin::find(id)
}
