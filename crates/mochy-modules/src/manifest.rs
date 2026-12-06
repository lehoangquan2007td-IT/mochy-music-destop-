//! `manifest.json`, the file every module describes itself with (port of
//! Android `WebModuleManifest.kt` + `ManifestSettings.kt`, format in the
//! wiki's `modules-manifest` / `modules-settings` pages).
//!
//! Parsing is forgiving like Android's: unknown fields are ignored, `"12"`
//! and `12` both work, so do `"true"` and `true`. Parts only the Android app
//! can draw (players, glass shaders, nav bars, pages, code…) are noted so the
//! module's page can say so, and otherwise skipped.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::sanitize::clean_text;

/// What a manifest can be at most; anything bigger isn't one.
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
const MAX_SETTINGS: usize = 64;
const MAX_OPTIONS: usize = 64;
const MAX_LOOK: usize = 64;
const MAX_PROCESSORS: usize = 32;

/// Top-level fields only the Android app knows how to draw.
const ANDROID_ONLY: [&str; 13] =
    ["player", "players", "bar", "mini", "glass", "pages", "actions", "floating", "background", "appBackground", "sheet", "menu", "sheets"];
/// Fields that make a manifest a module rather than a website's install manifest.
const MODULE_KEYS: [&str; 16] = [
    "resources", "look", "player", "players", "bar", "mini", "font", "pages", "actions", "glass", "floating", "background", "appBackground",
    "sheet", "menu", "audio",
];
const SITE_KEYS: [&str; 4] = ["start_url", "display", "short_name", "icons"];

/// How a setting is drawn on the module's page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    /// Round rows to pick one.
    Select,
    /// A switch.
    Toggle,
    /// A line to type in.
    Text,
    /// A number between `min` and `max` (kept as text, like Android).
    Slider,
}

/// One option of a select.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingOption {
    pub value: String,
    pub label: String,
    pub description: String,
    /// The look this option lays over the module's look while picked.
    pub look: Vec<(String, String)>,
}

/// One of the module's own settings.
#[derive(Debug, Clone, PartialEq)]
pub struct Setting {
    pub key: String,
    pub label: String,
    pub kind: FieldKind,
    /// What it starts as (the field default, already worked out).
    pub default: String,
    pub options: Vec<SettingOption>,
    pub description: String,
    pub hint: String,
    /// A toggle's look while it's on.
    pub look: Vec<(String, String)>,
    pub min: f32,
    pub max: f32,
    pub step: Option<f32>,
}

impl Setting {
    /// The look this setting puts on at `value`.
    pub fn look_at(&self, value: &str) -> Vec<(String, String)> {
        match self.kind {
            FieldKind::Toggle if value.eq_ignore_ascii_case("true") => self.look.clone(),
            FieldKind::Select => self.options.iter().find(|o| o.value == value).map(|o| o.look.clone()).unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    fn changes_look(&self, raw: &Map<String, Value>) -> bool {
        !self.look.is_empty()
            || raw.get("glass").is_some()
            || raw.get("options").and_then(Value::as_array).is_some_and(|opts| {
                opts.iter().any(|o| o.get("look").is_some_and(Value::is_object) || o.get("glass").is_some_and(Value::is_object))
            })
    }
}

/// A module's own font (`"font": { "regular", "bold", "scope" }`).
#[derive(Debug, Clone, PartialEq)]
pub struct FontSpec {
    pub regular: String,
    pub bold: Option<String>,
    /// `"scope": "app"`: every screen, not only the (Android) player.
    pub whole_app: bool,
}

/// One mixer effect of an audio module (`"audio": [ ... ]`).
#[derive(Debug, Clone, PartialEq)]
pub struct AudioProcessor {
    pub id: String,
    pub name: String,
    pub category: Option<String>,
    pub description: Option<String>,
    /// Path of the `.eel` script inside the zip.
    pub script: Option<String>,
    /// A signed native library (Android code modules only; skipped here).
    pub native: bool,
    pub presets: Vec<(String, Vec<(String, f32)>)>,
}

/// A parsed manifest.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: Option<String>,
    pub icon: Option<String>,
    pub banner: Option<String>,
    /// Lower-cased resource names (`search`, `stream`, `lyrics`, `metadata`).
    pub resources: BTreeSet<String>,
    /// The look, in the manifest's order, values as text.
    pub look: Vec<(String, String)>,
    pub settings: Vec<Setting>,
    /// Only from a zip: the service its songs / lyrics / song info come from.
    pub url: Option<String>,
    /// Only from a zip: Android code inside it (never run here).
    pub code: Option<String>,
    pub font: Option<FontSpec>,
    pub audio: Vec<AudioProcessor>,
    /// The manifest has an `audio` part (even an empty or broken one).
    pub has_audio: bool,
    /// Parts present that only the Android app draws.
    pub android_only: Vec<&'static str>,
    changes_look: bool,
}

/// A JSON value as it goes in a query string / setting value: `320` stays
/// `320`, `true` is `"true"`; null, objects and arrays have no such form.
pub fn as_text(v: &Value) -> Option<String> {
    let s = match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => return None,
    };
    (!s.trim().is_empty()).then_some(s)
}

