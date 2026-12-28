//! Star Citizen Alpha 5.0 local gRPC telemetry client (`sc.game.telemetry.v1`),
//! zero-dependency protobuf wire decoder, server-meshing health hysteresis,
//! stop-visit departure tracking, diagnostics, and opt-in RAM sync payload builder.

use bytes::{Buf, Bytes, BytesMut};
use flate2::read::GzDecoder;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::watch;

/// Maximum accepted compressed gRPC frame payload (1 MiB).
pub const MAX_GRPC_COMPRESSED: usize = 1024 * 1024;
/// Maximum accepted decompressed gzip payload (2 MiB gzip-bomb guard).
pub const MAX_GRPC_DECOMPRESSED: usize = 2 * 1024 * 1024;

const DEFAULT_TEL_PORT: u16 = 2942;
const ON_FOOT_MIN_SECS: f64 = 20.0;

/// Exact 73 bare system, planet, moon, and generic space tokens excluded from
/// substring location matching in `flightnav::norm_loc_match`.
pub const BARE_BODIES: &[&str] = &[
    "stanton", "pyro", "nyx", "arccorp", "crusader", "hurston", "microtech",
    "terminus", "bloom", "monox", "delamar", "orbit", "space", "system", "station",
    "daymar", "cellin", "yela", "lyria", "wala", "arial", "aberdeen", "magda", "ita",
    "calliope", "clio", "euterpe", "ignis", "vatra", "adir", "fairo", "fuego", "vuur",
    "pyro i", "pyro ii", "pyro iii", "pyro iv", "pyro v", "pyro vi",
    "pyro 1", "pyro 2", "pyro 3", "pyro 4", "pyro 5", "pyro 6",
    "nyx i", "nyx ii", "nyx iii", "nyx 1", "nyx 2", "nyx 3",
    "pyroi", "pyroii", "pyroiii", "pyroiv", "pyrov", "pyrovi",
    "pyro1", "pyro2", "pyro3", "pyro4", "pyro5", "pyro6",
    "nyxi", "nyxii", "nyxiii",
    "nyx1", "nyx2", "nyx3",
    "gateway", "jumppoint", "outpost", "hangar",
];

static RR_JP_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\brr[\s_]+jp[\s_]+(stanton|pyro|nyx|terra)[\s_-]*(stanton|pyro|nyx|terra)\b")
        .expect("valid RR_JP_RE")
});

static SYS_GW_STRIP_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)\b(?:(?:stanton|pyro|nyx)(?:\s*[-/]\s*(?:stanton|pyro|nyx))?[\s-]*(?:gateway|jump[\s-]*point)|(?:gateway|jump[\s-]*point)\s*[-:/]\s*(?:stanton|pyro|nyx)(?:\s*[-/]\s*(?:stanton|pyro|nyx))?)\b",
    )
    .expect("valid SYS_GW_STRIP_RE")
});

static NYX_WORD_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\bnyx\b").expect("valid NYX_WORD_RE"));

static STANTON_BODY_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?:^|[^a-z0-9])(?:hurston|crusader|arc\s*corp|microtech|arial|aberdeen|magda|ita|cellin|daymar|yela|lyria|wala|calliope|clio|euterpe)(?:$|[^a-z0-9])",
    )
    .expect("valid STANTON_BODY_RE")
});

static PYRO_BODY_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?:^|[^a-z0-9])(?:monox|bloom|terminus|ignis|vatra|adir|fairo|fuego|vuur|pyro\s*(?:vi|iv|iii|ii|i|v|[1-6]))(?:$|[^a-z0-9])",
    )
    .expect("valid PYRO_BODY_RE")
});

static NYX_BODY_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?:^|[^a-z0-9])(?:delamar|levski|nyx(?:\s*(?:iii|ii|i|[1-3]))?)(?:$|[^a-z0-9])")
        .expect("valid NYX_BODY_RE")
});

static MONO_EPOCH: Lazy<Instant> = Lazy::new(Instant::now);

fn mono_now_ms() -> u64 {
    MONO_EPOCH.elapsed().as_millis() as u64
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryStatus {
    #[default]
    Off,
    NeedPass,
    Waiting,
    Live,
    AuthErr,
}

impl TelemetryStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::NeedPass => "need_pass",
            Self::Waiting => "waiting",
            Self::Live => "live",
            Self::AuthErr => "auth_err",
        }
    }
}

impl std::fmt::Display for TelemetryStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetryContract {
    pub id: String,
    pub rev: u32,
    pub title: String,
    pub giver: String,
    pub obj: String,
    pub objs: Vec<String>,
    pub done: u32,
    pub total: u32,
    pub ends_ms: i64,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetryState {
    pub seq: u64,
    pub in_game: bool,
    pub in_menu: bool,
    pub in_combat: bool,
    pub in_ship: bool,
    pub crew_role: i32,
    pub is_pilot: bool,
    pub phase: String,
    pub in_atmo: bool,
    pub ship: String,
    pub ship_class: String,
    pub system: String,
    pub loc: String,
    pub loc_path: Vec<String>,
    pub armistice: bool,
    pub landed: Option<bool>,
    pub doors_open: Option<bool>,
    pub doors_locked: Option<bool>,
    pub gear: i32,
    pub vtol: Option<bool>,
    pub cruise: Option<bool>,
    pub engines_on: Option<bool>,
    pub shields_on: Option<bool>,
    pub weapons_on: Option<bool>,
    pub master_mode: String,
    pub prox_warn: bool,
    pub hit: bool,
    pub misl: bool,
    pub speed_ms: Option<f32>,
    pub alt_m: Option<f32>,
    pub radar_alt_m: Option<f32>,
    pub atmo: f32,
    pub h2_pct: Option<i32>,
    pub qt_pct: Option<i32>,
    pub boost_pct: Option<i32>,
    pub decoy: Option<i32>,
    pub noise: Option<i32>,
    pub health_pct: Option<i32>,
    pub shield_pct: Option<i32>,
    pub shield_faces: Vec<i32>,
    pub o2_pct: Option<i32>,
    pub grav: Option<f32>,
    pub ext_temp: Option<i32>,
    pub rad_rate: Option<f32>,
    pub breathable: Option<bool>,
    pub server_fps: Option<f32>,
    pub server_health: String,
    pub ping_ms: Option<i32>,
    pub loss_pct: Option<f32>,
    pub shard: String,
    pub has_debug: bool,
    pub qt_state: String,
    pub qt_spool: f32,
    pub qt_calib: f32,
    pub qt_dest: String,
    pub qt_eta: Option<f32>,
    pub qt_dist_m: Option<f64>,
    pub crime_stat: i32,
    pub uec: Option<i64>,
    pub session_profit: Option<i64>,
    pub contract: Option<TelemetryContract>,
}

impl std::fmt::Debug for TelemetryState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Destructure all fields so future fields cannot silently bypass redaction.
        let Self {
            seq,
            in_game,
            in_menu,
            in_combat,
            in_ship,
            crew_role,
            is_pilot,
            phase,
            in_atmo,
            ship,
            ship_class,
            system,
            loc,
            loc_path,
            armistice,
            landed,
            doors_open,
            doors_locked,
            gear,
            vtol,
            cruise,
            engines_on,
            shields_on,
            weapons_on,
            master_mode,
            prox_warn,
            hit,
            misl,
            speed_ms,
            alt_m,
            radar_alt_m,
            atmo,
            h2_pct,
            qt_pct,
            boost_pct,
            decoy,
            noise,
            health_pct,
            shield_pct,
            shield_faces,
            o2_pct,
            grav,
            ext_temp,
            rad_rate,
            breathable,
            server_fps,
            server_health,
            ping_ms,
            loss_pct,
            shard,
            has_debug,
            qt_state,
            qt_spool,
            qt_calib,
            qt_dest,
            qt_eta,
            qt_dist_m,
            crime_stat,
            uec,
            session_profit,
            contract,
        } = self;
        let uec_redacted: Option<&str> = uec.map(|_| "<redacted>");
        f.debug_struct("TelemetryState")
            .field("seq", seq)
            .field("in_game", in_game)
            .field("in_menu", in_menu)
            .field("in_combat", in_combat)
            .field("in_ship", in_ship)
            .field("crew_role", crew_role)
            .field("is_pilot", is_pilot)
            .field("phase", phase)
            .field("in_atmo", in_atmo)
            .field("ship", ship)
            .field("ship_class", ship_class)
            .field("system", system)
            .field("loc", loc)
            .field("loc_path", loc_path)
            .field("armistice", armistice)
            .field("landed", landed)
            .field("doors_open", doors_open)
            .field("doors_locked", doors_locked)
            .field("gear", gear)
            .field("vtol", vtol)
            .field("cruise", cruise)
            .field("engines_on", engines_on)
            .field("shields_on", shields_on)
            .field("weapons_on", weapons_on)
            .field("master_mode", master_mode)
            .field("prox_warn", prox_warn)
            .field("hit", hit)
            .field("misl", misl)
            .field("speed_ms", speed_ms)
            .field("alt_m", alt_m)
            .field("radar_alt_m", radar_alt_m)
            .field("atmo", atmo)
            .field("h2_pct", h2_pct)
            .field("qt_pct", qt_pct)
            .field("boost_pct", boost_pct)
            .field("decoy", decoy)
            .field("noise", noise)
            .field("health_pct", health_pct)
            .field("shield_pct", shield_pct)
            .field("shield_faces", shield_faces)
            .field("o2_pct", o2_pct)
            .field("grav", grav)
            .field("ext_temp", ext_temp)
            .field("rad_rate", rad_rate)
            .field("breathable", breathable)
            .field("server_fps", server_fps)
            .field("server_health", server_health)
            .field("ping_ms", ping_ms)
            .field("loss_pct", loss_pct)
            .field("shard", shard)
            .field("has_debug", has_debug)
            .field("qt_state", qt_state)
            .field("qt_spool", qt_spool)
            .field("qt_calib", qt_calib)
            .field("qt_dest", qt_dest)
            .field("qt_eta", qt_eta)
            .field("qt_dist_m", qt_dist_m)
            .field("crime_stat", crime_stat)
            .field("uec", &uec_redacted)
            .field("session_profit", session_profit)
            .field("contract", contract)
            .finish()
    }
}

impl Default for TelemetryState {
    fn default() -> Self {
        Self {
            seq: 0,
            in_game: false,
            in_menu: false,
            in_combat: false,
            in_ship: false,
            crew_role: 0,
            is_pilot: false,
            phase: "ground".to_string(),
            in_atmo: false,
            ship: String::new(),
            ship_class: String::new(),
            system: String::new(),
            loc: String::new(),
            loc_path: Vec::new(),
            armistice: false,
            landed: None,
            doors_open: None,
            doors_locked: None,
            gear: 0,
            vtol: None,
            cruise: None,
            engines_on: None,
            shields_on: None,
            weapons_on: None,
            master_mode: String::new(),
            prox_warn: false,
            hit: false,
            misl: false,
            speed_ms: None,
            alt_m: None,
            radar_alt_m: None,
            atmo: 0.0,
            h2_pct: None,
            qt_pct: None,
            boost_pct: None,
            decoy: None,
            noise: None,
            health_pct: None,
            shield_pct: None,
            shield_faces: Vec::new(),
            o2_pct: None,
            grav: None,
            ext_temp: None,
            rad_rate: None,
            breathable: None,
            server_fps: None,
            server_health: String::new(),
            ping_ms: None,
            loss_pct: None,
            shard: String::new(),
            has_debug: false,
            qt_state: "off".to_string(),
            qt_spool: 0.0,
            qt_calib: 0.0,
            qt_dest: String::new(),
            qt_eta: None,
            qt_dist_m: None,
            crime_stat: 0,
            uec: None,
            session_profit: None,
            contract: None,
        }
    }
}

/// Strictly clamps telemetry address host to loopback (`127.0.0.1`, `localhost`, or `::1`)
/// so the passphrase bearer token can never be exfiltrated to a remote host.
pub fn parse_loopback_addr(raw: &str) -> (String, u16) {
    let mut clean = raw.trim().to_string();
    // Strip http:// and https:// case-insensitively without slicing on non-ASCII boundaries.
    loop {
        let lower = clean.to_ascii_lowercase();
        if let Some(pos) = lower.find("http://") {
            clean.replace_range(pos..pos + 7, "");
        } else if let Some(pos) = lower.find("https://") {
            clean.replace_range(pos..pos + 8, "");
        } else {
            break;
        }
    }
    let clean = clean.trim();
    let clean = clean.split(['/', '?', '#']).next().unwrap_or("").trim();

    let (raw_host, port_s) = if clean == "::1" {
        ("::1", "")
    } else if let Some(rest) = clean.strip_prefix('[') {
        if let Some(close) = rest.find(']') {
            let h = if close > 0 { &rest[..close] } else { "127.0.0.1" };
            let p = rest[close + 1..].trim_start_matches(':');
            (h, p)
        } else {
            ("127.0.0.1", "")
        }
    } else if let Some(idx) = clean.rfind(':') {
        if idx > 0 {
            (&clean[..idx], &clean[idx + 1..])
        } else {
            (clean, "")
        }
    } else {
        (clean, "")
    };

    let trimmed_host = raw_host.trim();
    let host = if trimmed_host == "127.0.0.1" {
        "127.0.0.1".to_string()
    } else if trimmed_host.eq_ignore_ascii_case("localhost") {
        "localhost".to_string()
    } else if trimmed_host == "::1" {
        "::1".to_string()
    } else {
        "127.0.0.1".to_string()
    };

    let port = port_s
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|&p| p >= 1)
        .unwrap_or(DEFAULT_TEL_PORT);
    (host, port)
}

/// Validates SC telemetry passphrase: trimmed, 1..=128 bytes, printable ASCII `0x20..=0x7E`.
/// Rejects control chars (CRLF header injection) and non-ASCII bytes.
pub fn validate_passphrase(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 128 {
        return None;
    }
    if !s.bytes().all(|b| (0x20..=0x7E).contains(&b)) {
        return None;
    }
    Some(s.to_string())
}

fn rr_jp_host_system(normalized: &str) -> Option<&'static str> {
    let caps = RR_JP_RE.captures(normalized)?;
    match caps.get(1)?.as_str() {
        "stanton" => Some("Stanton"),
        "pyro" => Some("Pyro"),
        "nyx" => Some("Nyx"),
        _ => None,
    }
}

/// Infers star system (`"Stanton"`, `"Pyro"`, `"Nyx"`, or `""`) from location hierarchy
/// and jurisdiction. Pass 1 skips Gateway/Jump Point segments so `Stanton System > Pyro Gateway`
/// resolves to `"Stanton"`; Pass 2 strips Gateway phrases and matches `\bnyx\b` so `"Onyx"`
/// never false-matches Nyx.
pub fn infer_system(loc_path: &[String], jurisdiction: &str) -> String {
    let norm_segs: Vec<String> = loc_path
        .iter()
        .map(|seg| seg.trim().replace('_', " ").to_ascii_lowercase())
        .collect();
    let norm_jur = jurisdiction.trim().replace('_', " ").to_ascii_lowercase();

    // SC internal jump-point rest stop IDs encode `<host>_<dest>`; map group 1 directly.
    for seg in &norm_segs {
        if let Some(sys) = rr_jp_host_system(seg) {
            return sys.to_string();
        }
    }
    if let Some(sys) = rr_jp_host_system(&norm_jur) {
        return sys.to_string();
    }

    for s in &norm_segs {
        if s.is_empty()
            || s.contains("gateway")
            || s.contains("jump point")
            || s.contains("jump-point")
            || s.contains("jumppoint")
            || s.contains("rr jp")
        {
            continue;
        }
        if s.contains("stanton") {
            return "Stanton".to_string();
        }
        if s.contains("pyro") {
            return "Pyro".to_string();
        }
        if NYX_WORD_RE.is_match(s) || s.contains("levski") || s.contains("delamar") {
            return "Nyx".to_string();
        }
    }

    let mut joined = norm_segs.join(" ");
    joined.push(' ');
    joined.push_str(&norm_jur);
    let no_rr_jp = RR_JP_RE.replace_all(&joined, " ");
    let cleaned = SYS_GW_STRIP_RE.replace_all(&no_rr_jp, " ");

    if cleaned.contains("stanton") || STANTON_BODY_RE.is_match(&cleaned) {
        return "Stanton".to_string();
    }
    if cleaned.contains("pyro") || PYRO_BODY_RE.is_match(&cleaned) {
        return "Pyro".to_string();
    }
    if NYX_WORD_RE.is_match(&cleaned)
        || NYX_BODY_RE.is_match(&cleaned)
        || cleaned.contains("levski")
        || cleaned.contains("delamar")
    {
        return "Nyx".to_string();
    }
    String::new()
}

/// 3-tier SC 5.0 30 Hz Server Meshing health evaluator with recovery deadbands,
/// direction-based 3 s degrade / 10 s recovery dwell, 10 s hitch sliding window,
/// and 3 s grace-hold across shard transfers and Quantum exits.
#[derive(Debug, Clone, Default)]
pub struct ServerHealthTracker {
    tier: String,
    cand: String,
    cand_dir: i8,
    cand_since_ms: u64,
    shard: String,
    grace_until_ms: u64,
    prev_qt: String,
    hitch_samples: VecDeque<(u64, u64)>,
    has_debug: bool,
}

impl ServerHealthTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.tier.clear();
        self.cand.clear();
        self.cand_dir = 0;
        self.cand_since_ms = 0;
        self.shard.clear();
        self.grace_until_ms = 0;
        self.prev_qt.clear();
        self.hitch_samples.clear();
        self.has_debug = false;
    }

    pub fn has_debug(&self) -> bool {
        self.has_debug
    }

    pub fn tier(&self) -> &str {
        &self.tier
    }

    fn rank(t: &str) -> u8 {
        match t {
            "red" => 2,
            "amber" => 1,
            _ => 0,
        }
    }

    pub fn update(
        &mut self,
        fps: Option<f32>,
        total_hitches: Option<u64>,
        loss_pct: Option<f32>,
        shard: &str,
        qt_state: &str,
        now_ms: u64,
    ) -> String {
        // Track shard change and QT exit even on frames without debug metrics so grace-hold is never missed.
        if (!shard.is_empty() && !self.shard.is_empty() && shard != self.shard)
            || (self.prev_qt == "traveling" && qt_state != "traveling")
        {
            self.hitch_samples.clear();
            self.grace_until_ms = now_ms.saturating_add(3000);
        }
        if !shard.is_empty() {
            self.shard.clear();
            self.shard.push_str(shard);
        }
        self.prev_qt.clear();
        self.prev_qt.push_str(qt_state);

        let Some(fps_val) = fps else {
            return if self.has_debug {
                self.tier.clone()
            } else {
                String::new()
            };
        };
        self.has_debug = true;

        if now_ms < self.grace_until_ms && !self.tier.is_empty() {
            self.cand = self.tier.clone();
            self.cand_dir = 0;
            self.cand_since_ms = now_ms;
            return self.tier.clone();
        }

        let fps = if fps_val.is_finite() { fps_val } else { 0.0 };
        let loss = loss_pct.filter(|v| v.is_finite()).unwrap_or(0.0);

        let mut hitch_10s: u64 = 0;
        if let Some(hc) = total_hitches {
            if let Some(&(_, last_hc)) = self.hitch_samples.back() {
                if hc < last_hc {
                    self.hitch_samples.clear();
                }
            }
            while let Some(&(ts, _)) = self.hitch_samples.front() {
                if now_ms.saturating_sub(ts) > 10_000 {
                    self.hitch_samples.pop_front();
                } else {
                    break;
                }
            }
            let should_push = match self.hitch_samples.back() {
                None => true,
                Some(&(last_ts, last_hc)) => {
                    hc != last_hc || now_ms.saturating_sub(last_ts) >= 500
                }
            };
            if should_push {
                self.hitch_samples.push_back((now_ms, hc));
            }
            if self.hitch_samples.len() >= 2 {
                let first_hc = self.hitch_samples.front().map_or(0, |s| s.1);
                let last_hc = self.hitch_samples.back().map_or(0, |s| s.1);
                hitch_10s = last_hc.saturating_sub(first_hc);
            }
        }

        let mut raw = if fps < 8.0 || hitch_10s >= 5 || loss >= 3.0 {
            "red"
        } else if fps < 15.0 || hitch_10s >= 2 || loss >= 1.0 {
            "amber"
        } else {
            "green"
        };

        if self.tier.is_empty() {
            self.tier = raw.to_string();
            self.cand = raw.to_string();
            self.cand_dir = 0;
            self.cand_since_ms = now_ms;
            return self.tier.clone();
        }

        if raw == self.tier {
            self.cand = raw.to_string();
            self.cand_dir = 0;
            self.cand_since_ms = now_ms;
            return self.tier.clone();
        }

        // Recovery deadbands prevent oscillation right on threshold boundaries.
        if Self::rank(raw) < Self::rank(&self.tier) {
            if raw == "green" && (fps < 16.5 || loss > 0.7 || hitch_10s > 0) {
                if self.tier == "red" {
                    raw = "amber";
                } else {
                    self.cand = self.tier.clone();
                    self.cand_dir = 0;
                    self.cand_since_ms = now_ms;
                    return self.tier.clone();
                }
            }
            if raw == "amber" && (fps < 9.5 || loss > 2.5 || hitch_10s >= 4) {
                self.cand = self.tier.clone();
                self.cand_dir = 0;
                self.cand_since_ms = now_ms;
                return self.tier.clone();
            }
        }

        // Dwell tracks direction (+1 degrade / -1 recover) so amber<->red flicker never resets the 3s timer.
        let dir: i8 = if Self::rank(raw) > Self::rank(&self.tier) {
            1
        } else {
            -1
        };
        if dir != self.cand_dir {
            self.cand = raw.to_string();
            self.cand_dir = dir;
            self.cand_since_ms = now_ms;
            return self.tier.clone();
        }
        self.cand = raw.to_string();
        let need: u64 = if dir > 0 { 3000 } else { 10_000 };
        if now_ms.saturating_sub(self.cand_since_ms) >= need {
            self.tier = self.cand.clone();
            self.cand_dir = 0;
            self.cand_since_ms = now_ms;
        }
        self.tier.clone()
    }
}

