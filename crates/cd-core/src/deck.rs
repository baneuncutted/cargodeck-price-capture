use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};

const MAX_CONCURRENT_CONNS: usize = 16;
const MAX_CONN_PER_IP: usize = 6;
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(3);
const BODY_READ_TIMEOUT: Duration = Duration::from_secs(3);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 8 * 1024;

const DECK_HTML: &[u8] = include_bytes!("../../../deck-ui.html");

const MANIFEST_BYTES: &[u8] = br##"{"name":"Cargo Deck Flight Deck","short_name":"CargoDeck","start_url":"/","scope":"/","display":"fullscreen","display_override":["fullscreen","standalone"],"orientation":"any","background_color":"#070708","theme_color":"#070708","icons":[{"src":"/icon.svg","sizes":"any","type":"image/svg+xml","purpose":"any maskable"}]}"##;

const ICON_SVG_BYTES: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" fill="none"><rect width="64" height="64" rx="14" fill="#101012"/><rect x="10" y="10" width="19" height="19" rx="4" fill="#f3f3f4"/><rect x="35" y="10" width="19" height="19" rx="4" fill="#e2a84b"/><rect x="10" y="35" width="19" height="19" rx="4" fill="#f3f3f4"/><rect x="36.5" y="36.5" width="16" height="16" rx="3.5" stroke="#f3f3f4" stroke-opacity=".38" stroke-width="3"/></svg>"##;

const EXCLUDED_NIC_KEYWORDS: &[&str] = &[
    "vpn",
    "wireguard",
    "tailscale",
    "zerotier",
    "openvpn",
    "wintun",
    "tunnel",
    "utun",
    "tap-",
    "hamachi",
    "radmin",
    "nordlynx",
    "mullvad",
    "virtual",
    "vethernet",
    "hyper-v",
    "wsl",
    "vmware",
    "vbox",
    "virtualbox",
    "docker",
    "loopback",
];

fn lookup_font(name: &str) -> Option<&'static [u8]> {
    match name {
        "inter-400.woff2" => Some(include_bytes!("../../../fonts/inter-400.woff2")),
        "inter-500.woff2" => Some(include_bytes!("../../../fonts/inter-500.woff2")),
        "inter-600.woff2" => Some(include_bytes!("../../../fonts/inter-600.woff2")),
        "inter-700.woff2" => Some(include_bytes!("../../../fonts/inter-700.woff2")),
        "jbmono-400.woff2" => Some(include_bytes!("../../../fonts/jbmono-400.woff2")),
        "jbmono-600.woff2" => Some(include_bytes!("../../../fonts/jbmono-600.woff2")),
        _ => None,
    }
}

fn deserialize_null_default<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, Deserialize)]
pub struct DeckCmd {
    pub cmd: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub reason: String,
}

pub type StateCallback = Arc<dyn Fn() -> Value + Send + Sync>;
pub type CmdCallback = Arc<dyn Fn(DeckCmd) -> Value + Send + Sync>;
pub type AsyncCmdCallback =
    Arc<dyn Fn(DeckCmd) -> Pin<Box<dyn Future<Output = Value> + Send>> + Send + Sync>;

pub struct DeckServerHandle {
    pub port: u16,
    pub lan: bool,
    pub token: String,
    pub lan_ip: String,
    shutdown: watch::Sender<bool>,
    accept_task: Option<tokio::task::JoinHandle<()>>,
}

impl fmt::Debug for DeckServerHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeckServerHandle")
            .field("port", &self.port)
            .field("lan", &self.lan)
            .field("lan_ip", &self.lan_ip)
            .field("token", &"<redacted>")
            .finish()
    }
}

impl DeckServerHandle {
    fn host(&self) -> &str {
        if self.lan {
            &self.lan_ip
        } else {
            "127.0.0.1"
        }
    }

    pub fn url(&self) -> String {
        format!("http://{}:{}/#t={}", self.host(), self.port, self.token)
    }

    /// Redacted base URL without the `#t=` fragment token for safe on-screen / OBS display.
    pub fn display_url(&self) -> String {
        format!("http://{}:{}/", self.host(), self.port)
    }

    pub fn stop(self) {
        let _ = self.shutdown.send(true);
    }

    /// Gracefully stops the accept loop and waits up to 500 ms for the listening socket to close
    /// so immediate rebinds (e.g. toggling `deck_lan`) do not race into `EADDRINUSE`.
    pub async fn stop_async(mut self) {
        let _ = self.shutdown.send(true);
        if let Some(handle) = self.accept_task.take() {
            let abort = handle.abort_handle();
            if tokio::time::timeout(Duration::from_millis(500), handle)
                .await
                .is_err()
            {
                abort.abort();
            }
        }
    }
}

impl Drop for DeckServerHandle {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
    }
}

struct ServerShared {
    // Immutable Arc avoids any race with concurrent auth readers during shutdown.
    token_bytes: Arc<Vec<u8>>,
    on_state: StateCallback,
    on_cmd: AsyncCmdCallback,
}

struct IpConnGuard {
    map: Arc<Mutex<HashMap<IpAddr, usize>>>,
    ip: IpAddr,
}

impl IpConnGuard {
    fn try_acquire(map: Arc<Mutex<HashMap<IpAddr, usize>>>, ip: IpAddr) -> Option<Self> {
        let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
        let cur = guard.get(&ip).copied().unwrap_or(0);
        if cur >= MAX_CONN_PER_IP {
            return None;
        }
        guard.insert(ip, cur + 1);
        drop(guard);
        Some(Self { map, ip })
    }
}

impl Drop for IpConnGuard {
    fn drop(&mut self) {
        let mut guard = self.map.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cur) = guard.get_mut(&self.ip) {
            if *cur <= 1 {
                guard.remove(&self.ip);
            } else {
                *cur -= 1;
            }
        }
    }
}

/// Generates a 32-char lowercase hex ephemeral token backed by OS CSPRNG.
fn generate_token() -> io::Result<String> {
    let mut raw = [0u8; 16];
    getrandom::getrandom(&mut raw).map_err(|e| io::Error::other(e.to_string()))?;
    let tok = hex::encode(raw);
    for b in &mut raw {
        // Best-effort stack wipe so raw entropy does not linger after hex encoding.
        unsafe { core::ptr::write_volatile(b, 0) };
    }
    Ok(tok)
}

fn auth_ok(got: &str, expected: &[u8]) -> bool {
    if got.is_empty() || expected.is_empty() {
        return false;
    }
    let bytes = got.as_bytes();
    bytes.len() == expected.len() && bool::from(bytes.ct_eq(expected))
}

fn is_valid_deck_cmd(cmd: &str) -> bool {
    matches!(cmd, "scan" | "prev" | "next" | "recalc" | "loss" | "crash_ack")
}

fn is_sensitive_deck_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "uec" | "tel_pass" | "telpass" | "passphrase"
    )
}

/// Defense-in-depth scrub ensuring wallet balances and telemetry passphrases never leave the host.
pub fn strip_sensitive_deck_fields(v: &mut Value) {
    match v {
        Value::Object(map) => {
            map.retain(|k, _| !is_sensitive_deck_key(k));
            for val in map.values_mut() {
                strip_sensitive_deck_fields(val);
            }
        }
        Value::Array(arr) => {
            for item in arr.iter_mut() {
                strip_sensitive_deck_fields(item);
            }
        }
        _ => {}
    }
}

