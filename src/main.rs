// Steam Roulette (Rust) — random Steam game launcher ("Steam Roulette").
//
// Behaviour mirrors the C# original (auto-scan on launch, picked-games history,
// recent-apps filter, cover art, exclusions), with the audit bugs fixed:
//   * SPIN re-entrancy guard (double-click can no longer launch two games)
//   * launch uses registry-discovered Steam root + sleep on a background thread
//   * exclusions persist across runs (C# kept them in memory only)
//   * fully portable: one SQLite database (SteamRouletteRust.db) next to the exe holds
//     everything — images, spin history, exclusions, last winner
//   * right-click exclusion carries the app id directly (no wrapped-line mapping bugs)

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cover;
mod engine;
mod store;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use eframe::egui;
use engine::SteamGame;
use store::{PanelState, Store};

// ---- palette (drafts/draft2-card-modern.html) ----
const BG: egui::Color32 = egui::Color32::from_rgb(0x0b, 0x0c, 0x10);
const CARD: egui::Color32 = egui::Color32::from_rgb(0x13, 0x15, 0x1a);
const CARD_HOVER: egui::Color32 = egui::Color32::from_rgb(0x1a, 0x1d, 0x26);
const ACCENT: egui::Color32 = egui::Color32::from_rgb(0x00, 0xd2, 0xff);
const ACCENT_DIM: egui::Color32 = egui::Color32::from_rgb(0x00, 0x8b, 0xb3);
const TEXT: egui::Color32 = egui::Color32::from_rgb(0xe8, 0xee, 0xf5);
const MUTED: egui::Color32 = egui::Color32::from_rgb(0x7f, 0x8c, 0x9d);
const PICKED_ORANGE: egui::Color32 = egui::Color32::from_rgb(220, 140, 40);
/// Effective release version. CI stamps `SGT_VERSION` with the computed
/// release tag (e.g. 0.1.0.9); local builds fall back to the newest git
/// tag. Shown in the About window and embedded in the PE version
/// resource by build.rs.
const VERSION: &str = env!("SGT_VERSION");
const PLACEHOLDER_RED: egui::Color32 = egui::Color32::from_rgb(0xff, 0x4d, 0x4d);
/// Casino-wheel palette: brass rim, roulette red/black pockets, gold trim.
const GOLD: egui::Color32 = egui::Color32::from_rgb(0xd4, 0xaf, 0x37);
const GOLD_DIM: egui::Color32 = egui::Color32::from_rgb(0x6e, 0x5c, 0x1e);
const BRASS: egui::Color32 = egui::Color32::from_rgb(0x2a, 0x22, 0x0c);
const WHEEL_RED: egui::Color32 = egui::Color32::from_rgb(0xa8, 0x1c, 0x28);
const WHEEL_RED_HI: egui::Color32 = egui::Color32::from_rgb(0xe8, 0x3a, 0x46);
const WHEEL_BLACK: egui::Color32 = egui::Color32::from_rgb(0x14, 0x14, 0x19);

/// Message from an icon worker: app id, optional JPEG bytes (DB cache),
/// RGBA pixels, width, height.
type IconMsg = (i64, Option<Vec<u8>>, Vec<u8>, u32, u32);

/// Embedded placeholder row logo (48x48 JPEG, ~1.4 KB) shown for games
/// whose icon could not be fetched.
const PLACEHOLDER_ICON: &[u8] = include_bytes!("../assets/placeholder_icon.jpg");

/// Height of a dense game-list row (Steam-client style: logo + name).
const ROW_H: f32 = 22.0;

/// Mirrors the C# RECENT_WINDOW constant.
const RECENT_WINDOW: usize = 5;

/// Number of coloured segments on the prize-wheel roulette.
const WHEEL_SEGS: usize = 16;

fn dark_visuals(mut visuals: egui::Visuals) -> egui::Visuals {
    visuals.panel_fill = BG;
    visuals.window_fill = BG;
    visuals.faint_bg_color = CARD;
    visuals.extreme_bg_color = CARD;
    visuals.selection.bg_fill = ACCENT_DIM;
    visuals.selection.stroke.color = ACCENT;
    visuals.widgets.noninteractive.bg_fill = CARD;
    visuals.widgets.noninteractive.weak_bg_fill = CARD;
    visuals.widgets.noninteractive.fg_stroke.color = TEXT;
    visuals.widgets.inactive.bg_fill = CARD;
    visuals.widgets.inactive.bg_stroke.color = egui::Color32::from_gray(0x2a);
    visuals.widgets.inactive.weak_bg_fill = CARD;
    visuals.widgets.inactive.fg_stroke.color = TEXT;
    visuals.widgets.hovered.bg_fill = CARD_HOVER;
    visuals.widgets.hovered.bg_stroke.color = ACCENT_DIM;
    visuals.widgets.hovered.weak_bg_fill = CARD_HOVER;
    visuals.widgets.hovered.fg_stroke.color = egui::Color32::WHITE;
    visuals.widgets.active.bg_fill = ACCENT_DIM;
    visuals.widgets.active.bg_stroke.color = ACCENT;
    visuals.widgets.active.fg_stroke.color = egui::Color32::WHITE;
    visuals.widgets.open.bg_fill = CARD_HOVER;
    visuals.hyperlink_color = ACCENT;
    // Hard-edged UI: square corners on every widget, window, menu and
    // scrollbar (scrollbars take their rounding from the widget visuals).
    visuals.window_corner_radius = egui::CornerRadius::ZERO;
    visuals.menu_corner_radius = egui::CornerRadius::ZERO;
    for w in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        w.corner_radius = egui::CornerRadius::ZERO;
    }
    visuals
}

/// One row in a game list panel: display text + the app id it refers to.
struct GameRow {
    display: String,
    app_id: i64,
}

