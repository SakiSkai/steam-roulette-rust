// Portable persistence for Steam Roulette, backed by a single SQLite database
// that sits next to the .exe (`SteamRouletteRust.db`). The file is created on first
// launch if it does not exist; the app never touches %APPDATA%.
//
// Tables:
//  - images(app_id PRIMARY KEY, data)        cover art blobs
//  - picked_games(app_id PRIMARY KEY)        spin history
//  - excluded_games(app_id PRIMARY KEY)      right-click exclusions
//  - app_icons(app_id PRIMARY KEY, data)     small row-logo thumbnails
//  - preferences(key PRIMARY KEY, value)     last-winner panel state, etc.
//
// Audit fixes baked in vs. the C# original:
//  - Excluded games are now persisted (the C# original kept them in memory only).
//  - Last-winner state is a typed struct, never parsed back out of label text.

use std::{collections::HashSet, path::PathBuf};

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

/// Mirrors the C# `PanelGameAreaState` (PascalCase JSON keys) for cross-app compatibility.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct PanelState {
    pub game_name: String,
    pub app_id: i64,
}

const PANEL_STATE_KEY: &str = "panel_game_area_state";
const LAST_SELECTED_KEY: &str = "last_selected_app";

pub struct Store {
    conn: Connection,
}

impl Store {
    /// Opens (creating it on first launch) the SQLite database next to the exe.
    pub fn open() -> Self {
        let path = db_path();
        let conn = Connection::open(&path).unwrap_or_else(|e| {
            // Extremely defensive fallback: an in-memory DB keeps the app usable.
            eprintln!("could not open {}: {e}", path.display());
            Connection::open_in_memory().expect("in-memory SQLite always works")
        });
        // The DB doubles as a regenerable network cache; NORMAL sync skips
        // the fsync per write so backfill saves never hitch the UI thread.
        let _ = conn.execute_batch("PRAGMA synchronous = NORMAL");
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS images (
                 app_id INTEGER PRIMARY KEY,
                 data    BLOB NOT NULL
             );
             CREATE TABLE IF NOT EXISTS picked_games (
                 app_id INTEGER PRIMARY KEY
             );
             CREATE TABLE IF NOT EXISTS excluded_games (
                 app_id INTEGER PRIMARY KEY
             );
             CREATE TABLE IF NOT EXISTS preferences (
                 key   TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS game_names (
                 app_id INTEGER PRIMARY KEY,
                 name    TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS app_icons (
                app_id INTEGER PRIMARY KEY,
                data    BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS hero_images (
                app_id INTEGER PRIMARY KEY,
                data    BLOB NOT NULL
            );",
        )
        .expect("SQLite schema creation failed");
        // One-time purge (user_version bump): earlier row-logo builds cached
        // wide banner thumbnails here; row icons are now square clienticons.
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap_or(0);
        if version < 1 {
            let _ = conn.execute("DELETE FROM app_icons", []);
        }
        if version < 2 {
            // One-time purge: the centre stage now caches ultra-wide
            // library_hero.jpg art instead of the old header.jpg covers.
            let _ = conn.execute("DELETE FROM images", []);
            let _ = conn.execute("PRAGMA user_version = 2", []);
        }
        Self { conn }
    }

    // ---- hero (ultra-wide library background) images ----

    pub fn save_hero(&self, app_id: i64, bytes: &[u8]) {
        let _ = self.conn.execute(
            "INSERT INTO hero_images (app_id, data) VALUES (?1, ?2)
             ON CONFLICT(app_id) DO UPDATE SET data = excluded.data",
            params![app_id, bytes],
        );
    }

    pub fn load_hero(&self, app_id: i64) -> Option<Vec<u8>> {
        self.conn
            .query_row(
                "SELECT data FROM hero_images WHERE app_id = ?1",
                params![app_id],
                |row| row.get(0),
            )
            .ok()
    }

    // ---- id sets ----

    fn load_ids(&self, table: &str) -> HashSet<i64> {
        // `table` is one of two compile-time constants, never user input.
        let sql = format!("SELECT app_id FROM {table}");
        let Ok(mut rows) = self.conn.prepare(&sql) else {
            return HashSet::new();
        };
        let Ok(ids) = rows
            .query_map([], |row| row.get::<_, i64>(0))
            .map(|rows| rows.filter_map(Result::ok).collect())
        else {
            return HashSet::new();
        };
        ids
    }

    fn save_ids(&mut self, table: &str, ids: &HashSet<i64>) {
        // `table` is one of two compile-time constants, never user input.
        // Atomic rewrite: wrapped in a transaction so a failure mid-save
        // can never leave the table wiped.
        let Some(tx) = self.conn.transaction().ok() else {
            return;
        };
        let ok = tx
            .execute(&format!("DELETE FROM {table}"), [])
            .and_then(|_| {
                let mut stmt = tx.prepare(&format!(
                    "INSERT OR IGNORE INTO {table} (app_id) VALUES (?1)"
                ))?;
                ids.iter()
                    .try_for_each(|id| stmt.execute(params![id]).map(|_| ()))
            })
            .is_ok();
        if ok {
            let _ = tx.commit();
        } else {
            let _ = tx.rollback();
        }
    }

    pub fn load_picked(&self) -> HashSet<i64> {
        self.load_ids("picked_games")
    }

    pub fn save_picked(&mut self, ids: &HashSet<i64>) {
        self.save_ids("picked_games", ids)
    }

    pub fn load_excluded(&self) -> HashSet<i64> {
        self.load_ids("excluded_games")
    }

    pub fn save_excluded(&mut self, ids: &HashSet<i64>) {
        self.save_ids("excluded_games", ids)
    }

    // ---- preferences ----

    pub fn load_panel_state(&self) -> Option<PanelState> {
        let json: String = self
            .conn
            .query_row(
                "SELECT value FROM preferences WHERE key = ?1",
                params![PANEL_STATE_KEY],
                |row| row.get(0),
            )
            .ok()?;
        serde_json::from_str(&json).ok()
    }

    pub fn save_panel_state(&self, state: &PanelState) {
        if let Ok(json) = serde_json::to_string(state) {
            let _ = self.conn.execute(
                "INSERT INTO preferences (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![PANEL_STATE_KEY, json],
            );
        }
    }

    // ---- last selected game (startup highlight restore) ----

    pub fn load_last_selected(&self) -> Option<i64> {
        self.conn
            .query_row(
                "SELECT value FROM preferences WHERE key = ?1",
                params![LAST_SELECTED_KEY],
                |row| row.get::<_, String>(0),
            )
            .ok()
            .and_then(|v| v.parse::<i64>().ok())
    }

    pub fn save_last_selected(&self, app_id: i64) {
        let _ = self.conn.execute(
            "INSERT INTO preferences (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![LAST_SELECTED_KEY, app_id.to_string()],
        );
    }

    // ---- fetched game names (placeholder-name backfill cache) ----

    pub fn load_names(&self) -> std::collections::HashMap<i64, String> {
        let Ok(mut rows) = self.conn.prepare("SELECT app_id, name FROM game_names") else {
            return std::collections::HashMap::new();
        };
        let Ok(map) = rows
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map(|rows| rows.filter_map(Result::ok).collect())
        else {
            return std::collections::HashMap::new();
        };
        map
    }

    pub fn save_name(&self, app_id: i64, name: &str) {
        let _ = self.conn.execute(
            "INSERT INTO game_names (app_id, name) VALUES (?1, ?2)
             ON CONFLICT(app_id) DO UPDATE SET name = excluded.name",
            params![app_id, name],
        );
    }

    // ---- small row-logo icons (Steam-client style list logos) ----

    pub fn load_icons(&self) -> std::collections::HashMap<i64, Vec<u8>> {
        let Ok(mut rows) = self.conn.prepare("SELECT app_id, data FROM app_icons") else {
            return std::collections::HashMap::new();
        };
        let Ok(map) = rows
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
            })
            .map(|rows| rows.filter_map(Result::ok).collect())
        else {
            return std::collections::HashMap::new();
        };
        map
    }

