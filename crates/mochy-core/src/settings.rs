//! App settings — a typed subset of the Android DataStore keys (spec §5.3).
//! Persisted as a JSON file by mochy-storage.

use serde::{Deserialize, Serialize};

/// YouTube audio quality tiers (spec §2.5). MVP uses Auto/Low/Medium/High.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AudioQuality {
    #[default]
    Auto,
    Low,
    Medium,
    High,
    Lossless,
    HiResLossless,
    DolbyAtmos,
}

/// Android `RepeatMode` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RepeatMode {
    Off,
    #[default]
    All,
    One,
}

/// Transition modes (spec §4.8). Desktop MVP implements simple fade.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TransitionMode {
    AutoCrossfade,
    #[default]
    Crossmix,
    ManualCrossfade,
    Off,
}

/// UI language (Settings → Appearance). UI strings are English by default;
/// the Vietnamese table lives in the app (`ui/i18n.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    En,
    Vi,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    /// UI language (English / Tiếng Việt).
    pub language: Language,
    /// Dynamic accent extracted from artwork (Palette+Score, spec §7.4).
    pub dynamic_theme: bool,
    /// Manual accent override as `0xRRGGBB`, when not following artwork.
    pub selected_theme_color: Option<u32>,
    /// Pure black surfaces instead of near-black.
    pub pure_black: bool,
    pub thumbnail_corner_radius: f32,
    /// Motion scale multiplier (Android `animationSpeed`).
    pub animation_speed: f32,
    /// Reduce transparency/blur-heavy effects for performance.
    pub disable_blur: bool,
    /// Built-in looks that are on (Settings → Modules → Look & Glass
    /// modules: `builtin-liquid-glass`, `builtin-oled-obsidian`, …).
    pub looks: Vec<String>,
    // ---- customisation page (Android `CustomisationScreen`) ----
    /// How strong the frosted glass is, px (Android `BlurStrengthPxKey`, 10–50).
    #[serde(default = "default_blur_strength")]
    pub blur_strength: f32,
    /// Glass quality (Android `BlurQualityKey`).
    #[serde(default)]
    pub blur_quality: BlurQuality,
    /// Layout of album / playlist headers (Android `PlaylistStyleKey`).
    #[serde(default)]
    pub playlist_style: PlaylistStyle,
    /// Layout of the top of Home (Android `HomeStyleKey`).
    #[serde(default)]
    pub home_style: HomeStyle,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            language: Language::default(),
            dynamic_theme: true,
            selected_theme_color: None,
            pure_black: false,
            thumbnail_corner_radius: 8.0,
            animation_speed: 1.0,
            disable_blur: false,
            looks: Vec::new(),
            blur_strength: DEFAULT_BLUR_STRENGTH,
            blur_quality: BlurQuality::default(),
            playlist_style: PlaylistStyle::default(),
            home_style: HomeStyle::default(),
        }
    }
}

/// Cover rounding range and default, px (Settings → Customisation).
pub const COVER_RADIUS_MAX: f32 = 32.0;
pub const COVER_RADIUS_DEFAULT: f32 = 8.0;
/// Glass strength range and default, px.
pub const BLUR_STRENGTH_MIN: f32 = 10.0;
pub const BLUR_STRENGTH_MAX: f32 = 50.0;
pub const DEFAULT_BLUR_STRENGTH: f32 = 25.0;
/// Animation speed stops of the customisation slider (Android `AnimationSpeeds`).
pub const ANIMATION_SPEEDS: [f32; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];

fn default_blur_strength() -> f32 {
    DEFAULT_BLUR_STRENGTH
}

impl Appearance {
    /// Clamp the customisation values into their ranges (NaN → default).
    pub fn sanitize(&mut self) {
        let fix = |v: &mut f32, lo: f32, hi: f32, d: f32| *v = if v.is_finite() { v.clamp(lo, hi) } else { d };
        fix(&mut self.thumbnail_corner_radius, 0.0, COVER_RADIUS_MAX, COVER_RADIUS_DEFAULT);
        fix(&mut self.blur_strength, BLUR_STRENGTH_MIN, BLUR_STRENGTH_MAX, DEFAULT_BLUR_STRENGTH);
        fix(&mut self.animation_speed, 0.25, 4.0, 1.0);
    }
}

/// Index of the [`ANIMATION_SPEEDS`] stop a speed sits on (the first stop at
/// or above it, the last one past the end — Android `AnimationSection`).
pub fn animation_speed_stop(speed: f32) -> usize {
    ANIMATION_SPEEDS.iter().position(|s| *s >= speed - 0.01).unwrap_or(ANIMATION_SPEEDS.len() - 1)
}