struct RsgApp {
    store: Store,
    games: Vec<SteamGame>,
    /// Persisted right-click exclusions (audit fix: C# kept these in memory only).
    excluded: HashSet<i64>,
    /// Persisted spin history; file-compatible with the C# app.
    picked: HashSet<i64>,
    /// In-memory stack of the last RECENT_WINDOW picks (C# `_recentApps`).
    recent: VecDeque<i64>,
    library_paths: Vec<String>,
    picked_sel: Option<usize>,
    all_sel: Option<usize>,
    /// App id of the last selection from a previous run; consumed once the
    /// lists load so its highlight can be restored on startup.
    pending_sel_app: Option<i64>,
    /// Which list the arrow keys navigate (true = Picked); retargeted on row click.
    nav_picked: bool,
    /// App id of the latest spin/confirm; synced into the list selection
    /// (highlight + scroll + arrow-key target) on the next frame.
    spin_sel_app: Option<i64>,
    /// Live version shown in the window title and About form; starts at the
    /// compile-time `VERSION` and is replaced by the latest GitHub release.
    live_version: String,
    /// Receiver for the detached latest-release version worker; None when idle.
    version_rx: Option<mpsc::Receiver<String>>,
    status: String,
    busy: bool,
    need_autoscan: bool,
    show_paths_window: bool,
    show_about: bool,
    /// True while the "Clear Picked?" confirmation dialog is open.
    confirm_clear_picked: bool,
    /// Current pick, shown as the big game-name / AppID labels (C# panelGameArea).
    cur_name: String,
    cur_app_id: i64,
    cover_app_id: Option<i64>,
    cover_ready: Arc<AtomicBool>,
    /// True while a cover/hero fetch is in flight; the icon backfill worker
    /// yields the network until it clears (cover images load first).
    hero_busy: Arc<AtomicBool>,
    cover_tex: Option<egui::TextureHandle>,
    /// Source aspect ratio (width / height) of the current cover art —
    /// used to size the image widget exactly, so nothing is stretched.
    cover_aspect: f32,
    /// Spin awaiting user confirmation (confirm modal); None when idle.
    confirm_pick: Option<SteamGame>,
    /// Some while the 2-second wheel spin animation is running.
    spin_start: Option<std::time::Instant>,
    /// Total wheel rotation (radians) at which the winner's segment lands
    /// under the top pointer; held at rest after the spin settles.
    spin_final_angle: f32,
    /// Segment index (0..WHEEL_SEGS) the winner lands on.
    spin_winner_seg: usize,
    token_active: bool,
    /// Cached official names fetched from Steam (app_id -> name), overrides placeholders.
    name_cache: HashMap<i64, String>,
    /// Receiver for the detached name-backfill worker; None when idle.
    names_backfill: Option<mpsc::Receiver<(i64, String)>>,
    /// Official names resolved by the backfill worker this run.
    names_resolved: usize,
    /// Decoded row-logo textures (app_id -> GPU texture), filled as the
    /// async icon workers deliver them.
    row_textures: HashMap<i64, egui::TextureHandle>,
    /// Fallback logo for rows whose icon is missing / failed to fetch.
    placeholder_icon: egui::TextureHandle,
    /// Receiver for the detached icon-backfill worker; None when idle.
    icons_backfill: Option<mpsc::Receiver<IconMsg>>,
    /// Receiver for the detached cached-icon decode worker; None when idle.
    icons_decode: Option<mpsc::Receiver<IconMsg>>,
    /// Receiver for the detached hero-backfill worker; None when idle.
    hero_backfill: Option<mpsc::Receiver<()>>,
    /// Row logos resolved by the icon backfill worker this run.
    icons_resolved: usize,
    /// Live search query filtering both lists (empty = no filtering).
    search: String,
    /// Previous trimmed/lowercased query; changing it drops stale selections.
    search_last: String,
    /// True while the search box holds keyboard focus (gates global shortcuts).
    search_focused: bool,
    /// Throttle gate for draining background workers into the UI.
    last_drain: std::time::Instant,
}

impl RsgApp {
    fn new(cc: &eframe::CreationContext<'_>, scale: f32) -> Self {
        cc.egui_ctx.set_visuals(dark_visuals(egui::Visuals::dark()));
        // Fit-to-screen scaling: the window is created scale× larger in
        // physical pixels, so the logical layout always sees exactly
        // 1024×768 points (static 4:3) on any monitor resolution.
        cc.egui_ctx.set_pixels_per_point(scale);
        // Text labels must not swallow clicks: egui's default style makes
        // Labels selectable, so a click on a game's name was consumed by the
        // label instead of reaching the row's Sense::click() underneath.
        cc.egui_ctx
            .all_styles_mut(|style| style.interaction.selectable_labels = false);
        install_cjk_fallback_fonts(&cc.egui_ctx);
        let mut app = Self {
            store: Store::open(),
            games: Vec::new(),
            excluded: HashSet::new(),
            picked: HashSet::new(),
            recent: VecDeque::new(),
            library_paths: Vec::new(),
            picked_sel: None,
            all_sel: None,
            pending_sel_app: None,
            nav_picked: false,
            spin_sel_app: None,
            live_version: VERSION.to_string(),
            version_rx: None,
            status: "Scanning for Steam libraries...".into(),
            busy: false,
            need_autoscan: true,
            show_paths_window: false,
            show_about: false,
            confirm_clear_picked: false,
            cur_name: String::new(),
            cur_app_id: 0,
            cover_app_id: None,
            cover_ready: Arc::new(AtomicBool::new(false)),
            hero_busy: Arc::new(AtomicBool::new(false)),
            cover_tex: None,
            cover_aspect: 3840.0 / 1250.0, // library_hero.jpg default (~3.07:1)
            confirm_pick: None,
            spin_start: None,
            spin_final_angle: 0.0,
            spin_winner_seg: 0,
            token_active: false,
            name_cache: HashMap::new(),
            names_backfill: None,
            names_resolved: 0,
            row_textures: HashMap::new(),
            placeholder_icon: make_placeholder_texture(&cc.egui_ctx),
            icons_backfill: None,
            hero_backfill: None,
            icons_decode: None,
            icons_resolved: 0,
            search: String::new(),
            search_last: String::new(),
            search_focused: false,
            last_drain: std::time::Instant::now(),
        };
        app.excluded = app.store.load_excluded();
        app.picked = app.store.load_picked();
        app.name_cache = app.store.load_names();
        app.restore_last_spin();
        // Remember the last selected game across restarts (highlight restore).
        app.pending_sel_app = app.store.load_last_selected();
        app.spawn_icon_decode(app.store.load_icons());
        app.spawn_version_fetch();
        app
    }

    fn persist_exclusions(&mut self) {
        self.store.save_excluded(&self.excluded);
    }

    fn persist_picked(&mut self) {
        self.store.save_picked(&self.picked);
    }

    /// Wipes the picked list (persisted to SQLite) and drops any stale
    /// list-selection state that pointed into it.
    fn clear_picked(&mut self) {
        let n = self.picked.len();
        self.picked.clear();
        self.persist_picked();
        self.picked_sel = None;
        self.all_sel = None;
        self.spin_sel_app = None;
        self.confirm_clear_picked = false;
        self.status = format!("Cleared {} picked games.", n);
    }

    fn restore_last_spin(&mut self) {
        if let Some(state) = self.store.load_panel_state()
            && state.app_id > 0
            && !state.game_name.trim().is_empty()
        {
            self.cur_name = state.game_name.clone();
            self.cur_app_id = state.app_id;
            self.set_cover_request(state.app_id);
            self.status = format!("Last spin: {} (app {})", state.game_name, state.app_id);
        }
    }

    /// Shows a game's name + cover in the central area (list selection).
    fn show_app(&mut self, app_id: i64) {
        if self.cur_app_id == app_id {
            return;
        }
        if let Some(g) = self.games.iter().find(|g| g.app_id == app_id) {
            self.cur_name = g.name.clone();
            self.cur_app_id = g.app_id;
            self.set_cover_request(g.app_id);
        }
    }

    fn set_cover_request(&mut self, app_id: i64) {
        self.cover_ready.store(false, Ordering::Relaxed);
        self.cover_app_id = Some(app_id);
        self.cover_tex = None; // avoid showing the previous game's cover while fetching
        self.token_active = true;
        // Cache hit in the SQLite db: nothing to fetch.
        if self.store.load_hero(app_id).is_some() {
            self.cover_ready.store(true, Ordering::Relaxed);
            return;
        }
        let ready = self.cover_ready.clone();
        let hero_busy = self.hero_busy.clone();
        // Detached worker: never blocks the UI thread (the old join() could
        // freeze it for up to the HTTP timeout). Superseded workers are
        // harmless: their DB write is an idempotent cache update, and
        // take_cover_texture re-reads by the current app id.
        self.hero_busy.store(true, Ordering::Relaxed);
        std::thread::Builder::new()
            .name("cover-fetch".into())
            .spawn(move || {
                if let Some(bytes) = cover::fetch_hero_bytes(app_id) {
                    store::Store::open().save_hero(app_id, &bytes);
                }
                hero_busy.store(false, Ordering::Relaxed);
                ready.store(true, Ordering::Relaxed);
            })
            .expect("spawn cover thread");
    }

