use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use image::RgbImage;
use once_cell::sync::Lazy;
use ort::environment::Environment;
use ort::session::builder::{GraphOptimizationLevel, SessionBuilder};
use ort::session::Session;
use ort::value::TensorRef;
use regex::Regex;
use thiserror::Error;

use crate::tab::detect_tab_highlight;
use crate::tidy::tidy_line;
use crate::{OcrLine, OcrOutput, OcrPass};

const DET_MAX: usize = 2000;
const DET_ROI_MAX: usize = 1600;
const DET_MIN: usize = 736;
const REC_H: usize = 48;
const MAX_DIM: u32 = 2400;
const DET_TH: f32 = 0.22;
const BOX_TH: f64 = 0.38;
const UNCLIP: f64 = 1.6;
const IDLE_UNLOAD_SECS: u64 = 180;
const ROI_CACHE_TTL_SECS: u64 = 25;

#[cfg(feature = "embed-models")]
const EMBED_DET: &[u8] = include_bytes!("../../../ocr/det.onnx");
#[cfg(feature = "embed-models")]
const EMBED_REC: &[u8] = include_bytes!("../../../ocr/rec.onnx");
#[cfg(feature = "embed-models")]
const EMBED_DICT: &str = include_str!("../../../ocr/dict.txt");

#[cfg(all(windows, feature = "embed-win-ort"))]
const EMBED_ORT_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/onnxruntime.dll.gz"));
#[cfg(all(windows, feature = "embed-win-ort"))]
const EMBED_ORT_SHA256: &str = include_str!(concat!(env!("OUT_DIR"), "/onnxruntime.dll.sha256"));
#[cfg(any(windows, test))]
const EMBED_ORT_FILENAME: &str = match option_env!("CD_EMBED_ORT_FILENAME") {
    Some(v) => v,
    None => "onnxruntime-1.20.1.dll",
};
#[cfg_attr(not(all(windows, feature = "embed-win-ort")), allow(dead_code))]
const MAX_EMBED_ORT_BYTES: u64 = 64 * 1024 * 1024;

// ONNX Runtime permits only one Environment per process; keep it alive across session unload/reload.
static ORT_ENV: Mutex<Option<Environment>> = Mutex::new(None);

static TERM_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)SHOP|INVENT|QUANTIT|CARGO|DEMAND|COMMODIT|BALANCE|MARKET|STOCK|SCU|UNIT")
        .expect("valid TERM_RE")
});
static QTY_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)/\s*(?:[S5$]|UNIT)|[S5$]C[UO0V]").expect("valid QTY_RE"));
static WORD_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"[A-Za-z]{5,}").expect("valid WORD_RE"));
static SCU_QTY_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^[0-9Oo][0-9.,' ]*\s*[S5$][CcGgOo0][UuVv]$").expect("valid SCU_QTY_RE")
});
static CLEAN_PRICE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^[¤$€£]?(?:[0-9]{1,3}(?:[.,'][0-9]{3})*(?:[.,][0-9]{1,2})?|[0-9]{1,7}(?:[.,][0-9]{1,9})?)[kKmM]?\s*/\s*(?:SCU|UNIT)$")
        .expect("valid CLEAN_PRICE_RE")
});
static PRICE_SLASH_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)/\s*(?:SCU|UNIT)").expect("valid PRICE_SLASH_RE"));
static STATUS_LEAD_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^(?:LOW|MED|HIGH|MAX|OUT|NO|CRIT|IN\s+DEMAND)").expect("valid STATUS_LEAD_RE")
});
static STATUS_WORD_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)(?:INVENT|STOCK|DEMAND)").expect("valid STATUS_WORD_RE"));
// Text-only BUY/SELL tab side markers for Scroll-ROI cache invalidation when visual tabs are missing/glared.
static BUY_TAB_TEXT_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)SH[O0C]P\s*(?:QUANT[I1L]T|[I1L]NVENT[O0]R)|MAX\s*[I1L]NVENT[O0]R|AVA[I1L]LABLE\s*CARG[O0]|QU[I1L]CK\s*BUY",
    )
    .expect("valid BUY_TAB_TEXT_RE")
});
static SELL_TAB_TEXT_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)L[O0]CAL\s*MARKET|Y[O0]UR\s*[I1L]NVENT[O0]RY\b|N[O0]\s*DEMAND|CANN[O0]T\s*SELL|QU[I1L]CK\s*SELL|C[O0]MM[O0]D[I1L]TY\s*SH[O0]P",
    )
    .expect("valid SELL_TAB_TEXT_RE")
});

#[derive(Debug, Error)]
pub enum OcrError {
    #[error("ONNX Runtime library not found: {0}")]
    OrtLibraryNotFound(String),
    #[error("OCR model directory or file missing: {0}")]
    ModelNotFound(String),
    #[error("ONNX Runtime initialization failed: {0}")]
    OrtInit(String),
    #[error("OCR inference failed: {0}")]
    Inference(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy)]
struct DetBox {
    cx: f64,
    cy: f64,
    w: f64,
    h: f64,
    a: f64,
    #[allow(dead_code)]
    score: f64,
}

#[derive(Debug, Clone)]
struct InternalLine {
    t: String,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    c: f64,
    idx: usize,
    a: f64,
}

impl InternalLine {
    fn to_public(&self) -> OcrLine {
        OcrLine {
            t: self.t.clone(),
            x: self.x,
            y: self.y,
            w: self.w,
            h: self.h,
            c: self.c as f32,
            a: self.a as f32,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Roi {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[derive(Debug, Clone)]
struct CachedRoi {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    img_w: u32,
    img_h: u32,
    created_at: Instant,
    had_tab: bool,
    tab_hint: Option<String>,
    text_tab_side: Option<bool>,
}

impl CachedRoi {
    /// Returns true if visual tab highlight appeared/disappeared/flipped or text-side keywords flipped.
    fn tab_switched(&self, curr_tab_hint: Option<&str>, curr_text_side: Option<bool>) -> bool {
        let visual_changed = (self.had_tab && curr_tab_hint.is_none())
            || self.tab_hint.as_deref() != curr_tab_hint;
        let text_flipped = matches!(
            (self.text_tab_side, curr_text_side),
            (Some(prev), Some(curr)) if prev != curr
        );
        visual_changed || text_flipped
    }

    fn update_tab_state(
        &mut self,
        tab_hint: Option<String>,
        text_side: Option<bool>,
        preserve_text_if_none: bool,
    ) {
        self.had_tab = tab_hint.is_some();
        self.tab_hint = tab_hint;
        if text_side.is_some() || !preserve_text_if_none {
            self.text_tab_side = text_side;
        }
    }
}

/// Classifies recognized terminal lines into BUY-tab (`Some(true)`), SELL-tab (`Some(false)`),
/// or `None` when neither or both sides appear.
fn detect_text_tab_side<'a>(lines: impl IntoIterator<Item = &'a str>) -> Option<bool> {
    let mut has_buy = false;
    let mut has_sell = false;
    for t in lines {
        if !has_buy && BUY_TAB_TEXT_RE.is_match(t) {
            has_buy = true;
        }
        if !has_sell && SELL_TAB_TEXT_RE.is_match(t) {
            has_sell = true;
        }
        if has_buy && has_sell {
            return None;
        }
    }
    match (has_buy, has_sell) {
        (true, false) => Some(true),
        (false, true) => Some(false),
        _ => None,
    }
}

struct LoadedModels {
    det: Session,
    rec: Session,
    chars: Vec<String>,
    allow_idx: Option<Vec<usize>>,
    tensor_buf: Vec<f32>,
    det_mask: Vec<bool>,
}

struct EngineState {
    loaded: Option<LoadedModels>,
    last_used: Instant,
    last_roi: Option<CachedRoi>,
    roi_gen: u64,
}

/// Thread-safe local PaddleOCR engine (PP-OCRv6 DB detector + 112-class CTC recognizer)
/// with lazy ONNX Runtime initialization and automatic 180s idle unloading.
pub struct PaddleEngine {
    ocr_dir: Option<PathBuf>,
    ort_dylib: Option<PathBuf>,
    state: Mutex<EngineState>,
    roi_gen: AtomicU64,
    loaded: AtomicBool,
    last_error: Mutex<Option<String>>,
}

impl Default for PaddleEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl PaddleEngine {
    pub fn new() -> Self {
        Self::with_paths(None, None)
    }

    pub fn with_paths(ocr_dir: Option<PathBuf>, ort_dylib: Option<PathBuf>) -> Self {
        Self {
            ocr_dir,
            ort_dylib,
            state: Mutex::new(EngineState {
                loaded: None,
                last_used: Instant::now(),
                last_roi: None,
                roi_gen: 0,
            }),
            roi_gen: AtomicU64::new(0),
            loaded: AtomicBool::new(false),
            last_error: Mutex::new(None),
        }
    }

    /// Returns true if models are currently loaded, embedded, or discoverable on disk (and no fatal load error occurred).
    pub fn is_available(&self) -> bool {
        self.availability_error().is_none()
    }

    /// Returns `None` when OCR is ready, or a concise reason why models or ONNX Runtime are unavailable.
    pub fn availability_error(&self) -> Option<String> {
        // Read mirrored atomics/tiny error lock so status probes never stall behind ONNX work.
        if let Some(err) = self.load_error() {
            return Some(err);
        }
        if self.is_loaded() {
            return None;
        }

        let has_models =
            cfg!(feature = "embed-models") || find_ocr_dir(self.ocr_dir.as_deref()).is_some();
        if !has_models {
            return Some("OCR model files missing".to_string());
        }

        let ort_already_init = ORT_ENV.lock().ok().is_some_and(|g| g.is_some());
        let has_ort = ort_already_init
            || cfg!(all(windows, feature = "embed-win-ort"))
            || self.ort_dylib.as_ref().is_some_and(|p| p.is_file())
            || find_ort_dylib().is_some();
        if !has_ort {
            return Some("ONNX Runtime library not found".to_string());
        }
        None
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded.load(Ordering::Acquire)
    }

    pub fn load_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|g| g.clone())
    }

    /// Eagerly loads ONNX Runtime and the `det.onnx` / `rec.onnx` / `dict.txt` assets.
    pub fn warm_up(&self) -> Result<(), OcrError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| OcrError::OrtInit("engine lock poisoned".to_string()))?;
        self.ensure_loaded(&mut guard)?;
        guard.last_used = Instant::now();
        Ok(())
    }

    /// Unloads ONNX sessions after 180s of inactivity. Uses `try_lock` so an active scan is never blocked.
    pub fn maybe_unload(&self) -> bool {
        self.maybe_unload_after(Duration::from_secs(IDLE_UNLOAD_SECS))
    }

    pub fn maybe_unload_after(&self, idle: Duration) -> bool {
        let Ok(mut guard) = self.state.try_lock() else {
            return false;
        };
        if guard.loaded.is_some() && guard.last_used.elapsed() >= idle {
            tracing::debug!("unloading idle PaddleOCR sessions");
            guard.loaded = None;
            guard.last_roi = None;
            guard.roi_gen = self.roi_gen.load(Ordering::Acquire);
            self.loaded.store(false, Ordering::Release);
            return true;
        }
        false
    }

    /// Immediately releases ONNX sessions and cached ROI state.
    pub fn unload(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.loaded = None;
            guard.last_roi = None;
            guard.roi_gen = self.roi_gen.load(Ordering::Acquire);
            self.loaded.store(false, Ordering::Release);
        }
    }

    /// Non-blocking unload for clean app shutdown; returns `true` if the lock was acquired
    /// and sessions/ROI cache were cleared, or `false` if a scan currently holds the lock.
    pub fn try_unload(&self) -> bool {
        let Ok(mut guard) = self.state.try_lock() else {
            return false;
        };
        guard.loaded = None;
        guard.last_roi = None;
        guard.roi_gen = self.roi_gen.load(Ordering::Acquire);
        self.loaded.store(false, Ordering::Release);
        true
    }

    /// Clears the 25s scroll-ROI cache without blocking on an in-flight ONNX scan.
    pub fn clear_roi_cache(&self) {
        self.roi_gen.fetch_add(1, Ordering::AcqRel);
    }

    /// Runs the full progressive PaddleOCR pipeline (`paddle`, `paddle-t`, `paddle-p`, `paddle-geo`)
    /// plus visual BUY/SELL tab highlight detection on an RGB frame.
    pub fn read(&self, img: &RgbImage) -> Result<OcrOutput, OcrError> {
        if img.width() < 8 || img.height() < 8 {
            return Ok(OcrOutput {
                ok: true,
                engine: "paddle".to_string(),
                passes: Vec::new(),
                tab_hint: None,
                tab_conf: None,
            });
        }
        let mut guard = self
            .state
            .lock()
            .map_err(|_| OcrError::Inference("engine lock poisoned".to_string()))?;
        self.ensure_loaded(&mut guard)?;
        guard.last_used = Instant::now();

        let gen_before = self.roi_gen.load(Ordering::Acquire);
        if guard.roi_gen != gen_before {
            guard.last_roi = None;
            guard.roi_gen = gen_before;
        }

        let EngineState {
            loaded,
            last_roi,
            last_used,
            roi_gen,
        } = &mut *guard;
        let models = loaded
            .as_mut()
            .ok_or_else(|| OcrError::OrtInit("models not loaded".to_string()))?;

        let result = read_core(models, last_roi, img);
        // Drop any newly cached ROI if clear_roi_cache() ran concurrently during inference.
        let gen_after = self.roi_gen.load(Ordering::Acquire);
        if gen_after != gen_before {
            *last_roi = None;
            *roi_gen = gen_after;
        }
        *last_used = Instant::now();
        result
    }

    fn ensure_loaded(&self, state: &mut EngineState) -> Result<(), OcrError> {
        if state.loaded.is_some() {
            return Ok(());
        }
        let res = self.load_models();
        match res {
            Ok(models) => {
                state.loaded = Some(models);
                self.loaded.store(true, Ordering::Release);
                if let Ok(mut err_slot) = self.last_error.lock() {
                    *err_slot = None;
                }
                Ok(())
            }
            Err(err) => {
                self.loaded.store(false, Ordering::Release);
                if let Ok(mut err_slot) = self.last_error.lock() {
                    *err_slot = Some(err.to_string());
                }
                Err(err)
            }
        }
    }

    fn load_models(&self) -> Result<LoadedModels, OcrError> {
        let ocr_dir = {
            #[cfg(feature = "embed-models")]
            {
                let env_dir = std::env::var_os("CD_OCR_DIR")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from);
                self.ocr_dir
                    .as_deref()
                    .filter(|d| has_ocr_models(d))
                    .map(Path::to_path_buf)
                    .or_else(|| env_dir.filter(|d| has_ocr_models(d)))
            }
            #[cfg(not(feature = "embed-models"))]
            {
                find_ocr_dir(self.ocr_dir.as_deref())
            }
        };
        if ocr_dir.is_none() && !cfg!(feature = "embed-models") {
            return Err(OcrError::ModelNotFound(
                "det.onnx / rec.onnx / dict.txt".to_string(),
            ));
        }

        let env = get_or_init_ort_env(self.ort_dylib.as_deref())?;

        if let Some(dir) = ocr_dir {
            tracing::debug!(
                ocr_dir = %redact_user_path(&dir),
                "loading PaddleOCR ONNX sessions from disk"
            );
            match load_models_from_dir(&env, &dir) {
                Ok(models) => return Ok(models),
                Err(err) => {
                    #[cfg(feature = "embed-models")]
                    {
                        tracing::warn!(
                            ocr_dir = %redact_user_path(&dir),
                            error = %err,
                            "disk OCR model load failed; falling back to embedded models"
                        );
                    }
                    #[cfg(not(feature = "embed-models"))]
                    {
                        return Err(err);
                    }
                }
            }
        }

        #[cfg(feature = "embed-models")]
        {
            tracing::debug!("loading embedded PaddleOCR ONNX sessions from memory");
            load_models_from_embedded(&env)
        }
        #[cfg(not(feature = "embed-models"))]
        {
            Err(OcrError::ModelNotFound(
                "det.onnx / rec.onnx / dict.txt".to_string(),
            ))
        }
    }
}

fn load_models_from_dir(env: &Environment, ocr_dir: &Path) -> Result<LoadedModels, OcrError> {
    let dict_raw = std::fs::read_to_string(ocr_dir.join("dict.txt"))?;
    let (chars, allow_idx) = parse_dict(&dict_raw);
    if chars.len() < 20 {
        return Err(OcrError::OrtInit("dict.txt too small".to_string()));
    }
    let det = build_session_from_file(env, &ocr_dir.join("det.onnx"))?;
    let rec = build_session_from_file(env, &ocr_dir.join("rec.onnx"))?;

    Ok(LoadedModels {
        det,
        rec,
        chars,
        allow_idx,
        tensor_buf: Vec::new(),
        det_mask: Vec::new(),
    })
}

