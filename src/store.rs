// Portable persistence for Steam Roulette: everything lives next to the .exe.
//
// - State files (picked_games.json, excluded_ids.json,
//   panel_game_area_state.json) sit in the exe's own directory.
// - Cover art is cached in <exe dir>\.imagecache.
//
// Audit fixes baked in vs. the C# original:
//  - Excluded games are now persisted (the C# original kept them in memory only).
//  - Last-winner state is a typed struct, never parsed back out of label text.
//  - picked_games.json stays format-compatible with the C# app (plain int array).

use std::{
    collections::HashSet,
    fs,
    path::PathBuf,
};

use serde::{Deserialize, Serialize};

/// Mirrors the C# `PanelGameAreaState` (PascalCase JSON keys) for cross-app compatibility.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct PanelState {
    pub game_name: String,
    pub app_id: i64,
}

pub struct Store {
    dir: PathBuf,
}

impl Store {
    /// Opens the portable state directory (the exe's own folder) and
    /// creates the `.imagecache` subfolder for cover art.
    pub fn open() -> Self {
        let dir = state_dir();
        let _ = fs::create_dir_all(&dir);
        let _ = fs::create_dir_all(dir.join(".imagecache"));
        Self { dir }
    }

    pub fn images_dir(&self) -> PathBuf {
        self.dir.join(".imagecache")
    }

    fn path(&self, file: &str) -> PathBuf {
        self.dir.join(file)
    }

    /// Loads a JSON array of app ids; missing/corrupt file yields an empty set.
    pub fn load_ids(&self, file: &str) -> HashSet<i64> {
        match fs::read_to_string(self.path(file)) {
            Ok(json) => serde_json::from_str::<Vec<i64>>(&json)
                .map(|ids| ids.into_iter().collect())
                .unwrap_or_default(),
            Err(_) => HashSet::new(),
        }
    }

    /// Saves app ids as a stable (sorted) JSON array. Errors are non-fatal (best effort).
    pub fn save_ids(&self, file: &str, ids: &HashSet<i64>) {
        let mut sorted: Vec<i64> = ids.iter().copied().collect();
        sorted.sort_unstable();
        if let Ok(json) = serde_json::to_string_pretty(&sorted) {
            let _ = fs::write(self.path(file), json);
        }
    }

    pub fn load_panel_state(&self) -> Option<PanelState> {
        let json = fs::read_to_string(self.path("panel_game_area_state.json")).ok()?;
        serde_json::from_str(&json).ok()
    }

    pub fn save_panel_state(&self, state: &PanelState) {
        if let Ok(json) = serde_json::to_string_pretty(state) {
            let _ = fs::write(self.path("panel_game_area_state.json"), json);
        }
    }
}

/// The directory containing the running .exe — the app's portable home.
/// Falls back to the current working directory only if the exe path
/// cannot be determined.
fn state_dir() -> PathBuf {
    match std::env::current_exe() {
        Ok(exe) => exe
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("SteamRoulette")),
        Err(_) => std::env::temp_dir().join("SteamRoulette"),
    }
}