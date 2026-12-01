//! App fonts (port of Android `AppFontMode.kt` / `AppFonts.kt`, the
//! multi-role font customizer): one font per role — Heading, Sub heading and
//! Global — chosen from the built-ins or from fonts the user imported, with a
//! weight (Auto / Light / Normal / Bold) and an italic switch where the font
//! has those styles.
//!
//! Stored as `settings.fonts`; every field has a default so old settings load
//! and render exactly like before (Inter, nothing overridden). The files of
//! imported fonts live in the app data dir (`custom-font/<uuid>.<ext>`); this
//! module only holds their records and the pure selection logic.

use serde::{Deserialize, Serialize};

/// Role id meaning "use the Global role's font" (heading / sub heading only).
pub const FOLLOW_GLOBAL: &str = "";
pub const BUILTIN_INTER: &str = "builtin:inter";
pub const BUILTIN_SYSTEM: &str = "builtin:system";
pub const BUILTIN_SERIF: &str = "builtin:serif";
pub const BUILTIN_MONO: &str = "builtin:mono";
pub const BUILTIN_BBH_BARTLE: &str = "builtin:bbh_bartle";

/// Every built-in font id, in picker order.
pub const BUILTIN_IDS: [&str; 5] = [BUILTIN_INTER, BUILTIN_SYSTEM, BUILTIN_SERIF, BUILTIN_MONO, BUILTIN_BBH_BARTLE];

/// Largest font file accepted on import (Android `MaxCustomFontBytes`).
pub const MAX_CUSTOM_FONT_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum FontRole {
    /// Page titles and big headlines.
    Heading,
    /// Section titles ("Recently played", settings groups).
    Subheading,
    /// Everything else: body text, buttons, lyrics.
    #[default]
    Global,
}

impl FontRole {
    pub const ALL: [FontRole; 3] = [FontRole::Heading, FontRole::Subheading, FontRole::Global];
}

/// Auto leaves every text style as the app draws it by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum RoleWeight {
    #[default]
    Auto,
    Light,
    Normal,
    Bold,
}

/// Which styles a font can really draw (no fake bold / slanting).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FontCapabilities {
    pub bold: bool,
    pub extra_bold: bool,
    pub italic: bool,
    pub light: bool,
}

impl FontCapabilities {
    pub fn has_any_style(&self) -> bool {
        self.bold || self.italic || self.light
    }
}

/// One role's choice.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct RoleFont {
    /// A built-in id, a custom font id (`custom:<uuid>`) or [`FOLLOW_GLOBAL`].
    pub font_id: String,
    pub weight: RoleWeight,
    /// `None` = as the app draws it; `Some(false)` only matters for roles
    /// that follow Global (to turn a global italic off for that role).
    pub italic: Option<bool>,
}

impl Default for RoleFont {
    fn default() -> Self {
        Self { font_id: FOLLOW_GLOBAL.into(), weight: RoleWeight::Auto, italic: None }
    }
}

impl RoleFont {
    pub fn with_id(id: &str) -> Self {
        Self { font_id: id.into(), ..Default::default() }
    }

    pub fn is_default_for(&self, role: FontRole) -> bool {
        let default_id = if role == FontRole::Global { BUILTIN_INTER } else { FOLLOW_GLOBAL };
        self.font_id == default_id && self.weight == RoleWeight::Auto && self.italic.is_none()
    }
}

/// One file of an imported font (a family can have several: regular, bold…).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomFace {
    /// File stem (a uuid); the file is `<file_id>.<ext>` in the font dir.
    pub file_id: String,
    /// `ttf` or `otf`.
    pub ext: String,
    /// OS/2 weight class of the default instance (100–900).
    pub weight: u16,
    pub italic: bool,
    /// `wght` axis range of a variable font.
    pub var_weight: Option<(f32, f32)>,
    /// Variable font with an `ital` axis.
    pub var_italic: bool,
    /// Variable font with a `slnt` axis: the slant to use for italic.
    pub var_slant: Option<f32>,
}