    /// Loads the cover texture for the current request, if the fetch finished.
    fn take_cover_texture(&mut self, ctx: &egui::Context) {
        if !self.token_active || !self.cover_ready.load(Ordering::Relaxed) {
            return;
        }
        let Some(app_id) = self.cover_app_id else {
            return;
        };
        let Some(bytes) = self.store.load_hero(app_id) else {
            return;
        };
        let Ok(img) = image::load_from_memory(&bytes) else {
            return;
        };
        let rgba = img.to_rgba8();
        let col = egui::ColorImage::from_rgba_unmultiplied(
            [rgba.width() as usize, rgba.height() as usize],
            rgba.as_raw(),
        );
        self.cover_aspect = (rgba.width() as f32 / rgba.height().max(1) as f32).max(0.01);
        self.cover_tex = Some(ctx.load_texture("cover", col, egui::TextureOptions::LINEAR));
        self.token_active = false;
    }

    /// Keeps the game list alphabetical (case-insensitive), matching the C#
    /// OrdinalIgnoreCase sort. Called after any bulk name change so entries
    /// never sit at a stale placeholder position.
    fn sort_games(&mut self) {
        self.games.sort_by_key(|a| a.name.to_lowercase());
    }

    fn rescan(&mut self) {
        self.busy = true;
        self.status = "Scanning for Steam libraries...".into();
        let result = engine::scan_libraries();
        match result.status {
            engine::EngineStatus::Error => {
                self.status = format!("Error: {}", result.error_message);
            }
            engine::EngineStatus::Ready => {
                self.library_paths = result.library_paths;
                self.games = result.games;
                // Startup name override: prefer stored official names where the
                // manifest produced a placeholder.
                for g in &mut self.games {
                    if is_placeholder_name(&g.name)
                        && let Some(n) = self.name_cache.get(&g.app_id)
                    {
                        g.name = n.clone();
                    }
                }
                // Name overrides may have changed alphabetical positions; sort
                // AFTER them so the list is truly alphabetical (this was the
                // "Black Mesa missing from the list" bug).
                self.sort_games();
                self.spawn_name_backfill();
                self.spawn_icon_backfill();
                self.spawn_hero_backfill();
                self.picked_sel = None;
                self.all_sel = None;
                self.status = format!(
                    "Found {} sources - {} games ready to spin.",
                    self.library_paths.len(),
                    self.games.len()
                );
                // C# ScanAsync restores the last-winner panel state after a scan
                // when no game is shown yet.
                if self.cur_app_id == 0 {
                    self.restore_last_spin();
                }
            }
        }
        self.busy = false;
    }

    /// Spawns ONE detached worker that resolves the current version from
    /// GitHub (the latest release tag) so the window title and About form
    /// track the published build instead of the compile-time constant.
    fn spawn_version_fetch(&mut self) {
        let (tx, rx) = mpsc::channel::<String>();
        let spawned = std::thread::Builder::new()
            .name("version-fetch".into())
            .spawn(move || {
                if let Some(v) = cover::fetch_latest_version() {
                    let _ = tx.send(v);
                }
            })
            .is_ok();
        if spawned {
            self.version_rx = Some(rx);
        }
    }

