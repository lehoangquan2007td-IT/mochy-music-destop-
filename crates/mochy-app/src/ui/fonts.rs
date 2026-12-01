//! Custom fonts (port of Android `AppFonts` / `FontFileInput` /
//! `FontMetadataParser`): the built-in fonts of this machine, fonts the user
//! imported (validated, copied into `<data dir>/custom-font/`, recovered —
//! dropped — when their file went missing), and the egui font families each
//! role draws with.
//!
//! How roles map onto egui (which has no typography system):
//! * **Global** replaces the fonts behind `Proportional` and the weight
//!   families `Inter-Regular/Medium/SemiBold/Bold` (lyrics, Audio Lab…).
//! * **Heading** is [`FAMILY_HEADING`] (page titles, `TextStyle::Heading`).
//! * **Sub heading** is [`FAMILY_SUBHEADING`] (section and settings titles).
//!
//! With the default settings every family is exactly what `theme.rs` always
//! installed, so stock Mochy renders pixel-identical. Inter at the matching
//! weight and the system CJK / Vietnamese fallbacks stay behind every custom
//! font, so text the font can't draw still renders.
//!
//! Memory: files are memory-mapped (like the system fallbacks), so only the
//! glyph pages actually drawn are paged in, shared with the OS file cache.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, RwLock};

use egui::epaint::text::VariationCoords;
use egui::{FontData, FontDefinitions, FontFamily, FontTweak};
use mochy_core::fonts::{
    BUILTIN_BBH_BARTLE, BUILTIN_INTER, BUILTIN_MONO, BUILTIN_SERIF, BUILTIN_SYSTEM, CustomFace, FaceMeta, FontCapabilities, FontRole,
    FontSettings, MAX_CUSTOM_FONT_BYTES, capabilities_of, has_supported_font_header, is_supported_font_name, pick_face, resolve_weight,
};

use super::theme;

/// Family of the Heading role.
pub const FAMILY_HEADING: &str = "mochy-heading";
/// Family of the Sub heading role.
pub const FAMILY_SUBHEADING: &str = "mochy-subheading";

static BBH_BARTLE: &[u8] = include_bytes!("../../assets/fonts/bbh_bartle_regular.ttf");

/// Family that draws one picker option in its own font (preview rows).
pub fn option_family(id: &str) -> String {
    format!("mochy-opt:{id}")
}

// ---------------------------------------------------------------------------
// Validation + metadata
// ---------------------------------------------------------------------------

/// Why an import failed (Android `AppFonts.Error`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontError {
    /// Not a .ttf / .otf egui can draw text with.
    InvalidFont,
    /// Over [`MAX_CUSTOM_FONT_BYTES`].
    TooLarge,
    /// Couldn't read the file or write the copy.
    Storage,
}

/// What an imported file says about itself (Android `ParsedFontMetadata`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParsedFont {
    pub family_name: Option<String>,
    pub weight: u16,
    pub italic: bool,
    pub var_weight: Option<(f32, f32)>,
    pub var_italic: bool,
    pub var_slant: Option<f32>,
}

