use crate::i18n::{detect_os_lang, Lang};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const DEFAULT_URL: &str = "https://sccargodeck.com";
pub const DEFAULT_TEL_ADDR: &str = "127.0.0.1:2942";
pub const DEFAULT_DECK_PORT: u16 = 29430;
const MAX_CONFIG_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// Reserved virtual keys on Windows overlay navigation that must not collide with global overlay triggers.
const RESERVED_OVL_VKS: &[u32] = &[0x52, 0x4E, 0x25, 0x26, 0x27, 0x28, 0x0D];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShipLocEntry {
    #[serde(alias = "Ship", default)]
    pub ship: String,
    #[serde(alias = "Loc", default)]
    pub loc: String,
    #[serde(alias = "Sys", default)]
    pub sys: String,
    #[serde(alias = "Scu", default)]
    pub scu: i32,
    #[serde(alias = "Time", default)]
    pub time: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    pub url: String,
    pub code: String,
    pub mode: String,
    pub interval: u32,
    pub scan_key: String,
    pub auto_key: String,
    pub scan_vk: u32,
    pub auto_vk: u32,
    pub sounds: bool,
    pub notify: bool,
    pub autostart: bool,
    pub start_minimized: bool,
    pub lang: String,
    pub app_theme: String,
    pub pinned: bool,
    pub topmost: bool,
    pub compact: bool,
    pub pin_x: Option<i32>,
    pub pin_y: Option<i32>,
    pub overlay: bool,
    pub ovl_locked: bool,
    pub ovl_theme: String,
    pub ovl_opacity: u8,
    pub ovl_opacity_v: u8,
    pub ovl_ship_bar: bool,
    pub ovl_ghost: bool,
    pub ovl_autohide: bool,
    pub ovl_x: Option<i32>,
    pub ovl_y: Option<i32>,
    pub ovl_zone: String,
    pub ovl_zone_v: u8,
    pub ovl_monitor: String,
    pub ovl_zen: bool,
    pub ovl_oled: bool,
    pub ovl_exclude_capture: bool,
    pub ovl_key_vk: u32,
    pub lock_key_vk: u32,
    pub ovl_peek_vk: u32,
    pub ovl_key: String,
    pub lock_key: String,
    pub peek_key: String,
    pub audio_copilot: bool,
    pub deck_on: bool,
    pub deck_lan: bool,
    pub deck_port: u16,
    pub ship_locs: Vec<ShipLocEntry>,
    pub tel_on: bool,
    pub tel_pass: String,
    pub tel_addr: String,
    pub tel_speed_unit: String,
    pub tel_sync_ship: bool,
    pub tel_sync_loc: bool,
    pub tel_sync_session: bool,
    pub tel_sync_contract: bool,
    pub tel_sync_budget: bool,
    pub tel_autostep: bool,
    pub gamelog: bool,
    pub gamelog_path: String,
    pub last_seen_ver: String,
    pub pending_notes: BTreeMap<String, Vec<String>>,
    pub shot: String,
    pub screen: String,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Destructure all fields so adding a field forces an explicit decision on redaction.
        let Self {
            url,
            code,
            mode,
            interval,
            scan_key,
            auto_key,
            scan_vk,
            auto_vk,
            sounds,
            notify,
            autostart,
            start_minimized,
            lang,
            app_theme,
            pinned,
            topmost,
            compact,
            pin_x,
            pin_y,
            overlay,
            ovl_locked,
            ovl_theme,
            ovl_opacity,
            ovl_opacity_v,
            ovl_ship_bar,
            ovl_ghost,
            ovl_autohide,
            ovl_x,
            ovl_y,
            ovl_zone,
            ovl_zone_v,
            ovl_monitor,
            ovl_zen,
            ovl_oled,
            ovl_exclude_capture,
            ovl_key_vk,
            lock_key_vk,
            ovl_peek_vk,
            ovl_key,
            lock_key,
            peek_key,
            audio_copilot,
            deck_on,
            deck_lan,
            deck_port,
            ship_locs,
            tel_on,
            tel_pass,
            tel_addr,
            tel_speed_unit,
            tel_sync_ship,
            tel_sync_loc,
            tel_sync_session,
            tel_sync_contract,
            tel_sync_budget,
            tel_autostep,
            gamelog,
            gamelog_path,
            last_seen_ver,
            pending_notes,
            shot,
            screen,
        } = self;
        let code_redacted = if code.is_empty() { "" } else { "<redacted>" };
        let tel_pass_redacted = if tel_pass.is_empty() {
            ""
        } else {
            "<redacted>"
        };
        f.debug_struct("Config")
            .field("url", url)
            .field("code", &code_redacted)
            .field("mode", mode)
            .field("interval", interval)
            .field("scan_key", scan_key)
            .field("auto_key", auto_key)
            .field("scan_vk", scan_vk)
            .field("auto_vk", auto_vk)
            .field("sounds", sounds)
            .field("notify", notify)
            .field("autostart", autostart)
            .field("start_minimized", start_minimized)
            .field("lang", lang)
            .field("app_theme", app_theme)
            .field("pinned", pinned)
            .field("topmost", topmost)
            .field("compact", compact)
            .field("pin_x", pin_x)
            .field("pin_y", pin_y)
            .field("overlay", overlay)
            .field("ovl_locked", ovl_locked)
            .field("ovl_theme", ovl_theme)
            .field("ovl_opacity", ovl_opacity)
            .field("ovl_opacity_v", ovl_opacity_v)
            .field("ovl_ship_bar", ovl_ship_bar)
            .field("ovl_ghost", ovl_ghost)
            .field("ovl_autohide", ovl_autohide)
            .field("ovl_x", ovl_x)
            .field("ovl_y", ovl_y)
            .field("ovl_zone", ovl_zone)
            .field("ovl_zone_v", ovl_zone_v)
            .field("ovl_monitor", ovl_monitor)
            .field("ovl_zen", ovl_zen)
            .field("ovl_oled", ovl_oled)
            .field("ovl_exclude_capture", ovl_exclude_capture)
            .field("ovl_key_vk", ovl_key_vk)
            .field("lock_key_vk", lock_key_vk)
            .field("ovl_peek_vk", ovl_peek_vk)
            .field("ovl_key", ovl_key)
            .field("lock_key", lock_key)
            .field("peek_key", peek_key)
            .field("audio_copilot", audio_copilot)
            .field("deck_on", deck_on)
            .field("deck_lan", deck_lan)
            .field("deck_port", deck_port)
            .field("ship_locs", ship_locs)
            .field("tel_on", tel_on)
            .field("tel_pass", &tel_pass_redacted)
            .field("tel_addr", tel_addr)
            .field("tel_speed_unit", tel_speed_unit)
            .field("tel_sync_ship", tel_sync_ship)
            .field("tel_sync_loc", tel_sync_loc)
            .field("tel_sync_session", tel_sync_session)
            .field("tel_sync_contract", tel_sync_contract)
            .field("tel_sync_budget", tel_sync_budget)
            .field("tel_autostep", tel_autostep)
            .field("gamelog", gamelog)
            .field("gamelog_path", gamelog_path)
            .field("last_seen_ver", last_seen_ver)
            .field("pending_notes", pending_notes)
            .field("shot", shot)
            .field("screen", screen)
            .finish()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            url: DEFAULT_URL.to_string(),
            code: String::new(),
            mode: "hotkey".to_string(),
            interval: 5,
            scan_key: if cfg!(windows) {
                "ö".to_string()
            } else {
                "<ctrl>+ö".to_string()
            },
            auto_key: if cfg!(windows) {
                "ä".to_string()
            } else {
                "<ctrl>+ä".to_string()
            },
            scan_vk: 0x78, // F9 fallback when layout lacks ö
            auto_vk: 0x79, // F10 fallback
            sounds: true,
            notify: true,
            autostart: false,
            start_minimized: false,
            lang: String::new(),
            app_theme: "dark".to_string(),
            pinned: false,
            topmost: false,
            compact: false,
            pin_x: None,
            pin_y: None,
            overlay: false,
            ovl_locked: true,
            ovl_theme: "dark".to_string(),
            ovl_opacity: 60,
            ovl_opacity_v: 2,
            ovl_ship_bar: true,
            ovl_ghost: true,
            ovl_autohide: true,
            ovl_x: None,
            ovl_y: None,
            ovl_zone: "mid_right".to_string(),
            ovl_zone_v: 2,
            ovl_monitor: "auto".to_string(),
            ovl_zen: false,
            ovl_oled: false,
            ovl_exclude_capture: true,
            ovl_key_vk: 0x4F,  // O
            lock_key_vk: 0x4C, // L
            ovl_peek_vk: 0x77, // F8
            ovl_key: "<ctrl>+<alt>+o".to_string(),
            lock_key: "<ctrl>+<alt>+l".to_string(),
            peek_key: "<f8>".to_string(),
            audio_copilot: true,
            deck_on: false,
            deck_lan: false,
            deck_port: DEFAULT_DECK_PORT,
            ship_locs: Vec::new(),
            tel_on: false,
            tel_pass: String::new(),
            tel_addr: DEFAULT_TEL_ADDR.to_string(),
            tel_speed_unit: "kmh".to_string(),
            tel_sync_ship: true,
            tel_sync_loc: true,
            tel_sync_session: true,
            tel_sync_contract: true,
            tel_sync_budget: false,
            tel_autostep: true,
            gamelog: false,
            gamelog_path: String::new(),
            last_seen_ver: String::new(),
            pending_notes: BTreeMap::new(),
            shot: "auto".to_string(),
            screen: "auto".to_string(),
        }
    }
}

