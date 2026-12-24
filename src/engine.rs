// Steam library discovery, VDF/manifest parsing, and game launching.
//
// Audit fixes baked in vs. the C# original:
//  - LaunchGame uses the registry (SteamExe) instead of a hardcoded drive list.
//  - No Thread.Sleep on the UI thread; cold-start delays happen on background threads.
//  - Single-pass manifest enumeration (the C# original scanned every appmanifest twice).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use winreg::{RegKey, enums::*};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SteamGame {
    pub app_id: i64,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineStatus {
    Ready,
    Error,
}

pub struct ScanResult {
    pub status: EngineStatus,
    pub library_paths: Vec<String>,
    pub games: Vec<SteamGame>,
    pub error_message: String,
}

/// Common install locations probed when the registry gives no answer.
const COMMON_STEAM_DIRS: &[&str] = &[
    r"C:\Program Files (x86)\Steam",
    r"C:\Program Files\Steam",
    r"D:\Program Files (x86)\Steam",
    r"D:\Program Files\Steam",
    r"E:\Program Files (x86)\Steam",
];

/// Well-known library roots that may exist without a Steam install being registered.
const KNOWN_LIBRARY_DIRS: &[&str] = &[
    r"C:\Games\Steam",
    r"D:\SteamLibrary",
    r"D:\Games\Steam",
    r"X:\SteamLibrary",
    r"Z:\SteamLibrary",
    r"C:\SteamLibrary",
    r"E:\SteamLibrary",
];

pub fn scan_libraries() -> ScanResult {
    match try_scan_libraries() {
        Ok(result) => result,
        Err(err) => ScanResult {
            status: EngineStatus::Error,
            library_paths: Vec::new(),
            games: Vec::new(),
            error_message: err,
        },
    }
}

fn try_scan_libraries() -> Result<ScanResult, String> {
    let mut candidate_roots = find_steam_roots();

    // Known library dirs may exist even when no Steam root is registered.
    for dir in KNOWN_LIBRARY_DIRS {
        let p = Path::new(dir);
        if p.is_dir() && p.join("steamapps").join("libraryfolders.vdf").is_file() {
            candidate_roots.insert_key(dir);
        }
    }

    // Every root that carries a libraryfolders.vdf contributes its declared libraries.
    // Dedup is separator- and case-insensitive (the registry reports "c:/games/steam").
    let mut libraries: Vec<String> = Vec::new();
    let mut seen_libs: HashSet<String> = HashSet::new();
    for root in candidate_roots.keys() {
        let vdf_path = Path::new(root).join("steamapps").join("libraryfolders.vdf");
        if !vdf_path.is_file() || !seen_libs.insert(norm_path(root)) {
            continue;
        }
        libraries.push(root.clone());
        if let Ok(content) = fs::read_to_string(&vdf_path) {
            for p in parse_library_paths_from_vdf(&content) {
                if seen_libs.insert(norm_path(&p)) {
                    libraries.push(p);
                }
            }
        }
    }

    if libraries.is_empty() {
        return Err(
            "No Steam library folders found. Make sure Steam is installed and you have games."
                .into(),
        );
    }

    // Single pass over manifests: build the game list directly (no duplicate enumeration).
    let mut games: Vec<SteamGame> = Vec::new();
    let mut seen_app_ids: HashSet<i64> = HashSet::new();
    for lib in &libraries {
        let steamapps = Path::new(lib).join("steamapps");
        let entries = match fs::read_dir(&steamapps) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let file_name = file_name.to_string_lossy();
            if let Some(app_id_str) = file_name
                .strip_prefix("appmanifest_")
                .and_then(|s| s.strip_suffix(".acf"))
                && let Ok(app_id) = app_id_str.parse::<i64>()
                && seen_app_ids.insert(app_id)
            {
                let name = extract_game_name_from_manifest(&entry.path(), app_id);
                games.push(SteamGame { app_id, name });
            }
        }
    }

    if games.is_empty() {
        return Err("No installed games found. Install some games in Steam and try again.".into());
    }

    games.sort_by_key(|a| a.name.to_lowercase());
    libraries.sort();
    Ok(ScanResult {
        status: EngineStatus::Ready,
        library_paths: libraries,
        games,
        error_message: String::new(),
    })
}

/// Normalize a Windows path for case-/separator-insensitive dedup.
fn norm_path(p: &str) -> String {
    p.replace('/', "\\").to_lowercase()
}

/// Separator- and case-insensitive set of Steam root folders.
struct RootSet {
    keys: Vec<String>,
    seen: HashSet<String>,
}

impl RootSet {
    fn insert_key(&mut self, path: &str) {
        if self.seen.insert(norm_path(path)) {
            self.keys.push(path.to_string());
        }
    }
    fn keys(&self) -> &[String] {
        &self.keys
    }
}

