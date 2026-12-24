## Goal
Replace the bottom SPIN button and the spin-confirmation modal in `C:\AI\steam-roulette-rust\src\main.rs` with a large **circular prize-wheel roulette centered in the central panel**. Clicking the wheel spins it for **2 seconds** (ease-out deceleration); the winner segment is highlighted when it stops and the game name/AppID are shown. A **greyed LAUNCH button sits at the bottom-right of the wheel**, becomes highlighted/enabled when the animation ends, and launches the selected game on click. No new dependencies; compact drawing code.

## Changes — `src/main.rs`

### New state fields (struct + constructor literal)
- `spin_start: Option<Instant>` — `Some` while the 2 s animation is running.
- `spin_final_angle: f32` — precomputed total wheel rotation so the winner segment lands under the top pointer (multiple full turns + offset for the winner's segment index).
- `spin_winner_seg: usize` — segment index (0..WHEEL_SEGS) the winner will occupy.
- Existing `confirm_pick: Option<SteamGame>` is re-purposed as "settled winner awaiting launch" (no modal reads it anymore). `WHEEL_SEGS = 16` const.

### `spin()` rewrite (called on wheel click)
- Keep re-entrancy guard (`self.busy`) and add a guard: ignore clicks while `spin_start.is_some()`.
- Keep the existing pool filtering (excluded + recent window) and the avoid-repeat-last-pick loop; empty pool → status message, no spin.
- Pick the winner game exactly as today, then choose a random segment index `w` and compute `spin_final_angle = 2π·6 + offset(w)` (6 full turns + the angle that centers segment `w` under the top pointer; offset sign verified visually).
- Set `spin_start = Some(Instant::now())`. **Do not** insert into picked / set `spin_sel_app` / set `confirm_pick` here — that happens at settle.
- Call `ctx.request_repaint()` each frame while spinning (added in `ui()`).

### Per-frame settle logic (in `ui()`, before panel layout)
- If `spin_start` is `Some` and elapsed ≥ 2.0 s: snap angle to final, insert winner into `picked`, `persist_picked()`, set `spin_sel_app` (existing list-highlight + scroll-into-view chain takes over), set `confirm_pick = Some(pick)`, status `Rolled: <name> — press LAUNCH to start.`, clear `spin_start`. `set_cover_request` still fires at spin time as today (hero cache stays warm).

### Remove
- The `egui::Panel::bottom("spin_bar")` block (lines ~1035–1050) — the wheel replaces it, freeing vertical space.
- The entire spin-confirmation `egui::Modal` block (~lines 1142–1197).

### Central panel: wheel rendering
- Allocate a square wheel area centered in the central panel, size = `min(avail.w, avail.h)` minus padding (~wheel diameter ≈ 420 pt at the fixed 1024×768 window).
- Draw with `ui.painter()` only (no transforms, no new deps):
  - **16 segments** as `Shape::convex_polygon` fans computed with `cos/sin` from the wheel angle; alternating colors: `ACCENT`-hue and a darker muted tone (existing color constants).
  - **Winner segment** re-drawn highlighted (brighter accent + 2 pt stroke) once settled.
  - Thin outline circle + a small downward **pointer triangle** at the top edge.
  - **Center hub**: filled dark circle; idle text "CLICK TO SPIN"; while spinning "…"; after settle the winner's **game name** (wrapped, small) with AppID beneath.
- Wheel response uses `Sense::click()` on the allocated rect; click → `self.spin()`. Cursor `Open` hand on hover.
- **Angle math**: `angle = spin_final_angle * ease_out_cubic(t)`, `t = elapsed/2.0`; segments drawn from `base + i·seg + angle` with `base = -π/2 - seg/2` so segment 0 is top-centered at rest.

### LAUNCH button (bottom-right of wheel)
- After the wheel area, a right-aligned row (or absolute placement at the wheel rect's bottom-right corner) holds `egui::Button::new(RichText::new("LAUNCH").strong())`.
- **Disabled/greyed** (`ui.add_enabled(false, …)`) while idle or spinning; once settled it renders with accent-colored strong text (matching the old SPIN styling).
- Click → `self.confirm_spin()` (unchanged: recent-window push, picked persist, panel-state save, `engine::launch_game`, status update).
- The old central cover-art display + "No cover yet — SPIN to fetch one." text is removed (cover fetching/caching stays; hero images remain in the DB for row logos/priority work).

## Changes — `README.md`
- Update the spin-UX feature bullet: describe the circular roulette wheel (click to spin, 2 s deceleration, winner segment highlight, LAUNCH button bottom-right) replacing the SPIN button/confirm dialog.

## Validation
1. `cargo check` then `Stop-Process -Name SteamRouletteRust -Force; cargo build --release` — exit 0.
2. Launch the app and verify: wheel renders square/centered with no rounded-corner UI regressions; clicking spins exactly ~2 s with deceleration; winner segment lands under the top pointer and is highlighted; list highlight + scroll-into-view still work; LAUNCH is greyed during idle/spin, highlights after settle, and launches the game; re-clicking the wheel after settle starts a fresh spin; empty-pool status path unaffected; last-selected-game persistence unaffected.
3. On success: commit + push (CI publishes `build-26` with `SteamRouletteRust_0.1.0.26.exe`), then verify the release asset via `gh release view build-26`.

## Out of scope
- No new crates, no schema changes, no changes to lists/exclusions/search/nav, no version-tag reintroduction.