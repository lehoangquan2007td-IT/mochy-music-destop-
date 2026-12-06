//! Profiles: several people on one PC, each with their own library,
//! history, settings, sign-ins and caches (port of the Android app's
//! `profiles/` — `Profiles.kt`, `ProfileLock.kt`, `ProfileSwap.kt`,
//! `ProfileActions.kt`).
//!
//! Layout on disk (`<base>` = [`crate::base_data_dir`]):
//!
//! * `<base>/profiles/registry.json` — the shared list: names, card numbers,
//!   picture file names, salted passcode hashes, which profile is open.
//! * `<base>/profiles/avatars/<id>-<stamp>.jpg` — everyone's picture, readable
//!   while their own data is closed (the "who's listening" picker).
//! * The first profile — everything the app had before profiles existed —
//!   keeps using `<base>` itself, so nothing is moved on the first start
//!   with profiles. Every profile made later lives in `<base>/profiles/<id>`
//!   (its cache in `<base cache>/profiles/<id>`).
//!
//! The open profile is decided once, first thing at startup ([`init`]),
//! before any file is opened; switching writes the new choice and restarts
//! the app (Android restarts too). Passcodes and backup answers are stored
//! only as slow salted hashes (PBKDF2-HMAC-SHA256), never as typed.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Digits in a passcode.
pub const PASSCODE_LEN: usize = 6;
/// Longest profile name (Android: `take(32)`).
pub const NAME_MAX: usize = 32;
/// PBKDF2 rounds for new hashes (Android `ProfileLock.Rounds`).
pub const HASH_ROUNDS: u32 = 120_000;
/// Wrong tries before the waits start.
const FREE_TRIES: u32 = 5;
const FIRST_WAIT_MS: i64 = 30_000;
const LONGEST_WAIT_MS: i64 = 15 * 60_000;

/// The shared folder's name inside the base data dir.
pub const FOLDER: &str = "profiles";
const REGISTRY: &str = "registry.json";
const AVATARS: &str = "avatars";
const TRASH: &str = "trash";
/// A pick made right before a restart: the next start doesn't ask again.
const PICKED: &str = "picked";
/// The next start must ask who's listening (landed on a locked profile).
const MUST_PICK: &str = "must_pick";
/// Trash entry standing for the first profile's data (the base dir itself).
const PRIMARY_TRASH: &str = "@primary";

// ---------------------------------------------------------------------------
// Data
// ---------------------------------------------------------------------------

/// A passcode or backup answer as it is kept: only a slow salted hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaltedHash {
    /// Hex.
    pub salt: String,
    /// Hex.
    pub hash: String,
    pub rounds: u32,
}

/// One person on this PC: everything the picker and the profile sheet show
/// without opening their data.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// File name of their picture in `<base>/profiles/avatars`.
    pub avatar: Option<String>,
    /// The ID card's 11-digit number.
    pub card: String,
    pub created_ms: i64,
    /// Local `YYYY-MM-DD` the card says they joined (their first play, else
    /// the day the profile was made).
    pub joined: Option<String>,
    pub passcode: Option<SaltedHash>,
    pub question: Option<String>,
    pub answer: Option<SaltedHash>,
    /// The profile from before profiles existed: its data is the base dir.
    pub primary: bool,
    pub failed_tries: u32,
    /// Epoch ms until which no passcode is checked (too many wrong tries).
    pub locked_until: i64,
}

impl Profile {
    pub fn has_passcode(&self) -> bool {
        self.passcode.is_some()
    }

    pub fn has_backup_question(&self) -> bool {
        self.question.is_some() && self.answer.is_some()
    }
}

/// The shared list of profiles.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Registry {
    pub version: u32,
    /// Id of the open profile.
    pub active: String,
    pub profiles: Vec<Profile>,
    /// Data of deleted profiles that was still open: thrown out at the next
    /// start, before anything opens (profile ids, or `@primary`).
    pub trash: Vec<String>,
}