    /// Drains the fetched GitHub version into the live version string,
    /// pushing the new title to the window. Returns true when it changed.
    fn drain_version(&mut self, ctx: &egui::Context) -> bool {
        let Some(rx) = &self.version_rx else {
            return false;
        };
        let mut changed = false;
        let mut finished = false;
        loop {
            match rx.try_recv() {
                Ok(v) => {
                    if v != self.live_version {
                        self.live_version = v.clone();
                        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
                            "Steam Roulette {v}"
                        )));
                        changed = true;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    finished = true;
                    break;
                }
            }
        }
        if finished {
            self.version_rx = None;
        }
        changed
    }

    /// Spawns ONE detached worker that fetches official names for games whose
    /// names look like placeholders (~750ms between requests). Guard: never
    /// respawns while a worker is still running (receiver is Some).
    fn spawn_name_backfill(&mut self) {
        if self.names_backfill.is_some() {
            return;
        }
        let ids: Vec<i64> = self
            .games
            .iter()
            .filter(|g| is_placeholder_name(&g.name))
            .map(|g| g.app_id)
            .collect();
        if ids.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel::<(i64, String)>();
        let spawned = std::thread::Builder::new()
            .name("name-backfill".into())
            .spawn(move || {
                for id in ids {
                    std::thread::sleep(Duration::from_millis(750));
                    if let Some(name) = cover::fetch_app_name(id)
                        && tx.send((id, name)).is_err()
                    {
                        break; // UI gone
                    }
                }
            })
            .is_ok();
        if spawned {
            self.names_backfill = Some(rx);
        }
    }

    /// Drains backfill results into the in-memory game list, the current-pick
    /// display and the SQLite names cache. Returns true when anything arrived.
    fn drain_names(&mut self) -> bool {
        let Some(rx) = &self.names_backfill else {
            return false;
        };
        let mut pending: Vec<(i64, String)> = Vec::new();
        let mut finished = false;
        loop {
            match rx.try_recv() {
                Ok(pair) => pending.push(pair),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    finished = true;
                    break;
                }
            }
        }
        let got = !pending.is_empty();
        self.names_resolved += pending.len();
        for (id, name) in pending {
            if let Some(g) = self.games.iter_mut().find(|g| g.app_id == id) {
                g.name = name.clone();
            }
            if self.cur_app_id == id {
                self.cur_name = name.clone();
            }
            self.store.save_name(id, &name);
            self.name_cache.insert(id, name);
        }
        if got {
            // Backfilled official names change alphabetical position; re-sort
            // so the lists stay ordered as names resolve.
            self.sort_games();
        }
        if finished {
            self.names_backfill = None;
        }
        got
    }

    /// Spawns ONE detached worker that downloads the square Steam clienticon
    /// (hash asset) for games missing one from the cache (~400ms between
    /// requests). Lowest-priority network traffic: the worker yields whenever
    /// a cover/hero fetch is in flight. Guard: never respawns while a worker
    /// is still running (receiver is Some).
    fn spawn_icon_backfill(&mut self) {
        if self.icons_backfill.is_some() {
            return;
        }
        let mut seen = HashSet::new();
        // DB is the source of truth: icons already cached in SQLite are
        // decoded at startup (spawn_icon_decode) and never re-downloaded.
        let cached_icons = self.store.icon_ids();
        let ids: Vec<i64> = self
            .games
            .iter()
            .filter(|g| {
                seen.insert(g.app_id)
                    && !self.row_textures.contains_key(&g.app_id)
                    && !cached_icons.contains(&g.app_id)
            })
            .map(|g| g.app_id)
            .collect();
        if ids.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel::<IconMsg>();
        let hero_busy = self.hero_busy.clone();
        let spawned = std::thread::Builder::new()
            .name("icon-backfill".into())
            .spawn(move || {
                for id in ids {
                    // Lowest priority: yield the network while a cover/hero
                    // fetch is in flight so background art always loads first.
                    let mut waited = 0;
                    while hero_busy.load(Ordering::Relaxed) && waited < 60 {
                        std::thread::sleep(Duration::from_millis(250));
                        waited += 1;
                    }
                    std::thread::sleep(Duration::from_millis(400));
                    if let Some((jpeg, rgba, w, h)) = cover::fetch_icon_bytes(id)
                        && tx.send((id, Some(jpeg), rgba, w, h)).is_err()
                    {
                        break; // UI gone
                    }
                }
            })
            .is_ok();
        if spawned {
            self.icons_backfill = Some(rx);
        }
    }

    /// Prefetches the library_hero background image for every game into the
    /// SQLite cache, so showing/spinning a game never needs the network for
    /// its background later. Non-excluded games are fetched first (they are
    /// the spin pool the user actually plays); excluded games go last.
    /// Same throttling rule as the icon worker (~400 ms between requests);
    /// the worker never sets hero_busy, so on-demand cover fetches keep top
    /// priority. Guard: never respawns while a worker is still running.
    fn spawn_hero_backfill(&mut self) {
        if self.hero_backfill.is_some() {
            return;
        }
        let mut seen = HashSet::new();
        let mut ids: Vec<i64> = Vec::new();
        // Two passes: spin-pool games first, excluded ones last.
        for excluded_pass in [false, true] {
            for g in &self.games {
                if self.excluded.contains(&g.app_id) == excluded_pass && seen.insert(g.app_id) {
                    ids.push(g.app_id);
                }
            }
        }
        if ids.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel::<()>();
        let spawned = std::thread::Builder::new()
            .name("hero-backfill".into())
            .spawn(move || {
                let store = store::Store::open();
                for id in ids {
                    // Cache hits are skipped; fresh fetches use the same
                    // idempotent upsert the on-demand cover worker uses.
                    if store.load_hero(id).is_none()
                        && let Some(bytes) = cover::fetch_hero_bytes(id)
                    {
                        store.save_hero(id, &bytes);
                    }
                    std::thread::sleep(Duration::from_millis(400));
                }
                let _ = tx.send(());
            })
            .is_ok();
        if spawned {
            self.hero_backfill = Some(rx);
        }
    }

    /// Decodes cached row-logo JPEGs (from the DB) off the UI thread and
    /// streams the results through the same drain path as the network worker.
    fn spawn_icon_decode(&mut self, cached: HashMap<i64, Vec<u8>>) {
        if cached.is_empty() || self.icons_decode.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel::<IconMsg>();
        let spawned = std::thread::Builder::new()
            .name("icon-decode".into())
            .spawn(move || {
                for (id, jpeg) in cached {
                    if let Ok(img) = image::load_from_memory(&jpeg) {
                        let rgba = img.to_rgba8();
                        let (w, h) = (rgba.width(), rgba.height());
                        let msg = (id, None, rgba.into_raw(), w, h);
                        if tx.send(msg).is_err() {
                            break; // UI gone
                        }
                    }
                }
            })
            .is_ok();
        if spawned {
            self.icons_decode = Some(rx);
        }
    }

    /// Drains backfilled row logos into the memory cache + SQLite. Returns
    /// true when anything arrived.
    fn drain_icons(&mut self, ctx: &egui::Context) -> bool {
        let mut pending: Vec<IconMsg> = Vec::new();
        for slot in [&mut self.icons_backfill, &mut self.icons_decode] {
            let Some(rx) = slot.as_mut() else {
                continue;
            };
            let mut finished = false;
            loop {
                match rx.try_recv() {
                    Ok(msg) => pending.push(msg),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        finished = true;
                        break;
                    }
                }
            }
            if finished {
                *slot = None;
            }
        }
        let got = !pending.is_empty();
        self.icons_resolved += pending.len();
        for (id, jpeg, rgba, w, h) in pending {
            if let Some(jpeg) = jpeg {
                self.store.save_icon(id, &jpeg);
            }
            let col = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
            let tex = ctx.load_texture(format!("icon{}", id), col, egui::TextureOptions::LINEAR);
            self.row_textures.insert(id, tex);
        }
        got
    }

    fn spin(&mut self) {
        if self.busy || self.spin_start.is_some() {
            return; // re-entrancy guard (audit bug #2) / wheel already spinning
        }
        let recent: HashSet<i64> = self.recent.iter().copied().collect();
        let pool: Vec<&SteamGame> = self
            .games
            .iter()
            .filter(|g| !self.excluded.contains(&g.app_id) && !recent.contains(&g.app_id))
            .collect();
        if pool.is_empty() {
            self.status = format!(
                "No eligible games! All {} excluded/recent.",
                self.games.len()
            );
            return;
        }
        // Avoid repeating the previous pick when possible.
        let last_id = (self.cur_app_id > 0).then_some(self.cur_app_id);
        let mut idx = rand::random_range(0..pool.len());
        if pool.len() > 1 {
            for _ in 0..8 {
                if last_id != Some(pool[idx].app_id) {
                    break;
                }
                idx = rand::random_range(0..pool.len());
            }
        }
        let pick = pool[idx].clone();
        self.cur_name = pick.name.clone();
        self.cur_app_id = pick.app_id;
        self.set_cover_request(pick.app_id);
        self.status = "Spinning the wheel...".into();
        // Precompute where the wheel comes to rest: six full turns plus the
        // offset that centers the winner's segment under the top pointer.
        let w = rand::random_range(0..WHEEL_SEGS);
        let seg = std::f32::consts::TAU / WHEEL_SEGS as f32;
        self.spin_winner_seg = w;
        self.spin_final_angle = std::f32::consts::TAU * 6.0 - w as f32 * seg;
        // The winner waits here until the animation settles (2 s); the LAUNCH
        // button arms only once the wheel stops (see the settle logic in ui()).
        self.confirm_pick = Some(pick);
        self.spin_start = Some(std::time::Instant::now());
    }

    /// Commits a confirmed spin: records history and launches the game.
    fn confirm_spin(&mut self) {
        let Some(pick) = self.confirm_pick.take() else {
            return;
        };
        // Recent-apps window (C#: Stack<int> capped at RECENT_WINDOW, in-memory).
        self.recent.push_front(pick.app_id);
        while self.recent.len() > RECENT_WINDOW {
            self.recent.pop_back();
        }
        self.picked.insert(pick.app_id);
        // The pick left the All Games list for the Picked list: drop the
        // stale index so the highlight follows the game into Picked.
        self.all_sel = None;
        self.spin_sel_app = Some(pick.app_id);
        self.persist_picked();
        self.store.save_panel_state(&PanelState {
            game_name: pick.name.clone(),
            app_id: pick.app_id,
        });
        match engine::launch_game(pick.app_id) {
            Ok(()) => self.status = format!("Launching {}...", pick.name),
            Err(e) => {
                self.status = format!("Failed to launch {}. Is Steam running? ({e})", pick.name)
            }
        }
    }
}
/// Decode the embedded placeholder logo once into a GPU texture.
fn make_placeholder_texture(ctx: &egui::Context) -> egui::TextureHandle {
    let col = match image::load_from_memory(PLACEHOLDER_ICON) {
        Ok(img) => {
            let rgba = img.to_rgba8();
            let (w, h) = (rgba.width(), rgba.height());
            egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba.into_raw())
        }
        Err(_) => egui::ColorImage::new([1, 1], vec![egui::Color32::TRANSPARENT]),
    };
    ctx.load_texture("icon_placeholder", col, egui::TextureOptions::LINEAR)
}

