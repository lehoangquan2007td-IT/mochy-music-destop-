//! Audio Lab mixer (port of Android `eq/mixer/MixerState.kt` + the editing
//! rules of `MixerStore.kt`): buses that take the song or other buses, each
//! with a chain of effects, a fader, pan, mute/solo and post-fader sends to
//! other buses or the master. The DSP side lives in `mochy-audio::mixer`;
//! this is the saved shape the UI edits.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Mix buses (the master comes on top of these).
pub const MAX_BUSES: usize = 16;
/// The master's id: its place after the mix buses.
pub const MASTER: u8 = MAX_BUSES as u8;
/// Effects per bus.
pub const MAX_SLOTS: usize = 16;
pub const MIN_GAIN_DB: f32 = -60.0;
pub const MAX_GAIN_DB: f32 = 12.0;
/// How many strip colours there are to cycle through.
pub const BUS_COLORS: u8 = 8;

/// What part of its input a bus works on. Android also has the surround
/// lanes (centre, LFE, rears…); the desktop chain is stereo, so only the
/// front-pair focuses exist here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BusFocus {
    #[default]
    All,
    Mid,
    Side,
    Left,
    Right,
}

impl BusFocus {
    pub const ALL: [BusFocus; 5] = [BusFocus::All, BusFocus::Mid, BusFocus::Side, BusFocus::Left, BusFocus::Right];

    pub fn label(self) -> &'static str {
        match self {
            BusFocus::All => "Whole song",
            BusFocus::Mid => "Mid (centre)",
            BusFocus::Side => "Side (edges)",
            BusFocus::Left => "Left only",
            BusFocus::Right => "Right only",
        }
    }
}

/// One effect on a bus: what kind it is and its knobs in the kind's order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct MixSlot {
    pub uid: u64,
    /// A built-in effect id (`mochy.space`, `mochy.compressor`…).
    pub kind: String,
    pub values: Vec<f32>,
    pub bypass: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MixBus {
    pub id: u8,
    pub name: String,
    /// Which of the strip colours it wears.
    pub color: u8,
    pub song_in: bool,
    pub focus: BusFocus,
    pub gain_db: f32,
    /// −1 left … 1 right; a balance on stereo buses.
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    /// Destination bus id ([`MASTER`] for the master) → post-fader level 0..1.
    pub sends: BTreeMap<u8, f32>,
    pub slots: Vec<MixSlot>,
}

impl Default for MixBus {
    fn default() -> Self {
        MixBus {
            id: 0,
            name: String::new(),
            color: 0,
            song_in: false,
            focus: BusFocus::All,
            gain_db: 0.0,
            pan: 0.0,
            mute: false,
            solo: false,
            sends: BTreeMap::from([(MASTER, 1.0)]),
            slots: Vec::new(),
        }
    }
}

impl MixBus {
    pub fn is_master(&self) -> bool {
        self.id == MASTER
    }

    /// The bit mask the engine reads: a bit per destination that gets any of this bus.
    pub fn send_mask(&self) -> u32 {
        self.sends.iter().filter(|(to, l)| **l > 0.0 && (**to as usize) <= MAX_BUSES).fold(0, |m, (to, _)| m | (1 << *to))
    }

    pub fn send(&self, to: u8) -> f32 {
        self.sends.get(&to).copied().unwrap_or(0.0)
    }