/// "1x", "1.25x" (Android `animationSpeedLabel`).
pub fn animation_speed_label(speed: f32) -> String {
    let t = format!("{:.2}", speed);
    let t = t.trim_end_matches('0').trim_end_matches('.');
    format!("{t}x")
}

/// Glass quality: fewer frost layers on `Low` (smoother on slow GPUs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BlurQuality {
    Low,
    #[default]
    High,
}

/// Album / playlist header layout (Android `PlaylistStyle`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PlaylistStyle {
    /// The cover as a wide banner across the top, the title over its foot.
    Flow,
    /// The framed cover beside the title (the desktop's original header).
    #[default]
    Classic,
    /// No cover: a compact title over a soft wash of the theme colour.
    Minimal,
}

impl PlaylistStyle {
    pub const ALL: [PlaylistStyle; 3] = [PlaylistStyle::Flow, PlaylistStyle::Classic, PlaylistStyle::Minimal];
}

/// The top of Home (Android `HomeStyle`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HomeStyle {
    /// The radio card and the recommendations card.
    #[default]
    Mochyy,
    /// "Start listening": a grid of songs to pick up.
    ListenNow,
    /// "Hop in": tiles of your playlists.
    HopIn,
}

impl HomeStyle {
    pub const ALL: [HomeStyle; 3] = [HomeStyle::Mochyy, HomeStyle::ListenNow, HomeStyle::HopIn];
}

/// How synced lyrics move (Android `LyricsMotionStyle`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LyricsMotionStyle {
    /// Style 1: words rise as they're sung, long notes glow, lines cascade.
    #[default]
    Motion,
    /// Style 2: a wave runs across the sung words, the list scrolls as one piece.
    Legacy,
    /// Style 1's rise without the glow.
    Boring,
    /// Style 2's sweep without the glow or the wave.
    Plain,
}

impl LyricsMotionStyle {
    pub const ALL: [LyricsMotionStyle; 4] = [LyricsMotionStyle::Motion, LyricsMotionStyle::Legacy, LyricsMotionStyle::Boring, LyricsMotionStyle::Plain];

    /// Words rise into place as they're sung (and the lines cascade).
    pub fn rises_words(self) -> bool {
        matches!(self, LyricsMotionStyle::Motion | LyricsMotionStyle::Boring)
    }

    /// Held notes glow (Style 2 also waves).
    pub fn shaded(self) -> bool {
        matches!(self, LyricsMotionStyle::Motion | LyricsMotionStyle::Legacy)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Playback {
    pub audio_quality: AudioQuality,
    /// Normalization via stream loudness (Android `audioNormalization`).
    pub audio_normalization: bool,
    pub skip_silence: bool,
    /// 0.0–1.0 linear volume, restored across runs.
    pub player_volume: f32,
    pub shuffle_mode: bool,
    pub repeat_mode: RepeatMode,
    /// Stream failure auto-skip timeout, ms (0 = disabled).
    pub stream_failure_timeout: u32,
    pub auto_skip_next_on_error: bool,
    pub transition_mode: TransitionMode,
    /// Crossfade duration seconds (used by MANUAL_CROSSFADE).
    pub crossfade_duration_secs: f32,
    pub data_saver: bool,
    /// Output device name (`None` = system default).
    pub output_device: Option<String>,
    // ---- autoplay (Android `InfiniteQueueKey`, cc63155d) ----
    /// Keep playing similar songs (radio) after a playlist / album / list
    /// ends. A song's own radio always carries on, whatever this says.
    pub autoplay: bool,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            audio_quality: AudioQuality::Auto,
            audio_normalization: false,
            skip_silence: false,
            player_volume: 1.0,
            shuffle_mode: false,
            repeat_mode: RepeatMode::All,
            stream_failure_timeout: 0,
            auto_skip_next_on_error: true,
            transition_mode: TransitionMode::Crossmix,
            crossfade_duration_secs: 5.0,
            data_saver: false,
            output_device: None,
            autoplay: true,
        }
    }
}

