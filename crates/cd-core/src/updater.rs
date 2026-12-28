use flate2::read::GzDecoder;
use once_cell::sync::Lazy;
use regex::Regex;
use reqwest::header::LOCATION;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;
use subtle::ConstantTimeEq;

pub const GITHUB_REPO: &str = "baneuncutted/cargodeck-price-capture";
pub const MAX_DOWNLOAD_BYTES: usize = 250 * 1024 * 1024;
pub const MAX_REDIRECT_HOPS: usize = 6;

const MAX_META_BYTES: usize = 2 * 1024 * 1024;
const MAX_EXTRACTED_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 2048;
const APP_DIR_NAME: &str = "cargodeck-scanner";
const LINUX_APP_ID: &str = "io.github.baneuncutted.CargoDeckScanner";

static RE_CLEAN_VER: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(\d+\.\d+(?:\.\d+){0,2})").expect("valid static regex"));
static RE_VER_TUPLE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(\d+)\.(\d+)(?:\.(\d+))?(?:\.(\d+))?").expect("valid static regex")
});
static RE_SEC_DE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^#{1,3}\s*(?:deutsch|german|de)\b").expect("valid static regex"));
static RE_SEC_EN: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^#{1,3}\s*(?:english|englisch|en)\b").expect("valid static regex")
});
static RE_SEC_FR: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^#{1,3}\s*(?:fran[cç]ais|french|fr)\b").expect("valid static regex")
});
static RE_ANY_HDR: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^#{1,3}\s+\S").expect("valid static regex"));
static RE_SKIP_TECH: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(?:\b(?:sha256|checksum|download)\b|\.exe\b|\.tar\.gz\b)")
        .expect("valid static regex")
});
static RE_BULLET: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[-*•]\s+").expect("valid static regex"));
static RE_BOLD: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\*\*(.+?)\*\*").expect("valid static regex"));
static RE_CODE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"`(.+?)`").expect("valid static regex"));
static RE_SHA256_TOKEN: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\b([0-9a-fA-F]{64})\b").expect("valid static regex"));
static RE_SHA256_BARE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[0-9a-fA-F]{64}$").expect("valid static regex"));

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: String,
    pub body: String,
    pub notes: BTreeMap<String, Vec<String>>,
    pub asset: ReleaseAsset,
    pub sha_url: String,
}

/// Detects Microsoft Store / MSIX package identity so self-update is cleanly disabled.
#[cfg(windows)]
pub fn is_msix_packaged() -> bool {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
    use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;

    let mut len: u32 = 0;
    // SAFETY: Passing a valid length out-pointer and null buffer only queries required size.
    let err = unsafe { GetCurrentPackageFullName(&mut len, PWSTR::null()) };
    err == ERROR_INSUFFICIENT_BUFFER || (err == ERROR_SUCCESS && len > 0)
}

#[cfg(not(windows))]
pub fn is_msix_packaged() -> bool {
    false
}

/// Strict HTTPS allowlist for release metadata and binary downloads.
/// GitHub CDN hosts are only permitted on redirects (`allow_cdn = true`).
pub fn is_trusted_url(url: &str, allow_cdn: bool) -> bool {
    let raw = url.trim();
    if raw.is_empty() {
        return false;
    }

    // Reject any raw userinfo marker (including empty `https://@host`) in authority.
    let after_scheme = match raw
        .get(..8)
        .filter(|s| s.eq_ignore_ascii_case("https://"))
    {
        Some(_) => &raw[8..],
        None => return false,
    };
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    if after_scheme[..authority_end].contains('@') {
        return false;
    }

    let Ok(parsed) = Url::parse(raw) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    // Reject non-default ports (Url::port() returns None for implicit or explicit :443).
    if parsed.port().is_some() {
        return false;
    }

    let Some(host_raw) = parsed.host_str() else {
        return false;
    };
    let host = host_raw.to_ascii_lowercase();
    let path = parsed.path().to_ascii_lowercase();

    if host == "sccargodeck.com" || host == "www.sccargodeck.com" {
        return true;
    }

    let repo = GITHUB_REPO.to_ascii_lowercase();
    if host == "github.com" {
        if has_encoded_traversal(&path) {
            return false;
        }
        return path.starts_with(&format!("/{repo}/releases/download/"));
    }

    if host == "api.github.com" {
        if has_encoded_traversal(&path) {
            return false;
        }
        return path.starts_with(&format!("/repos/{repo}/releases/"));
    }

    allow_cdn
        && (host == "objects.githubusercontent.com"
            || host == "release-assets.githubusercontent.com")
}

fn has_encoded_traversal(lower_path: &str) -> bool {
    lower_path.contains("%2e")
        || lower_path.contains("%2f")
        || lower_path.contains("%5c")
        || lower_path.contains('\\')
        || lower_path.contains("..")
}

pub fn clean_ver(s: &str) -> String {
    RE_CLEAN_VER
        .captures(s)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .unwrap_or_default()
}

fn ver_tuple(raw: &str) -> (u32, u32, u32, u32) {
    let Some(caps) = RE_VER_TUPLE.captures(raw) else {
        return (0, 0, 0, 0);
    };
    let part = |idx: usize| -> u32 {
        caps.get(idx)
            .and_then(|m| m.as_str().parse::<u32>().ok())
            .unwrap_or(0)
    };
    (part(1), part(2), part(3), part(4))
}

pub fn ver_gt(a: &str, b: &str) -> bool {
    ver_tuple(a) > ver_tuple(b)
}

pub fn parse_release_notes_for_lang(body: &str, lang: &str) -> Vec<String> {
    let mut picked = Vec::new();
    if body.trim().is_empty() {
        return picked;
    }

    let normalized = body.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let has_lang_secs = lines.iter().any(|l| {
        let s = l.trim();
        RE_SEC_DE.is_match(s) || RE_SEC_EN.is_match(s) || RE_SEC_FR.is_match(s)
    });

    let want: &Regex = match lang {
        "de" => &RE_SEC_DE,
        "fr" => &RE_SEC_FR,
        _ => &RE_SEC_EN,
    };

    let mut in_sec = false;
    for raw in lines {
        let s = raw.trim();
        if has_lang_secs {
            if want.is_match(s) {
                in_sec = true;
                continue;
            }
            if RE_ANY_HDR.is_match(s) {
                in_sec = false;
                continue;
            }
            if !in_sec {
                continue;
            }
        }

        if s.is_empty() || s.starts_with('#') || s.starts_with("```") || s.starts_with("---") {
            continue;
        }
        if RE_SKIP_TECH.is_match(s) {
            continue;
        }

        let is_bullet = RE_BULLET.is_match(s);
        let stripped = RE_BULLET.replace(s, "");
        let no_bold = RE_BOLD.replace_all(&stripped, "$1");
        let cleaned = RE_CODE.replace_all(&no_bold, "$1");
        let cleaned = cleaned.trim();

        if cleaned.chars().count() < 4 {
            continue;
        }
        if is_bullet || has_lang_secs {
            let truncated: String = cleaned.chars().take(140).collect();
            picked.push(truncated);
            if picked.len() >= 5 {
                break;
            }
        }
    }

    picked
}

pub fn parse_release_notes(body: &str) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    for lang in ["de", "en", "fr"] {
        let bullets = parse_release_notes_for_lang(body, lang);
        if !bullets.is_empty() {
            out.insert(lang.to_string(), bullets);
        }
    }
    out
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

/// Constant-time SHA-256 verification against an expected 64-character hex digest.
pub fn verify_sha256(bytes: &[u8], expected_hex: &str) -> bool {
    let Ok(expected) = hex::decode(expected_hex.trim()) else {
        return false;
    };
    if expected.len() != 32 {
        return false;
    }
    let actual = Sha256::digest(bytes);
    bool::from(actual.as_slice().ct_eq(expected.as_slice()))
}

/// Extracts the expected lowercase SHA-256 hex digest matching `asset_name`.
/// Falls back to a bare digest ONLY when the file contains exactly one line with 64 hex chars.
pub fn extract_expected_sha256(text: &str, asset_name: &str) -> Option<String> {
    let clean_text = text.trim_start_matches('\u{feff}');
    if clean_text.trim().is_empty() {
        return None;
    }

    let base_name = asset_name
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim();

    let fn_rx = if !base_name.is_empty() {
        Regex::new(&format!(
            r#"(?i)(?:^|[\s*/\\("']){}(?:[\s):,"']|$)"#,
            regex::escape(base_name)
        ))
        .ok()
    } else {
        None
    };

    let mut hash_count = 0usize;
    let mut single_hash: Option<String> = None;
    let mut single_line: Option<String> = None;

    for raw_line in clean_text.replace("\r\n", "\n").split('\n') {
        let line = raw_line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() {
            continue;
        }
        let Some(caps) = RE_SHA256_TOKEN.captures(line) else {
            continue;
        };
        let Some(m) = caps.get(1) else {
            continue;
        };
        let hash = m.as_str().to_ascii_lowercase();
        hash_count += 1;
        single_hash = Some(hash.clone());
        single_line = Some(line.to_string());

        if let Some(ref rx) = fn_rx {
            if rx.is_match(line) {
                return Some(hash);
            }
        }
    }

    if hash_count == 1 {
        if let (Some(h), Some(line)) = (single_hash, single_line) {
            if RE_SHA256_BARE.is_match(&line) {
                return Some(h);
            }
        }
    }

    None
}

fn build_no_redirect_client() -> Result<reqwest::Client, String> {
    // Dedicated client with auto-redirect disabled so every redirect hop is explicitly
    // validated against `is_trusted_url(_, true)` regardless of how a caller built `client`.
    reqwest::Client::builder()
        .use_rustls_tls()
        .gzip(true)
        .deflate(true)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(format!("CargoDeckPriceCapture/{}", crate::APP_VERSION))
        .connect_timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| format!("Failed to construct updater HTTP client: {}", e.without_url()))
}

fn validate_redirect_hop(url: &str, hop: usize) -> Result<(), String> {
    if hop >= MAX_REDIRECT_HOPS {
        return Err("Too many redirects".to_string());
    }
    if !is_trusted_url(url, hop > 0) {
        return Err(if hop == 0 {
            "Untrusted download URL".to_string()
        } else {
            "Untrusted redirect URL".to_string()
        });
    }
    Ok(())
}

async fn get_trusted(
    http: &reqwest::Client,
    initial_url: &str,
    timeout: Duration,
    accept_json: bool,
) -> Result<reqwest::Response, String> {
    let mut cur = initial_url.trim().to_string();

    for hop in 0..MAX_REDIRECT_HOPS {
        validate_redirect_hop(&cur, hop)?;

        let mut req = http.get(&cur).timeout(timeout);
        if accept_json {
            req = req.header("Accept", "application/json");
        }
        let resp = req
            .send()
            .await
            .map_err(|e| format!("HTTP request failed: {}", e.without_url()))?;

        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| "Redirect missing Location header".to_string())?;
            let base = Url::parse(&cur).map_err(|_| "Invalid current URL".to_string())?;
            let next = base
                .join(loc)
                .map_err(|_| "Invalid redirect Location URL".to_string())?;
            cur = next.to_string();
            continue;
        }

        return Ok(resp);
    }

    Err("Too many redirects".to_string())
}

