// Cover-art fetching with an on-disk cache under %APPDATA%\SteamRoulette\images.
//
// Audit fixes baked in vs. the C# original:
//  - Cache lives in %APPDATA% (writable everywhere), not next to the exe
//    (the C# original wrote into AppContext.BaseDirectory, which breaks for
//    installs under Program Files).
//  - Bytes are decoded fully into memory; no Image.FromFile-style file locks.

use std::path::Path;
use std::time::Duration;

use crate::engine::cover_image_url;

const HTTP_TIMEOUT: Duration = Duration::from_secs(15);

/// Returns the raw image bytes for an app's header image: cache first, network fallback.
/// Best-effort: `None` means "show no cover".
pub fn fetch_cover_bytes(app_id: i64, cache_dir: &Path) -> Option<Vec<u8>> {
    let cache_path = cache_dir.join(format!("{}.jpg", app_id));

    // Cache hit: read the whole file into memory (no lingering file handle).
    if let Ok(bytes) = std::fs::read(&cache_path) {
        if !bytes.is_empty() {
            return Some(bytes);
        }
    }

    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(HTTP_TIMEOUT))
        .build()
        .new_agent();

    let url = cover_image_url(app_id);
    let bytes = agent
        .get(url)
        .call()
        .ok()?
        .body_mut()
        .read_to_vec()
        .ok()
        .filter(|b| !b.is_empty())?;

    // Best-effort cache write so the next launch is offline-fast.
    let _ = std::fs::create_dir_all(cache_dir);
    let _ = std::fs::write(&cache_path, &bytes);

    Some(bytes)
}