// Eight genuinely distinct inputs (title, data, colour, two pieces of mutable
// selection state, two texture sources, scroll flag) for one egui panel helper;
// bundling them into a struct would only move the same eight fields around.
#[allow(clippy::too_many_arguments)]
fn list_panel(
    ui: &mut egui::Ui,
    title: &str,
    rows: &[GameRow],
    accent: egui::Color32,
    sel: &mut Option<usize>,
    pending: &mut Option<i64>,
    textures: &HashMap<i64, egui::TextureHandle>,
    placeholder: &egui::TextureHandle,
    scroll_sel: bool,
) {
    ui.horizontal(|ui| {
        ui.colored_label(accent, egui::RichText::new(title).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.colored_label(MUTED, format!("{} games", rows.len()));
        });
    });
    ui.separator();
    // Scrollbar is always visible (parity with the C# TextBox ScrollBars default)
    // and always scrollable — C# lists never scrolled without one.
    egui::ScrollArea::vertical()
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
        .id_salt(if accent == PICKED_ORANGE {
            "picked_scroll"
        } else {
            "all_scroll"
        })
        .show(ui, |ui| {
            for (i, row) in rows.iter().enumerate() {
                let selected = *sel == Some(i);
                // Dense full-width row, Steam-client style: logo capsule + name.
                // The whole row responds to click / right-click.
                let (rect, resp) = ui.allocate_at_least(
                    egui::vec2(ui.available_width(), ROW_H),
                    egui::Sense::click(),
                );
                if selected {
                    ui.painter()
                        .rect_filled(rect, 0.0, ui.visuals().selection.bg_fill);
                    ui.painter().rect_stroke(
                        rect,
                        0.0,
                        egui::Stroke::new(1.0, ui.visuals().selection.stroke.color),
                        egui::StrokeKind::Inside,
                    );
                } else if resp.hovered() {
                    ui.painter()
                        .rect_filled(rect, 0.0, ui.visuals().widgets.hovered.weak_bg_fill);
                }
                if scroll_sel && selected {
                    resp.scroll_to_me(None);
                }
                if resp.clicked() {
                    *sel = Some(i);
                }
                if resp.secondary_clicked() {
                    *pending = Some(row.app_id);
                }
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                child.vertical_centered(|ui| {
                    ui.horizontal(|ui| {
                        // Row logo (square Steam clienticon); the embedded
                        // placeholder stands in until it arrives / if fetch fails.
                        let tex = textures.get(&row.app_id).unwrap_or(placeholder);
                        ui.add(
                            egui::Image::from_texture(tex).max_size(egui::vec2(44.0, ROW_H - 6.0)),
                        );
                        ui.add_space(6.0);
                        let text = egui::RichText::new(row.display.clone());
                        // Unresolved placeholder names ("AppID 362890", empty,
                        // mojibake) and user-excluded entries stand out in red
                        // bold until the backfill replaces them / unexclusion.
                        let text = if is_placeholder_name(&row.display)
                            || row.display.contains("[EXCLUDED]")
                        {
                            text.color(PLACEHOLDER_RED).strong()
                        } else if selected {
                            text.strong()
                        } else {
                            text
                        };
                        ui.label(text);
                    });
                });
            }
        });
}

impl eframe::App for RsgApp {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // C# auto-scans on Form.Load.
        if self.need_autoscan {
            self.need_autoscan = false;
            self.rescan();
        }
        // Pull live backfill results (names + row icons), but at most every
        // 400 ms: the full UI re-render is the expensive part, so batch
        // arrivals instead of repainting once per message.
        if self.last_drain.elapsed() >= Duration::from_millis(400) {
            self.last_drain = std::time::Instant::now();
            let got_names = self.drain_names();
            let got_icons = self.drain_icons(root.ctx());
            let got_version = self.drain_version(root.ctx());
            // Clear the hero-backfill slot once its worker finishes so a
            // later re-scan can respawn it.
            if self
                .hero_backfill
                .as_ref()
                .is_some_and(|rx| matches!(rx.try_recv(), Ok(()) | Err(TryRecvError::Disconnected)))
            {
                self.hero_backfill = None;
            }
            if got_names || got_icons || got_version {
                root.ctx().request_repaint();
            }
        }