/// Check that `bytes` is a single TrueType / OpenType font that egui's text
/// stack (skrifa) parses and that maps basic Latin, and read its metadata.
/// egui panics on a font it can't parse, so nothing reaches it unchecked.
pub fn validate(bytes: &[u8]) -> Result<ParsedFont, FontError> {
    use skrifa::MetadataProvider as _;
    use skrifa::string::StringId;

    if bytes.len() as u64 > MAX_CUSTOM_FONT_BYTES {
        return Err(FontError::TooLarge);
    }
    if !has_supported_font_header(bytes) {
        return Err(FontError::InvalidFont);
    }
    let font = skrifa::FontRef::new(bytes).map_err(|_| FontError::InvalidFont)?;
    let cmap = font.charmap();
    if !['A', 'a', 'e', '0'].iter().any(|c| cmap.map(*c).is_some()) {
        return Err(FontError::InvalidFont);
    }
    if skrifa::outline::OutlineGlyphCollection::new(&font).format().is_none() {
        return Err(FontError::InvalidFont);
    }

    let attrs = font.attributes();
    let weight = (attrs.weight.value().round() as i32).clamp(100, 900) as u16;
    let italic = !matches!(attrs.style, skrifa::attribute::Style::Normal);
    let mut parsed = ParsedFont { weight, italic, ..Default::default() };
    for axis in font.axes().iter() {
        let (lo, hi) = (axis.min_value(), axis.max_value());
        match &axis.tag().to_be_bytes() {
            b"wght" if hi > lo => parsed.var_weight = Some((lo.clamp(100.0, 900.0), hi.clamp(100.0, 900.0))),
            b"ital" if hi >= 0.5 => parsed.var_italic = true,
            // Negative slant leans right (a normal italic), positive leans left.
            b"slnt" if lo <= -4.0 => parsed.var_slant = Some(lo.max(-12.0)),
            b"slnt" if hi >= 4.0 => parsed.var_slant = Some(hi.min(12.0)),
            _ => {}
        }
    }
    let name = |id: StringId| {
        font.localized_strings(id)
            .english_or_first()
            .map(|s| clean_name(&s.chars().collect::<String>()))
            .filter(|s| !s.is_empty())
    };
    parsed.family_name = name(StringId::TYPOGRAPHIC_FAMILY_NAME).or_else(|| name(StringId::FAMILY_NAME));
    Ok(parsed)
}

/// Android `cleanFontName`: no control characters, trimmed, ≤ 120 chars.
fn clean_name(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(120).collect()
}

// ---------------------------------------------------------------------------
// Import / storage
// ---------------------------------------------------------------------------

/// Where imported fonts live (Android `noBackupFilesDir/custom-font`).
pub fn font_dir() -> PathBuf {
    mochy_storage::data_dir().join("custom-font")
}

/// A random uuid-shaped id (no extra crate for it).
fn new_file_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut words = [0u64; 2];
    for (i, w) in words.iter_mut().enumerate() {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        h.write_usize(i);
        h.write_u32(std::process::id());
        *w = h.finish();
    }
    let hex = format!("{:016x}{:016x}", words[0], words[1]);
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

/// Copy `src` into `dir` after validating it (Android `importFont`): the
/// copy is written to a temp file and renamed into place only when valid.
/// Returns the display name and the face record.
pub fn import_file(dir: &Path, src: &Path) -> Result<(String, CustomFace), FontError> {
    use std::io::Read as _;

    let file_name = src.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if !is_supported_font_name(file_name) {
        return Err(FontError::InvalidFont);
    }
    let file = std::fs::File::open(src).map_err(|_| FontError::Storage)?;
    if file.metadata().map(|m| m.len()).unwrap_or(0) > MAX_CUSTOM_FONT_BYTES {
        return Err(FontError::TooLarge);
    }
    let mut bytes = Vec::new();
    file.take(MAX_CUSTOM_FONT_BYTES + 1).read_to_end(&mut bytes).map_err(|_| FontError::Storage)?;
    let meta = validate(&bytes)?;

    std::fs::create_dir_all(dir).map_err(|_| FontError::Storage)?;
    let ext = if file_name.to_ascii_lowercase().ends_with(".otf") { "otf" } else { "ttf" };
    let file_id = new_file_id();
    let tmp = dir.join(format!("import-{file_id}.tmp"));
    let dest = dir.join(format!("{file_id}.{ext}"));
    let written = std::fs::write(&tmp, &bytes).and_then(|_| std::fs::rename(&tmp, &dest));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return Err(FontError::Storage);
    }
    let stem = file_name.rsplit_once('.').map(|(a, _)| a).unwrap_or(file_name);
    let fallback = Some(clean_name(stem)).filter(|s| !s.is_empty()).unwrap_or_else(|| "Custom Font".into());
    let name = meta.family_name.clone().unwrap_or(fallback);
    let face = CustomFace {
        file_id,
        ext: ext.into(),
        weight: meta.weight,
        italic: meta.italic,
        var_weight: meta.var_weight,
        var_italic: meta.var_italic,
        var_slant: meta.var_slant,
    };
    Ok((name, face))
}