impl Default for CustomFace {
    fn default() -> Self {
        Self { file_id: String::new(), ext: "ttf".into(), weight: 400, italic: false, var_weight: None, var_italic: false, var_slant: None }
    }
}

impl CustomFace {
    pub fn file_name(&self) -> String {
        format!("{}.{}", self.file_id, self.ext)
    }

    pub fn is_variable(&self) -> bool {
        self.var_weight.is_some() || self.var_italic || self.var_slant.is_some()
    }
}

/// An imported font family.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CustomFont {
    /// `custom:<uuid>`.
    pub id: String,
    pub name: String,
    /// Lower-cased name used to group static faces of one family.
    pub family_key: String,
    pub faces: Vec<CustomFace>,
}

impl CustomFont {
    pub fn is_variable(&self) -> bool {
        self.faces.iter().any(CustomFace::is_variable)
    }

    pub fn capabilities(&self) -> FontCapabilities {
        capabilities_of(self.faces.iter().map(FaceMeta::from))
    }
}

/// What the selection logic needs to know about a face (custom or built-in).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceMeta {
    pub weight: u16,
    pub italic: bool,
    pub var_weight: Option<(f32, f32)>,
    pub var_italic: bool,
    pub var_slant: Option<f32>,
}

impl FaceMeta {
    pub const fn fixed(weight: u16, italic: bool) -> Self {
        Self { weight, italic, var_weight: None, var_italic: false, var_slant: None }
    }
}

impl From<&CustomFace> for FaceMeta {
    fn from(f: &CustomFace) -> Self {
        Self { weight: f.weight, italic: f.italic, var_weight: f.var_weight, var_italic: f.var_italic, var_slant: f.var_slant }
    }
}

/// Android `CustomFontRecord.capabilities()`.
pub fn capabilities_of(faces: impl IntoIterator<Item = FaceMeta>) -> FontCapabilities {
    let mut c = FontCapabilities::default();
    let mut weights: Vec<u16> = Vec::new();
    let (mut upright, mut italic_face) = (false, false);
    for f in faces {
        if let Some((lo, hi)) = f.var_weight {
            if lo <= 320.0 {
                c.light = true;
            }
            if hi >= 650.0 && lo < 650.0 {
                c.bold = true;
            }
            if hi >= 780.0 && lo < 780.0 {
                c.extra_bold = true;
            }
        }
        if f.var_italic || f.var_slant.is_some() {
            c.italic = true;
        }
        if !weights.contains(&f.weight) {
            weights.push(f.weight);
        }
        if f.italic {
            italic_face = true;
        } else {
            upright = true;
        }
    }
    if weights.len() > 1 {
        c.light |= weights.iter().any(|w| *w <= 350);
        c.bold |= weights.iter().any(|w| *w >= 650);
        c.extra_bold |= weights.iter().any(|w| *w >= 780);
    }
    if upright && italic_face {
        c.italic = true;
    }
    c
}

/// The face to draw `want` weight (and italic) with: index into `faces`
/// plus the variation coordinates to set on it (`wght`, `ital`, `slnt`).
#[derive(Debug, Clone, PartialEq)]
pub struct FacePick {
    pub index: usize,
    pub coords: Vec<([u8; 4], f32)>,
}