#[derive(Debug, Clone, Default)]
struct StopVisitRec {
    on_foot_secs: f64,
    foot_last_ms: Option<u64>,
    trade_ok: bool,
    departed: bool,
}

/// Prevents premature auto-step advancement on orbital flybys or brief reparking.
/// A stop only marks departed after a verified trade OR >= 20 s on foot at the stop,
/// followed by boarding the ship and lifting off with gear retracted / airborne flight.
#[derive(Debug, Clone, Default)]
pub struct StopVisitTracker {
    route_id: String,
    last_step: usize,
    stops: HashMap<(String, usize), StopVisitRec>,
    stop_names: HashMap<(String, usize), String>,
    away_from_next: HashSet<(String, usize)>,
}

impl StopVisitTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self, aid: &str) {
        self.route_id = aid.to_string();
        self.last_step = 0;
        self.stops.clear();
        self.stop_names.clear();
        self.away_from_next.clear();
    }

    /// Marks the active stop `(aid, last_step)` as traded after confirming `shop_or_loc` matches `stop_name`.
    /// Trades are keyed strictly by `(aid, step)` so repeat stops on loop/return routes never auto-skip mid-air.
    pub fn mark_trade(&mut self, aid: &str, stop_name: &str, shop_or_loc: &str) {
        let cur_nm = stop_name.trim();
        let shop = shop_or_loc.trim();
        if shop.is_empty() || cur_nm.is_empty() || !crate::flightnav::norm_loc_match(shop, cur_nm)
        {
            return;
        }
        let shop_sys = crate::flightnav::resolve_astro("", &[shop]).0;
        let target_sys = crate::flightnav::resolve_astro("", &[cur_nm]).0;
        if !shop_sys.is_empty() && !target_sys.is_empty() && shop_sys != target_sys {
            return;
        }
        if aid != self.route_id {
            self.route_id = aid.to_string();
            self.last_step = 0;
            self.stops.clear();
            self.stop_names.clear();
            self.away_from_next.clear();
        }
        let active_key = (aid.to_string(), self.last_step);
        if let Some(known_nm) = self.stop_names.get(&active_key) {
            if known_nm != cur_nm && !crate::flightnav::norm_loc_match(known_nm, cur_nm) {
                return;
            }
        } else {
            self.stop_names.insert(active_key.clone(), cur_nm.to_string());
        }
        self.stops.entry(active_key).or_default().trade_ok = true;
    }

    /// Explicit-step variant of `mark_trade` for callers that already know the exact stop index.
    pub fn mark_trade_step(&mut self, aid: &str, stop_name: &str, step: usize, shop_or_loc: &str) {
        self.mark_trade_step_with_sys(aid, step, stop_name, "", shop_or_loc);
    }

    /// System-aware explicit-step variant rejecting cross-system Gateway mismatches
    /// (e.g. Stanton Pyro Gateway vs Nyx Pyro Gateway).
    pub fn mark_trade_step_with_sys(
        &mut self,
        aid: &str,
        step: usize,
        cur_stop: &str,
        stop_sys: &str,
        shop_or_loc: &str,
    ) {
        let cur_nm = cur_stop.trim();
        let shop = shop_or_loc.trim();
        if shop.is_empty() || cur_nm.is_empty() || !crate::flightnav::norm_loc_match(shop, cur_nm)
        {
            return;
        }
        let shop_sys = crate::flightnav::resolve_astro("", &[shop]).0;
        let target_sys = crate::flightnav::resolve_astro(stop_sys, &[cur_nm]).0;
        if !shop_sys.is_empty() && !target_sys.is_empty() && shop_sys != target_sys {
            return;
        }
        if aid != self.route_id {
            self.route_id = aid.to_string();
            self.stops.clear();
            self.stop_names.clear();
            self.away_from_next.clear();
        }
        self.last_step = step;
        self.stop_names
            .insert((aid.to_string(), step), cur_nm.to_string());
        self.stops
            .entry((aid.to_string(), step))
            .or_default()
            .trade_ok = true;
    }

    pub fn rewind_to(&mut self, aid: &str, step: usize) {
        self.stops.retain(|(k_aid, st), _| !(k_aid == aid && *st >= step));
        self.stop_names
            .retain(|(k_aid, st), _| !(k_aid == aid && *st >= step));
        self.away_from_next
            .retain(|(k_aid, st)| !(k_aid == aid && *st >= step));
        if aid == self.route_id && self.last_step >= step {
            self.last_step = step;
        }
    }

    pub fn note_away_from_next(&mut self, aid: &str, step: usize, at_next: bool) {
        if aid != self.route_id {
            self.route_id = aid.to_string();
            self.last_step = step;
            self.stops.clear();
            self.stop_names.clear();
            self.away_from_next.clear();
        }
        if !at_next {
            self.away_from_next.insert((aid.to_string(), step));
        }
    }

    pub fn was_away_from_next(&self, aid: &str, step: usize) -> bool {
        self.away_from_next.contains(&(aid.to_string(), step))
    }

    pub fn has_visited_or_traded(&self, aid: &str, step: usize) -> bool {
        self.stops
            .get(&(aid.to_string(), step))
            .is_some_and(|rec| rec.trade_ok || rec.departed || rec.on_foot_secs > 0.0)
    }

    pub fn is_departed(&self, aid: &str, step: usize) -> bool {
        self.stops
            .get(&(aid.to_string(), step))
            .is_some_and(|rec| rec.departed)
    }

    pub fn update(
        &mut self,
        aid: &str,
        stop_name: &str,
        step: usize,
        tel: &TelemetryState,
        now_ms: u64,
    ) -> bool {
        self.update_with_sys(aid, stop_name, step, tel, now_ms, "")
    }

    pub fn update_with_sys(
        &mut self,
        aid: &str,
        stop_name: &str,
        step: usize,
        tel: &TelemetryState,
        now_ms: u64,
        stop_sys: &str,
    ) -> bool {
        if !tel.in_game || tel.in_menu {
            return false;
        }
        let cur_nm = stop_name.trim();
        if cur_nm.is_empty() {
            return false;
        }

        let loc_cur = tel.loc.trim();
        let in_ship = tel.in_ship;
        let landed = tel.landed;
        let gear = tel.gear;
        let speed_ms = tel.speed_ms.filter(|v| v.is_finite()).unwrap_or(0.0);
        let alt_m = tel.alt_m.filter(|v| v.is_finite());
        let radar_m = tel.radar_alt_m.filter(|v| v.is_finite());
        let ph = tel.phase.as_str();
        let loc_path_joined = tel.loc_path.join(" ");
        let cur_sys = {
            let resolved =
                crate::flightnav::resolve_astro(&tel.system, &[loc_cur, loc_path_joined.as_str()])
                    .0;
            if !resolved.is_empty() {
                resolved
            } else {
                tel.system.trim().to_string()
            }
        };
        let stop_sys_norm = {
            let resolved = crate::flightnav::resolve_astro(stop_sys, &[cur_nm]).0;
            if !resolved.is_empty() {
                resolved
            } else {
                stop_sys.trim().to_string()
            }
        };
        let sys_ok = cur_sys.is_empty()
            || stop_sys_norm.is_empty()
            || cur_sys.eq_ignore_ascii_case(&stop_sys_norm);
        let at_cur =
            !loc_cur.is_empty() && sys_ok && crate::flightnav::norm_loc_match(loc_cur, cur_nm);

        if aid != self.route_id {
            self.route_id = aid.to_string();
            self.stops.clear();
            self.stop_names.clear();
            self.away_from_next.clear();
        }
        self.last_step = step;
        let key = (aid.to_string(), step);
        self.stop_names.insert(key.clone(), cur_nm.to_string());

        let rec = self.stops.entry(key).or_default();
        if rec.departed {
            return true;
        }

        if at_cur && !in_ship && landed != Some(false) {
            if let Some(prev_ms) = rec.foot_last_ms {
                let dt = (now_ms.saturating_sub(prev_ms) as f64 / 1000.0).clamp(0.0, 5.0);
                rec.on_foot_secs += dt;
            }
            rec.foot_last_ms = Some(now_ms);
        } else {
            rec.foot_last_ms = None;
        }

        let ready = rec.trade_ok || rec.on_foot_secs >= ON_FOOT_MIN_SECS;
        let not_landed =
            landed != Some(true) && (landed == Some(false) || speed_ms >= 25.0 || ph == "qt");
        if ready && in_ship && not_landed {
            let gear_up = matches!(gear, 1 | 4);
            let airborne_no_gear = gear == 0
                && (matches!(ph, "orbit" | "qt")
                    || speed_ms >= 25.0
                    || radar_m.is_some_and(|r| r >= 60.0)
                    || (radar_m.is_none() && alt_m.is_some_and(|a| a >= 150.0) && speed_ms >= 5.0));
            let clearly_flying =
                gear_up || airborne_no_gear || ph == "qt" || (!at_cur && speed_ms >= 35.0);
            if clearly_flying {
                rec.departed = true;
                return true;
            }
        }
        false
    }
}

// ---- Protobuf wire decoder (exact field tags from CIG SC 5.0 types.proto) ----

#[derive(Clone, Default, PartialEq)]
pub struct RawTelFrame {
    pub seq: u64,
    pub game_state: i32,
    pub menu_open: bool,
    pub has_debug: bool,
    pub server_fps: Option<f32>,
    pub ping_ms: Option<f32>,
    pub loss_pct: Option<f32>,
    pub server_hitches: Option<u64>,
    pub shard_name: String,
    pub has_vehicle: bool,
    pub ship: String,
    pub ship_class: String,
    pub ship_type: i32,
    pub doors_open: Option<bool>,
    pub doors_locked: Option<bool>,
    pub ann_prox: i32,
    pub ann_hit: i32,
    pub ann_misl: i32,
    pub health: Option<f32>,
    pub shield: Option<f32>,
    pub shield_faces: Vec<f32>,
    pub master_mode: i32,
    pub engines_on: Option<bool>,
    pub shields_on: Option<bool>,
    pub weapons_on: Option<bool>,
    pub is_landed: Option<bool>,
    pub vtol: Option<bool>,
    pub cruise: Option<bool>,
    pub gear_state: i32,
    pub speed_ms: Option<f32>,
    pub h2_fuel: Option<f32>,
    pub qt_fuel: Option<f32>,
    pub alt_m: Option<f32>,
    pub radar_alt_m: Option<f32>,
    pub boost_pct: Option<f32>,
    pub atmo: f32,
    pub decoy: Option<i32>,
    pub noise: Option<i32>,
    pub qt_state: i32,
    pub qt_spool: f32,
    pub qt_calib: f32,
    pub qt_dest: String,
    pub qt_eta: Option<f32>,
    pub qt_dist_m: Option<f64>,
    pub has_actor: bool,
    pub locomotion: i32,
    pub crew_role: i32,
    pub op_mode: i32,
    pub crime_stat: i32,
    pub o2_pct: Option<f32>,
    pub grav: Option<f32>,
    pub ext_temp: Option<f32>,
    pub rad_rate: Option<f32>,
    pub breathable: Option<bool>,
    pub uec: Option<i64>,
    pub loc_path: Vec<String>,
    pub jurisdiction: String,
    pub armistice: bool,
    pub has_contract: bool,
    pub contract_rev: u32,
    pub contract_details: Option<TelemetryContract>,
}

impl std::fmt::Debug for RawTelFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            seq,
            game_state,
            menu_open,
            has_debug,
            server_fps,
            ping_ms,
            loss_pct,
            server_hitches,
            shard_name,
            has_vehicle,
            ship,
            ship_class,
            ship_type,
            doors_open,
            doors_locked,
            ann_prox,
            ann_hit,
            ann_misl,
            health,
            shield,
            shield_faces,
            master_mode,
            engines_on,
            shields_on,
            weapons_on,
            is_landed,
            vtol,
            cruise,
            gear_state,
            speed_ms,
            h2_fuel,
            qt_fuel,
            alt_m,
            radar_alt_m,
            boost_pct,
            atmo,
            decoy,
            noise,
            qt_state,
            qt_spool,
            qt_calib,
            qt_dest,
            qt_eta,
            qt_dist_m,
            has_actor,
            locomotion,
            crew_role,
            op_mode,
            crime_stat,
            o2_pct,
            grav,
            ext_temp,
            rad_rate,
            breathable,
            uec,
            loc_path,
            jurisdiction,
            armistice,
            has_contract,
            contract_rev,
            contract_details,
        } = self;
        let uec_redacted: Option<&str> = uec.map(|_| "<redacted>");
        f.debug_struct("RawTelFrame")
            .field("seq", seq)
            .field("game_state", game_state)
            .field("menu_open", menu_open)
            .field("has_debug", has_debug)
            .field("server_fps", server_fps)
            .field("ping_ms", ping_ms)
            .field("loss_pct", loss_pct)
            .field("server_hitches", server_hitches)
            .field("shard_name", shard_name)
            .field("has_vehicle", has_vehicle)
            .field("ship", ship)
            .field("ship_class", ship_class)
            .field("ship_type", ship_type)
            .field("doors_open", doors_open)
            .field("doors_locked", doors_locked)
            .field("ann_prox", ann_prox)
            .field("ann_hit", ann_hit)
            .field("ann_misl", ann_misl)
            .field("health", health)
            .field("shield", shield)
            .field("shield_faces", shield_faces)
            .field("master_mode", master_mode)
            .field("engines_on", engines_on)
            .field("shields_on", shields_on)
            .field("weapons_on", weapons_on)
            .field("is_landed", is_landed)
            .field("vtol", vtol)
            .field("cruise", cruise)
            .field("gear_state", gear_state)
            .field("speed_ms", speed_ms)
            .field("h2_fuel", h2_fuel)
            .field("qt_fuel", qt_fuel)
            .field("alt_m", alt_m)
            .field("radar_alt_m", radar_alt_m)
            .field("boost_pct", boost_pct)
            .field("atmo", atmo)
            .field("decoy", decoy)
            .field("noise", noise)
            .field("qt_state", qt_state)
            .field("qt_spool", qt_spool)
            .field("qt_calib", qt_calib)
            .field("qt_dest", qt_dest)
            .field("qt_eta", qt_eta)
            .field("qt_dist_m", qt_dist_m)
            .field("has_actor", has_actor)
            .field("locomotion", locomotion)
            .field("crew_role", crew_role)
            .field("op_mode", op_mode)
            .field("crime_stat", crime_stat)
            .field("o2_pct", o2_pct)
            .field("grav", grav)
            .field("ext_temp", ext_temp)
            .field("rad_rate", rad_rate)
            .field("breathable", breathable)
            .field("uec", &uec_redacted)
            .field("loc_path", loc_path)
            .field("jurisdiction", jurisdiction)
            .field("armistice", armistice)
            .field("has_contract", has_contract)
            .field("contract_rev", contract_rev)
            .field("contract_details", contract_details)
            .finish()
    }
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut val: u64 = 0;
    let mut shift: u32 = 0;
    while *pos < buf.len() {
        let b = buf[*pos];
        *pos += 1;
        val |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            return Some(val);
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
    None
}

fn read_tag(buf: &[u8], pos: &mut usize) -> Option<(u32, u8)> {
    let tag = read_varint(buf, pos)?;
    if tag > u64::from(u32::MAX) {
        return None;
    }
    let fn_num = (tag >> 3) as u32;
    if fn_num == 0 {
        return None;
    }
    Some((fn_num, (tag & 7) as u8))
}

fn read_bytes<'a>(buf: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    let ln = read_varint(buf, pos)?;
    let ln_usize = usize::try_from(ln).ok()?;
    let rem = buf.len().checked_sub(*pos)?;
    if ln_usize > rem {
        return None;
    }
    let sl = &buf[*pos..*pos + ln_usize];
    *pos += ln_usize;
    Some(sl)
}

fn skip_field(buf: &[u8], pos: &mut usize, wt: u8) -> bool {
    match wt {
        0 => read_varint(buf, pos).is_some(),
        1 => {
            if buf.len().saturating_sub(*pos) < 8 {
                return false;
            }
            *pos += 8;
            true
        }
        2 => read_bytes(buf, pos).is_some(),
        5 => {
            if buf.len().saturating_sub(*pos) < 4 {
                return false;
            }
            *pos += 4;
            true
        }
        _ => false,
    }
}

fn read_f32(buf: &[u8], pos: &mut usize) -> Option<f32> {
    let end = pos.checked_add(4)?;
    if end > buf.len() {
        return None;
    }
    let arr: [u8; 4] = buf[*pos..end].try_into().ok()?;
    *pos = end;
    Some(f32::from_le_bytes(arr))
}

fn read_f64(buf: &[u8], pos: &mut usize) -> Option<f64> {
    let end = pos.checked_add(8)?;
    if end > buf.len() {
        return None;
    }
    let arr: [u8; 8] = buf[*pos..end].try_into().ok()?;
    *pos = end;
    Some(f64::from_le_bytes(arr))
}

fn read_str(sl: &[u8]) -> String {
    String::from_utf8_lossy(sl).into_owned()
}

fn dec_avail_active(buf: &[u8]) -> bool {
    let mut act = false;
    let mut pos = 0;
    while pos < buf.len() {
        let Some((fn_num, wt)) = read_tag(buf, &mut pos) else {
            break;
        };
        if wt == 0 && fn_num == 2 {
            let Some(v) = read_varint(buf, &mut pos) else {
                break;
            };
            act = v != 0;
        } else if !skip_field(buf, &mut pos, wt) {
            break;
        }
    }
    act
}

fn dec_gauge_pct(buf: &[u8]) -> Option<f32> {
    let mut cur: Option<f32> = None;
    let mut saw_cur = false;
    let mut mx: Option<f32> = None;
    let mut pos = 0;
    while pos < buf.len() {
        let Some((fn_num, wt)) = read_tag(buf, &mut pos) else {
            break;
        };
        if wt == 5 && (fn_num == 1 || fn_num == 2) {
            let Some(v) = read_f32(buf, &mut pos) else {
                break;
            };
            if fn_num == 1 {
                saw_cur = true;
                cur = v.is_finite().then_some(v);
            } else {
                mx = v.is_finite().then_some(v);
            }
        } else if !skip_field(buf, &mut pos, wt) {
            break;
        }
    }
    // Proto3 omits cur == 0.0 when max > 0 (never coerce an explicit non-finite cur to 0.0).
    if !saw_cur && cur.is_none() && mx.is_some_and(|m| m > 0.0) {
        cur = Some(0.0);
    }
    let cur_v = cur?;
    if let Some(m) = mx {
        if m > 0.0 {
            let pct = cur_v / m * 100.0;
            return pct.is_finite().then(|| pct.clamp(0.0, 100.0));
        }
    }
    let scaled = if cur_v <= 1.05 { cur_v * 100.0 } else { cur_v };
    scaled.is_finite().then(|| scaled.clamp(0.0, 100.0))
}

fn dec_loc_name(buf: &[u8]) -> String {
    let mut lid = String::new();
    let mut disp = String::new();
    let mut pos = 0;
    while pos < buf.len() {
        let Some((fn_num, wt)) = read_tag(buf, &mut pos) else {
            break;
        };
        if wt == 2 && (fn_num == 1 || fn_num == 2) {
            let Some(sl) = read_bytes(buf, &mut pos) else {
                break;
            };
            let s = read_str(sl);
            if fn_num == 1 {
                lid = s;
            } else {
                disp = s;
            }
        } else if !skip_field(buf, &mut pos, wt) {
            break;
        }
    }
    if !disp.is_empty() {
        disp
    } else {
        lid
    }
}

fn dec_contract_details(buf: &[u8]) -> TelemetryContract {
    let mut c = TelemetryContract::default();
    let mut pos = 0;
    while pos < buf.len() {
        let Some((fn_num, wt)) = read_tag(buf, &mut pos) else {
            break;
        };
        if wt == 2 && matches!(fn_num, 1..=4) {
            let Some(sl) = read_bytes(buf, &mut pos) else {
                break;
            };
            match fn_num {
                1 => c.id = read_str(sl),
                2 => c.title = read_str(sl),
                3 => c.giver = read_str(sl),
                4 => {
                    let mut opos = 0;
                    let mut otxt = String::new();
                    while opos < sl.len() {
                        let Some((ofn, owt)) = read_tag(sl, &mut opos) else {
                            break;
                        };
                        if ofn == 1 && owt == 2 {
                            let Some(osl) = read_bytes(sl, &mut opos) else {
                                break;
                            };
                            otxt = read_str(osl).trim().to_string();
                        } else if !skip_field(sl, &mut opos, owt) {
                            break;
                        }
                    }
                    if !otxt.is_empty() {
                        if c.obj.is_empty() {
                            c.obj = otxt.clone();
                        }
                        c.objs.push(otxt);
                    }
                }
                _ => {}
            }
        } else if wt == 0 && matches!(fn_num, 5..=7) {
            let Some(v) = read_varint(buf, &mut pos) else {
                break;
            };
            match fn_num {
                5 => c.done = v as u32,
                6 => c.total = v as u32,
                7 => c.ends_ms = v as i64,
                _ => {}
            }
        } else if !skip_field(buf, &mut pos, wt) {
            break;
        }
    }
    c
}

