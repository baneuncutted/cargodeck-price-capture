use crate::PendingQueue;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

const RATE_LIMIT_SECS: u64 = 60;
const FLUSH_BACKOFF_SECS: u64 = 15;
const FLUSH_AUTH_BACKOFF_SECS: u64 = 60;
const GLOG_BACKOFF_SECS: u64 = 15;
const WEB_ALIVE_SKIP_PING_SECS: u64 = 12;
const MAX_TRADE_PAYLOAD_BYTES: usize = 110_000;
const MAX_TRADES_PER_REQUEST: usize = 30;

const PING_TIMEOUT: Duration = Duration::from_secs(10);
const SCAN_TIMEOUT: Duration = Duration::from_secs(30);
const TRADE_TIMEOUT: Duration = Duration::from_secs(15);
const OVERLAY_TIMEOUT: Duration = Duration::from_secs(10);
const TELEMETRY_TIMEOUT: Duration = Duration::from_secs(6);
const AUTO_LOAD_TIMEOUT: Duration = Duration::from_secs(12);

const MAX_API_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_AUTO_LOAD_BODY_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncError {
    #[error("invalid sync parameters: {0}")]
    InvalidInput(String),
    #[error("pair code stale or not found (404)")]
    PairStale,
    #[error("forbidden or unauthorized ({0})")]
    Forbidden(u16),
    #[error("rate limited (429), retry after {retry_after_secs}s")]
    RateLimited { retry_after_secs: u64 },
    #[error("server error ({status}): {message}")]
    ServerError { status: u16, message: String },
    #[error("http error ({status}): {message}")]
    HttpError { status: u16, message: String },
    #[error("network error: {0}")]
    Network(String),
    #[error("invalid response payload: {0}")]
    InvalidJson(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PingResponse {
    pub web: bool,
    pub latest_ver: Option<String>,
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct ScanResponse {
    #[serde(default)]
    pub status: u16,
    #[serde(default)]
    pub web: bool,
    #[serde(default)]
    pub rows: i64,
    #[serde(default)]
    pub station: String,
    #[serde(default, rename = "telVerified")]
    pub tel_verified: bool,
    #[serde(default, rename = "stationSource")]
    pub station_source: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TradeResultItem {
    pub item: String,
    pub action: String,
    pub price: f64,
    pub station: String,
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TradeResponse {
    pub web: bool,
    pub saved: usize,
    pub auto_saved: usize,
    pub review_queued: Option<usize>,
    pub results: Vec<TradeResultItem>,
    pub raw: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlushStopReason {
    Completed,
    Empty,
    InvalidInput,
    RateLimited,
    BackedOff,
    WebOffline,
    PairStale,
    Forbidden,
    ServerOrNetworkError,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlushOutcome {
    pub sent: usize,
    pub dropped_malformed: usize,
    pub remaining: usize,
    pub stop_reason: FlushStopReason,
}

#[derive(Debug)]
struct SyncState {
    last_web_true: Option<Instant>,
    rate_limit_until: Option<Instant>,
    flush_backoff_until: Option<Instant>,
    glog_backoff_until: Option<Instant>,
    pair_stale: bool,
    ovl_allowed: bool,
    pair_gen: u64,
    latest_ver: Option<String>,
}

impl Default for SyncState {
    fn default() -> Self {
        Self {
            last_web_true: None,
            rate_limit_until: None,
            flush_backoff_until: None,
            glog_backoff_until: None,
            pair_stale: false,
            ovl_allowed: true,
            pair_gen: 0,
            latest_ver: None,
        }
    }
}

type PingResult = Result<PingResponse, SyncError>;
type InFlightPingMap = HashMap<(String, String, u64), watch::Sender<Option<PingResult>>>;

/// Cancelling a leader ping task must remove its entry so waiters can elect a new leader.
struct PingInFlightGuard {
    map: Arc<Mutex<InFlightPingMap>>,
    key: Option<(String, String, u64)>,
}

impl PingInFlightGuard {
    fn disarm(&mut self) {
        self.key = None;
    }
}

impl Drop for PingInFlightGuard {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            let mut guard = self.map.lock().unwrap_or_else(|e| e.into_inner());
            guard.remove(&key);
        }
    }
}

#[derive(Clone)]
pub struct SyncClient {
    http: reqwest::Client,
    state: Arc<Mutex<SyncState>>,
    ping_inflight: Arc<Mutex<InFlightPingMap>>,
}

impl Default for SyncClient {
    fn default() -> Self {
        Self::new()
    }
}

impl SyncClient {
    pub fn new() -> Self {
        Self::build_client(false)
    }

    #[doc(hidden)]
    pub fn new_direct() -> Self {
        Self::build_client(true)
    }

    fn build_client(disable_proxy: bool) -> Self {
        let ua = format!("CargoDeckPriceCapture/{}", crate::APP_VERSION);
        let mut builder = reqwest::Client::builder()
            .use_rustls_tls()
            .gzip(true)
            .deflate(true)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(ua)
            .connect_timeout(Duration::from_secs(10))
            .timeout(SCAN_TIMEOUT);
        if disable_proxy {
            builder = builder.no_proxy();
        }
        let http = builder.build().unwrap_or_else(|_| {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("fallback reqwest client with no redirects")
        });

        Self {
            http,
            state: Arc::new(Mutex::new(SyncState::default())),
            ping_inflight: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn http_client(&self) -> &reqwest::Client {
        &self.http
    }

    /// Updates `last_web_true` when `web == true` (clearing it when `false`) and returns `true`
    /// if a pending queue flush should wake up (i.e. neither globally rate-limited nor in flush backoff).
    pub fn note_web_alive(&self, web: bool) -> bool {
        if !web {
            self.lock_state().last_web_true = None;
            return false;
        }
        let now = Instant::now();
        let mut st = self.lock_state();
        st.last_web_true = Some(now);
        !is_deadline_active(st.rate_limit_until, now)
            && !is_deadline_active(st.flush_backoff_until, now)
    }

    /// Generation-checked variant of `note_web_alive` so late responses from an older pair code
    /// cannot mutate `last_web_true` or wake a flush for the new pair generation.
    pub fn note_web_alive_if_gen(&self, expected_gen: u64, alive: bool) -> bool {
        let mut st = self.lock_state();
        if st.pair_gen != expected_gen {
            return false;
        }
        if !alive {
            st.last_web_true = None;
            return false;
        }
        let now = Instant::now();
        st.last_web_true = Some(now);
        !is_deadline_active(st.rate_limit_until, now)
            && !is_deadline_active(st.flush_backoff_until, now)
    }

    pub fn sync_pair_gen(&self) -> u64 {
        self.pair_gen()
    }

    pub fn web_alive_within(&self, secs: u64) -> bool {
        let st = self.lock_state();
        st.last_web_true
            .map(|t| t.elapsed() < Duration::from_secs(secs))
            .unwrap_or(false)
    }

    pub fn is_rate_limited(&self) -> bool {
        let st = self.lock_state();
        is_deadline_active(st.rate_limit_until, Instant::now())
    }

    pub fn is_flush_backed_off(&self) -> bool {
        let st = self.lock_state();
        is_deadline_active(st.flush_backoff_until, Instant::now())
    }

    pub fn is_glog_backed_off(&self) -> bool {
        let st = self.lock_state();
        is_deadline_active(st.glog_backoff_until, Instant::now())
    }

    pub fn is_pair_stale(&self) -> bool {
        self.lock_state().pair_stale
    }

    pub fn pair_gen(&self) -> u64 {
        self.lock_state().pair_gen
    }

    pub fn clear_pair_stale(&self) {
        let mut st = self.lock_state();
        st.pair_gen = st.pair_gen.wrapping_add(1);
        st.pair_stale = false;
        st.ovl_allowed = true;
        st.last_web_true = None;
        st.flush_backoff_until = None;
    }

    fn mark_pair_stale_if_gen(&self, expected_gen: u64, clear_ovl: bool) {
        let mut st = self.lock_state();
        if st.pair_gen == expected_gen {
            st.pair_stale = true;
            st.last_web_true = None;
            if clear_ovl {
                st.ovl_allowed = false;
            }
        }
    }

    pub fn is_ovl_allowed(&self) -> bool {
        self.lock_state().ovl_allowed
    }

    pub fn set_ovl_allowed(&self, allowed: bool) {
        self.lock_state().ovl_allowed = allowed;
    }

    pub fn latest_ver(&self) -> Option<String> {
        self.lock_state().latest_ver.clone()
    }

    /// Single-flight `/api/pair/ping`: concurrent callers for the same `(base_url, pair)`
    /// coalesce onto one in-flight HTTP request and share its result.
    pub async fn ping(&self, base_url: &str, pair: &str) -> Result<PingResponse, SyncError> {
        self.ping_for_gen(base_url, pair, self.pair_gen()).await
    }

    pub async fn ping_for_gen(
        &self,
        base_url: &str,
        pair: &str,
        req_gen: u64,
    ) -> Result<PingResponse, SyncError> {
        if self.pair_gen() != req_gen {
            return Err(SyncError::InvalidInput("pair changed".into()));
        }
        let base = normalize_base_url(base_url)?;
        let pair_clean = validate_pair_nonempty(pair)?;
        let key = (base.clone(), pair_clean.clone(), req_gen);

        // Bounded retry in case an active leader task is aborted before delivering a result.
        for _ in 0..2 {
            if self.pair_gen() != req_gen {
                return Err(SyncError::InvalidInput("pair changed".into()));
            }
            let role = {
                let mut map = self.ping_inflight.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(tx) = map.get(&key) {
                    PingRole::Waiter(tx.subscribe())
                } else {
                    let (tx, _rx) = watch::channel(None);
                    map.insert(key.clone(), tx.clone());
                    PingRole::Leader(tx)
                }
            };

            match role {
                PingRole::Waiter(mut rx) => loop {
                    if let Some(res) = rx.borrow().clone() {
                        return res;
                    }
                    if rx.changed().await.is_err() {
                        if let Some(res) = rx.borrow().clone() {
                            return res;
                        }
                        break;
                    }
                },
                PingRole::Leader(tx) => {
                    let mut guard = PingInFlightGuard {
                        map: Arc::clone(&self.ping_inflight),
                        key: Some(key.clone()),
                    };
                    let res = self.ping_once(&base, &pair_clean, req_gen).await;
                    {
                        let mut map = self.ping_inflight.lock().unwrap_or_else(|e| e.into_inner());
                        map.remove(&key);
                    }
                    guard.disarm();
                    let _ = tx.send_replace(Some(res.clone()));
                    return res;
                }
            }
        }

        self.ping_once(&base, &pair_clean, req_gen).await
    }

    async fn ping_once(
        &self,
        base: &str,
        pair: &str,
        req_gen: u64,
    ) -> Result<PingResponse, SyncError> {
        if self.pair_gen() != req_gen {
            return Err(SyncError::InvalidInput("pair changed".into()));
        }
        let url = format!("{base}/api/pair/ping");
        let payload = serde_json::json!({
            "pair": pair,
            "ver": crate::APP_VERSION,
        });

        let resp = self
            .http
            .post(&url)
            .timeout(PING_TIMEOUT)
            .json(&payload)
            .send()
            .await
            .map_err(|e| SyncError::Network(e.without_url().to_string()))?;

        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            return Err(SyncError::Network("unexpected HTTP redirect".into()));
        }
        if status == 429 {
            let retry_secs = parse_retry_after_secs(resp.headers());
            self.set_rate_limit_if_gen(req_gen, retry_secs);
            return Err(SyncError::RateLimited {
                retry_after_secs: retry_secs,
            });
        }
        if status == 404 {
            self.mark_pair_stale_if_gen(req_gen, false);
            return Err(SyncError::PairStale);
        }
        if status == 401 || status == 403 {
            return Err(SyncError::Forbidden(status));
        }

        let body_text = read_bounded_text(resp, MAX_API_BODY_BYTES).await?;
        let parsed_opt = parse_json_opt(&body_text);

        if (200..300).contains(&status) {
            let val = parsed_opt
                .filter(Value::is_object)
                .ok_or_else(|| SyncError::InvalidJson("ping response was not a JSON object".into()))?;
            let unlinked = json_bool(val.get("unlinked"));
            if unlinked {
                self.mark_pair_stale_if_gen(req_gen, false);
                return Err(SyncError::PairStale);
            }
            let web = json_bool(val.get("web"));
            let latest_ver = extract_latest_ver(&val);
            {
                let mut st = self.lock_state();
                if let Some(ref lv) = latest_ver {
                    st.latest_ver = Some(lv.clone());
                }
                if st.pair_gen == req_gen {
                    st.pair_stale = false;
                    st.last_web_true = if web { Some(Instant::now()) } else { None };
                }
            }
            return Ok(PingResponse {
                web,
                latest_ver,
                raw: val,
            });
        }

        let msg = extract_error_message(parsed_opt.as_ref(), status);
        if status >= 500 {
            Err(SyncError::ServerError {
                status,
                message: msg,
            })
        } else {
            Err(SyncError::HttpError {
                status,
                message: msg,
            })
        }
    }

    pub async fn send_scan(
        &self,
        base_url: &str,
        body: &Value,
    ) -> Result<ScanResponse, SyncError> {
        self.send_scan_for_gen(base_url, body, self.pair_gen()).await
    }

    pub async fn send_scan_for_gen(
        &self,
        base_url: &str,
        body: &Value,
        req_gen: u64,
    ) -> Result<ScanResponse, SyncError> {
        if self.pair_gen() != req_gen {
            return Err(SyncError::InvalidInput("pair changed".into()));
        }
        let base = normalize_base_url(base_url)?;
        let url = format!("{base}/api/pair/scan");

        let resp = self
            .http
            .post(&url)
            .timeout(SCAN_TIMEOUT)
            .json(body)
            .send()
            .await
            .map_err(|e| SyncError::Network(e.without_url().to_string()))?;

        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            return Err(SyncError::Network("unexpected HTTP redirect".into()));
        }
        if status == 404 {
            self.mark_pair_stale_if_gen(req_gen, false);
            return Err(SyncError::PairStale);
        }
        if status == 401 || status == 403 {
            return Err(SyncError::Forbidden(status));
        }
        if status == 429 {
            let retry_secs = parse_retry_after_secs(resp.headers());
            self.set_rate_limit_if_gen(req_gen, retry_secs);
            return Err(SyncError::RateLimited {
                retry_after_secs: retry_secs,
            });
        }

        let body_text = read_bounded_text(resp, MAX_API_BODY_BYTES).await?;
        let parsed_opt = parse_json_opt(&body_text);

        if (200..300).contains(&status) {
            let val = parsed_opt
                .filter(Value::is_object)
                .ok_or_else(|| SyncError::InvalidJson("scan response was not a JSON object".into()))?;
            let web = json_bool(val.get("web"));
            {
                let mut st = self.lock_state();
                if st.pair_gen == req_gen {
                    st.pair_stale = false;
                    st.last_web_true = if web { Some(Instant::now()) } else { None };
                }
            }

            let rows = val.get("rows").and_then(Value::as_i64).unwrap_or(0);
            let station = val
                .get("station")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let tel_verified = json_bool(val.get("telVerified"));
            let station_source = val
                .get("stationSource")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let note = val
                .get("note")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            let error = val
                .get("error")
                .and_then(Value::as_str)
                .map(ToString::to_string);

            return Ok(ScanResponse {
                status,
                web,
                rows,
                station,
                tel_verified,
                station_source,
                note,
                error,
                raw: val,
            });
        }

        let msg = extract_error_message(parsed_opt.as_ref(), status);
        if status >= 500 {
            Err(SyncError::ServerError {
                status,
                message: msg,
            })
        } else {
            Err(SyncError::HttpError {
                status,
                message: msg,
            })
        }
    }

    pub async fn flush_pending(
        &self,
        base_url: &str,
        pair: &str,
        queue: &mut PendingQueue,
    ) -> FlushOutcome {
        if queue.is_empty() {
            return FlushOutcome {
                sent: 0,
                dropped_malformed: 0,
                remaining: 0,
                stop_reason: FlushStopReason::Empty,
            };
        }

        let Ok(base) = normalize_base_url(base_url) else {
            return FlushOutcome {
                sent: 0,
                dropped_malformed: 0,
                remaining: queue.len(),
                stop_reason: FlushStopReason::InvalidInput,
            };
        };
        let Ok(pair_clean) = validate_pair_nonempty(pair) else {
            return FlushOutcome {
                sent: 0,
                dropped_malformed: 0,
                remaining: queue.len(),
                stop_reason: FlushStopReason::InvalidInput,
            };
        };

        if self.is_rate_limited() {
            return FlushOutcome {
                sent: 0,
                dropped_malformed: 0,
                remaining: queue.len(),
                stop_reason: FlushStopReason::RateLimited,
            };
        }
        if self.is_flush_backed_off() {
            return FlushOutcome {
                sent: 0,
                dropped_malformed: 0,
                remaining: queue.len(),
                stop_reason: FlushStopReason::BackedOff,
            };
        }

        let req_gen = self.pair_gen();

        if !self.web_alive_within(WEB_ALIVE_SKIP_PING_SECS) {
            match self.ping_for_gen(&base, &pair_clean, req_gen).await {
                Ok(p) if p.web => {}
                Ok(_) => {
                    return FlushOutcome {
                        sent: 0,
                        dropped_malformed: 0,
                        remaining: queue.len(),
                        stop_reason: FlushStopReason::WebOffline,
                    };
                }
                Err(SyncError::PairStale) => {
                    self.set_flush_backoff_if_gen(req_gen, FLUSH_AUTH_BACKOFF_SECS);
                    return FlushOutcome {
                        sent: 0,
                        dropped_malformed: 0,
                        remaining: queue.len(),
                        stop_reason: FlushStopReason::PairStale,
                    };
                }
                Err(SyncError::RateLimited { .. }) => {
                    return FlushOutcome {
                        sent: 0,
                        dropped_malformed: 0,
                        remaining: queue.len(),
                        stop_reason: FlushStopReason::RateLimited,
                    };
                }
                Err(SyncError::Forbidden(_)) => {
                    self.set_flush_backoff_if_gen(req_gen, FLUSH_AUTH_BACKOFF_SECS);
                    return FlushOutcome {
                        sent: 0,
                        dropped_malformed: 0,
                        remaining: queue.len(),
                        stop_reason: FlushStopReason::Forbidden,
                    };
                }
                Err(SyncError::InvalidInput(_)) | Err(SyncError::InvalidJson(_)) => {
                    self.set_flush_backoff_if_gen(req_gen, FLUSH_AUTH_BACKOFF_SECS);
                    return FlushOutcome {
                        sent: 0,
                        dropped_malformed: 0,
                        remaining: queue.len(),
                        stop_reason: FlushStopReason::InvalidInput,
                    };
                }
                Err(SyncError::ServerError { .. }) | Err(SyncError::Network(_)) => {
                    self.set_flush_backoff_if_gen(req_gen, FLUSH_BACKOFF_SECS);
                    return FlushOutcome {
                        sent: 0,
                        dropped_malformed: 0,
                        remaining: queue.len(),
                        stop_reason: FlushStopReason::ServerOrNetworkError,
                    };
                }
                Err(SyncError::HttpError { .. }) => {
                    return FlushOutcome {
                        sent: 0,
                        dropped_malformed: 0,
                        remaining: queue.len(),
                        stop_reason: FlushStopReason::WebOffline,
                    };
                }
            }
        }

        let mut sent = 0usize;
        let mut dropped_malformed = 0usize;
        let mut stop_reason = FlushStopReason::Completed;

        while !queue.is_empty() {
            queue.rewrite_front_pair_in_memory(&pair_clean);
            let Some(body) = queue.peek().cloned() else {
                break;
            };

            let mut send_res = self.send_scan_for_gen(&base, &body, req_gen).await;
            if matches!(send_res, Err(SyncError::HttpError { status: 413, .. })) {
                let mut stripped = body.clone();
                let had_image = stripped
                    .as_object_mut()
                    .and_then(|obj| obj.remove("image"))
                    .is_some();
                if had_image {
                    send_res = self.send_scan_for_gen(&base, &stripped, req_gen).await;
                }
            }

            match send_res {
                Ok(resp) => {
                    {
                        let mut st = self.lock_state();
                        if st.pair_gen == req_gen {
                            st.flush_backoff_until = None;
                        }
                    }
                    queue.pop_front();
                    sent += 1;
                    if !resp.web {
                        stop_reason = FlushStopReason::WebOffline;
                        break;
                    }
                }
                Err(SyncError::PairStale) => {
                    self.set_flush_backoff_if_gen(req_gen, FLUSH_AUTH_BACKOFF_SECS);
                    stop_reason = FlushStopReason::PairStale;
                    break;
                }
                Err(SyncError::Forbidden(_)) => {
                    self.set_flush_backoff_if_gen(req_gen, FLUSH_AUTH_BACKOFF_SECS);
                    stop_reason = FlushStopReason::Forbidden;
                    break;
                }
                Err(SyncError::RateLimited { .. }) => {
                    stop_reason = FlushStopReason::RateLimited;
                    break;
                }
                Err(SyncError::ServerError { .. }) | Err(SyncError::Network(_)) => {
                    self.set_flush_backoff_if_gen(req_gen, FLUSH_BACKOFF_SECS);
                    stop_reason = FlushStopReason::ServerOrNetworkError;
                    break;
                }
                Err(SyncError::HttpError { .. }) => {
                    // Malformed 4xx (excluding 401/403/404/429 handled above): drop item so queue isn't wedged.
                    queue.pop_front();
                    dropped_malformed += 1;
                }
                Err(SyncError::InvalidInput(_)) | Err(SyncError::InvalidJson(_)) => {
                    self.set_flush_backoff_if_gen(req_gen, FLUSH_AUTH_BACKOFF_SECS);
                    stop_reason = FlushStopReason::InvalidInput;
                    break;
                }
            }
        }

        FlushOutcome {
            sent,
            dropped_malformed,
            remaining: queue.len(),
            stop_reason,
        }
    }

    pub async fn send_trades(
        &self,
        base_url: &str,
        pair: &str,
        trades: &[crate::gamelog::TradeEvent],
    ) -> Result<TradeResponse, SyncError> {
        let (resp, _sent, err) = self
            .send_trades_with_progress(base_url, pair, trades, None)
            .await;
        if let Some(e) = err {
            Err(e)
        } else {
            Ok(resp)
        }
    }

    pub async fn send_trades_with_progress(
        &self,
        base_url: &str,
        pair: &str,
        trades: &[crate::gamelog::TradeEvent],
        tel: Option<Value>,
    ) -> (TradeResponse, usize, Option<SyncError>) {
        self.send_trades_with_progress_for_gen(base_url, pair, trades, tel, self.pair_gen())
            .await
    }

    pub async fn send_trades_with_progress_for_gen(
        &self,
        base_url: &str,
        pair: &str,
        trades: &[crate::gamelog::TradeEvent],
        tel: Option<Value>,
        req_gen: u64,
    ) -> (TradeResponse, usize, Option<SyncError>) {
        let empty_resp = || TradeResponse {
            web: false,
            saved: 0,
            auto_saved: 0,
            review_queued: None,
            results: Vec::new(),
            raw: Value::Object(Map::new()),
        };
        if trades.is_empty() {
            return (empty_resp(), 0, None);
        }
        if self.pair_gen() != req_gen {
            return (
                empty_resp(),
                0,
                Some(SyncError::InvalidInput("pair changed".into())),
            );
        }

        let base = match normalize_base_url(base_url) {
            Ok(b) => b,
            Err(e) => return (empty_resp(), 0, Some(e)),
        };
        let pair_clean = match validate_pair_nonempty(pair) {
            Ok(p) => p,
            Err(e) => return (empty_resp(), 0, Some(e)),
        };
        let url = format!("{base}/api/pair/trade");

        // Split trades into chunks of at most 30 entries whose serialized JSON stays <= 110,000 bytes
        // (under the server's 30-item array cap and 128,000-byte body cap).
        let mut wrapper_obj = serde_json::json!({
            "pair": pair_clean,
            "ver": crate::APP_VERSION,
            "trades": [],
        });
        if let Some(ref t) = tel {
            if let Some(obj) = wrapper_obj.as_object_mut() {
                obj.insert("tel".to_string(), t.clone());
            }
        }
        let wrapper_bytes = serde_json::to_vec(&wrapper_obj)
            .map(|v| v.len().max(128))
            .unwrap_or(128);

        let mut chunks: Vec<Vec<&crate::gamelog::TradeEvent>> = Vec::new();
        let mut cur_chunk: Vec<&crate::gamelog::TradeEvent> = Vec::new();
        let mut cur_size = wrapper_bytes;

        for trade in trades {
            let item_len = serde_json::to_vec(trade)
                .map(|v| v.len())
                .unwrap_or(MAX_TRADE_PAYLOAD_BYTES);
            let next_size = if cur_chunk.is_empty() {
                wrapper_bytes.saturating_add(item_len)
            } else {
                cur_size.saturating_add(1).saturating_add(item_len)
            };
            if !cur_chunk.is_empty()
                && (cur_chunk.len() >= MAX_TRADES_PER_REQUEST
                    || next_size > MAX_TRADE_PAYLOAD_BYTES)
            {
                chunks.push(std::mem::take(&mut cur_chunk));
                cur_chunk.push(trade);
                cur_size = wrapper_bytes.saturating_add(item_len);
            } else {
                cur_chunk.push(trade);
                cur_size = next_size;
            }
        }
        if !cur_chunk.is_empty() {
            chunks.push(cur_chunk);
        }

        let tel_is_live = tel
            .as_ref()
            .is_some_and(|t| t.get("inGame").and_then(Value::as_bool) != Some(false));

        let mut merged_web = false;
        let mut merged_saved = 0usize;
        let mut merged_auto_saved = 0usize;
        let mut merged_review_queued: Option<usize> = None;
        let mut merged_results = Vec::new();
        let mut last_raw = Value::Object(Map::new());
        let mut sent_trades = 0usize;
        let mut err: Option<SyncError> = None;

        for chunk in chunks {
            if self.pair_gen() != req_gen {
                err = Some(SyncError::InvalidInput("pair changed".into()));
                break;
            }

            let mut payload = serde_json::json!({
                "pair": pair_clean,
                "ver": crate::APP_VERSION,
                "trades": chunk,
            });
            if let Some(ref t) = tel {
                let now_ms = chrono::Utc::now().timestamp_millis();
                let first_loc = chunk.first().map(|tr| tr.loc.trim()).unwrap_or("");
                let any_stale = chunk.iter().any(|tr| {
                    now_ms.saturating_sub(tr.time) > 30_000
                        || tr.time > now_ms.saturating_add(60_000)
                });
                let mixed_locs = chunk
                    .iter()
                    .skip(1)
                    .any(|tr| !tr.loc.trim().eq_ignore_ascii_case(first_loc));
                // Do not attach live station telemetry to delayed or multi-station chunks.
                let chunk_tel = if tel_is_live && (any_stale || mixed_locs) {
                    serde_json::json!({ "inGame": false })
                } else {
                    t.clone()
                };
                if let Some(obj) = payload.as_object_mut() {
                    obj.insert("tel".to_string(), chunk_tel);
                }
            }

            let resp = match self
                .http
                .post(&url)
                .timeout(TRADE_TIMEOUT)
                .json(&payload)
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    self.set_glog_backoff_if_gen(req_gen, GLOG_BACKOFF_SECS);
                    err = Some(SyncError::Network(e.without_url().to_string()));
                    break;
                }
            };

            let status = resp.status().as_u16();
            if (300..400).contains(&status) {
                self.set_glog_backoff_if_gen(req_gen, GLOG_BACKOFF_SECS);
                err = Some(SyncError::Network("unexpected HTTP redirect".into()));
                break;
            }
            if status == 404 {
                self.mark_pair_stale_if_gen(req_gen, false);
                err = Some(SyncError::PairStale);
                break;
            }
            if status == 429 {
                let retry_secs = parse_retry_after_secs(resp.headers());
                let until = Instant::now() + Duration::from_secs(retry_secs);
                {
                    let mut st = self.lock_state();
                    if st.pair_gen == req_gen {
                        st.rate_limit_until = Some(until);
                        st.glog_backoff_until = Some(until);
                    }
                }
                err = Some(SyncError::RateLimited {
                    retry_after_secs: retry_secs,
                });
                break;
            }
            if status == 401 || status == 403 {
                err = Some(SyncError::Forbidden(status));
                break;
            }

            let body_text = match read_bounded_text(resp, MAX_API_BODY_BYTES).await {
                Ok(t) => t,
                Err(e) => {
                    self.set_glog_backoff_if_gen(req_gen, GLOG_BACKOFF_SECS);
                    err = Some(e);
                    break;
                }
            };
            let parsed_opt = parse_json_opt(&body_text);

            if status >= 500 {
                self.set_glog_backoff_if_gen(req_gen, GLOG_BACKOFF_SECS);
                err = Some(SyncError::ServerError {
                    status,
                    message: extract_error_message(parsed_opt.as_ref(), status),
                });
                break;
            }
            if !(200..300).contains(&status) {
                err = Some(SyncError::HttpError {
                    status,
                    message: extract_error_message(parsed_opt.as_ref(), status),
                });
                break;
            }

            let Some(val) = parsed_opt.filter(Value::is_object) else {
                self.set_glog_backoff_if_gen(req_gen, GLOG_BACKOFF_SECS);
                err = Some(SyncError::InvalidJson(
                    "trade response was not a JSON object".into(),
                ));
                break;
            };
            let web = json_bool(val.get("web"));
            {
                let mut st = self.lock_state();
                if st.pair_gen == req_gen {
                    st.glog_backoff_until = None;
                    st.pair_stale = false;
                    st.last_web_true = if web { Some(Instant::now()) } else { None };
                }
            }

            let mut chunk_results = Vec::new();
            let has_results_array = if let Some(arr) = val.get("results").and_then(Value::as_array)
            {
                for entry in arr {
                    let item = entry
                        .get("item")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let action = entry
                        .get("action")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let price = entry.get("price").and_then(Value::as_f64).unwrap_or(0.0);
                    let station = entry
                        .get("station")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let ok = entry.get("ok").map(|v| json_bool(Some(v))).unwrap_or(true);
                    chunk_results.push(TradeResultItem {
                        item,
                        action,
                        price,
                        station,
                        ok,
                    });
                }
                true
            } else {
                false
            };

            let chunk_saved = if has_results_array {
                chunk_results.iter().filter(|r| r.ok).count()
            } else if let Some(n) = val.get("saved").and_then(Value::as_u64) {
                n as usize
            } else {
                chunk.len()
            };
            let chunk_auto_saved = val
                .get("autoSaved")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            if let Some(rq) = val.get("reviewQueued").and_then(Value::as_u64) {
                merged_review_queued =
                    Some(merged_review_queued.unwrap_or(0).saturating_add(rq as usize));
            }

            merged_web = web;
            merged_saved += chunk_saved;
            merged_auto_saved += chunk_auto_saved;
            merged_results.extend(chunk_results);
            last_raw = val;
            sent_trades += chunk.len();
        }

        (
            TradeResponse {
                web: merged_web,
                saved: merged_saved,
                auto_saved: merged_auto_saved,
                review_queued: merged_review_queued,
                results: merged_results,
                raw: last_raw,
            },
            sent_trades,
            err,
        )
    }

    pub async fn get_overlay(&self, base_url: &str, pair: &str) -> Result<Value, SyncError> {
        self.get_overlay_for_gen(base_url, pair, self.pair_gen())
            .await
    }

    pub async fn get_overlay_for_gen(
        &self,
        base_url: &str,
        pair: &str,
        req_gen: u64,
    ) -> Result<Value, SyncError> {
        if self.pair_gen() != req_gen {
            return Err(SyncError::InvalidInput("pair changed".into()));
        }
        let base = normalize_base_url(base_url)?;
        let pair_seg = validate_pair_path_segment(pair)?;
        let url = format!("{base}/api/pair/{pair_seg}/overlay");

        let resp = self
            .http
            .get(&url)
            .header("X-CD-Ver", crate::APP_VERSION)
            .timeout(OVERLAY_TIMEOUT)
            .send()
            .await
            .map_err(|e| SyncError::Network(e.without_url().to_string()))?;

        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            return Err(SyncError::Network("unexpected HTTP redirect".into()));
        }
        if status == 404 {
            self.mark_pair_stale_if_gen(req_gen, true);
            return Err(SyncError::PairStale);
        }
        if status == 403 {
            {
                let mut st = self.lock_state();
                if st.pair_gen == req_gen {
                    st.pair_stale = false;
                    st.ovl_allowed = false;
                }
            }
            return Err(SyncError::Forbidden(403));
        }
        if status == 401 {
            {
                let mut st = self.lock_state();
                if st.pair_gen == req_gen {
                    st.ovl_allowed = false;
                }
            }
            return Err(SyncError::Forbidden(401));
        }
        if status == 429 {
            let retry_secs = parse_retry_after_secs(resp.headers());
            self.set_rate_limit_if_gen(req_gen, retry_secs);
            return Err(SyncError::RateLimited {
                retry_after_secs: retry_secs,
            });
        }

        let body_text = read_bounded_text(resp, MAX_API_BODY_BYTES).await?;
        let parsed_opt = parse_json_opt(&body_text);

        if (200..300).contains(&status) {
            let val = parsed_opt
                .filter(Value::is_object)
                .ok_or_else(|| {
                    SyncError::InvalidJson("overlay response was not a JSON object".into())
                })?;
            let web = json_bool(val.get("web"));
            {
                let mut st = self.lock_state();
                if st.pair_gen == req_gen {
                    st.pair_stale = false;
                    st.ovl_allowed = true;
                    st.last_web_true = if web { Some(Instant::now()) } else { None };
                }
            }
            return Ok(val);
        }

        let msg = extract_error_message(parsed_opt.as_ref(), status);
        if status >= 500 {
            Err(SyncError::ServerError {
                status,
                message: msg,
            })
        } else {
            Err(SyncError::HttpError {
                status,
                message: msg,
            })
        }
    }

    pub async fn post_overlay_cmd(
        &self,
        base_url: &str,
        pair: &str,
        cmd: &str,
        id: Option<&str>,
        from_step: Option<usize>,
    ) -> Result<Value, SyncError> {
        self.post_overlay_cmd_for_gen(base_url, pair, cmd, id, from_step, self.pair_gen())
            .await
    }

    pub async fn post_overlay_cmd_for_gen(
        &self,
        base_url: &str,
        pair: &str,
        cmd: &str,
        id: Option<&str>,
        from_step: Option<usize>,
        req_gen: u64,
    ) -> Result<Value, SyncError> {
        if self.pair_gen() != req_gen {
            return Err(SyncError::InvalidInput("pair changed".into()));
        }
        let base = normalize_base_url(base_url)?;
        let pair_seg = validate_pair_path_segment(pair)?;
        if cmd.trim().is_empty() {
            return Err(SyncError::InvalidInput("empty overlay cmd".into()));
        }
        let url = format!("{base}/api/pair/{pair_seg}/overlay");
        let mut payload = serde_json::json!({
            "cmd": cmd,
            "id": id,
        });
        if let Some(step) = from_step {
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("fromStep".to_string(), Value::from(step));
            }
        }

        let resp = self
            .http
            .post(&url)
            .header("X-CD-Ver", crate::APP_VERSION)
            .timeout(OVERLAY_TIMEOUT)
            .json(&payload)
            .send()
            .await
            .map_err(|e| SyncError::Network(e.without_url().to_string()))?;

        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            return Err(SyncError::Network("unexpected HTTP redirect".into()));
        }
        if status == 401 || status == 403 {
            return Err(SyncError::Forbidden(status));
        }
        if status == 429 {
            let retry_secs = parse_retry_after_secs(resp.headers());
            self.set_rate_limit_if_gen(req_gen, retry_secs);
            return Err(SyncError::RateLimited {
                retry_after_secs: retry_secs,
            });
        }
        if status == 404 {
            // A 404 on `cmd == "pick"` can mean the requested pinned route no longer exists
            // rather than an expired pairing code; inspect the body before marking pair_stale.
            if cmd == "pick" {
                if let Ok(body_text) = read_bounded_text(resp, MAX_API_BODY_BYTES).await {
                    let parsed_opt = parse_json_opt(&body_text);
                    let msg = if parsed_opt.is_some() {
                        extract_error_message(parsed_opt.as_ref(), status)
                    } else if !body_text.trim().is_empty() {
                        body_text.trim().chars().take(200).collect()
                    } else {
                        format!("HTTP {status}")
                    };
                    let low = msg.to_ascii_lowercase();
                    if low.contains("route")
                        && !low.contains("konto")
                        && !low.contains("pair")
                        && !low.contains("code")
                    {
                        return Err(SyncError::HttpError {
                            status,
                            message: msg,
                        });
                    }
                }
            }
            self.mark_pair_stale_if_gen(req_gen, false);
            return Err(SyncError::PairStale);
        }

        let body_text = read_bounded_text(resp, MAX_API_BODY_BYTES).await?;
        let parsed_opt = parse_json_opt(&body_text);

        if (200..300).contains(&status) {
            let val = parsed_opt.filter(Value::is_object).ok_or_else(|| {
                SyncError::InvalidJson("overlay command response was not a JSON object".into())
            })?;
            let web = json_bool(val.get("web"));
            {
                let mut st = self.lock_state();
                if st.pair_gen == req_gen {
                    st.pair_stale = false;
                    st.last_web_true = if web { Some(Instant::now()) } else { None };
                }
            }
            return Ok(val);
        }

        let msg = extract_error_message(parsed_opt.as_ref(), status);
        if status >= 500 {
            Err(SyncError::ServerError {
                status,
                message: msg,
            })
        } else {
            Err(SyncError::HttpError {
                status,
                message: msg,
            })
        }
    }

    pub async fn post_telemetry(
        &self,
        base_url: &str,
        pair: &str,
        payload: &Value,
    ) -> Result<bool, SyncError> {
        self.post_telemetry_for_gen(base_url, pair, payload, self.pair_gen())
            .await
    }

    pub async fn post_telemetry_for_gen(
        &self,
        base_url: &str,
        pair: &str,
        payload: &Value,
        req_gen: u64,
    ) -> Result<bool, SyncError> {
        if self.pair_gen() != req_gen {
            return Err(SyncError::InvalidInput("pair changed".into()));
        }
        let base = normalize_base_url(base_url)?;
        let pair_seg = validate_pair_path_segment(pair)?;
        let url = format!("{base}/api/pair/{pair_seg}/telemetry");

        let mut body = payload.clone();
        if let Some(obj) = body.as_object_mut() {
            obj.entry("ver".to_string())
                .or_insert_with(|| Value::String(crate::APP_VERSION.to_string()));
        }

        let resp = self
            .http
            .post(&url)
            .timeout(TELEMETRY_TIMEOUT)
            .json(&body)
            .send()
            .await
            .map_err(|e| SyncError::Network(e.without_url().to_string()))?;

        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            return Err(SyncError::Network("unexpected HTTP redirect".into()));
        }
        if status == 404 {
            self.mark_pair_stale_if_gen(req_gen, false);
            return Err(SyncError::PairStale);
        }
        if status == 401 || status == 403 {
            return Err(SyncError::Forbidden(status));
        }
        if status == 429 {
            let retry_secs = parse_retry_after_secs(resp.headers());
            self.set_rate_limit_if_gen(req_gen, retry_secs);
            return Err(SyncError::RateLimited {
                retry_after_secs: retry_secs,
            });
        }

        let body_text = read_bounded_text(resp, MAX_API_BODY_BYTES).await?;
        let parsed_opt = parse_json_opt(&body_text);

        if (200..300).contains(&status) {
            let val = parsed_opt.filter(Value::is_object).ok_or_else(|| {
                SyncError::InvalidJson("telemetry response was not a JSON object".into())
            })?;
            let web = json_bool(val.get("web"));
            {
                let mut st = self.lock_state();
                if st.pair_gen == req_gen {
                    st.pair_stale = false;
                    st.last_web_true = if web { Some(Instant::now()) } else { None };
                }
            }
            return Ok(web);
        }

        let msg = extract_error_message(parsed_opt.as_ref(), status);
        if status >= 500 {
            Err(SyncError::ServerError {
                status,
                message: msg,
            })
        } else {
            Err(SyncError::HttpError {
                status,
                message: msg,
            })
        }
    }

    pub async fn fetch_auto_load_data(&self, base_url: &str) -> Result<Value, SyncError> {
        let base = normalize_base_url(base_url)?;
        let url = format!("{base}/api/data");

        let resp = self
            .http
            .get(&url)
            .timeout(AUTO_LOAD_TIMEOUT)
            .send()
            .await
            .map_err(|e| SyncError::Network(e.without_url().to_string()))?;

        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            return Err(SyncError::Network("unexpected HTTP redirect".into()));
        }
        if status == 429 {
            let retry_secs = parse_retry_after_secs(resp.headers());
            self.set_rate_limit(retry_secs);
            return Err(SyncError::RateLimited {
                retry_after_secs: retry_secs,
            });
        }

        let body_text = read_bounded_text(resp, MAX_AUTO_LOAD_BODY_BYTES).await?;
        if !(200..300).contains(&status) {
            let parsed = parse_json_opt(&body_text);
            let msg = extract_error_message(parsed.as_ref(), status);
            return if status >= 500 {
                Err(SyncError::ServerError {
                    status,
                    message: msg,
                })
            } else {
                Err(SyncError::HttpError {
                    status,
                    message: msg,
                })
            };
        }

        let val = serde_json::from_str::<Value>(&body_text)
            .map_err(|e| SyncError::InvalidJson(format!("/api/data JSON error: {e}")))?;
        if !val.is_object() {
            return Err(SyncError::InvalidJson(
                "/api/data response was not a JSON object".into(),
            ));
        }
        Ok(val)
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, SyncState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_rate_limit(&self, secs: u64) {
        self.lock_state().rate_limit_until = Some(Instant::now() + Duration::from_secs(secs));
    }

    fn set_rate_limit_if_gen(&self, expected_gen: u64, secs: u64) {
        let mut st = self.lock_state();
        if st.pair_gen == expected_gen {
            st.rate_limit_until = Some(Instant::now() + Duration::from_secs(secs));
        }
    }

    pub fn set_flush_backoff(&self, secs: u64) {
        self.lock_state().flush_backoff_until = Some(Instant::now() + Duration::from_secs(secs));
    }

    fn set_flush_backoff_if_gen(&self, expected_gen: u64, secs: u64) {
        let mut st = self.lock_state();
        if st.pair_gen == expected_gen {
            st.flush_backoff_until = Some(Instant::now() + Duration::from_secs(secs));
        }
    }

    pub fn clear_flush_backoff(&self) {
        self.lock_state().flush_backoff_until = None;
    }

    #[cfg(test)]
    fn set_glog_backoff(&self, secs: u64) {
        self.lock_state().glog_backoff_until = Some(Instant::now() + Duration::from_secs(secs));
    }

    fn set_glog_backoff_if_gen(&self, expected_gen: u64, secs: u64) {
        let mut st = self.lock_state();
        if st.pair_gen == expected_gen {
            st.glog_backoff_until = Some(Instant::now() + Duration::from_secs(secs));
        }
    }
}