fn find_steam_roots() -> RootSet {
    let mut roots = RootSet {
        keys: Vec::new(),
        seen: HashSet::new(),
    };

    for dir in COMMON_STEAM_DIRS {
        let p = Path::new(dir);
        if p.is_dir() && p.join("steamapps").join("libraryfolders.vdf").is_file() {
            roots.insert_key(dir);
        }
    }

    // Registry: HKCU and HKLM \Software\Valve\Steam\SteamExe (the reliable source).
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let key = match RegKey::predef(hive).open_subkey(r"SOFTWARE\Valve\Steam") {
            Ok(key) => key,
            Err(_) => continue,
        };
        let steam_exe: Result<String, _> = key.get_value("SteamExe");
        if let Ok(exe) = steam_exe
            && !exe.is_empty()
            && let Some(dir) = Path::new(&exe).parent()
            && dir.is_dir()
            && dir.join("steamapps").join("libraryfolders.vdf").is_file()
        {
            roots.insert_key(&dir.to_string_lossy());
        }
    }

    roots
}

/// Naive line-based parse of libraryfolders.vdf: lines like  "path"  "C:\\Games\\Steam".
fn parse_library_paths_from_vdf(content: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        let Some(idx) = trimmed.find("\"path\"") else {
            continue;
        };
        let mut i = idx + "\"path\"".len();
        while i < trimmed.len()
            && (trimmed.as_bytes()[i] == b' '
                || trimmed.as_bytes()[i] == b'\t'
                || trimmed.as_bytes()[i] == b'"')
        {
            i += 1;
        }
        let Some(rel) = trimmed[i..].find('"') else {
            continue;
        };
        let escaped = &trimmed[i..i + rel];
        let path = escaped.replace("\\\\", "\\");
        if Path::new(&path).is_dir() {
            paths.push(path);
        }
    }
    paths
}

/// Pull the display name out of an appmanifest_*.acf ("name" "Some Game").
fn extract_game_name_from_manifest(manifest_path: &Path, app_id: i64) -> String {
    let fallback = format!("AppID {}", app_id);
    let Ok(bytes) = fs::read(manifest_path) else {
        return fallback;
    };
    let content = decode_manifest_bytes(&bytes);
    for line in content.lines() {
        let trimmed = line.trim();
        let Some(idx) = trimmed.find("\"name\"") else {
            continue;
        };
        let mut i = idx + "\"name\"".len();
        while i < trimmed.len()
            && (trimmed.as_bytes()[i] == b' '
                || trimmed.as_bytes()[i] == b'\t'
                || trimmed.as_bytes()[i] == b'"')
        {
            i += 1;
        }
        let Some(rel) = trimmed[i..].find('"') else {
            continue;
        };
        let name = &trimmed[i..i + rel];
        if !name.is_empty() {
            return name.to_string();
        }
    }
    fallback
}

/// Decode raw manifest bytes: UTF-16LE when the file starts with the FF FE BOM,
/// otherwise UTF-8 (lossy). Fixes mojibake from Valve's UTF-16 manifests.
fn decode_manifest_bytes(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Is steam.exe currently running? (tasklist filter; CREATE_NO_WINDOW so no console flashes.)
#[cfg(windows)]
pub fn steam_is_running() -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    Command::new("tasklist.exe")
        .args(["/FI", "IMAGENAME eq steam.exe", "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("steam.exe"))
        .unwrap_or(false)
}

#[cfg(not(windows))]
pub fn steam_is_running() -> bool {
    false
}

/// Locate Steam.exe: registry first, then common install dirs.
pub fn find_steam_exe() -> Option<PathBuf> {
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        if let Ok(key) = RegKey::predef(hive).open_subkey(r"SOFTWARE\Valve\Steam") {
            let steam_exe: Result<String, _> = key.get_value("SteamExe");
            if let Ok(exe) = steam_exe
                && !exe.is_empty()
                && Path::new(&exe).is_file()
            {
                return Some(PathBuf::from(exe));
            }
        }
    }
    for dir in COMMON_STEAM_DIRS {
        let exe = Path::new(dir).join("Steam.exe");
        if exe.is_file() {
            return Some(exe);
        }
    }
    None
}

/// Launch a game via the steam:// protocol.
/// If Steam is not running, start it first and fire the URI from a background
/// thread after a short delay (never blocks the caller / UI thread).
pub fn launch_game(app_id: i64) -> Result<(), String> {
    let uri = format!("steam://rungameid/{}", app_id);
    let was_running = steam_is_running();

    if !was_running && let Some(exe) = find_steam_exe() {
        Command::new(exe)
            .spawn()
            .map_err(|e| format!("Failed to start Steam: {}", e))?;
        // Cold start: give Steam a few seconds, then fire the URI off-thread.
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            let _ = open::that(&uri);
        });
        return Ok(());
    }
    // No Steam.exe found; fall through to the protocol URI anyway —
    // the registered handler will cold-start Steam by itself.

    open::that(&uri).map_err(|e| e.to_string())
}

/// Steamweb CDN header image URL (parity with the C# original).
pub fn cover_image_url(app_id: i64) -> String {
    format!(
        "https://steamcdn-a.akamaihd.net/steam/apps/{}/header.jpg",
        app_id
    )
}