/// Drop faces whose file is missing or no longer a valid font, and fonts left
/// without faces (roles using them fall back). True when anything was lost.
pub fn recover(s: &mut FontSettings, dir: &Path) -> bool {
    let mut lost = false;
    let mut gone = Vec::new();
    for font in &mut s.custom_fonts {
        let before = font.faces.len();
        font.faces.retain(|f| std::fs::read(dir.join(f.file_name())).is_ok_and(|b| validate(&b).is_ok()));
        lost |= font.faces.len() != before;
        if font.faces.is_empty() {
            gone.push(font.id.clone());
        }
    }
    for id in gone {
        s.remove_custom(&id);
    }
    lost
}

/// Delete files of the font dir no record references (old imports, temp
/// files of an interrupted import). Best effort.
fn clean_dir(s: &FontSettings, dir: &Path) {
    let keep = s.referenced_files();
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if e.path().is_file() && !keep.contains(&name) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

// ---------------------------------------------------------------------------
// Available fonts
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum Source {
    Static(&'static [u8]),
    File(PathBuf),
}

#[derive(Clone)]
struct Face {
    /// Font data key; the Inter faces reuse theme.rs's keys.
    key: String,
    source: Source,
    meta: FaceMeta,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontKind {
    Builtin,
    Custom,
    Variable,
}

/// One entry of the font picker.
#[derive(Clone)]
pub struct FontOption {
    pub id: String,
    pub name: String,
    pub kind: FontKind,
    pub caps: FontCapabilities,
    faces: Vec<Face>,
}

fn builtin(id: &str, name: &str, faces: Vec<Face>) -> Option<FontOption> {
    (!faces.is_empty()).then(|| FontOption {
        id: id.into(),
        name: name.into(),
        kind: FontKind::Builtin,
        caps: capabilities_of(faces.iter().map(|f| f.meta)),
        faces,
    })
}

/// Existing files among `(path, weight, italic)` candidates.
fn files(id: &str, list: &[(&str, u16, bool)]) -> Vec<Face> {
    list.iter()
        .filter(|(p, ..)| Path::new(p).is_file())
        .map(|(p, w, i)| Face { key: format!("mochy-font:{id}:{p}"), source: Source::File(p.into()), meta: FaceMeta::fixed(*w, *i) })
        .collect()
}

/// The built-in fonts this machine has (probed once).
fn builtins() -> &'static [FontOption] {
    static B: LazyLock<Vec<FontOption>> = LazyLock::new(|| {
        let inter = vec![
            Face { key: theme::FONT_REGULAR.into(), source: Source::Static(theme::INTER_REGULAR), meta: FaceMeta::fixed(400, false) },
            Face { key: theme::FONT_MEDIUM.into(), source: Source::Static(theme::INTER_MEDIUM), meta: FaceMeta::fixed(500, false) },
            Face { key: theme::FONT_SEMIBOLD.into(), source: Source::Static(theme::INTER_SEMIBOLD), meta: FaceMeta::fixed(600, false) },
            Face { key: theme::FONT_BOLD.into(), source: Source::Static(theme::INTER_BOLD), meta: FaceMeta::fixed(700, false) },
        ];
        #[cfg(target_os = "windows")]
        let (system, serif, mono): (&[(&str, u16, bool)], &[(&str, u16, bool)], &[(&str, u16, bool)]) = (
            &[
                (r"C:\Windows\Fonts\segoeuil.ttf", 300, false),
                (r"C:\Windows\Fonts\segoeui.ttf", 400, false),
                (r"C:\Windows\Fonts\seguisb.ttf", 600, false),
                (r"C:\Windows\Fonts\segoeuib.ttf", 700, false),
                (r"C:\Windows\Fonts\segoeuii.ttf", 400, true),
                (r"C:\Windows\Fonts\segoeuiz.ttf", 700, true),
            ],
            &[
                (r"C:\Windows\Fonts\georgia.ttf", 400, false),
                (r"C:\Windows\Fonts\georgiab.ttf", 700, false),
                (r"C:\Windows\Fonts\georgiai.ttf", 400, true),
                (r"C:\Windows\Fonts\georgiaz.ttf", 700, true),
            ],
            &[
                (r"C:\Windows\Fonts\consola.ttf", 400, false),
                (r"C:\Windows\Fonts\consolab.ttf", 700, false),
                (r"C:\Windows\Fonts\consolai.ttf", 400, true),
                (r"C:\Windows\Fonts\consolaz.ttf", 700, true),
            ],
        );
        #[cfg(target_os = "macos")]
        let (system, serif, mono): (&[(&str, u16, bool)], &[(&str, u16, bool)], &[(&str, u16, bool)]) = (
            &[],
            &[
                ("/System/Library/Fonts/Supplemental/Georgia.ttf", 400, false),
                ("/System/Library/Fonts/Supplemental/Georgia Bold.ttf", 700, false),
                ("/System/Library/Fonts/Supplemental/Georgia Italic.ttf", 400, true),
                ("/System/Library/Fonts/Supplemental/Georgia Bold Italic.ttf", 700, true),
            ],
            &[],
        );
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        let (system, serif, mono): (&[(&str, u16, bool)], &[(&str, u16, bool)], &[(&str, u16, bool)]) = (
            &[
                ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 400, false),
                ("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", 700, false),
                ("/usr/share/fonts/truetype/dejavu/DejaVuSans-Oblique.ttf", 400, true),
            ],
            &[
                ("/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf", 400, false),
                ("/usr/share/fonts/truetype/dejavu/DejaVuSerif-Bold.ttf", 700, false),
                ("/usr/share/fonts/truetype/dejavu/DejaVuSerif-Italic.ttf", 400, true),
            ],
            &[
                ("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", 400, false),
                ("/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf", 700, false),
            ],
        );
        let mut mono = files(BUILTIN_MONO, mono);
        if mono.is_empty() {
            // egui's own Hack (always bundled with `default_fonts`).
            mono.push(Face { key: "Hack".into(), source: Source::Static(&[]), meta: FaceMeta::fixed(400, false) });
        }
        [
            builtin(BUILTIN_INTER, "Inter", inter),
            builtin(BUILTIN_SYSTEM, "System", files(BUILTIN_SYSTEM, system)),
            builtin(BUILTIN_SERIF, "Serif", files(BUILTIN_SERIF, serif)),
            builtin(BUILTIN_MONO, "Monospace", mono),
            builtin(
                BUILTIN_BBH_BARTLE,
                "BBH Bartle",
                vec![Face { key: "mochy-font:bbh_bartle".into(), source: Source::Static(BBH_BARTLE), meta: FaceMeta::fixed(400, false) }],
            ),
        ]
        .into_iter()
        .flatten()
        .collect()
    });
    &B
}

/// Built-ins plus the imported fonts of `s`, in picker order.
pub fn options(s: &FontSettings) -> Vec<FontOption> {
    let dir = font_dir();
    let mut v: Vec<FontOption> = builtins().to_vec();
    for f in &s.custom_fonts {
        v.push(FontOption {
            id: f.id.clone(),
            name: f.name.clone(),
            kind: if f.is_variable() { FontKind::Variable } else { FontKind::Custom },
            caps: f.capabilities(),
            faces: f
                .faces
                .iter()
                .map(|x| Face { key: format!("mochy-font:{}", x.file_name()), source: Source::File(dir.join(x.file_name())), meta: x.into() })
                .collect(),
        });
    }
    v
}

/// Capabilities of a built-in available here (`None` = not on this machine).
pub fn builtin_caps(id: &str) -> Option<FontCapabilities> {
    builtins().iter().find(|o| o.id == id).map(|o| o.caps)
}

// ---------------------------------------------------------------------------
// State: what is installed, imports in flight
// ---------------------------------------------------------------------------

struct State {
    /// The settings the installed families were built from.
    applied: FontSettings,
    /// Imported fonts went missing at startup (Android "unavailable" notice).
    missing: bool,
}

static STATE: LazyLock<RwLock<State>> = LazyLock::new(|| RwLock::new(State { applied: FontSettings::default(), missing: false }));
static GENERATION: AtomicU64 = AtomicU64::new(1);

/// Bumped whenever the font families change (theme.rs re-installs then).
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// The settings the current families were built from.
pub fn applied() -> FontSettings {
    STATE.read().map(|s| s.applied.clone()).unwrap_or_default()
}

/// Imported fonts were dropped at startup because their file was missing.
pub fn missing_notice() -> bool {
    STATE.read().map(|s| s.missing).unwrap_or(false)
}

pub fn dismiss_missing_notice() {
    if let Ok(mut s) = STATE.write() {
        s.missing = false;
    }
}

/// Heading has its own font / style (otherwise text styles keep SemiBold).
pub fn heading_custom() -> bool {
    STATE.read().map(|s| !s.applied.heading.is_default_for(FontRole::Heading)).unwrap_or(false)
}

/// Sub heading has its own font / style.
pub fn subheading_custom() -> bool {
    STATE.read().map(|s| !s.applied.subheading.is_default_for(FontRole::Subheading)).unwrap_or(false)
}

fn sanitize(s: &mut FontSettings) {
    s.sanitize(builtin_caps);
}

/// Startup (before the first `theme::apply`): recover imported fonts whose
/// file went missing, tidy the font dir and remember what to install.
pub fn init(s: &mut FontSettings) {
    let dir = font_dir();
    let missing = recover(s, &dir);
    sanitize(s);
    clean_dir(s, &dir);
    if let Ok(mut st) = STATE.write() {
        st.applied = s.clone();
        st.missing = missing;
    }
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// A finished import, applied to the settings by the next [`sync`].
pub struct ImportDone {
    pub role: FontRole,
    pub result: Result<(String, CustomFace), FontError>,
}

static IMPORT: Mutex<Option<ImportDone>> = Mutex::new(None);
static IMPORTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static LAST_ERROR: Mutex<Option<FontError>> = Mutex::new(None);

pub fn importing() -> bool {
    IMPORTING.load(Ordering::Relaxed)
}

pub fn last_error() -> Option<FontError> {
    LAST_ERROR.lock().ok().and_then(|e| *e)
}

pub fn clear_error() {
    if let Ok(mut e) = LAST_ERROR.lock() {
        *e = None;
    }
}

/// Pick a font file and import it for `role` (runs on its own thread).
pub fn start_import(ctx: &egui::Context, role: FontRole) {
    if IMPORTING.swap(true, Ordering::Relaxed) {
        return;
    }
    clear_error();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let picked = rfd::FileDialog::new().add_filter("Font (.ttf, .otf)", &["ttf", "otf", "TTF", "OTF"]).pick_file();
        if let Some(path) = picked {
            let result = import_file(&font_dir(), &path);
            if let Ok(mut slot) = IMPORT.lock() {
                *slot = Some(ImportDone { role, result });
            }
        }
        IMPORTING.store(false, Ordering::Relaxed);
        ctx.request_repaint();
    });
}