/// Closest face to `want` (100–900): faces of the wanted slant first, then a
/// variable face covering the weight, then the nearest weight class.
pub fn pick_face(faces: &[FaceMeta], want: u16, italic: bool) -> Option<FacePick> {
    if faces.is_empty() {
        return None;
    }
    let can_italic = |f: &FaceMeta| f.italic || f.var_italic || f.var_slant.is_some();
    let pool: Vec<usize> = if italic && faces.iter().any(can_italic) {
        (0..faces.len()).filter(|&i| can_italic(&faces[i])).collect()
    } else {
        let up: Vec<usize> = (0..faces.len()).filter(|&i| !faces[i].italic).collect();
        if up.is_empty() { (0..faces.len()).collect() } else { up }
    };
    let want_f = want as f32;
    let dist = |f: &FaceMeta| -> f32 {
        match f.var_weight {
            Some((lo, hi)) if want_f >= lo && want_f <= hi => 0.0,
            Some((lo, hi)) => (want_f - lo).abs().min((want_f - hi).abs()),
            None => (want_f - f.weight as f32).abs(),
        }
    };
    // Prefer heavier on ties (bold asks are about emphasis).
    let index = *pool
        .iter()
        .min_by(|&&a, &&b| {
            let (da, db) = (dist(&faces[a]), dist(&faces[b]));
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal).then(faces[b].weight.cmp(&faces[a].weight))
        })
        .expect("pool is never empty");
    let f = faces[index];
    let mut coords = Vec::new();
    if let Some((lo, hi)) = f.var_weight {
        coords.push((*b"wght", want_f.clamp(lo, hi)));
    }
    if italic && !f.italic {
        if f.var_italic {
            coords.push((*b"ital", 1.0));
        } else if let Some(s) = f.var_slant {
            coords.push((*b"slnt", s));
        }
    }
    Some(FacePick { index, coords })
}

