//! Audio Lab extras that sit beside the core chain: 8D audio (Android
//! `EightDSettings`) and Liveprog (a JamesDSP EEL2 script with knobs).
//! 3D Sims lives in [`crate::stage`].

use serde::{Deserialize, Serialize};

/// 8D audio: the song panned slowly around the head, with a room under it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EightDSettings {
    pub enabled: bool,
    /// Turns per second, 0.05–0.5.
    pub rotation_speed_hz: f32,
    /// How far round the pan swings, 0–1.
    pub depth: f32,
    /// The room under it, 0–1 (0 = none; < 0.4 small, < 0.75 medium, else large hall).
    pub reverb_level: f32,
}

impl Default for EightDSettings {
    fn default() -> Self {
        EightDSettings { enabled: false, rotation_speed_hz: 0.15, depth: 0.85, reverb_level: 0.4 }
    }
}

impl EightDSettings {
    pub const CHILL: EightDSettings = EightDSettings { enabled: true, rotation_speed_hz: 0.08, depth: 0.45, reverb_level: 0.2 };
    pub const BALANCED: EightDSettings = EightDSettings { enabled: true, rotation_speed_hz: 0.15, depth: 0.85, reverb_level: 0.4 };
    pub const EXTREME: EightDSettings = EightDSettings { enabled: true, rotation_speed_hz: 0.5, depth: 1.0, reverb_level: 0.85 };

    pub fn normalized(&self) -> Self {
        let fin = |v: f32, lo: f32, hi: f32, d: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        EightDSettings {
            enabled: self.enabled,
            rotation_speed_hz: fin(self.rotation_speed_hz, 0.05, 0.5, 0.15),
            depth: fin(self.depth, 0.0, 1.0, 0.85),
            reverb_level: fin(self.reverb_level, 0.0, 1.0, 0.4),
        }
    }

    /// On, with exactly a preset's values.
    pub fn matches(&self, preset: &EightDSettings) -> bool {
        self.enabled
            && self.rotation_speed_hz == preset.rotation_speed_hz
            && self.depth == preset.depth
            && self.reverb_level == preset.reverb_level
    }
}

/// Liveprog: one EEL2 script run over the song (desktop form of the
/// Android mixer's Liveprog slot).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LiveprogSettings {
    pub enabled: bool,
    /// Shown above the editor (the file name it came from, or typed).
    pub name: String,
    /// The applied script (the editor keeps its own unsaved copy).
    pub script: String,
    /// Knob values by variable name; missing knobs use the script's defaults.
    pub values: Vec<(String, f32)>,
}

impl LiveprogSettings {
    pub fn value_of(&self, var: &str) -> Option<f32> {
        self.values.iter().find(|(k, _)| k == var).map(|(_, v)| *v).filter(|v| v.is_finite())
    }

    pub fn set_value(&mut self, var: &str, v: f32) {
        match self.values.iter_mut().find(|(k, _)| k == var) {
            Some(slot) => slot.1 = v,
            None => self.values.push((var.to_string(), v)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eight_d_normalizes_and_matches_presets() {
        let s = EightDSettings { enabled: true, rotation_speed_hz: 3.0, depth: -1.0, reverb_level: f32::NAN };
        let n = s.normalized();
        assert_eq!((n.rotation_speed_hz, n.depth, n.reverb_level), (0.5, 0.0, 0.4));
        assert!(EightDSettings::CHILL.matches(&EightDSettings::CHILL));
        assert!(!EightDSettings { enabled: false, ..EightDSettings::CHILL }.matches(&EightDSettings::CHILL));
    }

    #[test]
    fn liveprog_values() {
        let mut l = LiveprogSettings::default();
        assert_eq!(l.value_of("dB"), None);
        l.set_value("dB", -3.0);
        l.set_value("dB", -4.0);
        assert_eq!(l.value_of("dB"), Some(-4.0));
        assert_eq!(l.values.len(), 1);
        let back: LiveprogSettings = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        assert_eq!(back, l);
    }
}
