//! 3D Sims ("Stage") settings — port of Android `eq/stage/StageSettings.kt`
//! and `StagePresets.kt`: what is placed in the room, where you sit, the
//! room, and how it plays on speakers. [`StageSettings::to_params`] builds
//! the float array the DSP reads (layout of Android `stage/engine.h`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

// ---- the parameter array (Android StageNative.kt / engine.h) ----
pub const P_ENABLED: usize = 0;
pub const P_MODE: usize = 1;
pub const P_ROOM_W: usize = 2;
pub const P_ROOM_D: usize = 3;
pub const P_ROOM_H: usize = 4;
pub const P_ABSORB: usize = 5;
pub const P_DAMP: usize = 6;
pub const P_ROOM_AMOUNT: usize = 7;
/// x, y, z of the listener (three values).
pub const P_LISTENER_X: usize = 8;
pub const P_YAW: usize = 11;
pub const P_MASTER: usize = 12;
pub const P_OBJECTS: usize = 13;
/// x, y, z in metres, linear gain, width.
pub const OBJECT_STRIDE: usize = 5;
/// Each kind of sound can be in the room up to four times; slot = kind * COPIES + copy.
pub const COPIES: usize = 4;
pub const KIND_VOCAL: usize = 0;
pub const KIND_CENTER: usize = 1;
pub const KIND_LEFT: usize = 2;
pub const KIND_RIGHT: usize = 3;
pub const KIND_AMBIENCE: usize = 4;
pub const KIND_SUB: usize = 5;
pub const KIND_COUNT: usize = 6;
pub const PARAM_COUNT: usize = P_OBJECTS + KIND_COUNT * COPIES * OBJECT_STRIDE;
/// `P_MODE` values.
pub const MODE_HEADPHONES: f32 = 0.0;
pub const MODE_SPEAKERS: f32 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum StageSource {
    #[default]
    Vocal,
    Center,
    Left,
    Right,
    Ambience,
    Sub,
}

impl StageSource {
    pub const ALL: [StageSource; 6] =
        [StageSource::Vocal, StageSource::Center, StageSource::Left, StageSource::Right, StageSource::Ambience, StageSource::Sub];

    pub fn index(self) -> usize {
        self as usize
    }

    /// English name (translated by the UI).
    pub fn name(self) -> &'static str {
        match self {
            StageSource::Vocal => "Vocal",
            StageSource::Center => "Center",
            StageSource::Left => "Left",
            StageSource::Right => "Right",
            StageSource::Ambience => "Ambience",
            StageSource::Sub => "Sub",
        }
    }
}

/// One thing placed in the room: x and z run −1..1 from wall to wall (z
/// ahead), y 0..1 from the floor to the ceiling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StageObject {
    pub id: u32,
    pub source: StageSource,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub level_db: f32,
    pub muted: bool,
    pub solo: bool,
    /// How far apart the ambience pair spreads, 0..1.
    pub width: f32,
}

impl Default for StageObject {
    fn default() -> Self {
        StageObject { id: 0, source: StageSource::Vocal, x: 0.0, y: 0.4, z: 0.5, level_db: 0.0, muted: false, solo: false, width: 0.6 }
    }
}

/// Where you sit, in the same terms as an object, and which way you face
/// (degrees, right is positive).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StageListener {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub yaw: f32,
}

