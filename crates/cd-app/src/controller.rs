//! Non-blocking application runtime controller bridging `cd-core`, `cd-ocr`,
//! `cd-overlay`, and `cd-platform` on a lean 2-thread Tokio runtime so the `egui`
//! UI thread never blocks on capture, OCR, network I/O, or rendering.

use cd_core::config::{normalize_site_url, sanitize_pair_code, ShipLocEntry};
use cd_core::deck::{
    local_lan_ip, start_deck_server_async, strip_sensitive_deck_fields, AsyncCmdCallback, DeckCmd,
    DeckServerHandle,
};
use cd_core::flightnav::{
    build_nav_plan, norm_loc_match, parse_contract_nav, pick_nav_stop_idx, resolve_astro,
    update_leg_progress, AutoLoadCache, LegProgressTracker,
};
use cd_core::gamelog::{find_game_log, GameLogWatcher, TradeEvent};
use cd_core::i18n::{is_last_none, t_or, tf, Lang};
use cd_core::pending::PendingQueue;
use cd_core::sync::{FlushStopReason, SyncClient, SyncError, TradeResultItem};
use cd_core::telemetry::{
    build_sync_payload, diagnose_telemetry_with_context, StopVisitTracker, TelemetryClient,
    TelemetryContract, TelemetryDiagLine, TelemetryState, TelemetryStatus,
};
use cd_core::updater::{check_latest, download_verified, is_msix_packaged, ReleaseInfo};
use cd_core::{Config, SoundKind, APP_VERSION};
use cd_ocr::{
    encode_proof_jpeg, fingerprint_40x24, joined_text, matches_terminal_words, prepare_ocr_image,
    HdrStatus, PaddleEngine,
};
use cd_overlay::{sample_test_data, OverlayRenderer, OverlaySnapshot};
#[cfg(not(windows))]
use cd_platform::has_german_umlaut_layout;
use cd_platform::{
    capture_screen, configure_system_shortcuts, cursor_position, is_gamescope,
    is_star_citizen_foreground, is_wayland, list_capture_backends, list_monitors, open_url,
    play_sound, resolve_overlay_monitor, send_notification, set_autostart, spawn_hotkeys,
    spawn_overlay_window, spawn_tray, star_citizen_monitor, vk_char_label, HotkeyHandle,
    MonitorInfo, OverlayWindowConfig, OverlayWindowHandle, PlatformEvent, TrayHandle, TrayState,
};
use chrono::Local;
use image::RgbImage;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver as StdReceiver, Sender as StdSender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc as tokio_mpsc, watch, Mutex as AsyncMutex, Notify};

const MAX_LOG_LINES: usize = 160;
const MAX_MANUAL_SCAN_BACKLOG: usize = 6;
const MAX_LEDGER_EVENTS: usize = 20;
const AUTOSTEP_COOLDOWN: Duration = Duration::from_secs(12);
const TRADE_DEDUP_WINDOW: Duration = Duration::from_secs(15);
const MAX_RECENT_TRADE_DELTAS: usize = 32;
const TELEMETRY_RELAY_MIN_INTERVAL: Duration = Duration::from_millis(1500);
const TELEMETRY_RELAY_HEARTBEAT: Duration = Duration::from_secs(10);
const OLED_IDLE_SECS: u64 = 60;
const OLED_SHIFTS: [(i32, i32); 8] = [
    (0, 0),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
    (0, -1),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScannerStatus {
    Idle,
    Live,
    Reading,
    Waiting,
    Warn,
    Bad,
}

#[derive(Clone)]
pub struct UiSnapshot {
    pub cfg: cd_core::Config,
    pub running: bool,
    pub busy: bool,
    pub status: ScannerStatus,
    pub status_title: String,
    pub status_sub: String,
    pub last_scan_title: String,
    pub last_scan_sub: String,
    pub pending_count: usize,
    pub pair_stale: bool,
    pub ocr_ready: bool,
    pub ocr_error: Option<String>,
    pub log_lines: Vec<String>,
    pub tel_status: cd_core::TelemetryStatus,
    pub tel_state: Option<cd_core::TelemetryState>,
    pub tel_diag: Vec<cd_core::telemetry::TelemetryDiagLine>,
    pub tel_diag_busy: bool,
    pub gamelog_path: Option<String>,
    pub deck_url: Option<String>,
    pub deck_display_url: Option<String>,
    pub deck_port: u16,
    pub deck_active: bool,
    pub ovl_locked: bool,
    pub ovl_test_mode: bool,
    pub ovl_test_kind: u8,
    pub ovl_test_ship: u8,
    pub ovl_backend: String,
    pub monitors: Vec<cd_platform::MonitorInfo>,
    pub shot_backends: Vec<String>,
    pub last_shot_msg: Option<(bool, String)>,
    pub shot_busy: bool,
    pub hotkey_status: String,
    pub update_checking: bool,
    pub update_downloading: bool,
    pub update_err: bool,
    pub update_msg: String,
    pub available_update: Option<cd_core::updater::ReleaseInfo>,
    pub show_news: bool,
    pub news_forced: bool,
    pub is_packaged: bool,
    pub is_wayland: bool,
    pub is_gamescope: bool,
    pub show_window_req: bool,
    pub switch_page_req: Option<usize>,
    pub quit_requested: bool,
}

fn redact_deck_url(url: &str) -> String {
    if let Some(idx) = url.find("#t=") {
        format!("{}#t=<redacted>", &url[..idx])
    } else if let Some(idx) = url.find("?t=") {
        format!("{}?t=<redacted>", &url[..idx])
    } else {
        url.to_string()
    }
}

impl std::fmt::Debug for UiSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let redacted_deck_url = self.deck_url.as_deref().map(redact_deck_url);
        let mut redacted_cfg = self.cfg.clone();
        if !redacted_cfg.tel_pass.is_empty() {
            redacted_cfg.tel_pass = "<redacted>".to_string();
        }
        if !redacted_cfg.code.is_empty() {
            redacted_cfg.code = "<redacted>".to_string();
        }
        f.debug_struct("UiSnapshot")
            .field("cfg", &redacted_cfg)
            .field("running", &self.running)
            .field("busy", &self.busy)
            .field("status", &self.status)
            .field("status_title", &self.status_title)
            .field("status_sub", &self.status_sub)
            .field("last_scan_title", &self.last_scan_title)
            .field("last_scan_sub", &self.last_scan_sub)
            .field("pending_count", &self.pending_count)
            .field("pair_stale", &self.pair_stale)
            .field("ocr_ready", &self.ocr_ready)
            .field("ocr_error", &self.ocr_error)
            .field("log_lines", &self.log_lines)
            .field("tel_status", &self.tel_status)
            .field("tel_state", &self.tel_state)
            .field("tel_diag", &self.tel_diag)
            .field("tel_diag_busy", &self.tel_diag_busy)
            .field("gamelog_path", &self.gamelog_path)
            .field("deck_url", &redacted_deck_url)
            .field("deck_display_url", &self.deck_display_url)
            .field("deck_port", &self.deck_port)
            .field("deck_active", &self.deck_active)
            .field("ovl_locked", &self.ovl_locked)
            .field("ovl_test_mode", &self.ovl_test_mode)
            .field("ovl_test_kind", &self.ovl_test_kind)
            .field("ovl_test_ship", &self.ovl_test_ship)
            .field("ovl_backend", &self.ovl_backend)
            .field("monitors", &self.monitors)
            .field("shot_backends", &self.shot_backends)
            .field("last_shot_msg", &self.last_shot_msg)
            .field("shot_busy", &self.shot_busy)
            .field("hotkey_status", &self.hotkey_status)
            .field("update_checking", &self.update_checking)
            .field("update_downloading", &self.update_downloading)
            .field("update_err", &self.update_err)
            .field("update_msg", &self.update_msg)
            .field("available_update", &self.available_update)
            .field("show_news", &self.show_news)
            .field("news_forced", &self.news_forced)
            .field("is_packaged", &self.is_packaged)
            .field("is_wayland", &self.is_wayland)
            .field("is_gamescope", &self.is_gamescope)
            .field("show_window_req", &self.show_window_req)
            .field("switch_page_req", &self.switch_page_req)
            .field("quit_requested", &self.quit_requested)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeySlot {
    Scan,
    Auto,
    Overlay,
    Lock,
    Peek,
}

#[derive(Clone)]
#[allow(clippy::large_enum_variant, dead_code)]
pub enum UiCommand {
    StartScanner,
    StopScanner,
    ToggleScanner,
    ScanNow { auto: bool },
    SaveConfig(cd_core::Config),
    PatchUrl(String),
    PatchCode(String),
    PatchTelPass(String),
    PatchTelSpeedUnit(String),
    PatchTelSync {
        ship: Option<bool>,
        loc: Option<bool>,
        autostep: Option<bool>,
        contract: Option<bool>,
        session: Option<bool>,
        budget: Option<bool>,
    },
    PatchOverlay {
        zone: Option<String>,
        monitor: Option<String>,
        theme: Option<String>,
        opacity: Option<u8>,
        ship_bar: Option<bool>,
        ghost: Option<bool>,
        autohide: Option<bool>,
        zen: Option<bool>,
        oled: Option<bool>,
        exclude_capture: Option<bool>,
        audio_copilot: Option<bool>,
        save_now: bool,
    },
    PatchAppOption {
        topmost: Option<bool>,
        sounds: Option<bool>,
        notify: Option<bool>,
        autostart: Option<bool>,
        mode: Option<String>,
        interval: Option<u32>,
        shot: Option<String>,
        screen: Option<String>,
        save_now: bool,
    },
    PatchHotkey {
        slot: HotkeySlot,
        combo: String,
        vk: u32,
    },
    SetCapturingKey(bool),
    SetLang(String),
    ToggleTheme,
    ToggleTopmost,
    ToggleCompact,
    SetOverlayOn(bool),
    SetOverlayLocked(bool),
    ToggleOverlayTest { kind: u8 },
    SetOverlayTestKind(u8),
    ResetOverlayPosition,
    SetTelemetryOn(bool),
    RunTelemetryDoctor,
    SetGameLogOn(bool),
    SetGameLogPath(String),
    PickGameLogFolder,
    SetDeckOn(bool),
    SetDeckLan(bool),
    TestScreenshot,
    CheckUpdates,
    InstallUpdate,
    DismissNews,
    ShowNews,
    ConfigureSystemShortcuts,
    OpenWebsite,
    OpenUrl(String),
    ClearShowWindowReq,
    ClearSwitchPageReq,
    Quit,
}

impl std::fmt::Debug for UiCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PatchCode(c) => {
                let r = if c.is_empty() { "" } else { "<redacted>" };
                f.debug_tuple("PatchCode").field(&r).finish()
            }
            Self::PatchTelPass(p) => {
                let r = if p.is_empty() { "" } else { "<redacted>" };
                f.debug_tuple("PatchTelPass").field(&r).finish()
            }
            Self::OpenUrl(u) => {
                let r = redact_deck_url(u);
                f.debug_tuple("OpenUrl").field(&r).finish()
            }
            Self::SaveConfig(cfg) => f.debug_tuple("SaveConfig").field(cfg).finish(),
            Self::StartScanner => f.write_str("StartScanner"),
            Self::StopScanner => f.write_str("StopScanner"),
            Self::ToggleScanner => f.write_str("ToggleScanner"),
            Self::ScanNow { auto } => f.debug_struct("ScanNow").field("auto", auto).finish(),
            Self::PatchUrl(u) => f.debug_tuple("PatchUrl").field(u).finish(),
            Self::PatchTelSpeedUnit(u) => f.debug_tuple("PatchTelSpeedUnit").field(u).finish(),
            Self::PatchTelSync { .. } => f.write_str("PatchTelSync { .. }"),
            Self::PatchOverlay { .. } => f.write_str("PatchOverlay { .. }"),
            Self::PatchAppOption { .. } => f.write_str("PatchAppOption { .. }"),
            Self::PatchHotkey { slot, combo, vk } => f
                .debug_struct("PatchHotkey")
                .field("slot", slot)
                .field("combo", combo)
                .field("vk", vk)
                .finish(),
            Self::SetCapturingKey(v) => f.debug_tuple("SetCapturingKey").field(v).finish(),
            Self::SetLang(v) => f.debug_tuple("SetLang").field(v).finish(),
            Self::ToggleTheme => f.write_str("ToggleTheme"),
            Self::ToggleTopmost => f.write_str("ToggleTopmost"),
            Self::ToggleCompact => f.write_str("ToggleCompact"),
            Self::SetOverlayOn(v) => f.debug_tuple("SetOverlayOn").field(v).finish(),
            Self::SetOverlayLocked(v) => f.debug_tuple("SetOverlayLocked").field(v).finish(),
            Self::ToggleOverlayTest { kind } => f
                .debug_struct("ToggleOverlayTest")
                .field("kind", kind)
                .finish(),
            Self::SetOverlayTestKind(k) => f.debug_tuple("SetOverlayTestKind").field(k).finish(),
            Self::ResetOverlayPosition => f.write_str("ResetOverlayPosition"),
            Self::SetTelemetryOn(v) => f.debug_tuple("SetTelemetryOn").field(v).finish(),
            Self::RunTelemetryDoctor => f.write_str("RunTelemetryDoctor"),
            Self::SetGameLogOn(v) => f.debug_tuple("SetGameLogOn").field(v).finish(),
            Self::SetGameLogPath(p) => f.debug_tuple("SetGameLogPath").field(p).finish(),
            Self::PickGameLogFolder => f.write_str("PickGameLogFolder"),
            Self::SetDeckOn(v) => f.debug_tuple("SetDeckOn").field(v).finish(),
            Self::SetDeckLan(v) => f.debug_tuple("SetDeckLan").field(v).finish(),
            Self::TestScreenshot => f.write_str("TestScreenshot"),
            Self::CheckUpdates => f.write_str("CheckUpdates"),
            Self::InstallUpdate => f.write_str("InstallUpdate"),
            Self::DismissNews => f.write_str("DismissNews"),
            Self::ShowNews => f.write_str("ShowNews"),
            Self::ConfigureSystemShortcuts => f.write_str("ConfigureSystemShortcuts"),
            Self::OpenWebsite => f.write_str("OpenWebsite"),
            Self::ClearShowWindowReq => f.write_str("ClearShowWindowReq"),
            Self::ClearSwitchPageReq => f.write_str("ClearSwitchPageReq"),
            Self::Quit => f.write_str("Quit"),
        }
    }
}

#[derive(Debug, Clone)]
struct LedgerEvent {
    kind: String,
    label: String,
    delta: i64,
    time: String,
    loc: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TradeSource {
    Telemetry,
    GameLog,
}

#[derive(Debug, Clone, Copy)]
struct RecentTradeDelta {
    source: TradeSource,
    delta: i64,
    at: Instant,
}

fn trade_deltas_match(a: i64, b: i64) -> bool {
    if (a > 0) != (b > 0) || a == 0 || b == 0 {
        return false;
    }
    let tol = (a.abs().max(b.abs()) / 500).max(5);
    (a - b).abs() <= tol
}

struct DeckRuntime {
    session_start: Instant,
    runs: u32,
    losses: u32,
    loss_uec: i64,
    trade_delta: i64,
    // Strictly in-memory baseline for delta computation; never serialized or logged.
    last_uec: Option<i64>,
    recent_deltas: VecDeque<RecentTradeDelta>,
    events: VecDeque<LedgerEvent>,
    crash_warn: bool,
    crash_ship: String,
    crash_loc: String,
    was_in_game_with_cargo: bool,
    last_known_ship: String,
    last_known_loc: String,
}

impl std::fmt::Debug for DeckRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let uec_redacted: Option<&str> = self.last_uec.map(|_| "<redacted>");
        f.debug_struct("DeckRuntime")
            .field("session_start", &self.session_start)
            .field("runs", &self.runs)
            .field("losses", &self.losses)
            .field("loss_uec", &self.loss_uec)
            .field("trade_delta", &self.trade_delta)
            .field("last_uec", &uec_redacted)
            .field("events", &self.events)
            .field("crash_warn", &self.crash_warn)
            .field("crash_ship", &self.crash_ship)
            .field("crash_loc", &self.crash_loc)
            .field("was_in_game_with_cargo", &self.was_in_game_with_cargo)
            .field("last_known_ship", &self.last_known_ship)
            .field("last_known_loc", &self.last_known_loc)
            .finish()
    }
}

impl Default for DeckRuntime {
    fn default() -> Self {
        Self {
            session_start: Instant::now(),
            runs: 0,
            losses: 0,
            loss_uec: 0,
            trade_delta: 0,
            last_uec: None,
            recent_deltas: VecDeque::new(),
            events: VecDeque::new(),
            crash_warn: false,
            crash_ship: String::new(),
            crash_loc: String::new(),
            was_in_game_with_cargo: false,
            last_known_ship: String::new(),
            last_known_loc: String::new(),
        }
    }
}

impl DeckRuntime {
    fn push_event(&mut self, ev: LedgerEvent) {
        self.events.push_front(ev);
        while self.events.len() > MAX_LEDGER_EVENTS {
            self.events.pop_back();
        }
    }

    fn prune_recent_deltas(&mut self, now: Instant) {
        while let Some(front) = self.recent_deltas.front() {
            if now.saturating_duration_since(front.at) > TRADE_DEDUP_WINDOW {
                self.recent_deltas.pop_front();
            } else {
                break;
            }
        }
    }

    fn take_matching_delta(&mut self, other_source: TradeSource, delta: i64, now: Instant) -> bool {
        self.prune_recent_deltas(now);
        if let Some(pos) = self
            .recent_deltas
            .iter()
            .position(|e| e.source == other_source && trade_deltas_match(e.delta, delta))
        {
            self.recent_deltas.remove(pos);
            true
        } else {
            false
        }
    }

    fn note_recent_delta(&mut self, source: TradeSource, delta: i64, now: Instant) {
        self.prune_recent_deltas(now);
        self.recent_deltas.push_back(RecentTradeDelta { source, delta, at: now });
        while self.recent_deltas.len() > MAX_RECENT_TRADE_DELTAS {
            self.recent_deltas.pop_front();
        }
    }

    fn record_telemetry_uec(&mut self, uec: Option<i64>, loc: &str, sys: &str, time_hm: &str) {
        self.record_telemetry_uec_at(uec, loc, sys, time_hm, Instant::now());
    }

    fn record_telemetry_uec_at(
        &mut self,
        uec: Option<i64>,
        loc: &str,
        sys: &str,
        time_hm: &str,
        now: Instant,
    ) {
        // Ignore zero/negative transient frames so spawn or loading glitches never emit fake -wallet/+wallet deltas.
        let Some(u) = uec.filter(|&v| v > 0) else {
            return;
        };
        if let Some(prev) = self.last_uec {
            let delta = u.saturating_sub(prev);
            if delta.abs() >= 500 && !self.take_matching_delta(TradeSource::GameLog, delta, now) {
                if delta > 0 {
                    self.runs = self.runs.saturating_add(1);
                }
                self.trade_delta = self.trade_delta.saturating_add(delta);
                let label = if loc.trim().is_empty() {
                    "Transaction".to_string()
                } else {
                    loc.trim().to_string()
                };
                self.push_event(LedgerEvent {
                    kind: if delta > 0 { "trade" } else { "cost" }.to_string(),
                    label,
                    delta,
                    time: time_hm.to_string(),
                    loc: sys.trim().to_string(),
                });
                self.note_recent_delta(TradeSource::Telemetry, delta, now);
            }
        }
        self.last_uec = Some(u);
    }

    fn record_gamelog_trade(
        &mut self,
        kind: &str,
        shop: &str,
        loc: &str,
        delta: i64,
        time_hm: &str,
    ) {
        self.record_gamelog_trade_at(kind, shop, loc, delta, time_hm, Instant::now());
    }

    fn record_gamelog_trade_at(
        &mut self,
        kind: &str,
        shop: &str,
        loc: &str,
        delta: i64,
        time_hm: &str,
        now: Instant,
    ) {
        if delta.abs() >= 500 && self.take_matching_delta(TradeSource::Telemetry, delta, now) {
            // Enrich the already-recorded telemetry ledger entry in-place without double-counting.
            if let Some(ev) = self.events.iter_mut().find(|ev| {
                (ev.kind == "trade" || ev.kind == "cost") && trade_deltas_match(ev.delta, delta)
            }) {
                ev.kind = kind.to_string();
                if !shop.trim().is_empty() {
                    ev.label = shop.to_string();
                }
                if !loc.trim().is_empty() {
                    ev.loc = loc.to_string();
                }
            }
            return;
        }
        if kind.eq_ignore_ascii_case("sell") {
            self.runs = self.runs.saturating_add(1);
        }
        self.trade_delta = self.trade_delta.saturating_add(delta);
        self.push_event(LedgerEvent {
            kind: kind.to_string(),
            label: shop.to_string(),
            delta,
            time: time_hm.to_string(),
            loc: loc.to_string(),
        });
        if delta.abs() >= 500 {
            self.note_recent_delta(TradeSource::GameLog, delta, now);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LiveDataUpdate {
    DroppedStale,
    Unchanged,
    Updated,
    RouteChanged { new_aid: String },
    StepRewound { aid: String, new_step: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TelVisKey {
    in_game: bool,
    in_menu: bool,
    in_combat: bool,
    in_ship: bool,
    is_pilot: bool,
    phase: String,
    in_atmo: bool,
    ship: String,
    system: String,
    loc: String,
    loc_path: Vec<String>,
    armistice: bool,
    landed: Option<bool>,
    doors_open: Option<bool>,
    doors_locked: Option<bool>,
    gear: i32,
    vtol: Option<bool>,
    cruise: Option<bool>,
    engines_on: Option<bool>,
    shields_on: Option<bool>,
    weapons_on: Option<bool>,
    master_mode: String,
    prox_warn: bool,
    hit: bool,
    misl: bool,
    speed_q: Option<i32>,
    alt_q: Option<i32>,
    radar_alt_q: Option<i32>,
    h2_pct: Option<i32>,
    qt_pct: Option<i32>,
    boost_pct: Option<i32>,
    decoy: Option<i32>,
    noise: Option<i32>,
    health_pct: Option<i32>,
    shield_pct: Option<i32>,
    shield_faces: Vec<i32>,
    o2_pct: Option<i32>,
    ext_temp: Option<i32>,
    breathable: Option<bool>,
    grav_q: Option<i32>,
    rad_q: Option<i32>,
    server_fps_q: Option<i32>,
    server_health: String,
    qt_state: String,
    qt_spool_q: i32,
    qt_dest: String,
    qt_eta_q: Option<i32>,
    qt_dist_q: Option<i64>,
    session_profit: Option<i64>,
    contract: Option<TelemetryContract>,
}

impl TelVisKey {
    fn from_tel(t: &TelemetryState) -> Self {
        Self {
            in_game: t.in_game,
            in_menu: t.in_menu,
            in_combat: t.in_combat,
            in_ship: t.in_ship,
            is_pilot: t.is_pilot,
            phase: t.phase.clone(),
            in_atmo: t.in_atmo,
            ship: t.ship.clone(),
            system: t.system.clone(),
            loc: t.loc.clone(),
            loc_path: t.loc_path.clone(),
            armistice: t.armistice,
            landed: t.landed,
            doors_open: t.doors_open,
            doors_locked: t.doors_locked,
            gear: t.gear,
            vtol: t.vtol,
            cruise: t.cruise,
            engines_on: t.engines_on,
            shields_on: t.shields_on,
            weapons_on: t.weapons_on,
            master_mode: t.master_mode.clone(),
            prox_warn: t.prox_warn,
            hit: t.hit,
            misl: t.misl,
            speed_q: quantize_opt_f32(t.speed_ms, 4.0),
            alt_q: quantize_opt_f32(t.alt_m, 1.0),
            radar_alt_q: quantize_opt_f32(t.radar_alt_m, 1.0),
            h2_pct: t.h2_pct,
            qt_pct: t.qt_pct,
            boost_pct: t.boost_pct,
            decoy: t.decoy,
            noise: t.noise,
            health_pct: t.health_pct,
            shield_pct: t.shield_pct,
            shield_faces: t.shield_faces.clone(),
            o2_pct: t.o2_pct,
            ext_temp: t.ext_temp,
            breathable: t.breathable,
            grav_q: quantize_opt_f32(t.grav, 100.0),
            rad_q: quantize_opt_f32(t.rad_rate, 10.0),
            server_fps_q: quantize_opt_f32(t.server_fps, 1.0),
            server_health: t.server_health.clone(),
            qt_state: t.qt_state.clone(),
            qt_spool_q: if t.qt_spool.is_finite() {
                (t.qt_spool * 100.0).round() as i32
            } else {
                0
            },
            qt_dest: t.qt_dest.clone(),
            qt_eta_q: quantize_opt_f32(t.qt_eta, 1.0),
            qt_dist_q: t.qt_dist_m.map(quantize_dist_m),
            session_profit: t.session_profit,
            contract: t.contract.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TelIdleKey {
    in_game: bool,
    in_menu: bool,
    in_combat: bool,
    in_ship: bool,
    phase: String,
    ship: String,
    system: String,
    loc: String,
    landed: Option<bool>,
    doors_open: Option<bool>,
    doors_locked: Option<bool>,
    vtol: Option<bool>,
    cruise: Option<bool>,
    engines_on: Option<bool>,
    shields_on: Option<bool>,
    weapons_on: Option<bool>,
    master_mode: String,
    prox_warn: bool,
    hit: bool,
    misl: bool,
    qt_state: String,
    qt_dest: String,
    server_health: String,
    session_profit: Option<i64>,
    contract: Option<TelemetryContract>,
}

impl TelIdleKey {
    fn from_tel(t: &TelemetryState) -> Self {
        Self {
            in_game: t.in_game,
            in_menu: t.in_menu,
            in_combat: t.in_combat,
            in_ship: t.in_ship,
            phase: t.phase.clone(),
            ship: t.ship.clone(),
            system: t.system.clone(),
            loc: t.loc.clone(),
            landed: t.landed,
            doors_open: t.doors_open,
            doors_locked: t.doors_locked,
            vtol: t.vtol,
            cruise: t.cruise,
            engines_on: t.engines_on,
            shields_on: t.shields_on,
            weapons_on: t.weapons_on,
            master_mode: t.master_mode.clone(),
            prox_warn: t.prox_warn,
            hit: t.hit,
            misl: t.misl,
            qt_state: t.qt_state.clone(),
            qt_dest: t.qt_dest.clone(),
            server_health: t.server_health.clone(),
            session_profit: t.session_profit,
            contract: t.contract.clone(),
        }
    }
}

fn quantize_opt_f32(v: Option<f32>, scale: f32) -> Option<i32> {
    v.filter(|x| x.is_finite())
        .map(|x| (x * scale).round().clamp(i32::MIN as f32, i32::MAX as f32) as i32)
}

fn quantize_dist_m(d: f64) -> i64 {
    if !d.is_finite() || d <= 0.0 {
        return 0;
    }
    if d >= 1_000_000_000.0 {
        (d / 10_000_000.0).round() as i64
    } else if d >= 1_000_000.0 {
        (d / 100_000.0).round() as i64
    } else if d >= 10_000.0 {
        (d / 1_000.0).round() as i64
    } else if d >= 1_000.0 {
        (d / 100.0).round() as i64
    } else {
        (d / 10.0).round() as i64
    }
}

fn extract_route_meta(data: &Value) -> (String, usize, i64) {
    let rev = data.get("rev").and_then(Value::as_i64).unwrap_or(0);
    let act = data.get("active").and_then(Value::as_object);
    let aid = act
        .and_then(|a| a.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let step = act
        .and_then(|a| a.get("step"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    (aid, step, rev)
}

#[derive(Debug)]
struct OverlayRuntime {
    live_data: Value,
    cm_rev: u64,
    last_cm_sig: String,
    last_rev: i64,
    route_gen: u64,
    peeking: bool,
    picker: bool,
    picker_sel: usize,
    was_locked_before_picker: bool,
    grid_override: Option<bool>,
    last_want_grid: bool,
    grid_manual: bool,
    grid_stage: usize,
    grid_stage_manual: bool,
    grid_cam: u8,
    note: Option<String>,
    note_until: Option<Instant>,
    replan_waiting: bool,
    replan_ack_rev: Option<i64>,
    offline_noted: bool,
    ghost_mul: f64,
    oled_dim: bool,
    oled_shift: (i32, i32),
    oled_step: usize,
    last_activity: Instant,
    grid_hold_until: Option<Instant>,
    sc_focused: Option<bool>,
    sc_monitor: Option<String>,
    dirty_gen: u64,
    rendered_gen: u64,
    visible: bool,
    last_global_alpha: u8,
    last_auto_step_at: Option<Instant>,
    last_auto_step_key: String,
    autostep_done: HashSet<(String, usize)>,
    autostep_in_flight: Option<(String, usize)>,
}

impl Default for OverlayRuntime {
    fn default() -> Self {
        Self {
            live_data: Value::Null,
            cm_rev: 0,
            last_cm_sig: String::new(),
            last_rev: 0,
            route_gen: 0,
            peeking: false,
            picker: false,
            picker_sel: 0,
            was_locked_before_picker: false,
            grid_override: None,
            last_want_grid: false,
            grid_manual: false,
            grid_stage: 0,
            grid_stage_manual: false,
            grid_cam: 0,
            note: None,
            note_until: None,
            replan_waiting: false,
            replan_ack_rev: None,
            offline_noted: false,
            ghost_mul: 1.0,
            oled_dim: false,
            oled_shift: (0, 0),
            oled_step: 0,
            last_activity: Instant::now(),
            grid_hold_until: None,
            sc_focused: None,
            sc_monitor: None,
            dirty_gen: 1,
            rendered_gen: 0,
            visible: false,
            last_global_alpha: 255,
            last_auto_step_at: None,
            last_auto_step_key: String::new(),
            autostep_done: HashSet::new(),
            autostep_in_flight: None,
        }
    }
}

impl OverlayRuntime {
    fn is_dirty(&self) -> bool {
        self.dirty_gen != self.rendered_gen
    }

    fn mark_dirty_local(&mut self) {
        self.dirty_gen = self.dirty_gen.wrapping_add(1);
        if self.dirty_gen == self.rendered_gen {
            self.dirty_gen = self.dirty_gen.wrapping_add(1);
        }
    }

    fn mark_dirty(&mut self, notify: &Notify) {
        self.mark_dirty_local();
        notify.notify_one();
    }

    fn clear_oled_idle(&mut self) -> bool {
        let changed = self.oled_dim || self.oled_shift != (0, 0) || self.oled_step != 0;
        self.oled_dim = false;
        self.oled_shift = (0, 0);
        self.oled_step = 0;
        changed
    }

    fn record_activity(&mut self) {
        self.last_activity = Instant::now();
        self.clear_oled_idle();
    }

    fn mark_activity(&mut self, notify: &Notify) {
        self.record_activity();
        self.mark_dirty(notify);
    }

    fn set_note(&mut self, text: impl Into<String>, secs: u64, notify: &Notify) {
        self.offline_noted = false;
        self.note = Some(text.into());
        self.note_until = Some(Instant::now() + Duration::from_secs(secs));
        self.mark_activity(notify);
    }

    fn clear_note(&mut self, notify: &Notify) {
        if self.note.take().is_some() || self.note_until.take().is_some() {
            self.replan_waiting = false;
            self.replan_ack_rev = None;
            self.offline_noted = false;
            self.mark_dirty(notify);
        }
    }

    fn active_note(&mut self) -> Option<String> {
        if let Some(until) = self.note_until {
            if Instant::now() >= until {
                self.note = None;
                self.note_until = None;
                self.replan_waiting = false;
                self.replan_ack_rev = None;
                self.offline_noted = false;
                self.mark_dirty_local();
            }
        }
        self.note.clone()
    }

    fn check_grid_hold_active(&mut self) -> bool {
        if let Some(until) = self.grid_hold_until {
            if Instant::now() >= until {
                self.grid_hold_until = None;
                self.mark_dirty_local();
                return false;
            }
            return true;
        }
        false
    }

    fn update_live_data(&mut self, data: Value, notify: &Notify) -> LiveDataUpdate {
        let (old_aid, old_step, _) = extract_route_meta(&self.live_data);
        let (new_aid, new_step, new_rev) = extract_route_meta(&data);
        let route_changed = new_aid != old_aid;

        // Pair-level rev is monotonic across route switches; drop stale polls even if active id differs.
        if new_rev > 0 && self.last_rev > 0 && new_rev < self.last_rev {
            return LiveDataUpdate::DroppedStale;
        }

        let mut cleared_replan = false;
        if self.replan_waiting {
            let threshold = self.replan_ack_rev.unwrap_or(self.last_rev);
            if route_changed || (new_rev > 0 && new_rev > threshold) {
                self.replan_waiting = false;
                self.replan_ack_rev = None;
                self.note = None;
                self.note_until = None;
                cleared_replan = true;
            }
        }
        if new_rev > self.last_rev {
            self.last_rev = new_rev;
        }

        let cm_sig = cargo_map_signature(&data);
        if cm_sig != self.last_cm_sig {
            self.last_cm_sig = cm_sig;
            self.cm_rev = self.cm_rev.wrapping_add(1);
            self.grid_stage_manual = false;
        }

        let mut outcome = LiveDataUpdate::Unchanged;
        if route_changed {
            self.grid_stage = 0;
            self.grid_stage_manual = false;
            self.grid_override = None;
            self.grid_manual = false;
            self.autostep_done.clear();
            self.autostep_in_flight = None;
            self.last_auto_step_key.clear();
            self.last_auto_step_at = None;
            self.route_gen = self.route_gen.wrapping_add(1);
            outcome = LiveDataUpdate::RouteChanged {
                new_aid: new_aid.clone(),
            };
        } else if new_step != old_step {
            self.grid_override = None;
            self.grid_manual = false;
            if new_step < old_step {
                self.last_auto_step_key.clear();
                self.last_auto_step_at = None;
                self.autostep_done
                    .retain(|(aid, st)| !(aid == &new_aid && *st >= new_step));
                if self
                    .autostep_in_flight
                    .as_ref()
                    .is_some_and(|(aid, st)| aid == &new_aid && *st >= new_step)
                {
                    self.autostep_in_flight = None;
                }
                outcome = LiveDataUpdate::StepRewound {
                    aid: new_aid,
                    new_step,
                };
            }
        }

        if self.live_data != data || cleared_replan || outcome != LiveDataUpdate::Unchanged {
            self.live_data = data;
            self.mark_activity(notify);
            if outcome == LiveDataUpdate::Unchanged {
                outcome = LiveDataUpdate::Updated;
            }
        }
        outcome
    }
}

struct SharedState {
    cfg: Config,
    running: bool,
    busy: bool,
    status: ScannerStatus,
    status_title: String,
    status_sub: String,
    last_scan_title: String,
    last_scan_sub: String,
    pending_count: usize,
    pair_stale: bool,
    ocr_ready: bool,
    ocr_error: Option<String>,
    log_lines: VecDeque<String>,
    tel_status: TelemetryStatus,
    tel_state: Option<TelemetryState>,
    tel_diag: Vec<TelemetryDiagLine>,
    tel_diag_busy: bool,
    gamelog_path: Option<String>,
    deck_url: Option<String>,
    deck_display_url: Option<String>,
    deck_bound_port: Option<u16>,
    deck_active: bool,
    ovl_locked: bool,
    ovl_test_mode: bool,
    ovl_test_kind: u8,
    ovl_test_ship: u8,
    ovl_backend: String,
    monitors: Vec<MonitorInfo>,
    shot_backends: Vec<String>,
    last_shot_msg: Option<(bool, String)>,
    shot_busy: bool,
    raw_hotkey_status: String,
    hotkey_status: String,
    capturing_key: bool,
    update_checking: bool,
    update_downloading: bool,
    update_err: bool,
    update_msg: String,
    available_update: Option<ReleaseInfo>,
    show_news: bool,
    news_forced: bool,
    offline_demo: bool,
    is_packaged: bool,
    is_wayland: bool,
    is_gamescope: bool,
    show_window_req: bool,
    switch_page_req: Option<usize>,
    quit_requested: bool,
    wayland_topmost_noted: bool,
    gamelog_pick_busy: bool,
    last_print: Option<Vec<u8>>,
    #[cfg(test)]
    config_path_override: Option<PathBuf>,
}

impl SharedState {
    fn snapshot(&self) -> UiSnapshot {
        UiSnapshot {
            cfg: self.cfg.clone(),
            running: self.running,
            busy: self.busy,
            status: self.status,
            status_title: self.status_title.clone(),
            status_sub: self.status_sub.clone(),
            last_scan_title: self.last_scan_title.clone(),
            last_scan_sub: self.last_scan_sub.clone(),
            pending_count: self.pending_count,
            pair_stale: self.pair_stale,
            ocr_ready: self.ocr_ready,
            ocr_error: self.ocr_error.clone(),
            log_lines: self.log_lines.iter().cloned().collect(),
            tel_status: self.tel_status,
            tel_state: self.tel_state.clone(),
            tel_diag: self.tel_diag.clone(),
            tel_diag_busy: self.tel_diag_busy,
            gamelog_path: self.gamelog_path.clone(),
            deck_url: self.deck_url.clone(),
            deck_display_url: self.deck_display_url.clone(),
            deck_port: self.deck_bound_port.unwrap_or(self.cfg.deck_port),
            deck_active: self.deck_active,
            ovl_locked: self.ovl_locked,
            ovl_test_mode: self.ovl_test_mode,
            ovl_test_kind: self.ovl_test_kind,
            ovl_test_ship: self.ovl_test_ship,
            ovl_backend: self.ovl_backend.clone(),
            monitors: self.monitors.clone(),
            shot_backends: self.shot_backends.clone(),
            last_shot_msg: self.last_shot_msg.clone(),
            shot_busy: self.shot_busy,
            hotkey_status: self.hotkey_status.clone(),
            update_checking: self.update_checking,
            update_downloading: self.update_downloading,
            update_err: self.update_err,
            update_msg: self.update_msg.clone(),
            available_update: self.available_update.clone(),
            show_news: self.show_news,
            news_forced: self.news_forced,
            is_packaged: self.is_packaged,
            is_wayland: self.is_wayland,
            is_gamescope: self.is_gamescope,
            show_window_req: self.show_window_req,
            switch_page_req: self.switch_page_req,
            quit_requested: self.quit_requested,
        }
    }

    fn save_cfg(&mut self) {
        if self.offline_demo {
            return;
        }
        let lang = self.cfg.effective_lang();
        #[cfg(test)]
        let res = match self.config_path_override.as_deref() {
            Some(path) => self.cfg.save_to(path),
            None => self.cfg.save(),
        };
        #[cfg(not(test))]
        let res = self.cfg.save();
        if let Err(e) = res {
            self.push_log(tf(lang, "save_fail", &[&e.to_string()]));
        }
    }

    fn set_raw_hotkey_status(&mut self, raw: String) -> bool {
        if self.raw_hotkey_status == raw {
            return false;
        }
        let lang = self.cfg.effective_lang();
        self.raw_hotkey_status = raw;
        self.hotkey_status = localize_hotkey_status(&self.raw_hotkey_status, lang);
        true
    }

    fn push_log(&mut self, msg: impl AsRef<str>) {
        let now = Local::now().format("%H:%M:%S");
        let line = format!("{now}  {}", msg.as_ref());
        self.log_lines.push_front(line);
        while self.log_lines.len() > MAX_LOG_LINES {
            self.log_lines.pop_back();
        }
    }

    fn refresh_localized_texts(&mut self) {
        let lang = self.cfg.effective_lang();
        if is_last_none(&self.last_scan_title) {
            self.last_scan_title = t_or(lang, "last_none").to_string();
        }
        if is_last_look_msg(&self.last_scan_sub) {
            self.last_scan_sub = t_or(lang, "last_look").to_string();
        }
        if self.is_packaged {
            self.update_msg = t_or(lang, "upd_store").to_string();
        } else if self.update_checking {
            self.update_msg = t_or(lang, "upd_checking").to_string();
        } else if self.update_downloading {
            if is_upd_inst_msg(&self.update_msg) {
                self.update_msg = t_or(lang, "upd_inst").to_string();
            } else if let Some(ref rel) = self.available_update {
                self.update_msg = format_update_downloading_msg(lang, &rel.version);
            } else {
                self.update_msg = t_or(lang, "upd_inst").to_string();
            }
        } else if self.update_err && is_upd_err_msg(&self.update_msg) {
            self.update_msg = t_or(lang, "upd_err").to_string();
        } else if self.available_update.is_some() {
            if !self.update_err {
                self.update_msg.clear();
            }
        } else if is_upd_none_msg(&self.update_msg) {
            self.update_msg = tf(lang, "upd_none", &[APP_VERSION]);
        } else if is_upd_err_msg(&self.update_msg) {
            self.update_msg = t_or(lang, "upd_err").to_string();
        }
        self.hotkey_status = localize_hotkey_status(&self.raw_hotkey_status, lang);
        self.refresh_status_texts();
    }

    fn refresh_status_texts(&mut self) {
        let lang = self.cfg.effective_lang();
        if self.busy {
            self.status = ScannerStatus::Reading;
            self.status_title = t_or(lang, "reading").to_string();
            self.status_sub = if self.running {
                if cfg!(windows) && self.cfg.mode == "auto" {
                    tf(lang, "run_auto_sub", &[&self.cfg.interval.to_string()])
                } else {
                    format_hotkey_sub(&self.cfg, lang)
                }
            } else {
                t_or(lang, "busy").to_string()
            };
            return;
        }
        if self.pair_stale {
            self.status = ScannerStatus::Warn;
            self.status_title = t_or(lang, "pair_stale").to_string();
            self.status_sub = t_or(lang, "pair_stale_ovl").to_string();
            return;
        }
        if !self.cfg.is_valid_code() {
            self.status = ScannerStatus::Idle;
            self.status_title = t_or(lang, "stopped").to_string();
            self.status_sub = t_or(lang, "hero_need_code").to_string();
            return;
        }
        if self.pending_count > 0 && !self.running {
            self.status = ScannerStatus::Waiting;
            self.status_title = if self.pending_count == 1 {
                t_or(lang, "q_title1").to_string()
            } else {
                tf(lang, "q_title", &[&self.pending_count.to_string()])
            };
            self.status_sub = t_or(lang, "q_sub").to_string();
            return;
        }
        if self.running {
            if self.pending_count > 0 {
                self.status = ScannerStatus::Waiting;
                self.status_title = if self.pending_count == 1 {
                    t_or(lang, "q_title1").to_string()
                } else {
                    tf(lang, "q_title", &[&self.pending_count.to_string()])
                };
                self.status_sub = t_or(lang, "q_sub").to_string();
            } else if cfg!(windows) && self.cfg.mode == "auto" {
                self.status = ScannerStatus::Live;
                self.status_title = t_or(lang, "run_auto").to_string();
                self.status_sub = tf(lang, "run_auto_sub", &[&self.cfg.interval.to_string()]);
            } else {
                self.status = ScannerStatus::Live;
                self.status_title = t_or(lang, "run_hot").to_string();
                self.status_sub = format_hotkey_sub(&self.cfg, lang);
            }
        } else {
            self.status = ScannerStatus::Idle;
            self.status_title = t_or(lang, "stopped").to_string();
            self.status_sub = t_or(lang, "stopped_sub").to_string();
        }
    }

    fn tray_state(&self) -> TrayState {
        TrayState {
            auto_mode: cfg!(windows) && self.cfg.mode == "auto",
            topmost: self.cfg.topmost,
            compact: self.cfg.compact,
            overlay_on: self.cfg.overlay,
            overlay_locked: self.ovl_locked,
            lang: self.cfg.effective_lang(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ScanTelemetry {
    loc: String,
    loc_path: Vec<String>,
    system: String,
    in_game: bool,
    ts: i64,
}

fn snapshot_scan_telemetry(
    tel: Option<&TelemetryState>,
    captured_at_ms: i64,
) -> Option<ScanTelemetry> {
    let t = tel?;
    if !t.in_game || t.in_menu {
        // Explicit inGame=false prevents server-side fallback to a stale cached telemetry location.
        return Some(ScanTelemetry {
            loc: String::new(),
            loc_path: Vec::new(),
            system: String::new(),
            in_game: false,
            ts: captured_at_ms,
        });
    }
    let loc = t.loc.trim().to_string();
    let system = t.system.trim().to_string();
    if loc.is_empty() && system.is_empty() {
        return None;
    }
    let loc_path: Vec<String> = t
        .loc_path
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .take(6)
        .collect();
    Some(ScanTelemetry {
        loc,
        loc_path,
        system,
        in_game: true,
        ts: captured_at_ms,
    })
}

fn snapshot_trade_telemetry(tel: Option<&TelemetryState>) -> Option<Value> {
    let t = tel?;
    if !t.in_game || t.in_menu {
        return Some(json!({ "inGame": false }));
    }
    let loc = t.loc.trim();
    let system = t.system.trim();
    if loc.is_empty() && system.is_empty() {
        return None;
    }
    let loc_path: Vec<&str> = t
        .loc_path
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .take(6)
        .collect();
    Some(json!({
        "loc": loc,
        "locPath": loc_path,
        "system": system,
        "inGame": true,
    }))
}

struct ScanJob {
    auto: bool,
    image: Option<RgbImage>,
    captured_at_ms: i64,
    tel: Option<ScanTelemetry>,
}

#[derive(Default)]
struct ScanBacklog {
    busy: bool,
    manual: VecDeque<ScanJob>,
    in_flight_manual: usize,
    auto_pending: bool,
}

impl ScanBacklog {
    /// Reserves a slot for an in-flight manual capture before calling `capture_screen`
    /// so rapid key presses cannot bypass the strict cap of 6 items.
    fn try_reserve_manual(&mut self) -> Result<bool, ()> {
        if self.manual.len() + self.in_flight_manual >= MAX_MANUAL_SCAN_BACKLOG {
            return Err(());
        }
        self.in_flight_manual += 1;
        Ok(self.busy)
    }

    fn release_manual_reservation(&mut self) {
        self.in_flight_manual = self.in_flight_manual.saturating_sub(1);
    }

    fn commit_reserved_manual(
        &mut self,
        image: Option<RgbImage>,
        captured_at_ms: i64,
        tel: Option<ScanTelemetry>,
    ) -> (usize, bool) {
        self.in_flight_manual = self.in_flight_manual.saturating_sub(1);
        self.manual.push_back(ScanJob {
            auto: false,
            image,
            captured_at_ms,
            tel,
        });
        (self.manual.len(), self.busy)
    }

    /// Queues a manual scan job respecting the strict cap of 6 items.
    /// Returns `Ok(waiting_count)` if accepted, or `Err(())` if full.
    #[cfg(test)]
    fn push_manual(&mut self, image: Option<RgbImage>, captured_at_ms: i64) -> Result<usize, ()> {
        if self.manual.len() + self.in_flight_manual >= MAX_MANUAL_SCAN_BACKLOG {
            return Err(());
        }
        self.manual.push_back(ScanJob {
            auto: false,
            image,
            captured_at_ms,
            tel: None,
        });
        Ok(self.manual.len())
    }

    /// Queues a single auto-scan trigger ONLY when completely idle (never queued behind work).
    fn push_auto(&mut self) -> bool {
        if self.busy || !self.manual.is_empty() || self.in_flight_manual > 0 || self.auto_pending {
            return false;
        }
        self.auto_pending = true;
        true
    }

    fn pop_next(&mut self) -> Option<ScanJob> {
        if let Some(job) = self.manual.pop_front() {
            self.busy = true;
            return Some(job);
        }
        if self.auto_pending {
            self.auto_pending = false;
            self.busy = true;
            return Some(ScanJob {
                auto: true,
                image: None,
                captured_at_ms: 0,
                tel: None,
            });
        }
        self.busy = false;
        None
    }

    fn mark_idle_if_empty(&mut self) -> bool {
        if self.manual.is_empty() && !self.auto_pending {
            self.busy = false;
            true
        } else {
            false
        }
    }
}

/// Ensures reserved manual scan slots are always released on capture error or task cancellation.
struct ManualReservationGuard {
    backlog: Arc<Mutex<ScanBacklog>>,
    armed: bool,
}

impl ManualReservationGuard {
    fn new(backlog: Arc<Mutex<ScanBacklog>>) -> Self {
        Self {
            backlog,
            armed: true,
        }
    }

    fn commit(
        mut self,
        image: Option<RgbImage>,
        captured_at_ms: i64,
        tel: Option<ScanTelemetry>,
    ) -> (usize, bool) {
        self.armed = false;
        let mut bl = self.backlog.lock().unwrap_or_else(|e| e.into_inner());
        bl.commit_reserved_manual(image, captured_at_ms, tel)
    }
}

impl Drop for ManualReservationGuard {
    fn drop(&mut self) {
        if self.armed {
            let mut bl = self.backlog.lock().unwrap_or_else(|e| e.into_inner());
            bl.release_manual_reservation();
        }
    }
}

#[derive(Debug, Default)]
struct CopilotState {
    prev_ramp_open: bool,
    qt10_latched: bool,
    prev_fuel_low: bool,
    prev_srv_bad: bool,
    last_chime: HashMap<SoundKind, Instant>,
}

impl CopilotState {
    fn reset(&mut self) {
        self.prev_ramp_open = false;
        self.qt10_latched = false;
        self.prev_fuel_low = false;
        self.prev_srv_bad = false;
    }

    fn evaluate(&mut self, tel: &TelemetryState, now: Instant) -> Vec<SoundKind> {
        // Strictly muted in combat, menus, or outside the game.
        if !tel.in_game || tel.in_menu || tel.in_combat {
            self.qt10_latched = false;
            return Vec::new();
        }
        let mut out = Vec::new();

        let ramp_open_flying = tel.in_ship
            && tel.is_pilot
            && tel.doors_open == Some(true)
            && tel.landed == Some(false)
            && tel.speed_ms.unwrap_or(0.0) > 15.0;
        if ramp_open_flying && !self.prev_ramp_open && self.can_chime(SoundKind::Ramp, now, 20) {
            out.push(SoundKind::Ramp);
        }
        self.prev_ramp_open = ramp_open_flying;

        if tel.phase != "qt" || !tel.is_pilot {
            self.qt10_latched = false;
        } else if !self.qt10_latched
            && tel.qt_eta.is_some_and(|e| (1.0..=10.0).contains(&e))
        {
            if self.can_chime(SoundKind::Qt10, now, 30) {
                out.push(SoundKind::Qt10);
            }
            self.qt10_latched = true;
        }

        let fuel_low = tel.in_ship
            && tel.is_pilot
            && (tel.h2_pct.is_some_and(|v| v < 18) || tel.qt_pct.is_some_and(|v| v < 15));
        if fuel_low && !self.prev_fuel_low && self.can_chime(SoundKind::Fuel, now, 45) {
            out.push(SoundKind::Fuel);
        }
        self.prev_fuel_low = fuel_low;

        let srv_bad = tel.server_health == "red";
        if srv_bad && !self.prev_srv_bad && self.can_chime(SoundKind::SrvBad, now, 45) {
            out.push(SoundKind::SrvBad);
        }
        self.prev_srv_bad = srv_bad;

        out
    }

    fn can_chime(&mut self, kind: SoundKind, now: Instant, cooldown_secs: u64) -> bool {
        let ok = self
            .last_chime
            .get(&kind)
            .is_none_or(|prev| now.saturating_duration_since(*prev) >= Duration::from_secs(cooldown_secs));
        if ok {
            self.last_chime.insert(kind, now);
        }
        ok
    }
}

struct AtomicFlagGuard(Arc<AtomicBool>);

impl Drop for AtomicFlagGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn try_acquire_flag(flag: &Arc<AtomicBool>) -> Option<AtomicFlagGuard> {
    flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .ok()
        .map(|_| AtomicFlagGuard(Arc::clone(flag)))
}

struct DeckHolder {
    handle: Option<DeckServerHandle>,
    lan: bool,
    port: u16,
}

#[derive(Clone)]
struct AppContext {
    shared: Arc<Mutex<SharedState>>,
    ovl_rt: Arc<Mutex<OverlayRuntime>>,
    deck_rt: Arc<Mutex<DeckRuntime>>,
    deck_holder: Arc<AsyncMutex<DeckHolder>>,
    auto_load: Arc<Mutex<Arc<AutoLoadCache>>>,
    visit_tracker: Arc<Mutex<StopVisitTracker>>,
    deck_leg_track: Arc<Mutex<LegProgressTracker>>,
    pending_queue: Arc<AsyncMutex<PendingQueue>>,
    flush_lock: Arc<AsyncMutex<()>>,
    pair_gen: Arc<AtomicU64>,
    stale_probe_in_flight: Arc<AtomicBool>,
    stale_probe_resume_scan: Arc<AtomicBool>,
    headless_wake: Arc<(Mutex<()>, Condvar)>,
    gamelog_watcher: Arc<Mutex<Option<GameLogWatcher>>>,
    capture_lock: Arc<AsyncMutex<()>>,
    scan_backlog: Arc<Mutex<ScanBacklog>>,
    scan_notify: Arc<Notify>,
    flush_notify: Arc<Notify>,
    ovl_poll_notify: Arc<Notify>,
    ovl_render_notify: Arc<Notify>,
    glog_rescan_notify: Arc<Notify>,
    paddle: Arc<PaddleEngine>,
    sync: SyncClient,
    tel_client: Arc<TelemetryClient>,
    tray: Arc<TrayHandle>,
    hotkeys: Arc<HotkeyHandle>,
    overlay_win: Arc<OverlayWindowHandle>,
    egui_ctx: Arc<Mutex<Option<egui::Context>>>,
    cmd_tx: tokio_mpsc::UnboundedSender<UiCommand>,
    shutdown_tx: watch::Sender<bool>,
}

impl AppContext {
    fn lock_shared(&self) -> MutexGuard<'_, SharedState> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock_ovl(&self) -> MutexGuard<'_, OverlayRuntime> {
        self.ovl_rt.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock_deck_rt(&self) -> MutexGuard<'_, DeckRuntime> {
        self.deck_rt.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn snapshot_auto_load(&self) -> Arc<AutoLoadCache> {
        Arc::clone(&self.auto_load.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn replace_auto_load(&self, next: AutoLoadCache) {
        *self.auto_load.lock().unwrap_or_else(|e| e.into_inner()) = Arc::new(next);
    }

    fn lock_visit(&self) -> MutexGuard<'_, StopVisitTracker> {
        self.visit_tracker.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn request_ui_repaint(&self) {
        let ctx_opt = self
            .egui_ctx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(ctx) = ctx_opt {
            ctx.request_repaint();
        }
    }

    fn notify_headless_wake(&self) {
        let (lock, cvar) = &*self.headless_wake;
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        cvar.notify_all();
    }

    /// Advances `pair_gen` and clears `sync`'s pair-stale/backoff state atomically while caller
    /// holds `shared` (preserving `shared -> sync.state` lock order).
    fn bump_pair_gen_locked(&self, _st: &mut SharedState) -> u64 {
        self.sync.clear_pair_stale();
        let next = self.sync.sync_pair_gen();
        self.pair_gen.store(next, Ordering::Release);
        // Clear any queued manual-scan resume belonging to the superseded pairing generation.
        self.stale_probe_resume_scan.store(false, Ordering::Release);
        next
    }

    fn mark_pair_stale_if_gen(&self, expected_gen: u64, lang: Lang, log_msg: bool) -> bool {
        let mut st = self.lock_shared();
        if self.pair_gen.load(Ordering::Acquire) != expected_gen {
            return false;
        }
        let was_stale = st.pair_stale;
        st.pair_stale = true;
        if log_msg && !was_stale {
            st.push_log(t_or(lang, "pair_stale_ovl"));
        }
        st.refresh_status_texts();
        drop(st);
        self.request_ui_repaint();
        true
    }

    fn sync_platform_handles(&self) {
        let (cfg, running, tray_st, ovl_vis, capturing_key) = {
            let st = self.lock_shared();
            let ovl = self.lock_ovl();
            (
                st.cfg.clone(),
                st.running,
                st.tray_state(),
                ovl.visible,
                st.capturing_key,
            )
        };
        self.tray.update(tray_st);
        self.hotkeys
            .update_config(&cfg, running, ovl_vis, capturing_key);
        let hk_status = self.hotkeys.backend_status();
        if self.lock_shared().set_raw_hotkey_status(hk_status) {
            self.request_ui_repaint();
        }
    }

    fn play_if_enabled(&self, kind: SoundKind) {
        let enabled = self.lock_shared().cfg.sounds;
        if enabled {
            play_sound(kind);
        }
    }

    fn notify_if_enabled(&self, body: &str) {
        let (enabled, lang) = {
            let st = self.lock_shared();
            (st.cfg.notify, st.cfg.effective_lang())
        };
        if enabled {
            send_notification(t_or(lang, "title"), body);
        }
    }

    fn mark_trade_on_active_route(&self, shop_or_loc: &str) {
        let active_info = {
            let ovl = self.lock_ovl();
            extract_active_stop(&ovl.live_data)
        };
        if let Some((aid, step, stop_name, stop_sys)) = active_info {
            let mut vt = self.lock_visit();
            vt.mark_trade_step_with_sys(&aid, step, &stop_name, &stop_sys, shop_or_loc);
        }
    }

    fn clear_pair_stale_if_gen(&self, expected_gen: u64) -> bool {
        let (matched, transitioned) = {
            let mut st = self.lock_shared();
            if self.pair_gen.load(Ordering::Acquire) != expected_gen {
                (false, false)
            } else if st.pair_stale {
                st.pair_stale = false;
                st.refresh_status_texts();
                (true, true)
            } else {
                (true, false)
            }
        };
        if transitioned {
            self.request_ui_repaint();
        }
        matched
    }

    fn wake_flush_if_alive(&self, expected_gen: u64, web: bool) {
        if self.sync.note_web_alive_if_gen(expected_gen, web) {
            self.flush_notify.notify_one();
        }
    }
}

pub struct AppController {
    ctx: AppContext,
    rt: Mutex<Option<tokio::runtime::Runtime>>,
}

impl AppController {
    #[cfg(test)]
    pub fn start(
        initial_cfg: cd_core::Config,
        show_news: bool,
        auto_start: bool,
        instance_tx: StdSender<PlatformEvent>,
        instance_rx: StdReceiver<PlatformEvent>,
    ) -> Self {
        Self::start_with_mode(initial_cfg, show_news, auto_start, instance_tx, instance_rx, false)
    }

    pub fn start_with_mode(
        mut initial_cfg: cd_core::Config,
        show_news: bool,
        auto_start: bool,
        instance_tx: StdSender<PlatformEvent>,
        instance_rx: StdReceiver<PlatformEvent>,
        offline_demo: bool,
    ) -> Self {
        initial_cfg.normalize();
        // Discard stale release notes from an earlier version on manual/Store upgrades.
        let from_updater = std::env::args().any(|a| a == "--updated");
        clear_stale_pending_notes_if_needed(&mut initial_cfg, show_news, from_updater);
        #[cfg(windows)]
        resolve_default_vks_with(&mut initial_cfg, cd_platform::resolve_key_vk);
        #[cfg(not(windows))]
        if !offline_demo
            && initial_cfg.scan_key.trim().eq_ignore_ascii_case("<ctrl>+ö")
            && !has_german_umlaut_layout()
        {
            let fallback = "<ctrl>+<f9>";
            let collides = initial_cfg.ovl_key.eq_ignore_ascii_case(fallback)
                || initial_cfg.lock_key.eq_ignore_ascii_case(fallback)
                || initial_cfg.peek_key.eq_ignore_ascii_case(fallback);
            if !collides {
                initial_cfg.scan_key = fallback.to_string();
            }
        }
        let lang = initial_cfg.effective_lang();
        let pending = PendingQueue::load_default();
        let pending_count = pending.len();

        let paddle = Arc::new(PaddleEngine::new());
        let ocr_ready = paddle.is_available();
        let ocr_error = paddle
            .load_error()
            .or_else(|| if !ocr_ready { paddle.availability_error() } else { None });

        let monitors = if offline_demo {
            vec![MonitorInfo::default()]
        } else {
            list_monitors()
        };
        let shot_backends = list_capture_backends();
        let is_packaged = is_msix_packaged();
        let wayland = is_wayland();
        let gamescope = is_gamescope();

        let tray_initial = TrayState {
            auto_mode: cfg!(windows) && initial_cfg.mode == "auto",
            topmost: initial_cfg.topmost,
            compact: initial_cfg.compact,
            overlay_on: initial_cfg.overlay,
            overlay_locked: initial_cfg.ovl_locked,
            lang,
        };
        let tray = Arc::new(spawn_tray(tray_initial, instance_tx.clone()));
        let hotkeys = Arc::new(spawn_hotkeys(&initial_cfg, instance_tx.clone()));
        let overlay_win = Arc::new(spawn_overlay_window(instance_tx));

        let ovl_backend = overlay_win.backend_name().to_string();
        let raw_hotkey_status = hotkeys.backend_status();
        let hotkey_status = localize_hotkey_status(&raw_hotkey_status, lang);
        let ovl_locked = initial_cfg.ovl_locked;

        let mut shared_state = SharedState {
            cfg: initial_cfg.clone(),
            running: false,
            busy: false,
            status: ScannerStatus::Idle,
            status_title: t_or(lang, "stopped").to_string(),
            status_sub: t_or(lang, "stopped_sub").to_string(),
            last_scan_title: t_or(lang, "last_none").to_string(),
            last_scan_sub: String::new(),
            pending_count,
            pair_stale: false,
            ocr_ready,
            ocr_error,
            log_lines: VecDeque::with_capacity(MAX_LOG_LINES),
            tel_status: if offline_demo || !initial_cfg.tel_on {
                TelemetryStatus::Off
            } else {
                TelemetryStatus::Waiting
            },
            tel_state: None,
            tel_diag: Vec::new(),
            tel_diag_busy: false,
            gamelog_path: None,
            deck_url: None,
            deck_display_url: None,
            deck_bound_port: None,
            deck_active: false,
            ovl_locked,
            ovl_test_mode: false,
            ovl_test_kind: 0,
            ovl_test_ship: 0,
            ovl_backend,
            monitors,
            shot_backends,
            last_shot_msg: None,
            shot_busy: false,
            raw_hotkey_status,
            hotkey_status,
            capturing_key: false,
            update_checking: false,
            update_downloading: false,
            update_err: false,
            update_msg: if is_packaged {
                t_or(lang, "upd_store").to_string()
            } else {
                String::new()
            },
            available_update: None,
            show_news,
            news_forced: false,
            offline_demo,
            is_packaged,
            is_wayland: wayland,
            is_gamescope: gamescope,
            show_window_req: false,
            switch_page_req: None,
            quit_requested: false,
            wayland_topmost_noted: false,
            gamelog_pick_busy: false,
            last_print: None,
            #[cfg(test)]
            config_path_override: None,
        };
        shared_state.refresh_status_texts();

        if offline_demo {
            shared_state.ocr_ready = true;
            shared_state.ocr_error = None;
            shared_state.pair_stale = false;
            shared_state.pending_count = 0;
            shared_state.push_log(demo_ocr_ready_msg(lang));
            shared_state.push_log(t_or(lang, "stopped"));
        }

        let (cmd_tx, cmd_rx) = tokio_mpsc::unbounded_channel();
        let (plat_tx, plat_rx) = tokio_mpsc::unbounded_channel();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let tel_client = Arc::new(TelemetryClient::new());
        tel_client.configure(
            initial_cfg.tel_on,
            &initial_cfg.tel_pass,
            &initial_cfg.tel_addr,
        );

        let ctx = AppContext {
            shared: Arc::new(Mutex::new(shared_state)),
            ovl_rt: Arc::new(Mutex::new(OverlayRuntime::default())),
            deck_rt: Arc::new(Mutex::new(DeckRuntime::default())),
            deck_holder: Arc::new(AsyncMutex::new(DeckHolder {
                handle: None,
                lan: false,
                port: 0,
            })),
            auto_load: Arc::new(Mutex::new(Arc::new(AutoLoadCache::default()))),
            visit_tracker: Arc::new(Mutex::new(StopVisitTracker::new())),
            deck_leg_track: Arc::new(Mutex::new(LegProgressTracker::default())),
            pending_queue: Arc::new(AsyncMutex::new(pending)),
            flush_lock: Arc::new(AsyncMutex::new(())),
            pair_gen: Arc::new(AtomicU64::new(0)),
            stale_probe_in_flight: Arc::new(AtomicBool::new(false)),
            stale_probe_resume_scan: Arc::new(AtomicBool::new(false)),
            headless_wake: Arc::new((Mutex::new(()), Condvar::new())),
            gamelog_watcher: Arc::new(Mutex::new(None)),
            capture_lock: Arc::new(AsyncMutex::new(())),
            scan_backlog: Arc::new(Mutex::new(ScanBacklog::default())),
            scan_notify: Arc::new(Notify::new()),
            flush_notify: Arc::new(Notify::new()),
            ovl_poll_notify: Arc::new(Notify::new()),
            ovl_render_notify: Arc::new(Notify::new()),
            glog_rescan_notify: Arc::new(Notify::new()),
            paddle,
            #[cfg(test)]
            sync: SyncClient::new_direct(),
            #[cfg(not(test))]
            sync: SyncClient::new(),
            tel_client,
            tray,
            hotkeys,
            overlay_win,
            egui_ctx: Arc::new(Mutex::new(None)),
            cmd_tx,
            shutdown_tx,
        };

        // Dedicated tiny OS thread bridges blocking mpsc PlatformEvent channel into Tokio without tying up a worker.
        let bridge_stop = shutdown_rx.clone();
        let _ = std::thread::Builder::new()
            .name("cd-plat-bridge".into())
            .spawn(move || {
                while let Ok(ev) = instance_rx.recv() {
                    if *bridge_stop.borrow() || plat_tx.send(ev).is_err() {
                        break;
                    }
                }
            });

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(4)
            .thread_name("cd-worker")
            .enable_all()
            .build()
            .expect("tokio runtime init");

        // Spawn all background coordinator loops (skipped in isolated offline demo/shot mode).
        rt.spawn(command_and_platform_loop(
            ctx.clone(),
            cmd_rx,
            plat_rx,
            shutdown_rx.clone(),
        ));
        if !offline_demo {
            rt.spawn(scan_worker_loop(ctx.clone(), shutdown_rx.clone()));
            rt.spawn(periodic_tick_loop(ctx.clone(), shutdown_rx.clone()));
            rt.spawn(telemetry_coordinator_loop(ctx.clone(), shutdown_rx.clone()));
            rt.spawn(overlay_poll_loop(ctx.clone(), shutdown_rx.clone()));
            rt.spawn(overlay_render_loop(ctx.clone(), shutdown_rx.clone()));

            // Kick off startup tasks cleanly without blocking UI boot or `--run`.
            let boot_ctx = ctx.clone();
            let boot_cfg = initial_cfg;
            let boot_shutdown = shutdown_rx.clone();
            rt.spawn(async move {
                // Spawn PaddleOCR warm-up immediately (before deck/autostart awaits) so broken ORT
                // surfaces fast at boot, while checking shutdown and reconciling against newer scans.
                {
                    let warm_ctx = boot_ctx.clone();
                    let warm_shutdown = boot_shutdown.clone();
                    tokio::spawn(async move {
                        if *warm_shutdown.borrow() {
                            return;
                        }
                        let paddle = Arc::clone(&warm_ctx.paddle);
                        let res = tokio::task::spawn_blocking(move || paddle.warm_up()).await;
                        if *warm_shutdown.borrow() {
                            return;
                        }
                        let Ok(warm_outcome) = res else { return };
                        let loaded_now = warm_ctx.paddle.is_loaded();
                        let live_err = warm_ctx.paddle.load_error();
                        let changed = {
                            let mut st = warm_ctx.lock_shared();
                            reconcile_ocr_warmup_state(
                                &mut st,
                                warm_outcome.map_err(|e| e.to_string()),
                                loaded_now,
                                live_err,
                            )
                        };
                        if changed {
                            warm_ctx.request_ui_repaint();
                        }
                    });
                }
                if boot_cfg.gamelog {
                    boot_ctx.glog_rescan_notify.notify_one();
                }
                if auto_start && boot_cfg.is_valid_code() {
                    let _ = boot_ctx.cmd_tx.send(UiCommand::StartScanner);
                }
                if boot_cfg.deck_on {
                    sync_deck_server(&boot_ctx).await;
                }
                #[cfg(windows)]
                if boot_cfg.autostart && !is_msix_packaged() {
                    let _ = tokio::task::spawn_blocking(|| set_autostart(true)).await;
                }
                {
                    let al_ctx = boot_ctx.clone();
                    tokio::spawn(async move {
                        refresh_auto_load_cache(&al_ctx).await;
                    });
                }
                if !is_msix_packaged() {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    if *boot_shutdown.borrow() {
                        return;
                    }
                    let should_check = {
                        let st = boot_ctx.lock_shared();
                        st.available_update.is_none()
                            && !st.update_checking
                            && !st.update_downloading
                    };
                    if should_check {
                        let _ = boot_ctx.cmd_tx.send(UiCommand::CheckUpdates);
                    }
                }
            });
        }

        Self {
            ctx,
            rt: Mutex::new(Some(rt)),
        }
    }

    pub fn attach_egui_ctx(&self, ctx: egui::Context) {
        {
            let mut slot = self.ctx.egui_ctx.lock().unwrap_or_else(|e| e.into_inner());
            *slot = Some(ctx);
        }
        // Wake immediately in case tray/IPC show or quit arrived before UI finished init.
        self.ctx.request_ui_repaint();
    }

    pub fn snapshot(&self) -> UiSnapshot {
        self.ctx.lock_shared().snapshot()
    }

    pub fn send(&self, cmd: UiCommand) {
        let _ = self.ctx.cmd_tx.send(cmd);
    }

    /// Blocks a tray-hidden startup until either UI visibility is requested (returns `true`)
    /// or application quit/self-update is triggered (returns `false`).
    pub fn wait_until_show_or_quit(&self) -> bool {
        let (lock, cvar) = &*self.ctx.headless_wake;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let (show, quit) = {
                let st = self.ctx.lock_shared();
                (st.show_window_req, st.quit_requested)
            };
            if quit {
                return false;
            }
            if show {
                return true;
            }
            guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Synchronously persists modified text drafts during `on_exit()` before `shutdown()` stops Tokio.
    pub fn commit_drafts_sync(&self, code: &str, url: &str, tel_pass: &str) {
        let mut st = self.ctx.lock_shared();
        let mut changed = false;

        let clean_code = sanitize_pair_code(code);
        if (clean_code.is_empty() || cd_core::config::is_valid_pair_code(&clean_code))
            && clean_code != st.cfg.code
        {
            st.cfg.code = clean_code;
            changed = true;
        }
        let clean_url = normalize_site_url(url);
        if clean_url != st.cfg.url {
            st.cfg.url = clean_url;
            changed = true;
        }
        let clean_pass = tel_pass.trim().to_string();
        if clean_pass != st.cfg.tel_pass {
            st.cfg.tel_pass = clean_pass;
            changed = true;
        }
        if changed {
            st.save_cfg();
        }
    }

    pub fn shutdown(&self) {
        let _ = self.ctx.shutdown_tx.send(true);
        self.ctx.tel_client.stop();
        self.ctx.overlay_win.hide();
        {
            let mut st = self.ctx.lock_shared();
            st.quit_requested = true;
            st.running = false;
            st.deck_active = false;
            st.deck_bound_port = None;
            st.deck_url = None;
            st.deck_display_url = None;
        }
        self.ctx.notify_headless_wake();
        self.ctx.request_ui_repaint();
        if let Ok(mut holder) = self.ctx.deck_holder.try_lock() {
            if let Some(h) = holder.handle.take() {
                h.stop();
            }
        }
        let rt_opt = self.rt.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(rt) = rt_opt {
            rt.shutdown_timeout(Duration::from_millis(500));
        }
        let _ = self.ctx.paddle.try_unload();
        self.ctx.tray.close();
        self.ctx.hotkeys.stop();
        self.ctx.overlay_win.shutdown();
    }
}

impl Drop for AppController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

// ============================================================================
// Command & Platform Event Loop
// ============================================================================

async fn command_and_platform_loop(
    ctx: AppContext,
    mut cmd_rx: tokio_mpsc::UnboundedReceiver<UiCommand>,
    mut plat_rx: tokio_mpsc::UnboundedReceiver<PlatformEvent>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        tokio::select! {
            biased;
            res = shutdown_rx.changed() => {
                if res.is_err() || *shutdown_rx.borrow() {
                    break;
                }
            }
            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else { break };
                handle_ui_command(&ctx, cmd).await;
                ctx.request_ui_repaint();
            }
            ev = plat_rx.recv() => {
                let Some(ev) = ev else { break };
                handle_platform_event(&ctx, ev).await;
                ctx.request_ui_repaint();
            }
        }
    }
}

async fn handle_ui_command(ctx: &AppContext, cmd: UiCommand) {
    match cmd {
        UiCommand::StartScanner => start_scanner(ctx, false),
        UiCommand::StopScanner => stop_scanner(ctx),
        UiCommand::ToggleScanner => {
            let running = ctx.lock_shared().running;
            if running {
                stop_scanner(ctx);
            } else {
                start_scanner(ctx, false);
            }
        }
        UiCommand::ScanNow { auto } => {
            if !auto {
                let need_start = {
                    let st = ctx.lock_shared();
                    !st.running || !st.cfg.is_valid_code() || st.pair_stale
                };
                if need_start {
                    start_scanner(ctx, true);
                }
                let can_scan = {
                    let st = ctx.lock_shared();
                    st.cfg.is_valid_code() && !st.pair_stale
                };
                if !can_scan {
                    return;
                }
            }
            trigger_scan(ctx, auto);
        }
        UiCommand::SaveConfig(new_cfg) => apply_saved_config(ctx, new_cfg).await,
        UiCommand::PatchUrl(raw) => {
            let (changed, valid, url, code, lang, req_gen) = {
                let mut st = ctx.lock_shared();
                let next = normalize_site_url(&raw);
                if next != st.cfg.url {
                    st.cfg.url = next;
                    st.pair_stale = false;
                    st.last_print = None;
                    st.save_cfg();
                    st.refresh_status_texts();
                    let req_gen = ctx.bump_pair_gen_locked(&mut st);
                    (
                        true,
                        st.cfg.is_valid_code(),
                        st.cfg.url.clone(),
                        st.cfg.code.clone(),
                        st.cfg.effective_lang(),
                        req_gen,
                    )
                } else {
                    (
                        false,
                        false,
                        String::new(),
                        String::new(),
                        st.cfg.effective_lang(),
                        0,
                    )
                }
            };
            if changed {
                ctx.paddle.clear_roi_cache();
                reset_account_overlay_state(ctx);
                ctx.ovl_poll_notify.notify_one();
                ctx.flush_notify.notify_one();
                let c = ctx.clone();
                tokio::spawn(async move {
                    refresh_auto_load_cache(&c).await;
                });
                if valid {
                    spawn_pair_validation_ping(ctx, req_gen, url, code, lang);
                }
            }
        }
        UiCommand::PatchCode(raw) => {
            let (changed, was_stale, valid, url, code, lang, req_gen) = {
                let mut st = ctx.lock_shared();
                let next = sanitize_pair_code(&raw);
                let changed = next != st.cfg.code;
                let was_stale = st.pair_stale;
                st.cfg.code = next;
                st.pair_stale = false;
                if !st.cfg.is_valid_code() && st.running {
                    st.running = false;
                }
                if changed {
                    st.last_print = None;
                    st.save_cfg();
                }
                st.refresh_status_texts();
                let req_gen = ctx.bump_pair_gen_locked(&mut st);
                (
                    changed,
                    was_stale,
                    st.cfg.is_valid_code(),
                    st.cfg.url.clone(),
                    st.cfg.code.clone(),
                    st.cfg.effective_lang(),
                    req_gen,
                )
            };
            if changed {
                ctx.paddle.clear_roi_cache();
                reset_account_overlay_state(ctx);
                ctx.ovl_poll_notify.notify_one();
                ctx.flush_notify.notify_one();
                if valid {
                    spawn_pair_validation_ping(ctx, req_gen, url, code, lang);
                }
            } else if was_stale && valid {
                ctx.ovl_poll_notify.notify_one();
                ctx.flush_notify.notify_one();
                spawn_pair_validation_ping(ctx, req_gen, url, code, lang);
            }
            ctx.sync_platform_handles();
        }
        UiCommand::PatchTelPass(raw) => {
            let (tel_on, pass, addr) = {
                let mut st = ctx.lock_shared();
                let trimmed = raw.trim().to_string();
                if trimmed != st.cfg.tel_pass {
                    st.cfg.tel_pass = trimmed;
                    st.save_cfg();
                }
                (
                    st.cfg.tel_on,
                    st.cfg.tel_pass.clone(),
                    st.cfg.tel_addr.clone(),
                )
            };
            ctx.tel_client.configure(tel_on, &pass, &addr);
        }
        UiCommand::PatchTelSpeedUnit(unit) => {
            let changed = {
                let mut st = ctx.lock_shared();
                let next = if unit.trim().eq_ignore_ascii_case("ms") {
                    "ms".to_string()
                } else {
                    "kmh".to_string()
                };
                if next != st.cfg.tel_speed_unit {
                    st.cfg.tel_speed_unit = next;
                    st.save_cfg();
                    true
                } else {
                    false
                }
            };
            if changed {
                ctx.lock_ovl().mark_activity(&ctx.ovl_render_notify);
            }
        }
        UiCommand::PatchTelSync {
            ship,
            loc,
            autostep,
            contract,
            session,
            budget,
        } => {
            let mut st = ctx.lock_shared();
            let mut changed = false;
            if let Some(v) = ship {
                if st.cfg.tel_sync_ship != v {
                    st.cfg.tel_sync_ship = v;
                    changed = true;
                }
            }
            if let Some(v) = loc {
                if st.cfg.tel_sync_loc != v {
                    st.cfg.tel_sync_loc = v;
                    changed = true;
                }
            }
            if let Some(v) = autostep {
                if st.cfg.tel_autostep != v {
                    st.cfg.tel_autostep = v;
                    changed = true;
                }
            }
            if let Some(v) = contract {
                if st.cfg.tel_sync_contract != v {
                    st.cfg.tel_sync_contract = v;
                    changed = true;
                }
            }
            if let Some(v) = session {
                if st.cfg.tel_sync_session != v {
                    st.cfg.tel_sync_session = v;
                    changed = true;
                }
            }
            if let Some(v) = budget {
                if st.cfg.tel_sync_budget != v {
                    st.cfg.tel_sync_budget = v;
                    changed = true;
                }
            }
            if changed {
                st.save_cfg();
            }
        }
        UiCommand::PatchOverlay {
            zone,
            monitor,
            theme,
            opacity,
            ship_bar,
            ghost,
            autohide,
            zen,
            oled,
            exclude_capture,
            audio_copilot,
            save_now,
        } => {
            let visual_touched = zone.is_some()
                || monitor.is_some()
                || theme.is_some()
                || opacity.is_some()
                || ship_bar.is_some()
                || ghost.is_some()
                || autohide.is_some()
                || zen.is_some()
                || oled.is_some()
                || exclude_capture.is_some();
            {
                let mut st = ctx.lock_shared();
                let has_explicit_zone = zone.is_some();
                if let Some(z) = zone {
                    let valid_z = if matches!(
                        z.as_str(),
                        "mid_right"
                            | "top_left"
                            | "mid_left"
                            | "bot_right"
                            | "uw_left"
                            | "uw_right"
                            | "custom"
                    ) {
                        z
                    } else {
                        "mid_right".to_string()
                    };
                    if valid_z != "custom" {
                        st.cfg.ovl_x = None;
                        st.cfg.ovl_y = None;
                    }
                    st.cfg.ovl_zone = valid_z;
                }
                if let Some(mon) = monitor {
                    let trimmed = mon.trim();
                    let next_mon = if trimmed.is_empty() {
                        "auto".to_string()
                    } else {
                        trimmed.to_string()
                    };
                    if next_mon != st.cfg.ovl_monitor
                        && !has_explicit_zone
                        && st.cfg.ovl_zone == "custom"
                    {
                        st.cfg.ovl_zone = "mid_right".to_string();
                        st.cfg.ovl_x = None;
                        st.cfg.ovl_y = None;
                    }
                    st.cfg.ovl_monitor = next_mon;
                }
                if let Some(th) = theme {
                    st.cfg.ovl_theme = if th == "light" {
                        "light".to_string()
                    } else {
                        "dark".to_string()
                    };
                }
                if let Some(op) = opacity {
                    st.cfg.ovl_opacity = op.clamp(30, 98);
                }
                if let Some(v) = ship_bar {
                    st.cfg.ovl_ship_bar = v;
                }
                if let Some(v) = ghost {
                    st.cfg.ovl_ghost = v;
                }
                if let Some(v) = autohide {
                    st.cfg.ovl_autohide = v;
                }
                if let Some(v) = zen {
                    st.cfg.ovl_zen = v;
                }
                if let Some(v) = oled {
                    st.cfg.ovl_oled = v;
                }
                if let Some(v) = exclude_capture {
                    st.cfg.ovl_exclude_capture = v;
                }
                if let Some(v) = audio_copilot {
                    st.cfg.audio_copilot = v;
                }
                if save_now {
                    st.save_cfg();
                }
            }
            if visual_touched {
                let mut ovl = ctx.lock_ovl();
                if oled == Some(false) {
                    ovl.clear_oled_idle();
                }
                ovl.mark_activity(&ctx.ovl_render_notify);
            }
        }
        UiCommand::PatchAppOption {
            topmost,
            sounds,
            notify,
            autostart,
            mode,
            interval,
            shot,
            screen,
            save_now,
        } => {
            let (autostart_req, need_platform_sync, screen_changed) = {
                let mut st = ctx.lock_shared();
                let mut sync_plat = false;
                let mut scr_changed = false;
                let mut auto_req: Option<(bool, bool)> = None;

                if let Some(v) = topmost {
                    if st.cfg.topmost != v || st.cfg.pinned != v {
                        st.cfg.topmost = v;
                        st.cfg.pinned = v;
                        sync_plat = true;
                    }
                    if v && st.is_wayland && !st.wayland_topmost_noted {
                        st.wayland_topmost_noted = true;
                        let lang = st.cfg.effective_lang();
                        st.push_log(t_or(lang, "topmost_wayland_note"));
                    }
                }
                if let Some(v) = sounds {
                    st.cfg.sounds = v;
                }
                if let Some(v) = notify {
                    st.cfg.notify = v;
                }
                if let Some(v) = autostart {
                    let prev = st.cfg.autostart;
                    if v != prev {
                        st.cfg.autostart = v;
                        auto_req = Some((prev, v));
                    }
                }
                if let Some(m) = mode {
                    let next_mode = if cfg!(windows) && m == "auto" {
                        "auto".to_string()
                    } else {
                        "hotkey".to_string()
                    };
                    if st.cfg.mode != next_mode {
                        st.cfg.mode = next_mode;
                        sync_plat = true;
                    }
                }
                if let Some(iv) = interval {
                    st.cfg.interval = iv.clamp(3, 60);
                }
                if let Some(s) = shot {
                    let trimmed = s.trim();
                    st.cfg.shot = if trimmed.is_empty() {
                        "auto".to_string()
                    } else {
                        trimmed.to_string()
                    };
                }
                if let Some(sc) = screen {
                    let trimmed = sc.trim();
                    let next_sc = if trimmed.is_empty() {
                        "auto".to_string()
                    } else {
                        trimmed.to_string()
                    };
                    if st.cfg.screen != next_sc {
                        st.cfg.screen = next_sc;
                        scr_changed = true;
                    }
                }

                st.refresh_status_texts();
                if save_now && auto_req.is_none() {
                    st.save_cfg();
                }
                (auto_req, sync_plat, scr_changed)
            };

            if screen_changed {
                ctx.paddle.clear_roi_cache();
            }

            if let Some((prev, en)) = autostart_req {
                let res = tokio::task::spawn_blocking(move || set_autostart(en)).await;
                let mut st = ctx.lock_shared();
                match res {
                    Ok(Ok(())) => {
                        if save_now {
                            st.save_cfg();
                        }
                    }
                    Ok(Err(e)) => {
                        st.cfg.autostart = prev;
                        st.push_log(format!("Autostart: {e}"));
                        if save_now {
                            st.save_cfg();
                        }
                    }
                    Err(e) => {
                        st.cfg.autostart = prev;
                        st.push_log(format!("Autostart: {e}"));
                        if save_now {
                            st.save_cfg();
                        }
                    }
                }
            }

            if need_platform_sync {
                ctx.sync_platform_handles();
            }
        }
        UiCommand::PatchHotkey { slot, combo, vk } => {
            {
                let mut st = ctx.lock_shared();
                let clean = combo.trim().to_string();
                match slot {
                    HotkeySlot::Scan => {
                        if !clean.is_empty() {
                            st.cfg.scan_key = clean;
                        }
                        if vk > 0 {
                            st.cfg.scan_vk = vk;
                        }
                    }
                    HotkeySlot::Auto => {
                        if !clean.is_empty() {
                            st.cfg.auto_key = clean;
                        }
                        if vk > 0 {
                            st.cfg.auto_vk = vk;
                        }
                    }
                    HotkeySlot::Overlay => {
                        if !clean.is_empty() {
                            st.cfg.ovl_key = clean;
                        }
                        if vk > 0 {
                            st.cfg.ovl_key_vk = vk;
                        }
                    }
                    HotkeySlot::Lock => {
                        if !clean.is_empty() {
                            st.cfg.lock_key = clean;
                        }
                        if vk > 0 {
                            st.cfg.lock_key_vk = vk;
                        }
                    }
                    HotkeySlot::Peek => {
                        if !clean.is_empty() {
                            st.cfg.peek_key = clean;
                        }
                        if vk > 0 {
                            st.cfg.ovl_peek_vk = vk;
                        }
                    }
                }
                st.cfg.normalize();
                st.save_cfg();
                st.refresh_status_texts();
            }
            ctx.lock_ovl().mark_activity(&ctx.ovl_render_notify);
            ctx.sync_platform_handles();
        }
        UiCommand::SetCapturingKey(capturing) => {
            ctx.lock_shared().capturing_key = capturing;
            ctx.sync_platform_handles();
        }
        UiCommand::SetLang(lang_str) => {
            {
                let mut st = ctx.lock_shared();
                st.cfg.lang = lang_str;
                st.cfg.normalize();
                st.save_cfg();
                st.refresh_localized_texts();
            }
            ctx.lock_ovl().mark_activity(&ctx.ovl_render_notify);
            ctx.sync_platform_handles();
        }
        UiCommand::ToggleTheme => {
            let mut st = ctx.lock_shared();
            st.cfg.app_theme = if st.cfg.app_theme == "light" {
                "dark".to_string()
            } else {
                "light".to_string()
            };
            st.save_cfg();
        }
        UiCommand::ToggleTopmost => {
            {
                let mut st = ctx.lock_shared();
                st.cfg.topmost = !st.cfg.topmost;
                st.cfg.pinned = st.cfg.topmost;
                let lang = st.cfg.effective_lang();
                if st.cfg.topmost && st.is_wayland && !st.wayland_topmost_noted {
                    st.wayland_topmost_noted = true;
                    st.push_log(t_or(lang, "topmost_wayland_note"));
                }
                st.save_cfg();
            }
            ctx.sync_platform_handles();
        }
        UiCommand::ToggleCompact => {
            {
                let mut st = ctx.lock_shared();
                st.cfg.compact = !st.cfg.compact;
                st.save_cfg();
            }
            ctx.sync_platform_handles();
        }
        UiCommand::SetOverlayOn(on) => {
            let exited_test = {
                let mut st = ctx.lock_shared();
                let was_test = st.ovl_test_mode;
                st.cfg.overlay = on;
                st.ovl_test_mode = false;
                let lang = st.cfg.effective_lang();
                st.push_log(t_or(lang, if on { "ov_on" } else { "ov_off" }));
                st.save_cfg();
                was_test
            };
            ctx.play_if_enabled(if on { SoundKind::On } else { SoundKind::Off });
            let (should_hide, restore_lock) = {
                let mut ovl = ctx.lock_ovl();
                let mut restore = false;
                let mut hide = false;
                if !on {
                    if ovl.picker && ovl.was_locked_before_picker {
                        restore = true;
                    }
                    ovl.picker = false;
                    ovl.was_locked_before_picker = false;
                    ovl.grid_override = None;
                    ovl.grid_manual = false;
                    ovl.grid_stage = 0;
                    ovl.grid_stage_manual = false;
                    ovl.grid_hold_until = None;
                    if !ovl.peeking {
                        ovl.visible = false;
                        hide = true;
                    }
                } else if exited_test {
                    ovl.grid_override = None;
                    ovl.grid_manual = false;
                    ovl.grid_stage = 0;
                    ovl.grid_stage_manual = false;
                }
                ovl.mark_activity(&ctx.ovl_render_notify);
                (hide, restore)
            };
            if restore_lock {
                ctx.lock_shared().ovl_locked = true;
            }
            if should_hide {
                ctx.overlay_win.hide();
            } else if on {
                ctx.ovl_poll_notify.notify_one();
            }
            ctx.sync_platform_handles();
        }
        UiCommand::SetOverlayLocked(locked) => {
            {
                let mut st = ctx.lock_shared();
                st.cfg.ovl_locked = locked;
                st.ovl_locked = locked;
                let lang = st.cfg.effective_lang();
                st.push_log(t_or(
                    lang,
                    if locked { "ov_lock_on" } else { "ov_lock_off" },
                ));
                st.save_cfg();
            }
            {
                let mut ovl = ctx.lock_ovl();
                if locked {
                    ovl.picker = false;
                }
                ovl.was_locked_before_picker = false;
                ovl.mark_activity(&ctx.ovl_render_notify);
            }
            ctx.sync_platform_handles();
        }
        UiCommand::ToggleOverlayTest { kind } => {
            let k = kind.min(4);
            let (now_on, ovl_cfg_on) = {
                let mut st = ctx.lock_shared();
                if st.ovl_test_mode {
                    st.ovl_test_mode = false;
                    (false, st.cfg.overlay)
                } else {
                    st.ovl_test_mode = true;
                    st.ovl_test_kind = k;
                    if k >= 2 {
                        st.ovl_test_ship = k - 2;
                    }
                    (true, st.cfg.overlay)
                }
            };
            let (should_hide, restore_lock) = {
                let mut ovl = ctx.lock_ovl();
                let restore = ovl.picker && ovl.was_locked_before_picker;
                ovl.grid_override = None;
                ovl.grid_manual = false;
                if now_on && k >= 2 {
                    ovl.grid_stage = 1;
                    ovl.grid_stage_manual = true;
                } else {
                    ovl.grid_stage = 0;
                    ovl.grid_stage_manual = false;
                }
                ovl.picker = false;
                ovl.was_locked_before_picker = false;
                let hide = !now_on && !ovl_cfg_on && !ovl.peeking;
                if hide {
                    ovl.visible = false;
                }
                ovl.mark_activity(&ctx.ovl_render_notify);
                (hide, restore)
            };
            if restore_lock {
                ctx.lock_shared().ovl_locked = true;
            }
            if !now_on && ovl_cfg_on {
                ctx.ovl_poll_notify.notify_one();
            }
            if should_hide {
                ctx.overlay_win.hide();
                ctx.sync_platform_handles();
            } else if restore_lock {
                ctx.sync_platform_handles();
            }
        }
        UiCommand::SetOverlayTestKind(kind) => {
            let k = kind.min(4);
            {
                let mut st = ctx.lock_shared();
                st.ovl_test_mode = true;
                st.ovl_test_kind = k;
                if k >= 2 {
                    st.ovl_test_ship = k - 2;
                }
            }
            let restore_lock = {
                let mut ovl = ctx.lock_ovl();
                let restore = ovl.picker && ovl.was_locked_before_picker;
                ovl.grid_override = None;
                ovl.grid_manual = false;
                if k >= 2 {
                    ovl.grid_stage = 1;
                    ovl.grid_stage_manual = true;
                } else {
                    ovl.grid_stage = 0;
                    ovl.grid_stage_manual = false;
                }
                ovl.picker = false;
                ovl.was_locked_before_picker = false;
                ovl.mark_activity(&ctx.ovl_render_notify);
                restore
            };
            if restore_lock {
                ctx.lock_shared().ovl_locked = true;
                ctx.sync_platform_handles();
            }
        }
        UiCommand::ResetOverlayPosition => {
            {
                let mut st = ctx.lock_shared();
                st.cfg.ovl_zone = "mid_right".to_string();
                st.cfg.ovl_x = None;
                st.cfg.ovl_y = None;
                st.save_cfg();
            }
            ctx.lock_ovl().mark_activity(&ctx.ovl_render_notify);
        }
        UiCommand::SetTelemetryOn(on) => {
            let (pass, addr) = {
                let mut st = ctx.lock_shared();
                st.cfg.tel_on = on;
                st.tel_status = if on {
                    TelemetryStatus::Waiting
                } else {
                    TelemetryStatus::Off
                };
                if !on {
                    st.tel_state = None;
                }
                st.save_cfg();
                (st.cfg.tel_pass.clone(), st.cfg.tel_addr.clone())
            };
            ctx.tel_client.configure(on, &pass, &addr);
            ctx.lock_ovl().mark_dirty(&ctx.ovl_render_notify);
        }
        UiCommand::RunTelemetryDoctor => {
            let (already_busy, addr, pass, lang, live_status, gamelog_path) = {
                let mut st = ctx.lock_shared();
                if st.tel_diag_busy {
                    (
                        true,
                        String::new(),
                        String::new(),
                        st.cfg.effective_lang(),
                        None,
                        String::new(),
                    )
                } else {
                    st.tel_diag_busy = true;
                    (
                        false,
                        st.cfg.tel_addr.clone(),
                        st.cfg.tel_pass.clone(),
                        st.cfg.effective_lang(),
                        if st.cfg.tel_on {
                            Some(st.tel_status)
                        } else {
                            None
                        },
                        st.cfg.gamelog_path.clone(),
                    )
                }
            };
            if !already_busy {
                let c = ctx.clone();
                tokio::spawn(async move {
                    let lines = diagnose_telemetry_with_context(
                        &addr,
                        &pass,
                        lang,
                        live_status,
                        &gamelog_path,
                    )
                    .await;
                    let mut st = c.lock_shared();
                    st.tel_diag = lines;
                    st.tel_diag_busy = false;
                    drop(st);
                    c.request_ui_repaint();
                });
            }
        }
        UiCommand::SetGameLogOn(on) => {
            {
                let mut st = ctx.lock_shared();
                st.cfg.gamelog = on;
                st.save_cfg();
                if !on {
                    st.gamelog_path = None;
                }
            }
            if !on {
                *ctx.gamelog_watcher.lock().unwrap_or_else(|e| e.into_inner()) = None;
            } else {
                ctx.glog_rescan_notify.notify_one();
            }
        }
        UiCommand::SetGameLogPath(path) => {
            {
                let mut st = ctx.lock_shared();
                st.cfg.gamelog_path = path;
                st.save_cfg();
            }
            ctx.glog_rescan_notify.notify_one();
        }
        UiCommand::PickGameLogFolder => {
            let (already_busy, title, start_dir) = {
                let mut st = ctx.lock_shared();
                if st.gamelog_pick_busy {
                    (true, String::new(), None)
                } else {
                    st.gamelog_pick_busy = true;
                    let lang = st.cfg.effective_lang();
                    let title = t_or(lang, if cfg!(windows) { "gl_pick" } else { "glog_pick" })
                        .to_string();
                    let start_dir = resolve_picker_start_dir(
                        &st.cfg.gamelog_path,
                        st.gamelog_path.as_deref(),
                    );
                    (false, title, start_dir)
                }
            };
            if !already_busy {
                let c = ctx.clone();
                tokio::spawn(async move {
                    // Run native file dialog on a dedicated OS thread so leaving it open never stalls Tokio's blocking pool.
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let spawn_res = std::thread::Builder::new()
                        .name("cd-file-picker".into())
                        .spawn(move || {
                            let res =
                                cd_platform::pick_folder_or_file(&title, start_dir.as_deref());
                            let _ = tx.send(res);
                        });
                    let picked = if spawn_res.is_ok() {
                        rx.await.ok().flatten()
                    } else {
                        None
                    };
                    let updated = {
                        let mut st = c.lock_shared();
                        st.gamelog_pick_busy = false;
                        if let Some(path) = picked {
                            let trimmed = path.trim();
                            if !trimmed.is_empty() {
                                st.cfg.gamelog_path = trimmed.to_string();
                                st.save_cfg();
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    };
                    if updated {
                        c.glog_rescan_notify.notify_one();
                    }
                    c.request_ui_repaint();
                });
            }
        }
        UiCommand::SetDeckOn(on) => {
            {
                let mut st = ctx.lock_shared();
                st.cfg.deck_on = on;
                st.save_cfg();
            }
            sync_deck_server(ctx).await;
            if on {
                ctx.ovl_poll_notify.notify_one();
            }
        }
        UiCommand::SetDeckLan(lan) => {
            {
                let mut st = ctx.lock_shared();
                st.cfg.deck_lan = lan;
                st.save_cfg();
            }
            sync_deck_server(ctx).await;
        }
        UiCommand::TestScreenshot => {
            let c = ctx.clone();
            tokio::spawn(async move {
                run_test_screenshot(&c).await;
            });
        }
        UiCommand::CheckUpdates => {
            let c = ctx.clone();
            tokio::spawn(async move {
                run_check_updates(&c).await;
            });
        }
        UiCommand::InstallUpdate => {
            let c = ctx.clone();
            tokio::spawn(async move {
                run_install_update(&c).await;
            });
        }
        UiCommand::DismissNews => {
            let mut st = ctx.lock_shared();
            st.show_news = false;
            st.news_forced = false;
            st.cfg.last_seen_ver = APP_VERSION.to_string();
            st.cfg.pending_notes.clear();
            st.save_cfg();
        }
        UiCommand::ShowNews => {
            let mut st = ctx.lock_shared();
            st.show_news = true;
            st.news_forced = true;
        }
        UiCommand::ConfigureSystemShortcuts => {
            let _ = tokio::task::spawn_blocking(configure_system_shortcuts).await;
            let hk = ctx.hotkeys.backend_status();
            if ctx.lock_shared().set_raw_hotkey_status(hk) {
                ctx.request_ui_repaint();
            }
        }
        UiCommand::OpenWebsite => {
            let url = ctx.lock_shared().cfg.url.clone();
            open_safe_url(&url);
        }
        UiCommand::OpenUrl(url) => {
            open_safe_url(&url);
        }
        UiCommand::ClearShowWindowReq => {
            ctx.lock_shared().show_window_req = false;
        }
        UiCommand::ClearSwitchPageReq => {
            ctx.lock_shared().switch_page_req = None;
        }
        UiCommand::Quit => {
            ctx.lock_shared().quit_requested = true;
            ctx.notify_headless_wake();
            ctx.request_ui_repaint();
            let _ = ctx.shutdown_tx.send(true);
            ctx.tel_client.stop();
            ctx.overlay_win.hide();
            if let Some(h) = ctx.deck_holder.lock().await.handle.take() {
                h.stop_async().await;
            }
            cd_platform::wake_app_window_close();
            #[cfg(not(windows))]
            spawn_linux_exit_watchdog(ctx);
        }
    }
}

async fn handle_platform_event(ctx: &AppContext, ev: PlatformEvent) {
    match ev {
        PlatformEvent::HotkeyScan | PlatformEvent::TrayScan | PlatformEvent::IpcScan => {
            let need_start = {
                let st = ctx.lock_shared();
                !st.running || !st.cfg.is_valid_code() || st.pair_stale
            };
            if need_start {
                start_scanner(ctx, true);
            }
            let can_scan = {
                let st = ctx.lock_shared();
                st.cfg.is_valid_code() && !st.pair_stale
            };
            if !can_scan {
                return;
            }
            trigger_scan(ctx, false);
        }
        PlatformEvent::HotkeyAuto | PlatformEvent::TrayToggleAuto => {
            if cfg!(windows) {
                let new_mode = {
                    let mut st = ctx.lock_shared();
                    st.cfg.mode = if st.cfg.mode == "auto" {
                        "hotkey".to_string()
                    } else {
                        "auto".to_string()
                    };
                    let lang = st.cfg.effective_lang();
                    let msg = if st.cfg.mode == "auto" {
                        tf(lang, "auto_on", &[&st.cfg.interval.to_string()])
                    } else {
                        t_or(lang, "auto_off").to_string()
                    };
                    st.push_log(msg);
                    st.save_cfg();
                    st.refresh_status_texts();
                    st.cfg.mode.clone()
                };
                ctx.play_if_enabled(if new_mode == "auto" {
                    SoundKind::On
                } else {
                    SoundKind::Off
                });
                ctx.sync_platform_handles();
            }
        }
        PlatformEvent::HotkeyToggleOverlay
        | PlatformEvent::TrayToggleOverlay
        | PlatformEvent::IpcToggleOverlay => {
            let next = !ctx.lock_shared().cfg.overlay;
            handle_ui_command(ctx, UiCommand::SetOverlayOn(next)).await;
        }
        PlatformEvent::HotkeyToggleLock
        | PlatformEvent::TrayToggleLock
        | PlatformEvent::IpcToggleLock => {
            let next = !ctx.lock_shared().ovl_locked;
            handle_ui_command(ctx, UiCommand::SetOverlayLocked(next)).await;
        }
        PlatformEvent::HotkeyPeek(down) => {
            let changed = {
                let mut ovl = ctx.lock_ovl();
                if ovl.peeking != down {
                    ovl.peeking = down;
                    if down {
                        ovl.oled_dim = false;
                        ovl.oled_shift = (0, 0);
                        ovl.oled_step = 0;
                        ovl.ghost_mul = 1.0;
                    }
                    ovl.mark_activity(&ctx.ovl_render_notify);
                    true
                } else {
                    false
                }
            };
            if changed && down {
                ctx.ovl_poll_notify.notify_one();
            }
        }
        PlatformEvent::HotkeyPicker => {
            let currently_open = ctx.lock_ovl().picker;
            if currently_open {
                close_picker_and_restore_lock(ctx);
            } else {
                let was_locked = ctx.lock_shared().ovl_locked;
                {
                    let mut ovl = ctx.lock_ovl();
                    ovl.picker = true;
                    ovl.picker_sel = 0;
                    ovl.was_locked_before_picker = was_locked;
                    ovl.mark_activity(&ctx.ovl_render_notify);
                }
                if was_locked {
                    // Temporarily unlock interaction while picker is open without persisting `cfg.ovl_locked`.
                    ctx.lock_shared().ovl_locked = false;
                    ctx.sync_platform_handles();
                }
            }
        }
        PlatformEvent::HotkeyNext => {
            let picker_open = ctx.lock_ovl().picker;
            if !picker_open {
                send_overlay_route_cmd(ctx, "next", None).await;
            }
        }
        PlatformEvent::HotkeyPrev => {
            let picker_open = ctx.lock_ovl().picker;
            if picker_open {
                close_picker_and_restore_lock(ctx);
            } else {
                send_overlay_route_cmd(ctx, "prev", None).await;
            }
        }
        PlatformEvent::HotkeyReplan => {
            send_overlay_route_cmd(ctx, "replan", None).await;
        }
        PlatformEvent::HotkeyUp => {
            let test_mode = ctx.lock_shared().ovl_test_mode;
            let test_kind = ctx.lock_shared().ovl_test_kind;
            let mut ovl = ctx.lock_ovl();
            if ovl.picker {
                let n = pins_count(&ovl.live_data, test_mode, test_kind);
                if n > 0 {
                    ovl.picker_sel = if ovl.picker_sel == 0 {
                        n - 1
                    } else {
                        ovl.picker_sel - 1
                    };
                    ovl.mark_activity(&ctx.ovl_render_notify);
                }
            }
        }
        PlatformEvent::HotkeyDown => {
            let test_mode = ctx.lock_shared().ovl_test_mode;
            let test_kind = ctx.lock_shared().ovl_test_kind;
            let mut ovl = ctx.lock_ovl();
            if ovl.picker {
                let n = pins_count(&ovl.live_data, test_mode, test_kind);
                if n > 0 {
                    ovl.picker_sel = (ovl.picker_sel + 1) % n;
                    ovl.mark_activity(&ctx.ovl_render_notify);
                }
            }
        }
        PlatformEvent::HotkeyEnter => {
            let (test_mode, test_kind) = {
                let st = ctx.lock_shared();
                (st.ovl_test_mode, st.ovl_test_kind)
            };
            let picked_id = {
                let ovl = ctx.lock_ovl();
                if ovl.picker {
                    pin_id_at(&ovl.live_data, ovl.picker_sel, test_mode, test_kind)
                } else {
                    None
                }
            };
            if ctx.lock_ovl().picker {
                close_picker_and_restore_lock(ctx);
            }
            if let Some(id) = picked_id {
                send_overlay_route_cmd(ctx, "pick", Some(id)).await;
            }
        }
        PlatformEvent::OverlayHit { cmd, id } => {
            handle_overlay_hit(ctx, &cmd, &id).await;
        }
        PlatformEvent::OverlayMoved { x, y } => {
            {
                let mut st = ctx.lock_shared();
                st.cfg.ovl_zone = "custom".to_string();
                st.cfg.ovl_x = Some(x);
                st.cfg.ovl_y = Some(y);
                st.save_cfg();
            }
            ctx.lock_ovl().mark_activity(&ctx.ovl_render_notify);
        }
        PlatformEvent::DisplaysChanged => {
            let mons = tokio::task::spawn_blocking(list_monitors)
                .await
                .unwrap_or_default();
            if !mons.is_empty() {
                ctx.lock_shared().monitors = mons;
            }
            ctx.lock_ovl().mark_dirty(&ctx.ovl_render_notify);
        }
        PlatformEvent::TrayOpen | PlatformEvent::IpcShow => {
            ctx.lock_shared().show_window_req = true;
            ctx.notify_headless_wake();
            cd_platform::wake_app_window_show();
        }
        PlatformEvent::TrayToggleTopmost | PlatformEvent::IpcPin => {
            handle_ui_command(ctx, UiCommand::ToggleTopmost).await;
        }
        PlatformEvent::TrayToggleCompact => {
            handle_ui_command(ctx, UiCommand::ToggleCompact).await;
            ctx.lock_shared().show_window_req = true;
            ctx.notify_headless_wake();
            cd_platform::wake_app_window_show();
        }
        PlatformEvent::IpcCompact => {
            handle_ui_command(ctx, UiCommand::ToggleCompact).await;
        }
        PlatformEvent::IpcToggleZen => {
            {
                let mut st = ctx.lock_shared();
                st.cfg.ovl_zen = !st.cfg.ovl_zen;
                st.save_cfg();
            }
            ctx.lock_ovl().mark_activity(&ctx.ovl_render_notify);
        }
        PlatformEvent::TrayQuit => {
            handle_ui_command(ctx, UiCommand::Quit).await;
        }
    }
}

fn close_picker_and_restore_lock(ctx: &AppContext) {
    let restore_lock = {
        let mut ovl = ctx.lock_ovl();
        let was_locked = ovl.was_locked_before_picker;
        ovl.picker = false;
        ovl.was_locked_before_picker = false;
        ovl.mark_activity(&ctx.ovl_render_notify);
        was_locked
    };
    if restore_lock {
        ctx.lock_shared().ovl_locked = true;
        ctx.sync_platform_handles();
    }
}

fn reset_account_overlay_state(ctx: &AppContext) {
    let restore_lock = {
        let mut ovl = ctx.lock_ovl();
        let was_locked = ovl.picker && ovl.was_locked_before_picker;
        ovl.live_data = Value::Null;
        ovl.last_cm_sig.clear();
        ovl.last_rev = 0;
        ovl.grid_stage = 0;
        ovl.grid_stage_manual = false;
        ovl.grid_override = None;
        ovl.grid_manual = false;
        ovl.picker = false;
        ovl.picker_sel = 0;
        ovl.was_locked_before_picker = false;
        ovl.replan_waiting = false;
        ovl.replan_ack_rev = None;
        ovl.offline_noted = false;
        ovl.note = None;
        ovl.note_until = None;
        ovl.grid_hold_until = None;
        ovl.autostep_done.clear();
        ovl.autostep_in_flight = None;
        ovl.last_auto_step_key.clear();
        ovl.last_auto_step_at = None;
        ovl.route_gen = ovl.route_gen.wrapping_add(1);
        ovl.mark_dirty(&ctx.ovl_render_notify);
        was_locked
    };
    if restore_lock {
        ctx.lock_shared().ovl_locked = true;
    }
    ctx.lock_visit().reset("");
    ctx.deck_leg_track
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

fn apply_live_data(ctx: &AppContext, data: Value) -> LiveDataUpdate {
    let res = {
        let mut ovl = ctx.lock_ovl();
        ovl.update_live_data(data, &ctx.ovl_render_notify)
    };
    match &res {
        LiveDataUpdate::RouteChanged { new_aid } => {
            ctx.lock_visit().reset(new_aid);
            ctx.deck_leg_track
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
        }
        LiveDataUpdate::StepRewound { aid, new_step } => {
            ctx.lock_visit().rewind_to(aid, *new_step);
        }
        _ => {}
    }
    res
}

async fn handle_overlay_hit(ctx: &AppContext, cmd: &str, id: &str) {
    match cmd {
        "lock" => {
            let next = !ctx.lock_shared().ovl_locked;
            handle_ui_command(ctx, UiCommand::SetOverlayLocked(next)).await;
        }
        "reset_pos" => {
            handle_ui_command(ctx, UiCommand::ResetOverlayPosition).await;
        }
        "picker" => {
            if ctx.lock_ovl().picker {
                close_picker_and_restore_lock(ctx);
            } else {
                let mut ovl = ctx.lock_ovl();
                ovl.picker = true;
                ovl.picker_sel = 0;
                ovl.was_locked_before_picker = false;
                ovl.mark_activity(&ctx.ovl_render_notify);
            }
        }
        "pick" => {
            close_picker_and_restore_lock(ctx);
            if !id.is_empty() {
                send_overlay_route_cmd(ctx, "pick", Some(id.to_string())).await;
            }
        }
        "prev" => {
            send_overlay_route_cmd(ctx, "prev", None).await;
        }
        "next" => {
            send_overlay_route_cmd(ctx, "next", None).await;
        }
        "stop" => {
            send_overlay_route_cmd(ctx, "stop", None).await;
        }
        "replan" => {
            send_overlay_route_cmd(ctx, "replan", None).await;
        }
        "grid_toggle" => {
            let mut ovl = ctx.lock_ovl();
            let next = !ovl.last_want_grid;
            ovl.grid_override = Some(next);
            if !next {
                ovl.grid_hold_until = None;
            }
            ovl.mark_activity(&ctx.ovl_render_notify);
        }
        "grid_stage" => {
            if let Ok(stg) = id.trim().parse::<usize>() {
                let mut ovl = ctx.lock_ovl();
                ovl.grid_stage = stg;
                ovl.grid_stage_manual = true;
                ovl.mark_activity(&ctx.ovl_render_notify);
            }
        }
        "grid_cam" => {
            let mut ovl = ctx.lock_ovl();
            ovl.grid_cam = (ovl.grid_cam + 1) % 3;
            ovl.mark_activity(&ctx.ovl_render_notify);
        }
        _ => {}
    }
}

async fn execute_overlay_route_cmd(
    ctx: &AppContext,
    cmd: &str,
    id: Option<String>,
    allow_in_test_mode: bool,
) -> Result<Value, String> {
    let (test_mode, url, code, lang, req_gen) = {
        let st = ctx.lock_shared();
        (
            st.ovl_test_mode,
            st.cfg.url.clone(),
            st.cfg.code.clone(),
            st.cfg.effective_lang(),
            ctx.pair_gen.load(Ordering::Acquire),
        )
    };
    if test_mode && !allow_in_test_mode {
        return Err("test mode active".to_string());
    }
    if !cd_core::config::is_valid_pair_code(&code) {
        return Err(t_or(lang, "bad_code").to_string());
    }
    let (start_route_gen, active_id, from_step) = {
        let mut ovl = ctx.lock_ovl();
        let active_obj = ovl.live_data.get("active").and_then(Value::as_object);
        let has_stops = active_obj
            .and_then(|a| a.get("stops"))
            .and_then(Value::as_array)
            .is_some_and(|s| !s.is_empty());
        let cur_id = active_obj
            .and_then(|a| a.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        if matches!(cmd, "next" | "prev" | "replan" | "stop")
            && (!has_stops || (matches!(cmd, "next" | "prev") && cur_id.is_none()))
        {
            return Err(t_or(lang, "ov_none").to_string());
        }

        let step = if matches!(cmd, "next" | "prev") {
            active_obj.map(|a| a.get("step").and_then(Value::as_u64).unwrap_or(0) as usize)
        } else {
            None
        };

        let start_gen = if cmd == "replan" {
            ovl.replan_waiting = false;
            ovl.replan_ack_rev = None;
            ovl.set_note(t_or(lang, "ov_replan_wait"), 10, &ctx.ovl_render_notify);
            ovl.route_gen
        } else {
            0
        };
        (start_gen, cur_id, step)
    };

    let eff_id = if matches!(cmd, "next" | "prev") {
        id.as_deref().or(active_id.as_deref())
    } else {
        id.as_deref()
    };

    match ctx
        .sync
        .post_overlay_cmd_for_gen(&url, &code, cmd, eff_id, from_step, req_gen)
        .await
    {
        Ok(val) => {
            if !ctx.clear_pair_stale_if_gen(req_gen) {
                return Ok(json!({ "ok": true, "web": false }));
            }
            let web = val.get("web").and_then(Value::as_bool).unwrap_or(false);
            ctx.wake_flush_if_alive(req_gen, web);
            let mut extra_msg: Option<String> = None;
            if cmd == "replan" && !web {
                let note = t_or(lang, "ov_replan_web");
                extra_msg = Some(note.to_string());
                let mut ovl = ctx.lock_ovl();
                ovl.replan_waiting = false;
                ovl.replan_ack_rev = None;
                ovl.set_note(note, 12, &ctx.ovl_render_notify);
            }
            if cmd == "replan" && web {
                // Arm `replan_waiting` AFTER POST ACK using `ack_rev` + `start_route_gen` so an
                // overlapping poll cannot prematurely dismiss the note on `rev == ack_rev` OR leave
                // the note stuck if the browser's recalculated route (`last_rev > ack_rev`) already landed.
                let ack_rev = val.get("rev").and_then(Value::as_i64);
                let mut ovl = ctx.lock_ovl();
                if ovl.route_gen != start_route_gen {
                    ovl.replan_waiting = false;
                    ovl.replan_ack_rev = None;
                    ovl.clear_note(&ctx.ovl_render_notify);
                } else if let Some(ar) = ack_rev {
                    if ovl.last_rev > ar {
                        ovl.replan_waiting = false;
                        ovl.replan_ack_rev = None;
                        ovl.clear_note(&ctx.ovl_render_notify);
                    } else {
                        if ar > ovl.last_rev {
                            ovl.last_rev = ar;
                        }
                        ovl.replan_waiting = true;
                        ovl.replan_ack_rev = Some(ar);
                    }
                } else {
                    ovl.replan_waiting = true;
                    ovl.replan_ack_rev = None;
                }
            } else if val.get("active").is_some() || val.get("pins").is_some() {
                apply_live_data(ctx, val);
            } else {
                ctx.ovl_poll_notify.notify_one();
            }
            if let Some(msg) = extra_msg {
                Ok(json!({ "ok": true, "web": web, "msg": msg }))
            } else {
                Ok(json!({ "ok": true, "web": web }))
            }
        }
        Err(SyncError::PairStale) => {
            if ctx.mark_pair_stale_if_gen(req_gen, lang, false) {
                let mut ovl = ctx.lock_ovl();
                ovl.replan_waiting = false;
                ovl.replan_ack_rev = None;
                ovl.set_note(t_or(lang, "pair_stale_ovl"), 15, &ctx.ovl_render_notify);
            }
            Err(t_or(lang, "pair_stale_ovl").to_string())
        }
        Err(e) => {
            if cmd == "replan" {
                let mut ovl = ctx.lock_ovl();
                ovl.replan_waiting = false;
                ovl.replan_ack_rev = None;
                ovl.clear_note(&ctx.ovl_render_notify);
            }
            let err_str = e.to_string();
            let mut st = ctx.lock_shared();
            st.push_log(tf(lang, "ov_cmd_fail", &[&err_str]));
            drop(st);
            ctx.request_ui_repaint();
            Err(err_str)
        }
    }
}

async fn send_overlay_route_cmd(ctx: &AppContext, cmd: &str, id: Option<String>) {
    let (test_mode, code) = {
        let st = ctx.lock_shared();
        (st.ovl_test_mode, st.cfg.code.clone())
    };
    if test_mode || !cd_core::config::is_valid_pair_code(&code) {
        return;
    }
    let c = ctx.clone();
    let cmd_owned = cmd.to_string();
    tokio::spawn(async move {
        let _ = execute_overlay_route_cmd(&c, &cmd_owned, id, false).await;
    });
}

fn start_scanner(ctx: &AppContext, resume_manual_scan: bool) {
    // When pair is stale, offload the re-verification ping into a coalesced task so a 10s
    // network timeout never stalls command_and_platform_loop.
    let stale_probe = {
        let st = ctx.lock_shared();
        if st.pair_stale
            && !st.offline_demo
            && st.cfg.is_valid_code()
            && !ctx.sync.is_rate_limited()
        {
            Some((
                st.cfg.url.clone(),
                st.cfg.code.clone(),
                ctx.pair_gen.load(Ordering::Acquire),
            ))
        } else {
            None
        }
    };
    if let Some((probe_url, probe_code, probe_gen)) = stale_probe {
        if resume_manual_scan {
            ctx.stale_probe_resume_scan.store(true, Ordering::Release);
        }
        if let Some(guard) = try_acquire_flag(&ctx.stale_probe_in_flight) {
            let c = ctx.clone();
            tokio::spawn(async move {
                let _guard = guard;
                let mut reverified = false;
                if let Ok(resp) = c.sync.ping_for_gen(&probe_url, &probe_code, probe_gen).await {
                    if c.clear_pair_stale_if_gen(probe_gen) {
                        c.wake_flush_if_alive(probe_gen, resp.web);
                        c.ovl_poll_notify.notify_one();
                        reverified = true;
                    }
                }
                let want_scan = c.stale_probe_resume_scan.swap(false, Ordering::AcqRel);
                // Abort if pair code or URL changed while the stale-pair ping was in flight.
                if c.pair_gen.load(Ordering::Acquire) != probe_gen {
                    return;
                }
                let started = finish_start_scanner(&c, reverified, Some(probe_gen));
                if started && want_scan && c.pair_gen.load(Ordering::Acquire) == probe_gen {
                    trigger_scan(&c, false);
                }
                c.request_ui_repaint();
            });
        }
        return;
    }

    let _ = finish_start_scanner(ctx, false, None);
}

async fn start_scanner_blocking_probe(ctx: &AppContext) -> Result<(), String> {
    let stale_probe = {
        let st = ctx.lock_shared();
        if st.pair_stale
            && !st.offline_demo
            && st.cfg.is_valid_code()
            && !ctx.sync.is_rate_limited()
        {
            Some((
                st.cfg.url.clone(),
                st.cfg.code.clone(),
                ctx.pair_gen.load(Ordering::Acquire),
                st.cfg.effective_lang(),
            ))
        } else {
            None
        }
    };
    let mut reverified_now = false;
    let mut expected_gen = None;
    if let Some((probe_url, probe_code, probe_gen, probe_lang)) = stale_probe {
        if let Ok(resp) = ctx
            .sync
            .ping_for_gen(&probe_url, &probe_code, probe_gen)
            .await
        {
            if ctx.clear_pair_stale_if_gen(probe_gen) {
                ctx.wake_flush_if_alive(probe_gen, resp.web);
                ctx.ovl_poll_notify.notify_one();
                reverified_now = true;
            }
        }
        // Abort if pair code or URL changed while the stale-pair ping was in flight.
        if ctx.pair_gen.load(Ordering::Acquire) != probe_gen {
            let err_key = if ctx.lock_shared().cfg.is_valid_code() {
                "pair_stale_ovl"
            } else {
                "bad_code"
            };
            return Err(t_or(probe_lang, err_key).to_string());
        }
        expected_gen = Some(probe_gen);
    }
    let started = finish_start_scanner(ctx, reverified_now, expected_gen);
    if let Some(probe_gen) = expected_gen {
        if !started && ctx.pair_gen.load(Ordering::Acquire) != probe_gen {
            let (lang, valid) = {
                let st = ctx.lock_shared();
                (st.cfg.effective_lang(), st.cfg.is_valid_code())
            };
            return Err(
                t_or(lang, if valid { "pair_stale_ovl" } else { "bad_code" }).to_string(),
            );
        }
    }
    Ok(())
}

enum StartOutcome {
    Aborted,
    Invalid { compact_cleared: bool },
    Started {
        url: String,
        code: String,
        lang: Lang,
        req_gen: u64,
    },
}

fn finish_start_scanner(
    ctx: &AppContext,
    reverified_now: bool,
    expected_gen: Option<u64>,
) -> bool {
    let outcome = {
        let mut st = ctx.lock_shared();
        if expected_gen.is_some_and(|exp| ctx.pair_gen.load(Ordering::Acquire) != exp) {
            StartOutcome::Aborted
        } else {
            let lang = st.cfg.effective_lang();
            if !st.cfg.is_valid_code() || st.pair_stale {
                let (title_k, sub_k) = if st.pair_stale {
                    ("pair_stale", "pair_stale_ovl")
                } else {
                    ("pair_missing", "bad_code")
                };
                st.push_log(t_or(lang, sub_k));
                st.status = ScannerStatus::Warn;
                st.status_title = t_or(lang, title_k).to_string();
                st.status_sub = t_or(lang, sub_k).to_string();
                let was_compact = st.cfg.compact;
                if was_compact {
                    st.cfg.compact = false;
                    st.save_cfg();
                }
                st.switch_page_req = Some(4);
                StartOutcome::Invalid {
                    compact_cleared: was_compact,
                }
            } else {
                st.running = true;
                st.last_print = None;
                st.refresh_status_texts();
                let msg = format_started_log(&st.cfg, lang, cfg!(windows));
                st.push_log(msg);
                StartOutcome::Started {
                    url: st.cfg.url.clone(),
                    code: st.cfg.code.clone(),
                    lang,
                    req_gen: ctx.pair_gen.load(Ordering::Acquire),
                }
            }
        }
    };
    let (url, code, lang, req_gen) = match outcome {
        StartOutcome::Aborted => return false,
        StartOutcome::Invalid { compact_cleared } => {
            if compact_cleared {
                ctx.sync_platform_handles();
            }
            ctx.play_if_enabled(SoundKind::Error);
            return false;
        }
        StartOutcome::Started {
            url,
            code,
            lang,
            req_gen,
        } => (url, code, lang, req_gen),
    };
    ctx.play_if_enabled(SoundKind::On);
    ctx.sync_platform_handles();

    if !reverified_now {
        spawn_pair_validation_ping(ctx, req_gen, url, code, lang);
    }
    true
}

fn spawn_pair_validation_ping(
    ctx: &AppContext,
    req_gen: u64,
    url: String,
    code: String,
    lang: Lang,
) {
    let c = ctx.clone();
    tokio::spawn(async move {
        match c.sync.ping_for_gen(&url, &code, req_gen).await {
            Ok(resp) => {
                if !c.clear_pair_stale_if_gen(req_gen) {
                    return;
                }
                c.wake_flush_if_alive(req_gen, resp.web);
                c.request_ui_repaint();
            }
            Err(SyncError::PairStale) => {
                let _ = c.mark_pair_stale_if_gen(req_gen, lang, true);
            }
            Err(_) => {}
        }
    });
}

fn stop_scanner(ctx: &AppContext) {
    {
        let mut st = ctx.lock_shared();
        st.running = false;
        st.last_print = None;
        let lang = st.cfg.effective_lang();
        st.push_log(t_or(lang, "stopped_log"));
        st.refresh_status_texts();
    }
    ctx.play_if_enabled(SoundKind::Off);
    ctx.sync_platform_handles();
}

async fn apply_saved_config(ctx: &AppContext, mut new_cfg: Config) {
    new_cfg.normalize();
    let (
        old_cfg,
        code_changed,
        url_changed,
        screen_changed,
        autostart_changed,
        tel_changed,
        deck_changed,
        gamelog_changed,
        ovl_changed,
        ovl_turned_off,
        req_gen,
    ) = {
        let mut st = ctx.lock_shared();
        let old = st.cfg.clone();
        let code_changed = new_cfg.code != old.code;
        let url_changed = new_cfg.url != old.url;
        let screen_changed = new_cfg.screen != old.screen;
        let autostart_changed = new_cfg.autostart != old.autostart;
        let tel_changed = new_cfg.tel_on != old.tel_on
            || new_cfg.tel_pass != old.tel_pass
            || new_cfg.tel_addr != old.tel_addr;
        let deck_changed = new_cfg.deck_on != old.deck_on
            || new_cfg.deck_lan != old.deck_lan
            || new_cfg.deck_port != old.deck_port;
        let gamelog_changed =
            new_cfg.gamelog != old.gamelog || new_cfg.gamelog_path != old.gamelog_path;
        let lang_changed = new_cfg.lang != old.lang;
        let topmost_changed = new_cfg.topmost != old.topmost;
        if topmost_changed {
            new_cfg.pinned = new_cfg.topmost;
        }
        let ovl_turned_off = !new_cfg.overlay && old.overlay;
        let ovl_changed = new_cfg.overlay != old.overlay
            || new_cfg.ovl_locked != old.ovl_locked
            || new_cfg.ovl_theme != old.ovl_theme
            || new_cfg.ovl_opacity != old.ovl_opacity
            || new_cfg.ovl_ship_bar != old.ovl_ship_bar
            || new_cfg.ovl_ghost != old.ovl_ghost
            || new_cfg.ovl_autohide != old.ovl_autohide
            || new_cfg.ovl_zone != old.ovl_zone
            || new_cfg.ovl_x != old.ovl_x
            || new_cfg.ovl_y != old.ovl_y
            || new_cfg.ovl_monitor != old.ovl_monitor
            || new_cfg.ovl_zen != old.ovl_zen
            || new_cfg.ovl_oled != old.ovl_oled
            || new_cfg.ovl_exclude_capture != old.ovl_exclude_capture
            || lang_changed
            || new_cfg.tel_speed_unit != old.tel_speed_unit;

        st.cfg = new_cfg.clone();
        st.ovl_locked = new_cfg.ovl_locked;
        if ovl_turned_off {
            st.ovl_test_mode = false;
        }
        if tel_changed && !new_cfg.tel_on {
            st.tel_status = TelemetryStatus::Off;
            st.tel_state = None;
        } else if tel_changed && new_cfg.tel_on && st.tel_status == TelemetryStatus::Off {
            st.tel_status = TelemetryStatus::Waiting;
        }
        let req_gen = if code_changed || url_changed {
            st.pair_stale = false;
            st.last_print = None;
            if !st.cfg.is_valid_code() && st.running {
                st.running = false;
            }
            ctx.bump_pair_gen_locked(&mut st)
        } else {
            0
        };
        if topmost_changed && new_cfg.topmost && st.is_wayland && !st.wayland_topmost_noted {
            st.wayland_topmost_noted = true;
            let lang = st.cfg.effective_lang();
            st.push_log(t_or(lang, "topmost_wayland_note"));
        }
        st.save_cfg();
        if lang_changed {
            st.refresh_localized_texts();
        } else {
            st.refresh_status_texts();
        }
        (
            old,
            code_changed,
            url_changed,
            screen_changed,
            autostart_changed,
            tel_changed,
            deck_changed,
            gamelog_changed,
            ovl_changed,
            ovl_turned_off,
            req_gen,
        )
    };

    if code_changed || url_changed {
        ctx.paddle.clear_roi_cache();
        reset_account_overlay_state(ctx);
        ctx.ovl_poll_notify.notify_one();
        ctx.flush_notify.notify_one();
        if new_cfg.is_valid_code() {
            spawn_pair_validation_ping(
                ctx,
                req_gen,
                new_cfg.url.clone(),
                new_cfg.code.clone(),
                new_cfg.effective_lang(),
            );
        }
    } else if screen_changed {
        ctx.paddle.clear_roi_cache();
    }
    if url_changed {
        let c = ctx.clone();
        tokio::spawn(async move {
            refresh_auto_load_cache(&c).await;
        });
    }
    if autostart_changed {
        let en = new_cfg.autostart;
        let prev = old_cfg.autostart;
        let res = tokio::task::spawn_blocking(move || set_autostart(en)).await;
        if let Ok(Err(e)) = res {
            let mut st = ctx.lock_shared();
            st.cfg.autostart = prev;
            st.push_log(format!("Autostart: {e}"));
            st.save_cfg();
        } else if let Err(e) = res {
            let mut st = ctx.lock_shared();
            st.cfg.autostart = prev;
            st.push_log(format!("Autostart: {e}"));
            st.save_cfg();
        }
    }
    if tel_changed {
        ctx.tel_client
            .configure(new_cfg.tel_on, &new_cfg.tel_pass, &new_cfg.tel_addr);
    }
    if deck_changed {
        sync_deck_server(ctx).await;
    }
    if gamelog_changed {
        if !new_cfg.gamelog {
            *ctx.gamelog_watcher.lock().unwrap_or_else(|e| e.into_inner()) = None;
            ctx.lock_shared().gamelog_path = None;
        } else {
            ctx.glog_rescan_notify.notify_one();
        }
    }
    if ovl_changed {
        let (should_hide, restore_lock) = {
            let mut ovl = ctx.lock_ovl();
            let mut hide = false;
            let mut restore = false;
            if !new_cfg.ovl_oled {
                ovl.clear_oled_idle();
            }
            if ovl_turned_off {
                if ovl.picker && ovl.was_locked_before_picker && new_cfg.ovl_locked == old_cfg.ovl_locked {
                    restore = true;
                }
                ovl.picker = false;
                ovl.was_locked_before_picker = false;
                ovl.grid_override = None;
                ovl.grid_manual = false;
                ovl.grid_stage = 0;
                ovl.grid_stage_manual = false;
                ovl.grid_hold_until = None;
                if !ovl.peeking {
                    ovl.visible = false;
                    hide = true;
                }
            }
            ovl.mark_activity(&ctx.ovl_render_notify);
            (hide, restore)
        };
        if restore_lock {
            ctx.lock_shared().ovl_locked = true;
        }
        if should_hide {
            ctx.overlay_win.hide();
        } else if new_cfg.overlay {
            ctx.ovl_poll_notify.notify_one();
        }
    }

    ctx.sync_platform_handles();
}

// ============================================================================
// Scan Trigger & Serialized Scan Worker
// ============================================================================

async fn capture_manual_scan_reserved(
    ctx: &AppContext,
    shot_method: String,
    screen: String,
    lang: Lang,
    was_busy: bool,
    guard: ManualReservationGuard,
) -> Result<(), String> {
    let cap = {
        let _cap_guard = ctx.capture_lock.lock().await;
        tokio::task::spawn_blocking(move || {
            let res = capture_screen(&shot_method, &screen)?;
            let captured_at_ms = chrono::Utc::now().timestamp_millis();
            Ok::<_, String>((res, captured_at_ms))
        })
        .await
    };
    match cap {
        Ok(Ok((res, captured_at_ms))) => {
            ctx.play_if_enabled(SoundKind::Shot);
            let tel = snapshot_scan_telemetry(ctx.lock_shared().tel_state.as_ref(), captured_at_ms);
            let (waiting, is_busy_now) = guard.commit(Some(res.image), captured_at_ms, tel);
            if (was_busy || is_busy_now) && waiting > 0 {
                ctx.lock_shared()
                    .push_log(tf(lang, "held", &[&waiting.to_string()]));
                ctx.request_ui_repaint();
            }
            ctx.scan_notify.notify_one();
            Ok(())
        }
        Ok(Err(e)) => {
            drop(guard);
            let msg = format!("{} ({e})", t_or(lang, "no_shot"));
            ctx.lock_shared().push_log(&msg);
            ctx.request_ui_repaint();
            ctx.play_if_enabled(SoundKind::Error);
            Err(msg)
        }
        Err(_) => {
            drop(guard);
            Err(t_or(lang, "no_shot").to_string())
        }
    }
}

fn trigger_scan(ctx: &AppContext, auto: bool) {
    let (valid, running, pair_stale, shot_method, screen, lang) = {
        let st = ctx.lock_shared();
        (
            st.cfg.is_valid_code(),
            st.running,
            st.pair_stale,
            st.cfg.shot.clone(),
            st.cfg.screen.clone(),
            st.cfg.effective_lang(),
        )
    };

    if !valid || pair_stale {
        if !auto {
            let mut st = ctx.lock_shared();
            st.push_log(t_or(
                lang,
                if pair_stale { "pair_stale_ovl" } else { "bad_code" },
            ));
            st.refresh_status_texts();
            drop(st);
            ctx.play_if_enabled(SoundKind::Error);
        }
        return;
    }

    if auto {
        if !running {
            return;
        }
        let queued = ctx
            .scan_backlog
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_auto();
        if queued {
            ctx.scan_notify.notify_one();
        }
        return;
    }

    // Manual scan: reserve a slot up front so rapid presses respect the strict cap of 6
    // and serialize OS screen captures via `capture_lock`.
    let was_busy = {
        let mut bl = ctx.scan_backlog.lock().unwrap_or_else(|e| e.into_inner());
        match bl.try_reserve_manual() {
            Ok(b) => b,
            Err(()) => {
                drop(bl);
                ctx.lock_shared().push_log(t_or(lang, "busy"));
                return;
            }
        }
    };

    let guard = ManualReservationGuard::new(Arc::clone(&ctx.scan_backlog));
    let c = ctx.clone();
    tokio::spawn(async move {
        let _ = capture_manual_scan_reserved(&c, shot_method, screen, lang, was_busy, guard).await;
    });
}

async fn scan_worker_loop(ctx: AppContext, mut shutdown_rx: watch::Receiver<bool>) {
    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        let next_job = {
            ctx.scan_backlog
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pop_next()
        };
        let Some(job) = next_job else {
            tokio::select! {
                biased;
                res = shutdown_rx.changed() => {
                    if res.is_err() || *shutdown_rx.borrow() { break; }
                }
                () = ctx.scan_notify.notified() => {}
            }
            continue;
        };

        process_scan_job(&ctx, job).await;

        let became_idle = {
            ctx.scan_backlog
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .mark_idle_if_empty()
        };
        if became_idle {
            let mut st = ctx.lock_shared();
            finish_scan_worker_idle(&mut st);
            drop(st);
            ctx.request_ui_repaint();
        }
    }
}

enum PrepOcrOutcome {
    SkippedSameFrame,
    BlackFrame,
    NotTerminal,
    OcrFailed(String),
    Ready {
        payload: Value,
        hdr_normalized: bool,
        fingerprint: Vec<u8>,
    },
}

async fn process_scan_job(ctx: &AppContext, job: ScanJob) {
    let auto = job.auto;
    let (cfg, lang, prev_print, running, mut req_gen) = {
        let st = ctx.lock_shared();
        (
            st.cfg.clone(),
            st.cfg.effective_lang(),
            st.last_print.clone(),
            st.running,
            ctx.pair_gen.load(Ordering::Acquire),
        )
    };
    if auto && !running {
        return;
    }
    if !cfg.is_valid_code() {
        return;
    }
    let cur_url = cfg.url.clone();
    let mut cur_code = cfg.code.clone();

    let (raw_img, captured_at_ms, scan_tel) = match job.image {
        Some(img) => {
            let ts = if job.captured_at_ms > 0 {
                job.captured_at_ms
            } else {
                chrono::Utc::now().timestamp_millis()
            };
            (img, ts, job.tel)
        }
        None => {
            // Auto-scan captures only when Star Citizen is foreground, serialized via `capture_lock`.
            let shot = cfg.shot.clone();
            let screen = cfg.screen.clone();
            let cap = {
                let _cap_guard = ctx.capture_lock.lock().await;
                tokio::task::spawn_blocking(move || {
                    if auto && !is_star_citizen_foreground() {
                        return Ok(None);
                    }
                    capture_screen(&shot, &screen).map(|r| {
                        let ts = chrono::Utc::now().timestamp_millis();
                        Some((r.image, ts))
                    })
                })
                .await
            };
            match cap {
                Ok(Ok(Some((img, ts)))) => {
                    let tel = snapshot_scan_telemetry(ctx.lock_shared().tel_state.as_ref(), ts);
                    (img, ts, tel)
                }
                Ok(Ok(None)) => return,
                Ok(Err(e)) => {
                    if !auto {
                        ctx.lock_shared()
                            .push_log(format!("{} ({e})", t_or(lang, "no_shot")));
                        ctx.play_if_enabled(SoundKind::Error);
                    }
                    return;
                }
                Err(_) => return,
            }
        }
    };

    {
        let mut st = ctx.lock_shared();
        st.busy = true;
        if !auto || !matches!(st.status, ScannerStatus::Warn | ScannerStatus::Bad) {
            st.status = ScannerStatus::Reading;
            st.status_title = t_or(lang, "reading").to_string();
        }
    }
    ctx.request_ui_repaint();

    let paddle = Arc::clone(&ctx.paddle);
    let pair_code = cfg.code.clone();
    let lang_code = lang.code().to_string();

    let prep_res = tokio::task::spawn_blocking(move || -> PrepOcrOutcome {
        // Fingerprint raw capture before HDR detection so identical auto-scan frames skip both HDR and ONNX.
        let fp = fingerprint_40x24(&raw_img);
        if auto && prev_print.as_deref() == Some(fp.as_slice()) {
            return PrepOcrOutcome::SkippedSameFrame;
        }

        let hdr = prepare_ocr_image(&raw_img);
        let ocr_img: &RgbImage = match hdr.status {
            HdrStatus::Black => return PrepOcrOutcome::BlackFrame,
            HdrStatus::Hdr | HdrStatus::Normal => match hdr.image.as_deref() {
                Some(img) => img,
                None => return PrepOcrOutcome::BlackFrame,
            },
        };
        let hdr_normalized = hdr.status == HdrStatus::Hdr;

        let ocr_out = match paddle.read(ocr_img) {
            Ok(o) => o,
            Err(e) => return PrepOcrOutcome::OcrFailed(e.to_string()),
        };

        // Gate terminal vocabulary strictly on auto-scans so manual mobiGlas Hauling Contract scans pass through.
        let joined = joined_text(&ocr_out);
        if !should_accept_ocr_text(auto, &joined) {
            // Wave-1/2 invariant: never commit `last_print` until terminal vocabulary matches.
            return PrepOcrOutcome::NotTerminal;
        }

        // Encode proof JPEG strictly from the ORIGINAL unstretched frame.
        let proof_b64 = encode_proof_jpeg(&raw_img, 1920, 78).unwrap_or_default();
        let ocr_json = ocr_out
            .to_json_value()
            .unwrap_or_else(|_| json!({ "ok": false, "engine": "paddle", "passes": [] }));

        let payload = build_scan_payload(
            &pair_code,
            &lang_code,
            auto,
            ocr_json,
            proof_b64,
            captured_at_ms,
            scan_tel.as_ref(),
        );

        PrepOcrOutcome::Ready {
            payload,
            hdr_normalized,
            fingerprint: fp,
        }
    })
    .await;

    let outcome = match prep_res {
        Ok(o) => o,
        Err(_) => return,
    };

    let (mut body, fingerprint) = match outcome {
        PrepOcrOutcome::SkippedSameFrame => return,
        PrepOcrOutcome::BlackFrame => {
            if !auto {
                let mut st = ctx.lock_shared();
                apply_black_frame_status(&mut st, lang);
                drop(st);
                ctx.play_if_enabled(SoundKind::HdrWarn);
            }
            return;
        }
        PrepOcrOutcome::OcrFailed(err_str) => {
            let should_sound = {
                let mut st = ctx.lock_shared();
                let same_err = st.ocr_error.as_deref() == Some(err_str.as_str());
                st.ocr_ready = false;
                st.ocr_error = Some(err_str.clone());
                if !auto || !same_err {
                    apply_ocr_failed_status(&mut st, lang, &err_str);
                }
                !auto
            };
            if should_sound {
                ctx.play_if_enabled(SoundKind::Error);
            }
            return;
        }
        PrepOcrOutcome::NotTerminal => {
            {
                let mut st = ctx.lock_shared();
                st.ocr_ready = true;
                st.ocr_error = None;
                if !auto {
                    st.push_log(t_or(lang, "no_term"));
                }
            }
            if !auto {
                ctx.play_if_enabled(SoundKind::Error);
            }
            return;
        }
        PrepOcrOutcome::Ready {
            payload,
            hdr_normalized,
            fingerprint,
        } => {
            let mut st = ctx.lock_shared();
            st.ocr_ready = true;
            st.ocr_error = None;
            if hdr_normalized && !auto {
                st.push_log(t_or(lang, "hdr_norm"));
            }
            (payload, fingerprint)
        }
    };

    // Re-check pair generation after OCR completed so account/URL changes mid-OCR never
    // send under an obsolete pair code or pollute the new account's dedup fingerprint.
    if ctx.pair_gen.load(Ordering::Acquire) != req_gen {
        if auto {
            return;
        }
        let (next_url, next_code, next_gen, next_valid) = {
            let st = ctx.lock_shared();
            (
                st.cfg.url.clone(),
                st.cfg.code.clone(),
                ctx.pair_gen.load(Ordering::Acquire),
                st.cfg.is_valid_code(),
            )
        };
        if !next_valid || next_url != cur_url {
            return;
        }
        if let Some(obj) = body.as_object_mut() {
            obj.insert("pair".to_string(), Value::String(next_code.clone()));
        }
        cur_code = next_code;
        req_gen = next_gen;
    }

    // Rate-limit guard before hitting the network.
    if ctx.sync.is_rate_limited() {
        if !auto {
            enqueue_manual_scan(ctx, body, lang, Some(t_or(lang, "rate_wait")), true).await;
        }
        return;
    }

    // Pre-send web-alive check when pair is stale, pending queue is non-empty, or > 30s since last web=true.
    let queue_non_empty = !ctx.pending_queue.lock().await.is_empty();
    if ctx.sync.is_pair_stale() || queue_non_empty || !ctx.sync.web_alive_within(30) {
        match ctx.sync.ping_for_gen(&cur_url, &cur_code, req_gen).await {
            Ok(ping) if !ping.web => {
                if !auto {
                    enqueue_manual_scan(ctx, body, lang, None, true).await;
                }
                return;
            }
            Ok(ping) => {
                if !ctx.clear_pair_stale_if_gen(req_gen) {
                    return;
                }
                if queue_non_empty && ping.web {
                    flush_pending_now(ctx, true).await;
                    // Preserve strict FIFO ordering if flush stopped early on rate-limit or backoff.
                    if !ctx.pending_queue.lock().await.is_empty() {
                        if !auto && !ctx.sync.is_pair_stale() {
                            if ctx.sync.is_rate_limited() {
                                enqueue_manual_scan(
                                    ctx,
                                    body,
                                    lang,
                                    Some(t_or(lang, "rate_wait")),
                                    false,
                                )
                                .await;
                            } else if ctx.sync.is_flush_backed_off() {
                                enqueue_manual_scan(
                                    ctx,
                                    body,
                                    lang,
                                    Some(t_or(lang, "unreach")),
                                    false,
                                )
                                .await;
                            } else {
                                enqueue_manual_scan(
                                    ctx,
                                    body,
                                    lang,
                                    Some(t_or(lang, "sending")),
                                    false,
                                )
                                .await;
                                ctx.flush_notify.notify_one();
                            }
                        }
                        return;
                    }
                }
            }
            Err(SyncError::PairStale) => {
                let _ = ctx.mark_pair_stale_if_gen(req_gen, lang, true);
                if !auto {
                    ctx.play_if_enabled(SoundKind::Error);
                }
                return;
            }
            Err(SyncError::RateLimited { .. }) => {
                if !auto {
                    enqueue_manual_scan(ctx, body, lang, Some(t_or(lang, "rate_wait")), true).await;
                }
                return;
            }
            Err(SyncError::ServerError { .. }) | Err(SyncError::Network(_)) => {
                if !auto {
                    enqueue_manual_scan(ctx, body, lang, Some(t_or(lang, "unreach")), true).await;
                }
                return;
            }
            Err(e) => {
                if !auto && ctx.pair_gen.load(Ordering::Acquire) == req_gen {
                    ctx.lock_shared()
                        .push_log(tf(lang, "send_fail", &[&e.to_string()]));
                    ctx.play_if_enabled(SoundKind::Error);
                }
                return;
            }
        }
    }

    // Send scan to `/api/pair/scan` (retry once without optional proof JPEG on HTTP 413).
    let mut send_body = body;
    let mut send_res = ctx.sync.send_scan_for_gen(&cur_url, &send_body, req_gen).await;
    if matches!(send_res, Err(SyncError::HttpError { status: 413, .. })) {
        let mut stripped = send_body.clone();
        let had_image = stripped
            .as_object_mut()
            .and_then(|o| o.remove("image"))
            .is_some();
        if had_image {
            send_res = ctx.sync.send_scan_for_gen(&cur_url, &stripped, req_gen).await;
            send_body = stripped;
        }
    }

    match send_res {
        Ok(resp) => {
            // Commit frame deduplication fingerprint ONLY after server accepts AND pair_gen matches.
            {
                let mut st = ctx.lock_shared();
                if ctx.pair_gen.load(Ordering::Acquire) == req_gen {
                    st.last_print = Some(fingerprint);
                }
            }
            if ctx.clear_pair_stale_if_gen(req_gen) {
                ctx.wake_flush_if_alive(req_gen, resp.web);
            }
            if resp.rows > 0 {
                let station_sfx = if resp.station.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", resp.station)
                };
                let now_hm = Local::now().format("%H:%M").to_string();
                let ok_msg = tf(lang, "rows_ok", &[&resp.rows.to_string(), &station_sfx]);
                let last_title = tf(lang, "last_ok", &[&resp.rows.to_string(), &now_hm]);
                let last_sub = if resp.station.is_empty() {
                    t_or(lang, "last_look").to_string()
                } else {
                    resp.station.clone()
                };
                {
                    let mut st = ctx.lock_shared();
                    st.last_scan_title = last_title;
                    st.last_scan_sub = last_sub;
                    if !st.pair_stale && matches!(st.status, ScannerStatus::Warn | ScannerStatus::Bad) {
                        st.status = ScannerStatus::Reading;
                    }
                    st.push_log(&ok_msg);
                }
                ctx.mark_trade_on_active_route(&resp.station);
                ctx.play_if_enabled(SoundKind::Success);
                let notify_msg = tf(
                    lang,
                    "rows_notify",
                    &[&resp.rows.to_string(), &station_sfx],
                );
                ctx.notify_if_enabled(&notify_msg);
            } else if let Some(note) = resp.note.filter(|s| !s.is_empty()) {
                if !auto {
                    ctx.lock_shared().push_log(note);
                    ctx.play_if_enabled(SoundKind::Error);
                }
            } else if let Some(err) = resp.error.filter(|s| !s.is_empty()) {
                if !auto {
                    ctx.lock_shared().push_log(err);
                    ctx.play_if_enabled(SoundKind::Error);
                }
            } else if !auto {
                ctx.lock_shared().push_log(t_or(lang, "no_term"));
                ctx.play_if_enabled(SoundKind::Error);
            }
        }
        Err(SyncError::PairStale) => {
            let _ = ctx.mark_pair_stale_if_gen(req_gen, lang, true);
            if !auto {
                ctx.play_if_enabled(SoundKind::Error);
            }
        }
        Err(SyncError::RateLimited { .. }) => {
            if !auto {
                enqueue_manual_scan(ctx, send_body, lang, Some(t_or(lang, "rate_wait")), true).await;
            }
        }
        Err(SyncError::ServerError { .. }) | Err(SyncError::Network(_)) => {
            if !auto {
                enqueue_manual_scan(ctx, send_body, lang, Some(t_or(lang, "unreach")), true).await;
            }
        }
        Err(e) => {
            if !auto && ctx.pair_gen.load(Ordering::Acquire) == req_gen {
                ctx.lock_shared()
                    .push_log(tf(lang, "send_fail", &[&e.to_string()]));
                ctx.play_if_enabled(SoundKind::Error);
            }
        }
    }
}

async fn enqueue_manual_scan(
    ctx: &AppContext,
    body: Value,
    lang: Lang,
    custom_log: Option<&str>,
    notify_offline: bool,
) {
    // Update `st.pending_count` while holding `pending_queue` lock (acyclic order: pending_queue -> shared)
    // so concurrent flush completion cannot leave `pending_count` stuck out of sync.
    {
        let mut q = ctx.pending_queue.lock().await;
        let persist_err = q.try_enqueue(body).err();
        let count = q.len();
        let mut st = ctx.lock_shared();
        st.pending_count = count;
        if let Some(err) = persist_err {
            st.push_log(format!("pending.json: {err}"));
        }
        let msg = custom_log
            .map(ToString::to_string)
            .unwrap_or_else(|| tf(lang, "q_log", &[&count.to_string()]));
        st.push_log(msg);
        st.refresh_status_texts();
    }
    ctx.request_ui_repaint();
    if notify_offline {
        ctx.play_if_enabled(SoundKind::Queued);
        ctx.notify_if_enabled(t_or(lang, "q_notify"));
    }
}

async fn flush_pending_now(ctx: &AppContext, wait_for_lock: bool) {
    let _flush_guard = if wait_for_lock {
        ctx.flush_lock.lock().await
    } else {
        match ctx.flush_lock.try_lock() {
            Ok(g) => g,
            Err(_) => return,
        }
    };

    let (init_url, init_code, init_lang, init_gen) = {
        let st = ctx.lock_shared();
        (
            st.cfg.url.clone(),
            st.cfg.code.clone(),
            st.cfg.effective_lang(),
            ctx.pair_gen.load(Ordering::Acquire),
        )
    };
    if !cd_core::config::is_valid_pair_code(&init_code)
        || ctx.sync.is_rate_limited()
        || ctx.sync.is_flush_backed_off()
    {
        return;
    }

    {
        let q = ctx.pending_queue.lock().await;
        if q.is_empty() {
            let mut st = ctx.lock_shared();
            if st.pending_count != 0 {
                st.pending_count = 0;
                st.refresh_status_texts();
                drop(st);
                ctx.request_ui_repaint();
            }
            return;
        }
    }

    let set_backoff_if_gen = |secs: u64, expected_gen: u64| {
        let gen_changed = {
            let _st = ctx.lock_shared();
            if ctx.pair_gen.load(Ordering::Acquire) == expected_gen {
                ctx.sync.set_flush_backoff(secs);
                false
            } else {
                true
            }
        };
        if gen_changed {
            ctx.flush_notify.notify_one();
        }
    };

    if ctx.sync.is_pair_stale() || !ctx.sync.web_alive_within(12) {
        match ctx.sync.ping_for_gen(&init_url, &init_code, init_gen).await {
            Ok(p) if p.web => {
                if !ctx.clear_pair_stale_if_gen(init_gen) {
                    ctx.flush_notify.notify_one();
                    return;
                }
            }
            Ok(_) => {
                if ctx.pair_gen.load(Ordering::Acquire) != init_gen {
                    ctx.flush_notify.notify_one();
                }
                return;
            }
            Err(SyncError::PairStale) => {
                set_backoff_if_gen(60, init_gen);
                let _ = ctx.mark_pair_stale_if_gen(init_gen, init_lang, true);
                return;
            }
            Err(SyncError::Forbidden(_))
            | Err(SyncError::InvalidInput(_))
            | Err(SyncError::InvalidJson(_)) => {
                set_backoff_if_gen(60, init_gen);
                return;
            }
            Err(SyncError::ServerError { .. }) | Err(SyncError::Network(_)) => {
                set_backoff_if_gen(15, init_gen);
                return;
            }
            Err(_) => {
                if ctx.pair_gen.load(Ordering::Acquire) != init_gen {
                    ctx.flush_notify.notify_one();
                }
                return;
            }
        }
    }

    let mut sent = 0usize;
    let mut stop_reason = FlushStopReason::Completed;
    let mut last_ok_scan: Option<(i64, String)> = None;
    let mut active_gen = init_gen;
    let mut active_lang = init_lang;

    // Never hold `pending_queue` mutex across network I/O so new manual scans can enqueue immediately.
    loop {
        let (cur_url, cur_code, cur_lang, cur_gen) = {
            let st = ctx.lock_shared();
            (
                st.cfg.url.clone(),
                st.cfg.code.clone(),
                st.cfg.effective_lang(),
                ctx.pair_gen.load(Ordering::Acquire),
            )
        };
        if cur_gen != init_gen || cur_url != init_url || cur_code != init_code {
            if cd_core::config::is_valid_pair_code(&cur_code) {
                ctx.flush_notify.notify_one();
            }
            break;
        }
        if !cd_core::config::is_valid_pair_code(&cur_code) {
            break;
        }
        active_gen = cur_gen;
        active_lang = cur_lang;

        let next_body = {
            let mut q = ctx.pending_queue.lock().await;
            if q.is_empty() {
                None
            } else {
                q.rewrite_front_pair_in_memory(&cur_code);
                q.peek().cloned()
            }
        };
        let Some(body) = next_body else {
            break;
        };

        // Retry once without optional proof JPEG on HTTP 413 and handle the full Result cleanly.
        let mut send_res = ctx.sync.send_scan_for_gen(&cur_url, &body, active_gen).await;
        if matches!(send_res, Err(SyncError::HttpError { status: 413, .. })) {
            let mut stripped = body.clone();
            let had_img = stripped
                .as_object_mut()
                .and_then(|o| o.remove("image"))
                .is_some();
            if had_img {
                send_res = ctx
                    .sync
                    .send_scan_for_gen(&cur_url, &stripped, active_gen)
                    .await;
            }
        }

        match send_res {
            Ok(resp) => {
                ctx.sync.clear_flush_backoff();
                {
                    let mut q = ctx.pending_queue.lock().await;
                    if q.peek().is_some_and(|front| front == &body) {
                        let (_, err) = q.try_pop_front();
                        if let Err(e) = err {
                            ctx.lock_shared().push_log(format!("pending.json: {e}"));
                        }
                    }
                }
                sent += 1;
                if resp.rows > 0 {
                    ctx.mark_trade_on_active_route(&resp.station);
                    last_ok_scan = Some((resp.rows, resp.station));
                }
                if !resp.web {
                    stop_reason = FlushStopReason::WebOffline;
                    break;
                }
            }
            Err(SyncError::PairStale) => {
                set_backoff_if_gen(60, active_gen);
                stop_reason = FlushStopReason::PairStale;
                break;
            }
            Err(SyncError::Forbidden(_)) => {
                set_backoff_if_gen(60, active_gen);
                stop_reason = FlushStopReason::Forbidden;
                break;
            }
            Err(SyncError::RateLimited { .. }) => {
                if ctx.pair_gen.load(Ordering::Acquire) != active_gen {
                    ctx.flush_notify.notify_one();
                }
                stop_reason = FlushStopReason::RateLimited;
                break;
            }
            Err(SyncError::ServerError { .. }) | Err(SyncError::Network(_)) => {
                set_backoff_if_gen(15, active_gen);
                stop_reason = FlushStopReason::ServerOrNetworkError;
                break;
            }
            Err(SyncError::HttpError { status, message }) => {
                // Terminal 4xx (excluding 401/403/404/429 handled above, or still-413 without image):
                // drop item so queue isn't permanently wedged.
                {
                    let mut q = ctx.pending_queue.lock().await;
                    if q.peek().is_some_and(|front| front == &body) {
                        let _ = q.try_pop_front();
                    }
                }
                ctx.lock_shared().push_log(tf(
                    active_lang,
                    "send_fail",
                    &[&format!("HTTP {status}: {message}")],
                ));
            }
            Err(SyncError::InvalidInput(_)) | Err(SyncError::InvalidJson(_)) => {
                set_backoff_if_gen(60, active_gen);
                stop_reason = FlushStopReason::InvalidInput;
                break;
            }
        }
    }

    {
        let q = ctx.pending_queue.lock().await;
        let remaining = q.len();
        let mut st = ctx.lock_shared();
        st.pending_count = remaining;
        if stop_reason == FlushStopReason::PairStale {
            if ctx.pair_gen.load(Ordering::Acquire) == active_gen {
                let was_stale = st.pair_stale;
                st.pair_stale = true;
                if !was_stale {
                    st.push_log(t_or(active_lang, "pair_stale_ovl"));
                }
            }
        } else if sent > 0 {
            if ctx.pair_gen.load(Ordering::Acquire) == active_gen {
                st.pair_stale = false;
            }
            st.push_log(tf(active_lang, "q_sent", &[&sent.to_string()]));
            if let Some((rows, station)) = last_ok_scan {
                let now_hm = Local::now().format("%H:%M").to_string();
                st.last_scan_title = tf(active_lang, "last_ok", &[&rows.to_string(), &now_hm]);
                st.last_scan_sub = if station.is_empty() {
                    t_or(active_lang, "last_look").to_string()
                } else {
                    station
                };
            }
        }
        st.refresh_status_texts();
    }

    ctx.request_ui_repaint();
    if sent > 0 {
        ctx.play_if_enabled(SoundKind::Success);
        let msg = tf(active_lang, "q_sent", &[&sent.to_string()]);
        ctx.notify_if_enabled(&msg);
    }
}

// ============================================================================
// Periodic Tick Loop (1s / 10s / 15s / 30s / 30m)
// ============================================================================

fn spawn_pending_flush(ctx: &AppContext, in_flight: &Arc<AtomicBool>) {
    if let Some(guard) = try_acquire_flag(in_flight) {
        let c = ctx.clone();
        tokio::spawn(async move {
            let _guard = guard;
            flush_pending_now(&c, false).await;
        });
    }
}

fn spawn_glog_rescan(
    ctx: &AppContext,
    in_flight: &Arc<AtomicBool>,
    requested: &Arc<AtomicBool>,
    full_needed: &Arc<AtomicBool>,
    prefer_fast: bool,
) {
    if !prefer_fast {
        full_needed.store(true, Ordering::Release);
    }
    requested.store(true, Ordering::Release);
    if let Some(guard) = try_acquire_flag(in_flight) {
        let c = ctx.clone();
        let req = Arc::clone(requested);
        let full_flag = Arc::clone(full_needed);
        tokio::spawn(async move {
            let _guard = guard;
            while req.swap(false, Ordering::AcqRel) {
                let full = full_flag.swap(false, Ordering::AcqRel);
                rescan_gamelog_path(&c, !full).await;
            }
        });
    }
}

fn should_run_stale_recovery_ping(
    pair_stale: bool,
    running: bool,
    gamelog: bool,
    tel_on: bool,
    secs: u64,
) -> bool {
    // Recover stale pairings even when only telemetry or Game.log is enabled without OCR running.
    pair_stale && (running || gamelog || tel_on) && secs % 60 == 0
}

async fn periodic_tick_loop(ctx: AppContext, mut shutdown_rx: watch::Receiver<bool>) {
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut secs: u64 = 0;
    let mut last_auto_scan = Instant::now();
    let mut last_glog_rescan: Option<Instant> = None;

    // Per-task in-flight guards keep 1s auto-scan and Game.log polling non-blocking across slow network/disk I/O.
    let flush_in_flight = Arc::new(AtomicBool::new(false));
    let rescan_in_flight = Arc::new(AtomicBool::new(false));
    let rescan_requested = Arc::new(AtomicBool::new(false));
    let rescan_full_needed = Arc::new(AtomicBool::new(false));
    let glog_poll_in_flight = Arc::new(AtomicBool::new(false));
    let heartbeat_in_flight = Arc::new(AtomicBool::new(false));
    let auto_load_in_flight = Arc::new(AtomicBool::new(false));

    loop {
        tokio::select! {
            biased;
            res = shutdown_rx.changed() => {
                if res.is_err() || *shutdown_rx.borrow() { break; }
            }
            () = ctx.flush_notify.notified() => {
                spawn_pending_flush(&ctx, &flush_in_flight);
            }
            () = ctx.glog_rescan_notify.notified() => {
                spawn_glog_rescan(&ctx, &rescan_in_flight, &rescan_requested, &rescan_full_needed, false);
                last_glog_rescan = Some(Instant::now());
            }
            _ = tick.tick() => {
                if *shutdown_rx.borrow() {
                    break;
                }
                secs = secs.wrapping_add(1);

                // 1s: Windows auto-scan timer (gated on `ocr_ready` and `!pair_stale`)
                if cfg!(windows) {
                    let (want_auto, interval) = {
                        let st = ctx.lock_shared();
                        (
                            st.running
                                && !st.busy
                                && st.ocr_ready
                                && !st.pair_stale
                                && st.cfg.mode == "auto"
                                && st.cfg.is_valid_code(),
                            st.cfg.interval.max(3) as u64,
                        )
                    };
                    if want_auto && last_auto_scan.elapsed() >= Duration::from_secs(interval) {
                        last_auto_scan = Instant::now();
                        trigger_scan(&ctx, true);
                    }
                }

                // 1s: Game.log watcher poll + 10s/30s channel rescan
                let (glog_enabled, have_path) = {
                    let st = ctx.lock_shared();
                    (st.cfg.gamelog, st.gamelog_path.is_some())
                };
                if glog_enabled {
                    let rescan_secs = if have_path { 30 } else { 10 };
                    let need_rescan = last_glog_rescan
                        .is_none_or(|t| t.elapsed() >= Duration::from_secs(rescan_secs));
                    if need_rescan {
                        spawn_glog_rescan(
                            &ctx,
                            &rescan_in_flight,
                            &rescan_requested,
                            &rescan_full_needed,
                            have_path,
                        );
                        last_glog_rescan = Some(Instant::now());
                    }
                    if let Some(guard) = try_acquire_flag(&glog_poll_in_flight) {
                        let c = ctx.clone();
                        tokio::spawn(async move {
                            let _guard = guard;
                            poll_and_send_gamelog(&c).await;
                        });
                    }
                }

                // 10s: PendingQueue flush
                if secs % 10 == 0 {
                    spawn_pending_flush(&ctx, &flush_in_flight);
                }

                // 15s: Idle PaddleOCR unload (180s idle TTL) + refresh hotkey backend status
                if secs % 15 == 0 {
                    let _ = ctx.paddle.maybe_unload();
                    let hk = ctx.hotkeys.backend_status();
                    if ctx.lock_shared().set_raw_hotkey_status(hk) {
                        ctx.request_ui_repaint();
                    }
                }

                // 30s: Background heartbeat ping (plus 60s stale recovery ping so re-linking on the
                // website automatically clears `pair_stale` without deadlock) + LAN IP refresh
                if secs % 30 == 0 {
                    let (should_ping, url, code, lang, check_lan_ip, req_gen) = {
                        let st = ctx.lock_shared();
                        let normal_heartbeat =
                            !st.pair_stale && st.running && st.pending_count == 0;
                        let stale_recovery = should_run_stale_recovery_ping(
                            st.pair_stale,
                            st.running,
                            st.cfg.gamelog,
                            st.cfg.tel_on,
                            secs,
                        );
                        (
                            (normal_heartbeat || stale_recovery)
                                && st.cfg.is_valid_code()
                                && !ctx.sync.is_rate_limited(),
                            st.cfg.url.clone(),
                            st.cfg.code.clone(),
                            st.cfg.effective_lang(),
                            st.deck_active && st.cfg.deck_lan,
                            ctx.pair_gen.load(Ordering::Acquire),
                        )
                    };
                    if should_ping || check_lan_ip {
                        if let Some(guard) = try_acquire_flag(&heartbeat_in_flight) {
                            let c = ctx.clone();
                            tokio::spawn(async move {
                                let _guard = guard;
                                if should_ping {
                                    match c.sync.ping_for_gen(&url, &code, req_gen).await {
                                        Ok(resp) => {
                                            if c.clear_pair_stale_if_gen(req_gen) {
                                                c.wake_flush_if_alive(req_gen, resp.web);
                                            }
                                        }
                                        Err(SyncError::PairStale) => {
                                            let _ = c.mark_pair_stale_if_gen(req_gen, lang, true);
                                        }
                                        Err(_) => {}
                                    }
                                }
                                if check_lan_ip {
                                    if let Ok(new_ip) =
                                        tokio::task::spawn_blocking(local_lan_ip).await
                                    {
                                        let mut holder = c.deck_holder.lock().await;
                                        if let Some(ref mut h) = holder.handle {
                                            if h.lan && h.lan_ip != new_ip {
                                                h.lan_ip = new_ip;
                                                let full_url = h.url();
                                                let disp_url = h.display_url();
                                                let mut st = c.lock_shared();
                                                st.deck_url = Some(full_url);
                                                st.deck_display_url = Some(disp_url);
                                                drop(st);
                                                c.request_ui_repaint();
                                            }
                                        }
                                    }
                                }
                            });
                        }
                    }
                }

                // 60s retry while `/api/data` auto-load cache is unpopulated, then 30 min refresh
                if secs % 1800 == 0
                    || (secs % 60 == 0 && !ctx.snapshot_auto_load().is_populated())
                {
                    if let Some(guard) = try_acquire_flag(&auto_load_in_flight) {
                        let c = ctx.clone();
                        tokio::spawn(async move {
                            let _guard = guard;
                            refresh_auto_load_cache(&c).await;
                        });
                    }
                }
            }
        }
    }
}

fn find_freshest_sibling_gamelog(current_path: &Path) -> Option<PathBuf> {
    const CHANNELS: [&str; 5] = ["LIVE", "HOTFIX", "PTU", "EPTU", "TECH-PREVIEW"];
    if !current_path.is_file() {
        return None;
    }
    let ch_name = current_path.parent()?.file_name()?.to_str()?;
    if !CHANNELS.iter().any(|c| c.eq_ignore_ascii_case(ch_name)) {
        return None;
    }
    let root = current_path.parent()?.parent()?;
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for ch in CHANNELS {
        let cand = root.join(ch).join("Game.log");
        if let Ok(meta) = std::fs::metadata(&cand) {
            if meta.is_file() {
                let mtime = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                if best.as_ref().is_none_or(|(bt, _)| mtime > *bt) {
                    best = Some((mtime, cand));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

async fn rescan_gamelog_path(ctx: &AppContext, prefer_fast_siblings: bool) {
    let (enabled, custom_orig, current_path_opt, lang) = {
        let st = ctx.lock_shared();
        (
            st.cfg.gamelog,
            st.cfg.gamelog_path.clone(),
            st.gamelog_path.clone(),
            st.cfg.effective_lang(),
        )
    };
    if !enabled {
        return;
    }

    let custom_for_scan = custom_orig.clone();
    let found: Option<PathBuf> = tokio::task::spawn_blocking(move || {
        // Avoid scanning all drives/launchers every 30s when an active channel Game.log already exists.
        if prefer_fast_siblings && custom_for_scan.trim().is_empty() {
            if let Some(cur) = current_path_opt.as_deref() {
                if let Some(hit) = find_freshest_sibling_gamelog(Path::new(cur)) {
                    return Some(hit);
                }
            }
        }
        find_game_log(&custom_for_scan)
    })
    .await
    .ok()
    .flatten();

    // Guard against TOCTOU if user toggled Game.log OFF or changed path during blocking discovery.
    let still_matches = {
        let st = ctx.lock_shared();
        st.cfg.gamelog && st.cfg.gamelog_path == custom_orig
    };
    if !still_matches {
        return;
    }

    let Some(path) = found else {
        // Keep existing watcher alive across transient SC log rotation if it still holds queued trades.
        let keep_existing = ctx
            .gamelog_watcher
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|w| w.pending_count() > 0);
        if !keep_existing {
            *ctx.gamelog_watcher.lock().unwrap_or_else(|e| e.into_inner()) = None;
            let cleared = ctx.lock_shared().gamelog_path.take().is_some();
            if cleared {
                ctx.request_ui_repaint();
            }
        }
        return;
    };

    let path_str = path.to_string_lossy().into_owned();
    let watcher_arc = Arc::clone(&ctx.gamelog_watcher);
    let changed = tokio::task::spawn_blocking(move || {
        let mut w_guard = watcher_arc.lock().unwrap_or_else(|e| e.into_inner());
        match w_guard.as_mut() {
            Some(w) if w.path() == path.as_path() => false,
            Some(w) => {
                w.set_path(path);
                true
            }
            None => {
                *w_guard = Some(GameLogWatcher::new(path));
                true
            }
        }
    })
    .await
    .unwrap_or(false);

    let mut st = ctx.lock_shared();
    if !st.cfg.gamelog || st.cfg.gamelog_path != custom_orig {
        drop(st);
        *ctx.gamelog_watcher.lock().unwrap_or_else(|e| e.into_inner()) = None;
        return;
    }
    let prev = st.gamelog_path.clone();
    st.gamelog_path = Some(path_str.clone());
    if changed || prev.as_deref() != Some(path_str.as_str()) {
        let safe_lbl = safe_gamelog_diag_label(&path_str);
        st.push_log(tf(lang, "gl_found", &[&safe_lbl]));
        drop(st);
        ctx.request_ui_repaint();
    }
}

fn partition_trade_runs(trades: &[TradeEvent]) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    let mut start = 0usize;
    while start < trades.len() {
        let mut end = start + 1;
        while end < trades.len()
            && trades[end].tel == trades[start].tel
            && trades[end].loc == trades[start].loc
        {
            end += 1;
        }
        runs.push((start, end));
        start = end;
    }
    runs
}

async fn poll_and_send_gamelog(ctx: &AppContext) {
    let watcher_arc = Arc::clone(&ctx.gamelog_watcher);
    let mut batch = tokio::task::spawn_blocking(move || {
        let mut guard = watcher_arc.lock().unwrap_or_else(|e| e.into_inner());
        let Some(watcher) = guard.as_mut() else {
            return Vec::new();
        };
        watcher.poll();
        watcher.take()
    })
    .await
    .unwrap_or_default();

    if batch.is_empty() {
        return;
    }

    // Re-read config, pair generation, and live telemetry right after polling completes.
    let (url, code, lang, req_gen, live_tel) = {
        let st = ctx.lock_shared();
        (
            st.cfg.url.clone(),
            st.cfg.code.clone(),
            st.cfg.effective_lang(),
            ctx.pair_gen.load(Ordering::Acquire),
            snapshot_trade_telemetry(st.tel_state.as_ref()),
        )
    };

    // Stamp capture-time telemetry and record local Flight-Deck ledger once when a trade first
    // surfaces (`tr.tel.is_none()`), preserving original telemetry and avoiding double-counting on requeues.
    let now_ms = chrono::Utc::now().timestamp_millis();
    let hm = Local::now().format("%H:%M").to_string();
    let mut recorded_new = false;
    for tr in &mut batch {
        if tr.tel.is_none() {
            let stale_ts = tr.time <= 0 || now_ms.saturating_sub(tr.time) > 30_000;
            tr.tel = Some(if stale_ts {
                json!({ "inGame": false })
            } else {
                live_tel
                    .clone()
                    .unwrap_or_else(|| json!({ "inGame": false }))
            });

            if !tr.loc_stale && !tr.loc.is_empty() {
                ctx.mark_trade_on_active_route(&tr.loc);
            } else if !tr.shop.is_empty() {
                ctx.mark_trade_on_active_route(&tr.shop);
            }
            let delta = if tr.kind.eq_ignore_ascii_case("sell") {
                (tr.price * tr.qty).round() as i64
            } else {
                -((tr.price * tr.qty).round() as i64)
            };
            ctx.lock_deck_rt()
                .record_gamelog_trade(&tr.kind, &tr.shop, &tr.loc, delta, &hm);
            recorded_new = true;
        }
    }

    let can_send = !ctx.sync.is_glog_backed_off()
        && !ctx.sync.is_rate_limited()
        && !ctx.sync.is_pair_stale()
        && cd_core::config::is_valid_pair_code(&code);
    if !can_send {
        if let Some(watcher) = ctx
            .gamelog_watcher
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            watcher.requeue(batch);
        }
        if recorded_new {
            ctx.request_ui_repaint();
        }
        return;
    }

    let runs = partition_trade_runs(&batch);
    let mut total_sent = 0usize;
    let mut total_saved = 0usize;
    let mut any_needs_review = false;
    let mut last_web = false;
    let mut all_results: Vec<TradeResultItem> = Vec::new();
    let mut final_err: Option<SyncError> = None;

    for (start, end) in runs {
        let run_tel = batch[start].tel.clone();
        let (resp, sent_trades, err) = ctx
            .sync
            .send_trades_with_progress_for_gen(&url, &code, &batch[start..end], run_tel, req_gen)
            .await;
        let sent_here = sent_trades.min(end - start);
        total_sent += sent_here;
        if sent_here > 0 {
            total_saved += resp.saved;
            any_needs_review |= gamelog_needs_browser_review(&resp);
            last_web = resp.web;
            all_results.extend(resp.results);
        }
        if let Some(e) = err {
            final_err = Some(e);
            break;
        }
    }

    if final_err.is_none() && total_sent > 0 && ctx.clear_pair_stale_if_gen(req_gen) {
        ctx.wake_flush_if_alive(req_gen, last_web);
    }

    if total_sent > 0 && total_saved > 0 {
        let msg = t_or(lang, "glog_sent").replace("{n}", &total_saved.to_string());
        ctx.lock_shared().push_log(&msg);
        ctx.play_if_enabled(SoundKind::Success);
        if !any_needs_review {
            ctx.notify_if_enabled(&msg);
        } else {
            ctx.notify_if_enabled(t_or(lang, "gl_notify"));
        }

        for r in &all_results {
            if r.ok {
                let line =
                    format_gamelog_trade_ok(lang, &r.item, &r.action, r.price, &r.station);
                ctx.lock_shared().push_log(line);
                ctx.mark_trade_on_active_route(&r.station);
            }
        }
        if !last_web && any_needs_review {
            ctx.lock_shared().push_log(t_or(lang, "gl_web"));
        }
    }

    if let Some(err) = final_err {
        let remaining = batch[total_sent..].to_vec();
        match err {
            SyncError::RateLimited { .. }
            | SyncError::ServerError { .. }
            | SyncError::Network(_)
            | SyncError::InvalidJson(_) => {
                if !remaining.is_empty() {
                    if let Some(watcher) = ctx
                        .gamelog_watcher
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_mut()
                    {
                        watcher.requeue(remaining);
                    }
                }
                ctx.lock_shared()
                    .push_log(tf(lang, "gl_fail", &["retry"]));
            }
            SyncError::PairStale => {
                if !remaining.is_empty() {
                    if let Some(watcher) = ctx
                        .gamelog_watcher
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_mut()
                    {
                        watcher.requeue(remaining);
                    }
                }
                let _ = ctx.mark_pair_stale_if_gen(req_gen, lang, true);
            }
            SyncError::InvalidInput(_) if ctx.pair_gen.load(Ordering::Acquire) != req_gen => {
                if !remaining.is_empty() {
                    if let Some(watcher) = ctx
                        .gamelog_watcher
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_mut()
                    {
                        watcher.requeue(remaining);
                    }
                }
            }
            other => {
                ctx.lock_shared()
                    .push_log(tf(lang, "gl_fail", &[&other.to_string()]));
            }
        }
    }
    ctx.request_ui_repaint();
}

async fn refresh_auto_load_cache(ctx: &AppContext) {
    let url = ctx.lock_shared().cfg.url.clone();
    if let Ok(val) = ctx.sync.fetch_auto_load_data(&url).await {
        let mut next = AutoLoadCache::default();
        next.update_from_api_data(&val);
        if next.is_populated() {
            ctx.replace_auto_load(next);
            ctx.lock_ovl().mark_dirty(&ctx.ovl_render_notify);
        }
    }
}

// ============================================================================
// Telemetry Loop (SC 5.0 gRPC + StopVisit/AutoStep + Audio Co-Pilot + Relay)
// ============================================================================

struct AutoStepInFlightGuard {
    ovl_rt: Arc<Mutex<OverlayRuntime>>,
    key: (String, usize),
}

impl Drop for AutoStepInFlightGuard {
    fn drop(&mut self) {
        let mut ovl = self.ovl_rt.lock().unwrap_or_else(|e| e.into_inner());
        if ovl.autostep_in_flight.as_ref() == Some(&self.key) {
            ovl.autostep_in_flight = None;
        }
    }
}

fn eval_landed_and_doors_transition(
    last_known_landed: &mut Option<bool>,
    last_known_doors_open: &mut Option<bool>,
    landed: Option<bool>,
    doors_open: Option<bool>,
) -> (bool, bool, bool) {
    let landed_changed = match (*last_known_landed, landed) {
        (Some(prev), Some(cur)) => prev != cur,
        _ => false,
    };
    let ramp_opened = matches!((*last_known_doors_open, doors_open), (Some(false), Some(true)));
    let doors_changed = match (*last_known_doors_open, doors_open) {
        (Some(prev), Some(cur)) => prev != cur,
        _ => false,
    };
    if let Some(v) = landed {
        *last_known_landed = Some(v);
    }
    if let Some(v) = doors_open {
        *last_known_doors_open = Some(v);
    }
    (landed_changed, ramp_opened, landed_changed || doors_changed)
}

fn telemetry_indicates_departure(tel: &TelemetryState) -> bool {
    if !tel.in_game || tel.in_menu {
        return false;
    }
    let in_qt =
        tel.qt_state.eq_ignore_ascii_case("traveling") || tel.phase.eq_ignore_ascii_case("qt");
    let airborne_fast =
        tel.landed == Some(false) && tel.speed_ms.is_some_and(|s| s.is_finite() && s >= 35.0);
    in_qt || airborne_fast
}

fn autostep_response_confirmed(val: &Value, aid: &str, step: usize) -> bool {
    match val.get("active") {
        None => true,
        Some(active) => {
            let Some(obj) = active.as_object() else {
                return false;
            };
            let ret_id = obj.get("id").and_then(Value::as_str).unwrap_or("");
            let ret_step = obj.get("step").and_then(Value::as_u64).unwrap_or(0) as usize;
            ret_id == aid && ret_step > step
        }
    }
}

async fn telemetry_coordinator_loop(ctx: AppContext, mut shutdown_rx: watch::Receiver<bool>) {
    // Subscribe BEFORE spawning `run_loop` so initial status/state transitions are never missed.
    let mut status_rx = ctx.tel_client.subscribe_status();
    let mut state_rx = ctx.tel_client.subscribe_state();
    let client = Arc::clone(&ctx.tel_client);
    let runner = tokio::spawn(async move {
        client.run_loop().await;
    });

    let mut copilot = CopilotState::default();
    let mut last_relay_at: Option<Instant> = None;
    let mut last_relay_payload: Option<Value> = None;
    let mut last_relay_gen: Option<u64> = None;
    let mut last_ui_tel_repaint: Option<Instant> = None;
    let mut prev_status = TelemetryStatus::Off;
    let mut last_vis_key: Option<TelVisKey> = None;
    let mut last_idle_key: Option<TelIdleKey> = None;
    let mut last_known_landed: Option<bool> = None;
    let mut last_known_doors_open: Option<bool> = None;
    let mut was_departed = false;
    let mono_epoch = Instant::now();

    loop {
        tokio::select! {
            biased;
            res = shutdown_rx.changed() => {
                if res.is_err() || *shutdown_rx.borrow() {
                    ctx.tel_client.stop();
                    break;
                }
            }
            res = status_rx.changed() => {
                if res.is_err() { break; }
                let st_val = *status_rx.borrow_and_update();
                let (eff_status, test_mode) = {
                    let mut st = ctx.lock_shared();
                    let eff = if st.cfg.tel_on {
                        st_val
                    } else {
                        TelemetryStatus::Off
                    };
                    st.tel_status = eff;
                    if !st.cfg.tel_on {
                        st.tel_state = None;
                    }
                    (eff, st.ovl_test_mode)
                };
                if prev_status == TelemetryStatus::Live && eff_status == TelemetryStatus::Waiting {
                    let mut dr = ctx.lock_deck_rt();
                    if dr.was_in_game_with_cargo {
                        dr.crash_warn = true;
                        dr.crash_ship = dr.last_known_ship.clone();
                        dr.crash_loc = dr.last_known_loc.clone();
                    }
                }
                if eff_status != TelemetryStatus::Live {
                    ctx.lock_deck_rt().last_uec = None;
                    copilot.reset();
                    last_vis_key = None;
                    last_idle_key = None;
                    last_known_landed = None;
                    last_known_doors_open = None;
                    last_relay_at = None;
                    last_relay_payload = None;
                    last_relay_gen = None;
                    was_departed = false;
                }
                prev_status = eff_status;
                if !test_mode {
                    ctx.lock_ovl().mark_dirty(&ctx.ovl_render_notify);
                }
                ctx.request_ui_repaint();
            }
            res = state_rx.changed() => {
                if res.is_err() { break; }
                let next_tel = state_rx.borrow_and_update().clone();
                let (cfg, lang, test_mode, pair_stale, req_gen) = {
                    let mut st = ctx.lock_shared();
                    if !st.cfg.tel_on {
                        st.tel_state = None;
                        drop(st);
                        ctx.lock_deck_rt().last_uec = None;
                        copilot.reset();
                        last_vis_key = None;
                        last_idle_key = None;
                        last_known_landed = None;
                        last_known_doors_open = None;
                        last_relay_at = None;
                        last_relay_payload = None;
                        last_relay_gen = None;
                        was_departed = false;
                        continue;
                    }
                    st.tel_state = next_tel.clone();
                    (
                        st.cfg.clone(),
                        st.cfg.effective_lang(),
                        st.ovl_test_mode,
                        st.pair_stale,
                        ctx.pair_gen.load(Ordering::Acquire),
                    )
                };
                if last_ui_tel_repaint.is_none_or(|t| t.elapsed() >= Duration::from_millis(250)) {
                    last_ui_tel_repaint = Some(Instant::now());
                    ctx.request_ui_repaint();
                }

                let Some(tel) = next_tel else {
                    ctx.lock_deck_rt().last_uec = None;
                    copilot.reset();
                    let had_vis = last_vis_key.take().is_some();
                    last_idle_key = None;
                    last_known_landed = None;
                    last_known_doors_open = None;
                    last_relay_at = None;
                    last_relay_payload = None;
                    last_relay_gen = None;
                    was_departed = false;
                    if had_vis && !test_mode {
                        ctx.lock_ovl().mark_activity(&ctx.ovl_render_notify);
                    }
                    continue;
                };

                // Mark Game.log location departed once per QT or airborne departure transition so
                // subsequent trades at a new station without RequestLocationInventory flag loc_stale.
                let departed_now = telemetry_indicates_departure(&tel);
                if departed_now && !was_departed {
                    if let Some(watcher) = ctx
                        .gamelog_watcher
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_mut()
                    {
                        watcher.mark_loc_departed();
                    }
                }
                was_departed = departed_now;

                let vis_key = TelVisKey::from_tel(&tel);
                let idle_key = TelIdleKey::from_tel(&tel);
                let vis_changed = last_vis_key.as_ref() != Some(&vis_key);
                let idle_changed = last_idle_key.as_ref() != Some(&idle_key);
                let (landed_changed, ramp_opened, door_or_land_changed) =
                    eval_landed_and_doors_transition(
                        &mut last_known_landed,
                        &mut last_known_doors_open,
                        tel.landed,
                        tel.doors_open,
                    );
                last_vis_key = Some(vis_key);
                last_idle_key = Some(idle_key);

                // Never dirty the overlay from live telemetry while in test mode, and only
                // reset the OLED idle timer on meaningful state transitions (ignoring FPS/ETA jitter).
                if !test_mode && (vis_changed || idle_changed || door_or_land_changed) {
                    let mut ovl = ctx.lock_ovl();
                    if landed_changed || ramp_opened {
                        ovl.grid_override = None;
                        ovl.grid_manual = false;
                    }
                    if tel.landed == Some(false) {
                        ovl.grid_hold_until = None;
                    }
                    if idle_changed {
                        ovl.record_activity();
                    }
                    ovl.mark_dirty(&ctx.ovl_render_notify);
                }

                let now = Instant::now();
                let now_ms = mono_epoch.elapsed().as_millis() as u64;
                let hm = Local::now().format("%H:%M").to_string();

                // Update Flight-Deck crash-guard state & telemetry UEC delta ledger
                {
                    let has_cargo = {
                        let ovl = ctx.lock_ovl();
                        let has_active = ovl.live_data.get("active").is_some_and(|v| !v.is_null());
                        let cargo_used = ovl
                            .live_data
                            .get("cargoMap")
                            .and_then(|c| c.get("used"))
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                        has_active || cargo_used > 0
                    };
                    let mut dr = ctx.lock_deck_rt();
                    if tel.in_game && !tel.in_menu {
                        dr.record_telemetry_uec(tel.uec, &tel.loc, &tel.system, &hm);
                        if !tel.ship.is_empty() {
                            dr.last_known_ship = tel.ship.clone();
                        }
                        if !tel.loc.is_empty() {
                            dr.last_known_loc = tel.loc.clone();
                        }
                        dr.was_in_game_with_cargo =
                            has_cargo && tel.in_ship && tel.landed != Some(true);
                    } else {
                        dr.last_uec = None;
                        if tel.in_menu {
                            dr.was_in_game_with_cargo = false;
                        }
                    }
                }

                // Track grid-hold window while landed with ramp open (unless user explicitly dismissed grid).
                if !test_mode && tel.landed == Some(true) && tel.doors_open == Some(true) {
                    let mut ovl = ctx.lock_ovl();
                    if ovl.grid_override != Some(false) {
                        ovl.grid_hold_until = Some(now + Duration::from_secs(20));
                    }
                } else if tel.landed == Some(false) {
                    ctx.lock_ovl().grid_hold_until = None;
                }

                // Audio co-pilot chimes (strictly muted during combat and gated on master sounds toggle)
                if !cfg.audio_copilot || !cfg.sounds {
                    copilot.reset();
                } else {
                    for chime in copilot.evaluate(&tel, now) {
                        ctx.play_if_enabled(chime);
                    }
                }

                // Parked ship breadcrumbs (up to 8 entries, pilot only, matching cargoMap ship)
                if tel.in_game && tel.is_pilot && tel.landed == Some(true) {
                    let cap = {
                        let ovl = ctx.lock_ovl();
                        matching_cargo_used_for_ship(&ovl.live_data, &tel.ship)
                    };
                    let mut st = ctx.lock_shared();
                    if record_ship_loc(&mut st.cfg.ship_locs, &tel, cap, &hm) {
                        st.save_cfg();
                    }
                }

                // StopVisitTracker + AutoStep (12s retry cooldown + in-flight + per-(route, step) done guard)
                let can_send_autostep =
                    !pair_stale && !ctx.sync.is_pair_stale() && !ctx.sync.is_rate_limited();
                if let Some((aid, step, next_stop_name, start_route_gen)) =
                    evaluate_and_mark_autostep(&ctx, &tel, &cfg, now_ms, now, can_send_autostep)
                {
                    let c = ctx.clone();
                    let url = cfg.url.clone();
                    let code = cfg.code.clone();
                    let in_flight_guard = AutoStepInFlightGuard {
                        ovl_rt: Arc::clone(&ctx.ovl_rt),
                        key: (aid.clone(), step),
                    };
                    tokio::spawn(async move {
                        let _guard = in_flight_guard;
                        match c
                            .sync
                            .post_overlay_cmd_for_gen(
                                &url,
                                &code,
                                "next",
                                Some(aid.as_str()),
                                Some(step),
                                req_gen,
                            )
                            .await
                        {
                            Ok(val) => {
                                if !c.clear_pair_stale_if_gen(req_gen) {
                                    return;
                                }
                                let web = val.get("web").and_then(Value::as_bool).unwrap_or(false);
                                c.wake_flush_if_alive(req_gen, web);
                                let update_res =
                                    if val.get("active").is_some() || val.get("pins").is_some() {
                                        apply_live_data(&c, val.clone())
                                    } else {
                                        c.ovl_poll_notify.notify_one();
                                        LiveDataUpdate::Unchanged
                                    };
                                let confirmed = autostep_response_confirmed(&val, &aid, step);
                                let should_log = if update_res != LiveDataUpdate::DroppedStale
                                    && confirmed
                                {
                                    let mut ovl = c.lock_ovl();
                                    if ovl.route_gen == start_route_gen {
                                        ovl.autostep_done.insert((aid, step));
                                        true
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                };
                                if should_log {
                                    c.lock_shared()
                                        .push_log(tf(lang, "tel_autostep_log", &[&next_stop_name]));
                                    c.request_ui_repaint();
                                }
                            }
                            Err(SyncError::PairStale) => {
                                let _ = c.mark_pair_stale_if_gen(req_gen, lang, true);
                            }
                            Err(_) => {}
                        }
                    });
                }

                // Opt-in website RAM telemetry relay (1.5s throttle, skipped while pair is stale)
                if last_relay_gen != Some(req_gen) {
                    last_relay_at = None;
                    last_relay_payload = None;
                    last_relay_gen = None;
                }
                if cfg.is_valid_code()
                    && !pair_stale
                    && !ctx.sync.is_pair_stale()
                    && !ctx.sync.is_rate_limited()
                    && last_relay_at.is_none_or(|t| t.elapsed() >= TELEMETRY_RELAY_MIN_INTERVAL)
                {
                    if let Some(payload) = build_sync_payload(&tel, &cfg, APP_VERSION) {
                        let changed = last_relay_payload.as_ref() != Some(&payload);
                        if changed
                            || last_relay_at
                                .is_none_or(|t| t.elapsed() >= TELEMETRY_RELAY_HEARTBEAT)
                        {
                            last_relay_at = Some(now);
                            last_relay_payload = Some(payload.clone());
                            last_relay_gen = Some(req_gen);
                            let c = ctx.clone();
                            let url = cfg.url.clone();
                            let code = cfg.code.clone();
                            tokio::spawn(async move {
                                match c
                                    .sync
                                    .post_telemetry_for_gen(&url, &code, &payload, req_gen)
                                    .await
                                {
                                    Ok(web) => {
                                        if c.clear_pair_stale_if_gen(req_gen) {
                                            c.wake_flush_if_alive(req_gen, web);
                                        }
                                    }
                                    Err(SyncError::PairStale) => {
                                        let _ = c.mark_pair_stale_if_gen(req_gen, lang, false);
                                    }
                                    Err(_) => {}
                                }
                            });
                        }
                    }
                }
            }
        }
    }

    runner.abort();
}

struct NextStopMeta {
    name: String,
    sys: String,
    place: String,
    key: String,
}

fn autostep_at_next_loc(tel: &TelemetryState, next: &NextStopMeta) -> bool {
    if tel.loc.trim().is_empty() || !norm_loc_match(&tel.loc, &next.name) {
        return false;
    }
    let loc_path_joined = tel.loc_path.join(" ");
    let cur_sys = resolve_astro(&tel.system, &[&tel.loc, &loc_path_joined]).0;
    let next_sys = resolve_astro(&next.sys, &[&next.name, &next.place, &next.key]).0;
    cur_sys.is_empty() || next_sys.is_empty() || cur_sys.eq_ignore_ascii_case(&next_sys)
}

fn autostep_arrived_next_matches(tel: &TelemetryState, next: &NextStopMeta) -> bool {
    let on_site = tel.landed == Some(true) || (!tel.in_ship && tel.landed != Some(false));
    on_site && autostep_at_next_loc(tel, next)
}

fn evaluate_and_mark_autostep(
    ctx: &AppContext,
    tel: &TelemetryState,
    cfg: &Config,
    now_ms: u64,
    now: Instant,
    can_send: bool,
) -> Option<(String, usize, String, u64)> {
    let route_info = {
        let ovl = ctx.lock_ovl();
        extract_active_and_next_stop(&ovl.live_data)
    }?;
    let (aid, step, cur_name, cur_sys, next_opt) = route_info;

    let (departed, visited_or_away) = {
        let mut vt = ctx.lock_visit();
        let dep = vt.update_with_sys(&aid, &cur_name, step, tel, now_ms, &cur_sys);
        if tel.in_game && !tel.in_menu && !tel.loc.trim().is_empty() {
            if let Some(n) = next_opt.as_ref() {
                let at_next_loc = autostep_at_next_loc(tel, n);
                vt.note_away_from_next(&aid, step, at_next_loc);
            }
        }
        let ok = vt.has_visited_or_traded(&aid, step) || vt.was_away_from_next(&aid, step);
        (dep, ok)
    };
    let next = next_opt?;
    if !can_send || !cfg.tel_autostep || !cfg.is_valid_code() || !tel.in_game || tel.in_menu {
        return None;
    }

    let same_station = norm_loc_match(&cur_name, &next.name);
    let arrived_next =
        !same_station && visited_or_away && autostep_arrived_next_matches(tel, &next);
    if !departed && !arrived_next {
        return None;
    }

    let key = format!("{aid}:{step}");
    let mut ovl = ctx.lock_ovl();
    if ovl.autostep_done.contains(&(aid.clone(), step)) {
        return None;
    }
    if ovl.autostep_in_flight.is_some() {
        return None;
    }
    if !autostep_cooldown_ready(&ovl.last_auto_step_key, ovl.last_auto_step_at, &key, now) {
        return None;
    }
    ovl.last_auto_step_at = Some(now);
    ovl.last_auto_step_key = key;
    ovl.autostep_in_flight = Some((aid.clone(), step));
    let route_gen = ovl.route_gen;
    Some((aid, step, next.name, route_gen))
}

fn autostep_cooldown_ready(
    last_key: &str,
    last_at: Option<Instant>,
    key: &str,
    now: Instant,
) -> bool {
    if last_key != key {
        return true;
    }
    last_at.is_none_or(|t| now.saturating_duration_since(t) >= AUTOSTEP_COOLDOWN)
}

// ============================================================================
// Overlay Poll & Render Loops (Ghost Hover + OLED Anti-Burn-In)
// ============================================================================

async fn overlay_poll_loop(ctx: AppContext, mut shutdown_rx: watch::Receiver<bool>) {
    let mut consec_net_errs: u32 = 0;

    loop {
        if *shutdown_rx.borrow() {
            break;
        }

        let (url, code, ovl_on, deck_on, ovl_vis, peeking, test_mode, lang, req_gen) = {
            let st = ctx.lock_shared();
            let ovl = ctx.lock_ovl();
            (
                st.cfg.url.clone(),
                st.cfg.code.clone(),
                st.cfg.overlay,
                st.deck_active,
                ovl.visible,
                ovl.peeking,
                st.ovl_test_mode,
                st.cfg.effective_lang(),
                ctx.pair_gen.load(Ordering::Acquire),
            )
        };

        let should_poll_now = cd_core::config::is_valid_pair_code(&code)
            && !ctx.sync.is_rate_limited()
            && (ovl_on || deck_on || peeking);

        if should_poll_now && (!test_mode || deck_on) {
            match ctx.sync.get_overlay_for_gen(&url, &code, req_gen).await {
                Ok(val) => {
                    if !ctx.clear_pair_stale_if_gen(req_gen) {
                        continue;
                    }
                    consec_net_errs = 0;
                    let web = val.get("web").and_then(Value::as_bool).unwrap_or(false);
                    ctx.wake_flush_if_alive(req_gen, web);
                    {
                        let mut ovl = ctx.lock_ovl();
                        if ovl.offline_noted {
                            ovl.clear_note(&ctx.ovl_render_notify);
                        }
                    }
                    apply_live_data(&ctx, val);
                }
                Err(SyncError::PairStale) => {
                    if !ctx.mark_pair_stale_if_gen(req_gen, lang, false) {
                        continue;
                    }
                    consec_net_errs = 0;
                    {
                        let mut ovl = ctx.lock_ovl();
                        ovl.replan_waiting = false;
                        ovl.replan_ack_rev = None;
                        ovl.set_note(t_or(lang, "pair_stale_ovl"), 15, &ctx.ovl_render_notify);
                    }
                }
                Err(SyncError::Forbidden(_)) => {
                    consec_net_errs = 0;
                }
                Err(SyncError::Network(_)) | Err(SyncError::ServerError { .. }) => {
                    consec_net_errs = consec_net_errs.saturating_add(1);
                    if consec_net_errs >= 3 && ovl_vis {
                        let mut ovl = ctx.lock_ovl();
                        ovl.replan_waiting = false;
                        ovl.replan_ack_rev = None;
                        ovl.set_note(t_or(lang, "ov_offline"), 15, &ctx.ovl_render_notify);
                        ovl.offline_noted = true;
                    }
                }
                Err(_) => {}
            }
        }

        let delay_secs = if ctx.sync.is_pair_stale() || !ctx.sync.is_ovl_allowed() {
            60
        } else if (ovl_on && ovl_vis) || deck_on || peeking {
            3
        } else if ovl_on {
            20
        } else {
            60
        };

        tokio::select! {
            biased;
            res = shutdown_rx.changed() => {
                if res.is_err() || *shutdown_rx.borrow() { break; }
            }
            () = ctx.ovl_poll_notify.notified() => {}
            () = tokio::time::sleep(Duration::from_secs(delay_secs)) => {}
        }
    }
}

async fn overlay_render_loop(ctx: AppContext, mut shutdown_rx: watch::Receiver<bool>) {
    // Lazily constructed inside `spawn_blocking` so font setup and CPU rasterization never block Tokio workers.
    let mut renderer_opt: Option<OverlayRenderer> = None;
    let mut last_focus_poll: Option<Instant> = None;
    let mut last_mon_poll: Option<Instant> = None;
    let mut last_oled_tick = Instant::now();
    let mut last_route_gen: u64 = 0;
    let mut last_dpi_scale: f32 = 1.0;

    loop {
        if *shutdown_rx.borrow() {
            ctx.overlay_win.hide();
            break;
        }

        // Extract scalar flags only so 16.7 Hz ghost-hover ticks avoid cloning Config, TelemetryState, or monitors.
        let (
            active,
            ovl_autohide,
            ovl_oled,
            ovl_ghost,
            monitor_is_auto,
            test_mode,
            ovl_locked,
            peeking,
            eff_locked,
            tel_wants_hide,
        ) = {
            let st = ctx.lock_shared();
            let ovl = ctx.lock_ovl();
            let peeking = ovl.peeking;
            let test_mode = st.ovl_test_mode;
            let ovl_locked = st.ovl_locked;
            let ovl_autohide = st.cfg.ovl_autohide;
            let esc_drag = !test_mode
                && !ovl_autohide
                && st
                    .tel_state
                    .as_ref()
                    .is_some_and(|t| t.in_game && t.in_menu);
            let eff_locked = ovl_locked && !esc_drag && !ovl.picker;
            let tel_wants_hide = !test_mode
                && st.tel_state.as_ref().is_some_and(|t| {
                    let in_escape = t.in_ship && (t.hit || t.misl);
                    !t.in_game || t.in_menu || (t.in_combat && !in_escape)
                });
            (
                st.cfg.overlay || test_mode || peeking,
                ovl_autohide,
                st.cfg.ovl_oled,
                st.cfg.ovl_ghost,
                st.cfg.ovl_monitor == "auto",
                test_mode,
                ovl_locked,
                peeking,
                eff_locked,
                tel_wants_hide,
            )
        };

        if !active {
            let was_vis = {
                let mut ovl = ctx.lock_ovl();
                let v = ovl.visible;
                ovl.visible = false;
                v
            };
            if was_vis {
                ctx.overlay_win.hide();
                ctx.sync_platform_handles();
            }
            tokio::select! {
                biased;
                res = shutdown_rx.changed() => {
                    if res.is_err() || *shutdown_rx.borrow() { break; }
                }
                () = ctx.ovl_render_notify.notified() => {}
            }
            continue;
        }

        // Periodic SC foreground focus check when auto-hide is active
        let need_focus_poll = ovl_autohide && !test_mode && ovl_locked && !peeking;
        if need_focus_poll && last_focus_poll.is_none_or(|t| t.elapsed() >= Duration::from_millis(400)) {
            last_focus_poll = Some(Instant::now());
            let focused = tokio::task::spawn_blocking(is_star_citizen_foreground)
                .await
                .unwrap_or(true);
            let mut ovl = ctx.lock_ovl();
            if ovl.sc_focused != Some(focused) {
                ovl.sc_focused = Some(focused);
                ovl.mark_dirty_local();
            }
        }

        let (was_visible, sc_focused_now) = {
            let ovl = ctx.lock_ovl();
            (ovl.visible, if test_mode { None } else { ovl.sc_focused })
        };
        let should_auto_hide = !peeking
            && !test_mode
            && ovl_autohide
            && ovl_locked
            && (sc_focused_now == Some(false) || tel_wants_hide);

        if should_auto_hide {
            if was_visible {
                ctx.overlay_win.hide();
                let mut ovl = ctx.lock_ovl();
                ovl.visible = false;
                ovl.clear_oled_idle();
                drop(ovl);
                ctx.sync_platform_handles();
            }
            if ovl_autohide && !test_mode && sc_focused_now == Some(false) {
                tokio::select! {
                    biased;
                    res = shutdown_rx.changed() => {
                        if res.is_err() || *shutdown_rx.borrow() { break; }
                    }
                    () = ctx.ovl_render_notify.notified() => {}
                    () = tokio::time::sleep(Duration::from_millis(400)) => {}
                }
            } else {
                tokio::select! {
                    biased;
                    res = shutdown_rx.changed() => {
                        if res.is_err() || *shutdown_rx.borrow() { break; }
                    }
                    () = ctx.ovl_render_notify.notified() => {}
                }
            }
            continue;
        }

        // Periodic SC monitor detection when monitor == "auto"
        let need_mon_poll = monitor_is_auto && !test_mode;
        if need_mon_poll && last_mon_poll.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
            last_mon_poll = Some(Instant::now());
            let sc_mon = tokio::task::spawn_blocking(star_citizen_monitor)
                .await
                .ok()
                .flatten();
            let mut ovl = ctx.lock_ovl();
            if ovl.sc_monitor != sc_mon {
                ovl.sc_monitor = sc_mon;
                ovl.mark_dirty_local();
            }
        }

        // OLED anti-burn-in and transient note/grid expiry without cloning Config or live_data.
        let (
            need_redraw,
            was_visible,
            prev_alpha,
            oled_dim,
            need_ghost_poll,
            mut ghost_mul,
            note_until,
            grid_hold_until,
            last_activity,
        ) = {
            let mut ovl = ctx.lock_ovl();
            if !ovl_oled {
                if ovl.clear_oled_idle() {
                    ovl.mark_dirty_local();
                }
            } else {
                let idle = ovl.last_activity.elapsed();
                let just_crossed_idle =
                    !ovl.oled_dim && ovl.visible && idle >= Duration::from_secs(OLED_IDLE_SECS);
                if just_crossed_idle || last_oled_tick.elapsed() >= Duration::from_secs(15) {
                    last_oled_tick = Instant::now();
                    let (new_dim, new_shift, new_step) =
                        step_oled_state(ovl_oled, ovl.visible, idle, ovl.oled_step);
                    if new_shift != ovl.oled_shift {
                        ovl.oled_shift = new_shift;
                        ovl.mark_dirty_local();
                    }
                    ovl.oled_dim = new_dim;
                    ovl.oled_step = new_step;
                }
            }
            let _ = ovl.active_note();
            let _ = ovl.check_grid_hold_active();

            let ghost_poll = ovl.visible && eff_locked && ovl_ghost && !ovl.peeking;
            if !ghost_poll {
                ovl.ghost_mul = 1.0;
            }
            (
                ovl.is_dirty() || !ovl.visible,
                ovl.visible,
                ovl.last_global_alpha,
                ovl.oled_dim,
                ghost_poll,
                ovl.ghost_mul,
                ovl.note_until,
                ovl.grid_hold_until,
                ovl.last_activity,
            )
        };

        let mut ghost_poll_after = eff_locked && ovl_ghost && !peeking;
        let mut sleep_ovl_oled = ovl_oled;
        let mut sleep_note_until = note_until;
        let mut sleep_grid_hold_until = grid_hold_until;
        let mut sleep_last_activity = last_activity;

        // Zero-clone fast path when the frame is clean and visible: only update ghost hover & constant alpha.
        if !need_redraw && was_visible {
            if need_ghost_poll {
                let cursor_pos = tokio::task::spawn_blocking(cursor_position)
                    .await
                    .ok()
                    .flatten();
                let pad = (14.0 * last_dpi_scale).round() as i32;
                let hovering = cursor_inside_bounds(cursor_pos, ctx.overlay_win.bounds(), pad);
                let mut ovl = ctx.lock_ovl();
                ovl.ghost_mul = step_ghost_mul(ovl.ghost_mul, hovering);
                ghost_mul = ovl.ghost_mul;
            }
            if *shutdown_rx.borrow() {
                ctx.overlay_win.hide();
                break;
            }
            let mul = if ghost_mul.is_finite() {
                ghost_mul.clamp(0.0, 1.0)
            } else {
                1.0
            };
            let dim = if oled_dim { 0.55 } else { 1.0 };
            let new_alpha = ((255.0 * mul * dim).round() as i32).clamp(10, 255) as u8;
            if new_alpha != prev_alpha {
                ctx.overlay_win.update_alpha(new_alpha);
                ctx.lock_ovl().last_global_alpha = new_alpha;
            }
        } else {
            // Re-snapshot `SharedState` + `OverlayRuntime` + `dirty_gen` atomically (lock order:
            // `shared -> ovl_rt`) right before `spawn_blocking` so mid-await mutations can never be
            // stamped as `rendered_gen` while rendering stale config/data.
            let atomic_snap = {
                let st = ctx.lock_shared();
                let mut ovl = ctx.lock_ovl();
                let active_now = st.cfg.overlay || st.ovl_test_mode || ovl.peeking;
                if !active_now {
                    None
                } else {
                    let cfg_r = st.cfg.clone();
                    let lang_r = st.cfg.effective_lang();
                    let test_mode_r = st.ovl_test_mode;
                    let test_kind_r = st.ovl_test_kind;
                    let ovl_locked_r = st.ovl_locked;
                    let tel_state_r = st.tel_state.clone();
                    let monitors_r = st.monitors.clone();

                    let mut snap_r = OverlaySnapshot::from_config(&cfg_r, lang_r);
                    snap_r.locked = ovl_locked_r;
                    snap_r.test_mode = test_mode_r;
                    snap_r.peeking = ovl.peeking;
                    snap_r.sc_focused = if test_mode_r { None } else { ovl.sc_focused };
                    snap_r.picker = ovl.picker;
                    snap_r.picker_sel = ovl.picker_sel;
                    snap_r.grid_override = ovl.grid_override;
                    snap_r.grid_manual = ovl.grid_manual;
                    snap_r.grid_stage = ovl.grid_stage;
                    snap_r.grid_stage_manual = ovl.grid_stage_manual;
                    snap_r.grid_cam = ovl.grid_cam;
                    snap_r.note = ovl.active_note();
                    if ovl.visible {
                        snap_r.oled_dim = ovl.oled_dim;
                        snap_r.oled_shift = ovl.oled_shift;
                    } else {
                        snap_r.oled_dim = false;
                        snap_r.oled_shift = (0, 0);
                    }
                    snap_r.cm_rev = ovl.cm_rev;
                    snap_r.grid_hold_active = ovl.check_grid_hold_active();
                    let ghost_r =
                        ovl.visible && snap_r.eff_locked() && cfg_r.ovl_ghost && !snap_r.peeking;
                    snap_r.ghost_mul = if ghost_r { ovl.ghost_mul } else { 1.0 };

                    if test_mode_r {
                        let (demo_tel, demo_data) = sample_test_data(test_kind_r);
                        snap_r.tel = Some(demo_tel);
                        snap_r.data = demo_data;
                    } else {
                        snap_r.tel = tel_state_r;
                        snap_r.data = ovl.live_data.clone();
                    }

                    Some((
                        cfg_r,
                        test_mode_r,
                        monitors_r,
                        ovl.dirty_gen,
                        ovl.route_gen,
                        ovl.sc_monitor.clone(),
                        ovl.note_until,
                        ovl.grid_hold_until,
                        ovl.last_activity,
                        snap_r,
                    ))
                }
            };

            let Some((
                cfg_r,
                test_mode_r,
                monitors_r,
                render_gen,
                route_gen_r,
                sc_mon_r,
                note_until_r,
                grid_hold_until_r,
                last_activity_r,
                snap_r,
            )) = atomic_snap
            else {
                continue;
            };

            if snap_r.should_auto_hide() {
                if was_visible {
                    ctx.overlay_win.hide();
                    let mut ovl = ctx.lock_ovl();
                    ovl.visible = false;
                    ovl.clear_oled_idle();
                    drop(ovl);
                    ctx.sync_platform_handles();
                }
                continue;
            }

            let eff_monitor_r = if cfg_r.ovl_monitor == "auto" {
                sc_mon_r.clone().unwrap_or_else(|| "auto".to_string())
            } else {
                cfg_r.ovl_monitor.clone()
            };
            let resolved_mon_r = resolve_overlay_monitor(
                &monitors_r,
                &cfg_r.ovl_zone,
                &cfg_r.ovl_monitor,
                cfg_r.ovl_x,
                cfg_r.ovl_y,
                sc_mon_r.as_deref(),
            );
            let scale_target_r = resolved_mon_r
                .as_ref()
                .map(|m| m.id.as_str())
                .unwrap_or(eff_monitor_r.as_str());
            let wl_scale_r = ctx.overlay_win.render_scale(scale_target_r);
            let (dpi_scale_r, max_h_r) = select_monitor_metrics(
                &monitors_r,
                &cfg_r.ovl_zone,
                &cfg_r.ovl_monitor,
                cfg_r.ovl_x,
                cfg_r.ovl_y,
                sc_mon_r.as_deref(),
                wl_scale_r,
            );
            last_dpi_scale = dpi_scale_r;

            let clear_leg_track = route_gen_r != last_route_gen;
            let click_through = snap_r.eff_locked();
            ghost_poll_after = click_through && cfg_r.ovl_ghost && !snap_r.peeking;
            sleep_ovl_oled = cfg_r.ovl_oled;
            sleep_note_until = note_until_r;
            sleep_grid_hold_until = grid_hold_until_r;
            sleep_last_activity = last_activity_r;

            let visit_snap = ctx.lock_visit().clone();
            let auto_load_snap = ctx.snapshot_auto_load();
            let prev_rend = renderer_opt.take();
            let render_res = tokio::task::spawn_blocking(move || {
                let mut rend = prev_rend.unwrap_or_default();
                if clear_leg_track {
                    rend.leg_track.clear();
                }
                rend.visit_tracker = visit_snap;
                let want_grid = rend.want_cargo_grid(&snap_r, &auto_load_snap);
                let frame = rend.render(&snap_r, &auto_load_snap, dpi_scale_r, max_h_r);
                (rend, frame, want_grid)
            })
            .await;
            let Ok((rend_back, frame, want_grid)) = render_res else {
                break;
            };
            renderer_opt = Some(rend_back);
            last_route_gen = route_gen_r;

            // Re-check shutdown & active state after blocking render so hide/quit never flashes back.
            if *shutdown_rx.borrow() {
                ctx.overlay_win.hide();
                break;
            }
            let still_active = {
                let st = ctx.lock_shared();
                let ovl = ctx.lock_ovl();
                st.cfg.overlay || st.ovl_test_mode || ovl.peeking
            };
            if !still_active {
                continue;
            }

            let frame_alpha = frame.global_alpha;
            let concrete_monitor = resolved_mon_r
                .as_ref()
                .map(|m| m.id.clone())
                .unwrap_or(eff_monitor_r);
            let win_cfg = OverlayWindowConfig {
                visible: true,
                click_through,
                exclude_capture: cfg_r.ovl_exclude_capture && !test_mode_r,
                zone: cfg_r.ovl_zone.clone(),
                monitor: concrete_monitor,
                custom_x: cfg_r.ovl_x,
                custom_y: cfg_r.ovl_y,
                global_alpha: frame_alpha,
            };
            ctx.overlay_win.update_frame(frame, win_cfg);
            let became_visible = {
                let mut ovl = ctx.lock_ovl();
                let was_vis_now = ovl.visible;
                ovl.rendered_gen = render_gen;
                ovl.visible = true;
                ovl.last_global_alpha = frame_alpha;
                ovl.last_want_grid = want_grid;
                if !was_vis_now {
                    ovl.record_activity();
                    sleep_last_activity = ovl.last_activity;
                }
                !was_vis_now
            };
            if became_visible {
                ctx.sync_platform_handles();
                if !test_mode_r && cfg_r.overlay {
                    ctx.ovl_poll_notify.notify_one();
                }
            }
        }

        // If a concurrent update bumped `dirty_gen` while we were rendering, redraw immediately.
        if ctx.lock_ovl().is_dirty() {
            continue;
        }

        if ghost_poll_after {
            tokio::select! {
                biased;
                res = shutdown_rx.changed() => {
                    if res.is_err() || *shutdown_rx.borrow() { break; }
                }
                () = ctx.ovl_render_notify.notified() => {}
                () = tokio::time::sleep(Duration::from_millis(60)) => {}
            }
        } else {
            let now = Instant::now();
            let mut next_wake: Option<Duration> = None;
            let mut consider = |d: Duration| {
                next_wake = Some(match next_wake {
                    Some(cur) => cur.min(d),
                    None => d,
                });
            };
            if need_focus_poll {
                consider(
                    last_focus_poll
                        .map(|t| Duration::from_millis(400).saturating_sub(t.elapsed()))
                        .unwrap_or(Duration::ZERO),
                );
            }
            if need_mon_poll {
                consider(
                    last_mon_poll
                        .map(|t| Duration::from_secs(2).saturating_sub(t.elapsed()))
                        .unwrap_or(Duration::ZERO),
                );
            }
            if sleep_ovl_oled {
                let idle = sleep_last_activity.elapsed();
                if idle < Duration::from_secs(OLED_IDLE_SECS) {
                    consider(Duration::from_secs(OLED_IDLE_SECS).saturating_sub(idle));
                } else {
                    consider(Duration::from_secs(15).saturating_sub(last_oled_tick.elapsed()));
                }
            }
            if let Some(u) = sleep_note_until {
                consider(u.saturating_duration_since(now));
            }
            if let Some(u) = sleep_grid_hold_until {
                consider(u.saturating_duration_since(now));
            }

            if let Some(dur) = next_wake {
                let wait = dur.max(Duration::from_millis(15));
                tokio::select! {
                    biased;
                    res = shutdown_rx.changed() => {
                        if res.is_err() || *shutdown_rx.borrow() { break; }
                    }
                    () = ctx.ovl_render_notify.notified() => {}
                    () = tokio::time::sleep(wait) => {}
                }
            } else {
                tokio::select! {
                    biased;
                    res = shutdown_rx.changed() => {
                        if res.is_err() || *shutdown_rx.borrow() { break; }
                    }
                    () = ctx.ovl_render_notify.notified() => {}
                }
            }
        }
    }
}

// ============================================================================
// Flight-Deck Local HTTP Server Lifecycle & State Builder
// ============================================================================

async fn sync_deck_server(ctx: &AppContext) {
    let mut holder = ctx.deck_holder.lock().await;
    let (want_on, want_lan, want_port) = {
        let st = ctx.lock_shared();
        (st.cfg.deck_on, st.cfg.deck_lan, st.cfg.deck_port)
    };
    if !want_on {
        if let Some(h) = holder.handle.take() {
            h.stop_async().await;
        }
        let mut st = ctx.lock_shared();
        st.deck_active = false;
        st.deck_bound_port = None;
        st.deck_url = None;
        st.deck_display_url = None;
        drop(st);
        ctx.request_ui_repaint();
        return;
    }

    if holder.handle.is_some() && holder.lan == want_lan && holder.port == want_port {
        return;
    }

    if let Some(old) = holder.handle.take() {
        old.stop_async().await;
    }

    let state_ctx = ctx.clone();
    let on_state = Arc::new(move || {
        let (cfg, tel_status, tel_state) = {
            let st = state_ctx.lock_shared();
            (st.cfg.clone(), st.tel_status, st.tel_state.clone())
        };
        let ovl_data = state_ctx.lock_ovl().live_data.clone();
        let auto_load = state_ctx.snapshot_auto_load();
        let visit = state_ctx.lock_visit().clone();
        let dr = state_ctx.lock_deck_rt();
        let mut leg = state_ctx
            .deck_leg_track
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        build_deck_state_json(
            &cfg,
            tel_status,
            tel_state.as_ref(),
            &ovl_data,
            &auto_load,
            &visit,
            &mut leg,
            &dr,
        )
    });

    let cmd_ctx = ctx.clone();
    let on_cmd: AsyncCmdCallback = Arc::new(move |deck_cmd: DeckCmd| {
        let c = cmd_ctx.clone();
        Box::pin(async move { handle_deck_command_async(c, deck_cmd).await })
    });

    match start_deck_server_async(want_port, want_lan, on_state, on_cmd).await {
        Ok(handle) => {
            let full_url = handle.url();
            let disp_url = handle.display_url();
            let bound_port = handle.port;
            holder.lan = want_lan;
            holder.port = want_port;
            holder.handle = Some(handle);
            {
                let mut st = ctx.lock_shared();
                st.deck_active = true;
                st.deck_bound_port = Some(bound_port);
                st.deck_url = Some(full_url);
                st.deck_display_url = Some(disp_url.clone());
                // Never log the `#t=` session token!
                st.push_log(format!("Flight-Deck: {disp_url}"));
            }
            ctx.ovl_poll_notify.notify_one();
        }
        Err(e) => {
            let mut st = ctx.lock_shared();
            st.deck_active = false;
            st.deck_bound_port = None;
            st.deck_url = None;
            st.deck_display_url = None;
            st.push_log(format!("Flight-Deck error: {e}"));
        }
    }
    ctx.request_ui_repaint();
}

async fn handle_deck_command_async(ctx: AppContext, deck_cmd: DeckCmd) -> Value {
    match deck_cmd.cmd.as_str() {
        "scan" => {
            let (valid, running, pair_stale, shot_method, screen, lang) = {
                let st = ctx.lock_shared();
                (
                    st.cfg.is_valid_code(),
                    st.running,
                    st.pair_stale,
                    st.cfg.shot.clone(),
                    st.cfg.screen.clone(),
                    st.cfg.effective_lang(),
                )
            };
            if !valid {
                let err = t_or(lang, "bad_code").to_string();
                return json!({ "ok": false, "error": err, "msg": err });
            }
            if !running || pair_stale {
                if let Err(err) = start_scanner_blocking_probe(&ctx).await {
                    return json!({ "ok": false, "error": err, "msg": err });
                }
            }
            {
                let st = ctx.lock_shared();
                if !st.cfg.is_valid_code() {
                    let err = t_or(lang, "bad_code").to_string();
                    return json!({ "ok": false, "error": err, "msg": err });
                }
                if st.pair_stale {
                    let err = t_or(lang, "pair_stale_ovl").to_string();
                    return json!({ "ok": false, "error": err, "msg": err });
                }
            }
            let was_busy = {
                let mut bl = ctx.scan_backlog.lock().unwrap_or_else(|e| e.into_inner());
                match bl.try_reserve_manual() {
                    Ok(b) => b,
                    Err(()) => {
                        let err = t_or(lang, "busy").to_string();
                        return json!({ "ok": false, "error": err, "msg": err });
                    }
                }
            };
            let guard = ManualReservationGuard::new(Arc::clone(&ctx.scan_backlog));
            match capture_manual_scan_reserved(&ctx, shot_method, screen, lang, was_busy, guard)
                .await
            {
                Ok(()) => json!({ "ok": true }),
                Err(err) => json!({ "ok": false, "error": err, "msg": err }),
            }
        }
        "prev" | "next" | "recalc" => {
            let mapped = if deck_cmd.cmd == "recalc" {
                "replan"
            } else {
                deck_cmd.cmd.as_str()
            };
            match execute_overlay_route_cmd(&ctx, mapped, None, true).await {
                Ok(v) => v,
                Err(err) => json!({ "ok": false, "error": err, "msg": err }),
            }
        }
        "loss" => {
            let reason = if deck_cmd.reason.trim().is_empty() {
                "Loss".to_string()
            } else {
                deck_cmd.reason.trim().chars().take(48).collect()
            };
            let loc = ctx
                .lock_shared()
                .tel_state
                .as_ref()
                .map(|t| t.loc.clone())
                .unwrap_or_default();
            let mut dr = ctx.lock_deck_rt();
            dr.losses = dr.losses.saturating_add(1);
            dr.push_event(LedgerEvent {
                kind: "loss".to_string(),
                label: reason,
                delta: 0,
                time: Local::now().format("%H:%M").to_string(),
                loc,
            });
            json!({ "ok": true })
        }
        "crash_ack" => {
            ctx.lock_deck_rt().crash_warn = false;
            json!({ "ok": true })
        }
        _ => json!({ "ok": false, "error": "unknown cmd" }),
    }
}

/// Builds the `/api/deck/state` JSON payload served to LAN/localhost Flight-Deck clients.
/// Strictly omits `uec`, `tel_pass`, `telPass`, and `passphrase` (with defense-in-depth scrubbing).
#[allow(clippy::too_many_arguments)]
fn build_deck_state_json(
    cfg: &Config,
    tel_status: TelemetryStatus,
    tel_state: Option<&TelemetryState>,
    ovl_data: &Value,
    auto_load: &AutoLoadCache,
    visit_tracker: &StopVisitTracker,
    leg_track: &mut LegProgressTracker,
    deck_rt: &DeckRuntime,
) -> Value {
    let lang = cfg.effective_lang();
    let connected = tel_status == TelemetryStatus::Live && tel_state.is_some();
    let live_tel = if connected { tel_state } else { None };
    let phase = live_tel
        .map(|t| {
            let p = t.phase.trim();
            if p.is_empty() { "ground" } else { p }
        })
        .unwrap_or("standby");

    let mut ovl_out = ovl_data.clone();
    annotate_stops_auto_load(&mut ovl_out, auto_load);

    let nav_json = build_deck_nav_json(live_tel, &ovl_out, auto_load, visit_tracker, leg_track, lang);

    let mut tel_obj = Map::new();
    tel_obj.insert("connected".into(), Value::Bool(connected));
    tel_obj.insert(
        "speedUnit".into(),
        Value::String(if cfg.tel_speed_unit == "ms" {
            "ms".into()
        } else {
            "kmh".into()
        }),
    );

    if let Some(t) = live_tel {
        tel_obj.insert("ship".into(), Value::String(t.ship.clone()));
        tel_obj.insert("shipClass".into(), Value::String(t.ship_class.clone()));
        tel_obj.insert("system".into(), Value::String(t.system.clone()));
        tel_obj.insert("loc".into(), Value::String(t.loc.clone()));
        tel_obj.insert("inShip".into(), Value::Bool(t.in_ship));
        tel_obj.insert("landed".into(), t.landed.map_or(Value::Null, Value::Bool));
        tel_obj.insert(
            "doorsOpen".into(),
            t.doors_open.map_or(Value::Null, Value::Bool),
        );
        tel_obj.insert(
            "doorsLocked".into(),
            t.doors_locked.map_or(Value::Null, Value::Bool),
        );
        tel_obj.insert("armistice".into(), Value::Bool(t.armistice));
        if let Some(v) = t.vtol {
            tel_obj.insert("vtol".into(), Value::Bool(v));
        }
        if let Some(c) = t.cruise {
            tel_obj.insert("cruise".into(), Value::Bool(c));
        }
        if let Some(e) = t.engines_on {
            tel_obj.insert("enginesOn".into(), Value::Bool(e));
        }
        if let Some(s) = t.shields_on {
            tel_obj.insert("shieldsOn".into(), Value::Bool(s));
        }
        if let Some(w) = t.weapons_on {
            tel_obj.insert("weaponsOn".into(), Value::Bool(w));
        }
        if !t.master_mode.is_empty() {
            tel_obj.insert("masterMode".into(), Value::String(t.master_mode.clone()));
        }
        tel_obj.insert("proxWarn".into(), Value::Bool(t.prox_warn));
        tel_obj.insert("hit".into(), Value::Bool(t.hit));
        tel_obj.insert("misl".into(), Value::Bool(t.misl));
        if let Some(v) = t.shield_pct {
            tel_obj.insert("shieldPct".into(), Value::from(v));
        }
        if !t.shield_faces.is_empty() {
            tel_obj.insert("shieldFaces".into(), json!(t.shield_faces));
        }
        if let Some(v) = t.boost_pct {
            tel_obj.insert("boostPct".into(), Value::from(v));
        }
        if let Some(v) = t.decoy {
            tel_obj.insert("decoy".into(), Value::from(v));
        }
        if let Some(v) = t.noise {
            tel_obj.insert("noise".into(), Value::from(v));
        }
        if let Some(v) = t.speed_ms.filter(|v| v.is_finite()) {
            tel_obj.insert("speed".into(), json!(v));
        }
        if let Some(v) = t.alt_m.filter(|v| v.is_finite()) {
            tel_obj.insert("alt".into(), json!(v));
        }
        if let Some(v) = t.radar_alt_m.filter(|v| v.is_finite()) {
            tel_obj.insert("radarAlt".into(), json!(v));
        }
        if let Some(v) = t.h2_pct {
            tel_obj.insert("h2".into(), Value::from(v));
        }
        if let Some(v) = t.qt_pct {
            tel_obj.insert("qtFuel".into(), Value::from(v));
        }
        let is_qt = t.qt_state == "traveling" || t.qt_state == "aligning";
        tel_obj.insert("qt".into(), Value::Bool(is_qt));
        tel_obj.insert("qtState".into(), Value::String(t.qt_state.clone()));
        tel_obj.insert("qtSpool".into(), json!(t.qt_spool));
        if !t.qt_dest.is_empty() {
            tel_obj.insert("qtDest".into(), Value::String(t.qt_dest.clone()));
        }
        if let Some(v) = t.qt_eta.filter(|v| v.is_finite()) {
            tel_obj.insert("qtEta".into(), json!(v));
        }
        if let Some(v) = t.qt_dist_m.filter(|v| v.is_finite()) {
            tel_obj.insert("qtDistM".into(), json!(v));
        }
        if let Some(v) = t.o2_pct {
            tel_obj.insert("o2".into(), Value::from(v));
        }
        if let Some(v) = t.ext_temp {
            tel_obj.insert("extTemp".into(), Value::from(v));
        }
        if let Some(v) = t.grav.filter(|v| v.is_finite()) {
            tel_obj.insert("grav".into(), json!(v));
        }
        if let Some(v) = t.breathable {
            tel_obj.insert("breathable".into(), Value::Bool(v));
        }
        if let Some(v) = t.rad_rate.filter(|v| v.is_finite()) {
            tel_obj.insert("rad".into(), json!(v));
        }
        if let Some(v) = t.server_fps.filter(|v| v.is_finite()) {
            tel_obj.insert("serverFps".into(), json!(v));
        }
        if !t.server_health.is_empty() {
            tel_obj.insert(
                "serverHealth".into(),
                Value::String(t.server_health.clone()),
            );
        }
        if let Some(ref c) = t.contract {
            tel_obj.insert(
                "contract".into(),
                json!({
                    "id": c.id,
                    "rev": c.rev,
                    "title": c.title,
                    "giver": c.giver,
                    "obj": c.obj,
                    "objs": c.objs,
                    "done": c.done,
                    "total": c.total,
                    "endsMs": c.ends_ms,
                }),
            );
        }
    }

    let ship_locs: Vec<Value> = cfg
        .ship_locs
        .iter()
        .take(8)
        .map(|s| {
            json!({
                "ship": s.ship,
                "loc": s.loc,
                "sys": s.sys,
                "scu": s.scu,
                "time": s.time,
            })
        })
        .collect();

    let net_uec = live_tel
        .and_then(|t| t.session_profit)
        .unwrap_or(deck_rt.trade_delta)
        .saturating_sub(deck_rt.loss_uec);
    let elapsed_hrs = deck_rt.session_start.elapsed().as_secs_f64() / 3600.0;
    let per_hour = if elapsed_hrs >= (1.0 / 60.0) && net_uec != 0 {
        (net_uec as f64 / elapsed_hrs).round() as i64
    } else {
        0
    };
    let events: Vec<Value> = deck_rt
        .events
        .iter()
        .take(10)
        .map(|e| {
            json!({
                "kind": e.kind,
                "label": e.label,
                "delta": e.delta,
                "time": e.time,
                "loc": e.loc,
            })
        })
        .collect();

    let mut out = json!({
        "lang": lang.code(),
        "theme": cfg.app_theme,
        "phase": phase,
        "crashWarn": deck_rt.crash_warn,
        "crashShip": deck_rt.crash_ship,
        "crashLoc": deck_rt.crash_loc,
        "tel": Value::Object(tel_obj),
        "nav": nav_json,
        "ovl": ovl_out,
        "shipLocs": ship_locs,
        "ledger": {
            "netUec": net_uec,
            "perHour": per_hour,
            "runs": deck_rt.runs,
            "losses": deck_rt.losses,
            "events": events,
        },
    });
    strip_sensitive_deck_fields(&mut out);
    out
}

fn build_deck_nav_json(
    tel_state: Option<&TelemetryState>,
    ovl_data: &Value,
    auto_load: &AutoLoadCache,
    visit_tracker: &StopVisitTracker,
    leg_track: &mut LegProgressTracker,
    lang: Lang,
) -> Value {
    let act = ovl_data.get("active").and_then(Value::as_object);
    let stops = act
        .and_then(|a| a.get("stops"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let aid = act
        .and_then(|a| a.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let step = act
        .and_then(|a| a.get("step"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;

    let target_idx = pick_nav_stop_idx(stops, step, tel_state, Some(visit_tracker), aid);
    let cur_stop = stops.get(target_idx);
    if tel_state.is_none() && cur_stop.is_none() {
        return Value::Null;
    }
    let after_stop = stops.get(target_idx + 1);
    let default_tel = TelemetryState::default();
    let tel = tel_state.unwrap_or(&default_tel);
    let (c_dest, c_leaf, c_act) = parse_contract_nav(tel.contract.as_ref());

    let mut plan = build_nav_plan(
        tel,
        cur_stop,
        &c_dest,
        &c_leaf,
        &c_act,
        after_stop,
        auto_load,
        lang,
    );
    plan.target_idx = target_idx;
    if let Some(live_tel) = tel_state {
        plan.progress = update_leg_progress(leg_track, &plan, live_tel);
    }
    plan.to_json()
}

fn annotate_stops_auto_load(ovl: &mut Value, auto_load: &AutoLoadCache) {
    let Some(stops) = ovl
        .get_mut("active")
        .and_then(Value::as_object_mut)
        .and_then(|a| a.get_mut("stops"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for stop in stops.iter_mut() {
        let al = auto_load.stop_auto_load(stop);
        if let Some(obj) = stop.as_object_mut() {
            if obj.get("autoLoad").is_none_or(Value::is_null) {
                obj.insert("autoLoad".to_string(), Value::Bool(al));
            }
        }
    }
}

// ============================================================================
// Screenshot Self-Test & Updater Tasks
// ============================================================================

async fn run_test_screenshot(ctx: &AppContext) {
    let (already_busy, shot, screen, lang) = {
        let mut st = ctx.lock_shared();
        if st.shot_busy {
            (true, String::new(), String::new(), st.cfg.effective_lang())
        } else {
            st.shot_busy = true;
            st.last_shot_msg = None;
            (
                false,
                st.cfg.shot.clone(),
                st.cfg.screen.clone(),
                st.cfg.effective_lang(),
            )
        }
    };
    if already_busy {
        return;
    }
    ctx.request_ui_repaint();

    let res = {
        let _cap_guard = ctx.capture_lock.lock().await;
        tokio::task::spawn_blocking(move || capture_screen(&shot, &screen)).await
    };
    match res {
        Ok(Ok(cap)) => {
            ctx.play_if_enabled(SoundKind::Shot);
            let w = cap.image.width();
            let h = cap.image.height();
            let msg = t_or(lang, "shot_ok")
                .replace("{m}", &cap.backend)
                .replace("{w}", &w.to_string())
                .replace("{h}", &h.to_string());
            ctx.lock_shared().push_log(&msg);

            let hdr = tokio::task::spawn_blocking(move || prepare_ocr_image(&cap.image).status)
                .await
                .unwrap_or(HdrStatus::Normal);
            match hdr {
                HdrStatus::Black => {
                    let warn = t_or(lang, "hdr_black").to_string();
                    let mut st = ctx.lock_shared();
                    st.push_log(&warn);
                    st.last_shot_msg = Some((false, warn));
                    st.shot_busy = false;
                    drop(st);
                    ctx.play_if_enabled(SoundKind::HdrWarn);
                }
                HdrStatus::Hdr => {
                    let note = t_or(lang, "hdr_norm");
                    let mut st = ctx.lock_shared();
                    st.push_log(note);
                    st.last_shot_msg = Some((true, format!("{msg} · {note}")));
                    st.shot_busy = false;
                }
                HdrStatus::Normal => {
                    let mut st = ctx.lock_shared();
                    st.last_shot_msg = Some((true, msg));
                    st.shot_busy = false;
                }
            }
        }
        Ok(Err(e)) => {
            let err_msg = format!("{} ({e})", t_or(lang, "no_shot"));
            let mut st = ctx.lock_shared();
            st.push_log(&err_msg);
            st.last_shot_msg = Some((false, err_msg));
            st.shot_busy = false;
            drop(st);
            ctx.play_if_enabled(SoundKind::Error);
        }
        Err(_) => {
            ctx.lock_shared().shot_busy = false;
        }
    }
    ctx.request_ui_repaint();
}

async fn run_check_updates(ctx: &AppContext) {
    let (url, lang, packaged, already_checking) = {
        let mut st = ctx.lock_shared();
        let lang = st.cfg.effective_lang();
        if st.is_packaged {
            st.update_msg = t_or(lang, "upd_store").to_string();
            (String::new(), lang, true, false)
        } else if st.update_checking || st.update_downloading {
            (String::new(), lang, false, true)
        } else {
            st.update_checking = true;
            st.update_err = false;
            st.update_msg = t_or(lang, "upd_checking").to_string();
            (st.cfg.url.clone(), lang, false, false)
        }
    };
    ctx.request_ui_repaint();
    if packaged || already_checking {
        return;
    }

    let check_res = check_latest(ctx.sync.http_client(), &url, APP_VERSION).await;
    {
        let mut st = ctx.lock_shared();
        apply_check_updates_result(&mut st, lang, check_res);
    }
    ctx.request_ui_repaint();
}

async fn run_install_update(ctx: &AppContext) {
    let (release, was_running, lang) = {
        let mut st = ctx.lock_shared();
        let lang = st.cfg.effective_lang();
        if st.is_packaged || st.update_downloading {
            return;
        }
        let Some(rel) = st.available_update.clone() else {
            return;
        };
        st.update_downloading = true;
        st.update_err = false;
        let msg = format_update_downloading_msg(lang, &rel.version);
        st.update_msg = msg.clone();
        st.push_log(msg);
        (rel, st.running, lang)
    };
    ctx.request_ui_repaint();

    let bytes = match download_verified(ctx.sync.http_client(), &release).await {
        Ok(b) => b,
        Err(e) => {
            let mut st = ctx.lock_shared();
            st.update_downloading = false;
            st.update_err = true;
            let msg = tf(lang, "upd_fail", &[&e]);
            st.update_msg = msg.clone();
            st.push_log(msg);
            drop(st);
            ctx.request_ui_repaint();
            ctx.play_if_enabled(SoundKind::Error);
            return;
        }
    };

    let (prev_notes, prev_ver) = {
        let mut st = ctx.lock_shared();
        st.update_msg = t_or(lang, "upd_inst").to_string();
        let prev = (st.cfg.pending_notes.clone(), st.cfg.last_seen_ver.clone());
        st.cfg.pending_notes = release.notes.clone();
        st.cfg.last_seen_ver = APP_VERSION.to_string();
        st.save_cfg();
        prev
    };
    ctx.request_ui_repaint();

    #[cfg(windows)]
    let install_res =
        tokio::task::spawn_blocking(move || install_verified_update(&bytes, was_running)).await;

    #[cfg(not(windows))]
    let install_res = tokio::task::spawn_blocking(move || {
        cd_core::updater::install_linux_tarball(&bytes)
    })
    .await;

    match install_res {
        Ok(Ok(installed_ok)) => {
            // Hide overlay, release Deck TCP port, and spawn the updated binary BEFORE stopping
            // telemetry or signalling `quit_requested` / `shutdown_tx` so a Linux spawn rollback
            // keeps TelemetryClient and all Tokio loops alive.
            ctx.overlay_win.hide();
            ctx.lock_ovl().visible = false;
            if let Some(h) = ctx.deck_holder.lock().await.handle.take() {
                h.stop_async().await;
            }
            #[cfg(not(windows))]
            if let Err(e) = spawn_updated_linux_binary(&installed_ok, was_running) {
                let (want_deck, want_ovl) = {
                    let mut st = ctx.lock_shared();
                    st.cfg.pending_notes = prev_notes;
                    st.cfg.last_seen_ver = prev_ver;
                    st.save_cfg();
                    st.deck_active = false;
                    st.deck_bound_port = None;
                    st.deck_url = None;
                    st.deck_display_url = None;
                    st.update_downloading = false;
                    st.update_err = true;
                    let msg = tf(lang, "upd_fail", &[&e]);
                    st.update_msg = msg.clone();
                    st.push_log(msg);
                    (st.cfg.deck_on, st.cfg.overlay || st.ovl_test_mode)
                };
                if want_deck {
                    sync_deck_server(ctx).await;
                }
                if want_ovl {
                    ctx.lock_ovl().mark_activity(&ctx.ovl_render_notify);
                }
                ctx.request_ui_repaint();
                ctx.play_if_enabled(SoundKind::Error);
                return;
            }
            #[cfg(windows)]
            let _ = installed_ok;
            ctx.tel_client.stop();
            {
                let mut st = ctx.lock_shared();
                st.update_downloading = false;
                st.update_err = false;
                st.deck_active = false;
                st.deck_bound_port = None;
                st.deck_url = None;
                st.deck_display_url = None;
                let msg = tf(lang, "upd_done", &[&release.version]);
                st.update_msg = msg.clone();
                st.push_log(msg);
                st.quit_requested = true;
            }
            ctx.notify_headless_wake();
            ctx.request_ui_repaint();
            let _ = ctx.shutdown_tx.send(true);
            cd_platform::wake_app_window_close();
            #[cfg(not(windows))]
            spawn_linux_exit_watchdog(ctx);
        }
        Ok(Err(e)) => {
            let mut st = ctx.lock_shared();
            st.cfg.pending_notes = prev_notes;
            st.cfg.last_seen_ver = prev_ver;
            st.save_cfg();
            st.update_downloading = false;
            st.update_err = true;
            let msg = tf(lang, "upd_fail", &[&e]);
            st.update_msg = msg.clone();
            st.push_log(msg);
            drop(st);
            ctx.request_ui_repaint();
            ctx.play_if_enabled(SoundKind::Error);
        }
        Err(_) => {
            let mut st = ctx.lock_shared();
            st.cfg.pending_notes = prev_notes;
            st.cfg.last_seen_ver = prev_ver;
            st.save_cfg();
            st.update_downloading = false;
            st.update_err = true;
            st.update_msg = tf(lang, "upd_fail", &["task aborted"]);
            drop(st);
            ctx.request_ui_repaint();
        }
    }
}

#[cfg(windows)]
fn install_verified_update(bytes: &[u8], was_running: bool) -> Result<(), String> {
    cd_core::updater::launch_windows_swap(bytes, was_running)
}

#[cfg(not(windows))]
fn resolve_installed_ocr_dir(installed_bin: &Path) -> Option<PathBuf> {
    let parent = installed_bin.parent()?;
    if parent.file_name().and_then(|s| s.to_str()) == Some("ocr") {
        Some(parent.to_path_buf())
    } else {
        Some(parent.join("ocr"))
    }
}

#[cfg(not(windows))]
fn spawn_updated_linux_binary(installed_bin: &Path, was_running: bool) -> Result<(), String> {
    use std::os::unix::process::CommandExt;

    let mut cmd = std::process::Command::new(installed_bin);
    cmd.arg("--restart").arg("--updated");
    if was_running {
        cmd.arg("--run");
    }
    if let Some(ocr_dir) = resolve_installed_ocr_dir(installed_bin) {
        cmd.env("CD_OCR_DIR", &ocr_dir);
        let ort_so = ocr_dir.join("libonnxruntime.so");
        if ort_so.is_file() {
            cmd.env("ORT_DYLIB_PATH", &ort_so);
        } else {
            cmd.env_remove("ORT_DYLIB_PATH");
        }
    }
    cmd.process_group(0);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    cmd.spawn()
        .map_err(|e| format!("failed to launch updated binary: {e}"))?;
    Ok(())
}

#[cfg(not(windows))]
fn spawn_linux_exit_watchdog(ctx: &AppContext) {
    let tray = Arc::clone(&ctx.tray);
    let hotkeys = Arc::clone(&ctx.hotkeys);
    let overlay_win = Arc::clone(&ctx.overlay_win);
    let _ = std::thread::Builder::new()
        .name("cd-exit-watchdog".to_string())
        .spawn(move || {
            std::thread::sleep(Duration::from_millis(1500));
            tray.close();
            hotkeys.stop();
            overlay_win.shutdown();
            std::process::exit(0);
        });
}

// ============================================================================
// Pure Helper Functions (Unit-Testable)
// ============================================================================

fn clear_stale_pending_notes_if_needed(
    cfg: &mut Config,
    show_news: bool,
    from_updater: bool,
) -> bool {
    if show_news
        && !from_updater
        && !cfg.last_seen_ver.is_empty()
        && cfg.last_seen_ver != APP_VERSION
        && !cfg.pending_notes.is_empty()
    {
        cfg.pending_notes.clear();
        return true;
    }
    false
}

#[cfg(any(windows, test))]
fn resolve_default_vks_with(cfg: &mut Config, resolver: impl Fn(&str) -> Option<u32>) {
    let scan_trimmed = cfg.scan_key.trim();
    if (scan_trimmed == "ö" || scan_trimmed == "Ö") && cfg.scan_vk == 0x78 {
        if let Some(vk) = resolver(scan_trimmed) {
            if vk != 0 && vk != cfg.auto_vk {
                cfg.scan_vk = vk;
            }
        }
    }
    let auto_trimmed = cfg.auto_key.trim();
    if (auto_trimmed == "ä" || auto_trimmed == "Ä") && cfg.auto_vk == 0x79 {
        if let Some(vk) = resolver(auto_trimmed) {
            if vk != 0 && vk != cfg.scan_vk {
                cfg.auto_vk = vk;
            }
        }
    }
}

fn demo_ocr_ready_msg(lang: Lang) -> &'static str {
    match lang {
        Lang::De => "Texterkennung bereit (PaddleOCR, lokal)",
        Lang::En => "Text recognition ready (PaddleOCR, local)",
        Lang::Fr => "Reconnaissance prête (PaddleOCR, local)",
    }
}

fn finish_scan_worker_idle(st: &mut SharedState) {
    st.busy = false;
    // Preserve BlackFrame (`Warn`) and OcrFailed (`Bad`) status until the next scan or action.
    if !matches!(st.status, ScannerStatus::Warn | ScannerStatus::Bad) {
        st.refresh_status_texts();
    }
}

fn apply_black_frame_status(st: &mut SharedState, lang: Lang) {
    let msg = t_or(lang, "hdr_black");
    st.push_log(msg);
    st.status = ScannerStatus::Warn;
    st.status_title = match lang {
        Lang::De => "Schwarzes Bild".to_string(),
        Lang::En => "Black frame".to_string(),
        Lang::Fr => "Image noire".to_string(),
    };
    st.status_sub = msg.to_string();
}

fn apply_ocr_failed_status(st: &mut SharedState, lang: Lang, err_str: &str) {
    let detail = tf(lang, "ocr_err", &[err_str]);
    st.push_log(&detail);
    st.status = ScannerStatus::Bad;
    st.status_title = t_or(lang, "ocr_fail").to_string();
    st.status_sub = detail;
}

fn reconcile_ocr_warmup_state(
    st: &mut SharedState,
    warm_res: Result<(), String>,
    is_loaded: bool,
    live_load_error: Option<String>,
) -> bool {
    if is_loaded && live_load_error.is_none() {
        let changed = !st.ocr_ready || st.ocr_error.is_some();
        st.ocr_ready = true;
        st.ocr_error = None;
        return changed;
    }
    if let Some(err_str) = live_load_error {
        let same_err = st.ocr_error.as_deref() == Some(err_str.as_str());
        let changed = st.ocr_ready || !same_err;
        let lang = st.cfg.effective_lang();
        st.ocr_ready = false;
        st.ocr_error = Some(err_str.clone());
        if !same_err {
            st.push_log(tf(lang, "ocr_err", &[&err_str]));
        }
        return changed;
    }
    match warm_res {
        Ok(()) => {
            if st.ocr_error.is_none() && !st.ocr_ready {
                st.ocr_ready = true;
                true
            } else {
                false
            }
        }
        Err(err_str) => {
            let same_err = st.ocr_error.as_deref() == Some(err_str.as_str());
            let changed = st.ocr_ready || !same_err;
            let lang = st.cfg.effective_lang();
            st.ocr_ready = false;
            st.ocr_error = Some(err_str.clone());
            if !same_err {
                st.push_log(tf(lang, "ocr_err", &[&err_str]));
            }
            changed
        }
    }
}

fn gamelog_needs_browser_review(resp: &cd_core::sync::TradeResponse) -> bool {
    if let Some(rq) = resp.review_queued {
        return rq > 0;
    }
    let unique_rows = {
        let mut uniq: HashSet<(&str, &str, &str)> = HashSet::new();
        for r in resp.results.iter().filter(|r| r.ok) {
            uniq.insert((r.station.as_str(), r.item.as_str(), r.action.as_str()));
        }
        if uniq.is_empty() {
            resp.saved
        } else {
            uniq.len()
        }
    };
    !(resp.auto_saved > 0 && resp.auto_saved >= unique_rows)
}

fn apply_check_updates_result(
    st: &mut SharedState,
    lang: Lang,
    res: Result<Option<ReleaseInfo>, String>,
) {
    st.update_checking = false;
    if st.update_downloading {
        return;
    }
    match res {
        Ok(Some(info)) => {
            // Keep `cfg.pending_notes` strictly for `run_install_update` so uninstalled release
            // notes never overwrite the current version's "What's new" banner, and leave
            // `update_msg` empty so `ui.rs` shows `first_release_note(rel, lang)` cleanly.
            st.available_update = Some(info);
            st.update_err = false;
            st.update_msg.clear();
        }
        Ok(None) => {
            st.available_update = None;
            st.update_err = false;
            st.update_msg = tf(lang, "upd_none", &[APP_VERSION]);
        }
        Err(e) => {
            st.update_err = true;
            st.update_msg = t_or(lang, "upd_err").to_string();
            st.push_log(tf(lang, "upd_fail", &[&e]));
        }
    }
}

fn format_update_downloading_msg(lang: Lang, version: &str) -> String {
    match lang {
        Lang::De => format!("Lade v{version}…"),
        Lang::En => format!("Downloading v{version}…"),
        Lang::Fr => format!("Téléchargement v{version}…"),
    }
}

fn is_upd_none_msg(msg: &str) -> bool {
    !msg.is_empty()
        && [Lang::De, Lang::En, Lang::Fr]
            .into_iter()
            .any(|l| msg == tf(l, "upd_none", &[APP_VERSION]))
}

fn is_upd_err_msg(msg: &str) -> bool {
    !msg.is_empty()
        && [Lang::De, Lang::En, Lang::Fr]
            .into_iter()
            .any(|l| msg == t_or(l, "upd_err"))
}

fn is_upd_inst_msg(msg: &str) -> bool {
    !msg.is_empty()
        && [Lang::De, Lang::En, Lang::Fr]
            .into_iter()
            .any(|l| msg == t_or(l, "upd_inst"))
}

fn is_last_look_msg(msg: &str) -> bool {
    !msg.is_empty()
        && [Lang::De, Lang::En, Lang::Fr]
            .into_iter()
            .any(|l| msg == t_or(l, "last_look"))
}

fn resolve_picker_start_dir(cfg_path: &str, detected_path: Option<&str>) -> Option<String> {
    let candidate = if !cfg_path.trim().is_empty() {
        Some(cfg_path.trim())
    } else {
        detected_path.map(str::trim).filter(|s| !s.is_empty())
    }?;
    let p = Path::new(candidate);
    let is_log_file = p
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("game.log"));
    if is_log_file || p.is_file() {
        p.parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(|parent| parent.to_string_lossy().into_owned())
    } else {
        Some(candidate.to_string())
    }
}

fn extract_paren_label(raw: &str) -> Option<&str> {
    let open = raw.find('(')?;
    let close = raw.rfind(')')?;
    if close > open + 1 {
        let inner = raw[open + 1..close].trim();
        if !inner.is_empty() {
            return Some(inner);
        }
    }
    None
}

fn localize_hotkey_status(raw: &str, lang: Lang) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return t_or(lang, "hk_none").to_string();
    }
    if trimmed.starts_with("portal+x11") {
        let lbl = extract_paren_label(trimmed).unwrap_or_else(|| t_or(lang, "hk_portal_unset"));
        return format!(
            "{} · {}",
            t_or(lang, "hk_portal").replace("{k}", lbl),
            t_or(lang, "hk_game")
        );
    }
    if trimmed.starts_with("portal") {
        let lbl = extract_paren_label(trimmed).unwrap_or_else(|| t_or(lang, "hk_portal_unset"));
        return t_or(lang, "hk_portal").replace("{k}", lbl);
    }
    if trimmed.eq_ignore_ascii_case("x11") {
        return t_or(lang, "hk_x11").to_string();
    }
    if trimmed.eq_ignore_ascii_case("win32-uipi") {
        return match lang {
            Lang::De => "Blockiert (Star Citizen als Admin? App ohne Admin oder auch als Admin starten)".to_string(),
            Lang::En => "Blocked by Windows UIPI (run Star Citizen non-elevated or Capture as Admin)".to_string(),
            Lang::Fr => "Bloqué par Windows UIPI (lancer Star Citizen sans Admin ou Capture en Admin)".to_string(),
        };
    }
    if trimmed.starts_with("win32") {
        return format!("{} (EAC-safe)", t_or(lang, "hk_x11"));
    }
    trimmed.to_string()
}

fn localized_mod_name(canon: &str, lang: Lang) -> Option<&'static str> {
    match canon {
        "ctrl" => Some(match lang {
            Lang::De => "Strg",
            Lang::En | Lang::Fr => "Ctrl",
        }),
        "alt" => Some("Alt"),
        "shift" => Some(match lang {
            Lang::De => "Umschalt",
            Lang::En => "Shift",
            Lang::Fr => "Maj",
        }),
        "super" => Some("Super"),
        _ => None,
    }
}

fn parse_mod_token(raw: &str) -> Option<&'static str> {
    let tok = raw
        .trim()
        .trim_matches(|c| c == '<' || c == '>')
        .to_ascii_lowercase();
    match tok.as_str() {
        "ctrl" | "control" | "strg" => Some("ctrl"),
        "alt" => Some("alt"),
        "shift" | "umschalt" | "maj" => Some("shift"),
        "super" | "meta" | "win" | "cmd" => Some("super"),
        _ => None,
    }
}

fn format_key_token(token: &str, lang: Lang) -> String {
    let cleaned = token.trim().trim_matches(|c| c == '<' || c == '>');
    if cleaned.is_empty() {
        return String::new();
    }
    if let Some(mod_canon) = parse_mod_token(cleaned) {
        if let Some(m) = localized_mod_name(mod_canon, lang) {
            return m.to_string();
        }
    }
    let low = cleaned.to_ascii_lowercase();
    if let Some(rest) = low.strip_prefix('f') {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            return format!("F{rest}");
        }
    }
    match low.as_str() {
        "space" => match lang {
            Lang::De => "Leertaste".to_string(),
            Lang::En => "Space".to_string(),
            Lang::Fr => "Espace".to_string(),
        },
        "page_up" | "pageup" => match lang {
            Lang::De => "Bild auf".to_string(),
            Lang::En => "Page Up".to_string(),
            Lang::Fr => "Page haut".to_string(),
        },
        "page_down" | "pagedown" | "next" => match lang {
            Lang::De => "Bild ab".to_string(),
            Lang::En => "Page Down".to_string(),
            Lang::Fr => "Page bas".to_string(),
        },
        "home" => match lang {
            Lang::De => "Pos1".to_string(),
            Lang::En => "Home".to_string(),
            Lang::Fr => "Début".to_string(),
        },
        "end" => match lang {
            Lang::De => "Ende".to_string(),
            Lang::En => "End".to_string(),
            Lang::Fr => "Fin".to_string(),
        },
        "insert" => match lang {
            Lang::De => "Einfg".to_string(),
            Lang::En => "Insert".to_string(),
            Lang::Fr => "Inser".to_string(),
        },
        "delete" => match lang {
            Lang::De => "Entf".to_string(),
            Lang::En => "Delete".to_string(),
            Lang::Fr => "Suppr".to_string(),
        },
        "left" | "arrowleft" => "Left".to_string(),
        "right" | "arrowright" => "Right".to_string(),
        "up" | "arrowup" => "Up".to_string(),
        "down" | "arrowdown" => "Down".to_string(),
        "enter" | "return" => "Enter".to_string(),
        "tab" => "Tab".to_string(),
        "backspace" => "Backspace".to_string(),
        "plus" => "+".to_string(),
        "minus" => "-".to_string(),
        "less" => "<".to_string(),
        _ => {
            if cleaned.chars().count() == 1 {
                cleaned.to_uppercase()
            } else {
                cleaned
                    .replace('_', " ")
                    .split_whitespace()
                    .map(|word| {
                        let mut chars = word.chars();
                        match chars.next() {
                            Some(first) => {
                                format!("{}{}", first.to_uppercase(), chars.as_str().to_lowercase())
                            }
                            None => String::new(),
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            }
        }
    }
}

fn vk_to_label(vk: u32, raw_key_hint: Option<&str>, lang: Lang) -> String {
    match vk {
        0 => raw_key_hint
            .map(|h| format_key_token(h, lang))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "?".to_string()),
        0x08 => "Backspace".to_string(),
        0x09 => "Tab".to_string(),
        0x0D => "Enter".to_string(),
        0x10 | 0xA0 | 0xA1 => localized_mod_name("shift", lang)
            .unwrap_or("Shift")
            .to_string(),
        0x11 | 0xA2 | 0xA3 => localized_mod_name("ctrl", lang)
            .unwrap_or("Ctrl")
            .to_string(),
        0x12 | 0xA4 | 0xA5 => "Alt".to_string(),
        0x1B => "Esc".to_string(),
        0x20 => format_key_token("space", lang),
        0x21 => format_key_token("page_up", lang),
        0x22 => format_key_token("page_down", lang),
        0x23 => format_key_token("end", lang),
        0x24 => format_key_token("home", lang),
        0x25 => "Left".to_string(),
        0x26 => "Up".to_string(),
        0x27 => "Right".to_string(),
        0x28 => "Down".to_string(),
        0x2D => format_key_token("insert", lang),
        0x2E => format_key_token("delete", lang),
        0x30..=0x39 | 0x41..=0x5A => ((vk as u8) as char).to_string(),
        0x60..=0x69 => format!("Num {}", vk - 0x60),
        0x6A => "Num *".to_string(),
        0x6B => "Num +".to_string(),
        0x6D => "Num -".to_string(),
        0x6E => "Num .".to_string(),
        0x6F => "Num /".to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        // OEM layout keys vary by keyboard layout (e.g. 0xC0 is Ö on DE vs ` on US).
        0xBA..=0xDF | 0xE2 => {
            if let Some(hint) = raw_key_hint {
                let h = format_key_token(hint, lang);
                let is_static_non_oem = (h.len() == 1
                    && h.as_bytes()[0].is_ascii_alphanumeric())
                    || (h.starts_with('F')
                        && h.len() >= 2
                        && h[1..].bytes().all(|b| b.is_ascii_digit()));
                if !h.is_empty() && !is_static_non_oem {
                    return h;
                }
            }
            if let Some(os_lbl) = vk_char_label(vk) {
                return os_lbl;
            }
            match vk {
                0xBA => "Ü".to_string(),
                0xBB => "+".to_string(),
                0xBC => ",".to_string(),
                0xBD => "-".to_string(),
                0xBE => ".".to_string(),
                0xBF => "#".to_string(),
                0xC0 => "Ö".to_string(),
                0xDB => "ß".to_string(),
                0xDC => "^".to_string(),
                0xDD => "´".to_string(),
                0xDE => "Ä".to_string(),
                0xE2 => "<".to_string(),
                _ => format!("VK {vk:#04X}"),
            }
        }
        other => format!("VK {other:#04X}"),
    }
}

/// Formats a hotkey combo or Win32 virtual key into exact v1.14.1 localized spacing
/// (DE `"Strg + Alt + O"`, EN `"Ctrl + Alt + O"`, FR `"Ctrl + Maj + F8"`).
pub fn format_hotkey_label(
    raw_combo: &str,
    vk: u32,
    lang: Lang,
    win_prefix: Option<&str>,
) -> String {
    let mut has_ctrl = false;
    let mut has_alt = false;
    let mut has_shift = false;
    let mut has_super = false;
    let mut key_token: Option<String> = None;

    let trimmed_raw = raw_combo.trim();
    if trimmed_raw == "+" {
        key_token = Some("plus".to_string());
    } else {
        let trailing_plus = trimmed_raw.ends_with("++");
        let parse_slice = if trailing_plus {
            &trimmed_raw[..trimmed_raw.len() - 1]
        } else {
            trimmed_raw
        };
        for part in parse_slice.split('+') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(m) = parse_mod_token(trimmed) {
                if win_prefix.is_none() {
                    match m {
                        "ctrl" => has_ctrl = true,
                        "alt" => has_alt = true,
                        "shift" => has_shift = true,
                        "super" => has_super = true,
                        _ => {}
                    }
                }
            } else {
                key_token = Some(trimmed.to_string());
            }
        }
        if trailing_plus {
            key_token = Some("plus".to_string());
        }
    }

    if let Some(prefix) = win_prefix {
        for part in prefix.trim().split('+') {
            if let Some(m) = parse_mod_token(part) {
                match m {
                    "ctrl" => has_ctrl = true,
                    "alt" => has_alt = true,
                    "shift" => has_shift = true,
                    "super" => has_super = true,
                    _ => {}
                }
            }
        }
    }

    let mut parts: Vec<String> = Vec::with_capacity(5);
    if has_ctrl {
        parts.push(
            localized_mod_name("ctrl", lang)
                .unwrap_or("Ctrl")
                .to_string(),
        );
    }
    if has_alt {
        parts.push("Alt".to_string());
    }
    if has_shift {
        parts.push(
            localized_mod_name("shift", lang)
                .unwrap_or("Shift")
                .to_string(),
        );
    }
    if has_super {
        parts.push("Super".to_string());
    }

    let key_str = if win_prefix.is_some() {
        if vk > 0 {
            vk_to_label(vk, key_token.as_deref(), lang)
        } else if let Some(ref k) = key_token {
            format_key_token(k, lang)
        } else {
            String::new()
        }
    } else if let Some(ref k) = key_token {
        format_key_token(k, lang)
    } else if parts.is_empty() && vk > 0 {
        vk_to_label(vk, None, lang)
    } else {
        String::new()
    };

    if !key_str.is_empty() {
        parts.push(key_str);
    }

    if parts.is_empty() {
        "?".to_string()
    } else {
        parts.join(" + ")
    }
}

fn scan_key_only_label(cfg: &Config, lang: Lang) -> String {
    if cfg!(windows) {
        format_hotkey_label(&cfg.scan_key, cfg.scan_vk, lang, Some(""))
    } else {
        let full = format_hotkey_label(&cfg.scan_key, cfg.scan_vk, lang, None);
        full.rsplit(" + ").next().unwrap_or("Ö").to_string()
    }
}

fn format_started_log(cfg: &Config, lang: Lang, is_windows: bool) -> String {
    if is_windows {
        let k = scan_key_only_label(cfg, lang);
        tf(lang, "started", &[&k])
    } else {
        let combo = format_hotkey_label(&cfg.scan_key, cfg.scan_vk, lang, None);
        match lang {
            Lang::De => format!("Gestartet, {combo} scannt"),
            Lang::En => format!("Started, {combo} scans"),
            Lang::Fr => format!("Démarré, {combo} scanne"),
        }
    }
}

fn format_hotkey_sub(cfg: &Config, lang: Lang) -> String {
    if cfg!(windows) {
        let k = scan_key_only_label(cfg, lang);
        tf(lang, "run_hot_sub", &[&k])
    } else {
        let k = format_hotkey_label(&cfg.scan_key, cfg.scan_vk, lang, None);
        t_or(lang, "sub_hot").replace("{k}", &k)
    }
}

fn is_safe_http_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://"))
        && !trimmed.chars().any(|c| c.is_control())
}

fn open_safe_url(raw: &str) {
    let trimmed = raw.trim();
    if is_safe_http_url(trimmed) {
        open_url(trimmed);
    }
}

fn cargo_map_signature(data: &Value) -> String {
    let Some(cm) = data.get("cargoMap").and_then(Value::as_object) else {
        return String::new();
    };
    let id = cm.get("id").and_then(Value::as_str).unwrap_or("");
    let used = cm.get("used").and_then(Value::as_i64).unwrap_or(0);
    let blocks = cm
        .get("blocks")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    format!("{id}|{used}|{blocks}")
}

fn extract_active_stop(data: &Value) -> Option<(String, usize, String, String)> {
    let act = data.get("active")?.as_object()?;
    let aid = act.get("id").and_then(Value::as_str)?.to_string();
    let stops = act.get("stops")?.as_array()?;
    if stops.is_empty() {
        return None;
    }
    let step = (act.get("step").and_then(Value::as_u64).unwrap_or(0) as usize).min(stops.len() - 1);
    let name = stops[step]
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let sys_raw = stops[step]
        .get("sys")
        .or_else(|| stops[step].get("system"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let place = stops[step]
        .get("place")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let key = stops[step]
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let stop_sys = resolve_astro(sys_raw, &[&name, place, key]).0;
    Some((aid, step, name, stop_sys))
}

fn should_accept_ocr_text(auto: bool, joined: &str) -> bool {
    !auto || matches_terminal_words(joined)
}

fn build_scan_payload(
    pair_code: &str,
    lang_code: &str,
    auto: bool,
    ocr_json: Value,
    proof_b64: String,
    captured_at_ms: i64,
    tel: Option<&ScanTelemetry>,
) -> Value {
    let mut payload = json!({
        "pair": pair_code,
        "ver": APP_VERSION,
        "lang": lang_code,
        "auto": auto,
        "ocr": ocr_json,
        "image": proof_b64,
        "time": captured_at_ms,
    });
    if let Some(t) = tel {
        if let Some(obj) = payload.as_object_mut() {
            let tel_val = if t.in_game {
                json!({
                    "loc": t.loc,
                    "locPath": t.loc_path,
                    "system": t.system,
                    "inGame": true,
                    "ts": t.ts,
                })
            } else {
                json!({
                    "inGame": false,
                    "ts": t.ts,
                })
            };
            obj.insert("tel".to_string(), tel_val);
        }
    }
    payload
}

fn extract_deck_token(url: &str) -> Option<&str> {
    let after = url
        .find("#t=")
        .map(|i| &url[i + 3..])
        .or_else(|| url.find("?t=").map(|i| &url[i + 3..]))?;
    let end = after.find(['&', '#', ' ']).unwrap_or(after.len());
    let tok = &after[..end];
    if tok.is_empty() {
        None
    } else {
        Some(tok)
    }
}

fn redact_query_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while !rest.is_empty() {
        // Store (val_start, stop_on_slash) so `/api/pair/<segment>` stops at the next `/`.
        let mut next_cut: Option<(usize, bool)> = None;
        for (i, ch) in rest.char_indices() {
            if matches!(ch, '#' | '?' | '&') {
                let after = &rest[i + ch.len_utf8()..];
                if after
                    .as_bytes()
                    .get(..2)
                    .is_some_and(|b| b[0].eq_ignore_ascii_case(&b't') && b[1] == b'=')
                {
                    next_cut = Some((i + ch.len_utf8() + 2, false));
                    break;
                }
            } else if ch.eq_ignore_ascii_case(&'b') {
                let slice = &rest[i..];
                if slice.len() >= 7
                    && slice.as_bytes()[..6].eq_ignore_ascii_case(b"bearer")
                    && slice.as_bytes()[6].is_ascii_whitespace()
                {
                    let mut val_start = i + 6;
                    while val_start < rest.len() && rest.as_bytes()[val_start].is_ascii_whitespace()
                    {
                        val_start += 1;
                    }
                    next_cut = Some((val_start, false));
                    break;
                }
            } else if ch.eq_ignore_ascii_case(&'x') {
                let slice = &rest[i..];
                if slice.len() >= 13
                    && slice.as_bytes()[..13].eq_ignore_ascii_case(b"x-deck-token:")
                {
                    let mut val_start = i + 13;
                    while val_start < rest.len() && rest.as_bytes()[val_start].is_ascii_whitespace()
                    {
                        val_start += 1;
                    }
                    next_cut = Some((val_start, false));
                    break;
                }
            } else if ch == '/' {
                let slice = &rest[i..];
                if slice.len() > 10 && slice.as_bytes()[..10].eq_ignore_ascii_case(b"/api/pair/") {
                    let seg_start = i + 10;
                    let after_seg = &rest[seg_start..];
                    let seg_len = after_seg
                        .char_indices()
                        .find(|(_, c)| {
                            c.is_whitespace()
                                || matches!(
                                    c,
                                    '/' | '?' | '#' | '&' | '\'' | '"' | '<' | '>' | ')' | ']' | ','
                                )
                        })
                        .map(|(idx, _)| idx)
                        .unwrap_or(after_seg.len());
                    let seg = &after_seg[..seg_len];
                    let is_static_endpoint = (seg.eq_ignore_ascii_case("ping")
                        || seg.eq_ignore_ascii_case("scan")
                        || seg.eq_ignore_ascii_case("trade"))
                        && !after_seg[seg_len..].starts_with('/');
                    if seg_len > 0 && !is_static_endpoint {
                        next_cut = Some((seg_start, true));
                        break;
                    }
                }
            }
        }
        let Some((val_start, stop_on_slash)) = next_cut else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..val_start]);
        let after_val = &rest[val_start..];
        let val_len = after_val
            .char_indices()
            .find(|(_, c)| {
                c.is_whitespace()
                    || matches!(c, '&' | '\'' | '"' | '<' | '>' | ')' | ']' | ',' | ';')
                    || (stop_on_slash && matches!(c, '/' | '?' | '#'))
            })
            .map(|(idx, _)| idx)
            .unwrap_or(after_val.len());
        if val_len > 0 {
            out.push_str("<redacted>");
        }
        rest = &after_val[val_len..];
    }
    out
}

fn replace_ascii_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() || !needle.is_ascii() {
        return haystack.replace(needle, replacement);
    }
    let h_bytes = haystack.as_bytes();
    let n_bytes = needle.as_bytes();
    if n_bytes.len() > h_bytes.len() {
        return haystack.to_string();
    }
    let mut out = String::with_capacity(haystack.len());
    let mut i = 0;
    let mut last_copied = 0;
    while i + n_bytes.len() <= h_bytes.len() {
        if haystack.is_char_boundary(i)
            && haystack.is_char_boundary(i + n_bytes.len())
            && h_bytes[i..i + n_bytes.len()].eq_ignore_ascii_case(n_bytes)
        {
            out.push_str(&haystack[last_copied..i]);
            out.push_str(replacement);
            i += n_bytes.len();
            last_copied = i;
        } else {
            let step = haystack[i..].chars().next().map_or(1, char::len_utf8);
            i += step;
        }
    }
    out.push_str(&haystack[last_copied..]);
    out
}

fn replace_path_prefix_in_text(
    input: &str,
    prefix: &str,
    replacement: &str,
    case_insensitive: bool,
) -> String {
    let trimmed = prefix.trim_end_matches(['/', '\\']);
    if trimmed.is_empty()
        || trimmed == "/"
        || trimmed == "\\"
        || (trimmed.len() <= 2 && trimmed.as_bytes().get(1) == Some(&b':'))
    {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let p_bytes = trimmed.as_bytes();
    if p_bytes.len() > bytes.len() {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut last_copied = 0usize;
    while i + p_bytes.len() <= bytes.len() {
        let matched = if input.is_char_boundary(i) && input.is_char_boundary(i + p_bytes.len()) {
            if input[i..].starts_with(trimmed) {
                true
            } else {
                case_insensitive
                    && trimmed.is_ascii()
                    && bytes[i..i + p_bytes.len()].eq_ignore_ascii_case(p_bytes)
            }
        } else {
            false
        };
        if matched {
            let end = i + p_bytes.len();
            let boundary_ok = end == input.len()
                || input[end..].chars().next().is_some_and(|c| {
                    c.is_whitespace()
                        || matches!(
                            c,
                            '/' | '\\' | '"' | '\'' | '<' | '>' | '|' | ')' | ']' | ',' | ';'
                        )
                });
            if boundary_ok {
                out.push_str(&input[last_copied..i]);
                out.push_str(replacement);
                i = end;
                last_copied = i;
                continue;
            }
        }
        let step = input[i..].chars().next().map_or(1, char::len_utf8);
        i += step;
    }
    out.push_str(&input[last_copied..]);
    out
}

fn redact_static_user_paths(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut last_copied = 0usize;

    while i < bytes.len() {
        if !input.is_char_boundary(i) {
            i += 1;
            continue;
        }
        let left_boundary_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();

        // Windows `[A-Za-z]:[\\/]+Users[\\/]+[^\\/\s"'<>|]+` (also matches after `\\?\` prefix).
        if left_boundary_ok
            && i + 9 <= bytes.len()
            && bytes[i].is_ascii_alphabetic()
            && bytes[i + 1] == b':'
            && (bytes[i + 2] == b'\\' || bytes[i + 2] == b'/')
        {
            let mut pos = i + 2;
            while pos < bytes.len() && (bytes[pos] == b'\\' || bytes[pos] == b'/') {
                pos += 1;
            }
            if pos + 6 <= bytes.len()
                && input.is_char_boundary(pos)
                && input.is_char_boundary(pos + 5)
                && bytes[pos..pos + 5].eq_ignore_ascii_case(b"users")
                && (bytes[pos + 5] == b'\\' || bytes[pos + 5] == b'/')
            {
                let mut user_start = pos + 5;
                while user_start < bytes.len()
                    && (bytes[user_start] == b'\\' || bytes[user_start] == b'/')
                {
                    user_start += 1;
                }
                if input.is_char_boundary(user_start) {
                    let user_len = input[user_start..]
                        .char_indices()
                        .find(|(_, c)| {
                            c.is_whitespace()
                                || matches!(c, '\\' | '/' | '"' | '\'' | '<' | '>' | '|')
                        })
                        .map(|(idx, _)| idx)
                        .unwrap_or(input.len() - user_start);
                    let user_end = user_start + user_len;
                    let seg = &input[user_start..user_end];
                    if user_len > 0 && seg != "<user>" && seg != "<redacted>" {
                        out.push_str(&input[last_copied..user_start]);
                        out.push_str("<user>");
                        i = user_end;
                        last_copied = i;
                        continue;
                    }
                }
            }
        }

        // Unix `/home/<name>` and `/Users/<name>`.
        if left_boundary_ok && bytes[i] == b'/' {
            let prefix_len = if input[i..].starts_with("/home/") {
                Some(6usize)
            } else if input[i..].starts_with("/Users/") {
                Some(7usize)
            } else {
                None
            };
            if let Some(plen) = prefix_len {
                let user_start = i + plen;
                if input.is_char_boundary(user_start) {
                    let user_len = input[user_start..]
                        .char_indices()
                        .find(|(_, c)| {
                            c.is_whitespace()
                                || matches!(
                                    c,
                                    '/' | '\\' | '"' | '\'' | '<' | '>' | '|' | ')' | ']' | ',' | ';'
                                )
                        })
                        .map(|(idx, _)| idx)
                        .unwrap_or(input.len() - user_start);
                    let user_end = user_start + user_len;
                    let seg = &input[user_start..user_end];
                    if user_len > 0 && seg != "<user>" && seg != "<redacted>" {
                        out.push_str(&input[last_copied..user_start]);
                        out.push_str("<user>");
                        i = user_end;
                        last_copied = i;
                        continue;
                    }
                }
            }
        }

        let step = input[i..].chars().next().map_or(1, char::len_utf8);
        i += step;
    }

    out.push_str(&input[last_copied..]);
    out
}

fn scrub_diag_line(line: &str, code: &str, tel_pass: &str, deck_token: Option<&str>) -> String {
    // Replace exact configured secrets BEFORE token/path redaction so multi-word passphrases
    // containing words like "Bearer" or "?t=" cannot be split into partial leaks.
    let mut out = line.to_string();
    if !tel_pass.is_empty() {
        out = out.replace(tel_pass, "<redacted>");
    }
    if !code.is_empty() {
        out = replace_ascii_case_insensitive(&out, code, "<redacted>");
    }
    if let Some(tok) = deck_token {
        if !tok.is_empty() {
            out = out.replace(tok, "<redacted>");
        }
    }
    out = redact_query_tokens(&out);

    let user_profile = std::env::var("USERPROFILE").ok();
    let home = std::env::var("HOME").ok();
    let mut env_homes: Vec<(&str, bool)> = Vec::with_capacity(2);
    if let Some(ref up) = user_profile {
        env_homes.push((up.as_str(), true));
    }
    if let Some(ref h) = home {
        let is_win = h.as_bytes().get(1) == Some(&b':');
        env_homes.push((h.as_str(), is_win));
    }
    env_homes.sort_by_key(|a| std::cmp::Reverse(a.0.len()));
    for (prefix, ci) in env_homes {
        out = replace_path_prefix_in_text(&out, prefix, "<home>", ci);
    }
    redact_static_user_paths(&out)
}

fn safe_gamelog_diag_label(path: &str) -> String {
    // Split on both '/' and '\\' so Windows paths are scrubbed identically on Linux and Windows.
    let parts: Vec<&str> = path
        .split(['/', '\\'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let file_name = parts.last().copied().unwrap_or("Game.log");
    let channel = parts
        .len()
        .checked_sub(2)
        .and_then(|i| parts.get(i))
        .map(|s| s.to_ascii_uppercase())
        .filter(|c| matches!(c.as_str(), "LIVE" | "HOTFIX" | "PTU" | "EPTU" | "TECH-PREVIEW"));
    match channel {
        Some(ch) => format!("{ch}/{file_name}"),
        None => file_name.to_string(),
    }
}

/// Formats a shareable diagnostic summary with strict redaction of pair codes,
/// telemetry passphrases, wallet UEC, session profit, contracts, deck tokens, and user paths.
pub fn build_diagnostics_text(snap: &UiSnapshot) -> String {
    use std::fmt::Write as _;

    let code = snap.cfg.code.trim();
    let tel_pass = snap.cfg.tel_pass.trim();
    let deck_token = snap.deck_url.as_deref().and_then(extract_deck_token);
    let scrub = |s: &str| scrub_diag_line(s, code, tel_pass, deck_token);

    let mut out = String::with_capacity(1024);
    let _ = writeln!(out, "CargoDeck Capture Diagnostics");
    let _ = writeln!(out, "version: {APP_VERSION}");
    let _ = writeln!(out, "os: {}", std::env::consts::OS);
    let _ = writeln!(
        out,
        "flags: wayland={} gamescope={} packaged={}",
        snap.is_wayland, snap.is_gamescope, snap.is_packaged
    );

    let ocr_line = if snap.ocr_ready {
        "ready".to_string()
    } else if let Some(ref err) = snap.ocr_error {
        format!("error: {}", scrub(err.trim()))
    } else {
        "loading".to_string()
    };
    let _ = writeln!(out, "ocr: {ocr_line}");
    let _ = writeln!(
        out,
        "scanner: mode={} interval={}s running={} busy={} pending={} pair_stale={}",
        snap.cfg.mode,
        snap.cfg.interval,
        snap.running,
        snap.busy,
        snap.pending_count,
        snap.pair_stale
    );

    match snap.gamelog_path.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(p) => {
            let _ = writeln!(
                out,
                "gamelog: enabled={} detected=yes ({})",
                snap.cfg.gamelog,
                safe_gamelog_diag_label(p)
            );
        }
        None => {
            let _ = writeln!(
                out,
                "gamelog: enabled={} detected=no",
                snap.cfg.gamelog
            );
        }
    }

    let _ = writeln!(
        out,
        "telemetry: enabled={} status={}",
        snap.cfg.tel_on,
        snap.tel_status.as_str()
    );
    if let Some(ref tel) = snap.tel_state {
        let loc_path = tel.loc_path.join(" > ");
        let landed = match tel.landed {
            Some(v) => v.to_string(),
            None => "unknown".to_string(),
        };
        let fps = match tel.server_fps {
            Some(v) if v.is_finite() => format!("{v:.1}"),
            _ => "none".to_string(),
        };
        let _ = writeln!(
            out,
            "telemetry_state: in_game={} in_menu={} phase={} system={} loc={} loc_path={} ship={} landed={} server_fps={}",
            tel.in_game,
            tel.in_menu,
            tel.phase,
            tel.system,
            tel.loc,
            loc_path,
            tel.ship,
            landed,
            fps,
        );
    }

    let last_title = scrub(snap.last_scan_title.trim());
    let last_sub = scrub(snap.last_scan_sub.trim());
    let _ = writeln!(out, "last_scan: {last_title} | {last_sub}");

    out.push_str("activity:\n");
    for line in snap.log_lines.iter().take(40) {
        out.push_str("  ");
        out.push_str(&scrub(line));
        out.push('\n');
    }
    out
}

fn gamelog_action_label(lang: Lang, action: &str) -> &str {
    // Server reports action from the shop's perspective: SELLS = player buys, BUYS = player sells.
    if action.eq_ignore_ascii_case("SELLS") {
        t_or(lang, "gl_buy")
    } else {
        t_or(lang, "gl_sell")
    }
}

fn format_gamelog_trade_ok(
    lang: Lang,
    item: &str,
    action: &str,
    price: f64,
    station: &str,
) -> String {
    let kind_lbl = gamelog_action_label(lang, action);
    let station_leaf = station.rsplit('>').next().unwrap_or(station).trim();
    tf(
        lang,
        "gl_ok",
        &[
            item,
            kind_lbl,
            &(price.round() as i64).to_string(),
            station_leaf,
        ],
    )
}

fn matching_cargo_used_for_ship(live_data: &Value, ship: &str) -> i32 {
    let ship_trimmed = ship.trim();
    if ship_trimmed.is_empty() {
        return 0;
    }
    let Some(cm) = live_data.get("cargoMap") else {
        return 0;
    };
    let cm_ship = cm.get("ship").and_then(Value::as_str).unwrap_or("").trim();
    if cm_ship.is_empty() || !cm_ship.eq_ignore_ascii_case(ship_trimmed) {
        return 0;
    }
    cm.get("used")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .clamp(0, i32::MAX as i64) as i32
}

fn extract_active_and_next_stop(
    data: &Value,
) -> Option<(String, usize, String, String, Option<NextStopMeta>)> {
    let act = data.get("active")?.as_object()?;
    let aid = act.get("id").and_then(Value::as_str)?.to_string();
    let stops = act.get("stops")?.as_array()?;
    if stops.is_empty() {
        return None;
    }
    let step = (act.get("step").and_then(Value::as_u64).unwrap_or(0) as usize).min(stops.len() - 1);
    let cur = stops[step]
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let cur_sys_raw = stops[step]
        .get("sys")
        .or_else(|| stops[step].get("system"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let cur_place = stops[step]
        .get("place")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let cur_key = stops[step]
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let cur_sys = resolve_astro(cur_sys_raw, &[&cur, cur_place, cur_key]).0;
    let next = stops.get(step + 1).and_then(|s| {
        let name = s
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty())?
            .to_string();
        let sys = s
            .get("sys")
            .or_else(|| s.get("system"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let place = s
            .get("place")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let key = s
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        Some(NextStopMeta {
            name,
            sys,
            place,
            key,
        })
    });
    Some((aid, step, cur, cur_sys, next))
}

fn pins_count(live_data: &Value, test_mode: bool, test_kind: u8) -> usize {
    let raw_len = if test_mode {
        let (_, demo) = sample_test_data(test_kind);
        demo.get("pins")
            .and_then(Value::as_array)
            .map_or(0, Vec::len)
    } else {
        live_data
            .get("pins")
            .and_then(Value::as_array)
            .map_or(0, Vec::len)
    };
    raw_len.min(6)
}

fn pin_id_at(live_data: &Value, idx: usize, test_mode: bool, test_kind: u8) -> Option<String> {
    let source = if test_mode {
        Some(sample_test_data(test_kind).1)
    } else {
        None
    };
    let root = source.as_ref().unwrap_or(live_data);
    let arr = root.get("pins")?.as_array()?;
    let n = arr.len().min(6);
    if n == 0 {
        return None;
    }
    arr.get(idx.min(n - 1))?
        .get("id")?
        .as_str()
        .map(ToString::to_string)
}

fn select_monitor_metrics(
    monitors: &[MonitorInfo],
    zone: &str,
    monitor: &str,
    custom_x: Option<i32>,
    custom_y: Option<i32>,
    sc_monitor: Option<&str>,
    wayland_render_scale: Option<f32>,
) -> (f32, u32) {
    let chosen = resolve_overlay_monitor(monitors, zone, monitor, custom_x, custom_y, sc_monitor);
    match chosen {
        Some(m) => {
            let raw_scale = wayland_render_scale.unwrap_or(m.scale);
            let scale = if raw_scale.is_finite() && raw_scale > 0.25 {
                raw_scale.clamp(0.5, 4.0)
            } else {
                1.0
            };
            let (eff_work_h, margin) = if wayland_render_scale.is_some() {
                let m_sc = if m.scale.is_finite() && m.scale > 0.25 {
                    m.scale
                } else {
                    1.0
                };
                let buf_h = (((m.work_h as f32) / m_sc) * scale).round().max(240.0) as u32;
                (buf_h, (32.0 * scale).round() as u32)
            } else {
                (m.work_h, 32)
            };
            let max_h = eff_work_h.saturating_sub(margin).max(240);
            (scale, max_h)
        }
        None => {
            let scale = wayland_render_scale
                .filter(|s| s.is_finite() && *s > 0.25)
                .map(|s| s.clamp(0.5, 4.0))
                .unwrap_or(1.0);
            (scale, 1020)
        }
    }
}

fn cursor_inside_bounds(
    cursor: Option<(i32, i32)>,
    bounds: Option<(i32, i32, u32, u32)>,
    pad: i32,
) -> bool {
    let (Some((cx, cy)), Some((x, y, w, h))) = (cursor, bounds) else {
        return false;
    };
    let pad = pad.max(0);
    cx >= x.saturating_sub(pad)
        && cy >= y.saturating_sub(pad)
        && cx <= x.saturating_add(w as i32).saturating_add(pad)
        && cy <= y.saturating_add(h as i32).saturating_add(pad)
}

fn step_ghost_mul(current: f64, hovering: bool) -> f64 {
    let target = if hovering { 0.05 } else { 1.0 };
    let next = current + (target - current) * 0.28;
    if (target - next).abs() < 0.01 {
        target
    } else {
        next.clamp(0.05, 1.0)
    }
}

fn step_oled_state(
    oled_enabled: bool,
    visible: bool,
    idle_elapsed: Duration,
    cur_step: usize,
) -> (bool, (i32, i32), usize) {
    if !oled_enabled || !visible || idle_elapsed < Duration::from_secs(OLED_IDLE_SECS) {
        return (false, (0, 0), 0);
    }
    let next_step = (cur_step + 1) % OLED_SHIFTS.len();
    (true, OLED_SHIFTS[next_step], next_step)
}

fn record_ship_loc(
    ship_locs: &mut Vec<ShipLocEntry>,
    tel: &TelemetryState,
    scu: i32,
    time_str: &str,
) -> bool {
    let ship = tel.ship.trim();
    let loc = tel.loc.trim();
    if ship.is_empty() || loc.is_empty() {
        return false;
    }
    let sys = tel.system.trim();
    let next_scu = scu.max(0);
    if let Some(existing) = ship_locs.first() {
        if existing.ship.eq_ignore_ascii_case(ship)
            && existing.loc.eq_ignore_ascii_case(loc)
            && existing.sys.eq_ignore_ascii_case(sys)
            && existing.scu == next_scu
        {
            return false;
        }
    }
    ship_locs.retain(|e| !e.ship.eq_ignore_ascii_case(ship));
    ship_locs.insert(
        0,
        ShipLocEntry {
            ship: ship.to_string(),
            loc: loc.to_string(),
            sys: sys.to_string(),
            scu: next_scu,
            time: time_str.to_string(),
        },
    );
    if ship_locs.len() > 8 {
        ship_locs.truncate(8);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk_keys(v: &Value, keys: &mut Vec<String>) {
        match v {
            Value::Object(map) => {
                for (k, val) in map {
                    keys.push(k.to_ascii_lowercase());
                    walk_keys(val, keys);
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    walk_keys(item, keys);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn deck_state_json_never_leaks_wallet_or_passphrase() {
        let cfg = Config {
            tel_pass: "SuperSecretSC5Passphrase!".to_string(),
            tel_sync_budget: true,
            ship_locs: vec![ShipLocEntry {
                ship: "C2 Hercules".to_string(),
                loc: "Everus Harbor".to_string(),
                sys: "Stanton".to_string(),
                scu: 696,
                time: "14:30".to_string(),
            }],
            ..Config::default()
        };

        let tel = TelemetryState {
            in_game: true,
            in_ship: true,
            phase: "orbit".to_string(),
            ship: "C2 Hercules".to_string(),
            system: "Stanton".to_string(),
            loc: "Everus Harbor".to_string(),
            uec: Some(42_999_888),
            session_profit: Some(250_000),
            qt_pct: Some(80),
            h2_pct: Some(92),
            server_fps: Some(29.5),
            server_health: "green".to_string(),
            ..TelemetryState::default()
        };

        // Even if an upstream JSON blob accidentally contained sensitive fields, defense-in-depth scrubs them.
        let ovl_data = json!({
            "active": {
                "id": "r1",
                "step": 0,
                "stops": [
                    { "name": "Everus Harbor", "sys": "Stanton", "buy": [] },
                    { "name": "Area18", "sys": "Stanton", "sell": [] }
                ]
            },
            "uec": 999_999,
            "tel_pass": "leak1",
            "passphrase": "leak2"
        });

        let auto_load = AutoLoadCache::default();
        let visit = StopVisitTracker::new();
        let mut leg = LegProgressTracker::default();
        let dr = DeckRuntime::default();

        let state = build_deck_state_json(
            &cfg,
            TelemetryStatus::Live,
            Some(&tel),
            &ovl_data,
            &auto_load,
            &visit,
            &mut leg,
            &dr,
        );

        let serialized = serde_json::to_string(&state).expect("serialize deck state");
        assert!(!serialized.contains("SuperSecretSC5Passphrase"));
        assert!(!serialized.contains("42999888"));
        assert!(!serialized.contains("leak1"));
        assert!(!serialized.contains("leak2"));

        let mut all_keys = Vec::new();
        walk_keys(&state, &mut all_keys);
        for forbidden in ["uec", "tel_pass", "telpass", "passphrase"] {
            assert!(
                !all_keys.iter().any(|k| k == forbidden),
                "forbidden key `{forbidden}` leaked into /api/deck/state"
            );
        }

        // Core expected fields are present and accurate.
        assert_eq!(state["phase"], "orbit");
        assert_eq!(state["tel"]["connected"], true);
        assert_eq!(state["tel"]["ship"], "C2 Hercules");
        assert_eq!(state["ledger"]["netUec"], 250_000);
        assert_eq!(state["shipLocs"][0]["ship"], "C2 Hercules");
        assert!(state["nav"].is_object());
    }

    #[test]
    fn scan_backlog_enforces_manual_cap_and_drops_auto_when_busy() {
        let mut bl = ScanBacklog::default();

        // Auto-scan accepted when completely idle.
        assert!(bl.push_auto());
        // Duplicate auto-scan dropped while one is pending.
        assert!(!bl.push_auto());
        let first = bl.pop_next().expect("auto job");
        assert!(first.auto);
        assert!(bl.busy);

        // Auto-scan dropped while worker is busy.
        assert!(!bl.push_auto());

        // Manual scans accepted up to strict cap 6.
        for i in 1..=MAX_MANUAL_SCAN_BACKLOG {
            assert_eq!(bl.push_manual(None, 1_700_000_000_000), Ok(i));
        }
        // 7th manual scan rejected.
        assert_eq!(bl.push_manual(None, 1_700_000_000_000), Err(()));

        // Drain all 6 manual jobs in FIFO order.
        for _ in 0..MAX_MANUAL_SCAN_BACKLOG {
            let job = bl.pop_next().expect("manual job");
            assert!(!job.auto);
            assert_eq!(job.captured_at_ms, 1_700_000_000_000);
        }
        assert!(bl.pop_next().is_none());
        assert!(bl.mark_idle_if_empty());
        assert!(!bl.busy);
    }

    #[test]
    fn copilot_mutes_in_combat_and_fires_on_rising_edges() {
        let mut cp = CopilotState::default();
        let t0 = Instant::now();

        let mut tel = TelemetryState {
            in_game: true,
            in_ship: true,
            is_pilot: true,
            in_combat: true,
            doors_open: Some(true),
            landed: Some(false),
            speed_ms: Some(80.0),
            h2_pct: Some(10),
            server_health: "red".to_string(),
            ..TelemetryState::default()
        };

        // Combat strictly mutes every chime.
        assert!(cp.evaluate(&tel, t0).is_empty());

        // Out of combat: rising edges fire Ramp, Fuel, SrvBad once.
        tel.in_combat = false;
        let chimes = cp.evaluate(&tel, t0 + Duration::from_secs(1));
        assert!(chimes.contains(&SoundKind::Ramp));
        assert!(chimes.contains(&SoundKind::Fuel));
        assert!(chimes.contains(&SoundKind::SrvBad));

        // Sustained state does not re-fire.
        assert!(cp.evaluate(&tel, t0 + Duration::from_secs(2)).is_empty());

        // QT 10s arrival chime fires when phase == "qt" and eta enters 1..=10s.
        tel.phase = "qt".to_string();
        tel.qt_state = "traveling".to_string();
        tel.qt_eta = Some(14.0);
        assert!(cp.evaluate(&tel, t0 + Duration::from_secs(3)).is_empty());
        tel.qt_eta = Some(9.5);
        assert_eq!(
            cp.evaluate(&tel, t0 + Duration::from_secs(4)),
            vec![SoundKind::Qt10]
        );
    }

    #[test]
    fn ghost_lerp_and_oled_anti_burn_in_transitions() {
        let mut g = 1.0;
        for _ in 0..20 {
            g = step_ghost_mul(g, true);
        }
        assert!((g - 0.05).abs() < 1e-6);

        for _ in 0..20 {
            g = step_ghost_mul(g, false);
        }
        assert!((g - 1.0).abs() < 1e-6);

        // Before 60s idle, OLED dim stays off and shift stays (0,0).
        let (dim0, sh0, st0) = step_oled_state(true, true, Duration::from_secs(30), 0);
        assert!(!dim0);
        assert_eq!(sh0, (0, 0));
        assert_eq!(st0, 0);

        // Past 60s idle, OLED dims and rotates through pixel shifts.
        let (dim1, sh1, st1) = step_oled_state(true, true, Duration::from_secs(65), 0);
        assert!(dim1);
        assert_eq!(sh1, OLED_SHIFTS[1]);
        assert_eq!(st1, 1);

        // Disabled OLED always resets cleanly.
        let (dim2, sh2, _) = step_oled_state(false, true, Duration::from_secs(120), st1);
        assert!(!dim2);
        assert_eq!(sh2, (0, 0));
    }

    #[test]
    fn ship_locs_breadcrumbs_deduplicate_and_cap_at_8() {
        let mut locs = Vec::new();
        for i in 0..10 {
            let tel = TelemetryState {
                ship: format!("Ship {i}"),
                loc: format!("Station {i}"),
                system: "Stanton".to_string(),
                ..TelemetryState::default()
            };
            assert!(record_ship_loc(&mut locs, &tel, 100, "12:00"));
        }
        assert_eq!(locs.len(), 8);
        assert_eq!(locs[0].ship, "Ship 9");

        // Same ship at same location with identical SCU is a no-op (prevents disk write thrash).
        let same = TelemetryState {
            ship: "Ship 9".to_string(),
            loc: "Station 9".to_string(),
            system: "Stanton".to_string(),
            ..TelemetryState::default()
        };
        assert!(!record_ship_loc(&mut locs, &same, 100, "12:05"));

        // Loading/unloading cargo while parked updates SCU instead of freezing at old value.
        assert!(record_ship_loc(&mut locs, &same, 42, "12:06"));
        assert_eq!(locs[0].scu, 42);
        assert!(!record_ship_loc(&mut locs, &same, 42, "12:07"));

        // Moving an existing ship promotes it to index 0 without duplicating.
        let moved = TelemetryState {
            ship: "Ship 4".to_string(),
            loc: "Orison".to_string(),
            system: "Stanton".to_string(),
            ..TelemetryState::default()
        };
        assert!(record_ship_loc(&mut locs, &moved, 64, "12:10"));
        assert_eq!(locs.len(), 8);
        assert_eq!(locs[0].ship, "Ship 4");
        assert_eq!(locs[0].loc, "Orison");
    }

    fn make_shared_state(cfg: Config) -> SharedState {
        let lang = cfg.effective_lang();
        SharedState {
            cfg,
            running: false,
            busy: false,
            status: ScannerStatus::Idle,
            status_title: String::new(),
            status_sub: String::new(),
            last_scan_title: t_or(lang, "last_none").to_string(),
            last_scan_sub: String::new(),
            pending_count: 0,
            pair_stale: false,
            ocr_ready: true,
            ocr_error: None,
            log_lines: VecDeque::new(),
            tel_status: TelemetryStatus::Off,
            tel_state: None,
            tel_diag: Vec::new(),
            tel_diag_busy: false,
            gamelog_path: None,
            deck_url: None,
            deck_display_url: None,
            deck_bound_port: None,
            deck_active: false,
            ovl_locked: true,
            ovl_test_mode: false,
            ovl_test_kind: 0,
            ovl_test_ship: 0,
            ovl_backend: "test".to_string(),
            monitors: Vec::new(),
            shot_backends: Vec::new(),
            last_shot_msg: None,
            shot_busy: false,
            raw_hotkey_status: "x11".to_string(),
            hotkey_status: localize_hotkey_status("x11", lang),
            capturing_key: false,
            update_checking: false,
            update_downloading: false,
            update_err: false,
            update_msg: String::new(),
            available_update: None,
            show_news: false,
            news_forced: false,
            offline_demo: false,
            is_packaged: false,
            is_wayland: false,
            is_gamescope: false,
            show_window_req: false,
            switch_page_req: None,
            quit_requested: false,
            wayland_topmost_noted: false,
            gamelog_pick_busy: false,
            last_print: None,
            config_path_override: None,
        }
    }

    fn temp_cfg_path(tag: &str) -> PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir()
            .join(format!("cd-ctrl-test-{}-{n}", std::process::id()))
            .join(format!("{tag}.json"))
    }

    fn start_isolated_controller(cfg: Config, tag: &str) -> (AppController, PathBuf) {
        let path = temp_cfg_path(tag);
        let _ = std::fs::remove_file(&path);
        let (tx, rx) = std::sync::mpsc::channel();
        let ctrl = AppController::start(cfg, false, false, tx, rx);
        ctrl.ctx.lock_shared().config_path_override = Some(path.clone());
        (ctrl, path)
    }

    fn wait_for(timeout: Duration, mut pred: impl FnMut() -> bool) {
        let deadline = Instant::now() + timeout;
        while !pred() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn shared_state_status_transitions_cover_stale_pending_live_and_idle() {
        let cfg = Config {
            lang: "en".to_string(),
            ..Config::default()
        };
        let mut st = make_shared_state(cfg);

        // Missing pairing code -> Idle
        st.refresh_status_texts();
        assert_eq!(st.status, ScannerStatus::Idle);

        // Valid code + running -> Live
        st.cfg.code = "ABCDEF234567".to_string();
        st.running = true;
        st.refresh_status_texts();
        assert_eq!(st.status, ScannerStatus::Live);

        // Pending queued scans -> Waiting
        st.pending_count = 2;
        st.refresh_status_texts();
        assert_eq!(st.status, ScannerStatus::Waiting);

        // Stale pair code -> Warn (takes priority over Waiting/Live)
        st.pair_stale = true;
        st.refresh_status_texts();
        assert_eq!(st.status, ScannerStatus::Warn);

        // Busy OCR -> Reading (takes priority while scanning)
        st.busy = true;
        st.refresh_status_texts();
        assert_eq!(st.status, ScannerStatus::Reading);
    }

    #[test]
    fn autostep_enforces_12s_retry_cooldown_per_route_step() {
        let t0 = Instant::now();
        assert!(autostep_cooldown_ready("", None, "r1:0", t0));
        assert!(!autostep_cooldown_ready("r1:0", Some(t0), "r1:0", t0 + Duration::from_secs(11)));
        assert!(autostep_cooldown_ready("r1:0", Some(t0), "r1:0", t0 + Duration::from_secs(12)));
        // Advancing to a new stop key does not wait on the prior stop's retry timer.
        assert!(autostep_cooldown_ready("r1:0", Some(t0), "r1:1", t0 + Duration::from_secs(1)));
    }

    #[test]
    fn safe_url_filter_blocks_non_http_and_control_chars() {
        assert!(is_safe_http_url("https://sccargodeck.com"));
        assert!(is_safe_http_url("http://127.0.0.1:29430/#t=abc"));
        assert!(!is_safe_http_url("file:///etc/passwd"));
        assert!(!is_safe_http_url("javascript:alert(1)"));
        assert!(!is_safe_http_url("ms-msdt:/id"));
        assert!(!is_safe_http_url("https://sccargodeck.com/\r\nInjected"));
    }

    #[test]
    fn overlay_runtime_bumps_cm_rev_only_when_cargo_map_changes() {
        let notify = Notify::new();
        let mut ovl = OverlayRuntime {
            dirty_gen: 0,
            rendered_gen: 0,
            ..OverlayRuntime::default()
        };
        let d1 = json!({
            "active": { "id": "r1", "step": 0 },
            "cargoMap": { "id": "m1", "used": 64, "blocks": [[0, 0, 0, 0, 2, 2, 2, 8, 1, 1]] }
        });
        ovl.update_live_data(d1.clone(), &notify);
        assert_eq!(ovl.cm_rev, 1);
        assert!(ovl.is_dirty());

        // Identical payload does not re-dirty or bump cm_rev.
        ovl.rendered_gen = ovl.dirty_gen;
        ovl.update_live_data(d1, &notify);
        assert_eq!(ovl.cm_rev, 1);
        assert!(!ovl.is_dirty());

        // Route step change without cargoMap change marks dirty but preserves 3D CAD cache rev.
        let d2 = json!({
            "active": { "id": "r1", "step": 1 },
            "cargoMap": { "id": "m1", "used": 64, "blocks": [[0, 0, 0, 0, 2, 2, 2, 8, 1, 1]] }
        });
        ovl.update_live_data(d2, &notify);
        assert_eq!(ovl.cm_rev, 1);
        assert!(ovl.is_dirty());

        // New cargoMap bumps cm_rev and clears manual grid stage override.
        ovl.grid_stage_manual = true;
        let d3 = json!({
            "active": { "id": "r1", "step": 1 },
            "cargoMap": { "id": "m2", "used": 128, "blocks": [[0, 0, 0, 0, 2, 2, 2, 8, 1, 1]] }
        });
        ovl.update_live_data(d3, &notify);
        assert_eq!(ovl.cm_rev, 2);
        assert!(!ovl.grid_stage_manual);
    }

    #[test]
    fn ui_snapshot_debug_redacts_deck_token_and_tel_pass() {
        let cfg = Config {
            tel_pass: "MySecretSC5Pass!".to_string(),
            deck_port: 29430,
            ..Config::default()
        };
        let mut st = make_shared_state(cfg);
        st.deck_url = Some("http://192.168.1.50:31234/#t=0123456789abcdef0123456789abcdef".into());
        st.deck_display_url = Some("http://192.168.1.50:31234/".into());
        st.deck_bound_port = Some(31234);
        st.deck_active = true;

        let snap = st.snapshot();
        assert_eq!(snap.deck_port, 31234);

        let dbg = format!("{snap:?}");
        assert!(dbg.contains("http://192.168.1.50:31234/#t=<redacted>"));
        assert!(!dbg.contains("0123456789abcdef0123456789abcdef"));
        assert!(!dbg.contains("MySecretSC5Pass!"));
        assert!(dbg.contains("deck_port: 31234"));
    }

    #[test]
    fn deck_port_falls_back_to_cfg_port_when_inactive() {
        let cfg = Config {
            deck_port: 29435,
            ..Config::default()
        };
        let mut st = make_shared_state(cfg);

        assert_eq!(st.snapshot().deck_port, 29435);
        st.deck_bound_port = Some(40123);
        assert_eq!(st.snapshot().deck_port, 40123);
    }

    #[test]
    fn attach_egui_ctx_and_set_capturing_key_command_work() {
        let mut cfg = Config::default();
        cfg.normalize();
        let (tx, rx) = std::sync::mpsc::channel();
        let ctrl = AppController::start(cfg, false, false, tx, rx);
        ctrl.attach_egui_ctx(egui::Context::default());
        ctrl.send(UiCommand::SetCapturingKey(true));
        wait_for(Duration::from_secs(2), || ctrl.ctx.lock_shared().capturing_key);
        assert!(ctrl.ctx.lock_shared().capturing_key);
        ctrl.send(UiCommand::SetCapturingKey(false));
        wait_for(Duration::from_secs(2), || !ctrl.ctx.lock_shared().capturing_key);
        assert!(!ctrl.ctx.lock_shared().capturing_key);
        ctrl.shutdown();
    }

    #[test]
    fn patch_commands_never_overwrite_sibling_fields_and_skip_fsync_when_save_now_false() {
        let mut cfg = Config {
            lang: "en".to_string(),
            code: "ABCDEF234567".to_string(),
            tel_pass: "InitialPass".to_string(),
            ovl_opacity: 60,
            ovl_zone: "mid_right".to_string(),
            sounds: true,
            ..Config::default()
        };
        cfg.normalize();
        let (ctrl, path) = start_isolated_controller(cfg, "patch-siblings");

        // Live opacity slider drag with save_now == false updates memory & marks overlay dirty
        // without touching disk or clobbering any sibling field.
        {
            let mut ovl = ctrl.ctx.lock_ovl();
            ovl.rendered_gen = ovl.dirty_gen;
        }
        ctrl.send(UiCommand::PatchOverlay {
            zone: None,
            monitor: None,
            theme: None,
            opacity: Some(74),
            ship_bar: None,
            ghost: None,
            autohide: None,
            zen: None,
            oled: None,
            exclude_capture: None,
            audio_copilot: None,
            save_now: false,
        });
        wait_for(Duration::from_secs(2), || {
            ctrl.snapshot().cfg.ovl_opacity == 74
        });
        std::thread::sleep(Duration::from_millis(25));
        assert_eq!(ctrl.snapshot().cfg.ovl_opacity, 74);
        assert!(ctrl.ctx.lock_ovl().is_dirty());
        assert!(
            !path.exists(),
            "save_now=false must not write config to disk"
        );

        // Concurrent-style blur patches on distinct fields all preserve each other cleanly.
        ctrl.send(UiCommand::PatchUrl("https://example.test/".to_string()));
        ctrl.send(UiCommand::PatchCode("ghjk-2345-6789".to_string()));
        ctrl.send(UiCommand::PatchTelPass("  UpdatedPass  ".to_string()));
        ctrl.send(UiCommand::PatchTelSpeedUnit("ms".to_string()));
        ctrl.send(UiCommand::PatchTelSync {
            ship: Some(false),
            loc: None,
            autostep: Some(false),
            contract: None,
            session: None,
            budget: Some(true),
        });
        ctrl.send(UiCommand::PatchAppOption {
            topmost: None,
            sounds: Some(false),
            notify: None,
            autostart: None,
            mode: None,
            interval: Some(12),
            shot: Some("grim".to_string()),
            screen: None,
            save_now: true,
        });
        ctrl.send(UiCommand::PatchHotkey {
            slot: HotkeySlot::Peek,
            combo: "<f7>".to_string(),
            vk: 0x76,
        });
        ctrl.send(UiCommand::PatchOverlay {
            zone: Some("bot_right".to_string()),
            monitor: None,
            theme: Some("light".to_string()),
            opacity: Some(74),
            ship_bar: None,
            ghost: None,
            autohide: None,
            zen: Some(true),
            oled: None,
            exclude_capture: None,
            audio_copilot: None,
            save_now: true,
        });
        wait_for(Duration::from_secs(3), || {
            let s = ctrl.snapshot();
            s.cfg.ovl_zone == "bot_right" && s.cfg.ovl_zen && path.exists()
        });

        let snap = ctrl.snapshot();
        assert_eq!(snap.cfg.url, "https://example.test");
        assert_eq!(snap.cfg.code, "GHJK23456789");
        assert!(!snap.pair_stale);
        assert_eq!(snap.cfg.tel_pass, "UpdatedPass");
        assert_eq!(snap.cfg.tel_speed_unit, "ms");
        assert!(!snap.cfg.tel_sync_ship);
        assert!(snap.cfg.tel_sync_loc);
        assert!(!snap.cfg.tel_autostep);
        assert!(snap.cfg.tel_sync_budget);
        assert!(!snap.cfg.sounds);
        assert_eq!(snap.cfg.interval, 12);
        assert_eq!(snap.cfg.shot, "grim");
        assert_eq!(snap.cfg.peek_key, "<f7>");
        assert_eq!(snap.cfg.ovl_peek_vk, 0x76);
        assert_eq!(snap.cfg.ovl_zone, "bot_right");
        assert_eq!(snap.cfg.ovl_theme, "light");
        assert_eq!(snap.cfg.ovl_opacity, 74);
        assert!(snap.cfg.ovl_zen);
        assert!(path.exists(), "save_now=true must persist config to disk");

        ctrl.shutdown();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn set_lang_updates_last_scan_title_update_msg_and_hotkey_status() {
        let mut cfg = Config {
            lang: "de".to_string(),
            ..Config::default()
        };
        cfg.normalize();
        let (ctrl, path) = start_isolated_controller(cfg, "set-lang");
        let raw_hk = {
            let mut st = ctrl.ctx.lock_shared();
            st.last_scan_title = t_or(Lang::De, "last_none").to_string();
            st.update_msg = tf(Lang::De, "upd_none", &[APP_VERSION]);
            st.raw_hotkey_status.clone()
        };

        ctrl.send(UiCommand::SetLang("en".to_string()));
        wait_for(Duration::from_secs(2), || ctrl.snapshot().cfg.lang == "en");
        let snap_en = ctrl.snapshot();
        assert_eq!(snap_en.last_scan_title, t_or(Lang::En, "last_none"));
        assert_eq!(snap_en.update_msg, tf(Lang::En, "upd_none", &[APP_VERSION]));
        assert_eq!(
            snap_en.hotkey_status,
            localize_hotkey_status(&raw_hk, Lang::En)
        );

        // Packaged build refreshes upd_store as well, while real scan title is preserved.
        {
            let mut st = ctrl.ctx.lock_shared();
            st.is_packaged = true;
            st.last_scan_title = "12 prices at 14:20".to_string();
        }
        ctrl.send(UiCommand::SetLang("fr".to_string()));
        wait_for(Duration::from_secs(2), || ctrl.snapshot().cfg.lang == "fr");
        let snap_fr = ctrl.snapshot();
        assert_eq!(snap_fr.last_scan_title, "12 prices at 14:20");
        assert_eq!(snap_fr.update_msg, t_or(Lang::Fr, "upd_store"));
        assert_eq!(
            snap_fr.hotkey_status,
            localize_hotkey_status(&raw_hk, Lang::Fr)
        );
        assert_ne!(snap_en.hotkey_status, snap_fr.hotkey_status);

        ctrl.shutdown();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn set_overlay_on_false_clears_test_mode_and_test_kind_activates_test_mode() {
        let mut cfg = Config {
            lang: "en".to_string(),
            overlay: true,
            ..Config::default()
        };
        cfg.normalize();
        let (ctrl, path) = start_isolated_controller(cfg, "ovl-test");

        // SetOverlayTestKind(4) clamps <= 4 (Caterpillar) and activates test mode immediately.
        ctrl.send(UiCommand::SetOverlayTestKind(9));
        wait_for(Duration::from_secs(2), || ctrl.snapshot().ovl_test_mode);
        let snap1 = ctrl.snapshot();
        assert!(snap1.ovl_test_mode);
        assert_eq!(snap1.ovl_test_kind, 4);
        assert_eq!(snap1.ovl_test_ship, 2);

        // Disabling overlay immediately turns off any active test overlay.
        ctrl.send(UiCommand::SetOverlayOn(false));
        wait_for(Duration::from_secs(2), || !ctrl.snapshot().cfg.overlay);
        let snap2 = ctrl.snapshot();
        assert!(!snap2.cfg.overlay);
        assert!(!snap2.ovl_test_mode);

        ctrl.shutdown();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn start_scanner_with_invalid_code_requests_page_4_and_toggle_topmost_notes_wayland_once() {
        let mut cfg = Config {
            lang: "de".to_string(),
            code: String::new(),
            ..Config::default()
        };
        cfg.normalize();
        let (ctrl, path) = start_isolated_controller(cfg, "start-and-topmost");
        ctrl.ctx.lock_shared().is_wayland = true;

        ctrl.send(UiCommand::StartScanner);
        wait_for(Duration::from_secs(2), || {
            ctrl.snapshot().switch_page_req == Some(4)
        });
        assert_eq!(ctrl.snapshot().switch_page_req, Some(4));

        ctrl.send(UiCommand::ClearSwitchPageReq);
        wait_for(Duration::from_secs(2), || {
            ctrl.snapshot().switch_page_req.is_none()
        });
        assert_eq!(ctrl.snapshot().switch_page_req, None);

        // ToggleTopmost mirrors pinned and logs topmost_wayland_note exactly once.
        ctrl.send(UiCommand::ToggleTopmost);
        wait_for(Duration::from_secs(2), || ctrl.snapshot().cfg.topmost);
        ctrl.send(UiCommand::ToggleTopmost);
        wait_for(Duration::from_secs(2), || !ctrl.snapshot().cfg.topmost);
        ctrl.send(UiCommand::ToggleTopmost);
        wait_for(Duration::from_secs(2), || ctrl.snapshot().cfg.topmost);
        let snap = ctrl.snapshot();
        assert!(snap.cfg.topmost);
        assert_eq!(snap.cfg.pinned, snap.cfg.topmost);
        let note = t_or(Lang::De, "topmost_wayland_note");
        let count = snap.log_lines.iter().filter(|l| l.contains(note)).count();
        assert_eq!(count, 1);

        ctrl.shutdown();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn push_log_uses_two_spaces_without_brackets() {
        let mut st = make_shared_state(Config::default());
        st.push_log("Scanner ready");
        let line = st.log_lines.front().expect("log entry");
        assert!(!line.starts_with('['), "log must not use brackets: {line}");
        assert!(line.ends_with("  Scanner ready"), "expected 2 spaces: {line}");
        assert_eq!(line.len(), "HH:MM:SS  Scanner ready".len());
    }

    #[test]
    fn format_hotkey_label_matches_v1_14_1_localized_spacing() {
        // DE
        assert_eq!(format_hotkey_label("<ctrl>+ö", 0xC0, Lang::De, None), "Strg + Ö");
        assert_eq!(format_hotkey_label("<ctrl>+<alt>+o", 0x4F, Lang::De, None), "Strg + Alt + O");
        assert_eq!(format_hotkey_label("<ctrl>+<alt>+l", 0x4C, Lang::De, None), "Strg + Alt + L");
        assert_eq!(format_hotkey_label("<f8>", 0x77, Lang::De, None), "F8");
        assert_eq!(format_hotkey_label("<shift>", 0x10, Lang::De, None), "Umschalt");
        assert_eq!(format_hotkey_label("<ctrl>+<shift>+o", 0x4F, Lang::De, None), "Strg + Umschalt + O");

        // EN
        assert_eq!(format_hotkey_label("<ctrl>+ö", 0xC0, Lang::En, None), "Ctrl + Ö");
        assert_eq!(format_hotkey_label("<ctrl>+<alt>+o", 0x4F, Lang::En, None), "Ctrl + Alt + O");
        assert_eq!(format_hotkey_label("<ctrl>+<alt>+l", 0x4C, Lang::En, None), "Ctrl + Alt + L");
        assert_eq!(format_hotkey_label("<f8>", 0x77, Lang::En, None), "F8");
        assert_eq!(format_hotkey_label("<shift>", 0x10, Lang::En, None), "Shift");

        // FR
        assert_eq!(format_hotkey_label("<ctrl>+ö", 0xC0, Lang::Fr, None), "Ctrl + Ö");
        assert_eq!(format_hotkey_label("<ctrl>+<alt>+o", 0x4F, Lang::Fr, None), "Ctrl + Alt + O");
        assert_eq!(format_hotkey_label("<ctrl>+<alt>+l", 0x4C, Lang::Fr, None), "Ctrl + Alt + L");
        assert_eq!(format_hotkey_label("<f8>", 0x77, Lang::Fr, None), "F8");
        assert_eq!(format_hotkey_label("<shift>", 0x10, Lang::Fr, None), "Maj");

        // Windows win_prefix mode
        assert_eq!(format_hotkey_label("ö", 0xC0, Lang::De, Some("ctrl")), "Strg + Ö");
        assert_eq!(format_hotkey_label("ö", 0x78, Lang::En, Some("ctrl")), "Ctrl + F9");
        assert_eq!(format_hotkey_label("", 0x4F, Lang::De, Some("ctrl+alt")), "Strg + Alt + O");
        assert_eq!(format_hotkey_label("", 0x77, Lang::En, Some("")), "F8");
    }

    #[test]
    fn stale_pending_notes_cleared_on_upgrade_unless_from_updater() {
        let mut cfg = Config {
            last_seen_ver: "1.14.1".to_string(),
            ..Config::default()
        };
        cfg.pending_notes
            .insert("en".to_string(), vec!["Old v1.14.1 note".to_string()]);

        // With --updated flag, freshly downloaded notes are preserved.
        assert!(!clear_stale_pending_notes_if_needed(&mut cfg, true, true));
        assert!(!cfg.pending_notes.is_empty());

        // Without --updated flag on version mismatch, stale notes are cleared.
        assert!(clear_stale_pending_notes_if_needed(&mut cfg, true, false));
        assert!(cfg.pending_notes.is_empty());
    }

    #[test]
    fn windows_default_vk_resolution_maps_german_keys_with_f9_f10_fallback() {
        let mut cfg = Config {
            scan_key: "ö".to_string(),
            auto_key: "ä".to_string(),
            scan_vk: 0x78,
            auto_vk: 0x79,
            ..Config::default()
        };
        resolve_default_vks_with(&mut cfg, |k| match k {
            "ö" => Some(0xC0),
            "ä" => Some(0xDE),
            _ => None,
        });
        assert_eq!(cfg.scan_vk, 0xC0);
        assert_eq!(cfg.auto_vk, 0xDE);

        // US layout fallback keeps F9/F10 intact.
        let mut us = Config {
            scan_key: "ö".to_string(),
            auto_key: "ä".to_string(),
            scan_vk: 0x78,
            auto_vk: 0x79,
            ..Config::default()
        };
        resolve_default_vks_with(&mut us, |_| None);
        assert_eq!(us.scan_vk, 0x78);
        assert_eq!(us.auto_vk, 0x79);
    }

    #[test]
    fn manual_scan_now_autostarts_scanner_when_stopped_with_valid_code() {
        let mut cfg = Config {
            lang: "en".to_string(),
            url: "http://127.0.0.1:9".to_string(),
            code: "ABCDEF234567".to_string(),
            sounds: false,
            notify: false,
            ..Config::default()
        };
        cfg.normalize();
        let (ctrl, path) = start_isolated_controller(cfg, "scan-autostart");
        assert!(!ctrl.snapshot().running);

        ctrl.send(UiCommand::ScanNow { auto: false });
        wait_for(Duration::from_secs(2), || ctrl.snapshot().running);
        assert!(ctrl.snapshot().running);

        ctrl.shutdown();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn localize_hotkey_status_and_update_downloading_text_are_clean() {
        assert_eq!(
            localize_hotkey_status("portal (Ctrl+Ö)", Lang::De),
            t_or(Lang::De, "hk_portal").replace("{k}", "Ctrl+Ö")
        );
        assert_eq!(
            localize_hotkey_status("portal", Lang::En),
            t_or(Lang::En, "hk_portal").replace("{k}", t_or(Lang::En, "hk_portal_unset"))
        );
        assert_eq!(localize_hotkey_status("x11", Lang::Fr), t_or(Lang::Fr, "hk_x11"));
        assert_eq!(localize_hotkey_status("none", Lang::De), t_or(Lang::De, "hk_none"));

        for lang in [Lang::De, Lang::En, Lang::Fr] {
            let dl = format_update_downloading_msg(lang, "2.1.0");
            assert!(dl.contains("2.1.0"));
            assert!(!dl.contains("…%"));
        }
    }

    #[test]
    fn offline_demo_skips_save_cfg_seeds_default_monitor_and_localizes_ocr_log() {
        for (lang_code, expected_log) in [
            ("de", "Texterkennung bereit (PaddleOCR, lokal)"),
            ("en", "Text recognition ready (PaddleOCR, local)"),
            ("fr", "Reconnaissance prête (PaddleOCR, local)"),
        ] {
            let mut cfg = Config {
                lang: lang_code.to_string(),
                code: "CARGODECK234".to_string(),
                ..Config::default()
            };
            cfg.normalize();
            let path = temp_cfg_path(&format!("offline-demo-{lang_code}"));
            let _ = std::fs::remove_file(&path);
            let (tx, rx) = std::sync::mpsc::channel();
            let ctrl = AppController::start_with_mode(cfg, false, false, tx, rx, true);
            ctrl.ctx.lock_shared().config_path_override = Some(path.clone());

            let snap = ctrl.snapshot();
            assert_eq!(snap.monitors.len(), 1);
            assert_eq!(snap.monitors[0].id, MonitorInfo::default().id);
            assert!(
                snap.log_lines.iter().any(|l| l.contains(expected_log)),
                "missing localized demo OCR log for {lang_code}: {:?}",
                snap.log_lines
            );

            // Mutations in offline_demo must NEVER persist demo config to disk.
            ctrl.send(UiCommand::ToggleTheme);
            ctrl.send(UiCommand::PatchCode("ABCDEF234567".to_string()));
            ctrl.send(UiCommand::DismissNews);
            wait_for(Duration::from_secs(2), || {
                ctrl.snapshot().cfg.code == "ABCDEF234567" && !ctrl.snapshot().show_news
            });
            std::thread::sleep(Duration::from_millis(25));
            assert!(
                !path.exists(),
                "offline_demo must never write config to disk"
            );

            ctrl.shutdown();
            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn mini_mode_start_scanner_with_invalid_code_clears_compact_and_opens_page_4() {
        let mut cfg = Config {
            lang: "en".to_string(),
            code: String::new(),
            compact: true,
            sounds: false,
            ..Config::default()
        };
        cfg.normalize();
        let (ctrl, path) = start_isolated_controller(cfg, "mini-invalid-code");
        assert!(ctrl.snapshot().cfg.compact);

        ctrl.send(UiCommand::StartScanner);
        wait_for(Duration::from_secs(2), || {
            ctrl.snapshot().switch_page_req == Some(4)
        });
        let snap = ctrl.snapshot();
        assert!(!snap.cfg.compact, "Mini Mode must expand when pairing code is missing");
        assert_eq!(snap.switch_page_req, Some(4));
        assert_eq!(snap.status, ScannerStatus::Warn);

        ctrl.shutdown();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn show_news_sets_news_forced_and_dismiss_clears_both() {
        let mut cfg = Config::default();
        cfg.normalize();
        let (ctrl, path) = start_isolated_controller(cfg, "show-news-forced");
        assert!(!ctrl.snapshot().show_news);
        assert!(!ctrl.snapshot().news_forced);

        ctrl.send(UiCommand::ShowNews);
        wait_for(Duration::from_secs(2), || ctrl.snapshot().show_news);
        let snap1 = ctrl.snapshot();
        assert!(snap1.show_news);
        assert!(snap1.news_forced);

        ctrl.send(UiCommand::DismissNews);
        wait_for(Duration::from_secs(2), || !ctrl.snapshot().show_news);
        let snap2 = ctrl.snapshot();
        assert!(!snap2.show_news);
        assert!(!snap2.news_forced);

        ctrl.shutdown();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn check_updates_result_sets_update_err_and_clears_msg_on_available_update() {
        let mut st = make_shared_state(Config {
            lang: "de".to_string(),
            ..Config::default()
        });
        st.update_checking = true;
        st.update_msg = t_or(Lang::De, "upd_checking").to_string();

        // Error sets update_err = true, re-translatable upd_err banner, and logs detailed upd_fail.
        apply_check_updates_result(&mut st, Lang::De, Err("timeout".to_string()));
        assert!(!st.update_checking);
        assert!(st.update_err);
        assert_eq!(st.update_msg, t_or(Lang::De, "upd_err"));
        assert!(is_upd_err_msg(&st.update_msg));
        assert!(
            st.log_lines
                .front()
                .is_some_and(|l| l.contains("timeout")),
            "error detail must be pushed to log"
        );
        assert!(st.snapshot().update_err);

        // Language switch re-translates upd_err cleanly.
        st.cfg.lang = "en".to_string();
        st.refresh_localized_texts();
        assert_eq!(st.update_msg, t_or(Lang::En, "upd_err"));
        st.cfg.lang = "de".to_string();
        st.refresh_localized_texts();

        // Available update clears update_err and leaves update_msg empty for first_release_note.
        let rel = ReleaseInfo {
            tag: "v2.1.0".to_string(),
            version: "2.1.0".to_string(),
            body: "Release notes".to_string(),
            notes: std::collections::BTreeMap::new(),
            asset: cd_core::updater::ReleaseAsset {
                name: "cargodeck.tar.gz".to_string(),
                url: "https://github.com/baneuncutted/cargodeck-price-capture/releases/download/v2.1.0/cargodeck.tar.gz".to_string(),
                size: 1024,
            },
            sha_url: String::new(),
        };
        apply_check_updates_result(&mut st, Lang::De, Ok(Some(rel)));
        assert!(!st.update_err);
        assert!(st.available_update.is_some());
        assert!(st.update_msg.is_empty());

        // Switching language while update is available must NOT re-populate duplicate upd_avail msg.
        st.cfg.lang = "en".to_string();
        st.refresh_localized_texts();
        assert!(st.update_msg.is_empty());

        // Up-to-date clears available_update and update_err and sets upd_none.
        apply_check_updates_result(&mut st, Lang::En, Ok(None));
        assert!(!st.update_err);
        assert!(st.available_update.is_none());
        assert_eq!(st.update_msg, tf(Lang::En, "upd_none", &[APP_VERSION]));
    }

    #[test]
    fn black_frame_and_ocr_failed_statuses_are_not_clobbered_when_scan_worker_idles() {
        let mut st = make_shared_state(Config {
            lang: "en".to_string(),
            code: "ABCDEF234567".to_string(),
            ..Config::default()
        });
        st.running = true;
        st.busy = true;
        st.status = ScannerStatus::Reading;

        // BlackFrame -> Warn persists after scan worker clears busy.
        apply_black_frame_status(&mut st, Lang::En);
        finish_scan_worker_idle(&mut st);
        assert!(!st.busy);
        assert_eq!(st.status, ScannerStatus::Warn);
        assert!(st.status_title.contains("Black frame"));

        // OcrFailed -> Bad persists after scan worker clears busy.
        st.busy = true;
        st.status = ScannerStatus::Reading;
        apply_ocr_failed_status(&mut st, Lang::En, "onnx missing");
        finish_scan_worker_idle(&mut st);
        assert!(!st.busy);
        assert_eq!(st.status, ScannerStatus::Bad);
        assert_eq!(st.status_title, t_or(Lang::En, "ocr_fail"));
        assert!(st.status_sub.contains("onnx missing"));

        // Normal Reading completion restores Live status cleanly.
        st.busy = true;
        st.status = ScannerStatus::Reading;
        finish_scan_worker_idle(&mut st);
        assert!(!st.busy);
        assert_eq!(st.status, ScannerStatus::Live);
    }

    #[test]
    fn linux_started_log_formats_actual_bound_hotkey_instead_of_hardcoded_left_ctrl() {
        let cfg_f9 = Config {
            scan_key: "<f9>".to_string(),
            ..Config::default()
        };
        assert_eq!(format_started_log(&cfg_f9, Lang::De, false), "Gestartet, F9 scannt");
        assert_eq!(format_started_log(&cfg_f9, Lang::En, false), "Started, F9 scans");
        assert_eq!(format_started_log(&cfg_f9, Lang::Fr, false), "Démarré, F9 scanne");

        let cfg_alt = Config {
            scan_key: "<alt>+s".to_string(),
            ..Config::default()
        };
        assert_eq!(format_started_log(&cfg_alt, Lang::De, false), "Gestartet, Alt + S scannt");

        let cfg_win = Config {
            scan_key: "ö".to_string(),
            scan_vk: 0xC0,
            ..Config::default()
        };
        assert_eq!(
            format_started_log(&cfg_win, Lang::De, true),
            tf(Lang::De, "started", &["Ö"])
        );
    }

    #[test]
    fn set_lang_relocalizes_busy_status_sub_update_inst_and_last_look_sub() {
        let mut st = make_shared_state(Config {
            lang: "de".to_string(),
            code: "ABCDEF234567".to_string(),
            ..Config::default()
        });
        st.running = true;
        st.busy = true;
        st.refresh_status_texts();
        let de_sub = st.status_sub.clone();
        st.update_downloading = true;
        st.update_msg = t_or(Lang::De, "upd_inst").to_string();
        st.last_scan_sub = t_or(Lang::De, "last_look").to_string();

        st.cfg.lang = "en".to_string();
        st.refresh_localized_texts();
        assert_ne!(st.status_sub, de_sub);
        assert_eq!(st.status_title, t_or(Lang::En, "reading"));
        assert_eq!(st.update_msg, t_or(Lang::En, "upd_inst"));
        assert_eq!(st.last_scan_sub, t_or(Lang::En, "last_look"));

        // Custom station names in last_scan_sub must be preserved across language switches.
        st.last_scan_sub = "Everus Harbor".to_string();
        st.cfg.lang = "fr".to_string();
        st.refresh_localized_texts();
        assert_eq!(st.last_scan_sub, "Everus Harbor");
        assert_eq!(st.update_msg, t_or(Lang::Fr, "upd_inst"));
        assert_eq!(st.status_title, t_or(Lang::Fr, "reading"));
    }

    #[test]
    fn dirty_gen_preserves_concurrent_updates_during_render() {
        let notify = Notify::new();
        let mut ovl = OverlayRuntime::default();
        assert!(ovl.is_dirty());

        // Capture generation before render begins.
        let render_gen = ovl.dirty_gen;

        // Concurrent update arrives while render is in progress.
        ovl.mark_dirty(&notify);
        assert_ne!(ovl.dirty_gen, render_gen);

        // Render completes and commits `render_gen`: dirty state must NOT be lost!
        ovl.rendered_gen = render_gen;
        assert!(ovl.is_dirty());

        // Next pass renders latest generation and settles cleanly.
        let render_gen_2 = ovl.dirty_gen;
        ovl.rendered_gen = render_gen_2;
        assert!(!ovl.is_dirty());
    }

    #[test]
    fn grid_override_toggles_open_and_closed_and_clears_on_route_or_step_change() {
        let notify = Notify::new();
        let auto_load = AutoLoadCache::default();
        let (mut tel, data) = sample_test_data(2);
        tel.loc = "HDMS Bezdek".to_string();
        tel.landed = Some(true);
        tel.doors_open = Some(true);

        let mut ovl = OverlayRuntime::default();
        let mut snap = OverlaySnapshot {
            tel: Some(tel),
            data: data.clone(),
            ..OverlaySnapshot::default()
        };
        // Auto-opened at manual outpost -> last_want_grid == true.
        assert!(snap.want_cargo_grid(&auto_load));
        ovl.last_want_grid = true;

        // Clicking `3D Plan` (`grid_toggle`) flips override to Some(false) and closes the grid.
        ovl.grid_override = Some(!ovl.last_want_grid);
        assert_eq!(ovl.grid_override, Some(false));
        snap.grid_override = ovl.grid_override;
        assert!(!snap.want_cargo_grid(&auto_load));
        ovl.last_want_grid = false;

        // Clicking `3D Plan` again opens it via Some(true).
        ovl.grid_override = Some(!ovl.last_want_grid);
        assert_eq!(ovl.grid_override, Some(true));
        snap.grid_override = ovl.grid_override;
        assert!(snap.want_cargo_grid(&auto_load));

        // Advancing step on same route resets grid_override to None.
        ovl.update_live_data(
            json!({ "rev": 1, "active": { "id": "r1", "step": 0 } }),
            &notify,
        );
        ovl.grid_override = Some(false);
        ovl.update_live_data(
            json!({ "rev": 2, "active": { "id": "r1", "step": 1 } }),
            &notify,
        );
        assert_eq!(ovl.grid_override, None);
    }

    #[test]
    fn hold_to_peek_activates_when_overlay_off_and_disables_ghost() {
        let mut cfg = Config {
            overlay: false,
            ovl_locked: true,
            ovl_ghost: true,
            ovl_oled: true,
            ..Config::default()
        };
        cfg.normalize();
        let (tx, rx) = std::sync::mpsc::channel();
        let ctrl = AppController::start_with_mode(cfg.clone(), false, false, tx.clone(), rx, true);
        {
            let mut ovl = ctrl.ctx.lock_ovl();
            ovl.oled_dim = true;
            ovl.ghost_mul = 0.05;
            ovl.visible = true;
        }

        tx.send(PlatformEvent::HotkeyPeek(true)).expect("send peek down");
        wait_for(Duration::from_secs(2), || ctrl.ctx.lock_ovl().peeking);
        {
            let ovl = ctrl.ctx.lock_ovl();
            assert!(ovl.peeking);
            assert!(!ovl.oled_dim);
            assert!((ovl.ghost_mul - 1.0).abs() < 1e-6);
            // Active even when cfg.overlay == false and test_mode == false!
            let active = cfg.overlay || ctrl.snapshot().ovl_test_mode || ovl.peeking;
            assert!(active);
            let mut snap = OverlaySnapshot::from_config(&cfg, Lang::En);
            snap.peeking = ovl.peeking;
            // Ghost hover polling is disabled while peeking.
            let ghost_poll = ovl.visible && snap.eff_locked() && cfg.ovl_ghost && !snap.peeking;
            assert!(!ghost_poll);
        }

        tx.send(PlatformEvent::HotkeyPeek(false)).expect("send peek up");
        wait_for(Duration::from_secs(2), || !ctrl.ctx.lock_ovl().peeking);
        assert!(!ctrl.ctx.lock_ovl().peeking);
        ctrl.shutdown();
    }

    #[test]
    fn picker_enter_and_overlay_hit_send_pick_command_and_restore_lock() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock overlay server");
        listener
            .set_nonblocking(true)
            .expect("set nonblocking mock listener");
        let addr = listener.local_addr().expect("mock addr");
        let received = Arc::new(Mutex::new(Vec::<String>::new()));
        let rec_cl = Arc::clone(&received);

        let srv = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut handled = 0usize;
            while handled < 2 && Instant::now() < deadline {
                let mut stream = match listener.accept() {
                    Ok((s, _)) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(_) => break,
                };
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let mut raw = Vec::new();
                let mut header_end = None;
                let mut clen = 0usize;
                while let Ok(n) = stream.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let hdr = String::from_utf8_lossy(&raw[..pos]);
                            for line in hdr.lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.eq_ignore_ascii_case("content-length") {
                                        clen = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(end) = header_end {
                        if raw.len() >= end + clen {
                            break;
                        }
                    }
                }
                let end = header_end.unwrap_or(raw.len());
                let body = String::from_utf8_lossy(&raw[end..]).into_owned();
                rec_cl.lock().unwrap().push(body);
                let resp_body = r#"{"ok":true,"web":true}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                let _ = stream.write_all(resp.as_bytes());
                handled += 1;
            }
        });

        let mut cfg = Config {
            url: format!("http://{addr}"),
            code: "ABCDEF234567".to_string(),
            ovl_locked: true,
            ..Config::default()
        };
        cfg.normalize();
        let (tx, rx) = std::sync::mpsc::channel();
        let ctrl = AppController::start_with_mode(cfg, false, false, tx.clone(), rx, true);
        {
            let mut ovl = ctrl.ctx.lock_ovl();
            ovl.live_data = json!({
                "pins": [
                    { "id": "pin-alpha", "title": "Alpha" },
                    { "id": "pin-beta", "title": "Beta" }
                ]
            });
        }

        // Open picker while locked -> temporarily unlocks runtime without persisting cfg.ovl_locked = false.
        tx.send(PlatformEvent::HotkeyPicker).expect("open picker");
        wait_for(Duration::from_secs(2), || ctrl.ctx.lock_ovl().picker);
        assert!(ctrl.ctx.lock_ovl().picker);
        assert!(!ctrl.snapshot().ovl_locked);
        assert!(ctrl.snapshot().cfg.ovl_locked);

        // Press Enter -> sends `"pick"` (not `"start"`) and restores runtime lock!
        tx.send(PlatformEvent::HotkeyEnter).expect("enter picker");
        wait_for(Duration::from_secs(2), || {
            !ctrl.ctx.lock_ovl().picker && !received.lock().unwrap().is_empty()
        });
        assert!(!ctrl.ctx.lock_ovl().picker);
        assert!(ctrl.snapshot().ovl_locked);

        // Click `"pick"` hit zone directly -> also sends `"pick"`.
        tx.send(PlatformEvent::OverlayHit {
            cmd: "pick".to_string(),
            id: "pin-beta".to_string(),
        })
        .expect("hit pick");
        wait_for(Duration::from_secs(2), || received.lock().unwrap().len() >= 2);

        let _ = srv.join();
        let payloads = received.lock().unwrap().clone();
        assert_eq!(payloads.len(), 2);
        let p0: Value = serde_json::from_str(&payloads[0]).expect("json 0");
        let p1: Value = serde_json::from_str(&payloads[1]).expect("json 1");
        assert_eq!(p0["cmd"], "pick");
        assert_eq!(p0["id"], "pin-alpha");
        assert_eq!(p1["cmd"], "pick");
        assert_eq!(p1["id"], "pin-beta");

        ctrl.shutdown();
    }

    #[test]
    fn scan_payload_stamps_millis_and_manual_hauling_bypasses_terminal_words() {
        let captured_ms = 1_735_000_123_456_i64;
        let payload = build_scan_payload(
            "ABCDEF234567",
            "en",
            false,
            json!({ "ok": true, "engine": "paddle", "passes": [] }),
            String::new(),
            captured_ms,
            None,
        );
        assert_eq!(payload["time"], captured_ms);
        assert!(payload["time"].as_i64().unwrap() > 1_000_000_000_000);
        assert!(payload.get("tel").is_none());

        // Live in-game telemetry attaches `tel` with capture timestamp; in-menu or off omits it.
        let live_tel = TelemetryState {
            in_game: true,
            in_menu: false,
            loc: "Checkmate".to_string(),
            loc_path: vec!["Pyro".into(), "Monox".into(), "Checkmate".into()],
            system: "Pyro".to_string(),
            uec: Some(9_999_999),
            ..TelemetryState::default()
        };
        let snap_tel = snapshot_scan_telemetry(Some(&live_tel), captured_ms).expect("live tel");
        let payload_with_tel = build_scan_payload(
            "ABCDEF234567",
            "en",
            true,
            json!({ "ok": true, "engine": "paddle", "passes": [] }),
            String::new(),
            captured_ms,
            Some(&snap_tel),
        );
        assert_eq!(payload_with_tel["tel"]["loc"], "Checkmate");
        assert_eq!(payload_with_tel["tel"]["system"], "Pyro");
        assert_eq!(payload_with_tel["tel"]["inGame"], true);
        assert_eq!(payload_with_tel["tel"]["ts"], captured_ms);
        assert_eq!(
            payload_with_tel["tel"]["locPath"],
            json!(["Pyro", "Monox", "Checkmate"])
        );
        assert!(payload_with_tel["tel"].get("uec").is_none());

        let mut menu_tel = live_tel.clone();
        menu_tel.in_menu = true;
        let menu_scan = snapshot_scan_telemetry(Some(&menu_tel), captured_ms).expect("menu tel");
        assert!(!menu_scan.in_game);
        assert!(menu_scan.loc.is_empty());
        assert_eq!(menu_scan.ts, captured_ms);
        let menu_payload = build_scan_payload(
            "ABCDEF234567",
            "en",
            true,
            json!({ "ok": true, "engine": "paddle", "passes": [] }),
            String::new(),
            captured_ms,
            Some(&menu_scan),
        );
        assert_eq!(
            menu_payload["tel"],
            json!({ "inGame": false, "ts": captured_ms })
        );
        assert_eq!(
            snapshot_trade_telemetry(Some(&menu_tel)),
            Some(json!({ "inGame": false }))
        );

        let mut not_in_game = live_tel.clone();
        not_in_game.in_game = false;
        let off_scan =
            snapshot_scan_telemetry(Some(&not_in_game), captured_ms).expect("not in game tel");
        assert!(!off_scan.in_game);
        assert_eq!(
            snapshot_trade_telemetry(Some(&not_in_game)),
            Some(json!({ "inGame": false }))
        );

        let empty_loc = TelemetryState {
            in_game: true,
            in_menu: false,
            ..TelemetryState::default()
        };
        assert!(snapshot_scan_telemetry(Some(&empty_loc), captured_ms).is_none());
        assert!(snapshot_trade_telemetry(Some(&empty_loc)).is_none());

        let hauling_contract_text =
            "EXTRA SMALL CARGO HAULING CONTRACT DELIVER 18 SCU QUARTZ TO SERAPHIM STATION";
        // Manual scan passes mobiGlas Hauling Contract text through without terminal-word gate.
        assert!(should_accept_ocr_text(false, hauling_contract_text));
        // Auto-scan still requires terminal vocabulary.
        assert!(!should_accept_ocr_text(true, hauling_contract_text));
        assert!(should_accept_ocr_text(true, "COMMODITY SHOP INVENTORY BUY SELL"));

        // Reservation guard enforces manual backlog cap and releases automatically on drop.
        let backlog = Arc::new(Mutex::new(ScanBacklog::default()));
        let mut guards = Vec::new();
        for _ in 0..MAX_MANUAL_SCAN_BACKLOG {
            assert!(backlog.lock().unwrap().try_reserve_manual().is_ok());
            guards.push(ManualReservationGuard::new(Arc::clone(&backlog)));
        }
        assert!(backlog.lock().unwrap().try_reserve_manual().is_err());
        assert!(!backlog.lock().unwrap().push_auto());
        drop(guards);
        assert_eq!(backlog.lock().unwrap().in_flight_manual, 0);
        assert!(backlog.lock().unwrap().push_auto());
    }

    #[test]
    fn overlay_runtime_rev_monotonicity_route_reset_and_step_rewind() {
        let notify = Notify::new();
        let mut ovl = OverlayRuntime {
            replan_waiting: true,
            note: Some("recalculating".to_string()),
            ..OverlayRuntime::default()
        };

        let r1_s0 = json!({ "rev": 5, "active": { "id": "r1", "step": 0 } });
        assert_eq!(
            ovl.update_live_data(r1_s0, &notify),
            LiveDataUpdate::RouteChanged {
                new_aid: "r1".to_string()
            }
        );
        assert_eq!(ovl.last_rev, 5);
        assert!(!ovl.replan_waiting);
        assert!(ovl.note.is_none());
        let gen1 = ovl.route_gen;

        // Older rev on SAME route is dropped cleanly.
        let stale = json!({ "rev": 3, "active": { "id": "r1", "step": 0 } });
        assert_eq!(
            ovl.update_live_data(stale, &notify),
            LiveDataUpdate::DroppedStale
        );
        assert_eq!(ovl.last_rev, 5);

        // Advance to step 1 and mark autostep_done on step 0 & 1.
        ovl.autostep_done.insert(("r1".to_string(), 0));
        ovl.autostep_done.insert(("r1".to_string(), 1));
        let r1_s1 = json!({ "rev": 6, "active": { "id": "r1", "step": 1 } });
        assert_eq!(ovl.update_live_data(r1_s1, &notify), LiveDataUpdate::Updated);

        // Rewind to step 0 clears last_auto_step_key and prunes autostep_done >= 0.
        ovl.last_auto_step_key = "r1:0".to_string();
        let r1_back = json!({ "rev": 7, "active": { "id": "r1", "step": 0 } });
        assert_eq!(
            ovl.update_live_data(r1_back, &notify),
            LiveDataUpdate::StepRewound {
                aid: "r1".to_string(),
                new_step: 0
            }
        );
        assert!(ovl.last_auto_step_key.is_empty());
        assert!(ovl.autostep_done.is_empty());

        // Switching to a different route with a STALE lower rev is dropped cleanly.
        ovl.grid_stage = 2;
        ovl.grid_stage_manual = true;
        ovl.grid_override = Some(true);
        ovl.autostep_done.insert(("r1".to_string(), 0));
        let r2_stale = json!({ "rev": 2, "active": { "id": "r2", "step": 0 } });
        assert_eq!(
            ovl.update_live_data(r2_stale, &notify),
            LiveDataUpdate::DroppedStale
        );
        assert_eq!(ovl.last_rev, 7);
        assert_eq!(ovl.route_gen, gen1);
        assert_eq!(ovl.grid_stage, 2);

        // Switching to a new route with monotonic rev >= last_rev is accepted and bumps route_gen.
        let r2 = json!({ "rev": 8, "active": { "id": "r2", "step": 0 } });
        assert_eq!(
            ovl.update_live_data(r2, &notify),
            LiveDataUpdate::RouteChanged {
                new_aid: "r2".to_string()
            }
        );
        assert_eq!(ovl.last_rev, 8);
        assert_eq!(ovl.route_gen, gen1 + 1);
        assert_eq!(ovl.grid_stage, 0);
        assert!(!ovl.grid_stage_manual);
        assert_eq!(ovl.grid_override, None);
        assert!(ovl.autostep_done.is_empty());
    }

    #[test]
    fn autostep_arrived_next_blocks_cross_system_and_allows_same_system_landing() {
        let tel_stanton_gw = TelemetryState {
            in_game: true,
            in_ship: true,
            landed: Some(true),
            system: "Stanton".to_string(),
            loc: "Pyro Gateway".to_string(),
            ..TelemetryState::default()
        };
        let next_nyx_gw = NextStopMeta {
            name: "Pyro Gateway".to_string(),
            sys: "Nyx".to_string(),
            place: "Nyx".to_string(),
            key: String::new(),
        };
        assert!(
            !autostep_arrived_next_matches(&tel_stanton_gw, &next_nyx_gw),
            "must never auto-step across different star systems"
        );

        let next_stanton_gw = NextStopMeta {
            name: "Pyro Gateway".to_string(),
            sys: "Stanton".to_string(),
            place: "Stanton".to_string(),
            key: String::new(),
        };
        assert!(autostep_arrived_next_matches(
            &tel_stanton_gw,
            &next_stanton_gw
        ));
    }

    #[test]
    fn gamelog_sells_buys_polarity_and_gl_ok_arg_order() {
        assert_eq!(gamelog_action_label(Lang::En, "SELLS"), t_or(Lang::En, "gl_buy"));
        assert_eq!(gamelog_action_label(Lang::En, "BUYS"), t_or(Lang::En, "gl_sell"));
        assert_eq!(gamelog_action_label(Lang::De, "sells"), t_or(Lang::De, "gl_buy"));
        assert_eq!(gamelog_action_label(Lang::De, "buys"), t_or(Lang::De, "gl_sell"));

        assert_eq!(
            format_gamelog_trade_ok(
                Lang::En,
                "Gold",
                "SELLS",
                7200.4,
                "Stanton > ArcCorp > Area18"
            ),
            "Recognized Gold purchase, 7200 aUEC, Area18"
        );
        assert_eq!(
            format_gamelog_trade_ok(Lang::De, "Titanium", "BUYS", 8450.6, "Everus Harbor"),
            "Erkannt Titanium Verkauf, 8451 aUEC, Everus Harbor"
        );
    }

    #[test]
    fn copilot_gates_on_is_pilot_and_fires_on_short_qt_jump_with_30s_cooldown() {
        let mut cp = CopilotState::default();
        let t0 = Instant::now();

        // Passenger (`is_pilot: false`) gets SrvBad only — never Ramp/Fuel/Qt10.
        let passenger_tel = TelemetryState {
            in_game: true,
            in_ship: true,
            is_pilot: false,
            phase: "qt".to_string(),
            doors_open: Some(true),
            landed: Some(false),
            speed_ms: Some(90.0),
            h2_pct: Some(10),
            qt_eta: Some(6.0),
            server_health: "red".to_string(),
            ..TelemetryState::default()
        };
        let pass_chimes = cp.evaluate(&passenger_tel, t0);
        assert_eq!(pass_chimes, vec![SoundKind::SrvBad]);

        // Pilot on short QT jump starting directly at ETA 7.5s triggers Qt10 once per jump.
        let mut pilot_tel = TelemetryState {
            in_game: true,
            in_ship: true,
            is_pilot: true,
            phase: "qt".to_string(),
            qt_eta: Some(7.5),
            server_health: "green".to_string(),
            ..TelemetryState::default()
        };
        assert_eq!(
            cp.evaluate(&pilot_tel, t0 + Duration::from_secs(1)),
            vec![SoundKind::Qt10]
        );
        // Latched during the same jump.
        pilot_tel.qt_eta = Some(5.0);
        assert!(cp.evaluate(&pilot_tel, t0 + Duration::from_secs(2)).is_empty());

        // Exiting QT unlatches, but 30s cooldown prevents rapid re-fire at +10s.
        pilot_tel.phase = "orbit".to_string();
        pilot_tel.qt_eta = None;
        assert!(cp.evaluate(&pilot_tel, t0 + Duration::from_secs(5)).is_empty());
        pilot_tel.phase = "qt".to_string();
        pilot_tel.qt_eta = Some(8.0);
        assert!(cp.evaluate(&pilot_tel, t0 + Duration::from_secs(10)).is_empty());

        // After leaving QT again and waiting >= 30s, next short jump fires cleanly.
        pilot_tel.phase = "orbit".to_string();
        assert!(cp.evaluate(&pilot_tel, t0 + Duration::from_secs(20)).is_empty());
        pilot_tel.phase = "qt".to_string();
        pilot_tel.qt_eta = Some(8.0);
        assert_eq!(
            cp.evaluate(&pilot_tel, t0 + Duration::from_secs(32)),
            vec![SoundKind::Qt10]
        );
    }

    #[test]
    fn deck_runtime_tracks_telemetry_uec_deltas_and_gates_disconnected_state() {
        let mut dr = DeckRuntime::default();
        // First UEC sample establishes baseline without emitting an event.
        dr.record_telemetry_uec(Some(1_000_000), "Area18", "Stanton", "14:00");
        assert!(dr.events.is_empty());
        assert_eq!(dr.runs, 0);

        // Jitter below 500 aUEC is ignored.
        dr.record_telemetry_uec(Some(1_000_250), "Area18", "Stanton", "14:01");
        assert!(dr.events.is_empty());
        assert_eq!(dr.runs, 0);

        // Positive delta >= 500 counts as a trade run.
        dr.record_telemetry_uec(Some(1_250_250), "Everus Harbor", "Stanton", "14:15");
        assert_eq!(dr.runs, 1);
        assert_eq!(dr.events[0].kind, "trade");
        assert_eq!(dr.events[0].delta, 250_000);

        // Negative delta >= 500 logs a cost without incrementing runs.
        dr.record_telemetry_uec(Some(1_170_250), "Baijini Point", "Stanton", "14:20");
        assert_eq!(dr.runs, 1);
        assert_eq!(dr.events[0].kind, "cost");
        assert_eq!(dr.events[0].delta, -80_000);

        // Debug representation never leaks wallet balance.
        let dbg = format!("{dr:?}");
        assert!(!dbg.contains("1170250"));
        assert!(!dbg.contains("1000000"));

        // Verify deck state JSON emits qtDistM, fills null autoLoad, and gates phase/tel on connected.
        let cfg = Config::default();
        let auto_load = AutoLoadCache::default();
        let visit = StopVisitTracker::new();
        let mut leg = LegProgressTracker::default();
        let ovl_data = json!({
            "active": {
                "id": "r1",
                "step": 0,
                "stops": [
                    { "name": "Baijini Point", "sys": "Stanton", "autoLoad": null, "buy": [] },
                    { "name": "HDMS Bezdek", "sys": "Stanton", "autoLoad": null, "sell": [] }
                ]
            }
        });
        let tel_live = TelemetryState {
            in_game: true,
            in_ship: true,
            phase: "qt".to_string(),
            qt_dist_m: Some(12_345_000.0),
            ..TelemetryState::default()
        };

        let live_state = build_deck_state_json(
            &cfg,
            TelemetryStatus::Live,
            Some(&tel_live),
            &ovl_data,
            &auto_load,
            &visit,
            &mut leg,
            &dr,
        );
        assert_eq!(live_state["phase"], "qt");
        assert_eq!(live_state["tel"]["connected"], true);
        assert_eq!(live_state["tel"]["qtDistM"], 12_345_000.0);
        assert!(live_state["tel"].get("qtDist").is_none());
        assert_eq!(live_state["ovl"]["active"]["stops"][0]["autoLoad"], true);
        assert_eq!(live_state["ovl"]["active"]["stops"][1]["autoLoad"], false);

        // Disconnected status gates phase to standby and omits stale tel fields while still building nav for active stop.
        let disc_state = build_deck_state_json(
            &cfg,
            TelemetryStatus::Waiting,
            Some(&tel_live),
            &ovl_data,
            &auto_load,
            &visit,
            &mut leg,
            &dr,
        );
        assert_eq!(disc_state["phase"], "standby");
        assert_eq!(disc_state["tel"]["connected"], false);
        assert!(disc_state["tel"].get("qtDistM").is_none());
        assert!(disc_state["nav"].is_object());
    }

    #[test]
    fn tel_idle_key_ignores_jitter_and_ship_loc_cargo_requires_ship_match() {
        let t1 = TelemetryState {
            in_game: true,
            in_ship: true,
            phase: "qt".to_string(),
            ship: "C2 Hercules".to_string(),
            qt_state: "traveling".to_string(),
            qt_dest: "Endgame".to_string(),
            qt_eta: Some(42.0),
            qt_dist_m: Some(18_400_000.0),
            server_fps: Some(29.2),
            server_health: "green".to_string(),
            ..TelemetryState::default()
        };
        let mut t2 = t1.clone();
        t2.qt_eta = Some(41.0);
        t2.qt_dist_m = Some(17_900_000.0);
        t2.server_fps = Some(28.1);

        assert_eq!(TelIdleKey::from_tel(&t1), TelIdleKey::from_tel(&t2));
        assert_ne!(TelVisKey::from_tel(&t1), TelVisKey::from_tel(&t2));

        let live = json!({ "cargoMap": { "ship": "C2 Hercules", "used": 416 } });
        assert_eq!(matching_cargo_used_for_ship(&live, "c2 hercules"), 416);
        assert_eq!(matching_cargo_used_for_ship(&live, "Drake Caterpillar"), 0);
    }

    #[test]
    fn deck_runtime_deduplicates_gamelog_and_telemetry_uec_both_orders() {
        let t0 = Instant::now();

        // Order 1: Telemetry fires first (+250k), then Game.log arrives 2s later (+250k).
        let mut dr = DeckRuntime::default();
        dr.record_telemetry_uec_at(Some(1_000_000), "Everus Harbor", "Stanton", "14:00", t0);
        dr.record_telemetry_uec_at(
            Some(1_250_000),
            "Everus Harbor",
            "Stanton",
            "14:01",
            t0 + Duration::from_secs(1),
        );
        dr.record_gamelog_trade_at(
            "sell",
            "Admin Office",
            "Everus Harbor",
            250_000,
            "14:01",
            t0 + Duration::from_secs(3),
        );
        assert_eq!(dr.runs, 1, "single sell must not double-count runs");
        assert_eq!(dr.trade_delta, 250_000);
        assert_eq!(dr.events.len(), 1);
        assert_eq!(dr.events[0].label, "Admin Office");

        // Second identical trade right after IS counted cleanly.
        dr.record_telemetry_uec_at(
            Some(1_500_000),
            "Everus Harbor",
            "Stanton",
            "14:02",
            t0 + Duration::from_secs(5),
        );
        dr.record_gamelog_trade_at(
            "sell",
            "Admin Office",
            "Everus Harbor",
            250_000,
            "14:02",
            t0 + Duration::from_secs(6),
        );
        assert_eq!(dr.runs, 2);
        assert_eq!(dr.trade_delta, 500_000);
        assert_eq!(dr.events.len(), 2);

        // Order 2: Game.log arrives first (-80k), then Telemetry arrives 1s later (-80k).
        dr.record_gamelog_trade_at(
            "buy",
            "TDD",
            "Area18",
            -80_000,
            "14:05",
            t0 + Duration::from_secs(10),
        );
        dr.record_telemetry_uec_at(
            Some(1_420_000),
            "Area18",
            "Stanton",
            "14:05",
            t0 + Duration::from_secs(11),
        );
        assert_eq!(dr.runs, 2);
        assert_eq!(dr.trade_delta, 420_000);
        assert_eq!(dr.events.len(), 3);
    }

    #[test]
    fn reconcile_ocr_warmup_preserves_newer_scan_and_deduplicates_log() {
        let mut st = make_shared_state(Config {
            lang: "en".to_string(),
            ..Config::default()
        });
        st.ocr_ready = false;
        st.ocr_error = None;

        // Newer scan succeeded (`is_loaded == true`) even if warm_up returned stale error.
        assert!(reconcile_ocr_warmup_state(
            &mut st,
            Err("stale err".into()),
            true,
            None
        ));
        assert!(st.ocr_ready);
        assert!(st.ocr_error.is_none());
        assert!(st.log_lines.is_empty());

        // Live load error logs once and deduplicates repeat error strings.
        assert!(reconcile_ocr_warmup_state(
            &mut st,
            Err("ONNX Runtime library not found".into()),
            false,
            Some("ONNX Runtime library not found".into())
        ));
        assert!(!st.ocr_ready);
        assert_eq!(st.log_lines.len(), 1);

        assert!(!reconcile_ocr_warmup_state(
            &mut st,
            Err("ONNX Runtime library not found".into()),
            false,
            Some("ONNX Runtime library not found".into())
        ));
        assert_eq!(st.log_lines.len(), 1, "duplicate ocr_err must not re-log");
    }

    #[test]
    fn landed_and_doors_transition_ignores_on_foot_none_excursions() {
        let mut last_landed: Option<bool> = None;
        let mut last_doors: Option<bool> = None;

        // First ship sample establishes baseline without triggering transition.
        assert_eq!(
            eval_landed_and_doors_transition(&mut last_landed, &mut last_doors, Some(true), Some(false)),
            (false, false, false)
        );
        // Opening ramp triggers ramp_opened.
        assert_eq!(
            eval_landed_and_doors_transition(&mut last_landed, &mut last_doors, Some(true), Some(true)),
            (false, true, true)
        );
        // Stepping out on foot (`None, None`) keeps last_known values and triggers NO transition.
        assert_eq!(
            eval_landed_and_doors_transition(&mut last_landed, &mut last_doors, None, None),
            (false, false, false)
        );
        assert_eq!(last_landed, Some(true));
        assert_eq!(last_doors, Some(true));

        // Stepping back into landed ship with ramp still open triggers NO transition.
        assert_eq!(
            eval_landed_and_doors_transition(&mut last_landed, &mut last_doors, Some(true), Some(true)),
            (false, false, false)
        );
        // Taking off (`Some(true) -> Some(false)`) triggers landed_changed.
        assert_eq!(
            eval_landed_and_doors_transition(&mut last_landed, &mut last_doors, Some(false), Some(false)),
            (true, false, true)
        );
    }

    #[test]
    fn gamelog_review_queued_avoids_false_browser_confirm_warnings() {
        let dup_resp = cd_core::sync::TradeResponse {
            web: false,
            saved: 2,
            auto_saved: 0,
            review_queued: Some(0),
            results: Vec::new(),
            raw: json!({}),
        };
        assert!(
            !gamelog_needs_browser_review(&dup_resp),
            "reviewQueued=0 must suppress confirm-in-browser warning even when auto_saved=0"
        );

        let queued_resp = cd_core::sync::TradeResponse {
            web: false,
            saved: 2,
            auto_saved: 1,
            review_queued: Some(1),
            results: Vec::new(),
            raw: json!({}),
        };
        assert!(gamelog_needs_browser_review(&queued_resp));

        // Legacy server omitting reviewQueued falls back cleanly to auto_saved >= unique_rows.
        let legacy_auto = cd_core::sync::TradeResponse {
            web: false,
            saved: 1,
            auto_saved: 1,
            review_queued: None,
            results: Vec::new(),
            raw: json!({}),
        };
        assert!(!gamelog_needs_browser_review(&legacy_auto));
    }

    #[test]
    fn replan_ack_rev_and_offline_note_isolation_and_less_token_format() {
        let notify = Notify::new();
        let mut ovl = OverlayRuntime::default();
        let r1_rev5 = json!({ "rev": 5, "active": { "id": "r1", "step": 0 } });
        ovl.update_live_data(r1_rev5, &notify);

        // Armed replan with ack_rev=6 must NOT clear on rev=6, MUST clear on rev=7.
        ovl.replan_waiting = true;
        ovl.replan_ack_rev = Some(6);
        ovl.set_note("recalculating", 10, &notify);
        ovl.update_live_data(json!({ "rev": 6, "active": { "id": "r1", "step": 0 } }), &notify);
        assert!(ovl.replan_waiting, "rev == ack_rev must not clear replan note");
        assert!(ovl.note.is_some());

        ovl.update_live_data(json!({ "rev": 7, "active": { "id": "r1", "step": 0 } }), &notify);
        assert!(!ovl.replan_waiting, "rev > ack_rev must clear replan note");
        assert!(ovl.replan_ack_rev.is_none());
        assert!(ovl.note.is_none());

        // `set_note` resets `offline_noted` so replacing an offline note does not leak the flag.
        ovl.set_note("offline", 15, &notify);
        ovl.offline_noted = true;
        ovl.set_note("other note", 10, &notify);
        assert!(!ovl.offline_noted);

        // `format_key_token("less")` renders `<`.
        assert_eq!(format_key_token("<less>", Lang::De), "<");
        assert_eq!(format_key_token("less", Lang::En), "<");
    }

    #[test]
    fn extract_active_stop_includes_system_and_autostep_in_flight_blocks_duplicates() {
        let data = json!({
            "active": {
                "id": "r1",
                "step": 0,
                "stops": [
                    { "name": "Pyro Gateway", "sys": "Stanton" },
                    { "name": "Everus Harbor", "sys": "Stanton" }
                ]
            }
        });
        let (aid, step, name, sys) = extract_active_stop(&data).expect("active stop");
        assert_eq!(aid, "r1");
        assert_eq!(step, 0);
        assert_eq!(name, "Pyro Gateway");
        assert_eq!(sys, "Stanton");

        // Verify `autostep_at_next_loc` matches location+system without requiring `landed == Some(true)`.
        let next = NextStopMeta {
            name: "Everus Harbor".to_string(),
            sys: "Stanton".to_string(),
            place: "Hurston".to_string(),
            key: String::new(),
        };
        let flying_above_next = TelemetryState {
            in_game: true,
            in_ship: true,
            landed: Some(false),
            system: "Stanton".to_string(),
            loc: "Everus Harbor".to_string(),
            ..TelemetryState::default()
        };
        assert!(autostep_at_next_loc(&flying_above_next, &next));
        assert!(!autostep_arrived_next_matches(&flying_above_next, &next));
    }

    #[test]
    fn pair_gen_bump_syncs_with_sync_client_and_deck_scan_blocks_when_pair_stale() {
        let mut cfg = Config {
            lang: "en".to_string(),
            code: "CARGODECK234".to_string(),
            overlay: true,
            sounds: false,
            ..Config::default()
        };
        cfg.normalize();
        let (ctrl, path) = start_isolated_controller(cfg, "pair-gen-and-stale-deck");

        // Bump pair_gen inside lock_shared and confirm strict lockstep with sync_pair_gen().
        let gen1 = {
            let mut st = ctrl.ctx.lock_shared();
            ctrl.ctx.bump_pair_gen_locked(&mut st)
        };
        assert_eq!(gen1, ctrl.ctx.sync.sync_pair_gen());
        assert_eq!(gen1, ctrl.ctx.pair_gen.load(Ordering::Acquire));

        // Stale gen (0) cannot mark pair_stale; matching gen (gen1) marks it.
        assert!(!ctrl.ctx.mark_pair_stale_if_gen(0, Lang::En, false));
        assert!(!ctrl.snapshot().pair_stale);
        assert!(ctrl.ctx.mark_pair_stale_if_gen(gen1, Lang::En, false));
        assert!(ctrl.snapshot().pair_stale);
        assert!(!ctrl.ctx.clear_pair_stale_if_gen(0));
        assert!(ctrl.snapshot().pair_stale);

        // Flight-Deck `"scan"` command rejects cleanly with `pair_stale_ovl` when pair remains stale.
        ctrl.ctx.lock_shared().offline_demo = true;
        let deck_res = {
            let rt_guard = ctrl.rt.lock().unwrap();
            let rt = rt_guard.as_ref().expect("runtime active");
            rt.block_on(handle_deck_command_async(
                ctrl.ctx.clone(),
                DeckCmd {
                    cmd: "scan".to_string(),
                    reason: String::new(),
                },
            ))
        };
        assert_eq!(deck_res["ok"], false);
        assert_eq!(deck_res["error"], t_or(Lang::En, "pair_stale_ovl"));

        // SetOverlayOn(false) resets grid_stage and grid_stage_manual.
        {
            let mut ovl = ctrl.ctx.lock_ovl();
            ovl.grid_stage = 2;
            ovl.grid_stage_manual = true;
        }
        ctrl.send(UiCommand::SetOverlayOn(false));
        wait_for(Duration::from_secs(2), || !ctrl.snapshot().cfg.overlay);
        {
            let ovl = ctrl.ctx.lock_ovl();
            assert_eq!(ovl.grid_stage, 0);
            assert!(!ovl.grid_stage_manual);
        }

        ctrl.shutdown();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn deck_runtime_ignores_zero_uec_and_disconnect_prevents_fake_delta() {
        let t0 = Instant::now();
        let mut dr = DeckRuntime::default();

        dr.record_telemetry_uec_at(Some(0), "Area18", "Stanton", "14:00", t0);
        assert_eq!(dr.last_uec, None);
        assert!(dr.events.is_empty());

        dr.record_telemetry_uec_at(
            Some(2_000_000),
            "Area18",
            "Stanton",
            "14:01",
            t0 + Duration::from_secs(1),
        );
        assert_eq!(dr.last_uec, Some(2_000_000));
        assert!(dr.events.is_empty());

        // Transient 0 frame and negative values must be ignored completely (no -2M / +2M pair).
        dr.record_telemetry_uec_at(
            Some(0),
            "Area18",
            "Stanton",
            "14:02",
            t0 + Duration::from_secs(2),
        );
        dr.record_telemetry_uec_at(
            Some(-50),
            "Area18",
            "Stanton",
            "14:02",
            t0 + Duration::from_secs(3),
        );
        dr.record_telemetry_uec_at(
            Some(2_000_000),
            "Area18",
            "Stanton",
            "14:03",
            t0 + Duration::from_secs(4),
        );
        assert!(dr.events.is_empty());
        assert_eq!(dr.trade_delta, 0);

        // Clearing last_uec on disconnect/menu switch prevents a multi-million LIVE -> PTU spike.
        dr.last_uec = None;
        dr.record_telemetry_uec_at(
            Some(15_000_000),
            "Checkmate",
            "Pyro",
            "14:10",
            t0 + Duration::from_secs(10),
        );
        assert_eq!(dr.last_uec, Some(15_000_000));
        assert!(dr.events.is_empty());
        assert_eq!(dr.trade_delta, 0);
    }

    #[test]
    fn build_diagnostics_text_includes_status_and_redacts_all_secrets() {
        let mut cfg = Config {
            code: "CARGODECK234".to_string(),
            tel_pass: "UltraSecretPass123!".to_string(),
            tel_on: true,
            gamelog: true,
            mode: "hotkey".to_string(),
            interval: 6,
            ..Config::default()
        };
        cfg.normalize();

        let mut st = make_shared_state(cfg);
        st.running = true;
        st.busy = false;
        st.pending_count = 3;
        st.pair_stale = false;
        st.ocr_ready = true;
        st.is_wayland = true;
        st.is_gamescope = false;
        st.is_packaged = false;
        st.gamelog_path = Some("/home/secretuser/Games/StarCitizen/LIVE/Game.log".to_string());
        st.deck_url = Some("http://192.168.1.9:31234/#t=SuperDeckTok9988".to_string());
        st.tel_status = TelemetryStatus::Live;
        st.tel_state = Some(TelemetryState {
            in_game: true,
            in_menu: false,
            phase: "orbit".to_string(),
            system: "Pyro".to_string(),
            loc: "Checkmate".to_string(),
            loc_path: vec!["Pyro".into(), "Monox".into(), "Checkmate".into()],
            ship: "C2 Hercules".to_string(),
            landed: Some(false),
            server_fps: Some(29.4),
            uec: Some(77_654_321),
            session_profit: Some(432_100),
            contract: Some(TelemetryContract {
                id: "c9".to_string(),
                rev: 1,
                title: "SecretContractTitle".to_string(),
                giver: "Covalex".to_string(),
                obj: "Deliver".to_string(),
                objs: vec![],
                done: 0,
                total: 1,
                ends_ms: 0,
            }),
            ..TelemetryState::default()
        });
        st.last_scan_title = "12 Preise".to_string();
        st.last_scan_sub = "Checkmate".to_string();

        // Push 50 log lines including sensitive tokens to verify 40-line cap and full scrubbing.
        for i in 0..45 {
            st.log_lines.push_back(format!("12:00:{i:02}  line-{i}"));
        }
        st.log_lines.push_front("12:05:00  url http://127.0.0.1:31234/#t=LeakTok1".to_string());
        st.log_lines.push_front("12:05:01  url http://127.0.0.1:31234/?t=LeakTok2&a=1".to_string());
        st.log_lines.push_front("12:05:02  auth Bearer LeakBearer9".to_string());
        st.log_lines.push_front("12:05:03  code cargodeck234 and CARGODECK234".to_string());
        st.log_lines.push_front("12:05:04  pass UltraSecretPass123! tok SuperDeckTok9988".to_string());

        let snap = st.snapshot();
        let diag = build_diagnostics_text(&snap);

        assert!(diag.contains(&format!("version: {APP_VERSION}")));
        assert!(diag.contains("ocr: ready"));
        assert!(diag.contains("scanner: mode=hotkey interval=6s running=true busy=false pending=3 pair_stale=false"));
        assert!(diag.contains("gamelog: enabled=true detected=yes (LIVE/Game.log)"));
        assert!(diag.contains("telemetry: enabled=true status=live"));
        assert!(diag.contains("telemetry_state: in_game=true in_menu=false phase=orbit system=Pyro loc=Checkmate loc_path=Pyro > Monox > Checkmate ship=C2 Hercules landed=false server_fps=29.4"));
        assert!(diag.contains("last_scan: 12 Preise | Checkmate"));
        assert!(diag.contains("<redacted>"));

        let act_lines = diag
            .split_once("activity:\n")
            .map(|(_, rest)| rest.lines().count())
            .unwrap_or(0);
        assert_eq!(act_lines, 40);

        for secret in [
            "CARGODECK234",
            "cargodeck234",
            "UltraSecretPass123!",
            "SuperDeckTok9988",
            "LeakTok1",
            "LeakTok2",
            "LeakBearer9",
            "77654321",
            "77_654_321",
            "432100",
            "SecretContractTitle",
            "secretuser",
        ] {
            assert!(
                !diag.contains(secret),
                "diagnostics leaked sensitive value {secret:?}:\n{diag}"
            );
        }

        // Multi-word tel_pass (containing "Bearer"), /api/pair/<CODE>/, X-Deck-Token, and user paths.
        let mw_pass = "my bearer super secret phrase";
        let scrubbed_mw = scrub_diag_line(
            "cfg pass my bearer super secret phrase failed",
            "CARGODECK234",
            mw_pass,
            None,
        );
        assert_eq!(scrubbed_mw, "cfg pass <redacted> failed");

        let scrubbed_pair = scrub_diag_line(
            "POST https://sccargodeck.com/api/pair/OTHERPAIR999/overlay X-Deck-Token: TokXYZ777",
            "CARGODECK234",
            "",
            None,
        );
        assert!(!scrubbed_pair.contains("OTHERPAIR999"));
        assert!(!scrubbed_pair.contains("TokXYZ777"));
        assert!(scrubbed_pair.contains("/api/pair/<redacted>/overlay"));
        assert!(scrubbed_pair.contains("X-Deck-Token: <redacted>"));

        let scrubbed_paths = scrub_diag_line(
            r#"read C:\Users\Alice\AppData\Local\Temp\x.log and \\?\C:\Users\Alice\Game.log and /home/secretuser/sc/Game.log and /Users/bob/Library"#,
            "",
            "",
            None,
        );
        for leaked in ["Alice", "secretuser", "bob"] {
            assert!(
                !scrubbed_paths.contains(leaked),
                "path scrubber leaked {leaked:?}: {scrubbed_paths}"
            );
        }
        assert_eq!(
            safe_gamelog_diag_label(r"C:\Users\Alice\StarCitizen\LIVE\Game.log"),
            "LIVE/Game.log"
        );
        assert_eq!(
            safe_gamelog_diag_label("/home/secretuser/Games/StarCitizen/PTU/Game.log"),
            "PTU/Game.log"
        );
    }

    #[test]
    fn deck_scan_stale_recovery_overlay_from_step_and_unresolved_gamelog_ledger() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");

        let req_bodies: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let req_bodies_srv = Arc::clone(&req_bodies);

        let base_url = rt.block_on(async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
            let addr = listener.local_addr().expect("addr");
            tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else {
                        break;
                    };
                    let log = Arc::clone(&req_bodies_srv);
                    tokio::spawn(async move {
                        let mut buf = Vec::new();
                        let mut tmp = [0u8; 4096];
                        let mut hdr_end = None;
                        let mut clen = 0usize;
                        loop {
                            let Ok(n) = sock.read(&mut tmp).await else {
                                return;
                            };
                            if n == 0 {
                                break;
                            }
                            buf.extend_from_slice(&tmp[..n]);
                            if hdr_end.is_none() {
                                if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                    hdr_end = Some(p + 4);
                                    let hdr = String::from_utf8_lossy(&buf[..p]);
                                    for l in hdr.lines() {
                                        if let Some((k, v)) = l.split_once(':') {
                                            if k.eq_ignore_ascii_case("content-length") {
                                                clen = v.trim().parse().unwrap_or(0);
                                            }
                                        }
                                    }
                                }
                            }
                            if let Some(end) = hdr_end {
                                if buf.len() >= end + clen {
                                    break;
                                }
                            }
                        }
                        let end = hdr_end.unwrap_or(buf.len());
                        let hdr = String::from_utf8_lossy(&buf[..end]).into_owned();
                        let path = hdr
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .unwrap_or("")
                            .to_string();
                        let body_s = String::from_utf8_lossy(
                            &buf[end..buf.len().min(end + clen)],
                        );
                        if let Ok(v) = serde_json::from_str::<Value>(&body_s) {
                            log.lock().unwrap().push((path.clone(), v));
                        }
                        let reply = if path == "/api/pair/ping" {
                            r#"{"web":true}"#
                        } else if path == "/api/pair/trade" {
                            r#"{"web":true,"saved":0,"results":[]}"#
                        } else {
                            r#"{"ok":true,"web":true}"#
                        };
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            reply.len(),
                            reply
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                        let _ = sock.shutdown().await;
                    });
                }
            });
            format!("http://{addr}")
        });

        let mut cfg = Config {
            url: base_url,
            code: "CARGODECK234".to_string(),
            lang: "en".to_string(),
            sounds: false,
            notify: false,
            shot: "invalid-shot-backend-for-test".to_string(),
            ..Config::default()
        };
        cfg.normalize();
        let (ctrl, cfg_path) = start_isolated_controller(cfg, "v203-e2e-audit");

        // 1) Flight Deck `"scan"` recovers a stale pair via `start_scanner` ping.
        let gen_cur = ctrl.ctx.pair_gen.load(Ordering::Acquire);
        assert!(ctrl.ctx.mark_pair_stale_if_gen(gen_cur, Lang::En, false));
        assert!(ctrl.snapshot().pair_stale);
        rt.block_on(async {
            let _ = handle_deck_command_async(
                ctrl.ctx.clone(),
                DeckCmd {
                    cmd: "scan".to_string(),
                    reason: String::new(),
                },
            )
            .await;
        });
        assert!(!ctrl.snapshot().pair_stale);
        assert!(ctrl.snapshot().running);

        // 2) `execute_overlay_route_cmd` rejects missing active route without mutating note,
        //    and sends both `id` and `fromStep` for `next`/`prev`, omitting `fromStep` for `pick`.
        rt.block_on(async {
            let err = execute_overlay_route_cmd(&ctrl.ctx, "replan", None, true)
                .await
                .expect_err("replan without active route must fail");
            assert_eq!(err, t_or(Lang::En, "ov_none"));
            assert!(ctrl.ctx.lock_ovl().note.is_none());
            assert!(execute_overlay_route_cmd(&ctrl.ctx, "next", None, true)
                .await
                .is_err());
        });
        {
            let mut ovl = ctrl.ctx.lock_ovl();
            ovl.live_data = json!({
                "active": {
                    "id": "r-42",
                    "step": 2,
                    "stops": [
                        {"name": "Area18", "sys": "Stanton"},
                        {"name": "Lorville", "sys": "Stanton"},
                        {"name": "Checkmate", "sys": "Pyro"}
                    ]
                }
            });
        }
        rt.block_on(async {
            execute_overlay_route_cmd(&ctrl.ctx, "next", None, true)
                .await
                .expect("next ok");
            execute_overlay_route_cmd(&ctrl.ctx, "prev", None, true)
                .await
                .expect("prev ok");
            execute_overlay_route_cmd(&ctrl.ctx, "pick", Some("r-99".to_string()), true)
                .await
                .expect("pick ok");
        });

        // 3) `poll_and_send_gamelog` attaches live telemetry AND updates local ledger/route even when `resp.saved == 0`.
        let gl_path = temp_cfg_path("v203-gamelog").with_extension("log");
        if let Some(parent) = gl_path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&gl_path, "").unwrap();
        let fresh_ts = chrono::Utc::now()
            .format("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string();
        {
            let mut watcher = GameLogWatcher::new(gl_path.clone());
            watcher.poll_at(1_000);
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&gl_path)
                .unwrap();
            use std::io::Write as _;
            writeln!(
                f,
                "<{fresh_ts}> <RequestLocationInventory> Location[Checkmate]"
            )
            .unwrap();
            writeln!(
                f,
                "<{fresh_ts}> SendCommoditySellRequest shopId[7] shopName[Checkmate] amount[12000] resourceGUID[11111111-2222-3333-4444-555555555555] quantity[2 SCU]"
            )
            .unwrap();
            watcher.poll_at(2_000);
            // Requeue with last_event=0 while last_now_ms=4000 so take() clears the 1.5s debounce immediately.
            let taken = watcher.take_at(4_000);
            assert_eq!(taken.len(), 1);
            watcher.requeue_at(taken, 0);
            *ctrl.ctx.gamelog_watcher.lock().unwrap() = Some(watcher);
        }
        {
            let mut st = ctrl.ctx.lock_shared();
            st.tel_state = Some(TelemetryState {
                in_game: true,
                in_menu: false,
                loc: "Checkmate".to_string(),
                loc_path: vec!["Pyro".into(), "Monox".into(), "Checkmate".into()],
                system: "Pyro".to_string(),
                ..TelemetryState::default()
            });
        }
        rt.block_on(poll_and_send_gamelog(&ctrl.ctx));

        {
            let dr = ctrl.ctx.lock_deck_rt();
            assert_eq!(dr.runs, 1);
            assert_eq!(dr.trade_delta, 12_000);
            assert_eq!(dr.events.len(), 1);
        }
        assert!(ctrl.ctx.lock_visit().has_visited_or_traded("r-42", 2));

        let logged = req_bodies.lock().unwrap();
        let next_req = logged
            .iter()
            .find(|(p, v)| p.ends_with("/overlay") && v["cmd"] == "next")
            .expect("next overlay cmd");
        assert_eq!(next_req.1["id"], "r-42");
        assert_eq!(next_req.1["fromStep"], 2);
        let prev_req = logged
            .iter()
            .find(|(p, v)| p.ends_with("/overlay") && v["cmd"] == "prev")
            .expect("prev overlay cmd");
        assert_eq!(prev_req.1["id"], "r-42");
        assert_eq!(prev_req.1["fromStep"], 2);
        let pick_req = logged
            .iter()
            .find(|(p, v)| p.ends_with("/overlay") && v["cmd"] == "pick")
            .expect("pick overlay cmd");
        assert!(pick_req.1.get("fromStep").is_none());

        let trade_req = logged
            .iter()
            .find(|(p, _)| p == "/api/pair/trade")
            .expect("trade req");
        assert_eq!(trade_req.1["tel"]["loc"], "Checkmate");
        assert_eq!(trade_req.1["tel"]["system"], "Pyro");
        assert_eq!(trade_req.1["tel"]["inGame"], true);

        ctrl.shutdown();
        let _ = std::fs::remove_file(&cfg_path);
        let _ = std::fs::remove_file(&gl_path);
    }

    #[test]
    fn trade_run_partition_departure_autostep_confirm_and_sibling_gamelog_helpers() {
        let mk_trade = |loc: &str, tel: Option<Value>| TradeEvent {
            kind: "sell".to_string(),
            loc: loc.to_string(),
            shop: "Admin".to_string(),
            guid: "11111111-2222-3333-4444-555555555555".to_string(),
            inv: Vec::new(),
            price: 100.0,
            qty: 1.0,
            time: 1_700_000_000_000,
            loc_stale: false,
            tel,
        };
        let t_a = Some(json!({ "loc": "Area18", "inGame": true }));
        let t_b = Some(json!({ "loc": "Checkmate", "inGame": true }));
        let batch = vec![
            mk_trade("Area18", t_a.clone()),
            mk_trade("Area18", t_a.clone()),
            mk_trade("Checkmate", t_b.clone()),
            mk_trade("Checkmate", Some(json!({ "inGame": false }))),
        ];
        assert_eq!(partition_trade_runs(&batch), vec![(0, 2), (2, 3), (3, 4)]);

        let mut tel = TelemetryState {
            in_game: true,
            in_menu: false,
            landed: Some(true),
            speed_ms: Some(0.0),
            ..TelemetryState::default()
        };
        assert!(!telemetry_indicates_departure(&tel));
        tel.qt_state = "traveling".to_string();
        assert!(telemetry_indicates_departure(&tel));
        tel.qt_state.clear();
        tel.phase = "qt".to_string();
        assert!(telemetry_indicates_departure(&tel));
        tel.phase.clear();
        tel.landed = Some(false);
        tel.speed_ms = Some(20.0);
        assert!(!telemetry_indicates_departure(&tel));
        tel.speed_ms = Some(35.0);
        assert!(telemetry_indicates_departure(&tel));
        tel.in_menu = true;
        assert!(!telemetry_indicates_departure(&tel));

        assert!(autostep_response_confirmed(&json!({ "ok": true }), "r1", 1));
        assert!(autostep_response_confirmed(
            &json!({ "active": { "id": "r1", "step": 2 } }),
            "r1",
            1
        ));
        assert!(!autostep_response_confirmed(
            &json!({ "active": { "id": "r1", "step": 1 } }),
            "r1",
            1
        ));
        assert!(!autostep_response_confirmed(
            &json!({ "active": { "id": "r2", "step": 3 } }),
            "r1",
            1
        ));
        assert!(!autostep_response_confirmed(
            &json!({ "active": null }),
            "r1",
            1
        ));

        let root = temp_cfg_path("sibling-gamelog-root").with_extension("");
        let live_log = root.join("LIVE").join("Game.log");
        let ptu_log = root.join("PTU").join("Game.log");
        std::fs::create_dir_all(live_log.parent().unwrap()).unwrap();
        std::fs::create_dir_all(ptu_log.parent().unwrap()).unwrap();
        std::fs::write(&live_log, "live").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&ptu_log, "ptu").unwrap();
        let freshest = find_freshest_sibling_gamelog(&live_log).expect("sibling gamelog");
        assert!(freshest == ptu_log || freshest == live_log);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stale_probe_aborts_on_pair_gen_bump_and_tel_on_recovers_stale_pair() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        assert!(should_run_stale_recovery_ping(true, false, false, true, 60));
        assert!(should_run_stale_recovery_ping(true, false, true, false, 60));
        assert!(should_run_stale_recovery_ping(true, true, false, false, 60));
        assert!(!should_run_stale_recovery_ping(true, false, false, false, 60));
        assert!(!should_run_stale_recovery_ping(false, true, true, true, 60));
        assert!(!should_run_stale_recovery_ping(true, false, false, true, 30));

        let srv_rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("srv_rt");

        let ping_count = Arc::new(AtomicU64::new(0));
        let release_ping = Arc::new(Notify::new());
        let ping_count_srv = Arc::clone(&ping_count);
        let release_ping_srv = Arc::clone(&release_ping);

        let base_url = srv_rt.block_on(async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
            let addr = listener.local_addr().expect("addr");
            tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else {
                        break;
                    };
                    let pings = Arc::clone(&ping_count_srv);
                    let rel = Arc::clone(&release_ping_srv);
                    tokio::spawn(async move {
                        let mut buf = Vec::new();
                        let mut tmp = [0u8; 4096];
                        let mut hdr_end = None;
                        let mut clen = 0usize;
                        loop {
                            let Ok(n) = sock.read(&mut tmp).await else {
                                return;
                            };
                            if n == 0 {
                                break;
                            }
                            buf.extend_from_slice(&tmp[..n]);
                            if hdr_end.is_none() {
                                if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                    hdr_end = Some(p + 4);
                                    let hdr = String::from_utf8_lossy(&buf[..p]);
                                    for l in hdr.lines() {
                                        if let Some((k, v)) = l.split_once(':') {
                                            if k.eq_ignore_ascii_case("content-length") {
                                                clen = v.trim().parse().unwrap_or(0);
                                            }
                                        }
                                    }
                                }
                            }
                            if let Some(end) = hdr_end {
                                if buf.len() >= end + clen {
                                    break;
                                }
                            }
                        }
                        let end = hdr_end.unwrap_or(buf.len());
                        let is_ping = {
                            let hdr = String::from_utf8_lossy(&buf[..end]);
                            hdr.lines()
                                .next()
                                .and_then(|l| l.split_whitespace().nth(1))
                                == Some("/api/pair/ping")
                        };
                        if is_ping {
                            pings.fetch_add(1, Ordering::Release);
                            rel.notified().await;
                        }
                        let reply = r#"{"web":true}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            reply.len(),
                            reply
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                        let _ = sock.shutdown().await;
                    });
                }
            });
            format!("http://{addr}")
        });

        let mut cfg = Config {
            url: base_url,
            code: "CARGODECK234".to_string(),
            lang: "en".to_string(),
            sounds: false,
            notify: false,
            gamelog: false,
            tel_on: false,
            overlay: false,
            ..Config::default()
        };
        cfg.normalize();
        let (ctrl, cfg_path) = start_isolated_controller(cfg, "stale-probe-pair-gen");

        // Async stale probe in start_scanner aborts without starting when pair_gen bumps mid-ping.
        let gen1 = ctrl.ctx.pair_gen.load(Ordering::Acquire);
        assert!(ctrl.ctx.mark_pair_stale_if_gen(gen1, Lang::En, false));
        {
            let rt_guard = ctrl.rt.lock().unwrap();
            let _enter = rt_guard.as_ref().expect("runtime active").enter();
            start_scanner(&ctrl.ctx, true);
        }
        wait_for(Duration::from_secs(3), || {
            ping_count.load(Ordering::Acquire) >= 1
        });
        assert_eq!(ping_count.load(Ordering::Acquire), 1);
        assert!(ctrl.ctx.stale_probe_resume_scan.load(Ordering::Acquire));

        let gen2 = {
            let mut st = ctrl.ctx.lock_shared();
            st.cfg.code = "NEWCODE23456".to_string();
            st.pair_stale = false;
            ctrl.ctx.bump_pair_gen_locked(&mut st)
        };
        assert_ne!(gen2, gen1);
        assert!(!ctrl.ctx.stale_probe_resume_scan.load(Ordering::Acquire));

        release_ping.notify_one();
        wait_for(Duration::from_secs(3), || {
            !ctrl.ctx.stale_probe_in_flight.load(Ordering::Acquire)
        });
        assert!(!ctrl.ctx.stale_probe_in_flight.load(Ordering::Acquire));
        assert!(!ctrl.snapshot().running);
        assert_eq!(ctrl.snapshot().switch_page_req, None);

        // Blocking stale probe aborts with Err without starting when pair_gen bumps mid-ping.
        assert!(ctrl.ctx.mark_pair_stale_if_gen(gen2, Lang::En, false));
        let blocking_task = {
            let rt_guard = ctrl.rt.lock().unwrap();
            let rt = rt_guard.as_ref().expect("runtime active");
            let ctx_c = ctrl.ctx.clone();
            rt.spawn(async move { start_scanner_blocking_probe(&ctx_c).await })
        };
        wait_for(Duration::from_secs(3), || {
            ping_count.load(Ordering::Acquire) >= 2
        });
        assert_eq!(ping_count.load(Ordering::Acquire), 2);

        let gen3 = {
            let mut st = ctrl.ctx.lock_shared();
            st.cfg.code = "THIRDCD23456".to_string();
            st.pair_stale = false;
            ctrl.ctx.bump_pair_gen_locked(&mut st)
        };
        assert_ne!(gen3, gen2);

        release_ping.notify_one();
        let probe_res = {
            let rt_guard = ctrl.rt.lock().unwrap();
            let rt = rt_guard.as_ref().expect("runtime active");
            rt.block_on(blocking_task).expect("join blocking probe")
        };
        assert!(probe_res.is_err());
        assert!(!ctrl.snapshot().running);

        ctrl.shutdown();
        srv_rt.shutdown_background();
        let _ = std::fs::remove_file(&cfg_path);
    }
}