/// Decodes an uncompressed `sc.game.telemetry.v1.TelemetryStreamResponse` protobuf payload.
pub fn decode_response_frame(buf: &[u8]) -> RawTelFrame {
    let mut f = RawTelFrame::default();
    let mut pos = 0;
    while pos < buf.len() {
        let Some((fn_num, wt)) = read_tag(buf, &mut pos) else {
            break;
        };
        if wt != 2 {
            if !skip_field(buf, &mut pos, wt) {
                break;
            }
            continue;
        }
        let Some(sl) = read_bytes(buf, &mut pos) else {
            break;
        };
        match fn_num {
            1 => {
                let mut p = 0;
                while p < sl.len() {
                    let Some((hfn, hwt)) = read_tag(sl, &mut p) else {
                        break;
                    };
                    if hfn == 1 && hwt == 0 {
                        let Some(seq) = read_varint(sl, &mut p) else {
                            break;
                        };
                        f.seq = seq;
                    } else if !skip_field(sl, &mut p, hwt) {
                        break;
                    }
                }
            }
            3 => decode_vehicle(sl, &mut f),
            4 => decode_weapons(sl, &mut f),
            6 => decode_actor(sl, &mut f),
            9 => decode_game(sl, &mut f),
            _ => {}
        }
    }
    f
}

fn decode_weapons(buf: &[u8], f: &mut RawTelFrame) {
    let mut pos = 0;
    while pos < buf.len() {
        let Some((fn_num, wt)) = read_tag(buf, &mut pos) else {
            break;
        };
        if fn_num == 5 && wt == 2 {
            let Some(sl) = read_bytes(buf, &mut pos) else {
                break;
            };
            let mut p = 0;
            let mut ct: i32 = 0;
            let mut amt: i32 = 0;
            while p < sl.len() {
                let Some((cfn, cwt)) = read_tag(sl, &mut p) else {
                    break;
                };
                if cwt == 0 && (cfn == 1 || cfn == 2) {
                    let Some(v) = read_varint(sl, &mut p) else {
                        break;
                    };
                    if cfn == 1 {
                        ct = v as i32;
                    } else {
                        amt = v as i32;
                    }
                } else if !skip_field(sl, &mut p, cwt) {
                    break;
                }
            }
            if ct == 1 {
                f.decoy = Some(amt);
            } else if ct == 2 {
                f.noise = Some(amt);
            }
        } else if !skip_field(buf, &mut pos, wt) {
            break;
        }
    }
}

fn decode_vehicle(buf: &[u8], f: &mut RawTelFrame) {
    let mut pos = 0;
    while pos < buf.len() {
        let Some((fn_num, wt)) = read_tag(buf, &mut pos) else {
            break;
        };
        if fn_num == 2 && wt == 2 {
            let Some(sl) = read_bytes(buf, &mut pos) else {
                break;
            };
            f.has_vehicle = true;
            f.health.get_or_insert(0.0);
            let mut p = 0;
            while p < sl.len() {
                let Some((sfn, swt)) = read_tag(sl, &mut p) else {
                    break;
                };
                if swt == 2 && (sfn == 1 || sfn == 2) {
                    let Some(sv) = read_bytes(sl, &mut p) else {
                        break;
                    };
                    let s = read_str(sv);
                    if sfn == 1 {
                        f.ship = s;
                    } else {
                        f.ship_class = s;
                    }
                } else if swt == 0 && sfn == 4 {
                    let Some(stv) = read_varint(sl, &mut p) else {
                        break;
                    };
                    f.ship_type = stv as i32;
                } else if swt == 2 && sfn == 6 {
                    let Some(sv) = read_bytes(sl, &mut p) else {
                        break;
                    };
                    let mut dp = 0;
                    while dp < sv.len() {
                        let Some((dfn, dwt)) = read_tag(sv, &mut dp) else {
                            break;
                        };
                        if dfn == 1 && dwt == 0 {
                            let Some(dv) = read_varint(sv, &mut dp) else {
                                break;
                            };
                            f.doors_open = Some(dv == 1);
                        } else if dfn == 2 && dwt == 0 {
                            let Some(lv) = read_varint(sv, &mut dp) else {
                                break;
                            };
                            f.doors_locked = Some(lv == 2);
                        } else if !skip_field(sv, &mut dp, dwt) {
                            break;
                        }
                    }
                } else if swt == 2 && sfn == 7 {
                    let Some(sv) = read_bytes(sl, &mut p) else {
                        break;
                    };
                    let mut ap = 0;
                    while ap < sv.len() {
                        let Some((afn, awt)) = read_tag(sv, &mut ap) else {
                            break;
                        };
                        if awt == 0 && matches!(afn, 8..=10) {
                            let Some(av) = read_varint(sv, &mut ap) else {
                                break;
                            };
                            match afn {
                                8 => f.ann_prox = av as i32,
                                9 => f.ann_hit = av as i32,
                                _ => f.ann_misl = av as i32,
                            }
                        } else if !skip_field(sv, &mut ap, awt) {
                            break;
                        }
                    }
                } else if swt == 2 && sfn == 8 {
                    let Some(sv) = read_bytes(sl, &mut p) else {
                        break;
                    };
                    f.is_landed.get_or_insert(false);
                    decode_flight(sv, f);
                } else if swt == 2 && sfn == 9 {
                    let Some(sv) = read_bytes(sl, &mut p) else {
                        break;
                    };
                    // SC 5.0 VehiclePowerState: uint32 pips (2=thrusters, 3=weapons, 8=shield_emitter, 9=shield_gen).
                    // Proto3 omits 0-pip fields, so default all three subsystems to false on presence.
                    f.engines_on = Some(false);
                    f.weapons_on = Some(false);
                    f.shields_on = Some(false);
                    let mut pp = 0;
                    while pp < sv.len() {
                        let Some((pfn, pwt)) = read_tag(sv, &mut pp) else {
                            break;
                        };
                        if pwt == 0 {
                            let Some(pv) = read_varint(sv, &mut pp) else {
                                break;
                            };
                            if pfn == 2 {
                                f.engines_on = Some(pv != 0);
                            } else if pfn == 3 {
                                f.weapons_on = Some(pv != 0);
                            } else if (pfn == 8 || pfn == 9) && pv != 0 {
                                f.shields_on = Some(true);
                            }
                        } else if pwt == 2 {
                            let Some(ev) = read_bytes(sv, &mut pp) else {
                                break;
                            };
                            if pfn == 2 {
                                f.engines_on = Some(dec_avail_active(ev));
                            } else if pfn == 3 {
                                f.shields_on = Some(dec_avail_active(ev));
                            } else if pfn == 4 {
                                f.weapons_on = Some(dec_avail_active(ev));
                            }
                        } else if !skip_field(sv, &mut pp, pwt) {
                            break;
                        }
                    }
                } else if swt == 2 && sfn == 10 {
                    let Some(sv) = read_bytes(sl, &mut p) else {
                        break;
                    };
                    f.shield.get_or_insert(0.0);
                    let mut sp = 0;
                    while sp < sv.len() {
                        let Some((shfn, shwt)) = read_tag(sv, &mut sp) else {
                            break;
                        };
                        if shfn == 1 && shwt == 5 {
                            let Some(v) = read_f32(sv, &mut sp) else {
                                break;
                            };
                            f.shield = v.is_finite().then(|| v.clamp(0.0, 1.0));
                        } else if shfn == 2 && shwt == 5 {
                            let Some(v) = read_f32(sv, &mut sp) else {
                                break;
                            };
                            if v.is_finite() {
                                f.shield_faces.push(v.clamp(0.0, 1.0));
                            }
                        } else if shfn == 2 && shwt == 2 {
                            let Some(fsl) = read_bytes(sv, &mut sp) else {
                                break;
                            };
                            let mut fp = 0;
                            while fp + 4 <= fsl.len() {
                                if let Some(v) = read_f32(fsl, &mut fp) {
                                    if v.is_finite() {
                                        f.shield_faces.push(v.clamp(0.0, 1.0));
                                    }
                                }
                            }
                        } else if !skip_field(sv, &mut sp, shwt) {
                            break;
                        }
                    }
                } else if swt == 5 && sfn == 11 {
                    let Some(v) = read_f32(sl, &mut p) else {
                        break;
                    };
                    f.health = v.is_finite().then(|| v.clamp(0.0, 1.0));
                } else if swt == 2 && sfn == 12 {
                    let Some(sv) = read_bytes(sl, &mut p) else {
                        break;
                    };
                    let mut mp = 0;
                    while mp < sv.len() {
                        let Some((mfn, mwt)) = read_tag(sv, &mut mp) else {
                            break;
                        };
                        if mfn == 1 && mwt == 0 {
                            let Some(mv) = read_varint(sv, &mut mp) else {
                                break;
                            };
                            f.master_mode = mv as i32;
                        } else if !skip_field(sv, &mut mp, mwt) {
                            break;
                        }
                    }
                } else if swt == 2 && sfn == 13 {
                    let Some(sv) = read_bytes(sl, &mut p) else {
                        break;
                    };
                    decode_quantum(sv, f);
                } else if !skip_field(sl, &mut p, swt) {
                    break;
                }
            }
        } else if !skip_field(buf, &mut pos, wt) {
            break;
        }
    }
}

fn decode_flight(buf: &[u8], f: &mut RawTelFrame) {
    let mut pos = 0;
    while pos < buf.len() {
        let Some((fn_num, wt)) = read_tag(buf, &mut pos) else {
            break;
        };
        if wt != 2 {
            if !skip_field(buf, &mut pos, wt) {
                break;
            }
            continue;
        }
        let Some(sl) = read_bytes(buf, &mut pos) else {
            break;
        };
        match fn_num {
            1 => {
                f.is_landed.get_or_insert(false);
                let mut p = 0;
                while p < sl.len() {
                    let Some((sfn, swt)) = read_tag(sl, &mut p) else {
                        break;
                    };
                    if sfn == 1 && swt == 0 {
                        let Some(v) = read_varint(sl, &mut p) else {
                            break;
                        };
                        f.is_landed = Some(v != 0);
                    } else if sfn == 2 && swt == 0 {
                        let Some(gv) = read_varint(sl, &mut p) else {
                            break;
                        };
                        f.gear_state = gv as i32;
                    } else if sfn == 3 && swt == 0 {
                        let Some(vv) = read_varint(sl, &mut p) else {
                            break;
                        };
                        if vv != 0 {
                            f.vtol = Some(vv == 2 || vv == 3);
                        }
                    } else if !skip_field(sl, &mut p, swt) {
                        break;
                    }
                }
            }
            2 => {
                let mut p = 0;
                while p < sl.len() {
                    let Some((sfn, swt)) = read_tag(sl, &mut p) else {
                        break;
                    };
                    if sfn == 5 && swt == 2 {
                        let Some(cv) = read_bytes(sl, &mut p) else {
                            break;
                        };
                        f.cruise = Some(dec_avail_active(cv));
                    } else if !skip_field(sl, &mut p, swt) {
                        break;
                    }
                }
            }
            3 => {
                f.speed_ms.get_or_insert(0.0);
                f.h2_fuel.get_or_insert(0.0);
                f.qt_fuel.get_or_insert(0.0);
                // Leave alt_m as None when proto3 omits field 6 (deep space), matching radar_alt_m.
                let mut p = 0;
                while p < sl.len() {
                    let Some((ifn, iwt)) = read_tag(sl, &mut p) else {
                        break;
                    };
                    if iwt == 5 {
                        let Some(fv) = read_f32(sl, &mut p) else {
                            break;
                        };
                        match ifn {
                            1 => f.speed_ms = fv.is_finite().then(|| fv.max(0.0)),
                            2 => f.h2_fuel = fv.is_finite().then(|| fv.clamp(0.0, 1.0)),
                            3 => f.qt_fuel = fv.is_finite().then(|| fv.clamp(0.0, 1.0)),
                            6 => f.alt_m = fv.is_finite().then_some(fv),
                            7 => f.radar_alt_m = fv.is_finite().then_some(fv),
                            9 => f.atmo = if fv.is_finite() { fv.max(0.0) } else { 0.0 },
                            _ => {}
                        }
                    } else if ifn == 5 && iwt == 2 {
                        let Some(bsl) = read_bytes(sl, &mut p) else {
                            break;
                        };
                        // Proto3 omits boost_pct == 0.0 inside an otherwise present boost message.
                        f.boost_pct.get_or_insert(0.0);
                        let mut bp = 0;
                        while bp < bsl.len() {
                            let Some((bfn, bwt)) = read_tag(bsl, &mut bp) else {
                                break;
                            };
                            if bfn == 3 && bwt == 5 {
                                let Some(bv) = read_f32(bsl, &mut bp) else {
                                    break;
                                };
                                f.boost_pct = bv.is_finite().then(|| {
                                    let scaled = if bv <= 1.05 { bv * 100.0 } else { bv };
                                    scaled.clamp(0.0, 100.0)
                                });
                            } else if !skip_field(bsl, &mut bp, bwt) {
                                break;
                            }
                        }
                    } else if !skip_field(sl, &mut p, iwt) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
}

fn decode_quantum(buf: &[u8], f: &mut RawTelFrame) {
    let mut pos = 0;
    while pos < buf.len() {
        let Some((fn_num, wt)) = read_tag(buf, &mut pos) else {
            break;
        };
        if fn_num == 1 && wt == 0 {
            let Some(v) = read_varint(buf, &mut pos) else {
                break;
            };
            f.qt_state = v as i32;
        } else if fn_num == 2 && wt == 5 {
            let Some(v) = read_f32(buf, &mut pos) else {
                break;
            };
            f.qt_spool = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        } else if fn_num == 3 && wt == 5 {
            let Some(v) = read_f32(buf, &mut pos) else {
                break;
            };
            f.qt_calib = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        } else if fn_num == 4 && wt == 2 {
            let Some(sl) = read_bytes(buf, &mut pos) else {
                break;
            };
            f.qt_dest = dec_loc_name(sl);
        } else if fn_num == 5 && wt == 5 {
            let Some(v) = read_f32(buf, &mut pos) else {
                break;
            };
            f.qt_eta = v.is_finite().then(|| v.max(0.0));
        } else if fn_num == 6 && wt == 1 {
            let Some(v) = read_f64(buf, &mut pos) else {
                break;
            };
            f.qt_dist_m = v.is_finite().then(|| v.max(0.0));
        } else if !skip_field(buf, &mut pos, wt) {
            break;
        }
    }
}

fn decode_actor(buf: &[u8], f: &mut RawTelFrame) {
    let mut pos = 0;
    while pos < buf.len() {
        let Some((fn_num, wt)) = read_tag(buf, &mut pos) else {
            break;
        };
        if fn_num == 1 && wt == 2 {
            let Some(vsl) = read_bytes(buf, &mut pos) else {
                break;
            };
            let mut vp = 0;
            while vp < vsl.len() {
                let Some((vfn, vwt)) = read_tag(vsl, &mut vp) else {
                    break;
                };
                if vfn == 2 && vwt == 2 {
                    let Some(osl) = read_bytes(vsl, &mut vp) else {
                        break;
                    };
                    f.o2_pct = dec_gauge_pct(osl);
                } else if vfn == 7 && vwt == 5 {
                    let Some(v) = read_f32(vsl, &mut vp) else {
                        break;
                    };
                    f.grav = v.is_finite().then_some(v);
                } else if !skip_field(vsl, &mut vp, vwt) {
                    break;
                }
            }
        } else if fn_num == 2 && wt == 2 {
            let Some(sl) = read_bytes(buf, &mut pos) else {
                break;
            };
            f.has_actor = true;
            // Proto3 omits field 4 when zero on spawn/loading frames; leave `uec` as None unless sent.
            let mut p = 0;
            while p < sl.len() {
                let Some((sfn, swt)) = read_tag(sl, &mut p) else {
                    break;
                };
                if swt == 0 {
                    let Some(v) = read_varint(sl, &mut p) else {
                        break;
                    };
                    match sfn {
                        1 => f.locomotion = v as i32,
                        2 => f.crew_role = v as i32,
                        4 => f.uec = Some(v as i64),
                        5 => f.op_mode = v as i32,
                        8 => f.crime_stat = v as i32,
                        _ => {}
                    }
                } else if swt == 2 && sfn == 6 {
                    let Some(lsl) = read_bytes(sl, &mut p) else {
                        break;
                    };
                    let mut lp = 0;
                    while lp < lsl.len() {
                        let Some((lfn, lwt)) = read_tag(lsl, &mut lp) else {
                            break;
                        };
                        if lfn == 1 && lwt == 2 {
                            let Some(nsl) = read_bytes(lsl, &mut lp) else {
                                break;
                            };
                            let nm = dec_loc_name(nsl);
                            if !nm.is_empty() {
                                f.loc_path.push(nm);
                            }
                        } else if lfn == 2 && lwt == 2 {
                            let Some(jsl) = read_bytes(lsl, &mut lp) else {
                                break;
                            };
                            f.jurisdiction = dec_loc_name(jsl);
                        } else if lfn == 3 && lwt == 0 {
                            let Some(av) = read_varint(lsl, &mut lp) else {
                                break;
                            };
                            f.armistice = av != 0;
                        } else if !skip_field(lsl, &mut lp, lwt) {
                            break;
                        }
                    }
                } else if swt == 2 && sfn == 7 {
                    let Some(csl) = read_bytes(sl, &mut p) else {
                        break;
                    };
                    f.has_contract = true;
                    let mut cp = 0;
                    while cp < csl.len() {
                        let Some((cfn, cwt)) = read_tag(csl, &mut cp) else {
                            break;
                        };
                        if cfn == 1 && cwt == 0 {
                            let Some(cv) = read_varint(csl, &mut cp) else {
                                break;
                            };
                            f.contract_rev = cv as u32;
                        } else if cfn == 2 && cwt == 2 {
                            let Some(dsl) = read_bytes(csl, &mut cp) else {
                                break;
                            };
                            f.contract_details = Some(dec_contract_details(dsl));
                        } else if !skip_field(csl, &mut cp, cwt) {
                            break;
                        }
                    }
                } else if !skip_field(sl, &mut p, swt) {
                    break;
                }
            }
        } else if fn_num == 3 && wt == 2 {
            let Some(esl) = read_bytes(buf, &mut pos) else {
                break;
            };
            let mut breath = false;
            let mut saw_temp = false;
            let mut ep = 0;
            while ep < esl.len() {
                let Some((efn, ewt)) = read_tag(esl, &mut ep) else {
                    break;
                };
                if efn == 1 && ewt == 5 {
                    let Some(v) = read_f32(esl, &mut ep) else {
                        break;
                    };
                    saw_temp = true;
                    f.ext_temp = v.is_finite().then_some(v);
                } else if efn == 2 && ewt == 5 {
                    let Some(v) = read_f32(esl, &mut ep) else {
                        break;
                    };
                    f.rad_rate = v.is_finite().then_some(v);
                } else if efn == 3 && ewt == 0 {
                    let Some(bv) = read_varint(esl, &mut ep) else {
                        break;
                    };
                    breath = bv != 0;
                } else if !skip_field(esl, &mut ep, ewt) {
                    break;
                }
            }
            if !saw_temp {
                f.ext_temp.get_or_insert(0.0);
            }
            // Suppress uninitialized -273 C space/menu readings as Breathable=None unless explicitly true.
            if breath || f.ext_temp.is_some_and(|t| t > -265.0) {
                f.breathable = Some(breath);
            }
        } else if !skip_field(buf, &mut pos, wt) {
            break;
        }
    }
}

fn decode_game(buf: &[u8], f: &mut RawTelFrame) {
    let mut pos = 0;
    while pos < buf.len() {
        let Some((fn_num, wt)) = read_tag(buf, &mut pos) else {
            break;
        };
        if wt == 0 && (fn_num == 1 || fn_num == 2) {
            let Some(v) = read_varint(buf, &mut pos) else {
                break;
            };
            if fn_num == 1 {
                f.game_state = v as i32;
            } else {
                f.menu_open = v != 0;
            }
        } else if fn_num == 5 && wt == 2 {
            let Some(dsl) = read_bytes(buf, &mut pos) else {
                break;
            };
            f.has_debug = true;
            let mut dp = 0;
            while dp < dsl.len() {
                let Some((dfn, dwt)) = read_tag(dsl, &mut dp) else {
                    break;
                };
                if dfn == 7 && dwt == 2 {
                    let Some(nsl) = read_bytes(dsl, &mut dp) else {
                        break;
                    };
                    if !nsl.is_empty() {
                        f.loss_pct.get_or_insert(0.0);
                    }
                    let mut np = 0;
                    while np < nsl.len() {
                        let Some((nfn, nwt)) = read_tag(nsl, &mut np) else {
                            break;
                        };
                        if nfn == 1 && nwt == 5 {
                            let Some(v) = read_f32(nsl, &mut np) else {
                                break;
                            };
                            f.ping_ms = v.is_finite().then_some(v);
                        } else if nfn == 2 && nwt == 5 {
                            let Some(v) = read_f32(nsl, &mut np) else {
                                break;
                            };
                            f.loss_pct = v.is_finite().then_some(v);
                        } else if !skip_field(nsl, &mut np, nwt) {
                            break;
                        }
                    }
                } else if dfn == 8 && dwt == 2 {
                    let Some(svsl) = read_bytes(dsl, &mut dp) else {
                        break;
                    };
                    // Even an empty ServerStats submessage represents 0 FPS / 0 hitches (0-FPS outage).
                    f.server_fps.get_or_insert(0.0);
                    f.server_hitches.get_or_insert(0);
                    let mut svp = 0;
                    while svp < svsl.len() {
                        let Some((svfn, svwt)) = read_tag(svsl, &mut svp) else {
                            break;
                        };
                        if svfn == 1 && svwt == 5 {
                            let Some(v) = read_f32(svsl, &mut svp) else {
                                break;
                            };
                            f.server_fps = v.is_finite().then_some(v);
                        } else if svfn == 4 && svwt == 0 {
                            let Some(hv) = read_varint(svsl, &mut svp) else {
                                break;
                            };
                            f.server_hitches = Some(hv);
                        } else if !skip_field(svsl, &mut svp, svwt) {
                            break;
                        }
                    }
                } else if dfn == 11 && dwt == 2 {
                    let Some(shsl) = read_bytes(dsl, &mut dp) else {
                        break;
                    };
                    f.shard_name = read_str(shsl);
                } else if !skip_field(dsl, &mut dp, dwt) {
                    break;
                }
            }
        } else if !skip_field(buf, &mut pos, wt) {
            break;
        }
    }
}

/// Computes flight phase (`"loading"`, `"ground"`, `"mining"`, `"salvage"`, `"qt"`, `"atmo"`, `"orbit"`)
/// with Schmitt hysteresis at the 25 km / 28 km atmosphere boundary.
pub fn compute_phase(f: &RawTelFrame, prev_phase: &str) -> &'static str {
    if f.game_state != 3 {
        return "loading";
    }
    let seated = f.has_vehicle && f.locomotion == 3;
    if !seated {
        return "ground";
    }
    let ground_veh = matches!(f.ship_type, 2..=4);
    if f.op_mode == 7 && (f.is_landed != Some(true) || ground_veh) {
        return "mining";
    }
    if f.op_mode == 11 && f.is_landed != Some(true) {
        return "salvage";
    }
    if ground_veh || f.is_landed == Some(true) {
        return "ground";
    }
    if matches!(f.qt_state, 3 | 4) {
        return "qt";
    }
    let speed_ms = f.speed_ms.unwrap_or(0.0);
    let (in_atmo, low_planet) = if prev_phase == "atmo" {
        (
            f.atmo > 0.0005,
            f.alt_m.is_some_and(|a| {
                a.is_finite() && a < 28_000.0 && (a != 0.0 || f.radar_alt_m.is_some())
            }) && f.radar_alt_m.is_none_or(|r| r.is_finite() && r < 17_000.0),
        )
    } else {
        (
            f.atmo > 0.002,
            f.alt_m.is_some_and(|a| {
                a.is_finite() && a < 25_000.0 && (a != 0.0 || f.radar_alt_m.is_some())
            }) && f.radar_alt_m.is_none_or(|r| r.is_finite() && r < 15_000.0),
        )
    };
    let near_station = f.armistice && speed_ms < 95.0 && f.alt_m.is_none_or(|a| a < 8_000.0);
    if in_atmo || low_planet || near_station {
        "atmo"
    } else {
        "orbit"
    }
}

/// Stateful stream frame decoder maintaining CIG `ContractLatch`, session UEC baseline,
/// flight-phase hysteresis, and `ServerHealthTracker`.
#[derive(Clone, Default)]
pub struct TelemetryDecoder {
    session_start_uec: Option<i64>,
    last_shard: String,
    contract_rev: Option<u32>,
    contract_det: Option<TelemetryContract>,
    prev_phase: String,
    srv_health: ServerHealthTracker,
}

impl std::fmt::Debug for TelemetryDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            session_start_uec,
            last_shard,
            contract_rev,
            contract_det,
            prev_phase,
            srv_health,
        } = self;
        let start_uec_redacted: Option<&str> = session_start_uec.map(|_| "<redacted>");
        f.debug_struct("TelemetryDecoder")
            .field("session_start_uec", &start_uec_redacted)
            .field("last_shard", last_shard)
            .field("contract_rev", contract_rev)
            .field("contract_det", contract_det)
            .field("prev_phase", prev_phase)
            .field("srv_health", srv_health)
            .finish()
    }
}

