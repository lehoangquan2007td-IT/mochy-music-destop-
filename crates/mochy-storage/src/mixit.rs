//! Mix It storage (Android `playlist_transition` table + the playlist's
//! `mixItEnabled` / `mixItFallback` columns). Desktop-only tables, created
//! on first use (`CREATE TABLE IF NOT EXISTS`, additive) so the Room-shaped
//! schema and its version stay untouched. A transition row keeps its fields
//! as JSON, so new fields only need `#[serde(default)]`.

use rusqlite::{OptionalExtension, params};

use mochy_core::mixit::{MixItFallback, PlaylistMixIt, PlaylistTransition};

use crate::{Db, StorageResult};

const TABLES: &str = "CREATE TABLE IF NOT EXISTS `_mixit_playlist` (`playlistId` TEXT NOT NULL, `enabled` INTEGER NOT NULL DEFAULT 0, `fallback` TEXT, PRIMARY KEY(`playlistId`));
CREATE TABLE IF NOT EXISTS `_mixit_transition` (`playlistId` TEXT NOT NULL, `fromSongId` TEXT NOT NULL, `toSongId` TEXT NOT NULL, `json` TEXT NOT NULL, `updatedAt` INTEGER NOT NULL, PRIMARY KEY(`playlistId`, `fromSongId`, `toSongId`));";

impl Db {
    /// A playlist's Mix It switch, fallback and transitions.
    pub fn playlist_mixit(&self, playlist_id: &str) -> StorageResult<PlaylistMixIt> {
        let conn = self.conn();
        conn.execute_batch(TABLES)?;
        let head: Option<(bool, Option<String>)> = conn
            .query_row("SELECT enabled, fallback FROM _mixit_playlist WHERE playlistId = ?1", params![playlist_id], |r| {
                Ok((r.get::<_, i64>(0)? != 0, r.get::<_, Option<String>>(1)?))
            })
            .optional()?;
        let mut stmt = conn.prepare("SELECT json FROM _mixit_transition WHERE playlistId = ?1 ORDER BY updatedAt")?;
        let transitions = stmt
            .query_map(params![playlist_id], |r| r.get::<_, String>(0))?
            .filter_map(Result::ok)
            .filter_map(|j| serde_json::from_str::<PlaylistTransition>(&j).ok())
            .collect();
        let (enabled, fallback) = head.unwrap_or((false, None));
        Ok(PlaylistMixIt { enabled, fallback: MixItFallback::from_name(fallback.as_deref()), transitions })
    }

    pub fn set_playlist_mixit_enabled(&self, playlist_id: &str, enabled: bool) -> StorageResult<()> {
        let conn = self.conn();
        conn.execute_batch(TABLES)?;
        conn.execute(
            "INSERT INTO _mixit_playlist (playlistId, enabled) VALUES (?1, ?2)
             ON CONFLICT(playlistId) DO UPDATE SET enabled = excluded.enabled",
            params![playlist_id, enabled as i64],
        )?;
        Ok(())
    }

    /// `AppDefault` is stored as NULL (Android does the same).
    pub fn set_playlist_mixit_fallback(&self, playlist_id: &str, fallback: MixItFallback) -> StorageResult<()> {
        let conn = self.conn();
        conn.execute_batch(TABLES)?;
        let stored = (fallback != MixItFallback::AppDefault).then(|| fallback.name());
        conn.execute(
            "INSERT INTO _mixit_playlist (playlistId, enabled, fallback) VALUES (?1, 0, ?2)
             ON CONFLICT(playlistId) DO UPDATE SET fallback = excluded.fallback",
            params![playlist_id, stored],
        )?;
        Ok(())
    }

    pub fn upsert_playlist_transition(&self, t: &PlaylistTransition) -> StorageResult<()> {
        let conn = self.conn();
        conn.execute_batch(TABLES)?;
        let json = serde_json::to_string(t)?;
        conn.execute(
            "INSERT INTO _mixit_transition (playlistId, fromSongId, toSongId, json, updatedAt) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(playlistId, fromSongId, toSongId) DO UPDATE SET json = excluded.json, updatedAt = excluded.updatedAt",
            params![t.playlist_id, t.from_song_id, t.to_song_id, json, t.updated_at],
        )?;
        Ok(())
    }

    pub fn delete_playlist_transition(&self, playlist_id: &str, from: &str, to: &str) -> StorageResult<()> {
        let conn = self.conn();
        conn.execute_batch(TABLES)?;
        conn.execute(
            "DELETE FROM _mixit_transition WHERE playlistId = ?1 AND fromSongId = ?2 AND toSongId = ?3",
            params![playlist_id, from, to],
        )?;
        Ok(())
    }

    pub fn clear_playlist_transitions(&self, playlist_id: &str) -> StorageResult<()> {
        let conn = self.conn();
        conn.execute_batch(TABLES)?;
        conn.execute("DELETE FROM _mixit_transition WHERE playlistId = ?1", params![playlist_id])?;
        Ok(())
    }

    /// Playlists that have Mix It switched on.
    pub fn mixit_enabled_playlists(&self) -> StorageResult<Vec<String>> {
        let conn = self.conn();
        conn.execute_batch(TABLES)?;
        let mut stmt = conn.prepare("SELECT playlistId FROM _mixit_playlist WHERE enabled != 0")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.filter_map(Result::ok).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixit_roundtrip() {
        let db = Db::open_in_memory().unwrap();
        let empty = db.playlist_mixit("LP1").unwrap();
        assert!(!empty.enabled && empty.transitions.is_empty());
        assert_eq!(empty.fallback, MixItFallback::AppDefault);

        db.set_playlist_mixit_enabled("LP1", true).unwrap();
        db.set_playlist_mixit_fallback("LP1", MixItFallback::AutoCrossfade).unwrap();
        let mut t = PlaylistTransition::new("LP1", "a", "b", 150_000, 12_000);
        t.out_effect = "ECHO".into();
        t.updated_at = 1;
        db.upsert_playlist_transition(&t).unwrap();
        db.upsert_playlist_transition(&PlaylistTransition { updated_at: 2, ..PlaylistTransition::new("LP1", "b", "c", 1, 2) }).unwrap();
        t.duration_ms = 4_000;
        t.updated_at = 3;
        db.upsert_playlist_transition(&t).unwrap();

        let m = db.playlist_mixit("LP1").unwrap();
        assert!(m.enabled);
        assert_eq!(m.fallback, MixItFallback::AutoCrossfade);
        assert_eq!(m.transitions.len(), 2);
        assert_eq!(m.get("a", "b").unwrap().duration_ms, 4_000);
        assert_eq!(m.get("a", "b").unwrap().out_effect, "ECHO");
        assert_eq!(db.mixit_enabled_playlists().unwrap(), vec!["LP1".to_string()]);

        // fallback back to the app default is stored as NULL and keeps the switch
        db.set_playlist_mixit_fallback("LP1", MixItFallback::AppDefault).unwrap();
        assert_eq!(db.playlist_mixit("LP1").unwrap().fallback, MixItFallback::AppDefault);
        assert!(db.playlist_mixit("LP1").unwrap().enabled);

        db.delete_playlist_transition("LP1", "a", "b").unwrap();
        assert_eq!(db.playlist_mixit("LP1").unwrap().transitions.len(), 1);
        db.clear_playlist_transitions("LP1").unwrap();
        assert!(db.playlist_mixit("LP1").unwrap().transitions.is_empty());
        // other playlists are untouched
        assert!(!db.playlist_mixit("LP2").unwrap().enabled);
    }
}