/// Audio Lab (spec §4.2) — MVP subset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioLab {
    pub eq: crate::eq::EqSettings,
    /// Loudness processor.
    pub loudness_enabled: bool,
    /// LoudnessAudioProcessor boost, dB (clamp 0–12, default 4).
    pub loudness_boost_db: f32,
    /// LoudnessAudioProcessor compression 0–1 (default 0.3).
    pub loudness_compression: f32,
    /// Exponential volume curve: gain = limit * v^exponent (Android `VolumeCurve`).
    pub volume_curve_enabled: bool,
    pub volume_curve_exponent: f32,
    pub volume_curve_limit: f32,
    /// ReplayGain Track mode, preamp dB (default 3).
    pub normalize_replay_gain: bool,
    pub normalize_preamp_db: f32,
    /// Playback speed factor 0.1–8.0.
    pub speed: f32,
    pub preserve_pitch: bool,
    /// Pitch shift in semitones (−12..+12), applied with speed (spec §4.7).
    pub pitch_semitones: f32,
    pub reverb: ReverbSettings,
    pub spatial: SpatialSettings,
    /// User-saved EQ presets (Android `presets` key).
    pub user_presets: Vec<crate::eq::UserEqPreset>,
    // ---- 3D Sims / 8D / Liveprog (crate::stage, crate::lab_extras) ----
    #[serde(default)]
    pub stage: crate::stage::StageSettings,
    #[serde(default)]
    pub eight_d: crate::lab_extras::EightDSettings,
    #[serde(default)]
    pub liveprog: crate::lab_extras::LiveprogSettings,
    // ---- Audio Lab mixer (Android fx engine, 2dd95d71 / 5f0b55d0) ----
    /// Buses, sends and effect chains of the mixer.
    #[serde(default)]
    pub mixer: crate::mixer::MixerSettings,
    /// Whole mixes saved under a name.
    #[serde(default)]
    pub mixer_presets: Vec<crate::mixer::MixPreset>,
}

impl Default for AudioLab {
    fn default() -> Self {
        Self {
            eq: crate::eq::EqSettings::default(),
            loudness_enabled: false,
            loudness_boost_db: 4.0,
            loudness_compression: 0.3,
            volume_curve_enabled: false,
            volume_curve_exponent: 2.0,
            volume_curve_limit: 1.0,
            normalize_replay_gain: true,
            normalize_preamp_db: 3.0,
            speed: 1.0,
            preserve_pitch: false,
            pitch_semitones: 0.0,
            reverb: ReverbSettings::default(),
            spatial: SpatialSettings::default(),
            user_presets: Vec::new(),
            // 3D Sims / 8D / Liveprog
            stage: Default::default(),
            eight_d: Default::default(),
            liveprog: Default::default(),
            mixer: crate::mixer::MixerSettings::default(),
            mixer_presets: Vec::new(),
        }
    }
}

/// Freeverb-style reverb (spec §4.2 `ReverbSettings`, presets §4.6).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReverbSettings {
    pub enabled: bool,
    pub mix: f32,
    pub room_size: f32,
    pub damping: f32,
    pub wet: f32,
    pub dry: f32,
    pub width: f32,
    pub pre_delay_ms: f32,
    pub low_cut_hz: f32,
    pub preset_id: String,
    // ---- reverb engines (Android fx/reverb: Space, Progenitor 2) ----
    /// Which room runs: the classic Freeverb above, Space or Progenitor.
    #[serde(default)]
    pub engine: ReverbEngine,
    /// Space knobs in the effect's own order (empty = its defaults).
    #[serde(default)]
    pub space: Vec<f32>,
    /// Progenitor 2 knobs in the effect's own order (empty = its defaults).
    #[serde(default)]
    pub progenitor: Vec<f32>,
}

/// The reverb card's engines; Classic is the original Freeverb room.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReverbEngine {
    #[default]
    Classic,
    Space,
    Progenitor,
}

impl Default for ReverbSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            mix: 0.5,
            room_size: 0.55,
            damping: 0.45,
            wet: 0.6,
            dry: 1.0,
            width: 1.0,
            pre_delay_ms: 12.0,
            low_cut_hz: 180.0,
            preset_id: "room".into(),
            engine: ReverbEngine::Classic,
            space: Vec::new(),
            progenitor: Vec::new(),
        }
    }
}

/// Reverb presets (spec §4.6):
/// (id, name, mix, room_size, damping, wet, width, pre_delay_ms, low_cut_hz).
#[rustfmt::skip]
pub const REVERB_PRESETS: &[(&str, &str, f32, f32, f32, f32, f32, f32, f32)] = &[
    ("room",      "Room",      0.5,  0.55, 0.45, 0.6,  1.0, 12.0, 180.0),
    ("studio",    "Studio",    0.4,  0.3,  0.65, 0.45, 0.8, 5.0,  250.0),
    ("bathroom",  "Bathroom",  0.5,  0.42, 0.05, 0.7,  0.6, 2.0,  120.0),
    ("plate",     "Plate",     0.45, 0.65, 0.1,  0.55, 1.0, 0.0,  300.0),
    ("hall",      "Hall",      0.5,  0.78, 0.35, 0.6,  1.0, 25.0, 150.0),
    ("cathedral", "Cathedral", 0.55, 0.95, 0.2,  0.7,  1.0, 40.0, 120.0),
    ("stadium",   "Stadium",   0.6,  0.9,  0.5,  0.65, 1.0, 60.0, 200.0),
    ("dreamy",    "Dreamy",    0.7,  0.93, 0.6,  0.85, 1.0, 30.0, 300.0),
];

