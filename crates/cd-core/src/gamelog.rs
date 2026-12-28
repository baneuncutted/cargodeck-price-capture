use chrono::{DateTime, NaiveDateTime, Utc};
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

const CHANNELS: [&str; 5] = ["LIVE", "HOTFIX", "PTU", "EPTU", "TECH-PREVIEW"];
const STARTUP_TAIL_SMALL: u64 = 256 * 1024;
const STARTUP_TAIL_WIDE: u64 = 2 * 1024 * 1024;
const RSI_LOG_TAIL_BYTES: u64 = 256 * 1024;
const FIRST_LINE_SIG_BYTES: usize = 128;
const MAX_CHUNK_BYTES: usize = 8 * 1024 * 1024;
const MAX_REST_BYTES: usize = 1_048_576;
const MAX_LINE_BYTES: usize = 4096;
const MAX_INV_SHOPS: usize = 64;
// Major hubs buy 69 to 93 commodities; 128 preserves full shop inventories without truncation.
const MAX_INV_COMMODITIES: usize = 128;
const MAX_WAIT_BUY: usize = 60;
const MAX_READY_TRADES: usize = 200;
const MAX_TAKE_BATCH: usize = 30;
const WAIT_BUY_EXPIRY_MS: u64 = 30_000;
const DEBOUNCE_NORMAL_MS: u64 = 1_500;
const DEBOUNCE_PENDING_BUY_MS: u64 = 6_000;

static RE_LOC: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"<RequestLocationInventory>.*?Location\[([^\]]{1,120})\]")
        .expect("valid RE_LOC regex")
});
static RE_INV: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"LoadShopInventoryData.*?shopId\[(\d+)\].*?commodityName\[([^\]]{1,60})\]")
        .expect("valid RE_INV regex")
});
static RE_BUY: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"SendCommodityBuyRequest.*?shopId\[(\d+)\].*?shopName\[([^\]]{1,80})\].*?shopPricePerCentiSCU\[([\d.]+)\].*?resourceGUID\[([0-9a-fA-F-]{36})\].*?quantity\[([\d.]+)\s*cSCU\]",
    )
    .expect("valid RE_BUY regex")
});
static RE_SELL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"SendCommoditySellRequest.*?shopId\[(\d+)\].*?shopName\[([^\]]{1,80})\].*?amount\[([\d.]+)\].*?resourceGUID\[([0-9a-fA-F-]{36})\].*?quantity\[([\d.]+)(?:\s*SCU)?\]",
    )
    .expect("valid RE_SELL regex")
});
static RE_ADD: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"AddPlayerCommodityItem.*?shopId\[(\d+)\]").expect("valid RE_ADD regex")
});
static RE_ADD_GUID: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"resourceGUID\[([0-9a-fA-F-]{36})\]").expect("valid RE_ADD_GUID regex")
});
static RE_RSI_LIB: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?i)"libraryFolder"\s*:\s*"([^"]+)""#).expect("valid RE_RSI_LIB regex")
});

#[cfg(not(windows))]
static RE_LUG_CFG: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?:wine_prefix|install_dir|sc_dir)\s*=\s*["']?([^"'\r\n]+)"#)
        .expect("valid RE_LUG_CFG regex")
});
#[cfg(not(windows))]
static RE_LUTRIS_CFG: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?:prefix|working_dir)\s*:\s*([^\r\n]+)").expect("valid RE_LUTRIS_CFG regex")
});
#[cfg(not(windows))]
static RE_STEAM_VDF: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#""path"\s+"([^"]+)""#).expect("valid RE_STEAM_VDF regex")
});

fn is_false(b: &bool) -> bool {
    !*b
}

/// Completed Star Citizen terminal trade extracted from `Game.log`.
/// Never carries player names or player IDs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TradeEvent {
    pub kind: String,
    pub loc: String,
    pub shop: String,
    pub guid: String,
    pub inv: Vec<String>,
    pub price: f64,
    pub qty: f64,
    pub time: i64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub loc_stale: bool,
    #[serde(skip)]
    pub tel: Option<serde_json::Value>,
}

#[derive(Debug, Clone)]
struct PendingBuy {
    trade: TradeEvent,
    shop_id: String,
    at_ms: u64,
}

#[derive(Default)]
struct BestLog {
    seen: HashSet<PathBuf>,
    best: Option<(SystemTime, PathBuf)>,
}

impl BestLog {
    fn consider(&mut self, path: PathBuf) {
        let Ok(meta) = fs::metadata(&path) else {
            return;
        };
        if !meta.is_file() {
            return;
        }
        let key = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !self.seen.insert(key) {
            return;
        }
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let replace = match &self.best {
            None => true,
            Some((best_t, _)) => mtime > *best_t,
        };
        if replace {
            self.best = Some((mtime, path));
        }
    }

    fn into_path(self) -> Option<PathBuf> {
        self.best.map(|(_, p)| p)
    }
}

/// Locates the most recently modified Star Citizen `Game.log` across custom paths,
/// RSI Launcher configs, Windows fixed drives, or Linux Wine/Proton/LUG/Lutris/Heroic/Bottles/Steam prefixes.
pub fn find_game_log(custom: &str) -> Option<PathBuf> {
    if let Some(hit) = check_custom_path(custom) {
        return Some(hit);
    }
    find_platform_game_log()
}

fn check_custom_path(custom: &str) -> Option<PathBuf> {
    let trimmed = custom.trim().trim_matches(|c| c == '"' || c == '\'');
    if trimmed.is_empty() {
        return None;
    }
    let path = expand_tilde(trimmed);
    if path.is_file() {
        return Some(path);
    }
    if path.is_dir() {
        let mut best = BestLog::default();
        collect_root_candidates(&path, &mut best);
        return best.into_path();
    }
    None
}

fn collect_root_candidates(root: &Path, best: &mut BestLog) {
    if !root.is_dir() {
        return;
    }
    best.consider(root.join("Game.log"));
    for ch in CHANNELS {
        best.consider(root.join(ch).join("Game.log"));
        best.consider(root.join("StarCitizen").join(ch).join("Game.log"));
    }
    let rsi_sc = root.join("Roberts Space Industries").join("StarCitizen");
    if rsi_sc.is_dir() {
        for ch in CHANNELS {
            best.consider(rsi_sc.join(ch).join("Game.log"));
        }
    }
    #[cfg(not(windows))]
    {
        for sub in [
            Path::new("drive_c")
                .join("Program Files")
                .join("Roberts Space Industries")
                .join("StarCitizen"),
            Path::new("pfx")
                .join("drive_c")
                .join("Program Files")
                .join("Roberts Space Industries")
                .join("StarCitizen"),
        ] {
            let sr = root.join(sub);
            if sr.is_dir() {
                for ch in CHANNELS {
                    best.consider(sr.join(ch).join("Game.log"));
                }
            }
        }
    }
}

#[cfg(windows)]
fn expand_tilde(raw: &str) -> PathBuf {
    PathBuf::from(raw)
}

#[cfg(not(windows))]
fn expand_tilde(raw: &str) -> PathBuf {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    if raw == "~" || raw == "$HOME" || raw == "${HOME}" {
        if let Some(h) = home() {
            return h;
        }
    } else if let Some(rest) = raw
        .strip_prefix("~/")
        .or_else(|| raw.strip_prefix("$HOME/"))
        .or_else(|| raw.strip_prefix("${HOME}/"))
    {
        if let Some(h) = home() {
            return h.join(rest);
        }
    }
    PathBuf::from(raw)
}

