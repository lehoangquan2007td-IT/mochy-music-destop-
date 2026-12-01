//! One output chain's mixer (port of Android `fx/engine.{h,cpp}` and
//! `engine_build.cpp`, stereo only): the hub's buses and effects as a
//! graph, built off the audio thread, then run a chunk at a time on it.
//! Effects carry over between graphs, a bypass crossfades, faders, pans and
//! sends glide, and every path meeting at a bus is delay-compensated.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use mochy_core::mixer::{BusFocus, MASTER, MAX_BUSES};

use super::dsp::{DelayLine, db_to_gain};
use super::hub::{Hub, HubState, LiveSlot, MAX_METERS, Mailbox, SlotControl, Spec, BusSpec, SlotSpec, load_f, max_f, store_f};
use super::meter::LoudnessMeter;
use super::plugin::{self, KindInfo, Plugin};
use super::CHUNK;

pub(crate) struct GraphSlot {
    uid: u64,
    kind: &'static KindInfo,
    control: Arc<SlotControl>,
    instance: Option<Box<dyn Plugin>>,
    seen: u32,
    /// The processor is still in the live graph; adopt moves it over.
    reuse: bool,
    latency: usize,
    wet: f32,
    /// The signal that skips a bypassed effect is held back by its latency,
    /// so the bus timing never jumps.
    dry_delay: Vec<DelayLine>,
    scratch: Vec<f32>,
    meter_count: usize,
}

struct GraphEdge {
    /// `None` is the song itself.
    from: Option<u8>,
    delay: usize,
    applied: f32,
    lines: Vec<DelayLine>,
}

pub(crate) struct GraphBus {
    id: u8,
    focus: BusFocus,
    slots: Vec<GraphSlot>,
    inputs: Vec<GraphEdge>,
    sends: u32,
    buf: [Vec<f32>; 2],
    latency: usize,
    arrival: usize,
    gain_applied: f32,
    pan_applied: f32,
}

pub(crate) struct Graph {
    /// Every mix bus after the buses that send to it.
    buses: Vec<GraphBus>,
    master: GraphBus,
    pub enabled: bool,
    /// Nothing on it changes the sound: one bus taking the song straight to the master, no effects.
    transparent: bool,
    pub latency: usize,
    index_of: [i32; MAX_BUSES],
}

fn find_slot_mut(g: &mut Graph, uid: u64) -> Option<&mut GraphSlot> {
    g.buses.iter_mut().chain(std::iter::once(&mut g.master)).flat_map(|b| b.slots.iter_mut()).find(|s| s.uid == uid)
}

impl Graph {
    fn slots_mut(&mut self) -> impl Iterator<Item = &mut GraphSlot> {
        self.buses.iter_mut().chain(std::iter::once(&mut self.master)).flat_map(|b| b.slots.iter_mut())
    }

    pub fn live_slots(&self) -> Vec<LiveSlot> {
        self.buses.iter().chain(std::iter::once(&self.master)).flat_map(|b| b.slots.iter().map(|s| LiveSlot { uid: s.uid, latency: s.latency })).collect()
    }

    /// Builder side: processors of a graph that never went live move into this one.
    pub fn take_instances_from(&mut self, stale: &mut Graph) {
        for slot in self.slots_mut() {
            if !slot.reuse {
                continue;
            }
            if let Some(old) = find_slot_mut(stale, slot.uid)
                && !old.reuse
                && old.instance.is_some()
            {
                slot.instance = old.instance.take();
                slot.seen = old.seen;
                slot.reuse = false;
            }
        }
    }

    pub fn clear_instances(&mut self) {
        for s in self.slots_mut() {
            s.instance = None;
        }
    }

    fn build_slot(spec: &SlotSpec, control: Arc<SlotControl>, rate: u32, live: &[LiveSlot]) -> Option<GraphSlot> {
        let kind = plugin::find(spec.kind)?;
        let mut slot = GraphSlot {
            uid: spec.uid,
            kind,
            scratch: vec![0.0; control.count()],
            control,
            instance: None,
            seen: 0,
            reuse: false,
            latency: 0,
            wet: 1.0,
            dry_delay: Vec::new(),
            meter_count: kind.meters.len().min(MAX_METERS),
        };
        if let Some(known) = live.iter().find(|l| l.uid == spec.uid) {
            slot.reuse = true;
            slot.latency = known.latency;
        } else {
            let values: Vec<f32> = (0..slot.control.count()).map(|i| slot.control.value(i)).collect();
            let p = kind.make(rate as f64, &values);
            slot.latency = p.latency();
            slot.seen = slot.control.version.load(Ordering::Acquire);
            slot.instance = Some(p);
        }
        if slot.latency > 0 {
            slot.dry_delay = (0..2)
                .map(|_| {
                    let mut d = DelayLine::default();
                    d.prepare(slot.latency + CHUNK);
                    d
                })
                .collect();
        }
        Some(slot)
    }