impl ReverbSettings {
    /// Settings for a preset id (keeps `enabled`).
    pub fn from_preset(id: &str, enabled: bool) -> Option<Self> {
        REVERB_PRESETS.iter().find(|p| p.0 == id).map(|p| Self {
            enabled,
            mix: p.2,
            room_size: p.3,
            damping: p.4,
            wet: p.5,
            dry: 1.0,
            width: p.6,
            pre_delay_ms: p.7,
            low_cut_hz: p.8,
            preset_id: p.0.into(),
            ..Self::default()
        })
    }
}

/// Spatial processor (spec §4.2 `SpatialSettings`, constants §4.6).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpatialSettings {
    /// Headphone crossfeed.
    pub crossfeed_enabled: bool,
    pub crossfeed_cutoff_hz: f32,
    pub crossfeed_feed_db: f32,
    /// Virtual speakers (spherical-head model).
    pub virtual_speakers: bool,
    pub speaker_angle_deg: f32,
    pub surround: bool,
    /// Sum to mono.
    pub mono: bool,
    /// Stereo width 0 (mono) – 2 (extra wide); 1 = unchanged.
    pub width: f32,
    /// How much of the crossfeed / virtual speakers is mixed in, 0–1 (Android `amount`).
    pub amount: f32,
}

impl Default for SpatialSettings {
    fn default() -> Self {
        Self {
            crossfeed_enabled: false,
            crossfeed_cutoff_hz: 700.0,
            crossfeed_feed_db: 4.5,
            virtual_speakers: false,
            speaker_angle_deg: 30.0,
            surround: false,
            mono: false,
            width: 1.0,
            amount: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricsSettings {
    pub show: bool,
    /// Provider order as serialized ids (see mochy-lyrics ProviderId).
    pub provider_order: Vec<String>,
    /// Per-song/line offset feedback, ms.
    pub text_size: f32,
    pub line_spacing: f32,
    /// Sync compensation applied to every song, on top of the per-song offset.
    /// Negative delays the lyrics — for output devices whose latency the OS
    /// does not report (Bluetooth, TV, DSP-heavy drivers).
    pub global_offset_ms: i32,
    /// Translation, romanization and display options (lyrics extras).
    #[serde(default)]
    pub extras: LyricsExtras,
    /// Floating desktop lyrics (always-on-top overlay window).
    #[serde(default)]
    pub floating: FloatingLyricsSettings,
}

/// Legacy look switch (before themes); `TextOnly` maps to [`FloatingTheme::TextOnly`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FloatingLyricsStyle {
    #[default]
    Card,
    TextOnly,
}

/// Shape of the floating lyrics window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FloatingLayout {
    /// A slim bar: the sung line and the next one.
    #[default]
    Bar,
    /// A large landscape card: artwork, lyrics, progress and controls.
    Wide,
    /// A portrait card like a phone or a music player.
    Tall,
}

/// Visual theme of the floating lyrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FloatingTheme {
    /// Dark rounded glass card (iOS Live Activity).
    #[default]
    Ios,
    Glass,
    Minimal,
    MacOs,
    NeoBrutal,
    RetroY2k,
    Spotify,
    Editorial,
    /// Just the text with a soft shadow.
    TextOnly,
}

impl FloatingTheme {
    pub const ALL: [FloatingTheme; 9] = [
        Self::Ios,
        Self::Glass,
        Self::Minimal,
        Self::MacOs,
        Self::NeoBrutal,
        Self::RetroY2k,
        Self::Spotify,
        Self::Editorial,
        Self::TextOnly,
    ];
}

/// Picture of the large layouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FloatingArtwork {
    /// The album cover.
    #[default]
    Cover,
    /// A spinning vinyl record with the cover as its label.
    Vinyl,
    /// The cover filling the whole card behind the text.
    Backdrop,
    /// No picture.
    Hidden,
}

/// Device drawn around the portrait layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FloatingDevice {
    #[default]
    Plain,
    /// A phone body with a pill-shaped island.
    Phone,
    /// A pocket music player with a screen and a click wheel.
    Pod,
}