impl Config {
    /// Returns the OS-native config directory matching v1.14.1 (`%APPDATA%\CargoDeck` on Windows,
    /// `${XDG_CONFIG_HOME:-~/.config}/cargodeck` on Linux) so existing users keep pairing & settings.
    pub fn data_dir() -> PathBuf {
        #[cfg(windows)]
        {
            if let Ok(appdata) = std::env::var("APPDATA") {
                if !appdata.trim().is_empty() {
                    return PathBuf::from(appdata).join("CargoDeck");
                }
            }
            if let Ok(prof) = std::env::var("USERPROFILE") {
                return PathBuf::from(prof).join("AppData").join("Roaming").join("CargoDeck");
            }
            PathBuf::from(".").join("CargoDeck")
        }
        #[cfg(not(windows))]
        {
            Self::unix_data_dir_from_env(
                std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
                std::env::var("HOME").ok().as_deref(),
            )
        }
    }

    #[cfg(not(windows))]
    fn unix_data_dir_from_env(xdg: Option<&str>, home: Option<&str>) -> PathBuf {
        if let Some(xdg) = xdg.map(str::trim).filter(|s| !s.is_empty()) {
            return PathBuf::from(xdg).join("cargodeck");
        }
        if let Some(home) = home.map(str::trim).filter(|s| !s.is_empty()) {
            return PathBuf::from(home).join(".config").join("cargodeck");
        }
        #[cfg(unix)]
        {
            // Scope fallback directory to the current effective UID to prevent cross-user /tmp squatting.
            let uid = unsafe { libc::geteuid() };
            PathBuf::from(format!("/tmp/cargodeck-{uid}"))
        }
        #[cfg(not(unix))]
        {
            PathBuf::from("/tmp/cargodeck")
        }
    }

    pub fn config_path() -> PathBuf {
        Self::data_dir().join("scanner.json")
    }

    pub fn pending_path() -> PathBuf {
        Self::data_dir().join("pending.json")
    }

    pub fn effective_lang(&self) -> Lang {
        if let Ok(env_lang) = std::env::var("CD_LANG") {
            if let Some(l) = Lang::parse(&env_lang) {
                return l;
            }
        }
        Lang::parse(&self.lang).unwrap_or_else(detect_os_lang)
    }

    pub fn is_valid_code(&self) -> bool {
        is_valid_pair_code(&self.code)
    }

    pub fn load() -> Self {
        Self::load_from(&Self::config_path())
    }

    pub fn load_from(path: &Path) -> Self {
        #[cfg(unix)]
        if !verify_unix_config_path_for_read(path) {
            let mut cfg = Self::default();
            cfg.normalize();
            return cfg;
        }

        let file = match fs::File::open(path) {
            Ok(f) => f,
            Err(_) => {
                let mut cfg = Self::default();
                cfg.normalize();
                return cfg;
            }
        };

        let mut raw_bytes = Vec::new();
        if file
            .take(MAX_CONFIG_FILE_BYTES + 1)
            .read_to_end(&mut raw_bytes)
            .is_err()
        {
            let mut cfg = Self::default();
            cfg.normalize();
            return cfg;
        }

        let bak = path.with_extension("json.bak");
        if raw_bytes.len() as u64 > MAX_CONFIG_FILE_BYTES {
            quarantine_corrupt_config(path, &bak, None);
            let mut cfg = Self::default();
            cfg.normalize();
            return cfg;
        }

        let raw = match String::from_utf8(raw_bytes) {
            Ok(s) => s,
            Err(e) => {
                quarantine_corrupt_config(path, &bak, Some(e.as_bytes()));
                let mut cfg = Self::default();
                cfg.normalize();
                return cfg;
            }
        };

        let clean = raw.trim_start_matches('\u{feff}');
        match serde_json::from_str::<Value>(clean) {
            Ok(Value::Object(map)) => Self::from_raw_map(&map),
            _ => {
                quarantine_corrupt_config(path, &bak, Some(raw.as_bytes()));
                let mut cfg = Self::default();
                cfg.normalize();
                cfg
            }
        }
    }

