# Steam Roulette

A random Steam-game launcher for Windows, written in Rust with [egui](https://github.com/emilk/egui)/eframe.

Scans your Steam libraries, lets you spin a random game from your collection, and launches it through Steam.

## Features

- **Auto-scan on launch** — finds Steam installations via the Windows registry and enumerates owned apps from `appmanifest_*.acf` files in every library.
- **Spin** — pick a random game from your library and launch it with `steam://run/<appid>`.
- **Picked history** — a left panel of recently spun games (★-tagged); games in the recent window are filtered out of the spin pool so you don't immediately re-roll the same title.
- **Spin confirmation** — spinning never launches a game immediately; a confirmation dialog shows the game name, App ID and cover art, and the game only starts when you confirm (Esc or closing it cancels).
- **Selection-driven cover preview** — selecting a game in either list (Picked or All Games) updates the central cover area.
- **Right-click to exclude** — right-click any game in the list to exclude/include it from spins. Exclusions are persisted to disk.
- **Live search** — a search box in the toolbar filters both the Picked and All Games lists as you type (Esc clears it).
- **Arrow-key navigation** — Up/Down move the selection in the list you last clicked (defaults to All Games); the selection scrolls into view and updates the cover area.
- **Unresolved names highlighted** — entries whose name hasn't been resolved yet (e.g. "AppID 362890") render in red bold in both lists until the background backfill replaces them.
- **Row logos** — each list row shows a small Steam logo capsule (Steam-client style) instead of a number; logos are downloaded, downscaled and cached in SQLite by a background worker, building up gradually without ever blocking the UI.
- **Versioned executable** — the exe carries a Windows version resource (file version, product name, company *SakiSkai*, language English/US) stamped at build time; the About window (F1) shows the release version.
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

Every push to `main` triggers a GitHub Actions workflow that builds an optimized Windows binary (`opt-level="z"`, fat LTO, stripped) and publishes a new release (`v0.1.0.N`) with a plain `SteamRouletteRust.exe` attached — no installer, just download and run.

## Versioning

Versions are four components (`0.1.0.N`) and are computed dynamically by CI on every push to `main`: the workflow finds the highest existing `v0.1.0.N` git tag, increments it, stamps that version into the exe's Windows version resource, publishes the release, and then writes the resolved version back into `Cargo.toml`/`Cargo.lock` as semver build metadata (`0.1.0+N`, since Cargo rejects four-part versions) via a `chore(release): … [skip ci]` commit. The git tag history is therefore the single source of truth — version numbers can never drift or be forgotten across pushes.

Local builds read the same value from `Cargo.toml`, so run `git pull` after a release to keep your local exe version in sync. To start a new version series (e.g. `0.2.0`), bump the first three components in `Cargo.toml` by hand; CI picks up the new base automatically.

## License

MIT — see [LICENSE](LICENSE).