/// Floating desktop lyrics (Settings → Floating lyrics).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FloatingLyricsSettings {
    pub enabled: bool,
    /// Locked: clicks pass through to whatever is behind (unlock from the app or tray).
    pub locked: bool,
    pub layout: FloatingLayout,
    pub theme: FloatingTheme,
    /// Read from older settings files only (see [`FloatingLyricsSettings::sanitize`]).
    #[serde(skip_serializing)]
    pub style: FloatingLyricsStyle,
    pub artwork: FloatingArtwork,
    pub device: FloatingDevice,
    /// Size of the sung line in the bar, in points (scales the other layouts).
    pub font_size: f32,
    /// Bar width, in points.
    pub width: f32,
    /// Background opacity, 0..1.
    pub opacity: f32,
    /// Bar: show the next line under the current one.
    pub two_lines: bool,
    /// Bar: show the cover.
    pub show_cover: bool,
    /// Last window position (screen points); `None` = bottom centre.
    pub position: Option<[f32; 2]>,
    /// Landscape card size, in points.
    pub wide_size: [f32; 2],
    /// Portrait card size, in points.
    pub tall_size: [f32; 2],
}

impl Default for FloatingLyricsSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            locked: false,
            layout: FloatingLayout::Bar,
            theme: FloatingTheme::Ios,
            style: FloatingLyricsStyle::Card,
            artwork: FloatingArtwork::Cover,
            device: FloatingDevice::Plain,
            font_size: 24.0,
            width: 640.0,
            opacity: 0.82,
            two_lines: true,
            show_cover: true,
            position: None,
            wide_size: [720.0, 270.0],
            tall_size: [330.0, 600.0],
        }
    }
}

impl FloatingLyricsSettings {
    pub const FONT_MIN: f32 = 14.0;
    pub const FONT_MAX: f32 = 48.0;
    pub const WIDTH_MIN: f32 = 360.0;
    pub const WIDTH_MAX: f32 = 1400.0;
    pub const WIDE_MIN: [f32; 2] = [480.0, 200.0];
    pub const WIDE_MAX: [f32; 2] = [1600.0, 800.0];
    pub const TALL_MIN: [f32; 2] = [260.0, 420.0];
    pub const TALL_MAX: [f32; 2] = [720.0, 1200.0];

    /// Clamp values a hand-edited settings file could break; carry the old
    /// text-only switch over to the theme.
    pub fn sanitize(&mut self) {
        if self.style == FloatingLyricsStyle::TextOnly {
            self.theme = FloatingTheme::TextOnly;
            self.style = FloatingLyricsStyle::Card;
        }
        self.font_size = self.font_size.clamp(Self::FONT_MIN, Self::FONT_MAX);
        self.width = self.width.clamp(Self::WIDTH_MIN, Self::WIDTH_MAX);
        self.opacity = self.opacity.clamp(0.0, 1.0);
        let clamp2 = |v: &mut [f32; 2], lo: [f32; 2], hi: [f32; 2]| {
            for k in 0..2 {
                v[k] = if v[k].is_finite() { v[k].clamp(lo[k], hi[k]) } else { lo[k] };
            }
        };
        clamp2(&mut self.wide_size, Self::WIDE_MIN, Self::WIDE_MAX);
        clamp2(&mut self.tall_size, Self::TALL_MIN, Self::TALL_MAX);
        if self.position.is_some_and(|[x, y]| !x.is_finite() || !y.is_finite()) {
            self.position = None;
        }
    }
}

impl Default for LyricsSettings {
    fn default() -> Self {
        Self {
            show: true,
            provider_order: Vec::new(),
            text_size: 1.0,
            line_spacing: 1.0,
            global_offset_ms: 0,
            extras: LyricsExtras::default(),
            floating: FloatingLyricsSettings::default(),
        }
    }
}

/// Horizontal placement of lyric lines (Android `LyricsPosition`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LyricsTextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// Weight of the lyric lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LyricsFontWeight {
    Regular,
    Medium,
    Semibold,
    #[default]
    Bold,
}