impl TelemetryDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resets per-stream latch state and session UEC baseline on disconnect/reconnect
    /// so restarting Star Citizen or switching LIVE/PTU never compares different wallets.
    pub fn reset_session(&mut self) {
        self.session_start_uec = None;
        self.last_shard.clear();
        self.contract_rev = None;
        self.contract_det = None;
        self.prev_phase.clear();
        self.srv_health.reset();
    }

    /// Resets all decoder state including session UEC baseline (e.g. when disabled).
    pub fn reset_all(&mut self) {
        self.reset_session();
    }

    pub fn apply_frame(&mut self, bytes: &[u8], now_ms: u64) -> TelemetryState {
        let raw = decode_response_frame(bytes);
        self.absorb_frame(raw, now_ms)
    }

    pub fn absorb_frame(&mut self, mut f: RawTelFrame, now_ms: u64) -> TelemetryState {
        // CIG ContractLatch: details are sent once per revision; retain until untracked.
        if !f.has_actor || !f.has_contract {
            self.contract_rev = None;
            self.contract_det = None;
        } else if let Some(mut det) = f.contract_details.take() {
            det.rev = f.contract_rev;
            self.contract_rev = Some(f.contract_rev);
            self.contract_det = Some(det);
        } else if self.contract_rev != Some(f.contract_rev) {
            self.contract_rev = Some(f.contract_rev);
            self.contract_det = None;
        }

        let in_game = f.game_state == 3;
        if !in_game {
            self.session_start_uec = None;
            self.last_shard.clear();
            self.srv_health.reset();
            self.contract_rev = None;
            self.contract_det = None;
        } else {
            let cur_shard = f.shard_name.trim();
            if !cur_shard.is_empty() {
                if !self.last_shard.is_empty() && self.last_shard != cur_shard {
                    self.session_start_uec = None;
                }
                if self.last_shard != cur_shard {
                    self.last_shard.clear();
                    self.last_shard.push_str(cur_shard);
                }
            }
            if !f.menu_open && self.session_start_uec.is_none() {
                if let Some(u) = f.uec.filter(|&u| u > 0) {
                    self.session_start_uec = Some(u);
                }
            }
        }

        let qt_name = match f.qt_state {
            2 => "idle",
            3 => "aligning",
            4 => "traveling",
            5 => "cooldown",
            _ => "off",
        };
        let mm_name = match f.master_mode {
            1 => "NAV",
            2 => "SCM",
            3 => "STEALTH",
            _ => "",
        };

        // Skip health tracking outside active gameplay so menu/loading frames do not poison hysteresis.
        let srv_tier = if in_game {
            let fps_arg = if f.has_debug { f.server_fps } else { None };
            self.srv_health.update(
                fps_arg,
                f.server_hitches,
                f.loss_pct,
                &f.shard_name,
                qt_name,
                now_ms,
            )
        } else {
            String::new()
        };

        let phase = compute_phase(&f, &self.prev_phase);
        self.prev_phase.clear();
        self.prev_phase.push_str(phase);

        // Real combat requires active hit or missile warning (op_mode 3/4/5 is normal SCM flight in SC 5.0).
        let in_combat = f.ann_hit >= 3 || f.ann_misl >= 3;
        let seated = f.has_vehicle && f.locomotion == 3;
        let is_pilot = seated && matches!(f.crew_role, 0 | 1);
        let speed_ms = f.speed_ms.unwrap_or(0.0);
        let (loc_path, loc, system) = if in_game {
            let loc = f.loc_path.last().cloned().unwrap_or_default();
            let system = infer_system(&f.loc_path, &f.jurisdiction);
            (f.loc_path, loc, system)
        } else {
            (Vec::new(), String::new(), String::new())
        };

        let session_profit = match (f.uec.filter(|&u| u > 0), self.session_start_uec) {
            (Some(u), Some(s)) if in_game => Some(u.saturating_sub(s)),
            _ => None,
        };

        TelemetryState {
            seq: f.seq,
            in_game,
            in_menu: f.menu_open,
            in_combat,
            in_ship: seated,
            crew_role: f.crew_role,
            is_pilot,
            phase: phase.to_string(),
            in_atmo: seated && f.atmo > 0.002,
            ship: f.ship,
            ship_class: f.ship_class,
            system,
            loc,
            loc_path,
            armistice: f.armistice,
            landed: f.is_landed,
            doors_open: f.doors_open,
            doors_locked: f.doors_locked,
            gear: f.gear_state,
            vtol: f.vtol,
            cruise: f.cruise,
            engines_on: f.engines_on,
            shields_on: f.shields_on,
            weapons_on: f.weapons_on,
            master_mode: mm_name.to_string(),
            prox_warn: f.ann_prox >= 3,
            hit: f.ann_hit >= 3,
            misl: f.ann_misl >= 3,
            speed_ms: seated.then_some(speed_ms),
            alt_m: if seated { f.alt_m } else { None },
            radar_alt_m: if seated { f.radar_alt_m } else { None },
            atmo: if seated { f.atmo } else { 0.0 },
            h2_pct: f.h2_fuel.map(|v| safe_i32(f64::from(v) * 100.0)),
            qt_pct: f.qt_fuel.map(|v| safe_i32(f64::from(v) * 100.0)),
            boost_pct: f.boost_pct.map(|v| safe_i32(f64::from(v))),
            decoy: f.decoy,
            noise: f.noise,
            health_pct: f.health.map(|v| safe_i32(f64::from(v) * 100.0)),
            shield_pct: f.shield.map(|v| safe_i32(f64::from(v) * 100.0)),
            shield_faces: f
                .shield_faces
                .iter()
                .take(4)
                .map(|&v| safe_i32(f64::from(v) * 100.0))
                .collect(),
            o2_pct: f.o2_pct.map(|v| safe_i32(f64::from(v))),
            grav: f.grav.map(|v| round_f32(v, 2)),
            ext_temp: f.ext_temp.map(|v| safe_i32(f64::from(v))),
            rad_rate: f.rad_rate.map(|v| round_f32(v, 2)),
            breathable: f.breathable,
            server_fps: f.server_fps.map(|v| round_f32(v, 1)),
            server_health: srv_tier,
            ping_ms: f.ping_ms.map(|v| safe_i32(f64::from(v))),
            loss_pct: f.loss_pct.map(|v| round_f32(v, 1)),
            shard: f.shard_name,
            has_debug: f.has_debug,
            qt_state: qt_name.to_string(),
            qt_spool: f.qt_spool,
            qt_calib: f.qt_calib,
            qt_dest: f.qt_dest,
            qt_eta: f.qt_eta,
            qt_dist_m: f.qt_dist_m,
            crime_stat: f.crime_stat,
            uec: f.uec,
            session_profit,
            contract: self.contract_det.clone(),
        }
    }
}

/// Decompresses a single gRPC frame payload while enforcing a 1 MiB compressed cap
/// and a strict 2 MiB decompressed cap against gzip bombs.
pub fn decompress_grpc_message(comp: u8, payload: &[u8]) -> Result<Vec<u8>, String> {
    if payload.len() > MAX_GRPC_COMPRESSED {
        return Err(format!(
            "gRPC frame exceeds {} byte compressed cap",
            MAX_GRPC_COMPRESSED
        ));
    }
    match comp {
        0 => Ok(payload.to_vec()),
        1 => {
            let mut gz = GzDecoder::new(payload);
            let mut dst = Vec::new();
            let mut tmp = [0u8; 4096];
            loop {
                let n = gz
                    .read(&mut tmp)
                    .map_err(|e| format!("gzip decode error: {e}"))?;
                if n == 0 {
                    break;
                }
                if dst.len().saturating_add(n) > MAX_GRPC_DECOMPRESSED {
                    return Err(format!(
                        "gzip frame exceeds {} byte decompressed cap",
                        MAX_GRPC_DECOMPRESSED
                    ));
                }
                dst.extend_from_slice(&tmp[..n]);
            }
            Ok(dst)
        }
        _ => Err(format!("unsupported gRPC compression flag: {comp}")),
    }
}

/// Builds the strictly opted-in website RAM-relay JSON payload.
/// Never leaks passphrase, menu/combat flags, hull/shield/weapon status, crime stat, or actor vitals.
/// Includes `uec` ONLY when `cfg.tel_sync_budget` is explicitly enabled.
pub fn build_sync_payload(tel: &TelemetryState, cfg: &crate::Config, ver: &str) -> Option<Value> {
    // Pause-menu frames must not keep refreshing server RAM telemetry.
    if !tel.in_game || tel.in_menu {
        return None;
    }
    if !cfg.tel_sync_ship
        && !cfg.tel_sync_loc
        && !cfg.tel_sync_session
        && !cfg.tel_sync_contract
        && !cfg.tel_sync_budget
    {
        return None;
    }

    let mut o = Map::new();
    o.insert(
        "speedUnit".into(),
        Value::String(if cfg.tel_speed_unit == "ms" {
            "ms".into()
        } else {
            "kmh".into()
        }),
    );
    let mut any = false;

    if cfg.tel_sync_ship && !tel.ship.is_empty() {
        o.insert("ship".into(), Value::String(tel.ship.clone()));
        o.insert("shipClass".into(), Value::String(tel.ship_class.clone()));
        any = true;
    }

    if cfg.tel_sync_loc {
        o.insert("phase".into(), Value::String(tel.phase.clone()));
        o.insert("qtState".into(), Value::String(tel.qt_state.clone()));
        if !tel.system.is_empty() {
            o.insert("system".into(), Value::String(tel.system.clone()));
        }
        if !tel.loc.is_empty() {
            o.insert("loc".into(), Value::String(tel.loc.clone()));
        }
        if !tel.loc_path.is_empty() {
            let lp: Vec<Value> = tel
                .loc_path
                .iter()
                .take(6)
                .map(|p| Value::String(p.clone()))
                .collect();
            o.insert("locPath".into(), Value::Array(lp));
        }
        o.insert("armistice".into(), Value::Bool(tel.armistice));
        o.insert("landed".into(), tel.landed.map_or(Value::Null, Value::Bool));
        o.insert(
            "doorsOpen".into(),
            tel.doors_open.map_or(Value::Null, Value::Bool),
        );
        if let Some(dl) = tel.doors_locked {
            o.insert("doorsLocked".into(), Value::Bool(dl));
        }
        if (1..=4).contains(&tel.gear) {
            let g = match tel.gear {
                1 => "retracted",
                2 => "deploying",
                3 => "deployed",
                _ => "retracting",
            };
            o.insert("gear".into(), Value::String(g.into()));
        }
        if let Some(v) = tel.vtol {
            o.insert("vtol".into(), Value::Bool(v));
        }
        if !tel.master_mode.is_empty() {
            o.insert(
                "masterMode".into(),
                Value::String(tel.master_mode.to_ascii_lowercase()),
            );
        }
        if let Some(c) = tel.cruise {
            o.insert("cruise".into(), Value::Bool(c));
        }
        if let Some(e) = tel.engines_on {
            o.insert("enginesOn".into(), Value::Bool(e));
        }
        if tel.prox_warn {
            o.insert("proxWarn".into(), Value::Bool(true));
        }
        if let Some(fps) = tel.server_fps.filter(|v| v.is_finite()) {
            o.insert(
                "serverFps".into(),
                serde_json::json!(round_f64(f64::from(fps), 1)),
            );
        }
        if !tel.server_health.is_empty() {
            let mapped = match tel.server_health.as_str() {
                "green" => "ok",
                "amber" => "warn",
                "red" => "bad",
                other => other,
            };
            o.insert("serverHealth".into(), Value::String(mapped.into()));
        }
        if let Some(ping) = tel.ping_ms {
            o.insert("pingMs".into(), Value::from(ping));
        }
        if let Some(loss) = tel.loss_pct.filter(|v| v.is_finite()) {
            o.insert(
                "lossPct".into(),
                serde_json::json!(round_f64(f64::from(loss), 1)),
            );
        }
        if !tel.shard.is_empty() {
            o.insert("shard".into(), Value::String(tel.shard.clone()));
        }
        if let Some(spd) = tel.speed_ms.filter(|v| v.is_finite()) {
            o.insert("speedMs".into(), Value::from(safe_i32(f64::from(spd))));
        }
        if let Some(alt) = tel.alt_m.filter(|v| v.is_finite()) {
            o.insert("altM".into(), Value::from(safe_i32(f64::from(alt))));
        }
        if let Some(h2) = tel.h2_pct {
            o.insert("h2Pct".into(), Value::from(h2));
        }
        if let Some(qt) = tel.qt_pct {
            o.insert("qtPct".into(), Value::from(qt));
        }
        if !tel.qt_dest.is_empty() {
            o.insert("qtDest".into(), Value::String(tel.qt_dest.clone()));
        }
        if let Some(eta) = tel.qt_eta.filter(|v| v.is_finite()) {
            o.insert("qtEta".into(), Value::from(safe_i32(f64::from(eta))));
        }
        if let Some(dist) = tel.qt_dist_m.filter(|v| v.is_finite()) {
            o.insert("qtDistM".into(), Value::from(safe_i64(dist)));
        }
        any = true;
    }

    if cfg.tel_sync_session {
        if let Some(profit) = tel.session_profit {
            o.insert("sessionProfit".into(), Value::from(profit));
            any = true;
        }
    }

    if cfg.tel_sync_budget {
        if let Some(uec) = tel.uec {
            o.insert("uec".into(), Value::from(uec));
            any = true;
        }
    }

    if cfg.tel_sync_contract {
        if let Some(ref c) = tel.contract {
            let mut co = Map::new();
            co.insert("id".into(), Value::String(c.id.clone()));
            co.insert("rev".into(), Value::from(c.rev));
            co.insert("title".into(), Value::String(c.title.clone()));
            co.insert("giver".into(), Value::String(c.giver.clone()));
            co.insert("obj".into(), Value::String(c.obj.clone()));
            co.insert("done".into(), Value::from(c.done));
            co.insert("total".into(), Value::from(c.total));
            if c.ends_ms != 0 {
                co.insert("endsMs".into(), Value::from(c.ends_ms));
            }
            o.insert("contract".into(), Value::Object(co));
            any = true;
        }
    }

    if !any {
        return None;
    }
    if !ver.is_empty() {
        o.insert("ver".into(), Value::String(ver.to_string()));
    }
    Some(Value::Object(o))
}

fn round_f64(v: f64, decimals: i32) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    let factor = 10_f64.powi(decimals);
    (v * factor).round() / factor
}

fn round_f32(v: f32, decimals: i32) -> f32 {
    round_f64(f64::from(v), decimals) as f32
}

fn safe_i32(v: f64) -> i32 {
    if !v.is_finite() {
        return 0;
    }
    v.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

fn safe_i64(v: f64) -> i64 {
    if !v.is_finite() {
        return 0;
    }
    v.round().clamp(-9_000_000_000_000_000_000.0, 9_000_000_000_000_000_000.0) as i64
}

// ---- 3-step Telemetry Doctor ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetryDiagLine {
    pub ok: bool,
    pub warn: bool,
    pub text: String,
}

#[cfg(unix)]
fn is_sc_proc_match(comm: &str, cmdline: &str) -> bool {
    comm.trim().eq_ignore_ascii_case("starcitizen.exe")
        || cmdline.to_ascii_lowercase().contains("starcitizen.exe")
}