#[cfg(feature = "embed-models")]
fn load_models_from_embedded(env: &Environment) -> Result<LoadedModels, OcrError> {
    let det = build_session_from_memory(env, "embedded det.onnx", EMBED_DET)?;
    let rec = build_session_from_memory(env, "embedded rec.onnx", EMBED_REC)?;
    let (chars, allow_idx) = parse_dict(EMBED_DICT);

    Ok(LoadedModels {
        det,
        rec,
        chars,
        allow_idx,
        tensor_buf: Vec::new(),
        det_mask: Vec::new(),
    })
}

fn strip_path_prefix<'a>(s: &'a str, prefix: &str, case_insensitive: bool) -> Option<&'a str> {
    let trimmed = prefix.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() || trimmed == "/" || trimmed == "\\" {
        return None;
    }
    if trimmed.len() <= 2 && trimmed.as_bytes().get(1) == Some(&b':') {
        return None;
    }
    let rest = if let Some(r) = s.strip_prefix(trimmed) {
        r
    } else if case_insensitive
        && trimmed.is_ascii()
        && s.len() >= trimmed.len()
        && s.is_char_boundary(trimmed.len())
        && s.as_bytes()[..trimmed.len()].eq_ignore_ascii_case(trimmed.as_bytes())
    {
        &s[trimmed.len()..]
    } else {
        return None;
    };
    if rest.is_empty() || rest.starts_with('/') || rest.starts_with('\\') {
        Some(rest)
    } else {
        None
    }
}

fn redact_user_path_str(raw: &str, env_prefixes: &[(&str, &str, bool)]) -> String {
    let (unc_prefix, body) = match raw.strip_prefix(r"\\?\") {
        Some(rest) => (r"\\?\", rest),
        None => ("", raw),
    };

    // Match longest configured user-scoped directory first so %LOCALAPPDATA% / %TEMP% beat %USERPROFILE%.
    let mut best: Option<(usize, String)> = None;
    for &(prefix, placeholder, ci) in env_prefixes {
        let p_len = prefix.trim_end_matches(['/', '\\']).len();
        if let Some(rest) = strip_path_prefix(body, prefix, ci) {
            if best.as_ref().is_none_or(|(prev_len, _)| p_len > *prev_len) {
                best = Some((p_len, format!("{placeholder}{rest}")));
            }
        }
    }
    if let Some((_, redacted)) = best {
        return redacted;
    }

    // Fallback for static or foreign Windows user paths (`C:\Users\<user>\...`).
    let bytes = body.as_bytes();
    if bytes.len() >= 9
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        let mut pos = 2;
        while pos < bytes.len() && (bytes[pos] == b'\\' || bytes[pos] == b'/') {
            pos += 1;
        }
        if bytes.len() >= pos + 6
            && body.is_char_boundary(pos)
            && body.is_char_boundary(pos + 5)
            && bytes[pos..pos + 5].eq_ignore_ascii_case(b"users")
            && (bytes[pos + 5] == b'\\' || bytes[pos + 5] == b'/')
        {
            let mut user_start = pos + 5;
            while user_start < bytes.len()
                && (bytes[user_start] == b'\\' || bytes[user_start] == b'/')
            {
                user_start += 1;
            }
            if body.is_char_boundary(user_start) {
                let user_end = body[user_start..]
                    .find(['\\', '/'])
                    .map_or(body.len(), |i| user_start + i);
                if user_end > user_start {
                    return format!(
                        "{unc_prefix}{}<user>{}",
                        &body[..user_start],
                        &body[user_end..]
                    );
                }
            }
        }
    }

    for root_prefix in ["/home/", "/Users/"] {
        if let Some(after) = raw.strip_prefix(root_prefix) {
            let user_end = after.find('/').unwrap_or(after.len());
            if user_end > 0 {
                return format!("{root_prefix}<user>{}", &after[user_end..]);
            }
        }
    }

    raw.to_string()
}

fn redact_user_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let local_app = std::env::var("LOCALAPPDATA").ok();
    let temp = std::env::var("TEMP")
        .ok()
        .or_else(|| std::env::var("TMP").ok());
    let user_profile = std::env::var("USERPROFILE").ok();
    let home = std::env::var("HOME").ok();

    let mut env_prefixes: Vec<(&str, &str, bool)> = Vec::with_capacity(4);
    if let Some(ref v) = local_app {
        env_prefixes.push((v.as_str(), "%LOCALAPPDATA%", true));
    }
    if let Some(ref v) = temp {
        env_prefixes.push((v.as_str(), "%TEMP%", true));
    }
    if let Some(ref v) = user_profile {
        env_prefixes.push((v.as_str(), "%USERPROFILE%", true));
    }
    if let Some(ref v) = home {
        env_prefixes.push((v.as_str(), "$HOME", cfg!(windows)));
    }
    redact_user_path_str(&raw, &env_prefixes)
}

#[cfg(any(windows, test))]
const WIN_DLOPEN_BACKOFF_MS: &[u64] = &[100, 200, 400, 800];

#[cfg(any(windows, test))]
fn contains_error_code_126(lower: &str, prefix: &str) -> bool {
    let mut rest = lower;
    while let Some(pos) = rest.find(prefix) {
        let after = &rest[pos + prefix.len()..];
        if !after.as_bytes().first().is_some_and(|b| b.is_ascii_digit()) {
            return true;
        }
        rest = after;
    }
    false
}

#[cfg(any(windows, test))]
fn is_win32_error_126(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("module could not be found")
        || contains_error_code_126(&lower, "os error 126")
        || contains_error_code_126(&lower, "win32 error 126")
        || contains_error_code_126(&lower, "error 126")
        || contains_error_code_126(&lower, "code 126")
}

#[cfg(any(windows, test))]
fn format_win_ort_init_error(dylib_path: &Path, err_msg: &str) -> String {
    let raw_path = dylib_path.to_string_lossy();
    let safe_path = redact_user_path(dylib_path);
    let safe_err = if !raw_path.is_empty() && raw_path.as_ref() != safe_path.as_str() {
        err_msg.replace(raw_path.as_ref(), &safe_path)
    } else {
        err_msg.to_string()
    };
    let base = format!("{safe_path}: {safe_err}");
    if is_win32_error_126(err_msg) {
        format!(
            "{base} (hint: a required runtime dependency is missing; install Microsoft Visual C++ 2015-2022 Redistributable (x64) and restart)"
        )
    } else {
        base
    }
}

#[cfg(any(windows, test))]
fn retry_on_transient<T, E, F, P, S>(
    backoff_ms: &[u64],
    mut op: F,
    mut is_transient: P,
    mut on_retry: S,
) -> Result<T, E>
where
    F: FnMut() -> Result<T, E>,
    P: FnMut(&E) -> bool,
    S: FnMut(usize, u64, &E),
{
    let mut attempt = 0usize;
    loop {
        match op() {
            Ok(val) => return Ok(val),
            Err(err) => {
                if is_transient(&err) {
                    if let Some(&delay_ms) = backoff_ms.get(attempt) {
                        attempt += 1;
                        on_retry(attempt, delay_ms, &err);
                        continue;
                    }
                }
                return Err(err);
            }
        }
    }
}

#[cfg(windows)]
fn load_dynamic_error_detail(err: &ort::LoadDynamicError) -> String {
    use std::error::Error as _;

    let mut msg = err.to_string();
    if let ort::LoadDynamicError::Dlopen { error, .. } = err {
        let mut cur: Option<&dyn std::error::Error> = error.source();
        while let Some(src) = cur {
            msg.push_str(": ");
            msg.push_str(&src.to_string());
            cur = src.source();
        }
    }
    msg
}

#[cfg(windows)]
fn try_init_ort_from_path(dylib_path: &Path) -> Result<Environment, OcrError> {
    let builder = retry_on_transient(
        WIN_DLOPEN_BACKOFF_MS,
        || ort::init_from(dylib_path),
        |err| matches!(err, ort::LoadDynamicError::Dlopen { .. }),
        |attempt, delay_ms, err| {
            tracing::debug!(
                attempt,
                delay_ms,
                ort_dylib = %redact_user_path(dylib_path),
                error = %format_win_ort_init_error(dylib_path, &load_dynamic_error_detail(err)),
                "retrying ONNX Runtime dlopen after transient Windows load error"
            );
            std::thread::sleep(Duration::from_millis(delay_ms));
        },
    )
    .map_err(|e| {
        OcrError::OrtInit(format_win_ort_init_error(
            dylib_path,
            &load_dynamic_error_detail(&e),
        ))
    })?;
    builder
        .with_telemetry(false)
        .build()
        .map_err(|e| OcrError::OrtInit(format_win_ort_init_error(dylib_path, &e.to_string())))
}

#[cfg(not(windows))]
fn try_init_ort_from_path(dylib_path: &Path) -> Result<Environment, OcrError> {
    let safe_path = redact_user_path(dylib_path);
    let raw_path = dylib_path.to_string_lossy();
    let scrub_err = |msg: String| {
        if !raw_path.is_empty() && raw_path.as_ref() != safe_path.as_str() {
            msg.replace(raw_path.as_ref(), &safe_path)
        } else {
            msg
        }
    };
    let builder = ort::init_from(dylib_path)
        .map_err(|e| OcrError::OrtInit(format!("{safe_path}: {}", scrub_err(e.to_string()))))?;
    builder
        .with_telemetry(false)
        .build()
        .map_err(|e| OcrError::OrtInit(format!("{safe_path}: {}", scrub_err(e.to_string()))))
}

// Kept for unit tests and direct single-path initialization.
#[allow(dead_code)]
fn init_ort_env(dylib_path: &Path) -> Result<Environment, OcrError> {
    let mut guard = ORT_ENV
        .lock()
        .map_err(|_| OcrError::OrtInit("ORT environment lock poisoned".to_string()))?;
    if let Some(env) = guard.as_ref() {
        return Ok(env.clone());
    }
    let env = try_init_ort_from_path(dylib_path)?;
    *guard = Some(env.clone());
    Ok(env)
}

fn get_or_init_ort_env(explicit: Option<&Path>) -> Result<Environment, OcrError> {
    let mut guard = ORT_ENV
        .lock()
        .map_err(|_| OcrError::OrtInit("ORT environment lock poisoned".to_string()))?;
    if let Some(env) = guard.as_ref() {
        return Ok(env.clone());
    }

    #[cfg(all(windows, feature = "embed-win-ort"))]
    {
        let mut override_cands = Vec::new();
        if let Some(p) = explicit {
            if p.is_file() {
                override_cands.push(p.to_path_buf());
            }
        }
        #[cfg(any(debug_assertions, test))]
        if let Some(env_path) = std::env::var_os("ORT_DYLIB_PATH").filter(|v| !v.is_empty()) {
            let p = PathBuf::from(env_path);
            if p.is_file() && !override_cands.contains(&p) {
                override_cands.push(p);
            }
        }

        for dylib_path in override_cands {
            match try_init_ort_from_path(&dylib_path) {
                Ok(env) => {
                    tracing::debug!(
                        ort_dylib = %redact_user_path(&dylib_path),
                        "initialized ONNX Runtime environment"
                    );
                    *guard = Some(env.clone());
                    return Ok(env);
                }
                Err(err) => {
                    tracing::warn!(
                        ort_dylib = %redact_user_path(&dylib_path),
                        error = %err,
                        "ONNX Runtime override candidate failed to initialize; falling back to embedded DLL"
                    );
                }
            }
        }

        let primary = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(|v| PathBuf::from(v).join("CargoDeck").join("rt").join("v2"));
        let fallback = std::env::temp_dir().join("CargoDeck").join("rt").join("v2");
        let (env, dylib_path) = init_embedded_ort_with_fallback(
            primary,
            fallback,
            EMBED_ORT_FILENAME,
            EMBED_ORT_GZ,
            EMBED_ORT_SHA256,
            try_init_ort_from_path,
        )?;
        tracing::debug!(
            ort_dylib = %redact_user_path(&dylib_path),
            "initialized ONNX Runtime environment"
        );
        *guard = Some(env.clone());
        Ok(env)
    }

    #[cfg(not(all(windows, feature = "embed-win-ort")))]
    {
        let mut candidates = Vec::new();
        if let Some(p) = explicit {
            if p.is_file() {
                candidates.push(p.to_path_buf());
            }
        }
        for cand in find_ort_dylib_candidates() {
            if !candidates.contains(&cand) {
                candidates.push(cand);
            }
        }

        if candidates.is_empty() {
            return Err(OcrError::OrtLibraryNotFound(
                "set ORT_DYLIB_PATH or place onnxruntime next to executable".to_string(),
            ));
        }

        let mut last_err: Option<OcrError> = None;
        for dylib_path in candidates {
            match try_init_ort_from_path(&dylib_path) {
                Ok(env) => {
                    tracing::debug!(
                        ort_dylib = %redact_user_path(&dylib_path),
                        "initialized ONNX Runtime environment"
                    );
                    *guard = Some(env.clone());
                    return Ok(env);
                }
                Err(err) => {
                    tracing::warn!(
                        ort_dylib = %redact_user_path(&dylib_path),
                        error = %err,
                        "ONNX Runtime candidate failed to initialize; trying next candidate"
                    );
                    last_err = Some(err);
                }
            }
        }

        Err(last_err.unwrap_or_else(|| {
            OcrError::OrtLibraryNotFound(
                "set ORT_DYLIB_PATH or place onnxruntime next to executable".to_string(),
            )
        }))
    }
}

fn configure_session_builder(env: &Environment) -> Result<SessionBuilder, OcrError> {
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2);
    let intra = cpus.saturating_sub(1).clamp(1, 4);

    // GraphOptimizationLevel::All (ORT_ENABLE_ALL = 99) works across ORT 1.17..1.31+, whereas
    // Level3 maps to ORT_ENABLE_LAYOUT (3) added in ORT 1.22 and fails on bundled ORT 1.20.1.
    Session::builder(env)
        .map_err(|e| OcrError::OrtInit(e.to_string()))?
        .with_optimization_level(GraphOptimizationLevel::All)
        .map_err(|e| OcrError::OrtInit(e.to_string()))?
        .with_parallel_execution(false)
        .map_err(|e| OcrError::OrtInit(e.to_string()))?
        .with_intra_threads(intra)
        .map_err(|e| OcrError::OrtInit(e.to_string()))?
        .with_inter_threads(1)
        .map_err(|e| OcrError::OrtInit(e.to_string()))?
        .with_memory_pattern(false)
        .map_err(|e| OcrError::OrtInit(e.to_string()))?
        .with_intra_op_spinning(false)
        .map_err(|e| OcrError::OrtInit(e.to_string()))?
        .with_inter_op_spinning(false)
        .map_err(|e| OcrError::OrtInit(e.to_string()))?
        .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(false).build()])
        .map_err(|e| OcrError::OrtInit(e.to_string()))
}

fn build_session_from_file(env: &Environment, model_path: &Path) -> Result<Session, OcrError> {
    let mut builder = configure_session_builder(env)?;
    let safe_path = redact_user_path(model_path);
    let raw_path = model_path.to_string_lossy();
    builder.commit_from_file(model_path).map_err(|e| {
        let msg = e.to_string();
        let safe_msg = if !raw_path.is_empty() && raw_path.as_ref() != safe_path.as_str() {
            msg.replace(raw_path.as_ref(), &safe_path)
        } else {
            msg
        };
        OcrError::OrtInit(format!("{safe_path}: {safe_msg}"))
    })
}

#[cfg(feature = "embed-models")]
fn build_session_from_memory(
    env: &Environment,
    label: &str,
    model_bytes: &[u8],
) -> Result<Session, OcrError> {
    let mut builder = configure_session_builder(env)?;
    builder
        .commit_from_memory(model_bytes)
        .map_err(|e| OcrError::OrtInit(format!("{label}: {e}")))
}

/// Builds the CTC character table: `[""]` (blank) + dict lines + `[" "]` (space) = 112 classes.
pub(crate) fn parse_dict(dict_raw: &str) -> (Vec<String>, Option<Vec<usize>>) {
    let cleaned = dict_raw.replace('\r', "");
    let mut lines: Vec<&str> = cleaned.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let mut chars = Vec::with_capacity(lines.len() + 2);
    chars.push(String::new());
    for line in lines {
        chars.push(line.to_string());
    }
    chars.push(" ".to_string());

    let allow_idx = if chars.len() > 300 {
        const EXTRA: &str = "¤€£°äöüÄÖÜßéèêàç";
        let mut allow = vec![0usize];
        for (i, s) in chars.iter().enumerate().skip(1) {
            let mut it = s.chars();
            if let (Some(ch), None) = (it.next(), it.next()) {
                if (' '..='~').contains(&ch) || EXTRA.contains(ch) {
                    allow.push(i);
                }
            }
        }
        Some(allow)
    } else {
        None
    };

    (chars, allow_idx)
}