impl Registry {
    /// The first start with profiles: whatever the app has now is the first
    /// profile (`primary`), nothing moves.
    pub fn first(now_ms: i64) -> Registry {
        let mut p = new_profile("", now_ms);
        p.primary = true;
        Registry { version: 1, active: p.id.clone(), profiles: vec![p], trash: Vec::new() }
    }

    /// Parse a saved registry; `None` when unreadable or empty.
    pub fn from_json(text: &str) -> Option<Registry> {
        let mut r: Registry = serde_json::from_str(text).ok()?;
        r.profiles.retain(|p| !p.id.is_empty());
        if r.profiles.is_empty() {
            return None;
        }
        if r.get(&r.active.clone()).is_none() {
            r.active = r.profiles[0].id.clone();
        }
        Some(r)
    }

    /// Read `<base>/profiles/registry.json`, creating it (with the existing
    /// data as the first profile) when there is none.
    pub fn load_or_create(base: &Path, now_ms: i64) -> Registry {
        if let Some(r) = std::fs::read_to_string(registry_path(base)).ok().and_then(|t| Registry::from_json(&t)) {
            return r;
        }
        // A list that can't be read must not hide existing profiles' data:
        // the first profile is always the base dir, so nothing is lost.
        let r = Registry::first(now_ms);
        if let Err(e) = r.save(base) {
            tracing_warn(&format!("couldn't write the profile list: {e}"));
        }
        r
    }

    /// Write atomically (a cut halfway leaves the old file whole).
    pub fn save(&self, base: &Path) -> std::io::Result<()> {
        let path = registry_path(base);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)
    }

    pub fn active(&self) -> Option<&Profile> {
        self.get(&self.active)
    }

    pub fn get(&self, id: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Profile> {
        self.profiles.iter_mut().find(|p| p.id == id)
    }

    /// The open profile first, then the rest in the order they were made.
    pub fn ordered(&self) -> Vec<&Profile> {
        let mut v: Vec<&Profile> = self.profiles.iter().collect();
        v.sort_by_key(|p| p.id != self.active);
        v
    }

    /// Removes `id`'s entry (its files are the caller's).
    pub fn remove(&mut self, id: &str) -> Option<Profile> {
        let i = self.profiles.iter().position(|p| p.id == id)?;
        Some(self.profiles.remove(i))
    }

    /// Deletes the open profile `id`: it goes in the trash for the next
    /// start, `next` (or, when it was the last, a brand new empty profile)
    /// becomes the one that opens. Returns the profile that opens next.
    pub fn delete_active(&mut self, next: Option<&str>, now_ms: i64) -> Option<Profile> {
        let id = self.active.clone();
        let gone = self.remove(&id)?;
        self.trash.push(if gone.primary { PRIMARY_TRASH.to_string() } else { gone.id.clone() });
        let target = match next.filter(|n| *n != id).and_then(|n| self.get(n)).map(|p| p.id.clone()) {
            Some(t) => t,
            None if !self.profiles.is_empty() => self.profiles[0].id.clone(),
            None => {
                // nobody left: a clean profile takes over (the base dir again
                // when the first profile was the one deleted)
                let mut fresh = new_profile("", now_ms);
                fresh.primary = gone.primary;
                let fid = fresh.id.clone();
                self.profiles.push(fresh);
                fid
            }
        };
        self.active = target.clone();
        self.get(&target).cloned()
    }
}

/// A fresh entry, not saved yet.
pub fn new_profile(name: &str, now_ms: i64) -> Profile {
    Profile {
        id: new_id(),
        name: clean_name(name),
        card: new_card_number(random_u64()),
        created_ms: now_ms,
        ..Default::default()
    }
}

/// Trimmed and cut to [`NAME_MAX`] characters.
pub fn clean_name(name: &str) -> String {
    name.trim().chars().take(NAME_MAX).collect::<String>().trim().to_string()
}

