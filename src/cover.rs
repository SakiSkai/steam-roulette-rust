// Cover-art fetching: returns the raw JPEG bytes for a Steam app's header
// image (network only — the caller treats the SQLite store as the cache).
//
// Audit fixes baked in vs. the C# original:
//  - Bytes are decoded fully into memory; no Image.FromFile-style file locks.
//  - Nothing is written to %APPDATA%; the portable SteamRouletteRust.db next to the
//    exe is the only cache.
//  - One shared ureq agent per process (TLS/connection reuse), built lazily.

use std::{sync::OnceLock, time::Duration};

use crate::engine::cover_image_url;

const HTTP_TIMEOUT: Duration = Duration::from_secs(15);

/// Shared agent: built once, reused across every fetch.
fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(HTTP_TIMEOUT))
            .build()
            .new_agent()
    })
}

/// Returns the raw image bytes for an app's header image.
/// Best-effort: `None` means "show no cover".
pub fn fetch_cover_bytes(app_id: i64) -> Option<Vec<u8>> {
    let url = cover_image_url(app_id);
    let bytes = agent()
        .get(url)
        .call()
        .ok()?
        .body_mut()
        .read_to_vec()
        .ok()
        .filter(|b| !b.is_empty())?;

    Some(bytes)
}

/// Fetches the official game name for an app id from the Steam store API.
/// Best-effort: `None` means "keep the local/placeholder name".
pub fn fetch_app_name(app_id: i64) -> Option<String> {
    let url = format!("https://store.steampowered.com/api/appdetails?appids={app_id}&l=english");
    let bytes = agent()
        .get(&url)
        .call()
        .ok()?
        .body_mut()
        .read_to_vec()
        .ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let entry = value.get(app_id.to_string())?;
    let success = entry.get("success")?.as_bool().unwrap_or(false);
    if !success {
        return None;
    }
    entry.get("data")?.get("name")?.as_str().map(str::to_owned)
}

/// Fetches a compact row logo for an app: the store header downscaled to
/// ICON_H pixels tall. Returns (jpeg bytes for the DB cache, RGBA pixels,
/// width, height). Best-effort.
pub fn fetch_icon_bytes(app_id: i64) -> Option<(Vec<u8>, Vec<u8>, u32, u32)> {
    const ICON_H: u32 = 48;
    let raw = fetch_cover_bytes(app_id)?;
    let img = image::load_from_memory(&raw).ok()?;
    let h = img.height().max(1);
    let w = ((img.width() as f64) * (ICON_H as f64) / (h as f64)).round().max(1.0) as u32;
    let thumb = img.resize_exact(w, ICON_H, image::imageops::FilterType::Triangle);
    let mut buf = Vec::new();
    thumb
        .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Jpeg)
        .ok()?;
    if buf.is_empty() {
        return None;
    }
    let rgba = thumb.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    Some((buf, rgba.into_raw(), w, h))
}