        // Keyboard shortcuts: R / F5 re-scan, F1 opens About. Disabled while
        // the search box has focus (typing isn't hijacked) or while the
        // "Clear Picked?" confirmation dialog is open.
        if !self.search_focused && !self.confirm_clear_picked {
            let want_rescan =
                root.input(|i| i.key_pressed(egui::Key::R) || i.key_pressed(egui::Key::F5));
            let want_about = root.input(|i| i.key_pressed(egui::Key::F1));
            if want_rescan {
                self.rescan();
            }
            if want_about {
                self.show_about = true;
            }
        }
        // Esc cancels the clear-confirmation dialog.
        if self.confirm_clear_picked && root.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.confirm_clear_picked = false;
        }
        // A changed search query refilters both lists; the old row selections
        // no longer point at the same games, so drop them.
        let query = self.search.trim().to_lowercase();
        if query != self.search_last {
            self.search_last = query.clone();
            self.picked_sel = None;
            self.all_sel = None;
        }

        let mut pending_toggle: Option<i64> = None;

        // --- Wheel settle: when the 2-second spin animation ends, commit the
        // winner (picked history + list highlight); keep repainting while the
        // wheel turns.
        if let Some(start) = self.spin_start {
            if start.elapsed().as_secs_f32() >= 2.0 {
                self.spin_start = None;
                if let Some(pick) = self.confirm_pick.clone() {
                    self.picked.insert(pick.app_id);
                    self.persist_picked();
                    self.spin_sel_app = Some(pick.app_id);
                    self.status = format!("Rolled: {} — press LAUNCH to start.", pick.name);
                }
            } else {
                root.ctx().request_repaint();
            }
        }

        // Menu bar with the status line merged into the same strip.
        egui::Panel::top("menu").show(root, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("Library", |ui| {
                    if ui.button("Re-scan Libraries  (R / F5)").clicked() {
                        self.rescan();
                        ui.close();
                    }
                    if ui.button("Show Library Paths").clicked() {
                        self.show_paths_window = true;
                        ui.close();
                    }
                    ui.separator();
                    let picked_count = self.picked.len();
                    if ui
                        .add_enabled(
                            picked_count > 0,
                            egui::Button::new(format!("Clear Picked…  ({} games)", picked_count)),
                        )
                        .clicked()
                    {
                        self.confirm_clear_picked = true;
                        ui.close();
                    }
                });
                if ui.button("About  (F1)").clicked() {
                    self.show_about = true;
                }
                ui.separator();
                // Live search: filters the Picked and All Games lists as you
                // type; Esc clears it while the box has focus.
                let mut text = std::mem::take(&mut self.search);
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut text)
                        .hint_text("Search…")
                        .desired_width(220.0),
                );
                self.search = text;
                self.search_focused = resp.has_focus();
                if self.search_focused && ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.search.clear();
                }
                ui.separator();
                if self.names_backfill.is_some() {
                    ui.colored_label(MUTED, format!("· resolving names: {}", self.names_resolved));
                }
                if self.icons_backfill.is_some() || self.icons_decode.is_some() {
                    ui.colored_label(MUTED, format!("· icons: {}", self.icons_resolved));
                }
                ui.colored_label(MUTED, self.status.as_str());
            });
        });

        // --- left side rails: Picked stacked over All Games (4:3 redesign,
        // fixed 340px rail; both lists always show their scrollbars).
        {
            let picked_rows: Vec<GameRow> = self
                .games
                .iter()
                .filter(|g| {
                    query.is_empty()
                        || g.name.to_lowercase().contains(&query)
                        || g.app_id.to_string().contains(&query)
                })
                .filter(|g| self.picked.contains(&g.app_id))
                .map(|g| GameRow {
                    display: format!(
                        "★ {}{}",
                        g.name,
                        tags_for(&self.excluded, &self.recent, g.app_id)
                    ),
                    app_id: g.app_id,
                })
                .collect();
            let all_rows: Vec<GameRow> = self
                .games
                .iter()
                .filter(|g| {
                    query.is_empty()
                        || g.name.to_lowercase().contains(&query)
                        || g.app_id.to_string().contains(&query)
                })
                .filter(|g| !self.picked.contains(&g.app_id))
                .map(|g| GameRow {
                    display: format!(
                        "{}{}",
                        g.name,
                        tags_for(&self.excluded, &self.recent, g.app_id)
                    ),
                    app_id: g.app_id,
                })
                .collect();
            // A spin just rolled a game (or a confirmed spin moved it into
            // the Picked list): highlight it in whichever list shows it,
            // retarget arrow-key navigation and scroll it into view.
            // Capture the selection before this frame's spin/arrow/click
            // updates so any change — however caused — retargets navigation
            // and gets persisted for the next launch.
            let before_picked = self.picked_sel;
            let before_all = self.all_sel;
            let mut spin_scroll = false;
            if let Some(app_id) = self.spin_sel_app.take() {
                if let Some(i) = picked_rows.iter().position(|r| r.app_id == app_id) {
                    self.picked_sel = Some(i);
                    self.nav_picked = true;
                    spin_scroll = true;
                } else if let Some(i) = all_rows.iter().position(|r| r.app_id == app_id) {
                    self.all_sel = Some(i);
                    self.nav_picked = false;
                    spin_scroll = true;
                }
            }
            // Restore the previous run's selection on startup: kept pending
            // until the lists actually contain the game (scan is async),
            // then highlighted + scrolled into view exactly like a spin.
            if let Some(app_id) = self.pending_sel_app {
                let found = if let Some(i) = picked_rows.iter().position(|r| r.app_id == app_id) {
                    self.picked_sel = Some(i);
                    self.nav_picked = true;
                    true
                } else if let Some(i) = all_rows.iter().position(|r| r.app_id == app_id) {
                    self.all_sel = Some(i);
                    self.nav_picked = false;
                    true
                } else {
                    false
                };
                if found {
                    spin_scroll = true;
                    self.pending_sel_app = None;
                }
            }
            // Arrow keys Up/Down navigate the list that owns the selection;
            // clicking a row retargets them to that list. Disabled while the
            // search box has focus so typing isn't hijacked.
            let mut arrow_scroll = false;
            if !self.search_focused {
                let down = root.input(|i| i.key_pressed(egui::Key::ArrowDown));
                let up = root.input(|i| i.key_pressed(egui::Key::ArrowUp));
                let delta = match (down, up) {
                    (true, false) => 1_i64,
                    (false, true) => -1,
                    _ => 0,
                };
                if delta != 0 {
                    let (count, cur) = if self.nav_picked {
                        (picked_rows.len(), self.picked_sel)
                    } else {
                        (all_rows.len(), self.all_sel)
                    };
                    if count > 0 {
                        let next = match cur {
                            Some(i) => (i as i64 + delta).clamp(0, count as i64 - 1) as usize,
                            None => {
                                if delta > 0 {
                                    0
                                } else {
                                    count - 1
                                }
                            }
                        };
                        if self.nav_picked {
                            self.picked_sel = Some(next);
                        } else {
                            self.all_sel = Some(next);
                        }
                        arrow_scroll = true;
                    }
                }
            }
            egui::Panel::left("lists")
                .resizable(false)
                .default_size(340.0)
                .show(root, |ui| {
                    // Picked rail on top (~42% of the height); All Games fills
                    // the rest — both span the full 340px rail width.
                    let h = (ui.available_height() * 0.42).max(140.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), h),
                        egui::Layout::top_down(egui::Align::LEFT),
                        |ui| {
                            let mut sel = self.picked_sel;
                            list_panel(
                                ui,
                                "Picked",
                                &picked_rows,
                                PICKED_ORANGE,
                                &mut sel,
                                &mut pending_toggle,
                                &self.row_textures,
                                &self.placeholder_icon,
                                (arrow_scroll || spin_scroll) && self.nav_picked,
                            );
                            self.picked_sel = sel;
                        },
                    );
                    ui.separator();
                    let mut sel = self.all_sel;
                    list_panel(
                        ui,
                        "All Games",
                        &all_rows,
                        ACCENT,
                        &mut sel,
                        &mut pending_toggle,
                        &self.row_textures,
                        &self.placeholder_icon,
                        (arrow_scroll || spin_scroll) && !self.nav_picked,
                    );
                    self.all_sel = sel;
                    // Clicking a row retargets arrow-key navigation to
                    // that list (only user clicks change the selection
                    // between the capture above and here).
                    if self.picked_sel.is_some() && self.picked_sel != before_picked {
                        self.nav_picked = true;
                    } else if self.all_sel.is_some() && self.all_sel != before_all {
                        self.nav_picked = false;
                    }
                    // Single-selection invariant: exactly one item across
                    // both lists is selected at a time — picking in one list
                    // clears the highlight in the other.
                    if self.nav_picked {
                        self.all_sel = None;
                    } else {
                        self.picked_sel = None;
                    }
                    if self.picked_sel.is_some()
                        && self.picked_sel != before_picked
                        && let Some(i) = self.picked_sel
                        && let Some(row) = picked_rows.get(i)
                    {
                        self.store.save_last_selected(row.app_id);
                    }
                    if self.all_sel.is_some()
                        && self.all_sel != before_all
                        && let Some(i) = self.all_sel
                        && let Some(row) = all_rows.get(i)
                    {
                        self.store.save_last_selected(row.app_id);
                    }
                    // Selecting a row updates the central cover/name area.
                    if let Some(i) = self.picked_sel
                        && let Some(row) = picked_rows.get(i)
                    {
                        self.show_app(row.app_id);
                    }
                    if let Some(i) = self.all_sel
                        && let Some(row) = all_rows.get(i)
                    {
                        self.show_app(row.app_id);
                    }
                });
        }

        // --- central stage: cover art + name/AppID at the top (C# panelGameArea
        //     style), compact casino roulette wheel pinned bottom-centre, and
        //     the SPIN/LAUNCH button pinned bottom-right.
        egui::CentralPanel::default().show(root, |ui| {
            let panel = ui.max_rect();
            // Top block: cover fitted to its true aspect ratio, then the game
            // name + AppID beneath, anchored to the top like the old stage.
            ui.vertical_centered(|ui| {
                ui.add_space(6.0);
                if let Some(tex) = &self.cover_tex {
                    let aspect = self.cover_aspect.max(0.01);
                    let max_w = (panel.width() - 16.0).max(40.0);
                    let max_h = (panel.height() - 420.0).clamp(60.0, 300.0);
                    let mut size = egui::vec2(max_w, max_w / aspect);
                    if size.y > max_h {
                        size = egui::vec2(max_h * aspect, max_h);
                    }
                    ui.add(
                        egui::Image::new(egui::load::SizedTexture::new(tex.id(), size))
                            .max_size(size),
                    );
                } else {
                    ui.add_space(48.0);
                    ui.colored_label(MUTED, "No cover yet — SPIN to fetch one.");
                }
                if !self.cur_name.is_empty() {
                    ui.colored_label(
                        TEXT,
                        egui::RichText::new(self.cur_name.clone())
                            .strong()
                            .size(20.0),
                    );
                }
                if self.cur_app_id > 0 {
                    ui.colored_label(MUTED, format!("AppID: {}", self.cur_app_id));
                }
            });
            // Compact wheel, bottom-centre: capped diameter, click to spin.
            let radius = (panel.height() - 320.0).clamp(60.0, 160.0);
            let center = egui::pos2(panel.center().x, panel.bottom() - radius - 26.0);
            let wheel_rect = egui::Rect::from_center_size(
                center,
                egui::vec2((radius + 14.0) * 2.0, (radius + 14.0) * 2.0),
            );
            let wheel_resp = ui.allocate_rect(wheel_rect, egui::Sense::click());
            if wheel_resp.clicked() {
                self.spin();
            }
            if wheel_resp.hovered() && self.spin_start.is_none() && !self.busy {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let seg = std::f32::consts::TAU / WHEEL_SEGS as f32;
            // Segment 0 is top-centered at rest; a settled spin parks the
            // winner's segment under the top pointer instead.
            let base = -std::f32::consts::FRAC_PI_2 - seg * 0.5;
            // Current rotation: cubic ease-out over 2 s while spinning; at rest
            // the winner stays parked under the pointer.
            let angle = match self.spin_start {
                Some(start) => {
                    let t = (start.elapsed().as_secs_f32() / 2.0).min(1.0);
                    self.spin_final_angle * (1.0 - (1.0 - t).powi(3))
                }
                None => {
                    if self.confirm_pick.is_some() {
                        self.spin_final_angle
                    } else {
                        0.0
                    }
                }
            };
            let settled = self.confirm_pick.is_some() && self.spin_start.is_none();
            // Drop shadow + dark brass rim band behind the pockets.
            ui.painter().circle_filled(
                center + egui::vec2(0.0, 5.0),
                radius + 13.0,
                egui::Color32::from_black_alpha(150),
            );
            ui.painter().circle_filled(center, radius + 11.0, BRASS);
            // Pockets: alternating roulette red / near-black, gold fret lines;
            // the winner pocket glows bright red with a gold outline once settled.
            for i in 0..WHEEL_SEGS {
                let a0 = base + i as f32 * seg + angle;
                let mut pts = Vec::with_capacity(7);
                pts.push(center);
                for k in 0..=5 {
                    let a = a0 + seg * (k as f32 / 5.0);
                    pts.push(center + egui::vec2(a.cos(), a.sin()) * radius);
                }
                let is_winner = settled && i == self.spin_winner_seg;
                let fill = if is_winner {
                    WHEEL_RED_HI
                } else if i % 2 == 0 {
                    WHEEL_RED
                } else {
                    WHEEL_BLACK
                };
                ui.painter().add(egui::Shape::convex_polygon(
                    pts,
                    fill,
                    if is_winner {
                        egui::Stroke::new(2.0, GOLD)
                    } else {
                        egui::Stroke::new(0.75, GOLD_DIM)
                    },
                ));
            }
            // Gold rim, inner ring and a fret stud at every segment boundary.
            ui.painter()
                .circle_stroke(center, radius + 11.0, egui::Stroke::new(2.0, GOLD));
            ui.painter()
                .circle_stroke(center, radius, egui::Stroke::new(1.0, GOLD_DIM));
            for i in 0..WHEEL_SEGS {
                let a = base + i as f32 * seg + angle;
                let p = center + egui::vec2(a.cos(), a.sin()) * (radius + 5.5);
                ui.painter().circle_filled(p, 2.5, GOLD);
            }
            // Gold pointer above the rim + white ball resting at the top pocket.
            let top = egui::pos2(center.x, center.y - radius);
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    top + egui::vec2(0.0, -20.0),
                    top + egui::vec2(-11.0, -3.0),
                    top + egui::vec2(11.0, -3.0),
                ],
                GOLD,
                egui::Stroke::new(1.0, GOLD_DIM),
            ));
            ui.painter()
                .circle_filled(top + egui::vec2(0.0, 7.0), 5.0, TEXT);
            // Center hub: idle prompt / spin state / armed state. The game name
            // and AppID live in the top block, so the hub stays minimal.
            let hub_r = (radius * 0.34).max(30.0);
            ui.painter().circle_filled(center, hub_r + 3.0, BRASS);
            ui.painter().circle_filled(center, hub_r, BG);
            ui.painter()
                .circle_stroke(center, hub_r, egui::Stroke::new(1.5, GOLD));
            let hub_text = if self.spin_start.is_some() {
                "Spinning…"
            } else if settled {
                "READY"
            } else {
                "CLICK TO SPIN"
            };
            ui.painter().text(
                center,
                egui::Align2::CENTER_CENTER,
                hub_text,
                egui::FontId::proportional(14.0),
                TEXT,
            );
            // SPIN / LAUNCH button, pinned bottom-right: SPIN while idle,
            // greyed while spinning, arms as LAUNCH once the wheel settles.
            let (label, armed) = if self.spin_start.is_some() {
                ("SPINNING…", false)
            } else if settled {
                ("LAUNCH", true)
            } else {
                ("SPIN", true)
            };
            let btn = egui::Button::new(
                egui::RichText::new(label)
                    .strong()
                    .size(20.0)
                    .color(if armed { ACCENT } else { MUTED }),
            )
            .fill(CARD)
            .stroke(egui::Stroke::new(
                if armed { 1.5 } else { 1.0 },
                if armed {
                    ACCENT
                } else {
                    egui::Color32::from_gray(0x2a)
                },
            ));
            let btn_rect = egui::Rect::from_min_size(
                egui::pos2(panel.right() - 200.0, panel.bottom() - 52.0),
                egui::vec2(180.0, 40.0),
            );
            if ui.put(btn_rect, btn).clicked() {
                if settled {
                    self.confirm_spin();
                } else if self.spin_start.is_none() {
                    self.spin();
                }
            }
        });

        // Cover pickup + "Show Library Paths" window (C# MessageBox equivalent).
        {
            let ctx = root.ctx();
            self.take_cover_texture(ctx);
            if self.show_paths_window {
                let mut open = true;
                let paths = self.library_paths.clone();
                let title = if paths.is_empty() {
                    "Library Paths".to_string()
                } else {
                    format!("Steam Library Paths ({})", paths.len())
                };
                // Status feedback from copy actions inside the window body is
                // applied after the window closes its borrow of the UI.
                let mut status_msg: Option<String> = None;
                egui::Window::new(title)
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(true)
                    .default_size((520.0, 340.0))
                    .show(ctx, |ui| {
                        if paths.is_empty() {
                            ui.label("No Steam library paths have been scanned yet.");
                        } else {
                            ui.horizontal(|ui| {
                                ui.colored_label(
                                    MUTED,
                                    format!("{} library folders found", paths.len()),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.button("Copy all").clicked() {
                                            ui.ctx().copy_text(paths.join("\n"));
                                            status_msg = Some(format!(
                                                "Copied {} library paths",
                                                paths.len()
                                            ));
                                        }
                                    },
                                );
                            });
                            ui.separator();
                            egui::ScrollArea::vertical()
                                .scroll_bar_visibility(
                                    egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                                )
                                .show(ui, |ui| {
                                    for (i, p) in paths.iter().enumerate() {
                                        // Subtle zebra striping keeps long path
                                        // lists scannable.
                                        let fill = if i % 2 == 1 {
                                            CARD
                                        } else {
                                            egui::Color32::TRANSPARENT
                                        };
                                        egui::Frame::default()
                                            .fill(fill)
                                            .inner_margin(egui::Margin::symmetric(8, 3))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.add(egui::Label::new(
                                                        egui::RichText::new(p.as_str()).monospace(),
                                                    ))
                                                    .on_hover_text(p.as_str());
                                                    if ui.small_button("Copy").clicked() {
                                                        ui.ctx().copy_text(p.clone());
                                                        status_msg = Some(format!("Copied: {}", p));
                                                    }
                                                    if std::path::Path::new(p.as_str()).is_dir()
                                                        && ui.small_button("Open").clicked()
                                                    {
                                                        let _ = open::that(p.as_str());
                                                    }
                                                });
                                            });
                                    }
                                });
                        }
                    });
                if let Some(msg) = status_msg {
                    self.status = msg;
                }
                self.show_paths_window = open;
            }
        }

        // "Clear Picked?" confirmation dialog (Library menu). Esc, the
        // title-bar X or Cancel dismiss it; only the Clear button wipes the
        // list. (`open` is written by egui when the X is used, so the
        // closure signals its own outcomes through separate flags.)
        if self.confirm_clear_picked {
            let mut open = true;
            let mut do_clear = false;
            let mut cancelled = false;
            let count = self.picked.len();
            egui::Window::new("Clear Picked?")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_size((380.0, 0.0))
                .show(root.ctx(), |ui| {
                    ui.label(format!(
                        "Remove all {} picked games from the picked list? This cannot be undone.",
                        count
                    ));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            cancelled = true;
                        }
                        let clear_btn = egui::Button::new(
                            egui::RichText::new("Clear")
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(WHEEL_RED);
                        if ui.add(clear_btn).clicked() {
                            do_clear = true;
                        }
                    });
                });
            if do_clear {
                self.clear_picked();
            } else if cancelled || !open {
                self.confirm_clear_picked = false;
            }
        }

        // About window (Help menu / F1).
        if self.show_about {
            let mut open = true;
            egui::Window::new("About")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_size((380.0, 0.0))
                .show(root.ctx(), |ui| {
                    ui.heading("Steam Roulette");
                    ui.label(format!("Version {}", self.live_version));
                    ui.label("by SakiSkai");
                    ui.separator();
                    ui.label("A random Steam game launcher.");
                    ui.label(format!("State file: {}", store::db_path().display()));
                    if ui.link("GitHub repository").clicked() {
                        let _ = open::that("https://github.com/SakiSkai/steam-roulette-rust");
                    }
                });
            self.show_about = open;
        }

        // Right-click toggles exclusion (audit bug #1 fix: real list rows carry the
        // app id directly — no wrapped-line index mapping).
        if let Some(app_id) = pending_toggle {
            if !self.excluded.insert(app_id) {
                self.excluded.remove(&app_id);
                self.status = format!("Re-included app {app_id}");
            } else {
                self.status = format!("Excluded app {app_id}");
            }
            self.persist_exclusions();
        }
    }
}