impl Default for StageListener {
    fn default() -> Self {
        StageListener { x: 0.0, y: 0.4, z: 0.0, yaw: 0.0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum StageWalls {
    Soft,
    #[default]
    Wood,
    Concrete,
}

impl StageWalls {
    pub const ALL: [StageWalls; 3] = [StageWalls::Soft, StageWalls::Wood, StageWalls::Concrete];

    /// (absorption, damping).
    pub fn acoustics(self) -> (f32, f32) {
        match self {
            StageWalls::Soft => (0.45, 0.7),
            StageWalls::Wood => (0.22, 0.45),
            StageWalls::Concrete => (0.08, 0.15),
        }
    }
}

/// What the room does on a speaker, where 3D sound made for two ears doesn't work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum StageSpeakers {
    Off,
    #[default]
    Stereo,
    Keep3D,
}

/// The room in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StageBox {
    pub width: f32,
    pub depth: f32,
    pub height: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StageSettings {
    pub enabled: bool,
    pub preset_id: Option<String>,
    pub objects: Vec<StageObject>,
    pub listener: StageListener,
    /// 0 a small studio .. 1 a concert hall.
    pub room_size: f32,
    pub walls: StageWalls,
    pub room_amount: f32,
    pub level_db: f32,
    pub on_speakers: StageSpeakers,
    /// Output devices the user said are speakers (true) or headphones
    /// (false), by device name; the rest are guessed from the name.
    pub output_kinds: BTreeMap<String, bool>,
}

impl Default for StageSettings {
    fn default() -> Self {
        let p = preset(DEFAULT_PRESET).expect("default preset");
        StageSettings {
            enabled: false,
            preset_id: Some(DEFAULT_PRESET.into()),
            objects: p.objects,
            listener: p.listener,
            room_size: p.room_size,
            walls: p.walls,
            room_amount: p.room_amount,
            level_db: 0.0,
            on_speakers: StageSpeakers::Stereo,
            output_kinds: BTreeMap::new(),
        }
    }
}

pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

impl StageSettings {
    pub fn room_box(&self) -> StageBox {
        let s = self.room_size.clamp(0.0, 1.0);
        let width = 3.5 * (22.0f32 / 3.5).powf(s);
        StageBox { width, depth: width * 1.3, height: 2.6 + 6.4 * s.powf(1.5) }
    }

    /// Whether the room plays at all on this output.
    pub fn plays_on(&self, speaker: bool) -> bool {
        self.enabled && !(speaker && self.on_speakers == StageSpeakers::Off)
    }

    /// Whether `device` is a speaker: the user's choice, else a guess from its name.
    pub fn is_speaker(&self, device: &str) -> bool {
        self.output_kinds.get(device).copied().unwrap_or_else(|| guess_speaker(device))
    }

    /// The float array the room reads.
    pub fn to_params(&self, speaker: bool) -> [f32; PARAM_COUNT] {
        let mut v = [0.0f32; PARAM_COUNT];
        let b = self.room_box();
        let (absorb, damp) = self.walls.acoustics();
        v[P_ENABLED] = if self.plays_on(speaker) { 1.0 } else { 0.0 };
        v[P_MODE] = if speaker && self.on_speakers == StageSpeakers::Stereo { MODE_SPEAKERS } else { MODE_HEADPHONES };
        v[P_ROOM_W] = b.width;
        v[P_ROOM_D] = b.depth;
        v[P_ROOM_H] = b.height;
        v[P_ABSORB] = absorb;
        v[P_DAMP] = damp;
        v[P_ROOM_AMOUNT] = self.room_amount.clamp(0.0, 1.0);
        v[P_LISTENER_X] = self.listener.x * b.width / 2.0;
        v[P_LISTENER_X + 1] = self.listener.y * b.height;
        v[P_LISTENER_X + 2] = self.listener.z * b.depth / 2.0;
        v[P_YAW] = self.listener.yaw;
        v[P_MASTER] = db_to_gain(self.level_db);

        let soloing = self.objects.iter().any(|o| o.solo && !o.muted);
        let gain_of = |o: &StageObject| if o.muted || (soloing && !o.solo) { 0.0 } else { db_to_gain(o.level_db) };
        // every copy of a part plays the same sound, so together they stay as loud as one
        for source in StageSource::ALL {
            let copies: Vec<&StageObject> = self.objects.iter().filter(|o| o.source == source).take(COPIES).collect();
            let n = copies.len() as f32;
            for (i, o) in copies.iter().enumerate() {
                let at = P_OBJECTS + (source.index() * COPIES + i) * OBJECT_STRIDE;
                v[at] = o.x * b.width / 2.0;
                v[at + 1] = o.y * b.height;
                v[at + 2] = o.z * b.depth / 2.0;
                v[at + 3] = gain_of(o) / n;
                v[at + 4] = o.width;
            }
        }
        for x in v.iter_mut() {
            if !x.is_finite() {
                *x = 0.0;
            }
        }
        v
    }

    /// Another copy of a part, a little to the side of the last one; `None`
    /// when all four of that kind are in the room.
    pub fn add_object(&mut self, source: StageSource) -> Option<u32> {
        let same: Vec<&StageObject> = self.objects.iter().filter(|o| o.source == source).collect();
        if same.len() >= COPIES {
            return None;
        }
        let id = self.objects.iter().map(|o| o.id + 1).max().unwrap_or(0);
        let copy = match same.last() {
            Some(last) => {
                let x = if last.x > 0.5 { last.x - 0.4 } else { last.x + 0.4 };
                StageObject { id, x, solo: false, ..(*last).clone() }
            }
            None => StageObject { id, source, x: 0.0, y: if source == StageSource::Sub { 0.05 } else { 0.4 }, z: 0.5, ..StageObject::default() },
        };
        self.objects.push(copy);
        self.preset_id = None;
        Some(id)
    }

    /// A copy can go; the last one of each part always keeps its place.
    pub fn remove_object(&mut self, id: u32) -> bool {
        let Some(target) = self.objects.iter().find(|o| o.id == id).map(|o| o.source) else { return false };
        if self.objects.iter().filter(|o| o.source == target).count() <= 1 {
            return false;
        }
        self.objects.retain(|o| o.id != id);
        self.preset_id = None;
        true
    }

    /// The preset's room with the user's own level and speaker choices kept.
    pub fn apply_preset(&mut self, id: &str) -> bool {
        let Some(p) = preset(id) else { return false };
        self.preset_id = Some(p.id.into());
        self.objects = p.objects;
        self.listener = p.listener;
        self.room_size = p.room_size;
        self.walls = p.walls;
        self.room_amount = p.room_amount;
        true
    }

    /// Clamps everything to its range (settings files can be edited by hand).
    pub fn sanitize(&mut self) {
        let fin = |v: &mut f32, lo: f32, hi: f32, d: f32| *v = if v.is_finite() { v.clamp(lo, hi) } else { d };
        fin(&mut self.room_size, 0.0, 1.0, 0.18);
        fin(&mut self.room_amount, 0.0, 1.0, 0.35);
        fin(&mut self.level_db, -12.0, 6.0, 0.0);
        fin(&mut self.listener.x, -1.0, 1.0, 0.0);
        fin(&mut self.listener.y, 0.0, 1.0, 0.4);
        fin(&mut self.listener.z, -1.0, 1.0, 0.0);
        fin(&mut self.listener.yaw, -180.0, 180.0, 0.0);
        for o in self.objects.iter_mut() {
            fin(&mut o.x, -1.0, 1.0, 0.0);
            fin(&mut o.y, 0.0, 1.0, 0.4);
            fin(&mut o.z, -1.0, 1.0, 0.5);
            fin(&mut o.level_db, -24.0, 6.0, 0.0);
            fin(&mut o.width, 0.0, 1.0, 0.6);
        }
        // every part keeps at least one dot in the room, and at most four
        for source in StageSource::ALL {
            let mut seen = 0;
            self.objects.retain(|o| {
                if o.source != source {
                    return true;
                }
                seen += 1;
                seen <= COPIES
            });
            if seen == 0 {
                let id = self.objects.iter().map(|o| o.id + 1).max().unwrap_or(0);
                let d = StageSettings::default();
                let mut o = d.objects.iter().find(|o| o.source == source).cloned().unwrap_or_default();
                o.id = id;
                self.objects.push(o);
            }
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut next = self.objects.iter().map(|o| o.id + 1).max().unwrap_or(0);
        for o in self.objects.iter_mut() {
            if !ids.insert(o.id) {
                o.id = next;
                ids.insert(next);
                next += 1;
            }
        }
    }
}

/// A desktop output that is a box in a room rather than something on your
/// ears, guessed from its name. Headphone words win; unknown → headphones.
pub fn guess_speaker(device: &str) -> bool {
    let n = device.to_lowercase();
    const EARS: [&str; 10] = ["headphone", "headset", "earphone", "earbud", "buds", "airpods", "hands-free", "handsfree", "wh-", "wf-"];
    const ROOM: [&str; 6] = ["hdmi", "display", " tv", "monitor", "speaker", "soundbar"];
    if EARS.iter().any(|w| n.contains(w)) {
        return false;
    }
    ROOM.iter().any(|w| n.contains(w)) || n.starts_with("tv")
}

// ---- presets (Android StagePresets.kt) ----

pub const DEFAULT_PRESET: &str = "studio";

pub struct StagePreset {
    pub id: &'static str,
    /// English name (translated by the UI).
    pub name: &'static str,
    pub objects: Vec<StageObject>,
    pub listener: StageListener,
    pub room_size: f32,
    pub walls: StageWalls,
    pub room_amount: f32,
}

type Spot = (f32, f32, f32);

fn layout(vocal: Spot, center: Spot, left: Spot, right: Spot, ambience: Spot, width: f32, subs: &[Spot]) -> Vec<StageObject> {
    let main = [
        (StageSource::Vocal, vocal),
        (StageSource::Center, center),
        (StageSource::Left, left),
        (StageSource::Right, right),
        (StageSource::Ambience, ambience),
    ];
    let mut out: Vec<StageObject> = main
        .iter()
        .enumerate()
        .map(|(id, (source, (x, y, z)))| StageObject { id: id as u32, source: *source, x: *x, y: *y, z: *z, width, ..StageObject::default() })
        .collect();
    let n = out.len() as u32;
    out.extend(subs.iter().enumerate().map(|(i, (x, y, z))| StageObject {
        id: n + i as u32,
        source: StageSource::Sub,
        x: *x,
        y: *y,
        z: *z,
        ..StageObject::default()
    }));
    out
}

/// Ids of the ready-made rooms, in order, with their English names.
pub const PRESETS: [(&str, &str); 6] = [
    ("studio", "Studio"),
    ("living", "Living room"),
    ("front_row", "Front row"),
    ("on_stage", "On stage"),
    ("around", "All around"),
    ("hall", "Hall"),
];

fn listener(x: f32, y: f32, z: f32) -> StageListener {
    StageListener { x, y, z, yaw: 0.0 }
}

pub fn preset(id: &str) -> Option<StagePreset> {
    let name = PRESETS.iter().find(|p| p.0 == id)?.1;
    let id: &'static str = PRESETS.iter().find(|p| p.0 == id)?.0;
    let (objects, listener, room_size, walls, room_amount) = match id {
        "studio" => (
            layout((0.0, 0.42, 0.45), (0.0, 0.4, 0.52), (-0.62, 0.4, 0.42), (0.62, 0.4, 0.42), (0.0, 0.75, -0.7), 0.6, &[(0.0, 0.06, 0.55)]),
            listener(0.0, 0.39, -0.2),
            0.18,
            StageWalls::Wood,
            0.35,
        ),
        "living" => (
            layout((0.0, 0.38, 0.6), (0.0, 0.3, 0.7), (-0.8, 0.36, 0.6), (0.8, 0.36, 0.6), (0.0, 0.6, -0.85), 0.9, &[(-0.85, 0.05, 0.85)]),
            listener(0.0, 0.35, -0.15),
            0.3,
            StageWalls::Soft,
            0.45,
        ),
        "front_row" => (
            layout(
                (0.0, 0.3, 0.55),
                (0.0, 0.25, 0.75),
                (-0.45, 0.28, 0.6),
                (0.45, 0.28, 0.6),
                (0.0, 0.6, -0.8),
                1.0,
                &[(-0.6, 0.04, 0.7), (0.6, 0.04, 0.7)],
            ),
            listener(0.0, 0.21, -0.3),
            0.6,
            StageWalls::Wood,
            0.55,
        ),
        "on_stage" => (
            layout((0.0, 0.3, 0.25), (0.0, 0.25, -0.45), (-0.7, 0.28, 0.05), (0.7, 0.28, 0.05), (0.0, 0.5, 0.9), 1.0, &[(0.0, 0.04, -0.5)]),
            listener(0.0, 0.27, 0.0),
            0.45,
            StageWalls::Wood,
            0.4,
        ),
        "around" => (
            layout((0.0, 0.38, 0.5), (0.0, 0.9, 0.1), (-0.75, 0.38, -0.35), (0.75, 0.38, -0.35), (0.0, 0.85, -0.6), 0.8, &[(0.0, 0.05, 0.6)]),
            listener(0.0, 0.35, 0.0),
            0.3,
            StageWalls::Soft,
            0.4,
        ),
        _ => (
            layout((0.0, 0.2, 0.55), (0.0, 0.18, 0.7), (-0.4, 0.2, 0.6), (0.4, 0.2, 0.6), (0.0, 0.6, -0.2), 1.0, &[(0.0, 0.02, 0.6)]),
            listener(0.0, 0.15, -0.35),
            0.9,
            StageWalls::Concrete,
            0.7,
        ),
    };
    Some(StagePreset { id, name, objects, listener, room_size, walls, room_amount })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_params_place_every_part() {
        let s = StageSettings { enabled: true, ..Default::default() };
        let p = s.to_params(false);
        assert_eq!(p.len(), 133);
        assert_eq!(p[P_ENABLED], 1.0);
        assert_eq!(p[P_MODE], MODE_HEADPHONES);
        let b = s.room_box();
        assert!((p[P_ROOM_W] - b.width).abs() < 1e-6);
        for kind in 0..KIND_COUNT {
            let at = P_OBJECTS + kind * COPIES * OBJECT_STRIDE;
            assert!(p[at + 3] > 0.9, "kind {kind} is silent");
            assert_eq!(p[at + OBJECT_STRIDE + 3], 0.0, "kind {kind} has a second copy");
        }
    }

    #[test]
    fn speakers_mode_and_off() {
        let mut s = StageSettings { enabled: true, ..Default::default() };
        assert_eq!(s.to_params(true)[P_MODE], MODE_SPEAKERS);
        s.on_speakers = StageSpeakers::Keep3D;
        assert_eq!(s.to_params(true)[P_MODE], MODE_HEADPHONES);
        s.on_speakers = StageSpeakers::Off;
        assert_eq!(s.to_params(true)[P_ENABLED], 0.0);
        assert_eq!(s.to_params(false)[P_ENABLED], 1.0);
    }

    #[test]
    fn copies_share_the_level_and_solo_mutes_the_rest() {
        let mut s = StageSettings::default();
        let id = s.add_object(StageSource::Vocal).unwrap();
        let p = s.to_params(false);
        assert!((p[P_OBJECTS + 3] - 0.5).abs() < 1e-6);
        assert!((p[P_OBJECTS + OBJECT_STRIDE + 3] - 0.5).abs() < 1e-6);
        s.objects.iter_mut().find(|o| o.id == id).unwrap().solo = true;
        let p = s.to_params(false);
        assert_eq!(p[P_OBJECTS + 3], 0.0);
        assert!(p[P_OBJECTS + OBJECT_STRIDE + 3] > 0.0);
        let left = P_OBJECTS + KIND_LEFT * COPIES * OBJECT_STRIDE;
        assert_eq!(p[left + 3], 0.0);
    }

    #[test]
    fn add_and_remove_keep_limits() {
        let mut s = StageSettings::default();
        for _ in 0..3 {
            assert!(s.add_object(StageSource::Sub).is_some());
        }
        assert!(s.add_object(StageSource::Sub).is_none());
        let only_vocal = s.objects.iter().find(|o| o.source == StageSource::Vocal).unwrap().id;
        assert!(!s.remove_object(only_vocal));
        let a_sub = s.objects.iter().find(|o| o.source == StageSource::Sub).unwrap().id;
        assert!(s.remove_object(a_sub));
        assert!(s.preset_id.is_none());
        assert!(s.apply_preset("hall"));
        assert_eq!(s.walls, StageWalls::Concrete);
    }

    #[test]
    fn presets_and_box() {
        for (id, _) in PRESETS {
            let p = preset(id).unwrap();
            assert!(StageSource::ALL.iter().all(|src| p.objects.iter().any(|o| o.source == *src)), "{id}");
        }
        let small = StageSettings { room_size: 0.0, ..Default::default() }.room_box();
        let big = StageSettings { room_size: 1.0, ..Default::default() }.room_box();
        assert!((small.width - 3.5).abs() < 1e-4 && (big.width - 22.0).abs() < 1e-3);
        assert!((big.height - 9.0).abs() < 1e-4);
    }

    #[test]
    fn guesses_outputs_and_keeps_choices() {
        assert!(!guess_speaker("Headphones (Realtek(R) Audio)"));
        assert!(guess_speaker("LG TV (NVIDIA High Definition Audio)"));
        assert!(guess_speaker("Speakers (Realtek(R) Audio)"));
        assert!(!guess_speaker("Galaxy Buds2 Pro"));
        assert!(!guess_speaker("USB Audio DAC"));
        let mut s = StageSettings::default();
        s.output_kinds.insert("Speakers (Realtek(R) Audio)".into(), false);
        assert!(!s.is_speaker("Speakers (Realtek(R) Audio)"));
    }

    #[test]
    fn sanitize_repairs_hand_edits() {
        let mut s = StageSettings::default();
        s.objects.retain(|o| o.source != StageSource::Sub);
        s.objects[0].x = f32::NAN;
        s.objects[1].id = s.objects[0].id;
        s.room_size = 7.0;
        s.sanitize();
        assert_eq!(s.room_size, 1.0);
        assert_eq!(s.objects[0].x, 0.0);
        assert!(s.objects.iter().any(|o| o.source == StageSource::Sub));
        let mut ids: Vec<u32> = s.objects.iter().map(|o| o.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), s.objects.len());
    }

    #[test]
    fn old_json_loads() {
        let s: StageSettings = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        assert!(s.enabled);
        assert_eq!(s.objects.len(), 6);
    }
}