    fn master() -> MixBus {
        MixBus { id: MASTER, sends: BTreeMap::new(), ..MixBus::default() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MixerSettings {
    pub enabled: bool,
    pub buses: Vec<MixBus>,
    pub master: MixBus,
    pub next_uid: u64,
    /// The saved mix this still matches; `None` once it's been changed.
    pub preset_id: Option<String>,
}

impl Default for MixerSettings {
    fn default() -> Self {
        MixerSettings {
            enabled: false,
            buses: vec![MixBus { id: 0, song_in: true, ..MixBus::default() }],
            master: MixBus::master(),
            next_uid: 1,
            preset_id: None,
        }
    }
}

/// A whole mix saved under a name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct MixPreset {
    pub id: String,
    pub name: String,
    pub state: MixerSettings,
}

impl MixerSettings {
    pub fn bus(&self, id: u8) -> Option<&MixBus> {
        if id == MASTER { Some(&self.master) } else { self.buses.iter().find(|b| b.id == id) }
    }

    pub fn bus_mut(&mut self, id: u8) -> Option<&mut MixBus> {
        if id == MASTER { Some(&mut self.master) } else { self.buses.iter_mut().find(|b| b.id == id) }
    }

    /// Every bus, the master last.
    pub fn all(&self) -> impl Iterator<Item = &MixBus> {
        self.buses.iter().chain(std::iter::once(&self.master))
    }

    pub fn slot(&self, uid: u64) -> Option<&MixSlot> {
        self.all().flat_map(|b| b.slots.iter()).find(|s| s.uid == uid)
    }

    pub fn slot_mut(&mut self, uid: u64) -> Option<&mut MixSlot> {
        self.buses.iter_mut().chain(std::iter::once(&mut self.master)).flat_map(|b| b.slots.iter_mut()).find(|s| s.uid == uid)
    }

    pub fn bus_of_slot(&self, uid: u64) -> Option<u8> {
        self.all().find(|b| b.slots.iter().any(|s| s.uid == uid)).map(|b| b.id)
    }

    pub fn effect_count(&self) -> usize {
        self.all().map(|b| b.slots.len()).sum()
    }

    /// Whether `from` can send to `to` without closing a loop through other buses.
    pub fn can_send(&self, from: u8, to: u8) -> bool {
        if from == to {
            return false;
        }
        if to == MASTER {
            return true;
        }
        let mut seen = Vec::new();
        let mut stack = vec![to];
        while let Some(id) = stack.pop() {
            if id == from {
                return false;
            }
            if seen.contains(&id) {
                continue;
            }
            seen.push(id);
            if let Some(b) = self.bus(id) {
                stack.extend(b.sends.iter().filter(|(k, l)| **l > 0.0 && **k != MASTER).map(|(k, _)| *k));
            }
        }
        true
    }

    /// Adds a bus with the first free id; `None` when all are taken.
    pub fn add_bus(&mut self) -> Option<u8> {
        let id = (0..MAX_BUSES as u8).find(|id| self.buses.iter().all(|b| b.id != *id))?;
        self.buses.push(MixBus { id, color: id % BUS_COLORS, ..MixBus::default() });
        Some(id)
    }

    /// The last bus can't go: something has to take the song.
    pub fn remove_bus(&mut self, id: u8) {
        if self.buses.len() <= 1 || id == MASTER {
            return;
        }
        self.buses.retain(|b| b.id != id);
        for b in &mut self.buses {
            b.sends.remove(&id);
        }
    }

    /// 0 removes the route; a route that would loop back is refused.
    pub fn set_send(&mut self, from: u8, to: u8, level: f32) {
        if from == MASTER || (level > 0.0 && !self.can_send(from, to)) {
            return;
        }
        if let Some(b) = self.bus_mut(from) {
            if level <= 0.0 || !level.is_finite() {
                b.sends.remove(&to);
            } else {
                b.sends.insert(to, level.clamp(0.0, 1.0));
            }
        }
    }

    /// Adds an effect at the end of a bus; returns its uid.
    pub fn add_slot(&mut self, bus: u8, kind: &str, values: Vec<f32>) -> Option<u64> {
        let uid = self.next_uid.max(1);
        let b = self.bus_mut(bus)?;
        if b.slots.len() >= MAX_SLOTS {
            return None;
        }
        b.slots.push(MixSlot { uid, kind: kind.to_string(), values, bypass: false });
        self.next_uid = uid + 1;
        Some(uid)
    }

    pub fn remove_slot(&mut self, uid: u64) {
        for b in self.buses.iter_mut().chain(std::iter::once(&mut self.master)) {
            b.slots.retain(|s| s.uid != uid);
        }
    }

    pub fn move_slot(&mut self, bus: u8, from: usize, to: usize) {
        if let Some(b) = self.bus_mut(bus)
            && from < b.slots.len()
            && to < b.slots.len()
        {
            let s = b.slots.remove(from);
            b.slots.insert(to, s);
        }
    }

    /// Back to one bus taking the song, no effects (the switch stays put).
    pub fn reset(&mut self) {
        *self = MixerSettings { enabled: self.enabled, next_uid: self.next_uid, ..MixerSettings::default() };
    }

    /// Puts a saved mix in place; the switch stays where it is.
    pub fn load_preset(&mut self, preset: &MixPreset) {
        let next = self.next_uid.max(preset.state.next_uid);
        *self = MixerSettings { enabled: self.enabled, next_uid: next, preset_id: Some(preset.id.clone()), ..preset.state.clone() };
    }

    /// Clamps every value into range and repairs what an old or hand-edited
    /// file could break (duplicate ids, a missing song input…).
    pub fn sanitize(&mut self) {
        let mut seen = Vec::new();
        self.buses.retain(|b| {
            let keep = (b.id as usize) < MAX_BUSES && !seen.contains(&b.id);
            seen.push(b.id);
            keep
        });
        if self.buses.is_empty() {
            self.buses.push(MixBus { id: 0, song_in: true, ..MixBus::default() });
        }
        self.master.id = MASTER;
        self.master.sends.clear();
        self.master.song_in = false;
        self.master.solo = false;
        self.master.focus = BusFocus::All;
        let mut max_uid = 0;
        let ids: Vec<u8> = self.buses.iter().map(|b| b.id).collect();
        for b in self.buses.iter_mut().chain(std::iter::once(&mut self.master)) {
            b.gain_db = if b.gain_db.is_finite() { b.gain_db.clamp(MIN_GAIN_DB, MAX_GAIN_DB) } else { 0.0 };
            b.pan = if b.pan.is_finite() { b.pan.clamp(-1.0, 1.0) } else { 0.0 };
            b.color %= BUS_COLORS;
            b.name = b.name.chars().take(24).collect();
            b.sends.retain(|to, l| l.is_finite() && *l > 0.0 && (*to == MASTER || ids.contains(to)) && *to != b.id);
            for l in b.sends.values_mut() {
                *l = l.clamp(0.0, 1.0);
            }
            b.slots.truncate(MAX_SLOTS);
            for s in &mut b.slots {
                max_uid = max_uid.max(s.uid);
                for v in &mut s.values {
                    if !v.is_finite() {
                        *v = 0.0;
                    }
                }
            }
        }
        self.next_uid = self.next_uid.max(max_uid + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_routes_the_song_to_the_master() {
        let m = MixerSettings::default();
        assert_eq!(m.buses.len(), 1);
        assert!(m.buses[0].song_in);
        assert_eq!(m.buses[0].send_mask(), 1 << MASTER);
        assert!(m.master.sends.is_empty());
    }

    #[test]
    fn sends_refuse_loops() {
        let mut m = MixerSettings::default();
        let b1 = m.add_bus().unwrap();
        let b2 = m.add_bus().unwrap();
        m.set_send(0, b1, 0.5);
        m.set_send(b1, b2, 1.0);
        assert!(!m.can_send(b2, 0));
        m.set_send(b2, 0, 1.0);
        assert_eq!(m.bus(b2).unwrap().send(0), 0.0);
        assert!(m.can_send(b2, MASTER));
        m.remove_bus(b1);
        assert_eq!(m.bus(0).unwrap().send(b1), 0.0);
    }

    #[test]
    fn slots_add_move_remove() {
        let mut m = MixerSettings::default();
        let a = m.add_slot(0, "mochy.eq", vec![1.0]).unwrap();
        let b = m.add_slot(MASTER, "mochy.limiter", vec![]).unwrap();
        let c = m.add_slot(0, "mochy.delay", vec![]).unwrap();
        assert_eq!(m.effect_count(), 3);
        m.move_slot(0, 1, 0);
        assert_eq!(m.bus(0).unwrap().slots[0].uid, c);
        assert_eq!(m.bus_of_slot(b), Some(MASTER));
        m.remove_slot(a);
        assert!(m.slot(a).is_none());
        assert!(m.next_uid > c);
    }

    #[test]
    fn last_bus_stays() {
        let mut m = MixerSettings::default();
        m.remove_bus(0);
        assert_eq!(m.buses.len(), 1);
    }

    #[test]
    fn old_json_loads_and_sanitizes() {
        let mut m: MixerSettings = serde_json::from_str(r#"{"enabled":true,"buses":[{"id":3,"gain_db":99,"sends":{"16":1.0,"9":0.5}}]}"#).unwrap();
        m.sanitize();
        assert!(m.enabled);
        assert_eq!(m.buses[0].gain_db, MAX_GAIN_DB);
        assert_eq!(m.buses[0].send(9), 0.0);
        assert_eq!(m.buses[0].send(MASTER), 1.0);
        let json = serde_json::to_string(&m).unwrap();
        let back: MixerSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, m);
    }
}