/// Apply a finished import to `s` (assigning the font to its role).
pub fn apply_import(s: &mut FontSettings, done: ImportDone) {
    match done.result {
        Ok((name, face)) => {
            let id = s.add_face(&name, face);
            s.role_mut(done.role).font_id = id;
            sanitize(s);
            dismiss_missing_notice();
        }
        Err(e) => {
            if let Ok(mut slot) = LAST_ERROR.lock() {
                *slot = Some(e);
            }
        }
    }
}

/// Once per frame (before drawing): pick up finished imports, and rebuild
/// the font families when the font settings changed.
pub fn sync(ctx: &egui::Context, s: &mut FontSettings) {
    if let Some(done) = IMPORT.lock().ok().and_then(|mut d| d.take()) {
        apply_import(s, done);
    }
    let changed = STATE.read().map(|st| st.applied != *s).unwrap_or(false);
    if changed {
        sanitize(s);
        if let Ok(mut st) = STATE.write() {
            st.applied = s.clone();
        }
        GENERATION.fetch_add(1, Ordering::Relaxed);
    }
    theme::refresh(ctx);
}

// ---------------------------------------------------------------------------
// Families
// ---------------------------------------------------------------------------

/// Mapped font files, shared by every rebuild (keyed by path).
static MAPPED: LazyLock<Mutex<HashMap<PathBuf, FontData>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn face_data(face: &Face) -> Option<FontData> {
    match &face.source {
        Source::Static(b) if b.is_empty() => None,
        Source::Static(b) => Some(FontData::from_static(b)),
        Source::File(p) => {
            let mut m = MAPPED.lock().ok()?;
            if let Some(d) = m.get(p) {
                return Some(d.clone());
            }
            let d = theme::map_font(p)?;
            // Never hand egui a font it would panic on (an imported file
            // swapped or truncated since). System fonts are trusted.
            if p.starts_with(font_dir()) && validate(d.bytes()).is_err() {
                return None;
            }
            m.insert(p.clone(), d.clone());
            Some(d)
        }
    }
}