pub async fn start_deck_server(
    port: u16,
    lan: bool,
    on_state: StateCallback,
    on_cmd: CmdCallback,
) -> io::Result<DeckServerHandle> {
    let async_cmd: AsyncCmdCallback = Arc::new(move |cmd| {
        let res = on_cmd(cmd);
        Box::pin(async move { res })
    });
    start_deck_server_async(port, lan, on_state, async_cmd).await
}

pub async fn start_deck_server_async(
    port: u16,
    lan: bool,
    on_state: StateCallback,
    on_cmd: AsyncCmdCallback,
) -> io::Result<DeckServerHandle> {
    let bind_ip = if lan {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };

    let listener = if port == 0 {
        TcpListener::bind(SocketAddr::from((bind_ip, 0))).await?
    } else {
        match TcpListener::bind(SocketAddr::from((bind_ip, port))).await {
            Ok(l) => l,
            Err(_) => TcpListener::bind(SocketAddr::from((bind_ip, 0))).await?,
        }
    };
    let actual_port = listener.local_addr()?.port();

    let token = generate_token()?;
    let lan_ip = if lan {
        local_lan_ip()
    } else {
        "127.0.0.1".to_string()
    };

    let shared = Arc::new(ServerShared {
        token_bytes: Arc::new(token.as_bytes().to_vec()),
        on_state,
        on_cmd,
    });
    let conn_sem = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNS));
    let conn_per_ip = Arc::new(Mutex::new(HashMap::<IpAddr, usize>::new()));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let accept_task = tokio::spawn(accept_loop(
        listener,
        shared,
        conn_sem,
        conn_per_ip,
        shutdown_rx,
    ));

    Ok(DeckServerHandle {
        port: actual_port,
        lan,
        token,
        lan_ip,
        shutdown: shutdown_tx,
        accept_task: Some(accept_task),
    })
}

async fn wait_shutdown(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    loop {
        match rx.changed().await {
            Ok(()) => {
                if *rx.borrow() {
                    return;
                }
            }
            Err(_) => return,
        }
    }
}

async fn accept_loop(
    listener: TcpListener,
    shared: Arc<ServerShared>,
    conn_sem: Arc<Semaphore>,
    conn_per_ip: Arc<Mutex<HashMap<IpAddr, usize>>>,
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
            accept_res = listener.accept() => {
                match accept_res {
                    Ok((stream, peer_addr)) => {
                        let Ok(permit) = Arc::clone(&conn_sem).try_acquire_owned() else {
                            drop(stream);
                            continue;
                        };
                        let Some(ip_guard) = IpConnGuard::try_acquire(Arc::clone(&conn_per_ip), peer_addr.ip()) else {
                            drop(permit);
                            drop(stream);
                            continue;
                        };
                        let shared = Arc::clone(&shared);
                        let mut conn_shutdown = shutdown_rx.clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            let _ip_guard = ip_guard;
                            tokio::select! {
                                biased;
                                _ = wait_shutdown(&mut conn_shutdown) => {}
                                _ = tokio::time::timeout(REQUEST_TIMEOUT, handle_client(stream, &shared)) => {}
                            }
                        });
                    }
                    Err(_) => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                }
            }
        }
    }
    drop(listener);
}

fn find_header_end(buf: &[u8], start: usize) -> Option<usize> {
    if buf.len() < 4 || start + 4 > buf.len() {
        return None;
    }
    buf[start..]
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|pos| start + pos)
}

