//! Consistent copies of the database for backups, and a check that a
//! database file from a backup is safe to swap in.

use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use crate::{Db, SCHEMA_VERSION, StorageError, StorageResult};

impl Db {
    /// Write a consistent, self-contained copy of the database to `dest`
    /// (`VACUUM INTO`: no `-wal` file needed, safe while the app runs).
    /// `dest` must not exist yet.
    pub fn snapshot_to(&self, dest: &Path) -> StorageResult<()> {
        let dest = dest.to_str().ok_or_else(|| StorageError::Other("backup path isn't valid UTF-8".into()))?;
        self.conn().execute("VACUUM INTO ?1", [dest])?;
        Ok(())
    }
}

/// Snapshot the database file at `src` (opened separately, read-only) into
/// `dest`. Used when the app's own connection isn't at hand.
pub fn snapshot_file(src: &Path, dest: &Path) -> StorageResult<()> {
    let conn = Connection::open_with_flags(src, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.busy_timeout(std::time::Duration::from_secs(30))?;
    let dest = dest.to_str().ok_or_else(|| StorageError::Other("backup path isn't valid UTF-8".into()))?;
    conn.execute("VACUUM INTO ?1", [dest])?;
    Ok(())
}

/// Check a database file from a backup before it replaces the current one:
/// it must be SQLite, pass `quick_check`, have the library tables, and not
/// be from a newer schema than this build. Returns its `user_version`.
pub fn validate_db_file(path: &Path) -> StorageResult<i32> {
    let mut head = [0u8; 16];
    {
        use std::io::Read;
        let mut f = std::fs::File::open(path)?;
        f.read_exact(&mut head).map_err(|_| StorageError::Other("the database file is too short".into()))?;
    }
    if &head != b"SQLite format 3\0" {
        return Err(StorageError::Other("not a SQLite database".into()));
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    let check: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if check != "ok" {
        return Err(StorageError::Other(format!("the database is damaged ({check})")));
    }
    let version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > SCHEMA_VERSION {
        return Err(StorageError::Other(format!("the database is from a newer Mochy (schema v{version}, this build v{SCHEMA_VERSION})")));
    }
    let has_songs: i64 = conn.query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'song'", [], |r| r.get(0))?;
    if has_songs == 0 {
        return Err(StorageError::Other("the database has no library in it".into()));
    }
    Ok(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_and_validate() {
        let dir = std::env::temp_dir().join(format!("mochy-snapshot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("mochy.db");
        let db = Db::open(&src).unwrap();
        db.create_playlist("Road trip").unwrap();
        let copy = dir.join("copy.db");
        db.snapshot_to(&copy).unwrap();
        assert_eq!(validate_db_file(&copy).unwrap(), SCHEMA_VERSION);
        let reopened = Db::open(&copy).unwrap();
        assert!(reopened.playlists().unwrap().iter().any(|p| p.name == "Road trip"));
        drop(reopened);
        let copy2 = dir.join("copy2.db");
        snapshot_file(&src, &copy2).unwrap();
        assert!(validate_db_file(&copy2).is_ok());
        // not a database
        let junk = dir.join("junk.db");
        std::fs::write(&junk, b"hello world, not sqlite at all").unwrap();
        assert!(validate_db_file(&junk).is_err());
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
