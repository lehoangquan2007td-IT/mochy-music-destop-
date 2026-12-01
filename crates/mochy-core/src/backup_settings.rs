//! Settings → Backup & restore (Android `backup/*`, 8b007fcf). The WebDAV
//! login itself is a secret and lives DPAPI-encrypted outside this file.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupSettings {
    /// Back up to the connected WebDAV server on a schedule while Mochy runs.
    pub auto_cloud: bool,
    /// Hours between automatic backups, one of [`Self::EVERY_HOURS_STEPS`].
    pub every_hours: u32,
    /// How many of this computer's backups to keep on the server.
    pub keep: u32,
    /// Put sign-ins (DPAPI files, scrobble sessions) into backups. They only
    /// work again on the same Windows account.
    pub include_sign_ins: bool,
    /// Unix milliseconds of the last cloud backup (0 = never).
    pub last_cloud_backup_ms: i64,
}

impl BackupSettings {
    pub const EVERY_HOURS_STEPS: [u32; 7] = [1, 3, 6, 12, 24, 72, 168];
    pub const DEFAULT_EVERY_HOURS: u32 = 24;
    pub const DEFAULT_KEEP: u32 = 5;
    pub const MAX_KEEP: u32 = 10;
}

impl Default for BackupSettings {
    fn default() -> Self {
        Self {
            auto_cloud: false,
            every_hours: Self::DEFAULT_EVERY_HOURS,
            keep: Self::DEFAULT_KEEP,
            include_sign_ins: false,
            last_cloud_backup_ms: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_partial() {
        let b: BackupSettings = serde_json::from_str(r#"{"auto_cloud":true}"#).unwrap();
        assert!(b.auto_cloud);
        assert_eq!(b.every_hours, 24);
        assert_eq!(b.keep, 5);
        assert!(!b.include_sign_ins);
    }
}