#[cfg(windows)]
fn is_fixed_drive(letter: char) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;

    // Win32 DRIVE_FIXED = 3 (winbase.h)
    const DRIVE_FIXED: u32 = 3;
    let wide: [u16; 4] = [letter as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: `wide` is a valid NUL-terminated UTF-16 drive root path such as `C:\`.
    unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) == DRIVE_FIXED }
}

#[cfg(windows)]
fn find_platform_game_log() -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut seen_roots: HashSet<String> = HashSet::new();
    let mut push_root = |p: PathBuf| {
        let key = p.to_string_lossy().to_ascii_lowercase();
        if seen_roots.insert(key) {
            roots.push(p);
        }
    };

    if let Some(appdata) = std::env::var_os("APPDATA") {
        let rsi_log = PathBuf::from(appdata)
            .join("rsilauncher")
            .join("logs")
            .join("log.log");
        if let Ok(bytes) = read_tail_bytes(&rsi_log, RSI_LOG_TAIL_BYTES) {
            let txt = String::from_utf8_lossy(&bytes);
            for caps in RE_RSI_LIB.captures_iter(&txt) {
                let raw = caps[1].trim();
                let is_unc = raw.starts_with(r"\\\\");
                let mut unescaped = raw.replace(r"\\", r"\");
                while unescaped.contains(r"\\") {
                    unescaped = unescaped.replace(r"\\", r"\");
                }
                if is_unc && !unescaped.starts_with(r"\\") {
                    unescaped.insert(0, '\\');
                }
                let p = PathBuf::from(unescaped.trim());
                if p.is_dir() {
                    push_root(p.join("StarCitizen"));
                    push_root(p);
                }
            }
        }
    }

    const SUBS: [&str; 4] = [
        r"Program Files\Roberts Space Industries\StarCitizen",
        r"Roberts Space Industries\StarCitizen",
        r"Games\Roberts Space Industries\StarCitizen",
        r"StarCitizen",
    ];
    for letter in 'C'..='Z' {
        if !is_fixed_drive(letter) {
            continue;
        }
        let drive = PathBuf::from(format!("{letter}:\\"));
        for sub in SUBS {
            push_root(drive.join(sub));
        }
    }

    let mut best = BestLog::default();
    for root in roots {
        for ch in CHANNELS {
            best.consider(root.join(ch).join("Game.log"));
        }
    }
    best.into_path()
}

#[cfg(not(windows))]
fn read_capped_bytes(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    let f = File::open(path).ok()?;
    let mut buf = Vec::new();
    f.take(max_bytes).read_to_end(&mut buf).ok()?;
    Some(buf)
}

#[cfg(not(windows))]
fn read_capped_string(path: &Path, max_bytes: u64) -> Option<String> {
    read_capped_bytes(path, max_bytes).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// Translates a Windows `libraryFolder` value from an RSI Launcher log inside a Wine prefix
/// to its host Linux path (`Z:/` -> `/...`, otherwise `dosdevices/<drv>:` or `drive_<drv>`).
#[cfg(not(windows))]
fn map_wine_library_folder(prefix: &Path, raw: &str) -> Option<PathBuf> {
    let mut norm = raw.trim().replace("\\\\", "/").replace('\\', "/");
    while norm.contains("//") {
        norm = norm.replace("//", "/");
    }
    let bytes = norm.as_bytes();
    if bytes.len() < 2 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let drv = (bytes[0] as char).to_ascii_lowercase();
    let rest = norm[2..].trim_start_matches('/');
    if drv == 'z' {
        Some(PathBuf::from(format!("/{rest}")))
    } else {
        let dd = prefix.join("dosdevices").join(format!("{drv}:"));
        if dd.is_dir() {
            let base = fs::canonicalize(&dd).unwrap_or(dd);
            Some(base.join(rest))
        } else {
            Some(prefix.join(format!("drive_{drv}")).join(rest))
        }
    }
}

#[cfg(not(windows))]
fn strip_matching_quotes(s: &str) -> &str {
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"'))
            || (s.starts_with('\'') && s.ends_with('\'')))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

#[cfg(not(windows))]
fn collect_lug_roots(xdg_cfg: &Path, roots: &mut Vec<PathBuf>) {
    let lug_dir = xdg_cfg.join("starcitizen-lug");
    for conf_name in ["winedir.conf", "gamedir.conf"] {
        if let Some(txt) = read_capped_string(&lug_dir.join(conf_name), 256 * 1024) {
            if let Some(line) = txt.lines().map(str::trim).find(|l| !l.is_empty()) {
                let val = strip_matching_quotes(line).trim();
                if !val.is_empty() {
                    roots.push(expand_tilde(val));
                }
            }
        }
    }
    let lug_cfg = lug_dir.join("config.sh");
    if let Some(txt) = read_capped_string(&lug_cfg, 256 * 1024) {
        for caps in RE_LUG_CFG.captures_iter(&txt) {
            let val = caps[1].trim();
            if !val.is_empty() {
                roots.push(expand_tilde(val));
            }
        }
    }
}

#[cfg(not(windows))]
fn find_platform_game_log() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let xdg_cfg: Option<PathBuf> = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".config")));
    let mut roots: Vec<PathBuf> = Vec::new();

    if let Some(ref h) = home {
        roots.extend([
            h.join("Games").join("star-citizen"),
            h.join("Games").join("starcitizen"),
            h.join("Games").join("StarCitizen"),
            h.join("Games")
                .join("Heroic")
                .join("Prefixes")
                .join("StarCitizen"),
            h.join("Games")
                .join("Heroic")
                .join("Prefixes")
                .join("star-citizen"),
            h.join("Games")
                .join("Heroic")
                .join("Prefixes")
                .join("default")
                .join("StarCitizen"),
            h.join("Games")
                .join("Heroic")
                .join("Prefixes")
                .join("default")
                .join("star-citizen"),
            h.join("StarCitizen"),
        ]);
    }

    // Running StarCitizen.exe / RSI Launcher processes via /proc/<pid>
    if let Ok(entries) = fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(pid_str) = name.to_str() else {
                continue;
            };
            if pid_str.is_empty() || !pid_str.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let proc_dir = entry.path();
            let Some(cl_bytes) = read_capped_bytes(&proc_dir.join("cmdline"), 4096) else {
                continue;
            };
            let cl = String::from_utf8_lossy(&cl_bytes).to_ascii_lowercase();
            if !cl.contains("starcitizen.exe")
                && !cl.contains("rsilauncher")
                && !cl.contains("rsi launcher")
            {
                continue;
            }
            if let Ok(cwd) = fs::read_link(proc_dir.join("cwd")) {
                if let Some(parent) = cwd.parent() {
                    roots.push(parent.to_path_buf());
                }
                roots.push(cwd);
            }
            if let Some(env_bytes) = read_capped_bytes(&proc_dir.join("environ"), 65_536) {
                for kv in env_bytes.split(|&b| b == 0) {
                    if let Some(val) = kv.strip_prefix(b"WINEPREFIX=") {
                        let p = String::from_utf8_lossy(val);
                        if !p.is_empty() {
                            roots.push(PathBuf::from(p.as_ref()));
                        }
                    }
                }
            }
        }
    }

    // LUG Helper (modern winedir.conf/gamedir.conf + legacy config.sh)
    if let Some(ref cfg) = xdg_cfg {
        collect_lug_roots(cfg, &mut roots);
    }

    // Lutris (native XDG + Flatpak)
    let mut lutris_dirs: Vec<PathBuf> = Vec::new();
    if let Some(ref cfg) = xdg_cfg {
        lutris_dirs.push(cfg.join("lutris").join("games"));
    }
    if let Some(ref h) = home {
        lutris_dirs.push(
            h.join(".var")
                .join("app")
                .join("net.lutris.Lutris")
                .join("config")
                .join("lutris")
                .join("games"),
        );
    }
    for lg_dir in lutris_dirs {
        if let Ok(entries) = fs::read_dir(&lg_dir) {
            for entry in entries.flatten() {
                let fn_lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if !(fn_lower.contains("star") && fn_lower.contains("citizen")) {
                    continue;
                }
                if let Some(txt) = read_capped_string(&entry.path(), 256 * 1024) {
                    for caps in RE_LUTRIS_CFG.captures_iter(&txt) {
                        let val = caps[1].trim().trim_matches(|c| c == '"' || c == '\'');
                        if !val.is_empty() {
                            roots.push(expand_tilde(val));
                        }
                    }
                }
            }
        }
    }

    if let Some(ref h) = home {

        // Bottles (native + Flatpak)
        for bot_dir in [
            h.join(".local").join("share").join("bottles").join("bottles"),
            h.join(".var")
                .join("app")
                .join("com.usebottles.bottles")
                .join("data")
                .join("bottles")
                .join("bottles"),
        ] {
            if let Ok(entries) = fs::read_dir(&bot_dir) {
                for entry in entries.flatten() {
                    roots.push(entry.path());
                }
            }
        }

        // Steam / Proton compatdata + libraryfolders.vdf (native + Flatpak)
        let steam_bases = [
            h.join(".local").join("share").join("Steam"),
            h.join(".steam").join("steam"),
            h.join(".var")
                .join("app")
                .join("com.valvesoftware.Steam")
                .join(".local")
                .join("share")
                .join("Steam"),
        ];
        let mut compat_dirs: Vec<PathBuf> = Vec::new();
        for sb in &steam_bases {
            let cd = sb.join("steamapps").join("compatdata");
            if cd.is_dir() {
                compat_dirs.push(cd);
            }
            let vdf = sb.join("steamapps").join("libraryfolders.vdf");
            if let Some(txt) = read_capped_string(&vdf, 1024 * 1024) {
                for caps in RE_STEAM_VDF.captures_iter(&txt) {
                    let lib_path = caps[1].replace("\\\\", "/");
                    let cd2 = PathBuf::from(lib_path).join("steamapps").join("compatdata");
                    if cd2.is_dir() {
                        compat_dirs.push(cd2);
                    }
                }
            }
        }

        let mut seen_cd: HashSet<PathBuf> = HashSet::new();
        for st_dir in compat_dirs {
            let real_cd = fs::canonicalize(&st_dir).unwrap_or_else(|_| st_dir.clone());
            if !seen_cd.insert(real_cd) {
                continue;
            }
            if let Ok(entries) = fs::read_dir(&st_dir) {
                for entry in entries.flatten() {
                    let pfx = entry.path().join("pfx");
                    // Match `Roberts Space Industries` (without requiring `/StarCitizen`) so
                    // prefixes that only house RSI Launcher still yield custom `libraryFolder` paths.
                    if pfx
                        .join("drive_c")
                        .join("Program Files")
                        .join("Roberts Space Industries")
                        .is_dir()
                    {
                        roots.push(pfx);
                    }
                }
            }
        }
    }

    // Deduplicate prefixes before scanning RSI Launcher log.log inside each prefix
    let mut uniq_roots: Vec<PathBuf> = Vec::new();
    let mut seen_roots: HashSet<PathBuf> = HashSet::new();
    for r in roots {
        if r.as_os_str().is_empty() {
            continue;
        }
        let key = fs::canonicalize(&r).unwrap_or_else(|_| r.clone());
        if seen_roots.insert(key) {
            uniq_roots.push(r);
        }
    }

    let snapshot = uniq_roots.clone();
    for r in &snapshot {
        for prefix in [r.clone(), r.join("pfx")] {
            let users_dir = prefix.join("drive_c").join("users");
            let Ok(users) = fs::read_dir(&users_dir) else {
                continue;
            };
            for user in users.flatten() {
                let rsi_log = user
                    .path()
                    .join("AppData")
                    .join("Roaming")
                    .join("rsilauncher")
                    .join("logs")
                    .join("log.log");
                let Ok(bytes) = read_tail_bytes(&rsi_log, RSI_LOG_TAIL_BYTES) else {
                    continue;
                };
                let txt = String::from_utf8_lossy(&bytes);
                for caps in RE_RSI_LIB.captures_iter(&txt) {
                    if let Some(mapped) = map_wine_library_folder(&prefix, &caps[1]) {
                        let key = fs::canonicalize(&mapped).unwrap_or_else(|_| mapped.clone());
                        if seen_roots.insert(key) {
                            uniq_roots.push(mapped);
                        }
                    }
                }
            }
        }
    }

    let mut best = BestLog::default();
    for r in uniq_roots {
        collect_root_candidates(&r, &mut best);
    }
    best.into_path()
}

/// Tails Star Citizen's `Game.log`, tracks current location & shop inventory, and emits
/// confirmed terminal buy/sell `TradeEvent`s with debouncing and rotation recovery.
pub struct GameLogWatcher {
    path: PathBuf,
    pos: Option<u64>,
    first_line_sig: [u8; FIRST_LINE_SIG_BYTES],
    first_line_sig_len: usize,
    last_mtime: Option<SystemTime>,
    #[cfg(unix)]
    file_id: Option<(u64, u64)>,
    #[cfg(windows)]
    created: Option<SystemTime>,
    // Raw incomplete line bytes after last '\n' so multi-byte UTF-8 chars never tear across chunk boundaries.
    rest: Vec<u8>,
    loc: Option<String>,
    // Immutable first `(shop_id, shop_name)` seen under the current `loc` to detect station drift without `<RequestLocationInventory>`.
    loc_trade_shop: Option<(String, String)>,
    // Set on departure/death/jump or external telemetry departure until next `<RequestLocationInventory>`.
    loc_dirty: bool,
    inv: HashMap<String, Vec<String>>,
    inv_order: VecDeque<String>,
    wait_buy: Vec<PendingBuy>,
    ready: Vec<TradeEvent>,
    last_event: u64,
    epoch: Instant,
    last_now_ms: u64,
}

impl GameLogWatcher {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            pos: None,
            first_line_sig: [0u8; FIRST_LINE_SIG_BYTES],
            first_line_sig_len: 0,
            last_mtime: None,
            #[cfg(unix)]
            file_id: None,
            #[cfg(windows)]
            created: None,
            rest: Vec::new(),
            loc: None,
            loc_trade_shop: None,
            loc_dirty: false,
            inv: HashMap::new(),
            inv_order: VecDeque::new(),
            wait_buy: Vec::new(),
            ready: Vec::new(),
            last_event: 0,
            epoch: Instant::now(),
            last_now_ms: 0,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn set_path(&mut self, path: PathBuf) {
        if self.path == path {
            return;
        }
        self.path = path;
        self.pos = None;
        self.first_line_sig_len = 0;
        self.last_mtime = None;
        #[cfg(unix)]
        {
            self.file_id = None;
        }
        #[cfg(windows)]
        {
            self.created = None;
        }
        self.rest.clear();
        self.clear_session_state();
    }

    pub fn mark_loc_departed(&mut self) {
        self.loc_dirty = true;
        self.loc_trade_shop = None;
    }

    fn clear_session_state(&mut self) {
        self.loc = None;
        self.loc_trade_shop = None;
        self.loc_dirty = false;
        self.inv.clear();
        self.inv_order.clear();
        self.wait_buy.clear();
    }

    pub fn current_loc(&self) -> Option<&str> {
        self.loc.as_deref()
    }

    pub fn pending_count(&self) -> usize {
        self.ready.len()
    }

    pub fn poll(&mut self) {
        let now = self.now_ms();
        self.poll_at(now);
    }

    pub fn poll_at(&mut self, now_ms: u64) {
        self.last_now_ms = self.last_now_ms.max(now_ms);
        self.expire_at(now_ms);
        self.poll_file(now_ms);
    }

    pub fn take(&mut self) -> Vec<TradeEvent> {
        let now = self.now_ms();
        self.take_at(now)
    }

    pub fn take_at(&mut self, now_ms: u64) -> Vec<TradeEvent> {
        self.last_now_ms = self.last_now_ms.max(now_ms);
        self.expire_at(now_ms);
        if self.ready.is_empty() {
            return Vec::new();
        }
        let elapsed = now_ms.saturating_sub(self.last_event);
        if elapsed < DEBOUNCE_NORMAL_MS {
            return Vec::new();
        }
        if !self.wait_buy.is_empty() && elapsed < DEBOUNCE_PENDING_BUY_MS {
            return Vec::new();
        }
        let take_n = self.ready.len().min(MAX_TAKE_BATCH);
        self.ready.drain(..take_n).collect()
    }

    pub fn requeue(&mut self, batch: Vec<TradeEvent>) {
        let now = self.now_ms();
        self.requeue_at(batch, now);
    }

    pub fn requeue_at(&mut self, batch: Vec<TradeEvent>, now_ms: u64) {
        self.last_now_ms = self.last_now_ms.max(now_ms);
        if batch.is_empty() {
            return;
        }
        let mut combined = batch;
        combined.append(&mut self.ready);
        combined.truncate(MAX_READY_TRADES);
        self.ready = combined;
        self.last_event = now_ms;
    }

    fn now_ms(&self) -> u64 {
        let live = u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX);
        live.max(self.last_now_ms)
    }

    fn poll_file(&mut self, now_ms: u64) {
        // Fast idle skip via stat when size, file identity, and settled mtime (>2s old) are unchanged.
        if let Some(cur_pos) = self.pos {
            let Ok(meta) = fs::metadata(&self.path) else {
                return;
            };
            let meta_len = meta.len();
            let meta_mtime = meta.modified().ok();
            #[cfg(unix)]
            let id_same = {
                use std::os::unix::fs::MetadataExt;
                self.file_id == Some((meta.dev(), meta.ino()))
            };
            #[cfg(windows)]
            let id_same = match (self.created, meta.created().ok()) {
                (Some(prev), Some(cur)) => {
                    let diff = cur
                        .duration_since(prev)
                        .or_else(|_| prev.duration_since(cur))
                        .map(|d| d.as_secs_f64())
                        .unwrap_or(0.0);
                    diff <= 2.0
                }
                _ => false,
            };
            #[cfg(not(any(unix, windows)))]
            let id_same = true;

            let mtime_settled = self.last_mtime.is_some()
                && meta_mtime == self.last_mtime
                && meta_mtime
                    .and_then(|mt| SystemTime::now().duration_since(mt).ok())
                    .is_some_and(|age| age > std::time::Duration::from_secs(2));
            if meta_len == cur_pos && id_same && mtime_settled {
                return;
            }
        }

        let Ok(mut file) = open_shared(&self.path) else {
            return;
        };
        let Ok(meta) = file.metadata() else {
            return;
        };
        let len = meta.len();
        let cur_mtime = meta.modified().ok();
        #[cfg(unix)]
        let cur_file_id = {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino())
        };
        #[cfg(windows)]
        let cur_created = meta.created().ok();

        let Some(mut cur_pos) = self.pos else {
            // Startup tail: recover location, shop inventory, and shop anchor without queuing historical trades.
            let mut final_pos = len;
            for win_sz in [STARTUP_TAIL_SMALL, STARTUP_TAIL_WIDE] {
                self.loc = None;
                self.loc_trade_shop = None;
                self.loc_dirty = false;
                self.inv.clear();
                self.inv_order.clear();
                self.rest.clear();
                let start = len.saturating_sub(win_sz);
                let want = (len - start) as usize;
                if want == 0 {
                    final_pos = len;
                } else if file.seek(SeekFrom::Start(start)).is_ok() {
                    let mut tail = vec![0u8; want];
                    if let Ok(n) = read_all(&mut file, &mut tail) {
                        final_pos = start + n as u64;
                        let slice = &tail[..n];
                        if let Some(last_nl) = slice.iter().rposition(|&b| b == b'\n') {
                            for raw_line in slice[..last_nl].split(|&b| b == b'\n') {
                                let trimmed = strip_cr(raw_line);
                                if trimmed.len() > MAX_LINE_BYTES {
                                    continue;
                                }
                                let line = String::from_utf8_lossy(trimmed);
                                self.process_startup_line(&line);
                            }
                            let trailing = &slice[last_nl + 1..];
                            if trailing.len() <= MAX_REST_BYTES {
                                self.rest.extend_from_slice(trailing);
                            }
                        } else if slice.len() <= MAX_REST_BYTES {
                            self.rest.extend_from_slice(slice);
                        }
                    }
                }
                if self.loc.is_some() || len <= win_sz {
                    break;
                }
            }
            let (sig_buf, sig_len) = read_sig(&mut file, len);
            self.first_line_sig = sig_buf;
            self.first_line_sig_len = sig_len;
            self.pos = Some(final_pos);
            self.last_mtime = cur_mtime;
            #[cfg(unix)]
            {
                self.file_id = Some(cur_file_id);
            }
            #[cfg(windows)]
            {
                self.created = cur_created;
            }
            return;
        };

        let (cur_sig_buf, cur_sig_len) = read_sig(&mut file, len);
        #[cfg(unix)]
        let id_changed = self.file_id.is_some_and(|prev| prev != cur_file_id);
        #[cfg(not(unix))]
        let id_changed = false;

        #[cfg(windows)]
        let created_changed = match (self.created, cur_created) {
            (Some(prev), Some(cur)) => {
                let diff = cur
                    .duration_since(prev)
                    .or_else(|_| prev.duration_since(cur))
                    .map(|d| d.as_secs_f64())
                    .unwrap_or(0.0);
                diff > 2.0
            }
            _ => false,
        };
        #[cfg(not(windows))]
        let created_changed = false;

        let rotated = len < cur_pos
            || id_changed
            || created_changed
            || sig_changed(
                &self.first_line_sig[..self.first_line_sig_len],
                &cur_sig_buf[..cur_sig_len],
            );
        if rotated {
            cur_pos = 0;
            self.pos = Some(0);
            self.first_line_sig = cur_sig_buf;
            self.first_line_sig_len = cur_sig_len;
            self.last_mtime = cur_mtime;
            #[cfg(unix)]
            {
                self.file_id = Some(cur_file_id);
            }
            #[cfg(windows)]
            {
                self.created = cur_created;
            }
            self.rest.clear();
            self.clear_session_state();
        } else if cur_sig_len > self.first_line_sig_len {
            self.first_line_sig = cur_sig_buf;
            self.first_line_sig_len = cur_sig_len;
        }

        if len <= cur_pos {
            self.last_mtime = cur_mtime;
            return;
        }

        if file.seek(SeekFrom::Start(cur_pos)).is_err() {
            return;
        }
        let want = (len - cur_pos).min(MAX_CHUNK_BYTES as u64) as usize;
        let mut buf = vec![0u8; want];
        let Ok(n) = read_all(&mut file, &mut buf) else {
            return;
        };
        if n == 0 {
            return;
        }
        self.pos = Some(cur_pos + n as u64);
        self.last_mtime = cur_mtime;
        self.ingest_chunk(&buf[..n], now_ms);
    }

    fn ingest_chunk(&mut self, chunk: &[u8], now_ms: u64) {
        let Some(first_nl) = chunk.iter().position(|&b| b == b'\n') else {
            if self.rest.len() + chunk.len() > MAX_REST_BYTES {
                self.rest.clear();
            } else {
                self.rest.extend_from_slice(chunk);
            }
            return;
        };
        let last_nl = chunk
            .iter()
            .rposition(|&b| b == b'\n')
            .unwrap_or(first_nl);

        if !self.rest.is_empty() {
            if self.rest.len() + first_nl <= MAX_LINE_BYTES + 1 {
                self.rest.extend_from_slice(&chunk[..first_nl]);
                let stitched = std::mem::take(&mut self.rest);
                let trimmed = strip_cr(&stitched);
                if trimmed.len() <= MAX_LINE_BYTES {
                    let line = String::from_utf8_lossy(trimmed);
                    self.process_line(&line, now_ms);
                }
            } else {
                self.rest.clear();
            }
            if first_nl < last_nl {
                for raw_line in chunk[first_nl + 1..last_nl].split(|&b| b == b'\n') {
                    let trimmed = strip_cr(raw_line);
                    if trimmed.len() <= MAX_LINE_BYTES {
                        let line = String::from_utf8_lossy(trimmed);
                        self.process_line(&line, now_ms);
                    }
                }
            }
        } else {
            for raw_line in chunk[..last_nl].split(|&b| b == b'\n') {
                let trimmed = strip_cr(raw_line);
                if trimmed.len() <= MAX_LINE_BYTES {
                    let line = String::from_utf8_lossy(trimmed);
                    self.process_line(&line, now_ms);
                }
            }
        }

        let tail = &chunk[last_nl + 1..];
        if tail.len() <= MAX_REST_BYTES {
            self.rest.extend_from_slice(tail);
        }
    }

    fn process_startup_line(&mut self, line: &str) {
        if is_session_reset_line(line) {
            self.clear_session_state();
            return;
        }
        if is_loc_departure_line(line) {
            self.mark_loc_departed();
            return;
        }
        if line.contains("<RequestLocationInventory>") {
            if let Some(caps) = RE_LOC.captures(line) {
                self.update_location(&caps[1]);
            }
        } else if line.contains("LoadShopInventoryData") {
            if let Some(caps) = RE_INV.captures(line) {
                self.add_inv(&caps[1], &caps[2]);
            }
        } else if self.loc.is_some() && line.contains("SendCommodityBuyRequest") {
            if let Some(caps) = RE_BUY.captures(line) {
                if let (Some(pc), Some(qc)) = (parse_pos_f64(&caps[3]), parse_pos_f64(&caps[5])) {
                    let price = (pc * 100.0 * 100.0).round() / 100.0;
                    let qty = (qc / 100.0 * 1000.0).round() / 1000.0;
                    if price.is_finite() && qty.is_finite() && price > 0.0 && qty > 0.0 {
                        let _ = self.check_and_record_trade_shop(&caps[1], &caps[2]);
                    }
                }
            }
        } else if self.loc.is_some() && line.contains("SendCommoditySellRequest") {
            if let Some(caps) = RE_SELL.captures(line) {
                if let (Some(amt), Some(q)) = (parse_pos_f64(&caps[3]), parse_pos_f64(&caps[5])) {
                    let price = ((amt / q) * 100.0).round() / 100.0;
                    let qty = (q * 1000.0).round() / 1000.0;
                    if price.is_finite() && qty.is_finite() && price > 0.0 && qty > 0.0 {
                        let _ = self.check_and_record_trade_shop(&caps[1], &caps[2]);
                    }
                }
            }
        }
    }

    fn process_line(&mut self, line: &str, now_ms: u64) {
        if is_session_reset_line(line) {
            self.clear_session_state();
            return;
        }
        if is_loc_departure_line(line) {
            self.mark_loc_departed();
            return;
        }
        if line.contains("<RequestLocationInventory>") {
            if let Some(caps) = RE_LOC.captures(line) {
                self.update_location(&caps[1]);
            }
            return;
        }
        if line.contains("LoadShopInventoryData") {
            if let Some(caps) = RE_INV.captures(line) {
                self.add_inv(&caps[1], &caps[2]);
            }
            return;
        }
        if line.contains("SendCommodityBuyRequest") {
            let Some(caps) = RE_BUY.captures(line) else {
                return;
            };
            let Some(loc) = self.loc.clone() else {
                return;
            };
            let (Some(pc), Some(qc)) = (parse_pos_f64(&caps[3]), parse_pos_f64(&caps[5])) else {
                return;
            };
            let price = (pc * 100.0 * 100.0).round() / 100.0;
            let qty = (qc / 100.0 * 1000.0).round() / 1000.0;
            if !price.is_finite() || !qty.is_finite() || price <= 0.0 || qty <= 0.0 {
                return;
            }
            let shop_id = caps[1].to_string();
            let loc_stale = self.check_and_record_trade_shop(&shop_id, &caps[2]);
            let trade = self.build_trade(
                "buy",
                loc,
                &caps[2],
                &caps[4],
                price,
                qty,
                time_of(line),
                &shop_id,
                loc_stale,
            );
            self.wait_buy.push(PendingBuy {
                trade,
                shop_id,
                at_ms: now_ms,
            });
            if self.wait_buy.len() > MAX_WAIT_BUY {
                let drop_n = self.wait_buy.len() - MAX_WAIT_BUY;
                self.wait_buy.drain(..drop_n);
            }
            self.last_event = now_ms;
            return;
        }
        if line.contains("AddPlayerCommodityItem") {
            let Some(caps) = RE_ADD.captures(line) else {
                return;
            };
            let sid = &caps[1];
            let guid = RE_ADD_GUID
                .captures(line)
                .map(|g| g[1].to_ascii_lowercase());
            let idx = match guid.as_deref() {
                Some(g) => self
                    .wait_buy
                    .iter()
                    .rposition(|w| w.shop_id == sid && w.trade.guid == g),
                None => self.wait_buy.iter().rposition(|w| w.shop_id == sid),
            };
            if let Some(i) = idx {
                let confirmed = self.wait_buy.remove(i);
                self.push_ready(confirmed.trade);
                self.last_event = now_ms;
            }
            return;
        }
        if line.contains("SendCommoditySellRequest") {
            let Some(caps) = RE_SELL.captures(line) else {
                return;
            };
            let Some(loc) = self.loc.clone() else {
                return;
            };
            let (Some(amt), Some(q)) = (parse_pos_f64(&caps[3]), parse_pos_f64(&caps[5])) else {
                return;
            };
            let price = ((amt / q) * 100.0).round() / 100.0;
            let qty = (q * 1000.0).round() / 1000.0;
            if !price.is_finite() || !qty.is_finite() || price <= 0.0 || qty <= 0.0 {
                return;
            }
            let loc_stale = self.check_and_record_trade_shop(&caps[1], &caps[2]);
            let trade = self.build_trade(
                "sell",
                loc,
                &caps[2],
                &caps[4],
                price,
                qty,
                time_of(line),
                &caps[1],
                loc_stale,
            );
            self.push_ready(trade);
            self.last_event = now_ms;
        }
    }

    fn update_location(&mut self, next_loc: &str) {
        // Every `<RequestLocationInventory>` proves a fresh station visit; clear shop anchor & dirty flag.
        self.loc_trade_shop = None;
        self.loc_dirty = false;
        if self.loc.as_deref() != Some(next_loc) {
            self.loc = Some(next_loc.to_string());
            self.inv.clear();
            self.inv_order.clear();
        }
    }

    fn check_and_record_trade_shop(&mut self, shop_id: &str, shop_name: &str) -> bool {
        if self.loc_dirty {
            return true;
        }
        if let Some((ref prev_id, ref prev_name)) = self.loc_trade_shop {
            // Keep first shop anchor immutable so multi-hop drift cannot overwrite it.
            return prev_id != shop_id || !prev_name.eq_ignore_ascii_case(shop_name);
        }
        self.loc_trade_shop = Some((shop_id.to_string(), shop_name.to_string()));
        false
    }

    fn add_inv(&mut self, shop_id: &str, commodity: &str) {
        if !self.inv.contains_key(shop_id) {
            while self.inv.len() >= MAX_INV_SHOPS {
                if let Some(oldest) = self.inv_order.pop_front() {
                    self.inv.remove(&oldest);
                } else {
                    self.inv.clear();
                    break;
                }
            }
            let sid = shop_id.to_string();
            self.inv_order.push_back(sid.clone());
            self.inv.insert(sid, Vec::new());
        }
        if let Some(list) = self.inv.get_mut(shop_id) {
            if list.len() < MAX_INV_COMMODITIES && !list.iter().any(|c| c == commodity) {
                list.push(commodity.to_string());
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_trade(
        &self,
        kind: &str,
        loc: String,
        shop: &str,
        guid: &str,
        price: f64,
        qty: f64,
        time: i64,
        shop_id: &str,
        loc_stale: bool,
    ) -> TradeEvent {
        let inv = self.inv.get(shop_id).cloned().unwrap_or_default();
        TradeEvent {
            kind: kind.to_string(),
            loc,
            shop: shop.to_string(),
            guid: guid.to_ascii_lowercase(),
            inv,
            price,
            qty,
            time,
            loc_stale,
            tel: None,
        }
    }

    fn push_ready(&mut self, trade: TradeEvent) {
        self.ready.push(trade);
        if self.ready.len() > MAX_READY_TRADES {
            let drop_n = self.ready.len() - MAX_READY_TRADES;
            self.ready.drain(..drop_n);
        }
    }

    fn expire_at(&mut self, now_ms: u64) {
        self.wait_buy
            .retain(|w| now_ms.saturating_sub(w.at_ms) < WAIT_BUY_EXPIRY_MS);
    }
}

fn open_shared(path: &Path) -> std::io::Result<File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE so Star Citizen can keep writing Game.log.
        fs::OpenOptions::new().read(true).share_mode(0x7).open(path)
    }
    #[cfg(not(windows))]
    {
        File::open(path)
    }
}

fn read_all(file: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut total = 0;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(total)
}

fn read_tail_bytes(path: &Path, max_bytes: u64) -> std::io::Result<Vec<u8>> {
    let mut file = open_shared(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(max_bytes);
    let want = (len - start) as usize;
    if want == 0 {
        return Ok(Vec::new());
    }
    file.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0u8; want];
    let n = read_all(&mut file, &mut buf)?;
    buf.truncate(n);
    Ok(buf)
}

fn is_session_reset_line(line: &str) -> bool {
    // `<EndMission>` fires on every completed, failed, or abandoned PU contract, so it must not
    // clear session location or shop inventory.
    line.contains("Loading screen for Frontend")
        || line.contains("SC_Frontend")
        || line.contains("Channel Disconnected")
        || line.contains("OnClientDisconnected")
        || line.contains("<SystemQuit>")
        || line.contains("<AccountLoginCharacterStatus>")
}

fn is_loc_departure_line(line: &str) -> bool {
    line.contains("<Jump Drive Request State Change>")
        || line.contains("<Actor Death>")
        || line.contains("<Spawn Flow>")
}

fn read_sig(file: &mut File, len: u64) -> ([u8; FIRST_LINE_SIG_BYTES], usize) {
    let mut buf = [0u8; FIRST_LINE_SIG_BYTES];
    if len == 0 || file.seek(SeekFrom::Start(0)).is_err() {
        return (buf, 0);
    }
    let want = len.min(FIRST_LINE_SIG_BYTES as u64) as usize;
    match read_all(file, &mut buf[..want]) {
        Ok(n) => (buf, n),
        Err(_) => (buf, 0),
    }
}

fn sig_changed(prev: &[u8], cur: &[u8]) -> bool {
    if prev.is_empty() || cur.is_empty() {
        return false;
    }
    let n = prev.len().min(cur.len());
    prev[..n] != cur[..n]
}

fn strip_cr(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\r").unwrap_or(line)
}

fn parse_pos_f64(s: &str) -> Option<f64> {
    s.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0)
}

fn parse_log_timestamp(line: &str) -> Option<i64> {
    let rest = line.strip_prefix('<')?;
    let end = rest.find('>')?;
    if !(10..=64).contains(&end) {
        return None;
    }
    let ts = &rest[..end];
    if let Ok(dt) = DateTime::parse_from_rfc3339(ts) {
        return Some(dt.timestamp_millis());
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(ts, "%Y-%m-%dT%H:%M:%S%.f") {
        return Some(ndt.and_utc().timestamp_millis());
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(ts, "%Y-%m-%d %H:%M:%S%.f") {
        return Some(ndt.and_utc().timestamp_millis());
    }
    None
}

fn time_of(line: &str) -> i64 {
    parse_log_timestamp(line).unwrap_or_else(|| Utc::now().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cd_gamelog_test_{}_{}_{}",
            std::process::id(),
            seq,
            name
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn append_line(path: &Path, line: &str) {
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        f.write_all(line.as_bytes()).unwrap();
        f.write_all(b"\n").unwrap();
    }

    const GUID_A: &str = "11111111-2222-3333-4444-555555555555";
    const GUID_B: &str = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE";

    #[test]
    fn startup_tail_loads_loc_and_inv_without_emitting_historical_trades() {
        let dir = temp_dir("startup_tail");
        let log = dir.join("Game.log");

        append_line(
            &log,
            "<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[Stanton1_Lorville]",
        );
        append_line(
            &log,
            "<2026-04-12T10:00:01.000Z> LoadShopInventoryData shopId[42] commodityName[Gold]",
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:02.000Z> SendCommodityBuyRequest shopId[42] shopName[TDD_Lorville] shopPricePerCentiSCU[55.25] resourceGUID[{GUID_A}] quantity[100 cSCU]"
            ),
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:03.000Z> AddPlayerCommodityItem shopId[42] resourceGUID[{GUID_A}]"
            ),
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:04.000Z> SendCommoditySellRequest shopId[42] shopName[TDD_Lorville] amount[12000] resourceGUID[{GUID_A}] quantity[2 SCU]"
            ),
        );

        let mut watcher = GameLogWatcher::new(log.clone());
        watcher.poll_at(1_000);

        assert_eq!(watcher.current_loc(), Some("Stanton1_Lorville"));
        assert_eq!(watcher.pending_count(), 0);
        assert!(watcher.take_at(10_000).is_empty());

        // Subsequent live sell uses the startup-recovered location & shop inventory
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:05:00.500Z> SendCommoditySellRequest shopId[42] shopName[TDD_Lorville] amount[25000] resourceGUID[{GUID_B}] quantity[3 SCU]"
            ),
        );
        watcher.poll_at(11_000);
        assert_eq!(watcher.pending_count(), 1);
        let batch = watcher.take_at(12_500);
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].kind, "sell");
        assert_eq!(batch[0].loc, "Stanton1_Lorville");
        assert_eq!(batch[0].inv, vec!["Gold"]);
        assert_eq!(batch[0].guid, GUID_B.to_ascii_lowercase());
        assert_eq!(batch[0].price, 8333.33);
        assert_eq!(batch[0].qty, 3.0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_tail_widens_to_2mb_when_loc_older_than_256kb() {
        let dir = temp_dir("startup_widen");
        let log = dir.join("Game.log");

        append_line(
            &log,
            "<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[Pyro_RuinStation]",
        );
        append_line(
            &log,
            "<2026-04-12T10:00:01.000Z> LoadShopInventoryData shopId[77] commodityName[Beryl]",
        );
        {
            let mut f = fs::OpenOptions::new().append(true).open(&log).unwrap();
            let filler = "<2026-04-12T10:01:00.000Z> [Notice] Heartbeat padding line for 256KB tail test\n";
            for _ in 0..4_500 {
                f.write_all(filler.as_bytes()).unwrap();
            }
        }
        assert!(fs::metadata(&log).unwrap().len() > STARTUP_TAIL_SMALL);

        let mut watcher = GameLogWatcher::new(log.clone());
        watcher.poll_at(1_000);

        assert_eq!(watcher.current_loc(), Some("Pyro_RuinStation"));
        assert_eq!(
            watcher.inv.get("77").map(Vec::as_slice),
            Some(["Beryl".to_string()].as_slice())
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_location_preserves_inv_and_new_location_clears_inv() {
        let dir = temp_dir("same_loc_inv");
        let log = dir.join("Game.log");
        fs::write(&log, "").unwrap();

        let mut watcher = GameLogWatcher::new(log.clone());
        watcher.poll_at(1_000);

        append_line(
            &log,
            "<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[Area18]",
        );
        append_line(
            &log,
            "<2026-04-12T10:00:01.000Z> LoadShopInventoryData shopId[10] commodityName[Laranite]",
        );
        append_line(
            &log,
            "<2026-04-12T10:00:02.000Z> <RequestLocationInventory> Location[Area18]",
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:03.000Z> SendCommoditySellRequest shopId[10] shopName[TDD_A18] amount[3000] resourceGUID[{GUID_A}] quantity[1 SCU]"
            ),
        );
        watcher.poll_at(2_000);

        let first = watcher.take_at(3_500);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].inv, vec!["Laranite"]);

        // Moving to a different location must clear shop inventory
        append_line(
            &log,
            "<2026-04-12T10:05:00.000Z> <RequestLocationInventory> Location[NewBabbage]",
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:05:01.000Z> SendCommoditySellRequest shopId[10] shopName[TDD_NB] amount[4000] resourceGUID[{GUID_A}] quantity[2 SCU]"
            ),
        );
        watcher.poll_at(4_000);

        let second = watcher.take_at(5_500);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].loc, "NewBabbage");
        assert!(second[0].inv.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inv_enforces_64_fifo_shops_and_128_commodities_cap() {
        let dir = temp_dir("inv_caps");
        let log = dir.join("Game.log");
        fs::write(&log, "").unwrap();

        let mut watcher = GameLogWatcher::new(log.clone());
        watcher.poll_at(1_000);

        append_line(
            &log,
            "<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[Orison]",
        );
        for shop in 1..=66 {
            append_line(
                &log,
                &format!(
                    "<2026-04-12T10:00:01.000Z> LoadShopInventoryData shopId[{shop}] commodityName[Item_{shop}]"
                ),
            );
        }
        for c in 0..140 {
            append_line(
                &log,
                &format!(
                    "<2026-04-12T10:00:02.000Z> LoadShopInventoryData shopId[66] commodityName[Comm_{c}]"
                ),
            );
        }
        watcher.poll_at(2_000);

        assert_eq!(watcher.inv.len(), MAX_INV_SHOPS);
        assert!(!watcher.inv.contains_key("1"));
        assert!(!watcher.inv.contains_key("2"));
        assert!(watcher.inv.contains_key("3"));
        let shop66 = watcher.inv.get("66").unwrap();
        assert_eq!(shop66.len(), MAX_INV_COMMODITIES);
        assert!(shop66.iter().any(|c| c == "Comm_92"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lifo_and_guid_matching_on_add_player_commodity_item() {
        let dir = temp_dir("lifo_guid");
        let log = dir.join("Game.log");
        fs::write(&log, "").unwrap();

        let mut watcher = GameLogWatcher::new(log.clone());
        watcher.poll_at(1_000);

        append_line(
            &log,
            "<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[EverusHarbor]",
        );
        // Queue 3 pending buys in the same shop: GUID_A (older price 1000), GUID_B (price 2000), GUID_A (newer price 1100)
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:01.000Z> SendCommodityBuyRequest shopId[9] shopName[Admin_Everus] shopPricePerCentiSCU[10.0] resourceGUID[{GUID_A}] quantity[100 cSCU]"
            ),
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:02.000Z> SendCommodityBuyRequest shopId[9] shopName[Admin_Everus] shopPricePerCentiSCU[20.0] resourceGUID[{GUID_B}] quantity[150.5 cSCU]"
            ),
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:03.000Z> SendCommodityBuyRequest shopId[9] shopName[Admin_Everus] shopPricePerCentiSCU[11.0] resourceGUID[{GUID_A}] quantity[200 cSCU]"
            ),
        );
        // Confirm GUID_A -> must match newest GUID_A (1100, LIFO), NOT GUID_B and NOT older GUID_A
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:04.000Z> AddPlayerCommodityItem shopId[9] resourceGUID[{GUID_A}]"
            ),
        );
        // Confirm without GUID -> falls back to LIFO by shopId (remaining order: older GUID_A, GUID_B -> matches GUID_B)
        append_line(
            &log,
            "<2026-04-12T10:00:05.000Z> AddPlayerCommodityItem shopId[9]",
        );
        watcher.poll_at(2_000);

        // One buy still waiting (older GUID_A), so 1.5s debounce must wait until 6s
        assert!(watcher.take_at(3_500).is_empty());
        let out = watcher.take_at(8_000);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].guid, GUID_A.to_ascii_lowercase());
        assert_eq!(out[0].price, 1100.0);
        assert_eq!(out[0].qty, 2.0);
        assert_eq!(out[1].guid, GUID_B.to_ascii_lowercase());
        assert_eq!(out[1].price, 2000.0);
        assert_eq!(out[1].qty, 1.505);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_zero_negative_malformed_and_missing_location_trades() {
        let dir = temp_dir("invalid_guards");
        let log = dir.join("Game.log");
        fs::write(&log, "").unwrap();

        let mut watcher = GameLogWatcher::new(log.clone());
        watcher.poll_at(1_000);

        // Without location set, valid sell must be ignored
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:00.000Z> SendCommoditySellRequest shopId[5] shopName[Shop] amount[1000] resourceGUID[{GUID_A}] quantity[1 SCU]"
            ),
        );
        append_line(
            &log,
            "<2026-04-12T10:00:01.000Z> <RequestLocationInventory> Location[GrimHEX]",
        );
        // Zero and negative pc / qc / amt / q
        for bad in [
            format!("<2026-04-12T10:00:02.000Z> SendCommodityBuyRequest shopId[5] shopName[Shop] shopPricePerCentiSCU[0] resourceGUID[{GUID_A}] quantity[100 cSCU]"),
            format!("<2026-04-12T10:00:03.000Z> SendCommodityBuyRequest shopId[5] shopName[Shop] shopPricePerCentiSCU[-5.5] resourceGUID[{GUID_A}] quantity[100 cSCU]"),
            format!("<2026-04-12T10:00:04.000Z> SendCommodityBuyRequest shopId[5] shopName[Shop] shopPricePerCentiSCU[10.0] resourceGUID[{GUID_A}] quantity[0 cSCU]"),
            format!("<2026-04-12T10:00:05.000Z> SendCommodityBuyRequest shopId[5] shopName[Shop] shopPricePerCentiSCU[10.0] resourceGUID[{GUID_A}] quantity[-10 cSCU]"),
            format!("<2026-04-12T10:00:06.000Z> SendCommoditySellRequest shopId[5] shopName[Shop] amount[0] resourceGUID[{GUID_A}] quantity[2 SCU]"),
            format!("<2026-04-12T10:00:07.000Z> SendCommoditySellRequest shopId[5] shopName[Shop] amount[-500] resourceGUID[{GUID_A}] quantity[2 SCU]"),
            format!("<2026-04-12T10:00:08.000Z> SendCommoditySellRequest shopId[5] shopName[Shop] amount[500] resourceGUID[{GUID_A}] quantity[0 SCU]"),
            format!("<2026-04-12T10:00:09.000Z> SendCommoditySellRequest shopId[5] shopName[Shop] amount[500] resourceGUID[{GUID_A}] quantity[-2 SCU]"),
            format!("<2026-04-12T10:00:10.000Z> SendCommoditySellRequest shopId[5] shopName[Shop] amount[1.2.3] resourceGUID[{GUID_A}] quantity[2 SCU]"),
            format!("<2026-04-12T10:00:11.000Z> SendCommoditySellRequest shopId[5] shopName[Shop] amount[{}] resourceGUID[{GUID_A}] quantity[1 SCU]", "9".repeat(400)),
        ] {
            append_line(&log, &bad);
        }
        append_line(
            &log,
            "<2026-04-12T10:00:12.000Z> AddPlayerCommodityItem shopId[5]",
        );
        watcher.poll_at(2_000);

        assert_eq!(watcher.pending_count(), 0);
        assert!(watcher.wait_buy.is_empty());
        assert!(watcher.take_at(10_000).is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotation_truncation_and_first_128_byte_rewrite_reset_cleanly() {
        let dir = temp_dir("rotation");
        let log = dir.join("Game.log");

        let header_1 = "<2026-04-12T10:00:00.000Z> Log started session ONE - padding to make header well over 128 bytes for signature verification xyz\n";
        fs::write(&log, header_1).unwrap();

        let mut watcher = GameLogWatcher::new(log.clone());
        watcher.poll_at(1_000);

        append_line(
            &log,
            "<2026-04-12T10:00:01.000Z> <RequestLocationInventory> Location[LocSessionOne]",
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:02.000Z> SendCommodityBuyRequest shopId[1] shopName[S1] shopPricePerCentiSCU[10.0] resourceGUID[{GUID_A}] quantity[100 cSCU]"
            ),
        );
        watcher.poll_at(2_000);
        assert_eq!(watcher.current_loc(), Some("LocSessionOne"));
        assert_eq!(watcher.wait_buy.len(), 1);

        // Case 1: Truncation (shorter than previous pos)
        fs::write(
            &log,
            "<2026-04-12T11:00:00.000Z> <RequestLocationInventory> Location[LocSessionTwo]\n",
        )
        .unwrap();
        watcher.poll_at(3_000);
        assert_eq!(watcher.current_loc(), Some("LocSessionTwo"));
        assert!(watcher.wait_buy.is_empty());

        // Case 2: In-place rewrite LONGER than previous pos (same inode, different first 128 bytes)
        let header_3 = format!(
            "<2026-04-12T12:00:00.000Z> Log started session THREE - completely different first 128 bytes header longer than previous file\n\
             <2026-04-12T12:00:01.000Z> <RequestLocationInventory> Location[LocSessionThree]\n\
             <2026-04-12T12:00:02.000Z> SendCommoditySellRequest shopId[3] shopName[S3] amount[5000] resourceGUID[{GUID_B}] quantity[5 SCU]\n"
        );
        {
            // Truncate+rewrite via existing path keeps inode on Linux while growing file size
            let mut f = fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&log)
                .unwrap();
            f.write_all(header_3.as_bytes()).unwrap();
        }
        watcher.poll_at(4_000);
        assert_eq!(watcher.current_loc(), Some("LocSessionThree"));
        assert_eq!(watcher.pending_count(), 1);
        let batch = watcher.take_at(5_500);
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].loc, "LocSessionThree");
        assert_eq!(batch[0].price, 1000.0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn debounce_expiry_batch_cap_and_requeue_cap() {
        let dir = temp_dir("debounce_requeue");
        let log = dir.join("Game.log");
        fs::write(&log, "").unwrap();

        let mut watcher = GameLogWatcher::new(log.clone());
        watcher.poll_at(1_000);

        append_line(
            &log,
            "<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[PortTressler]",
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:01.000Z> SendCommoditySellRequest shopId[1] shopName[S] amount[1000] resourceGUID[{GUID_A}] quantity[1 SCU]"
            ),
        );
        watcher.poll_at(2_000);

        // Normal 1.5s debounce
        assert!(watcher.take_at(3_499).is_empty());
        let taken = watcher.take_at(3_500);
        assert_eq!(taken.len(), 1);
        assert_eq!(watcher.pending_count(), 0);

        // Pending buy forces 6s debounce, and expires after 30s
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:02.000Z> SendCommodityBuyRequest shopId[1] shopName[S] shopPricePerCentiSCU[10.0] resourceGUID[{GUID_A}] quantity[100 cSCU]"
            ),
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:03.000Z> SendCommoditySellRequest shopId[1] shopName[S] amount[2000] resourceGUID[{GUID_B}] quantity[1 SCU]"
            ),
        );
        watcher.poll_at(10_000);
        assert!(watcher.take_at(11_500).is_empty());
        assert!(watcher.take_at(15_999).is_empty());
        let after_6s = watcher.take_at(16_000);
        assert_eq!(after_6s.len(), 1);
        assert_eq!(watcher.wait_buy.len(), 1);

        // At +30s from buy (40_000 ms), unconfirmed buy expires
        watcher.poll_at(40_000);
        assert!(watcher.wait_buy.is_empty());

        // Requeue prepends to front, enforces 200 cap, refreshes last_event debounce
        let make_ev = |idx: i64| TradeEvent {
            kind: "sell".to_string(),
            loc: "PortTressler".to_string(),
            shop: "S".to_string(),
            guid: GUID_A.to_ascii_lowercase(),
            inv: Vec::new(),
            price: idx as f64,
            qty: 1.0,
            time: idx,
            loc_stale: false,
            tel: None,
        };
        let initial: Vec<TradeEvent> = (100..280).map(make_ev).collect(); // 180 items
        watcher.requeue_at(initial, 50_000);
        assert_eq!(watcher.pending_count(), 180);

        let retry: Vec<TradeEvent> = (1..=35).map(make_ev).collect(); // 35 items -> 215 capped to 200
        watcher.requeue_at(retry, 51_000);
        assert_eq!(watcher.pending_count(), MAX_READY_TRADES);

        // Debounced right after requeue
        assert!(watcher.take_at(52_499).is_empty());
        // Max 30 trades per take, starting with prepended retry items
        let batch = watcher.take_at(52_500);
        assert_eq!(batch.len(), MAX_TAKE_BATCH);
        assert_eq!(batch[0].time, 1);
        assert_eq!(batch[29].time, 30);
        assert_eq!(watcher.pending_count(), MAX_READY_TRADES - MAX_TAKE_BATCH);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_path_noop_when_unchanged_and_resets_when_changed() {
        let dir = temp_dir("set_path");
        let log_a = dir.join("A.log");
        let log_b = dir.join("B.log");
        fs::write(
            &log_a,
            "<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[LocA]\n",
        )
        .unwrap();
        fs::write(
            &log_b,
            "<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[LocB]\n",
        )
        .unwrap();

        let mut watcher = GameLogWatcher::new(log_a.clone());
        watcher.poll_at(1_000);
        assert_eq!(watcher.current_loc(), Some("LocA"));
        assert_eq!(watcher.path(), log_a.as_path());

        // Same path preserves state
        watcher.set_path(log_a.clone());
        assert_eq!(watcher.current_loc(), Some("LocA"));

        // Different path resets state and runs startup tail on new file
        watcher.set_path(log_b.clone());
        assert_eq!(watcher.path(), log_b.as_path());
        assert_eq!(watcher.current_loc(), None);
        watcher.poll_at(2_000);
        assert_eq!(watcher.current_loc(), Some("LocB"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn split_multibyte_utf8_across_polls_and_line_cap() {
        let dir = temp_dir("utf8_split");
        let log = dir.join("Game.log");
        fs::write(&log, "").unwrap();

        let mut watcher = GameLogWatcher::new(log.clone());
        watcher.poll_at(1_000);

        // Write Location with a multi-byte UTF-8 char ("Ü" = 0xC3 0x9C) split across two writes
        let full = "<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[Station_Ü_Test]\n";
        let bytes = full.as_bytes();
        let split_at = bytes.iter().position(|&b| b == 0xC3).unwrap() + 1;
        {
            let mut f = fs::OpenOptions::new().append(true).open(&log).unwrap();
            f.write_all(&bytes[..split_at]).unwrap();
        }
        watcher.poll_at(2_000);
        assert_eq!(watcher.current_loc(), None);

        {
            let mut f = fs::OpenOptions::new().append(true).open(&log).unwrap();
            f.write_all(&bytes[split_at..]).unwrap();
            // Also write an oversized >4096 line that must be skipped cleanly
            let oversized = format!(
                "<2026-04-12T10:00:01.000Z> <RequestLocationInventory> {} Location[ShouldBeIgnored]\n",
                "x".repeat(4200)
            );
            f.write_all(oversized.as_bytes()).unwrap();
        }
        watcher.poll_at(3_000);
        assert_eq!(watcher.current_loc(), Some("Station_Ü_Test"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_game_log_custom_file_and_channel_mtime_selection() {
        let dir = temp_dir("find_log");
        let live = dir.join("LIVE").join("Game.log");
        let ptu = dir.join("PTU").join("Game.log");
        fs::create_dir_all(live.parent().unwrap()).unwrap();
        fs::create_dir_all(ptu.parent().unwrap()).unwrap();
        fs::write(&live, "old").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&ptu, "newer").unwrap();

        // Direct file path
        assert_eq!(find_game_log(live.to_str().unwrap()), Some(live.clone()));
        // Directory containing channels -> newest mtime wins (PTU)
        assert_eq!(find_game_log(dir.to_str().unwrap()), Some(ptu.clone()));

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(not(windows))]
    #[test]
    fn wine_library_folder_mapping_z_dosdevices_and_fallback() {
        let dir = temp_dir("wine_map");
        let dos_d = dir.join("dosdevices").join("d:");
        let real_d = dir.join("external_disk");
        fs::create_dir_all(dos_d.parent().unwrap()).unwrap();
        fs::create_dir_all(&real_d).unwrap();
        std::os::unix::fs::symlink(&real_d, &dos_d).unwrap();

        assert_eq!(
            map_wine_library_folder(&dir, r"Z:\\mnt\\games\\StarCitizen"),
            Some(PathBuf::from("/mnt/games/StarCitizen"))
        );
        assert_eq!(
            map_wine_library_folder(&dir, r"D:\Games\RSI"),
            Some(fs::canonicalize(&real_d).unwrap().join("Games/RSI"))
        );
        assert_eq!(
            map_wine_library_folder(&dir, r"C:\Program Files\Roberts Space Industries"),
            Some(
                dir.join("drive_c")
                    .join("Program Files/Roberts Space Industries")
            )
        );
        assert_eq!(map_wine_library_folder(&dir, "relative/path"), None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_sc_log_timestamps_accurately() {
        let ms_z = parse_log_timestamp("<2026-04-12T18:45:03.123Z> foo").unwrap();
        assert_eq!(
            ms_z,
            DateTime::parse_from_rfc3339("2026-04-12T18:45:03.123Z")
                .unwrap()
                .timestamp_millis()
        );
        let ms_7 = parse_log_timestamp("<2026-04-12T18:45:03.1234567Z> foo").unwrap();
        assert_eq!(ms_7, ms_z);
        let ms_naive = parse_log_timestamp("<2026-04-12T18:45:03.123> foo").unwrap();
        assert_eq!(ms_naive, ms_z);
        assert_eq!(parse_log_timestamp("<RequestLocationInventory> foo"), None);
    }

    #[cfg(unix)]
    #[test]
    fn unix_inode_change_triggers_rotation_even_with_identical_header() {
        let dir = temp_dir("inode_rot");
        let log = dir.join("Game.log");
        let old = dir.join("Game.log.old");
        let shared_header = "<2026-04-12T10:00:00.000Z> Identical first 128 bytes header for inode replacement rotation test padding 0123456789abcdef0123456789\n";
        fs::write(&log, shared_header).unwrap();

        let mut watcher = GameLogWatcher::new(log.clone());
        watcher.poll_at(1_000);
        append_line(
            &log,
            "<2026-04-12T10:00:01.000Z> <RequestLocationInventory> Location[OldInodeLoc]",
        );
        watcher.poll_at(2_000);
        assert_eq!(watcher.current_loc(), Some("OldInodeLoc"));

        // Rotate by renaming old file and creating a brand-new inode with same prefix and larger size
        fs::rename(&log, &old).unwrap();
        let new_content = format!(
            "{shared_header}\
             <2026-04-12T10:05:00.000Z> <RequestLocationInventory> Location[NewInodeLoc]\n\
             <2026-04-12T10:05:01.000Z> SendCommoditySellRequest shopId[7] shopName[S7] amount[9000] resourceGUID[{GUID_A}] quantity[3 SCU]\n"
        );
        fs::write(&log, new_content).unwrap();

        watcher.poll_at(3_000);
        assert_eq!(watcher.current_loc(), Some("NewInodeLoc"));
        assert_eq!(watcher.pending_count(), 1);
        let out = watcher.take_at(4_500);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].price, 3000.0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wait_buy_cap_60_and_ready_cap_200_and_serde_roundtrip() {
        let dir = temp_dir("queue_caps");
        let log = dir.join("Game.log");
        fs::write(&log, "").unwrap();

        let mut watcher = GameLogWatcher::new(log.clone());
        watcher.poll_at(1_000);

        append_line(
            &log,
            "<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[BaijiniPoint]",
        );
        for i in 1..=70 {
            append_line(
                &log,
                &format!(
                    "<2026-04-12T10:00:01.000Z> SendCommodityBuyRequest shopId[2] shopName[Admin] shopPricePerCentiSCU[{i}.0] resourceGUID[{GUID_A}] quantity[100 cSCU]"
                ),
            );
        }
        watcher.poll_at(2_000);
        assert_eq!(watcher.wait_buy.len(), MAX_WAIT_BUY);
        // Oldest 10 dropped -> first remaining has price 11 * 100 = 1100.0
        assert_eq!(watcher.wait_buy[0].trade.price, 1100.0);

        // Expire wait_buy, then push 210 sells -> keeps newest 200
        watcher.poll_at(35_000);
        assert!(watcher.wait_buy.is_empty());
        for i in 1..=210 {
            append_line(
                &log,
                &format!(
                    "<2026-04-12T10:01:00.000Z> SendCommoditySellRequest shopId[2] shopName[Admin] amount[{i}00] resourceGUID[{GUID_B}] quantity[1 SCU]"
                ),
            );
        }
        watcher.poll_at(36_000);
        assert_eq!(watcher.pending_count(), MAX_READY_TRADES);

        let batch = watcher.take_at(38_000);
        assert_eq!(batch.len(), MAX_TAKE_BATCH);
        assert_eq!(batch[0].price, 1100.0); // 11 * 100

        // Empty requeue must not reset debounce timer; non-empty requeue via public requeue() does
        watcher.requeue(Vec::new());
        assert_eq!(watcher.pending_count(), MAX_READY_TRADES - MAX_TAKE_BATCH);

        let json = serde_json::to_string(&batch[0]).unwrap();
        let parsed: TradeEvent = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, batch[0]);
        assert!(json.contains("\"kind\":\"sell\""));
        assert!(json.contains("\"loc\":\"BaijiniPoint\""));
        assert!(json.contains("\"shop\":\"Admin\""));
        assert!(json.contains("\"guid\":\"aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee\""));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rest_buffer_resets_when_exceeding_1mib_without_newline() {
        let dir = temp_dir("rest_cap");
        let log = dir.join("Game.log");
        fs::write(&log, "").unwrap();

        let mut watcher = GameLogWatcher::new(log.clone());
        watcher.poll_at(1_000);

        {
            let mut f = fs::OpenOptions::new().append(true).open(&log).unwrap();
            let blob = vec![b'A'; MAX_REST_BYTES + 128];
            f.write_all(&blob).unwrap();
        }
        watcher.poll_at(2_000);
        assert!(watcher.rest.is_empty());

        append_line(
            &log,
            "\n<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[RecoveredAfterBlob]",
        );
        watcher.poll_at(3_000);
        assert_eq!(watcher.current_loc(), Some("RecoveredAfterBlob"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn add_player_commodity_with_unmatched_guid_does_not_confirm_other_buy() {
        let dir = temp_dir("guid_strict");
        let log = dir.join("Game.log");
        fs::write(&log, "").unwrap();

        let mut watcher = GameLogWatcher::new(log.clone());
        watcher.poll_at(1_000);

        append_line(
            &log,
            "<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[EverusHarbor]",
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:01.000Z> SendCommodityBuyRequest shopId[9] shopName[Admin_Everus] shopPricePerCentiSCU[10.0] resourceGUID[{GUID_A}] quantity[100 cSCU]"
            ),
        );
        // Unrelated AddPlayerCommodityItem with a DIFFERENT GUID must NOT fall back to shop-only matching.
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:02.000Z> AddPlayerCommodityItem shopId[9] resourceGUID[{GUID_B}]"
            ),
        );
        watcher.poll_at(2_000);

        assert_eq!(watcher.pending_count(), 0);
        assert_eq!(watcher.wait_buy.len(), 1);
        assert_eq!(watcher.wait_buy[0].trade.guid, GUID_A.to_ascii_lowercase());

        // Matching GUID confirms the pending buy cleanly.
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:03.000Z> AddPlayerCommodityItem shopId[9] resourceGUID[{GUID_A}]"
            ),
        );
        watcher.poll_at(3_000);
        assert_eq!(watcher.pending_count(), 1);
        assert!(watcher.wait_buy.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(not(windows))]
    #[test]
    fn expand_tilde_supports_home_env_prefixes() {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            assert_eq!(expand_tilde("~"), home);
            assert_eq!(expand_tilde("~/Games/sc"), home.join("Games/sc"));
            assert_eq!(expand_tilde("$HOME"), home);
            assert_eq!(expand_tilde("$HOME/Games/sc"), home.join("Games/sc"));
            assert_eq!(expand_tilde("${HOME}"), home);
            assert_eq!(expand_tilde("${HOME}/Games/sc"), home.join("Games/sc"));
            assert_eq!(
                expand_tilde("$HOME_OTHER/Games/sc"),
                PathBuf::from("$HOME_OTHER/Games/sc")
            );
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn collect_lug_roots_reads_winedir_gamedir_and_legacy_config_sh() {
        let dir = temp_dir("lug_xdg");
        let lug_dir = dir.join("starcitizen-lug");
        fs::create_dir_all(&lug_dir).unwrap();
        fs::write(lug_dir.join("winedir.conf"), "\n  \"/mnt/wine-sc\" \nignored\n").unwrap();
        fs::write(lug_dir.join("gamedir.conf"), "'/mnt/game-sc'\n").unwrap();
        fs::write(
            lug_dir.join("config.sh"),
            "wine_prefix=\"/mnt/legacy-prefix\"\n",
        )
        .unwrap();

        let mut roots = Vec::new();
        collect_lug_roots(&dir, &mut roots);
        assert_eq!(
            roots,
            vec![
                PathBuf::from("/mnt/wine-sc"),
                PathBuf::from("/mnt/game-sc"),
                PathBuf::from("/mnt/legacy-prefix"),
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_path_preserves_ready_trades_and_poll_at_expires_before_poll_file() {
        let dir = temp_dir("preserve_and_expire");
        let log_a = dir.join("A.log");
        let log_b = dir.join("B.log");
        fs::write(&log_a, "").unwrap();
        fs::write(&log_b, "").unwrap();

        let mut watcher = GameLogWatcher::new(log_a.clone());
        watcher.poll_at(1_000);

        append_line(
            &log_a,
            "<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[LocA]",
        );
        append_line(
            &log_a,
            &format!(
                "<2026-04-12T10:00:01.000Z> SendCommoditySellRequest shopId[1] shopName[S] amount[1000] resourceGUID[{GUID_A}] quantity[1 SCU]"
            ),
        );
        // Unconfirmed buy queued at t=2_000
        append_line(
            &log_a,
            &format!(
                "<2026-04-12T10:00:02.000Z> SendCommodityBuyRequest shopId[1] shopName[S] shopPricePerCentiSCU[10.0] resourceGUID[{GUID_B}] quantity[100 cSCU]"
            ),
        );
        watcher.poll_at(2_000);
        assert_eq!(watcher.pending_count(), 1);
        assert_eq!(watcher.wait_buy.len(), 1);

        // At t=33_000 (>30s later), AddPlayerCommodityItem arrives; expire_at runs BEFORE poll_file
        // so the expired buy must NOT be confirmed!
        append_line(
            &log_a,
            &format!(
                "<2026-04-12T10:00:33.000Z> AddPlayerCommodityItem shopId[1] resourceGUID[{GUID_B}]"
            ),
        );
        watcher.poll_at(33_000);
        assert!(watcher.wait_buy.is_empty());
        assert_eq!(watcher.pending_count(), 1);

        // Switching path preserves ready trades and debounce timestamp
        watcher.set_path(log_b.clone());
        assert_eq!(watcher.pending_count(), 1);
        let taken = watcher.take_at(34_000);
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].guid, GUID_A.to_ascii_lowercase());

        // Sub-precision buy/sell values rounding to 0.0 must be rejected
        watcher.poll_at(35_000);
        append_line(
            &log_b,
            "<2026-04-12T10:01:00.000Z> <RequestLocationInventory> Location[LocB]",
        );
        append_line(
            &log_b,
            &format!(
                "<2026-04-12T10:01:01.000Z> SendCommodityBuyRequest shopId[1] shopName[S] shopPricePerCentiSCU[0.00001] resourceGUID[{GUID_A}] quantity[100 cSCU]"
            ),
        );
        append_line(
            &log_b,
            &format!(
                "<2026-04-12T10:01:02.000Z> SendCommoditySellRequest shopId[1] shopName[S] amount[1] resourceGUID[{GUID_A}] quantity[0.0001 SCU]"
            ),
        );
        append_line(
            &log_b,
            &format!(
                "<2026-04-12T10:01:03.000Z> SendCommoditySellRequest shopId[1] shopName[S] amount[0.001] resourceGUID[{GUID_A}] quantity[100 SCU]"
            ),
        );
        watcher.poll_at(36_000);
        assert!(watcher.wait_buy.is_empty());
        assert_eq!(watcher.pending_count(), 0);

        // Custom parent folder with Roberts Space Industries/StarCitizen works on all platforms
        let rsi_log = dir
            .join("CustomParent")
            .join("Roberts Space Industries")
            .join("StarCitizen")
            .join("LIVE")
            .join("Game.log");
        fs::create_dir_all(rsi_log.parent().unwrap()).unwrap();
        fs::write(&rsi_log, "ok").unwrap();
        assert_eq!(
            find_game_log(dir.join("CustomParent").to_str().unwrap()),
            Some(rsi_log)
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_location_guard_flags_shop_switch_without_location_update() {
        let dir = temp_dir("loc_stale");
        let log = dir.join("Game.log");
        fs::write(&log, "").unwrap();

        let mut watcher = GameLogWatcher::new(log.clone());
        watcher.poll_at(1_000);

        append_line(
            &log,
            "<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[Stanton1_Lorville]",
        );
        // First trade at Lorville TDD -> loc_stale = false (anchor locked at 10 / TDD_Lorville).
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:01.000Z> SendCommoditySellRequest shopId[10] shopName[TDD_Lorville] amount[1000] resourceGUID[{GUID_A}] quantity[1 SCU]"
            ),
        );
        // Same shopId with case-insensitive matching shopName -> loc_stale = false.
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:02.000Z> SendCommoditySellRequest shopId[10] shopName[tdd_lorville] amount[1500] resourceGUID[{GUID_A}] quantity[1 SCU]"
            ),
        );
        // shopId-only change (generic shopName collision across stations) -> loc_stale = true.
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:03.000Z> SendCommoditySellRequest shopId[11] shopName[tdd_lorville] amount[2000] resourceGUID[{GUID_A}] quantity[1 SCU]"
            ),
        );
        // shopName-only change -> loc_stale = true.
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:00:04.000Z> SendCommoditySellRequest shopId[10] shopName[TDD_Other] amount[2500] resourceGUID[{GUID_A}] quantity[1 SCU]"
            ),
        );
        // Two-step drift: switching to (11, TDD_Area18) after (11, tdd_lorville) stays stale because anchor is immutable.
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:01:00.000Z> SendCommodityBuyRequest shopId[11] shopName[TDD_Area18] shopPricePerCentiSCU[30.0] resourceGUID[{GUID_B}] quantity[100 cSCU]"
            ),
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:01:01.000Z> AddPlayerCommodityItem shopId[11] resourceGUID[{GUID_B}]"
            ),
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:01:02.000Z> SendCommoditySellRequest shopId[99] shopName[TDD_Area18] amount[4000] resourceGUID[{GUID_B}] quantity[1 SCU]"
            ),
        );
        // Location update clears loc_trade_shop -> next trade at shop 99 is fresh (loc_stale = false).
        append_line(
            &log,
            "<2026-04-12T10:02:00.000Z> <RequestLocationInventory> Location[Stanton3_Area18]",
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:02:01.000Z> SendCommoditySellRequest shopId[99] shopName[TDD_Area18] amount[5000] resourceGUID[{GUID_B}] quantity[1 SCU]"
            ),
        );
        watcher.poll_at(2_000);

        let batch = watcher.take_at(4_000);
        assert_eq!(batch.len(), 7);
        assert!(!batch[0].loc_stale);
        assert!(!batch[1].loc_stale);
        assert!(batch[2].loc_stale); // shopId-only drift
        assert!(batch[3].loc_stale); // shopName-only drift
        assert!(batch[4].loc_stale); // two-step drift buy
        assert_eq!(batch[4].kind, "buy");
        assert!(batch[5].loc_stale); // switched sell
        assert_eq!(batch[5].kind, "sell");
        assert!(!batch[6].loc_stale);
        assert_eq!(batch[6].loc, "Stanton3_Area18");

        // Serde skips `loc_stale` when false and emits `"loc_stale":true` when true; `tel` is never serialized.
        let mut with_tel = batch[0].clone();
        with_tel.tel = Some(serde_json::json!({ "loc": "Lorville" }));
        let j_fresh = serde_json::to_string(&with_tel).unwrap();
        assert!(!j_fresh.contains("loc_stale"));
        assert!(!j_fresh.contains("\"tel\""));
        let j_stale = serde_json::to_string(&batch[4]).unwrap();
        assert!(j_stale.contains("\"loc_stale\":true"));

        // Rotation resets loc_trade_shop cleanly.
        fs::write(
            &log,
            format!(
                "<2026-04-12T11:00:00.000Z> <RequestLocationInventory> Location[NewLoc]\n\
                 <2026-04-12T11:00:01.000Z> SendCommoditySellRequest shopId[5] shopName[ShopX] amount[1000] resourceGUID[{GUID_A}] quantity[1 SCU]\n"
            ),
        )
        .unwrap();
        watcher.poll_at(5_000);
        let rotated_batch = watcher.take_at(7_000);
        assert_eq!(rotated_batch.len(), 1);
        assert!(!rotated_batch[0].loc_stale);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_reset_departure_and_startup_tail_anchor_and_partial_line() {
        let dir = temp_dir("session_dep_tail");
        let log = dir.join("Game.log");

        // Startup log: loc + historical sell seeding shop anchor (10, TDD_A18) + trailing incomplete line.
        let partial_head = "<2026-04-12T10:00:05.000Z> LoadShopInventoryData shopId[10] ";
        {
            let mut f = fs::File::create(&log).unwrap();
            writeln!(
                f,
                "<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[Stanton3_Area18]"
            )
            .unwrap();
            writeln!(
                f,
                "<2026-04-12T10:00:01.000Z> SendCommoditySellRequest shopId[10] shopName[TDD_A18] amount[1000] resourceGUID[{GUID_A}] quantity[1 SCU]"
            )
            .unwrap();
            f.write_all(partial_head.as_bytes()).unwrap();
        }

        let mut watcher = GameLogWatcher::new(log.clone());
        watcher.poll_at(1_000);
        assert_eq!(watcher.current_loc(), Some("Stanton3_Area18"));
        assert_eq!(watcher.pending_count(), 0);

        // Complete the trailing partial line from startup tail; inv must pick up "Titanium".
        {
            let mut f = fs::OpenOptions::new().append(true).open(&log).unwrap();
            f.write_all(b"commodityName[Titanium]\n").unwrap();
        }
        // Live trade at a DIFFERENT shop immediately after startup must be flagged stale via seeded anchor.
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:01:00.000Z> SendCommoditySellRequest shopId[20] shopName[Admin_Everus] amount[2000] resourceGUID[{GUID_A}] quantity[1 SCU]"
            ),
        );
        // Same-location <RequestLocationInventory> resets anchor/dirty while preserving inv.
        append_line(
            &log,
            "<2026-04-12T10:01:10.000Z> <RequestLocationInventory> Location[Stanton3_Area18]",
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:01:11.000Z> SendCommoditySellRequest shopId[10] shopName[TDD_A18] amount[3000] resourceGUID[{GUID_A}] quantity[1 SCU]"
            ),
        );
        watcher.poll_at(2_000);
        let b1 = watcher.take_at(4_000);
        assert_eq!(b1.len(), 2);
        assert!(b1[0].loc_stale);
        assert!(!b1[1].loc_stale);
        assert_eq!(b1[1].inv, vec!["Titanium"]);

        // External departure marks next trade stale until same-location <RequestLocationInventory> clears dirty.
        watcher.mark_loc_departed();
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:02:00.000Z> SendCommoditySellRequest shopId[10] shopName[TDD_A18] amount[3500] resourceGUID[{GUID_A}] quantity[1 SCU]"
            ),
        );
        append_line(
            &log,
            "<2026-04-12T10:02:05.000Z> <RequestLocationInventory> Location[Stanton3_Area18]",
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:02:06.000Z> SendCommoditySellRequest shopId[10] shopName[TDD_A18] amount[3600] resourceGUID[{GUID_A}] quantity[1 SCU]"
            ),
        );
        // Log departure markers (<Jump Drive Request State Change>, <Actor Death>, <Spawn Flow>) dirty loc.
        append_line(
            &log,
            "<2026-04-12T10:03:00.000Z> <Jump Drive Request State Change> initiating jump",
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:03:05.000Z> SendCommoditySellRequest shopId[10] shopName[TDD_A18] amount[3700] resourceGUID[{GUID_A}] quantity[1 SCU]"
            ),
        );
        watcher.poll_at(5_000);
        let b2 = watcher.take_at(7_000);
        assert_eq!(b2.len(), 3);
        assert!(b2[0].loc_stale);
        assert!(!b2[1].loc_stale);
        assert_eq!(b2[1].inv, vec!["Titanium"]);
        assert!(b2[2].loc_stale);

        // Session reset marker clears loc so subsequent trade without new loc is ignored.
        append_line(
            &log,
            "<2026-04-12T10:04:00.000Z> Loading screen for Frontend",
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:04:05.000Z> SendCommoditySellRequest shopId[10] shopName[TDD_A18] amount[3800] resourceGUID[{GUID_A}] quantity[1 SCU]"
            ),
        );
        watcher.poll_at(8_000);
        assert_eq!(watcher.current_loc(), None);
        assert_eq!(watcher.pending_count(), 0);

        // Session reset marker in startup tail also leaves loc as None.
        let log2 = dir.join("Game2.log");
        fs::write(
            &log2,
            "<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[Lorville]\n\
             <2026-04-12T10:05:00.000Z> Channel Disconnected\n",
        )
        .unwrap();
        let mut w2 = GameLogWatcher::new(log2);
        w2.poll_at(1_000);
        assert_eq!(w2.current_loc(), None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn end_mission_preserves_loc_inv_and_emits_subsequent_trades() {
        let dir = temp_dir("end_mission");
        let log = dir.join("Game.log");
        fs::write(&log, "").unwrap();

        let mut watcher = GameLogWatcher::new(log.clone());
        watcher.poll_at(1_000);

        append_line(
            &log,
            "<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[Stanton1_Lorville]",
        );
        append_line(
            &log,
            "<2026-04-12T10:00:01.000Z> LoadShopInventoryData shopId[42] commodityName[Gold]",
        );
        append_line(
            &log,
            "<2026-04-12T10:01:00.000Z> <EndMission> missionId[contract-123] state[Completed]",
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:01:05.000Z> SendCommodityBuyRequest shopId[42] shopName[TDD_Lorville] shopPricePerCentiSCU[55.0] resourceGUID[{GUID_A}] quantity[100 cSCU]"
            ),
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:01:06.000Z> AddPlayerCommodityItem shopId[42] resourceGUID[{GUID_A}]"
            ),
        );
        append_line(
            &log,
            &format!(
                "<2026-04-12T10:01:10.000Z> SendCommoditySellRequest shopId[42] shopName[TDD_Lorville] amount[12000] resourceGUID[{GUID_B}] quantity[2 SCU]"
            ),
        );
        watcher.poll_at(2_000);

        assert_eq!(watcher.current_loc(), Some("Stanton1_Lorville"));
        assert_eq!(
            watcher.inv.get("42").map(Vec::as_slice),
            Some(["Gold".to_string()].as_slice())
        );

        let batch = watcher.take_at(4_000);
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[0].kind, "buy");
        assert_eq!(batch[0].loc, "Stanton1_Lorville");
        assert_eq!(batch[0].inv, vec!["Gold"]);
        assert!(!batch[0].loc_stale);
        assert_eq!(batch[1].kind, "sell");
        assert_eq!(batch[1].loc, "Stanton1_Lorville");
        assert_eq!(batch[1].inv, vec!["Gold"]);
        assert!(!batch[1].loc_stale);

        // Startup tail with `<EndMission>` also preserves recovered location and inventory.
        let log2 = dir.join("Game2.log");
        fs::write(
            &log2,
            "<2026-04-12T10:00:00.000Z> <RequestLocationInventory> Location[Area18]\n\
             <2026-04-12T10:00:01.000Z> LoadShopInventoryData shopId[7] commodityName[Beryl]\n\
             <2026-04-12T10:02:00.000Z> <EndMission> state[Abandoned]\n",
        )
        .unwrap();
        let mut w2 = GameLogWatcher::new(log2);
        w2.poll_at(1_000);
        assert_eq!(w2.current_loc(), Some("Area18"));
        assert_eq!(
            w2.inv.get("7").map(Vec::as_slice),
            Some(["Beryl".to_string()].as_slice())
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