fn has_ocr_models(dir: &Path) -> bool {
    dir.join("det.onnx").is_file()
        && dir.join("rec.onnx").is_file()
        && dir.join("dict.txt").is_file()
}

#[cfg(not(windows))]
fn linux_xdg_ocr_dir() -> Option<PathBuf> {
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".local").join("share"))
        })?;
    Some(data_home.join("cargodeck-scanner").join("ocr"))
}

fn find_ocr_dir_inner(
    explicit: Option<&Path>,
    env_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    cwd: Option<&Path>,
    data_fallback: Option<&Path>,
    manifest_fallback: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(dir) = explicit {
        if has_ocr_models(dir) {
            return Some(dir.to_path_buf());
        }
    }
    if let Some(dir) = env_dir {
        if has_ocr_models(dir) {
            return Some(dir.to_path_buf());
        }
    }
    if let Some(exe_dir) = exe_dir {
        // Check exe_dir directly first because Linux places cargodeck-scanner-bin inside ocr/.
        for cand in [
            exe_dir.to_path_buf(),
            exe_dir.join("ocr"),
            exe_dir.join("..").join("ocr"),
            exe_dir.join("..").join("..").join("ocr"),
        ] {
            if has_ocr_models(&cand) {
                return Some(cand);
            }
        }
    }
    if let Some(cwd) = cwd {
        for cand in [
            cwd.to_path_buf(),
            cwd.join("ocr"),
            cwd.join("..").join("ocr"),
            cwd.join("..").join("..").join("ocr"),
        ] {
            if has_ocr_models(&cand) {
                return Some(cand);
            }
        }
    }
    if let Some(dir) = data_fallback {
        if has_ocr_models(dir) {
            return Some(dir.to_path_buf());
        }
    }
    if let Some(fallback) = manifest_fallback {
        if has_ocr_models(fallback) {
            return Some(fallback.to_path_buf());
        }
    }
    None
}

/// Locates the directory containing `det.onnx`, `rec.onnx`, and `dict.txt`.
pub fn find_ocr_dir(explicit: Option<&Path>) -> Option<PathBuf> {
    let env_dir = std::env::var_os("CD_OCR_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let cwd = std::env::current_dir().ok();
    #[cfg(not(windows))]
    let data_fallback = linux_xdg_ocr_dir();
    #[cfg(windows)]
    let data_fallback: Option<PathBuf> = None;
    #[cfg(any(debug_assertions, test))]
    let manifest_fallback = Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ocr"));
    #[cfg(not(any(debug_assertions, test)))]
    let manifest_fallback: Option<PathBuf> = None;

    find_ocr_dir_inner(
        explicit,
        env_dir.as_deref(),
        exe_dir.as_deref(),
        cwd.as_deref(),
        data_fallback.as_deref(),
        manifest_fallback.as_deref(),
    )
}

#[cfg_attr(not(all(windows, feature = "embed-win-ort")), allow(dead_code))]
struct TempFileGuard(Option<PathBuf>);

#[cfg_attr(not(all(windows, feature = "embed-win-ort")), allow(dead_code))]
impl TempFileGuard {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[cfg_attr(not(all(windows, feature = "embed-win-ort")), allow(dead_code))]
fn file_sha256_hex(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

#[cfg_attr(not(all(windows, feature = "embed-win-ort")), allow(dead_code))]
fn cleanup_obsolete_ort_dlls(dest_dir: &Path, keep_file_name: &str) {
    let Ok(entries) = std::fs::read_dir(dest_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str.eq_ignore_ascii_case(keep_file_name) {
            continue;
        }
        let lower = name_str.to_ascii_lowercase();
        if lower.starts_with("onnxruntime-")
            && lower.ends_with(".dll")
            && entry.file_type().ok().is_some_and(|t| t.is_file())
        {
            let path = entry.path();
            #[cfg(windows)]
            clear_readonly(&path);
            let _ = std::fs::remove_file(&path);
        }
    }
}

#[cfg_attr(not(all(windows, feature = "embed-win-ort")), allow(dead_code))]
fn extract_embedded_ort_to(
    dest_dir: &Path,
    file_name: &str,
    gz_bytes: &[u8],
    expected_sha256: &str,
) -> Result<PathBuf, OcrError> {
    use flate2::read::GzDecoder;
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicU64, Ordering};

    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    let expected = expected_sha256.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(OcrError::OrtInit(
            "invalid embedded onnxruntime SHA-256 metadata".to_string(),
        ));
    }

    let target_path = dest_dir.join(file_name);
    if target_path.is_file() {
        if let Ok(actual) = file_sha256_hex(&target_path) {
            if actual == expected {
                cleanup_obsolete_ort_dlls(dest_dir, file_name);
                return Ok(target_path);
            }
        }
        tracing::warn!(
            path = %redact_user_path(&target_path),
            "cached onnxruntime DLL failed SHA-256 verification; re-extracting"
        );
    }

    std::fs::create_dir_all(dest_dir)?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dest_dir.join(format!("{file_name}.tmp.{}.{seq}", std::process::id()));
    let mut guard = TempFileGuard(Some(tmp_path.clone()));

    let computed = {
        let mut decoder = GzDecoder::new(gz_bytes).take(MAX_EMBED_ORT_BYTES + 1);
        let mut out_file = std::fs::File::create(&tmp_path)?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            let n = decoder.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total = total.saturating_add(n as u64);
            if total > MAX_EMBED_ORT_BYTES {
                return Err(OcrError::OrtInit(
                    "embedded onnxruntime exceeds size limit".to_string(),
                ));
            }
            out_file.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
        }
        out_file.flush()?;
        out_file.sync_all()?;
        hex::encode(hasher.finalize())
    };
    // File handle is closed before rename (required on Windows).

    if computed != expected {
        return Err(OcrError::OrtInit(format!(
            "embedded onnxruntime SHA-256 mismatch (expected {expected}, got {computed})"
        )));
    }

    if rename_ort_with_retry(&tmp_path, &target_path, &expected)? {
        guard.disarm();
    }
    cleanup_obsolete_ort_dlls(dest_dir, file_name);
    Ok(target_path)
}

#[cfg(windows)]
#[cfg_attr(not(feature = "embed-win-ort"), allow(dead_code))]
fn clear_readonly(path: &Path) {
    if let Ok(meta) = std::fs::metadata(path) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            // Windows-only: clears FILE_ATTRIBUTE_READONLY so MoveFileEx can replace a corrupt DLL.
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(path, perms);
        }
    }
}

#[cfg(windows)]
#[cfg_attr(not(feature = "embed-win-ort"), allow(dead_code))]
fn rename_ort_with_retry(
    tmp_path: &Path,
    target_path: &Path,
    expected_sha256: &str,
) -> Result<bool, OcrError> {
    const BACKOFF_MS: &[u64] = &[100, 150, 250, 400, 600, 800, 800];
    let mut retries = 0usize;

    loop {
        match std::fs::rename(tmp_path, target_path) {
            Ok(()) => return Ok(true),
            Err(err) => {
                // Accept target if a concurrent CargoDeck process won the extraction race.
                if target_path.is_file()
                    && file_sha256_hex(target_path).ok().as_deref() == Some(expected_sha256)
                {
                    return Ok(false);
                }
                if let Some(&delay_ms) = BACKOFF_MS.get(retries) {
                    retries += 1;
                    // Windows Defender can briefly lock newly written DLLs and a corrupt target may be read-only.
                    clear_readonly(target_path);
                    tracing::debug!(
                        attempt = retries,
                        delay_ms,
                        error = %err,
                        path = %redact_user_path(target_path),
                        "retrying onnxruntime DLL rename after transient Windows lock"
                    );
                    std::thread::sleep(Duration::from_millis(delay_ms));
                    continue;
                }
                return Err(OcrError::Io(err));
            }
        }
    }
}

#[cfg(not(windows))]
#[allow(dead_code)]
fn rename_ort_with_retry(
    tmp_path: &Path,
    target_path: &Path,
    expected_sha256: &str,
) -> Result<bool, OcrError> {
    match std::fs::rename(tmp_path, target_path) {
        Ok(()) => Ok(true),
        Err(err) => {
            // Accept target if a concurrent CargoDeck process won the extraction race.
            if target_path.is_file()
                && file_sha256_hex(target_path).ok().as_deref() == Some(expected_sha256)
            {
                return Ok(false);
            }
            Err(OcrError::Io(err))
        }
    }
}

#[cfg_attr(not(all(windows, feature = "embed-win-ort")), allow(dead_code))]
fn extract_embedded_ort_with_fallback(
    primary: Option<PathBuf>,
    fallback: PathBuf,
    file_name: &str,
    gz_bytes: &[u8],
    expected_sha256: &str,
) -> Result<PathBuf, OcrError> {
    if let Some(primary_dir) = primary {
        match extract_embedded_ort_to(&primary_dir, file_name, gz_bytes, expected_sha256) {
            Ok(path) => return Ok(path),
            Err(err) => {
                if primary_dir == fallback {
                    return Err(err);
                }
                tracing::warn!(
                    primary = %redact_user_path(&primary_dir),
                    fallback = %redact_user_path(&fallback),
                    error = %err,
                    "failed to extract embedded onnxruntime.dll to primary directory; falling back to temp dir"
                );
            }
        }
    }
    extract_embedded_ort_to(&fallback, file_name, gz_bytes, expected_sha256)
}

#[cfg_attr(not(all(windows, feature = "embed-win-ort")), allow(dead_code))]
fn init_embedded_ort_with_fallback<T, F>(
    primary: Option<PathBuf>,
    fallback: PathBuf,
    file_name: &str,
    gz_bytes: &[u8],
    expected_sha256: &str,
    mut init_fn: F,
) -> Result<(T, PathBuf), OcrError>
where
    F: FnMut(&Path) -> Result<T, OcrError>,
{
    let mut dirs = Vec::with_capacity(2);
    if let Some(primary_dir) = primary {
        dirs.push(primary_dir);
    }
    if !dirs.contains(&fallback) {
        dirs.push(fallback);
    }

    let mut last_err: Option<OcrError> = None;
    for (idx, dir) in dirs.iter().enumerate() {
        let has_next = idx + 1 < dirs.len();
        match extract_embedded_ort_to(dir, file_name, gz_bytes, expected_sha256) {
            Ok(path) => match init_fn(&path) {
                Ok(env) => return Ok((env, path)),
                Err(err) => {
                    if has_next {
                        tracing::warn!(
                            ort_dylib = %redact_user_path(&path),
                            fallback_dir = %redact_user_path(&dirs[idx + 1]),
                            error = %err,
                            "embedded onnxruntime.dll failed to load from primary directory; trying fallback directory"
                        );
                    }
                    last_err = Some(err);
                }
            },
            Err(err) => {
                if has_next {
                    tracing::warn!(
                        dir = %redact_user_path(dir),
                        fallback_dir = %redact_user_path(&dirs[idx + 1]),
                        error = %err,
                        "failed to extract embedded onnxruntime.dll to primary directory; falling back to temp dir"
                    );
                }
                last_err = Some(err);
            }
        }
    }

    Err(last_err.unwrap_or_else(|| {
        OcrError::OrtInit("embedded onnxruntime extraction failed".to_string())
    }))
}

#[cfg(all(windows, feature = "embed-win-ort"))]
fn extract_embedded_win_ort() -> Result<PathBuf, OcrError> {
    let primary = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(|v| PathBuf::from(v).join("CargoDeck").join("rt").join("v2"));
    let fallback = std::env::temp_dir().join("CargoDeck").join("rt").join("v2");
    extract_embedded_ort_with_fallback(
        primary,
        fallback,
        EMBED_ORT_FILENAME,
        EMBED_ORT_GZ,
        EMBED_ORT_SHA256,
    )
}

#[cfg(any(all(windows, not(feature = "embed-win-ort")), test))]
fn push_unique_file(out: &mut Vec<PathBuf>, p: PathBuf) {
    if p.is_file() && !out.contains(&p) {
        out.push(p);
    }
}

#[cfg(all(windows, not(feature = "embed-win-ort")))]
fn is_msix_packaged() -> bool {
    const ERROR_SUCCESS: u32 = 0;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentPackageFullName(
            package_full_name_length: *mut u32,
            package_full_name: *mut u16,
        ) -> u32;
    }

    let mut len: u32 = 0;
    // SAFETY: Passing a valid length out-pointer and null buffer only queries required length.
    let err = unsafe { GetCurrentPackageFullName(&mut len, std::ptr::null_mut()) };
    err == ERROR_INSUFFICIENT_BUFFER || (err == ERROR_SUCCESS && len > 0)
}

#[cfg(any(all(windows, not(feature = "embed-win-ort")), test))]
fn select_win_non_embed_ort_candidates(
    env_cand: Option<PathBuf>,
    exe_cands: Vec<PathBuf>,
    cached_cands: Vec<PathBuf>,
    is_msix: bool,
) -> Vec<PathBuf> {
    let mut cands = Vec::new();
    if let Some(p) = env_cand {
        push_unique_file(&mut cands, p);
    }
    let mut has_exe_ort = false;
    for p in exe_cands {
        if p.is_file() {
            has_exe_ort = true;
            if !cands.contains(&p) {
                cands.push(p);
            }
        }
    }
    if !is_msix && !has_exe_ort {
        for p in cached_cands {
            push_unique_file(&mut cands, p);
        }
    }
    cands
}

#[cfg(all(windows, not(feature = "embed-win-ort")))]
fn find_ort_next_to_exe() -> Vec<PathBuf> {
    let Some(exe) = std::env::current_exe().ok() else {
        return Vec::new();
    };
    let Some(exe_dir) = exe.parent() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    push_unique_file(&mut out, exe_dir.join("onnxruntime.dll"));
    push_unique_file(&mut out, exe_dir.join("ocr").join("onnxruntime.dll"));
    out
}

#[cfg(all(windows, not(feature = "embed-win-ort")))]
fn find_cached_win_ort() -> Vec<PathBuf> {
    let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) else {
        return Vec::new();
    };
    let rt = PathBuf::from(local_app_data).join("CargoDeck").join("rt");
    let mut out = Vec::new();
    push_unique_file(&mut out, rt.join("v2").join(EMBED_ORT_FILENAME));
    push_unique_file(&mut out, rt.join("onnxruntime.dll"));
    out
}

#[cfg(not(windows))]
fn parse_version_tuple(s: &str) -> Vec<u64> {
    s.split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse::<u64>().ok())
        .collect()
}

#[cfg(not(windows))]
fn find_so_in_dir(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut matches: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == "libonnxruntime.so" || name_str.starts_with("libonnxruntime.so.") {
            let p = entry.path();
            if p.is_file() {
                matches.push(p);
            }
        }
    }
    // Prefer exact `libonnxruntime.so`, otherwise highest numeric version tuple.
    matches.sort_by(|a, b| {
        let a_name = a
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        let b_name = b
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        let a_exact = a_name == "libonnxruntime.so";
        let b_exact = b_name == "libonnxruntime.so";
        b_exact
            .cmp(&a_exact)
            .then_with(|| {
                let av =
                    parse_version_tuple(a_name.strip_prefix("libonnxruntime.so.").unwrap_or(""));
                let bv =
                    parse_version_tuple(b_name.strip_prefix("libonnxruntime.so.").unwrap_or(""));
                bv.cmp(&av)
            })
            .then_with(|| b.cmp(a))
    });
    matches
}