    /// Parses BOTH Windows PascalCase and Linux snake_case `scanner.json` seamlessly,
    /// applying exact v1.12/v1.13/v1.14 migrations based on raw key presence.
    pub fn from_raw_map(map: &Map<String, Value>) -> Self {
        let mut c = Self::default();

        if let Some(v) = get_str(map, &["Url", "url"]) {
            c.url = v;
        }
        if let Some(v) = get_str(map, &["Code", "code"]) {
            c.code = v;
        }
        if let Some(v) = get_str(map, &["Mode", "mode"]) {
            c.mode = v;
        }
        if let Some(v) = get_i64(map, &["Interval", "interval"]) {
            c.interval = v.clamp(3, 60) as u32;
        }
        if let Some(v) = get_str(map, &["ScanKey", "scan_key"]) {
            c.scan_key = v;
        }
        if let Some(v) = get_str(map, &["AutoKey", "auto_key"]) {
            c.auto_key = v;
        }
        if let Some(v) = get_i64(map, &["ScanVk", "scan_vk"]) {
            if (1..=254).contains(&v) {
                c.scan_vk = v as u32;
            }
        }
        if let Some(v) = get_i64(map, &["AutoVk", "auto_vk"]) {
            if (1..=254).contains(&v) {
                c.auto_vk = v as u32;
            }
        }
        if let Some(v) = get_bool(map, &["Sounds", "sounds"]) {
            c.sounds = v;
        }
        if let Some(v) = get_bool(map, &["Notify", "notify"]) {
            c.notify = v;
        }
        if let Some(v) = get_bool(map, &["Autostart", "autostart"]) {
            c.autostart = v;
        }
        if let Some(v) = get_bool(map, &["StartMinimized", "start_minimized"]) {
            c.start_minimized = v;
        }
        if let Some(v) = get_str(map, &["Lang", "lang"]) {
            c.lang = v;
        }
        if let Some(v) = get_str(map, &["AppTheme", "app_theme"]) {
            c.app_theme = v;
        }
        if let Some(v) = get_bool(map, &["Pinned", "pinned"]) {
            c.pinned = v;
        }
        if let Some(v) = get_bool(map, &["TopMost", "topmost"]) {
            c.topmost = v;
        }
        if let Some(v) = get_bool(map, &["Compact", "compact"]) {
            c.compact = v;
        }
        c.pin_x = get_opt_coord(map, &["PinX", "pin_x"]);
        c.pin_y = get_opt_coord(map, &["PinY", "pin_y"]);
        if c.pin_x == Some(-1) && c.pin_y == Some(-1) {
            c.pin_x = None;
            c.pin_y = None;
        }

        if let Some(v) = get_bool(map, &["Overlay", "ovl_on"]) {
            c.overlay = v;
        }
        if let Some(v) = get_bool(map, &["OvlLocked", "ovl_locked"]) {
            c.ovl_locked = v;
        }
        if let Some(v) = get_str(map, &["OvlTheme", "ovl_theme"]) {
            c.ovl_theme = v;
        }
        if let Some(v) = get_i64(map, &["OvlOpacity", "ovl_opacity"]) {
            c.ovl_opacity = v.clamp(30, 98) as u8;
        }
        let op_ver = get_i64(map, &["OvlOpacityV", "ovl_opacity_v"]).unwrap_or(0);
        c.ovl_opacity_v = op_ver.clamp(0, 255) as u8;

        if let Some(v) = get_bool(map, &["OvlShipBar", "ovl_ship_bar"]) {
            c.ovl_ship_bar = v;
        }
        if let Some(v) = get_bool(map, &["OvlGhost", "ovl_ghost"]) {
            c.ovl_ghost = v;
        }
        if let Some(v) = get_bool(map, &["OvlAutoHide", "ovl_autohide"]) {
            c.ovl_autohide = v;
        }
        c.ovl_x = get_opt_coord(map, &["OvlX", "ovl_x"]);
        c.ovl_y = get_opt_coord(map, &["OvlY", "ovl_y"]);
        if c.ovl_x == Some(-1) && c.ovl_y == Some(-1) {
            c.ovl_x = None;
            c.ovl_y = None;
        }
        if let Some(v) = get_str(map, &["OvlZone", "ovl_zone"]) {
            c.ovl_zone = v;
        }
        let zone_ver = get_i64(map, &["OvlZoneV", "ovl_zone_v"]).unwrap_or(0);
        c.ovl_zone_v = zone_ver.clamp(0, 255) as u8;

        if let Some(v) = get_str(map, &["OvlMonitor", "ovl_monitor"]) {
            c.ovl_monitor = v;
        }
        if let Some(v) = get_bool(map, &["OvlZen", "ovl_zen"]) {
            c.ovl_zen = v;
        }
        if let Some(v) = get_bool(map, &["OvlOled", "ovl_oled"]) {
            c.ovl_oled = v;
        }
        if let Some(v) = get_bool(map, &["OvlExcludeCapture", "ovl_exclude_capture"]) {
            c.ovl_exclude_capture = v;
        }
        let mut has_ovl_key_vk = false;
        if let Some(v) = get_i64(map, &["OvlKeyVk", "ovl_key_vk"]) {
            if (1..=254).contains(&v) {
                c.ovl_key_vk = v as u32;
                has_ovl_key_vk = true;
            }
        }
        let mut has_lock_key_vk = false;
        if let Some(v) = get_i64(map, &["LockKeyVk", "lock_key_vk"]) {
            if (1..=254).contains(&v) {
                c.lock_key_vk = v as u32;
                has_lock_key_vk = true;
            }
        }
        let mut has_ovl_peek_vk = false;
        if let Some(v) = get_i64(map, &["OvlPeekVk", "ovl_peek_vk"]) {
            if (1..=254).contains(&v) {
                c.ovl_peek_vk = v as u32;
                has_ovl_peek_vk = true;
            }
        }
        let mut has_ovl_key = false;
        if let Some(v) = get_str(map, &["ovl_key", "OvlKey"]) {
            if !v.trim().is_empty() {
                c.ovl_key = v;
                has_ovl_key = true;
            }
        }
        let mut has_lock_key = false;
        if let Some(v) = get_str(map, &["lock_key", "LockKey"]) {
            if !v.trim().is_empty() {
                c.lock_key = v;
                has_lock_key = true;
            }
        }
        let mut has_peek_key = false;
        if let Some(v) = get_str(map, &["peek_key", "PeekKey"]) {
            if !v.trim().is_empty() {
                c.peek_key = v;
                has_peek_key = true;
            }
        }
        if let Some(v) = get_bool(map, &["AudioCopilot", "audio_copilot"]) {
            c.audio_copilot = v;
        }
        if let Some(v) = get_bool(map, &["DeckOn", "deck_on"]) {
            c.deck_on = v;
        }
        if let Some(v) = get_bool(map, &["DeckLan", "deck_lan"]) {
            c.deck_lan = v;
        }
        if let Some(v) = get_i64(map, &["DeckPort", "deck_port"]) {
            c.deck_port = if v <= 0 {
                DEFAULT_DECK_PORT
            } else {
                v.clamp(1024, 65535) as u16
            };
        }
        if let Some(Value::Array(arr)) = map.get("ShipLocs").or_else(|| map.get("ship_locs")) {
            c.ship_locs = arr
                .iter()
                .filter_map(|v| serde_json::from_value::<ShipLocEntry>(v.clone()).ok())
                .take(8)
                .collect();
        }
        if let Some(v) = get_bool(map, &["TelOn", "tel_on"]) {
            c.tel_on = v;
        }
        if let Some(v) = get_str(map, &["TelPass", "tel_pass"]) {
            c.tel_pass = v;
        }
        if let Some(v) = get_str(map, &["TelAddr", "tel_addr"]) {
            c.tel_addr = v;
        }
        if let Some(v) = get_str(map, &["TelSpeedUnit", "tel_speed_unit"]) {
            c.tel_speed_unit = v;
        }
        if let Some(v) = get_bool(map, &["TelSyncShip", "tel_sync_ship"]) {
            c.tel_sync_ship = v;
        }
        if let Some(v) = get_bool(map, &["TelSyncLoc", "tel_sync_loc"]) {
            c.tel_sync_loc = v;
        }
        if let Some(v) = get_bool(map, &["TelSyncSession", "tel_sync_session"]) {
            c.tel_sync_session = v;
        }
        if let Some(v) = get_bool(map, &["TelSyncContract", "tel_sync_contract"]) {
            c.tel_sync_contract = v;
        }
        if let Some(v) = get_bool(map, &["TelSyncBudget", "tel_sync_budget"]) {
            c.tel_sync_budget = v;
        }
        if let Some(v) = get_bool(map, &["TelAutoStep", "tel_autostep"]) {
            c.tel_autostep = v;
        }
        if let Some(v) = get_bool(map, &["GameLog", "gamelog_on"]) {
            c.gamelog = v;
        }
        if let Some(v) = get_str(map, &["GameLogPath", "gamelog_path"]) {
            c.gamelog_path = v;
        }
        if let Some(v) = get_str(map, &["LastSeenVersion", "last_seen_ver"]) {
            c.last_seen_ver = v;
        }
        if let Some(Value::Object(notes)) = map.get("PendingNotes").or_else(|| map.get("pending_notes")) {
            for (k, val) in notes {
                if matches!(k.as_str(), "de" | "en" | "fr") {
                    if let Value::Array(items) = val {
                        let list: Vec<String> = items
                            .iter()
                            .filter_map(|x| x.as_str())
                            .map(|s| s.chars().take(140).collect())
                            .take(5)
                            .collect();
                        if !list.is_empty() {
                            c.pending_notes.insert(k.clone(), list);
                        }
                    }
                }
            }
        }
        if let Some(v) = get_str(map, &["shot", "Shot"]) {
            c.shot = v;
        }
        if let Some(v) = get_str(map, &["screen", "Screen"]) {
            c.screen = v;
        }

        // Exact v1.12 -> v1.14 migrations gated on raw key presence.
        if c.ovl_opacity_v < 2 {
            if c.ovl_opacity == 92 {
                c.ovl_opacity = 60;
            }
            c.ovl_opacity_v = 2;
        }
        if c.ovl_zone_v < 2 {
            if c.ovl_zone == "top_left" {
                c.ovl_zone = "mid_right".to_string();
            }
            c.ovl_zone_v = 2;
        }
        let has_compact_key = map.contains_key("Compact") || map.contains_key("compact");
        if c.pinned && !c.topmost && !has_compact_key {
            c.topmost = true;
        }
        let has_ovl_locked = map.contains_key("OvlLocked") || map.contains_key("ovl_locked");
        if !has_ovl_locked && (map.contains_key("Overlay") || map.contains_key("ovl_on")) {
            c.overlay = false;
        }

        c.normalize();
        // Legacy v1.14 Windows configs only store numeric VKs; clear default string names when a custom VK was loaded.
        if has_ovl_key_vk && !has_ovl_key && c.ovl_key_vk != 0x4F {
            c.ovl_key.clear();
        }
        if has_lock_key_vk && !has_lock_key && c.lock_key_vk != 0x4C {
            c.lock_key.clear();
        }
        if has_ovl_peek_vk && !has_peek_key && c.ovl_peek_vk != 0x77 {
            c.peek_key.clear();
        }
        c
    }