async fn read_bounded_bytes(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    if let Some(cl) = resp.content_length() {
        if cl > max_bytes as u64 {
            return Err(format!("Response exceeds {max_bytes} byte safety cap"));
        }
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Download read failed: {}", e.without_url()))?
    {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!("Download exceeded {max_bytes} byte safety cap"));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn select_os_assets(
    assets: &[ReleaseAsset],
    is_windows: bool,
) -> Result<(ReleaseAsset, String), String> {
    if is_windows {
        let exe = assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case("CargoDeckPriceCapture.exe"))
            .or_else(|| {
                assets
                    .iter()
                    .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
            })
            .cloned()
            .ok_or_else(|| "Windows executable not found in release".to_string())?;

        let exact_sha = format!("{}.sha256", exe.name.to_ascii_lowercase());
        let exact_sha_txt = format!("{exact_sha}.txt");
        let sha = assets
            .iter()
            .find(|a| {
                let low = a.name.to_ascii_lowercase();
                low == exact_sha || low == exact_sha_txt
            })
            .or_else(|| {
                assets.iter().find(|a| {
                    let low = a.name.to_ascii_lowercase();
                    matches!(low.as_str(), "sha256.txt" | "sha256sums" | "sha256sums.txt")
                })
            })
            .or_else(|| {
                assets.iter().find(|a| {
                    let low = a.name.to_ascii_lowercase();
                    low.contains("sha256")
                        && !low.contains("linux")
                        && !low.contains(".zip")
                        && !low.contains(".tar.gz")
                })
            })
            .cloned()
            .ok_or_else(|| "SHA-256 checksum missing in release".to_string())?;

        Ok((exe, sha.url))
    } else {
        let tgz = assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case("CargoDeckPriceCapture-linux.tar.gz"))
            .or_else(|| {
                assets
                    .iter()
                    .find(|a| a.name.to_ascii_lowercase().ends_with(".tar.gz"))
            })
            .cloned()
            .ok_or_else(|| "Linux package not found in release".to_string())?;

        let exact_sha = format!("{}.sha256", tgz.name.to_ascii_lowercase());
        let exact_sha_txt = format!("{exact_sha}.txt");
        let has_exe = assets
            .iter()
            .any(|a| a.name.to_ascii_lowercase().ends_with(".exe"));

        // Never fall back to Windows' `SHA256.txt` in mixed releases while Linux checksum upload is still in flight.
        let sha = assets
            .iter()
            .find(|a| {
                let low = a.name.to_ascii_lowercase();
                low == exact_sha || low == exact_sha_txt
            })
            .or_else(|| {
                assets.iter().find(|a| {
                    let low = a.name.to_ascii_lowercase();
                    low.contains("sha256")
                        && low.contains("linux")
                        && !low.contains(".exe")
                        && !low.contains(".zip")
                })
            })
            .or_else(|| {
                assets.iter().find(|a| {
                    let low = a.name.to_ascii_lowercase();
                    (low == "sha256sums" || low == "sha256sums.txt")
                        && !low.contains(".exe")
                        && !low.contains(".zip")
                })
            })
            .or_else(|| {
                if has_exe {
                    None
                } else {
                    assets.iter().find(|a| {
                        let low = a.name.to_ascii_lowercase();
                        low.contains("sha256")
                            && !low.contains("win")
                            && !low.contains(".exe")
                            && !low.contains(".zip")
                    })
                }
            })
            .cloned()
            .ok_or_else(|| "SHA-256 checksum missing in release".to_string())?;

        Ok((tgz, sha.url))
    }
}

fn parse_release_payload(
    json_text: &str,
    is_github: bool,
    is_windows: bool,
) -> Result<ReleaseInfo, String> {
    let root: Value =
        serde_json::from_str(json_text).map_err(|e| format!("Invalid release JSON: {e}"))?;

    let tag_key = if is_github { "tag_name" } else { "tag" };
    let tag_raw = root
        .get(tag_key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let version = clean_ver(tag_raw);
    if version.is_empty() {
        return Err("Release version missing".to_string());
    }
    let tag = if tag_raw.is_empty() {
        format!("V{version}")
    } else {
        tag_raw.to_string()
    };

    let body = root
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let url_key = if is_github {
        "browser_download_url"
    } else {
        "url"
    };
    let mut assets = Vec::new();
    if let Some(arr) = root.get("assets").and_then(Value::as_array) {
        for item in arr {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let url = item
                .get(url_key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let size = item.get("size").and_then(Value::as_u64).unwrap_or(0);
            if !name.is_empty() && !url.is_empty() {
                assets.push(ReleaseAsset { name, url, size });
            }
        }
    }

    let (asset, sha_url) = select_os_assets(&assets, is_windows)?;
    if !is_trusted_url(&asset.url, false) || !is_trusted_url(&sha_url, false) {
        return Err("Untrusted release download URL".to_string());
    }

    let notes = parse_release_notes(&body);
    Ok(ReleaseInfo {
        tag,
        version,
        body,
        notes,
        asset,
        sha_url,
    })
}

pub async fn check_latest(
    client: &reqwest::Client,
    site_url: &str,
    current_ver: &str,
) -> Result<Option<ReleaseInfo>, String> {
    let _ = client;
    let http = build_no_redirect_client()?;

    let mut candidates: Vec<(String, bool)> = Vec::with_capacity(2);
    let base = site_url.trim().trim_end_matches('/');
    let site_candidate = format!("{base}/api/scanner-latest");
    if is_trusted_url(&site_candidate, false) {
        candidates.push((site_candidate, false));
    } else {
        candidates.push((
            "https://sccargodeck.com/api/scanner-latest".to_string(),
            false,
        ));
    }
    candidates.push((
        format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest"),
        true,
    ));

    let mut last_err: Option<String> = None;
    for (url, is_gh) in candidates {
        let resp = match get_trusted(&http, &url, Duration::from_secs(15), true).await {
            Ok(r) => r,
            Err(e) => {
                last_err = Some(e);
                continue;
            }
        };
        if !resp.status().is_success() {
            last_err = Some(format!("Update check returned HTTP {}", resp.status().as_u16()));
            continue;
        }
        let bytes = match read_bounded_bytes(resp, MAX_META_BYTES).await {
            Ok(b) => b,
            Err(e) => {
                last_err = Some(e);
                continue;
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        match parse_release_payload(&text, is_gh, cfg!(windows)) {
            Ok(info) => {
                if ver_gt(&info.version, current_ver) {
                    return Ok(Some(info));
                }
                return Ok(None);
            }
            Err(e) => {
                last_err = Some(e);
            }
        }
    }

    Err(last_err.unwrap_or_else(|| "Unable to check latest release".to_string()))
}

pub async fn download_verified(
    client: &reqwest::Client,
    release: &ReleaseInfo,
) -> Result<Vec<u8>, String> {
    let _ = client;
    if is_msix_packaged() {
        return Err("Store version cannot self-update".to_string());
    }
    if !is_trusted_url(&release.asset.url, false) {
        return Err("Untrusted release download URL".to_string());
    }
    if !is_trusted_url(&release.sha_url, false) {
        return Err("Untrusted SHA-256 URL".to_string());
    }
    if release.asset.size > MAX_DOWNLOAD_BYTES as u64 {
        return Err("Release file exceeds 250 MiB safety cap".to_string());
    }

    let http = build_no_redirect_client()?;

    // Fetch and validate the SHA-256 manifest before downloading the full binary.
    let sha_resp = get_trusted(&http, &release.sha_url, Duration::from_secs(20), false).await?;
    if !sha_resp.status().is_success() {
        return Err(format!(
            "Failed to download SHA-256 file (HTTP {})",
            sha_resp.status().as_u16()
        ));
    }
    let sha_bytes = read_bounded_bytes(sha_resp, MAX_META_BYTES).await?;
    let sha_text = String::from_utf8_lossy(&sha_bytes);
    let expected = extract_expected_sha256(&sha_text, &release.asset.name)
        .ok_or_else(|| "SHA-256 checksum missing or invalid".to_string())?;

    let bin_resp =
        get_trusted(&http, &release.asset.url, Duration::from_secs(300), false).await?;
    if !bin_resp.status().is_success() {
        return Err(format!(
            "Failed to download release asset (HTTP {})",
            bin_resp.status().as_u16()
        ));
    }
    let bytes = read_bounded_bytes(bin_resp, MAX_DOWNLOAD_BYTES).await?;

    if !verify_sha256(&bytes, &expected) {
        return Err("SHA-256 checksum mismatch".to_string());
    }

    Ok(bytes)
}

struct TempDirCleanup(PathBuf);

impl Drop for TempDirCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn linux_data_home_and_bin() -> Result<(PathBuf, PathBuf), String> {
    let home = std::env::var("HOME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "HOME environment variable is not set".to_string())?;

    let data_home = std::env::var("XDG_DATA_HOME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local").join("share"));

    let bin_dir = home.join(".local").join("bin");
    Ok((data_home, bin_dir))
}

fn random_hex_id() -> String {
    let mut bytes = [0u8; 12];
    if getrandom::getrandom(&mut bytes).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        return format!("{}-{nanos}", std::process::id());
    }
    hex::encode(bytes)
}

fn validate_tar_rel_path(raw: &Path) -> Result<PathBuf, String> {
    let mut clean = PathBuf::new();
    for comp in raw.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.contains('\\') || s.contains('\0') {
                    return Err("Unsafe path separator in archive".to_string());
                }
                clean.push(seg);
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("Unsafe archive path traversal".to_string());
            }
        }
    }
    Ok(clean)
}

