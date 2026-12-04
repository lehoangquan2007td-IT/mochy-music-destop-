//! Look modules on the desktop (port of Android `ModuleLooks.kt`, wiki
//! `modules-look`): the looks that are on are laid onto Mochy's own
//! settings, the higher module winning where two set the same one, and the
//! user's own values come back once no look sets them anymore. A setting
//! changed by hand while a look holds it stays the user's choice.
//!
//! The desktop understands a subset of the Android look keys (the rest have
//! nothing to change here): `accentColor`, `dynamicTheme`, `pureBlack`,
//! `thumbnailCornerRadius`, `blur`, plus the module's own font
//! (`font` with `"scope": "app"`, held under [`FONT_KEY`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Look keys the desktop applies.
pub const DESKTOP_KEYS: [&str; 5] = ["accentColor", "dynamicTheme", "pureBlack", "thumbnailCornerRadius", "blur"];
/// The hold for the app font a look brings.
pub const FONT_KEY: &str = "font";

/// `#RRGGBB` / `#AARRGGBB` → `0xRRGGBB` (alpha dropped).
pub fn parse_hex_color(raw: &str) -> Option<u32> {
    let h = raw.trim().strip_prefix('#')?;
    let v = u32::from_str_radix(h, 16).ok()?;
    match h.len() {
        6 => Some(v),
        8 => Some(v & 0x00FF_FFFF),
        _ => None,
    }
}

fn bool_of(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// A look value in its canonical text, `None` when the key isn't one the
/// desktop knows or the value is out of range (it is then simply ignored).
pub fn normalise(key: &str, raw: &str) -> Option<String> {
    match key {
        "accentColor" => parse_hex_color(raw).map(|c| format!("#{c:06X}")),
        "dynamicTheme" | "pureBlack" | "blur" => bool_of(raw).map(|b| b.to_string()),
        "thumbnailCornerRadius" => raw.trim().parse::<f32>().ok().filter(|v| (0.0..=45.0).contains(v)).map(|v| format!("{v}")),
        _ => None,
    }
}

/// What the looks that are on want, the first in `looks` (highest) winning
/// per key. An accent colour also turns "colours from the cover" off unless
/// that look sets `dynamicTheme` itself.
pub fn wanted(looks: &[Vec<(String, String)>]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for look in looks {
        let mut own: BTreeMap<String, String> = BTreeMap::new();
        for (k, v) in look {
            if let Some(n) = normalise(k, v) {
                own.entry(k.clone()).or_insert(n);
            }
        }
        if own.contains_key("accentColor") && !own.contains_key("dynamicTheme") {
            own.insert("dynamicTheme".into(), "false".into());
        }
        for (k, v) in own {
            out.entry(k).or_insert(v);
        }
    }
    out
}

/// For one setting a look holds: the user's own value from before, and what
/// the looks last wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hold {
    pub own: String,
    pub wanted: String,
}

/// Where looks are written (Mochy's settings, behind the app).
pub trait LookTarget {
    /// The setting now, as text in [`normalise`]'s form.
    fn read(&self, key: &str) -> Option<String>;
    /// Write a canonical value.
    fn write(&mut self, key: &str, value: &str);
}