    pub fn normalize(&mut self) {
        self.url = normalize_site_url(&self.url);
        self.code = sanitize_pair_code(&self.code);
        self.interval = self.interval.clamp(3, 60);
        if self.mode != "auto" {
            self.mode = "hotkey".to_string();
        }
        if cfg!(not(windows)) {
            self.mode = "hotkey".to_string();
        }
        self.app_theme = if self.app_theme == "light" {
            "light".to_string()
        } else {
            "dark".to_string()
        };
        self.ovl_theme = if self.ovl_theme == "light" {
            "light".to_string()
        } else {
            "dark".to_string()
        };
        self.ovl_opacity = self.ovl_opacity.clamp(30, 98);
        if !matches!(
            self.ovl_zone.as_str(),
            "mid_right" | "top_left" | "mid_left" | "bot_right" | "uw_left" | "uw_right" | "custom"
        ) {
            self.ovl_zone = "mid_right".to_string();
        }
        if self.ovl_monitor.trim().is_empty() {
            self.ovl_monitor = "auto".to_string();
        }
        if self.tel_speed_unit != "ms" {
            self.tel_speed_unit = "kmh".to_string();
        }
        if self.tel_addr.trim().is_empty() {
            self.tel_addr = DEFAULT_TEL_ADDR.to_string();
        }
        if self.deck_port < 1024 {
            self.deck_port = DEFAULT_DECK_PORT;
        }
        // Validate Windows VKs against invalid/modifier keys, reserved navigation keys, and duplicates.
        if !is_valid_win_vk(self.ovl_key_vk) || RESERVED_OVL_VKS.contains(&self.ovl_key_vk) {
            self.ovl_key_vk = 0x4F;
        }
        if !is_valid_win_vk(self.lock_key_vk)
            || RESERVED_OVL_VKS.contains(&self.lock_key_vk)
            || self.lock_key_vk == self.ovl_key_vk
        {
            self.lock_key_vk = if self.ovl_key_vk == 0x4C { 0x4B } else { 0x4C };
        }
        if !is_valid_win_vk(self.ovl_peek_vk)
            || self.ovl_peek_vk == self.ovl_key_vk
            || self.ovl_peek_vk == self.lock_key_vk
        {
            self.ovl_peek_vk = [0x77, 0x76, 0x75]
                .into_iter()
                .find(|&vk| vk != self.ovl_key_vk && vk != self.lock_key_vk)
                .unwrap_or(0x77);
        }
        if !is_valid_win_vk(self.scan_vk) {
            self.scan_vk = 0x78;
        }
        if !is_valid_win_vk(self.auto_vk) || self.auto_vk == self.scan_vk {
            self.auto_vk = if self.scan_vk == 0x79 { 0x7A } else { 0x79 };
        }
        if self.ship_locs.len() > 8 {
            self.ship_locs.truncate(8);
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&Self::config_path())
    }

