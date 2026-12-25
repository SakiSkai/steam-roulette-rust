# Steam Roulette

A random Steam-game launcher for Windows, written in Rust with [egui](https://github.com/emilk/egui)/eframe.

Scans your Steam libraries, lets you spin a random game from your collection, and launches it through Steam.

![Steam Roulette](docs/screenshot.png)

## Features

- **Auto-scan on launch** — finds Steam installations via the Windows registry and enumerates owned apps from `appmanifest_*.acf` files in every library.
- **Roulette wheel spin** — a compact casino-style roulette wheel sits centred at the bottom of the stage, with the game's cover art, name and AppID shown at the top like a classic library display: click the wheel (or the SPIN button) to spin it for 2 seconds with a decelerating ease-out; the winning pocket lights up under the top pointer.
- **Picked history** — a left panel of recently spun games (★-tagged); games in the recent window are filtered out of the spin pool so you don't immediately re-roll the same title.
- **Launch button** — the spin never launches a game by itself: once the wheel stops, the button at the bottom-right arms as LAUNCH; clicking it starts the selected game via `steam://run/<appid>`. It also acts on any game selected in the lists: picking another game while idle re-parks the wheel on that game's pocket, and LAUNCH then starts that game directly.
- **Double-click to launch** — double-click any row in the Picked or All Games list to launch that game immediately.
- **Hero background** — the selected game's Steam `library_hero` art renders behind the central stage, fitted to the window at its original aspect ratio with the name and AppID below it.
- **Fetch Images toggle** — a menu-bar switch (default on) that stops *all* image downloads the moment it is flipped off — in-flight backfill workers halt on their next request — and resumes them when flipped back on. Name lookups are unaffected.
- **Single-instance guard** — launching a second copy pops a native Windows prompt instead of running twice and corrupting the SQLite cache; the first instance keeps working.
- **Delete Database** — Library menu → *Delete Database* wipes every table in place (with a confirmation dialog) without touching the executable.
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
| `app_icons(app_id, data)` | Cached row-logo JPEGs |
| `game_names(app_id, name)` | Official Steam names resolved by the backfill worker |

## Releases

Versioning is real semantic versioning, and `Cargo.toml` is the **single source of truth**:

- `release-please` reads the Conventional Commits on `main`, keeps a release PR up to date, and when that PR is merged it bumps `Cargo.toml` + `Cargo.lock`, writes `CHANGELOG.md`, updates `.release-please-manifest.json` and cuts a `vMAJOR.MINOR.PATCH` tag.
- The same workflow run builds the Windows executable **from that tag**, stamps the exe version resource from `CARGO_PKG_VERSION`, publishes `SteamRouletteRust_<version>.exe` plus a `.sha256` checksum file, and attaches a build-provenance attestation.
- Every push to `main` also runs the [CI](.github/workflows/ci.yml) channel: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, and an optimized dev artifact (`SteamRouletteRust_<version>-dev-<sha7>.exe`) kept for 14 days. Dev builds are never published as releases.

The workflows fail the build if the git tag, the `Cargo.toml` version and the exe's Windows `FileVersion` ever disagree, so a mismatched release cannot be published. See [RELEASING.md](RELEASING.md) for the full pipeline.

## Download and verify

Grab `SteamRouletteRust_<version>.exe` from the [latest release](https://github.com/SakiSkai/steam-roulette-rust/releases/latest) — no installer, no runtime, no DLLs to place next to it.

Verify a download matches the published checksum:

```powershell
# PowerShell 7+ — replace $v with the release version, e.g. "0.1.0"
$v = '0.1.0'
$name = "SteamRouletteRust_$v.exe"
$base = "https://github.com/SakiSkai/steam-roulette-rust/releases/download/v$v"
Invoke-RestMethod "$base/$name.sha256" -OutFile "$name.sha256"
$expected = (Get-Content "$name.sha256" -Raw).Trim().Split(' ')[0]
$actual   = (Get-FileHash ".\$name" -Algorithm SHA256).Hash.ToLower()
if ($actual -eq $expected) { "OK  $actual" } else { throw "MISMATCH: got $actual, expected $expected" }
```

Verify the build provenance attestation (requires the GitHub CLI):

```powershell
# Releases cut by release-please are built by release-please.yml; tags pushed by a
# human are built by release.yml. Check whichever one produced your artifact.
gh attestation verify ".\SteamRouletteRust_$v.exe" -R SakiSkai/steam-roulette-rust --signer-workflow SakiSkai/steam-roulette-rust/.github/workflows/release-please.yml
```

## Contributing

1. Fork, branch, and keep commits Conventional (`feat:`, `fix:`, `perf:`, `refactor:`, `docs:`, `chore:`, `ci:`). `feat`/`fix`/`perf` commits are what drive the version bump — `feat:` → minor, `fix:`/`perf:` → patch, `feat!:`/`BREAKING CHANGE:` → major.
2. Before opening a PR: `cargo fmt --all`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`.
3. CI must be green. The dev artifact from your run is attached to the workflow run for 14 days if you want to test it.

## License

MIT — see [LICENSE](LICENSE).