async fn handle_client(mut stream: TcpStream, shared: &ServerShared) {
    let mut buf = vec![0u8; MAX_HEADER_BYTES];
    let mut got = 0usize;
    let mut hdr_end: Option<usize> = None;

    let read_headers = async {
        while got < buf.len() {
            let n = match stream.read(&mut buf[got..]).await {
                Ok(0) => return Ok(false),
                Ok(n) => n,
                Err(_) => return Ok(false),
            };
            let scan_from = got.saturating_sub(3);
            got += n;
            if let Some(pos) = find_header_end(&buf[..got], scan_from) {
                hdr_end = Some(pos);
                return Ok(true);
            }
        }
        Ok::<bool, ()>(true)
    };

    match tokio::time::timeout(HEADER_READ_TIMEOUT, read_headers).await {
        Ok(Ok(true)) => {}
        _ => return,
    }

    let Some(hdr_end) = hdr_end else {
        let _ = write_resp(
            &mut stream,
            431,
            "Request Header Fields Too Large",
            "text/plain",
            b"headers too large",
            "no-store",
        )
        .await;
        return;
    };

    let hdr_text = String::from_utf8_lossy(&buf[..hdr_end]);
    let mut lines = hdr_text.split("\r\n");
    let Some(first_line) = lines.next() else {
        return;
    };
    let mut req_parts = first_line.split(' ');
    let (Some(method), Some(raw_path)) = (req_parts.next(), req_parts.next()) else {
        return;
    };
    let path_no_frag = raw_path.split('#').next().unwrap_or(raw_path);
    let path = path_no_frag.split('?').next().unwrap_or(path_no_frag);

    let mut deck_tok = "";
    let mut raw_content_len: Option<&str> = None;
    let mut dup_content_len = false;
    let mut has_transfer_enc = false;

    for line in lines {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let k = k.trim();
        if k.is_empty() {
            continue;
        }
        let v = v.trim();
        if k.eq_ignore_ascii_case("X-Deck-Token") {
            deck_tok = v;
        } else if k.eq_ignore_ascii_case("Content-Length") {
            if raw_content_len.is_some() {
                dup_content_len = true;
            }
            raw_content_len = Some(v);
        } else if k.eq_ignore_ascii_case("Transfer-Encoding") {
            has_transfer_enc = true;
        }
    }

    if method == "GET" && (path == "/" || path == "/index.html") {
        let _ = write_resp_extra(
            &mut stream,
            200,
            "OK",
            "text/html; charset=utf-8",
            DECK_HTML,
            "no-store",
            "X-Frame-Options: DENY\r\n",
        )
        .await;
        return;
    }

    if method == "GET" && path == "/manifest.webmanifest" {
        let _ = write_resp(
            &mut stream,
            200,
            "OK",
            "application/manifest+json; charset=utf-8",
            MANIFEST_BYTES,
            "public, max-age=3600",
        )
        .await;
        return;
    }

    if method == "GET" && path == "/icon.svg" {
        let _ = write_resp(
            &mut stream,
            200,
            "OK",
            "image/svg+xml",
            ICON_SVG_BYTES,
            "public, max-age=86400",
        )
        .await;
        return;
    }

    if method == "GET" {
        if let Some(font_name) = path.strip_prefix("/fonts/") {
            if let Some(font_bytes) = lookup_font(font_name) {
                let _ = write_resp(
                    &mut stream,
                    200,
                    "OK",
                    "font/woff2",
                    font_bytes,
                    "public, max-age=86400",
                )
                .await;
            } else {
                let _ = write_resp(
                    &mut stream,
                    404,
                    "Not Found",
                    "text/plain",
                    b"not found",
                    "no-store",
                )
                .await;
            }
            return;
        }
    }

    if method == "GET" && path == "/api/deck/state" {
        if !auth_ok(deck_tok, &shared.token_bytes) {
            let _ = write_resp(
                &mut stream,
                401,
                "Unauthorized",
                "application/json",
                br#"{"error":"unauthorized"}"#,
                "no-store",
            )
            .await;
            return;
        }
        let mut state = (shared.on_state)();
        strip_sensitive_deck_fields(&mut state);
        let body = serde_json::to_vec(&state).unwrap_or_else(|_| b"{}".to_vec());
        let _ = write_resp(
            &mut stream,
            200,
            "OK",
            "application/json; charset=utf-8",
            &body,
            "no-store",
        )
        .await;
        return;
    }

    if method == "POST" && path == "/api/deck/cmd" {
        if !auth_ok(deck_tok, &shared.token_bytes) {
            let _ = write_resp(
                &mut stream,
                401,
                "Unauthorized",
                "application/json",
                br#"{"error":"unauthorized"}"#,
                "no-store",
            )
            .await;
            return;
        }
        if dup_content_len || has_transfer_enc {
            let _ = write_resp(
                &mut stream,
                400,
                "Bad Request",
                "application/json",
                br#"{"error":"bad framing"}"#,
                "no-store",
            )
            .await;
            return;
        }

        let content_len: usize = match raw_content_len {
            None => 0,
            Some(raw_cl) => {
                if raw_cl.is_empty() || !raw_cl.bytes().all(|b| b.is_ascii_digit()) {
                    let _ = write_resp(
                        &mut stream,
                        400,
                        "Bad Request",
                        "application/json",
                        br#"{"error":"bad length"}"#,
                        "no-store",
                    )
                    .await;
                    return;
                }
                match raw_cl.parse::<usize>() {
                    Ok(n) if n <= MAX_BODY_BYTES => n,
                    Ok(_) => {
                        let _ = write_resp(
                            &mut stream,
                            413,
                            "Payload Too Large",
                            "application/json",
                            br#"{"error":"payload too large"}"#,
                            "no-store",
                        )
                        .await;
                        return;
                    }
                    Err(_) => {
                        let _ = write_resp(
                            &mut stream,
                            400,
                            "Bad Request",
                            "application/json",
                            br#"{"error":"bad length"}"#,
                            "no-store",
                        )
                        .await;
                        return;
                    }
                }
            }
        };

        let body_start = hdr_end + 4;
        let mut body_buf = vec![0u8; content_len];
        let mut have = content_len.min(got.saturating_sub(body_start));
        if have > 0 {
            body_buf[..have].copy_from_slice(&buf[body_start..body_start + have]);
        }
        if have < content_len {
            let read_body = async {
                while have < content_len {
                    match stream.read(&mut body_buf[have..]).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => have += n,
                    }
                }
            };
            if tokio::time::timeout(BODY_READ_TIMEOUT, read_body)
                .await
                .is_err()
            {
                let _ = write_resp(
                    &mut stream,
                    408,
                    "Request Timeout",
                    "application/json",
                    br#"{"error":"body timeout"}"#,
                    "no-store",
                )
                .await;
                return;
            }
        }
        if have < content_len {
            let _ = write_resp(
                &mut stream,
                400,
                "Bad Request",
                "application/json",
                br#"{"error":"truncated body"}"#,
                "no-store",
            )
            .await;
            return;
        }

        let raw_slice: &[u8] = if content_len > 0 { &body_buf } else { b"{}" };
        let parsed: Value = match serde_json::from_slice(raw_slice) {
            Ok(v) => v,
            Err(_) => {
                let _ = write_resp(
                    &mut stream,
                    400,
                    "Bad Request",
                    "application/json",
                    br#"{"error":"invalid json"}"#,
                    "no-store",
                )
                .await;
                return;
            }
        };
        if !parsed.is_object() {
            let _ = write_resp(
                &mut stream,
                400,
                "Bad Request",
                "application/json",
                br#"{"error":"expected object"}"#,
                "no-store",
            )
            .await;
            return;
        }
        let deck_cmd: DeckCmd = match serde_json::from_value(parsed) {
            Ok(c) => c,
            Err(_) => {
                let _ = write_resp(
                    &mut stream,
                    400,
                    "Bad Request",
                    "application/json",
                    br#"{"error":"bad cmd"}"#,
                    "no-store",
                )
                .await;
                return;
            }
        };
        if !is_valid_deck_cmd(&deck_cmd.cmd) {
            let _ = write_resp(
                &mut stream,
                400,
                "Bad Request",
                "application/json",
                br#"{"error":"unknown cmd"}"#,
                "no-store",
            )
            .await;
            return;
        }

        let mut res = (shared.on_cmd)(deck_cmd).await;
        strip_sensitive_deck_fields(&mut res);
        let body = serde_json::to_vec(&res).unwrap_or_else(|_| br#"{"ok":true}"#.to_vec());
        let _ = write_resp(
            &mut stream,
            200,
            "OK",
            "application/json; charset=utf-8",
            &body,
            "no-store",
        )
        .await;
        return;
    }

    let _ = write_resp(
        &mut stream,
        404,
        "Not Found",
        "text/plain",
        b"not found",
        "no-store",
    )
    .await;
}

async fn write_resp(
    stream: &mut TcpStream,
    code: u16,
    reason: &str,
    ctype: &str,
    body: &[u8],
    cache: &str,
) -> io::Result<()> {
    write_resp_extra(stream, code, reason, ctype, body, cache, "").await
}

async fn write_resp_extra(
    stream: &mut TcpStream,
    code: u16,
    reason: &str,
    ctype: &str,
    body: &[u8],
    cache: &str,
    extra_headers: &str,
) -> io::Result<()> {
    let hdr = format!(
        "HTTP/1.1 {code} {reason}\r\n\
         Content-Type: {ctype}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: {cache}\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Referrer-Policy: no-referrer\r\n\
         {extra_headers}\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(hdr.as_bytes()).await?;
    if !body.is_empty() {
        stream.write_all(body).await?;
    }
    stream.flush().await?;
    let _ = stream.shutdown().await;
    Ok(())
}

/// Encodes `text` as an ISO-18004 ECC-L QR code matrix returning `(width, row_major_dark_modules)`.
pub fn generate_qr_modules(text: &str) -> Option<(usize, Vec<bool>)> {
    if text.is_empty() {
        return None;
    }
    let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::L)
        .ok()?;
    let width = code.width();
    let modules = code
        .into_colors()
        .into_iter()
        .map(|c| c == qrcode::Color::Dark)
        .collect();
    Some((width, modules))
}

#[derive(Debug, Clone)]
struct LanCandidate {
    ip: Ipv4Addr,
    is_eth: bool,
    is_wifi: bool,
    has_gw: bool,
}

fn is_private_rfc1918(b: [u8; 4]) -> bool {
    b[0] == 10 || (b[0] == 172 && (16..=31).contains(&b[1])) || (b[0] == 192 && b[1] == 168)
}

fn is_usable_ipv4(b: [u8; 4]) -> bool {
    b[0] != 0 && b[0] != 127 && !(b[0] == 169 && b[1] == 254)
}

fn is_cgnat(b: [u8; 4]) -> bool {
    b[0] == 100 && (64..=127).contains(&b[1])
}