    /// Saves atomically in platform-native v1.14-compatible JSON casing so side-by-side / rollback never breaks.
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            #[cfg(unix)]
            verify_and_harden_unix_dir(parent, true)?;
            #[cfg(not(unix))]
            fs::create_dir_all(parent)?;
        }
        let json = self.to_platform_json();
        let bytes = serde_json::to_vec_pretty(&json).map_err(std::io::Error::other)?;
        atomic_write_private(path, &bytes)
    }

    pub fn to_platform_json(&self) -> Value {
        self.to_platform_json_for(cfg!(windows))
    }

    fn to_platform_json_for(&self, windows: bool) -> Value {
        let mut m = Map::new();
        if windows {
            m.insert("Url".into(), self.url.clone().into());
            m.insert("Code".into(), self.code.clone().into());
            m.insert("Mode".into(), self.mode.clone().into());
            m.insert("Interval".into(), self.interval.into());
            m.insert("ScanKey".into(), self.scan_key.clone().into());
            m.insert("AutoKey".into(), self.auto_key.clone().into());
            m.insert("ScanVk".into(), self.scan_vk.into());
            m.insert("AutoVk".into(), self.auto_vk.into());
            m.insert("Sounds".into(), self.sounds.into());
            m.insert("Notify".into(), self.notify.into());
            m.insert("Autostart".into(), self.autostart.into());
            m.insert("StartMinimized".into(), self.start_minimized.into());
            m.insert("Lang".into(), self.lang.clone().into());
            m.insert("AppTheme".into(), self.app_theme.clone().into());
            m.insert("Pinned".into(), self.pinned.into());
            m.insert("TopMost".into(), self.topmost.into());
            m.insert("Compact".into(), self.compact.into());
            m.insert("PinX".into(), self.pin_x.unwrap_or(i32::MIN).into());
            m.insert("PinY".into(), self.pin_y.unwrap_or(i32::MIN).into());
            m.insert("Overlay".into(), self.overlay.into());
            m.insert("OvlLocked".into(), self.ovl_locked.into());
            m.insert("OvlTheme".into(), self.ovl_theme.clone().into());
            m.insert("OvlOpacity".into(), self.ovl_opacity.into());
            m.insert("OvlOpacityV".into(), self.ovl_opacity_v.into());
            m.insert("OvlShipBar".into(), self.ovl_ship_bar.into());
            m.insert("OvlGhost".into(), self.ovl_ghost.into());
            m.insert("OvlAutoHide".into(), self.ovl_autohide.into());
            m.insert("OvlX".into(), self.ovl_x.unwrap_or(i32::MIN).into());
            m.insert("OvlY".into(), self.ovl_y.unwrap_or(i32::MIN).into());
            m.insert("OvlZone".into(), self.ovl_zone.clone().into());
            m.insert("OvlZoneV".into(), self.ovl_zone_v.into());
            m.insert("OvlMonitor".into(), self.ovl_monitor.clone().into());
            m.insert("OvlZen".into(), self.ovl_zen.into());
            m.insert("OvlOled".into(), self.ovl_oled.into());
            m.insert("OvlExcludeCapture".into(), self.ovl_exclude_capture.into());
            m.insert("OvlKeyVk".into(), self.ovl_key_vk.into());
            m.insert("LockKeyVk".into(), self.lock_key_vk.into());
            m.insert("OvlPeekVk".into(), self.ovl_peek_vk.into());
            if !self.ovl_key.trim().is_empty() {
                m.insert("OvlKey".into(), self.ovl_key.clone().into());
            }
            if !self.lock_key.trim().is_empty() {
                m.insert("LockKey".into(), self.lock_key.clone().into());
            }
            if !self.peek_key.trim().is_empty() {
                m.insert("PeekKey".into(), self.peek_key.clone().into());
            }
            m.insert("AudioCopilot".into(), self.audio_copilot.into());
            m.insert("DeckOn".into(), self.deck_on.into());
            m.insert("DeckLan".into(), self.deck_lan.into());
            m.insert("DeckPort".into(), self.deck_port.into());
            let ships: Vec<Value> = self
                .ship_locs
                .iter()
                .map(|s| {
                    serde_json::json!({
                        "Ship": s.ship, "Loc": s.loc, "Sys": s.sys, "Scu": s.scu, "Time": s.time
                    })
                })
                .collect();
            m.insert("ShipLocs".into(), Value::Array(ships));
            m.insert("TelOn".into(), self.tel_on.into());
            m.insert("TelPass".into(), self.tel_pass.clone().into());
            m.insert("TelAddr".into(), self.tel_addr.clone().into());
            m.insert("TelSpeedUnit".into(), self.tel_speed_unit.clone().into());
            m.insert("TelSyncShip".into(), self.tel_sync_ship.into());
            m.insert("TelSyncLoc".into(), self.tel_sync_loc.into());
            m.insert("TelSyncSession".into(), self.tel_sync_session.into());
            m.insert("TelSyncContract".into(), self.tel_sync_contract.into());
            m.insert("TelSyncBudget".into(), self.tel_sync_budget.into());
            m.insert("TelAutoStep".into(), self.tel_autostep.into());
            m.insert("GameLog".into(), self.gamelog.into());
            m.insert("GameLogPath".into(), self.gamelog_path.clone().into());
            m.insert("LastSeenVersion".into(), self.last_seen_ver.clone().into());
            m.insert(
                "PendingNotes".into(),
                serde_json::to_value(&self.pending_notes).unwrap_or(Value::Object(Map::new())),
            );
            m.insert("Shot".into(), self.shot.clone().into());
            m.insert("Screen".into(), self.screen.clone().into());
        } else {
            m.insert("url".into(), self.url.clone().into());
            m.insert("code".into(), self.code.clone().into());
            m.insert("mode".into(), self.mode.clone().into());
            m.insert("interval".into(), self.interval.into());
            m.insert("scan_key".into(), self.scan_key.clone().into());
            m.insert("auto_key".into(), self.auto_key.clone().into());
            m.insert("sounds".into(), self.sounds.into());
            m.insert("notify".into(), self.notify.into());
            m.insert("autostart".into(), self.autostart.into());
            m.insert("start_minimized".into(), self.start_minimized.into());
            m.insert("lang".into(), self.lang.clone().into());
            m.insert("app_theme".into(), self.app_theme.clone().into());
            m.insert("pinned".into(), self.pinned.into());
            m.insert("topmost".into(), self.topmost.into());
            m.insert("compact".into(), self.compact.into());
            m.insert("pin_x".into(), self.pin_x.map_or(Value::Null, Value::from));
            m.insert("pin_y".into(), self.pin_y.map_or(Value::Null, Value::from));
            m.insert("ovl_on".into(), self.overlay.into());
            m.insert("ovl_locked".into(), self.ovl_locked.into());
            m.insert("ovl_theme".into(), self.ovl_theme.clone().into());
            m.insert("ovl_opacity".into(), self.ovl_opacity.into());
            m.insert("ovl_opacity_v".into(), self.ovl_opacity_v.into());
            m.insert("ovl_ship_bar".into(), self.ovl_ship_bar.into());
            m.insert("ovl_ghost".into(), self.ovl_ghost.into());
            m.insert("ovl_autohide".into(), self.ovl_autohide.into());
            m.insert("ovl_x".into(), self.ovl_x.map_or(Value::Null, Value::from));
            m.insert("ovl_y".into(), self.ovl_y.map_or(Value::Null, Value::from));
            m.insert("ovl_zone".into(), self.ovl_zone.clone().into());
            m.insert("ovl_zone_v".into(), self.ovl_zone_v.into());
            m.insert("ovl_monitor".into(), self.ovl_monitor.clone().into());
            m.insert("ovl_zen".into(), self.ovl_zen.into());
            m.insert("ovl_oled".into(), self.ovl_oled.into());
            m.insert("ovl_key".into(), self.ovl_key.clone().into());
            m.insert("lock_key".into(), self.lock_key.clone().into());
            m.insert("peek_key".into(), self.peek_key.clone().into());
            m.insert("audio_copilot".into(), self.audio_copilot.into());
            m.insert("deck_on".into(), self.deck_on.into());
            m.insert("deck_lan".into(), self.deck_lan.into());
            m.insert("deck_port".into(), self.deck_port.into());
            m.insert(
                "ship_locs".into(),
                serde_json::to_value(&self.ship_locs).unwrap_or(Value::Array(Vec::new())),
            );
            m.insert("tel_on".into(), self.tel_on.into());
            m.insert("tel_pass".into(), self.tel_pass.clone().into());
            m.insert("tel_addr".into(), self.tel_addr.clone().into());
            m.insert("tel_speed_unit".into(), self.tel_speed_unit.clone().into());
            m.insert("tel_sync_ship".into(), self.tel_sync_ship.into());
            m.insert("tel_sync_loc".into(), self.tel_sync_loc.into());
            m.insert("tel_sync_session".into(), self.tel_sync_session.into());
            m.insert("tel_sync_contract".into(), self.tel_sync_contract.into());
            m.insert("tel_sync_budget".into(), self.tel_sync_budget.into());
            m.insert("tel_autostep".into(), self.tel_autostep.into());
            m.insert("gamelog_on".into(), self.gamelog.into());
            m.insert("gamelog_path".into(), self.gamelog_path.clone().into());
            m.insert("last_seen_ver".into(), self.last_seen_ver.clone().into());
            m.insert(
                "pending_notes".into(),
                serde_json::to_value(&self.pending_notes).unwrap_or(Value::Object(Map::new())),
            );
            m.insert("shot".into(), self.shot.clone().into());
            m.insert("screen".into(), self.screen.clone().into());
        }
        Value::Object(m)
    }
}

fn is_valid_win_vk(vk: u32) -> bool {
    (1..=254).contains(&vk) && !matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

pub fn sanitize_pair_code(raw: &str) -> String {
    raw.to_ascii_uppercase()
        .chars()
        .filter(|c| matches!(c, 'A'..='Z' | '2'..='9'))
        .take(12)
        .collect()
}

pub fn is_valid_pair_code(code: &str) -> bool {
    code.len() == 12 && code.chars().all(|c| matches!(c, 'A'..='Z' | '2'..='9'))
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn normalize_site_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return DEFAULT_URL.to_string();
    }
    // Reject any userinfo delimiter in the raw authority (including empty `http://@host`).
    if let Some(after_scheme) = trimmed.find("://").map(|idx| &trimmed[idx + 3..]) {
        let authority_end = after_scheme
            .find(['/', '?', '#'])
            .unwrap_or(after_scheme.len());
        if after_scheme[..authority_end].contains('@') {
            return DEFAULT_URL.to_string();
        }
    }
    let Ok(mut parsed) = reqwest::Url::parse(trimmed) else {
        return DEFAULT_URL.to_string();
    };
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return DEFAULT_URL.to_string();
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return DEFAULT_URL.to_string();
    }
    let Some(host_str) = parsed.host_str() else {
        return DEFAULT_URL.to_string();
    };
    // Allow plaintext HTTP strictly for loopback hosts; upgrade all other hosts to HTTPS.
    let is_local = match parsed.domain() {
        Some(d) => d.eq_ignore_ascii_case("localhost"),
        None => {
            if let Ok(ip) = host_str.parse::<Ipv4Addr>() {
                ip == Ipv4Addr::LOCALHOST
            } else if let Some(inner) =
                host_str.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
            {
                inner.parse::<Ipv6Addr>() == Ok(Ipv6Addr::LOCALHOST)
            } else {
                false
            }
        }
    };
    if parsed.scheme() == "http" && !is_local && parsed.set_scheme("https").is_err() {
        return DEFAULT_URL.to_string();
    }
    parsed.set_query(None);
    parsed.set_fragment(None);
    let normalized = parsed.as_str().trim_end_matches('/').to_string();
    let norm_lower = normalized.to_ascii_lowercase();
    if norm_lower == "https://cargodeck.onrender.com"
        || norm_lower == "https://www.sccargodeck.com"
    {
        return DEFAULT_URL.to_string();
    }
    normalized
}