    pub fn save_icon(&self, app_id: i64, bytes: &[u8]) {
        let _ = self.conn.execute(
            "INSERT INTO app_icons (app_id, data) VALUES (?1, ?2)
             ON CONFLICT(app_id) DO UPDATE SET data = excluded.data",
            params![app_id, bytes],
        );
    }

    /// App ids that already have a cached row icon in the DB. Cheap
    /// existence probe (no BLOBs) so the startup backfill never re-downloads
    /// icons the database already holds.
    pub fn icon_ids(&self) -> HashSet<i64> {
        self.load_ids("app_icons")
    }

    /// Deletes ALL stored data: every table is emptied and the file is
    /// compacted in place (VACUUM), which is safe even while background
    /// worker threads hold their own connections to the same database —
    /// they simply see the emptied tables afterwards.
    pub fn wipe(&self) {
        let _ = self.conn.execute_batch(
            "DELETE FROM images;
             DELETE FROM hero_images;
             DELETE FROM picked_games;
             DELETE FROM excluded_games;
             DELETE FROM game_names;
             DELETE FROM app_icons;
             DELETE FROM preferences;
             VACUUM;",
        );
    }
}

/// The database file lives next to the running .exe — the app's portable home.
pub fn db_path() -> PathBuf {
    let dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| std::env::temp_dir().join("SteamRoulette"));
    std::fs::create_dir_all(&dir).ok();
    dir.join("SteamRouletteRust.db")
}