/// Lyrics extras: readings, translation and display options (Android `LyricsRomanize*Key`,
/// `Translate*Key`, `LyricsTextPositionKey`, blur keys…).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricsExtras {
    /// Show a romanized reading under lines in Japanese, Korean, Chinese, Cyrillic, Hindi…
    pub romanize: bool,
    /// Languages switched off individually (mochy-lyrics `RomanizeLang::id`, e.g. `"zh"`).
    pub romanize_disabled: Vec<String>,
    /// Show the romanization as the line itself, with the original underneath.
    pub romanize_as_main: bool,
    /// Translate every song automatically (Android "translate the whole session").
    pub translate_auto: bool,
    /// Target language (Google Translate code, e.g. "en", "vi").
    pub translate_language: String,
    /// Source language, "auto" to detect.
    pub translate_source: String,
    pub align: LyricsTextAlign,
    pub font_weight: LyricsFontWeight,
    /// Soft blur on lines far from the active one.
    pub blur_inactive: bool,
    /// How much inactive lines are dimmed, 0 (not at all) – 1 (strongly).
    pub dim_inactive: f32,
    /// Size of the translation / romanization line relative to the lyric line.
    pub sub_line_scale: f32,
    /// Click a line to seek to it.
    pub click_to_seek: bool,
    /// How the lines move (Settings → Customisation → Lyrics animation).
    #[serde(default)]
    pub motion_style: LyricsMotionStyle,
}

impl Default for LyricsExtras {
    fn default() -> Self {
        Self {
            romanize: true,
            romanize_disabled: Vec::new(),
            romanize_as_main: false,
            translate_auto: false,
            translate_language: "en".into(),
            translate_source: "auto".into(),
            align: LyricsTextAlign::Left,
            font_weight: LyricsFontWeight::Bold,
            blur_inactive: true,
            dim_inactive: 0.5,
            sub_line_scale: 0.55,
            click_to_seek: true,
            motion_style: LyricsMotionStyle::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Misc {
    /// YTM content country used for browse responses.
    pub content_country: String,
    /// Keep queued track list across restarts.
    pub persistent_queue: bool,
    /// Window size/position memory.
    pub window_width: f32,
    pub window_height: f32,
    pub window_maximized: bool,
    /// Closing the window keeps the app (and music) running in the
    /// notification area; reopen it from the tray icon.
    pub run_in_background: bool,
    /// The ID card intro was shown once (after updating / first run, the app
    /// opens the Mochy page with "Edit profile" up to set a name and picture).
    pub profile_intro_done: bool,
}

impl Default for Misc {
    fn default() -> Self {
        Self {
            content_country: String::new(),
            persistent_queue: true,
            window_width: 0.0,
            window_height: 0.0,
            window_maximized: false,
            run_in_background: false,
            profile_intro_done: false,
        }
    }
}

/// Root settings object (JSON file `settings.json` in the data dir).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AppSettings {
    pub appearance: Appearance,
    pub playback: Playback,
    pub audio_lab: AudioLab,
    pub lyrics: LyricsSettings,
    pub misc: Misc,
    /// Downloads / offline / stream cache (Settings → Downloads).
    #[serde(default)]
    pub downloads: crate::download_settings::DownloadSettings,
    /// Now Playing styles and look (desktop port of the player customisation).
    pub player: crate::player_look::PlayerLook,
    /// Discord presence + scrobbling (see `crate::integrations`).
    #[serde(default)]
    pub integrations: crate::integrations::IntegrationSettings,
    /// Transitions, transport fades, skip silence, sleep timer (the mode,
    /// crossfade length and skip-silence switch stay in `playback`).
    #[serde(default)]
    pub transitions: TransitionSettings,
    /// Signed-in YouTube account: sync and home feed options (the session
    /// itself is stored encrypted outside the settings file).
    #[serde(default)]
    pub youtube_account: YoutubeAccountSettings,
    /// Taste profile ("Gu của bạn"): radio ordering and excluded playlists.
    #[serde(default)]
    pub taste: TasteSettings,
    /// Auto-update preferences (GitHub Releases).
    #[serde(default)]
    pub updates: UpdateSettings,
    // --- backups ---
    /// Backup & restore (local zip + WebDAV cloud backup schedule).
    #[serde(default)]
    pub backup: crate::backup_settings::BackupSettings,
    // --- end backups ---
    // ---- UI agent: fonts + first-run setup ---------------------------------
    /// App fonts per role (Settings → Font; Android font customizer).
    #[serde(default)]
    pub fonts: crate::fonts::FontSettings,
    /// First-run setup (onboarding). Missing in old files = already done.
    #[serde(default)]
    pub onboarding: OnboardingSettings,
}

/// First-run setup state. `Default` is "done" so existing users (whose
/// settings.json predates the flag) never see it; the app clears it when it
/// starts without a settings file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OnboardingSettings {
    pub completed: bool,
}

impl Default for OnboardingSettings {
    fn default() -> Self {
        Self { completed: true }
    }
}

/// Settings → Updates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    /// Automatically check GitHub Releases on startup.
    pub auto_check: bool,
    /// Version string the user chose to skip (e.g. "0.1.7").
    pub ignored_version: Option<String>,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self { auto_check: true, ignored_version: None }
    }
}