fn find_ort_dylib_candidates() -> Vec<PathBuf> {
    #[cfg(all(windows, feature = "embed-win-ort"))]
    {
        let mut cands = Vec::new();
        #[cfg(any(debug_assertions, test))]
        if let Some(env_path) = std::env::var_os("ORT_DYLIB_PATH").filter(|v| !v.is_empty()) {
            let p = PathBuf::from(env_path);
            if p.is_file() {
                cands.push(p);
                return cands;
            }
        }
        match extract_embedded_win_ort() {
            Ok(path) => cands.push(path),
            Err(err) => {
                tracing::warn!(error = %err, "failed to extract embedded onnxruntime.dll");
            }
        }
        cands
    }

    #[cfg(all(windows, not(feature = "embed-win-ort")))]
    {
        #[cfg(any(debug_assertions, test))]
        let env_cand = std::env::var_os("ORT_DYLIB_PATH")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        #[cfg(not(any(debug_assertions, test)))]
        let env_cand: Option<PathBuf> = None;

        let exe_cands = find_ort_next_to_exe();
        let is_msix = is_msix_packaged();
        let cached_cands = if !is_msix && exe_cands.is_empty() {
            find_cached_win_ort()
        } else {
            Vec::new()
        };
        select_win_non_embed_ort_candidates(env_cand, exe_cands, cached_cands, is_msix)
    }

    #[cfg(not(windows))]
    {
        let mut cands = Vec::new();
        let mut push_unique = |p: PathBuf| {
            if !cands.contains(&p) {
                cands.push(p);
            }
        };

        if let Some(env_path) = std::env::var_os("ORT_DYLIB_PATH").filter(|v| !v.is_empty()) {
            let p = PathBuf::from(env_path);
            if p.is_file() {
                push_unique(p);
            }
        }

        if let Ok(exe) = std::env::current_exe() {
            if let Some(exe_dir) = exe.parent() {
                for dir in [
                    exe_dir.to_path_buf(),
                    exe_dir.join("ocr"),
                    exe_dir.join("..").join("ocr"),
                ] {
                    for found in find_so_in_dir(&dir) {
                        push_unique(found);
                    }
                }
            }
        }

        if let Some(xdg_ocr) = linux_xdg_ocr_dir() {
            for found in find_so_in_dir(&xdg_ocr) {
                push_unique(found);
            }
        }

        for dir in [
            Path::new("/usr/lib64"),
            Path::new("/usr/lib"),
            Path::new("/usr/lib/x86_64-linux-gnu"),
            Path::new("/usr/lib/aarch64-linux-gnu"),
            Path::new("/usr/local/lib"),
        ] {
            for found in find_so_in_dir(dir) {
                push_unique(found);
            }
        }

        for base in [
            Path::new("/usr/lib64"),
            Path::new("/usr/lib"),
            Path::new("/usr/local/lib"),
        ] {
            if let Ok(entries) = std::fs::read_dir(base) {
                let mut py_dirs: Vec<PathBuf> = entries
                    .flatten()
                    .filter_map(|e| {
                        let name = e.file_name();
                        if name.to_string_lossy().starts_with("python") {
                            Some(e.path())
                        } else {
                            None
                        }
                    })
                    .collect();
                // Check newest Python version first by numeric tuple (e.g. python3.15 > python3.9).
                py_dirs.sort_by(|a, b| {
                    let av = a
                        .file_name()
                        .map(|n| parse_version_tuple(&n.to_string_lossy()))
                        .unwrap_or_default();
                    let bv = b
                        .file_name()
                        .map(|n| parse_version_tuple(&n.to_string_lossy()))
                        .unwrap_or_default();
                    bv.cmp(&av).then_with(|| b.cmp(a))
                });
                for py_dir in py_dirs {
                    for pkg_dir in ["site-packages", "dist-packages"] {
                        let capi = py_dir.join(pkg_dir).join("onnxruntime/capi");
                        for found in find_so_in_dir(&capi) {
                            push_unique(found);
                        }
                    }
                }
            }
        }

        cands
    }
}

/// Discovers the dynamic ONNX Runtime shared library across Windows and Linux standard locations.
/// On Windows release builds with `embed-win-ort`, extracts and SHA-256 verifies only the bundled DLL.
pub fn find_ort_dylib() -> Option<PathBuf> {
    find_ort_dylib_candidates().into_iter().next()
}

/// Exact separable INTER_AREA row-streaming downscaler capped at `MAX_DIM = 2400`.
/// Returns `None` when the image already fits within 2400px (avoiding an extra copy).
pub(crate) fn downscale_if_needed(src: &RgbImage) -> Option<RgbImage> {
    let sw = src.width();
    let sh = src.height();
    let m = sw.max(sh);
    if sw == 0 || sh == 0 || m <= MAX_DIM {
        return None;
    }

    let k = MAX_DIM as f64 / m as f64;
    let w = ((sw as f64 * k).round() as u32).max(1) as usize;
    let h = ((sh as f64 * k).round() as u32).max(1) as usize;
    let sw_u = sw as usize;
    let sh_u = sh as usize;
    let sx = sw_u as f64 / w as f64;
    let sy = sh_u as f64 / h as f64;
    let inv_area = (1.0 / (sx * sy)) as f32;

    let mut x0s = vec![0usize; w];
    let mut x1s = vec![0usize; w];
    let mut xw_l = vec![0.0_f32; w];
    let mut xw_r = vec![0.0_f32; w];
    for x in 0..w {
        let fx0 = x as f64 * sx;
        let fx1 = ((x + 1) as f64 * sx).min(sw_u as f64);
        let ix0 = fx0 as usize;
        let ix1 = ((fx1.ceil() as usize).saturating_sub(1)).min(sw_u - 1);
        x0s[x] = ix0;
        x1s[x] = ix1;
        if ix0 == ix1 {
            xw_l[x] = (fx1 - fx0) as f32;
            xw_r[x] = 0.0;
        } else {
            xw_l[x] = ((ix0 + 1) as f64 - fx0) as f32;
            xw_r[x] = (fx1 - ix1 as f64) as f32;
        }
    }

    let src_raw = src.as_raw();
    let mut dst_raw = vec![0u8; w * h * 3];
    let mut row_acc = vec![0.0_f32; w * 3];

    for y in 0..h {
        row_acc.fill(0.0);
        let fy0 = y as f64 * sy;
        let fy1 = ((y + 1) as f64 * sy).min(sh_u as f64);
        let iy0 = fy0 as usize;
        let iy1 = ((fy1.ceil() as usize).saturating_sub(1)).min(sh_u - 1);

        for yy in iy0..=iy1 {
            let wy = if iy0 == iy1 {
                (fy1 - fy0) as f32
            } else if yy == iy0 {
                ((iy0 + 1) as f64 - fy0) as f32
            } else if yy == iy1 {
                (fy1 - iy1 as f64) as f32
            } else {
                1.0_f32
            };
            let row_off = yy * sw_u * 3;
            for x in 0..w {
                let ix0 = x0s[x];
                let ix1 = x1s[x];
                let mut p = row_off + ix0 * 3;
                let wl = xw_l[x];
                let mut r = src_raw[p] as f32 * wl;
                let mut g = src_raw[p + 1] as f32 * wl;
                let mut b = src_raw[p + 2] as f32 * wl;
                for _xx in (ix0 + 1)..ix1 {
                    p += 3;
                    r += src_raw[p] as f32;
                    g += src_raw[p + 1] as f32;
                    b += src_raw[p + 2] as f32;
                }
                if ix1 > ix0 {
                    p += 3;
                    let wr = xw_r[x];
                    r += src_raw[p] as f32 * wr;
                    g += src_raw[p + 1] as f32 * wr;
                    b += src_raw[p + 2] as f32 * wr;
                }
                let ai = x * 3;
                row_acc[ai] += r * wy;
                row_acc[ai + 1] += g * wy;
                row_acc[ai + 2] += b * wy;
            }
        }

        let dst_off = y * w * 3;
        for x in 0..w {
            let ai = x * 3;
            let di = dst_off + ai;
            dst_raw[di] = (row_acc[ai] * inv_area + 0.5).clamp(0.0, 255.0) as u8;
            dst_raw[di + 1] = (row_acc[ai + 1] * inv_area + 0.5).clamp(0.0, 255.0) as u8;
            dst_raw[di + 2] = (row_acc[ai + 2] * inv_area + 0.5).clamp(0.0, 255.0) as u8;
        }
    }

    RgbImage::from_raw(w as u32, h as u32, dst_raw)
}

fn detect(
    models: &mut LoadedModels,
    img: &RgbImage,
    roi: Option<Roi>,
    det_max: usize,
) -> Result<Vec<DetBox>, OcrError> {
    let iw = img.width() as usize;
    let ih = img.height() as usize;
    let rx = roi.map_or(0.0, |r| r.x.max(0.0));
    let ry = roi.map_or(0.0, |r| r.y.max(0.0));
    let rw = roi.map_or(iw as f64, |r| (iw as f64 - rx).min(r.w));
    let rh = roi.map_or(ih as f64, |r| (ih as f64 - ry).min(r.h));
    if rw < 8.0 || rh < 8.0 || iw < 2 || ih < 2 {
        return Ok(Vec::new());
    }

    let mut r = 1.0_f64;
    let max_side = rw.max(rh);
    let min_side = rw.min(rh);
    if max_side > det_max as f64 {
        r = det_max as f64 / max_side;
    }
    if min_side * r < DET_MIN as f64 {
        r = DET_MIN as f64 / min_side;
    }
    r = r.min(2400.0 / max_side);

    let w = (((rw * r / 32.0).round() as usize) * 32).max(32);
    let h = (((rh * r / 32.0).round() as usize) * 32).max(32);
    let sx = rw / w as f64;
    let sy = rh / h as f64;
    let plane = w * h;
    let t_len = 3 * plane;

    if models.tensor_buf.len() < t_len {
        models.tensor_buf.resize(t_len, 0.0);
    }
    let buf = &mut models.tensor_buf[..t_len];
    let rgb = img.as_raw();
    let row_stride = iw * 3;
    let max_x = iw as f64 - 1.001;
    let max_y = ih as f64 - 1.001;

    let mut x0s = vec![0usize; w];
    let mut fxs = vec![0.0_f32; w];
    for x in 0..w {
        let fx = (rx + (x as f64 + 0.5) * sx - 0.5).clamp(0.0, max_x);
        let xi = fx as usize;
        x0s[x] = xi * 3;
        fxs[x] = (fx - xi as f64) as f32;
    }

    // PaddleOCR models expect BGR NCHW normalized to [-1, +1]; RgbImage stores [R, G, B].
    const INV_127: f32 = 1.0 / 127.5;
    for y in 0..h {
        let fy = (ry + (y as f64 + 0.5) * sy - 0.5).clamp(0.0, max_y);
        let yi = fy as usize;
        let r0 = yi * row_stride;
        let r1 = r0 + row_stride;
        let o_row = y * w;
        let dy = (fy - yi as f64) as f32;
        for x in 0..w {
            let dx = fxs[x];
            let ox = x0s[x];
            let i00 = r0 + ox;
            let i10 = i00 + 3;
            let i01 = r1 + ox;
            let i11 = i01 + 3;
            let o = o_row + x;

            let rr0 = rgb[i00] as f32 + (rgb[i10] as f32 - rgb[i00] as f32) * dx;
            let rr1 = rgb[i01] as f32 + (rgb[i11] as f32 - rgb[i01] as f32) * dx;
            let g0 = rgb[i00 + 1] as f32 + (rgb[i10 + 1] as f32 - rgb[i00 + 1] as f32) * dx;
            let g1 = rgb[i01 + 1] as f32 + (rgb[i11 + 1] as f32 - rgb[i01 + 1] as f32) * dx;
            let b0 = rgb[i00 + 2] as f32 + (rgb[i10 + 2] as f32 - rgb[i00 + 2] as f32) * dx;
            let b1 = rgb[i01 + 2] as f32 + (rgb[i11 + 2] as f32 - rgb[i01 + 2] as f32) * dx;

            buf[o] = (b0 + (b1 - b0) * dy) * INV_127 - 1.0;
            buf[plane + o] = (g0 + (g1 - g0) * dy) * INV_127 - 1.0;
            buf[2 * plane + o] = (rr0 + (rr1 - rr0) * dy) * INV_127 - 1.0;
        }
    }

    let tensor = TensorRef::from_array_view(([1usize, 3, h, w], &models.tensor_buf[..t_len]))
        .map_err(|e| OcrError::Inference(e.to_string()))?;
    let outputs = models
        .det
        .run(ort::inputs![tensor])
        .map_err(|e| OcrError::Inference(e.to_string()))?;
    if outputs.len() == 0 {
        return Err(OcrError::Inference("det.onnx returned no outputs".to_string()));
    }
    let (_shape, pred) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|e| OcrError::Inference(e.to_string()))?;
    if pred.len() < plane {
        return Err(OcrError::Inference(format!(
            "det.onnx output too small: {} < {plane}",
            pred.len()
        )));
    }

    // Forward-scatter 2x2 asymmetric dilation matching PaddleOcr.cs.
    if models.det_mask.len() < plane {
        models.det_mask.resize(plane, false);
    }
    let bm = &mut models.det_mask[..plane];
    bm.fill(false);

    let mut fg = 0usize;
    for y in 0..h {
        let o_row = y * w;
        let has_y1 = y + 1 < h;
        for x in 0..w {
            let o = o_row + x;
            if pred[o] > DET_TH {
                if !bm[o] {
                    bm[o] = true;
                    fg += 1;
                }
                let has_x1 = x + 1 < w;
                if has_x1 && !bm[o + 1] {
                    bm[o + 1] = true;
                    fg += 1;
                }
                if has_y1 {
                    if !bm[o + w] {
                        bm[o + w] = true;
                        fg += 1;
                    }
                    if has_x1 && !bm[o + w + 1] {
                        bm[o + w + 1] = true;
                        fg += 1;
                    }
                }
            }
        }
    }

    let mut boxes = Vec::new();
    if fg == 0 {
        return Ok(boxes);
    }

    let mut stack = Vec::with_capacity(fg);
    let mut row_min = vec![i32::MAX; h];
    let mut row_max = vec![-1i32; h];
    let mut touched_y = Vec::with_capacity(h);

    for p in 0..plane {
        if !bm[p] {
            continue;
        }
        bm[p] = false;
        stack.clear();
        stack.push(p);
        touched_y.clear();

        let mut cnt = 0usize;
        let mut core = 0usize;
        let mut sum = 0.0_f64;
        let mut sxm = 0.0_f64;
        let mut sym = 0.0_f64;
        let mut sxx = 0.0_f64;
        let mut syy = 0.0_f64;
        let mut sxy = 0.0_f64;

        while let Some(q) = stack.pop() {
            let qx = q % w;
            let qy = q / w;
            cnt += 1;
            if pred[q] > DET_TH {
                sum += pred[q] as f64;
                core += 1;
            }
            let qxf = qx as f64;
            let qyf = qy as f64;
            sxm += qxf;
            sym += qyf;
            sxx += qxf * qxf;
            syy += qyf * qyf;
            sxy += qxf * qyf;

            if row_max[qy] < 0 {
                touched_y.push(qy);
            }
            let qxi = qx as i32;
            if qxi < row_min[qy] {
                row_min[qy] = qxi;
            }
            if qxi > row_max[qy] {
                row_max[qy] = qxi;
            }

            let y_lo = qy.saturating_sub(1);
            let y_hi = (qy + 1).min(h - 1);
            let x_lo = qx.saturating_sub(1);
            let x_hi = (qx + 1).min(w - 1);
            for ny in y_lo..=y_hi {
                let n_row = ny * w;
                for nx in x_lo..=x_hi {
                    if nx == qx && ny == qy {
                        continue;
                    }
                    let n = n_row + nx;
                    if bm[n] {
                        bm[n] = false;
                        stack.push(n);
                    }
                }
            }
        }

        let score = if core > 0 { sum / core as f64 } else { 0.0 };
        if cnt >= 6 && score >= BOX_TH {
            let cnt_f = cnt as f64;
            let mx = sxm / cnt_f;
            let my = sym / cnt_f;
            let cxx = sxx - cnt_f * mx * mx;
            let cyy = syy - cnt_f * my * my;
            let cxy = sxy - cnt_f * mx * my;
            let mut a = 0.5 * (2.0 * cxy).atan2(cxx - cyy);
            if a > FRAC_PI_4 {
                a -= FRAC_PI_2;
            } else if a < -FRAC_PI_4 {
                a += FRAC_PI_2;
            }
            let mut ca = a.cos();
            let mut sa = a.sin();

            let ext = |c: f64, s: f64| -> (f64, f64, f64, f64) {
                let mut u0 = 1e18_f64;
                let mut u1 = -1e18_f64;
                let mut v0 = 1e18_f64;
                let mut v1 = -1e18_f64;
                for &qy in &touched_y {
                    let dy = qy as f64 - my;
                    let dx0 = row_min[qy] as f64 - mx;
                    let dx1 = row_max[qy] as f64 - mx;
                    let ua = dx0 * c + dy * s;
                    let va = -dx0 * s + dy * c;
                    let ub = dx1 * c + dy * s;
                    let vb = -dx1 * s + dy * c;
                    u0 = u0.min(ua).min(ub);
                    u1 = u1.max(ua).max(ub);
                    v0 = v0.min(va).min(vb);
                    v1 = v1.max(va).max(vb);
                }
                (u0, u1 + 1.0, v0, v1 + 1.0)
            };

            let (mut e0, mut e1, mut f0, mut f1) = ext(ca, sa);
            if e1 - e0 < (f1 - f0) * 1.6 {
                ca = 1.0;
                sa = 0.0;
                (e0, e1, f0, f1) = ext(ca, sa);
            }

            let mut bw = e1 - e0;
            let mut bh = f1 - f0;
            if bw.min(bh) >= 3.0 {
                let d = bw * bh * UNCLIP / (2.0 * (bw + bh));
                let cu = (e0 + e1) * 0.5;
                let cv = (f0 + f1) * 0.5;
                bw += 2.0 * d;
                bh += 2.0 * d;
                if bw.min(bh) >= 5.0 && bh <= bw * 2.2 && bh <= h as f64 * 0.22 {
                    let cx = mx + cu * ca - cv * sa;
                    let cy = my + cu * sa + cv * ca;
                    boxes.push(DetBox {
                        cx: rx + cx * sx,
                        cy: ry + cy * sy,
                        w: bw * (ca * sx).hypot(sa * sy),
                        h: bh * (sa * sx).hypot(ca * sy),
                        a: (sa * sy).atan2(ca * sx),
                        score,
                    });
                }
            }
        }

        for &qy in &touched_y {
            row_min[qy] = i32::MAX;
            row_max[qy] = -1;
        }
    }

    boxes.sort_by(|a, b| {
        (a.cy - a.h * 0.5)
            .total_cmp(&(b.cy - b.h * 0.5))
            .then_with(|| a.cx.total_cmp(&b.cx))
    });
    Ok(boxes)
}