/// An 11-digit card number (Android: `10_000_000_000 + nextLong(89_999_999_999)`).
pub fn new_card_number(random: u64) -> String {
    (10_000_000_000u64 + random % 89_999_999_999u64).to_string()
}

/// 12 hex characters.
pub fn new_id() -> String {
    format!("{:012x}", random_u64() & 0xFFFF_FFFF_FFFF)
}

/// Random bits from the OS (falls back to the clock if that fails).
pub fn random_u64() -> u64 {
    let mut b = [0u8; 8];
    if getrandom::fill(&mut b).is_err() {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        b = ((n as u64) ^ ((n >> 64) as u64) ^ (std::process::id() as u64).rotate_left(32)).to_le_bytes();
    }
    u64::from_le_bytes(b)
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

/// `<base>/profiles`
pub fn root(base: &Path) -> PathBuf {
    base.join(FOLDER)
}

fn registry_path(base: &Path) -> PathBuf {
    root(base).join(REGISTRY)
}

/// `<base>/profiles/avatars`
pub fn avatars_dir(base: &Path) -> PathBuf {
    root(base).join(AVATARS)
}

/// Full path of `p`'s picture, if they have one.
pub fn avatar_path(base: &Path, p: &Profile) -> Option<PathBuf> {
    p.avatar.as_deref().filter(|n| !n.is_empty()).map(|n| avatars_dir(base).join(n))
}

/// A new file name for `id`'s next picture (a new name every time, so no
/// image cache hands back the old one).
pub fn new_avatar_name(id: &str, now_ms: i64) -> String {
    format!("{id}-{now_ms}.jpg")
}

/// Deletes `id`'s pictures except `keep` (a file name).
pub fn delete_avatars(base: &Path, id: &str, keep: Option<&str>) {
    let Ok(rd) = std::fs::read_dir(avatars_dir(base)) else { return };
    let prefix = format!("{id}-");
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with(&prefix) && Some(name.as_str()) != keep {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// `p`'s data dir: the base dir for the first profile, `<base>/profiles/<id>` otherwise.
pub fn data_dir_of(base: &Path, p: &Profile) -> PathBuf {
    if p.primary { base.to_path_buf() } else { root(base).join(&p.id) }
}

/// `p`'s cache dir: the base cache for the first profile, `<cache>/profiles/<id>` otherwise.
pub fn cache_dir_of(cache_base: &Path, p: &Profile) -> PathBuf {
    if p.primary { cache_base.to_path_buf() } else { cache_base.join(FOLDER).join(&p.id) }
}

/// What deleting a profile's data removes: its own folders, or for the first
/// profile every entry of the base dirs except the shared `profiles` folder
/// (and the cache dir when it lives inside the base dir, as in dev runs).
pub fn data_targets(base: &Path, cache_base: &Path, trash_entry: &str) -> Vec<PathBuf> {
    if trash_entry != PRIMARY_TRASH {
        if trash_entry.is_empty() || trash_entry.contains(['/', '\\', '.']) {
            return Vec::new();
        }
        return vec![root(base).join(trash_entry), cache_base.join(FOLDER).join(trash_entry)];
    }
    let mut out = Vec::new();
    for dir in [base, cache_base] {
        let Ok(rd) = std::fs::read_dir(dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if e.file_name() == FOLDER || p == cache_base || (dir == base && cache_base.starts_with(&p)) {
                continue;
            }
            out.push(p);
        }
    }
    out
}

/// Deletes a closed profile's data (its folders, or the first profile's
/// base-dir entries) and pictures. Never call it for the open profile —
/// [`Registry::delete_active`] defers that to the next start.
pub fn throw_out_profile(base: &Path, cache_base: &Path, p: &Profile) {
    let entry = if p.primary { PRIMARY_TRASH.to_string() } else { p.id.clone() };
    throw_out(base, data_targets(base, cache_base, &entry));
    delete_avatars(base, &p.id, None);
}

/// Moves `targets` into a trash folder (an instant rename) and deletes them
/// on a quiet background thread. Something that can't be moved is deleted
/// in place right away.
pub fn throw_out(base: &Path, targets: Vec<PathBuf>) {
    let trash = root(base).join(TRASH).join(format!("{}", random_u64()));
    let mut later = Vec::new();
    for (i, t) in targets.into_iter().enumerate() {
        if !t.exists() {
            continue;
        }
        let _ = std::fs::create_dir_all(&trash);
        let to = trash.join(format!("{i}"));
        if std::fs::rename(&t, &to).is_err() {
            later.push(t);
        }
    }
    let trash_root = root(base).join(TRASH);
    let _ = std::thread::Builder::new().name("mochy-profile-trash".into()).spawn(move || {
        for t in later {
            let _ = if t.is_dir() { std::fs::remove_dir_all(&t) } else { std::fs::remove_file(&t) };
        }
        let _ = std::fs::remove_dir_all(&trash_root);
    });
}

// ---------------------------------------------------------------------------
// Startup (process-wide)
// ---------------------------------------------------------------------------

/// The open profile's (data, cache) dirs; `None` = the base dirs.
static ACTIVE: OnceLock<Option<(PathBuf, PathBuf)>> = OnceLock::new();
static STARTUP: OnceLock<Startup> = OnceLock::new();
/// Serialises read-modify-write of the registry within this process.
static LOCK: Mutex<()> = Mutex::new(());

/// What [`init`] decided.
#[derive(Debug, Clone)]
pub struct Startup {
    /// Id of the profile this run opened.
    pub active: String,
    /// Show "who's listening?" before the app.
    pub ask_who: bool,
}

pub(crate) fn active_dirs() -> Option<&'static (PathBuf, PathBuf)> {
    ACTIVE.get().and_then(|o| o.as_ref())
}

/// First thing at startup, before logging, settings or the database open:
/// reads (or creates) the profile list, points [`crate::data_dir`] at the
/// open profile and throws out deleted profiles' data. Idempotent.
pub fn init() -> &'static Startup {
    STARTUP.get_or_init(|| {
        let base = crate::base_data_dir();
        let cache_base = crate::base_cache_dir();
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut reg = Registry::load_or_create(&base, now_ms());
        let picked = take_marker(&base, PICKED);
        let must = root(&base).join(MUST_PICK).exists();
        if !reg.trash.is_empty() {
            let mut targets = Vec::new();
            for t in std::mem::take(&mut reg.trash) {
                targets.extend(data_targets(&base, &cache_base, &t));
            }
            if let Err(e) = reg.save(&base) {
                tracing_warn(&format!("couldn't update the profile list: {e}"));
            }
            throw_out(&base, targets);
        }
        let active = reg.active().cloned().unwrap_or_default();
        let dirs = (!active.primary && !active.id.is_empty()).then(|| (data_dir_of(&base, &active), cache_dir_of(&cache_base, &active)));
        if let Some((d, c)) = &dirs {
            let _ = std::fs::create_dir_all(d);
            let _ = std::fs::create_dir_all(c);
        }
        let _ = ACTIVE.set(dirs);
        Startup { active: active.id, ask_who: must || (!picked && reg.profiles.len() >= 2) }
    })
}

/// What [`init`] decided (`None` before it ran, e.g. in tests).
pub fn startup() -> Option<&'static Startup> {
    STARTUP.get()
}