/// Placeholder display name needing a name backfill: empty, an app-id style
/// fallback ("appid_123", "AppID 123", "APPID:123" — any case/separator), or
/// containing a U+FFFD replacement char.
fn is_placeholder_name(name: &str) -> bool {
    let t = name.trim();
    if t.is_empty() || t.contains('\u{FFFD}') {
        return true;
    }
    if let Some(rest) = t.to_lowercase().strip_prefix("appid") {
        let rest = rest.trim_start_matches(|c: char| !c.is_ascii_digit());
        return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

/// Registers Windows system CJK fonts as lowest-priority proportional fallbacks
/// so Chinese/Japanese/Korean game names render instead of tofu boxes.
/// Best-effort: every missing font file is skipped silently.
fn install_cjk_fallback_fonts(ctx: &egui::Context) {
    // First available Simplified Chinese face, plus Japanese and Korean faces.
    let mut candidates: Vec<(&str, &str)> = Vec::new();
    for path in [
        r"C:\Windows\Fonts\msyh.ttc",   // Microsoft YaHei
        r"C:\Windows\Fonts\simsun.ttc", // SimSun
        r"C:\Windows\Fonts\simhei.ttf", // SimHei
    ] {
        if std::path::Path::new(path).exists() {
            candidates.push(("cjk-sc", path));
            break;
        }
    }
    for pair in [
        ("msgothic", r"C:\Windows\Fonts\msgothic.ttc"), // MS Gothic (JP)
        ("malgun", r"C:\Windows\Fonts\malgun.ttf"),     // Malgun Gothic (KR)
    ] {
        if std::path::Path::new(pair.1).exists() {
            candidates.push(pair);
        }
    }
    for (name, path) in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            ctx.add_font(egui::FontInsert::new(
                name,
                egui::FontData::from_owned(bytes),
                vec![egui::InsertFontFamily {
                    family: egui::FontFamily::Proportional,
                    priority: egui::FontPriority::Lowest,
                }],
            ));
        }
    }
}

