//! Mix It (Android `db/entities/PlaylistTransition.kt`, `mixit/MixItModels.kt`):
//! user-crafted DJ transitions between consecutive songs of a local playlist.
//!
//! Transitions are stored by song ids (not row positions) so reordering a
//! playlist keeps each transition attached to its pair, and playback looks
//! them up straight from the queue's current / next song. Pairs without a
//! row fall back to the playlist's [`MixItFallback`].

use serde::{Deserialize, Serialize};

/// One custom transition from `from_song_id` into `to_song_id` inside
/// `playlist_id`. Effect / beat-match names are the Android enum names
/// (`CROSSFADE`, `ECHO`, `AUTO`, …), parsed by `mochy_audio::crossmix::mixit`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaylistTransition {
    pub playlist_id: String,
    pub from_song_id: String,
    pub to_song_id: String,
    /// Where the transition window begins in Song 1 (ms, anywhere in the song).
    pub out_start_ms: i64,
    /// Where Song 2 sits at the left edge of the window (ms, anywhere in Song 2).
    pub in_start_ms: i64,
    /// Window width in ms (0.5 s .. 28 s).
    pub duration_ms: i64,
    /// Outgoing Song 1 effect (`MixItEffect` name).
    pub out_effect: String,
    /// Incoming Song 2 effect (`MixItEffect` name).
    pub in_effect: String,
    /// 0..1 position in the window where Song 1 starts fading down.
    pub out_fade_start: f32,
    /// 0..1 position where Song 1 reaches silence.
    pub out_fade_end: f32,
    /// 0..1 position where Song 2 starts fading up.
    pub in_fade_start: f32,
    /// 0..1 position where Song 2 reaches full volume.
    pub in_fade_end: f32,
    /// `MixItBeatMatchMode` name.
    pub beat_match_mode: String,
    /// Snap drags / window resizing to detected beats and bars.
    pub snap_to_beat: bool,
    /// Hand the kick / bass from Song 1 to Song 2 at `swap_frac`.
    pub bass_swap: bool,
    /// 0..1 crossover point where the bass hands over.
    pub swap_frac: f32,
    /// Fine phase adjustment (−200..+200 ms).
    pub beat_nudge_ms: i32,
    /// Manual speed for Song 2 (0 = automatic from `beat_match_mode`).
    pub custom_speed_ratio: f32,
    /// Friendly badge shown on the playlist connector.
    pub preset_name: Option<String>,
    /// Song 1 stem levels during the transition (0 cut .. 1 full).
    pub out_voice_level: f32,
    pub out_bass_level: f32,
    pub out_instrument_level: f32,
    /// Song 2 stem levels during the transition.
    pub in_voice_level: f32,
    pub in_bass_level: f32,
    pub in_instrument_level: f32,
    /// Unix ms of the last edit (a changed transition is re-planned).
    pub updated_at: i64,
}

impl Default for PlaylistTransition {
    fn default() -> Self {
        Self {
            playlist_id: String::new(),
            from_song_id: String::new(),
            to_song_id: String::new(),
            out_start_ms: 0,
            in_start_ms: 0,
            duration_ms: 8_000,
            out_effect: "CROSSFADE".into(),
            in_effect: "CROSSFADE".into(),
            out_fade_start: 0.12,
            out_fade_end: 0.92,
            in_fade_start: 0.08,
            in_fade_end: 0.85,
            beat_match_mode: "AUTO".into(),
            snap_to_beat: true,
            bass_swap: true,
            swap_frac: 0.5,
            beat_nudge_ms: 0,
            custom_speed_ratio: 0.0,
            preset_name: None,
            out_voice_level: 1.0,
            out_bass_level: 1.0,
            out_instrument_level: 1.0,
            in_voice_level: 1.0,
            in_bass_level: 1.0,
            in_instrument_level: 1.0,
            updated_at: 0,
        }
    }
}

impl PlaylistTransition {
    /// A default transition for a pair (Android constructor defaults).
    pub fn new(playlist_id: &str, from: &str, to: &str, out_start_ms: i64, in_start_ms: i64) -> Self {
        Self {
            playlist_id: playlist_id.into(),
            from_song_id: from.into(),
            to_song_id: to.into(),
            out_start_ms,
            in_start_ms,
            ..Default::default()
        }
    }
}