fn is_excluded_nic_meta(meta: &str) -> bool {
    let lower = meta.to_ascii_lowercase();
    EXCLUDED_NIC_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

fn score_lan_candidate(c: &LanCandidate, udp_ip: Option<Ipv4Addr>) -> i32 {
    let b = c.ip.octets();
    let mut score = 0;
    if is_private_rfc1918(b) {
        score += 100;
    }
    if c.is_eth || c.is_wifi {
        score += 50;
    }
    if c.has_gw {
        score += 20;
    }
    if udp_ip == Some(c.ip) {
        score += 10;
    }
    if c.is_eth {
        score += 2;
    } else if c.is_wifi {
        score += 1;
    }
    score
}

fn select_best_lan_ip(
    candidates: Result<&[LanCandidate], ()>,
    udp_ip: Option<Ipv4Addr>,
) -> String {
    match candidates {
        Ok(list) => {
            let mut best: Option<(i32, Ipv4Addr)> = None;
            for c in list {
                if !is_usable_ipv4(c.ip.octets()) {
                    continue;
                }
                let score = score_lan_candidate(c, udp_ip);
                if best.is_none_or(|(best_score, _)| score > best_score) {
                    best = Some((score, c.ip));
                }
            }
            if let Some((_, ip)) = best {
                return ip.to_string();
            }
            // Enumeration succeeded with 0 physical NICs: never leak a VPN/virtual IP via UDP fallback.
            "127.0.0.1".to_string()
        }
        Err(()) => {
            if let Some(ip) =
                udp_ip.filter(|ip| is_usable_ipv4(ip.octets()) && !is_cgnat(ip.octets()))
            {
                return ip.to_string();
            }
            "127.0.0.1".to_string()
        }
    }
}

fn probe_udp_local_ip() -> Option<Ipv4Addr> {
    // UDP connect only queries the OS routing table; no packets are emitted on the wire.
    let sock = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))).ok()?;
    sock.connect("192.0.2.1:80").ok()?;
    match sock.local_addr().ok()? {
        SocketAddr::V4(v4) => Some(*v4.ip()),
        SocketAddr::V6(_) => None,
    }
}

/// Discovers the best physical LAN IPv4 address while ignoring VPN/virtual adapters.
pub fn local_lan_ip() -> String {
    let udp_ip = probe_udp_local_ip();
    let candidates = platform_net::collect_lan_candidates();
    select_best_lan_ip(candidates.as_deref().map_err(|&e| e), udp_ip)
}

#[cfg(unix)]
mod platform_net {
    use super::{is_excluded_nic_meta, is_usable_ipv4, LanCandidate};
    use std::collections::HashSet;
    use std::ffi::CStr;
    use std::fs;
    use std::net::Ipv4Addr;
    use std::path::Path;

    struct IfAddrsGuard(*mut libc::ifaddrs);

    impl Drop for IfAddrsGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { libc::freeifaddrs(self.0) };
            }
        }
    }

    fn default_gateway_ifaces() -> HashSet<String> {
        let mut set = HashSet::new();
        let Ok(content) = fs::read_to_string("/proc/net/route") else {
            return set;
        };
        for line in content.lines().skip(1) {
            let mut cols = line.split_whitespace();
            let (Some(iface), Some(dest), Some(gw), Some(flags_hex)) =
                (cols.next(), cols.next(), cols.next(), cols.next())
            else {
                continue;
            };
            if dest == "00000000" && gw != "00000000" {
                if let Ok(flags) = u32::from_str_radix(flags_hex, 16) {
                    // RTF_GATEWAY = 0x2
                    if (flags & 0x2) != 0 {
                        set.insert(iface.to_string());
                    }
                }
            }
        }
        set
    }

    pub(super) fn is_linux_virtual_prefix(name_lower: &str) -> bool {
        const PREFIXES: &[&str] = &[
            "veth",
            "virbr",
            "tun",
            "wg",
            "br-",
            "podman",
            "cni",
            "flannel",
            "lxc",
            "lxd",
            "incus",
            "waydroid",
            "tap",
            "zt",
            "dummy",
        ];
        PREFIXES.iter().any(|p| name_lower.starts_with(p))
    }

    pub(super) fn collect_lan_candidates() -> Result<Vec<LanCandidate>, ()> {
        let gw_ifaces = default_gateway_ifaces();
        let mut addrs: *mut libc::ifaddrs = std::ptr::null_mut();
        if unsafe { libc::getifaddrs(&mut addrs) } != 0 || addrs.is_null() {
            return Err(());
        }
        let _guard = IfAddrsGuard(addrs);

        let mut out = Vec::new();
        let mut cur = addrs;
        let mut steps = 0usize;
        while !cur.is_null() && steps < 4096 {
            steps += 1;
            let ifa = unsafe { &*cur };
            cur = ifa.ifa_next;

            if ifa.ifa_name.is_null() || ifa.ifa_addr.is_null() {
                continue;
            }
            let flags = ifa.ifa_flags as i32;
            if (flags & libc::IFF_UP) == 0 || (flags & libc::IFF_RUNNING) == 0 {
                continue;
            }
            if (flags & libc::IFF_LOOPBACK) != 0 || (flags & libc::IFF_POINTOPOINT) != 0 {
                continue;
            }

            let sa_family = unsafe { (*ifa.ifa_addr).sa_family as i32 };
            if sa_family != libc::AF_INET {
                continue;
            }

            let sin = unsafe { core::ptr::read_unaligned(ifa.ifa_addr as *const libc::sockaddr_in) };
            let ip = Ipv4Addr::from(sin.sin_addr.s_addr.to_ne_bytes());
            if !is_usable_ipv4(ip.octets()) {
                continue;
            }

            let name = unsafe { CStr::from_ptr(ifa.ifa_name) }
                .to_string_lossy()
                .into_owned();
            let name_lower = name.to_ascii_lowercase();
            if is_excluded_nic_meta(&name_lower) || is_linux_virtual_prefix(&name_lower) {
                continue;
            }

            let sys_dir = Path::new("/sys/class/net").join(&name);
            let mut is_wifi = false;
            let mut is_eth = false;

            if sys_dir.is_dir() {
                if let Ok(canon) = fs::canonicalize(&sys_dir) {
                    if canon.starts_with("/sys/devices/virtual/net") {
                        continue;
                    }
                }
                if let Ok(state) = fs::read_to_string(sys_dir.join("operstate")) {
                    if state.trim().eq_ignore_ascii_case("down") {
                        continue;
                    }
                }
                if let Ok(raw_type) = fs::read_to_string(sys_dir.join("type")) {
                    if let Ok(arphrd) = raw_type.trim().parse::<u32>() {
                        // ARPHRD_ETHER = 1; excludes PPP (512), loopback (772), tun/wg (65534).
                        if arphrd != 1 {
                            continue;
                        }
                    }
                }
                let mut devtype = String::new();
                if let Ok(uevent) = fs::read_to_string(sys_dir.join("uevent")) {
                    for line in uevent.lines() {
                        if let Some(dt) = line.strip_prefix("DEVTYPE=") {
                            devtype = dt.trim().to_ascii_lowercase();
                            break;
                        }
                    }
                }
                if is_excluded_nic_meta(&devtype) || devtype == "veth" || devtype == "bridge" {
                    continue;
                }
                is_wifi = devtype == "wlan"
                    || sys_dir.join("wireless").exists()
                    || sys_dir.join("phy80211").exists();
                let is_phys_hw = sys_dir.join("device").exists();
                is_eth = is_phys_hw && !is_wifi;
            }

            out.push(LanCandidate {
                ip,
                is_eth,
                is_wifi,
                has_gw: gw_ifaces.contains(&name),
            });
        }
        Ok(out)
    }
}

