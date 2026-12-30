//! 歌词缓存（SQLite）。

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

use crate::settings;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS track (
  id                 INTEGER PRIMARY KEY,
  cache_key          TEXT UNIQUE NOT NULL,
  provider           TEXT,
  title              TEXT NOT NULL,
  artist             TEXT,
  album              TEXT,
  duration_ms        INTEGER,
  cover_url          TEXT,
  last_seen          REAL NOT NULL,
  play_count         INTEGER DEFAULT 1
);

CREATE TABLE IF NOT EXISTS lyrics (
  track_id       INTEGER PRIMARY KEY REFERENCES track(id),
  source         TEXT NOT NULL,
  synced_lrc     TEXT NOT NULL,
  offset_ms      INTEGER DEFAULT 0,
  score          REAL,
  manual         INTEGER DEFAULT 0,
  fetched_at     REAL NOT NULL,
  trans_lrc      TEXT DEFAULT '',
  roman_lrc      TEXT DEFAULT ''
);
"#;

/// 缓存命中的歌词记录。
#[derive(Debug, Clone)]
pub struct CachedLyrics {
    pub lrc_text: String,
    pub source: String,
    pub offset_ms: i64,
    pub trans_lrc: String,
    pub roman_lrc: String,
    pub cover_url: Option<String>,
}

/// 歌词缓存数据库。
pub struct LyricsCache {
    conn: Connection,
}

impl LyricsCache {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path).context("open cache db")?;
        conn.execute_batch("PRAGMA journal_mode=WAL;")?;
        conn.execute_batch(SCHEMA)?;
        let cache = Self { conn };
        cache.migrate()?;
        Ok(cache)
    }

    pub fn open_default() -> Result<Self> {
        Self::open(&settings::db_path())
    }

    fn migrate(&self) -> Result<()> {
        let mut stmt = self.conn.prepare("PRAGMA table_info(lyrics)")?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(|r| r.ok())
            .collect();
        if !cols.iter().any(|c| c == "trans_lrc") {
            self.conn.execute("ALTER TABLE lyrics ADD COLUMN trans_lrc TEXT DEFAULT ''", [])?;
        }
        if !cols.iter().any(|c| c == "roman_lrc") {
            self.conn.execute("ALTER TABLE lyrics ADD COLUMN roman_lrc TEXT DEFAULT ''", [])?;
        }
        let mut track_stmt = self.conn.prepare("PRAGMA table_info(track)")?;
        let track_cols: Vec<String> = track_stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(|r| r.ok())
            .collect();
        if !track_cols.iter().any(|c| c == "cover_url") {
            self.conn.execute("ALTER TABLE track ADD COLUMN cover_url TEXT", [])?;
        }
        Ok(())
    }

    pub fn get_lyrics(&self, cache_key: &str) -> Result<Option<CachedLyrics>> {
        let row = self
            .conn
            .query_row(
                "SELECT l.synced_lrc, l.source, l.offset_ms, l.trans_lrc, l.roman_lrc, t.cover_url
                   FROM lyrics l JOIN track t ON t.id = l.track_id
                  WHERE t.cache_key = ?",
                params![cache_key],
                |row| {
                    Ok(CachedLyrics {
                        lrc_text: row.get(0)?,
                        source: row.get(1)?,
                        offset_ms: row.get::<_, Option<i64>>(2)?.unwrap_or(0),
                        trans_lrc: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                        roman_lrc: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                        cover_url: row.get::<_, Option<String>>(5)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn put(
        &self,
        cache_key: &str,
        provider: &str,
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration_ms: Option<i64>,
        cover_url: Option<&str>,
        source: &str,
        lrc_text: &str,
        score: Option<f64>,
        trans_lrc: &str,
        roman_lrc: &str,
    ) -> Result<()> {
        let now = crate::recognize::netease::now_secs();
        self.conn.execute(
            "INSERT INTO track (cache_key, provider, title, artist, album, duration_ms, cover_url, last_seen, play_count)
             VALUES (?,?,?,?,?,?,?,?,1)
             ON CONFLICT(cache_key) DO UPDATE SET
               last_seen = excluded.last_seen,
               play_count = play_count + 1,
               cover_url = COALESCE(excluded.cover_url, track.cover_url)",
            params![cache_key, provider, title, artist, album, duration_ms, cover_url, now],
        )?;
        let track_id: i64 = self.conn.query_row(
            "SELECT id FROM track WHERE cache_key = ?",
            params![cache_key],
            |row| row.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO lyrics (track_id, source, synced_lrc, score, fetched_at, manual, trans_lrc, roman_lrc)
             VALUES (?,?,?,?,?,0,?,?)
             ON CONFLICT(track_id) DO UPDATE SET
               source = excluded.source,
               synced_lrc = excluded.synced_lrc,
               score = excluded.score,
               fetched_at = excluded.fetched_at,
               trans_lrc = excluded.trans_lrc,
               roman_lrc = excluded.roman_lrc
             WHERE lyrics.manual = 0",
            params![track_id, source, lrc_text, score, now, trans_lrc, roman_lrc],
        )?;
        Ok(())
    }

    /// 给已有缓存曲目补写封面地址。
    pub fn set_cover_url(&self, cache_key: &str, cover_url: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE track SET cover_url = ? WHERE cache_key = ?",
            params![cover_url, cache_key],
        )?;
        Ok(())
    }

    pub fn put_manual(&self, cache_key: &str, lrc_text: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE lyrics SET synced_lrc = ?, manual = 1
              WHERE track_id = (SELECT id FROM track WHERE cache_key = ?)",
            params![lrc_text, cache_key],
        )?;
        Ok(())
    }

    pub fn stats(&self) -> Result<(i64, i64)> {
        let tracks: i64 = self.conn.query_row("SELECT COUNT(*) FROM track", [], |r| r.get(0))?;
        let with_lyrics: i64 = self.conn.query_row("SELECT COUNT(*) FROM lyrics", [], |r| r.get(0))?;
        Ok((tracks, with_lyrics))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let dir = std::env::temp_dir().join(format!("ll_cache_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("cache.db");
        let _ = std::fs::remove_file(&path);
        let cache = LyricsCache::open(&path).unwrap();
        cache
            .put("netease:1", "netease", "歌", "手", None, Some(1000), Some("https://example.com/c.jpg"), "netease", "[00:01.00]词", Some(1.0), "[00:01.00]翻译", "[00:01.00]shi")
            .unwrap();
        let hit = cache.get_lyrics("netease:1").unwrap().unwrap();
        assert_eq!(hit.lrc_text, "[00:01.00]词");
        assert_eq!(hit.trans_lrc, "[00:01.00]翻译");
        assert_eq!(hit.roman_lrc, "[00:01.00]shi");
        assert_eq!(hit.cover_url.as_deref(), Some("https://example.com/c.jpg"));
        assert_eq!(cache.stats().unwrap(), (1, 1));
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
    }
}