fn text(o: &Map<String, Value>, key: &str, max: usize) -> Option<String> {
    o.get(key).and_then(as_text).map(|s| clean_text(&s, max, false)).filter(|s| !s.is_empty())
}

fn number(v: Option<&Value>) -> Option<f32> {
    match v? {
        Value::Number(n) => n.as_f64().map(|f| f as f32),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|f: &f32| f.is_finite())
}

fn look_map(v: Option<&Value>) -> Vec<(String, String)> {
    let Some(Value::Object(o)) = v else { return Vec::new() };
    o.iter()
        .take(MAX_LOOK)
        .filter_map(|(k, v)| as_text(v).map(|t| (clean_text(k, 64, false), clean_text(&t, 200, false))))
        .collect()
}

fn parse_setting(v: &Value) -> Option<Setting> {
    let o = v.as_object()?;
    let key = text(o, "key", 64)?;
    let options: Vec<SettingOption> = o
        .get("options")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .take(MAX_OPTIONS)
                .filter_map(|opt| {
                    let (value, obj) = match opt {
                        Value::Object(m) => (m.get("value").and_then(as_text)?, Some(m)),
                        other => (as_text(other)?, None),
                    };
                    let value = clean_text(&value, 200, false);
                    Some(SettingOption {
                        label: obj.and_then(|m| text(m, "label", 80)).unwrap_or_else(|| value.clone()),
                        description: obj.and_then(|m| text(m, "description", 300)).unwrap_or_default(),
                        look: obj.map(|m| look_map(m.get("look"))).unwrap_or_default(),
                        value,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let raw_default = o.get("default").and_then(as_text).map(|s| clean_text(&s, 500, false));
    let ty = o.get("type").and_then(Value::as_str).map(|s| s.trim().to_ascii_lowercase());
    let kind = match ty.as_deref() {
        Some("select" | "list" | "choice") => FieldKind::Select,
        Some("toggle" | "switch" | "bool" | "boolean") => FieldKind::Toggle,
        Some("text" | "string" | "input") => FieldKind::Text,
        Some("slider" | "range" | "number") => FieldKind::Slider,
        _ if !options.is_empty() => FieldKind::Select,
        _ if raw_default.as_deref().is_some_and(|d| d.eq_ignore_ascii_case("true") || d.eq_ignore_ascii_case("false")) => FieldKind::Toggle,
        _ => FieldKind::Text,
    };
    let min = number(o.get("min")).unwrap_or(0.0);
    let max = number(o.get("max")).filter(|m| *m > min).unwrap_or(min + 1.0);
    let step = number(o.get("step")).filter(|s| *s > 0.0 && *s < max - min);
    let default = match kind {
        FieldKind::Select => raw_default.or_else(|| options.first().map(|o| o.value.clone())).unwrap_or_default(),
        FieldKind::Toggle => raw_default.map(|d| d.to_ascii_lowercase()).unwrap_or_else(|| "false".into()),
        FieldKind::Text => raw_default.unwrap_or_default(),
        FieldKind::Slider => raw_default
            .and_then(|d| d.parse::<f32>().ok())
            .map(|d| d.clamp(min, max))
            .unwrap_or(min)
            .to_string(),
    };
    let label = text(o, "label", 80).unwrap_or_else(|| {
        let mut c = key.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    });
    Some(Setting {
        label,
        kind,
        default,
        options,
        description: text(o, "description", 300).unwrap_or_default(),
        hint: text(o, "hint", 120).unwrap_or_default(),
        look: look_map(o.get("look")),
        min,
        max,
        step,
        key,
    })
}

fn parse_font(v: Option<&Value>) -> Option<FontSpec> {
    match v? {
        Value::String(s) => Some(FontSpec { regular: s.trim().to_owned(), bold: None, whole_app: false }),
        Value::Object(o) => Some(FontSpec {
            regular: o.get("regular").and_then(Value::as_str)?.trim().to_owned(),
            bold: o.get("bold").and_then(Value::as_str).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
            whole_app: o.get("scope").and_then(Value::as_str).is_some_and(|s| s.eq_ignore_ascii_case("app")),
        }),
        _ => None,
    }
    .filter(|f| !f.regular.is_empty())
}

fn valid_processor_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn parse_audio(v: Option<&Value>) -> Vec<AudioProcessor> {
    let list = match v {
        Some(Value::Array(a)) => a,
        Some(Value::Object(o)) => match o.get("processors") {
            Some(Value::Array(a)) => a,
            _ => return Vec::new(),
        },
        _ => return Vec::new(),
    };
    let mut out: Vec<AudioProcessor> = Vec::new();
    for p in list.iter().take(MAX_PROCESSORS) {
        let Some(o) = p.as_object() else { continue };
        let Some(id) = o.get("id").and_then(as_text).map(|s| s.trim().to_owned()).filter(|s| valid_processor_id(s)) else { continue };
        if out.iter().any(|x| x.id == id) {
            continue;
        }
        let presets = o
            .get("presets")
            .and_then(Value::as_array)
            .map(|ps| {
                ps.iter()
                    .take(32)
                    .filter_map(|p| {
                        let po = p.as_object()?;
                        let name = text(po, "name", 60)?;
                        let values = po
                            .get("values")
                            .and_then(Value::as_object)
                            .map(|vals| vals.iter().take(64).filter_map(|(k, v)| number(Some(v)).map(|n| (k.clone(), n))).collect())
                            .unwrap_or_default();
                        Some((name, values))
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.push(AudioProcessor {
            name: text(o, "name", 60).unwrap_or_else(|| id.clone()),
            category: text(o, "category", 60),
            description: text(o, "description", 200),
            script: o.get("script").and_then(Value::as_str).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
            native: o.get("native").is_some(),
            presets,
            id,
        });
    }
    out
}

impl Manifest {
    /// Parse a manifest; `None` when it isn't JSON, isn't an object or has
    /// neither an id nor a name.
    pub fn parse(text_in: &str) -> Option<Manifest> {
        if text_in.len() > MAX_MANIFEST_BYTES {
            return None;
        }
        let root: Value = serde_json::from_str(text_in.trim_start_matches('\u{feff}')).ok()?;
        let o = root.as_object()?;
        let id = text(o, "id", 80).unwrap_or_default();
        let name = text(o, "name", 60).unwrap_or_default();
        if id.is_empty() && name.is_empty() {
            return None;
        }
        let resources = o
            .get("resources")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|r| match r {
                        Value::Object(m) => m.get("name").and_then(as_text),
                        other => as_text(other),
                    })
                    .map(|s| s.trim().to_ascii_lowercase())
                    .take(16)
                    .collect()
            })
            .unwrap_or_default();
        let settings_raw: Vec<&Value> = o.get("settings").and_then(Value::as_array).map(|a| a.iter().take(MAX_SETTINGS).collect()).unwrap_or_default();
        let mut settings: Vec<Setting> = Vec::new();
        let mut settings_change_look = false;
        for raw in settings_raw {
            if let Some(s) = parse_setting(raw)
                && !settings.iter().any(|x| x.key.eq_ignore_ascii_case(&s.key))
            {
                settings_change_look |= raw.as_object().is_some_and(|m| s.changes_look(m));
                settings.push(s);
            }
        }
        let look = look_map(o.get("look"));
        let font = parse_font(o.get("font"));
        let android_only: Vec<&'static str> = ANDROID_ONLY.iter().copied().filter(|k| o.get(*k).is_some_and(|v| !v.is_null())).collect();
        let changes_look = !look.is_empty() || o.get("font").is_some() || !android_only.is_empty() || settings_change_look;
        Some(Manifest {
            version: text(o, "version", 30).unwrap_or_default(),
            description: o.get("description").and_then(as_text).map(|s| clean_text(&s, 300, true)).unwrap_or_default(),
            author: text(o, "author", 60),
            icon: o.get("icon").and_then(Value::as_str).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
            banner: o.get("banner").and_then(Value::as_str).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
            resources,
            look,
            settings,
            url: o.get("url").and_then(Value::as_str).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
            code: o.get("code").and_then(Value::as_str).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
            font,
            audio: parse_audio(o.get("audio")),
            has_audio: o.get("audio").is_some_and(|v| !v.is_null()),
            android_only,
            changes_look,
            id,
            name,
        })
    }

    /// A website's own `manifest.json` (install-to-home-screen), not a module.
    pub fn is_website(text_in: &str) -> bool {
        let Ok(Value::Object(o)) = serde_json::from_str::<Value>(text_in.trim_start_matches('\u{feff}')) else { return false };
        !MODULE_KEYS.iter().any(|k| o.contains_key(*k)) && SITE_KEYS.iter().any(|k| o.contains_key(*k))
    }

    /// Changes how Mochy looks (a look, a font, a player, settings carrying a look…).
    pub fn changes_look(&self) -> bool {
        self.changes_look
    }

    pub fn brings_audio(&self) -> bool {
        self.has_audio
    }

    /// A manifest that lists nothing is a song source (that's what most services are).
    pub fn plays_songs(&self) -> bool {
        (self.resources.is_empty() && !self.changes_look && !self.has_audio) || self.resources.contains("search")
    }

    pub fn has_lyrics(&self) -> bool {
        self.resources.contains("lyrics")
    }

    pub fn has_metadata(&self) -> bool {
        self.resources.contains("metadata")
    }

    /// Needs a server (songs, lyrics or song info).
    pub fn needs_service(&self) -> bool {
        ["search", "stream", "lyrics", "metadata"].iter().any(|r| self.resources.contains(*r))
    }

    pub fn display_name(&self) -> String {
        if self.name.is_empty() { self.id.clone() } else { self.name.clone() }
    }

    pub fn setting(&self, key: &str) -> Option<&Setting> {
        self.settings.iter().find(|s| s.key.eq_ignore_ascii_case(key))
    }

    /// The settings shown on the module's page (a song module keeps
    /// `quality` / `atmos` for Mochy's own choices, like Android).
    pub fn page_settings(&self) -> Vec<&Setting> {
        let skip_stream = self.plays_songs();
        self.settings
            .iter()
            .filter(|s| !(skip_stream && (s.key.eq_ignore_ascii_case("quality") || s.key.eq_ignore_ascii_case("atmos"))))
            .collect()
    }

    /// Each setting's value now: what was picked, else its default.
    pub fn current_values(&self, picked: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        self.settings.iter().map(|s| (s.key.clone(), picked.get(&s.key).cloned().unwrap_or_else(|| s.default.clone()))).collect()
    }

    /// The module's look with what the picked settings lay over it, in the
    /// manifest's order (Android `ManifestSettings.look`).
    pub fn effective_look(&self, picked: &BTreeMap<String, String>) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        let mut put = |k: &str, v: &str| match out.iter_mut().find(|(ok, _)| ok == k) {
            Some(slot) => slot.1 = v.to_owned(),
            None => out.push((k.to_owned(), v.to_owned())),
        };
        for (k, v) in &self.look {
            put(k, v);
        }
        let now = self.current_values(picked);
        for s in &self.settings {
            for (k, v) in s.look_at(now.get(&s.key).map(String::as_str).unwrap_or("")) {
                put(&k, &v);
            }
        }
        out
    }
}

/// People paste the manifest's own link as often as the service's: both end
/// up as the service's base (`https://host/path`, no trailing slash).
pub fn base_of(link: &str) -> Option<String> {
    let mut text = link.trim().to_owned();
    if text.is_empty() || text.chars().any(char::is_whitespace) {
        return None;
    }
    if !text.contains("://") {
        text = format!("https://{text}");
    }
    let mut url = url::Url::parse(&text).ok()?;
    if url.scheme() != "https" || url.host_str().is_none_or(str::is_empty) {
        return None;
    }
    url.set_fragment(None);
    let path = url.path().to_owned();
    let trimmed = match path.rsplit_once('/') {
        Some((head, last)) if last.to_ascii_lowercase().ends_with(".json") => head.to_owned(),
        _ => path,
    };
    url.set_path(trimmed.trim_end_matches('/'));
    Some(url.to_string().trim_end_matches('/').to_owned())
}

fn id_part(raw: &str) -> String {
    raw.to_lowercase().chars().map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-') { c } else { '-' }).take(80).collect()
}

/// `web.<id>`: a module added from a link can never replace a built-in one.
pub fn web_id(base: &str, manifest: &Manifest) -> String {
    let own = if manifest.id.is_empty() { url::Url::parse(base).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default() } else { manifest.id.clone() };
    format!("web.{}", id_part(&own))
}

/// `local.<id>`: a module from a zip without a service.
pub fn local_id(manifest: &Manifest) -> String {
    let own = if manifest.id.is_empty() { &manifest.name } else { &manifest.id };
    format!("local.{}", id_part(own))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIDNIGHT: &str = r##"{
      "id": "midnight", "name": "Midnight", "version": "1.0",
      "description": "Pure black, sharp corners, the turntable player",
      "author": "you", "icon": "icon.png",
      "look": { "playerStyle": "TURNTABLE", "pureBlack": "true", "thumbnailCornerRadius": 4 }
    }"##;

    #[test]
    fn parses_a_look_zip_manifest() {
        let m = Manifest::parse(MIDNIGHT).unwrap();
        assert_eq!(m.id, "midnight");
        assert_eq!(m.display_name(), "Midnight");
        assert_eq!(m.version, "1.0");
        assert_eq!(m.author.as_deref(), Some("you"));
        assert_eq!(m.icon.as_deref(), Some("icon.png"));
        assert_eq!(m.look, vec![("playerStyle".into(), "TURNTABLE".into()), ("pureBlack".into(), "true".into()), ("thumbnailCornerRadius".into(), "4".into())]);
        assert!(m.changes_look());
        assert!(!m.plays_songs());
        assert_eq!(local_id(&m), "local.midnight");
    }

    #[test]
    fn a_manifest_listing_nothing_is_a_song_source() {
        let m = Manifest::parse(r#"{"name":"My FLAC"}"#).unwrap();
        assert!(m.plays_songs());
        let lyrics = Manifest::parse(r#"{"id":"my-lyrics","resources":["lyrics"]}"#).unwrap();
        assert!(!lyrics.plays_songs() && lyrics.has_lyrics() && lyrics.needs_service());
        let objects = Manifest::parse(r#"{"id":"x","resources":[{"name":"Search"},{"name":"metadata"}]}"#).unwrap();
        assert!(objects.plays_songs() && objects.has_metadata());
    }

    #[test]
    fn needs_an_id_or_a_name() {
        assert!(Manifest::parse(r#"{"version":"1"}"#).is_none());
        assert!(Manifest::parse("not json").is_none());
        assert!(Manifest::parse("[1,2]").is_none());
        assert!(Manifest::parse(&format!(r#"{{"id":"x","pad":"{}"}}"#, "a".repeat(MAX_MANIFEST_BYTES))).is_none());
    }

    #[test]
    fn tells_a_website_from_a_module() {
        assert!(Manifest::is_website(r#"{"name":"Site","start_url":"/","display":"standalone","icons":[]}"#));
        assert!(!Manifest::is_website(r#"{"name":"Mod","resources":["search"],"icons":[]}"#));
        assert!(!Manifest::is_website(MIDNIGHT));
    }

    #[test]
    fn settings_work_out_their_kind_and_default() {
        let m = Manifest::parse(
            r#"{"id":"s","resources":["search","stream"],"settings":[
              {"key":"region","label":"Region","type":"select","default":"us","options":[{"value":"us","label":"United States"},{"value":"jp","label":"Japan","description":"Japanese catalog"}]},
              {"key":"token","label":"Your API key","type":"text","hint":"Paste it here"},
              {"key":"explicit","default":true},
              {"key":"mode","options":["a","b"]},
              {"key":"gain","type":"slider","min":-6,"max":6,"step":0.5,"default":9},
              {"key":"quality","options":["lossless","high"]},
              {"key":"region","label":"dupe"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(m.settings.len(), 6);
        let region = m.setting("region").unwrap();
        assert_eq!((region.kind, region.default.as_str(), region.options[1].description.as_str()), (FieldKind::Select, "us", "Japanese catalog"));
        assert_eq!(m.setting("token").unwrap().kind, FieldKind::Text);
        assert_eq!(m.setting("token").unwrap().hint, "Paste it here");
        let explicit = m.setting("explicit").unwrap();
        assert_eq!((explicit.kind, explicit.default.as_str(), explicit.label.as_str()), (FieldKind::Toggle, "true", "Explicit"));
        let mode = m.setting("mode").unwrap();
        assert_eq!((mode.kind, mode.default.as_str()), (FieldKind::Select, "a"));
        let gain = m.setting("gain").unwrap();
        assert_eq!((gain.kind, gain.min, gain.max, gain.step, gain.default.as_str()), (FieldKind::Slider, -6.0, 6.0, Some(0.5), "6"));
        // a song module keeps quality / atmos for Mochy's own choices
        assert!(m.page_settings().iter().all(|s| s.key != "quality"));
        assert!(!m.changes_look());
    }

    #[test]
    fn settings_can_carry_a_look() {
        let m = Manifest::parse(
            r##"{"id":"g","settings":[
              {"key":"style","type":"select","default":"pink","options":[
                {"value":"pink","label":"Pink","look":{"accentColor":"#FF6FB5"}},
                {"value":"blue","label":"Blue","look":{"accentColor":"#4A90FF"}}]},
              {"key":"soft","type":"toggle","default":"false","look":{"thumbnailCornerRadius":"22"}}
            ],"look":{"accentColor":"#000000","pureBlack":"true"}}"##,
        )
        .unwrap();
        assert!(m.changes_look());
        assert!(!m.plays_songs());
        let mut picked = BTreeMap::new();
        assert_eq!(m.effective_look(&picked), vec![("accentColor".into(), "#FF6FB5".into()), ("pureBlack".into(), "true".into())]);
        picked.insert("style".into(), "blue".into());
        picked.insert("soft".into(), "true".into());
        let look = m.effective_look(&picked);
        assert!(look.contains(&("accentColor".into(), "#4A90FF".into())));
        assert!(look.contains(&("thumbnailCornerRadius".into(), "22".into())));
    }

    #[test]
    fn notes_android_only_parts_and_reads_audio_and_font() {
        let m = Manifest::parse(
            r#"{"id":"warm","name":"Warm things","player":{"blocks":[]},"glass":{"shader":"g.agsl"},"code":"module.apk",
                "font":{"regular":"fonts/Sora.ttf","bold":"fonts/Sora-Bold.ttf","scope":"app"},
                "audio":[{"id":"tape","name":"Tape warmth","script":"dsp/tape.eel","presets":[{"name":"Gentle","values":{"drive":3,"tone":"-10"}}]},
                         {"id":"bad id!","script":"x.eel"},{"id":"wide","script":"dsp/wide.eel"},{"id":"tape","script":"dupe.eel"},{"id":"objects","native":"libfx.so"}]}"#,
        )
        .unwrap();
        assert_eq!(m.android_only, vec!["player", "glass"]);
        assert_eq!(m.code.as_deref(), Some("module.apk"));
        let f = m.font.as_ref().unwrap();
        assert!(f.whole_app && f.regular == "fonts/Sora.ttf" && f.bold.as_deref() == Some("fonts/Sora-Bold.ttf"));
        assert!(m.brings_audio());
        let ids: Vec<&str> = m.audio.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, vec!["tape", "wide", "objects"]);
        assert_eq!(m.audio[0].presets, vec![("Gentle".to_string(), vec![("drive".to_string(), 3.0), ("tone".to_string(), -10.0)])]);
        assert_eq!(m.audio[1].name, "wide");
        assert!(m.audio[2].native);
    }

    #[test]
    fn manifest_text_is_sanitized() {
        let m = Manifest::parse("{\"id\":\"x\",\"name\":\"Ev\\u0007il\\u202e\",\"description\":\"line1\\nline2\"}").unwrap();
        assert_eq!(m.name, "Evil");
        assert_eq!(m.description, "line1\nline2");
    }

    #[test]
    fn base_of_links_and_manifests() {
        assert_eq!(base_of("https://my-flac.example").as_deref(), Some("https://my-flac.example"));
        assert_eq!(base_of("https://my-flac.example/").as_deref(), Some("https://my-flac.example"));
        assert_eq!(base_of("my-flac.example").as_deref(), Some("https://my-flac.example"));
        assert_eq!(base_of("https://you.github.io/glass/manifest.json").as_deref(), Some("https://you.github.io/glass"));
        assert_eq!(base_of("https://x.example/api/?key=1#frag").as_deref(), Some("https://x.example/api?key=1"));
        assert!(base_of("http://x.example").is_none());
        assert!(base_of("ftp://x.example").is_none());
        assert!(base_of("").is_none());
        assert!(base_of("not a link").is_none());
    }

    #[test]
    fn ids_get_a_prefix() {
        let m = Manifest::parse(r#"{"id":"My FLAC!"}"#).unwrap();
        assert_eq!(web_id("https://x.example", &m), "web.my-flac-");
        let nameless = Manifest::parse(r#"{"name":"Thing"}"#).unwrap();
        assert_eq!(web_id("https://Svc.Example.com", &nameless), "web.svc.example.com");
        assert_eq!(local_id(&nameless), "local.thing");
    }
}