/// The profile list as saved now.
pub fn load() -> Registry {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    Registry::load_or_create(&crate::base_data_dir(), now_ms())
}

/// Read, change and save the profile list; returns it as saved.
pub fn update(change: impl FnOnce(&mut Registry)) -> std::io::Result<Registry> {
    let base = crate::base_data_dir();
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut reg = Registry::load_or_create(&base, now_ms());
    change(&mut reg);
    reg.save(&base)?;
    Ok(reg)
}

/// Before a restart: the next start opens straight away (`true`, someone
/// was just picked / unlocked) or must ask who's listening (`false`).
pub fn mark_next_start(picked: bool) {
    let r = root(&crate::base_data_dir());
    let _ = std::fs::create_dir_all(&r);
    if picked {
        let _ = std::fs::write(r.join(PICKED), b"");
        let _ = std::fs::remove_file(r.join(MUST_PICK));
    } else {
        let _ = std::fs::write(r.join(MUST_PICK), b"");
    }
}

/// Someone was picked in "who's listening?".
pub fn clear_must_pick() {
    let _ = std::fs::remove_file(root(&crate::base_data_dir()).join(MUST_PICK));
}

fn take_marker(base: &Path, name: &str) -> bool {
    let p = root(base).join(name);
    p.exists() && std::fs::remove_file(&p).is_ok()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn tracing_warn(msg: &str) {
    eprintln!("mochy-storage: {msg}");
}

// ---------------------------------------------------------------------------
// Passcodes and backup answers
// ---------------------------------------------------------------------------

/// What a passcode / answer try came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockCheck {
    Right,
    Wrong { tries_left: u32 },
    /// Too many wrong tries: nothing is checked until then (epoch ms).
    Waiting { until_ms: i64 },
}