/// Weight class a role draws a text style with: `auto` is the app's own
/// weight for that style, overridden by the role's Light / Normal / Bold.
pub fn resolve_weight(role_weight: RoleWeight, auto: u16, caps: FontCapabilities) -> u16 {
    match role_weight {
        RoleWeight::Auto => auto,
        RoleWeight::Normal => 400,
        RoleWeight::Light if caps.light => 300,
        RoleWeight::Bold if caps.bold => {
            if auto >= 700 && caps.extra_bold {
                800
            } else {
                auto.max(700)
            }
        }
        _ => auto,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FontSettings {
    pub global: RoleFont,
    pub heading: RoleFont,
    pub subheading: RoleFont,
    pub custom_fonts: Vec<CustomFont>,
}

impl Default for FontSettings {
    fn default() -> Self {
        Self {
            global: RoleFont::with_id(BUILTIN_INTER),
            heading: RoleFont::default(),
            subheading: RoleFont::default(),
            custom_fonts: Vec::new(),
        }
    }
}

impl FontSettings {
    pub fn role(&self, role: FontRole) -> &RoleFont {
        match role {
            FontRole::Heading => &self.heading,
            FontRole::Subheading => &self.subheading,
            FontRole::Global => &self.global,
        }
    }

    pub fn role_mut(&mut self, role: FontRole) -> &mut RoleFont {
        match role {
            FontRole::Heading => &mut self.heading,
            FontRole::Subheading => &mut self.subheading,
            FontRole::Global => &mut self.global,
        }
    }

    /// The font a role really draws with (resolving "Same as Global").
    pub fn effective_font_id(&self, role: FontRole) -> &str {
        let r = self.role(role);
        if role != FontRole::Global && r.font_id == FOLLOW_GLOBAL { &self.global.font_id } else { &r.font_id }
    }

    /// Weight of a role, inheriting Global's for "Same as Global" + Auto.
    pub fn effective_weight(&self, role: FontRole) -> RoleWeight {
        let r = self.role(role);
        if role != FontRole::Global && r.font_id == FOLLOW_GLOBAL && r.weight == RoleWeight::Auto {
            self.global.weight
        } else {
            r.weight
        }
    }

    /// Italic of a role, inheriting Global's unless the role says otherwise.
    pub fn effective_italic(&self, role: FontRole) -> bool {
        let r = self.role(role);
        match r.italic {
            Some(v) => v,
            None if role != FontRole::Global && r.font_id == FOLLOW_GLOBAL => self.global.italic == Some(true),
            None => false,
        }
    }

    pub fn custom(&self, id: &str) -> Option<&CustomFont> {
        self.custom_fonts.iter().find(|f| f.id == id)
    }

    /// Every role at its default: the app looks exactly like stock Mochy.
    pub fn is_default(&self) -> bool {
        FontRole::ALL.iter().all(|r| self.role(*r).is_default_for(*r))
    }

    /// Android `sanitizeAllRoles`: unknown fonts fall back (Global → Inter,
    /// others → Same as Global) and styles the font can't draw are dropped.
    /// `caps` gives a font id's capabilities (`None` = not available here).
    pub fn sanitize(&mut self, caps: impl Fn(&str) -> Option<FontCapabilities>) {
        let custom_caps = |s: &FontSettings, id: &str| s.custom(id).map(CustomFont::capabilities);
        let lookup = |s: &FontSettings, id: &str| custom_caps(s, id).or_else(|| if BUILTIN_IDS.contains(&id) { caps(id) } else { None });
        for role in [FontRole::Global, FontRole::Heading, FontRole::Subheading] {
            let follows = role != FontRole::Global && self.role(role).font_id == FOLLOW_GLOBAL;
            if !follows && lookup(self, &self.role(role).font_id.clone()).is_none() {
                self.role_mut(role).font_id = if role == FontRole::Global { BUILTIN_INTER.into() } else { FOLLOW_GLOBAL.into() };
            }
            let follows = role != FontRole::Global && self.role(role).font_id == FOLLOW_GLOBAL;
            let eff = self.effective_font_id(role).to_owned();
            let c = lookup(self, &eff).unwrap_or(FontCapabilities { bold: true, extra_bold: true, italic: false, light: false });
            let r = self.role_mut(role);
            r.weight = match r.weight {
                RoleWeight::Bold if c.bold => RoleWeight::Bold,
                RoleWeight::Light if c.light => RoleWeight::Light,
                RoleWeight::Normal if follows => RoleWeight::Normal,
                _ => RoleWeight::Auto,
            };
            r.italic = match r.italic {
                _ if !c.italic => None,
                Some(true) => Some(true),
                Some(false) if follows => Some(false),
                _ => None,
            };
        }
    }

    /// Remove a custom font; roles using it go back to their defaults.
    pub fn remove_custom(&mut self, id: &str) {
        self.custom_fonts.retain(|f| f.id != id);
        if self.global.font_id == id {
            self.global = RoleFont::with_id(BUILTIN_INTER);
        }
        for r in [&mut self.heading, &mut self.subheading] {
            if r.font_id == id {
                *r = RoleFont::default();
            }
        }
    }

    /// Add an imported face. Static faces sharing a family name join one
    /// font (so regular + bold + italic files unlock B and I together); a
    /// face with the same weight/slant replaces the old one. Returns the
    /// font id the face ended up in.
    pub fn add_face(&mut self, name: &str, face: CustomFace) -> String {
        let key = family_key(name, &face.file_id);
        if !face.is_variable()
            && let Some(f) = self.custom_fonts.iter_mut().find(|f| f.family_key == key && !f.is_variable())
        {
            f.faces.retain(|x| !(x.weight == face.weight && x.italic == face.italic));
            f.faces.push(face);
            return f.id.clone();
        }
        let id = format!("custom:{}", face.file_id);
        self.custom_fonts.push(CustomFont { id: id.clone(), name: name.to_owned(), family_key: key, faces: vec![face] });
        id
    }

    /// Every file name the records reference (the rest of the dir is stale).
    pub fn referenced_files(&self) -> Vec<String> {
        self.custom_fonts.iter().flat_map(|f| f.faces.iter().map(CustomFace::file_name)).collect()
    }
}

/// Android's `familyKey`: lower-case, runs of non-alphanumerics → one space.
pub fn family_key(name: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for ch in name.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            if gap && !out.is_empty() {
                out.push(' ');
            }
            out.push(ch);
            gap = false;
        } else {
            gap = true;
        }
    }
    if out.is_empty() { fallback.to_owned() } else { out }
}

/// Accepted file names on import (Android `isSupportedFontName`).
pub fn is_supported_font_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".ttf") || n.ends_with(".otf")
}