/// What unconfigured pairs of a Mix It playlist do (`MixItFallbackMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MixItFallback {
    /// Follow Settings → Transitions.
    #[default]
    AppDefault,
    /// Automatic CrossMix DJ transitions.
    Crossmix,
    /// Simple 5-second fade.
    AutoCrossfade,
    /// Straight through, no overlap.
    Off,
}

impl MixItFallback {
    pub const ALL: [MixItFallback; 4] = [MixItFallback::AppDefault, MixItFallback::Crossmix, MixItFallback::AutoCrossfade, MixItFallback::Off];

    /// Android enum name (stored in the DB).
    pub fn name(self) -> &'static str {
        match self {
            MixItFallback::AppDefault => "APP_DEFAULT",
            MixItFallback::Crossmix => "CROSSMIX",
            MixItFallback::AutoCrossfade => "AUTO_CROSSFADE",
            MixItFallback::Off => "OFF",
        }
    }

    pub fn from_name(name: Option<&str>) -> Self {
        Self::ALL.into_iter().find(|f| Some(f.name()) == name).unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            MixItFallback::AppDefault => "Your Transition Setting",
            MixItFallback::Crossmix => "CrossMix",
            MixItFallback::AutoCrossfade => "Auto Crossfade",
            MixItFallback::Off => "No Transition",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            MixItFallback::AppDefault => "Follows whatever you chose in Settings → Transitions",
            MixItFallback::Crossmix => "Smart automatic DJ transitions for unconfigured songs",
            MixItFallback::AutoCrossfade => "Simple 5-second smooth fade between unconfigured songs",
            MixItFallback::Off => "Play unconfigured songs straight through with no overlap",
        }
    }
}

/// A playlist's Mix It switch, fallback and transitions.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlaylistMixIt {
    pub enabled: bool,
    pub fallback: MixItFallback,
    pub transitions: Vec<PlaylistTransition>,
}

impl PlaylistMixIt {
    pub fn get(&self, from: &str, to: &str) -> Option<&PlaylistTransition> {
        self.transitions.iter().find(|t| t.from_song_id == from && t.to_song_id == to)
    }

    /// Insert or replace the transition for its pair.
    pub fn upsert(&mut self, t: PlaylistTransition) {
        match self.transitions.iter_mut().find(|x| x.from_song_id == t.from_song_id && x.to_song_id == t.to_song_id) {
            Some(x) => *x = t,
            None => self.transitions.push(t),
        }
    }

    pub fn remove(&mut self, from: &str, to: &str) {
        self.transitions.retain(|t| !(t.from_song_id == from && t.to_song_id == to));
    }

    /// Custom transitions that still connect consecutive songs of `order`.
    pub fn active_count(&self, order: &[&str]) -> usize {
        order.windows(2).filter(|w| self.get(w[0], w[1]).is_some()).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transition_json_defaults_for_missing_fields() {
        let t: PlaylistTransition = serde_json::from_str(r#"{"playlist_id":"LP","from_song_id":"a","to_song_id":"b","out_start_ms":5}"#).unwrap();
        assert_eq!(t.out_start_ms, 5);
        assert_eq!(t.duration_ms, 8_000);
        assert_eq!(t.out_effect, "CROSSFADE");
        assert_eq!(t.in_voice_level, 1.0);
        assert!(t.bass_swap);
    }

    #[test]
    fn fallback_names_roundtrip() {
        for f in MixItFallback::ALL {
            assert_eq!(MixItFallback::from_name(Some(f.name())), f);
        }
        assert_eq!(MixItFallback::from_name(None), MixItFallback::AppDefault);
        assert_eq!(MixItFallback::from_name(Some("junk")), MixItFallback::AppDefault);
    }

    #[test]
    fn pairs_upsert_and_count() {
        let mut m = PlaylistMixIt::default();
        m.upsert(PlaylistTransition::new("LP", "a", "b", 1, 2));
        m.upsert(PlaylistTransition::new("LP", "b", "c", 1, 2));
        m.upsert(PlaylistTransition { duration_ms: 4_000, ..PlaylistTransition::new("LP", "a", "b", 1, 2) });
        assert_eq!(m.transitions.len(), 2);
        assert_eq!(m.get("a", "b").unwrap().duration_ms, 4_000);
        assert_eq!(m.active_count(&["a", "b", "c"]), 2);
        assert_eq!(m.active_count(&["b", "a", "c"]), 0);
        m.remove("a", "b");
        assert!(m.get("a", "b").is_none());
    }
}