/// Lay `wanted` onto `target`, keeping `holds` up to date. Returns whether
/// anything was written.
pub fn sync(target: &mut dyn LookTarget, holds: &mut BTreeMap<String, Hold>, wanted: &BTreeMap<String, String>) -> bool {
    let mut changed = false;
    // given back: no look wants these anymore
    let gone: Vec<String> = holds.keys().filter(|k| !wanted.contains_key(*k)).cloned().collect();
    for key in gone {
        let Some(hold) = holds.remove(&key) else { continue };
        // changed by hand since a look set it: that's the user's choice now, it stays
        if target.read(&key).as_deref() == Some(hold.wanted.as_str()) {
            target.write(&key, &hold.own);
            changed = true;
        }
    }
    for (key, value) in wanted {
        let now = target.read(key);
        match holds.get(key) {
            // the same as last time: if the user changed it since, theirs stays
            Some(h) if &h.wanted == value => {}
            Some(h) => {
                let own = h.own.clone();
                holds.insert(key.clone(), Hold { own, wanted: value.clone() });
                if now.as_deref() != Some(value.as_str()) {
                    target.write(key, value);
                    changed = true;
                }
            }
            None => {
                let Some(own) = now.clone() else { continue };
                holds.insert(key.clone(), Hold { own, wanted: value.clone() });
                if now.as_deref() != Some(value.as_str()) {
                    target.write(key, value);
                    changed = true;
                }
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake(BTreeMap<String, String>);
    impl LookTarget for Fake {
        fn read(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
        fn write(&mut self, key: &str, value: &str) {
            self.0.insert(key.into(), value.into());
        }
    }

    fn settings() -> Fake {
        let mut f = Fake::default();
        f.write("accentColor", "#8E8E8E");
        f.write("dynamicTheme", "true");
        f.write("pureBlack", "false");
        f.write("thumbnailCornerRadius", "8");
        f.write("blur", "true");
        f.write("font", "builtin:inter");
        f
    }

    fn look(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect()
    }

    #[test]
    fn values_are_normalised_and_out_of_range_ignored() {
        assert_eq!(normalise("accentColor", "#ff6fb5").as_deref(), Some("#FF6FB5"));
        assert_eq!(normalise("accentColor", "#80FF6FB5").as_deref(), Some("#FF6FB5"));
        assert_eq!(normalise("accentColor", "pink"), None);
        assert_eq!(normalise("pureBlack", "TRUE").as_deref(), Some("true"));
        assert_eq!(normalise("thumbnailCornerRadius", "22").as_deref(), Some("22"));
        assert_eq!(normalise("thumbnailCornerRadius", "500"), None);
        assert_eq!(normalise("playerStyle", "POSTER"), None);
    }

    #[test]
    fn higher_look_wins_and_accent_turns_dynamic_off() {
        let w = wanted(&[look(&[("accentColor", "#FF0000")]), look(&[("accentColor", "#00FF00"), ("pureBlack", "true"), ("dynamicTheme", "true")])]);
        assert_eq!(w.get("accentColor").map(String::as_str), Some("#FF0000"));
        assert_eq!(w.get("dynamicTheme").map(String::as_str), Some("false"));
        assert_eq!(w.get("pureBlack").map(String::as_str), Some("true"));
    }

    #[test]
    fn turning_a_look_off_gives_the_users_values_back() {
        let mut s = settings();
        let mut holds = BTreeMap::new();
        let on = wanted(&[look(&[("pureBlack", "true"), ("thumbnailCornerRadius", "22")])]);
        assert!(sync(&mut s, &mut holds, &on));
        assert_eq!(s.read("pureBlack").as_deref(), Some("true"));
        assert_eq!(s.read("thumbnailCornerRadius").as_deref(), Some("22"));
        // a refresh with the same looks changes nothing
        assert!(!sync(&mut s, &mut holds, &on));
        assert!(sync(&mut s, &mut holds, &BTreeMap::new()));
        assert_eq!(s.read("pureBlack").as_deref(), Some("false"));
        assert_eq!(s.read("thumbnailCornerRadius").as_deref(), Some("8"));
        assert!(holds.is_empty());
    }

    #[test]
    fn a_change_by_hand_wins() {
        let mut s = settings();
        let mut holds = BTreeMap::new();
        let on = wanted(&[look(&[("thumbnailCornerRadius", "22")])]);
        sync(&mut s, &mut holds, &on);
        s.write("thumbnailCornerRadius", "12");
        // still on: the look doesn't fight the user
        sync(&mut s, &mut holds, &on);
        assert_eq!(s.read("thumbnailCornerRadius").as_deref(), Some("12"));
        // off: the user's value stays
        sync(&mut s, &mut holds, &BTreeMap::new());
        assert_eq!(s.read("thumbnailCornerRadius").as_deref(), Some("12"));
    }

    #[test]
    fn stacked_looks_restore_cleanly() {
        let mut s = settings();
        let mut holds = BTreeMap::new();
        let a = look(&[("accentColor", "#FF0000")]);
        let b = look(&[("accentColor", "#00FF00")]);
        sync(&mut s, &mut holds, &wanted(std::slice::from_ref(&b)));
        assert_eq!(s.read("accentColor").as_deref(), Some("#00FF00"));
        sync(&mut s, &mut holds, &wanted(&[a, b.clone()]));
        assert_eq!(s.read("accentColor").as_deref(), Some("#FF0000"));
        sync(&mut s, &mut holds, &wanted(&[b]));
        assert_eq!(s.read("accentColor").as_deref(), Some("#00FF00"));
        sync(&mut s, &mut holds, &BTreeMap::new());
        assert_eq!(s.read("accentColor").as_deref(), Some("#8E8E8E"));
        assert_eq!(s.read("dynamicTheme").as_deref(), Some("true"));
    }
}