/// Standard TrueType, Apple TrueType and OpenType CFF single-font files
/// (Android `hasSupportedFontHeader`); collections (`ttcf`) are refused.
pub fn has_supported_font_header(bytes: &[u8]) -> bool {
    matches!(bytes.get(..4), Some([0, 1, 0, 0]) | Some(b"true") | Some(b"OTTO"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::AppSettings;

    fn all_caps(_: &str) -> Option<FontCapabilities> {
        Some(FontCapabilities { bold: true, extra_bold: false, italic: true, light: true })
    }

    #[test]
    fn old_settings_use_the_default_fonts() {
        let s: AppSettings = serde_json::from_str(r#"{"appearance":{"pure_black":true}}"#).unwrap();
        assert_eq!(s.fonts, FontSettings::default());
        assert!(s.fonts.is_default());
        assert_eq!(s.fonts.effective_font_id(FontRole::Heading), BUILTIN_INTER);
        let partial: FontSettings = serde_json::from_str(r#"{"heading":{"font_id":"builtin:serif"}}"#).unwrap();
        assert_eq!(partial.global.font_id, BUILTIN_INTER);
        assert_eq!(partial.heading.weight, RoleWeight::Auto);
        assert!(!partial.is_default());
    }

    #[test]
    fn headers_and_names() {
        assert!(has_supported_font_header(&[0, 1, 0, 0, 9]));
        assert!(has_supported_font_header(b"OTTO...."));
        assert!(has_supported_font_header(b"true...."));
        assert!(!has_supported_font_header(b"ttcf...."));
        assert!(!has_supported_font_header(b"PK\x03\x04"));
        assert!(!has_supported_font_header(&[0, 1]));
        assert!(is_supported_font_name("My Font.TTF"));
        assert!(is_supported_font_name("a.otf"));
        assert!(!is_supported_font_name("a.ttc"));
        assert!(!is_supported_font_name("ttf"));
        assert_eq!(family_key("  Comic-Neue  Bold!", "x"), "comic neue bold");
        assert_eq!(family_key("—", "uuid"), "uuid");
    }

    #[test]
    fn capabilities_follow_the_faces() {
        let one = capabilities_of([FaceMeta::fixed(400, false)]);
        assert!(!one.has_any_style());
        let family = capabilities_of([FaceMeta::fixed(400, false), FaceMeta::fixed(700, false), FaceMeta::fixed(400, true)]);
        assert!(family.bold && family.italic && !family.light && !family.extra_bold);
        let var = capabilities_of([FaceMeta { var_weight: Some((100.0, 900.0)), var_slant: Some(-10.0), ..FaceMeta::fixed(400, false) }]);
        assert!(var.bold && var.extra_bold && var.light && var.italic);
    }

    #[test]
    fn picks_the_nearest_face() {
        let faces = [FaceMeta::fixed(400, false), FaceMeta::fixed(700, false), FaceMeta::fixed(400, true), FaceMeta::fixed(300, false)];
        assert_eq!(pick_face(&faces, 500, false).unwrap().index, 0);
        assert_eq!(pick_face(&faces, 650, false).unwrap().index, 1);
        assert_eq!(pick_face(&faces, 300, false).unwrap().index, 3);
        assert_eq!(pick_face(&faces, 700, true).unwrap().index, 2);
        // No italic face: stays upright.
        assert_eq!(pick_face(&faces[..2], 400, true).unwrap().index, 0);
        let var = [FaceMeta { var_weight: Some((200.0, 800.0)), var_italic: true, ..FaceMeta::fixed(400, false) }];
        let p = pick_face(&var, 900, true).unwrap();
        assert_eq!(p.coords, vec![(*b"wght", 800.0), (*b"ital", 1.0)]);
        assert!(pick_face(&[], 400, false).is_none());
    }

    #[test]
    fn weights_resolve_by_capability() {
        let c = FontCapabilities { bold: true, extra_bold: true, italic: false, light: false };
        assert_eq!(resolve_weight(RoleWeight::Auto, 500, c), 500);
        assert_eq!(resolve_weight(RoleWeight::Bold, 500, c), 700);
        assert_eq!(resolve_weight(RoleWeight::Bold, 700, c), 800);
        assert_eq!(resolve_weight(RoleWeight::Light, 500, c), 500);
        assert_eq!(resolve_weight(RoleWeight::Normal, 600, c), 400);
    }

    #[test]
    fn sanitize_drops_unknown_fonts_and_styles() {
        let mut s = FontSettings {
            global: RoleFont { font_id: "custom:gone".into(), weight: RoleWeight::Bold, italic: Some(true) },
            heading: RoleFont { font_id: BUILTIN_SERIF.into(), weight: RoleWeight::Normal, italic: Some(false) },
            subheading: RoleFont { font_id: FOLLOW_GLOBAL.into(), weight: RoleWeight::Normal, italic: Some(false) },
            custom_fonts: vec![],
        };
        s.sanitize(all_caps);
        assert_eq!(s.global.font_id, BUILTIN_INTER);
        assert_eq!(s.global.weight, RoleWeight::Bold);
        assert_eq!(s.global.italic, Some(true));
        // Normal / italic-off only mean something for roles following Global.
        assert_eq!(s.heading.weight, RoleWeight::Auto);
        assert_eq!(s.heading.italic, None);
        assert_eq!(s.subheading.weight, RoleWeight::Normal);
        assert_eq!(s.subheading.italic, Some(false));
        // A built-in that isn't available on this machine falls back too.
        let mut t = FontSettings { heading: RoleFont::with_id(BUILTIN_MONO), ..Default::default() };
        t.sanitize(|id| if id == BUILTIN_MONO { None } else { all_caps(id) });
        assert_eq!(t.heading.font_id, FOLLOW_GLOBAL);
    }

    #[test]
    fn faces_group_into_families_and_removal_resets_roles() {
        let mut s = FontSettings::default();
        let face = |id: &str, w: u16, i: bool| CustomFace { file_id: id.into(), weight: w, italic: i, ..Default::default() };
        let a = s.add_face("Comic Neue", face("u1", 400, false));
        let b = s.add_face("comic-neue", face("u2", 700, false));
        assert_eq!(a, b);
        assert_eq!(s.custom_fonts.len(), 1);
        assert!(s.custom(&a).unwrap().capabilities().bold);
        // Same weight + slant replaces the old file.
        s.add_face("Comic Neue", face("u3", 700, false));
        assert_eq!(s.custom_fonts[0].faces.len(), 2);
        assert_eq!(s.referenced_files(), vec!["u1.ttf".to_string(), "u3.ttf".to_string()]);
        let v = s.add_face("Comic Neue", CustomFace { var_weight: Some((100.0, 900.0)), ..face("u4", 400, false) });
        assert_ne!(v, a);
        s.global.font_id = a.clone();
        s.heading.font_id = a.clone();
        s.remove_custom(&a);
        assert_eq!(s.global, RoleFont::with_id(BUILTIN_INTER));
        assert_eq!(s.heading, RoleFont::default());
        assert_eq!(s.custom_fonts.len(), 1);
    }

    #[test]
    fn roles_inherit_global() {
        let s = FontSettings {
            global: RoleFont { font_id: BUILTIN_SERIF.into(), weight: RoleWeight::Bold, italic: Some(true) },
            subheading: RoleFont { font_id: FOLLOW_GLOBAL.into(), weight: RoleWeight::Auto, italic: Some(false) },
            ..Default::default()
        };
        assert_eq!(s.effective_font_id(FontRole::Heading), BUILTIN_SERIF);
        assert_eq!(s.effective_weight(FontRole::Heading), RoleWeight::Bold);
        assert!(s.effective_italic(FontRole::Heading));
        assert!(!s.effective_italic(FontRole::Subheading));
    }
}