fn safe_extract_tarball(tgz_bytes: &[u8], dest_dir: &Path) -> Result<(), String> {
    let decoder = GzDecoder::new(tgz_bytes);
    let limited = decoder.take(MAX_EXTRACTED_BYTES + 1);
    let mut archive = tar::Archive::new(limited);

    let entries = archive
        .entries()
        .map_err(|e| format!("Invalid tar.gz archive: {e}"))?;

    let mut total_bytes: u64 = 0;
    let mut entry_count: usize = 0;

    for entry_res in entries {
        let mut entry = entry_res.map_err(|e| format!("Corrupt tar entry: {e}"))?;
        let et = entry.header().entry_type();

        if et.is_pax_global_extensions()
            || et.is_pax_local_extensions()
            || et.is_gnu_longname()
            || et.is_gnu_longlink()
        {
            continue;
        }
        if et.is_symlink()
            || et.is_hard_link()
            || et.is_character_special()
            || et.is_block_special()
            || et.is_fifo()
        {
            return Err(format!("Unsafe archive link or device entry: {et:?}"));
        }
        if !et.is_file() && !et.is_dir() {
            return Err(format!("Unsupported archive entry type: {et:?}"));
        }

        entry_count += 1;
        if entry_count > MAX_ARCHIVE_ENTRIES {
            return Err("Archive exceeds maximum entry count".to_string());
        }

        let raw_path = entry
            .path()
            .map_err(|e| format!("Invalid path in archive: {e}"))?
            .into_owned();
        let rel = validate_tar_rel_path(&raw_path)?;

        if rel.as_os_str().is_empty() {
            if et.is_dir() {
                continue;
            }
            return Err("Archive file has empty path".to_string());
        }

        let target = dest_dir.join(&rel);
        if !target.starts_with(dest_dir) {
            return Err("Unsafe archive target path".to_string());
        }

        if et.is_dir() {
            fs::create_dir_all(&target)
                .map_err(|e| format!("Failed to create archive dir: {e}"))?;
            continue;
        }

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create parent dir: {e}"))?;
        }

        #[cfg(unix)]
        let entry_mode = entry.header().mode().unwrap_or(0o644);

        let mut out_file =
            File::create(&target).map_err(|e| format!("Failed to create extracted file: {e}"))?;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = entry
                .read(&mut buf)
                .map_err(|e| format!("Failed reading archive file: {e}"))?;
            if n == 0 {
                break;
            }
            total_bytes = total_bytes.saturating_add(n as u64);
            if total_bytes > MAX_EXTRACTED_BYTES {
                return Err("Archive exceeds uncompressed size safety cap".to_string());
            }
            out_file
                .write_all(&buf[..n])
                .map_err(|e| format!("Failed writing extracted file: {e}"))?;
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Preserve safe +x bits (for libonnxruntime.so, scripts, binaries) while stripping
            // setuid/setgid/sticky/world-writable bits.
            let safe_mode = if (entry_mode & 0o111) != 0 {
                0o755
            } else {
                0o644
            };
            out_file
                .set_permissions(fs::Permissions::from_mode(safe_mode))
                .map_err(|e| format!("Failed setting permissions on extracted file: {e}"))?;
        }
    }

    Ok(())
}

fn unwrap_single_root(extract_dir: &Path) -> PathBuf {
    let Ok(rd) = fs::read_dir(extract_dir) else {
        return extract_dir.to_path_buf();
    };
    let entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|x| x.path())).collect();
    if entries.len() == 1 && entries[0].is_dir() {
        entries[0].clone()
    } else {
        extract_dir.to_path_buf()
    }
}

fn find_native_binary_rel(src_root: &Path) -> Option<PathBuf> {
    let direct_candidates = [
        PathBuf::from("ocr").join("cargodeck-scanner-bin"),
        PathBuf::from("cargodeck-scanner-bin"),
        PathBuf::from("cargodeck-scanner"),
        PathBuf::from("cd-app"),
    ];
    for rel in direct_candidates {
        if src_root.join(&rel).is_file() {
            return Some(rel);
        }
    }

    // Fallback search up to depth 3 for renamed wrapper subdirectories.
    let mut stack: Vec<(PathBuf, usize)> = vec![(PathBuf::new(), 0)];
    while let Some((rel_dir, depth)) = stack.pop() {
        if depth > 3 {
            continue;
        }
        let abs = src_root.join(&rel_dir);
        let Ok(rd) = fs::read_dir(&abs) else {
            continue;
        };
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let name = entry.file_name();
            let child_rel = rel_dir.join(&name);
            if ft.is_dir() {
                stack.push((child_rel, depth + 1));
            } else if ft.is_file() {
                let s = name.to_string_lossy();
                if matches!(
                    s.as_ref(),
                    "cargodeck-scanner-bin" | "cargodeck-scanner" | "cd-app"
                ) {
                    return Some(child_rel);
                }
            }
        }
    }
    None
}

fn redact_home_path(path: &Path) -> String {
    redact_home_path_with(path, std::env::var("HOME").ok().as_deref())
}

fn redact_home_path_with(path: &Path, home_env: Option<&str>) -> String {
    let raw = path.to_string_lossy();
    if let Some(home) = home_env.map(str::trim).filter(|s| !s.is_empty()) {
        let home_clean = home.trim_end_matches('/');
        if !home_clean.is_empty() {
            if raw == home_clean {
                return "~".to_string();
            }
            if let Some(rest) = raw.strip_prefix(home_clean) {
                if rest.starts_with('/') {
                    return format!("~{rest}");
                }
            }
        }
    }
    if let Some(after_home) = raw.strip_prefix("/home/") {
        if !after_home.is_empty() && !after_home.starts_with('/') {
            return match after_home.find('/') {
                Some(slash) => format!("~{}", &after_home[slash..]),
                None => "~".to_string(),
            };
        }
    }
    raw.into_owned()
}

fn copy_dir_no_symlinks(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst)
        .map_err(|e| format!("Failed creating {}: {e}", redact_home_path(dst)))?;
    let rd = fs::read_dir(src)
        .map_err(|e| format!("Failed reading {}: {e}", redact_home_path(src)))?;
    for entry_res in rd {
        let entry = entry_res.map_err(|e| format!("Dir entry error: {e}"))?;
        let ft = entry
            .file_type()
            .map_err(|e| format!("File type error: {e}"))?;
        if ft.is_symlink() {
            continue;
        }
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if ft.is_dir() {
            copy_dir_no_symlinks(&src_path, &dst_path)?;
        } else if ft.is_file() {
            fs::copy(&src_path, &dst_path)
                .map_err(|e| format!("Failed copying {}: {e}", redact_home_path(&src_path)))?;
        }
    }
    Ok(())
}

fn posix_shell_quote(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('\'');
    for ch in raw.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn atomic_write_file(path: &Path, data: &[u8], unix_mode: u32) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let tmp = parent.join(format!(".{file_name}-{}.tmp", random_hex_id()));

    let write_res = (|| -> io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(unix_mode);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(unix_mode))?;
        }
        #[cfg(not(unix))]
        let _ = unix_mode;
        drop(f);
        fs::rename(&tmp, path)?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

fn escape_desktop_exec(path: &Path) -> String {
    // Freedesktop Desktop Entry spec requires two-pass escaping for quoted Exec values:
    // Pass 1 (Exec quoting + field codes): \, ", `, $, % -> \\, \", \`, \$, %%
    // Pass 2 (general string key escaping): double every backslash -> \\\\, \\", \\`, \\$, %%
    let mut out = String::new();
    for ch in path.to_string_lossy().chars() {
        match ch {
            '\\' => out.push_str(r"\\\\"),
            '"' => out.push_str(r#"\\""#),
            '$' => out.push_str(r"\\$"),
            '`' => out.push_str(r"\\`"),
            '%' => out.push_str("%%"),
            '\n' | '\r' => {}
            _ => out.push(ch),
        }
    }
    out
}

fn write_linux_launcher(
    bin_dir: &Path,
    install_dir: &Path,
    target_bin: &Path,
) -> Result<PathBuf, String> {
    fs::create_dir_all(bin_dir)
        .map_err(|e| format!("Failed creating {}: {e}", redact_home_path(bin_dir)))?;

    let starter = bin_dir.join(APP_DIR_NAME);
    let ort_lib = install_dir.join("ocr").join("libonnxruntime.so");
    let ort_quoted = posix_shell_quote(&ort_lib);
    let bin_quoted = posix_shell_quote(target_bin);
    // Match `linux/install.sh`: export bundled libonnxruntime.so when present unless overridden.
    let script = format!(
        "#!/bin/sh\n\
         if [ -z \"${{ORT_DYLIB_PATH:-}}\" ] && [ -f {ort_quoted} ]; then\n  \
           export ORT_DYLIB_PATH={ort_quoted}\n\
         fi\n\
         exec {bin_quoted} \"$@\"\n"
    );

    atomic_write_file(&starter, script.as_bytes(), 0o755)
        .map_err(|e| format!("Failed writing launcher {}: {e}", redact_home_path(&starter)))?;

    Ok(starter)
}

fn linux_config_home() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        return Some(PathBuf::from(xdg));
    }
    std::env::var("HOME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|h| PathBuf::from(h).join(".config"))
}

fn refresh_linux_desktop_caches(data_home: &Path) {
    #[cfg(unix)]
    {
        use std::process::{Command, Stdio};

        let apps_dir = data_home.join("applications");
        let _ = Command::new("update-desktop-database")
            .arg(&apps_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();

        let hicolor_dir = data_home.join("icons").join("hicolor");
        let _ = Command::new("gtk-update-icon-cache")
            .args(["-f", "-t"])
            .arg(&hicolor_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();

        let _ = Command::new("kbuildsycoca6")
            .arg("--noincremental")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(unix))]
    let _ = data_home;
}

fn refresh_linux_desktop_entry(
    data_home: &Path,
    install_dir: &Path,
    starter: &Path,
    config_home: Option<&Path>,
    refresh_caches: bool,
) -> Result<(), String> {
    let icon_src = install_dir.join(format!("{APP_DIR_NAME}.png"));
    let icon_dst = data_home
        .join("icons")
        .join("hicolor")
        .join("256x256")
        .join("apps")
        .join(format!("{APP_DIR_NAME}.png"));

    if icon_src.is_file() {
        let icon_bytes = fs::read(&icon_src)
            .map_err(|e| format!("Failed reading icon {}: {e}", redact_home_path(&icon_src)))?;
        atomic_write_file(&icon_dst, &icon_bytes, 0o644)
            .map_err(|e| format!("Failed writing icon {}: {e}", redact_home_path(&icon_dst)))?;
    }

    let desktop_path = data_home
        .join("applications")
        .join(format!("{LINUX_APP_ID}.desktop"));
    let starter_exec = escape_desktop_exec(starter);
    let icon_entry: String = if icon_dst.is_file() {
        icon_dst
            .to_string_lossy()
            .chars()
            .filter(|&c| c != '\n' && c != '\r')
            .collect()
    } else {
        APP_DIR_NAME.to_string()
    };

    let desktop = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=SC CargoDeck Capture\n\
         GenericName=Star Citizen Trade Scanner\n\
         GenericName[de]=Star Citizen Handels-Scanner\n\
         Comment=Read Star Citizen trade terminals and send prices to Cargo Deck\n\
         Comment[de]=Star Citizen Handelsterminal lesen und Preise an Cargo Deck senden\n\
         Comment[fr]=Lire les terminaux commerciaux Star Citizen et envoyer les prix sur Cargo Deck\n\
         Keywords=cargodeck;cargo deck;star citizen;uex;scanner;price capture;trade;ocr;\n\
         Exec=\"{starter_exec}\"\n\
         Icon={icon_entry}\n\
         Terminal=false\n\
         Categories=Game;Utility;\n\
         StartupWMClass={LINUX_APP_ID}\n"
    );

    atomic_write_file(&desktop_path, desktop.as_bytes(), 0o644).map_err(|e| {
        format!(
            "Failed writing desktop entry {}: {e}",
            redact_home_path(&desktop_path)
        )
    })?;

    if let Some(cfg_dir) = config_home {
        let autostart_path = cfg_dir
            .join("autostart")
            .join(format!("{APP_DIR_NAME}.desktop"));
        if autostart_path.is_file() {
            let autostart = format!(
                "[Desktop Entry]\n\
                 Type=Application\n\
                 Name=SC CargoDeck Capture\n\
                 Comment=Read Star Citizen trade terminals and send prices to Cargo Deck\n\
                 Comment[de]=Star Citizen Handelsterminal lesen und Preise an Cargo Deck senden\n\
                 Exec=\"{starter_exec}\" --minimized\n\
                 Icon={icon_entry}\n\
                 X-GNOME-Autostart-enabled=true\n"
            );
            atomic_write_file(&autostart_path, autostart.as_bytes(), 0o644).map_err(|e| {
                format!(
                    "Failed updating autostart entry {}: {e}",
                    redact_home_path(&autostart_path)
                )
            })?;
        }
    }

    if refresh_caches {
        refresh_linux_desktop_caches(data_home);
    }

    Ok(())
}