fn quarantine_corrupt_config(path: &Path, bak: &Path, bytes: Option<&[u8]>) {
    // Preserve corrupt config privately (0o600 on Unix) and unlink source on success so recovery runs once.
    if let Some(data) = bytes {
        if atomic_write_private(bak, data).is_ok() {
            let _ = fs::remove_file(path);
        }
        return;
    }
    if fs::rename(path, bak).is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(bak, fs::Permissions::from_mode(0o600));
        }
    }
}

pub fn atomic_write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file.tmp");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));

    let open_private = |p: &Path| -> std::io::Result<fs::File> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(p)
    };

    let mut f = match open_private(&tmp) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            // Unlink stale temp path (never following symlinks) and retry creation with 0o600.
            fs::remove_file(&tmp)?;
            open_private(&tmp)?
        }
        Err(e) => return Err(e),
    };

    let write_res = (|| -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        f.write_all(data)?;
        f.sync_all()?;
        Ok(())
    })();

    drop(f);
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    #[cfg(windows)]
    let rename_res = (|| -> std::io::Result<()> {
        for attempt in 1..=5u64 {
            match fs::rename(&tmp, path) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    let retryable = e.kind() == std::io::ErrorKind::PermissionDenied
                        || matches!(e.raw_os_error(), Some(5 | 32));
                    if !retryable {
                        return Err(e);
                    }
                    if let Ok(meta) = fs::metadata(path) {
                        let mut perms = meta.permissions();
                        if perms.readonly() {
                            // Windows-only: clears DOS FILE_ATTRIBUTE_READONLY before atomic replace.
                            #[allow(clippy::permissions_set_readonly_false)]
                            perms.set_readonly(false);
                            let _ = fs::set_permissions(path, perms);
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(attempt * 20));
                }
            }
        }
        fs::rename(&tmp, path)
    })();
    #[cfg(not(windows))]
    let rename_res = fs::rename(&tmp, path);

    if let Err(e) = rename_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Verifies via `symlink_metadata` (never following symlinks) that `dir` is a real directory
/// owned by the current effective UID and enforces `0o700` permissions before any read/write.
#[cfg(unix)]
pub(crate) fn verify_and_harden_unix_dir(dir: &Path, create_if_missing: bool) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};

    let euid = unsafe { libc::geteuid() };
    let meta = match fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && create_if_missing => {
            if let Some(grandparent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
                fs::create_dir_all(grandparent)?;
            }
            let mut builder = fs::DirBuilder::new();
            builder.mode(0o700);
            match builder.create(dir) {
                Ok(()) => {}
                Err(ce) if ce.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(ce) => return Err(ce),
            }
            fs::symlink_metadata(dir)?
        }
        Err(e) => return Err(e),
    };

    if !meta.file_type().is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "config directory is not a real directory",
        ));
    }
    if meta.uid() != euid {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "config directory is not owned by current user",
        ));
    }
    if (meta.mode() & 0o777) != 0o700 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        let recheck = fs::symlink_metadata(dir)?;
        if !recheck.file_type().is_dir()
            || recheck.uid() != euid
            || (recheck.mode() & 0o777) != 0o700
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "config directory failed 0o700 verification",
            ));
        }
    }
    Ok(())
}

/// Verifies parent directory (`real dir`, owned by euid, `0o700`) and file itself (`real file`,
/// owned by euid, `0o600`) via `symlink_metadata` before reading or calling `set_permissions`.
#[cfg(unix)]
pub(crate) fn verify_unix_config_path_for_read(path: &Path) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        if verify_and_harden_unix_dir(parent, false).is_err() {
            return false;
        }
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    let euid = unsafe { libc::geteuid() };
    if !meta.file_type().is_file() || meta.uid() != euid {
        return false;
    }
    if (meta.mode() & 0o777) != 0o600 {
        if fs::set_permissions(path, fs::Permissions::from_mode(0o600)).is_err() {
            return false;
        }
        let Ok(recheck) = fs::symlink_metadata(path) else {
            return false;
        };
        if !recheck.file_type().is_file()
            || recheck.uid() != euid
            || (recheck.mode() & 0o777) != 0o600
        {
            return false;
        }
    }
    true
}

fn get_str(map: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(Value::String(s)) = map.get(*k) {
            return Some(s.clone());
        }
    }
    None
}

fn get_bool(map: &Map<String, Value>, keys: &[&str]) -> Option<bool> {
    for k in keys {
        if let Some(Value::Bool(b)) = map.get(*k) {
            return Some(*b);
        }
    }
    None
}

fn get_i64(map: &Map<String, Value>, keys: &[&str]) -> Option<i64> {
    for k in keys {
        if let Some(v) = map.get(*k) {
            if let Some(n) = v.as_i64() {
                return Some(n);
            }
            if let Some(f) = v.as_f64() {
                if f.is_finite() {
                    return Some(f.round() as i64);
                }
            }
        }
    }
    None
}

