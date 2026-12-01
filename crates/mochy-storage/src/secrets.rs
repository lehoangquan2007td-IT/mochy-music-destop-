//! Small secrets the user entered or obtained (a ListenBrainz user token, a
//! WebDAV backup login …), each in its own `<name>.bin` in the data dir,
//! encrypted with Windows DPAPI for the current user like `yt_session.bin`.
//! Every secret gets its own DPAPI entropy, so one blob can't be passed off
//! as another. Other platforms store the plain bytes with owner-only
//! permissions. Values are never logged.

use std::path::PathBuf;

/// File of the secret `name` (letters, digits, `_` and `-` only).
pub fn secret_path(name: &str) -> PathBuf {
    debug_assert!(valid_name(name), "bad secret name {name}");
    crate::data_dir().join(format!("{name}.bin"))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The stored secret, or None when missing / unreadable (e.g. a blob from
/// another Windows account).
pub fn load_secret(name: &str) -> Option<String> {
    let bytes = std::fs::read(secret_path(name)).ok()?;
    let plain = unprotect_named(name, &bytes).ok()?;
    String::from_utf8(plain).ok().filter(|s| !s.is_empty())
}

/// Encrypt and store `value` (write-then-rename).
pub fn save_secret(name: &str, value: &str) -> Result<(), String> {
    if !valid_name(name) {
        return Err(format!("bad secret name {name}"));
    }
    let blob = protect_named(name, value.as_bytes())?;
    let path = secret_path(name);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("bin.tmp");
    std::fs::write(&tmp, blob).map_err(|e| e.to_string())?;
    crate::yt_session::restrict_permissions(&tmp);
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

pub fn delete_secret(name: &str) {
    let _ = std::fs::remove_file(secret_path(name));
}

fn entropy(name: &str) -> Vec<u8> {
    format!("mochy-desktop/secret/{name}/v1").into_bytes()
}

#[cfg(windows)]
pub fn protect_named(name: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    crate::yt_session::dpapi(data, &entropy(name), true)
}

#[cfg(windows)]
pub fn unprotect_named(name: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    crate::yt_session::dpapi(data, &entropy(name), false)
}

#[cfg(not(windows))]
pub fn protect_named(name: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    let _ = entropy(name);
    Ok(data.to_vec())
}

#[cfg(not(windows))]
pub fn unprotect_named(_name: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    Ok(data.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_roundtrip_and_isolation() {
        let blob = protect_named("listenbrainz_token", b"abc-123").unwrap();
        assert_eq!(unprotect_named("listenbrainz_token", &blob).unwrap(), b"abc-123");
        #[cfg(windows)]
        {
            assert_ne!(blob.as_slice(), b"abc-123".as_slice());
            // another secret's entropy can't open it
            assert!(unprotect_named("webdav_backup", &blob).is_err());
        }
        assert!(valid_name("webdav_backup"));
        assert!(!valid_name("../x"));
        assert!(!valid_name(""));
    }
}