/// Taste profile options.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TasteSettings {
    /// Order radio results by the taste profile (liked artists first,
    /// songs you keep skipping out).
    pub rerank_radio: bool,
    /// Local playlist ids whose songs don't count towards the profile.
    pub excluded_playlists: Vec<String>,
}

impl Default for TasteSettings {
    fn default() -> Self {
        Self { rerank_radio: true, excluded_playlists: Vec::new() }
    }
}

/// Settings → YouTube account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct YoutubeAccountSettings {
    /// Pull liked songs, playlists, albums and artists when the app starts
    /// (at most every few hours).
    pub sync_on_start: bool,
    /// Show the mixes from the youtube.com home page on Home.
    pub home_mixes: bool,
    /// Also show music videos from the youtube.com home page (guessed from
    /// the channel: official artist, Topic, VEVO).
    pub home_music_videos: bool,
    /// Show the account's YouTube Music history on Home.
    pub home_history: bool,
}

impl Default for YoutubeAccountSettings {
    fn default() -> Self {
        Self { sync_on_start: true, home_mixes: true, home_music_videos: false, home_history: true }
    }
}

/// `CrossmixLength` (scale 0.6 / 1 / 1.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CrossmixLength {
    Short,
    #[default]
    Medium,
    Long,
}

impl CrossmixLength {
    pub fn scale(self) -> f32 {
        match self {
            CrossmixLength::Short => 0.6,
            CrossmixLength::Medium => 1.0,
            CrossmixLength::Long => 1.5,
        }
    }
}

/// `CrossmixTempoMatch` (max speed-up 0.6 % / 4 % / 10 %).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CrossmixTempoMatch {
    Off,
    Gentle,
    #[default]
    Full,
}

impl CrossmixTempoMatch {
    pub fn max_speed_up(self) -> f32 {
        match self {
            CrossmixTempoMatch::Off => 0.006,
            CrossmixTempoMatch::Gentle => 0.04,
            CrossmixTempoMatch::Full => 0.10,
        }
    }
}

/// Transition / fade settings (Android `transportFade*`, `crossfadeGapless`,
/// `crossmix*`, `skipSilenceInstant`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TransitionSettings {
    /// Fades on play / pause / skip / seek.
    pub transport_fade: bool,
    /// Transport fade length, seconds (0.5–10, default 2).
    pub transport_fade_secs: f32,
    /// No crossfade between consecutive songs of one album (gapless instead).
    pub gapless_albums: bool,
    pub crossmix_length: CrossmixLength,
    pub crossmix_tempo_match: CrossmixTempoMatch,
    /// One style for every mix (`None` = the planner picks); a style id.
    pub crossmix_style: Option<String>,
    pub crossmix_stunts: bool,
    pub crossmix_always_mix: bool,
    /// Skip silence: jump through long silences with 15 s hops.
    pub skip_silence_instant: bool,
    /// Sleep timer fade-out, seconds.
    pub sleep_fade_secs: f32,
    /// Last minutes picked in the sleep timer.
    pub sleep_last_minutes: u32,
    // --- Mix It / crossmix without tempo change ---
    /// Crossmix never changes a song's speed: only songs already at one
    /// tempo lock (Android `CrossmixSettings.stretches = false`).
    #[serde(default)]
    pub crossmix_no_tempo_change: bool,
}