#[cfg(windows)]
mod platform_net {
    use super::{is_excluded_nic_meta, is_usable_ipv4, LanCandidate};
    use std::ffi::c_void;
    use std::net::Ipv4Addr;
    use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
    use windows::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, IF_TYPE_ETHERNET_CSMACD, IF_TYPE_FASTETHER, IF_TYPE_FASTETHER_FX,
        IF_TYPE_GIGABITETHERNET, IF_TYPE_IEEE80211, IF_TYPE_PPP, IF_TYPE_SOFTWARE_LOOPBACK,
        IF_TYPE_TUNNEL, IP_ADAPTER_GATEWAY_ADDRESS_LH, IP_ADAPTER_UNICAST_ADDRESS_LH,
    };
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN, SOCKET_ADDRESS};

    const IF_OPER_STATUS_UP: i32 = 1;
    const IF_TYPE_PROP_VIRTUAL: u32 = 53;
    const ERROR_NO_DATA_CODE: u32 = 232;
    const MAX_GAA_BUFFER_BYTES: u32 = 4 * 1024 * 1024;

    // Prefix of IP_ADAPTER_ADDRESSES_LH up through FirstGatewayAddress (avoids requiring the
    // Win32_NetworkManagement_Ndis feature in cd-core/Cargo.toml while matching Vista+ ABI).
    #[repr(C, align(8))]
    #[allow(dead_code)]
    struct IpAdapterAddressesLh {
        length: u32,
        if_index: u32,
        next: *mut IpAdapterAddressesLh,
        adapter_name: *mut u8,
        first_unicast_address: *mut IP_ADAPTER_UNICAST_ADDRESS_LH,
        first_anycast_address: *mut c_void,
        first_multicast_address: *mut c_void,
        first_dns_server_address: *mut c_void,
        dns_suffix: *mut u16,
        description: *mut u16,
        friendly_name: *mut u16,
        physical_address: [u8; 8],
        physical_address_length: u32,
        flags: u32,
        mtu: u32,
        if_type: u32,
        oper_status: i32,
        ipv6_if_index: u32,
        zone_indices: [u32; 16],
        first_prefix: *mut c_void,
        transmit_link_speed: u64,
        receive_link_speed: u64,
        first_wins_server_address: *mut c_void,
        first_gateway_address: *mut IP_ADAPTER_GATEWAY_ADDRESS_LH,
    }

    #[link(name = "iphlpapi")]
    extern "system" {
        fn GetAdaptersAddresses(
            family: u32,
            flags: u32,
            reserved: *const c_void,
            adapter_addresses: *mut IpAdapterAddressesLh,
            size_pointer: *mut u32,
        ) -> u32;
    }

    unsafe fn read_utf16_z(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut units = Vec::new();
        for i in 0..512usize {
            let ch = core::ptr::read_unaligned(ptr.add(i));
            if ch == 0 {
                break;
            }
            units.push(ch);
        }
        String::from_utf16_lossy(&units)
    }

    unsafe fn extract_sockaddr_ipv4(addr: &SOCKET_ADDRESS) -> Option<Ipv4Addr> {
        if addr.lpSockaddr.is_null()
            || addr.iSockaddrLength < core::mem::size_of::<SOCKADDR_IN>() as i32
        {
            return None;
        }
        let sin = core::ptr::read_unaligned(addr.lpSockaddr as *const SOCKADDR_IN);
        if sin.sin_family != AF_INET {
            return None;
        }
        let b = sin.sin_addr.S_un.S_un_b;
        Some(Ipv4Addr::new(b.s_b1, b.s_b2, b.s_b3, b.s_b4))
    }

    pub(super) fn collect_lan_candidates() -> Result<Vec<LanCandidate>, ()> {
        let flags = (GAA_FLAG_SKIP_ANYCAST
            | GAA_FLAG_SKIP_MULTICAST
            | GAA_FLAG_SKIP_DNS_SERVER
            | GAA_FLAG_INCLUDE_GATEWAYS)
            .0;
        let mut buf_len: u32 = 16 * 1024;
        let mut ok = false;
        let mut final_buf = Vec::new();
        for _ in 0..3 {
            if buf_len == 0 || buf_len > MAX_GAA_BUFFER_BYTES {
                return Err(());
            }
            let mut aligned_buf = vec![0u64; (buf_len as usize).div_ceil(8)];
            let ret = unsafe {
                GetAdaptersAddresses(
                    u32::from(AF_INET.0),
                    flags,
                    core::ptr::null(),
                    aligned_buf.as_mut_ptr() as *mut IpAdapterAddressesLh,
                    &mut buf_len,
                )
            };
            if ret == ERROR_SUCCESS.0 {
                final_buf = aligned_buf;
                ok = true;
                break;
            }
            if ret == ERROR_NO_DATA_CODE {
                return Ok(Vec::new());
            }
            if ret != ERROR_BUFFER_OVERFLOW.0 {
                return Err(());
            }
        }
        if !ok || final_buf.is_empty() {
            return Err(());
        }

        let mut out = Vec::new();
        let mut cur = final_buf.as_ptr() as *const IpAdapterAddressesLh;
        let mut steps = 0usize;
        while !cur.is_null() && steps < 1024 {
            steps += 1;
            let adapter = unsafe { &*cur };
            cur = adapter.next;

            if adapter.oper_status != IF_OPER_STATUS_UP {
                continue;
            }
            if matches!(
                adapter.if_type,
                IF_TYPE_SOFTWARE_LOOPBACK | IF_TYPE_TUNNEL | IF_TYPE_PPP | IF_TYPE_PROP_VIRTUAL
            ) {
                continue;
            }

            let friendly = unsafe { read_utf16_z(adapter.friendly_name) };
            let desc = unsafe { read_utf16_z(adapter.description) };
            let meta = format!("{friendly} {desc}");
            if is_excluded_nic_meta(&meta) {
                continue;
            }

            let mut has_gw = false;
            if (adapter.length as usize) >= core::mem::size_of::<IpAdapterAddressesLh>() {
                let mut gw = adapter.first_gateway_address;
                let mut gw_steps = 0usize;
                while !gw.is_null() && gw_steps < 64 {
                    gw_steps += 1;
                    let gw_ref = unsafe { &*gw };
                    if let Some(ip) = unsafe { extract_sockaddr_ipv4(&gw_ref.Address) } {
                        if ip != Ipv4Addr::UNSPECIFIED {
                            has_gw = true;
                            break;
                        }
                    }
                    gw = gw_ref.Next;
                }
            }

            let is_eth = matches!(
                adapter.if_type,
                IF_TYPE_ETHERNET_CSMACD
                    | IF_TYPE_GIGABITETHERNET
                    | IF_TYPE_FASTETHER
                    | IF_TYPE_FASTETHER_FX
            );
            let is_wifi = adapter.if_type == IF_TYPE_IEEE80211;

            let mut ua = adapter.first_unicast_address;
            let mut ua_steps = 0usize;
            while !ua.is_null() && ua_steps < 128 {
                ua_steps += 1;
                let ua_ref = unsafe { &*ua };
                if let Some(ip) = unsafe { extract_sockaddr_ipv4(&ua_ref.Address) } {
                    if is_usable_ipv4(ip.octets()) {
                        out.push(LanCandidate {
                            ip,
                            is_eth,
                            is_wifi,
                            has_gw,
                        });
                    }
                }
                ua = ua_ref.Next;
            }
        }
        Ok(out)
    }
}

#[cfg(not(any(unix, windows)))]
mod platform_net {
    use super::LanCandidate;