#[cfg(test)]
fn install_linux_tarball_into(
    tgz_bytes: &[u8],
    data_home: &Path,
    bin_dir: &Path,
) -> Result<PathBuf, String> {
    install_linux_tarball_with_env(tgz_bytes, data_home, bin_dir, None, false)
}

fn install_linux_tarball_with_env(
    tgz_bytes: &[u8],
    data_home: &Path,
    bin_dir: &Path,
    config_home: Option<&Path>,
    refresh_caches: bool,
) -> Result<PathBuf, String> {
    fs::create_dir_all(data_home)
        .map_err(|e| format!("Failed creating {}: {e}", redact_home_path(data_home)))?;

    let extract_dir = data_home.join(format!(".cargodeck-extract-{}", random_hex_id()));
    fs::create_dir_all(&extract_dir)
        .map_err(|e| format!("Failed creating extract dir: {e}"))?;
    let _extract_guard = TempDirCleanup(extract_dir.clone());

    safe_extract_tarball(tgz_bytes, &extract_dir)?;

    let src_root = unwrap_single_root(&extract_dir);
    let rel_bin = find_native_binary_rel(&src_root)
        .ok_or_else(|| "Native cargodeck-scanner binary missing in archive".to_string())?;

    let dest = data_home.join(APP_DIR_NAME);
    let dest_new = data_home.join(format!("{APP_DIR_NAME}.new"));
    let dest_old = data_home.join(format!("{APP_DIR_NAME}.old"));

    if dest_new.exists() {
        let _ = fs::remove_dir_all(&dest_new);
    }
    if dest_old.exists() {
        let _ = fs::remove_dir_all(&dest_old);
    }

    if let Err(e) = copy_dir_no_symlinks(&src_root, &dest_new) {
        let _ = fs::remove_dir_all(&dest_new);
        return Err(e);
    }

    // Preserve existing OCR models or fonts if the update tarball omitted them.
    for sub in ["ocr", "fonts"] {
        let existing_sub = dest.join(sub);
        let staged_sub = dest_new.join(sub);
        if existing_sub.is_dir() && !staged_sub.exists() {
            let _ = copy_dir_no_symlinks(&existing_sub, &staged_sub);
        }
    }
    // Preserve individual OCR models/runtime when the tarball ships `ocr/<bin>` without large OCR files.
    let existing_ocr = dest.join("ocr");
    let staged_ocr = dest_new.join("ocr");
    if existing_ocr.is_dir() && staged_ocr.is_dir() {
        for fname in [
            "det.onnx",
            "rec.onnx",
            "dict.txt",
            "LICENSES.txt",
            "libonnxruntime.so",
        ] {
            let src_file = existing_ocr.join(fname);
            let dst_file = staged_ocr.join(fname);
            if !dst_file.exists() {
                if let Ok(meta) = fs::symlink_metadata(&src_file) {
                    if meta.file_type().is_file() && fs::copy(&src_file, &dst_file).is_ok() {
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            let mode = if fname == "libonnxruntime.so" {
                                0o755
                            } else {
                                0o644
                            };
                            let _ =
                                fs::set_permissions(&dst_file, fs::Permissions::from_mode(mode));
                        }
                    }
                }
            }
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let staged_bin = dest_new.join(&rel_bin);
        fs::set_permissions(&staged_bin, fs::Permissions::from_mode(0o755)).map_err(|e| {
            format!(
                "Failed chmod 0755 on {}: {e}",
                redact_home_path(&staged_bin)
            )
        })?;
    }

    // Atomic directory swap with `.old` rollback.
    let had_existing = dest.exists();
    if had_existing {
        if let Err(e) = fs::rename(&dest, &dest_old) {
            let _ = fs::remove_dir_all(&dest_new);
            return Err(format!("Failed moving existing install to .old: {e}"));
        }
    }

    if let Err(e) = fs::rename(&dest_new, &dest) {
        if had_existing && dest_old.exists() {
            let _ = fs::rename(&dest_old, &dest);
        }
        let _ = fs::remove_dir_all(&dest_new);
        return Err(format!("Failed activating staged install: {e}"));
    }

    let installed_bin = dest.join(&rel_bin);
    let starter = match write_linux_launcher(bin_dir, &dest, &installed_bin) {
        Ok(p) => p,
        Err(e) => {
            let _ = fs::remove_dir_all(&dest);
            if had_existing && dest_old.exists() {
                let _ = fs::rename(&dest_old, &dest);
            }
            return Err(e);
        }
    };

    if dest_old.exists() {
        let _ = fs::remove_dir_all(&dest_old);
    }

    if let Err(e) =
        refresh_linux_desktop_entry(data_home, &dest, &starter, config_home, refresh_caches)
    {
        tracing::warn!("Failed refreshing Linux desktop entry/icon: {e}");
    }

    Ok(installed_bin)
}

/// Safely extracts and atomically installs a Linux `.tar.gz` update into
/// `~/.local/share/cargodeck-scanner` and updates `~/.local/bin/cargodeck-scanner`.
pub fn install_linux_tarball(tgz_bytes: &[u8]) -> Result<PathBuf, String> {
    let (data_home, bin_dir) = linux_data_home_and_bin()?;
    let cfg_home = linux_config_home();
    install_linux_tarball_with_env(tgz_bytes, &data_home, &bin_dir, cfg_home.as_deref(), true)
}

fn resolve_windows_powershell_exe(system_root: Option<std::ffi::OsString>) -> PathBuf {
    let root = system_root
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| std::ffi::OsString::from(r"C:\Windows"));
    let candidate = PathBuf::from(root)
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    if candidate.is_file() {
        candidate
    } else {
        PathBuf::from("powershell.exe")
    }
}

fn windows_powershell_exe() -> PathBuf {
    resolve_windows_powershell_exe(std::env::var_os("SystemRoot"))
}

fn windows_swap_args(was_running: bool) -> &'static str {
    if was_running {
        "--restart --updated --run"
    } else {
        "--restart --updated"
    }
}

fn windows_elevated_params(encoded_cmd: &str) -> String {
    format!(
        "-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -EncodedCommand {encoded_cmd}"
    )
}

fn encode_powershell_command(script: &str) -> String {
    use base64::Engine;
    let mut utf16_le = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        utf16_le.extend_from_slice(&unit.to_le_bytes());
    }
    base64::engine::general_purpose::STANDARD.encode(utf16_le)
}

fn encode_utf8_base64(raw: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(raw.as_bytes())
}

/// Builds the hidden unelevated PowerShell swap script for writable install directories.
/// Reads paths exclusively from environment variables; on swap failure it deletes `$newExe`
/// and relaunches `$self` WITHOUT `--updated` so staged binaries are never executed.
fn build_windows_swap_script() -> &'static str {
    concat!(
        "$ErrorActionPreference = 'SilentlyContinue'\r\n",
        "if ([string]::IsNullOrEmpty($env:CD_UPD_SRC) -or [string]::IsNullOrEmpty($env:CD_UPD_DST)) { exit 1 }\r\n",
        "$newExe = $env:CD_UPD_SRC\r\n",
        "$target = $env:CD_UPD_DST\r\n",
        "$self = if (-not [string]::IsNullOrEmpty($env:CD_UPD_SELF)) { $env:CD_UPD_SELF } else { $target }\r\n",
        "$argStr = $env:CD_UPD_ARGS\r\n",
        "$pid0 = [int]$env:CD_UPD_PID\r\n",
        "$argArr = @($argStr -split '\\s+' | Where-Object { $_ })\r\n",
        "for ($i = 0; $i -lt 60; $i++) { if (-not (Get-Process -Id $pid0)) { break }; Start-Sleep -Milliseconds 250 }\r\n",
        "$moved = $false\r\n",
        "for ($i = 0; $i -lt 30; $i++) {\r\n",
        "  try {\r\n",
        "    Move-Item -LiteralPath $newExe -Destination $target -Force -ErrorAction Stop\r\n",
        "    if (-not (Test-Path -LiteralPath $newExe)) {\r\n",
        "      $moved = $true\r\n",
        "      if (($self -ne $target) -and (Test-Path -LiteralPath $self)) { Remove-Item -LiteralPath $self -Force -ErrorAction SilentlyContinue }\r\n",
        "      break\r\n",
        "    }\r\n",
        "  } catch { Start-Sleep -Milliseconds 300 }\r\n",
        "}\r\n",
        "if ($moved) {\r\n",
        "  Start-Process -FilePath $target -ArgumentList $argArr\r\n",
        "} else {\r\n",
        "  if (Test-Path -LiteralPath $newExe) { Remove-Item -LiteralPath $newExe -Force }\r\n",
        "  $fallbackArgs = @($argArr | Where-Object { $_ -ne '--updated' })\r\n",
        "  if (Test-Path -LiteralPath $self) {\r\n",
        "    if ($fallbackArgs.Count -gt 0) { Start-Process -FilePath $self -ArgumentList $fallbackArgs } else { Start-Process -FilePath $self }\r\n",
        "  }\r\n",
        "}\r\n",
    )
}