fn get_opt_coord(map: &Map<String, Value>, keys: &[&str]) -> Option<i32> {
    for k in keys {
        if let Some(v) = map.get(*k) {
            if v.is_null() {
                return None;
            }
            if let Some(n) = v.as_i64() {
                if n <= i32::MIN as i64 || n > i32::MAX as i64 {
                    return None;
                }
                return Some(n as i32);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_windows_v112_pascal_case() {
        let raw: Value = serde_json::json!({
            "Url": "http://www.sccargodeck.com/",
            "Code": "ab01-cdef23456789",
            "Overlay": true,
            "OvlOpacity": 92,
            "OvlZone": "top_left",
            "Pinned": true,
            "PinX": -2147483648,
            "PinY": -2147483648,
            "GameLog": true,
            "LastSeenVersion": "1.12.0",
            "ShipLocs": [{"Ship": "C2 Hercules", "Loc": "Everus Harbor", "Sys": "Stanton", "Scu": 696, "Time": "12:00"}]
        });
        let cfg = Config::from_raw_map(raw.as_object().unwrap());
        assert_eq!(cfg.url, "https://sccargodeck.com");
        assert_eq!(cfg.code, "ABCDEF234567");
        assert!(cfg.is_valid_code());
        assert!(!cfg.overlay); // OvlLocked absent -> v1.12 migration disables overlay
        assert_eq!(cfg.ovl_opacity, 60); // 92 -> 60 migration
        assert_eq!(cfg.ovl_zone, "mid_right"); // top_left -> mid_right migration
        assert!(cfg.topmost); // Pinned && !Compact -> TopMost
        assert_eq!(cfg.pin_x, None);
        assert!(cfg.gamelog);
        assert_eq!(cfg.last_seen_ver, "1.12.0");
        assert_eq!(cfg.ship_locs.len(), 1);
        assert_eq!(cfg.ship_locs[0].ship, "C2 Hercules");
    }

    #[test]
    fn loads_linux_v114_snake_case() {
        let raw: Value = serde_json::json!({
            "url": "https://sccargodeck.com",
            "code": "K7M9P2Q4R8T3",
            "ovl_on": true,
            "ovl_locked": true,
            "ovl_opacity": 72,
            "ovl_opacity_v": 2,
            "ovl_zone": "bot_right",
            "ovl_zone_v": 2,
            "gamelog_on": true,
            "last_seen_ver": "1.14.1",
            "tel_on": true,
            "tel_pass": "secret123",
            "pin_x": null,
            "pin_y": null
        });
        let cfg = Config::from_raw_map(raw.as_object().unwrap());
        assert!(cfg.overlay);
        assert!(cfg.ovl_locked);
        assert_eq!(cfg.ovl_opacity, 72);
        assert_eq!(cfg.ovl_zone, "bot_right");
        assert!(cfg.gamelog);
        assert!(cfg.tel_on);
        assert_eq!(cfg.tel_pass, "secret123");
        assert_eq!(cfg.last_seen_ver, "1.14.1");
        assert_eq!(cfg.pin_x, None);
    }

    #[test]
    fn preserves_localhost_http() {
        assert_eq!(normalize_site_url("http://127.0.0.1:8080/"), "http://127.0.0.1:8080");
        assert_eq!(normalize_site_url("http://localhost:3000"), "http://localhost:3000");
        assert_eq!(normalize_site_url("http://[::1]:8080/"), "http://[::1]:8080");
        assert_eq!(normalize_site_url("https://cargodeck.onrender.com"), "https://sccargodeck.com");
        assert_eq!(normalize_site_url("http://example.com/"), "https://example.com");
        assert_eq!(
            normalize_site_url("https://www.sccargodeck.com/?foo=1#bar"),
            "https://sccargodeck.com"
        );
        assert_eq!(
            normalize_site_url("https://cargodeck.onrender.com/?ref=old#sec"),
            "https://sccargodeck.com"
        );
        assert_eq!(
            normalize_site_url("http://127.0.0.1:8080/?debug=1#top"),
            "http://127.0.0.1:8080"
        );
    }

    #[test]
    fn normalize_site_url_blocks_userinfo_and_loopback_spoofing() {
        let attacks = [
            "http://127.0.0.1:80@evil.com",
            "http://localhost:80@evil.com",
            "http://[::1]@evil.com",
            "http://[::1].evil.com",
            "http://127.0.0.1@evil.com/path",
            "http://localhost@evil.com",
            "http://@evil.com",
            "https://user:pass@sccargodeck.com",
            "ftp://localhost:21",
            "javascript:alert(1)",
        ];
        for raw in attacks {
            let out = normalize_site_url(raw);
            assert_eq!(
                out, DEFAULT_URL,
                "expected fallback to DEFAULT_URL for {raw}, got {out}"
            );
            assert!(
                !out.starts_with("http://"),
                "must never emit plaintext http for {raw}"
            );
        }

        // Lookalike domains and non-127.0.0.1 hosts must upgrade to HTTPS, never plaintext HTTP.
        assert_eq!(
            normalize_site_url("http://localhost.evil.com"),
            "https://localhost.evil.com"
        );
        assert_eq!(
            normalize_site_url("http://127.0.0.1.evil.com/api"),
            "https://127.0.0.1.evil.com/api"
        );
        assert_eq!(
            normalize_site_url("http://127.0.0.2:8080"),
            "https://127.0.0.2:8080"
        );
    }

    #[test]
    fn config_debug_redacts_tel_pass_and_pair_code() {
        let mut cfg = Config::default();
        assert!(!format!("{cfg:?}").contains("<redacted>"));

        cfg.code = "K7M9P2Q4R8T3".to_string();
        cfg.tel_pass = "top-secret-telemetry-passphrase".to_string();
        let dbg = format!("{cfg:?}");
        assert!(dbg.contains("code: \"<redacted>\""));
        assert!(!dbg.contains("K7M9P2Q4R8T3"));
        assert!(dbg.contains("tel_pass: \"<redacted>\""));
        assert!(!dbg.contains("top-secret-telemetry-passphrase"));
    }

    #[test]
    fn atomic_write_private_creates_0600_file_without_leaving_tmp() {
        let dir = std::env::temp_dir().join(format!("cd_cfg_priv_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");
        let target = dir.join("scanner.json");

        atomic_write_private(&target, br#"{"tel_pass":"secret"}"#).expect("write private");
        assert_eq!(
            fs::read_to_string(&target).expect("read"),
            r#"{"tel_pass":"secret"}"#
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&target).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_json_roundtrip_preserves_oem_overlay_keys_and_loads_legacy() {
        let mut cfg = Config {
            ovl_key_vk: 0xC0,  // Ö on German keyboard
            lock_key_vk: 0xDE, // Ä
            ovl_peek_vk: 0xBA, // Ü
            ovl_key: "<ctrl>+<alt>+ö".to_string(),
            lock_key: "<ctrl>+<alt>+ä".to_string(),
            peek_key: "ü".to_string(),
            shot: "dxgi".to_string(),
            screen: "monitor-2".to_string(),
            ..Config::default()
        };
        cfg.normalize();

        let win_json = cfg.to_platform_json_for(true);
        let obj = win_json.as_object().expect("windows json object");
        assert_eq!(obj.get("OvlKey").and_then(Value::as_str), Some("<ctrl>+<alt>+ö"));
        assert_eq!(obj.get("LockKey").and_then(Value::as_str), Some("<ctrl>+<alt>+ä"));
        assert_eq!(obj.get("PeekKey").and_then(Value::as_str), Some("ü"));
        assert_eq!(obj.get("OvlKeyVk").and_then(Value::as_u64), Some(0xC0));
        assert_eq!(obj.get("LockKeyVk").and_then(Value::as_u64), Some(0xDE));
        assert_eq!(obj.get("OvlPeekVk").and_then(Value::as_u64), Some(0xBA));
        assert_eq!(obj.get("Shot").and_then(Value::as_str), Some("dxgi"));
        assert_eq!(obj.get("Screen").and_then(Value::as_str), Some("monitor-2"));

        let restored = Config::from_raw_map(obj);
        assert_eq!(restored.ovl_key, "<ctrl>+<alt>+ö");
        assert_eq!(restored.lock_key, "<ctrl>+<alt>+ä");
        assert_eq!(restored.peek_key, "ü");
        assert_eq!(restored.ovl_key_vk, 0xC0);
        assert_eq!(restored.lock_key_vk, 0xDE);
        assert_eq!(restored.ovl_peek_vk, 0xBA);
        assert_eq!(restored.shot, "dxgi");
        assert_eq!(restored.screen, "monitor-2");

        // Legacy v1.14.1 Windows config without OvlKey/LockKey/PeekKey strings clears mismatched defaults
        // and omits empty key strings when re-serialized to Windows JSON.
        let legacy: Value = serde_json::json!({
            "Url": "https://sccargodeck.com",
            "OvlLocked": true,
            "OvlKeyVk": 0x50,
            "LockKeyVk": 0x4B,
            "OvlPeekVk": 0x76
        });
        let legacy_cfg = Config::from_raw_map(legacy.as_object().expect("legacy object"));
        assert_eq!(legacy_cfg.ovl_key_vk, 0x50);
        assert_eq!(legacy_cfg.lock_key_vk, 0x4B);
        assert_eq!(legacy_cfg.ovl_peek_vk, 0x76);
        assert_eq!(legacy_cfg.ovl_key, "");
        assert_eq!(legacy_cfg.lock_key, "");
        assert_eq!(legacy_cfg.peek_key, "");

        let legacy_win = legacy_cfg.to_platform_json_for(true);
        let legacy_obj = legacy_win.as_object().expect("legacy win json");
        assert!(!legacy_obj.contains_key("OvlKey"));
        assert!(!legacy_obj.contains_key("LockKey"));
        assert!(!legacy_obj.contains_key("PeekKey"));

        // Default VKs without string keys keep default labels
        let legacy_defaults: Value = serde_json::json!({
            "Url": "https://sccargodeck.com",
            "OvlLocked": true,
            "OvlKeyVk": 0x4F,
            "LockKeyVk": 0x4C,
            "OvlPeekVk": 0x77
        });
        let def_cfg = Config::from_raw_map(legacy_defaults.as_object().expect("defaults"));
        assert_eq!(def_cfg.ovl_key, "<ctrl>+<alt>+o");
        assert_eq!(def_cfg.lock_key, "<ctrl>+<alt>+l");
        assert_eq!(def_cfg.peek_key, "<f8>");
    }

    #[test]
    fn windows_vk_validation_rejects_modifiers_out_of_range_and_resolves_peek_collisions() {
        assert!(!is_valid_win_vk(0));
        assert!(!is_valid_win_vk(255));
        for modifier in [0x10, 0x11, 0x12, 0x5B, 0x5C, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5] {
            assert!(!is_valid_win_vk(modifier), "modifier {modifier:#x} must be rejected");
        }
        assert!(is_valid_win_vk(0x78));
        assert!(is_valid_win_vk(0xC0));

        // Out-of-range and modifier VKs in raw JSON fall back safely to valid defaults.
        let raw: Value = serde_json::json!({
            "ScanVk": 0x11,
            "AutoVk": 999,
            "OvlKeyVk": 0xA0,
            "LockKeyVk": 0x5B,
            "OvlPeekVk": 0x12
        });
        let cfg = Config::from_raw_map(raw.as_object().expect("raw obj"));
        assert_eq!(cfg.scan_vk, 0x78);
        assert_eq!(cfg.auto_vk, 0x79);
        assert_eq!(cfg.ovl_key_vk, 0x4F);
        assert_eq!(cfg.lock_key_vk, 0x4C);
        assert_eq!(cfg.ovl_peek_vk, 0x77);

        // Collision fallback for ovl_peek_vk picks first free VK from [0x77, 0x76, 0x75].
        let mut c1 = Config {
            ovl_key_vk: 0x77,
            lock_key_vk: 0x4C,
            ovl_peek_vk: 0x77,
            ..Config::default()
        };
        c1.normalize();
        assert_eq!(c1.ovl_peek_vk, 0x76);

        let mut c2 = Config {
            ovl_key_vk: 0x77,
            lock_key_vk: 0x76,
            ovl_peek_vk: 0x76,
            ..Config::default()
        };
        c2.normalize();
        assert_eq!(c2.ovl_peek_vk, 0x75);
    }

    #[test]
    fn load_strips_utf8_bom_secures_corrupt_bak_and_serializes_linux_start_minimized() {
        let dir = std::env::temp_dir().join(format!(
            "cd_cfg_bom_{}_{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");

        // Leading UTF-8 BOM parses cleanly.
        let bom_path = dir.join("scanner.json");
        fs::write(
            &bom_path,
            "\u{feff}{\"url\":\"https://sccargodeck.com\",\"code\":\"K7M9P2Q4R8T3\",\"start_minimized\":true}",
        )
        .expect("write bom");
        let loaded = Config::load_from(&bom_path);
        assert_eq!(loaded.code, "K7M9P2Q4R8T3");
        assert!(loaded.start_minimized);

        // Linux JSON serialization preserves start_minimized.
        let linux_json = loaded.to_platform_json_for(false);
        assert_eq!(
            linux_json.as_object().unwrap().get("start_minimized").and_then(Value::as_bool),
            Some(true)
        );
        let roundtrip = Config::from_raw_map(linux_json.as_object().unwrap());
        assert!(roundtrip.start_minimized);

        // Corrupt config creates .json.bak with strict 0o600 permissions on Unix and unlinks broken source.
        let corrupt_path = dir.join("corrupt.json");
        fs::write(&corrupt_path, "{broken-json").expect("write corrupt");
        let _ = Config::load_from(&corrupt_path);
        let bak = corrupt_path.with_extension("json.bak");
        assert!(bak.exists());
        assert!(!corrupt_path.exists());
        assert_eq!(fs::read_to_string(&bak).expect("read bak"), "{broken-json");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&bak).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_recovers_invalid_utf8_non_object_and_oversized_configs() {
        let dir = std::env::temp_dir().join(format!(
            "cd_cfg_rec_{}_{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");

        // 1. Invalid UTF-8 bytes are quarantined to .json.bak and broken source removed.
        let bad_utf8_path = dir.join("bad_utf8.json");
        let raw_bad = vec![0xFFu8, 0xFE, 0x00, b'{', b'a', b'}'];
        fs::write(&bad_utf8_path, &raw_bad).expect("write bad utf8");
        let cfg = Config::load_from(&bad_utf8_path);
        assert_eq!(cfg.url, DEFAULT_URL);
        assert!(!bad_utf8_path.exists());
        let bad_bak = bad_utf8_path.with_extension("json.bak");
        assert_eq!(fs::read(&bad_bak).expect("read bad utf8 bak"), raw_bad);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&bad_bak).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // 2. Non-object JSON array is quarantined and source removed.
        let arr_path = dir.join("array.json");
        fs::write(&arr_path, "[1, 2, 3]").expect("write array");
        let cfg_arr = Config::load_from(&arr_path);
        assert_eq!(cfg_arr.url, DEFAULT_URL);
        assert!(!arr_path.exists());
        assert_eq!(
            fs::read_to_string(arr_path.with_extension("json.bak")).expect("read arr bak"),
            "[1, 2, 3]"
        );

        // 3. Oversized file (> 2 MiB) is moved to .json.bak without buffering full payload.
        let big_path = dir.join("oversized.json");
        let big_data = vec![b' '; (MAX_CONFIG_FILE_BYTES as usize) + 64];
        fs::write(&big_path, &big_data).expect("write big");
        let cfg_big = Config::load_from(&big_path);
        assert_eq!(cfg_big.url, DEFAULT_URL);
        assert!(!big_path.exists());
        let big_bak = big_path.with_extension("json.bak");
        assert_eq!(
            fs::metadata(&big_bak).expect("big bak meta").len(),
            big_data.len() as u64
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&big_bak).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn unix_tmp_fallback_is_uid_scoped_and_symlink_dir_is_rejected() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let uid = unsafe { libc::geteuid() };
        assert_eq!(
            Config::unix_data_dir_from_env(None, None),
            PathBuf::from(format!("/tmp/cargodeck-{uid}"))
        );
        assert_eq!(
            Config::unix_data_dir_from_env(Some(""), Some("")),
            PathBuf::from(format!("/tmp/cargodeck-{uid}"))
        );

        let root = std::env::temp_dir().join(format!(
            "cd_cfg_sym_{}_{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        let real_dir = root.join("real");
        let link_dir = root.join("link");
        fs::create_dir_all(&real_dir).expect("mkdir real");
        fs::set_permissions(&real_dir, fs::Permissions::from_mode(0o755)).expect("chmod");
        fs::write(real_dir.join("scanner.json"), r#"{"code":"K7M9P2Q4R8T3"}"#).expect("write");
        symlink(&real_dir, &link_dir).expect("symlink dir");

        // Loading through a symlinked directory must refuse to read or chmod target.
        let cfg_via_link = Config::load_from(&link_dir.join("scanner.json"));
        assert_eq!(cfg_via_link.code, "");
        assert_eq!(
            fs::metadata(&real_dir).expect("meta").permissions().mode() & 0o777,
            0o755
        );

        // Saving through a symlinked directory must fail with PermissionDenied.
        let err = Config::default()
            .save_to(&link_dir.join("scanner.json"))
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);

        // Symlinked config file inside a real directory must also be refused on read.
        let real_file = root.join("target.json");
        fs::write(&real_file, r#"{"code":"K7M9P2Q4R8T3"}"#).expect("write target");
        let file_link = real_dir.join("sym_scanner.json");
        symlink(&real_file, &file_link).expect("symlink file");
        let cfg_via_file_link = Config::load_from(&file_link);
        assert_eq!(cfg_via_file_link.code, "");

        let _ = fs::remove_dir_all(&root);
    }
}