/// Install the face of `opt` that draws `want` (+ italic) into `defs` and
/// return its font data key.
fn register(defs: &mut FontDefinitions, opt: &FontOption, want: u16, italic: bool) -> Option<String> {
    let metas: Vec<FaceMeta> = opt.faces.iter().map(|f| f.meta).collect();
    let pick = pick_face(&metas, want, italic)?;
    let face = &opt.faces[pick.index];
    let key = if pick.coords.is_empty() {
        face.key.clone()
    } else {
        let tags: Vec<String> = pick.coords.iter().map(|(t, v)| format!("{}={v}", String::from_utf8_lossy(t))).collect();
        format!("{}@{}", face.key, tags.join(","))
    };
    if defs.font_data.contains_key(&key) {
        return Some(key);
    }
    let data = match defs.font_data.get(&face.key) {
        Some(d) => (**d).clone(),
        None => face_data(face)?,
    };
    let data = if pick.coords.is_empty() {
        data
    } else {
        data.tweak(FontTweak { coords: VariationCoords::new(pick.coords.iter().map(|(t, v)| (*t, *v))), ..Default::default() })
    };
    defs.font_data.insert(key.clone(), Arc::new(data));
    Some(key)
}

/// Inter weight family key closest to `auto` (the fallback behind a role).
fn inter_key(auto: u16) -> &'static str {
    match auto {
        0..=449 => theme::FONT_REGULAR,
        450..=549 => theme::FONT_MEDIUM,
        550..=649 => theme::FONT_SEMIBOLD,
        _ => theme::FONT_BOLD,
    }
}