/// Builds the inline elevated PowerShell script for read-only install directories.
/// Passed strictly via `-EncodedCommand` (no writable `%TEMP%\*.ps1` EoP TOCTOU):
/// copies staged binary into the protected install dir, verifies pinned SHA-256 there,
/// moves into place, cleans up, and NEVER invokes `Start-Process` as Administrator.
fn build_windows_elevated_swap_script(
    src: &Path,
    dst: &Path,
    self_exe: &Path,
    stage: &Path,
    expected_sha256: &str,
    pid: u32,
) -> Result<String, String> {
    let sha = expected_sha256.trim().to_ascii_lowercase();
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid expected SHA-256 digest for elevated swap".to_string());
    }
    let src_s = src
        .to_str()
        .ok_or_else(|| "Staged path is not valid UTF-8".to_string())?;
    let dst_s = dst
        .to_str()
        .ok_or_else(|| "Target path is not valid UTF-8".to_string())?;
    let self_s = self_exe
        .to_str()
        .ok_or_else(|| "Current executable path is not valid UTF-8".to_string())?;
    let stage_s = stage
        .to_str()
        .ok_or_else(|| "Protected stage path is not valid UTF-8".to_string())?;

    let b64_src = encode_utf8_base64(src_s);
    let b64_dst = encode_utf8_base64(dst_s);
    let b64_stage = encode_utf8_base64(stage_s);
    let self_assign = if self_s == dst_s {
        "$f=$t".to_string()
    } else {
        format!("$f=&$d '{}'", encode_utf8_base64(self_s))
    };

    Ok(format!(
        "$ErrorActionPreference='SilentlyContinue'\n\
         $d={{param($x)[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($x))}}\n\
         $s=&$d '{b64_src}'\n\
         $t=&$d '{b64_dst}'\n\
         {self_assign}\n\
         $g=&$d '{b64_stage}'\n\
         $h='{sha}'\n\
         for($i=0;$i-lt 60;$i++){{if(!(Get-Process -Id {pid})){{break}};Start-Sleep -Milliseconds 250}}\n\
         $ok=$false\n\
         try{{\n\
         Copy-Item -LiteralPath $s -Destination $g -Force -ErrorAction Stop\n\
         $a=(Get-FileHash -Algorithm SHA256 -LiteralPath $g -ErrorAction Stop).Hash\n\
         if($a -and ($a.ToLowerInvariant() -eq $h)){{\n\
         for($i=0;$i-lt 30;$i++){{try{{Move-Item -LiteralPath $g -Destination $t -Force -ErrorAction Stop;if(!(Test-Path -LiteralPath $g)){{$ok=$true;break}}}}catch{{Start-Sleep -Milliseconds 300}}}}\n\
         }}\n\
         }}catch{{}}\n\
         if($ok){{if(($f -ne $t) -and (Test-Path -LiteralPath $f)){{Remove-Item -LiteralPath $f -Force}}}}else{{if(Test-Path -LiteralPath $g){{Remove-Item -LiteralPath $g -Force}}}}\n\
         if(Test-Path -LiteralPath $s){{Remove-Item -LiteralPath $s -Force}}\n\
         if(!$ok){{exit 1}}"
    ))
}

/// Builds the tiny unelevated waiter script spawned in the original user's token/profile
/// after UAC approval to relaunch `$target` once the elevated swap finishes (or relaunch
/// `$self` without `--updated` if the elevated swap failed).
fn build_windows_unelevated_waiter_script() -> &'static str {
    concat!(
        "$ErrorActionPreference = 'SilentlyContinue'\r\n",
        "$src = $env:CD_UPD_SRC\r\n",
        "$target = $env:CD_UPD_DST\r\n",
        "$self = if (-not [string]::IsNullOrEmpty($env:CD_UPD_SELF)) { $env:CD_UPD_SELF } else { $target }\r\n",
        "$stage = $env:CD_UPD_STAGE\r\n",
        "$sha = $env:CD_UPD_SHA\r\n",
        "$argStr = $env:CD_UPD_ARGS\r\n",
        "$pid0 = [int]$env:CD_UPD_PID\r\n",
        "if ([string]::IsNullOrEmpty($target) -or [string]::IsNullOrEmpty($sha)) { exit 1 }\r\n",
        "$argArr = @($argStr -split '\\s+' | Where-Object { $_ })\r\n",
        "for ($i = 0; $i -lt 60; $i++) { if (-not (Get-Process -Id $pid0)) { break }; Start-Sleep -Milliseconds 250 }\r\n",
        "for ($i = 0; $i -lt 120; $i++) {\r\n",
        "  if ((-not (Test-Path -LiteralPath $src)) -and (-not (Test-Path -LiteralPath $stage))) { break }\r\n",
        "  Start-Sleep -Milliseconds 250\r\n",
        "}\r\n",
        "$curHash = if (Test-Path -LiteralPath $target) { (Get-FileHash -Algorithm SHA256 -LiteralPath $target).Hash } else { $null }\r\n",
        "if ($curHash -and ($curHash.ToLowerInvariant() -eq $sha.ToLowerInvariant())) {\r\n",
        "  Start-Process -FilePath $target -ArgumentList $argArr\r\n",
        "} else {\r\n",
        "  if (Test-Path -LiteralPath $src) { Remove-Item -LiteralPath $src -Force }\r\n",
        "  $fallbackArgs = @($argArr | Where-Object { $_ -ne '--updated' })\r\n",
        "  if (Test-Path -LiteralPath $self) {\r\n",
        "    if ($fallbackArgs.Count -gt 0) { Start-Process -FilePath $self -ArgumentList $fallbackArgs } else { Start-Process -FilePath $self }\r\n",
        "  }\r\n",
        "}\r\n",
    )
}

#[cfg(windows)]
pub fn launch_windows_swap(exe_bytes: &[u8], was_running: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    if is_msix_packaged() {
        return Err("Store version cannot self-update".to_string());
    }
    if exe_bytes.len() < 2 || &exe_bytes[..2] != b"MZ" {
        return Err("Downloaded file is not a valid Windows executable".to_string());
    }
    if exe_bytes.len() > MAX_DOWNLOAD_BYTES {
        return Err("Executable exceeds 250 MiB safety cap".to_string());
    }

    let self_exe =
        std::env::current_exe().map_err(|e| format!("Current process path unknown: {e}"))?;
    let dir = self_exe
        .parent()
        .ok_or_else(|| "Install directory unknown".to_string())?;

    let upd_id = random_hex_id();
    let probe = dir.join(format!(".cd-write-test-{upd_id}.tmp"));
    let dir_writable = match OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(f) => {
            drop(f);
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    };

    let tmp_exe = if dir_writable {
        dir.join(format!("CargoDeckPriceCapture.new-{upd_id}.exe"))
    } else {
        std::env::temp_dir().join(format!("cargodeck-upd-{upd_id}.exe"))
    };

    let expected_sha = sha256_hex(exe_bytes);
    let write_exe = (|| -> io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_exe)?;
        f.write_all(exe_bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_exe {
        let _ = fs::remove_file(&tmp_exe);
        return Err(format!("Failed writing staged executable: {e}"));
    }

    let target_exe = dir.join("CargoDeckPriceCapture.exe");
    let args_val = windows_swap_args(was_running);
    let ps_exe = windows_powershell_exe();
    let cur_pid = std::process::id();

    if dir_writable {
        let swap_encoded = encode_powershell_command(build_windows_swap_script());
        let spawn_res = Command::new(&ps_exe)
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-ExecutionPolicy",
                "Bypass",
                "-EncodedCommand",
                &swap_encoded,
            ])
            .env("CD_UPD_SRC", &tmp_exe)
            .env("CD_UPD_DST", &target_exe)
            .env("CD_UPD_SELF", &self_exe)
            .env("CD_UPD_ARGS", args_val)
            .env("CD_UPD_PID", cur_pid.to_string())
            .spawn();

        if let Err(e) = spawn_res {
            let _ = fs::remove_file(&tmp_exe);
            return Err(format!("Failed launching updater script: {e}"));
        }
        return Ok(());
    }

    // Elevated swap for read-only install directories: pass an inline `-EncodedCommand`
    // containing the pinned expected SHA-256 (zero `%TEMP%\*.ps1` EoP TOCTOU) that performs
    // ONLY Wait + Copy-to-protected-stage + Verify SHA-256 + Move-Item (no Start-Process as Admin).
    let protected_stage = dir.join(format!("CargoDeckPriceCapture.exe.upd-{upd_id}"));
    let elev_script = match build_windows_elevated_swap_script(
        &tmp_exe,
        &target_exe,
        &self_exe,
        &protected_stage,
        &expected_sha,
        cur_pid,
    ) {
        Ok(s) => s,
        Err(e) => {
            let _ = fs::remove_file(&tmp_exe);
            return Err(e);
        }
    };
    let elev_encoded = encode_powershell_command(&elev_script);
    let waiter_encoded = encode_powershell_command(build_windows_unelevated_waiter_script());

    // Launch elevated PowerShell directly via ShellExecuteW("runas") so UAC cancellation is
    // detected synchronously before spawning the unelevated relaunch waiter.
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{GetLastError, ERROR_CANCELLED, HWND};
    use windows::Win32::UI::Shell::{ShellExecuteW, SE_ERR_ACCESSDENIED};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let ps_exe_wide: Vec<u16> = ps_exe
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let params_wide: Vec<u16> = windows_elevated_params(&elev_encoded)
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    // SAFETY: `w!("runas")` is a static NUL-terminated UTF-16 literal and `ps_exe_wide`
    // and `params_wide` are NUL-terminated for the duration of the synchronous ShellExecuteW call.
    let ret = unsafe {
        ShellExecuteW(
            HWND(std::ptr::null_mut()),
            w!("runas"),
            PCWSTR(ps_exe_wide.as_ptr()),
            PCWSTR(params_wide.as_ptr()),
            PCWSTR::null(),
            SW_HIDE,
        )
    };
    let code = ret.0 as isize;
    if code <= 32 {
        // Capture Win32 error before cleanup file removals overwrite GetLastError().
        // SAFETY: Reading thread-local Win32 last error has no memory-safety preconditions.
        let last_err = unsafe { GetLastError() };
        let _ = fs::remove_file(&tmp_exe);
        if last_err == ERROR_CANCELLED || code == SE_ERR_ACCESSDENIED as isize {
            return Err(
                "Administrator permission required to update in this folder (UAC cancelled)."
                    .to_string(),
            );
        }
        return Err(format!(
            "Failed launching elevated updater (ShellExecuteW code {code}, Win32 error {})",
            last_err.0
        ));
    }

    // Spawn a tiny unelevated waiter in the original user's token/profile before exiting so
    // the updated app relaunches unelevated once the elevated swap finishes.
    if let Err(e) = Command::new(&ps_exe)
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            &waiter_encoded,
        ])
        .env("CD_UPD_SRC", &tmp_exe)
        .env("CD_UPD_DST", &target_exe)
        .env("CD_UPD_SELF", &self_exe)
        .env("CD_UPD_STAGE", &protected_stage)
        .env("CD_UPD_SHA", &expected_sha)
        .env("CD_UPD_ARGS", args_val)
        .env("CD_UPD_PID", cur_pid.to_string())
        .spawn()
    {
        tracing::warn!("Elevated swap launched but unelevated relaunch waiter failed: {e}");
    }

    Ok(())
}