/// Which secret a try is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Secret {
    Passcode,
    Answer,
}

/// A salted hash of `secret` (16 random salt bytes).
pub fn hash_secret(secret: &str, rounds: u32) -> SaltedHash {
    let mut salt = [0u8; 16];
    salt[..8].copy_from_slice(&random_u64().to_le_bytes());
    salt[8..].copy_from_slice(&random_u64().to_le_bytes());
    let hash = pbkdf2_sha256(secret.as_bytes(), &salt, rounds);
    SaltedHash { salt: hex(&salt), hash: hex(&hash), rounds }
}

/// Does `secret` match `expected`? (Constant-time compare.)
pub fn verify(secret: &str, expected: &SaltedHash) -> bool {
    let (Some(salt), Some(want)) = (unhex(&expected.salt), unhex(&expected.hash)) else { return false };
    if expected.rounds == 0 || want.len() != 32 {
        return false;
    }
    let got = pbkdf2_sha256(secret.as_bytes(), &salt, expected.rounds);
    got.iter().zip(want.iter()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

/// An answer matches without caring about case or the spaces around / inside it.
pub fn normalize_answer(answer: &str) -> String {
    answer.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Is `code` a complete passcode (exactly six digits)?
pub fn valid_passcode(code: &str) -> bool {
    code.len() == PASSCODE_LEN && code.chars().all(|c| c.is_ascii_digit())
}

/// Checks `typed` against `p`'s passcode or backup answer, counting wrong
/// tries so a guesser has to wait (5 free, then 30 s doubling up to 15 min;
/// the answer shares the passcode's count). Updates `p`; the caller saves.
pub fn check(p: &mut Profile, which: Secret, typed: &str, now_ms: i64) -> LockCheck {
    if p.locked_until > now_ms {
        return LockCheck::Waiting { until_ms: p.locked_until };
    }
    let (expected, secret) = match which {
        Secret::Passcode => (p.passcode.as_ref(), typed.to_string()),
        Secret::Answer => (p.answer.as_ref(), normalize_answer(typed)),
    };
    let Some(expected) = expected else { return LockCheck::Right };
    if verify(&secret, expected) {
        p.failed_tries = 0;
        p.locked_until = 0;
        return LockCheck::Right;
    }
    p.failed_tries += 1;
    if p.failed_tries < FREE_TRIES {
        return LockCheck::Wrong { tries_left: FREE_TRIES - p.failed_tries };
    }
    let over = (p.failed_tries - FREE_TRIES).min(5);
    let wait = (FIRST_WAIT_MS << over).min(LONGEST_WAIT_MS);
    p.locked_until = now_ms + wait;
    LockCheck::Waiting { until_ms: p.locked_until }
}

/// [`check`] for profile `id`, saving the try count (slow: call off the UI
/// thread). An unknown profile is always wrong.
pub fn check_saved(id: &str, which: Secret, typed: &str) -> LockCheck {
    let now = now_ms();
    let mut result = LockCheck::Wrong { tries_left: 0 };
    let r = update(|reg| {
        if let Some(p) = reg.get_mut(id) {
            result = check(p, which, typed, now);
        }
    });
    if let Err(e) = r {
        tracing_warn(&format!("couldn't save the passcode try: {e}"));
    }
    result
}

/// PBKDF2 with HMAC-SHA256, one 32-byte block.
pub fn pbkdf2_sha256(secret: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let (inner, outer) = hmac_keys(secret);
    let mut u = hmac(&inner, &outer, &[salt, &1u32.to_be_bytes()]);
    let mut out = u;
    for _ in 1..rounds.max(1) {
        u = hmac(&inner, &outer, &[&u]);
        for (o, b) in out.iter_mut().zip(u.iter()) {
            *o ^= b;
        }
    }
    out
}

/// The HMAC key's inner and outer pads, hashed once and cloned per message.
fn hmac_keys(key: &[u8]) -> (Sha256, Sha256) {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    (Sha256::new_with_prefix(ipad), Sha256::new_with_prefix(opad))
}

fn hmac(inner: &Sha256, outer: &Sha256, parts: &[&[u8]]) -> [u8; 32] {
    let mut i = inner.clone();
    for p in parts {
        i.update(p);
    }
    let mut o = outer.clone();
    o.update(i.finalize());
    let mut out = [0u8; 32];
    out.copy_from_slice(&o.finalize());
    out
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_base(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mochy-profiles-test-{tag}-{}", random_u64()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn pbkdf2_matches_the_rfc_vectors() {
        // RFC 7914 §11 / well-known PBKDF2-HMAC-SHA256 vectors.
        assert_eq!(hex(&pbkdf2_sha256(b"password", b"salt", 1)), "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b");
        assert_eq!(hex(&pbkdf2_sha256(b"password", b"salt", 2)), "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43");
        assert_eq!(hex(&pbkdf2_sha256(b"password", b"salt", 4096)), "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a");
    }

    #[test]
    fn passcodes_are_salted_and_verified() {
        let a = hash_secret("123456", 1000);
        let b = hash_secret("123456", 1000);
        // a new salt every time: the same passcode never looks the same
        assert_ne!(a.salt, b.salt);
        assert_ne!(a.hash, b.hash);
        assert!(!a.hash.contains("123456") && a.salt.len() == 32 && a.hash.len() == 64);
        assert!(verify("123456", &a));
        assert!(verify("123456", &b));
        assert!(!verify("123457", &a));
        assert!(!verify("", &a));
        // damaged stored values never match
        assert!(!verify("123456", &SaltedHash { salt: "zz".into(), hash: a.hash.clone(), rounds: 1000 }));
        assert!(!verify("123456", &SaltedHash { rounds: 0, ..a.clone() }));
        assert!(valid_passcode("012345"));
        assert!(!valid_passcode("12345") && !valid_passcode("12345a") && !valid_passcode("1234567"));
    }

    #[test]
    fn answers_ignore_case_and_spaces() {
        assert_eq!(normalize_answer("  My   First  Cat "), "my first cat");
        let mut p = Profile { answer: Some(hash_secret(&normalize_answer("Mochi the Cat"), 500)), ..Default::default() };
        assert_eq!(check(&mut p, Secret::Answer, "  mochi THE   cat", 0), LockCheck::Right);
    }

    #[test]
    fn wrong_tries_count_down_then_wait_longer_and_longer() {
        let mut p = Profile { passcode: Some(hash_secret("111111", 200)), ..Default::default() };
        for left in [4, 3, 2, 1] {
            assert_eq!(check(&mut p, Secret::Passcode, "000000", 1_000), LockCheck::Wrong { tries_left: left });
        }
        assert_eq!(check(&mut p, Secret::Passcode, "000000", 1_000), LockCheck::Waiting { until_ms: 31_000 });
        // while waiting even the right code isn't checked
        assert_eq!(check(&mut p, Secret::Passcode, "111111", 20_000), LockCheck::Waiting { until_ms: 31_000 });
        // after the wait, a wrong try doubles it
        assert_eq!(check(&mut p, Secret::Passcode, "000000", 40_000), LockCheck::Waiting { until_ms: 100_000 });
        // and it never grows past 15 minutes
        for _ in 0..10 {
            let now = p.locked_until;
            check(&mut p, Secret::Passcode, "000000", now);
        }
        let now = p.locked_until;
        if let LockCheck::Waiting { until_ms } = check(&mut p, Secret::Passcode, "000000", now) {
            assert_eq!(until_ms - now, LONGEST_WAIT_MS);
        } else {
            panic!("expected a wait");
        }
        // the right code resets everything
        let now = p.locked_until;
        assert_eq!(check(&mut p, Secret::Passcode, "111111", now), LockCheck::Right);
        assert_eq!((p.failed_tries, p.locked_until), (0, 0));
        // no passcode: always right
        let mut open = Profile::default();
        assert_eq!(check(&mut open, Secret::Passcode, "", 0), LockCheck::Right);
    }

    #[test]
    fn card_numbers_have_eleven_digits() {
        for r in [0u64, 1, 89_999_999_998, 89_999_999_999, u64::MAX, 12_345_678_901_234] {
            let c = new_card_number(r);
            assert_eq!(c.len(), 11, "{c}");
            assert!(c.chars().all(|d| d.is_ascii_digit()));
            assert!(c.as_str() >= "10000000000" && c.as_str() <= "99999999999");
        }
        assert_eq!(new_card_number(0), "10000000000");
        assert_ne!(new_profile("a", 0).card, new_profile("a", 0).card);
        assert_eq!(new_id().len(), 12);
    }

    #[test]
    fn names_are_trimmed_and_cut() {
        assert_eq!(clean_name("  Quân  "), "Quân");
        assert_eq!(clean_name(&"x".repeat(40)).chars().count(), NAME_MAX);
    }

    #[test]
    fn existing_data_becomes_the_first_profile_without_moving() {
        let base = temp_base("migrate");
        // an install from before profiles: settings, database, covers in the base dir
        std::fs::write(base.join("settings.json"), "{}").unwrap();
        std::fs::write(base.join("mochy.db"), "db").unwrap();
        std::fs::create_dir_all(base.join("covers")).unwrap();
        let reg = Registry::load_or_create(&base, 5);
        assert_eq!(reg.profiles.len(), 1);
        let first = reg.active().unwrap();
        assert!(first.primary);
        assert_eq!(first.card.len(), 11);
        assert_eq!(data_dir_of(&base, first), base);
        // nothing moved, the list was written next to the data
        assert!(base.join("settings.json").exists() && base.join("mochy.db").exists() && base.join("covers").is_dir());
        assert!(base.join("profiles").join("registry.json").exists());
        // and the next start reads the same list back
        let again = Registry::load_or_create(&base, 99);
        assert_eq!(again, reg);
        // a broken list never loses the first profile's data
        std::fs::write(base.join("profiles").join("registry.json"), "not json").unwrap();
        let rebuilt = Registry::load_or_create(&base, 7);
        assert!(rebuilt.active().unwrap().primary);
        assert_eq!(data_dir_of(&base, rebuilt.active().unwrap()), base);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn other_profiles_get_their_own_folders() {
        let base = PathBuf::from("/data");
        let cache = PathBuf::from("/cache");
        let p = Profile { id: "abc123".into(), ..Default::default() };
        assert_eq!(data_dir_of(&base, &p), base.join("profiles").join("abc123"));
        assert_eq!(cache_dir_of(&cache, &p), cache.join("profiles").join("abc123"));
        let first = Profile { primary: true, ..p.clone() };
        assert_eq!(cache_dir_of(&cache, &first), cache);
        assert_eq!(new_avatar_name("abc123", 42), "abc123-42.jpg");
        let with_pic = Profile { avatar: Some("abc123-42.jpg".into()), ..p };
        assert_eq!(avatar_path(&base, &with_pic), Some(base.join("profiles").join("avatars").join("abc123-42.jpg")));
    }

    #[test]
    fn registry_round_trips_and_repairs() {
        let mut reg = Registry::first(1);
        let mut second = new_profile("  Linh ", 2);
        second.passcode = Some(hash_secret("123456", 10));
        let sid = second.id.clone();
        reg.profiles.push(second);
        let text = serde_json::to_string(&reg).unwrap();
        // never the passcode itself
        assert!(!text.contains("123456\""));
        let back = Registry::from_json(&text).unwrap();
        assert_eq!(back, reg);
        assert_eq!(back.get(&sid).unwrap().name, "Linh");
        assert_eq!(back.ordered()[0].id, reg.active);
        // an unknown active id falls back to the first profile
        let mut broken = reg.clone();
        broken.active = "gone".into();
        let fixed = Registry::from_json(&serde_json::to_string(&broken).unwrap()).unwrap();
        assert_eq!(fixed.active, reg.profiles[0].id);
        // fields added later default
        let old = r#"{"active":"a","profiles":[{"id":"a","name":"x","card":"12345678901"}]}"#;
        let r = Registry::from_json(old).unwrap();
        assert!(!r.profiles[0].primary && r.profiles[0].passcode.is_none() && r.trash.is_empty());
        assert!(Registry::from_json(r#"{"profiles":[]}"#).is_none());
    }

    #[test]
    fn deleting_the_open_profile_hands_over() {
        let mut reg = Registry::first(1);
        let first = reg.active.clone();
        let other = new_profile("B", 2);
        let oid = other.id.clone();
        reg.profiles.push(other);
        // the first profile goes: its data (the base dir) is trashed, B opens
        let next = reg.delete_active(Some(&oid), 3).unwrap();
        assert_eq!(next.id, oid);
        assert_eq!(reg.active, oid);
        assert_eq!(reg.trash, vec![PRIMARY_TRASH.to_string()]);
        assert!(reg.get(&first).is_none());
        // the last one goes: a clean profile takes over, in its own folder
        let fresh = reg.delete_active(None, 4).unwrap();
        assert_ne!(fresh.id, oid);
        assert!(!fresh.primary);
        assert_eq!(reg.profiles.len(), 1);
        assert_eq!(reg.trash, vec![PRIMARY_TRASH.to_string(), oid]);
        // deleting the last first profile gives a clean first profile (the base dir)
        let mut solo = Registry::first(1);
        let f = solo.delete_active(None, 2).unwrap();
        assert!(f.primary);
    }

    #[test]
    fn trash_targets_keep_the_shared_folder() {
        let base = temp_base("trash");
        let cache = base.join("cache");
        for d in ["covers", "profiles/abc/x", "cache/art", "cache/profiles/abc"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        std::fs::write(base.join("mochy.db"), "x").unwrap();
        let t = data_targets(&base, &cache, PRIMARY_TRASH);
        assert!(t.contains(&base.join("covers")) && t.contains(&base.join("mochy.db")) && t.contains(&cache.join("art")));
        assert!(!t.iter().any(|p| p.ends_with("profiles") || *p == cache));
        assert_eq!(data_targets(&base, &cache, "abc"), vec![base.join("profiles").join("abc"), cache.join("profiles").join("abc")]);
        // a damaged entry never points outside the profiles folder
        assert!(data_targets(&base, &cache, "../x").is_empty());
        assert!(data_targets(&base, &cache, "").is_empty());
        throw_out(&base, t);
        assert!(!base.join("covers").exists() && !base.join("mochy.db").exists());
        assert!(base.join("profiles").join("abc").join("x").is_dir() && cache.join("profiles").join("abc").is_dir());
        std::thread::sleep(std::time::Duration::from_millis(200));
        let _ = std::fs::remove_dir_all(&base);
    }
}