    pub(super) fn collect_lan_candidates() -> Result<Vec<LanCandidate>, ()> {
        Err(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex as StdMutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    struct RawResp {
        status: u16,
        headers: HashMap<String, String>,
        body: Vec<u8>,
    }

    async fn send_raw(port: u16, raw_req: &[u8]) -> RawResp {
        let mut s = TcpStream::connect(format!("127.0.0.1:{port}"))
            .await
            .expect("connect");
        s.write_all(raw_req).await.expect("write");
        let mut resp = Vec::new();
        s.read_to_end(&mut resp).await.expect("read");
        let hdr_end = find_header_end(&resp, 0).expect("valid HTTP response headers");
        let hdr_str = std::str::from_utf8(&resp[..hdr_end]).expect("ascii headers");
        let mut lines = hdr_str.split("\r\n");
        let status_line = lines.next().expect("status line");
        let status: u16 = status_line
            .split(' ')
            .nth(1)
            .expect("status code")
            .parse()
            .expect("u16 status");
        let mut headers = HashMap::new();
        for l in lines {
            if let Some((k, v)) = l.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        let body = resp[hdr_end + 4..].to_vec();
        RawResp {
            status,
            headers,
            body,
        }
    }

    fn assert_security_headers(resp: &RawResp) {
        assert_eq!(
            resp.headers.get("x-content-type-options").map(String::as_str),
            Some("nosniff")
        );
        assert_eq!(
            resp.headers.get("referrer-policy").map(String::as_str),
            Some("no-referrer")
        );
        assert_eq!(
            resp.headers.get("connection").map(String::as_str),
            Some("close")
        );
        assert_eq!(
            resp.headers.get("content-length").map(String::as_str),
            Some(resp.body.len().to_string().as_str())
        );
        assert!(resp.headers.contains_key("content-type"));
        assert!(resp.headers.contains_key("cache-control"));
    }

    #[tokio::test]
    async fn static_routes_fonts_and_security_headers() {
        let srv = start_deck_server(
            0,
            false,
            Arc::new(|| json!({})),
            Arc::new(|_| json!({"ok": true})),
        )
        .await
        .expect("start server");

        assert_ne!(srv.port, 0);
        assert_eq!(srv.token.len(), 32);
        assert!(srv
            .token
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)));
        assert_eq!(
            srv.url(),
            format!("http://127.0.0.1:{}/#t={}", srv.port, srv.token)
        );
        assert_eq!(srv.display_url(), format!("http://127.0.0.1:{}/", srv.port));
        assert!(!srv.display_url().contains(&srv.token));
        assert!(!format!("{srv:?}").contains(&srv.token));

        let r_root = send_raw(srv.port, b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
        assert_eq!(r_root.status, 200);
        assert_security_headers(&r_root);
        assert_eq!(
            r_root.headers.get("content-type").map(String::as_str),
            Some("text/html; charset=utf-8")
        );
        assert_eq!(
            r_root.headers.get("cache-control").map(String::as_str),
            Some("no-store")
        );
        assert_eq!(
            r_root.headers.get("x-frame-options").map(String::as_str),
            Some("DENY")
        );
        assert_eq!(r_root.body, DECK_HTML);

        let r_idx =
            send_raw(srv.port, b"GET /index.html HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
        assert_eq!(r_idx.status, 200);
        assert_eq!(r_idx.body, DECK_HTML);

        let r_man = send_raw(
            srv.port,
            b"GET /manifest.webmanifest HTTP/1.1\r\nHost: localhost\r\n\r\n",
        )
        .await;
        assert_eq!(r_man.status, 200);
        assert_security_headers(&r_man);
        assert_eq!(
            r_man.headers.get("content-type").map(String::as_str),
            Some("application/manifest+json; charset=utf-8")
        );
        assert_eq!(
            r_man.headers.get("cache-control").map(String::as_str),
            Some("public, max-age=3600")
        );
        assert_eq!(r_man.body, MANIFEST_BYTES);

        let r_ico = send_raw(srv.port, b"GET /icon.svg HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
        assert_eq!(r_ico.status, 200);
        assert_security_headers(&r_ico);
        assert_eq!(
            r_ico.headers.get("content-type").map(String::as_str),
            Some("image/svg+xml")
        );
        assert_eq!(
            r_ico.headers.get("cache-control").map(String::as_str),
            Some("public, max-age=86400")
        );
        assert_eq!(r_ico.body, ICON_SVG_BYTES);

        for font in [
            "inter-400.woff2",
            "inter-500.woff2",
            "inter-600.woff2",
            "inter-700.woff2",
            "jbmono-400.woff2",
            "jbmono-600.woff2",
        ] {
            let req = format!("GET /fonts/{font} HTTP/1.1\r\nHost: localhost\r\n\r\n");
            let r = send_raw(srv.port, req.as_bytes()).await;
            assert_eq!(r.status, 200, "font {font}");
            assert_security_headers(&r);
            assert_eq!(
                r.headers.get("content-type").map(String::as_str),
                Some("font/woff2")
            );
            assert_eq!(
                r.headers.get("cache-control").map(String::as_str),
                Some("public, max-age=86400")
            );
            assert!(r.body.starts_with(b"wOF2"));
        }

        for bad_path in [
            "/fonts/../secret",
            "/fonts/..%2fsecret",
            "/fonts/unknown.woff2",
            "/does-not-exist",
        ] {
            let req = format!("GET {bad_path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
            let r = send_raw(srv.port, req.as_bytes()).await;
            assert_eq!(r.status, 404, "bad path {bad_path}");
            assert_security_headers(&r);
        }

        srv.stop();
    }

    #[tokio::test]
    async fn state_auth_rejects_query_token_and_strips_sensitive_fields() {
        let srv = start_deck_server(
            0,
            false,
            Arc::new(|| {
                json!({
                    "phase": "flight",
                    "uec": 99_999_999,
                    "TelPass": "super-secret-pass",
                    "tel": {
                        "ship": "C2 Hercules",
                        "uec": 42_000_000,
                        "tel_pass": "leaked-pass",
                        "passphrase": "my-secret-phrase"
                    },
                    "ledger": {
                        "netUec": 125_000,
                        "events": [
                            { "kind": "sale", "uec": 555_555, "label": "Gold" }
                        ]
                    }
                })
            }),
            Arc::new(|_| json!({"ok": true})),
        )
        .await
        .expect("start server");

        // No header -> 401
        let r_no_hdr = send_raw(
            srv.port,
            b"GET /api/deck/state HTTP/1.1\r\nHost: localhost\r\n\r\n",
        )
        .await;
        assert_eq!(r_no_hdr.status, 401);
        assert_security_headers(&r_no_hdr);

        // Query param token ONLY -> MUST be 401 (never accept ?t=)
        let q_req = format!(
            "GET /api/deck/state?t={} HTTP/1.1\r\nHost: localhost\r\n\r\n",
            srv.token
        );
        let r_query = send_raw(srv.port, q_req.as_bytes()).await;
        assert_eq!(r_query.status, 401);

        // Wrong header token -> 401
        let r_wrong = send_raw(
            srv.port,
            b"GET /api/deck/state HTTP/1.1\r\nHost: localhost\r\nX-Deck-Token: deadbeef\r\n\r\n",
        )
        .await;
        assert_eq!(r_wrong.status, 401);

        // Valid X-Deck-Token -> 200 with zero wallet / passphrase leak
        let ok_req = format!(
            "GET /api/deck/state HTTP/1.1\r\nHost: localhost\r\nX-Deck-Token: {}\r\n\r\n",
            srv.token
        );
        let r_ok = send_raw(srv.port, ok_req.as_bytes()).await;
        assert_eq!(r_ok.status, 200);
        assert_security_headers(&r_ok);
        let body_str = std::str::from_utf8(&r_ok.body).expect("utf8 json");
        assert!(!body_str.contains("99999999"));
        assert!(!body_str.contains("42000000"));
        assert!(!body_str.contains("555555"));
        assert!(!body_str.contains("super-secret-pass"));
        assert!(!body_str.contains("leaked-pass"));
        assert!(!body_str.contains("my-secret-phrase"));

        let parsed: Value = serde_json::from_slice(&r_ok.body).expect("parse json");
        assert!(parsed.get("uec").is_none());
        assert!(parsed.get("TelPass").is_none());
        assert!(parsed["tel"].get("uec").is_none());
        assert!(parsed["tel"].get("tel_pass").is_none());
        assert!(parsed["tel"].get("passphrase").is_none());
        assert!(parsed["ledger"]["events"][0].get("uec").is_none());
        assert_eq!(parsed["tel"]["ship"], "C2 Hercules");
        assert_eq!(parsed["ledger"]["netUec"], 125_000);

        srv.stop();
    }

    #[tokio::test]
    async fn cmd_dispatch_framing_guards_and_size_limits() {
        let seen = Arc::new(StdMutex::new(Vec::<DeckCmd>::new()));
        let seen_cb = Arc::clone(&seen);
        let srv = start_deck_server(
            0,
            false,
            Arc::new(|| json!({})),
            Arc::new(move |cmd| {
                seen_cb.lock().expect("lock").push(cmd.clone());
                json!({"ok": true, "echo": cmd.cmd, "reason": cmd.reason})
            }),
        )
        .await
        .expect("start server");

        // Valid command dispatch
        let payload = br#"{"cmd":"loss","reason":"pirate"}"#;
        let req = format!(
            "POST /api/deck/cmd HTTP/1.1\r\nHost: localhost\r\nX-Deck-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            srv.token,
            payload.len()
        );
        let mut full = req.into_bytes();
        full.extend_from_slice(payload);
        let r = send_raw(srv.port, &full).await;
        assert_eq!(r.status, 200);
        assert_security_headers(&r);
        let body: Value = serde_json::from_slice(&r.body).expect("json");
        assert_eq!(body["ok"], true);
        assert_eq!(body["echo"], "loss");
        assert_eq!(body["reason"], "pirate");
        assert_eq!(seen.lock().expect("lock").len(), 1);

        // Unauthenticated POST -> 401
        let r_unauth = send_raw(
            srv.port,
            b"POST /api/deck/cmd HTTP/1.1\r\nHost: localhost\r\nContent-Length: 14\r\n\r\n{\"cmd\":\"scan\"}",
        )
        .await;
        assert_eq!(r_unauth.status, 401);

        // Missing reason and null reason default cleanly across all allowed commands
        for (cmd_name, payload) in [
            ("scan", br#"{"cmd":"scan"}"#.as_slice()),
            ("prev", br#"{"cmd":"prev"}"#.as_slice()),
            ("next", br#"{"cmd":"next"}"#.as_slice()),
            ("recalc", br#"{"cmd":"recalc"}"#.as_slice()),
            ("crash_ack", br#"{"cmd":"crash_ack","reason":null}"#.as_slice()),
        ] {
            let req_ok = format!(
                "POST /api/deck/cmd HTTP/1.1\r\nHost: localhost\r\nX-Deck-Token: {}\r\nContent-Length: {}\r\n\r\n{}",
                srv.token,
                payload.len(),
                std::str::from_utf8(payload).expect("utf8")
            );
            let r_ok = send_raw(srv.port, req_ok.as_bytes()).await;
            assert_eq!(r_ok.status, 200, "allowed cmd {cmd_name}");
        }

        // Invalid JSON & non-object JSON -> 400
        for bad_body in [b"{not-json".as_slice(), b"[1,2,3]".as_slice()] {
            let req_j = format!(
                "POST /api/deck/cmd HTTP/1.1\r\nHost: localhost\r\nX-Deck-Token: {}\r\nContent-Length: {}\r\n\r\n",
                srv.token,
                bad_body.len()
            );
            let mut raw = req_j.into_bytes();
            raw.extend_from_slice(bad_body);
            let r_j = send_raw(srv.port, &raw).await;
            assert_eq!(r_j.status, 400);
        }

        // Negative Content-Length -> 400
        let req_neg = format!(
            "POST /api/deck/cmd HTTP/1.1\r\nHost: localhost\r\nX-Deck-Token: {}\r\nContent-Length: -5\r\n\r\n",
            srv.token
        );
        assert_eq!(send_raw(srv.port, req_neg.as_bytes()).await.status, 400);

        // Unknown command -> 400
        let bad_cmd = br#"{"cmd":"reboot"}"#;
        let req_bad = format!(
            "POST /api/deck/cmd HTTP/1.1\r\nHost: localhost\r\nX-Deck-Token: {}\r\nContent-Length: {}\r\n\r\n{}",
            srv.token,
            bad_cmd.len(),
            std::str::from_utf8(bad_cmd).expect("utf8")
        );
        let r_bad = send_raw(srv.port, req_bad.as_bytes()).await;
        assert_eq!(r_bad.status, 400);

        // Duplicate Content-Length -> 400
        let req_dup = format!(
            "POST /api/deck/cmd HTTP/1.1\r\nHost: localhost\r\nX-Deck-Token: {}\r\nContent-Length: 14\r\nContent-Length: 14\r\n\r\n{{\"cmd\":\"scan\"}}",
            srv.token
        );
        let r_dup = send_raw(srv.port, req_dup.as_bytes()).await;
        assert_eq!(r_dup.status, 400);

        // Transfer-Encoding -> 400
        let req_te = format!(
            "POST /api/deck/cmd HTTP/1.1\r\nHost: localhost\r\nX-Deck-Token: {}\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            srv.token
        );
        let r_te = send_raw(srv.port, req_te.as_bytes()).await;
        assert_eq!(r_te.status, 400);

        // > 8 KiB body -> 413
        let big_len = MAX_BODY_BYTES + 1;
        let req_big = format!(
            "POST /api/deck/cmd HTTP/1.1\r\nHost: localhost\r\nX-Deck-Token: {}\r\nContent-Length: {big_len}\r\n\r\n",
            srv.token
        );
        let r_big = send_raw(srv.port, req_big.as_bytes()).await;
        assert_eq!(r_big.status, 413);

        // >= 16 KiB header without terminator -> 431
        let mut huge_hdr = b"GET / HTTP/1.1\r\nHost: localhost\r\nX-Pad: ".to_vec();
        huge_hdr.resize(MAX_HEADER_BYTES, b'a');
        let r_431 = send_raw(srv.port, &huge_hdr).await;
        assert_eq!(r_431.status, 431);

        srv.stop();
    }

    #[tokio::test]
    async fn busy_port_falls_back_to_ephemeral_and_stop_closes_listener() {
        let occupied = TcpListener::bind("127.0.0.1:0").await.expect("bind busy");
        let busy_port = occupied.local_addr().expect("addr").port();

        let srv = start_deck_server(
            busy_port,
            false,
            Arc::new(|| json!({})),
            Arc::new(|_| json!({"ok": true})),
        )
        .await
        .expect("fallback start");
        assert_ne!(srv.port, busy_port);

        let r = send_raw(srv.port, b"GET /icon.svg HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
        assert_eq!(r.status, 200);

        let port = srv.port;
        srv.stop();
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(TcpStream::connect(format!("127.0.0.1:{port}")).await.is_err());
        drop(occupied);
    }

    #[tokio::test]
    async fn per_ip_connection_limit_enforced_and_released() {
        let srv = start_deck_server(
            0,
            false,
            Arc::new(|| json!({})),
            Arc::new(|_| json!({"ok": true})),
        )
        .await
        .expect("start server");

        let mut held = Vec::new();
        for _ in 0..MAX_CONN_PER_IP {
            let s = TcpStream::connect(format!("127.0.0.1:{}", srv.port))
                .await
                .expect("connect held");
            held.push(s);
        }
        // Let the accept loop accept all 6 connections and acquire their per-IP slots.
        tokio::time::sleep(Duration::from_millis(60)).await;

        // 7th concurrent connection from 127.0.0.1 should be closed without serving a response.
        let mut seventh = TcpStream::connect(format!("127.0.0.1:{}", srv.port))
            .await
            .expect("tcp connect");
        let _ = seventh
            .write_all(b"GET /icon.svg HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await;
        let mut buf = Vec::new();
        let _ = seventh.read_to_end(&mut buf).await;
        assert!(buf.is_empty(), "7th connection from same IP must be dropped");

        // Dropping held connections frees the per-IP slots.
        drop(held);
        tokio::time::sleep(Duration::from_millis(60)).await;
        let r = send_raw(srv.port, b"GET /icon.svg HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
        assert_eq!(r.status, 200);

        srv.stop();
    }

    #[test]
    fn qr_modules_valid_square_matrix_for_deck_url() {
        let url = "http://192.168.1.42:29430/#t=0123456789abcdef0123456789abcdef";
        let (w, grid) = generate_qr_modules(url).expect("qr encoded");
        assert!(w >= 21);
        assert_eq!(grid.len(), w * w);
        assert!(grid.iter().any(|&m| m));
        assert!(grid.iter().any(|&m| !m));
        // Top-left 7x7 finder pattern invariants: outer ring dark, inner ring light, center dark.
        assert!(grid[0]);
        assert!(grid[6]);
        assert!(!grid[w + 1]);
        assert!(grid[3 * w + 3]);

        assert!(generate_qr_modules("").is_none());
    }

    #[test]
    fn strip_sensitive_deck_fields_deep_and_preserves_net_uec() {
        let mut v = json!({
            "uec": 123,
            "UEC": 456,
            "tel_pass": "a",
            "TelPass": "b",
            "passphrase": "c",
            "nested": {
                "telPass": "d",
                "Passphrase": "e",
                "arr": [{ "Uec": 789, "keep": "ok" }]
            },
            "ledger": { "netUec": 5000 }
        });
        strip_sensitive_deck_fields(&mut v);
        assert!(v.get("uec").is_none());
        assert!(v.get("UEC").is_none());
        assert!(v.get("tel_pass").is_none());
        assert!(v.get("TelPass").is_none());
        assert!(v.get("passphrase").is_none());
        assert!(v["nested"].get("telPass").is_none());
        assert!(v["nested"].get("Passphrase").is_none());
        assert!(v["nested"]["arr"][0].get("Uec").is_none());
        assert_eq!(v["nested"]["arr"][0]["keep"], "ok");
        assert_eq!(v["ledger"]["netUec"], 5000);
    }

    #[test]
    fn lan_ip_scoring_and_22_vpn_keyword_exclusions() {
        assert_eq!(EXCLUDED_NIC_KEYWORDS.len(), 22);
        for kw in EXCLUDED_NIC_KEYWORDS {
            assert!(
                is_excluded_nic_meta(&format!("Adapter {kw} Interface")),
                "keyword {kw} must be excluded"
            );
            assert!(
                is_excluded_nic_meta(&kw.to_ascii_uppercase()),
                "uppercase keyword {kw} must be excluded"
            );
        }
        assert!(!is_excluded_nic_meta("Realtek PCIe GbE Family Controller"));
        assert!(!is_excluded_nic_meta("Intel Wi-Fi 6 AX200"));

        let eth = LanCandidate {
            ip: Ipv4Addr::new(192, 168, 1, 20),
            is_eth: true,
            is_wifi: false,
            has_gw: true,
        };
        let wifi = LanCandidate {
            ip: Ipv4Addr::new(192, 168, 1, 21),
            is_eth: false,
            is_wifi: true,
            has_gw: true,
        };
        let bridge = LanCandidate {
            ip: Ipv4Addr::new(10, 0, 0, 5),
            is_eth: false,
            is_wifi: false,
            has_gw: true,
        };
        assert_eq!(
            select_best_lan_ip(Ok(&[bridge.clone(), wifi.clone(), eth.clone()]), None),
            "192.168.1.20"
        );
        // When enumeration succeeds with 0 physical NICs, do NOT fall back to udp_ip (e.g. VPN tunnel).
        assert_eq!(
            select_best_lan_ip(Ok(&[]), Some(Ipv4Addr::new(10, 10, 0, 7))),
            "127.0.0.1"
        );
        // Fallback to usable non-CGNAT UDP probe IP ONLY when interface enumeration fails (`Err(())`).
        assert_eq!(
            select_best_lan_ip(Err(()), Some(Ipv4Addr::new(10, 10, 0, 7))),
            "10.10.0.7"
        );
        // CGNAT 100.64.0.0/10 (e.g. Tailscale) is rejected in UDP fallback -> 127.0.0.1
        assert_eq!(
            select_best_lan_ip(Err(()), Some(Ipv4Addr::new(100, 100, 20, 5))),
            "127.0.0.1"
        );
        // Link-local 169.254.x.x is unusable -> falls back to 127.0.0.1
        assert_eq!(
            select_best_lan_ip(Err(()), Some(Ipv4Addr::new(169, 254, 1, 1))),
            "127.0.0.1"
        );

        #[cfg(unix)]
        {
            for vnic in [
                "br-abcdef",
                "podman0",
                "cni0",
                "flannel.1",
                "lxcbr0",
                "lxdbr0",
                "incusbr0",
                "waydroid0",
                "tap0",
                "zt1234",
                "dummy0",
            ] {
                assert!(
                    platform_net::is_linux_virtual_prefix(vnic),
                    "virtual prefix {vnic} must be filtered"
                );
            }
            assert!(!platform_net::is_linux_virtual_prefix("enp5s0"));
            assert!(!platform_net::is_linux_virtual_prefix("wlan0"));
        }

        let detected = local_lan_ip();
        assert!(detected.parse::<Ipv4Addr>().is_ok());
    }

    #[tokio::test]
    async fn stop_async_releases_port_for_immediate_rebind_and_supports_async_cmd() {
        let srv1 = start_deck_server_async(
            0,
            false,
            Arc::new(|| json!({"ok": true})),
            Arc::new(|cmd| {
                Box::pin(async move {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    json!({"ok": true, "async_cmd": cmd.cmd})
                })
            }),
        )
        .await
        .expect("start async server");

        let bound_port = srv1.port;
        let payload = br#"{"cmd":"next"}"#;
        let req = format!(
            "POST /api/deck/cmd HTTP/1.1\r\nHost: localhost\r\nX-Deck-Token: {}\r\nContent-Length: {}\r\n\r\n{}",
            srv1.token,
            payload.len(),
            std::str::from_utf8(payload).expect("utf8")
        );
        let r = send_raw(bound_port, req.as_bytes()).await;
        assert_eq!(r.status, 200);
        let body: Value = serde_json::from_slice(&r.body).expect("json");
        assert_eq!(body["async_cmd"], "next");

        srv1.stop_async().await;

        // Rebind the EXACT same port immediately without EADDRINUSE fallback to a random port!
        let srv2 = start_deck_server(
            bound_port,
            false,
            Arc::new(|| json!({})),
            Arc::new(|_| json!({"ok": true})),
        )
        .await
        .expect("immediate rebind");
        assert_eq!(srv2.port, bound_port);
        srv2.stop_async().await;
    }

    #[test]
    fn timeout_budgets_allow_upstream_overlay_while_capping_slow_reads() {
        assert_eq!(HEADER_READ_TIMEOUT, Duration::from_secs(3));
        assert_eq!(BODY_READ_TIMEOUT, Duration::from_secs(3));
        assert_eq!(REQUEST_TIMEOUT, Duration::from_secs(15));
        assert!(REQUEST_TIMEOUT > Duration::from_secs(10));
    }
}