enum PingRole {
    Leader(watch::Sender<Option<PingResult>>),
    Waiter(watch::Receiver<Option<PingResult>>),
}

fn is_deadline_active(deadline: Option<Instant>, now: Instant) -> bool {
    deadline.map(|d| now < d).unwrap_or(false)
}

fn parse_retry_after_secs(headers: &reqwest::header::HeaderMap) -> u64 {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|secs| secs.clamp(5, 600))
        .unwrap_or(RATE_LIMIT_SECS)
}

fn normalize_base_url(raw: &str) -> Result<String, SyncError> {
    let trimmed = raw.trim().trim_end_matches('/');
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return Err(SyncError::InvalidInput(
            "base_url must start with http:// or https://".into(),
        ));
    }
    if trimmed.contains('@') {
        return Err(SyncError::InvalidInput(
            "base_url must not contain userinfo".into(),
        ));
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|_| SyncError::InvalidInput("base_url is not a valid URL".into()))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(SyncError::InvalidInput(
            "base_url must not contain credentials".into(),
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(SyncError::InvalidInput(
            "base_url must not contain query or fragment".into(),
        ));
    }
    let Some(host_str) = parsed.host_str() else {
        return Err(SyncError::InvalidInput("base_url is missing host".into()));
    };
    if parsed.scheme() == "http" {
        let is_loopback = match parsed.domain() {
            Some(d) => d.eq_ignore_ascii_case("localhost"),
            None => {
                if let Ok(ip) = host_str.parse::<std::net::Ipv4Addr>() {
                    ip == std::net::Ipv4Addr::LOCALHOST
                } else if let Some(inner) =
                    host_str.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
                {
                    inner.parse::<std::net::Ipv6Addr>() == Ok(std::net::Ipv6Addr::LOCALHOST)
                } else {
                    false
                }
            }
        };
        if !is_loopback {
            return Err(SyncError::InvalidInput(
                "plaintext http:// is only allowed for loopback hosts".into(),
            ));
        }
    }
    Ok(trimmed.to_string())
}

