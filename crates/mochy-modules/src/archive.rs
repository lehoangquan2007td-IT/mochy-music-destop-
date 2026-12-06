//! A module's zip: finding its `manifest.json` and unpacking its pictures,
//! fonts and Liveprog scripts (port of Android `manifestInZip` and
//! `SkinFiles.kt`, rules in the wiki's `modules-files` page).

use std::io::{Read, Seek};
use std::path::Path;

use crate::manifest::MAX_MANIFEST_BYTES;

/// Only this many entries are looked through for the manifest.
const MAX_ENTRIES_SCANNED: usize = 200;
const MAX_FILES: usize = 200;
const MAX_FILE_BYTES: u64 = 24 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 48 * 1024 * 1024;
const BOMB_CHECK_BYTES: u64 = 1024 * 1024;
const MAX_RATIO: u64 = 100;
/// What is kept from a zip (Android also keeps shaders and surface data,
/// which the desktop can't use).
const KINDS: [&str; 8] = ["png", "jpg", "jpeg", "webp", "gif", "ttf", "otf", "eel"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZipError {
    /// Not a zip at all.
    NotAZip,
    /// A zip without a `manifest.json` (at the root or in one folder).
    NoManifest,
    Io(String),
}

/// The manifest's text and the folder it sits in inside the zip (`""` or `"name/"`).
pub fn find_manifest<R: Read + Seek>(reader: R) -> Result<(String, String), ZipError> {
    let mut zip = zip::ZipArchive::new(reader).map_err(|_| ZipError::NotAZip)?;
    for i in 0..zip.len().min(MAX_ENTRIES_SCANNED) {
        let Ok(mut entry) = zip.by_index(i) else { continue };
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().trim_start_matches('/').to_owned();
        let parts: Vec<&str> = name.split('/').collect();
        if parts.last() != Some(&"manifest.json") || parts.len() > 2 || parts[0] == "__MACOSX" {
            continue;
        }
        if entry.size() > MAX_MANIFEST_BYTES as u64 {
            return Err(ZipError::NoManifest);
        }
        let mut buf = Vec::new();
        (&mut entry).take(MAX_MANIFEST_BYTES as u64 + 1).read_to_end(&mut buf).map_err(|e| ZipError::Io(e.to_string()))?;
        if buf.len() > MAX_MANIFEST_BYTES {
            return Err(ZipError::NoManifest);
        }
        let root = name.strip_suffix("manifest.json").unwrap_or("").to_owned();
        return Ok((String::from_utf8_lossy(&buf).into_owned(), root));
    }
    Err(ZipError::NoManifest)
}

/// Whether a path inside the module is a file Mochy keeps.
fn keeps(path: &str) -> bool {
    if path.contains('\\') || path.contains('\0') || path.contains(':') {
        return false;
    }
    if path.split('/').any(|p| p.is_empty() || p == "." || p == ".." || p == "__MACOSX" || p.starts_with('.')) {
        return false;
    }
    path.rsplit_once('.').is_some_and(|(_, ext)| KINDS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// Unpack the kept files under `root` (the manifest's folder) into `target`
/// (wiped first). Returns how many files were written.
pub fn unpack<R: Read + Seek>(reader: R, root: &str, target: &Path) -> Result<usize, ZipError> {
    let mut zip = zip::ZipArchive::new(reader).map_err(|_| ZipError::NotAZip)?;
    let _ = std::fs::remove_dir_all(target);
    let mut count = 0usize;
    let mut total = 0u64;
    for i in 0..zip.len() {
        if count >= MAX_FILES || total >= MAX_TOTAL_BYTES {
            break;
        }
        let Ok(mut entry) = zip.by_index(i) else { continue };
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().trim_start_matches('/').to_owned();
        let Some(relative) = name.strip_prefix(root) else { continue };
        if !keeps(relative) {
            continue;
        }
        let Some(dest) = crate::sanitize::child(target, relative) else { continue };
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| ZipError::Io(e.to_string()))?;
        }
        let limit = MAX_FILE_BYTES.min(MAX_TOTAL_BYTES - total);
        let compressed = entry.compressed_size();
        let mut buf = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        let mut ok = true;
        loop {
            let n = match entry.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => {
                    ok = false;
                    break;
                }
            };
            buf.extend_from_slice(&chunk[..n]);
            let written = buf.len() as u64;
            // too big, or a zip bomb (more than 100× its compressed size)
            if written > limit || (compressed > 0 && written > BOMB_CHECK_BYTES && written > compressed * MAX_RATIO) {
                ok = false;
                break;
            }
        }
        if ok && std::fs::write(&dest, &buf).is_ok() {
            total += buf.len() as u64;
            count += 1;
        }
    }
    Ok(count)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::{Cursor, Write};

    use super::*;

    /// A zip in memory from `(name, bytes)` pairs.
    pub fn make_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, bytes) in files {
            w.start_file(*name, opts).unwrap();
            w.write_all(bytes).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn finds_the_manifest_at_the_root_or_in_one_folder() {
        let z = make_zip(&[("icon.png", b"x"), ("manifest.json", br#"{"id":"a"}"#)]);
        assert_eq!(find_manifest(Cursor::new(z)).unwrap(), (r#"{"id":"a"}"#.to_string(), String::new()));
        let z = make_zip(&[("__MACOSX/manifest.json", b"{}"), ("midnight/manifest.json", br#"{"id":"m"}"#)]);
        assert_eq!(find_manifest(Cursor::new(z)).unwrap().1, "midnight/");
        let z = make_zip(&[("a/b/manifest.json", b"{}")]);
        assert_eq!(find_manifest(Cursor::new(z)), Err(ZipError::NoManifest));
        assert_eq!(find_manifest(Cursor::new(b"not a zip".to_vec())), Err(ZipError::NotAZip));
    }

    #[test]
    fn unpacks_only_safe_kept_files() {
        let z = make_zip(&[
            ("mod/manifest.json", b"{}"),
            ("mod/icon.png", b"png"),
            ("mod/dsp/tape.eel", b"@sample"),
            ("mod/fonts/Sora.ttf", b"ttf"),
            ("mod/module.apk", b"code"),
            ("mod/run.exe", b"exe"),
            ("mod/.hidden.png", b"x"),
            ("mod/__MACOSX/x.png", b"x"),
            ("other/outside.png", b"x"),
        ]);
        let dir = std::env::temp_dir().join(format!("mochy-modules-unpack-{}", std::process::id()));
        let n = unpack(Cursor::new(z), "mod/", &dir).unwrap();
        assert_eq!(n, 3);
        assert!(dir.join("icon.png").is_file());
        assert!(dir.join("dsp/tape.eel").is_file());
        assert!(dir.join("fonts/Sora.ttf").is_file());
        assert!(!dir.join("module.apk").exists());
        assert!(!dir.join("run.exe").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_zip_bombs() {
        let big = vec![0u8; 3 * 1024 * 1024];
        let z = make_zip(&[("manifest.json", b"{}"), ("bomb.png", &big)]);
        let dir = std::env::temp_dir().join(format!("mochy-modules-bomb-{}", std::process::id()));
        assert_eq!(unpack(Cursor::new(z), "", &dir).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keep_rules() {
        assert!(keeps("images/banner.webp"));
        assert!(!keeps("../x.png"));
        assert!(!keeps("a\\b.png"));
        assert!(!keeps("shader.agsl"));
    }
}