fn recognize(
    models: &mut LoadedModels,
    img: &RgbImage,
    boxes: &[DetBox],
) -> Result<Vec<(String, f64)>, OcrError> {
    let mut outp = vec![(String::new(), 0.0_f64); boxes.len()];
    let iw = img.width() as usize;
    let ih = img.height() as usize;
    if boxes.is_empty() || iw < 2 || ih < 2 {
        return Ok(outp);
    }

    let mut order: Vec<usize> = (0..boxes.len()).collect();
    order.sort_by(|&a, &b| {
        let ra = boxes[a].w / boxes[a].h.max(1e-6);
        let rb = boxes[b].w / boxes[b].h.max(1e-6);
        ra.total_cmp(&rb)
    });

    const MAX_BATCH: usize = 14;
    const MAX_COLS: usize = 2560;
    const MIN_W: usize = 192;
    const MAX_REC_W: usize = 3200;
    const INV_127: f32 = 1.0 / 127.5;

    let widths: Vec<usize> = order
        .iter()
        .map(|&i| {
            let ratio = REC_H as f64 * boxes[i].w / boxes[i].h.max(1e-6);
            (((ratio / 8.0).ceil() as usize) * 8).clamp(MIN_W, MAX_REC_W)
        })
        .collect();

    let rgb = img.as_raw();
    let row_stride = iw * 3;
    let max_x = iw as f64 - 1.001;
    let max_y = ih as f64 - 1.001;

    let mut k = 0usize;
    let mut ids = Vec::with_capacity(MAX_BATCH);
    while k < order.len() {
        let w0 = widths[k];
        let mut batch_w = w0;
        ids.clear();
        ids.push(order[k]);
        k += 1;
        while k < order.len() && ids.len() < MAX_BATCH {
            let wn = widths[k];
            if wn as f64 > w0 as f64 * 1.35 || (ids.len() + 1) * wn > MAX_COLS {
                break;
            }
            batch_w = wn;
            ids.push(order[k]);
            k += 1;
        }

        let plane = batch_w * REC_H;
        let t_len = ids.len() * 3 * plane;
        if models.tensor_buf.len() < t_len {
            models.tensor_buf.resize(t_len, 0.0);
        }
        let buf = &mut models.tensor_buf[..t_len];

        for (n, &box_idx) in ids.iter().enumerate() {
            let b = boxes[box_idx];
            let ww = ((REC_H as f64 * b.w / b.h.max(1e-6)).ceil() as usize).clamp(1, batch_w);
            let ca = b.a.cos();
            let sa = b.a.sin();
            let bas = n * 3 * plane;
            let step_u = b.w / ww as f64;
            let step_v = b.h / REC_H as f64;
            let dux = step_u * ca;
            let duy = step_u * sa;
            let dvx = -step_v * sa;
            let dvy = step_v * ca;
            let u0 = -0.5 * b.w + 0.5 * step_u;
            let v0 = -0.5 * b.h + 0.5 * step_v;
            let mut row_x = b.cx + u0 * ca - v0 * sa - 0.5;
            let mut row_y = b.cy + u0 * sa + v0 * ca - 0.5;

            for y in 0..REC_H {
                let mut sx = row_x;
                let mut sy = row_y;
                let o_row = bas + y * batch_w;
                for x in 0..ww {
                    let cx = sx.clamp(0.0, max_x);
                    let cy = sy.clamp(0.0, max_y);
                    let xi = cx as usize;
                    let yi = cy as usize;
                    let fx = (cx - xi as f64) as f32;
                    let fy = (cy - yi as f64) as f32;
                    let i00 = yi * row_stride + xi * 3;
                    let i10 = i00 + 3;
                    let i01 = i00 + row_stride;
                    let i11 = i01 + 3;
                    let o = o_row + x;

                    let rr0 = rgb[i00] as f32 + (rgb[i10] as f32 - rgb[i00] as f32) * fx;
                    let rr1 = rgb[i01] as f32 + (rgb[i11] as f32 - rgb[i01] as f32) * fx;
                    let g0 =
                        rgb[i00 + 1] as f32 + (rgb[i10 + 1] as f32 - rgb[i00 + 1] as f32) * fx;
                    let g1 =
                        rgb[i01 + 1] as f32 + (rgb[i11 + 1] as f32 - rgb[i01 + 1] as f32) * fx;
                    let b0 =
                        rgb[i00 + 2] as f32 + (rgb[i10 + 2] as f32 - rgb[i00 + 2] as f32) * fx;
                    let b1 =
                        rgb[i01 + 2] as f32 + (rgb[i11 + 2] as f32 - rgb[i01 + 2] as f32) * fx;

                    buf[o] = (b0 + (b1 - b0) * fy) * INV_127 - 1.0;
                    buf[plane + o] = (g0 + (g1 - g0) * fy) * INV_127 - 1.0;
                    buf[2 * plane + o] = (rr0 + (rr1 - rr0) * fy) * INV_127 - 1.0;

                    sx += dux;
                    sy += duy;
                }
                if ww < batch_w {
                    buf[o_row + ww..o_row + batch_w].fill(0.0);
                    buf[plane + o_row + ww..plane + o_row + batch_w].fill(0.0);
                    buf[2 * plane + o_row + ww..2 * plane + o_row + batch_w].fill(0.0);
                }
                row_x += dvx;
                row_y += dvy;
            }
        }

        let tensor =
            TensorRef::from_array_view(([ids.len(), 3, REC_H, batch_w], &models.tensor_buf[..t_len]))
                .map_err(|e| OcrError::Inference(e.to_string()))?;
        let outputs = models
            .rec
            .run(ort::inputs![tensor])
            .map_err(|e| OcrError::Inference(e.to_string()))?;
        if outputs.len() == 0 {
            return Err(OcrError::Inference("rec.onnx returned no outputs".to_string()));
        }
        let (shape, p) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| OcrError::Inference(e.to_string()))?;
        if shape.len() < 3 {
            return Err(OcrError::Inference(format!(
                "unexpected rec.onnx output rank: {}",
                shape.len()
            )));
        }
        let t_steps = shape[1].max(0) as usize;
        let num_classes = shape[2].max(0) as usize;
        let needed = ids.len().saturating_mul(t_steps).saturating_mul(num_classes);
        if p.len() < needed {
            return Err(OcrError::Inference(format!(
                "rec.onnx output too small: {} < {needed}",
                p.len()
            )));
        }

        for (n, &box_idx) in ids.iter().enumerate() {
            let mut sb = String::new();
            let mut conf = 0.0_f64;
            let mut cnt = 0usize;
            let mut last = 0usize;
            for s2 in 0..t_steps {
                let mut best = 0usize;
                let mut bv = -1e9_f32;
                let off = (n * t_steps + s2) * num_classes;
                if let Some(allow) = models.allow_idx.as_deref() {
                    for &c in allow {
                        if c < num_classes && p[off + c] > bv {
                            bv = p[off + c];
                            best = c;
                        }
                    }
                } else {
                    for c in 0..num_classes {
                        if p[off + c] > bv {
                            bv = p[off + c];
                            best = c;
                        }
                    }
                }
                if best > 0 && best != last {
                    if let Some(ch) = models.chars.get(best) {
                        sb.push_str(ch);
                    }
                    conf += bv as f64;
                    cnt += 1;
                }
                last = best;
            }
            outp[box_idx] = (sb, if cnt > 0 { conf / cnt as f64 } else { 0.0 });
        }
    }

    Ok(outp)
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn round4(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}

fn to_lines(boxes: &[DetBox], texts: &[(String, f64)]) -> Vec<InternalLine> {
    let mut lines = Vec::with_capacity(boxes.len());
    for (i, (b, (tx, c))) in boxes.iter().zip(texts.iter()).enumerate() {
        if tx.is_empty() || *c < 0.35 {
            continue;
        }
        let t = tidy_line(tx);
        if t.is_empty() {
            continue;
        }
        lines.push(InternalLine {
            t,
            x: (b.cx - b.w * 0.5).round() as i32,
            y: (b.cy - b.h * 0.5).round() as i32,
            w: b.w.round() as i32,
            h: b.h.round() as i32,
            c: round2(*c),
            idx: i,
            a: round4(b.a),
        });
    }
    lines
}

fn near_angle(bs: &[DetBox], b: &DetBox, fallback: f64) -> f64 {
    if b.w >= b.h * 3.5 {
        return b.a;
    }
    let mut best_d = 1e9_f64;
    let mut best_a = fallback;
    for o in bs {
        if o.w < o.h * 3.0 {
            continue;
        }
        let d = (o.cy - b.cy).abs() + (o.cx - b.cx).abs() * 0.25;
        if d < best_d {
            best_d = d;
            best_a = o.a;
        }
    }
    best_a
}

fn find_missing_geo(bs: &[DetBox], ls: &[InternalLine], med_ang: f64) -> Vec<InternalLine> {
    let mut out = Vec::new();
    for l in ls {
        if !SCU_QTY_RE.is_match(l.t.trim()) {
            continue;
        }
        let b = bs[l.idx];
        let a = near_angle(bs, &b, med_ang);
        let ca = a.cos();
        let sa = a.sin();
        let dy = b.h * 0.88;
        let pw = (b.w * 1.45).max(b.h * 5.2);
        let su = (b.w - pw) * 0.5;
        let gx = b.cx + su * ca - dy * sa;
        let gy = b.cy + su * sa + dy * ca;
        let ok = ls.iter().any(|o| {
            if o.idx == l.idx || o.c < 0.90 || !CLEAN_PRICE_RE.is_match(o.t.trim()) {
                return false;
            }
            // Project center offset into the rotated text frame to match paddle-geo dedup.
            let dx = (o.x as f64 + o.w as f64 * 0.5) - gx;
            let dy = (o.y as f64 + o.h as f64 * 0.5) - gy;
            let du = (dx * ca + dy * sa).abs();
            let dv = (-dx * sa + dy * ca).abs();
            du < pw * 0.75 && dv < b.h
        });
        if !ok {
            out.push(l.clone());
        }
    }
    out
}

fn to_public_lines(lines: &[InternalLine]) -> Vec<OcrLine> {
    lines.iter().map(InternalLine::to_public).collect()
}