fn validate_pair_nonempty(pair: &str) -> Result<String, SyncError> {
    let clean = pair.trim();
    if clean.is_empty() {
        return Err(SyncError::InvalidInput("pair code is empty".into()));
    }
    Ok(clean.to_string())
}

/// Ensures pair codes interpolated into `/api/pair/{pair}/...` cannot inject path or query tokens.
fn validate_pair_path_segment(pair: &str) -> Result<String, SyncError> {
    let clean = validate_pair_nonempty(pair)?;
    if !clean.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(SyncError::InvalidInput(
            "pair code contains invalid path characters".into(),
        ));
    }
    Ok(clean)
}

async fn read_bounded_text(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<String, SyncError> {
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| SyncError::Network(e.without_url().to_string()))?
    {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(SyncError::Network(format!(
                "response exceeded {max_bytes} byte limit"
            )));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn parse_json_opt(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    serde_json::from_str::<Value>(trimmed).ok()
}

fn extract_latest_ver(val: &Value) -> Option<String> {
    val.get("latest")
        .or_else(|| val.get("latestVer"))
        .or_else(|| val.get("latest_ver"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn extract_error_message(parsed: Option<&Value>, status: u16) -> String {
    if let Some(v) = parsed {
        if let Some(s) = v
            .get("error")
            .or_else(|| v.get("message"))
            .or_else(|| v.get("note"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return s.to_string();
        }
    }
    format!("HTTP {status}")
}

fn json_bool(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(Value::String(s)) => {
            matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    struct MockReply {
        status: u16,
        body: String,
        delay_ms: u64,
    }

    async fn spawn_mock_server<F>(handler: F) -> (String, Arc<AtomicUsize>)
    where
        F: Fn(String, String, String) -> MockReply + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let count = Arc::new(AtomicUsize::new(0));
        let count_cl = Arc::clone(&count);
        let handler = Arc::new(handler);

        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let c = Arc::clone(&count_cl);
                let h = Arc::clone(&handler);
                tokio::spawn(async move {
                    let mut req_buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let mut header_end = None;
                    let mut content_len = 0usize;

                    loop {
                        let Ok(n) = sock.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        req_buf.extend_from_slice(&tmp[..n]);
                        if header_end.is_none() {
                            if let Some(pos) =
                                req_buf.windows(4).position(|w| w == b"\r\n\r\n")
                            {
                                header_end = Some(pos + 4);
                                let hdr_str =
                                    String::from_utf8_lossy(&req_buf[..pos]).to_string();
                                for line in hdr_str.lines() {
                                    if let Some((k, v)) = line.split_once(':') {
                                        if k.eq_ignore_ascii_case("content-length") {
                                            content_len = v.trim().parse().unwrap_or(0);
                                        }
                                    }
                                }
                            }
                        }
                        if let Some(end) = header_end {
                            if req_buf.len() >= end + content_len {
                                break;
                            }
                        }
                    }

                    let end = header_end.unwrap_or(req_buf.len());
                    let hdr_str = String::from_utf8_lossy(&req_buf[..end]).into_owned();
                    let body_str =
                        String::from_utf8_lossy(&req_buf[end..req_buf.len().min(end + content_len)])
                            .into_owned();
                    let req_line = hdr_str.lines().next().unwrap_or("");
                    let mut parts = req_line.split_whitespace();
                    let method = parts.next().unwrap_or("").to_string();
                    let path = parts.next().unwrap_or("").to_string();

                    c.fetch_add(1, Ordering::SeqCst);
                    let reply = h(method, path, format!("{hdr_str}\n{body_str}"));
                    if reply.delay_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(reply.delay_ms)).await;
                    }
                    let resp = format!(
                        "HTTP/1.1 {} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        reply.status,
                        reply.body.len(),
                        reply.body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        (format!("http://{addr}"), count)
    }

    #[test]
    fn note_web_alive_and_backoff_state_checks() {
        let client = SyncClient::new();
        assert!(client.is_ovl_allowed());
        assert_eq!(client.pair_gen(), 0);
        assert!(!client.web_alive_within(12));
        assert!(!client.note_web_alive(false));
        assert!(client.note_web_alive(true));
        assert!(client.web_alive_within(12));
        // web=false must clear last_web_true
        assert!(!client.note_web_alive(false));
        assert!(!client.web_alive_within(12));

        assert!(client.note_web_alive(true));
        client.set_rate_limit(60);
        assert!(client.is_rate_limited());
        // Queue flush should NOT wake up while rate-limited.
        assert!(!client.note_web_alive(true));

        client.lock_state().rate_limit_until = None;
        client.set_flush_backoff(15);
        assert!(client.is_flush_backed_off());
        assert!(!client.note_web_alive(true));

        client.lock_state().flush_backoff_until = None;
        assert!(client.note_web_alive(true));

        client.set_glog_backoff(15);
        assert!(client.is_glog_backed_off());

        client.set_ovl_allowed(false);
        client.set_flush_backoff(60);
        client.lock_state().pair_stale = true;
        assert!(client.is_pair_stale());
        assert!(client.web_alive_within(12));
        client.clear_pair_stale();
        assert_eq!(client.pair_gen(), 1);
        assert!(!client.is_pair_stale());
        assert!(client.is_ovl_allowed());
        assert!(!client.is_flush_backed_off());
        assert!(!client.web_alive_within(12));
    }

    #[tokio::test]
    async fn single_flight_ping_coalesces_concurrent_callers() {
        let (base, hits) = spawn_mock_server(|_m, path, _raw| {
            assert_eq!(path, "/api/pair/ping");
            MockReply {
                status: 200,
                body: r#"{"web":true,"latest":"2.0.1"}"#.to_string(),
                delay_ms: 80,
            }
        })
        .await;

        let client = SyncClient::new_direct();
        let mut tasks = Vec::new();
        for _ in 0..6 {
            let c = client.clone();
            let u = base.clone();
            tasks.push(tokio::spawn(async move {
                c.ping(&u, "ABCD23456789").await
            }));
        }

        for t in tasks {
            let res = t.await.expect("join").expect("ping ok");
            assert!(res.web);
            assert_eq!(res.latest_ver.as_deref(), Some("2.0.1"));
        }

        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert!(client.web_alive_within(12));
        assert_eq!(client.latest_ver().as_deref(), Some("2.0.1"));
    }

    #[tokio::test]
    async fn ping_handles_429_and_404() {
        let (base429, _) = spawn_mock_server(|_, _, _| MockReply {
            status: 429,
            body: r#"{"error":"slow down"}"#.to_string(),
            delay_ms: 0,
        })
        .await;

        let client = SyncClient::new_direct();
        let err = client.ping(&base429, "ABCD23456789").await.unwrap_err();
        assert!(matches!(err, SyncError::RateLimited { retry_after_secs: 60 }));
        assert!(client.is_rate_limited());

        let (base404, _) = spawn_mock_server(|_, _, _| MockReply {
            status: 404,
            body: r#"{"error":"unknown pair"}"#.to_string(),
            delay_ms: 0,
        })
        .await;
        let err = client.ping(&base404, "ABCD23456789").await.unwrap_err();
        assert!(matches!(err, SyncError::PairStale));
        assert!(client.is_pair_stale());
    }

    #[tokio::test]
    async fn flush_skips_ping_when_web_alive_rewrites_pair_and_pops_malformed() {
        let ping_hits = Arc::new(AtomicUsize::new(0));
        let scan_hits = Arc::new(AtomicUsize::new(0));
        let p_hits = Arc::clone(&ping_hits);
        let s_hits = Arc::clone(&scan_hits);

        let (base, _) = spawn_mock_server(move |_m, path, raw| {
            if path == "/api/pair/ping" {
                p_hits.fetch_add(1, Ordering::SeqCst);
                return MockReply {
                    status: 200,
                    body: r#"{"web":true}"#.to_string(),
                    delay_ms: 0,
                };
            }
            assert_eq!(path, "/api/pair/scan");
            assert!(raw.contains("NEW234567892"), "front pair must be rewritten");
            let idx = s_hits.fetch_add(1, Ordering::SeqCst);
            if idx == 0 {
                // Malformed 400 -> dropped and loop continues
                MockReply {
                    status: 400,
                    body: r#"{"error":"bad payload"}"#.to_string(),
                    delay_ms: 0,
                }
            } else {
                MockReply {
                    status: 200,
                    body: r#"{"web":true,"rows":3}"#.to_string(),
                    delay_ms: 0,
                }
            }
        })
        .await;

        let dir = std::env::temp_dir().join(format!(
            "cd_sync_flush_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let mut q = PendingQueue::load_from(dir.join("pending.json"));
        q.enqueue(serde_json::json!({ "pair": "OLD123456789", "seq": 1 }));
        q.enqueue(serde_json::json!({ "pair": "OLD123456789", "seq": 2 }));

        let client = SyncClient::new_direct();
        client.note_web_alive(true);

        let out = client.flush_pending(&base, "NEW234567892", &mut q).await;
        assert_eq!(ping_hits.load(Ordering::SeqCst), 0);
        assert_eq!(out.dropped_malformed, 1);
        assert_eq!(out.sent, 1);
        assert_eq!(out.remaining, 0);
        assert_eq!(out.stop_reason, FlushStopReason::Completed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn flush_stops_and_sets_backoff_on_500_keeping_item() {
        let (base, _) = spawn_mock_server(|_, path, _| {
            assert_eq!(path, "/api/pair/scan");
            MockReply {
                status: 503,
                body: r#"{"error":"busy"}"#.to_string(),
                delay_ms: 0,
            }
        })
        .await;

        let dir = std::env::temp_dir().join(format!(
            "cd_sync_503_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let mut q = PendingQueue::load_from(dir.join("pending.json"));
        q.enqueue(serde_json::json!({ "pair": "ABCD23456789", "seq": 1 }));

        let client = SyncClient::new_direct();
        client.note_web_alive(true);

        let out = client.flush_pending(&base, "ABCD23456789", &mut q).await;
        assert_eq!(out.sent, 0);
        assert_eq!(out.remaining, 1);
        assert_eq!(out.stop_reason, FlushStopReason::ServerOrNetworkError);
        assert!(client.is_flush_backed_off());

        // Subsequent call must immediately back off without touching network.
        let out2 = client.flush_pending(&base, "ABCD23456789", &mut q).await;
        assert_eq!(out2.stop_reason, FlushStopReason::BackedOff);
        assert_eq!(out2.remaining, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn overlay_and_telemetry_headers_and_path_validation() {
        let (base, _) = spawn_mock_server(|method, path, raw| {
            if path.ends_with("/overlay") {
                assert!(
                    raw.to_ascii_lowercase().contains("x-cd-ver:"),
                    "missing X-CD-Ver header"
                );
                if method == "GET" {
                    return MockReply {
                        status: 200,
                        body: r#"{"web":true,"rev":7}"#.to_string(),
                        delay_ms: 0,
                    };
                }
                return MockReply {
                    status: 200,
                    body: r#"{"web":true,"ok":true}"#.to_string(),
                    delay_ms: 0,
                };
            }
            if path.ends_with("/telemetry") {
                assert!(raw.contains("\"ver\""));
                return MockReply {
                    status: 200,
                    body: r#"{"web":true}"#.to_string(),
                    delay_ms: 0,
                };
            }
            if path == "/api/data" {
                return MockReply {
                    status: 200,
                    body: r#"{"tx":[{"shop":"Area18","autoLoad":true}]}"#.to_string(),
                    delay_ms: 0,
                };
            }
            MockReply {
                status: 404,
                body: "{}".to_string(),
                delay_ms: 0,
            }
        })
        .await;

        let client = SyncClient::new_direct();
        let bad = client.get_overlay(&base, "../admin").await.unwrap_err();
        assert!(matches!(bad, SyncError::InvalidInput(_)));

        let ovl = client.get_overlay(&base, "ABCD23456789").await.expect("ovl");
        assert_eq!(ovl["rev"], 7);
        assert!(client.is_ovl_allowed());

        let cmd = client
            .post_overlay_cmd(&base, "ABCD23456789", "next", Some("r1"), Some(2))
            .await
            .expect("cmd");
        assert_eq!(cmd["ok"], true);

        let web = client
            .post_telemetry(&base, "ABCD23456789", &serde_json::json!({"ship":"C2"}))
            .await
            .expect("tel");
        assert!(web);

        let data = client.fetch_auto_load_data(&base).await.expect("data");
        assert_eq!(data["tx"][0]["autoLoad"], true);
    }

    #[tokio::test]
    async fn flush_stops_and_keeps_item_on_401_403_404_and_429() {
        for (status, expected_reason) in [
            (401u16, FlushStopReason::Forbidden),
            (403u16, FlushStopReason::Forbidden),
            (404u16, FlushStopReason::PairStale),
            (429u16, FlushStopReason::RateLimited),
        ] {
            let (base, _) = spawn_mock_server(move |_, _, _| MockReply {
                status,
                body: r#"{"error":"stop"}"#.to_string(),
                delay_ms: 0,
            })
            .await;

            let dir = std::env::temp_dir().join(format!(
                "cd_sync_stop_{status}_{}_{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            let mut q = PendingQueue::load_from(dir.join("pending.json"));
            q.enqueue(serde_json::json!({ "pair": "ABCD23456789", "seq": 1 }));

            let client = SyncClient::new_direct();
            client.note_web_alive(true);
            let out = client.flush_pending(&base, "ABCD23456789", &mut q).await;
            assert_eq!(out.stop_reason, expected_reason);
            assert_eq!(out.remaining, 1);
            assert_eq!(out.sent, 0);
            if status == 404 {
                assert!(client.is_pair_stale());
            }
            if status == 429 {
                assert!(client.is_rate_limited());
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[tokio::test]
    async fn send_trades_handles_success_404_429_and_5xx_backoffs() {
        let sample = vec![crate::gamelog::TradeEvent {
            kind: "buy".to_string(),
            loc: "Stanton_ArcCorp_Area18".to_string(),
            shop: "TDD_Area18".to_string(),
            guid: "11111111-2222-3333-4444-555555555555".to_string(),
            inv: vec!["Gold".to_string()],
            price: 6100.0,
            qty: 10.0,
            time: 1_700_000_000_000,
            loc_stale: false,
            tel: None,
        }];

        // 200 OK
        let (base_ok, _) = spawn_mock_server(|_, path, raw| {
            assert_eq!(path, "/api/pair/trade");
            assert!(raw.contains("Gold"));
            MockReply {
                status: 200,
                body: r#"{"web":true,"results":[{"item":"Gold","action":"SELLS","price":6100,"station":"Area18","ok":true}]}"#.to_string(),
                delay_ms: 0,
            }
        })
        .await;
        let client = SyncClient::new_direct();
        let res = client
            .send_trades(&base_ok, "ABCD23456789", &sample)
            .await
            .expect("trade ok");
        assert!(res.web);
        assert_eq!(res.saved, 1);
        assert_eq!(res.results.len(), 1);
        assert_eq!(res.results[0].item, "Gold");
        assert!(client.web_alive_within(12));

        // 429 sets both rate_limit_until and glog_backoff_until
        let (base_429, _) = spawn_mock_server(|_, _, _| MockReply {
            status: 429,
            body: r#"{"error":"rate"}"#.to_string(),
            delay_ms: 0,
        })
        .await;
        let c429 = SyncClient::new_direct();
        let e429 = c429
            .send_trades(&base_429, "ABCD23456789", &sample)
            .await
            .unwrap_err();
        assert!(matches!(e429, SyncError::RateLimited { retry_after_secs: 60 }));
        assert!(c429.is_rate_limited());
        assert!(c429.is_glog_backed_off());

        // 503 sets glog_backoff_until without global rate_limit_until
        let (base_503, _) = spawn_mock_server(|_, _, _| MockReply {
            status: 503,
            body: r#"{"error":"down"}"#.to_string(),
            delay_ms: 0,
        })
        .await;
        let c503 = SyncClient::new_direct();
        let e503 = c503
            .send_trades(&base_503, "ABCD23456789", &sample)
            .await
            .unwrap_err();
        assert!(matches!(e503, SyncError::ServerError { status: 503, .. }));
        assert!(c503.is_glog_backed_off());
        assert!(!c503.is_rate_limited());

        // 404 marks pair_stale
        let (base_404, _) = spawn_mock_server(|_, _, _| MockReply {
            status: 404,
            body: r#"{"error":"stale"}"#.to_string(),
            delay_ms: 0,
        })
        .await;
        let c404 = SyncClient::new_direct();
        let e404 = c404
            .send_trades(&base_404, "ABCD23456789", &sample)
            .await
            .unwrap_err();
        assert!(matches!(e404, SyncError::PairStale));
        assert!(c404.is_pair_stale());
    }

    #[tokio::test]
    async fn ping_unlinked_true_sets_pair_stale_and_returns_err() {
        let (base, _) = spawn_mock_server(|_, path, _| {
            assert_eq!(path, "/api/pair/ping");
            MockReply {
                status: 200,
                body: r#"{"web":false,"unlinked":true}"#.to_string(),
                delay_ms: 0,
            }
        })
        .await;

        let client = SyncClient::new_direct();
        client.note_web_alive(true);
        assert!(client.web_alive_within(12));

        let err = client.ping(&base, "ABCD23456789").await.unwrap_err();
        assert!(matches!(err, SyncError::PairStale));
        assert!(client.is_pair_stale());
        assert!(!client.web_alive_within(12));
    }

    #[tokio::test]
    async fn send_trades_empty_results_array_returns_zero_saved() {
        let sample = vec![
            crate::gamelog::TradeEvent {
                kind: "buy".to_string(),
                loc: "Stanton_ArcCorp_Area18".to_string(),
                shop: "TDD_Area18".to_string(),
                guid: "11111111-2222-3333-4444-555555555555".to_string(),
                inv: vec!["Gold".to_string()],
                price: 6100.0,
                qty: 10.0,
                time: 1_700_000_000_000,
                loc_stale: false,
                tel: None,
            },
            crate::gamelog::TradeEvent {
                kind: "sell".to_string(),
                loc: "Stanton_ArcCorp_Area18".to_string(),
                shop: "TDD_Area18".to_string(),
                guid: "22222222-2222-3333-4444-555555555555".to_string(),
                inv: vec!["Beryl".to_string()],
                price: 2900.0,
                qty: 5.0,
                time: 1_700_000_000_500,
                loc_stale: false,
                tel: None,
            },
        ];

        let (base_empty, _) = spawn_mock_server(|_, _, _| MockReply {
            status: 200,
            body: r#"{"web":true,"results":[]}"#.to_string(),
            delay_ms: 0,
        })
        .await;
        let client = SyncClient::new_direct();
        let res = client
            .send_trades(&base_empty, "ABCD23456789", &sample)
            .await
            .expect("empty results ok");
        assert_eq!(res.saved, 0);
        assert!(res.results.is_empty());

        let (base_rejected, _) = spawn_mock_server(|_, _, _| MockReply {
            status: 200,
            body: r#"{"web":true,"results":[{"item":"Gold","ok":false}]}"#.to_string(),
            delay_ms: 0,
        })
        .await;
        let res2 = client
            .send_trades(&base_rejected, "ABCD23456789", &sample)
            .await
            .expect("rejected results ok");
        assert_eq!(res2.saved, 0);
        assert_eq!(res2.results.len(), 1);
    }

    #[tokio::test]
    async fn post_overlay_cmd_pick_404_missing_route_does_not_mark_pair_stale() {
        let (base_route, _) = spawn_mock_server(|_, _, _| MockReply {
            status: 404,
            body: r#"{"error":"Route nicht gefunden"}"#.to_string(),
            delay_ms: 0,
        })
        .await;

        let client = SyncClient::new_direct();
        let err = client
            .post_overlay_cmd(&base_route, "ABCD23456789", "pick", Some("pin-99"), None)
            .await
            .unwrap_err();
        assert_eq!(
            err,
            SyncError::HttpError {
                status: 404,
                message: "Route nicht gefunden".to_string(),
            }
        );
        assert!(!client.is_pair_stale());

        // 404 mentioning pair/code/konto on `pick` still marks pair_stale.
        let (base_pair, _) = spawn_mock_server(|_, _, _| MockReply {
            status: 404,
            body: r#"{"error":"Konto / Pair-Code nicht gefunden"}"#.to_string(),
            delay_ms: 0,
        })
        .await;
        let err_pair = client
            .post_overlay_cmd(&base_pair, "ABCD23456789", "pick", Some("pin-99"), None)
            .await
            .unwrap_err();
        assert!(matches!(err_pair, SyncError::PairStale));
        assert!(client.is_pair_stale());

        // Non-`pick` 404 still marks pair_stale even if body says "route".
        let client2 = SyncClient::new_direct();
        let err_next = client2
            .post_overlay_cmd(&base_route, "ABCD23456789", "next", None, Some(1))
            .await
            .unwrap_err();
        assert!(matches!(err_next, SyncError::PairStale));
        assert!(client2.is_pair_stale());
    }

    #[tokio::test]
    async fn network_errors_never_leak_pair_code_from_url() {
        // Bind then drop an ephemeral port so connect fails immediately.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        drop(listener);
        let dead_base = format!("http://{addr}");
        let secret_pair = "SECRETP4IR99";

        let client = SyncClient::new_direct();
        let err_ovl = client.get_overlay(&dead_base, secret_pair).await.unwrap_err();
        assert!(!err_ovl.to_string().contains(secret_pair), "overlay error leaked pair: {err_ovl}");

        let err_cmd = client
            .post_overlay_cmd(&dead_base, secret_pair, "next", None, None)
            .await
            .unwrap_err();
        assert!(!err_cmd.to_string().contains(secret_pair), "cmd error leaked pair: {err_cmd}");

        let err_tel = client
            .post_telemetry(&dead_base, secret_pair, &serde_json::json!({"ship": "C2"}))
            .await
            .unwrap_err();
        assert!(!err_tel.to_string().contains(secret_pair), "tel error leaked pair: {err_tel}");
    }

    #[tokio::test]
    async fn late_response_from_old_pair_gen_cannot_corrupt_new_pair_state() {
        let (base404, _) = spawn_mock_server(|_, _, _| MockReply {
            status: 404,
            body: r#"{"error":"old pair gone"}"#.to_string(),
            delay_ms: 80,
        })
        .await;

        let client = SyncClient::new_direct();
        let c_bg = client.clone();
        let u_bg = base404.clone();
        let handle = tokio::spawn(async move { c_bg.get_overlay(&u_bg, "OLDPAIR23456").await });

        // Re-pair while old request is in flight.
        tokio::time::sleep(Duration::from_millis(20)).await;
        client.clear_pair_stale();
        assert!(client.note_web_alive(true));
        let new_gen = client.pair_gen();
        assert_eq!(new_gen, 1);

        let err = handle.await.expect("join").unwrap_err();
        assert!(matches!(err, SyncError::PairStale));
        // New pair's state must stay intact!
        assert!(!client.is_pair_stale());
        assert!(client.is_ovl_allowed());
        assert!(client.web_alive_within(12));
    }

    #[tokio::test]
    async fn send_trades_chunks_large_batches_under_110kb_and_merges_fields() {
        let max_body = Arc::new(AtomicUsize::new(0));
        let max_body_cl = Arc::clone(&max_body);
        let chunk_idx = Arc::new(AtomicUsize::new(0));
        let chunk_idx_cl = Arc::clone(&chunk_idx);
        let (base, hits) = spawn_mock_server(move |_, path, raw| {
            assert_eq!(path, "/api/pair/trade");
            let body = raw.split_once("\r\n\r\n\n").map(|(_, b)| b).unwrap_or("");
            let len = body.len();
            max_body_cl.fetch_max(len, Ordering::SeqCst);
            let parsed: Value = serde_json::from_str(body).expect("valid trade json");
            let n = parsed["trades"].as_array().map(Vec::len).unwrap_or(0);
            let idx = chunk_idx_cl.fetch_add(1, Ordering::SeqCst);
            let results: Vec<Value> = (0..n)
                .map(|i| serde_json::json!({"item": format!("Item{i}"), "action": "BUY", "price": 100.0, "station": "Area18", "ok": true}))
                .collect();
            // First chunk reports web=true, later chunks report web=false to prove merged_web tracks latest truth.
            let web_val = idx == 0;
            MockReply {
                status: 200,
                body: serde_json::json!({"web": web_val, "autoSaved": 2, "reviewQueued": 3, "results": results}).to_string(),
                delay_ms: 0,
            }
        })
        .await;

        let big_inv: Vec<String> = (0..40).map(|i| format!("CommodityNameLongEntry_{i:02}_Stanton")).collect();
        let trades: Vec<crate::gamelog::TradeEvent> = (0..80)
            .map(|i| crate::gamelog::TradeEvent {
                kind: "buy".to_string(),
                loc: "Stanton_ArcCorp_Area18".to_string(),
                shop: "TDD_Area18".to_string(),
                guid: "11111111-2222-3333-4444-555555555555".to_string(),
                inv: big_inv.clone(),
                price: 5000.0 + i as f64,
                qty: 10.0,
                time: 1_700_000_000_000 + i,
                loc_stale: false,
                tel: None,
            })
            .collect();

        let client = SyncClient::new_direct();
        let resp = client
            .send_trades(&base, "ABCD23456789", &trades)
            .await
            .expect("chunked send_trades ok");
        let num_reqs = hits.load(Ordering::SeqCst);
        assert!(num_reqs >= 2, "expected chunked requests, got {num_reqs}");
        assert!(
            max_body.load(Ordering::SeqCst) <= MAX_TRADE_PAYLOAD_BYTES,
            "chunk exceeded 110KB cap: {}",
            max_body.load(Ordering::SeqCst)
        );
        assert!(!resp.web, "merged_web must reflect last chunk web=false");
        assert_eq!(resp.saved, 80);
        assert_eq!(resp.results.len(), 80);
        assert_eq!(resp.auto_saved, num_reqs * 2);
        assert_eq!(resp.review_queued, Some(num_reqs * 3));
    }

    #[tokio::test]
    async fn flush_413_retries_once_without_image_and_sets_auth_backoffs() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let att_cl = Arc::clone(&attempts);
        let (base413, _) = spawn_mock_server(move |_, path, raw| {
            assert_eq!(path, "/api/pair/scan");
            let idx = att_cl.fetch_add(1, Ordering::SeqCst);
            if idx == 0 {
                assert!(raw.contains("\"image\""));
                MockReply {
                    status: 413,
                    body: r#"{"error":"payload too large"}"#.to_string(),
                    delay_ms: 0,
                }
            } else {
                assert!(!raw.contains("\"image\""), "retry must strip image");
                MockReply {
                    status: 200,
                    body: r#"{"web":true,"rows":4}"#.to_string(),
                    delay_ms: 0,
                }
            }
        })
        .await;

        let dir = std::env::temp_dir().join(format!(
            "cd_sync_413_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let mut q = PendingQueue::load_from(dir.join("pending.json"));
        q.enqueue(serde_json::json!({ "pair": "ABCD23456789", "image": "base64blob", "rows": [] }));

        let client = SyncClient::new_direct();
        client.note_web_alive(true);
        let out = client.flush_pending(&base413, "ABCD23456789", &mut q).await;
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert_eq!(out.sent, 1);
        assert_eq!(out.dropped_malformed, 0);
        assert_eq!(out.remaining, 0);
        assert_eq!(out.stop_reason, FlushStopReason::Completed);

        // Ping 503 sets 15s flush backoff; ping 404 sets 60s flush backoff
        let (base503, _) = spawn_mock_server(|_, _, _| MockReply {
            status: 503,
            body: r#"{"error":"unavailable"}"#.to_string(),
            delay_ms: 0,
        })
        .await;
        q.enqueue(serde_json::json!({ "pair": "ABCD23456789", "seq": 1 }));
        let c503 = SyncClient::new_direct();
        let o503 = c503.flush_pending(&base503, "ABCD23456789", &mut q).await;
        assert_eq!(o503.stop_reason, FlushStopReason::ServerOrNetworkError);
        assert!(c503.is_flush_backed_off());

        let (base403, _) = spawn_mock_server(|_, _, _| MockReply {
            status: 403,
            body: r#"{"error":"forbidden"}"#.to_string(),
            delay_ms: 0,
        })
        .await;
        let c403 = SyncClient::new_direct();
        let o403 = c403.flush_pending(&base403, "ABCD23456789", &mut q).await;
        assert_eq!(o403.stop_reason, FlushStopReason::Forbidden);
        assert!(c403.is_flush_backed_off());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn captive_portal_html_200_returns_invalid_json_and_preserves_queues() {
        let (base_html, _) = spawn_mock_server(|_, _, _| MockReply {
            status: 200,
            body: "<html><body>Captive Portal Login</body></html>".to_string(),
            delay_ms: 0,
        })
        .await;
        let (base_arr, _) = spawn_mock_server(|_, _, _| MockReply {
            status: 200,
            body: "[]".to_string(),
            delay_ms: 0,
        })
        .await;

        let sample = vec![crate::gamelog::TradeEvent {
            kind: "buy".to_string(),
            loc: "Stanton_ArcCorp_Area18".to_string(),
            shop: "TDD_Area18".to_string(),
            guid: "11111111-2222-3333-4444-555555555555".to_string(),
            inv: vec!["Gold".to_string()],
            price: 6100.0,
            qty: 10.0,
            time: 1_700_000_000_000,
            loc_stale: false,
            tel: None,
        }];

        for base in [&base_html, &base_arr] {
            let client = SyncClient::new_direct();
            assert!(matches!(
                client.ping(base, "ABCD23456789").await,
                Err(SyncError::InvalidJson(_))
            ));
            assert!(matches!(
                client
                    .send_scan(base, &serde_json::json!({"pair":"ABCD23456789"}))
                    .await,
                Err(SyncError::InvalidJson(_))
            ));
            let err = client
                .send_trades(base, "ABCD23456789", &sample)
                .await
                .unwrap_err();
            assert!(matches!(err, SyncError::InvalidJson(_)));
            assert!(client.is_glog_backed_off());
            assert!(matches!(
                client.get_overlay(base, "ABCD23456789").await,
                Err(SyncError::InvalidJson(_))
            ));
            assert!(matches!(
                client
                    .post_overlay_cmd(base, "ABCD23456789", "next", None, None)
                    .await,
                Err(SyncError::InvalidJson(_))
            ));
            assert!(matches!(
                client
                    .post_telemetry(base, "ABCD23456789", &serde_json::json!({"ship": "C2"}))
                    .await,
                Err(SyncError::InvalidJson(_))
            ));
            assert!(matches!(
                client.fetch_auto_load_data(base).await,
                Err(SyncError::InvalidJson(_))
            ));
        }

        // flush_pending must NOT delete queued scans on HTML 200!
        let dir = std::env::temp_dir().join(format!(
            "cd_sync_html_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let mut q = PendingQueue::load_from(dir.join("pending.json"));
        q.enqueue(serde_json::json!({"pair": "ABCD23456789", "seq": 1}));
        let client = SyncClient::new_direct();
        client.note_web_alive(true);
        let out = client.flush_pending(&base_html, "ABCD23456789", &mut q).await;
        assert_eq!(out.sent, 0);
        assert_eq!(out.remaining, 1);
        assert_eq!(out.stop_reason, FlushStopReason::InvalidInput);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn flush_stops_with_web_offline_after_popping_accepted_item_when_web_false() {
        let (base, hits) = spawn_mock_server(|_, path, _| {
            assert_eq!(path, "/api/pair/scan");
            MockReply {
                status: 200,
                body: r#"{"web":false,"rows":2}"#.to_string(),
                delay_ms: 0,
            }
        })
        .await;

        let dir = std::env::temp_dir().join(format!(
            "cd_sync_weboff_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let mut q = PendingQueue::load_from(dir.join("pending.json"));
        q.enqueue(serde_json::json!({"pair": "ABCD23456789", "seq": 1}));
        q.enqueue(serde_json::json!({"pair": "ABCD23456789", "seq": 2}));

        let client = SyncClient::new_direct();
        client.note_web_alive(true);
        let out = client.flush_pending(&base, "ABCD23456789", &mut q).await;
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(out.sent, 1);
        assert_eq!(out.remaining, 1);
        assert_eq!(out.stop_reason, FlushStopReason::WebOffline);
        assert_eq!(q.peek().unwrap()["seq"], 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn note_web_alive_if_gen_and_send_trades_with_progress_partial_chunk() {
        let client = SyncClient::new_direct();
        let gen0 = client.sync_pair_gen();
        assert_eq!(gen0, 0);
        assert!(client.note_web_alive_if_gen(gen0, true));
        assert!(client.web_alive_within(12));
        client.clear_pair_stale();
        let gen1 = client.sync_pair_gen();
        assert_eq!(gen1, 1);
        // Stale gen0 must be ignored.
        assert!(!client.note_web_alive_if_gen(gen0, true));
        assert!(!client.web_alive_within(12));
        assert!(client.note_web_alive_if_gen(gen1, true));
        assert!(client.web_alive_within(12));
        // Stale gen0 false must not wipe gen1's web_alive.
        assert!(!client.note_web_alive_if_gen(gen0, false));
        assert!(client.web_alive_within(12));

        // Partial chunk progress: chunk 1 succeeds, chunk 2 fails with 503.
        let chunk_hit = Arc::new(AtomicUsize::new(0));
        let chunk_hit_cl = Arc::clone(&chunk_hit);
        let (base, _) = spawn_mock_server(move |_, path, raw| {
            assert_eq!(path, "/api/pair/trade");
            let idx = chunk_hit_cl.fetch_add(1, Ordering::SeqCst);
            if idx == 0 {
                let body = raw.split_once("\r\n\r\n\n").map(|(_, b)| b).unwrap_or("");
                let parsed: Value = serde_json::from_str(body).expect("valid json");
                let n = parsed["trades"].as_array().map(Vec::len).unwrap_or(0);
                MockReply {
                    status: 200,
                    body: serde_json::json!({"web": true, "saved": n, "autoSaved": 1, "reviewQueued": 0}).to_string(),
                    delay_ms: 0,
                }
            } else {
                MockReply {
                    status: 503,
                    body: r#"{"error":"overloaded"}"#.to_string(),
                    delay_ms: 0,
                }
            }
        })
        .await;

        let big_inv: Vec<String> = (0..40)
            .map(|i| format!("CommodityNameLongEntry_{i:02}_Stanton"))
            .collect();
        let trades: Vec<crate::gamelog::TradeEvent> = (0..80)
            .map(|i| crate::gamelog::TradeEvent {
                kind: "buy".to_string(),
                loc: "Stanton_ArcCorp_Area18".to_string(),
                shop: "TDD_Area18".to_string(),
                guid: "11111111-2222-3333-4444-555555555555".to_string(),
                inv: big_inv.clone(),
                price: 5000.0 + i as f64,
                qty: 10.0,
                time: 1_700_000_000_000 + i,
                loc_stale: false,
                tel: None,
            })
            .collect();

        let (resp, sent_trades, err) = client
            .send_trades_with_progress(&base, "ABCD23456789", &trades, None)
            .await;
        assert!(sent_trades > 0 && sent_trades < trades.len());
        assert_eq!(resp.saved, sent_trades);
        assert_eq!(resp.auto_saved, 1);
        assert_eq!(resp.review_queued, Some(0));
        assert!(matches!(err, Some(SyncError::ServerError { status: 503, .. })));
        assert!(client.is_glog_backed_off());
    }

    #[tokio::test]
    async fn scan_response_parses_tel_verified_and_station_source_with_legacy_defaults() {
        let (base_new, _) = spawn_mock_server(|_, path, _| {
            assert_eq!(path, "/api/pair/scan");
            MockReply {
                status: 200,
                body: r#"{"web":true,"rows":12,"station":"Area18","telVerified":true,"stationSource":"telemetry"}"#.to_string(),
                delay_ms: 0,
            }
        })
        .await;
        let client = SyncClient::new_direct();
        let resp = client
            .send_scan(&base_new, &serde_json::json!({"pair":"ABCD23456789"}))
            .await
            .expect("scan ok");
        assert!(resp.tel_verified);
        assert_eq!(resp.station_source, "telemetry");

        // Older servers omitting telVerified / stationSource default cleanly.
        let (base_old, _) = spawn_mock_server(|_, _, _| MockReply {
            status: 200,
            body: r#"{"web":true,"rows":5,"station":"Lorville"}"#.to_string(),
            delay_ms: 0,
        })
        .await;
        let resp_old = client
            .send_scan(&base_old, &serde_json::json!({"pair":"ABCD23456789"}))
            .await
            .expect("legacy scan ok");
        assert!(!resp_old.tel_verified);
        assert_eq!(resp_old.station_source, "");
    }

    #[tokio::test]
    async fn send_trades_enforces_30_trade_array_cap_and_attaches_live_tel() {
        let chunk_lens = Arc::new(Mutex::new(Vec::<usize>::new()));
        let chunk_lens_cl = Arc::clone(&chunk_lens);
        let saw_tel = Arc::new(AtomicUsize::new(0));
        let saw_tel_cl = Arc::clone(&saw_tel);

        let (base, hits) = spawn_mock_server(move |_, path, raw| {
            assert_eq!(path, "/api/pair/trade");
            let body = raw.split_once("\r\n\r\n\n").map(|(_, b)| b).unwrap_or("");
            let parsed: Value = serde_json::from_str(body).expect("valid trade json");
            let n = parsed["trades"].as_array().map(Vec::len).unwrap_or(0);
            chunk_lens_cl.lock().unwrap().push(n);
            if parsed["tel"]["loc"] == "Everus Harbor" && parsed["tel"]["inGame"] == true {
                saw_tel_cl.fetch_add(1, Ordering::SeqCst);
            }
            MockReply {
                status: 200,
                body: serde_json::json!({"web": true, "saved": n}).to_string(),
                delay_ms: 0,
            }
        })
        .await;

        // 65 tiny fresh trades (< 15 KB total) must still split into [30, 30, 5] requests with live tel.
        let now_ms = chrono::Utc::now().timestamp_millis();
        let trades: Vec<crate::gamelog::TradeEvent> = (0..65)
            .map(|i| crate::gamelog::TradeEvent {
                kind: "sell".to_string(),
                loc: "Everus".to_string(),
                shop: "Admin".to_string(),
                guid: "11111111-2222-3333-4444-555555555555".to_string(),
                inv: Vec::new(),
                price: 100.0,
                qty: 1.0,
                time: now_ms - 1_000 + i,
                loc_stale: false,
                tel: None,
            })
            .collect();

        let tel = serde_json::json!({
            "loc": "Everus Harbor",
            "locPath": ["Stanton System", "Hurston", "Everus Harbor"],
            "system": "Stanton",
            "inGame": true
        });
        let client = SyncClient::new_direct();
        let (resp, sent, err) = client
            .send_trades_with_progress(&base, "ABCD23456789", &trades, Some(tel))
            .await;
        assert!(err.is_none());
        assert_eq!(sent, 65);
        assert_eq!(resp.saved, 65);
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        assert_eq!(*chunk_lens.lock().unwrap(), vec![30, 30, 5]);
        assert_eq!(saw_tel.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn post_overlay_cmd_sends_from_step_only_when_present() {
        let bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
        let bodies_cl = Arc::clone(&bodies);
        let (base, _) = spawn_mock_server(move |_, _, raw| {
            let body = raw.split_once("\r\n\r\n\n").map(|(_, b)| b).unwrap_or("");
            let parsed: Value = serde_json::from_str(body).expect("valid overlay cmd json");
            bodies_cl.lock().unwrap().push(parsed);
            MockReply {
                status: 200,
                body: r#"{"ok":true,"web":true}"#.to_string(),
                delay_ms: 0,
            }
        })
        .await;

        let client = SyncClient::new_direct();
        client
            .post_overlay_cmd(&base, "ABCD23456789", "next", None, Some(3))
            .await
            .expect("next with fromStep");
        client
            .post_overlay_cmd(&base, "ABCD23456789", "prev", None, Some(0))
            .await
            .expect("prev with fromStep");
        client
            .post_overlay_cmd(&base, "ABCD23456789", "pick", Some("r1"), None)
            .await
            .expect("pick without fromStep");

        let logged = bodies.lock().unwrap();
        assert_eq!(logged.len(), 3);
        assert_eq!(logged[0]["cmd"], "next");
        assert_eq!(logged[0]["fromStep"], 3);
        assert_eq!(logged[1]["cmd"], "prev");
        assert_eq!(logged[1]["fromStep"], 0);
        assert_eq!(logged[2]["cmd"], "pick");
        assert!(logged[2].get("fromStep").is_none());
    }

    async fn spawn_raw_http_server(raw_response: String) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let count = Arc::new(AtomicUsize::new(0));
        let count_cl = Arc::clone(&count);
        let resp_shared = Arc::new(raw_response);
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let c = Arc::clone(&count_cl);
                let r = Arc::clone(&resp_shared);
                tokio::spawn(async move {
                    let mut tmp = [0u8; 2048];
                    let _ = sock.read(&mut tmp).await;
                    c.fetch_add(1, Ordering::SeqCst);
                    let _ = sock.write_all(r.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        (format!("http://{addr}"), count)
    }

    #[test]
    fn normalize_base_url_and_retry_after_hardening() {
        assert_eq!(
            normalize_base_url("https://sccargodeck.com/").unwrap(),
            "https://sccargodeck.com"
        );
        assert_eq!(
            normalize_base_url("http://localhost:8080/").unwrap(),
            "http://localhost:8080"
        );
        assert_eq!(
            normalize_base_url("http://127.0.0.1:8080").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            normalize_base_url("http://[::1]:8080").unwrap(),
            "http://[::1]:8080"
        );

        for bad in [
            "http://sccargodeck.com",
            "http://192.168.1.5:8080",
            "http://127.0.0.2:8080",
            "http://localhost.evil.com",
            "https://user:pass@sccargodeck.com",
            "https://@sccargodeck.com",
            "http://127.0.0.1@evil.com",
            "https://sccargodeck.com?foo=bar",
            "https://sccargodeck.com#frag",
            "ftp://127.0.0.1",
        ] {
            assert!(
                matches!(normalize_base_url(bad), Err(SyncError::InvalidInput(_))),
                "expected InvalidInput for {bad}"
            );
        }

        let mut hdrs = reqwest::header::HeaderMap::new();
        assert_eq!(parse_retry_after_secs(&hdrs), RATE_LIMIT_SECS);
        hdrs.insert(reqwest::header::RETRY_AFTER, "2".parse().unwrap());
        assert_eq!(parse_retry_after_secs(&hdrs), 5);
        hdrs.insert(reqwest::header::RETRY_AFTER, "120".parse().unwrap());
        assert_eq!(parse_retry_after_secs(&hdrs), 120);
        hdrs.insert(reqwest::header::RETRY_AFTER, "9999".parse().unwrap());
        assert_eq!(parse_retry_after_secs(&hdrs), 600);
        hdrs.insert(reqwest::header::RETRY_AFTER, "Wed, 21 Oct 2026 07:28:00 GMT".parse().unwrap());
        assert_eq!(parse_retry_after_secs(&hdrs), RATE_LIMIT_SECS);
    }

    #[tokio::test]
    async fn redirects_return_network_error_and_retry_after_is_honored() {
        let (base_redir, _) = spawn_raw_http_server(
            "HTTP/1.1 302 Found\r\nLocation: https://captive.example/login\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
        )
        .await;

        let client = SyncClient::new_direct();
        assert!(matches!(
            client.ping(&base_redir, "ABCD23456789").await,
            Err(SyncError::Network(ref m)) if m.contains("redirect")
        ));
        assert!(matches!(
            client
                .send_scan(&base_redir, &serde_json::json!({"pair": "ABCD23456789"}))
                .await,
            Err(SyncError::Network(ref m)) if m.contains("redirect")
        ));
        let redir_trade = vec![crate::gamelog::TradeEvent {
            kind: "sell".to_string(),
            loc: "Everus".to_string(),
            shop: "Admin".to_string(),
            guid: "11111111-2222-3333-4444-555555555555".to_string(),
            inv: Vec::new(),
            price: 100.0,
            qty: 1.0,
            time: chrono::Utc::now().timestamp_millis(),
            loc_stale: false,
            tel: None,
        }];
        assert!(matches!(
            client.send_trades(&base_redir, "ABCD23456789", &redir_trade).await,
            Err(SyncError::Network(ref m)) if m.contains("redirect")
        ));
        assert!(client.is_glog_backed_off());
        assert!(matches!(
            client.get_overlay(&base_redir, "ABCD23456789").await,
            Err(SyncError::Network(ref m)) if m.contains("redirect")
        ));
        assert!(matches!(
            client
                .post_overlay_cmd(&base_redir, "ABCD23456789", "next", None, None)
                .await,
            Err(SyncError::Network(ref m)) if m.contains("redirect")
        ));
        assert!(matches!(
            client
                .post_telemetry(&base_redir, "ABCD23456789", &serde_json::json!({"ship": "C2"}))
                .await,
            Err(SyncError::Network(ref m)) if m.contains("redirect")
        ));
        assert!(matches!(
            client.fetch_auto_load_data(&base_redir).await,
            Err(SyncError::Network(ref m)) if m.contains("redirect")
        ));

        // flush_pending must preserve queued scans on 302 redirect (never drop as 4xx).
        let dir = std::env::temp_dir().join(format!(
            "cd_sync_redir_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let mut q = PendingQueue::load_from(dir.join("pending.json"));
        q.enqueue(serde_json::json!({"pair": "ABCD23456789", "seq": 1}));
        client.note_web_alive(true);
        let out = client.flush_pending(&base_redir, "ABCD23456789", &mut q).await;
        assert_eq!(out.remaining, 1);
        assert_eq!(out.dropped_malformed, 0);
        assert_eq!(out.stop_reason, FlushStopReason::ServerOrNetworkError);
        let _ = std::fs::remove_dir_all(&dir);

        // Numeric Retry-After header on 429 overrides default 60s.
        let (base_429, _) = spawn_raw_http_server(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 120\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string(),
        )
        .await;
        let c429 = SyncClient::new_direct();
        let err = c429.ping(&base_429, "ABCD23456789").await.unwrap_err();
        assert_eq!(err, SyncError::RateLimited { retry_after_secs: 120 });
    }

    #[tokio::test]
    async fn for_gen_methods_abort_early_when_pair_gen_changed() {
        let (base, hits) = spawn_mock_server(|_, _, _| MockReply {
            status: 200,
            body: r#"{"web":true}"#.to_string(),
            delay_ms: 0,
        })
        .await;

        let client = SyncClient::new_direct();
        let old_gen = client.pair_gen();
        client.clear_pair_stale();
        assert_ne!(client.pair_gen(), old_gen);

        assert!(matches!(
            client.ping_for_gen(&base, "ABCD23456789", old_gen).await,
            Err(SyncError::InvalidInput(_))
        ));
        assert!(matches!(
            client
                .send_scan_for_gen(&base, &serde_json::json!({"pair": "ABCD23456789"}), old_gen)
                .await,
            Err(SyncError::InvalidInput(_))
        ));
        assert!(matches!(
            client.get_overlay_for_gen(&base, "ABCD23456789", old_gen).await,
            Err(SyncError::InvalidInput(_))
        ));
        assert!(matches!(
            client
                .post_overlay_cmd_for_gen(&base, "ABCD23456789", "next", None, None, old_gen)
                .await,
            Err(SyncError::InvalidInput(_))
        ));
        assert!(matches!(
            client
                .post_telemetry_for_gen(
                    &base,
                    "ABCD23456789",
                    &serde_json::json!({"ship": "C2"}),
                    old_gen
                )
                .await,
            Err(SyncError::InvalidInput(_))
        ));
        let now_ms = chrono::Utc::now().timestamp_millis();
        let sample = vec![crate::gamelog::TradeEvent {
            kind: "sell".to_string(),
            loc: "Everus".to_string(),
            shop: "Admin".to_string(),
            guid: "11111111-2222-3333-4444-555555555555".to_string(),
            inv: Vec::new(),
            price: 100.0,
            qty: 1.0,
            time: now_ms,
            loc_stale: false,
            tel: None,
        }];
        let (_resp, sent, err) = client
            .send_trades_with_progress_for_gen(&base, "ABCD23456789", &sample, None, old_gen)
            .await;
        assert_eq!(sent, 0);
        assert!(matches!(err, Some(SyncError::InvalidInput(_))));
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn send_trades_downgrades_live_tel_for_stale_or_mixed_loc_chunks() {
        let seen_tels = Arc::new(Mutex::new(Vec::<Value>::new()));
        let seen_cl = Arc::clone(&seen_tels);
        let (base, _) = spawn_mock_server(move |_, path, raw| {
            assert_eq!(path, "/api/pair/trade");
            let body = raw.split_once("\r\n\r\n\n").map(|(_, b)| b).unwrap_or("");
            let parsed: Value = serde_json::from_str(body).expect("valid trade json");
            seen_cl.lock().unwrap().push(parsed["tel"].clone());
            MockReply {
                status: 200,
                body: r#"{"web":true,"saved":2}"#.to_string(),
                delay_ms: 0,
            }
        })
        .await;

        let now_ms = chrono::Utc::now().timestamp_millis();
        let live_tel = serde_json::json!({
            "loc": "Everus Harbor",
            "system": "Stanton",
            "inGame": true
        });
        let mk_trade = |loc: &str, time: i64| crate::gamelog::TradeEvent {
            kind: "sell".to_string(),
            loc: loc.to_string(),
            shop: "Admin".to_string(),
            guid: "11111111-2222-3333-4444-555555555555".to_string(),
            inv: Vec::new(),
            price: 100.0,
            qty: 1.0,
            time,
            loc_stale: false,
            tel: None,
        };

        let client = SyncClient::new_direct();

        // 1. Stale trade (> 30s old) overrides live tel with { inGame: false }.
        let stale_batch = vec![mk_trade("Everus", now_ms - 45_000)];
        let (_, _, e1) = client
            .send_trades_with_progress(&base, "ABCD23456789", &stale_batch, Some(live_tel.clone()))
            .await;
        assert!(e1.is_none());

        // 2. Far-future trade (> 60s ahead) overrides live tel with { inGame: false }.
        let future_batch = vec![mk_trade("Everus", now_ms + 90_000)];
        let (_, _, e2) = client
            .send_trades_with_progress(
                &base,
                "ABCD23456789",
                &future_batch,
                Some(live_tel.clone()),
            )
            .await;
        assert!(e2.is_none());

        // 3. Mixed locations in the same chunk override live tel with { inGame: false }.
        let mixed_batch = vec![
            mk_trade("Everus", now_ms - 1_000),
            mk_trade("Lorville", now_ms - 500),
        ];
        let (_, _, e3) = client
            .send_trades_with_progress(&base, "ABCD23456789", &mixed_batch, Some(live_tel.clone()))
            .await;
        assert!(e3.is_none());

        // 4. Fresh trades at the same location preserve live tel.
        let fresh_batch = vec![
            mk_trade("Everus", now_ms - 2_000),
            mk_trade("everus", now_ms - 1_000),
        ];
        let (_, _, e4) = client
            .send_trades_with_progress(&base, "ABCD23456789", &fresh_batch, Some(live_tel.clone()))
            .await;
        assert!(e4.is_none());

        let logged = seen_tels.lock().unwrap();
        assert_eq!(logged.len(), 4);
        assert_eq!(logged[0], serde_json::json!({ "inGame": false }));
        assert_eq!(logged[1], serde_json::json!({ "inGame": false }));
        assert_eq!(logged[2], serde_json::json!({ "inGame": false }));
        assert_eq!(logged[3], live_tel);
    }
}