impl Default for TransitionSettings {
    fn default() -> Self {
        Self {
            transport_fade: true,
            transport_fade_secs: 2.0,
            gapless_albums: true,
            crossmix_length: CrossmixLength::Medium,
            crossmix_tempo_match: CrossmixTempoMatch::Full,
            crossmix_style: None,
            crossmix_stunts: true,
            crossmix_always_mix: true,
            skip_silence_instant: false,
            sleep_fade_secs: 10.0,
            sleep_last_minutes: 30,
            crossmix_no_tempo_change: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn customisation_fields_default_for_old_files() {
        let s: AppSettings = serde_json::from_str(r#"{"appearance": {"pure_black": true, "thumbnail_corner_radius": 12.0}, "lyrics": {"extras": {"romanize": false}}}"#).unwrap();
        assert!(s.appearance.pure_black);
        assert_eq!(s.appearance.thumbnail_corner_radius, 12.0);
        assert_eq!(s.appearance.blur_strength, DEFAULT_BLUR_STRENGTH);
        assert_eq!(s.appearance.blur_quality, BlurQuality::High);
        assert_eq!(s.appearance.playlist_style, PlaylistStyle::Classic);
        assert_eq!(s.appearance.home_style, HomeStyle::Mochyy);
        assert!(!s.lyrics.extras.romanize);
        assert_eq!(s.lyrics.extras.motion_style, LyricsMotionStyle::Motion);
    }

    #[test]
    fn customisation_fields_round_trip() {
        let mut s = AppSettings::default();
        s.appearance.playlist_style = PlaylistStyle::Flow;
        s.appearance.home_style = HomeStyle::HopIn;
        s.appearance.blur_quality = BlurQuality::Low;
        s.appearance.blur_strength = 40.0;
        s.lyrics.extras.motion_style = LyricsMotionStyle::Plain;
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""playlist_style":"flow""#) && json.contains(r#""home_style":"hop_in""#), "{json}");
        let back: AppSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn appearance_sanitize_and_speed_stops() {
        let mut a = Appearance { thumbnail_corner_radius: 99.0, blur_strength: f32::NAN, animation_speed: 0.0, ..Default::default() };
        a.sanitize();
        assert_eq!(a.thumbnail_corner_radius, COVER_RADIUS_MAX);
        assert_eq!(a.blur_strength, DEFAULT_BLUR_STRENGTH);
        assert_eq!(a.animation_speed, 0.25);
        assert_eq!(animation_speed_stop(1.0), 2);
        assert_eq!(animation_speed_stop(0.3), 0);
        assert_eq!(animation_speed_stop(4.0), ANIMATION_SPEEDS.len() - 1);
        assert_eq!(animation_speed_stop(1.1), 3);
        assert_eq!(animation_speed_label(1.0), "1x");
        assert_eq!(animation_speed_label(1.25), "1.25x");
        assert_eq!(animation_speed_label(0.5), "0.5x");
        assert!(LyricsMotionStyle::Motion.rises_words() && LyricsMotionStyle::Motion.shaded());
        assert!(!LyricsMotionStyle::Legacy.rises_words() && LyricsMotionStyle::Legacy.shaded());
        assert!(LyricsMotionStyle::Boring.rises_words() && !LyricsMotionStyle::Boring.shaded());
        assert!(!LyricsMotionStyle::Plain.rises_words() && !LyricsMotionStyle::Plain.shaded());
    }

    #[test]
    fn taste_settings_default_for_old_files() {
        let s: AppSettings = serde_json::from_str(r#"{"misc": {"persistent_queue": false}}"#).unwrap();
        assert!(s.taste.rerank_radio);
        assert!(s.taste.excluded_playlists.is_empty());
        let s: AppSettings = serde_json::from_str(r#"{"taste": {"excluded_playlists": ["LPabcdefgh"]}}"#).unwrap();
        assert!(s.taste.rerank_radio);
        assert_eq!(s.taste.excluded_playlists, ["LPabcdefgh"]);
    }

    #[test]
    fn autoplay_defaults_on_for_old_files() {
        let s: AppSettings = serde_json::from_str(r#"{"playback": {"audio_quality": "High"}}"#).unwrap();
        assert!(s.playback.autoplay);
        let s: AppSettings = serde_json::from_str(r#"{"playback": {"autoplay": false}}"#).unwrap();
        assert!(!s.playback.autoplay);
    }

    #[test]
    fn floating_lyrics_old_text_only_maps_to_theme() {
        let mut f: FloatingLyricsSettings = serde_json::from_str(r#"{"enabled": true, "style": "text_only"}"#).unwrap();
        f.sanitize();
        assert_eq!(f.theme, FloatingTheme::TextOnly);
        // the legacy field is not written back
        assert!(!serde_json::to_string(&f).unwrap().contains("\"style\""));
        let mut f = FloatingLyricsSettings { wide_size: [10.0, f32::NAN], ..Default::default() };
        f.sanitize();
        assert_eq!(f.wide_size, FloatingLyricsSettings::WIDE_MIN);
    }

    // ---- UI agent: onboarding flag ----
    #[test]
    fn existing_settings_files_skip_onboarding() {
        let s: AppSettings = serde_json::from_str(r#"{"misc": {"persistent_queue": false}}"#).unwrap();
        assert!(s.onboarding.completed);
        assert!(AppSettings::default().onboarding.completed);
        let s: AppSettings = serde_json::from_str(r#"{"onboarding": {"completed": false}}"#).unwrap();
        assert!(!s.onboarding.completed);
    }
}