/// Add the role families to `defs` (called by `theme::font_definitions`).
/// `rest` is the fallback tail every chain ends with (egui's defaults, then
/// the system CJK / Vietnamese / emoji fonts).
pub(crate) fn customize(defs: &mut FontDefinitions, rest: &[String]) {
    let s = applied();
    let opts = options(&s);
    let inter = &opts[0];
    let find = |id: &str| opts.iter().find(|o| o.id == id).unwrap_or(inter);
    let chain = |primary: Option<String>, auto: u16| -> Vec<String> {
        let mut v: Vec<String> = primary.into_iter().collect();
        for k in std::iter::once(inter_key(auto).to_owned()).chain(rest.iter().cloned()) {
            if !v.contains(&k) {
                v.push(k);
            }
        }
        v
    };

    // Global: Proportional + the weight families.
    if !s.global.is_default_for(FontRole::Global) {
        let g = find(&s.global.font_id).clone();
        let italic = s.effective_italic(FontRole::Global);
        for (family, auto) in [
            (FontFamily::Proportional, 500),
            (FontFamily::Name(theme::FONT_REGULAR.into()), 400),
            (FontFamily::Name(theme::FONT_MEDIUM.into()), 500),
            (FontFamily::Name(theme::FONT_SEMIBOLD.into()), 600),
            (FontFamily::Name(theme::FONT_BOLD.into()), 700),
        ] {
            let want = resolve_weight(s.global.weight, auto, g.caps);
            let primary = register(defs, &g, want, italic);
            defs.families.insert(family, chain(primary, auto));
        }
    }
    let proportional = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();

    // Heading / Sub heading: the Proportional chain until customised.
    for (role, family) in [(FontRole::Heading, FAMILY_HEADING), (FontRole::Subheading, FAMILY_SUBHEADING)] {
        let fam = if s.role(role).is_default_for(role) {
            proportional.clone()
        } else {
            let o = find(s.effective_font_id(role)).clone();
            let want = resolve_weight(s.effective_weight(role), 600, o.caps);
            let primary = register(defs, &o, want, s.effective_italic(role));
            chain(primary, 600)
        };
        defs.families.insert(FontFamily::Name(family.into()), fam);
    }

    // One family per option so the picker shows each font as itself.
    for o in &opts {
        let primary = register(defs, o, 500, false);
        defs.families.insert(FontFamily::Name(option_family(&o.id).into()), chain(primary, 500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> &'static [u8] {
        BBH_BARTLE
    }

    #[test]
    fn validates_real_fonts_and_reads_names() {
        let p = validate(fixture()).expect("bundled font is valid");
        assert_eq!(p.family_name.as_deref(), Some("BBH Bartle"));
        assert_eq!(p.weight, 400);
        assert!(!p.italic);
        let inter = validate(theme::INTER_BOLD).unwrap();
        assert!(inter.family_name.as_deref().is_some_and(|n| n.starts_with("Inter")));
        assert!(inter.weight >= 700);
    }

    #[test]
    fn rejects_non_fonts() {
        assert_eq!(validate(b"PK\x03\x04 not a font"), Err(FontError::InvalidFont));
        assert_eq!(validate(&[0, 1, 0, 0, 0, 0]), Err(FontError::InvalidFont));
        // A valid header with a broken table directory.
        let mut broken = fixture()[..64].to_vec();
        broken.extend_from_slice(&[0xFF; 32]);
        assert_eq!(validate(&broken), Err(FontError::InvalidFont));
        // Collections are refused like on Android.
        let mut ttc = fixture().to_vec();
        ttc[..4].copy_from_slice(b"ttcf");
        assert_eq!(validate(&ttc), Err(FontError::InvalidFont));
    }

    #[test]
    fn import_copies_valid_files_and_refuses_others() {
        let tmp = std::env::temp_dir().join(format!("mochy-font-test-{}", new_file_id()));
        let dir = tmp.join("custom-font");
        std::fs::create_dir_all(&tmp).unwrap();
        let src = tmp.join("My Font.TTF");
        std::fs::write(&src, fixture()).unwrap();
        let (name, face) = import_file(&dir, &src).unwrap();
        assert_eq!(name, "BBH Bartle");
        assert_eq!(face.ext, "ttf");
        assert!(dir.join(face.file_name()).is_file());

        let bad = tmp.join("notes.ttf");
        std::fs::write(&bad, b"hello").unwrap();
        assert_eq!(import_file(&dir, &bad).unwrap_err(), FontError::InvalidFont);
        let wrong_ext = tmp.join("font.woff2");
        std::fs::write(&wrong_ext, fixture()).unwrap();
        assert_eq!(import_file(&dir, &wrong_ext).unwrap_err(), FontError::InvalidFont);
        // Nothing but the valid copy was left behind.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

        // Recovery: a record whose file vanished is dropped, roles fall back.
        let mut s = FontSettings::default();
        let id = s.add_face(&name, face.clone());
        s.global.font_id = id.clone();
        assert!(!recover(&mut s, &dir));
        assert_eq!(s.global.font_id, id);
        std::fs::remove_file(dir.join(face.file_name())).unwrap();
        assert!(recover(&mut s, &dir));
        assert!(s.custom_fonts.is_empty());
        assert_eq!(s.global.font_id, BUILTIN_INTER);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn default_settings_keep_the_stock_families() {
        let mut defs = FontDefinitions::default();
        for (k, b) in [(theme::FONT_REGULAR, theme::INTER_REGULAR), (theme::FONT_MEDIUM, theme::INTER_MEDIUM)] {
            defs.font_data.insert(k.into(), Arc::new(FontData::from_static(b)));
        }
        defs.families.insert(FontFamily::Proportional, vec![theme::FONT_MEDIUM.into(), "fallback".into()]);
        customize(&mut defs, &["fallback".into()]);
        assert_eq!(defs.families[&FontFamily::Proportional], vec![theme::FONT_MEDIUM.to_string(), "fallback".into()]);
        assert_eq!(defs.families[&FontFamily::Name(FAMILY_HEADING.into())], defs.families[&FontFamily::Proportional]);
        let bartle = &defs.families[&FontFamily::Name(option_family(BUILTIN_BBH_BARTLE).into())];
        assert_eq!(bartle[0], "mochy-font:bbh_bartle");
        assert!(bartle.contains(&"fallback".to_string()));
    }
}
