# Steam Roulette

A random Steam-game launcher for Windows, written in Rust with [egui](https://github.com/emilk/egui)/eframe.

Scans your Steam libraries, lets you spin a random game from your collection, and launches it through Steam.

## Features

- **Auto-scan on launch** — finds Steam installations via the Windows registry and enumerates owned apps from `appmanifest_*.acf` files in every library.
- **Roulette wheel spin** — a compact casino-style roulette wheel sits centred at the bottom of the stage, with the game's cover art, name and AppID shown at the top like a classic library display: click the wheel (or the SPIN button) to spin it for 2 seconds with a decelerating ease-out; the winning pocket lights up under the top pointer.
- **Picked history** — a left panel of recently spun games (★-tagged); games in the recent window are filtered out of the spin pool so you don't immediately re-roll the same title.
- **Launch button** — the spin never launches a game by itself: once the wheel stops, the greyed-out button at the bottom-right arms as LAUNCH; clicking it starts the selected game via `steam://run/<appid>`.
- **Selection memory** — the last game selected before closing is remembered and re-highlighted on the next launch.
- **Right-click to exclude** — right-click any game in the list to exclude/include it from spins. Exclusions are persisted to disk.
- **Live search** — a search box in the toolbar filters both the Picked and All Games lists as you type (Esc clears it).
- **Arrow-key navigation** — Up/Down move the selection in the list you last clicked (defaults to All Games); the selection scrolls into view.
- **Unresolved names highlighted** — entries whose name hasn't been resolved yet (e.g. "AppID 362890") render in red bold in both lists until the background backfill replaces them.
- **Row logos** — each list row shows a small Steam logo capsule (Steam-client style) instead of a number; logos are downloaded, downscaled and cached in SQLite by a background worker that runs at the **lowest network priority** — it yields whenever a cover/hero image is being fetched, so cover art always loads first.
- **Versioned executable** — the exe carries a Windows version resource (file version, product name, company *SakiSkai*, language English/US) stamped at build time; the window title and About window (F1) fetch the latest GitHub release version at runtime, and release artifacts are named `SteamRouletteRust_<version>.exe`.
- **Automatic name backfill** — entries whose local manifest only yielded a placeholder name (`appid_12345`) are resolved to their official Steam store names by a background worker; resolved names are cached in the database, so the list improves over time without ever blocking the UI.
- **Cover art** — cover images are fetched on a background thread (the UI never blocks) and cached in the SQLite database next to the exe.
- **Compact UI** — square-cornered windows and widgets, permanently visible scrollbars.
- **Fully portable** — nothing is written to `%APPDATA%`; one SQLite file (`SteamRouletteRust.db`) next to the `.exe` holds every image, preference and history record. Delete it to reset; copy it between PCs to carry your state.

## Build

Requires the Rust toolchain (2024 edition, rustc ≥ 1.85) and an MSVC toolchain on Windows (Visual Studio Build Tools).

```powershell
cargo build --release --locked
```

The binary lands at `target\release\SteamRouletteRust.exe`.

## Data locations

The app is completely portable: it creates and uses a single SQLite database,
`SteamRouletteRust.db`, next to the `.exe` (created on first launch if missing).
Copy the exe + db to a USB stick or another PC and your state travels with it.

| Table | Purpose |
| --- | --- |
| `hero_images(app_id, data)` | Cached centre cover art — Steam `library_hero` ultra-wide JPEG blobs |
| `picked_games(app_id)` | Spin history |
| `excluded_games(app_id)` | Right-click exclusions |
| `preferences(key, value)` | Last spun game and other settings |

## Releases

Every push to `main` triggers a GitHub Actions workflow that builds an optimized Windows binary (`opt-level="z"`, fat LTO, stripped) and publishes it as a release — no installer, just download and run. Releases are **not version-numbered**: each one is identified by its workflow run number (release tag `build-<N>`, exe Windows version resource `0.1.0.<N>`, artifact file `SteamRouletteRust_<version>.exe`), so every push gets exactly one release and version numbers can never drift or collide. The Cargo.toml package version stays at the plain base (`0.1.0`); bump the first three components by hand to start a new series.

## License

MIT — see [LICENSE](LICENSE).