    fn build_bus(spec: &BusSpec, master: bool, st: &HubState, rate: u32, live: &[LiveSlot]) -> GraphBus {
        let mut bus = GraphBus {
            id: if master { MASTER } else { spec.id },
            focus: if master { BusFocus::All } else { spec.focus },
            slots: Vec::new(),
            inputs: Vec::new(),
            sends: spec.sends,
            buf: [vec![0.0; CHUNK], vec![0.0; CHUNK]],
            latency: 0,
            arrival: 0,
            gain_applied: 1.0,
            pan_applied: 0.0,
        };
        for s in &spec.slots {
            if let Some(control) = Hub::control(st, s.uid)
                && let Some(slot) = Self::build_slot(s, control, rate, live)
            {
                bus.latency += slot.latency;
                bus.slots.push(slot);
            }
        }
        bus
    }

    pub fn build(hub: &Hub, st: &HubState, mb: &Mailbox, first: bool) -> Box<Graph> {
        let live = mb.live.lock().map(|l| l.clone()).unwrap_or_default();
        Self::build_from(hub, st, &st.spec, mb.rate, &live, first)
    }

    pub(crate) fn build_from(hub: &Hub, st: &HubState, spec: &Spec, rate: u32, live: &[LiveSlot], first: bool) -> Box<Graph> {
        // every bus after all the buses that send to it; a loop the UI should have refused is cut where it closes
        let mut pending: Vec<&BusSpec> = spec.buses.iter().filter(|b| (b.id as usize) < MAX_BUSES).collect();
        let mut ordered: Vec<&BusSpec> = Vec::new();
        while !pending.is_empty() {
            let ready = pending
                .iter()
                .position(|b| !pending.iter().any(|s| !std::ptr::eq(*s, *b) && s.sends & (1 << b.id) != 0))
                .unwrap_or(0);
            ordered.push(pending.remove(ready));
        }
        let mut g = Box::new(Graph {
            buses: Vec::new(),
            master: Self::build_bus(&spec.master, true, st, rate, live),
            enabled: spec.enabled,
            transparent: false,
            latency: 0,
            index_of: [-1; MAX_BUSES],
        });
        for b in &ordered {
            g.index_of[b.id as usize] = g.buses.len() as i32;
            g.buses.push(Self::build_bus(b, false, st, rate, live));
        }

        // inputs, each held back so everything meeting at a bus arrives together
        let connect = |g: &mut Graph, to_index: Option<usize>, takes_song: bool| {
            let to_id = match to_index {
                Some(i) => g.buses[i].id,
                None => MASTER,
            };
            let feeds = |from_index: usize, from: &GraphBus| from.sends & (1 << to_id) != 0 && to_index.is_none_or(|t| from_index < t);
            let arrival = g.buses.iter().enumerate().filter(|(i, f)| feeds(*i, f)).map(|(_, f)| f.arrival + f.latency).max().unwrap_or(0);
            let mut edges = Vec::new();
            let mut edge = |from: Option<u8>, ready: usize| {
                let delay = arrival - ready;
                // a fresh engine starts at the mix's levels; a send added later fades in from nothing
                let applied = if first {
                    match from {
                        None => 1.0,
                        Some(f) => load_f(&hub.send[f as usize][to_id as usize]),
                    }
                } else {
                    0.0
                };
                let lines = if delay > 0 {
                    (0..2)
                        .map(|_| {
                            let mut d = DelayLine::default();
                            d.prepare(delay + CHUNK);
                            d
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                edges.push(GraphEdge { from, delay, applied, lines });
            };
            if takes_song {
                edge(None, 0);
            }
            for (i, f) in g.buses.iter().enumerate() {
                if feeds(i, f) {
                    edge(Some(f.id), f.arrival + f.latency);
                }
            }
            match to_index {
                Some(i) => {
                    g.buses[i].arrival = arrival;
                    g.buses[i].inputs = edges;
                }
                None => {
                    g.master.arrival = arrival;
                    g.master.inputs = edges;
                }
            }
        };
        for (i, b) in ordered.iter().enumerate() {
            connect(&mut g, Some(i), b.song_in);
        }
        connect(&mut g, None, false);
        g.latency = g.master.arrival + g.master.latency;
        g.transparent = g.buses.len() == 1
            && g.buses[0].slots.is_empty()
            && g.master.slots.is_empty()
            && ordered[0].song_in
            && g.buses[0].focus == BusFocus::All
            && g.buses[0].sends == 1 << MASTER;
        g
    }

    /// Audio thread: takes over processors, levels and crossfades from the
    /// graph that was live, so nothing restarts or jumps.
    pub fn adopt_from(&mut self, old: Option<&mut Graph>) {
        let Some(old) = old else {
            return;
        };
        for slot in self.slots_mut() {
            let Some(o) = find_slot_mut(old, slot.uid) else {
                // an effect just added crossfades in from the dry signal
                slot.wet = 0.0;
                continue;
            };
            if slot.reuse {
                slot.instance = o.instance.take();
                slot.seen = o.seen;
                slot.reuse = false;
            }
            slot.wet = o.wet;
        }
        let carry = |bus: &mut GraphBus, o: &GraphBus| {
            bus.gain_applied = o.gain_applied;
            bus.pan_applied = o.pan_applied;
            for e in &mut bus.inputs {
                if let Some(oe) = o.inputs.iter().find(|oe| oe.from == e.from) {
                    e.applied = oe.applied;
                }
            }
        };
        for bus in &mut self.buses {
            let idx = old.index_of[bus.id as usize];
            if idx >= 0 {
                carry(bus, &old.buses[idx as usize]);
            }
        }
        carry(&mut self.master, &old.master);
    }

    pub fn reset(&mut self) {
        for bus in self.buses.iter_mut().chain(std::iter::once(&mut self.master)) {
            for s in &mut bus.slots {
                if let Some(p) = &mut s.instance {
                    p.reset();
                }
                for d in &mut s.dry_delay {
                    d.reset();
                }
            }
            for e in &mut bus.inputs {
                for d in &mut e.lines {
                    d.reset();
                }
            }
        }
    }
}

/// Per-chain scratch the graph runs in (fixed size, allocated once).
pub(crate) struct Work {
    song: [Vec<f32>; 2],
    dry: [Vec<f32>; 2],
    pub meter: Box<LoudnessMeter>,
    loudness_seen: u32,
}

impl Work {
    pub fn new(rate: u32) -> Self {
        Work { song: [vec![0.0; CHUNK], vec![0.0; CHUNK]], dry: [vec![0.0; CHUNK], vec![0.0; CHUNK]], meter: LoudnessMeter::new(rate), loudness_seen: 0 }
    }
}

impl Graph {
    /// Runs interleaved stereo through the mix in place. `false` when the
    /// audio went through untouched.
    pub fn process(&mut self, hub: &Hub, work: &mut Work, buf: &mut [f32]) -> bool {
        if !self.enabled {
            return false;
        }
        let metering = hub.metering();
        let reset = hub.loudness_reset.load(Ordering::Relaxed);
        if reset != work.loudness_seen {
            work.loudness_seen = reset;
            work.meter.reset();
        }
        // one bus straight to the master at unity is a wire: the samples go out exactly as they came in
        if self.transparent && !metering {
            let id = self.buses[0].id as usize;
            let (b, m) = (&hub.bus[id], &hub.bus[MASTER as usize]);
            let unity = load_f(&b.gain_db) == 0.0
                && load_f(&b.pan) == 0.0
                && !b.mute.load(Ordering::Relaxed)
                && load_f(&m.gain_db) == 0.0
                && load_f(&m.pan) == 0.0
                && !m.mute.load(Ordering::Relaxed)
                && load_f(&hub.send[id][MASTER as usize]) == 1.0;
            let settled = self.buses[0].gain_applied == 1.0
                && self.buses[0].pan_applied == 0.0
                && self.master.gain_applied == 1.0
                && self.master.pan_applied == 0.0
                && self.master.inputs.first().is_some_and(|e| e.applied == 1.0);
            if unity && settled {
                return false;
            }
        }
        for chunk in buf.chunks_mut(CHUNK * 2) {
            let n = chunk.len() / 2;
            for (i, f) in chunk.chunks_exact(2).enumerate() {
                work.song[0][i] = f[0];
                work.song[1][i] = f[1];
            }
            self.process_chunk(hub, work, n, metering);
            for (i, f) in chunk.chunks_exact_mut(2).enumerate() {
                f[0] = self.master.buf[0][i];
                f[1] = self.master.buf[1][i];
            }
        }
        true
    }

    fn process_chunk(&mut self, hub: &Hub, work: &mut Work, n: usize, metering: bool) {
        // solo in place: a soloed bus, and every bus feeding one, stay heard
        let any_solo = self.buses.iter().any(|b| hub.bus[b.id as usize].solo.load(Ordering::Relaxed));
        let mut feeds = [false; MAX_BUSES];
        if any_solo {
            for b in self.buses.iter().rev() {
                for d in 0..MAX_BUSES {
                    if b.sends & (1 << d) != 0 && (hub.bus[d].solo.load(Ordering::Relaxed) || feeds[d]) {
                        feeds[b.id as usize] = true;
                    }
                }
            }
        }
        for i in 0..self.buses.len() {
            let (before, rest) = self.buses.split_at_mut(i);
            let bus = &mut rest[0];
            let c = &hub.bus[bus.id as usize];
            let audible = !c.mute.load(Ordering::Relaxed) && (!any_solo || c.solo.load(Ordering::Relaxed) || feeds[bus.id as usize]);
            gather(hub, &self.index_of, before, &work.song, bus, n);
            run_bus(hub, work, bus, n, audible, load_f(&c.gain_db), load_f(&c.pan), metering);
            if metering {
                publish_peaks(hub, bus, n);
            }
        }
        let m = &hub.bus[MASTER as usize];
        gather(hub, &self.index_of, &self.buses, &work.song, &mut self.master, n);
        run_bus(hub, work, &mut self.master, n, !m.mute.load(Ordering::Relaxed), load_f(&m.gain_db), load_f(&m.pan), metering);
        if metering {
            publish_peaks(hub, &self.master, n);
            work.meter.process(&self.master.buf[0][..n], &self.master.buf[1][..n]);
            let r = work.meter.reading();
            for (a, v) in hub.loudness.iter().zip([r.momentary, r.short_term, r.integrated, r.range, r.true_peak_db]) {
                store_f(a, v);
            }
            if self.master.buf.iter().any(|ch| ch[..n].iter().any(|x| x.abs() > 1.0)) {
                hub.clipped.store(true, Ordering::Relaxed);
            }
        }
        // a NaN from one effect would ride the feedback loops of every effect after it forever
        for ch in &mut self.master.buf {
            for x in &mut ch[..n] {
                if !x.is_finite() {
                    *x = 0.0;
                }
            }
        }
    }
}

fn gather(hub: &Hub, index_of: &[i32; MAX_BUSES], before: &[GraphBus], song: &[Vec<f32>; 2], bus: &mut GraphBus, n: usize) {
    for ch in &mut bus.buf {
        ch[..n].fill(0.0);
    }
    let to = bus.id as usize;
    for e in &mut bus.inputs {
        let (source, target) = match e.from {
            None => (song, 1.0),
            Some(f) => {
                let idx = index_of[f as usize];
                if idx < 0 || idx as usize >= before.len() {
                    continue;
                }
                (&before[idx as usize].buf, load_f(&hub.send[f as usize][to]))
            }
        };
        let start = e.applied;
        let step = (target - start) / n as f32;
        if start == 0.0 && target == 0.0 && e.delay == 0 {
            continue;
        }
        for c in 0..2 {
            let src = &source[c][..n];
            let dst = &mut bus.buf[c][..n];
            let mut level = start;
            if e.delay > 0 {
                let line = &mut e.lines[c];
                let delay = e.delay as i32;
                for (d, x) in dst.iter_mut().zip(src) {
                    level += step;
                    // read before writing, so the delay is exactly e.delay samples
                    let held = line.read(delay);
                    line.write(*x);
                    *d += held * level;
                }
            } else {
                for (d, x) in dst.iter_mut().zip(src) {
                    level += step;
                    *d += *x * level;
                }
            }
        }
        e.applied = target;
    }
}

#[allow(clippy::too_many_arguments)]
fn run_bus(hub: &Hub, work: &mut Work, bus: &mut GraphBus, n: usize, audible: bool, gain_db: f32, pan: f32, metering: bool) {
    let focus = bus.focus;
    let [l, r] = &mut bus.buf;
    let (l, r) = (&mut l[..n], &mut r[..n]);
    if focus != BusFocus::All {
        // mid, side, left or right, carried through the effects as the same signal on both sides
        for (a, b) in l.iter_mut().zip(r.iter_mut()) {
            let s = match focus {
                BusFocus::Mid => (*a + *b) * 0.5,
                BusFocus::Side => (*a - *b) * 0.5,
                BusFocus::Left => *a,
                _ => *b,
            };
            *a = s;
            *b = s;
        }
    }
    for slot in &mut bus.slots {
        run_slot(hub, work, slot, l, r, metering);
    }
    if focus != BusFocus::All {
        for (a, b) in l.iter_mut().zip(r.iter_mut()) {
            let y = (*a + *b) * 0.5;
            (*a, *b) = match focus {
                BusFocus::Mid => (y, y),
                BusFocus::Side => (y, -y),
                BusFocus::Left => (y, 0.0),
                _ => (0.0, y),
            };
        }
    }
    // the fader and pan glide across the chunk; pan on a stereo bus is a balance
    let gain_target = if audible { db_to_gain(gain_db) } else { 0.0 };
    let gain_step = (gain_target - bus.gain_applied) / n as f32;
    let pan_step = (pan - bus.pan_applied) / n as f32;
    let (mut g, mut p) = (bus.gain_applied, bus.pan_applied);
    for (a, b) in l.iter_mut().zip(r.iter_mut()) {
        g += gain_step;
        p += pan_step;
        *a *= g * if p > 0.0 { 1.0 - p } else { 1.0 };
        *b *= g * if p < 0.0 { 1.0 + p } else { 1.0 };
    }
    bus.gain_applied = gain_target;
    bus.pan_applied = pan;
}

fn run_slot(hub: &Hub, work: &mut Work, slot: &mut GraphSlot, l: &mut [f32], r: &mut [f32], metering: bool) {
    let _ = hub;
    let n = l.len();
    let control = &*slot.control;
    let target = if control.bypass.load(Ordering::Relaxed) || slot.instance.is_none() { 0.0 } else { 1.0 };

    // knobs that moved since this copy last looked
    let version = control.version.load(Ordering::Acquire);
    if let Some(p) = &mut slot.instance
        && slot.seen != version
    {
        for (i, s) in slot.scratch.iter_mut().enumerate() {
            let v = control.value(i);
            *s = slot.kind.params.get(i).map_or(v, |pi| pi.clamp(v));
        }
        p.update(&slot.scratch);
        slot.seen = version;
    }

    // the input held back by the slot's latency: the dry half of a blend, and the whole signal while it's off
    let (dl, dr) = {
        let [a, b] = &mut work.dry;
        (&mut a[..n], &mut b[..n])
    };
    dl.copy_from_slice(l);
    dr.copy_from_slice(r);
    if slot.latency > 0 {
        let delay = slot.latency as i32;
        for (line, d) in slot.dry_delay.iter_mut().zip([&mut *dl, &mut *dr]) {
            for x in d.iter_mut() {
                let held = line.read(delay);
                line.write(*x);
                *x = held;
            }
        }
    }
    if slot.wet == 0.0 && target == 0.0 {
        if slot.latency > 0 {
            l.copy_from_slice(dl);
            r.copy_from_slice(dr);
        }
        return;
    }
    if let Some(p) = &mut slot.instance {
        p.process(l, r);
    }
    // bypass crossfades instead of cutting, so switching an effect never clicks
    if slot.wet != 1.0 || target != 1.0 {
        let step = (target - slot.wet) / n as f32;
        for (out, dry) in [(&mut *l, &*dl), (&mut *r, &*dr)] {
            let mut w = slot.wet;
            for (o, d) in out.iter_mut().zip(dry) {
                w += step;
                *o = *d * (1.0 - w) + *o * w;
            }
        }
    }
    slot.wet = target;

    if metering && let Some(p) = &slot.instance {
        let peak = l.iter().chain(r.iter()).fold(0.0f32, |m, x| m.max(x.abs()));
        max_f(&control.peak, peak);
        if slot.meter_count > 0 {
            let mut values = [0.0f32; MAX_METERS];
            p.read_meters(&mut values[..slot.meter_count]);
            for (a, v) in control.meters.iter().zip(&values[..slot.meter_count]) {
                store_f(a, *v);
            }
        }
    }
}

fn publish_peaks(hub: &Hub, bus: &GraphBus, n: usize) {
    let peak = |ch: &[f32]| ch[..n].iter().fold(0.0f32, |m, x| m.max(x.abs()));
    let i = (bus.id as usize).min(MAX_BUSES);
    max_f(&hub.peaks[i * 2], peak(&bus.buf[0]));
    max_f(&hub.peaks[i * 2 + 1], peak(&bus.buf[1]));
}