fn detect_sc_process_sync() -> bool {
    #[cfg(unix)]
    {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return false;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(pid) = name.to_str() else {
                continue;
            };
            if !pid.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let base = entry.path();
            let mut comm_s = String::new();
            if let Ok(mut f) = std::fs::File::open(base.join("comm")) {
                let mut buf = [0u8; 64];
                if let Ok(n) = f.read(&mut buf) {
                    comm_s = String::from_utf8_lossy(&buf[..n]).into_owned();
                }
            }
            if is_sc_proc_match(&comm_s, "") {
                return true;
            }
            if let Ok(mut f) = std::fs::File::open(base.join("cmdline")) {
                let mut buf = [0u8; 4096];
                if let Ok(n) = f.read(&mut buf) {
                    let cmd_s = String::from_utf8_lossy(&buf[..n]);
                    if is_sc_proc_match("", &cmd_s) {
                        return true;
                    }
                }
            }
        }
        false
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::path::PathBuf;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let tasklist = std::env::var_os("SystemRoot")
            .map(|root| PathBuf::from(root).join("System32").join("tasklist.exe"))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| PathBuf::from("tasklist"));
        let out = std::process::Command::new(tasklist)
            .args(["/FI", "IMAGENAME eq StarCitizen.exe", "/NH"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        match out {
            Ok(o) => String::from_utf8_lossy(&o.stdout)
                .to_ascii_lowercase()
                .contains("starcitizen.exe"),
            Err(_) => false,
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

/// Runs the 3-step Telemetry Doctor: (1) Star Citizen process + install channel,
/// (2) loopback TCP reachability with 1.5 s timeout, (3) passphrase validation.
pub async fn diagnose_telemetry(
    addr: &str,
    pass: &str,
    lang: crate::Lang,
) -> Vec<TelemetryDiagLine> {
    diagnose_telemetry_with_context(addr, pass, lang, None, "").await
}

/// Context-aware Telemetry Doctor using live client status and configured `Game.log` path.
pub async fn diagnose_telemetry_with_context(
    addr: &str,
    pass: &str,
    lang: crate::Lang,
    live_status: Option<TelemetryStatus>,
    gamelog_path: &str,
) -> Vec<TelemetryDiagLine> {
    // Keep fast process detection (1.5s) independent from slow prefix/drive discovery (4s)
    // so a slow disk scan never masks a running StarCitizen.exe process.
    let proc_fut = async {
        tokio::time::timeout(
            Duration::from_millis(1500),
            tokio::task::spawn_blocking(detect_sc_process_sync),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or(false)
    };
    let gl_path = gamelog_path.to_string();
    let channel_fut = async move {
        tokio::time::timeout(
            Duration::from_secs(4),
            tokio::task::spawn_blocking(move || {
                crate::gamelog::find_game_log(&gl_path).and_then(|p| {
                    p.parent()
                        .and_then(|d| d.file_name())
                        .map(|n| n.to_string_lossy().into_owned())
                })
            }),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .flatten()
    };
    let (sc_proc, channel) = tokio::join!(proc_fut, channel_fut);

    let step1 = if sc_proc {
        let sfx = channel
            .as_deref()
            .filter(|c| !c.is_empty())
            .map(|c| format!(" ({c})"))
            .unwrap_or_default();
        let text = match lang {
            crate::Lang::De => format!("1. Star Citizen aktiv{sfx}"),
            crate::Lang::En => format!("1. Star Citizen running{sfx}"),
            crate::Lang::Fr => format!("1. Star Citizen actif{sfx}"),
        };
        TelemetryDiagLine {
            ok: true,
            warn: false,
            text,
        }
    } else if let Some(ch) = channel.as_deref().filter(|c| !c.is_empty()) {
        let text = match lang {
            crate::Lang::De => format!("1. SC nicht aktiv (Installation gefunden: {ch})"),
            crate::Lang::En => format!("1. SC not running (installation found: {ch})"),
            crate::Lang::Fr => format!("1. SC inactif (installation trouvée : {ch})"),
        };
        TelemetryDiagLine {
            ok: false,
            warn: true,
            text,
        }
    } else {
        let text = match lang {
            crate::Lang::De => "1. Star Citizen Prozess nicht erkannt".to_string(),
            crate::Lang::En => "1. Star Citizen process not detected".to_string(),
            crate::Lang::Fr => "1. Processus Star Citizen non détecté".to_string(),
        };
        TelemetryDiagLine {
            ok: false,
            warn: true,
            text,
        }
    };

    let (host, port) = parse_loopback_addr(addr);
    let connect_target = format_connect_target(&host, port);
    let port_ok = tokio::time::timeout(
        Duration::from_millis(1500),
        TcpStream::connect(&connect_target),
    )
    .await
    .is_ok_and(|res| res.is_ok());

    let step2 = if port_ok {
        let text = match lang {
            crate::Lang::De => format!("2. Telemetrie-Port {host}:{port} erreichbar"),
            crate::Lang::En => format!("2. Telemetry port {host}:{port} reachable"),
            crate::Lang::Fr => format!("2. Port télémétrie {host}:{port} joignable"),
        };
        TelemetryDiagLine {
            ok: true,
            warn: false,
            text,
        }
    } else {
        let text = match lang {
            crate::Lang::De => format!(
                "2. Port {host}:{port} geschlossen (SC: Options > Comms/FOIP > Game Telemetry > Yes)"
            ),
            crate::Lang::En => format!(
                "2. Port {host}:{port} closed (SC: Options > Comms/FOIP > Game Telemetry > Yes)"
            ),
            crate::Lang::Fr => format!(
                "2. Port {host}:{port} fermé (SC : Options > Comms/FOIP > Game Telemetry > Yes)"
            ),
        };
        TelemetryDiagLine {
            ok: false,
            warn: false,
            text,
        }
    };

    let step3 = match validate_passphrase(pass) {
        None => {
            let text = match lang {
                crate::Lang::De => "3. Passphrase fehlt oder ungültig (nur ASCII)".to_string(),
                crate::Lang::En => "3. Passphrase missing or invalid (ASCII only)".to_string(),
                crate::Lang::Fr => {
                    "3. Phrase secrète manquante ou invalide (ASCII uniquement)".to_string()
                }
            };
            TelemetryDiagLine {
                ok: false,
                warn: false,
                text,
            }
        }
        Some(_) if live_status == Some(TelemetryStatus::AuthErr) => {
            let text = match lang {
                crate::Lang::De => {
                    "3. Passphrase von Star Citizen abgelehnt (SC Einstellungen prüfen)".to_string()
                }
                crate::Lang::En => {
                    "3. Passphrase rejected by Star Citizen (check SC settings)".to_string()
                }
                crate::Lang::Fr => {
                    "3. Phrase secrète refusée par Star Citizen (vérifier les paramètres SC)"
                        .to_string()
                }
            };
            TelemetryDiagLine {
                ok: false,
                warn: false,
                text,
            }
        }
        Some(_) if port_ok && live_status == Some(TelemetryStatus::Live) => {
            let text = match lang {
                crate::Lang::De => "3. Passphrase bestätigt & Verbindung aktiv".to_string(),
                crate::Lang::En => "3. Passphrase verified & connected".to_string(),
                crate::Lang::Fr => "3. Phrase secrète vérifiée et connectée".to_string(),
            };
            TelemetryDiagLine {
                ok: true,
                warn: false,
                text,
            }
        }
        Some(_) if port_ok => {
            let text = match lang {
                crate::Lang::De => {
                    "3. Passphrase Format gültig (Verbindung noch nicht bestätigt)".to_string()
                }
                crate::Lang::En => {
                    "3. Passphrase format valid (connection not verified yet)".to_string()
                }
                crate::Lang::Fr => {
                    "3. Format de phrase secrète valide (connexion non confirmée)".to_string()
                }
            };
            TelemetryDiagLine {
                ok: false,
                warn: true,
                text,
            }
        }
        Some(_) => {
            let text = match lang {
                crate::Lang::De => "3. Passphrase gesetzt (wartet auf SC-Port)".to_string(),
                crate::Lang::En => "3. Passphrase set (waiting for SC port)".to_string(),
                crate::Lang::Fr => "3. Phrase secrète définie (en attente du port SC)".to_string(),
            };
            TelemetryDiagLine {
                ok: false,
                warn: true,
                text,
            }
        }
    };

    vec![step1, step2, step3]
}

// ---- Async HTTP/2 Cleartext (h2c) gRPC Telemetry Client ----

#[derive(Clone, PartialEq, Eq)]
pub struct TelemetryConfig {
    pub enabled: bool,
    pub passphrase: String,
    pub addr: String,
}

impl std::fmt::Debug for TelemetryConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            enabled,
            passphrase,
            addr,
        } = self;
        let pass_redacted = if passphrase.is_empty() {
            ""
        } else {
            "<redacted>"
        };
        f.debug_struct("TelemetryConfig")
            .field("enabled", enabled)
            .field("passphrase", &pass_redacted)
            .field("addr", addr)
            .finish()
    }
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            passphrase: String::new(),
            addr: crate::config::DEFAULT_TEL_ADDR.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionReason {
    Closed,
    Auth,
    RateLimit,
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn format_connect_target(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn grpc_status_from_headers(headers: &http::HeaderMap) -> Option<String> {
    for val in headers.get_all("grpc-status") {
        if let Ok(s) = val.to_str() {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn classify_grpc_status(gs: &str) -> SessionReason {
    match gs {
        "16" => SessionReason::Auth,
        "8" => SessionReason::RateLimit,
        _ => SessionReason::Closed,
    }
}

pub struct TelemetryClient {
    cfg_tx: watch::Sender<TelemetryConfig>,
    // Keep anchor receivers alive so configure()/stop() before run_loop() are never dropped.
    _cfg_rx: watch::Receiver<TelemetryConfig>,
    stop_tx: watch::Sender<bool>,
    _stop_rx: watch::Receiver<bool>,
    status_tx: watch::Sender<TelemetryStatus>,
    status_rx: watch::Receiver<TelemetryStatus>,
    state_tx: watch::Sender<Option<TelemetryState>>,
    state_rx: watch::Receiver<Option<TelemetryState>>,
}

impl Default for TelemetryClient {
    fn default() -> Self {
        Self::new()
    }
}

impl TelemetryClient {
    pub fn new() -> Self {
        let (cfg_tx, _cfg_rx) = watch::channel(TelemetryConfig::default());
        let (stop_tx, _stop_rx) = watch::channel(false);
        let (status_tx, status_rx) = watch::channel(TelemetryStatus::Off);
        let (state_tx, state_rx) = watch::channel(None);
        Self {
            cfg_tx,
            _cfg_rx,
            stop_tx,
            _stop_rx,
            status_tx,
            status_rx,
            state_tx,
            state_rx,
        }
    }

    pub fn configure(&self, enabled: bool, passphrase: &str, addr: &str) {
        let clean_addr = if addr.trim().is_empty() {
            crate::config::DEFAULT_TEL_ADDR.to_string()
        } else {
            addr.trim().to_string()
        };
        let next = TelemetryConfig {
            enabled,
            passphrase: passphrase.to_string(),
            addr: clean_addr,
        };
        // Avoid notifying watchers when nothing changed so UI focus-blur never tears down a live stream.
        self.cfg_tx.send_if_modified(|cur| {
            if *cur != next {
                *cur = next;
                true
            } else {
                false
            }
        });
    }

    pub fn stop(&self) {
        let _ = self.stop_tx.send_replace(true);
    }

    pub fn status(&self) -> TelemetryStatus {
        *self.status_rx.borrow()
    }

    pub fn latest(&self) -> Option<TelemetryState> {
        self.state_rx.borrow().clone()
    }

    pub fn subscribe_status(&self) -> watch::Receiver<TelemetryStatus> {
        self.status_rx.clone()
    }

    pub fn subscribe_state(&self) -> watch::Receiver<Option<TelemetryState>> {
        self.state_rx.clone()
    }

    fn set_status<FS>(&self, next: TelemetryStatus, on_status: &mut FS)
    where
        FS: FnMut(TelemetryStatus),
    {
        if *self.status_tx.borrow() != next {
            let _ = self.status_tx.send(next);
            on_status(next);
        }
    }

    fn publish_state<FT>(&self, next: Option<TelemetryState>, on_state: &mut FT)
    where
        FT: FnMut(Option<&TelemetryState>),
    {
        if next.is_none() && self.state_tx.borrow().is_none() {
            return;
        }
        on_state(next.as_ref());
        let _ = self.state_tx.send(next);
    }

    /// Runs the persistent reconnect loop, publishing updates through the client's `watch` channels.
    pub async fn run_loop(&self) {
        self.run_loop_with_callbacks(|_| {}, |_| {}).await;
    }

    /// Runs the persistent reconnect loop, publishing to both `watch` channels and caller callbacks.
    pub async fn run_loop_with_callbacks<FS, FT>(&self, mut on_status: FS, mut on_state: FT)
    where
        FS: FnMut(TelemetryStatus),
        FT: FnMut(Option<&TelemetryState>),
    {
        let mut cfg_rx = self.cfg_tx.subscribe();
        let mut stop_rx = self.stop_tx.subscribe();
        let mut decoder = TelemetryDecoder::new();
        let mut backoff_ms: u64 = 1500;
        let mut cfg_reconfigured = false;

        loop {
            if *stop_rx.borrow() {
                break;
            }
            let cfg = cfg_rx.borrow_and_update().clone();
            if !cfg.enabled {
                cfg_reconfigured = false;
                decoder.reset_all();
                self.set_status(TelemetryStatus::Off, &mut on_status);
                self.publish_state(None, &mut on_state);
                backoff_ms = 1500;
                tokio::select! {
                    res = cfg_rx.changed() => {
                        if res.is_err() { break; }
                    }
                    res = stop_rx.changed() => {
                        if res.is_err() || *stop_rx.borrow() { break; }
                    }
                }
                continue;
            }

            let Some(clean_pass) = validate_passphrase(&cfg.passphrase) else {
                cfg_reconfigured = false;
                self.set_status(TelemetryStatus::NeedPass, &mut on_status);
                self.publish_state(None, &mut on_state);
                backoff_ms = 1500;
                tokio::select! {
                    res = cfg_rx.changed() => {
                        if res.is_err() { break; }
                    }
                    res = stop_rx.changed() => {
                        if res.is_err() || *stop_rx.borrow() { break; }
                    }
                }
                continue;
            };

            // Transition immediately out of Off/NeedPass/Live (or AuthErr after config edits)
            // before blocking on TCP/h2 connect so UI never shows stale status or frames.
            if cfg_reconfigured || *self.status_tx.borrow() != TelemetryStatus::AuthErr {
                self.set_status(TelemetryStatus::Waiting, &mut on_status);
            }
            cfg_reconfigured = false;
            self.publish_state(None, &mut on_state);

            decoder.reset_session();
            let session_outcome = tokio::select! {
                outcome = self.run_session(&cfg.addr, &clean_pass, &mut decoder, &mut on_status, &mut on_state) => Some(outcome),
                res = cfg_rx.changed() => {
                    if res.is_err() { break; }
                    cfg_reconfigured = true;
                    backoff_ms = 500;
                    None
                }
                res = stop_rx.changed() => {
                    if res.is_err() || *stop_rx.borrow() { break; }
                    None
                }
            };

            let Some((reason, saw_live)) = session_outcome else {
                continue;
            };
            if *stop_rx.borrow() {
                break;
            }
            if !cfg_rx.borrow().enabled {
                continue;
            }
            if saw_live {
                backoff_ms = 1500;
            }
            match reason {
                SessionReason::Auth => {
                    self.set_status(TelemetryStatus::AuthErr, &mut on_status);
                    self.publish_state(None, &mut on_state);
                    backoff_ms = 8000;
                }
                SessionReason::RateLimit => {
                    self.set_status(TelemetryStatus::Waiting, &mut on_status);
                    self.publish_state(None, &mut on_state);
                    backoff_ms = 4000;
                }
                SessionReason::Closed => {
                    self.set_status(TelemetryStatus::Waiting, &mut on_status);
                    self.publish_state(None, &mut on_state);
                    backoff_ms = if saw_live {
                        1500
                    } else {
                        ((backoff_ms as f64 * 1.35) as u64).clamp(1500, 8000)
                    };
                }
            }

            tokio::select! {
                () = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
                res = cfg_rx.changed() => {
                    if res.is_err() { break; }
                    cfg_reconfigured = true;
                }
                res = stop_rx.changed() => {
                    if res.is_err() || *stop_rx.borrow() { break; }
                }
            }
        }

        self.set_status(TelemetryStatus::Off, &mut on_status);
        self.publish_state(None, &mut on_state);
    }

    async fn run_session<FS, FT>(
        &self,
        addr: &str,
        passphrase: &str,
        decoder: &mut TelemetryDecoder,
        on_status: &mut FS,
        on_state: &mut FT,
    ) -> (SessionReason, bool)
    where
        FS: FnMut(TelemetryStatus),
        FT: FnMut(Option<&TelemetryState>),
    {
        let (host, port) = parse_loopback_addr(addr);
        let connect_target = format_connect_target(&host, port);

        let tcp = match tokio::time::timeout(
            Duration::from_secs(5),
            TcpStream::connect(&connect_target),
        )
        .await
        {
            Ok(Ok(stream)) => stream,
            _ => return (SessionReason::Closed, false),
        };
        let _ = tcp.set_nodelay(true);

        let (send_req, mut conn) = match h2::client::Builder::new()
            .initial_window_size(1024 * 1024)
            .initial_connection_window_size(2 * 1024 * 1024)
            .handshake::<_, Bytes>(tcp)
            .await
        {
            Ok(pair) => pair,
            Err(_) => return (SessionReason::Closed, false),
        };

        let ping_pong = conn.ping_pong();
        let conn_task = tokio::spawn(async move {
            let _ = conn.await;
        });
        let conn_abort = conn_task.abort_handle();
        let _conn_guard = AbortOnDrop(conn_task);

        let last_rx_ms = Arc::new(AtomicU64::new(mono_now_ms()));
        let ping_last_rx = Arc::clone(&last_rx_ms);
        let _ping_guard = ping_pong.map(|mut pp| {
            AbortOnDrop(tokio::spawn(async move {
                const IDLE_PING_MS: u64 = 15_000;
                // Stay above gRPC's 5-minute default min ping interval without data.
                const IDLE_PING_COOLDOWN_MS: u64 = 305_000;
                let mut last_pinged_rx: Option<u64> = None;
                let mut last_ping_ms: u64 = 0;
                loop {
                    tokio::time::sleep(Duration::from_secs(15)).await;
                    let rx = ping_last_rx.load(Ordering::Relaxed);
                    let now = mono_now_ms();
                    if now.saturating_sub(rx) < IDLE_PING_MS {
                        continue;
                    }
                    if last_pinged_rx == Some(rx)
                        && now.saturating_sub(last_ping_ms) < IDLE_PING_COOLDOWN_MS
                    {
                        continue;
                    }
                    let ok = tokio::time::timeout(
                        Duration::from_secs(8),
                        pp.ping(h2::Ping::opaque()),
                    )
                    .await
                    .is_ok_and(|r| r.is_ok());
                    if !ok {
                        conn_abort.abort();
                        break;
                    }
                    last_pinged_rx = Some(rx);
                    last_ping_ms = mono_now_ms();
                }
            }))
        });

        let Ok(uri) = format!(
            "http://{connect_target}/sc.game.telemetry.v1.GameTelemetryService/TelemetryStream"
        )
        .parse::<http::Uri>() else {
            return (SessionReason::Closed, false);
        };
        let Ok(mut auth_val) = http::HeaderValue::from_str(&format!("Bearer {passphrase}")) else {
            return (SessionReason::Auth, false);
        };
        auth_val.set_sensitive(true);
        let Ok(req) = http::Request::builder()
            .method(http::Method::POST)
            .uri(uri)
            .version(http::Version::HTTP_2)
            .header(http::header::CONTENT_TYPE, "application/grpc")
            .header(http::header::TE, "trailers")
            .header("grpc-accept-encoding", "identity,gzip")
            .header(http::header::AUTHORIZATION, auth_val)
            .body(())
        else {
            return (SessionReason::Closed, false);
        };

        let Ok(mut send_req) = send_req.ready().await else {
            return (SessionReason::Closed, false);
        };
        let Ok((resp_fut, mut send_stream)) = send_req.send_request(req, false) else {
            return (SessionReason::Closed, false);
        };
        if send_stream
            .send_data(Bytes::from_static(&[0, 0, 0, 0, 0]), true)
            .is_err()
        {
            return (SessionReason::Closed, false);
        }

        let resp = match tokio::time::timeout(Duration::from_secs(10), resp_fut).await {
            Ok(Ok(r)) => r,
            _ => return (SessionReason::Closed, false),
        };

        if let Some(gs) = grpc_status_from_headers(resp.headers()) {
            if gs != "0" {
                return (classify_grpc_status(&gs), false);
            }
        }
        match resp.status() {
            http::StatusCode::UNAUTHORIZED => return (SessionReason::Auth, false),
            http::StatusCode::TOO_MANY_REQUESTS => return (SessionReason::RateLimit, false),
            s if !s.is_success() => return (SessionReason::Closed, false),
            _ => {}
        }

        let mut body = resp.into_body();
        let mut buf = BytesMut::with_capacity(4096);
        let mut last_emit_ms: u64 = 0;
        let mut last_sig: Option<String> = None;
        let mut saw_live = false;

        'stream: loop {
            while buf.len() >= 5 {
                let comp = buf[0];
                if comp > 1 {
                    break 'stream;
                }
                let mlen = u32::from_be_bytes([buf[1], buf[2], buf[3], buf[4]]) as usize;
                if mlen > MAX_GRPC_COMPRESSED {
                    break 'stream;
                }
                if buf.len() < 5 + mlen {
                    break;
                }
                buf.advance(5);
                let payload = buf.split_to(mlen);
                let raw_bytes = match decompress_grpc_message(comp, &payload) {
                    Ok(v) => v,
                    Err(_) => break 'stream,
                };
                let now = mono_now_ms();
                let st = decoder.apply_frame(&raw_bytes, now);
                saw_live = true;

                let sig = format!(
                    "{}|{}|{}|{}|{}|{}",
                    st.phase, st.in_menu, st.in_combat, st.ship, st.loc, st.qt_state
                );
                if last_sig.as_deref() != Some(sig.as_str())
                    || now.saturating_sub(last_emit_ms) >= 200
                {
                    last_sig = Some(sig);
                    last_emit_ms = now;
                    self.set_status(TelemetryStatus::Live, on_status);
                    self.publish_state(Some(st), on_state);
                }
            }

            match body.data().await {
                Some(Ok(chunk)) => {
                    let len = chunk.len();
                    if len > 0 {
                        last_rx_ms.store(mono_now_ms(), Ordering::Relaxed);
                        let _ = body.flow_control().release_capacity(len);
                        buf.extend_from_slice(&chunk);
                    }
                }
                Some(Err(_)) => break 'stream,
                None => {
                    if let Ok(Some(trailers)) = body.trailers().await {
                        if let Some(gs) = grpc_status_from_headers(&trailers) {
                            if gs != "0" {
                                return (classify_grpc_status(&gs), saw_live);
                            }
                        }
                    }
                    break 'stream;
                }
            }
        }

        (SessionReason::Closed, saw_live)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::Write;
    use tokio::net::TcpListener;

    // ---- Protobuf test encoder helpers ----

    fn enc_varint(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let mut b = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    fn enc_tag(out: &mut Vec<u8>, fn_num: u32, wt: u8) {
        enc_varint(out, (u64::from(fn_num) << 3) | u64::from(wt));
    }

    fn enc_varint_field(out: &mut Vec<u8>, fn_num: u32, v: u64) {
        enc_tag(out, fn_num, 0);
        enc_varint(out, v);
    }

    fn enc_f32_field(out: &mut Vec<u8>, fn_num: u32, v: f32) {
        enc_tag(out, fn_num, 5);
        out.extend_from_slice(&v.to_le_bytes());
    }

    fn enc_f64_field(out: &mut Vec<u8>, fn_num: u32, v: f64) {
        enc_tag(out, fn_num, 1);
        out.extend_from_slice(&v.to_le_bytes());
    }

    fn enc_bytes_field(out: &mut Vec<u8>, fn_num: u32, data: &[u8]) {
        enc_tag(out, fn_num, 2);
        enc_varint(out, data.len() as u64);
        out.extend_from_slice(data);
    }

    fn enc_loc_name(id: &str, disp: &str) -> Vec<u8> {
        let mut b = Vec::new();
        if !id.is_empty() {
            enc_bytes_field(&mut b, 1, id.as_bytes());
        }
        if !disp.is_empty() {
            enc_bytes_field(&mut b, 2, disp.as_bytes());
        }
        b
    }

    #[test]
    fn bare_bodies_has_exact_73_entries() {
        assert_eq!(BARE_BODIES.len(), 73);
        assert!(BARE_BODIES.contains(&"daymar"));
        assert!(BARE_BODIES.contains(&"vuur"));
        assert!(BARE_BODIES.contains(&"pyro vi"));
        assert!(BARE_BODIES.contains(&"nyxiii"));
        assert!(BARE_BODIES.contains(&"pyro1"));
        assert!(BARE_BODIES.contains(&"pyro6"));
        assert!(BARE_BODIES.contains(&"nyx1"));
        assert!(BARE_BODIES.contains(&"nyx3"));
        assert!(BARE_BODIES.contains(&"gateway"));
        assert!(BARE_BODIES.contains(&"jumppoint"));
        assert!(BARE_BODIES.contains(&"outpost"));
        assert!(BARE_BODIES.contains(&"hangar"));
    }

    #[test]
    fn loopback_addr_strictly_clamps_external_hosts() {
        assert_eq!(parse_loopback_addr("127.0.0.1:2942"), ("127.0.0.1".into(), 2942));
        assert_eq!(parse_loopback_addr("LOCALHOST:2950"), ("localhost".into(), 2950));
        assert_eq!(parse_loopback_addr("::1"), ("::1".into(), 2942));
        assert_eq!(parse_loopback_addr("[::1]:2999"), ("::1".into(), 2999));
        assert_eq!(parse_loopback_addr("http://[::1]:3001"), ("::1".into(), 3001));
        assert_eq!(parse_loopback_addr("http://127.0.0.1:2950/"), ("127.0.0.1".into(), 2950));
        assert_eq!(parse_loopback_addr("http://localhost:3005/grpc/path"), ("localhost".into(), 3005));
        assert_eq!(parse_loopback_addr("http://[::1]:3001/v1"), ("::1".into(), 3001));
        assert_eq!(parse_loopback_addr("https://192.168.1.50:2942"), ("127.0.0.1".into(), 2942));
        assert_eq!(parse_loopback_addr("evil.example.com:8443"), ("127.0.0.1".into(), 8443));
        assert_eq!(parse_loopback_addr("[2001:db8::1]:2942"), ("127.0.0.1".into(), 2942));
        assert_eq!(parse_loopback_addr(""), ("127.0.0.1".into(), 2942));
        assert_eq!(parse_loopback_addr("127.0.0.1:0"), ("127.0.0.1".into(), 2942));
        assert_eq!(parse_loopback_addr("127.0.0.1:99999"), ("127.0.0.1".into(), 2942));
    }

    #[test]
    fn passphrase_validation_enforces_ascii_and_length() {
        assert_eq!(validate_passphrase("  abc-123!  "), Some("abc-123!".into()));
        assert_eq!(validate_passphrase(""), None);
        assert_eq!(validate_passphrase("   "), None);
        assert_eq!(validate_passphrase("line1\r\nX-Inject: 1"), None);
        assert_eq!(validate_passphrase("pass\tword"), None);
        assert_eq!(validate_passphrase("ümlaut"), None);
        assert_eq!(validate_passphrase(&"a".repeat(128)), Some("a".repeat(128)));
        assert_eq!(validate_passphrase(&"a".repeat(129)), None);
    }

    #[test]
    fn infer_system_gateway_and_nyx_word_boundary() {
        assert_eq!(
            infer_system(&["Stanton System".into(), "Pyro Gateway".into()], ""),
            "Stanton"
        );
        assert_eq!(
            infer_system(&["Pyro Gateway".into()], "Stanton Jurisdiction"),
            "Stanton"
        );
        assert_eq!(
            infer_system(&["Stanton-Pyro Jump Point".into()], "Pyro"),
            "Pyro"
        );
        assert_eq!(infer_system(&["Onyx".into()], ""), "");
        assert_eq!(infer_system(&["Onyx Facility".into()], "Onyx Security"), "");
        assert_eq!(infer_system(&["Nyx I".into()], ""), "Nyx");
        assert_eq!(infer_system(&["Delamar".into(), "Levski".into()], ""), "Nyx");
        assert_eq!(infer_system(&["Hurston".into(), "Lorville".into()], ""), "Stanton");
    }

    #[test]
    fn proto3_zero_defaults_and_env_breathable_edge_cases() {
        // Construct a frame exercising every Proto3 zero-value omission edge case:
        // - Vehicle present with empty Flight (IsLanded=false), empty PowerState (EnginesOn/ShieldsOn/WeaponsOn=false),
        //   empty Shield (0.0), Health omitted (0.0)
        // - Weapons countermeasure Decoy (ct=1) with amt omitted -> Some(0)
        // - Actor present with uec omitted -> None (never injects synthetic 0 wallet on spawn),
        //   O2 gauge with cur omitted & max=100 -> Some(0.0),
        //   Env with ext_temp=-273.15 and breathable omitted -> Breathable=None
        // - Game Debug with empty ServerStats -> ServerFps=Some(0.0), ServerHitches=Some(0) (0-FPS outage!)
        //   and NetStats with ping=22.0 & loss omitted -> LossPct=Some(0.0)
        let mut frame = Vec::new();

        // fn 1: header seq=42
        let mut hdr = Vec::new();
        enc_varint_field(&mut hdr, 1, 42);
        enc_bytes_field(&mut frame, 1, &hdr);

        // fn 3: vehicle
        let mut veh_inner = Vec::new();
        enc_bytes_field(&mut veh_inner, 1, b"C2 Hercules");
        enc_bytes_field(&mut veh_inner, 8, &[]); // empty flight -> IsLanded=Some(false)
        enc_bytes_field(&mut veh_inner, 9, &[]); // empty power -> EnginesOn/WeaponsOn/ShieldsOn=Some(false)
        enc_bytes_field(&mut veh_inner, 10, &[]); // empty shield -> Shield=Some(0.0)
        let mut veh = Vec::new();
        enc_bytes_field(&mut veh, 2, &veh_inner);
        enc_bytes_field(&mut frame, 3, &veh);

        // fn 4: weapons -> decoy=0 (amt omitted)
        let mut cm = Vec::new();
        enc_varint_field(&mut cm, 1, 1); // type=Decoy, amt omitted (0)
        let mut weap = Vec::new();
        enc_bytes_field(&mut weap, 5, &cm);
        enc_bytes_field(&mut frame, 4, &weap);

        // fn 6: actor -> vitals (O2 0/100), state (seated, uec omitted=0), env (-273.15 C vacuum)
        let mut o2_gauge = Vec::new();
        enc_f32_field(&mut o2_gauge, 2, 100.0); // max=100, cur omitted -> 0%
        let mut vitals = Vec::new();
        enc_bytes_field(&mut vitals, 2, &o2_gauge);

        let mut actor_state = Vec::new();
        enc_varint_field(&mut actor_state, 1, 3); // locomotion=seated

        let mut env_vac = Vec::new();
        enc_f32_field(&mut env_vac, 1, -273.15);

        let mut actor = Vec::new();
        enc_bytes_field(&mut actor, 1, &vitals);
        enc_bytes_field(&mut actor, 2, &actor_state);
        enc_bytes_field(&mut actor, 3, &env_vac);
        enc_bytes_field(&mut frame, 6, &actor);

        // fn 9: game -> InGame(3), Debug with ping=22 (loss omitted=0.0) and empty ServerStats (0 FPS outage)
        let mut net = Vec::new();
        enc_f32_field(&mut net, 1, 22.0);
        let mut dbg = Vec::new();
        enc_bytes_field(&mut dbg, 7, &net);
        enc_bytes_field(&mut dbg, 8, &[]); // empty ServerStats -> 0 FPS, 0 hitches
        enc_bytes_field(&mut dbg, 11, b"pub-eu-01");
        let mut game = Vec::new();
        enc_varint_field(&mut game, 1, 3);
        enc_bytes_field(&mut game, 5, &dbg);
        enc_bytes_field(&mut frame, 9, &game);

        let raw = decode_response_frame(&frame);
        assert_eq!(raw.seq, 42);
        assert_eq!(raw.engines_on, Some(false));
        assert_eq!(raw.shields_on, Some(false));
        assert_eq!(raw.weapons_on, Some(false));
        assert_eq!(raw.is_landed, Some(false));
        assert_eq!(raw.health, Some(0.0));
        assert_eq!(raw.shield, Some(0.0));
        assert_eq!(raw.decoy, Some(0));
        assert_eq!(raw.uec, None);
        assert_eq!(raw.o2_pct, Some(0.0));
        assert_eq!(raw.ext_temp, Some(-273.15));
        assert_eq!(raw.breathable, None);
        assert_eq!(raw.server_fps, Some(0.0));
        assert_eq!(raw.server_hitches, Some(0));
        assert_eq!(raw.loss_pct, Some(0.0));

        let mut dec = TelemetryDecoder::new();
        let st = dec.apply_frame(&frame, 1000);
        assert_eq!(st.server_fps, Some(0.0));
        assert_eq!(st.server_health, "red");
        assert_eq!(st.engines_on, Some(false));
        assert_eq!(st.landed, Some(false));
        assert_eq!(st.decoy, Some(0));
        assert_eq!(st.o2_pct, Some(0));
        assert_eq!(st.breathable, None);

        // Now verify breathable=false at 20 C IS reported as Some(false), and breathable=true is Some(true).
        let mut frame_atmo = Vec::new();
        let mut env_unb = Vec::new();
        enc_f32_field(&mut env_unb, 1, 20.0);
        let mut actor2 = Vec::new();
        enc_bytes_field(&mut actor2, 3, &env_unb);
        enc_bytes_field(&mut frame_atmo, 6, &actor2);
        let raw2 = decode_response_frame(&frame_atmo);
        assert_eq!(raw2.breathable, Some(false));

        let mut frame_ok = Vec::new();
        let mut env_ok = Vec::new();
        enc_f32_field(&mut env_ok, 1, -273.0);
        enc_varint_field(&mut env_ok, 3, 1);
        let mut actor3 = Vec::new();
        enc_bytes_field(&mut actor3, 3, &env_ok);
        enc_bytes_field(&mut frame_ok, 6, &actor3);
        let raw3 = decode_response_frame(&frame_ok);
        assert_eq!(raw3.breathable, Some(true));
    }

    #[test]
    fn gzip_bomb_over_2mib_is_rejected() {
        // Compress 3 MiB of zeros (tiny compressed size, exceeds 2 MiB decompressed cap).
        let mut enc = GzEncoder::new(Vec::new(), Compression::best());
        enc.write_all(&vec![0u8; 3 * 1024 * 1024]).expect("write bomb");
        let bomb = enc.finish().expect("finish bomb");
        assert!(bomb.len() < 10_000);

        let err = decompress_grpc_message(1, &bomb).expect_err("must reject gzip bomb");
        assert!(err.contains("2097152"));

        // Valid small gzip message succeeds.
        let mut enc_ok = GzEncoder::new(Vec::new(), Compression::fast());
        enc_ok.write_all(b"hello telemetry").expect("write ok");
        let ok_gz = enc_ok.finish().expect("finish ok");
        assert_eq!(
            decompress_grpc_message(1, &ok_gz).expect("valid gzip"),
            b"hello telemetry"
        );

        // Oversized compressed payload (>1 MiB) is rejected.
        let big = vec![0u8; MAX_GRPC_COMPRESSED + 1];
        assert!(decompress_grpc_message(0, &big).is_err());
        assert!(decompress_grpc_message(2, &[]).is_err());
    }

    #[test]
    fn server_health_hysteresis_and_grace_hold() {
        let mut tr = ServerHealthTracker::new();
        assert_eq!(tr.update(None, None, None, "s1", "off", 0), "");

        // Initial latch: 28 FPS -> green.
        assert_eq!(tr.update(Some(28.0), Some(0), Some(0.0), "s1", "traveling", 1000), "green");

        // QT exit triggers 3s grace hold: even 4 FPS at t=2000..4999 stays green.
        assert_eq!(tr.update(Some(4.0), Some(10), Some(5.0), "s1", "cooldown", 2000), "green");
        assert_eq!(tr.update(Some(4.0), Some(10), Some(5.0), "s1", "off", 4900), "green");

        // Grace expires at t=5000: 3s degrade dwell starts at t=5000 (flickering amber/red keeps same dir +1!).
        assert_eq!(tr.update(Some(12.0), Some(10), Some(0.0), "s1", "off", 5000), "green");
        assert_eq!(tr.update(Some(6.0), Some(10), Some(0.0), "s1", "off", 7000), "green");
        assert_eq!(tr.update(Some(6.0), Some(10), Some(0.0), "s1", "off", 8000), "red");

        // Recovery deadband: 16.0 FPS (<16.5) falls back to amber instead of green when tier==red.
        assert_eq!(tr.update(Some(16.0), Some(10), Some(0.0), "s1", "off", 10_000), "red");
        assert_eq!(tr.update(Some(16.0), Some(10), Some(0.0), "s1", "off", 19_999), "red");
        assert_eq!(tr.update(Some(16.0), Some(10), Some(0.0), "s1", "off", 20_000), "amber");

        // Shard transfer triggers 3s grace hold while amber (stays amber even at 2 FPS).
        assert_eq!(tr.update(Some(2.0), Some(0), Some(10.0), "s2", "off", 21_000), "amber");
        assert_eq!(tr.update(Some(2.0), Some(0), Some(10.0), "s2", "off", 23_900), "amber");
    }

    #[test]
    fn stop_visit_tracker_20s_on_foot_and_departure() {
        let mut vt = StopVisitTracker::new();
        let on_foot = TelemetryState {
            in_game: true,
            in_ship: false,
            loc: "Area18 TDD".into(),
            phase: "ground".into(),
            ..Default::default()
        };

        // Accumulate 20s on foot in 4s steps (each tick <= 5s clamp).
        for i in 0..=5 {
            assert!(!vt.update("route-1", "Area18", 0, &on_foot, i * 4000));
        }
        assert!(vt.has_visited_or_traded("route-1", 0));
        assert!(!vt.is_departed("route-1", 0));

        // Still landed in ship -> NOT departed yet.
        let landed_ship = TelemetryState {
            in_game: true,
            in_ship: true,
            loc: "Area18".into(),
            phase: "ground".into(),
            landed: Some(true),
            gear: 3,
            ..Default::default()
        };
        assert!(!vt.update("route-1", "Area18", 0, &landed_ship, 22_000));
        assert!(!vt.is_departed("route-1", 0));

        // Lift off with gear retracted -> departed!
        let departing = TelemetryState {
            in_game: true,
            in_ship: true,
            loc: "Area18".into(),
            phase: "atmo".into(),
            landed: Some(false),
            gear: 1,
            speed_ms: Some(45.0),
            ..Default::default()
        };
        assert!(vt.update("route-1", "Area18", 0, &departing, 24_000));
        assert!(vt.is_departed("route-1", 0));

        // Rewind clears departed flag for step >= 0.
        vt.rewind_to("route-1", 0);
        assert!(!vt.is_departed("route-1", 0));
        assert!(!vt.has_visited_or_traded("route-1", 0));
    }

    #[test]
    fn build_sync_payload_enforces_opt_in_and_zero_leaks() {
        let mut tel = TelemetryState {
            in_game: true,
            in_menu: false,
            in_combat: true,
            in_ship: true,
            phase: "orbit".into(),
            ship: "C2 Hercules".into(),
            ship_class: "Heavy Freight".into(),
            system: "Stanton".into(),
            loc: "Port Tressler".into(),
            loc_path: (1..=8).map(|i| format!("Seg {i}")).collect(),
            gear: 3,
            master_mode: "NAV".into(),
            health_pct: Some(95),
            shield_pct: Some(100),
            shield_faces: vec![100, 100, 100, 100],
            o2_pct: Some(99),
            ext_temp: Some(21),
            breathable: Some(true),
            crime_stat: 3,
            server_fps: Some(29.8),
            server_health: "green".into(),
            uec: Some(12_345_678),
            session_profit: Some(250_000),
            contract: Some(TelemetryContract {
                id: "c1".into(),
                rev: 2,
                title: "Deliver Gold".into(),
                giver: "Covalex".into(),
                obj: "Deliver to Area18".into(),
                objs: vec!["Deliver to Area18".into()],
                done: 1,
                total: 2,
                ends_ms: 1_800_000_000_000,
            }),
            ..Default::default()
        };

        let mut cfg = crate::Config {
            tel_pass: "SUPER_SECRET_PASSPHRASE".into(),
            tel_sync_budget: false,
            ..Default::default()
        };

        let val = build_sync_payload(&tel, &cfg, "2.0.0").expect("payload");
        let obj = val.as_object().expect("json object");
        let serialized = val.to_string();

        assert!(!serialized.contains("SUPER_SECRET_PASSPHRASE"));
        assert!(!obj.contains_key("uec"));
        assert!(!obj.contains_key("inMenu"));
        assert!(!obj.contains_key("inCombat"));
        assert!(!obj.contains_key("healthPct"));
        assert!(!obj.contains_key("shieldPct"));
        assert!(!obj.contains_key("crimeStat"));
        assert!(!obj.contains_key("o2Pct"));
        assert!(!obj.contains_key("extTemp"));
        assert!(!obj.contains_key("breathable"));

        assert_eq!(obj.get("serverHealth").and_then(Value::as_str), Some("ok"));
        assert_eq!(obj.get("gear").and_then(Value::as_str), Some("deployed"));
        assert_eq!(obj.get("masterMode").and_then(Value::as_str), Some("nav"));
        assert_eq!(obj.get("ver").and_then(Value::as_str), Some("2.0.0"));
        assert_eq!(
            obj.get("locPath").and_then(Value::as_array).map(Vec::len),
            Some(6)
        );
        assert_eq!(obj.get("sessionProfit").and_then(Value::as_i64), Some(250_000));

        // Opting into budget exposes uec.
        cfg.tel_sync_budget = true;
        let val_bud = build_sync_payload(&tel, &cfg, "2.0.0").expect("payload with budget");
        assert_eq!(val_bud.get("uec").and_then(Value::as_i64), Some(12_345_678));

        // Pause menu or out-of-game frames must suppress sync payload.
        tel.in_menu = true;
        assert!(build_sync_payload(&tel, &cfg, "2.0.0").is_none());
        tel.in_menu = false;
        tel.in_game = false;
        assert!(build_sync_payload(&tel, &cfg, "2.0.0").is_none());
        tel.in_game = true;

        // All sync switches off -> None.
        cfg.tel_sync_ship = false;
        cfg.tel_sync_loc = false;
        cfg.tel_sync_session = false;
        cfg.tel_sync_contract = false;
        cfg.tel_sync_budget = false;
        assert!(build_sync_payload(&tel, &cfg, "2.0.0").is_none());
    }

    #[tokio::test]
    async fn loopback_mock_h2c_grpc_server_streams_frame_to_client() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("local addr").port();

        // Build a realistic TelemetryStreamResponse protobuf frame.
        let mut pb = Vec::new();
        let mut hdr = Vec::new();
        enc_varint_field(&mut hdr, 1, 777);
        enc_bytes_field(&mut pb, 1, &hdr);

        let mut flt_state = Vec::new();
        enc_varint_field(&mut flt_state, 2, 1); // gear=retracted
        let mut flt_inst = Vec::new();
        enc_f32_field(&mut flt_inst, 1, 210.0);
        enc_f32_field(&mut flt_inst, 2, 0.88);
        enc_f32_field(&mut flt_inst, 3, 0.72);
        enc_f32_field(&mut flt_inst, 6, 42_000.0);
        let mut flt = Vec::new();
        enc_bytes_field(&mut flt, 1, &flt_state);
        enc_bytes_field(&mut flt, 3, &flt_inst);

        let mut qt = Vec::new();
        enc_varint_field(&mut qt, 1, 4); // traveling
        enc_bytes_field(&mut qt, 4, &enc_loc_name("tressler", "Port Tressler"));
        enc_f32_field(&mut qt, 5, 18.0);
        enc_f64_field(&mut qt, 6, 12_500_000.0);

        let mut veh_in = Vec::new();
        enc_bytes_field(&mut veh_in, 1, b"Drake Caterpillar");
        enc_bytes_field(&mut veh_in, 8, &flt);
        enc_bytes_field(&mut veh_in, 13, &qt);
        let mut veh = Vec::new();
        enc_bytes_field(&mut veh, 2, &veh_in);
        enc_bytes_field(&mut pb, 3, &veh);

        let mut loc = Vec::new();
        enc_bytes_field(&mut loc, 1, &enc_loc_name("stanton", "Stanton System"));
        enc_bytes_field(&mut loc, 1, &enc_loc_name("pyro_gw", "Pyro Gateway"));
        let mut actor_st = Vec::new();
        enc_varint_field(&mut actor_st, 1, 3); // seated
        enc_varint_field(&mut actor_st, 2, 1); // pilot
        enc_varint_field(&mut actor_st, 4, 500_000);
        enc_bytes_field(&mut actor_st, 6, &loc);
        let mut actor = Vec::new();
        enc_bytes_field(&mut actor, 2, &actor_st);
        enc_bytes_field(&mut pb, 6, &actor);

        let mut game = Vec::new();
        enc_varint_field(&mut game, 1, 3); // InGame
        enc_bytes_field(&mut pb, 9, &game);

        // Wrap in 5-byte gRPC frame header (uncompressed).
        let mut grpc_frame = Vec::with_capacity(5 + pb.len());
        grpc_frame.push(0u8);
        grpc_frame.extend_from_slice(&(pb.len() as u32).to_be_bytes());
        grpc_frame.extend_from_slice(&pb);

        let server_task = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.expect("accept");
            let mut h2_srv = h2::server::handshake(sock).await.expect("h2 handshake");
            while let Some(Ok((req, mut respond))) = h2_srv.accept().await {
                let frame = grpc_frame.clone();
                // Spawn stream handler so `h2_srv.accept()` continues driving the HTTP/2 connection.
                tokio::spawn(async move {
                    assert_eq!(req.method(), http::Method::POST);
                    assert_eq!(
                        req.uri().path(),
                        "/sc.game.telemetry.v1.GameTelemetryService/TelemetryStream"
                    );
                    assert_eq!(
                        req.headers().get("authorization").and_then(|v| v.to_str().ok()),
                        Some("Bearer test-pass-123")
                    );
                    assert_eq!(
                        req.headers().get("content-type").and_then(|v| v.to_str().ok()),
                        Some("application/grpc")
                    );

                    // Read 5 zero bytes request body.
                    let mut req_body = req.into_body();
                    let mut req_bytes = Vec::new();
                    while let Some(Ok(chunk)) = req_body.data().await {
                        req_bytes.extend_from_slice(&chunk);
                    }
                    assert_eq!(req_bytes, vec![0, 0, 0, 0, 0]);

                    let resp = http::Response::builder()
                        .status(200)
                        .header("content-type", "application/grpc")
                        .body(())
                        .expect("resp");
                    let mut send = respond.send_response(resp, false).expect("send resp");
                    send.send_data(Bytes::from(frame), false)
                        .expect("send frame");
                    // Keep stream open briefly so client receives & emits before teardown.
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    let mut trailers = http::HeaderMap::new();
                    trailers.insert("grpc-status", http::HeaderValue::from_static("0"));
                    let _ = send.send_trailers(trailers);
                });
            }
        });

        let client = Arc::new(TelemetryClient::new());
        let mut state_rx = client.subscribe_state();
        client.configure(true, "test-pass-123", &format!("127.0.0.1:{port}"));

        let c_run = Arc::clone(&client);
        let client_task = tokio::spawn(async move {
            c_run.run_loop().await;
        });

        let got = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(st) = state_rx.borrow_and_update().clone() {
                    return st;
                }
                state_rx.changed().await.expect("state channel");
            }
        })
        .await
        .expect("received telemetry frame in time");

        assert_eq!(client.status(), TelemetryStatus::Live);
        assert_eq!(got.seq, 777);
        assert!(got.in_game);
        assert!(got.in_ship);
        assert!(got.is_pilot);
        assert_eq!(got.ship, "Drake Caterpillar");
        assert_eq!(got.system, "Stanton");
        assert_eq!(got.loc, "Pyro Gateway");
        assert_eq!(got.phase, "qt");
        assert_eq!(got.qt_state, "traveling");
        assert_eq!(got.qt_dest, "Port Tressler");
        assert_eq!(got.h2_pct, Some(88));
        assert_eq!(got.qt_pct, Some(72));
        assert_eq!(got.uec, Some(500_000));
        assert_eq!(got.session_profit, Some(0));

        client.stop();
        let _ = tokio::time::timeout(Duration::from_secs(2), client_task).await;
        server_task.abort();
    }

    #[tokio::test]
    async fn loopback_mock_h2c_gzip_frame_and_auth_error() {
        // 1) Verify gzip-compressed frame over h2c + trailing grpc-status: 16 -> AuthErr.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("local addr").port();

        let mut pb = Vec::new();
        let mut hdr = Vec::new();
        enc_varint_field(&mut hdr, 1, 901);
        enc_bytes_field(&mut pb, 1, &hdr);
        let mut game = Vec::new();
        enc_varint_field(&mut game, 1, 3);
        enc_bytes_field(&mut pb, 9, &game);

        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(&pb).expect("gz write");
        let compressed = gz.finish().expect("gz finish");

        let mut grpc_gz = Vec::with_capacity(5 + compressed.len());
        grpc_gz.push(1u8);
        grpc_gz.extend_from_slice(&(compressed.len() as u32).to_be_bytes());
        grpc_gz.extend_from_slice(&compressed);

        let server_task = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.expect("accept");
            let mut h2_srv = h2::server::handshake(sock).await.expect("h2 handshake");
            while let Some(Ok((req, mut respond))) = h2_srv.accept().await {
                let frame = grpc_gz.clone();
                tokio::spawn(async move {
                    let mut body = req.into_body();
                    while let Some(Ok(_)) = body.data().await {}
                    let resp = http::Response::builder()
                        .status(200)
                        .header("content-type", "application/grpc")
                        .body(())
                        .expect("resp");
                    let mut send = respond.send_response(resp, false).expect("send resp");
                    send.send_data(Bytes::from(frame), false).expect("send gz");
                    tokio::time::sleep(Duration::from_millis(80)).await;
                    let mut trailers = http::HeaderMap::new();
                    trailers.insert("grpc-status", http::HeaderValue::from_static("16"));
                    let _ = send.send_trailers(trailers);
                });
            }
        });

        let client = Arc::new(TelemetryClient::new());
        let mut status_rx = client.subscribe_status();
        client.configure(true, "bad-pass", &format!("127.0.0.1:{port}"));
        let c_run = Arc::clone(&client);
        let client_task = tokio::spawn(async move { c_run.run_loop().await });

        let mut saw_live = false;
        let saw_auth_err = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let cur = *status_rx.borrow_and_update();
                if cur == TelemetryStatus::Live {
                    saw_live = true;
                }
                if cur == TelemetryStatus::AuthErr {
                    return true;
                }
                status_rx.changed().await.expect("status channel");
            }
        })
        .await
        .expect("observed AuthErr in time");

        assert!(saw_live);
        assert!(saw_auth_err);

        client.stop();
        let _ = tokio::time::timeout(Duration::from_secs(2), client_task).await;
        server_task.abort();
    }

    #[test]
    fn contract_latch_and_session_profit_and_phase_hysteresis() {
        let mut dec = TelemetryDecoder::new();

        // Frame 1: actor with UEC=100_000 and contract rev 1 with full details.
        let mut f1 = RawTelFrame {
            seq: 1,
            game_state: 3,
            has_actor: true,
            uec: Some(100_000),
            has_contract: true,
            contract_rev: 1,
            contract_details: Some(TelemetryContract {
                id: "m1".into(),
                rev: 0,
                title: "Haul Beryl".into(),
                giver: "Covalex".into(),
                obj: "Deliver to Orison".into(),
                objs: vec!["Deliver to Orison".into()],
                done: 0,
                total: 1,
                ends_ms: 0,
            }),
            has_vehicle: true,
            locomotion: 3,
            is_landed: Some(false),
            alt_m: Some(24_000.0),
            ..Default::default()
        };
        let s1 = dec.absorb_frame(f1.clone(), 1000);
        assert_eq!(s1.session_profit, Some(0));
        assert_eq!(s1.contract.as_ref().map(|c| c.rev), Some(1));
        assert_eq!(s1.phase, "atmo");

        // Frame 2: same rev 1 WITHOUT details -> ContractLatch retains details!
        // Also altitude 26 km stays in "atmo" thanks to Schmitt hysteresis (28 km exit threshold).
        f1.seq = 2;
        f1.uec = Some(145_000);
        f1.contract_details = None;
        f1.alt_m = Some(26_000.0);
        let s2 = dec.absorb_frame(f1.clone(), 1200);
        assert_eq!(s2.session_profit, Some(45_000));
        assert_eq!(s2.contract.as_ref().map(|c| c.title.as_str()), Some("Haul Beryl"));
        assert_eq!(s2.phase, "atmo");

        // Frame 3: altitude 29 km transitions to "orbit"; new rev 2 without details clears stale latch.
        f1.seq = 3;
        f1.alt_m = Some(29_000.0);
        f1.contract_rev = 2;
        let s3 = dec.absorb_frame(f1.clone(), 1400);
        assert_eq!(s3.phase, "orbit");
        assert!(s3.contract.is_none());

        // Frame 4: altitude drops back to 26 km -> stays "orbit" (needs < 25 km to enter "atmo").
        f1.seq = 4;
        f1.alt_m = Some(26_000.0);
        let s4 = dec.absorb_frame(f1, 1600);
        assert_eq!(s4.phase, "orbit");
    }

    #[test]
    fn truncated_and_malformed_protobuf_never_panics() {
        let cases: &[&[u8]] = &[
            &[],
            &[0xFF; 16],                       // invalid >64-bit varint
            &[0x0A, 0xFF, 0xFF, 0xFF, 0xFF],   // length > remaining
            &[0x1A, 0x05, 0x12, 0x03, 0x5D, 0x00], // truncated f32 in vehicle
            &[0x4A, 0x04, 0x2A, 0x02, 0x3A, 0xFF], // truncated debug info
            &[0x06, 0x07],                     // unknown wire types 6 & 7
        ];
        for bytes in cases {
            let _ = decode_response_frame(bytes);
        }
    }

    #[tokio::test]
    async fn diagnose_telemetry_checks_loopback_port_and_passphrase() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let accept_task = tokio::spawn(async move {
            loop {
                if listener.accept().await.is_err() {
                    break;
                }
            }
        });

        let addr = format!("127.0.0.1:{port}");
        // Without live_status confirmation, open port + valid passphrase is amber (not green).
        let unverified = diagnose_telemetry(&addr, "valid-ascii-pass", crate::Lang::En).await;
        assert_eq!(unverified.len(), 3);
        assert!(unverified[1].ok);
        assert!(!unverified[2].ok);
        assert!(unverified[2].warn);

        // Live status + open port -> green.
        let verified = diagnose_telemetry_with_context(
            &addr,
            "valid-ascii-pass",
            crate::Lang::En,
            Some(TelemetryStatus::Live),
            "",
        )
        .await;
        assert!(verified[1].ok);
        assert!(verified[2].ok);
        assert!(!verified[2].warn);

        // AuthErr -> red even when port is open.
        let rejected = diagnose_telemetry_with_context(
            &addr,
            "valid-ascii-pass",
            crate::Lang::De,
            Some(TelemetryStatus::AuthErr),
            "",
        )
        .await;
        assert!(!rejected[2].ok);
        assert!(!rejected[2].warn);
        assert!(rejected[2].text.contains("abgelehnt"));

        accept_task.abort();

        let bad_pass_lines =
            diagnose_telemetry("evil.host:1", "bad\npass", crate::Lang::De).await;
        assert_eq!(bad_pass_lines.len(), 3);
        assert!(!bad_pass_lines[1].ok);
        assert!(bad_pass_lines[1].text.contains("127.0.0.1:1"));
        assert!(!bad_pass_lines[2].ok);
        assert!(!bad_pass_lines[2].warn);
    }

    #[test]
    fn debug_redacts_passphrase_and_uec_across_telemetry_types() {
        let cfg = TelemetryConfig {
            enabled: true,
            passphrase: "my-secret-grpc-passphrase".to_string(),
            addr: "127.0.0.1:2942".to_string(),
        };
        let cfg_dbg = format!("{cfg:?}");
        assert!(cfg_dbg.contains("passphrase: \"<redacted>\""));
        assert!(!cfg_dbg.contains("my-secret-grpc-passphrase"));

        let empty_cfg_dbg = format!("{:?}", TelemetryConfig::default());
        assert!(empty_cfg_dbg.contains("passphrase: \"\""));

        let state = TelemetryState {
            uec: Some(98_765_432),
            ..Default::default()
        };
        let state_dbg = format!("{state:?}");
        assert!(state_dbg.contains("uec: Some(\"<redacted>\")"));
        assert!(!state_dbg.contains("98765432"));

        let none_state_dbg = format!("{:?}", TelemetryState::default());
        assert!(none_state_dbg.contains("uec: None"));

        let raw = RawTelFrame {
            game_state: 3,
            uec: Some(55_443_322),
            ..Default::default()
        };
        let raw_dbg = format!("{raw:?}");
        assert!(raw_dbg.contains("uec: Some(\"<redacted>\")"));
        assert!(!raw_dbg.contains("55443322"));

        let mut dec = TelemetryDecoder::new();
        let _ = dec.absorb_frame(raw, 1000);
        let dec_dbg = format!("{dec:?}");
        assert!(dec_dbg.contains("session_start_uec: Some(\"<redacted>\")"));
        assert!(!dec_dbg.contains("55443322"));
    }

    #[test]
    fn stop_visit_tracker_repeat_stops_do_not_auto_skip_mid_air() {
        let mut vt = StopVisitTracker::new();
        let airborne = TelemetryState {
            in_game: true,
            in_ship: true,
            loc: "Stanton System".into(),
            phase: "orbit".into(),
            landed: Some(false),
            gear: 1,
            speed_ms: Some(180.0),
            ..Default::default()
        };

        // Loop route: Area18 (step 0) -> Lorville (step 1) -> Area18 (step 2)
        // Step 0 traded & departed:
        vt.mark_trade_step("loop-1", "Area18", 0, "Area18");
        vt.mark_trade("loop-1", "Area18", "Area18");
        assert!(vt.update("loop-1", "Area18", 0, &airborne, 1000));
        assert!(vt.is_departed("loop-1", 0));

        // Step 1 traded & departed:
        vt.mark_trade_step("loop-1", "Lorville", 1, "Lorville");
        assert!(vt.update("loop-1", "Lorville", 1, &airborne, 5000));
        assert!(vt.is_departed("loop-1", 1));

        // Now advancing to step 2 (repeat stop Area18) while still airborne MUST NOT auto-skip!
        assert!(!vt.update("loop-1", "Area18", 2, &airborne, 6000));
        assert!(!vt.is_departed("loop-1", 2));
        assert!(!vt.has_visited_or_traded("loop-1", 2));

        // Only after trading on step 2 itself and lifting off does step 2 depart.
        vt.mark_trade_step("loop-1", "Area18", 2, "Area18");
        assert!(vt.has_visited_or_traded("loop-1", 2));
        assert!(vt.update("loop-1", "Area18", 2, &airborne, 9000));
        assert!(vt.is_departed("loop-1", 2));
    }

    #[test]
    fn decode_flight_preserves_proto3_zero_boost() {
        let mut flt_inst = Vec::new();
        // field 5 (boost) present as empty submessage -> Proto3 omitted 0.0% boost.
        enc_bytes_field(&mut flt_inst, 5, &[]);
        let mut flt = Vec::new();
        enc_bytes_field(&mut flt, 3, &flt_inst);
        let mut veh_in = Vec::new();
        enc_bytes_field(&mut veh_in, 8, &flt);
        let mut veh = Vec::new();
        enc_bytes_field(&mut veh, 2, &veh_in);
        let mut frame = Vec::new();
        enc_bytes_field(&mut frame, 3, &veh);

        let raw = decode_response_frame(&frame);
        assert_eq!(raw.boost_pct, Some(0.0));

        let mut dec = TelemetryDecoder::new();
        let st = dec.apply_frame(&frame, 1000);
        assert_eq!(st.boost_pct, Some(0));
    }

    #[test]
    fn configure_skips_unchanged_and_proc_matcher_ignores_lug() {
        let client = TelemetryClient::new();
        client.configure(true, "pass1", "127.0.0.1:2942");
        let rx = client.cfg_tx.subscribe();
        assert!(!rx.has_changed().unwrap());

        // Identical configure call (e.g. UI focus-blur) must NOT mark cfg_rx changed.
        client.configure(true, "pass1", "127.0.0.1:2942");
        assert!(!rx.has_changed().unwrap());

        // Real change marks cfg_rx changed.
        client.configure(true, "pass2", "127.0.0.1:2942");
        assert!(rx.has_changed().unwrap());

        #[cfg(unix)]
        {
            assert!(is_sc_proc_match("StarCitizen.exe\n", ""));
            assert!(is_sc_proc_match(
                "wine64-preload",
                "Z:\\Games\\StarCitizen\\LIVE\\Bin64\\StarCitizen.exe\0-no_login_dialog"
            ));
            assert!(!is_sc_proc_match("starcitizen-lug\n", "bash /usr/bin/starcitizen-lug"));
            assert!(!is_sc_proc_match("cargodeck", "/opt/starcitizen/helper"));
        }
    }

    #[tokio::test]
    async fn run_loop_sets_waiting_before_session_and_clears_state_on_reconfigure() {
        // Bind a quiet listener that accepts TCP but never completes h2 handshake so run_session stays pending.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let hold_task = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((sock, _)) = listener.accept().await {
                held.push(sock);
            }
        });

        let client = Arc::new(TelemetryClient::new());
        let mut status_rx = client.subscribe_status();
        let c_run = Arc::clone(&client);
        let loop_task = tokio::spawn(async move { c_run.run_loop().await });

        client.configure(true, "valid-pass", &format!("127.0.0.1:{port}"));

        // Even while run_session is blocked in h2 handshake, status MUST already be Waiting (not Off).
        let got_wait = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if *status_rx.borrow_and_update() == TelemetryStatus::Waiting {
                    return true;
                }
                status_rx.changed().await.expect("status channel");
            }
        })
        .await
        .expect("Waiting status emitted before session");
        assert!(got_wait);
        assert!(client.latest().is_none());

        client.stop();
        let _ = tokio::time::timeout(Duration::from_secs(2), loop_task).await;
        hold_task.abort();
    }

    #[test]
    fn deep_space_omitted_or_zero_altitude_is_orbit_not_atmo() {
        // Protobuf deep-space frame: FlightInstruments present, field 6 (altitude) & field 7 (radar) omitted.
        let mut flt_inst = Vec::new();
        enc_f32_field(&mut flt_inst, 1, 220.0); // speed_ms
        enc_f32_field(&mut flt_inst, 2, 0.90);  // h2_fuel
        enc_f32_field(&mut flt_inst, 3, 0.85);  // qt_fuel
        let mut flt = Vec::new();
        enc_bytes_field(&mut flt, 1, &[]); // is_landed=false
        enc_bytes_field(&mut flt, 3, &flt_inst);

        let mut veh_in = Vec::new();
        enc_bytes_field(&mut veh_in, 1, b"C2 Hercules");
        enc_bytes_field(&mut veh_in, 8, &flt);
        let mut veh = Vec::new();
        enc_bytes_field(&mut veh, 2, &veh_in);

        let mut actor_st = Vec::new();
        enc_varint_field(&mut actor_st, 1, 3); // seated
        let mut actor = Vec::new();
        enc_bytes_field(&mut actor, 2, &actor_st);

        let mut game = Vec::new();
        enc_varint_field(&mut game, 1, 3); // InGame

        let mut frame = Vec::new();
        enc_bytes_field(&mut frame, 3, &veh);
        enc_bytes_field(&mut frame, 6, &actor);
        enc_bytes_field(&mut frame, 9, &game);

        let raw = decode_response_frame(&frame);
        assert_eq!(raw.alt_m, None);
        assert_eq!(raw.radar_alt_m, None);

        let mut dec = TelemetryDecoder::new();
        let st = dec.apply_frame(&frame, 1000);
        assert_eq!(st.phase, "orbit");
        assert_eq!(st.alt_m, None);

        // Explicit 0.0 altitude in deep space (no radar_alt_m) and non-finite altitudes also stay "orbit".
        let mut raw_zero = raw.clone();
        raw_zero.alt_m = Some(0.0);
        raw_zero.radar_alt_m = None;
        assert_eq!(compute_phase(&raw_zero, ""), "orbit");
        assert_eq!(compute_phase(&raw_zero, "atmo"), "orbit");

        let mut raw_nan = raw.clone();
        raw_nan.alt_m = Some(f32::NAN);
        assert_eq!(compute_phase(&raw_nan, "atmo"), "orbit");
        raw_nan.alt_m = Some(f32::NEG_INFINITY);
        assert_eq!(compute_phase(&raw_nan, "atmo"), "orbit");

        // Sea-level altitude 0.0 WITH radar_alt_m present IS low planetary flight ("atmo").
        raw_zero.radar_alt_m = Some(10.0);
        assert_eq!(compute_phase(&raw_zero, ""), "atmo");
    }

    #[test]
    fn read_tag_rejects_over_32bit_and_field_zero() {
        // Field number 0 (tags 0..=7) must be rejected.
        for wt in 0..=7u8 {
            let mut pos = 0;
            assert_eq!(read_tag(&[wt], &mut pos), None);
        }

        // Tags > u32::MAX must be rejected rather than truncating into a valid field number.
        let mut over32 = Vec::new();
        enc_varint(&mut over32, (1u64 << 32) | (1u64 << 3) | 2);
        let mut pos = 0;
        assert_eq!(read_tag(&over32, &mut pos), None);

        // Ensure decode_response_frame does not alias a >32-bit tag into header field 1 (seq).
        let mut malicious = Vec::new();
        enc_varint(&mut malicious, (1u64 << 35) | (1u64 << 3) | 2);
        let mut hdr = Vec::new();
        enc_varint_field(&mut hdr, 1, 999);
        enc_varint(&mut malicious, hdr.len() as u64);
        malicious.extend_from_slice(&hdr);
        let raw = decode_response_frame(&malicious);
        assert_eq!(raw.seq, 0);

        // Max valid 32-bit tag ((2^29 - 1) << 3 | 2) succeeds.
        let mut max_valid = Vec::new();
        enc_varint(&mut max_valid, (0x1FFF_FFFF_u64 << 3) | 2);
        let mut pos = 0;
        assert_eq!(read_tag(&max_valid, &mut pos), Some((0x1FFF_FFFF, 2)));
    }

    #[test]
    fn stop_visit_tracker_sys_guard_airborne_standup_and_away_from_next() {
        let mut vt = StopVisitTracker::new();

        // Cross-system Gateway collision: standing at Pyro Gateway in Nyx must NOT visit Stanton stop.
        let on_foot_nyx_gw = TelemetryState {
            in_game: true,
            in_ship: false,
            system: "Nyx".into(),
            loc: "Pyro Gateway".into(),
            phase: "ground".into(),
            ..Default::default()
        };
        for i in 0..=6 {
            assert!(!vt.update_with_sys(
                "r-gw",
                "Pyro Gateway",
                0,
                &on_foot_nyx_gw,
                i * 4000,
                "Stanton"
            ));
        }
        assert!(!vt.has_visited_or_traded("r-gw", 0));

        // Standing up inside a flying ship (in_ship=false, landed=Some(false)) must NOT accumulate on-foot time.
        let standing_airborne = TelemetryState {
            in_game: true,
            in_ship: false,
            landed: Some(false),
            system: "Stanton".into(),
            loc: "Pyro Gateway".into(),
            phase: "ground".into(),
            ..Default::default()
        };
        for i in 0..=6 {
            assert!(!vt.update_with_sys(
                "r-gw",
                "Pyro Gateway",
                0,
                &standing_airborne,
                30_000 + i * 4000,
                "Stanton"
            ));
        }
        assert!(!vt.has_visited_or_traded("r-gw", 0));

        // away_from_next tracking prevents immediate AutoStep when already parked at Stop 1 or after Prev.
        vt.note_away_from_next("r-gw", 0, true);
        assert!(!vt.was_away_from_next("r-gw", 0));
        vt.note_away_from_next("r-gw", 0, false);
        assert!(vt.was_away_from_next("r-gw", 0));
        // Rewinding clears away_from_next for step >= target.
        vt.rewind_to("r-gw", 0);
        assert!(!vt.was_away_from_next("r-gw", 0));
        // Route change also clears away_from_next.
        vt.note_away_from_next("r-gw", 0, false);
        assert!(vt.was_away_from_next("r-gw", 0));
        vt.note_away_from_next("r-other", 0, true);
        assert!(!vt.was_away_from_next("r-gw", 0));
    }

    #[test]
    fn publish_state_deduplicates_repeated_none() {
        let client = TelemetryClient::new();
        let mut rx = client.subscribe_state();
        let mut calls = 0usize;

        // Already None -> redundant publish_state(None) is a no-op.
        client.publish_state(None, &mut |_| calls += 1);
        assert_eq!(calls, 0);
        assert!(!rx.has_changed().unwrap());

        // Publishing Some notifies callback + watch subscribers.
        client.publish_state(Some(TelemetryState::default()), &mut |_| calls += 1);
        assert_eq!(calls, 1);
        assert!(rx.has_changed().unwrap());
        let _ = rx.borrow_and_update();

        // Transitioning Some -> None notifies once; subsequent None is suppressed.
        client.publish_state(None, &mut |_| calls += 1);
        assert_eq!(calls, 2);
        assert!(rx.has_changed().unwrap());
        let _ = rx.borrow_and_update();

        client.publish_state(None, &mut |_| calls += 1);
        assert_eq!(calls, 2);
        assert!(!rx.has_changed().unwrap());
    }

    #[test]
    fn stop_visit_tracker_rejects_empty_and_cross_system_gateway_trades() {
        let mut vt = StopVisitTracker::new();

        // Empty shop or empty stop name must NOT mark trade_ok.
        vt.mark_trade("r1", "Area18", "");
        vt.mark_trade("r1", "", "Area18");
        vt.mark_trade_step("r1", "Area18", 0, "");
        vt.mark_trade_step("r1", "", 0, "Area18");
        vt.mark_trade_step_with_sys("r1", 0, "Area18", "Stanton", "");
        vt.mark_trade_step_with_sys("r1", 0, "", "Stanton", "Area18");
        assert!(!vt.has_visited_or_traded("r1", 0));

        // Cross-system Gateway mismatch (Stanton Pyro Gateway trade vs Nyx Pyro Gateway stop) rejected.
        vt.mark_trade_step_with_sys("r-gw", 0, "Pyro Gateway", "Nyx", "Stanton_PyroGateway");
        vt.mark_trade_step_with_sys("r-gw", 0, "Pyro Gateway", "Nyx", "Pyro Gateway (Stanton)");
        assert!(!vt.has_visited_or_traded("r-gw", 0));

        // Matching system Gateway trade accepted.
        vt.mark_trade_step_with_sys("r-gw", 0, "Pyro Gateway", "Stanton", "Stanton_PyroGateway");
        assert!(vt.has_visited_or_traded("r-gw", 0));
        vt.mark_trade_step_with_sys("r-gw2", 0, "Pyro Gateway", "Nyx", "Pyro Gateway (Nyx)");
        assert!(vt.has_visited_or_traded("r-gw2", 0));
    }

    #[test]
    fn decode_response_frame_leaves_non_finite_optional_floats_none() {
        let mut boost = Vec::new();
        enc_f32_field(&mut boost, 3, f32::NAN);

        let mut flt_inst = Vec::new();
        enc_f32_field(&mut flt_inst, 1, f32::NAN); // speed_ms
        enc_f32_field(&mut flt_inst, 2, f32::INFINITY); // h2_fuel
        enc_f32_field(&mut flt_inst, 3, f32::NEG_INFINITY); // qt_fuel
        enc_bytes_field(&mut flt_inst, 5, &boost); // boost_pct
        enc_f32_field(&mut flt_inst, 6, f32::NAN); // alt_m
        enc_f32_field(&mut flt_inst, 7, f32::INFINITY); // radar_alt_m
        enc_f32_field(&mut flt_inst, 9, f32::NAN); // atmo (non-optional -> 0.0)
        let mut flt = Vec::new();
        enc_bytes_field(&mut flt, 3, &flt_inst);

        let mut sh = Vec::new();
        enc_f32_field(&mut sh, 1, f32::NAN); // shield
        enc_f32_field(&mut sh, 2, f32::INFINITY); // shield face (dropped)
        enc_f32_field(&mut sh, 2, 0.5); // valid shield face (kept)

        let mut qt = Vec::new();
        enc_f32_field(&mut qt, 2, f32::NAN); // qt_spool -> 0.0
        enc_f32_field(&mut qt, 3, f32::INFINITY); // qt_calib -> 0.0
        enc_f32_field(&mut qt, 5, f32::NAN); // qt_eta -> None
        enc_f64_field(&mut qt, 6, f64::INFINITY); // qt_dist_m -> None

        let mut veh_in = Vec::new();
        enc_bytes_field(&mut veh_in, 8, &flt);
        enc_bytes_field(&mut veh_in, 10, &sh);
        enc_f32_field(&mut veh_in, 11, f32::NAN); // health -> None
        enc_bytes_field(&mut veh_in, 13, &qt);
        let mut veh = Vec::new();
        enc_bytes_field(&mut veh, 2, &veh_in);

        let mut o2 = Vec::new();
        enc_f32_field(&mut o2, 1, f32::NAN);
        enc_f32_field(&mut o2, 2, 100.0);
        let mut vitals = Vec::new();
        enc_bytes_field(&mut vitals, 2, &o2);
        enc_f32_field(&mut vitals, 7, f32::NAN); // grav -> None
        let mut env = Vec::new();
        enc_f32_field(&mut env, 1, f32::NAN); // ext_temp -> None
        enc_f32_field(&mut env, 2, f32::INFINITY); // rad_rate -> None
        let mut actor = Vec::new();
        enc_bytes_field(&mut actor, 1, &vitals);
        enc_bytes_field(&mut actor, 3, &env);

        let mut net = Vec::new();
        enc_f32_field(&mut net, 1, f32::NAN); // ping_ms -> None
        enc_f32_field(&mut net, 2, f32::INFINITY); // loss_pct -> None
        let mut srv = Vec::new();
        enc_f32_field(&mut srv, 1, f32::NAN); // server_fps -> None
        let mut dbg = Vec::new();
        enc_bytes_field(&mut dbg, 7, &net);
        enc_bytes_field(&mut dbg, 8, &srv);
        let mut game = Vec::new();
        enc_bytes_field(&mut game, 5, &dbg);

        let mut frame = Vec::new();
        enc_bytes_field(&mut frame, 3, &veh);
        enc_bytes_field(&mut frame, 6, &actor);
        enc_bytes_field(&mut frame, 9, &game);

        let raw = decode_response_frame(&frame);
        assert_eq!(raw.speed_ms, None);
        assert_eq!(raw.h2_fuel, None);
        assert_eq!(raw.qt_fuel, None);
        assert_eq!(raw.boost_pct, None);
        assert_eq!(raw.alt_m, None);
        assert_eq!(raw.radar_alt_m, None);
        assert_eq!(raw.atmo, 0.0);
        assert_eq!(raw.shield, None);
        assert_eq!(raw.shield_faces, vec![0.5]);
        assert_eq!(raw.health, None);
        assert_eq!(raw.qt_spool, 0.0);
        assert_eq!(raw.qt_calib, 0.0);
        assert_eq!(raw.qt_eta, None);
        assert_eq!(raw.qt_dist_m, None);
        assert_eq!(raw.o2_pct, None);
        assert_eq!(raw.grav, None);
        assert_eq!(raw.ext_temp, None);
        assert_eq!(raw.rad_rate, None);
        assert_eq!(raw.breathable, None);
        assert_eq!(raw.ping_ms, None);
        assert_eq!(raw.loss_pct, None);
        assert_eq!(raw.server_fps, None);
    }

    #[test]
    fn infer_system_matches_pyro_and_nyx_bodies_without_false_substrings() {
        for body in [
            "Monox",
            "Bloom",
            "Terminus",
            "Ignis",
            "Vatra",
            "Adir",
            "Fairo",
            "Fuego",
            "Vuur",
            "Pyro I",
            "Pyro II",
            "Pyro III",
            "Pyro IV",
            "Pyro V",
            "Pyro VI",
            "Pyro 1",
            "Pyro 2",
            "Pyro 3",
            "Pyro 4",
            "Pyro 5",
            "Pyro 6",
            "PyroI",
            "PyroII",
            "PyroIII",
            "PyroIV",
            "PyroV",
            "PyroVI",
            "Pyro5_Adir_Outpost",
        ] {
            assert_eq!(
                infer_system(&[body.to_string()], ""),
                "Pyro",
                "expected Pyro for {body}"
            );
        }

        for body in [
            "Delamar",
            "Levski",
            "Nyx I",
            "Nyx II",
            "Nyx III",
            "Nyx 1",
            "Nyx 2",
            "Nyx 3",
            "NyxI",
            "NyxII",
            "NyxIII",
            "Nyx_Levski_TDD",
        ] {
            assert_eq!(
                infer_system(&[body.to_string()], ""),
                "Nyx",
                "expected Nyx for {body}"
            );
        }

        // Gateways alone and unrelated substrings must never false-match.
        for non_match in [
            "Pyro Gateway",
            "Nyx Gateway",
            "Stanton-Pyro Jump Point",
            "Nadir Outpost",
            "Adira Station",
            "Blooming Gardens",
            "Fairgrounds",
            "Onyx Facility",
        ] {
            assert_eq!(
                infer_system(&[non_match.to_string()], ""),
                "",
                "unexpected system match for {non_match}"
            );
        }
        assert_eq!(
            infer_system(&["Pyro Gateway".into(), "Bloom".into()], ""),
            "Pyro"
        );
        assert_eq!(
            infer_system(&["Nyx Gateway".into(), "Adir".into()], ""),
            "Pyro"
        );
        assert_eq!(
            infer_system(&["Pyro Gateway".into(), "NyxII".into()], ""),
            "Nyx"
        );
    }

    #[test]
    fn session_profit_ignores_zero_uec_and_resets_on_disconnect_menu_and_shard_change() {
        let mut dec = TelemetryDecoder::new();

        // Transient uec == 0 or omitted uec during spawn must never latch 0.
        let s0 = dec.absorb_frame(
            RawTelFrame {
                game_state: 3,
                has_actor: true,
                uec: Some(0),
                shard_name: "live-eu-01".into(),
                ..Default::default()
            },
            1000,
        );
        assert_eq!(s0.session_profit, None);

        // In-menu frame must not latch session_start_uec.
        let s_menu = dec.absorb_frame(
            RawTelFrame {
                game_state: 3,
                menu_open: true,
                has_actor: true,
                uec: Some(1_000_000),
                shard_name: "live-eu-01".into(),
                ..Default::default()
            },
            1100,
        );
        assert_eq!(s_menu.session_profit, None);

        // First positive in-game non-menu frame latches baseline cleanly.
        let s1 = dec.absorb_frame(
            RawTelFrame {
                game_state: 3,
                menu_open: false,
                has_actor: true,
                uec: Some(2_000_000),
                shard_name: "live-eu-01".into(),
                ..Default::default()
            },
            1200,
        );
        assert_eq!(s1.session_profit, Some(0));

        // Transient zero frame mid-session must not produce a fake -2M session_profit.
        let s_zero = dec.absorb_frame(
            RawTelFrame {
                game_state: 3,
                has_actor: true,
                uec: Some(0),
                shard_name: "live-eu-01".into(),
                ..Default::default()
            },
            1300,
        );
        assert_eq!(s_zero.session_profit, None);

        // Profit resumes accurately on the same shard.
        let s2 = dec.absorb_frame(
            RawTelFrame {
                game_state: 3,
                has_actor: true,
                uec: Some(2_150_000),
                shard_name: "live-eu-01".into(),
                ..Default::default()
            },
            1400,
        );
        assert_eq!(s2.session_profit, Some(150_000));

        // Switching to a different shard resets session_start_uec (no fake LIVE/PTU delta).
        let s_shard = dec.absorb_frame(
            RawTelFrame {
                game_state: 3,
                has_actor: true,
                uec: Some(15_000_000),
                shard_name: "ptu-us-02".into(),
                ..Default::default()
            },
            1500,
        );
        assert_eq!(s_shard.session_profit, Some(0));

        // Returning to main menu (game_state != 3) clears baseline.
        let s_out = dec.absorb_frame(
            RawTelFrame {
                game_state: 1,
                has_actor: false,
                uec: None,
                ..Default::default()
            },
            1600,
        );
        assert_eq!(s_out.session_profit, None);
        let s_reenter = dec.absorb_frame(
            RawTelFrame {
                game_state: 3,
                has_actor: true,
                uec: Some(5_000_000),
                shard_name: "live-eu-01".into(),
                ..Default::default()
            },
            1700,
        );
        assert_eq!(s_reenter.session_profit, Some(0));

        // reset_session() on stream disconnect also clears baseline.
        dec.reset_session();
        let s_after_dc = dec.absorb_frame(
            RawTelFrame {
                game_state: 3,
                has_actor: true,
                uec: Some(9_000_000),
                shard_name: "live-eu-01".into(),
                ..Default::default()
            },
            1800,
        );
        assert_eq!(s_after_dc.session_profit, Some(0));
    }

    #[test]
    fn infer_system_handles_rr_jp_reversed_gateways_underscores_and_stanton_moons() {
        assert_eq!(infer_system(&["RR_JP_Stanton_Pyro".into()], ""), "Stanton");
        assert_eq!(infer_system(&["RR_JP_Pyro_Stanton".into()], ""), "Pyro");
        assert_eq!(infer_system(&["RR_JP_Nyx_Pyro".into()], ""), "Nyx");
        assert_eq!(infer_system(&["RR_JP_StantonPyro".into()], ""), "Stanton");
        assert_eq!(infer_system(&["RR_JP_Stanton_Terra".into()], ""), "Stanton");
        assert_eq!(infer_system(&["RR_JP_Terra_Stanton".into()], ""), "");
        assert_eq!(
            infer_system(&["Stanton System".into(), "RR_JP_Terra_Stanton".into()], ""),
            "Stanton"
        );

        assert_eq!(infer_system(&["Pyro-Gateway".into()], ""), "");
        assert_eq!(infer_system(&["Stanton-Pyro Jump-Point".into()], ""), "");
        assert_eq!(infer_system(&["Gateway - Pyro".into()], ""), "");
        assert_eq!(infer_system(&["Jump Point: Stanton".into()], ""), "");
        assert_eq!(infer_system(&["Gateway - Pyro (Stanton)".into()], ""), "Stanton");
        assert_eq!(infer_system(&["Jump Point: Stanton (Pyro)".into()], ""), "Pyro");
        assert_eq!(infer_system(&["Jump-Point/Stanton-Pyro (Nyx)".into()], ""), "Nyx");

        // Underscore normalization allows \bnyx\b and Stanton moon/planet matching.
        assert_eq!(infer_system(&["Nyx_Outpost".into()], ""), "Nyx");
        assert_eq!(infer_system(&["Arc_Corp_Area18".into()], ""), "Stanton");
        for moon in [
            "Arial", "Aberdeen", "Magda", "Ita", "Cellin", "Daymar", "Yela", "Lyria", "Wala",
            "Calliope", "Clio", "Euterpe",
        ] {
            assert_eq!(
                infer_system(&[format!("{moon}_Outpost")], ""),
                "Stanton",
                "expected Stanton for {moon}"
            );
        }
        assert_eq!(infer_system(&["Orbital Station".into()], ""), "");
        assert_eq!(infer_system(&["Capital Ship".into()], ""), "");
    }

    #[test]
    fn absorb_frame_out_of_game_resets_health_contract_and_location() {
        let mut dec = TelemetryDecoder::new();
        let active = dec.absorb_frame(
            RawTelFrame {
                seq: 1,
                game_state: 3,
                has_debug: true,
                server_fps: Some(28.0),
                shard_name: "live-eu-01".into(),
                has_actor: true,
                has_contract: true,
                contract_rev: 3,
                contract_details: Some(TelemetryContract {
                    id: "c9".into(),
                    title: "Haul Gold".into(),
                    ..Default::default()
                }),
                loc_path: vec!["Stanton System".into(), "Everus Harbor".into()],
                ..Default::default()
            },
            1000,
        );
        assert_eq!(active.server_health, "green");
        assert_eq!(active.loc, "Everus Harbor");
        assert_eq!(active.system, "Stanton");
        assert!(active.contract.is_some());

        // Out-of-game frame carrying stale fields must reset latches and emit empty loc/system/health.
        let menu = dec.absorb_frame(
            RawTelFrame {
                seq: 2,
                game_state: 1,
                has_debug: true,
                server_fps: Some(5.0),
                shard_name: "live-eu-01".into(),
                has_actor: true,
                has_contract: true,
                contract_rev: 3,
                loc_path: vec!["Stanton System".into(), "Everus Harbor".into()],
                ..Default::default()
            },
            2000,
        );
        assert!(!menu.in_game);
        assert_eq!(menu.server_health, "");
        assert_eq!(menu.loc, "");
        assert!(menu.loc_path.is_empty());
        assert_eq!(menu.system, "");
        assert!(menu.contract.is_none());

        // Re-entering in-game latches fresh server health immediately (no carryover from old session).
        let back = dec.absorb_frame(
            RawTelFrame {
                seq: 3,
                game_state: 3,
                has_debug: true,
                server_fps: Some(6.0),
                shard_name: "live-eu-01".into(),
                has_actor: true,
                has_contract: true,
                contract_rev: 3,
                loc_path: vec!["Pyro".into(), "Ruin Station".into()],
                ..Default::default()
            },
            2500,
        );
        assert_eq!(back.server_health, "red");
        assert!(back.contract.is_none());
        assert_eq!(back.system, "Pyro");
        assert_eq!(back.loc, "Ruin Station");
    }
}
