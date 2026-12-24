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

/// Fetches the square "clienticon" — the small hash-asset icon the Steam
/// client shows next to each game. Resolves the per-app hash from the
/// community hub page, then downloads the image. Falls back to a centered
/// square crop of the store banner for apps without one. Returns
/// (jpeg bytes for the DB cache, RGBA pixels, width, height). Best-effort.
pub fn fetch_icon_bytes(app_id: i64) -> Option<(Vec<u8>, Vec<u8>, u32, u32)> {
    fetch_client_icon(app_id).or_else(|| fetch_square_banner(app_id))
}

/// The square community/clienticon hash asset, e.g.
/// `steamcommunity/public/images/apps/{appid}/{hash}.jpg` (typically 32x32).
fn fetch_client_icon(app_id: i64) -> Option<(Vec<u8>, Vec<u8>, u32, u32)> {
    let url = format!("https://steamcommunity.com/app/{app_id}");
    let html = agent()
        .get(&url)
        .call()
        .ok()?
        .body_mut()
        .read_to_string()
        .ok()?;
    let needle = format!("images/apps/{app_id}/");
    let start = html.find(&needle)? + needle.len();
    let len = html[start..]
        .find(|c: char| !c.is_ascii_hexdigit())
        .unwrap_or(0);
    if len == 0 {
        return None;
    }
    let hash = &html[start..start + len];
    let icon_url = format!(
        "https://cdn.cloudflare.steamstatic.com/steamcommunity/public/images/apps/{app_id}/{hash}.jpg"
    );
    let jpeg = agent()
        .get(&icon_url)
        .call()
        .ok()?
        .body_mut()
        .read_to_vec()
        .ok()
        .filter(|b| !b.is_empty())?;
    let rgba = image::load_from_memory(&jpeg).ok()?.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    Some((jpeg, rgba.into_raw(), w, h))
}

/// Fallback: the store banner center-cropped to a small square thumbnail.
fn fetch_square_banner(app_id: i64) -> Option<(Vec<u8>, Vec<u8>, u32, u32)> {
    const S: u32 = 32;
    let raw = fetch_cover_bytes(app_id)?;
    let img = image::load_from_memory(&raw).ok()?;
    let side = img.width().min(img.height()).max(1);
    let x = (img.width() - side) / 2;
    let y = (img.height() - side) / 2;
    let sq =
        img.crop_imm(x, y, side, side)
            .resize_exact(S, S, image::imageops::FilterType::Triangle);
    let mut buf = Vec::new();
    sq.write_to(
        &mut std::io::Cursor::new(&mut buf),
        image::ImageFormat::Jpeg,
    )
    .ok()?;
    if buf.is_empty() {
        return None;
    }
    let rgba = sq.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    Some((buf, rgba.into_raw(), w, h))
}

/// Fetches the ultra-wide "library background" for an app
/// (`library_hero.jpg`, typically 3840×1250 — the centre-stage art of the
/// 4:3 redesign). Best-effort: `None` means "show no cover".
pub fn fetch_hero_bytes(app_id: i64) -> Option<Vec<u8>> {
    let url =
        format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{app_id}/library_hero.jpg");
    let bytes = agent()
        .get(&url)
        .call()
        .ok()?
        .body_mut()
        .read_to_vec()
        .ok()
        .filter(|b| !b.is_empty())?;
    Some(bytes)
}

/// Fetches the current version from GitHub: the tag of the newest release.
/// Release tags are `vMAJOR.MINOR.PATCH` (managed by release-please from
/// Conventional Commits); the leading `v` is stripped for display.
/// Best-effort: `None` means "keep the compile-time version".
pub fn fetch_latest_version() -> Option<String> {
    let bytes = agent()
        .get("https://api.github.com/repos/SakiSkai/steam-roulette-rust/releases/latest")
        .call()
        .ok()?
        .body_mut()
        .read_to_vec()
        .ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let tag = value.get("tag_name")?.as_str()?;
    Some(display_version(tag))
}

/// Maps a release tag to the version string shown in the UI:
/// `v0.1.0` -> `0.1.0`. Legacy `build-<N>` tags map to `0.1.0.<N>`.
fn display_version(tag: &str) -> String {
    let t = tag.trim_start_matches('v');
    match t.strip_prefix("build-") {
        Some(n) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => {
            format!("0.1.0.{n}")
        }
        _ => t.to_string(),
    }
}
