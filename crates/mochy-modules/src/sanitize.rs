//! Keeps module ids, folder names, paths and text in their lane (port of
//! Android `ModuleSanitizer.kt`).

use std::path::{Component, Path, PathBuf};

/// A folder / file name made from a module id: lower-case `[a-z0-9._-]`,
/// never `.` or `..`, at most 80 characters.
pub fn safe_segment(raw: &str) -> String {
    let mut out: String = raw
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' { c } else { '-' })
        .collect();
    while out.contains("..") {
        out = out.replace("..", "-");
    }
    let out = out.trim_matches('.');
    let out: String = out.chars().take(80).collect();
    if out.is_empty() { "module".into() } else { out }
}

/// Text from a manifest for showing: control characters dropped (newlines
/// kept when `multiline`), whitespace trimmed, at most `max` characters.
pub fn clean_text(raw: &str, max: usize, multiline: bool) -> String {
    let s: String = raw
        .chars()
        .filter(|c| !c.is_control() || (multiline && *c == '\n'))
        // bidi overrides can make a name read as something else
        .filter(|c| !matches!(*c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200B}'..='\u{200F}'))
        .collect();
    let s = s.trim();
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

/// A relative path inside a module (`images/icon.png`): forward slashes,
/// no `..` / `.` / empty parts, no backslash or NUL, not absolute.
pub fn relative_path(raw: &str) -> Option<String> {
    let p = raw.trim().trim_start_matches('/');
    if p.is_empty() || p.contains('\\') || p.contains('\0') || p.contains(':') {
        return None;
    }
    if p.split('/').any(|part| part.is_empty() || part == "." || part == "..") {
        return None;
    }
    Some(p.to_owned())
}

/// `root/relative` when it stays inside `root` (lexically: no parent or root
/// components can appear after [`relative_path`]).
pub fn child(root: &Path, relative: &str) -> Option<PathBuf> {
    let rel = relative_path(relative)?;
    let joined = root.join(&rel);
    let inside = Path::new(&rel).components().all(|c| matches!(c, Component::Normal(_)));
    inside.then_some(joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_stay_in_their_folder() {
        assert_eq!(safe_segment("local.Neon Night"), "local.neon-night");
        assert_eq!(safe_segment("../../etc"), "----etc");
        assert!(!safe_segment("../../etc").contains(".."));
        assert_eq!(safe_segment("..."), "-");
        assert_eq!(safe_segment(""), "module");
        assert_eq!(safe_segment(&"a".repeat(200)).len(), 80);
    }

    #[test]
    fn text_is_cleaned_and_capped() {
        assert_eq!(clean_text("  Hi\u{0007} there \n", 50, false), "Hi there");
        assert_eq!(clean_text("a\nb", 50, true), "a\nb");
        assert_eq!(clean_text("evil\u{202E}txt.exe", 50, false), "eviltxt.exe");
        assert_eq!(clean_text("abcdef", 4, false), "abc…");
    }

    #[test]
    fn relative_paths_cannot_climb_out() {
        assert_eq!(relative_path("images/icon.png").as_deref(), Some("images/icon.png"));
        assert_eq!(relative_path("/icon.png").as_deref(), Some("icon.png"));
        assert!(relative_path("../secret").is_none());
        assert!(relative_path("a/../../b").is_none());
        assert!(relative_path("a\\b").is_none());
        assert!(relative_path("C:/Windows").is_none());
        assert!(relative_path("a//b").is_none());
        assert!(child(Path::new("root"), "x/y.png").is_some());
        assert!(child(Path::new("root"), "../y.png").is_none());
    }
}
