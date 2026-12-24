# Steam Roulette

A random Steam-game launcher for Windows, written in Rust with [egui](https://github.com/emilk/egui)/eframe.

Scans your Steam libraries, lets you spin a random game from your collection, and launches it through Steam. This is a Rust port of the original C# WinForms version, with all known bugs fixed.

## Features

- **Auto-scan on launch** — finds Steam installations via the Windows registry and enumerates owned apps from `appmanifest_*.acf` files in every library.
- **Spin** — pick a random game from your library and launch it with `steam://run/<appid>`.
- **Picked history** — a left panel of recently spun games (★-tagged); games in the recent window are filtered out of the spin pool so you don't immediately re-roll the same title.
- **Spin confirmation** — spinning never launches a game immediately; a confirmation dialog shows the game name, App ID and cover art, and the game only starts when you confirm.
- **Right-click to exclude** — right-click any game in the list to exclude/include it from spins. Exclusions are persisted to disk.
- **Cover art** — cover images are cached in the SQLite database next to the exe.
- **Fully portable** — nothing is written to `%APPDATA%`; one SQLite file (`rsg_exec.db`) next to the `.exe` holds every image, preference and history record. Delete it to reset; copy it between PCs to carry your state.

## Build

Requires the Rust toolchain (2024 edition, rustc ≥ 1.85) and an MSVC toolchain on Windows (Visual Studio Build Tools).

```powershell
cargo build --release
```

The binary lands at `target\release\rsg_exec.exe`.

## Data locations

The app is completely portable: it creates and uses a single SQLite database,
`rsg_exec.db`, next to the `.exe` (created on first launch if missing).
Copy the exe + db to a USB stick or another PC and your state travels with it.

| Table | Purpose |
| --- | --- |
| `images(app_id, data)` | Cached cover art (JPEG blobs) |
| `picked_games(app_id)` | Spin history |
| `excluded_games(app_id)` | Right-click exclusions |
| `preferences(key, value)` | Last spun game and other settings |

## Bug fixes vs. the original C# version

1. Right-click exclude maps lines correctly even when entries wrap.
2. Double-clicking SPIN can no longer launch two games at once.
3. Game launching resolves Steam's install path from the registry instead of hardcoded drive letters, and no longer freezes the UI.
4. Exclusions are persisted to disk.
5. `appmanifest_*.acf` files are enumerated once, not twice.
6. No duplicate load/restore of panel state.
7. State round-trips through typed structures, not label text.
8. The app is fully portable: one SQLite database (`rsg_exec.db`) next to the exe holds all state instead of `%APPDATA%`; file locks are avoided.
9. Launch processes don't inherit console windows; scanning is cancellable.

## License

MIT — see [LICENSE](LICENSE).