fn read_core(
    models: &mut LoadedModels,
    last_roi: &mut Option<CachedRoi>,
    orig_img: &RgbImage,
) -> Result<OcrOutput, OcrError> {
    let scaled_opt = downscale_if_needed(orig_img);
    let is_scaled = scaled_opt.is_some();
    let img: &RgbImage = scaled_opt.as_ref().unwrap_or(orig_img);

    let inv_k = if is_scaled {
        orig_img.width() as f64 / img.width().max(1) as f64
    } else {
        1.0
    };
    let inv_ky = if is_scaled {
        orig_img.height() as f64 / img.height().max(1) as f64
    } else {
        1.0
    };
    let orig_scale = if is_scaled {
        img.width() as f64 / orig_img.width().max(1) as f64
    } else {
        1.0
    };

    let mut passes: Vec<(String, u32, u32, Vec<InternalLine>)> = Vec::with_capacity(4);
    let mut used_cached_roi = false;
    let mut pending_roi: Option<Roi> = None;
    let mut b1: Option<Vec<DetBox>> = None;
    let mut l1: Option<Vec<InternalLine>> = None;
    let mut base_is_orig = false;

    // Native-resolution Scroll-ROI cache (hard 25s TTL) with edge-clipping & tab-switch guards.
    if let Some(cr) = last_roi.clone() {
        if cr.img_w == orig_img.width()
            && cr.img_h == orig_img.height()
            && cr.created_at.elapsed() < Duration::from_secs(ROI_CACHE_TTL_SECS)
        {
            let b_try = detect(
                models,
                orig_img,
                Some(Roi {
                    x: cr.x,
                    y: cr.y,
                    w: cr.w,
                    h: cr.h,
                }),
                DET_ROI_MAX,
            )?;
            let clipped = b_try.iter().any(|b| {
                let (sa, ca) = b.a.sin_cos();
                let hx = 0.5 * (b.w * ca.abs() + b.h * sa.abs());
                let hy = 0.5 * (b.w * sa.abs() + b.h * ca.abs());
                (cr.x > 8.0 && b.cx - hx < cr.x + 6.0)
                    || (cr.y > 8.0 && b.cy - hy < cr.y + 6.0)
                    || (cr.x + cr.w < orig_img.width() as f64 - 8.0
                        && b.cx + hx > cr.x + cr.w - 6.0)
                    || (cr.y + cr.h < orig_img.height() as f64 - 8.0
                        && b.cy + hy > cr.y + cr.h - 6.0)
            });
            if !clipped && b_try.len() >= 6 {
                let rec_try = recognize(models, orig_img, &b_try)?;
                let l_try = to_lines(&b_try, &rec_try);
                let l_try_pub = to_public_lines(&l_try);
                let tab_try = detect_tab_highlight(orig_img, &l_try_pub, 0.65);
                let text_try_side = detect_text_tab_side(l_try.iter().map(|l| l.t.as_str()));
                let tab_switched = cr.tab_switched(
                    tab_try.as_ref().map(|t| t.hint.as_str()),
                    text_try_side,
                );
                let term_hits = l_try.iter().filter(|l| TERM_RE.is_match(&l.t)).count();
                let clean_prices = l_try
                    .iter()
                    .filter(|l| CLEAN_PRICE_RE.is_match(l.t.trim()))
                    .count();
                if !tab_switched && term_hits >= 3 && clean_prices >= 2 {
                    b1 = Some(b_try);
                    l1 = Some(l_try);
                    base_is_orig = true;
                    used_cached_roi = true;
                } else {
                    *last_roi = None;
                }
            } else {
                *last_roi = None;
            }
        } else {
            *last_roi = None;
        }
    }

    let (b1, l1) = match (b1, l1) {
        (Some(b), Some(l)) => (b, l),
        _ => {
            let b = detect(models, img, None, DET_MAX)?;
            let rec = recognize(models, img, &b)?;
            let l = to_lines(&b, &rec);
            (b, l)
        }
    };

    let mut angs: Vec<f64> = b1
        .iter()
        .filter(|b| b.w > b.h * 2.5)
        .map(|b| b.a)
        .collect();
    angs.sort_by(f64::total_cmp);
    let med_ang = if angs.len() >= 5 {
        round4(angs[angs.len() / 2])
    } else {
        0.0
    };
    let ang_spread = if angs.len() >= 2 {
        angs[angs.len() - 1] - angs[0]
    } else {
        0.0
    };

    {
        let pass1_img = if base_is_orig { orig_img } else { img };
        passes.push((
            "paddle".to_string(),
            pass1_img.width(),
            pass1_img.height(),
            l1.clone(),
        ));
    }

    let mut base_b = b1;
    let mut base_l = l1.clone();
    let mut used_paddle_t = false;

    let clean_prices1 = l1
        .iter()
        .filter(|l| CLEAN_PRICE_RE.is_match(l.t.trim()) && l.c >= 0.88)
        .count();
    let bad_prices1 = l1
        .iter()
        .filter(|l| PRICE_SLASH_RE.is_match(&l.t) && !CLEAN_PRICE_RE.is_match(l.t.trim()))
        .count();
    let status_lines1 = l1
        .iter()
        .filter(|l| STATUS_LEAD_RE.is_match(l.t.trim()) && STATUS_WORD_RE.is_match(&l.t))
        .count();
    let missing_geo1 = find_missing_geo(&base_b, &l1, med_ang);
    let pi1_count = l1
        .iter()
        .filter(|l| {
            QTY_RE.is_match(&l.t)
                && !WORD_RE.is_match(&l.t)
                && (l.c < 0.95 || !CLEAN_PRICE_RE.is_match(l.t.trim()))
        })
        .count();

    let hits: Vec<&InternalLine> = l1.iter().filter(|l| TERM_RE.is_match(&l.t)).collect();
    if !used_cached_roi && hits.len() >= 3 {
        let mut x1 = hits.iter().map(|l| l.x as f64).fold(f64::MAX, f64::min);
        let mut y1 = hits.iter().map(|l| l.y as f64).fold(f64::MAX, f64::min);
        let mut x2 = hits
            .iter()
            .map(|l| (l.x + l.w) as f64)
            .fold(f64::MIN, f64::max);
        let y2 = hits
            .iter()
            .map(|l| (l.y + l.h) as f64)
            .fold(f64::MIN, f64::max);

        let img_w = img.width() as f64;
        let img_h = img.height() as f64;

        // Expand terminal ROI upward to retain BUY/SELL tabs above the commodity list.
        let (hits_x1, hits_y1, hits_x2) = (x1, y1, x2);
        for l in &l1 {
            if crate::tab::classify_tab_tag(&l.t).is_some()
                && (l.x + l.w) as f64 >= hits_x1 - img_w * 0.15
                && (l.x as f64) <= hits_x2 + img_w * 0.15
                && (l.y as f64) < hits_y1
                && hits_y1 - (l.y as f64) < img_h * 0.25
            {
                y1 = y1.min(l.y as f64);
                x1 = x1.min(l.x as f64);
                x2 = x2.max((l.x + l.w) as f64);
            }
        }

        let span_w = x2 - x1;
        let span_h = y2 - y1;
        let px_l = (img_w * 0.08).max(span_w * 0.16);
        let px_r = (img_w * 0.08).max(span_w * 0.12);
        let py_top = (img_h * 0.13).max(span_h * 0.16);
        let py_bot = (img_h * 0.08).max(span_h * 0.10);
        let roi_x = (x1 - px_l).max(0.0);
        let roi_y = (y1 - py_top).max(0.0);
        let roi_w = (x2 + px_r).min(img_w) - roi_x;
        let roi_h = (y2 + py_bot).min(img_h) - roi_y;

        if roi_w > 100.0 && roi_h > 100.0 && roi_w * roi_h < img_w * img_h * 0.85 {
            let r_x = (roi_x * inv_k).max(0.0);
            let r_y = (roi_y * inv_ky).max(0.0);
            let r_w = (orig_img.width() as f64 - r_x).min(roi_w * inv_k);
            let r_h = (orig_img.height() as f64 - r_y).min(roi_h * inv_ky);

            if span_w >= img_w * 0.35
                && span_h >= img_h * 0.38
                && roi_w * roi_h < img_w * img_h * 0.78
            {
                pending_roi = Some(Roi {
                    x: r_x,
                    y: r_y,
                    w: r_w,
                    h: r_h,
                });
            }

            let r1 = (DET_MAX as f64 / img.width().max(img.height()) as f64).min(1.0);
            let skip_roi = !is_scaled
                && roi_w.max(roi_h) * r1 >= 1350.0
                && med_ang.abs() < 0.04
                && ang_spread < 0.08
                && clean_prices1 >= status_lines1.max(4)
                && missing_geo1.is_empty()
                && bad_prices1 == 0
                && pi1_count == 0;

            if !skip_roi {
                let b2 = detect(
                    models,
                    orig_img,
                    Some(Roi {
                        x: r_x,
                        y: r_y,
                        w: r_w,
                        h: r_h,
                    }),
                    DET_ROI_MAX,
                )?;
                // Diff-Rec reuse guard: on heavily downscaled 4K/Ultrawide frames (orig_scale < 0.90)
                // always re-read freshly on the native ROI; otherwise reuse high-confidence non-numeric text
                // while retaining refined b2 coordinates.
                let allow_diff_rec = orig_scale >= 0.90;
                let mut used_l1 = vec![false; l1.len()];
                let mut reused: Vec<Option<InternalLine>> = vec![None; b2.len()];
                let mut todo_b: Vec<DetBox> = Vec::new();

                for (bi, b) in b2.iter().enumerate() {
                    let mut best_j: Option<usize> = None;
                    let mut best_d = 1e9_f64;
                    if allow_diff_rec {
                        for (j, l) in l1.iter().enumerate() {
                            if used_l1[j] {
                                continue;
                            }
                            let lt = l.t.trim();
                            if lt.len() < 3
                                || l.c < 0.95
                                || lt.chars().any(|ch| ch.is_ascii_digit())
                                || QTY_RE.is_match(lt)
                            {
                                continue;
                            }
                            let lx = l.x as f64 * inv_k;
                            let ly = l.y as f64 * inv_ky;
                            let lw = l.w as f64 * inv_k;
                            let lh = l.h as f64 * inv_ky;
                            let mh = b.h.max(lh);
                            let dx = ((lx + lw * 0.5) - b.cx).abs();
                            let dy = ((ly + lh * 0.5) - b.cy).abs();
                            if dx < mh * 0.55
                                && dy < mh * 0.42
                                && lw >= b.w * 0.85
                                && lw <= b.w * 1.18
                                && lh >= b.h * 0.80
                                && lh <= b.h * 1.25
                            {
                                let d = dx + dy;
                                if d < best_d {
                                    best_d = d;
                                    best_j = Some(j);
                                }
                            }
                        }
                    }
                    if let Some(j) = best_j {
                        used_l1[j] = true;
                        reused[bi] = Some(InternalLine {
                            t: l1[j].t.clone(),
                            x: (b.cx - b.w * 0.5).round() as i32,
                            y: (b.cy - b.h * 0.5).round() as i32,
                            w: b.w.round() as i32,
                            h: b.h.round() as i32,
                            c: l1[j].c,
                            idx: bi,
                            a: round4(b.a),
                        });
                    } else {
                        todo_b.push(*b);
                    }
                }

                let todo_texts = if todo_b.is_empty() {
                    Vec::new()
                } else {
                    recognize(models, orig_img, &todo_b)?
                };
                let mut l2 = Vec::with_capacity(b2.len());
                let mut tk = 0usize;
                for (bi, b) in b2.iter().enumerate() {
                    if let Some(rl) = reused[bi].take() {
                        l2.push(rl);
                        continue;
                    }
                    let (tx, c) = &todo_texts[tk];
                    tk += 1;
                    if tx.is_empty() || *c < 0.35 {
                        continue;
                    }
                    let t = tidy_line(tx);
                    if t.is_empty() {
                        continue;
                    }
                    l2.push(InternalLine {
                        t,
                        x: (b.cx - b.w * 0.5).round() as i32,
                        y: (b.cy - b.h * 0.5).round() as i32,
                        w: b.w.round() as i32,
                        h: b.h.round() as i32,
                        c: round2(*c),
                        idx: bi,
                        a: round4(b.a),
                    });
                }
                if l2.len() >= 4 {
                    passes.push((
                        "paddle-t".to_string(),
                        orig_img.width(),
                        orig_img.height(),
                        l2.clone(),
                    ));
                    base_b = b2;
                    base_l = l2;
                    base_is_orig = true;
                    used_paddle_t = true;
                } else {
                    pending_roi = None;
                }
            }
        }
    }

    // Selective price/geometry re-reads on the BEST pass (`paddle-t` if it ran, else `paddle`).
    let base_img = if base_is_orig { orig_img } else { img };
    let pi: Vec<InternalLine> = base_l
        .iter()
        .filter(|l| {
            QTY_RE.is_match(&l.t)
                && !WORD_RE.is_match(&l.t)
                && (l.c < 0.95 || !CLEAN_PRICE_RE.is_match(l.t.trim()))
        })
        .cloned()
        .collect();
    let pb: Vec<DetBox> = pi
        .iter()
        .map(|l| {
            let b = base_b[l.idx];
            DetBox {
                w: b.w + b.h * 0.6,
                h: b.h * 0.9,
                ..b
            }
        })
        .collect();

    let missing_geo = find_missing_geo(&base_b, &base_l, med_ang);
    let mut geo: Vec<DetBox> = Vec::with_capacity(missing_geo.len());
    for l in &missing_geo {
        let b = base_b[l.idx];
        let a = near_angle(&base_b, &b, med_ang);
        let ca = a.cos();
        let sa = a.sin();
        let dy = b.h * 0.88;
        let pw = (b.w * 1.45).max(b.h * 5.2);
        let su = (b.w - pw) * 0.5;
        geo.push(DetBox {
            cx: b.cx + su * ca - dy * sa,
            cy: b.cy + su * sa + dy * ca,
            w: pw,
            h: b.h * 0.85,
            a,
            score: 0.9,
        });
    }

    if !pb.is_empty() || !geo.is_empty() {
        let mut all_boxes = Vec::with_capacity(pb.len() + geo.len());
        all_boxes.extend_from_slice(&pb);
        all_boxes.extend_from_slice(&geo);
        let all_texts = recognize(models, base_img, &all_boxes)?;

        let mut geo_base = base_l.clone();
        if !pb.is_empty() {
            let l3 = to_lines(&pb, &all_texts[..pb.len()]);
            let mut repl: HashMap<usize, InternalLine> = HashMap::with_capacity(l3.len());
            for n in l3 {
                repl.insert(pi[n.idx].idx, n);
            }
            geo_base = base_l
                .iter()
                .map(|l| repl.get(&l.idx).cloned().unwrap_or_else(|| l.clone()))
                .collect();
            passes.push((
                "paddle-p".to_string(),
                base_img.width(),
                base_img.height(),
                geo_base.clone(),
            ));
        }

        if !geo.is_empty() {
            let l4 = to_lines(&geo, &all_texts[pb.len()..]);
            if !l4.is_empty() {
                let mut kept: Vec<InternalLine> = geo_base
                    .into_iter()
                    .filter(|o| {
                        let ocx = o.x as f64 + o.w as f64 * 0.5;
                        let ocy = o.y as f64 + o.h as f64 * 0.5;
                        !l4.iter().any(|g| {
                            let dx = ocx - (g.x as f64 + g.w as f64 * 0.5);
                            let dy = ocy - (g.y as f64 + g.h as f64 * 0.5);
                            let (sa, ca) = g.a.sin_cos();
                            let du = (dx * ca + dy * sa).abs();
                            let dv = (-dx * sa + dy * ca).abs();
                            dv < o.h.max(g.h) as f64 * 0.65 && du < o.w.max(g.w) as f64 * 0.75
                        })
                    })
                    .collect();
                kept.extend(l4);
                passes.push((
                    "paddle-geo".to_string(),
                    base_img.width(),
                    base_img.height(),
                    kept,
                ));
            }
        }
    }

    let base_l_pub = to_public_lines(&base_l);
    let tab_det = detect_tab_highlight(base_img, &base_l_pub, 0.65).or_else(|| {
        if used_paddle_t {
            let l1_pub = to_public_lines(&l1);
            detect_tab_highlight(img, &l1_pub, 0.65)
        } else {
            None
        }
    });

    // Populate or refresh CachedRoi tab metadata from native-res paddle-t + final tab_det
    // so BUY/SELL tab switches always invalidate even when downscaled Pass-1 missed the tab.
    let final_text_side =
        detect_text_tab_side(base_l.iter().map(|l| l.t.as_str())).or_else(|| {
            if used_paddle_t {
                detect_text_tab_side(l1.iter().map(|l| l.t.as_str()))
            } else {
                None
            }
        });
    let final_tab_hint = tab_det.as_ref().map(|t| t.hint.clone());
    if let Some(roi) = pending_roi {
        *last_roi = Some(CachedRoi {
            x: roi.x,
            y: roi.y,
            w: roi.w,
            h: roi.h,
            img_w: orig_img.width(),
            img_h: orig_img.height(),
            created_at: Instant::now(),
            had_tab: final_tab_hint.is_some(),
            tab_hint: final_tab_hint,
            text_tab_side: final_text_side,
        });
    } else if used_cached_roi {
        if let Some(cr) = last_roi.as_mut() {
            cr.update_tab_state(final_tab_hint, final_text_side, true);
        }
    }

    let out_passes = passes
        .into_iter()
        .map(|(name, w, h, lines)| OcrPass {
            name,
            w,
            h,
            angle: med_ang as f32,
            lines: to_public_lines(&lines),
        })
        .collect();

    Ok(OcrOutput {
        ok: true,
        engine: "paddle".to_string(),
        passes: out_passes,
        tab_hint: tab_det.as_ref().map(|t| t.hint.clone()),
        tab_conf: tab_det.map(|t| t.conf),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hdr::{prepare_ocr_image_inner, HdrStatus};
    use crate::joined_text;
    use crate::tidy::matches_terminal_words;
    use image::Rgb;

    #[test]
    fn dict_builds_exact_112_classes() {
        let dir = find_ocr_dir(None).expect("repo ocr dir should exist");
        let raw = std::fs::read_to_string(dir.join("dict.txt")).expect("read dict.txt");
        let (chars, allow) = parse_dict(&raw);
        assert_eq!(chars.len(), 112);
        assert_eq!(chars[0], "");
        assert_eq!(chars[111], " ");
        assert!(allow.is_none());
    }

    #[test]
    fn dict_over_300_classes_builds_latin_allowlist() {
        let mut lines: Vec<String> = vec!["A".into(), "¤".into(), "中".into()];
        for i in 0..310 {
            lines.push(char::from_u32(0x4E00 + i).expect("cjk char").to_string());
        }
        let (chars, allow) = parse_dict(&lines.join("\n"));
        assert!(chars.len() > 300);
        let allow = allow.expect("allow_idx expected for >300 classes");
        // Blank (0), 'A' (1), '¤' (2), and trailing space (chars.len()-1) are allowed; CJK glyphs excluded.
        assert!(allow.contains(&0));
        assert!(allow.contains(&1));
        assert!(allow.contains(&2));
        assert!(allow.contains(&(chars.len() - 1)));
        assert!(!allow.contains(&3));
    }

    #[test]
    fn find_missing_geo_flags_unpaired_scu_quantity() {
        let boxes = vec![
            DetBox {
                cx: 650.0,
                cy: 340.0,
                w: 110.0,
                h: 28.0,
                a: 0.0,
                score: 0.95,
            },
            DetBox {
                cx: 650.0,
                cy: 430.0,
                w: 110.0,
                h: 28.0,
                a: 0.0,
                score: 0.95,
            },
            DetBox {
                cx: 650.0,
                cy: 454.0,
                w: 160.0,
                h: 24.0,
                a: 0.0,
                score: 0.95,
            },
        ];
        let lines = vec![
            InternalLine {
                t: "120 SCU".to_string(),
                x: 595,
                y: 326,
                w: 110,
                h: 28,
                c: 0.96,
                idx: 0,
                a: 0.0,
            },
            InternalLine {
                t: "450 SCU".to_string(),
                x: 595,
                y: 416,
                w: 110,
                h: 28,
                c: 0.96,
                idx: 1,
                a: 0.0,
            },
            InternalLine {
                t: "¤890 / SCU".to_string(),
                x: 570,
                y: 442,
                w: 160,
                h: 24,
                c: 0.95,
                idx: 2,
                a: 0.0,
            },
        ];
        let missing = find_missing_geo(&boxes, &lines, 0.0);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].idx, 0);
    }

    #[test]
    fn downscale_caps_4k_to_2400_and_skips_1080p() {
        let hd = RgbImage::from_pixel(1920, 1080, Rgb([10, 20, 30]));
        assert!(downscale_if_needed(&hd).is_none());

        let uhd = RgbImage::from_pixel(3840, 2160, Rgb([120, 80, 40]));
        let scaled = downscale_if_needed(&uhd).expect("4K should downscale");
        assert_eq!(scaled.width(), 2400);
        assert_eq!(scaled.height(), 1350);
        let px = scaled.get_pixel(1200, 675);
        assert_eq!(*px, Rgb([120, 80, 40]));
    }

    // Minimal 5x7 uppercase/digit bitmap font for rendering realistic synthetic terminal screenshots.
    fn glyph_5x7(ch: char) -> [u8; 7] {
        match ch {
            'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
            'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
            'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
            'D' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
            'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
            'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
            'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
            'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
            'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
            'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
            'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
            'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
            'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
            'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
            'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
            'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
            'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
            'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
            'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
            'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
            'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
            '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
            '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
            '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
            '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
            '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
            '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
            '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
            '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x11, 0x0E],
            '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
            ',' => [0x00, 0x00, 0x00, 0x00, 0x06, 0x04, 0x08],
            _ => [0x00; 7],
        }
    }

    fn draw_text(img: &mut RgbImage, x0: u32, y0: u32, scale: u32, text: &str, color: [u8; 3]) {
        let mut cursor_x = x0;
        for ch in text.chars() {
            let bits = glyph_5x7(ch);
            for (row, &mask) in bits.iter().enumerate() {
                for col in 0..5u32 {
                    if (mask >> (4 - col)) & 1 != 0 {
                        for dy in 0..scale {
                            for dx in 0..scale {
                                let px = cursor_x + col * scale + dx;
                                let py = y0 + row as u32 * scale + dy;
                                if px < img.width() && py < img.height() {
                                    img.put_pixel(px, py, Rgb(color));
                                }
                            }
                        }
                    }
                }
            }
            cursor_x += 6 * scale;
        }
    }

    fn build_synthetic_terminal(buy_bright: bool) -> RgbImage {
        let mut img = RgbImage::from_pixel(1280, 720, Rgb([16, 22, 30]));
        let (buy_bg, buy_fg, sell_bg, sell_fg) = if buy_bright {
            ([40, 190, 235], [10, 15, 22], [26, 36, 48], [170, 190, 205])
        } else {
            ([26, 36, 48], [170, 190, 205], [235, 140, 40], [10, 15, 22])
        };
        for y in 70..130 {
            for x in 180..360 {
                img.put_pixel(x, y, Rgb(buy_bg));
            }
            for x in 420..600 {
                img.put_pixel(x, y, Rgb(sell_bg));
            }
        }
        draw_text(&mut img, 230, 88, 4, "BUY", buy_fg);
        draw_text(&mut img, 460, 88, 4, "SELL", sell_fg);

        draw_text(&mut img, 180, 180, 4, "SHOP INVENTORY", [235, 240, 248]);
        draw_text(&mut img, 180, 250, 4, "COMMODITIES", [220, 235, 245]);

        draw_text(&mut img, 180, 340, 4, "LARANITE", [240, 245, 250]);
        draw_text(&mut img, 620, 340, 4, "120 SCU", [235, 240, 245]);
        draw_text(&mut img, 880, 340, 4, "2750 / SCU", [245, 220, 120]);

        draw_text(&mut img, 180, 430, 4, "TITANIUM", [240, 245, 250]);
        draw_text(&mut img, 620, 430, 4, "450 SCU", [235, 240, 245]);
        draw_text(&mut img, 880, 430, 4, "890 / SCU", [245, 220, 120]);

        draw_text(&mut img, 180, 520, 4, "SCRAP", [240, 245, 250]);
        draw_text(&mut img, 620, 520, 4, "200 SCU", [235, 240, 245]);
        draw_text(&mut img, 880, 520, 4, "1450 / SCU", [245, 220, 120]);

        img
    }

    fn require_or_skip_ort(test_name: &str) -> Option<PathBuf> {
        match find_ort_dylib() {
            Some(p) => Some(p),
            None => {
                if std::env::var_os("CARGODECK_REQUIRE_LIVE_ORT").is_some() {
                    panic!(
                        "{test_name}: CARGODECK_REQUIRE_LIVE_ORT is set but ONNX Runtime library was not found"
                    );
                }
                eprintln!("skipping {test_name}: libonnxruntime not found");
                None
            }
        }
    }

    #[test]
    fn real_paddle_engine_reads_synthetic_terminal_and_unloads() {
        let Some(_dylib) = require_or_skip_ort("real_paddle_engine_reads_synthetic_terminal_and_unloads") else {
            return;
        };
        assert!(find_ocr_dir(None).is_some(), "repo ocr models must be found");

        let engine = PaddleEngine::new();
        assert!(engine.is_available());
        assert!(!engine.is_loaded());

        let img_buy = build_synthetic_terminal(true);
        let hdr = prepare_ocr_image_inner(&img_buy, false);
        assert_eq!(hdr.status, HdrStatus::Normal);
        let ocr_img = hdr.image.expect("normal image");

        let out = engine.read(&ocr_img).expect("paddle read");
        assert!(engine.is_loaded());
        assert!(out.ok);
        assert_eq!(out.engine, "paddle");
        assert!(!out.passes.is_empty());
        assert_eq!(out.passes[0].name, "paddle");

        let txt = joined_text(&out);
        assert!(
            matches_terminal_words(&txt),
            "expected terminal words in OCR output, got: {txt:?}"
        );
        assert_eq!(
            out.tab_hint.as_deref(),
            Some("SELLS"),
            "bright BUY tab should yield station SELLS hint; output={out:?}"
        );

        // Second read on same BUY frame exercises Scroll-ROI cache.
        let out2 = engine.read(&ocr_img).expect("second paddle read");
        assert!(out2.ok);
        assert_eq!(out2.tab_hint.as_deref(), Some("SELLS"));

        // Switching tab to bright SELL invalidates the ROI cache and flips station hint to BUYS.
        let img_sell = build_synthetic_terminal(false);
        let out_sell = engine.read(&img_sell).expect("tab-switch paddle read");
        assert!(out_sell.ok);
        assert_eq!(
            out_sell.tab_hint.as_deref(),
            Some("BUYS"),
            "bright SELL tab should flip hint to BUYS; output={out_sell:?}"
        );

        // Idle unload releases models cleanly and lazy reload recovers seamlessly.
        assert!(engine.maybe_unload_after(Duration::ZERO));
        assert!(!engine.is_loaded());
        let out3 = engine.read(&ocr_img).expect("reload paddle read");
        assert!(engine.is_loaded());
        assert!(out3.ok);
        assert!(out3.to_json_value().is_ok());

        // If real terminal screenshots exist in scratch, smoke-test up to 2 of them.
        let scratch_dir = Path::new(
            "/home/marcbane/.gemini/antigravity-cli/brain/bcf78fa8-14e4-487f-a29c-a73bc3a2ca32/scratch/term_imgs",
        );
        if let Ok(entries) = std::fs::read_dir(scratch_dir) {
            for entry in entries.flatten().take(2) {
                let p = entry.path();
                if let Ok(dyn_img) = image::open(&p) {
                    let rgb = dyn_img.to_rgb8();
                    let res = engine.read(&rgb).expect("scratch term img read");
                    assert!(res.ok);
                }
            }
        }
    }

    fn write_dummy_models(dir: &Path) {
        std::fs::create_dir_all(dir).expect("create model dir");
        std::fs::write(dir.join("det.onnx"), b"det").expect("write det.onnx");
        std::fs::write(dir.join("rec.onnx"), b"rec").expect("write rec.onnx");
        std::fs::write(dir.join("dict.txt"), b"A\n").expect("write dict.txt");
    }

    fn make_temp_test_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cd-ocr-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn find_ocr_dir_finds_models_in_exe_dir_first() {
        let root = make_temp_test_dir("find-ocr-dir");
        let explicit_dir = root.join("explicit");
        let env_dir = root.join("env");
        let exe_dir = root.join("install").join("bin_with_models");
        let sub_ocr = exe_dir.join("ocr");
        let parent_ocr = root.join("install").join("ocr");

        write_dummy_models(&explicit_dir);
        write_dummy_models(&env_dir);
        write_dummy_models(&exe_dir);
        write_dummy_models(&sub_ocr);
        write_dummy_models(&parent_ocr);

        // Explicit and CD_OCR_DIR overrides take precedence over exe_dir.
        assert_eq!(
            find_ocr_dir_inner(
                Some(&explicit_dir),
                Some(&env_dir),
                Some(&exe_dir),
                None,
                None,
                None
            ),
            Some(explicit_dir.clone())
        );
        assert_eq!(
            find_ocr_dir_inner(None, Some(&env_dir), Some(&exe_dir), None, None, None),
            Some(env_dir.clone())
        );

        // Finding #13: exe_dir itself is checked BEFORE exe_dir/ocr and exe_dir/../ocr.
        assert_eq!(
            find_ocr_dir_inner(None, None, Some(&exe_dir), None, None, None),
            Some(exe_dir.clone())
        );

        // Removing a model from exe_dir falls back cleanly to exe_dir/ocr, then exe_dir/../ocr.
        std::fs::remove_file(exe_dir.join("det.onnx")).expect("remove exe_dir det.onnx");
        assert_eq!(
            find_ocr_dir_inner(None, None, Some(&exe_dir), None, None, None),
            Some(sub_ocr.clone())
        );

        std::fs::remove_file(sub_ocr.join("rec.onnx")).expect("remove sub_ocr rec.onnx");
        assert_eq!(
            find_ocr_dir_inner(None, None, Some(&exe_dir), None, None, None),
            Some(exe_dir.join("..").join("ocr"))
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn detect_text_tab_side_classifies_buy_sell_and_ambiguous_lines() {
        assert_eq!(
            detect_text_tab_side(["COMMODITIES", "SHOP QUANTITY", "120 SCU"]),
            Some(true)
        );
        assert_eq!(detect_text_tab_side(["SH0P 1NVENT0RY"]), Some(true));
        assert_eq!(detect_text_tab_side(["MAX INVENTORY"]), Some(true));
        // Left-pane plural "YOUR INVENTORIES" must not make BUY tab ambiguous.
        assert_eq!(
            detect_text_tab_side(["YOUR INVENTORIES", "SHOP INVENTORY", "MAX INVENTORY"]),
            Some(true)
        );

        assert_eq!(detect_text_tab_side(["LOCAL MARKET VALUE"]), Some(false));
        assert_eq!(detect_text_tab_side(["YOUR INVENTORY", "NO DEMAND"]), Some(false));
        assert_eq!(detect_text_tab_side(["COMMODITY SHOP"]), Some(false));

        // Neither or both returns None.
        assert_eq!(detect_text_tab_side(["LARANITE", "2750 / SCU"]), None);
        assert_eq!(
            detect_text_tab_side(["SHOP INVENTORY", "LOCAL MARKET VALUE"]),
            None
        );
    }

    #[test]
    fn cached_roi_invalidates_on_visual_hint_appearance_and_text_side_flip() {
        let mk_roi = |tab_hint: Option<&str>, text_tab_side: Option<bool>| CachedRoi {
            x: 100.0,
            y: 100.0,
            w: 800.0,
            h: 500.0,
            img_w: 1920,
            img_h: 1080,
            created_at: Instant::now(),
            had_tab: tab_hint.is_some(),
            tab_hint: tab_hint.map(str::to_string),
            text_tab_side,
        };

        // Visual hint appearing (None -> Some("BUYS")) must invalidate the cache.
        let mut roi_no_tab = mk_roi(None, None);
        assert!(roi_no_tab.tab_switched(Some("BUYS"), None));
        assert!(roi_no_tab.tab_switched(Some("SELLS"), None));
        assert!(!roi_no_tab.tab_switched(None, None));

        // Visual hint disappearing or flipping must invalidate.
        let roi_sells = mk_roi(Some("SELLS"), Some(true));
        assert!(roi_sells.tab_switched(None, Some(true)));
        assert!(roi_sells.tab_switched(Some("BUYS"), Some(true)));
        assert!(!roi_sells.tab_switched(Some("SELLS"), Some(true)));
        // Normal scroll temporarily hiding text headers stays valid when visual hint is unchanged.
        assert!(!roi_sells.tab_switched(Some("SELLS"), None));

        // Text-side flip (BUY <-> SELL) must invalidate even when visual tab hint is missing or unchanged.
        assert!(roi_sells.tab_switched(Some("SELLS"), Some(false)));
        let roi_text_buy = mk_roi(None, Some(true));
        assert!(roi_text_buy.tab_switched(None, Some(false)));
        assert!(!roi_text_buy.tab_switched(None, Some(true)));
        let roi_text_sell = mk_roi(None, Some(false));
        assert!(roi_text_sell.tab_switched(None, Some(true)));

        // Post-paddle-t update records native visual + text tab metadata cleanly.
        roi_no_tab.update_tab_state(Some("SELLS".to_string()), Some(true), false);
        assert!(roi_no_tab.had_tab);
        assert_eq!(roi_no_tab.tab_hint.as_deref(), Some("SELLS"));
        assert_eq!(roi_no_tab.text_tab_side, Some(true));
        assert!(roi_no_tab.tab_switched(Some("BUYS"), Some(false)));
    }

    #[test]
    fn extract_embedded_ort_caches_and_auto_heals_corrupt_file() {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use sha2::{Digest, Sha256};
        use std::io::Write;

        let root = make_temp_test_dir("embed-ort");
        let dest_dir = root.join("rt").join("v2");
        let payload = b"MZ-synthetic-onnxruntime-1.20.1-payload".repeat(256);
        let expected_sha = hex::encode(Sha256::digest(&payload));

        let mut enc = GzEncoder::new(Vec::new(), Compression::best());
        enc.write_all(&payload).expect("compress payload");
        let gz = enc.finish().expect("finish gzip");

        // Fresh extraction writes exact bytes.
        let extracted = extract_embedded_ort_to(&dest_dir, EMBED_ORT_FILENAME, &gz, &expected_sha)
            .expect("fresh extraction");
        assert_eq!(extracted, dest_dir.join(EMBED_ORT_FILENAME));
        assert_eq!(std::fs::read(&extracted).expect("read extracted"), payload);

        // Cache hit reuses verified file without re-decompressing.
        let cached = extract_embedded_ort_to(
            &dest_dir,
            EMBED_ORT_FILENAME,
            b"invalid-gzip-should-not-be-read",
            &expected_sha,
        )
        .expect("cache hit");
        assert_eq!(cached, extracted);

        // Corrupt/truncated cached file is detected via SHA-256 and atomically auto-healed.
        std::fs::write(&extracted, b"corrupt-partial-dll").expect("corrupt cached file");
        let healed = extract_embedded_ort_to(&dest_dir, EMBED_ORT_FILENAME, &gz, &expected_sha)
            .expect("auto-heal corrupt cache");
        assert_eq!(healed, extracted);
        assert_eq!(std::fs::read(&healed).expect("read healed"), payload);

        // SHA-256 mismatch on decompressed stream fails and leaves no leftover .tmp files.
        let bad_dir = root.join("bad-hash");
        let wrong_sha = "0".repeat(64);
        let err = extract_embedded_ort_to(&bad_dir, EMBED_ORT_FILENAME, &gz, &wrong_sha);
        assert!(err.is_err());
        let leftover: Vec<_> = std::fs::read_dir(&bad_dir)
            .expect("read bad_dir")
            .flatten()
            .collect();
        assert!(leftover.is_empty(), "expected no leftover tmp files: {leftover:?}");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(feature = "embed-models")]
    #[test]
    fn embedded_models_load_from_memory_and_run_ocr() {
        assert!(!EMBED_DET.is_empty());
        assert!(!EMBED_REC.is_empty());
        let (chars, allow) = parse_dict(EMBED_DICT);
        assert_eq!(chars.len(), 112);
        assert_eq!(chars[0], "");
        assert_eq!(chars[111], " ");
        assert!(allow.is_none());

        let Some(dylib) = require_or_skip_ort("embedded_models_load_from_memory_and_run_ocr") else {
            return;
        };
        let env = init_ort_env(&dylib).expect("init ORT env");
        let mut models = load_models_from_embedded(&env).expect("load embedded models from memory");
        let mut last_roi = None;
        let img = build_synthetic_terminal(true);
        let out = read_core(&mut models, &mut last_roi, &img).expect("run OCR on embedded models");
        assert!(out.ok);
        assert!(!out.passes.is_empty());
        let txt = joined_text(&out);
        assert!(
            matches_terminal_words(&txt),
            "expected terminal words from embedded OCR, got: {txt:?}"
        );
        assert_eq!(out.tab_hint.as_deref(), Some("SELLS"));
    }

    #[cfg(feature = "embed-models")]
    #[test]
    fn corrupt_disk_models_fall_back_to_embedded() {
        let Some(_dylib) = require_or_skip_ort("corrupt_disk_models_fall_back_to_embedded") else {
            return;
        };
        let corrupt_dir = make_temp_test_dir("corrupt-disk-fallback");
        write_dummy_models(&corrupt_dir);

        let engine = PaddleEngine::with_paths(Some(corrupt_dir.clone()), None);
        engine
            .warm_up()
            .expect("corrupt disk models should fall back to embedded models");
        assert!(engine.is_loaded());

        let _ = std::fs::remove_dir_all(&corrupt_dir);
    }

    #[test]
    fn downscale_guards_zero_dimension_images() {
        let zero_w = RgbImage::new(0, 3000);
        let zero_h = RgbImage::new(3000, 0);
        assert!(downscale_if_needed(&zero_w).is_none());
        assert!(downscale_if_needed(&zero_h).is_none());
    }

    #[test]
    fn extract_embedded_ort_falls_back_when_primary_unwritable() {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use sha2::{Digest, Sha256};
        use std::io::Write;

        let root = make_temp_test_dir("embed-ort-fallback");
        let blocker_file = root.join("not-a-dir");
        std::fs::write(&blocker_file, b"file").expect("write blocker file");
        let primary = blocker_file.join("rt").join("v2");
        let fallback = root.join("fallback-rt").join("v2");

        let payload = b"MZ-fallback-ort-payload".repeat(64);
        let expected_sha = hex::encode(Sha256::digest(&payload));
        let mut enc = GzEncoder::new(Vec::new(), Compression::best());
        enc.write_all(&payload).expect("compress payload");
        let gz = enc.finish().expect("finish gzip");

        let extracted = extract_embedded_ort_with_fallback(
            Some(primary),
            fallback.clone(),
            EMBED_ORT_FILENAME,
            &gz,
            &expected_sha,
        )
        .expect("fallback extraction");
        assert_eq!(extracted, fallback.join(EMBED_ORT_FILENAME));
        assert_eq!(std::fs::read(&extracted).expect("read fallback"), payload);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(not(windows))]
    #[test]
    fn linux_so_and_python_version_sorting_uses_numeric_tuples() {
        assert!(parse_version_tuple("1.26.0") > parse_version_tuple("1.9.0"));
        assert!(parse_version_tuple("python3.15") > parse_version_tuple("python3.9"));

        let dir = make_temp_test_dir("so-version-sort");
        std::fs::write(dir.join("libonnxruntime.so.1.9.0"), b"old").expect("write 1.9.0");
        std::fs::write(dir.join("libonnxruntime.so.1.26.0"), b"new").expect("write 1.26.0");
        std::fs::write(dir.join("libonnxruntime.so.1.20.1"), b"mid").expect("write 1.20.1");

        let ordered = find_so_in_dir(&dir);
        let names: Vec<String> = ordered
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        assert_eq!(
            names,
            vec![
                "libonnxruntime.so.1.26.0",
                "libonnxruntime.so.1.20.1",
                "libonnxruntime.so.1.9.0",
            ]
        );

        std::fs::write(dir.join("libonnxruntime.so"), b"exact").expect("write exact");
        let ordered_exact = find_so_in_dir(&dir);
        assert_eq!(
            ordered_exact[0].file_name().and_then(|n| n.to_str()),
            Some("libonnxruntime.so")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn availability_error_surfaces_load_error() {
        let engine = PaddleEngine::new();
        {
            let mut guard = engine.last_error.lock().expect("lock last_error");
            *guard = Some("synthetic init failure".to_string());
        }
        assert!(!engine.is_available());
        assert_eq!(
            engine.availability_error().as_deref(),
            Some("synthetic init failure")
        );
    }

    #[test]
    fn status_and_roi_clear_do_not_block_while_engine_state_is_locked() {
        let engine = PaddleEngine::new();
        let _state_guard = engine.state.lock().expect("lock state");
        // All of these must return immediately without trying to lock `self.state`.
        assert!(!engine.is_loaded());
        assert!(engine.load_error().is_none());
        engine.clear_roi_cache();
        assert_eq!(engine.roi_gen.load(Ordering::Acquire), 1);
    }

    #[test]
    fn redact_user_path_scrubs_env_and_fallback_user_directories() {
        let envs = [
            (r"C:\Users\Alice\AppData\Local", "%LOCALAPPDATA%", true),
            (r"C:\Users\Alice\AppData\Local\Temp", "%TEMP%", true),
            (r"C:\Users\Alice", "%USERPROFILE%", true),
            ("/home/alice", "$HOME", false),
        ];
        assert_eq!(
            redact_user_path_str(
                r"c:\users\alice\AppData\Local\CargoDeck\rt\v2\onnxruntime.dll",
                &envs
            ),
            r"%LOCALAPPDATA%\CargoDeck\rt\v2\onnxruntime.dll"
        );
        assert_eq!(
            redact_user_path_str(
                r"\\?\C:\Users\Alice\AppData\Local\Temp\CargoDeck\rt\v2\onnxruntime.dll",
                &envs
            ),
            r"%TEMP%\CargoDeck\rt\v2\onnxruntime.dll"
        );
        assert_eq!(
            redact_user_path_str(r"C:\Users\Alice\ocr\det.onnx", &envs),
            r"%USERPROFILE%\ocr\det.onnx"
        );
        assert_eq!(
            redact_user_path_str(r"C:\Users\Bob\ocr\det.onnx", &envs),
            r"C:\Users\<user>\ocr\det.onnx"
        );
        assert_eq!(
            redact_user_path_str("/home/alice/.local/share/cargodeck/det.onnx", &envs),
            "$HOME/.local/share/cargodeck/det.onnx"
        );
        assert_eq!(
            redact_user_path_str("/home/bob/ocr/det.onnx", &envs),
            "/home/<user>/ocr/det.onnx"
        );
        assert_eq!(
            redact_user_path_str("/Users/carol/ocr/det.onnx", &envs),
            "/Users/<user>/ocr/det.onnx"
        );
        assert_eq!(
            redact_user_path_str("onnxruntime-1.20.1.dll", &envs),
            "onnxruntime-1.20.1.dll"
        );
    }

    #[test]
    fn find_missing_geo_matches_tilted_price_in_rotated_frame() {
        let ang: f64 = 0.35;
        let (sa, ca) = ang.sin_cos();
        let qty_box = DetBox {
            cx: 400.0,
            cy: 300.0,
            w: 80.0,
            h: 22.0,
            a: ang,
            score: 0.95,
        };
        let dy = qty_box.h * 0.88;
        let pw = (qty_box.w * 1.45).max(qty_box.h * 5.2);
        let su = (qty_box.w - pw) * 0.5;
        let gx = qty_box.cx + su * ca - dy * sa;
        let gy = qty_box.cy + su * sa + dy * ca;
        // Shift along the rotated text axis by 0.65 * pw (inside rotated pw * 0.75, but dv = 0;
        // axis-aligned dy would be 0.65 * pw * sin(0.35) > qty_box.h, failing the old check).
        let px = gx + (pw * 0.65) * ca;
        let py = gy + (pw * 0.65) * sa;
        let price_box = DetBox {
            cx: px,
            cy: py,
            w: 110.0,
            h: 22.0,
            a: ang,
            score: 0.95,
        };
        let boxes = vec![qty_box, price_box];
        let lines = vec![
            InternalLine {
                t: "120 SCU".to_string(),
                x: (qty_box.cx - qty_box.w * 0.5).round() as i32,
                y: (qty_box.cy - qty_box.h * 0.5).round() as i32,
                w: qty_box.w.round() as i32,
                h: qty_box.h.round() as i32,
                c: 0.96,
                idx: 0,
                a: ang,
            },
            InternalLine {
                t: "¤1250 / SCU".to_string(),
                x: (price_box.cx - price_box.w * 0.5).round() as i32,
                y: (price_box.cy - price_box.h * 0.5).round() as i32,
                w: price_box.w.round() as i32,
                h: price_box.h.round() as i32,
                c: 0.96,
                idx: 1,
                a: ang,
            },
        ];
        assert!(find_missing_geo(&boxes, &lines, ang).is_empty());
    }

    #[test]
    fn try_unload_is_non_blocking_when_locked_and_clears_state_when_free() {
        let engine = PaddleEngine::new();
        {
            let mut guard = engine.state.lock().expect("lock state");
            guard.last_roi = Some(CachedRoi {
                x: 0.0,
                y: 0.0,
                w: 100.0,
                h: 100.0,
                img_w: 1920,
                img_h: 1080,
                created_at: Instant::now(),
                had_tab: false,
                tab_hint: None,
                text_tab_side: None,
            });
            // While the state mutex is held, try_unload must return false immediately.
            assert!(!engine.try_unload());
            assert!(guard.last_roi.is_some());
        }

        // Once unlocked, try_unload succeeds and clears cached ROI/session state.
        assert!(engine.try_unload());
        assert!(engine.state.lock().expect("lock state").last_roi.is_none());
    }

    #[test]
    fn win_dlopen_retry_and_error_126_hint_behave_as_expected() {
        let mut attempts = 0usize;
        let mut recorded_delays = Vec::new();
        let ok_res: Result<&str, &str> = retry_on_transient(
            WIN_DLOPEN_BACKOFF_MS,
            || {
                attempts += 1;
                if attempts < 3 {
                    Err("transient dlopen")
                } else {
                    Ok("loaded")
                }
            },
            |e| e.contains("transient"),
            |_attempt, delay_ms, _err| recorded_delays.push(delay_ms),
        );
        assert_eq!(ok_res, Ok("loaded"));
        assert_eq!(attempts, 3);
        assert_eq!(recorded_delays, vec![100, 200]);

        // Permanent errors must fail immediately without retrying.
        let mut perm_attempts = 0usize;
        let perm_res: Result<(), &str> = retry_on_transient(
            WIN_DLOPEN_BACKOFF_MS,
            || {
                perm_attempts += 1;
                Err("bad version")
            },
            |e| e.contains("transient"),
            |_, _, _| panic!("must not retry permanent errors"),
        );
        assert_eq!(perm_res, Err("bad version"));
        assert_eq!(perm_attempts, 1);

        // Exhausting all transient retries consumes the full [100, 200, 400, 800] schedule.
        let mut exhaust_delays = Vec::new();
        let exhaust_res: Result<(), &str> = retry_on_transient(
            WIN_DLOPEN_BACKOFF_MS,
            || Err("transient av lock"),
            |_| true,
            |_, delay_ms, _| exhaust_delays.push(delay_ms),
        );
        assert_eq!(exhaust_res, Err("transient av lock"));
        assert_eq!(exhaust_delays, vec![100, 200, 400, 800]);

        // Win32 error 126 diagnostic hint triggers on 126 / module-not-found, not 1260 or other errors.
        let p = Path::new("onnxruntime-1.20.1.dll");
        for sample in [
            "LoadLibraryExW failed: The specified module could not be found. (os error 126)",
            "LoadLibraryExW failed: Das angegebene Modul wurde nicht gefunden. (os error 126)",
            "Win32 error 126 while loading DLL",
            "The specified module could not be found",
        ] {
            let formatted = format_win_ort_init_error(p, sample);
            assert!(
                formatted.contains("Microsoft Visual C++ 2015-2022 Redistributable (x64)"),
                "expected VC++ redist hint for {sample:?}, got: {formatted:?}"
            );
        }
        for other in [
            "LoadLibraryExW failed: Access is denied. (os error 5)",
            "LoadLibraryExW failed: Blocked by group policy. (os error 1260)",
        ] {
            let formatted = format_win_ort_init_error(p, other);
            assert!(
                !formatted.contains("Visual C++"),
                "did not expect VC++ redist hint for {other:?}, got: {formatted:?}"
            );
        }
    }

    #[test]
    fn extract_embedded_ort_cleans_up_obsolete_sibling_dlls() {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use sha2::{Digest, Sha256};
        use std::io::Write;

        let root = make_temp_test_dir("embed-ort-cleanup");
        let dest_dir = root.join("rt").join("v2");
        std::fs::create_dir_all(&dest_dir).expect("create dest_dir");

        let obsolete_a = dest_dir.join("onnxruntime-1.19.0-aaaa1111.dll");
        let obsolete_b = dest_dir.join("onnxruntime-1.20.1-oldhash.dll");
        let unrelated = dest_dir.join("keep-other.dll");
        let inflight_tmp = dest_dir.join("onnxruntime-1.20.1-xyz.dll.tmp.99.0");
        std::fs::write(&obsolete_a, b"old-a").expect("write obsolete_a");
        std::fs::write(&obsolete_b, b"old-b").expect("write obsolete_b");
        std::fs::write(&unrelated, b"other").expect("write unrelated");
        std::fs::write(&inflight_tmp, b"tmp").expect("write inflight_tmp");

        let payload = b"MZ-current-ort-payload".repeat(64);
        let expected_sha = hex::encode(Sha256::digest(&payload));
        let mut enc = GzEncoder::new(Vec::new(), Compression::best());
        enc.write_all(&payload).expect("compress payload");
        let gz = enc.finish().expect("finish gzip");

        let extracted = extract_embedded_ort_to(&dest_dir, EMBED_ORT_FILENAME, &gz, &expected_sha)
            .expect("extract current dll");
        assert!(extracted.is_file());
        assert!(!obsolete_a.exists(), "obsolete sibling DLL a must be removed");
        assert!(!obsolete_b.exists(), "obsolete sibling DLL b must be removed");
        assert!(unrelated.is_file(), "non-onnxruntime DLL must be kept");
        assert!(inflight_tmp.is_file(), "in-flight .tmp file must be kept");

        // Cache hit path also cleans up any newly discovered obsolete sibling DLL.
        let obsolete_c = dest_dir.join("onnxruntime-1.18.0-stale.dll");
        std::fs::write(&obsolete_c, b"old-c").expect("write obsolete_c");
        let cached = extract_embedded_ort_to(&dest_dir, EMBED_ORT_FILENAME, b"ignored", &expected_sha)
            .expect("cache hit");
        assert_eq!(cached, extracted);
        assert!(!obsolete_c.exists(), "obsolete sibling DLL c must be removed on cache hit");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn init_embedded_ort_falls_back_to_temp_on_load_failure_and_propagates_io_error() {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use sha2::{Digest, Sha256};
        use std::io::Write;

        let root = make_temp_test_dir("embed-ort-init-fallback");
        let primary = root.join("localappdata").join("CargoDeck").join("rt").join("v2");
        let fallback = root.join("temp").join("CargoDeck").join("rt").join("v2");

        let payload = b"MZ-init-fallback-payload".repeat(64);
        let expected_sha = hex::encode(Sha256::digest(&payload));
        let mut enc = GzEncoder::new(Vec::new(), Compression::best());
        enc.write_all(&payload).expect("compress payload");
        let gz = enc.finish().expect("finish gzip");

        // Primary extracts cleanly, but init fails there -> must extract to fallback and init there!
        let mut tried = Vec::new();
        let (tag, loaded_path) = init_embedded_ort_with_fallback(
            Some(primary.clone()),
            fallback.clone(),
            EMBED_ORT_FILENAME,
            &gz,
            &expected_sha,
            |p| {
                tried.push(p.to_path_buf());
                if p.starts_with(&primary) {
                    Err(OcrError::OrtInit("primary blocked by AV".to_string()))
                } else {
                    Ok("loaded-from-temp")
                }
            },
        )
        .expect("fallback init should succeed");
        assert_eq!(tag, "loaded-from-temp");
        assert_eq!(loaded_path, fallback.join(EMBED_ORT_FILENAME));
        assert_eq!(
            tried,
            vec![
                primary.join(EMBED_ORT_FILENAME),
                fallback.join(EMBED_ORT_FILENAME),
            ]
        );
        assert!(loaded_path.is_file());

        // When both primary and fallback fail extraction, the real OcrError::Io is propagated.
        let blocker = root.join("blocker-file");
        std::fs::write(&blocker, b"not-a-dir").expect("write blocker");
        let bad_primary = blocker.join("p");
        let bad_fallback = blocker.join("f");
        let err = init_embedded_ort_with_fallback::<(), _>(
            Some(bad_primary),
            bad_fallback,
            EMBED_ORT_FILENAME,
            &gz,
            &expected_sha,
            |_| Ok(()),
        )
        .expect_err("unwritable primary and fallback must fail");
        assert!(
            matches!(err, OcrError::Io(_)),
            "expected real OcrError::Io propagation, got: {err:?}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn win_non_embed_ort_selection_skips_localappdata_for_msix_and_packaged_exe_dir() {
        let root = make_temp_test_dir("win-non-embed-select");
        let exe_dll = root.join("exe").join("onnxruntime.dll");
        let cached_dll = root.join("localappdata").join("onnxruntime.dll");
        std::fs::create_dir_all(exe_dll.parent().unwrap()).expect("create exe dir");
        std::fs::create_dir_all(cached_dll.parent().unwrap()).expect("create cache dir");
        std::fs::write(&exe_dll, b"exe").expect("write exe dll");
        std::fs::write(&cached_dll, b"cached").expect("write cached dll");

        // MSIX with exe-dir DLL: only exe-dir DLL returned, never cached %LOCALAPPDATA%.
        assert_eq!(
            select_win_non_embed_ort_candidates(
                None,
                vec![exe_dll.clone()],
                vec![cached_dll.clone()],
                true,
            ),
            vec![exe_dll.clone()]
        );

        // MSIX without exe-dir DLL: still never falls back to unverified %LOCALAPPDATA%.
        assert!(select_win_non_embed_ort_candidates(
            None,
            Vec::new(),
            vec![cached_dll.clone()],
            true,
        )
        .is_empty());

        // Unpackaged build with exe-dir DLL: strictly prefers exe-dir DLL and skips %LOCALAPPDATA%.
        assert_eq!(
            select_win_non_embed_ort_candidates(
                None,
                vec![exe_dll.clone()],
                vec![cached_dll.clone()],
                false,
            ),
            vec![exe_dll.clone()]
        );

        // Unpackaged build without exe-dir DLL: allows cached %LOCALAPPDATA% fallback.
        assert_eq!(
            select_win_non_embed_ort_candidates(
                None,
                Vec::new(),
                vec![cached_dll.clone()],
                false,
            ),
            vec![cached_dll.clone()]
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