#[cfg(not(windows))]
pub fn launch_windows_swap(exe_bytes: &[u8], was_running: bool) -> Result<(), String> {
    let _ = (
        exe_bytes,
        windows_powershell_exe(),
        windows_swap_args(was_running),
        windows_elevated_params(""),
        encode_powershell_command(""),
        build_windows_swap_script(),
        build_windows_elevated_swap_script(
            Path::new(""),
            Path::new(""),
            Path::new(""),
            Path::new(""),
            "",
            0,
        ),
        build_windows_unelevated_waiter_script(),
    );
    Err("Windows swap is only supported on Windows".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;

    fn make_tgz(build: impl FnOnce(&mut tar::Builder<GzEncoder<Vec<u8>>>)) -> Vec<u8> {
        let enc = GzEncoder::new(Vec::new(), Compression::default());
        let mut builder = tar::Builder::new(enc);
        build(&mut builder);
        let enc = builder.into_inner().expect("finish tar");
        enc.finish().expect("finish gzip")
    }

    fn append_file_with_mode(
        builder: &mut tar::Builder<GzEncoder<Vec<u8>>>,
        path: &str,
        data: &[u8],
        mode: u32,
    ) {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(mode);
        header.set_cksum();
        builder
            .append_data(&mut header, path, data)
            .expect("append file");
    }

    fn append_file(
        builder: &mut tar::Builder<GzEncoder<Vec<u8>>>,
        path: &str,
        data: &[u8],
    ) {
        append_file_with_mode(builder, path, data, 0o644);
    }

    #[test]
    fn trusted_url_allowlist_and_spoofing_rejection() {
        // Allowed initial URLs
        assert!(is_trusted_url(
            "https://sccargodeck.com/api/scanner-latest",
            false
        ));
        assert!(is_trusted_url(
            "https://www.sccargodeck.com/api/scanner-latest",
            false
        ));
        assert!(is_trusted_url(
            "https://github.com/baneuncutted/cargodeck-price-capture/releases/download/V2.0.0/CargoDeckPriceCapture.exe",
            false
        ));
        assert!(is_trusted_url(
            "https://api.github.com/repos/baneuncutted/cargodeck-price-capture/releases/latest",
            false
        ));

        // CDN rule: ONLY allowed when allow_cdn = true (redirects)
        assert!(!is_trusted_url(
            "https://objects.githubusercontent.com/github-production-release-asset/123",
            false
        ));
        assert!(!is_trusted_url(
            "https://release-assets.githubusercontent.com/asset/123",
            false
        ));
        assert!(is_trusted_url(
            "https://objects.githubusercontent.com/github-production-release-asset/123",
            true
        ));
        assert!(is_trusted_url(
            "https://release-assets.githubusercontent.com/asset/123",
            true
        ));

        // Reject HTTP, userinfo spoofing, suffix/prefix spoofing, custom ports, wrong repo, traversal
        assert!(!is_trusted_url(
            "http://sccargodeck.com/api/scanner-latest",
            true
        ));
        assert!(!is_trusted_url(
            "https://sccargodeck.com@evil.example/a.exe",
            true
        ));
        assert!(!is_trusted_url(
            "https://user:pass@sccargodeck.com/a.exe",
            true
        ));
        assert!(!is_trusted_url("https://@sccargodeck.com/a.exe", true));
        assert!(!is_trusted_url(
            "https://sccargodeck.com.evil.example/a.exe",
            true
        ));
        assert!(!is_trusted_url(
            "https://evilsccargodeck.com/a.exe",
            true
        ));
        assert!(!is_trusted_url(
            "https://objects.githubusercontent.com.evil.example/a.exe",
            true
        ));
        assert!(!is_trusted_url(
            "https://sccargodeck.com:8443/api/scanner-latest",
            true
        ));
        assert!(!is_trusted_url(
            "https://github.com/otheruser/cargodeck-price-capture/releases/download/v1/a.exe",
            true
        ));
        assert!(!is_trusted_url(
            "https://github.com/baneuncutted/cargodeck-price-capture/releases/download/../../other/repo/releases/download/a.exe",
            true
        ));
        assert!(!is_trusted_url(
            "https://github.com/baneuncutted/cargodeck-price-capture/releases/download/%2e%2e/a.exe",
            true
        ));
    }

    #[test]
    fn redirect_hop_policy_enforces_cdn_only_on_hops_and_max_6() {
        let cdn = "https://objects.githubusercontent.com/some/asset";
        assert!(validate_redirect_hop(cdn, 0).is_err());
        assert!(validate_redirect_hop(cdn, 1).is_ok());
        assert!(validate_redirect_hop(cdn, 5).is_ok());
        assert!(validate_redirect_hop(cdn, 6).is_err());
        assert!(validate_redirect_hop("https://evil.example/x.exe", 1).is_err());
    }

    #[test]
    fn version_cleaning_and_4_tuple_comparison() {
        assert_eq!(clean_ver("V2.0.0"), "2.0.0");
        assert_eq!(clean_ver("v1.14.1-beta"), "1.14.1");
        assert_eq!(clean_ver("release 1.2.3.4"), "1.2.3.4");
        assert_eq!(clean_ver("invalid"), "");

        assert!(ver_gt("2.0.0", "1.14.1"));
        assert!(ver_gt("1.14.1.1", "1.14.1"));
        assert!(!ver_gt("1.14.1", "1.14.1.0"));
        assert!(!ver_gt("1.14.1", "2.0.0"));
        assert!(ver_gt("2.0", "1.99.99.99"));
    }

    #[test]
    fn release_notes_parses_multilingual_skips_tech_and_caps_5_at_140_chars() {
        let long_bullet = format!("- **Übersicht** {}", "ä".repeat(160));
        let body = format!(
            "## Deutsch\n\
             - Neues **Rust** Backend mit `zero-copy` OCR\n\
             - SHA256 checksum download CargoDeckPriceCapture.exe\n\
             - Linux Paket CargoDeckPriceCapture-linux.tar.gz\n\
             {long_bullet}\n\
             - Punkt 3\n\
             - Punkt 4\n\
             - Punkt 5\n\
             - Punkt 6 (muss verworfen werden)\n\
             ## English\n\
             - Native **Rust** rewrite\n\
             - Download .exe checksum\n\
             ## Français\n\
             - Nouveau moteur `Rust` rapide\n"
        );

        let notes = parse_release_notes(&body);
        assert_eq!(notes["de"].len(), 5);
        assert_eq!(notes["de"][0], "Neues Rust Backend mit zero-copy OCR");
        assert_eq!(notes["de"][1].chars().count(), 140);
        assert_eq!(notes["en"], vec!["Native Rust rewrite"]);
        assert_eq!(notes["fr"], vec!["Nouveau moteur Rust rapide"]);
    }

    #[test]
    fn sha256_extraction_and_constant_time_verification() {
        let payload = b"cargodeck-v2-binary-payload";
        let digest = sha256_hex(payload);
        assert_eq!(digest.len(), 64);
        assert!(verify_sha256(payload, &digest));
        assert!(verify_sha256(payload, &digest.to_ascii_uppercase()));
        assert!(!verify_sha256(b"tampered", &digest));
        assert!(!verify_sha256(payload, "not-hex"));
        assert!(!verify_sha256(payload, "abcd"));

        let other = sha256_hex(b"other");
        let multi = format!(
            "{other}  CargoDeckPriceCapture-linux.tar.gz\n\
             {digest}  CargoDeckPriceCapture.exe\n"
        );
        assert_eq!(
            extract_expected_sha256(&multi, "CargoDeckPriceCapture.exe"),
            Some(digest.clone())
        );
        // Unmatched filename in multi-hash file MUST be rejected
        assert_eq!(extract_expected_sha256(&multi, "unknown.exe"), None);
        // Single-line file with DIFFERENT filename MUST be rejected
        let mismatched = format!("{other}  other.exe\n");
        assert_eq!(
            extract_expected_sha256(&mismatched, "CargoDeckPriceCapture.exe"),
            None
        );
        // Bare single hash file is accepted
        assert_eq!(
            extract_expected_sha256(&format!("  {}  \r\n", digest.to_ascii_uppercase()), "any.exe"),
            Some(digest)
        );
    }

    #[test]
    fn release_payload_parsing_for_windows_and_linux() {
        let gh_json = r###"{
            "tag_name": "V2.0.1",
            "body": "## English\n- Faster OCR",
            "assets": [
                {
                    "name": "CargoDeckPriceCapture.exe",
                    "browser_download_url": "https://github.com/baneuncutted/cargodeck-price-capture/releases/download/V2.0.1/CargoDeckPriceCapture.exe",
                    "size": 12345
                },
                {
                    "name": "SHA256.txt",
                    "browser_download_url": "https://github.com/baneuncutted/cargodeck-price-capture/releases/download/V2.0.1/SHA256.txt",
                    "size": 128
                },
                {
                    "name": "CargoDeckPriceCapture-linux.tar.gz",
                    "browser_download_url": "https://github.com/baneuncutted/cargodeck-price-capture/releases/download/V2.0.1/CargoDeckPriceCapture-linux.tar.gz",
                    "size": 54321
                },
                {
                    "name": "SHA256-linux.txt",
                    "browser_download_url": "https://github.com/baneuncutted/cargodeck-price-capture/releases/download/V2.0.1/SHA256-linux.txt",
                    "size": 128
                }
            ]
        }"###;

        let win = parse_release_payload(gh_json, true, true).expect("win release");
        assert_eq!(win.version, "2.0.1");
        assert_eq!(win.asset.name, "CargoDeckPriceCapture.exe");
        assert!(win.sha_url.ends_with("SHA256.txt"));

        let lin = parse_release_payload(gh_json, true, false).expect("linux release");
        assert_eq!(lin.asset.name, "CargoDeckPriceCapture-linux.tar.gz");
        assert!(lin.sha_url.ends_with("SHA256-linux.txt"));

        // Reject untrusted asset URL inside otherwise valid JSON
        let evil_json = gh_json.replace(
            "https://github.com/baneuncutted/cargodeck-price-capture",
            "https://evil.example/baneuncutted/cargodeck-price-capture",
        );
        assert!(parse_release_payload(&evil_json, true, true).is_err());
    }

    #[test]
    fn linux_tarball_rejects_symlinks_hardlinks_and_traversal() {
        let tmp = std::env::temp_dir().join(format!("cd_upd_unsafe_{}", random_hex_id()));
        let data_home = tmp.join("share");
        let bin_dir = tmp.join("bin");

        // 1. Symlink entry
        let sym_tgz = make_tgz(|b| {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Symlink);
            h.set_size(0);
            h.set_cksum();
            b.append_link(&mut h, "cargodeck/evil_link", "/etc/passwd")
                .expect("append symlink");
        });
        assert!(install_linux_tarball_into(&sym_tgz, &data_home, &bin_dir).is_err());

        // 2. Hardlink entry
        let hard_tgz = make_tgz(|b| {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Link);
            h.set_size(0);
            h.set_cksum();
            b.append_link(&mut h, "cargodeck/hard_link", "other")
                .expect("append hardlink");
        });
        assert!(install_linux_tarball_into(&hard_tgz, &data_home, &bin_dir).is_err());

        // 3. Device node (char special) entry
        let dev_tgz = make_tgz(|b| {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Char);
            h.set_size(0);
            let _ = h.set_device_major(1);
            let _ = h.set_device_minor(3);
            h.set_cksum();
            b.append_data(&mut h, "cargodeck/null_dev", &[][..])
                .expect("append device node");
        });
        assert!(install_linux_tarball_into(&dev_tgz, &data_home, &bin_dir).is_err());

        // 4. Direct path traversal validation check
        assert!(validate_tar_rel_path(Path::new("../escape.sh")).is_err());
        assert!(validate_tar_rel_path(Path::new("foo/../../escape.sh")).is_err());
        assert!(validate_tar_rel_path(Path::new("/etc/passwd")).is_err());
        assert!(validate_tar_rel_path(Path::new(r"foo\..\bar")).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn linux_tarball_rolls_back_when_launcher_write_fails() {
        let tmp = std::env::temp_dir().join(format!("cd_upd_rollback_{}", random_hex_id()));
        let data_home = tmp.join("share");
        let bin_dir = tmp.join("bin");

        let tgz1 = make_tgz(|b| {
            append_file(b, "v1/cargodeck-scanner", b"v1-original");
        });
        let installed1 =
            install_linux_tarball_into(&tgz1, &data_home, &bin_dir).expect("install v1");
        assert_eq!(fs::read(&installed1).expect("read v1"), b"v1-original");

        // Block launcher creation by passing a regular file as bin_dir.
        let blocked_bin = tmp.join("not-a-dir");
        fs::write(&blocked_bin, b"blocker").expect("write blocker");

        let tgz2 = make_tgz(|b| {
            append_file(b, "v2/cargodeck-scanner", b"v2-new");
        });
        assert!(install_linux_tarball_into(&tgz2, &data_home, &blocked_bin).is_err());

        // Existing v1 install must remain intact after rollback!
        assert_eq!(fs::read(&installed1).expect("read after rollback"), b"v1-original");
        assert!(!data_home.join("cargodeck-scanner.old").exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn linux_tarball_installs_ocr_bin_and_toplevel_bin_atomically() {
        let tmp = std::env::temp_dir().join(format!("cd_upd_ok_{}", random_hex_id()));
        let data_home = tmp.join("share");
        let bin_dir = tmp.join("bin");

        // Case 1: `ocr/cargodeck-scanner-bin` inside wrapper directory
        let tgz1 = make_tgz(|b| {
            append_file(
                b,
                "cargodeck-price-capture-linux/ocr/cargodeck-scanner-bin",
                b"#!/bin/sh\necho v2-ocr\n",
            );
            append_file(
                b,
                "cargodeck-price-capture-linux/ocr/det.onnx",
                b"model-bytes",
            );
        });
        let installed1 =
            install_linux_tarball_into(&tgz1, &data_home, &bin_dir).expect("install 1");
        assert!(installed1.ends_with(Path::new("cargodeck-scanner/ocr/cargodeck-scanner-bin")));
        assert!(installed1.is_file());
        assert!(!data_home.join("cargodeck-scanner.old").exists());
        assert!(!data_home.join("cargodeck-scanner.new").exists());

        let launcher = fs::read_to_string(bin_dir.join("cargodeck-scanner")).expect("launcher");
        assert!(launcher.contains(&installed1.to_string_lossy().to_string()));
        assert!(!launcher.contains("python3"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&installed1).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o755);
        }

        // Case 2: Upgrade to top-level native binary, preserving existing `ocr/` models
        let tgz2 = make_tgz(|b| {
            append_file(
                b,
                "cargodeck-v2/cargodeck-scanner",
                b"#!/bin/sh\necho v2-top\n",
            );
        });
        let installed2 =
            install_linux_tarball_into(&tgz2, &data_home, &bin_dir).expect("install 2");
        assert!(installed2.ends_with(Path::new("cargodeck-scanner/cargodeck-scanner")));
        assert!(installed2.is_file());
        // Existing OCR model preserved across atomic swap
        assert!(data_home.join("cargodeck-scanner/ocr/det.onnx").is_file());

        let launcher2 = fs::read_to_string(bin_dir.join("cargodeck-scanner")).expect("launcher2");
        assert!(launcher2.contains(&installed2.to_string_lossy().to_string()));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn linux_tarball_preserves_exec_bits_exports_ort_and_refreshes_desktop() {
        let tmp = std::env::temp_dir().join(format!("cd_upd_f13_{}", random_hex_id()));
        let data_home = tmp.join("share");
        let bin_dir = tmp.join("bin");

        let tgz = make_tgz(|b| {
            // Print ORT_DYLIB_PATH when launched so we can verify runtime behavior on Unix.
            append_file_with_mode(
                b,
                "cargodeck-v2/ocr/cargodeck-scanner-bin",
                b"#!/bin/sh\nprintf '%s' \"${ORT_DYLIB_PATH:-}\"\n",
                0o755,
            );
            append_file_with_mode(
                b,
                "cargodeck-v2/ocr/libonnxruntime.so",
                b"elf-so-placeholder",
                0o755,
            );
            append_file_with_mode(
                b,
                "cargodeck-v2/cargodeck-scanner.py",
                b"#!/usr/bin/env python3\n",
                0o755,
            );
            append_file_with_mode(
                b,
                "cargodeck-v2/install.sh",
                b"#!/usr/bin/env bash\n",
                0o4777, // setuid + world-write must clamp safely to 0o755
            );
            append_file_with_mode(
                b,
                "cargodeck-v2/uninstall.sh",
                b"#!/usr/bin/env bash\n",
                0o750,
            );
            append_file_with_mode(
                b,
                "cargodeck-v2/ocr/det.onnx",
                b"model-data",
                0o666, // world-write non-exec must clamp safely to 0o644
            );
            append_file_with_mode(
                b,
                "cargodeck-v2/cargodeck-scanner.png",
                b"\x89PNG\r\n\x1a\nicon-bytes",
                0o644,
            );
        });

        let installed =
            install_linux_tarball_into(&tgz, &data_home, &bin_dir).expect("install f13");
        assert!(installed.is_file());
        let dest = data_home.join("cargodeck-scanner");
        let ort_so = dest.join("ocr").join("libonnxruntime.so");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode_of = |p: &Path| fs::metadata(p).expect("meta").permissions().mode() & 0o7777;
            assert_eq!(mode_of(&installed), 0o755);
            assert_eq!(mode_of(&ort_so), 0o755);
            assert_eq!(mode_of(&dest.join("cargodeck-scanner.py")), 0o755);
            assert_eq!(mode_of(&dest.join("install.sh")), 0o755);
            assert_eq!(mode_of(&dest.join("uninstall.sh")), 0o755);
            assert_eq!(mode_of(&dest.join("ocr/det.onnx")), 0o644);
            assert_eq!(mode_of(&dest.join("cargodeck-scanner.png")), 0o644);
        }

        // Verify launcher script exports ORT_DYLIB_PATH pointing to <dest>/ocr/libonnxruntime.so.
        let starter = bin_dir.join("cargodeck-scanner");
        let launcher_txt = fs::read_to_string(&starter).expect("read launcher");
        assert!(launcher_txt.contains("ORT_DYLIB_PATH"));
        assert!(launcher_txt.contains(&ort_so.to_string_lossy().to_string()));

        #[cfg(unix)]
        {
            use std::process::Command;
            // 1. Default env: launcher exports bundled <dest>/ocr/libonnxruntime.so
            let out = Command::new(&starter)
                .env_remove("ORT_DYLIB_PATH")
                .output()
                .expect("run launcher");
            assert!(out.status.success());
            assert_eq!(
                String::from_utf8_lossy(&out.stdout),
                ort_so.to_string_lossy()
            );

            // 2. Caller override preserved
            let out_custom = Command::new(&starter)
                .env("ORT_DYLIB_PATH", "/custom/libonnxruntime.so")
                .output()
                .expect("run launcher override");
            assert_eq!(
                String::from_utf8_lossy(&out_custom.stdout),
                "/custom/libonnxruntime.so"
            );

            // 3. When libonnxruntime.so does not exist, ORT_DYLIB_PATH stays unset
            fs::remove_file(&ort_so).expect("rm ort");
            let out_missing = Command::new(&starter)
                .env_remove("ORT_DYLIB_PATH")
                .output()
                .expect("run launcher missing ort");
            assert_eq!(String::from_utf8_lossy(&out_missing.stdout), "");
        }

        // Verify icon and .desktop entry were refreshed atomically.
        let icon_dst = data_home
            .join("icons")
            .join("hicolor")
            .join("256x256")
            .join("apps")
            .join("cargodeck-scanner.png");
        assert_eq!(
            fs::read(&icon_dst).expect("read icon"),
            b"\x89PNG\r\n\x1a\nicon-bytes"
        );
        let desktop_dst = data_home
            .join("applications")
            .join("io.github.baneuncutted.CargoDeckScanner.desktop");
        let desktop_txt = fs::read_to_string(&desktop_dst).expect("read desktop");
        assert!(desktop_txt.contains("[Desktop Entry]"));
        assert!(desktop_txt.contains(&format!("Exec=\"{}\"", escape_desktop_exec(&starter))));
        assert!(desktop_txt.contains(&format!("Icon={}", icon_dst.to_string_lossy())));
        assert!(desktop_txt.contains("StartupWMClass=io.github.baneuncutted.CargoDeckScanner"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let d_mode = fs::metadata(&desktop_dst).expect("dmeta").permissions().mode() & 0o777;
            let i_mode = fs::metadata(&icon_dst).expect("imeta").permissions().mode() & 0o777;
            assert_eq!(d_mode, 0o644);
            assert_eq!(i_mode, 0o644);
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn escape_desktop_exec_uses_freedesktop_two_pass_escaping() {
        let p = Path::new("/home/a\\b\"c$d`e%f\r\n/cargodeck-scanner");
        assert_eq!(
            escape_desktop_exec(p),
            r#"/home/a\\\\b\\"c\\$d\\`e%%f/cargodeck-scanner"#
        );
    }

    #[test]
    fn windows_swap_script_and_args_match_contract() {
        assert_eq!(windows_swap_args(false), "--restart --updated");
        assert_eq!(windows_swap_args(true), "--restart --updated --run");

        let ps = build_windows_swap_script();
        assert!(ps.contains("$env:CD_UPD_SRC"));
        assert!(ps.contains("Move-Item -LiteralPath $newExe -Destination $target"));
        assert!(ps.contains("Start-Process -FilePath $target -ArgumentList $argArr"));
        // On failed swap, staged $newExe must be deleted and $self relaunched WITHOUT --updated.
        assert!(ps.contains("Remove-Item -LiteralPath $newExe -Force"));
        assert!(ps.contains("$_ -ne '--updated'"));
        assert!(!ps.contains("Start-Process -FilePath $newExe"));

        // Elevated UAC swap uses inline -EncodedCommand (no %TEMP%\*.ps1) with pinned SHA-256 and zero Start-Process.
        let expected_sha = sha256_hex(b"MZ-test-binary");
        let elev = build_windows_elevated_swap_script(
            Path::new(r"C:\Users\Jane's PC\AppData\Local\Temp\cargodeck-upd-1.exe"),
            Path::new(r"C:\Program Files\CargoDeck\CargoDeckPriceCapture.exe"),
            Path::new(r"C:\Program Files\CargoDeck\CargoDeckPriceCapture.exe"),
            Path::new(r"C:\Program Files\CargoDeck\CargoDeckPriceCapture.exe.upd-1"),
            &expected_sha,
            4242,
        )
        .expect("build elevated script");
        assert!(elev.contains("Get-FileHash -Algorithm SHA256 -LiteralPath"));
        assert!(elev.contains(&expected_sha));
        assert!(elev.contains("Move-Item -LiteralPath $g -Destination $t"));
        assert!(!elev.contains("Start-Process"));

        // Invalid SHA-256 digest is rejected.
        assert!(build_windows_elevated_swap_script(
            Path::new("a"),
            Path::new("b"),
            Path::new("b"),
            Path::new("c"),
            "not-a-sha",
            1,
        )
        .is_err());

        // UTF-16LE Base64 -EncodedCommand round-trips cleanly.
        let encoded = encode_powershell_command(&elev);
        let params = windows_elevated_params(&encoded);
        assert!(params.contains("-EncodedCommand "));
        assert!(!params.contains("-File"));
        use base64::Engine;
        let decoded_bytes = base64::engine::general_purpose::STANDARD
            .decode(&encoded)
            .expect("decode b64");
        let (chunks, rem) = decoded_bytes.as_chunks::<2>();
        assert!(rem.is_empty());
        let decoded_u16: Vec<u16> = chunks
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        assert_eq!(String::from_utf16(&decoded_u16).expect("utf16"), elev);

        // Unelevated waiter verifies SHA-256 before relaunching $target and strips --updated on fallback.
        let waiter = build_windows_unelevated_waiter_script();
        assert!(waiter.contains("Get-FileHash -Algorithm SHA256 -LiteralPath $target"));
        assert!(waiter.contains("Start-Process -FilePath $target -ArgumentList $argArr"));
        assert!(waiter.contains("$_ -ne '--updated'"));

        // Absolute PowerShell path helper returns full path when file exists and falls back otherwise.
        let fake_sysroot = std::env::temp_dir().join(format!("cd_upd_sysroot_{}", random_hex_id()));
        let fake_ps = fake_sysroot
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        assert_eq!(
            resolve_windows_powershell_exe(Some(fake_sysroot.as_os_str().to_os_string())),
            PathBuf::from("powershell.exe")
        );
        fs::create_dir_all(fake_ps.parent().unwrap()).expect("mkdir ps");
        fs::write(&fake_ps, b"MZ").expect("write ps");
        assert_eq!(
            resolve_windows_powershell_exe(Some(fake_sysroot.as_os_str().to_os_string())),
            fake_ps
        );
        let _ = fs::remove_dir_all(&fake_sysroot);
    }

    #[tokio::test]
    async fn download_verified_rejects_untrusted_urls_before_network() {
        let client = reqwest::Client::new();
        let bad = ReleaseInfo {
            tag: "V2.0.0".into(),
            version: "2.0.0".into(),
            body: String::new(),
            notes: BTreeMap::new(),
            asset: ReleaseAsset {
                name: "CargoDeckPriceCapture.exe".into(),
                url: "https://evil.example/CargoDeckPriceCapture.exe".into(),
                size: 100,
            },
            sha_url: "https://github.com/baneuncutted/cargodeck-price-capture/releases/download/V2.0.0/SHA256.txt".into(),
        };
        let err = download_verified(&client, &bad).await.unwrap_err();
        assert!(err.contains("Untrusted"));
    }

    #[test]
    fn sha256_extraction_handles_utf8_bom_quotes_and_colons() {
        let digest = sha256_hex(b"bom-test-payload");
        let other = sha256_hex(b"other-payload");

        // Bare single hash with leading UTF-8 BOM
        assert_eq!(
            extract_expected_sha256(&format!("\u{feff}{digest}\r\n"), "CargoDeckPriceCapture.exe"),
            Some(digest.clone())
        );
        // Quoted & colon-delimited manifest lines with BOM on whole file and per-line
        let quoted = format!(
            "\u{feff}\"CargoDeckPriceCapture-linux.tar.gz\": {other}\n\
             \u{feff}\"CargoDeckPriceCapture.exe\": {digest}\n"
        );
        assert_eq!(
            extract_expected_sha256(&quoted, "CargoDeckPriceCapture.exe"),
            Some(digest.clone())
        );
        let bsd = format!("SHA256 ('CargoDeckPriceCapture.exe') = {digest}\n");
        assert_eq!(
            extract_expected_sha256(&bsd, "CargoDeckPriceCapture.exe"),
            Some(digest)
        );
    }

    #[test]
    fn select_os_assets_avoids_linux_sha256_txt_race_and_prefers_canonical_names() {
        let mk = |name: &str| ReleaseAsset {
            name: name.to_string(),
            url: format!(
                "https://github.com/baneuncutted/cargodeck-price-capture/releases/download/V2.0.2/{name}"
            ),
            size: 1024,
        };

        // Race condition: Windows .exe + Windows SHA256.txt + Linux .tar.gz uploaded, but SHA256-linux.txt missing.
        // Linux MUST NOT pick Windows' SHA256.txt!
        let race_assets = vec![
            mk("CargoDeckPriceCapture.exe"),
            mk("SHA256.txt"),
            mk("CargoDeckPriceCapture-linux.tar.gz"),
        ];
        assert!(select_os_assets(&race_assets, false).is_err());
        let (win_bin, win_sha) = select_os_assets(&race_assets, true).expect("win ok");
        assert_eq!(win_bin.name, "CargoDeckPriceCapture.exe");
        assert!(win_sha.ends_with("/SHA256.txt"));

        // Linux must also exclude `.exe.sha256` and `.zip.sha256` even without an `.exe` asset.
        let bad_sha_assets = vec![
            mk("CargoDeckPriceCapture-linux.tar.gz"),
            mk("CargoDeckPriceCapture.exe.sha256"),
            mk("portable.zip.sha256"),
        ];
        assert!(select_os_assets(&bad_sha_assets, false).is_err());

        // Canonical binary name & exact `<asset>.sha256` are preferred over auxiliary assets.
        let mixed = vec![
            mk("helper-tool.exe"),
            mk("CargoDeckPriceCapture.exe"),
            mk("SHA256.txt"),
            mk("CargoDeckPriceCapture.exe.sha256"),
            mk("other-linux.tar.gz"),
            mk("CargoDeckPriceCapture-linux.tar.gz"),
            mk("SHA256SUMS.txt"),
            mk("CargoDeckPriceCapture-linux.tar.gz.sha256"),
        ];
        let (wb, ws) = select_os_assets(&mixed, true).expect("win canonical");
        assert_eq!(wb.name, "CargoDeckPriceCapture.exe");
        assert!(ws.ends_with("/CargoDeckPriceCapture.exe.sha256"));
        let (lb, ls) = select_os_assets(&mixed, false).expect("linux canonical");
        assert_eq!(lb.name, "CargoDeckPriceCapture-linux.tar.gz");
        assert!(ls.ends_with("/CargoDeckPriceCapture-linux.tar.gz.sha256"));
    }

    #[test]
    fn linux_tarball_preserves_individual_ocr_files_and_updates_existing_autostart() {
        let tmp = std::env::temp_dir().join(format!("cd_upd_ocr_auto_{}", random_hex_id()));
        let data_home = tmp.join("share");
        let bin_dir = tmp.join("bin");
        let cfg_home = tmp.join("config");

        // Pre-existing autostart desktop entry pointing to an old path.
        let autostart_file = cfg_home.join("autostart").join("cargodeck-scanner.desktop");
        fs::create_dir_all(autostart_file.parent().unwrap()).expect("mk autostart dir");
        fs::write(&autostart_file, "[Desktop Entry]\nExec=/old/path\n").expect("write old auto");

        // Initial full install containing OCR models + libonnxruntime.so.
        let tgz_full = make_tgz(|b| {
            append_file_with_mode(b, "v1/ocr/cargodeck-scanner-bin", b"v1-bin", 0o755);
            append_file(b, "v1/ocr/det.onnx", b"det-model");
            append_file(b, "v1/ocr/rec.onnx", b"rec-model");
            append_file(b, "v1/ocr/dict.txt", b"dict-data");
            append_file(b, "v1/ocr/LICENSES.txt", b"licenses");
            append_file_with_mode(b, "v1/ocr/libonnxruntime.so", b"ort-so", 0o755);
        });
        install_linux_tarball_with_env(&tgz_full, &data_home, &bin_dir, Some(&cfg_home), false)
            .expect("install full");

        // Slim update tarball containing ONLY `ocr/cargodeck-scanner-bin` (so `ocr/` dir exists in dest_new!).
        let tgz_slim = make_tgz(|b| {
            append_file_with_mode(b, "v2/ocr/cargodeck-scanner-bin", b"v2-bin", 0o755);
        });
        let installed =
            install_linux_tarball_with_env(&tgz_slim, &data_home, &bin_dir, Some(&cfg_home), false)
                .expect("install slim");

        assert_eq!(fs::read(&installed).expect("new bin"), b"v2-bin");
        let ocr_dir = data_home.join("cargodeck-scanner").join("ocr");
        assert_eq!(fs::read(ocr_dir.join("det.onnx")).expect("det"), b"det-model");
        assert_eq!(fs::read(ocr_dir.join("rec.onnx")).expect("rec"), b"rec-model");
        assert_eq!(fs::read(ocr_dir.join("dict.txt")).expect("dict"), b"dict-data");
        assert_eq!(
            fs::read(ocr_dir.join("LICENSES.txt")).expect("lic"),
            b"licenses"
        );
        assert_eq!(
            fs::read(ocr_dir.join("libonnxruntime.so")).expect("ort"),
            b"ort-so"
        );

        let updated_auto = fs::read_to_string(&autostart_file).expect("read updated autostart");
        let starter = bin_dir.join("cargodeck-scanner");
        assert!(updated_auto.contains(&format!(
            "Exec=\"{}\" --minimized",
            escape_desktop_exec(&starter)
        )));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn redact_home_path_replaces_home_env_and_linux_user_prefix() {
        assert_eq!(
            redact_home_path_with(
                Path::new("/home/alice/.local/share/cargodeck-scanner"),
                Some("/home/alice")
            ),
            "~/.local/share/cargodeck-scanner"
        );
        assert_eq!(
            redact_home_path_with(Path::new("/home/alice"), Some("/home/alice/")),
            "~"
        );
        assert_eq!(
            redact_home_path_with(
                Path::new("/var/home/pilot/.local/bin/cargodeck-scanner"),
                Some("/var/home/pilot")
            ),
            "~/.local/bin/cargodeck-scanner"
        );
        assert_eq!(
            redact_home_path_with(Path::new("/home/bob/.config/autostart"), None),
            "~/.config/autostart"
        );
        assert_eq!(
            redact_home_path_with(Path::new("/home/bob"), None),
            "~"
        );
        assert_eq!(
            redact_home_path_with(Path::new("/tmp/cargodeck/test"), Some("/home/alice")),
            "/tmp/cargodeck/test"
        );
        assert_eq!(
            redact_home_path_with(Path::new("/home/"), None),
            "/home/"
        );

        // Missing source directory under /home/<user> never leaks username in Err(String).
        let dst = std::env::temp_dir().join(format!("cd_upd_redact_dst_{}", random_hex_id()));
        let err = copy_dir_no_symlinks(Path::new("/home/secretpilot/nonexistent-src"), &dst)
            .unwrap_err();
        assert!(!err.contains("secretpilot"), "username leaked in error: {err}");
        assert!(err.contains("~/nonexistent-src"));
        let _ = fs::remove_dir_all(&dst);
    }
}