fn tags_for(excluded: &HashSet<i64>, recent: &VecDeque<i64>, app_id: i64) -> String {
    let mut s = String::new();
    if excluded.contains(&app_id) {
        s.push_str(" [EXCLUDED]");
    }
    if recent.contains(&app_id) {
        s.push_str(" [RECENT]");
    }
    s
}

// ---- Win32 DPI / monitor queries (zero-dependency FFI) ----

#[link(name = "user32")]
unsafe extern "system" {
    fn SetProcessDpiAwarenessContext(value: *const std::ffi::c_void) -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
}

/// Puts the process into per-monitor-v2 DPI awareness up front so
/// GetSystemMetrics reports true physical pixels (a DPI-unaware process
/// would get Windows-virtualised, scaled sizes instead).
fn set_dpi_awareness() {
    const PER_MONITOR_AWARE_V2: isize = -4;
    unsafe {
        // Best-effort: fails harmlessly if awareness is already set.
        let _ = SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2 as *const std::ffi::c_void);
    }
}

/// Primary monitor size in physical pixels (1920×1080 fallback).
fn primary_monitor_size() -> (f32, f32) {
    let w = unsafe { GetSystemMetrics(0) };
    let h = unsafe { GetSystemMetrics(1) };
    if w > 0 && h > 0 {
        (w as f32, h as f32)
    } else {
        (1920.0, 1080.0)
    }
}

fn main() -> eframe::Result {
    set_dpi_awareness();
    let (screen_w, screen_h) = primary_monitor_size();
    // Fit-to-screen: the window always occupies ~50% of the primary
    // monitor (constraining dimension), while the logical layout stays a
    // static 1024×768 (4:3) with the 340 px left rail keeping its ⅓ share.
    // 2560×1440 → scale 0.9375 → 960×720 physical; 1920×1080 → 0.703 → 720×540.
    let scale = (0.5 * (screen_w / 1024.0).min(screen_h / 768.0)).clamp(0.5, 4.0);
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1024.0 * scale, 768.0 * scale])
            .with_resizable(false)
            .with_title(format!("Steam Roulette {VERSION}")),
        ..Default::default()
    };
    eframe::run_native(
        "Steam Roulette",
        options,
        Box::new(move |cc| Ok(Box::new(RsgApp::new(cc, scale)))),
    )
}
