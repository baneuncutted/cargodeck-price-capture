use crate::{
    CaptureResult, InstanceExists, MonitorInfo, OverlayWindowConfig, PlatformEvent, TrayState,
};
use cd_core::i18n::t_or;
use cd_core::{Config, Lang};
use cd_overlay::{HitZone, RenderedOverlay};
use image::{GenericImageView, RgbImage};
use ksni::blocking::TrayMethods;
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState, Region};
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::reexports::calloop::channel as calloop_channel;
use smithay_client_toolkit::reexports::calloop::EventLoop;
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::pointer::{
    CursorIcon, PointerEvent, PointerEventKind, PointerHandler, ThemeSpec, ThemedPointer, BTN_LEFT,
};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shm::slot::SlotPool;
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{
    delegate_compositor, delegate_layer, delegate_output, delegate_pointer, delegate_registry,
    delegate_seat, delegate_shm, registry_handlers,
};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, IoSlice, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::{
    wl_callback, wl_display, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface,
};
use wayland_client::{Connection as WlConnection, Dispatch, Proxy, QueueHandle};
use x11rb::connection::{Connection as X11Connection, RequestConnection};
use x11rb::protocol::randr;
use x11rb::protocol::record::{self, ConnectionExt as RecordConnectionExt};
use x11rb::protocol::xproto::{
    self, AtomEnum, ColormapAlloc, ConfigureWindowAux, ConnectionExt as XprotoConnectionExt,
    CreateGCAux, CreateWindowAux, EventMask, ImageFormat, KeyButMask, KeyPressEvent, PropMode,
    VisualClass, WindowClass,
};
use x11rb::protocol::Event as X11Event;
use x11rb::rust_connection::RustConnection;
use x11rb::x11_utils::TryParse;
use zbus::export::futures_core::Stream;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{MatchRule, MessageStream};

const APP_ID: &str = "io.github.baneuncutted.CargoDeckScanner";
const TRAY_ID: &str = "cargodeck-scanner";
const TRAY_TITLE: &str = "SC CargoDeck Capture";
const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const TRAY_ICON_PNG: &[u8] = include_bytes!("../../../linux/cargodeck-scanner.png");

type BoundsRect = (i32, i32, u32, u32);
type PortalConfigSlot = Mutex<Option<tokio::sync::mpsc::UnboundedSender<()>>>;
type X11PointerConnSlot = Mutex<Option<(RustConnection, u32, u32, u32, Instant)>>;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);
static LAST_CAPTURE_BACKEND: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static PORTAL_CONFIG_TX: OnceLock<PortalConfigSlot> = OnceLock::new();
static X11_POINTER_CONN: OnceLock<X11PointerConnSlot> = OnceLock::new();
static WAYLAND_LOGICAL_BOUNDS: OnceLock<Mutex<Option<BoundsRect>>> = OnceLock::new();
static AUDIO_WORKER_TX: OnceLock<mpsc::SyncSender<Vec<u8>>> = OnceLock::new();

// ============================================================================
// 0. Cross-Platform Windows-Parity No-Op Hooks
// ============================================================================

pub fn init_dpi_awareness() {}

pub fn register_app_hwnd(_hwnd: isize) {}

pub fn wake_app_window_show() {}

pub fn wake_app_window_close() {}

pub fn apply_main_window_capture_exclusion(_hwnd: isize, _exclude: bool) {}

pub fn started_by_startup_task() -> bool {
    false
}

// ============================================================================
// 1. Single-Instance flock + UNIX IPC Socket
// ============================================================================

fn join_with_timeout(handle: JoinHandle<()>, max_wait: Duration) {
    let deadline = Instant::now() + max_wait;
    while !handle.is_finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    if handle.is_finished() {
        let _ = handle.join();
    }
}

pub struct LinuxInstanceGuard {
    _lock_file: File,
    sock_path: Option<PathBuf>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for LinuxInstanceGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.thread.take() {
            join_with_timeout(handle, Duration::from_millis(300));
        }
        if let Some(ref sock_path) = self.sock_path {
            let _ = fs::remove_file(sock_path);
        }
    }
}

fn ipc_lock_path() -> PathBuf {
    Config::data_dir().join(".instance.lock")
}

fn runtime_base_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() && Path::new(trimmed).is_dir() {
            return PathBuf::from(trimmed);
        }
    }
    PathBuf::from("/tmp")
}

fn current_euid() -> u32 {
    // SAFETY: geteuid() is always safe and has no preconditions.
    unsafe { libc::geteuid() }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct IpcSocketSpec {
    path: PathBuf,
    require_private_parent: bool,
}

fn ipc_socket_spec_for(xdg_runtime_dir: Option<&str>, tmp_base: &Path, uid: u32) -> IpcSocketSpec {
    if let Some(dir) = xdg_runtime_dir.map(str::trim).filter(|s| !s.is_empty()) {
        let p = Path::new(dir);
        let same_as_tmp = p == tmp_base
            || (p.is_dir()
                && tmp_base.is_dir()
                && fs::canonicalize(p).ok() == fs::canonicalize(tmp_base).ok());
        if p.is_dir() && !same_as_tmp {
            // Preserve $XDG_RUNTIME_DIR/cargodeck-scanner-<uid>.sock for v1.14.1 CLI parity.
            return IpcSocketSpec {
                path: p.join(format!("cargodeck-scanner-{uid}.sock")),
                require_private_parent: false,
            };
        }
    }
    // Without XDG_RUNTIME_DIR, confine the socket inside a per-user 0700 subdir under /tmp so it
    // is never briefly exposed in world-readable /tmp before chmod 0600.
    IpcSocketSpec {
        path: tmp_base
            .join(format!("cargodeck-scanner-{uid}"))
            .join(format!("cargodeck-scanner-{uid}.sock")),
        require_private_parent: true,
    }
}

fn ipc_socket_spec() -> IpcSocketSpec {
    let xdg = std::env::var("XDG_RUNTIME_DIR").ok();
    ipc_socket_spec_for(xdg.as_deref(), Path::new("/tmp"), current_euid())
}

fn verify_private_user_dir(dir: &Path, expected_uid: u32) -> Result<(), String> {
    let meta =
        fs::symlink_metadata(dir).map_err(|e| format!("stat private socket dir failed: {e}"))?;
    if !meta.file_type().is_dir() {
        return Err("private socket dir is not a real directory".to_string());
    }
    if meta.uid() != expected_uid {
        return Err(format!(
            "private socket dir owned by uid {}, expected {expected_uid}",
            meta.uid()
        ));
    }
    let mode = meta.permissions().mode() & 0o777;
    if mode != 0o700 {
        return Err(format!(
            "private socket dir has mode {mode:04o}, expected 0700"
        ));
    }
    Ok(())
}

fn ensure_private_user_dir(dir: &Path, expected_uid: u32) -> Result<(), String> {
    if let Some(parent) = dir.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            fs::create_dir_all(parent).map_err(|e| format!("create parent dir failed: {e}"))?;
        }
    }
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("create private socket dir failed: {e}")),
    }
    let meta =
        fs::symlink_metadata(dir).map_err(|e| format!("stat private socket dir failed: {e}"))?;
    if !meta.file_type().is_dir() {
        return Err("private socket dir is not a real directory".to_string());
    }
    if meta.uid() != expected_uid {
        return Err(format!(
            "private socket dir owned by uid {}, expected {expected_uid}",
            meta.uid()
        ));
    }
    if (meta.permissions().mode() & 0o777) != 0o700 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("chmod 0700 private socket dir failed: {e}"))?;
    }
    verify_private_user_dir(dir, expected_uid)
}

fn parse_ipc_command(raw: &str) -> Option<PlatformEvent> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "show" => Some(PlatformEvent::IpcShow),
        "scan" => Some(PlatformEvent::IpcScan),
        "pin" => Some(PlatformEvent::IpcPin),
        "compact" => Some(PlatformEvent::IpcCompact),
        "overlay" => Some(PlatformEvent::IpcToggleOverlay),
        "lock" | "overlay-lock" => Some(PlatformEvent::IpcToggleLock),
        "zen" | "overlay-zen" => Some(PlatformEvent::IpcToggleZen),
        _ => None,
    }
}

pub fn acquire_single_instance(
    restart_wait: bool,
    tx: Sender<PlatformEvent>,
) -> Result<LinuxInstanceGuard, InstanceExists> {
    let spec = ipc_socket_spec();
    acquire_single_instance_at(
        ipc_lock_path(),
        spec.path,
        spec.require_private_parent,
        restart_wait,
        tx,
    )
}

fn acquire_single_instance_at(
    lock_path: PathBuf,
    sock_path: PathBuf,
    require_private_parent: bool,
    restart_wait: bool,
    tx: Sender<PlatformEvent>,
) -> Result<LinuxInstanceGuard, InstanceExists> {
    if let Some(parent) = lock_path.parent() {
        let _ = fs::create_dir_all(parent);
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }

    let lock_file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .open(&lock_path)
        .map_err(|_| InstanceExists)?;

    let attempts = if restart_wait { 50 } else { 1 };
    let mut locked = false;
    for attempt in 0..attempts {
        // SAFETY: lock_file owns a valid open fd; LOCK_EX | LOCK_NB never blocks.
        let rc = unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            locked = true;
            break;
        }
        if attempt + 1 < attempts {
            thread::sleep(Duration::from_millis(200));
        }
    }
    if !locked {
        if !restart_wait {
            let parent_safe = !require_private_parent
                || sock_path
                    .parent()
                    .is_some_and(|p| verify_private_user_dir(p, current_euid()).is_ok());
            if parent_safe {
                for retry in 0..5 {
                    if send_ipc_command_at(&sock_path, "show").is_ok() {
                        break;
                    }
                    if retry + 1 < 5 {
                        thread::sleep(Duration::from_millis(40));
                    }
                }
            }
        }
        return Err(InstanceExists);
    }

    let dir_ready = if let Some(parent) = sock_path.parent() {
        if require_private_parent {
            match ensure_private_user_dir(parent, current_euid()) {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!(
                        error = %e,
                        dir = %parent.display(),
                        "refusing to bind IPC socket in unsafe directory"
                    );
                    false
                }
            }
        } else {
            let _ = fs::create_dir_all(parent);
            true
        }
    } else {
        true
    };

    let stop = Arc::new(AtomicBool::new(false));
    let mut bound_sock_path: Option<PathBuf> = None;
    let thread = if !dir_ready {
        None
    } else {
        // Lock succeeded and parent directory is verified, so any leftover socket belongs to a dead process.
        let _ = fs::remove_file(&sock_path);
        match UnixListener::bind(&sock_path) {
            Ok(listener) => {
                let _ = fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600));
                let _ = listener.set_nonblocking(true);
                bound_sock_path = Some(sock_path);
                let stop_flag = Arc::clone(&stop);
                Some(thread::spawn(move || {
                    while !stop_flag.load(Ordering::Relaxed) {
                        match listener.accept() {
                            Ok((stream, _)) => {
                                let _ = stream.set_nonblocking(false);
                                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                                let mut reader = BufReader::new(stream.take(256));
                                let mut line = String::new();
                                if reader.read_line(&mut line).is_ok() {
                                    if let Some(ev) = parse_ipc_command(&line) {
                                        let _ = tx.send(ev);
                                    }
                                }
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                thread::sleep(Duration::from_millis(50));
                            }
                            Err(_) => {
                                thread::sleep(Duration::from_millis(100));
                            }
                        }
                    }
                }))
            }
            Err(e) => {
                tracing::warn!(error = %e, path = %sock_path.display(), "failed to bind IPC socket");
                None
            }
        }
    };

    Ok(LinuxInstanceGuard {
        _lock_file: lock_file,
        sock_path: bound_sock_path,
        stop,
        thread,
    })
}

pub fn send_ipc_command(cmd: &str) -> Result<(), String> {
    let spec = ipc_socket_spec();
    if spec.require_private_parent {
        if let Some(parent) = spec.path.parent() {
            verify_private_user_dir(parent, current_euid())?;
        }
    }
    send_ipc_command_at(&spec.path, cmd)
}

fn send_ipc_command_at(sock_path: &Path, cmd: &str) -> Result<(), String> {
    let mut stream = UnixStream::connect(sock_path).map_err(|e| format!("IPC connect failed: {e}"))?;
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let payload = format!("{}\n", cmd.trim());
    stream
        .write_all(payload.as_bytes())
        .map_err(|e| format!("IPC write failed: {e}"))?;
    let _ = stream.flush();
    Ok(())
}

// ============================================================================
// 2. Native Wayland zwlr_layer_shell_v1 Overlay + X11 + Headless Fallback
// ============================================================================

struct WakeFd(libc::c_int);

impl Drop for WakeFd {
    fn drop(&mut self) {
        if self.0 >= 0 {
            // SAFETY: WakeFd exclusively owns this valid pipe file descriptor.
            unsafe {
                libc::close(self.0);
            }
        }
    }
}

#[derive(Clone)]
struct WakeSender(Arc<WakeFd>);

impl WakeSender {
    fn wake(&self) {
        let byte: u8 = 1;
        // SAFETY: fd is open and non-blocking; writing 1 byte wakes poll() without blocking.
        unsafe {
            let _ = libc::write(self.0 .0, (&byte as *const u8).cast(), 1);
        }
    }
}

struct WakeReceiver(WakeFd);

impl WakeReceiver {
    fn as_raw_fd(&self) -> libc::c_int {
        self.0 .0
    }

    fn drain(&self) {
        let mut buf = [0u8; 64];
        loop {
            // SAFETY: fd is open and O_NONBLOCK; drain until EAGAIN/EOF.
            let n = unsafe { libc::read(self.0 .0, buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break;
            }
        }
    }
}

fn create_wake_pipe() -> Option<(WakeSender, WakeReceiver)> {
    let mut fds = [-1 as libc::c_int; 2];
    // SAFETY: `fds` is a valid 2-int buffer for pipe2(2).
    let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if rc != 0 {
        return None;
    }
    Some((
        WakeSender(Arc::new(WakeFd(fds[1]))),
        WakeReceiver(WakeFd(fds[0])),
    ))
}

enum OverlayCmd {
    UpdateFrame(RenderedOverlay, OverlayWindowConfig),
    UpdateAlpha(u8),
    Hide,
    Shutdown,
}

enum OverlaySender {
    Wayland(calloop_channel::Sender<OverlayCmd>),
    X11 {
        tx: Sender<OverlayCmd>,
        wake: WakeSender,
    },
    Generic(Sender<OverlayCmd>),
}

impl OverlaySender {
    fn send(&self, cmd: OverlayCmd) {
        match self {
            Self::Wayland(tx) => {
                let _ = tx.send(cmd);
            }
            Self::X11 { tx, wake } => {
                let _ = tx.send(cmd);
                wake.wake();
            }
            Self::Generic(tx) => {
                let _ = tx.send(cmd);
            }
        }
    }
}

pub struct LinuxOverlayHandle {
    sender: OverlaySender,
    bounds: Arc<Mutex<Option<BoundsRect>>>,
    surface_scale: Option<Arc<AtomicU32>>,
    layer_output_name: Option<Arc<Mutex<Option<String>>>>,
    output_scales: Option<Arc<Mutex<HashMap<String, u32>>>>,
    backend: &'static str,
    shut_down: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for LinuxOverlayHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl LinuxOverlayHandle {
    pub fn update_frame(&self, frame: RenderedOverlay, cfg: OverlayWindowConfig) {
        self.sender.send(OverlayCmd::UpdateFrame(frame, cfg));
    }

    pub fn update_alpha(&self, global_alpha: u8) {
        self.sender.send(OverlayCmd::UpdateAlpha(global_alpha));
    }

    pub fn hide(&self) {
        self.sender.send(OverlayCmd::Hide);
    }

    pub fn bounds(&self) -> Option<(i32, i32, u32, u32)> {
        self.bounds.lock().ok().and_then(|g| *g)
    }

    pub fn backend_name(&self) -> &'static str {
        self.backend
    }

    pub fn render_scale(&self, monitor: &str) -> Option<f32> {
        let scale_atomic = self.surface_scale.as_ref()?;
        let trimmed = monitor.trim();
        if !trimmed.is_empty() && trimmed != "auto" {
            let on_this_output = self
                .layer_output_name
                .as_ref()
                .and_then(|m| m.lock().ok())
                .and_then(|g| g.clone())
                .is_some_and(|n| n == trimmed);
            if !on_this_output {
                if let Some(s) = self
                    .output_scales
                    .as_ref()
                    .and_then(|m| m.lock().ok())
                    .and_then(|g| g.get(trimmed).copied())
                {
                    return Some(s.max(1) as f32);
                }
            }
        }
        Some(scale_atomic.load(Ordering::Relaxed).max(1) as f32)
    }

    pub fn shutdown(&self) {
        if !self.shut_down.swap(true, Ordering::SeqCst) {
            self.sender.send(OverlayCmd::Shutdown);
        }
        if let Ok(mut guard) = self.thread.lock() {
            if let Some(handle) = guard.take() {
                join_with_timeout(handle, Duration::from_millis(300));
            }
        }
    }
}

fn should_try_wayland_layershell() -> bool {
    // Probe the Wayland registry directly via LayerShell::bind instead of desktop blocklists
    // so compositors/extensions advertising zwlr_layer_shell_v1 work automatically.
    std::env::var("WAYLAND_DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
}

/// Maps all 7 CargoDeck overlay zones to Wayland `Anchor` and `(top, right, bottom, left)` margins.
fn zone_to_anchor_margins(
    zone: &str,
    custom_xy: Option<(i32, i32)>,
    mon_w: u32,
    mon_h: u32,
    win_w: u32,
    win_h: u32,
) -> (Anchor, (i32, i32, i32, i32)) {
    let sh = mon_h.max(240) as i32;
    let sw = mon_w.max(320) as i32;
    let ww = win_w.max(1) as i32;
    let wh = win_h.max(1) as i32;
    let max_top = (sh - wh).max(0);
    let clamp_mid = |raw_top: i32| -> i32 {
        let adjusted = if raw_top + wh + 52 > sh {
            (sh - wh - 52).max(52)
        } else {
            raw_top
        };
        adjusted.clamp(0, max_top)
    };
    match zone {
        "custom" => {
            if let Some((x, y)) = custom_xy {
                let cx = x.clamp(0, (sw - ww).max(0));
                let cy = y.clamp(0, (sh - wh).max(0));
                return (Anchor::TOP | Anchor::LEFT, (cy, 0, 0, cx));
            }
            let top = clamp_mid(((sh as f32 * 0.40).round() as i32).max(390));
            (Anchor::TOP | Anchor::RIGHT, (top, 68, 0, 0))
        }
        "top_left" => (Anchor::TOP | Anchor::LEFT, (52, 0, 0, 68)),
        "mid_left" => {
            let top = clamp_mid(((sh as f32 * 0.34).round() as i32).max(240));
            (Anchor::TOP | Anchor::LEFT, (top, 0, 0, 68))
        }
        "bot_right" => {
            let bottom = ((sh as f32 * 0.05).round() as i32).max(56);
            (Anchor::BOTTOM | Anchor::RIGHT, (0, 68, bottom, 0))
        }
        "uw_left" => (Anchor::LEFT, (0, 0, 0, 76)),
        "uw_right" => (Anchor::RIGHT, (0, 76, 0, 0)),
        _ => {
            // mid_right (SC 5.0 Safe): clears mission tracker & comms strip at top right.
            let top = clamp_mid(((sh as f32 * 0.40).round() as i32).max(390));
            (Anchor::TOP | Anchor::RIGHT, (top, 68, 0, 0))
        }
    }
}

fn compute_screen_origin(
    mon: BoundsRect,
    win: (u32, u32),
    anchor: Anchor,
    margins: (i32, i32, i32, i32),
) -> (i32, i32) {
    let (mon_x, mon_y, mon_w, mon_h) = mon;
    let (win_w, win_h) = win;
    let (top, right, bottom, left) = margins;
    let x = if anchor.contains(Anchor::RIGHT) && !anchor.contains(Anchor::LEFT) {
        mon_x + (mon_w as i32 - win_w as i32 - right).max(0)
    } else if anchor.contains(Anchor::LEFT) {
        mon_x + left
    } else {
        mon_x + ((mon_w as i32 - win_w as i32) / 2).max(0)
    };
    let y = if anchor.contains(Anchor::BOTTOM) && !anchor.contains(Anchor::TOP) {
        mon_y + (mon_h as i32 - win_h as i32 - bottom).max(0)
    } else if anchor.contains(Anchor::TOP) {
        mon_y + top
    } else {
        mon_y + ((mon_h as i32 - win_h as i32) / 2).max(0)
    };
    (x, y)
}

fn scale_premul_bgra(src: &[u8], dst: &mut [u8], alpha: u8) {
    let len = src.len().min(dst.len());
    if alpha == 255 {
        dst[..len].copy_from_slice(&src[..len]);
        return;
    }
    if alpha == 0 {
        dst[..len].fill(0);
        return;
    }
    let scale = alpha as u16;
    for (d, s) in dst[..len]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(src[..len].as_chunks::<4>().0.iter())
    {
        d[0] = ((s[0] as u16 * scale + 127) / 255) as u8;
        d[1] = ((s[1] as u16 * scale + 127) / 255) as u8;
        d[2] = ((s[2] as u16 * scale + 127) / 255) as u8;
        d[3] = ((s[3] as u16 * scale + 127) / 255) as u8;
    }
}

fn resolve_effective_alpha(frame: &RenderedOverlay, cfg_alpha: u8) -> u8 {
    if cfg_alpha < 255 {
        cfg_alpha
    } else {
        frame.global_alpha
    }
}

fn hit_test_zones(zones: &[HitZone], px: f32, py: f32) -> Option<(String, String)> {
    // Check in reverse order so topmost interactive widgets match first.
    for z in zones.iter().rev() {
        if px >= z.x && px < z.x + z.w && py >= z.y && py < z.y + z.h {
            return Some((z.cmd.clone(), z.id.clone()));
        }
    }
    None
}

pub fn spawn_overlay_window(tx: Sender<PlatformEvent>) -> LinuxOverlayHandle {
    let bounds = Arc::new(Mutex::new(None));

    if should_try_wayland_layershell() {
        if let Some(handle) = try_spawn_wayland_overlay(tx.clone(), Arc::clone(&bounds)) {
            return handle;
        }
    }

    let has_display = std::env::var("DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    if has_display {
        if let Some(handle) = try_spawn_x11_overlay(tx.clone(), Arc::clone(&bounds)) {
            return handle;
        }
    }

    spawn_headless_overlay(bounds)
}

const DRAG_THRESHOLD_PX: i32 = 3;
const WAYLAND_COMMIT_FALLBACK: Duration = Duration::from_millis(50);

fn clamp_overlay_origin(
    x: i32,
    y: i32,
    win_w: u32,
    win_h: u32,
    bounds: BoundsRect,
) -> (i32, i32) {
    let (bx, by, bw, bh) = bounds;
    let max_x = bx.saturating_add((bw as i32 - win_w as i32).max(0));
    let max_y = by.saturating_add((bh as i32 - win_h as i32).max(0));
    (x.clamp(bx, max_x), y.clamp(by, max_y))
}

fn moved_past_threshold(start: (i32, i32), end: (i32, i32)) -> bool {
    (end.0 - start.0).abs() >= DRAG_THRESHOLD_PX || (end.1 - start.1).abs() >= DRAG_THRESHOLD_PX
}

fn intersect_bounds(a: BoundsRect, b: BoundsRect) -> Option<BoundsRect> {
    let x0 = a.0.max(b.0);
    let y0 = a.1.max(b.1);
    let x1 = a.0.saturating_add(a.2 as i32).min(b.0.saturating_add(b.2 as i32));
    let y1 = a.1.saturating_add(a.3 as i32).min(b.1.saturating_add(b.3 as i32));
    if x1 > x0 && y1 > y0 {
        Some((x0, y0, (x1 - x0) as u32, (y1 - y0) as u32))
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragReleaseOutcome {
    None,
    Moved(i32, i32),
    DragNoOp,
    Click,
}

#[derive(Debug, Default)]
struct WaylandDragState {
    pressing: bool,
    dragging: bool,
    press_local: (f64, f64),
    start_origin: (i32, i32),
    pending_origin: (i32, i32),
    commit_pending: bool,
    commit_at: Option<Instant>,
    commit_gen: u64,
}

impl WaylandDragState {
    fn reset(&mut self) {
        self.pressing = false;
        self.dragging = false;
        self.commit_pending = false;
        self.commit_at = None;
    }

    /// Advances the monotonic drag frame generation so stale background redraws or KWin
    /// pre-configure callbacks can never prematurely ack a later drag commit.
    fn next_frame_gen(&mut self) -> u64 {
        self.commit_gen = self.commit_gen.wrapping_add(1);
        if self.commit_gen == 0 {
            self.commit_gen = 1;
        }
        self.commit_gen
    }

    fn active_frame_gen(&self) -> u64 {
        self.commit_gen
    }

    fn live_origin(&self, last_origin: (i32, i32)) -> (i32, i32) {
        if self.commit_pending {
            self.pending_origin
        } else {
            last_origin
        }
    }

    fn on_press(&mut self, local_pos: (f64, f64), current_origin: (i32, i32)) {
        self.pressing = true;
        self.dragging = false;
        self.press_local = local_pos;
        self.start_origin = current_origin;
        self.pending_origin = current_origin;
        self.commit_pending = false;
        self.commit_at = None;
    }

    /// Computes a compositor-throttled `(rel_x, rel_y)` margin update during drag.
    /// While a previous `set_margin` commit is unacked, stale queued surface-local deltas are
    /// ignored so we never compound offsets and cause Wayland drag oscillation.
    fn on_motion(
        &mut self,
        local_pos: (f64, f64),
        last_origin: &mut (i32, i32),
        win_size: (u32, u32),
        mon_rect: BoundsRect,
        now: Instant,
    ) -> Option<(i32, i32)> {
        if !self.pressing {
            return None;
        }
        if self.commit_pending {
            if self
                .commit_at
                .is_some_and(|t| now.saturating_duration_since(t) >= WAYLAND_COMMIT_FALLBACK)
            {
                *last_origin = self.pending_origin;
                self.commit_pending = false;
                self.commit_at = None;
            } else {
                return None;
            }
        }
        let dx = (local_pos.0 - self.press_local.0).round() as i32;
        let dy = (local_pos.1 - self.press_local.1).round() as i32;
        if !self.dragging {
            if dx.abs() < DRAG_THRESHOLD_PX && dy.abs() < DRAG_THRESHOLD_PX {
                return None;
            }
            self.dragging = true;
        }
        let target = clamp_overlay_origin(
            last_origin.0 + dx,
            last_origin.1 + dy,
            win_size.0,
            win_size.1,
            mon_rect,
        );
        if target == *last_origin {
            return None;
        }
        self.pending_origin = target;
        self.commit_pending = true;
        self.commit_at = Some(now);
        self.next_frame_gen();
        Some((target.0 - mon_rect.0, target.1 - mon_rect.1))
    }

    fn on_commit_acked_gen(&mut self, gen: u64, last_origin: &mut (i32, i32)) -> bool {
        if !self.commit_pending || gen != self.commit_gen {
            return false;
        }
        *last_origin = self.pending_origin;
        self.commit_pending = false;
        self.commit_at = None;
        true
    }

    #[cfg(test)]
    fn on_commit_acked(&mut self, last_origin: &mut (i32, i32)) -> bool {
        self.on_commit_acked_gen(self.commit_gen, last_origin)
    }

    fn on_release(&mut self, last_origin: &mut (i32, i32)) -> DragReleaseOutcome {
        if !self.pressing {
            return DragReleaseOutcome::None;
        }
        if self.commit_pending {
            *last_origin = self.pending_origin;
            self.commit_pending = false;
            self.commit_at = None;
        }
        let was_drag = self.dragging;
        self.pressing = false;
        self.dragging = false;
        if was_drag {
            if moved_past_threshold(self.start_origin, *last_origin) {
                DragReleaseOutcome::Moved(last_origin.0, last_origin.1)
            } else {
                DragReleaseOutcome::DragNoOp
            }
        } else {
            DragReleaseOutcome::Click
        }
    }

    fn on_leave(&mut self, last_origin: &mut (i32, i32)) -> DragReleaseOutcome {
        if !self.pressing {
            self.reset();
            return DragReleaseOutcome::None;
        }
        if self.commit_pending {
            *last_origin = self.pending_origin;
        }
        let was_drag = self.dragging;
        let start = self.start_origin;
        self.reset();
        if was_drag {
            if moved_past_threshold(start, *last_origin) {
                DragReleaseOutcome::Moved(last_origin.0, last_origin.1)
            } else {
                DragReleaseOutcome::DragNoOp
            }
        } else {
            DragReleaseOutcome::None
        }
    }
}

#[derive(Debug, Default)]
struct X11DragState {
    pressing: bool,
    dragging: bool,
    start_root: (i32, i32),
    start_origin: (i32, i32),
    bounds: BoundsRect,
}

impl X11DragState {
    fn reset(&mut self) {
        self.pressing = false;
        self.dragging = false;
    }

    fn on_press(&mut self, root_pos: (i32, i32), current_origin: (i32, i32), bounds: BoundsRect) {
        self.pressing = true;
        self.dragging = false;
        self.start_root = root_pos;
        self.start_origin = current_origin;
        self.bounds = bounds;
    }

    fn on_motion(
        &mut self,
        root_pos: (i32, i32),
        origin: &mut (i32, i32),
        win_size: (u32, u32),
    ) -> Option<(i32, i32)> {
        if !self.pressing {
            return None;
        }
        let dx = root_pos.0 - self.start_root.0;
        let dy = root_pos.1 - self.start_root.1;
        if !self.dragging {
            if dx.abs() < DRAG_THRESHOLD_PX && dy.abs() < DRAG_THRESHOLD_PX {
                return None;
            }
            self.dragging = true;
        }
        let next = clamp_overlay_origin(
            self.start_origin.0 + dx,
            self.start_origin.1 + dy,
            win_size.0,
            win_size.1,
            self.bounds,
        );
        if next == *origin {
            return None;
        }
        *origin = next;
        Some(next)
    }

    fn on_release(&mut self, origin: (i32, i32)) -> DragReleaseOutcome {
        if !self.pressing {
            return DragReleaseOutcome::None;
        }
        let was_drag = self.dragging;
        self.pressing = false;
        self.dragging = false;
        if was_drag {
            if moved_past_threshold(self.start_origin, origin) {
                DragReleaseOutcome::Moved(origin.0, origin.1)
            } else {
                DragReleaseOutcome::DragNoOp
            }
        } else {
            DragReleaseOutcome::Click
        }
    }
}

/// Computes integer Wayland buffer scale (`>= 1`), logical layer dimensions, and padded
/// `wl_shm` pixel buffer dimensions (`buf_w % scale == 0`, `buf_h % scale == 0`) so odd frame
/// sizes at 125%/150% DPI never clip or trigger `wl_surface::error::invalid_size`.
fn wayland_surface_geometry(
    frame_w: u32,
    frame_h: u32,
    scale_factor: i32,
) -> (i32, u32, u32, u32, u32) {
    let scale = scale_factor.clamp(1, 8);
    let s = scale as u32;
    let fw = frame_w.max(1);
    let fh = frame_h.max(1);
    let logical_w = fw.div_ceil(s).max(1);
    let logical_h = fh.div_ceil(s).max(1);
    let buf_w = logical_w.saturating_mul(s);
    let buf_h = logical_h.saturating_mul(s);
    (scale, logical_w, logical_h, buf_w, buf_h)
}

/// Copies premultiplied BGRA pixels with global alpha scaling into a possibly larger row-padded
/// `wl_shm` canvas (leaving any right/bottom alignment padding fully transparent).
fn copy_premul_bgra_padded(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    alpha: u8,
) {
    let src_row_bytes = (src_w as usize).saturating_mul(4);
    let dst_row_bytes = (dst_w as usize).saturating_mul(4);
    let total_dst = dst_row_bytes.saturating_mul(dst_h as usize);
    if total_dst == 0 || dst.len() < total_dst {
        return;
    }
    if src_w == dst_w && src_h == dst_h {
        scale_premul_bgra(src, &mut dst[..total_dst], alpha);
        return;
    }
    dst[..total_dst].fill(0);
    let rows = src_h.min(dst_h) as usize;
    let copy_bytes = src_row_bytes.min(dst_row_bytes);
    for y in 0..rows {
        let s0 = y * src_row_bytes;
        let d0 = y * dst_row_bytes;
        if s0 + copy_bytes > src.len() {
            break;
        }
        scale_premul_bgra(
            &src[s0..s0 + copy_bytes],
            &mut dst[d0..d0 + copy_bytes],
            alpha,
        );
    }
}

/// Determines whether a `zwlr_layer_surface_v1.configure` event authorizes committing the active
/// buffer, rejecting stale pre-resize configures while never deadlocking on compositor clamps.
fn should_commit_on_configure(
    configured_already: bool,
    prev_configured_size: Option<(u32, u32)>,
    requested_size: Option<(u32, u32)>,
    configure_size: (u32, u32),
) -> bool {
    if !configured_already {
        return true;
    }
    let Some((rw, rh)) = requested_size else {
        return true;
    };
    let matches_requested = (configure_size.0 == 0 || configure_size.0 == rw)
        && (configure_size.1 == 0 || configure_size.1 == rh);
    if matches_requested {
        return true;
    }
    prev_configured_size != Some(configure_size)
}

struct ResizeSyncTag(u64);
struct DragFrameTag(u64);

fn output_rect_from_info(
    info: &smithay_client_toolkit::output::OutputInfo,
) -> (BoundsRect, i32) {
    let scale = info.scale_factor.clamp(1, 8);
    let (w, h) = info
        .logical_size
        .or_else(|| {
            info.modes
                .iter()
                .find(|m| m.current)
                .or_else(|| info.modes.first())
                .map(|m| {
                    let (mw, mh) = match info.transform {
                        wl_output::Transform::_90
                        | wl_output::Transform::_270
                        | wl_output::Transform::Flipped90
                        | wl_output::Transform::Flipped270 => (m.dimensions.1, m.dimensions.0),
                        _ => m.dimensions,
                    };
                    (mw / scale, mh / scale)
                })
        })
        .unwrap_or((1920, 1080));
    let (ox, oy) = info.logical_position.unwrap_or(info.location);
    ((ox, oy, w.max(640) as u32, h.max(480) as u32), scale)
}

struct TargetOutput {
    output: Option<wl_output::WlOutput>,
    rect: BoundsRect,
    name: Option<String>,
    id: Option<u32>,
    scale_factor: i32,
}

struct WaylandOverlayState {
    wl_display: wl_display::WlDisplay,
    registry_state: RegistryState,
    compositor: CompositorState,
    output_state: OutputState,
    seat_state: SeatState,
    shm: Shm,
    layer_shell: LayerShell,
    qh: QueueHandle<Self>,
    pool: SlotPool,
    pointers: HashMap<u32, ThemedPointer>,
    last_cursor_icon: Option<CursorIcon>,
    layer: Option<LayerSurface>,
    layer_output_name: Option<String>,
    layer_output_id: Option<u32>,
    scale_factor: i32,
    surface_scale_shared: Arc<AtomicU32>,
    layer_output_name_shared: Arc<Mutex<Option<String>>>,
    output_scales_shared: Arc<Mutex<HashMap<String, u32>>>,
    surface_scale_reported: bool,
    configured: bool,
    configured_size: Option<(u32, u32)>,
    last_requested_size: Option<(u32, u32)>,
    last_anchor: Option<Anchor>,
    last_margins: Option<(i32, i32, i32, i32)>,
    last_click_through: Option<bool>,
    awaiting_resize_configure: bool,
    resize_requested_at: Option<Instant>,
    resize_sync_gen: u64,
    frame_pending: bool,
    frame_requested_at: Option<Instant>,
    pending_alpha_redraw: bool,
    initialized: bool,
    exit: bool,
    current_frame: Option<RenderedOverlay>,
    current_cfg: OverlayWindowConfig,
    effective_alpha: u8,
    bounds_shared: Arc<Mutex<Option<BoundsRect>>>,
    event_tx: Sender<PlatformEvent>,
    mon_rect: BoundsRect,
    last_origin: (i32, i32),
    drag: WaylandDragState,
    pressed_hit: Option<(String, String)>,
}

impl WaylandOverlayState {
    fn sync_outputs_metadata(&self, exclude_output_id: Option<u32>) {
        let mut scales = HashMap::new();
        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;
        let mut any = false;

        for out in self.output_state.outputs() {
            if let Some(info) = self.output_state.info(&out) {
                if exclude_output_id == Some(info.id) {
                    continue;
                }
                let ((ox, oy, w, h), scale) = output_rect_from_info(&info);
                if let Some(ref name) = info.name {
                    scales.insert(name.clone(), scale.clamp(1, 8) as u32);
                }
                min_x = min_x.min(ox);
                min_y = min_y.min(oy);
                max_x = max_x.max(ox.saturating_add(w as i32));
                max_y = max_y.max(oy.saturating_add(h as i32));
                any = true;
            }
        }
        if let Ok(mut g) = self.output_scales_shared.lock() {
            *g = scales;
        }
        if let Ok(mut g) = WAYLAND_LOGICAL_BOUNDS.get_or_init(|| Mutex::new(None)).lock() {
            *g = if any && max_x > min_x && max_y > min_y {
                Some((min_x, min_y, (max_x - min_x) as u32, (max_y - min_y) as u32))
            } else {
                None
            };
        }
    }

    fn target_output_excluding(
        &self,
        monitor: &str,
        zone: &str,
        custom_xy: Option<(i32, i32)>,
        exclude_output_id: Option<u32>,
    ) -> TargetOutput {
        // Never spawn blocking subprocesses inside the Wayland event loop thread.
        let explicit = (!monitor.trim().is_empty() && monitor != "auto").then(|| monitor.trim());
        let custom_pt = if zone == "custom" {
            custom_xy.map(|(cx, cy)| (cx.saturating_add(20), cy.saturating_add(20)))
        } else {
            None
        };
        let mut custom_match: Option<TargetOutput> = None;
        let mut explicit_match: Option<TargetOutput> = None;
        let mut origin_fallback: Option<TargetOutput> = None;
        let mut fallback: Option<TargetOutput> = None;

        for out in self.output_state.outputs() {
            if let Some(info) = self.output_state.info(&out) {
                if exclude_output_id == Some(info.id) {
                    continue;
                }
                let (rect, scale) = output_rect_from_info(&info);
                let make_target = |o: wl_output::WlOutput| TargetOutput {
                    output: Some(o),
                    rect,
                    name: info.name.clone(),
                    id: Some(info.id),
                    scale_factor: scale,
                };
                if explicit_match.is_none() {
                    if let Some(wanted) = explicit {
                        if info.name.as_deref() == Some(wanted) {
                            explicit_match = Some(make_target(out.clone()));
                        }
                    }
                }
                if custom_match.is_none() {
                    if let Some((px, py)) = custom_pt {
                        let (ox, oy, w, h) = rect;
                        if px >= ox
                            && px < ox.saturating_add(w as i32)
                            && py >= oy
                            && py < oy.saturating_add(h as i32)
                        {
                            custom_match = Some(make_target(out.clone()));
                        }
                    }
                }
                if origin_fallback.is_none() && rect.0 == 0 && rect.1 == 0 {
                    origin_fallback = Some(make_target(out.clone()));
                }
                if fallback.is_none() {
                    fallback = Some(make_target(out));
                }
            }
        }
        custom_match
            .or(explicit_match)
            .or(origin_fallback)
            .or(fallback)
            .unwrap_or(TargetOutput {
                output: None,
                rect: (0, 0, 1920, 1080),
                name: None,
                id: None,
                scale_factor: 1,
            })
    }

    fn effective_surface_scale(&self) -> i32 {
        let supports_scale = self
            .layer
            .as_ref()
            .is_none_or(|l| l.wl_surface().version() >= 3);
        if supports_scale {
            self.scale_factor.clamp(1, 8)
        } else {
            1
        }
    }

    fn current_logical_size(&self) -> Option<(u32, u32)> {
        let frame = self.current_frame.as_ref()?;
        if frame.width == 0 || frame.height == 0 {
            return None;
        }
        let (_, lw, lh, _, _) =
            wayland_surface_geometry(frame.width, frame.height, self.effective_surface_scale());
        Some((lw, lh))
    }

    fn apply_input_region(&self, layer: &LayerSurface, click_through: bool) {
        if click_through {
            if let Ok(empty) = Region::new(&self.compositor) {
                layer.wl_surface().set_input_region(Some(empty.wl_region()));
            }
        } else {
            layer.wl_surface().set_input_region(None);
        }
    }

    fn request_resize_sync(&mut self) {
        self.awaiting_resize_configure = true;
        self.resize_requested_at = Some(Instant::now());
        self.resize_sync_gen = self.resize_sync_gen.wrapping_add(1);
        let gen = self.resize_sync_gen;
        let _ = self.wl_display.sync(&self.qh, ResizeSyncTag(gen));
    }

    fn check_resize_fallback(&mut self) {
        if self.configured
            && self.awaiting_resize_configure
            && self
                .resize_requested_at
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(150))
        {
            self.awaiting_resize_configure = false;
            self.resize_requested_at = None;
            let _ = self.draw_current();
        }
    }

    fn apply_geometry(&mut self, frame_w: u32, frame_h: u32) -> (bool, bool) {
        let eff_scale = self.effective_surface_scale();
        let (_, logical_w, logical_h, _, _) =
            wayland_surface_geometry(frame_w, frame_h, eff_scale);
        let Some(ref layer) = self.layer else {
            return (false, false);
        };
        let (ox, oy, mw, mh) = self.mon_rect;
        let custom_local = self
            .current_cfg
            .custom_x
            .zip(self.current_cfg.custom_y)
            .map(|(x, y)| (x - ox, y - oy));
        let (anchor, margins) = zone_to_anchor_margins(
            &self.current_cfg.zone,
            custom_local,
            mw,
            mh,
            logical_w,
            logical_h,
        );
        let size_changed = self.last_requested_size != Some((logical_w, logical_h));
        let props_changed = self.last_anchor != Some(anchor)
            || self.last_margins != Some(margins)
            || self.last_click_through != Some(self.current_cfg.click_through);
        layer.set_size(logical_w, logical_h);
        layer.set_anchor(anchor);
        layer.set_margin(margins.0, margins.1, margins.2, margins.3);
        self.apply_input_region(layer, self.current_cfg.click_through);
        let origin =
            compute_screen_origin(self.mon_rect, (logical_w, logical_h), anchor, margins);
        self.last_origin = origin;
        self.last_anchor = Some(anchor);
        self.last_margins = Some(margins);
        self.last_click_through = Some(self.current_cfg.click_through);
        if size_changed {
            self.last_requested_size = Some((logical_w, logical_h));
        }
        if let Ok(mut b) = self.bounds_shared.lock() {
            *b = Some((origin.0, origin.1, logical_w, logical_h));
        }
        (size_changed, props_changed)
    }

    fn update_surface_scale(&mut self, new_factor: i32) {
        let clamped = new_factor.clamp(1, 8);
        if clamped == self.scale_factor {
            return;
        }
        self.scale_factor = clamped;
        self.surface_scale_shared
            .store(clamped as u32, Ordering::Relaxed);
        if self.initialized {
            let _ = self.event_tx.send(PlatformEvent::DisplaysChanged);
        }
        if let Some((fw, fh)) = self.current_frame.as_ref().map(|f| (f.width, f.height)) {
            if self.layer.is_some() {
                let (size_changed, props_changed) = self.apply_geometry(fw, fh);
                if size_changed {
                    if let Some(ref l) = self.layer {
                        l.commit();
                    }
                    if self.configured {
                        self.request_resize_sync();
                    } else {
                        self.awaiting_resize_configure = true;
                        self.resize_requested_at = None;
                    }
                } else if self.configured && !self.awaiting_resize_configure {
                    if !self.draw_current() && props_changed {
                        if let Some(ref l) = self.layer {
                            l.commit();
                        }
                    }
                } else if props_changed {
                    if let Some(ref l) = self.layer {
                        l.commit();
                    }
                }
            }
        }
    }

    fn ensure_layer_surface_excluding(
        &mut self,
        frame_w: u32,
        frame_h: u32,
        exclude_output_id: Option<u32>,
    ) -> (bool, bool) {
        let custom_xy = self.current_cfg.custom_x.zip(self.current_cfg.custom_y);
        let target = self.target_output_excluding(
            &self.current_cfg.monitor,
            &self.current_cfg.zone,
            custom_xy,
            exclude_output_id,
        );
        let need_recreate = self.layer.is_none()
            || self.layer_output_name != target.name
            || self.layer_output_id != target.id;
        self.mon_rect = target.rect;
        if need_recreate {
            self.layer = None;
            self.configured = false;
            self.configured_size = None;
            self.last_requested_size = None;
            self.last_anchor = None;
            self.last_margins = None;
            self.last_click_through = None;
            self.awaiting_resize_configure = true;
            self.resize_requested_at = None;
            self.frame_pending = false;
            self.frame_requested_at = None;
            self.pending_alpha_redraw = false;
            self.surface_scale_reported = false;
            self.last_cursor_icon = None;
            self.scale_factor = target.scale_factor.clamp(1, 8);
            self.surface_scale_shared
                .store(self.scale_factor as u32, Ordering::Relaxed);
            self.layer_output_name = target.name.clone();
            self.layer_output_id = target.id;
            if let Ok(mut g) = self.layer_output_name_shared.lock() {
                *g = target.name;
            }
            let surface = self.compositor.create_surface(&self.qh);
            let layer = self.layer_shell.create_layer_surface(
                &self.qh,
                surface,
                Layer::Overlay,
                Some("cargodeck-overlay"),
                target.output.as_ref(),
            );
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            layer.set_exclusive_zone(-1);
            self.layer = Some(layer);
            let _ = self.apply_geometry(frame_w, frame_h);
            if let Some(ref l) = self.layer {
                l.commit();
            }
            (true, true)
        } else {
            if !self.surface_scale_reported {
                let sc = target.scale_factor.clamp(1, 8);
                if sc != self.scale_factor {
                    self.scale_factor = sc;
                    self.surface_scale_shared.store(sc as u32, Ordering::Relaxed);
                }
            }
            let (size_changed, props_changed) = self.apply_geometry(frame_w, frame_h);
            if size_changed {
                // Commit logical size change first and wait for matching compositor configure
                // (with wl_display.sync + 150ms fallback so clamped/A->B->A resizes never deadlock).
                if let Some(ref l) = self.layer {
                    l.commit();
                }
                if self.configured {
                    self.request_resize_sync();
                } else {
                    self.awaiting_resize_configure = true;
                    self.resize_requested_at = None;
                }
            }
            (size_changed, props_changed)
        }
    }

    fn destroy_layer_surface(&mut self) {
        self.layer = None;
        self.layer_output_id = None;
        self.layer_output_name = None;
        if let Ok(mut g) = self.layer_output_name_shared.lock() {
            *g = None;
        }
        self.configured = false;
        self.configured_size = None;
        self.last_requested_size = None;
        self.last_anchor = None;
        self.last_margins = None;
        self.last_click_through = None;
        self.awaiting_resize_configure = false;
        self.resize_requested_at = None;
        self.frame_pending = false;
        self.frame_requested_at = None;
        self.pending_alpha_redraw = false;
        self.surface_scale_reported = false;
        self.last_cursor_icon = None;
        self.pressed_hit = None;
        self.drag.reset();
        if let Ok(mut b) = self.bounds_shared.lock() {
            *b = None;
        }
        // Reclaim overgrown wl_shm backing pools when hiding the overlay.
        if self.pool.len() > 16 * 1024 * 1024 {
            if let Ok(fresh) = SlotPool::new(512 * 512 * 4, &self.shm) {
                self.pool = fresh;
            }
        }
    }

    fn draw_current(&mut self) -> bool {
        if !self.configured || self.awaiting_resize_configure {
            return false;
        }
        let Some(ref layer) = self.layer else {
            return false;
        };
        let Some(ref frame) = self.current_frame else {
            return false;
        };
        if frame.width == 0 || frame.height == 0 {
            return false;
        }
        let expected = (frame.width as usize)
            .saturating_mul(frame.height as usize)
            .saturating_mul(4);
        if frame.bgra_premul.len() < expected {
            return false;
        }
        let surf = layer.wl_surface();
        let supports_scale = surf.version() >= 3;
        let req_scale = if supports_scale { self.scale_factor } else { 1 };
        let (scale, logical_w, logical_h, buf_w, buf_h) =
            wayland_surface_geometry(frame.width, frame.height, req_scale);
        let stride = (buf_w as i32).saturating_mul(4);
        let Ok((buffer, canvas)) = self.pool.create_buffer(
            buf_w as i32,
            buf_h as i32,
            stride,
            wl_shm::Format::Argb8888,
        ) else {
            return false;
        };
        copy_premul_bgra_padded(
            &frame.bgra_premul[..expected],
            frame.width,
            frame.height,
            canvas,
            buf_w,
            buf_h,
            self.effective_alpha,
        );
        if supports_scale {
            surf.set_buffer_scale(scale);
        }
        if surf.version() >= 4 {
            surf.damage_buffer(0, 0, buf_w as i32, buf_h as i32);
        } else {
            surf.damage(0, 0, logical_w as i32, logical_h as i32);
        }
        if buffer.attach_to(surf).is_ok() {
            surf.frame(&self.qh, surf.clone());
            self.frame_pending = true;
            self.frame_requested_at = Some(Instant::now());
            self.pending_alpha_redraw = false;
            layer.commit();
            return true;
        }
        false
    }

    fn update_wayland_cursor(
        &mut self,
        conn: &WlConnection,
        pointer: &wl_pointer::WlPointer,
        pos: (f64, f64),
        force: bool,
    ) {
        let desired = if self.drag.dragging {
            CursorIcon::Grabbing
        } else {
            let scale = self.effective_surface_scale() as f32;
            let over_hit = self.current_frame.as_ref().is_some_and(|frame| {
                hit_test_zones(&frame.hit_zones, pos.0 as f32 * scale, pos.1 as f32 * scale)
                    .is_some()
            });
            if over_hit {
                CursorIcon::Pointer
            } else {
                CursorIcon::Grab
            }
        };
        if !force && self.last_cursor_icon == Some(desired) {
            return;
        }
        if let Some(tp) = self.pointers.values().find(|tp| tp.pointer() == pointer) {
            if tp.set_cursor(conn, desired).is_err() && desired != CursorIcon::Default {
                let _ = tp.set_cursor(conn, CursorIcon::Default);
            }
            self.last_cursor_icon = Some(desired);
        }
    }

    fn handle_cmd(&mut self, cmd: OverlayCmd) {
        self.check_resize_fallback();
        match cmd {
            OverlayCmd::UpdateFrame(frame, mut cfg) => {
                let visible = cfg.visible && frame.width > 0 && frame.height > 0;
                self.effective_alpha = resolve_effective_alpha(&frame, cfg.global_alpha);
                if cfg.click_through {
                    self.pressed_hit = None;
                    if self.drag.pressing {
                        if let DragReleaseOutcome::Moved(x, y) =
                            self.drag.on_release(&mut self.last_origin)
                        {
                            cfg.zone = "custom".to_string();
                            cfg.custom_x = Some(x);
                            cfg.custom_y = Some(y);
                            let _ = self.event_tx.send(PlatformEvent::OverlayMoved { x, y });
                        }
                        self.drag.reset();
                    }
                } else if self.drag.dragging {
                    // Keep the in-flight drag position if a background frame arrives mid-drag.
                    let live = self.drag.live_origin(self.last_origin);
                    cfg.zone = "custom".to_string();
                    cfg.custom_x = Some(live.0);
                    cfg.custom_y = Some(live.1);
                }
                self.current_cfg = cfg;
                if !visible {
                    self.current_frame = Some(frame);
                    self.destroy_layer_surface();
                    return;
                }
                let w = frame.width;
                let h = frame.height;
                self.current_frame = Some(frame);
                let (size_changed, props_changed) = self.ensure_layer_surface_excluding(w, h, None);
                let mut drew = false;
                if self.configured && !self.awaiting_resize_configure {
                    drew = self.draw_current();
                }
                if !drew && !size_changed && props_changed {
                    if let Some(ref l) = self.layer {
                        l.commit();
                    }
                }
            }
            OverlayCmd::UpdateAlpha(alpha) => {
                self.effective_alpha = alpha;
                if self.layer.is_some() && self.configured && !self.awaiting_resize_configure {
                    let throttled = self.frame_pending
                        && self
                            .frame_requested_at
                            .is_some_and(|t| t.elapsed() < Duration::from_millis(100));
                    if throttled {
                        self.pending_alpha_redraw = true;
                    } else {
                        let _ = self.draw_current();
                    }
                }
            }
            OverlayCmd::Hide => {
                self.current_cfg.visible = false;
                self.destroy_layer_surface();
            }
            OverlayCmd::Shutdown => {
                self.destroy_layer_surface();
                self.exit = true;
            }
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ResizeSyncTag> for WaylandOverlayState {
    fn event(
        state: &mut Self,
        _proxy: &wl_callback::WlCallback,
        event: wl_callback::Event,
        data: &ResizeSyncTag,
        _conn: &WlConnection,
        _qh: &QueueHandle<Self>,
    ) {
        if matches!(event, wl_callback::Event::Done { .. })
            && state.configured
            && state.awaiting_resize_configure
            && data.0 == state.resize_sync_gen
        {
            state.awaiting_resize_configure = false;
            state.resize_requested_at = None;
            let _ = state.draw_current();
        }
    }
}

impl Dispatch<wl_callback::WlCallback, DragFrameTag> for WaylandOverlayState {
    fn event(
        state: &mut Self,
        _proxy: &wl_callback::WlCallback,
        event: wl_callback::Event,
        data: &DragFrameTag,
        _conn: &WlConnection,
        _qh: &QueueHandle<Self>,
    ) {
        if matches!(event, wl_callback::Event::Done { .. })
            && state.layer.is_some()
            && state.drag.on_commit_acked_gen(data.0, &mut state.last_origin)
        {
            if let Some((lw, lh)) = state.current_logical_size() {
                if let Ok(mut b) = state.bounds_shared.lock() {
                    *b = Some((state.last_origin.0, state.last_origin.1, lw, lh));
                }
            }
        }
    }
}

impl CompositorHandler for WaylandOverlayState {
    fn scale_factor_changed(
        &mut self,
        _conn: &WlConnection,
        _qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        if !self
            .layer
            .as_ref()
            .is_some_and(|l| l.wl_surface() == surface)
        {
            return;
        }
        self.surface_scale_reported = true;
        self.update_surface_scale(new_factor);
    }

    fn transform_changed(
        &mut self,
        _conn: &WlConnection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_transform: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _conn: &WlConnection,
        _qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
        if !self
            .layer
            .as_ref()
            .is_some_and(|l| l.wl_surface() == surface)
        {
            return;
        }
        self.frame_pending = false;
        self.frame_requested_at = None;
        if self.pending_alpha_redraw
            && self.configured
            && !self.awaiting_resize_configure
            && !self.drag.dragging
        {
            self.pending_alpha_redraw = false;
            let _ = self.draw_current();
        }
    }

    fn surface_enter(
        &mut self,
        _conn: &WlConnection,
        _qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        output: &wl_output::WlOutput,
    ) {
        if !self
            .layer
            .as_ref()
            .is_some_and(|l| l.wl_surface() == surface)
        {
            return;
        }
        if !self.surface_scale_reported {
            if let Some(info) = self.output_state.info(output) {
                self.update_surface_scale(info.scale_factor);
            }
        }
    }

    fn surface_leave(
        &mut self,
        _conn: &WlConnection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for WaylandOverlayState {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(
        &mut self,
        _conn: &WlConnection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
        self.sync_outputs_metadata(None);
        if self.initialized {
            let _ = self.event_tx.send(PlatformEvent::DisplaysChanged);
        }
        if self.current_cfg.visible {
            if let Some((fw, fh)) = self
                .current_frame
                .as_ref()
                .filter(|f| f.width > 0 && f.height > 0)
                .map(|f| (f.width, f.height))
            {
                let (size_changed, props_changed) = self.ensure_layer_surface_excluding(fw, fh, None);
                if !size_changed && props_changed {
                    if let Some(ref l) = self.layer {
                        l.commit();
                    }
                }
            }
        }
    }

    fn update_output(
        &mut self,
        _conn: &WlConnection,
        _qh: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.sync_outputs_metadata(None);
        if let Some(info) = self.output_state.info(&output) {
            let matches_layer = self.layer.is_some()
                && (self.layer_output_id == Some(info.id)
                    || (self.layer_output_id.is_none() && info.name == self.layer_output_name));
            if matches_layer {
                let (new_rect, scale) = output_rect_from_info(&info);
                let rect_changed = new_rect != self.mon_rect;
                self.mon_rect = new_rect;
                if !self.surface_scale_reported {
                    self.update_surface_scale(scale);
                }
                if rect_changed {
                    if self.initialized {
                        let _ = self.event_tx.send(PlatformEvent::DisplaysChanged);
                    }
                    if let Some((fw, fh)) = self.current_frame.as_ref().map(|f| (f.width, f.height))
                    {
                        let (size_changed, props_changed) = self.apply_geometry(fw, fh);
                        if size_changed {
                            if let Some(ref l) = self.layer {
                                l.commit();
                            }
                            if self.configured {
                                self.request_resize_sync();
                            } else {
                                self.awaiting_resize_configure = true;
                                self.resize_requested_at = None;
                            }
                        } else if props_changed {
                            if let Some(ref l) = self.layer {
                                l.commit();
                            }
                        }
                    }
                }
            }
        }
    }

    fn output_destroyed(
        &mut self,
        _conn: &WlConnection,
        _qh: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        let destroyed_info = self.output_state.info(&output);
        let destroyed_id = destroyed_info.as_ref().map(|i| i.id);
        let destroyed_name = destroyed_info.and_then(|i| i.name);
        // SCTK removes `output` from `output_state` immediately after this callback returns,
        // so exclude `destroyed_id` when updating metadata or selecting a fallback output.
        self.sync_outputs_metadata(destroyed_id);
        if self.initialized {
            let _ = self.event_tx.send(PlatformEvent::DisplaysChanged);
        }
        let on_destroyed = self.layer.is_some()
            && ((destroyed_id.is_some() && self.layer_output_id == destroyed_id)
                || (self.layer_output_id.is_none()
                    && destroyed_name.is_some()
                    && self.layer_output_name == destroyed_name));
        if on_destroyed {
            self.destroy_layer_surface();
            let has_surviving = self.output_state.outputs().any(|o| o != output);
            if self.current_cfg.visible && has_surviving {
                if let Some((fw, fh)) = self
                    .current_frame
                    .as_ref()
                    .filter(|f| f.width > 0 && f.height > 0)
                    .map(|f| (f.width, f.height))
                {
                    let _ = self.ensure_layer_surface_excluding(fw, fh, destroyed_id);
                }
            }
        }
    }
}

impl LayerShellHandler for WaylandOverlayState {
    fn closed(&mut self, _conn: &WlConnection, _qh: &QueueHandle<Self>, layer: &LayerSurface) {
        if self
            .layer
            .as_ref()
            .is_some_and(|l| l.wl_surface() == layer.wl_surface())
        {
            self.destroy_layer_surface();
        }
    }

    fn configure(
        &mut self,
        _conn: &WlConnection,
        _qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        if !self
            .layer
            .as_ref()
            .is_some_and(|l| l.wl_surface() == layer.wl_surface())
        {
            return;
        }
        let was_configured = self.configured;
        let is_move_only_drag = was_configured
            && !self.awaiting_resize_configure
            && (self.drag.dragging || self.drag.commit_pending)
            && (configure.new_size == (0, 0)
                || self.configured_size == Some(configure.new_size)
                || self.last_requested_size == Some(configure.new_size));

        if is_move_only_drag {
            // Do NOT ack drag commits in configure() (KWin sends configure before moving the
            // surface, causing drag oscillation) and skip the redundant SHM buffer copy.
            // Advance DragFrameTag so any pre-configure frame callback is ignored once KWin
            // asks us to ack and re-commit the move.
            let gen = self.drag.next_frame_gen();
            let surf = layer.wl_surface();
            surf.frame(&self.qh, DragFrameTag(gen));
            layer.commit();
            return;
        }

        let should_commit = should_commit_on_configure(
            self.configured,
            self.configured_size,
            self.last_requested_size,
            configure.new_size,
        );
        self.configured = true;
        if should_commit {
            self.configured_size = if configure.new_size == (0, 0) {
                self.last_requested_size
            } else {
                Some(configure.new_size)
            };
            self.awaiting_resize_configure = false;
            self.resize_requested_at = None;
            let _ = self.draw_current();
        }
    }
}

impl SeatHandler for WaylandOverlayState {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _conn: &WlConnection, _qh: &QueueHandle<Self>, _seat: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _conn: &WlConnection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        let seat_id = seat.id().protocol_id();
        if capability == Capability::Pointer && !self.pointers.contains_key(&seat_id) {
            let cursor_surf = self.compositor.create_surface(qh);
            if let Ok(tp) = self.seat_state.get_pointer_with_theme(
                qh,
                &seat,
                self.shm.wl_shm(),
                cursor_surf,
                ThemeSpec::System,
            ) {
                self.pointers.insert(seat_id, tp);
            }
        }
    }

    fn remove_capability(
        &mut self,
        _conn: &WlConnection,
        _qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer {
            self.pointers.remove(&seat.id().protocol_id());
        }
    }

    fn remove_seat(
        &mut self,
        _conn: &WlConnection,
        _qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
    ) {
        self.pointers.remove(&seat.id().protocol_id());
    }
}

impl PointerHandler for WaylandOverlayState {
    fn pointer_frame(
        &mut self,
        conn: &WlConnection,
        _qh: &QueueHandle<Self>,
        pointer: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        let Some(active_surf) = self.layer.as_ref().map(|l| l.wl_surface().clone()) else {
            return;
        };
        for (idx, ev) in events.iter().enumerate() {
            if ev.surface != active_surf {
                continue;
            }
            // Process Leave and in-flight Release BEFORE click_through short-circuit so locking
            // mid-drag or leaving the surface never leaves a stuck drag or loses moved coords.
            match ev.kind {
                PointerEventKind::Leave { .. } => {
                    self.pressed_hit = None;
                    self.last_cursor_icon = None;
                    if let DragReleaseOutcome::Moved(x, y) =
                        self.drag.on_leave(&mut self.last_origin)
                    {
                        self.current_cfg.zone = "custom".to_string();
                        self.current_cfg.custom_x = Some(x);
                        self.current_cfg.custom_y = Some(y);
                        if let Some((lw, lh)) = self.current_logical_size() {
                            if let Ok(mut b) = self.bounds_shared.lock() {
                                *b = Some((x, y, lw, lh));
                            }
                        }
                        let _ = self.event_tx.send(PlatformEvent::OverlayMoved { x, y });
                    }
                    continue;
                }
                PointerEventKind::Release { button, .. }
                    if button == BTN_LEFT
                        && (self.drag.pressing || self.pressed_hit.is_some()) =>
                {
                    if let Some((p_cmd, p_id)) = self.pressed_hit.take() {
                        if !self.current_cfg.click_through {
                            let scale = self.effective_surface_scale() as f32;
                            let hit_now = self.current_frame.as_ref().and_then(|frame| {
                                hit_test_zones(
                                    &frame.hit_zones,
                                    ev.position.0 as f32 * scale,
                                    ev.position.1 as f32 * scale,
                                )
                            });
                            if hit_now.as_ref() == Some(&(p_cmd.clone(), p_id.clone())) {
                                let _ = self
                                    .event_tx
                                    .send(PlatformEvent::OverlayHit { cmd: p_cmd, id: p_id });
                            }
                            self.update_wayland_cursor(conn, pointer, ev.position, false);
                        }
                        continue;
                    }
                    match self.drag.on_release(&mut self.last_origin) {
                        DragReleaseOutcome::Moved(x, y) => {
                            self.current_cfg.zone = "custom".to_string();
                            self.current_cfg.custom_x = Some(x);
                            self.current_cfg.custom_y = Some(y);
                            if let Some((lw, lh)) = self.current_logical_size() {
                                if let Ok(mut b) = self.bounds_shared.lock() {
                                    *b = Some((x, y, lw, lh));
                                }
                            }
                            let _ = self.event_tx.send(PlatformEvent::OverlayMoved { x, y });
                        }
                        DragReleaseOutcome::Click if !self.current_cfg.click_through => {
                            let scale = self.effective_surface_scale() as f32;
                            if let Some(ref frame) = self.current_frame {
                                if let Some((cmd, id)) = hit_test_zones(
                                    &frame.hit_zones,
                                    ev.position.0 as f32 * scale,
                                    ev.position.1 as f32 * scale,
                                ) {
                                    let _ =
                                        self.event_tx.send(PlatformEvent::OverlayHit { cmd, id });
                                }
                            }
                        }
                        DragReleaseOutcome::Click
                        | DragReleaseOutcome::DragNoOp
                        | DragReleaseOutcome::None => {}
                    }
                    if !self.current_cfg.click_through {
                        self.update_wayland_cursor(conn, pointer, ev.position, false);
                    }
                    continue;
                }
                _ => {}
            }

            if self.current_cfg.click_through {
                continue;
            }

            match ev.kind {
                PointerEventKind::Enter { .. } => {
                    self.update_wayland_cursor(conn, pointer, ev.position, true);
                }
                PointerEventKind::Press { button, .. } if button == BTN_LEFT => {
                    let scale = self.effective_surface_scale() as f32;
                    let hit = self.current_frame.as_ref().and_then(|frame| {
                        hit_test_zones(
                            &frame.hit_zones,
                            ev.position.0 as f32 * scale,
                            ev.position.1 as f32 * scale,
                        )
                    });
                    if let Some(h) = hit {
                        self.pressed_hit = Some(h);
                    } else {
                        self.pressed_hit = None;
                        self.drag.on_press(ev.position, self.last_origin);
                    }
                }
                PointerEventKind::Motion { .. } => {
                    // Coalesce consecutive Motion events within the same wl_pointer.frame batch.
                    if let Some(next) = events.get(idx + 1) {
                        if next.surface == active_surf
                            && matches!(next.kind, PointerEventKind::Motion { .. })
                        {
                            continue;
                        }
                    }
                    if self.drag.pressing {
                        let (ww, wh) = self.current_logical_size().unwrap_or((320, 200));
                        if let Some((rel_x, rel_y)) = self.drag.on_motion(
                            ev.position,
                            &mut self.last_origin,
                            (ww, wh),
                            self.mon_rect,
                            Instant::now(),
                        ) {
                            let live = self.drag.live_origin(self.last_origin);
                            self.current_cfg.zone = "custom".to_string();
                            self.current_cfg.custom_x = Some(live.0);
                            self.current_cfg.custom_y = Some(live.1);
                            if let Some(ref layer) = self.layer {
                                let gen = self.drag.active_frame_gen();
                                let surf = layer.wl_surface();
                                surf.frame(&self.qh, DragFrameTag(gen));
                                layer.set_anchor(Anchor::TOP | Anchor::LEFT);
                                layer.set_margin(rel_y, 0, 0, rel_x);
                                layer.commit();
                            }
                            self.last_anchor = Some(Anchor::TOP | Anchor::LEFT);
                            self.last_margins = Some((rel_y, 0, 0, rel_x));
                            if let Ok(mut b) = self.bounds_shared.lock() {
                                *b = Some((live.0, live.1, ww, wh));
                            }
                            self.update_wayland_cursor(conn, pointer, ev.position, false);
                            // Emit OverlayMoved only on release to avoid config fsync storms.
                        }
                    } else {
                        self.update_wayland_cursor(conn, pointer, ev.position, false);
                    }
                }
                _ => {}
            }
        }
    }
}

impl ShmHandler for WaylandOverlayState {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

delegate_compositor!(WaylandOverlayState);
delegate_output!(WaylandOverlayState);
delegate_shm!(WaylandOverlayState);
delegate_seat!(WaylandOverlayState);
delegate_pointer!(WaylandOverlayState);
delegate_layer!(WaylandOverlayState);
delegate_registry!(WaylandOverlayState);

impl ProvidesRegistryState for WaylandOverlayState {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

fn try_spawn_wayland_overlay(
    event_tx: Sender<PlatformEvent>,
    bounds_shared: Arc<Mutex<Option<BoundsRect>>>,
) -> Option<LinuxOverlayHandle> {
    let (cmd_tx, cmd_rx) = calloop_channel::channel::<OverlayCmd>();
    let (ready_tx, ready_rx) = mpsc::sync_channel::<bool>(1);
    let bounds_thread = Arc::clone(&bounds_shared);
    let surface_scale_shared = Arc::new(AtomicU32::new(1));
    let surface_scale_thread = Arc::clone(&surface_scale_shared);
    let layer_output_name_shared = Arc::new(Mutex::new(None));
    let layer_output_name_thread = Arc::clone(&layer_output_name_shared);
    let output_scales_shared = Arc::new(Mutex::new(HashMap::new()));
    let output_scales_thread = Arc::clone(&output_scales_shared);

    let thread = thread::spawn(move || {
        let Ok(conn) = WlConnection::connect_to_env() else {
            let _ = ready_tx.send(false);
            return;
        };
        let Ok((globals, mut event_queue)) = registry_queue_init::<WaylandOverlayState>(&conn) else {
            let _ = ready_tx.send(false);
            return;
        };
        let qh = event_queue.handle();

        let Ok(compositor) = CompositorState::bind(&globals, &qh) else {
            let _ = ready_tx.send(false);
            return;
        };
        let Ok(layer_shell) = LayerShell::bind(&globals, &qh) else {
            let _ = ready_tx.send(false);
            return;
        };
        let Ok(shm) = Shm::bind(&globals, &qh) else {
            let _ = ready_tx.send(false);
            return;
        };
        let Ok(pool) = SlotPool::new(512 * 512 * 4, &shm) else {
            let _ = ready_tx.send(false);
            return;
        };

        let wl_display = conn.display();
        let mut state = WaylandOverlayState {
            wl_display,
            registry_state: RegistryState::new(&globals),
            compositor,
            output_state: OutputState::new(&globals, &qh),
            seat_state: SeatState::new(&globals, &qh),
            shm,
            layer_shell,
            qh,
            pool,
            pointers: HashMap::new(),
            last_cursor_icon: None,
            layer: None,
            layer_output_name: None,
            layer_output_id: None,
            scale_factor: 1,
            surface_scale_shared: surface_scale_thread,
            layer_output_name_shared: layer_output_name_thread,
            output_scales_shared: output_scales_thread,
            surface_scale_reported: false,
            configured: false,
            configured_size: None,
            last_requested_size: None,
            last_anchor: None,
            last_margins: None,
            last_click_through: None,
            awaiting_resize_configure: false,
            resize_requested_at: None,
            resize_sync_gen: 0,
            frame_pending: false,
            frame_requested_at: None,
            pending_alpha_redraw: false,
            initialized: false,
            exit: false,
            current_frame: None,
            current_cfg: OverlayWindowConfig::default(),
            effective_alpha: 255,
            bounds_shared: bounds_thread,
            event_tx,
            mon_rect: (0, 0, 1920, 1080),
            last_origin: (0, 0),
            drag: WaylandDragState::default(),
            pressed_hit: None,
        };

        // Perform an initial roundtrip so wl_output metadata & integer scales are populated before first frame.
        let _ = event_queue.roundtrip(&mut state);
        state.sync_outputs_metadata(None);
        let init_target = state.target_output_excluding("auto", "mid_right", None, None);
        state.scale_factor = init_target.scale_factor.clamp(1, 8);
        state
            .surface_scale_shared
            .store(state.scale_factor as u32, Ordering::Relaxed);
        state.initialized = true;

        let Ok(mut event_loop) = EventLoop::<WaylandOverlayState>::try_new() else {
            let _ = ready_tx.send(false);
            return;
        };
        let loop_handle = event_loop.handle();
        if WaylandSource::new(conn, event_queue)
            .insert(loop_handle.clone())
            .is_err()
        {
            let _ = ready_tx.send(false);
            return;
        }
        if loop_handle
            .insert_source(cmd_rx, |ev, _, st| match ev {
                calloop_channel::Event::Msg(cmd) => st.handle_cmd(cmd),
                calloop_channel::Event::Closed => st.exit = true,
            })
            .is_err()
        {
            let _ = ready_tx.send(false);
            return;
        }

        let _ = ready_tx.send(true);
        while !state.exit {
            let wait = if state.awaiting_resize_configure {
                Duration::from_millis(50)
            } else {
                Duration::from_millis(250)
            };
            if event_loop.dispatch(Some(wait), &mut state).is_err() {
                break;
            }
            state.check_resize_fallback();
        }
    });

    match ready_rx.recv_timeout(Duration::from_secs(2)) {
        Ok(true) => Some(LinuxOverlayHandle {
            sender: OverlaySender::Wayland(cmd_tx),
            bounds: bounds_shared,
            surface_scale: Some(surface_scale_shared),
            layer_output_name: Some(layer_output_name_shared),
            output_scales: Some(output_scales_shared),
            backend: "wayland-layershell",
            shut_down: AtomicBool::new(false),
            thread: Mutex::new(Some(thread)),
        }),
        _ => {
            let _ = cmd_tx.send(OverlayCmd::Shutdown);
            drop(cmd_tx);
            join_with_timeout(thread, Duration::from_millis(300));
            None
        }
    }
}

/// Sends a raw X11 SHAPE `ShapeRectangles` request on `ShapeInput` (kind = 2) so click-through
/// works without requiring the optional `shape` Cargo feature in `x11rb`.
fn x11_set_input_click_through(
    conn: &RustConnection,
    win: u32,
    click_through: bool,
    width: u16,
    height: u16,
) {
    let Ok(Some(ext)) = conn.extension_information("SHAPE") else {
        return;
    };
    let mut buf = Vec::with_capacity(24);
    let len_words: u16 = if click_through { 4 } else { 6 };
    buf.push(ext.major_opcode);
    buf.push(1); // X_ShapeRectangles
    buf.extend_from_slice(&len_words.to_ne_bytes());
    buf.push(0); // ShapeSet
    buf.push(2); // ShapeInput
    buf.push(0); // Unsorted
    buf.push(0); // pad
    buf.extend_from_slice(&win.to_ne_bytes());
    buf.extend_from_slice(&0i16.to_ne_bytes());
    buf.extend_from_slice(&0i16.to_ne_bytes());
    if !click_through {
        buf.extend_from_slice(&0i16.to_ne_bytes());
        buf.extend_from_slice(&0i16.to_ne_bytes());
        buf.extend_from_slice(&width.to_ne_bytes());
        buf.extend_from_slice(&height.to_ne_bytes());
    }
    let slices = [IoSlice::new(&buf)];
    if let Ok(cookie) = conn.send_request_without_reply(&slices, Vec::new()) {
        cookie.ignore_error();
    }
}

fn find_argb32_visual(screen: &xproto::Screen) -> Option<(u8, u32)> {
    for depth in &screen.allowed_depths {
        if depth.depth == 32 {
            for vis in &depth.visuals {
                if vis.class == VisualClass::TRUE_COLOR
                    && vis.red_mask == 0x00ff_0000
                    && vis.green_mask == 0x0000_ff00
                    && vis.blue_mask == 0x0000_00ff
                {
                    return Some((32, vis.visual_id));
                }
            }
        }
    }
    None
}

fn x11_intern_atom(conn: &RustConnection, name: &str) -> Option<u32> {
    conn.intern_atom(false, name.as_bytes())
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.atom)
}

fn x11_net_workarea(conn: &RustConnection, root: u32, atom: u32) -> Option<BoundsRect> {
    let reply = conn
        .get_property(false, root, atom, AtomEnum::CARDINAL, 0, 4)
        .ok()?
        .reply()
        .ok()?;
    let mut vals = reply.value32()?;
    let x = vals.next()? as i32;
    let y = vals.next()? as i32;
    let w = vals.next()?;
    let h = vals.next()?;
    if w >= 320 && h >= 200 {
        Some((x, y, w, h))
    } else {
        None
    }
}

fn pick_monitor_info(
    mons: &[MonitorInfo],
    monitor: &str,
    zone: &str,
    custom_xy: Option<(i32, i32)>,
) -> MonitorInfo {
    if zone == "custom" {
        if let Some((cx, cy)) = custom_xy {
            let px = cx.saturating_add(20);
            let py = cy.saturating_add(20);
            if let Some(m) = mons.iter().find(|m| {
                px >= m.work_x
                    && px < m.work_x.saturating_add(m.work_w as i32)
                    && py >= m.work_y
                    && py < m.work_y.saturating_add(m.work_h as i32)
            }) {
                return m.clone();
            }
        }
    }
    if monitor != "auto" && !monitor.trim().is_empty() {
        if let Some(m) = mons.iter().find(|m| m.name == monitor || m.id == monitor) {
            return m.clone();
        }
    }
    mons.iter()
        .find(|m| m.primary)
        .or_else(|| mons.first())
        .cloned()
        .unwrap_or_default()
}

fn union_monitor_bounds(mons: &[MonitorInfo]) -> Option<BoundsRect> {
    if mons.is_empty() {
        return None;
    }
    let x0 = mons.iter().map(|m| m.work_x).min()?;
    let y0 = mons.iter().map(|m| m.work_y).min()?;
    let x1 = mons
        .iter()
        .map(|m| m.work_x.saturating_add(m.work_w as i32))
        .max()?;
    let y1 = mons
        .iter()
        .map(|m| m.work_y.saturating_add(m.work_h as i32))
        .max()?;
    if x1 > x0 && y1 > y0 {
        Some((x0, y0, (x1 - x0) as u32, (y1 - y0) as u32))
    } else {
        None
    }
}

fn list_x11_randr_monitors_on_conn(conn: &RustConnection, root: u32) -> Vec<MonitorInfo> {
    let Ok(reply) = randr::get_monitors(conn, root, true).and_then(|c| {
        c.reply()
            .map_err(|_| x11rb::errors::ConnectionError::UnknownError)
    }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for mo in reply.monitors {
        let name = conn
            .get_atom_name(mo.name)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| String::from_utf8_lossy(&r.name).to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Monitor-{}", out.len() + 1));
        out.push(MonitorInfo {
            id: name.clone(),
            name,
            x: mo.x as i32,
            y: mo.y as i32,
            width: mo.width as u32,
            height: mo.height as u32,
            work_x: mo.x as i32,
            work_y: mo.y as i32,
            work_w: mo.width as u32,
            work_h: mo.height as u32,
            scale: 1.0,
            primary: mo.primary,
        });
    }
    ensure_primary(&mut out);
    out
}

fn refresh_x11_monitors(
    conn: &RustConnection,
    root: u32,
    fallback_rect: BoundsRect,
    cached: &mut Vec<MonitorInfo>,
    fetched_at: &mut Option<Instant>,
) {
    if !cached.is_empty()
        && fetched_at.is_some_and(|t| t.elapsed() < Duration::from_secs(2))
    {
        return;
    }
    let mons = list_x11_randr_monitors_on_conn(conn, root);
    if !mons.is_empty() {
        *cached = mons;
        *fetched_at = Some(Instant::now());
    } else if cached.is_empty() {
        *cached = vec![MonitorInfo {
            x: fallback_rect.0,
            y: fallback_rect.1,
            width: fallback_rect.2,
            height: fallback_rect.3,
            work_x: fallback_rect.0,
            work_y: fallback_rect.1,
            work_w: fallback_rect.2,
            work_h: fallback_rect.3,
            ..MonitorInfo::default()
        }];
        *fetched_at = Some(Instant::now());
    }
}

fn try_spawn_x11_overlay(
    event_tx: Sender<PlatformEvent>,
    bounds_shared: Arc<Mutex<Option<BoundsRect>>>,
) -> Option<LinuxOverlayHandle> {
    let (wake_tx, wake_rx) = create_wake_pipe()?;
    let (cmd_tx, cmd_rx) = mpsc::channel::<OverlayCmd>();
    let (ready_tx, ready_rx) = mpsc::sync_channel::<bool>(1);
    let bounds_thread = Arc::clone(&bounds_shared);

    let thread = thread::spawn(move || {
        let Ok((conn, screen_num)) = RustConnection::connect(None) else {
            let _ = ready_tx.send(false);
            return;
        };
        let Some(screen) = conn.setup().roots.get(screen_num).cloned() else {
            let _ = ready_tx.send(false);
            return;
        };
        let (depth, visual, colormap) = if let Some((d, v)) = find_argb32_visual(&screen) {
            if let Ok(cmap) = conn.generate_id() {
                if conn
                    .create_colormap(ColormapAlloc::NONE, cmap, screen.root, v)
                    .is_ok()
                {
                    (d, v, Some(cmap))
                } else {
                    (screen.root_depth, screen.root_visual, None)
                }
            } else {
                (screen.root_depth, screen.root_visual, None)
            }
        } else {
            (screen.root_depth, screen.root_visual, None)
        };

        let Ok(win) = conn.generate_id() else {
            let _ = ready_tx.send(false);
            return;
        };
        let Ok(gc) = conn.generate_id() else {
            let _ = ready_tx.send(false);
            return;
        };

        let mut aux = CreateWindowAux::new()
            .background_pixel(0)
            .border_pixel(0)
            .override_redirect(1)
            .event_mask(
                EventMask::EXPOSURE
                    | EventMask::VISIBILITY_CHANGE
                    | EventMask::BUTTON_PRESS
                    | EventMask::BUTTON_RELEASE
                    | EventMask::POINTER_MOTION,
            );
        if let Some(cmap) = colormap {
            aux = aux.colormap(cmap);
        }

        if conn
            .create_window(
                depth,
                win,
                screen.root,
                0,
                0,
                16,
                16,
                0,
                WindowClass::INPUT_OUTPUT,
                visual,
                &aux,
            )
            .is_err()
        {
            let _ = ready_tx.send(false);
            return;
        }

        if conn.create_gc(gc, win, &CreateGCAux::new()).is_err() {
            let _ = conn.destroy_window(win);
            let _ = ready_tx.send(false);
            return;
        }

        // Mark overlay window above fullscreen, sticky, and skipped from taskbar/pager.
        if let Some(atom_state) = x11_intern_atom(&conn, "_NET_WM_STATE") {
            let atoms: Vec<u32> = [
                "_NET_WM_STATE_ABOVE",
                "_NET_WM_STATE_STICKY",
                "_NET_WM_STATE_SKIP_TASKBAR",
                "_NET_WM_STATE_SKIP_PAGER",
            ]
            .iter()
            .filter_map(|name| x11_intern_atom(&conn, name))
            .collect();
            if !atoms.is_empty() {
                let bytes: Vec<u8> = atoms.iter().flat_map(|a| a.to_ne_bytes()).collect();
                let _ = conn.change_property(
                    PropMode::REPLACE,
                    win,
                    atom_state,
                    AtomEnum::ATOM,
                    32,
                    atoms.len() as u32,
                    &bytes,
                );
            }
        }
        if let (Some(atom_type), Some(atom_notif)) = (
            x11_intern_atom(&conn, "_NET_WM_WINDOW_TYPE"),
            x11_intern_atom(&conn, "_NET_WM_WINDOW_TYPE_NOTIFICATION"),
        ) {
            let _ = conn.change_property(
                PropMode::REPLACE,
                win,
                atom_type,
                AtomEnum::ATOM,
                32,
                1,
                &atom_notif.to_ne_bytes(),
            );
        }
        if is_gamescope() {
            if let Some(atom_gs) = x11_intern_atom(&conn, "GAMESCOPE_EXTERNAL_OVERLAY") {
                let enabled: u32 = 1;
                let _ = conn.change_property(
                    PropMode::REPLACE,
                    win,
                    atom_gs,
                    AtomEnum::CARDINAL,
                    32,
                    1,
                    &enabled.to_ne_bytes(),
                );
            }
        }
        let atom_net_workarea = x11_intern_atom(&conn, "_NET_WORKAREA");
        let _ = conn.flush();
        let _ = ready_tx.send(true);

        let fallback_screen_rect: BoundsRect = (
            0,
            0,
            (screen.width_in_pixels as u32).max(640),
            (screen.height_in_pixels as u32).max(480),
        );
        let mut mapped = false;
        let mut current_frame: Option<RenderedOverlay> = None;
        let mut current_cfg = OverlayWindowConfig::default();
        let mut effective_alpha: u8 = 255;
        let mut mon_rect: BoundsRect = fallback_screen_rect;
        let mut origin: (i32, i32) = (0, 0);
        let mut drag = X11DragState::default();
        let mut pressed_hit: Option<(String, String)> = None;
        let mut cached_mons: Vec<MonitorInfo> = Vec::new();
        let mut mons_fetched_at: Option<Instant> = None;
        let mut last_raise: Option<Instant> = None;

        let upload_frame = |conn: &RustConnection, frame: &RenderedOverlay, alpha: u8| {
            let w = frame.width;
            let h = frame.height;
            if w == 0 || h == 0 {
                return;
            }
            let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
            if frame.bgra_premul.len() < expected {
                return;
            }
            let mut scaled = vec![0u8; expected];
            scale_premul_bgra(&frame.bgra_premul[..expected], &mut scaled, alpha);
            // Compute strip height from server maximum_request_bytes so wide frames never drop.
            let row_bytes = (w as usize).saturating_mul(4).max(4);
            let max_payload = conn
                .maximum_request_bytes()
                .saturating_sub(256)
                .max(row_bytes);
            let strip_h = ((max_payload / row_bytes) as u32).clamp(1, h.max(1));
            let mut y = 0u32;
            while y < h {
                let rows = (h - y).min(strip_h);
                let start = (y as usize) * row_bytes;
                let end = start + (rows as usize) * row_bytes;
                let _ = conn.put_image(
                    ImageFormat::Z_PIXMAP,
                    win,
                    gc,
                    w.min(u16::MAX as u32) as u16,
                    rows as u16,
                    0,
                    y.min(i16::MAX as u32) as i16,
                    0,
                    depth,
                    &scaled[start..end],
                );
                y += rows;
            }
            let _ = conn.flush();
        };

        let x11_fd = conn.stream().as_raw_fd();
        let wake_fd = wake_rx.as_raw_fd();
        let mut exit_loop = false;

        loop {
            loop {
                match cmd_rx.try_recv() {
                    Ok(OverlayCmd::UpdateFrame(frame, mut cfg)) => {
                        effective_alpha = resolve_effective_alpha(&frame, cfg.global_alpha);
                        if cfg.click_through {
                            pressed_hit = None;
                            if drag.pressing {
                                if let DragReleaseOutcome::Moved(x, y) = drag.on_release(origin) {
                                    cfg.zone = "custom".to_string();
                                    cfg.custom_x = Some(x);
                                    cfg.custom_y = Some(y);
                                    let _ = event_tx.send(PlatformEvent::OverlayMoved { x, y });
                                }
                                drag.reset();
                            }
                        } else if drag.dragging {
                            cfg.zone = "custom".to_string();
                            cfg.custom_x = Some(origin.0);
                            cfg.custom_y = Some(origin.1);
                        }
                        current_cfg = cfg;
                        if !current_cfg.visible || frame.width == 0 || frame.height == 0 {
                            current_frame = Some(frame);
                            pressed_hit = None;
                            drag.reset();
                            if mapped {
                                let _ = conn.unmap_window(win);
                                let _ = conn.flush();
                                mapped = false;
                            }
                            if let Ok(mut b) = bounds_thread.lock() {
                                *b = None;
                            }
                            continue;
                        }
                        refresh_x11_monitors(
                            &conn,
                            screen.root,
                            fallback_screen_rect,
                            &mut cached_mons,
                            &mut mons_fetched_at,
                        );
                        let mon = pick_monitor_info(
                            &cached_mons,
                            &current_cfg.monitor,
                            &current_cfg.zone,
                            current_cfg.custom_x.zip(current_cfg.custom_y),
                        );
                        mon_rect = (mon.work_x, mon.work_y, mon.work_w.max(1), mon.work_h.max(1));
                        origin = cd_overlay::zone_position(
                            &current_cfg.zone,
                            mon.work_x,
                            mon.work_y,
                            mon.work_w.max(1),
                            mon.work_h.max(1),
                            frame.width,
                            frame.height,
                            current_cfg.custom_x,
                            current_cfg.custom_y,
                            mon.scale,
                        );
                        let _ = conn.configure_window(
                            win,
                            &ConfigureWindowAux::new()
                                .x(origin.0)
                                .y(origin.1)
                                .width(frame.width)
                                .height(frame.height)
                                .stack_mode(xproto::StackMode::ABOVE),
                        );
                        x11_set_input_click_through(
                            &conn,
                            win,
                            current_cfg.click_through,
                            frame.width.min(u16::MAX as u32) as u16,
                            frame.height.min(u16::MAX as u32) as u16,
                        );
                        if !mapped {
                            let _ = conn.map_window(win);
                            mapped = true;
                        }
                        if let Ok(mut b) = bounds_thread.lock() {
                            *b = Some((origin.0, origin.1, frame.width, frame.height));
                        }
                        upload_frame(&conn, &frame, effective_alpha);
                        current_frame = Some(frame);
                    }
                    Ok(OverlayCmd::UpdateAlpha(alpha)) => {
                        effective_alpha = alpha;
                        if mapped {
                            if let Some(ref frame) = current_frame {
                                upload_frame(&conn, frame, effective_alpha);
                            }
                        }
                    }
                    Ok(OverlayCmd::Hide) => {
                        current_cfg.visible = false;
                        pressed_hit = None;
                        drag.reset();
                        if mapped {
                            let _ = conn.unmap_window(win);
                            let _ = conn.flush();
                            mapped = false;
                        }
                        if let Ok(mut b) = bounds_thread.lock() {
                            *b = None;
                        }
                    }
                    Ok(OverlayCmd::Shutdown) | Err(mpsc::TryRecvError::Disconnected) => {
                        exit_loop = true;
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            if exit_loop {
                break;
            }

            // Drain and dispatch all pending X11 events until a full pass yields none,
            // because reply()-based queries inside handlers (e.g. RandR/workarea on ButtonPress)
            // can pull subsequent events out of the socket into x11rb's internal queue before poll().
            loop {
                let mut x_events = Vec::new();
                loop {
                    match conn.poll_for_event() {
                        Ok(Some(ev)) => x_events.push(ev),
                        Ok(None) => break,
                        Err(_) => {
                            exit_loop = true;
                            break;
                        }
                    }
                }
                if exit_loop || x_events.is_empty() {
                    break;
                }

                for (idx, ev) in x_events.iter().enumerate() {
                    match ev {
                        X11Event::Expose(ex) if ex.count == 0 => {
                            if mapped {
                                if let Some(ref frame) = current_frame {
                                    upload_frame(&conn, frame, effective_alpha);
                                }
                            }
                        }
                        X11Event::VisibilityNotify(vn) => {
                            if mapped
                                && vn.state != xproto::Visibility::UNOBSCURED
                                && last_raise
                                    .is_none_or(|t| t.elapsed() >= Duration::from_millis(200))
                            {
                                let _ = conn.configure_window(
                                    win,
                                    &ConfigureWindowAux::new().stack_mode(xproto::StackMode::ABOVE),
                                );
                                let _ = conn.flush();
                                last_raise = Some(Instant::now());
                            }
                        }
                        X11Event::ButtonPress(bp) if bp.detail == 1 && !current_cfg.click_through => {
                            let hit = current_frame.as_ref().and_then(|frame| {
                                hit_test_zones(&frame.hit_zones, bp.event_x as f32, bp.event_y as f32)
                            });
                            if let Some(h) = hit {
                                pressed_hit = Some(h);
                            } else {
                                pressed_hit = None;
                                refresh_x11_monitors(
                                    &conn,
                                    screen.root,
                                    fallback_screen_rect,
                                    &mut cached_mons,
                                    &mut mons_fetched_at,
                                );
                                let desktop_bounds =
                                    union_monitor_bounds(&cached_mons).unwrap_or(mon_rect);
                                let work_bounds = if cached_mons.len() <= 1 {
                                    atom_net_workarea
                                        .and_then(|atom| x11_net_workarea(&conn, screen.root, atom))
                                        .and_then(|wa| intersect_bounds(desktop_bounds, wa))
                                        .unwrap_or(desktop_bounds)
                                } else {
                                    desktop_bounds
                                };
                                drag.on_press((bp.root_x as i32, bp.root_y as i32), origin, work_bounds);
                            }
                        }
                        X11Event::MotionNotify(mn) if drag.pressing && !current_cfg.click_through => {
                            if matches!(x_events.get(idx + 1), Some(X11Event::MotionNotify(_))) {
                                continue;
                            }
                            let (ww, wh) = current_frame
                                .as_ref()
                                .map(|f| (f.width, f.height))
                                .unwrap_or((320, 200));
                            if let Some((nx, ny)) = drag.on_motion(
                                (mn.root_x as i32, mn.root_y as i32),
                                &mut origin,
                                (ww, wh),
                            ) {
                                let _ = conn.configure_window(
                                    win,
                                    &ConfigureWindowAux::new().x(nx).y(ny),
                                );
                                let _ = conn.flush();
                                if let Ok(mut b) = bounds_thread.lock() {
                                    *b = Some((nx, ny, ww, wh));
                                }
                            }
                            // Emit OverlayMoved only on ButtonRelease to avoid config fsync storms.
                        }
                        X11Event::ButtonRelease(br)
                            if br.detail == 1 && (drag.pressing || pressed_hit.is_some()) =>
                        {
                            if let Some((p_cmd, p_id)) = pressed_hit.take() {
                                if !current_cfg.click_through {
                                    let hit_now = current_frame.as_ref().and_then(|frame| {
                                        hit_test_zones(
                                            &frame.hit_zones,
                                            br.event_x as f32,
                                            br.event_y as f32,
                                        )
                                    });
                                    if hit_now.as_ref() == Some(&(p_cmd.clone(), p_id.clone())) {
                                        let _ = event_tx
                                            .send(PlatformEvent::OverlayHit { cmd: p_cmd, id: p_id });
                                    }
                                }
                            } else {
                                match drag.on_release(origin) {
                                    DragReleaseOutcome::Moved(x, y) => {
                                        current_cfg.zone = "custom".to_string();
                                        current_cfg.custom_x = Some(x);
                                        current_cfg.custom_y = Some(y);
                                        let _ = event_tx.send(PlatformEvent::OverlayMoved { x, y });
                                    }
                                    DragReleaseOutcome::Click if !current_cfg.click_through => {
                                        if let Some(ref frame) = current_frame {
                                            if let Some((cmd, id)) = hit_test_zones(
                                                &frame.hit_zones,
                                                br.event_x as f32,
                                                br.event_y as f32,
                                            ) {
                                                let _ = event_tx
                                                    .send(PlatformEvent::OverlayHit { cmd, id });
                                            }
                                        }
                                    }
                                    DragReleaseOutcome::Click
                                    | DragReleaseOutcome::DragNoOp
                                    | DragReleaseOutcome::None => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            if exit_loop {
                break;
            }

            let _ = conn.flush();
            let mut fds = [
                libc::pollfd {
                    fd: x11_fd,
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: wake_fd,
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: `fds` holds two valid open fds owned by this thread until poll returns.
            let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
            if rc < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if (fds[1].revents & libc::POLLIN) != 0 {
                wake_rx.drain();
            }
            if (fds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
                break;
            }
        }

        let _ = conn.free_gc(gc);
        let _ = conn.destroy_window(win);
        if let Some(cmap) = colormap {
            let _ = conn.free_colormap(cmap);
        }
        let _ = conn.flush();
    });

    match ready_rx.recv_timeout(Duration::from_secs(2)) {
        Ok(true) => Some(LinuxOverlayHandle {
            sender: OverlaySender::X11 {
                tx: cmd_tx,
                wake: wake_tx,
            },
            bounds: bounds_shared,
            surface_scale: None,
            layer_output_name: None,
            output_scales: None,
            backend: "x11-overlay",
            shut_down: AtomicBool::new(false),
            thread: Mutex::new(Some(thread)),
        }),
        _ => {
            let _ = cmd_tx.send(OverlayCmd::Shutdown);
            wake_tx.wake();
            drop(cmd_tx);
            drop(wake_tx);
            join_with_timeout(thread, Duration::from_millis(300));
            None
        }
    }
}

fn spawn_headless_overlay(
    bounds_shared: Arc<Mutex<Option<BoundsRect>>>,
) -> LinuxOverlayHandle {
    let (cmd_tx, cmd_rx) = mpsc::channel::<OverlayCmd>();
    let bounds_clone = Arc::clone(&bounds_shared);
    let thread = thread::spawn(move || {
        while let Ok(cmd) = cmd_rx.recv() {
            match cmd {
                OverlayCmd::UpdateFrame(frame, cfg) => {
                    if !cfg.visible || frame.width == 0 || frame.height == 0 {
                        if let Ok(mut b) = bounds_clone.lock() {
                            *b = None;
                        }
                        continue;
                    }
                    let mons = list_monitors();
                    let mon = pick_monitor_info(
                        &mons,
                        &cfg.monitor,
                        &cfg.zone,
                        cfg.custom_x.zip(cfg.custom_y),
                    );
                    let (ox, oy) = cd_overlay::zone_position(
                        &cfg.zone,
                        mon.work_x,
                        mon.work_y,
                        mon.work_w.max(1),
                        mon.work_h.max(1),
                        frame.width,
                        frame.height,
                        cfg.custom_x,
                        cfg.custom_y,
                        mon.scale,
                    );
                    if let Ok(mut b) = bounds_clone.lock() {
                        *b = Some((ox, oy, frame.width, frame.height));
                    }
                }
                OverlayCmd::UpdateAlpha(_) => {}
                OverlayCmd::Hide => {
                    if let Ok(mut b) = bounds_clone.lock() {
                        *b = None;
                    }
                }
                OverlayCmd::Shutdown => break,
            }
        }
    });

    LinuxOverlayHandle {
        sender: OverlaySender::Generic(cmd_tx),
        bounds: bounds_shared,
        surface_scale: None,
        layer_output_name: None,
        output_scales: None,
        backend: "headless",
        shut_down: AtomicBool::new(false),
        thread: Mutex::new(Some(thread)),
    }
}

// ============================================================================
// 3. System Tray via ksni 0.4
// ============================================================================

fn decode_tray_icon_pixmap() -> Vec<ksni::Icon> {
    static CACHED: OnceLock<Vec<ksni::Icon>> = OnceLock::new();
    CACHED
        .get_or_init(|| {
            let Ok(img) = image::load_from_memory_with_format(TRAY_ICON_PNG, image::ImageFormat::Png)
            else {
                return Vec::new();
            };
            let (width, height) = img.dimensions();
            let mut data = img.into_rgba8().into_vec();
            for px in data.as_chunks_mut::<4>().0 {
                // Convert RGBA to ARGB32 network byte order expected by StatusNotifierItem.
                px.rotate_right(1);
            }
            vec![ksni::Icon {
                width: width as i32,
                height: height as i32,
                data,
            }]
        })
        .clone()
}

struct CargoDeckTray {
    state: TrayState,
    tx: Sender<PlatformEvent>,
}

impl ksni::Tray for CargoDeckTray {
    fn id(&self) -> String {
        TRAY_ID.to_string()
    }

    fn title(&self) -> String {
        TRAY_TITLE.to_string()
    }

    fn icon_name(&self) -> String {
        // Leave empty so StatusNotifier hosts (Waybar/SwayNC/AppIndicator) render our embedded icon_pixmap.
        String::new()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        decode_tray_icon_pixmap()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            icon_name: String::new(),
            icon_pixmap: decode_tray_icon_pixmap(),
            title: TRAY_TITLE.to_string(),
            description: String::new(),
        }
    }

    fn activate(&mut self, _x: i32, _y: i32, _xdg_token: Option<String>) {
        let _ = self.tx.send(PlatformEvent::TrayOpen);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::{CheckmarkItem, MenuItem, StandardItem};
        let lang: Lang = self.state.lang;
        vec![
            StandardItem {
                label: t_or(lang, "tray_open").to_string(),
                activate: Box::new(|this: &mut Self, _| {
                    let _ = this.tx.send(PlatformEvent::TrayOpen);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: t_or(lang, "scan_now").to_string(),
                activate: Box::new(|this: &mut Self, _| {
                    let _ = this.tx.send(PlatformEvent::TrayScan);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            CheckmarkItem {
                label: t_or(lang, "tray_ovl").to_string(),
                checked: self.state.overlay_on,
                activate: Box::new(|this: &mut Self, _| {
                    let _ = this.tx.send(PlatformEvent::TrayToggleOverlay);
                }),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: t_or(lang, "tray_lock").to_string(),
                checked: self.state.overlay_locked,
                activate: Box::new(|this: &mut Self, _| {
                    let _ = this.tx.send(PlatformEvent::TrayToggleLock);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            CheckmarkItem {
                label: t_or(lang, "tray_pin").to_string(),
                checked: self.state.topmost,
                activate: Box::new(|this: &mut Self, _| {
                    let _ = this.tx.send(PlatformEvent::TrayToggleTopmost);
                }),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: t_or(lang, "tray_compact").to_string(),
                checked: self.state.compact,
                activate: Box::new(|this: &mut Self, _| {
                    let _ = this.tx.send(PlatformEvent::TrayToggleCompact);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: t_or(lang, "tray_quit").to_string(),
                activate: Box::new(|this: &mut Self, _| {
                    let _ = this.tx.send(PlatformEvent::TrayQuit);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

pub struct LinuxTrayHandle {
    update_tx: Mutex<Option<Sender<TrayState>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for LinuxTrayHandle {
    fn drop(&mut self) {
        self.close();
    }
}

impl LinuxTrayHandle {
    pub fn update(&self, state: TrayState) {
        if let Ok(guard) = self.update_tx.lock() {
            if let Some(ref tx) = *guard {
                let _ = tx.send(state);
            }
        }
    }

    pub fn close(&self) {
        if let Ok(mut guard) = self.update_tx.lock() {
            *guard = None;
        }
        if let Ok(mut guard) = self.thread.lock() {
            if let Some(handle) = guard.take() {
                join_with_timeout(handle, Duration::from_millis(300));
            }
        }
    }
}

pub fn spawn_tray(initial: TrayState, tx: Sender<PlatformEvent>) -> LinuxTrayHandle {
    let (update_tx, update_rx) = mpsc::channel::<TrayState>();
    let thread = thread::spawn(move || {
        let tray = CargoDeckTray {
            state: initial,
            tx,
        };
        let handle = match tray.assume_sni_available(true).spawn() {
            Ok(h) => Some(h),
            Err(e) => {
                tracing::info!(error = %e, "system tray unavailable (no D-Bus StatusNotifierWatcher)");
                None
            }
        };

        while let Ok(mut next_state) = update_rx.recv() {
            // Coalesce rapid state updates to keep D-Bus menu refreshes minimal.
            while let Ok(newer) = update_rx.try_recv() {
                next_state = newer;
            }
            if let Some(ref h) = handle {
                let _ = h.update(|t| {
                    t.state = next_state;
                });
            }
        }

        if let Some(h) = handle {
            h.shutdown().wait();
        }
    });

    LinuxTrayHandle {
        update_tx: Mutex::new(Some(update_tx)),
        thread: Mutex::new(Some(thread)),
    }
}

// ============================================================================
// 4. Global Hotkeys (Wayland GlobalShortcuts Portal + X11/XWayland RECORD)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct ModFlags {
    ctrl: bool,
    alt: bool,
    shift: bool,
    cmd: bool,
}

impl ModFlags {
    fn count(self) -> usize {
        usize::from(self.ctrl)
            + usize::from(self.alt)
            + usize::from(self.shift)
            + usize::from(self.cmd)
    }

    fn matches(self, held: ModFlags, key: &str) -> bool {
        if (self.ctrl && !held.ctrl)
            || (self.alt && !held.alt)
            || (self.shift && !held.shift)
            || (self.cmd && !held.cmd)
        {
            return false;
        }
        let extra_ctrl = held.ctrl && !self.ctrl;
        let extra_alt = held.alt && !self.alt;
        let extra_cmd = held.cmd && !self.cmd;
        let extra_shift = held.shift && !self.shift;
        if extra_ctrl || extra_alt || extra_cmd {
            return false;
        }
        if !extra_shift {
            return true;
        }
        // Allow Shift as an extra modifier for single non-alphanumeric symbol keys (e.g. '+' or '<').
        let mut chars = key.chars();
        matches!((chars.next(), chars.next()), (Some(c), None) if !c.is_alphanumeric())
    }
}

fn canonical_modifier(token: &str) -> Option<&'static str> {
    match token {
        "ctrl" | "ctrl_l" | "ctrl_r" | "control" => Some("ctrl"),
        "alt" | "alt_l" | "alt_r" => Some("alt"),
        "shift" | "shift_l" | "shift_r" => Some("shift"),
        "cmd" | "cmd_l" | "cmd_r" | "super" | "super_l" | "super_r" | "meta" | "logo" => Some("cmd"),
        _ => None,
    }
}

fn parse_hotkey_combo(combo: &str) -> (ModFlags, String) {
    let s = combo.trim();
    if s.is_empty() {
        return (ModFlags::default(), String::new());
    }
    if s == "+" {
        return (ModFlags::default(), "+".to_string());
    }
    let mut parts: Vec<String> = if let Some(prefix) = s.strip_suffix("++") {
        let mut v: Vec<String> = prefix
            .split('+')
            .map(|p| p.trim().to_lowercase())
            .filter(|p| !p.is_empty())
            .collect();
        v.push("+".to_string());
        v
    } else {
        s.split('+')
            .map(|p| p.trim().to_lowercase())
            .filter(|p| !p.is_empty())
            .collect()
    };
    if parts.is_empty() {
        return (ModFlags::default(), String::new());
    }
    let Some(key_raw) = parts.pop() else {
        return (ModFlags::default(), String::new());
    };
    let mut mods = ModFlags::default();
    for p in parts {
        let stripped = p.trim_matches(|c| c == '<' || c == '>');
        match canonical_modifier(stripped) {
            Some("ctrl") => mods.ctrl = true,
            Some("alt") => mods.alt = true,
            Some("shift") => mods.shift = true,
            Some("cmd") => mods.cmd = true,
            _ => {}
        }
    }
    let mut key = if key_raw.len() >= 3 && key_raw.starts_with('<') && key_raw.ends_with('>') {
        key_raw[1..key_raw.len() - 1].to_string()
    } else {
        key_raw
    };
    if key == "plus" {
        key = "+".to_string();
    } else if key == "less" {
        key = "<".to_string();
    }
    (mods, key)
}

fn combo_to_portal_trigger(combo: &str) -> Option<String> {
    let (mods, key) = parse_hotkey_combo(combo);
    if key.is_empty() {
        return None;
    }
    // Parse F1..=F24 strictly so single letter "f" (<ctrl>+f) falls through to the ASCII key branch.
    let sym = if let Some(num) = key
        .strip_prefix('f')
        .filter(|rest| {
            !rest.is_empty() && rest.len() <= 2 && rest.chars().all(|c| c.is_ascii_digit())
        })
        .and_then(|rest| rest.parse::<u8>().ok())
        .filter(|&n| (1..=24).contains(&n))
    {
        Some(format!("F{num}"))
    } else if key.len() == 1 && key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) {
        Some(key.clone())
    } else {
        portal_symbol_name(&key).map(str::to_string)
    }?;

    let mut out = Vec::new();
    if mods.ctrl {
        out.push("CTRL".to_string());
    }
    if mods.alt {
        out.push("ALT".to_string());
    }
    if mods.shift {
        out.push("SHIFT".to_string());
    }
    if mods.cmd {
        out.push("LOGO".to_string());
    }
    out.push(sym);
    Some(out.join("+"))
}

fn portal_symbol_name(key: &str) -> Option<&'static str> {
    Some(match key {
        "ö" => "odiaeresis",
        "ä" => "adiaeresis",
        "ü" => "udiaeresis",
        "ß" => "ssharp",
        "é" => "eacute",
        "è" => "egrave",
        "à" => "agrave",
        "ç" => "ccedilla",
        "ù" => "ugrave",
        "´" => "acute",
        "¨" => "diaeresis",
        "§" => "section",
        "²" => "twosuperior",
        "+" | "plus" => "plus",
        "-" => "minus",
        "#" => "numbersign",
        ";" => "semicolon",
        "'" => "apostrophe",
        "/" => "slash",
        "[" => "bracketleft",
        "]" => "bracketright",
        "\\" => "backslash",
        "=" => "equal",
        "`" => "grave",
        "." => "period",
        "," => "comma",
        "<" => "less",
        ">" => "greater",
        ":" => "colon",
        "?" => "question",
        "!" => "exclam",
        "*" => "asterisk",
        "(" => "parenleft",
        ")" => "parenright",
        "_" => "underscore",
        "\"" => "quotedbl",
        "~" => "asciitilde",
        "|" => "bar",
        "{" => "braceleft",
        "}" => "braceright",
        "@" => "at",
        "$" => "dollar",
        "%" => "percent",
        "^" => "asciicircum",
        "&" => "ampersand",
        "space" => "space",
        "enter" | "return" => "Return",
        "tab" => "Tab",
        "home" => "Home",
        "end" => "End",
        "insert" => "Insert",
        "delete" => "Delete",
        "pause" => "Pause",
        "scroll_lock" => "Scroll_Lock",
        "print_screen" => "Print",
        "page_up" => "Prior",
        "page_down" => "Next",
        "backspace" => "BackSpace",
        "esc" | "escape" => "Escape",
        "up" => "Up",
        "down" => "Down",
        "left" => "Left",
        "right" => "Right",
        _ => return None,
    })
}

fn keysym_to_key_name(ks: u32) -> Option<String> {
    if ks == 0 {
        return None;
    }
    let named = match ks {
        0xffe3 => "ctrl_l",
        0xffe4 => "ctrl_r",
        0xffe9 => "alt_l",
        0xffea => "alt_r",
        0xffe1 => "shift_l",
        0xffe2 => "shift_r",
        0xffeb => "cmd_l",
        0xffec => "cmd_r",
        0xff0d | 0xff8d => "enter",
        0x0020 => "space",
        0xff09 => "tab",
        0xff08 => "backspace",
        0xff1b => "esc",
        0xff63 => "insert",
        0xffff => "delete",
        0xff50 => "home",
        0xff57 => "end",
        0xff55 => "page_up",
        0xff56 => "page_down",
        0xff51 => "left",
        0xff52 => "up",
        0xff53 => "right",
        0xff54 => "down",
        0xff13 => "pause",
        0xff14 => "scroll_lock",
        0xff61 => "print_screen",
        0x002b | 0xffab => "+",
        0x002d | 0xffad => "-",
        0xfe50 => "`",
        0xfe51 => "´",
        0xfe52 => "^",
        0xfe53 => "~",
        0xfe54 => "¯",
        0xfe55 => "˘",
        0xfe56 => "˙",
        0xfe57 => "¨",
        _ => "",
    };
    if !named.is_empty() {
        return Some(named.to_string());
    }
    if (0xffbe..=0xffd5).contains(&ks) {
        return Some(format!("f{}", ks - 0xffbe + 1));
    }
    if (0xffb0..=0xffb9).contains(&ks) {
        let digit = (b'0' + (ks - 0xffb0) as u8) as char;
        return Some(digit.to_string());
    }
    if (0x0021..=0x00ff).contains(&ks) {
        if let Some(ch) = char::from_u32(ks) {
            return Some(ch.to_lowercase().to_string());
        }
    }
    if (0x0100_0000..=0x0110_ffff).contains(&ks) {
        if let Some(ch) = char::from_u32(ks - 0x0100_0000) {
            return Some(ch.to_lowercase().to_string());
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum HotkeyAction {
    Scan,
    Overlay,
    Lock,
    Picker,
    Next,
    Prev,
    Replan,
    Up,
    Down,
    Enter,
}

impl HotkeyAction {
    fn to_event(self) -> PlatformEvent {
        match self {
            Self::Scan => PlatformEvent::HotkeyScan,
            Self::Overlay => PlatformEvent::HotkeyToggleOverlay,
            Self::Lock => PlatformEvent::HotkeyToggleLock,
            Self::Picker => PlatformEvent::HotkeyPicker,
            Self::Next => PlatformEvent::HotkeyNext,
            Self::Prev => PlatformEvent::HotkeyPrev,
            Self::Replan => PlatformEvent::HotkeyReplan,
            Self::Up => PlatformEvent::HotkeyUp,
            Self::Down => PlatformEvent::HotkeyDown,
            Self::Enter => PlatformEvent::HotkeyEnter,
        }
    }
}

#[derive(Clone, Debug, Eq)]
struct HotkeyBindings {
    scan_key: String,
    ovl_key: String,
    lock_key: String,
    peek_key: String,
    lang: Lang,
}

impl PartialEq for HotkeyBindings {
    fn eq(&self, other: &Self) -> bool {
        // Ignore `lang` so UI language switches never tear down & re-prompt Portal GlobalShortcuts.
        self.scan_key == other.scan_key
            && self.ovl_key == other.ovl_key
            && self.lock_key == other.lock_key
            && self.peek_key == other.peek_key
    }
}

impl HotkeyBindings {
    fn from_cfg(cfg: &Config) -> Self {
        Self {
            scan_key: cfg.scan_key.clone(),
            ovl_key: cfg.ovl_key.clone(),
            lock_key: cfg.lock_key.clone(),
            peek_key: cfg.peek_key.clone(),
            lang: cfg.effective_lang(),
        }
    }
}

struct HotkeyShared {
    bindings: HotkeyBindings,
    running: bool,
    overlay_visible: bool,
    capturing_key: bool,
    portal_ok: bool,
    portal_bound_label: String,
    x11_ok: bool,
    last_fire: HashMap<HotkeyAction, Instant>,
    peek_active: bool,
    peek_gen: u64,
}

impl HotkeyShared {
    fn new(cfg: &Config) -> Self {
        Self {
            bindings: HotkeyBindings::from_cfg(cfg),
            running: false,
            overlay_visible: cfg.overlay,
            capturing_key: false,
            portal_ok: false,
            portal_bound_label: String::new(),
            x11_ok: false,
            last_fire: HashMap::new(),
            peek_active: false,
            peek_gen: 0,
        }
    }

    fn try_fire_action(&mut self, action: HotkeyAction, tx: &Sender<PlatformEvent>) {
        if self.capturing_key {
            return;
        }
        match action {
            HotkeyAction::Scan if !self.running => return,
            HotkeyAction::Picker
            | HotkeyAction::Next
            | HotkeyAction::Prev
            | HotkeyAction::Replan
            | HotkeyAction::Up
            | HotkeyAction::Down
            | HotkeyAction::Enter
                if !self.overlay_visible =>
            {
                return;
            }
            _ => {}
        }
        let now = Instant::now();
        if let Some(prev) = self.last_fire.get(&action) {
            if now.duration_since(*prev) < Duration::from_millis(400) {
                return;
            }
        }
        self.last_fire.insert(action, now);
        let _ = tx.send(action.to_event());
    }
}

const PEEK_WATCHDOG_TIMEOUT: Duration = Duration::from_secs(10);
const PEEK_RELEASE_DEBOUNCE: Duration = Duration::from_millis(100);

type PeekTimer = Arc<(Mutex<PeekTimerState>, Condvar)>;

#[derive(Default)]
struct PeekTimerState {
    watchdog_deadline: Option<(Instant, u64)>,
    debounce_deadline: Option<(Instant, u64)>,
    stop: bool,
}

fn trigger_peek_on(
    shared: &Arc<Mutex<HotkeyShared>>,
    peek_timer: &PeekTimer,
    tx: &Sender<PlatformEvent>,
) {
    trigger_peek_on_with_timeout(shared, peek_timer, tx, PEEK_WATCHDOG_TIMEOUT);
}

fn trigger_peek_on_with_timeout(
    shared: &Arc<Mutex<HotkeyShared>>,
    peek_timer: &PeekTimer,
    tx: &Sender<PlatformEvent>,
    watchdog_timeout: Duration,
) {
    let (fire, generation) = {
        let Ok(mut st) = shared.lock() else {
            return;
        };
        if st.capturing_key {
            return;
        }
        st.peek_gen = st.peek_gen.wrapping_add(1);
        let generation = st.peek_gen;
        let was_active = st.peek_active;
        st.peek_active = true;
        (!was_active, generation)
    };
    if let Ok(mut timer) = peek_timer.0.lock() {
        // 10s watchdog clears stuck peek if a release event is ever lost across focus/Alt-Tab transitions.
        timer.watchdog_deadline = Some((Instant::now() + watchdog_timeout, generation));
        timer.debounce_deadline = None;
        peek_timer.1.notify_one();
    }
    if fire {
        let _ = tx.send(PlatformEvent::HotkeyPeek(true));
    }
}

fn schedule_peek_off_debounced(shared: &Arc<Mutex<HotkeyShared>>, peek_timer: &PeekTimer) {
    schedule_peek_off_with_timeout(shared, peek_timer, PEEK_RELEASE_DEBOUNCE);
}

fn schedule_peek_off_with_timeout(
    shared: &Arc<Mutex<HotkeyShared>>,
    peek_timer: &PeekTimer,
    debounce_timeout: Duration,
) {
    let generation = {
        let Ok(st) = shared.lock() else {
            return;
        };
        if !st.peek_active {
            return;
        }
        st.peek_gen
    };
    if let Ok(mut timer) = peek_timer.0.lock() {
        // 100ms debounce prevents X11 key auto-repeat and KWin secondary-key Deactivated quirks.
        timer.debounce_deadline = Some((Instant::now() + debounce_timeout, generation));
        peek_timer.1.notify_one();
    }
}

fn end_peek_if_gen(
    shared: &Arc<Mutex<HotkeyShared>>,
    peek_timer: &PeekTimer,
    tx: &Sender<PlatformEvent>,
    expected_gen: Option<u64>,
) {
    let fire = {
        let Ok(mut st) = shared.lock() else {
            return;
        };
        if let Some(g) = expected_gen {
            if st.peek_gen != g {
                return;
            }
        }
        if st.peek_active {
            st.peek_active = false;
            true
        } else {
            false
        }
    };
    if fire || expected_gen.is_none() {
        if let Ok(mut timer) = peek_timer.0.lock() {
            match expected_gen {
                None => {
                    timer.watchdog_deadline = None;
                    timer.debounce_deadline = None;
                }
                Some(g) => {
                    if timer.watchdog_deadline.is_some_and(|(_, wg)| wg == g) {
                        timer.watchdog_deadline = None;
                    }
                    if timer.debounce_deadline.is_some_and(|(_, dg)| dg == g) {
                        timer.debounce_deadline = None;
                    }
                }
            }
        }
    }
    if fire {
        let _ = tx.send(PlatformEvent::HotkeyPeek(false));
    }
}

/// Single persistent watchdog/debounce thread for Hold-to-Peek so X11 key auto-repeat never spawns threads.
fn run_peek_watchdog_thread(
    shared: Arc<Mutex<HotkeyShared>>,
    peek_timer: PeekTimer,
    tx: Sender<PlatformEvent>,
) {
    let (lock, cvar) = &*peek_timer;
    let Ok(mut state) = lock.lock() else {
        return;
    };
    loop {
        if state.stop {
            break;
        }
        let now = Instant::now();
        let mut expired_gen: Option<u64> = None;

        if let Some((dl, g)) = state.debounce_deadline {
            if now >= dl {
                state.debounce_deadline = None;
                if state.watchdog_deadline.is_some_and(|(_, wg)| wg == g) {
                    state.watchdog_deadline = None;
                }
                expired_gen = Some(g);
            }
        }
        if expired_gen.is_none() {
            if let Some((dl, g)) = state.watchdog_deadline {
                if now >= dl {
                    state.watchdog_deadline = None;
                    if state.debounce_deadline.is_some_and(|(_, dg)| dg == g) {
                        state.debounce_deadline = None;
                    }
                    expired_gen = Some(g);
                }
            }
        }

        if let Some(g) = expired_gen {
            // Release timer lock before acquiring `shared` to avoid lock-order inversion.
            drop(state);
            end_peek_if_gen(&shared, &peek_timer, &tx, Some(g));
            let Ok(reacquired) = lock.lock() else {
                return;
            };
            state = reacquired;
            continue;
        }

        let next_deadline = match (state.debounce_deadline, state.watchdog_deadline) {
            (Some((a, _)), Some((b, _))) => Some(a.min(b)),
            (Some((a, _)), None) => Some(a),
            (None, Some((b, _))) => Some(b),
            (None, None) => None,
        };
        match next_deadline {
            Some(dl) => {
                let wait = dl.saturating_duration_since(now);
                let Ok((guard, _)) = cvar.wait_timeout(state, wait) else {
                    return;
                };
                state = guard;
            }
            None => {
                let Ok(guard) = cvar.wait(state) else {
                    return;
                };
                state = guard;
            }
        }
    }
}

pub struct LinuxHotkeyHandle {
    shared: Arc<Mutex<HotkeyShared>>,
    stop_flag: Arc<AtomicBool>,
    stopped: AtomicBool,
    peek_timer: PeekTimer,
    event_tx: Sender<PlatformEvent>,
    portal_rebind_tx: Mutex<Option<tokio::sync::mpsc::UnboundedSender<HotkeyBindings>>>,
    x11_disable: Arc<Mutex<Option<u32>>>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl Drop for LinuxHotkeyHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

impl LinuxHotkeyHandle {
    pub fn stop(&self) {
        if !self.stopped.swap(true, Ordering::SeqCst) {
            self.stop_flag.store(true, Ordering::SeqCst);
            if let Ok(mut timer) = self.peek_timer.0.lock() {
                timer.stop = true;
            }
            self.peek_timer.1.notify_all();
            if let Ok(mut tx) = self.portal_rebind_tx.lock() {
                *tx = None;
            }
            if let Ok(mut g) = PORTAL_CONFIG_TX.get_or_init(|| Mutex::new(None)).lock() {
                *g = None;
            }
            if let Ok(mut ctx_opt) = self.x11_disable.lock() {
                if let Some(ctx) = ctx_opt.take() {
                    if let Ok((ctrl, _)) = RustConnection::connect(None) {
                        let _ = ctrl.record_disable_context(ctx);
                        let _ = ctrl.flush();
                    }
                }
            }
        }
        if let Ok(mut threads) = self.threads.lock() {
            for handle in threads.drain(..) {
                join_with_timeout(handle, Duration::from_millis(250));
            }
        }
    }

    pub fn update_config(
        &self,
        cfg: &Config,
        running: bool,
        overlay_visible: bool,
        capturing_key: bool,
    ) {
        let new_bindings = HotkeyBindings::from_cfg(cfg);
        let (keys_changed, release_peek) = if let Ok(mut st) = self.shared.lock() {
            let changed = st.bindings != new_bindings;
            let should_release_peek = capturing_key && st.peek_active;
            st.bindings = new_bindings.clone();
            st.running = running;
            st.overlay_visible = overlay_visible;
            st.capturing_key = capturing_key;
            (changed, should_release_peek)
        } else {
            (false, false)
        };
        if release_peek {
            end_peek_if_gen(&self.shared, &self.peek_timer, &self.event_tx, None);
        }
        if keys_changed {
            if let Ok(guard) = self.portal_rebind_tx.lock() {
                if let Some(ref tx) = *guard {
                    let _ = tx.send(new_bindings);
                }
            }
        }
    }

    pub fn backend_status(&self) -> String {
        let Ok(st) = self.shared.lock() else {
            return "none".to_string();
        };
        match (st.portal_ok, st.x11_ok) {
            (true, true) => {
                if st.portal_bound_label.is_empty() {
                    "portal+x11".to_string()
                } else {
                    format!("portal+x11 ({})", st.portal_bound_label)
                }
            }
            (true, false) => {
                if st.portal_bound_label.is_empty() {
                    "portal".to_string()
                } else {
                    format!("portal ({})", st.portal_bound_label)
                }
            }
            (false, true) => "x11".to_string(),
            (false, false) => "none".to_string(),
        }
    }
}

pub fn spawn_hotkeys(cfg: &Config, tx: Sender<PlatformEvent>) -> LinuxHotkeyHandle {
    let shared = Arc::new(Mutex::new(HotkeyShared::new(cfg)));
    let stop_flag = Arc::new(AtomicBool::new(false));
    let peek_timer: PeekTimer = Arc::new((Mutex::new(PeekTimerState::default()), Condvar::new()));
    let x11_disable = Arc::new(Mutex::new(None));
    let mut threads = Vec::new();

    // Persistent Hold-to-Peek watchdog/debounce thread (replaces per-keypress thread spawning).
    {
        let shared_wd = Arc::clone(&shared);
        let timer_wd = Arc::clone(&peek_timer);
        let tx_wd = tx.clone();
        threads.push(thread::spawn(move || {
            run_peek_watchdog_thread(shared_wd, timer_wd, tx_wd);
        }));
    }

    // 1. Wayland GlobalShortcuts Portal listener via zbus 5.
    let portal_rebind_tx = if has_dbus_session() {
        let (rebind_tx, rebind_rx) = tokio::sync::mpsc::unbounded_channel();
        let (cfg_tx, cfg_rx) = tokio::sync::mpsc::unbounded_channel();
        if let Ok(mut g) = PORTAL_CONFIG_TX.get_or_init(|| Mutex::new(None)).lock() {
            *g = Some(cfg_tx);
        }
        let shared_p = Arc::clone(&shared);
        let stop_p = Arc::clone(&stop_flag);
        let timer_p = Arc::clone(&peek_timer);
        let tx_p = tx.clone();
        let initial_bindings = HotkeyBindings::from_cfg(cfg);
        threads.push(thread::spawn(move || {
            run_portal_hotkeys_thread(
                initial_bindings,
                shared_p,
                stop_p,
                timer_p,
                tx_p,
                rebind_rx,
                cfg_rx,
            );
        }));
        Some(rebind_tx)
    } else {
        None
    };

    // 2. Parallel X11 / XWayland RECORD listener so hotkeys work inside Wine/Proton Star Citizen.
    let has_display = std::env::var("DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    if has_display {
        let shared_x = Arc::clone(&shared);
        let stop_x = Arc::clone(&stop_flag);
        let timer_x = Arc::clone(&peek_timer);
        let disable_x = Arc::clone(&x11_disable);
        let tx_x = tx.clone();
        threads.push(thread::spawn(move || {
            run_x11_record_hotkeys_thread(shared_x, stop_x, timer_x, disable_x, tx_x);
        }));
    }

    LinuxHotkeyHandle {
        shared,
        stop_flag,
        stopped: AtomicBool::new(false),
        peek_timer,
        event_tx: tx,
        portal_rebind_tx: Mutex::new(portal_rebind_tx),
        x11_disable,
        threads: Mutex::new(threads),
    }
}

fn has_dbus_session() -> bool {
    if std::env::var("DBUS_SESSION_BUS_ADDRESS")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
    {
        return true;
    }
    runtime_base_dir().join("bus").exists()
}

fn portal_token() -> String {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("cd{}_{}", std::process::id(), seq)
}

fn value_to_string(v: &Value<'_>) -> Option<String> {
    match v {
        Value::Str(s) => Some(s.to_string()),
        Value::ObjectPath(p) => Some(p.to_string()),
        Value::Value(inner) => value_to_string(inner),
        _ => None,
    }
}

fn owned_value_to_string(v: &OwnedValue) -> Option<String> {
    let raw: &Value<'_> = v;
    value_to_string(raw)
}

async fn next_stream_message(
    stream: &mut MessageStream,
) -> Option<zbus::Result<zbus::Message>> {
    std::future::poll_fn(|cx| Pin::new(&mut *stream).poll_next(cx)).await
}

async fn close_portal_request(conn: &zbus::Connection, req_path: &str) {
    let _ = conn
        .call_method(
            Some(PORTAL_DEST),
            req_path,
            Some("org.freedesktop.portal.Request"),
            "Close",
            &(),
        )
        .await;
}

enum PortalRequestOutcome {
    Response(u32, HashMap<String, OwnedValue>),
    Rebind(HotkeyBindings),
    ChannelClosed,
}

async fn portal_request_cancellable(
    conn: &zbus::Connection,
    (iface, method): (&str, &str),
    body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
    token: &str,
    timeout: Duration,
    stop: &AtomicBool,
    mut rebind_rx: Option<&mut tokio::sync::mpsc::UnboundedReceiver<HotkeyBindings>>,
) -> Result<PortalRequestOutcome, String> {
    let unique = conn
        .unique_name()
        .ok_or_else(|| "missing D-Bus unique name".to_string())?;
    let sender_clean = unique.as_str().trim_start_matches(':').replace('.', "_");
    let req_path = format!("{PORTAL_PATH}/request/{sender_clean}/{token}");

    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.portal.Request")
        .map_err(|e| e.to_string())?
        .member("Response")
        .map_err(|e| e.to_string())?
        .path(req_path.as_str())
        .map_err(|e| e.to_string())?
        .build();

    let mut stream = MessageStream::for_match_rule(rule, conn, Some(4))
        .await
        .map_err(|e| e.to_string())?;

    let reply = conn
        .call_method(Some(PORTAL_DEST), PORTAL_PATH, Some(iface), method, body)
        .await
        .map_err(|e| e.to_string())?;

    let actual_req_path = reply
        .body()
        .deserialize::<OwnedObjectPath>()
        .map(|p| p.to_string())
        .unwrap_or_else(|_| req_path.clone());

    if actual_req_path != req_path {
        if let Ok(alt_rule) = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.freedesktop.portal.Request")
            .and_then(|b| b.member("Response"))
            .and_then(|b| b.path(actual_req_path.as_str()))
        {
            if let Ok(alt_stream) = MessageStream::for_match_rule(alt_rule.build(), conn, Some(4)).await {
                stream = alt_stream;
            }
        }
    }

    let deadline = Instant::now() + timeout;
    loop {
        if stop.load(Ordering::Relaxed) {
            close_portal_request(conn, &actual_req_path).await;
            return Err("cancelled".to_string());
        }
        let now = Instant::now();
        if now >= deadline {
            close_portal_request(conn, &actual_req_path).await;
            return Err("portal request timeout".to_string());
        }
        let wait = (deadline - now).min(Duration::from_millis(100));
        if let Some(rx) = rebind_rx.as_deref_mut() {
            tokio::select! {
                msg_opt = next_stream_message(&mut stream) => match msg_opt {
                    Some(Ok(msg)) => {
                        let (code, res): (u32, HashMap<String, OwnedValue>) =
                            msg.body().deserialize().map_err(|e| e.to_string())?;
                        return Ok(PortalRequestOutcome::Response(code, res));
                    }
                    Some(Err(e)) => return Err(e.to_string()),
                    None => return Err("portal signal stream closed".to_string()),
                },
                rebind_opt = rx.recv() => {
                    close_portal_request(conn, &actual_req_path).await;
                    return match rebind_opt {
                        Some(new_b) => Ok(PortalRequestOutcome::Rebind(new_b)),
                        None => Ok(PortalRequestOutcome::ChannelClosed),
                    };
                },
                _ = tokio::time::sleep(wait) => continue,
            }
        } else {
            match tokio::time::timeout(wait, next_stream_message(&mut stream)).await {
                Ok(Some(Ok(msg))) => {
                    let (code, res): (u32, HashMap<String, OwnedValue>) =
                        msg.body().deserialize().map_err(|e| e.to_string())?;
                    return Ok(PortalRequestOutcome::Response(code, res));
                }
                Ok(Some(Err(e))) => return Err(e.to_string()),
                Ok(None) => return Err("portal signal stream closed".to_string()),
                Err(_) => continue,
            }
        }
    }
}

async fn portal_request(
    conn: &zbus::Connection,
    iface: &str,
    method: &str,
    body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
    token: &str,
    timeout: Duration,
    stop: &AtomicBool,
) -> Result<(u32, HashMap<String, OwnedValue>), String> {
    match portal_request_cancellable(conn, (iface, method), body, token, timeout, stop, None).await?
    {
        PortalRequestOutcome::Response(code, res) => Ok((code, res)),
        PortalRequestOutcome::Rebind(_) | PortalRequestOutcome::ChannelClosed => {
            Err("cancelled".to_string())
        }
    }
}

fn extract_bound_shortcut_label(val: &OwnedValue) -> String {
    let raw: &Value<'_> = val;
    let Value::Array(arr) = raw else {
        return String::new();
    };
    let mut map: HashMap<String, String> = HashMap::new();
    for item in arr.iter() {
        let Value::Structure(st) = item else {
            continue;
        };
        let fields = st.fields();
        if fields.len() < 2 {
            continue;
        }
        let Value::Str(sid) = &fields[0] else {
            continue;
        };
        if let Value::Dict(dict) = &fields[1] {
            for (k, v) in dict.iter() {
                if let Value::Str(ks) = k {
                    if ks.as_str() == "trigger_description" {
                        if let Some(desc) = value_to_string(v) {
                            if !desc.is_empty() {
                                map.insert(sid.to_string(), desc);
                            }
                        }
                    }
                }
            }
        }
    }
    for key in ["scan", "overlay", "lock", "peek"] {
        if let Some(v) = map.get(key) {
            return v.clone();
        }
    }
    String::new()
}

fn extract_bound_label_from_list(
    list: &[(String, HashMap<String, OwnedValue>)],
) -> String {
    let mut map: HashMap<&str, String> = HashMap::new();
    for (sid, m) in list {
        if let Some(desc) = m
            .get("trigger_description")
            .and_then(owned_value_to_string)
            .filter(|s| !s.is_empty())
        {
            map.insert(sid.as_str(), desc);
        }
    }
    for key in ["scan", "overlay", "lock", "peek"] {
        if let Some(v) = map.get(key) {
            return v.clone();
        }
    }
    String::new()
}

async fn close_portal_session(conn: &zbus::Connection, session_str: &str) {
    let _ = conn
        .call_method(
            Some(PORTAL_DEST),
            session_str,
            Some("org.freedesktop.portal.Session"),
            "Close",
            &(),
        )
        .await;
}

async fn wait_for_portal_rebind(
    stop: &AtomicBool,
    rebind_rx: &mut tokio::sync::mpsc::UnboundedReceiver<HotkeyBindings>,
    cfg_rx: &mut tokio::sync::mpsc::UnboundedReceiver<()>,
    cfg_open: &mut bool,
) -> Option<HotkeyBindings> {
    while !stop.load(Ordering::Relaxed) {
        tokio::select! {
            new_b = rebind_rx.recv() => {
                return new_b;
            }
            cfg_req = cfg_rx.recv(), if *cfg_open => {
                match cfg_req {
                    Some(()) => spawn_desktop_shortcut_settings(),
                    None => *cfg_open = false,
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(300)) => {}
        }
    }
    None
}

fn run_portal_hotkeys_thread(
    initial: HotkeyBindings,
    shared: Arc<Mutex<HotkeyShared>>,
    stop: Arc<AtomicBool>,
    peek_timer: PeekTimer,
    tx: Sender<PlatformEvent>,
    mut rebind_rx: tokio::sync::mpsc::UnboundedReceiver<HotkeyBindings>,
    mut cfg_rx: tokio::sync::mpsc::UnboundedReceiver<()>,
) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };

    rt.block_on(async move {
        let Ok(conn) = zbus::Connection::session().await else {
            return;
        };

        // Best-effort app-id registration so KDE/GNOME persist permissions cleanly.
        let empty_opts: HashMap<&str, Value<'_>> = HashMap::new();
        let _ = conn
            .call_method(
                Some(PORTAL_DEST),
                PORTAL_PATH,
                Some("org.freedesktop.host.portal.Registry"),
                "Register",
                &(APP_ID, &empty_opts),
            )
            .await;

        let version: u32 = match conn
            .call_method(
                Some(PORTAL_DEST),
                PORTAL_PATH,
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &("org.freedesktop.portal.GlobalShortcuts", "version"),
            )
            .await
        {
            Ok(reply) => reply
                .body()
                .deserialize::<OwnedValue>()
                .ok()
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(0),
            Err(_) => 0,
        };
        if version < 1 {
            return;
        }

        let mut bindings = initial;
        let mut cfg_open = true;
        while !stop.load(Ordering::Relaxed) {
            let mut shortcut_specs: Vec<(String, String, String)> = Vec::new();
            let lang = bindings.lang;
            if !bindings.scan_key.trim().is_empty() {
                shortcut_specs.push((
                    "scan".to_string(),
                    format!("Cargo Deck ({})", t_or(lang, "k_scan")),
                    bindings.scan_key.clone(),
                ));
            }
            if !bindings.ovl_key.trim().is_empty() {
                shortcut_specs.push((
                    "overlay".to_string(),
                    format!("Cargo Deck ({})", t_or(lang, "k_ovl")),
                    bindings.ovl_key.clone(),
                ));
            }
            if !bindings.lock_key.trim().is_empty() {
                shortcut_specs.push((
                    "lock".to_string(),
                    format!("Cargo Deck ({})", t_or(lang, "k_lock")),
                    bindings.lock_key.clone(),
                ));
            }
            if !bindings.peek_key.trim().is_empty() {
                shortcut_specs.push((
                    "peek".to_string(),
                    format!("Cargo Deck ({})", t_or(lang, "k_peek")),
                    bindings.peek_key.clone(),
                ));
            }
            if shortcut_specs.is_empty() {
                if let Ok(mut st) = shared.lock() {
                    st.portal_ok = false;
                    st.portal_bound_label.clear();
                }
                match wait_for_portal_rebind(&stop, &mut rebind_rx, &mut cfg_rx, &mut cfg_open)
                    .await
                {
                    Some(b) => {
                        bindings = b;
                        continue;
                    }
                    None => break,
                }
            }

            let tok = portal_token();
            let sess_tok = portal_token();
            let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
            opts.insert("handle_token", Value::from(tok.as_str()));
            opts.insert("session_handle_token", Value::from(sess_tok.as_str()));

            let session_str = match portal_request(
                &conn,
                "org.freedesktop.portal.GlobalShortcuts",
                "CreateSession",
                &(opts,),
                &tok,
                Duration::from_secs(30),
                &stop,
            )
            .await
            {
                Ok((0, res)) => res.get("session_handle").and_then(owned_value_to_string),
                _ => None,
            };
            let Some(session_str) = session_str else {
                if let Ok(mut st) = shared.lock() {
                    st.portal_ok = false;
                    st.portal_bound_label.clear();
                }
                match wait_for_portal_rebind(&stop, &mut rebind_rx, &mut cfg_rx, &mut cfg_open)
                    .await
                {
                    Some(b) => {
                        bindings = b;
                        continue;
                    }
                    None => break,
                }
            };
            let Ok(session_path) = ObjectPath::try_from(session_str.as_str()) else {
                close_portal_session(&conn, &session_str).await;
                if let Ok(mut st) = shared.lock() {
                    st.portal_ok = false;
                    st.portal_bound_label.clear();
                }
                match wait_for_portal_rebind(&stop, &mut rebind_rx, &mut cfg_rx, &mut cfg_open)
                    .await
                {
                    Some(b) => {
                        bindings = b;
                        continue;
                    }
                    None => break,
                }
            };

            let sig_stream = MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface("org.freedesktop.portal.GlobalShortcuts")
                .ok()
                .map(|b| b.build());
            let mut sig_stream = match sig_stream {
                Some(rule) => MessageStream::for_match_rule(rule, &conn, Some(64)).await.ok(),
                None => None,
            };
            let Some(ref mut sig_stream) = sig_stream else {
                close_portal_session(&conn, &session_str).await;
                if let Ok(mut st) = shared.lock() {
                    st.portal_ok = false;
                    st.portal_bound_label.clear();
                }
                match wait_for_portal_rebind(&stop, &mut rebind_rx, &mut cfg_rx, &mut cfg_open)
                    .await
                {
                    Some(b) => {
                        bindings = b;
                        continue;
                    }
                    None => break,
                }
            };

            let triggers: Vec<Option<String>> = shortcut_specs
                .iter()
                .map(|(_, _, combo)| combo_to_portal_trigger(combo))
                .collect();
            let mut shortcuts_wire: Vec<(&str, HashMap<&str, Value<'_>>)> = Vec::new();
            for ((sid, desc, _), trig) in shortcut_specs.iter().zip(triggers.iter()) {
                let mut m: HashMap<&str, Value<'_>> = HashMap::new();
                m.insert("description", Value::from(desc.as_str()));
                if let Some(ref tr) = trig {
                    m.insert("preferred_trigger", Value::from(tr.as_str()));
                }
                shortcuts_wire.push((sid.as_str(), m));
            }

            let bind_tok = portal_token();
            let mut bind_opts: HashMap<&str, Value<'_>> = HashMap::new();
            bind_opts.insert("handle_token", Value::from(bind_tok.as_str()));

            let bind_res = portal_request_cancellable(
                &conn,
                ("org.freedesktop.portal.GlobalShortcuts", "BindShortcuts"),
                &(session_path.clone(), shortcuts_wire, "", bind_opts),
                &bind_tok,
                Duration::from_secs(600),
                &stop,
                Some(&mut rebind_rx),
            )
            .await;
            let bind_res = match bind_res {
                Ok(PortalRequestOutcome::Response(0, res)) => res,
                Ok(PortalRequestOutcome::Rebind(new_b)) => {
                    close_portal_session(&conn, &session_str).await;
                    bindings = new_b;
                    continue;
                }
                Ok(PortalRequestOutcome::ChannelClosed) => {
                    close_portal_session(&conn, &session_str).await;
                    break;
                }
                _ => {
                    close_portal_session(&conn, &session_str).await;
                    if let Ok(mut st) = shared.lock() {
                        st.portal_ok = false;
                        st.portal_bound_label.clear();
                    }
                    match wait_for_portal_rebind(&stop, &mut rebind_rx, &mut cfg_rx, &mut cfg_open)
                        .await
                    {
                        Some(b) => {
                            bindings = b;
                            continue;
                        }
                        None => break,
                    }
                }
            };
            let bound_label = bind_res
                .get("shortcuts")
                .map(extract_bound_shortcut_label)
                .unwrap_or_default();
            if let Ok(mut st) = shared.lock() {
                st.portal_ok = true;
                st.portal_bound_label = bound_label;
            }

            let mut need_rebind = false;
            let mut channel_closed = false;
            while !stop.load(Ordering::Relaxed) {
                tokio::select! {
                    msg_opt = next_stream_message(sig_stream) => {
                        let Some(Ok(msg)) = msg_opt else {
                            break;
                        };
                        let member = msg.header().member().map(|m| m.as_str().to_string()).unwrap_or_default();
                        if member == "ShortcutsChanged" {
                            if let Ok((sig_sess, list)) = msg.body().deserialize::<(OwnedObjectPath, Vec<(String, HashMap<String, OwnedValue>)>)>() {
                                if sig_sess.as_str() == session_str {
                                    let label = extract_bound_label_from_list(&list);
                                    if let Ok(mut st) = shared.lock() {
                                        st.portal_bound_label = label;
                                    }
                                }
                            }
                            continue;
                        }
                        if member != "Activated" && member != "Deactivated" {
                            continue;
                        }
                        let Ok((sig_sess, sid, _ts, _opts)) = msg.body().deserialize::<(OwnedObjectPath, String, u64, HashMap<String, OwnedValue>)>() else {
                            continue;
                        };
                        if sig_sess.as_str() != session_str {
                            continue;
                        }
                        if sid == "peek" {
                            if member == "Activated" {
                                trigger_peek_on(&shared, &peek_timer, &tx);
                            } else {
                                schedule_peek_off_debounced(&shared, &peek_timer);
                            }
                            continue;
                        }
                        if member != "Activated" {
                            continue;
                        }
                        let action = match sid.as_str() {
                            "scan" => Some(HotkeyAction::Scan),
                            "overlay" => Some(HotkeyAction::Overlay),
                            "lock" => Some(HotkeyAction::Lock),
                            _ => None,
                        };
                        if let Some(act) = action {
                            if let Ok(mut st) = shared.lock() {
                                st.try_fire_action(act, &tx);
                            }
                        }
                    }
                    new_b = rebind_rx.recv() => {
                        match new_b {
                            Some(b) => {
                                bindings = b;
                                need_rebind = true;
                            }
                            None => {
                                channel_closed = true;
                            }
                        }
                        break;
                    }
                    cfg_req = cfg_rx.recv(), if cfg_open => {
                        match cfg_req {
                            Some(()) => {
                                if version >= 2 {
                                    let empty: HashMap<&str, Value<'_>> = HashMap::new();
                                    if conn
                                        .call_method(
                                            Some(PORTAL_DEST),
                                            PORTAL_PATH,
                                            Some("org.freedesktop.portal.GlobalShortcuts"),
                                            "ConfigureShortcuts",
                                            &(session_path.clone(), "", empty),
                                        )
                                        .await
                                        .is_err()
                                    {
                                        spawn_desktop_shortcut_settings();
                                    }
                                } else {
                                    spawn_desktop_shortcut_settings();
                                }
                            }
                            None => {
                                cfg_open = false;
                            }
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(300)) => {}
                }
            }

            // Close session cleanly before rebinding, idling, or exiting.
            close_portal_session(&conn, &session_str).await;
            end_peek_if_gen(&shared, &peek_timer, &tx, None);
            if let Ok(mut st) = shared.lock() {
                st.portal_ok = false;
                st.portal_bound_label.clear();
            }
            if stop.load(Ordering::Relaxed) || channel_closed {
                break;
            }
            if !need_rebind {
                match wait_for_portal_rebind(&stop, &mut rebind_rx, &mut cfg_rx, &mut cfg_open)
                    .await
                {
                    Some(b) => bindings = b,
                    None => break,
                }
            }
        }
    });
}

fn build_x11_keymap(conn: &RustConnection) -> (u8, u8, Vec<u32>) {
    let min_kc = conn.setup().min_keycode;
    let max_kc = conn.setup().max_keycode;
    let count = max_kc.saturating_sub(min_kc).saturating_add(1);
    if let Ok(cookie) = conn.get_keyboard_mapping(min_kc, count) {
        if let Ok(reply) = cookie.reply() {
            return (min_kc, reply.keysyms_per_keycode, reply.keysyms);
        }
    }
    (min_kc, 0, Vec::new())
}

fn keycode_to_keysym_levels(
    min_kc: u8,
    per_kc: u8,
    keysyms: &[u32],
    kc: u8,
    state: KeyButMask,
) -> (u32, u32) {
    if per_kc == 0 || kc < min_kc {
        return (0, 0);
    }
    let per = per_kc as usize;
    let base = (kc - min_kc) as usize * per;
    let Some(row) = keysyms.get(base..base + per) else {
        return (0, 0);
    };
    let group = ((u16::from(state) >> 13) & 0x3) as usize;
    // Core X11 GetKeyboardMapping only exposes groups 0..=1 in columns 0..4; columns 4..6 carry
    // AltGr (ISO Level 3/4) symbols, so group >= 2 falls back to row[0..2].
    let g_col = if group == 1 { 2 } else { 0 };
    let g_unshifted = row.get(g_col).copied().unwrap_or(0);
    let g_shifted = row.get(g_col + 1).copied().unwrap_or(0);
    if g_unshifted != 0 || g_shifted != 0 {
        (g_unshifted, g_shifted)
    } else {
        (
            row.first().copied().unwrap_or(0),
            row.get(1).copied().unwrap_or(0),
        )
    }
}

fn is_x11_keypad_keysym(ks: u32) -> bool {
    (0xff80..=0xffbd).contains(&ks)
}

fn is_ascii_digit_keysym(ks: u32) -> bool {
    (0x0030..=0x0039).contains(&ks)
}

fn x11_candidate_key_names(
    min_kc: u8,
    per_kc: u8,
    keysyms: &[u32],
    kc: u8,
    state: KeyButMask,
) -> Vec<String> {
    let (unshifted, shifted) = keycode_to_keysym_levels(min_kc, per_kc, keysyms, kc, state);
    let bits = u16::from(state);
    let shift = (bits & u16::from(KeyButMask::SHIFT)) != 0;
    let numlock = (bits & u16::from(KeyButMask::MOD2)) != 0;
    let is_keypad = is_x11_keypad_keysym(unshifted) || is_x11_keypad_keysym(shifted);
    let prefer_shifted = shift || (numlock && is_keypad);

    let mut syms: Vec<u32> = Vec::with_capacity(2);
    if prefer_shifted {
        if shifted != 0 {
            syms.push(shifted);
        }
        if unshifted != 0 && unshifted != shifted {
            syms.push(unshifted);
        }
    } else {
        if unshifted != 0 {
            syms.push(unshifted);
        }
        // On AZERTY without Shift, number row col 0 is symbols and col 1 is ASCII digits '0'..'9'.
        if shifted != 0 && shifted != unshifted && is_ascii_digit_keysym(shifted) {
            syms.push(shifted);
        }
    }

    let mut names = Vec::with_capacity(syms.len());
    for ks in syms {
        if let Some(name) = keysym_to_key_name(ks) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

fn x11_release_key_names(
    min_kc: u8,
    per_kc: u8,
    keysyms: &[u32],
    kc: u8,
    state: KeyButMask,
) -> Vec<String> {
    let (unshifted, shifted) = keycode_to_keysym_levels(min_kc, per_kc, keysyms, kc, state);
    let mut names = Vec::with_capacity(2);
    for ks in [unshifted, shifted] {
        if ks != 0 {
            if let Some(name) = keysym_to_key_name(ks) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
    }
    names
}

/// Treats the X11 server's own `KeyPressEvent.state` mask as authoritative on non-modifier key
/// presses and immediately prunes stale `held_mods` entries whose release was swallowed (e.g. Alt+Tab).
fn resolve_x11_non_modifier_press_mods(
    state_mods: ModFlags,
    held_mods: &mut HashMap<String, (&'static str, Instant)>,
) -> ModFlags {
    held_mods.retain(|_, (mod_name, _)| match *mod_name {
        "ctrl" => state_mods.ctrl,
        "alt" => state_mods.alt,
        "shift" => state_mods.shift,
        "cmd" => state_mods.cmd,
        _ => false,
    });
    state_mods
}

fn mod_flags_from_x11_state(state: KeyButMask) -> ModFlags {
    let bits: u16 = state.into();
    ModFlags {
        ctrl: (bits & u16::from(KeyButMask::CONTROL)) != 0,
        alt: (bits & u16::from(KeyButMask::MOD1)) != 0,
        shift: (bits & u16::from(KeyButMask::SHIFT)) != 0,
        cmd: (bits & u16::from(KeyButMask::MOD4)) != 0,
    }
}

/// Checks `stop` under `disable_slot` before enabling and registering the X11 RECORD context so
/// `LinuxHotkeyHandle::drop` can never miss disabling an active context and deadlock on join.
fn arm_x11_disable_slot<T, F>(
    stop: &AtomicBool,
    disable_slot: &Mutex<Option<u32>>,
    ctx: u32,
    enable: F,
) -> Option<T>
where
    F: FnOnce() -> Option<T>,
{
    let mut slot = disable_slot.lock().ok()?;
    if stop.load(Ordering::SeqCst) {
        return None;
    }
    let handle = enable()?;
    *slot = Some(ctx);
    Some(handle)
}

fn run_x11_record_hotkeys_thread(
    shared: Arc<Mutex<HotkeyShared>>,
    stop: Arc<AtomicBool>,
    peek_timer: PeekTimer,
    disable_slot: Arc<Mutex<Option<u32>>>,
    tx: Sender<PlatformEvent>,
) {
    if stop.load(Ordering::SeqCst) {
        return;
    }
    let Ok((ctrl_conn, _)) = RustConnection::connect(None) else {
        return;
    };
    let Ok((rec_conn, _)) = RustConnection::connect(None) else {
        return;
    };
    if rec_conn
        .record_query_version(1, 13)
        .ok()
        .and_then(|c| c.reply().ok())
        .is_none()
    {
        return;
    }
    let (mut min_kc, mut per_kc, mut keysyms) = build_x11_keymap(&ctrl_conn);
    let Ok(ctx) = rec_conn.generate_id() else {
        return;
    };
    let range = record::Range {
        device_events: record::Range8 {
            first: xproto::KEY_PRESS_EVENT,
            last: xproto::KEY_RELEASE_EVENT,
        },
        ..Default::default()
    };
    let clients = [record::ClientSpec::from(record::CS::ALL_CLIENTS)];
    if rec_conn
        .record_create_context(ctx, 0, &clients, &[range])
        .is_err()
    {
        return;
    }
    if rec_conn.flush().is_err() {
        return;
    }

    let Some(cookie) = arm_x11_disable_slot(&stop, &disable_slot, ctx, || {
        let cookie = rec_conn.record_enable_context(ctx).ok()?;
        rec_conn.flush().ok()?;
        Some(cookie)
    }) else {
        let _ = rec_conn.record_free_context(ctx);
        let _ = rec_conn.flush();
        return;
    };
    let mut held_mods: HashMap<String, (&'static str, Instant)> = HashMap::new();

    for reply_res in cookie {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok(reply) = reply_res else {
            break;
        };
        if reply.category == 4 {
            // StartOfData confirms RECORD is actively receiving events.
            if let Ok(mut st) = shared.lock() {
                st.x11_ok = true;
            }
            continue;
        }
        if reply.category != 0 || reply.client_swapped {
            continue;
        }

        // Refresh keyboard mapping whenever X11 delivers `MappingNotify` on `ctrl_conn`.
        let mut need_keymap_refresh = false;
        while let Ok(Some(ctrl_ev)) = ctrl_conn.poll_for_event() {
            if matches!(ctrl_ev, X11Event::MappingNotify(_)) {
                need_keymap_refresh = true;
            }
        }
        if need_keymap_refresh {
            let (new_min, new_per, new_syms) = build_x11_keymap(&ctrl_conn);
            if new_per > 0 && !new_syms.is_empty() {
                min_kc = new_min;
                per_kc = new_per;
                keysyms = new_syms;
            }
        }

        for chunk in reply.data.as_chunks::<32>().0 {
            let ev_type = chunk[0] & 0x7f;
            if ev_type != xproto::KEY_PRESS_EVENT && ev_type != xproto::KEY_RELEASE_EVENT {
                continue;
            }
            let Ok((kp, _)) = KeyPressEvent::try_parse(chunk) else {
                continue;
            };

            let (bindings, peek_active) = match shared.lock() {
                Ok(st) => (st.bindings.clone(), st.peek_active),
                Err(_) => continue,
            };
            let (peek_mods, peek_key) = parse_hotkey_combo(&bindings.peek_key);

            if ev_type == xproto::KEY_PRESS_EVENT {
                let candidates =
                    x11_candidate_key_names(min_kc, per_kc, &keysyms, kp.detail, kp.state);
                let Some(primary_name) = candidates.first() else {
                    continue;
                };
                let now = Instant::now();
                held_mods.retain(|_, (mod_name, ts)| {
                    if now.duration_since(*ts) <= Duration::from_secs(6) {
                        return true;
                    }
                    peek_active
                        && ((*mod_name == "ctrl" && peek_mods.ctrl)
                            || (*mod_name == "alt" && peek_mods.alt)
                            || (*mod_name == "shift" && peek_mods.shift)
                            || (*mod_name == "cmd" && peek_mods.cmd))
                });
                if let Some(mod_name) = canonical_modifier(primary_name) {
                    held_mods.insert(primary_name.clone(), (mod_name, now));
                    continue;
                }
                let state_mods = mod_flags_from_x11_state(kp.state);
                let eff = resolve_x11_non_modifier_press_mods(state_mods, &mut held_mods);
                for name in &candidates {
                    if dispatch_x11_keypress(&bindings, name, eff, &shared, &peek_timer, &tx) {
                        break;
                    }
                }
            } else {
                let release_names =
                    x11_release_key_names(min_kc, per_kc, &keysyms, kp.detail, kp.state);
                if release_names.is_empty() {
                    continue;
                }
                if let Some((name, mod_name)) = release_names
                    .iter()
                    .find_map(|n| canonical_modifier(n).map(|m| (n, m)))
                {
                    held_mods.remove(name);
                    let still_held = held_mods.values().any(|(m, _)| *m == mod_name);
                    if peek_active
                        && !still_held
                        && ((mod_name == "ctrl" && peek_mods.ctrl)
                            || (mod_name == "alt" && peek_mods.alt)
                            || (mod_name == "shift" && peek_mods.shift)
                            || (mod_name == "cmd" && peek_mods.cmd))
                    {
                        end_peek_if_gen(&shared, &peek_timer, &tx, None);
                    }
                    continue;
                }
                if peek_active
                    && !peek_key.is_empty()
                    && release_names.iter().any(|n| n == &peek_key)
                {
                    schedule_peek_off_debounced(&shared, &peek_timer);
                }
            }
        }
    }

    end_peek_if_gen(&shared, &peek_timer, &tx, None);
    if let Ok(mut st) = shared.lock() {
        st.x11_ok = false;
    }
    if let Ok(mut slot) = disable_slot.lock() {
        *slot = None;
    }
    let _ = ctrl_conn.record_free_context(ctx);
    let _ = ctrl_conn.flush();
}

fn dispatch_x11_keypress(
    bindings: &HotkeyBindings,
    key_name: &str,
    eff_mods: ModFlags,
    shared: &Arc<Mutex<HotkeyShared>>,
    peek_timer: &PeekTimer,
    tx: &Sender<PlatformEvent>,
) -> bool {
    let (peek_mods, peek_key) = parse_hotkey_combo(&bindings.peek_key);
    let mut combos: Vec<(ModFlags, String, HotkeyAction)> = Vec::new();
    let (scan_m, scan_k) = parse_hotkey_combo(&bindings.scan_key);
    if !scan_k.is_empty() {
        combos.push((scan_m, scan_k, HotkeyAction::Scan));
    }
    let (ovl_m, ovl_k) = parse_hotkey_combo(&bindings.ovl_key);
    if !ovl_k.is_empty() {
        combos.push((ovl_m, ovl_k, HotkeyAction::Overlay));
    }
    let (lock_m, lock_k) = parse_hotkey_combo(&bindings.lock_key);
    if !lock_k.is_empty() {
        combos.push((lock_m, lock_k, HotkeyAction::Lock));
    }
    // Fixed Ctrl+Alt overlay navigation keys matching Windows/Linux v1.14 parity.
    let ctrl_alt = ModFlags {
        ctrl: true,
        alt: true,
        shift: false,
        cmd: false,
    };
    combos.push((ctrl_alt, "r".to_string(), HotkeyAction::Picker));
    combos.push((ctrl_alt, "n".to_string(), HotkeyAction::Replan));
    combos.push((ctrl_alt, "right".to_string(), HotkeyAction::Next));
    combos.push((ctrl_alt, "left".to_string(), HotkeyAction::Prev));
    combos.push((ctrl_alt, "up".to_string(), HotkeyAction::Up));
    combos.push((ctrl_alt, "down".to_string(), HotkeyAction::Down));
    combos.push((ctrl_alt, "enter".to_string(), HotkeyAction::Enter));

    combos.sort_by_key(|c| std::cmp::Reverse(c.0.count()));

    // Check combos strictly more specific than Hold-to-Peek first (e.g., Shift+F8 before F8).
    for (mods, key, act) in &combos {
        if mods.count() > peek_mods.count() && key_name == key && mods.matches(eff_mods, key) {
            if let Ok(mut st) = shared.lock() {
                st.try_fire_action(*act, tx);
            }
            return true;
        }
    }

    if !peek_key.is_empty() && key_name == peek_key && peek_mods.matches(eff_mods, &peek_key) {
        trigger_peek_on(shared, peek_timer, tx);
        return true;
    }

    for (mods, key, act) in &combos {
        if key_name == key && mods.matches(eff_mods, key) {
            if let Ok(mut st) = shared.lock() {
                st.try_fire_action(*act, tx);
            }
            return true;
        }
    }
    false
}

const SHORTCUT_SETTINGS_CMDS: &[&[&str]] = &[
    &["kcmshell6", "kcm_keys"],
    &["systemsettings", "kcm_keys"],
    &["kcmshell5", "kcm_keys"],
    &["gnome-control-center", "keyboard"],
];

fn spawn_desktop_shortcut_settings() {
    thread::spawn(|| {
        for cmd in SHORTCUT_SETTINGS_CMDS {
            if which_in_path(cmd[0]).is_some() {
                spawn_detached(cmd[0], &cmd[1..]);
                return;
            }
        }
    });
}

pub fn configure_system_shortcuts() {
    if let Ok(guard) = PORTAL_CONFIG_TX.get_or_init(|| Mutex::new(None)).lock() {
        if let Some(ref tx) = *guard {
            if tx.send(()).is_ok() {
                return;
            }
        }
    }
    spawn_desktop_shortcut_settings();
}

// ============================================================================
// 5. Screen Capture, Monitors, Focus, Cursor, Gamescope
// ============================================================================

fn which_in_path(bin: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(bin);
        if let Ok(meta) = fs::metadata(&candidate) {
            if meta.is_file() && (meta.permissions().mode() & 0o111) != 0 {
                return Some(candidate);
            }
        }
    }
    None
}

fn kill_process_group_and_reap(child: &mut std::process::Child) {
    let pid = child.id() as libc::pid_t;
    if pid > 0 {
        // SAFETY: Child called `setpgid(0, 0)` in `pre_exec`, so `-pid` kills only its process group.
        unsafe {
            let _ = libc::kill(-pid, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn run_cmd_capture_timeout(bin: &str, args: &[&str], timeout: Duration) -> Option<Vec<u8>> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: `setpgid(0, 0)` is async-signal-safe and isolates child + descendants in one group.
    unsafe {
        cmd.pre_exec(|| {
            let _ = libc::setpgid(0, 0);
            Ok(())
        });
    }
    let mut child = cmd.spawn().ok()?;
    let mut stdout = match child.stdout.take() {
        Some(s) => s,
        None => {
            kill_process_group_and_reap(&mut child);
            return None;
        }
    };
    let fd = stdout.as_raw_fd();
    // SAFETY: `fd` is a valid open pipe file descriptor owned exclusively by `stdout`.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            drop(stdout);
            kill_process_group_and_reap(&mut child);
            return None;
        }
    }

    let deadline = Instant::now() + timeout;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut eof = false;

    while !eof {
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) => {
                    eof = true;
                    break;
                }
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => {
                    drop(stdout);
                    kill_process_group_and_reap(&mut child);
                    return None;
                }
            }
        }
        if eof {
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            drop(stdout);
            kill_process_group_and_reap(&mut child);
            return None;
        }
        let wait_ms = deadline
            .saturating_duration_since(now)
            .as_millis()
            .clamp(1, 50) as libc::c_int;
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `pfd` references valid open `fd` owned by `stdout`.
        let rc = unsafe { libc::poll(&mut pfd, 1, wait_ms) };
        if rc < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            drop(stdout);
            kill_process_group_and_reap(&mut child);
            return None;
        }
        if rc > 0 && (pfd.revents & libc::POLLNVAL) != 0 {
            drop(stdout);
            kill_process_group_and_reap(&mut child);
            return None;
        }
    }

    drop(stdout);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success().then_some(buf),
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_process_group_and_reap(&mut child);
                    return None;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                kill_process_group_and_reap(&mut child);
                return None;
            }
        }
    }
}

fn run_cmd_status_timeout(bin: &str, args: &[&str], timeout: Duration) -> bool {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: `setpgid(0, 0)` is async-signal-safe and isolates child + descendants in one group.
    unsafe {
        cmd.pre_exec(|| {
            let _ = libc::setpgid(0, 0);
            Ok(())
        });
    }
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_process_group_and_reap(&mut child);
                    return false;
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                kill_process_group_and_reap(&mut child);
                return false;
            }
        }
    }
}

fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            let _ = chars.next();
            for ch in chars.by_ref() {
                if ch.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_xrandr_monitors(text: &str) -> Vec<MonitorInfo> {
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 4 {
            continue;
        }
        let geom = tokens[2];
        let name = tokens[tokens.len() - 1];
        let primary = tokens[1].contains('*');
        if let Some((w, h, x, y)) = parse_xrandr_geom(geom) {
            out.push(MonitorInfo {
                id: name.to_string(),
                name: name.to_string(),
                x,
                y,
                width: w,
                height: h,
                work_x: x,
                work_y: y,
                work_w: w,
                work_h: h,
                scale: 1.0,
                primary,
            });
        }
    }
    ensure_primary(&mut out);
    out
}

fn split_signed_offset(s: &str) -> Option<(&str, &str)> {
    if let Some(rest) = s.strip_prefix("+-") {
        // xrandr --listactivemonitors formats negative offsets as "+-1920".
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        if end == 0 {
            return None;
        }
        return Some((&s[1..2 + end], &rest[end..]));
    }
    if !s.starts_with('+') && !s.starts_with('-') {
        return None;
    }
    let digits = &s[1..];
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    if end == 0 {
        return None;
    }
    Some((&s[..1 + end], &digits[end..]))
}

fn parse_xrandr_geom(geom: &str) -> Option<(u32, u32, i32, i32)> {
    // Supports "2560/597x1440/336+0+0" as well as signed negative offsets ("+-1920+0", "-1920-1080", "+0-1080").
    let x_pos = geom.find('x')?;
    let w_part = geom[..x_pos].split('/').next()?;
    let rest = &geom[x_pos + 1..];
    let first_sign = rest.find(['+', '-'])?;
    let h_part = rest[..first_sign].split('/').next()?;
    let after_h = &rest[first_sign..];
    let (ox_str, tail) = split_signed_offset(after_h)?;
    let (oy_str, rem) = split_signed_offset(tail)?;
    if !rem.is_empty() {
        return None;
    }
    let w: u32 = w_part.parse().ok()?;
    let h: u32 = h_part.parse().ok()?;
    let ox: i32 = ox_str.parse().ok()?;
    let oy: i32 = oy_str.parse().ok()?;
    if w == 0 || h == 0 {
        return None;
    }
    Some((w, h, ox, oy))
}

struct KScreenOutputDraft {
    name: String,
    x: i32,
    y: i32,
    geom_w: u32,
    geom_h: u32,
    scale: f32,
    primary: bool,
    enabled: bool,
    connected: bool,
    active_mode: Option<(u32, u32)>,
}

impl KScreenOutputDraft {
    fn into_monitor(self) -> Option<MonitorInfo> {
        if !self.enabled || !self.connected || self.geom_w == 0 || self.geom_h == 0 {
            return None;
        }
        // KDE Plasma 6 reports logical Geometry: WxH; convert into physical pixels so
        // select_monitor_metrics max_h never truncates HiDPI overlays and matches Hyprland.
        let mut phys_w = ((self.geom_w as f32) * self.scale).round().max(1.0) as u32;
        let mut phys_h = ((self.geom_h as f32) * self.scale).round().max(1.0) as u32;
        if let Some((mw, mh)) = self.active_mode {
            if phys_w.abs_diff(mw) <= 2 && phys_h.abs_diff(mh) <= 2 {
                phys_w = mw;
                phys_h = mh;
            } else if phys_w.abs_diff(mh) <= 2 && phys_h.abs_diff(mw) <= 2 {
                phys_w = mh;
                phys_h = mw;
            }
        }
        Some(MonitorInfo {
            id: self.name.clone(),
            name: self.name,
            x: self.x,
            y: self.y,
            width: phys_w,
            height: phys_h,
            work_x: self.x,
            work_y: self.y,
            work_w: phys_w,
            work_h: phys_h,
            scale: self.scale,
            primary: self.primary,
        })
    }
}

fn parse_kscreen_active_mode(rest: &str) -> Option<(u32, u32)> {
    for tok in rest.split_whitespace() {
        if !tok.contains('*') {
            continue;
        }
        let after_id = tok.split_once(':').map(|(_, rhs)| rhs).unwrap_or(tok);
        let dims = after_id.split('@').next().unwrap_or(after_id);
        if let Some((ws, hs)) = dims.split_once('x') {
            if let (Ok(w), Ok(h)) = (ws.parse::<u32>(), hs.parse::<u32>()) {
                if w > 0 && h > 0 {
                    return Some((w, h));
                }
            }
        }
    }
    None
}

fn parse_kscreen_monitors(text: &str) -> Vec<MonitorInfo> {
    let mut out: Vec<MonitorInfo> = Vec::new();
    let mut cur: Option<KScreenOutputDraft> = None;

    for raw_line in text.lines() {
        let line = strip_ansi(raw_line);
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Output:") {
            if let Some(m) = cur.take().and_then(KScreenOutputDraft::into_monitor) {
                out.push(m);
            }
            let mut parts = rest.split_whitespace();
            let _idx = parts.next();
            if let Some(name) = parts.next() {
                cur = Some(KScreenOutputDraft {
                    name: name.to_string(),
                    x: 0,
                    y: 0,
                    geom_w: 0,
                    geom_h: 0,
                    scale: 1.0,
                    primary: false,
                    enabled: true,
                    connected: true,
                    active_mode: None,
                });
            }
            continue;
        }
        let Some(ref mut m) = cur else {
            continue;
        };
        if trimmed == "enabled" {
            m.enabled = true;
        } else if trimmed == "disabled" {
            m.enabled = false;
        } else if trimmed == "connected" {
            m.connected = true;
        } else if trimmed == "disconnected" {
            m.connected = false;
        } else if let Some(rest) = trimmed.strip_prefix("Modes:") {
            if let Some(mode) = parse_kscreen_active_mode(rest) {
                m.active_mode = Some(mode);
            }
        } else if let Some(rest) = trimmed.strip_prefix("Geometry:") {
            let parts: Vec<&str> = rest.split_whitespace().collect();
            if parts.len() >= 2 {
                if let Some((xs, ys)) = parts[0].split_once(',') {
                    if let (Ok(x), Ok(y)) = (xs.parse::<i32>(), ys.parse::<i32>()) {
                        m.x = x;
                        m.y = y;
                    }
                }
                if let Some((ws, hs)) = parts[1].split_once('x') {
                    if let (Ok(w), Ok(h)) = (ws.parse::<u32>(), hs.parse::<u32>()) {
                        m.geom_w = w;
                        m.geom_h = h;
                    }
                }
            }
        } else if let Some(rest) = trimmed.strip_prefix("Scale:") {
            if let Ok(sc) = rest.trim().parse::<f32>() {
                if sc > 0.1 {
                    m.scale = sc;
                }
            }
        } else if trimmed == "priority 1" {
            // Exact match so "priority 10" or "priority 11" is never misclassified as primary.
            m.primary = true;
        }
    }
    if let Some(m) = cur.take().and_then(KScreenOutputDraft::into_monitor) {
        out.push(m);
    }
    ensure_primary(&mut out);
    out
}

fn parse_hyprctl_monitors(json: &str) -> Vec<MonitorInfo> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(json)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        if item
            .get("disabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            continue;
        }
        let name = item
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let mut width = item.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let mut height = item.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        if name.is_empty() || width == 0 || height == 0 {
            continue;
        }
        let transform = item.get("transform").and_then(|v| v.as_u64()).unwrap_or(0);
        if transform % 2 == 1 {
            std::mem::swap(&mut width, &mut height);
        }
        let x = item.get("x").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let y = item.get("y").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let scale = item
            .get("scale")
            .and_then(|v| v.as_f64())
            .map(|s| s as f32)
            .filter(|s| *s > 0.1)
            .unwrap_or(1.0);
        let focused = item
            .get("focused")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        out.push(MonitorInfo {
            id: name.clone(),
            name,
            x,
            y,
            width,
            height,
            work_x: x,
            work_y: y,
            work_w: width,
            work_h: height,
            scale,
            primary: focused,
        });
    }
    ensure_primary(&mut out);
    out
}

fn ensure_primary(mons: &mut [MonitorInfo]) {
    if !mons.is_empty() && !mons.iter().any(|m| m.primary) {
        mons[0].primary = true;
    }
}

fn list_x11_randr_monitors() -> Vec<MonitorInfo> {
    let Ok((conn, screen_num)) = RustConnection::connect(None) else {
        return Vec::new();
    };
    let Some(root) = conn.setup().roots.get(screen_num).map(|s| s.root) else {
        return Vec::new();
    };
    list_x11_randr_monitors_on_conn(&conn, root)
}

static DETECTED_XKB_LAYOUT: OnceLock<Option<String>> = OnceLock::new();

fn should_query_kscreen(wayland_display: Option<&str>) -> bool {
    wayland_display.is_some_and(|v| !v.trim().is_empty())
}

pub fn list_monitors() -> Vec<MonitorInfo> {
    if std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
        && which_in_path("hyprctl").is_some()
    {
        if let Some(raw) = run_cmd_capture_timeout("hyprctl", &["monitors", "-j"], Duration::from_secs(2))
        {
            let mons = parse_hyprctl_monitors(&String::from_utf8_lossy(&raw));
            if !mons.is_empty() {
                return mons;
            }
        }
    }

    // Gate kscreen-doctor strictly on a non-empty WAYLAND_DISPLAY so X11/Xvfb sessions fall
    // through to xrandr instead of querying a host Wayland session's monitors.
    let wayland_env = std::env::var("WAYLAND_DISPLAY").ok();
    if should_query_kscreen(wayland_env.as_deref()) && which_in_path("kscreen-doctor").is_some() {
        if let Some(raw) = run_cmd_capture_timeout("kscreen-doctor", &["-o"], Duration::from_secs(2)) {
            let mons = parse_kscreen_monitors(&String::from_utf8_lossy(&raw));
            if !mons.is_empty() {
                return mons;
            }
        }
    }

    let has_display = std::env::var("DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    if has_display && which_in_path("xrandr").is_some() {
        if let Some(raw) =
            run_cmd_capture_timeout("xrandr", &["--listactivemonitors"], Duration::from_secs(3))
        {
            let mons = parse_xrandr_monitors(&String::from_utf8_lossy(&raw));
            if !mons.is_empty() {
                return mons;
            }
        }
    }

    if has_display {
        let mons = list_x11_randr_monitors();
        if !mons.is_empty() {
            return mons;
        }
    }

    vec![MonitorInfo::default()]
}

const ALL_CAPTURE_BACKENDS: &[(&str, bool)] = &[
    ("grim", true),
    ("spectacle", true),
    ("portal", true),
    ("gnome-screenshot", true),
    ("flameshot", false),
    ("x11", false),
    ("maim", false),
    ("scrot", false),
    ("import", false),
];

fn backend_available_with<F>(
    name: &str,
    has_wayland: bool,
    has_display: bool,
    has_dbus: bool,
    has_bin: F,
) -> bool
where
    F: Fn(&str) -> bool,
{
    match name {
        "grim" => has_wayland && has_bin("grim"),
        "portal" => has_wayland && has_dbus,
        "x11" => has_display,
        "maim" | "scrot" | "import" => has_display && has_bin(name),
        "spectacle" | "gnome-screenshot" | "flameshot" => {
            (has_wayland || has_display) && has_bin(name)
        }
        _ => false,
    }
}

fn backend_available(name: &str, has_wayland: bool, has_display: bool, has_dbus: bool) -> bool {
    backend_available_with(name, has_wayland, has_display, has_dbus, |b| {
        which_in_path(b).is_some()
    })
}

pub fn list_capture_backends() -> Vec<String> {
    let has_wayland = std::env::var("WAYLAND_DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    let has_display = std::env::var("DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    let has_dbus = has_dbus_session();

    ALL_CAPTURE_BACKENDS
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| backend_available(name, has_wayland, has_display, has_dbus))
        .map(str::to_string)
        .collect()
}

fn max_luma_thumb(img: &RgbImage) -> u8 {
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return 0;
    }
    let cols = 32u32.min(w);
    let rows = 18u32.min(h);
    let mut max_l = 0u8;
    for gy in 0..rows {
        let y = (gy * h) / rows;
        for gx in 0..cols {
            let x = (gx * w) / cols;
            let p = img.get_pixel(x, y);
            let luma = ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8;
            if luma > max_l {
                max_l = luma;
            }
        }
    }
    max_l
}

struct TempFileGuard(PathBuf);

impl TempFileGuard {
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn private_temp_dir() -> Result<PathBuf, String> {
    let dir = runtime_base_dir().join(format!("cargodeck-{}", current_euid()));
    ensure_private_user_dir(&dir, current_euid())?;
    Ok(dir)
}

fn create_private_temp_file(prefix: &str, ext: &str) -> Result<(TempFileGuard, File), String> {
    let dir = private_temp_dir()?;
    for _ in 0..8 {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("{prefix}-{}-{seq}.{ext}", std::process::id()));
        match OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => return Ok((TempFileGuard(path), file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("create private temp file failed: {e}")),
        }
    }
    Err("create private temp file failed after retries".to_string())
}

fn capture_via_stdout_png(bin: &str, args: &[&str]) -> Result<RgbImage, String> {
    let data = run_cmd_capture_timeout(bin, args, Duration::from_secs(12))
        .ok_or_else(|| format!("{bin} failed or timed out"))?;
    let dyn_img =
        image::load_from_memory(&data).map_err(|e| format!("{bin} decode error: {e}"))?;
    Ok(dyn_img.to_rgb8())
}

fn capture_via_file_png(bin: &str, args_with_placeholder: &[&str]) -> Result<RgbImage, String> {
    let (guard, file) = create_private_temp_file("shot", "png")?;
    drop(file);
    let tmp_str = guard.path().to_string_lossy().to_string();
    let owned_args: Vec<String> = args_with_placeholder
        .iter()
        .map(|a| a.replace("{file}", &tmp_str))
        .collect();
    let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();
    let ok = run_cmd_status_timeout(bin, &arg_refs, Duration::from_secs(12));
    if ok {
        image::open(guard.path())
            .map(|i| i.to_rgb8())
            .map_err(|e| format!("{bin} open error: {e}"))
    } else {
        Err(format!("{bin} failed or timed out"))
    }
}

fn percent_decode_file_uri(uri: &str) -> Option<PathBuf> {
    let stripped = uri.strip_prefix("file://")?;
    let path_part = if let Some(rest) = stripped.strip_prefix("localhost/") {
        format!("/{rest}")
    } else {
        stripped.to_string()
    };
    let bytes = path_part.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                decoded.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    let path_str = String::from_utf8(decoded).ok()?;
    Some(PathBuf::from(path_str))
}

fn capture_via_portal() -> Result<RgbImage, String> {
    if !has_dbus_session() {
        return Err("no D-Bus session".to_string());
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("tokio runtime error: {e}"))?;
    let uri = rt.block_on(async {
        let conn = zbus::Connection::session()
            .await
            .map_err(|e| format!("portal dbus error: {e}"))?;
        // Register APP_ID before calling Screenshot so KDE/GNOME persist non-interactive permission.
        let empty_opts: HashMap<&str, Value<'_>> = HashMap::new();
        let _ = conn
            .call_method(
                Some(PORTAL_DEST),
                PORTAL_PATH,
                Some("org.freedesktop.host.portal.Registry"),
                "Register",
                &(APP_ID, &empty_opts),
            )
            .await;
        let tok = portal_token();
        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
        opts.insert("handle_token", Value::from(tok.as_str()));
        opts.insert("interactive", Value::from(false));
        opts.insert("modal", Value::from(false));
        let stop = AtomicBool::new(false);
        let (code, res) = portal_request(
            &conn,
            "org.freedesktop.portal.Screenshot",
            "Screenshot",
            &("", opts),
            &tok,
            Duration::from_secs(30),
            &stop,
        )
        .await?;
        if code != 0 {
            return Err(format!("portal screenshot declined ({code})"));
        }
        res.get("uri")
            .and_then(owned_value_to_string)
            .ok_or_else(|| "portal screenshot missing uri".to_string())
    })?;

    let path = percent_decode_file_uri(&uri)
        .ok_or_else(|| format!("invalid portal screenshot URI: {uri}"))?;
    let img_res = image::open(&path)
        .map(|i| i.to_rgb8())
        .map_err(|e| format!("portal screenshot read error: {e}"));
    // Remove portal screenshot file so we never clutter the user's Pictures folder.
    let _ = fs::remove_file(&path);
    img_res
}

fn channel_shift_and_bits(mask: u32) -> (u32, u32) {
    if mask == 0 {
        return (0, 8);
    }
    let shift = mask.trailing_zeros();
    let bits = (mask >> shift).count_ones().max(1);
    (shift, bits)
}

fn extract_channel(pixel: u32, mask: u32, shift: u32, bits: u32) -> u8 {
    let raw = (pixel & mask) >> shift;
    if bits == 8 {
        raw as u8
    } else if bits > 8 {
        (raw >> (bits - 8)) as u8
    } else {
        let max_v = (1u32 << bits) - 1;
        ((raw * 255) / max_v.max(1)) as u8
    }
}

#[allow(clippy::too_many_arguments)]
fn unpack_x11_zpixmap(
    data: &[u8],
    w: usize,
    h: usize,
    bpp: usize,
    scanline_pad_bits: usize,
    r_mask: u32,
    g_mask: u32,
    b_mask: u32,
) -> Result<RgbImage, String> {
    let bytes_pp = (bpp / 8).max(1);
    if bytes_pp != 4 && bytes_pp != 3 && bytes_pp != 2 {
        return Err(format!("X11 unexpected image format (bpp={bpp})"));
    }
    let pad_bytes = (scanline_pad_bits / 8).max(1);
    let row_bytes = w.saturating_mul(bytes_pp);
    let row_stride = row_bytes.div_ceil(pad_bytes).saturating_mul(pad_bytes);
    let expected = row_stride.saturating_mul(h);
    if data.len() < expected {
        return Err(format!(
            "X11 truncated image buffer (got {}, expected {expected}, bpp={bpp})",
            data.len()
        ));
    }

    let (rs, rb) = channel_shift_and_bits(r_mask);
    let (gs, gb) = channel_shift_and_bits(g_mask);
    let (bs, bb) = channel_shift_and_bits(b_mask);

    let mut rgb = Vec::with_capacity(w.saturating_mul(h).saturating_mul(3));
    for y in 0..h {
        let row_start = y * row_stride;
        let row = &data[row_start..row_start + row_bytes];
        for chunk in row.chunks_exact(bytes_pp) {
            let px = match bytes_pp {
                4 => u32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]),
                3 => u32::from_le_bytes([chunk[0], chunk[1], chunk[2], 0]),
                _ => u16::from_ne_bytes([chunk[0], chunk[1]]) as u32,
            };
            rgb.push(extract_channel(px, r_mask, rs, rb));
            rgb.push(extract_channel(px, g_mask, gs, gb));
            rgb.push(extract_channel(px, b_mask, bs, bb));
        }
    }

    RgbImage::from_raw(w as u32, h as u32, rgb)
        .ok_or_else(|| "X11 image buffer size mismatch".to_string())
}

fn capture_via_x11() -> Result<RgbImage, String> {
    let (conn, screen_num) =
        RustConnection::connect(None).map_err(|e| format!("X11 connect failed: {e}"))?;
    let screen = conn
        .setup()
        .roots
        .get(screen_num)
        .ok_or_else(|| "X11 missing root screen".to_string())?;
    let w = screen.width_in_pixels;
    let h = screen.height_in_pixels;
    if w == 0 || h == 0 {
        return Err("X11 zero root geometry".to_string());
    }

    let (mut r_mask, mut g_mask, mut b_mask) = (0x00ff_0000u32, 0x0000_ff00u32, 0x0000_00ffu32);
    'outer: for d in &screen.allowed_depths {
        for v in &d.visuals {
            if v.visual_id == screen.root_visual {
                r_mask = v.red_mask;
                g_mask = v.green_mask;
                b_mask = v.blue_mask;
                break 'outer;
            }
        }
    }

    let reply = conn
        .get_image(ImageFormat::Z_PIXMAP, screen.root, 0, 0, w, h, u32::MAX)
        .map_err(|e| format!("X11 get_image failed: {e}"))?
        .reply()
        .map_err(|e| format!("X11 get_image reply failed: {e}"))?;

    let (bpp, scanline_pad_bits) = conn
        .setup()
        .pixmap_formats
        .iter()
        .find(|f| f.depth == reply.depth)
        .map(|f| (f.bits_per_pixel as usize, f.scanline_pad as usize))
        .unwrap_or((32, 32));

    unpack_x11_zpixmap(
        &reply.data,
        w as usize,
        h as usize,
        bpp,
        scanline_pad_bits,
        r_mask,
        g_mask,
        b_mask,
    )
}

fn monitor_logical_size(m: &MonitorInfo) -> (f64, f64) {
    let sc = if m.scale.is_finite() && m.scale > 0.1 {
        m.scale as f64
    } else {
        1.0
    };
    ((m.width as f64) / sc, (m.height as f64) / sc)
}

fn crop_image_to_monitor(
    img: &RgbImage,
    mon: &MonitorInfo,
    mons: &[MonitorInfo],
) -> Option<RgbImage> {
    if mons.len() <= 1 {
        return None;
    }
    // Use logical monitor extents (m.x..m.x + width/scale) so HiDPI layouts on KDE/Hyprland
    // never overlap and scale proportionally whether the capture is logical or physical resolution.
    let x0 = mons.iter().map(|m| m.x as f64).reduce(f64::min)?;
    let y0 = mons.iter().map(|m| m.y as f64).reduce(f64::min)?;
    let x1 = mons
        .iter()
        .map(|m| m.x as f64 + monitor_logical_size(m).0)
        .reduce(f64::max)?;
    let y1 = mons
        .iter()
        .map(|m| m.y as f64 + monitor_logical_size(m).1)
        .reduce(f64::max)?;
    let vx_w = (x1 - x0).max(1.0);
    let vx_h = (y1 - y0).max(1.0);
    let iw = img.width() as f64;
    let ih = img.height() as f64;

    // Guard: if the captured frame already matches a single monitor (either physical or logical),
    // never halve or crop it again.
    let canvas_aspect = vx_w / vx_h;
    let img_aspect = iw / ih.max(1.0);
    for m in mons {
        let (mlw, mlh) = monitor_logical_size(m);
        let m_scale = if m.scale.is_finite() && m.scale > 0.1 {
            m.scale as f64
        } else {
            1.0
        };
        for (mw, mh) in [(m.width as f64, m.height as f64), (mlw, mlh)] {
            let matches_single = (iw - mw).abs() <= (mw * 0.05).max(32.0)
                && (ih - mh).abs() <= (mh * 0.05).max(32.0);
            if matches_single {
                let matches_logical_canvas = (iw - vx_w).abs() <= (vx_w * 0.12).max(64.0)
                    && (ih - vx_h).abs() <= (vx_h * 0.12).max(64.0);
                let matches_scaled_canvas = (iw - vx_w * m_scale).abs()
                    <= (vx_w * m_scale * 0.12).max(64.0)
                    && (ih - vx_h * m_scale).abs() <= (vx_h * m_scale * 0.12).max(64.0);
                let aspect_differs = (img_aspect - canvas_aspect).abs() > 0.15;
                if aspect_differs || (!matches_logical_canvas && !matches_scaled_canvas) {
                    return None;
                }
            }
        }
    }

    let (mon_lw, mon_lh) = monitor_logical_size(mon);
    let sx = iw / vx_w;
    let sy = ih / vx_h;
    let cx = (((mon.x as f64) - x0) * sx).round().clamp(0.0, iw) as u32;
    let cy = (((mon.y as f64) - y0) * sy).round().clamp(0.0, ih) as u32;
    let cw = ((mon_lw * sx).round() as u32).min(img.width().saturating_sub(cx));
    let ch = ((mon_lh * sy).round() as u32).min(img.height().saturating_sub(cy));
    if cw < 200 || ch < 200 {
        return None;
    }
    Some(image::imageops::crop_imm(img, cx, cy, cw, ch).to_image())
}

fn select_capture_monitor_with(
    screen: &str,
    mons: &[MonitorInfo],
    get_sc_mon: impl FnOnce() -> Option<String>,
    get_cursor: impl FnOnce() -> Option<(i32, i32)>,
) -> Option<MonitorInfo> {
    let trimmed = screen.trim();
    if mons.len() <= 1 || trimmed.eq_ignore_ascii_case("all") {
        return None;
    }
    if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("auto") {
        if let Some(m) = mons
            .iter()
            .find(|m| {
                m.id.eq_ignore_ascii_case(trimmed) || m.name.eq_ignore_ascii_case(trimmed)
            })
            .or_else(|| trimmed.parse::<usize>().ok().and_then(|i| mons.get(i)))
        {
            return Some(m.clone());
        }
        // Configured monitor missing or disconnected: fall through to auto selection.
    }
    if let Some(sc_mon) = get_sc_mon() {
        let sc = sc_mon.trim();
        if !sc.is_empty() {
            if let Some(m) = mons
                .iter()
                .find(|m| m.id.eq_ignore_ascii_case(sc) || m.name.eq_ignore_ascii_case(sc))
            {
                return Some(m.clone());
            }
        }
    }
    if let Some((cx, cy)) = get_cursor() {
        if let Some(m) = mons.iter().find(|m| {
            let (lw, lh) = monitor_logical_size(m);
            let w_i = lw.round().max(1.0) as i32;
            let h_i = lh.round().max(1.0) as i32;
            cx >= m.x && cx < m.x.saturating_add(w_i) && cy >= m.y && cy < m.y.saturating_add(h_i)
        }) {
            return Some(m.clone());
        }
    }
    mons.iter().find(|m| m.primary).or_else(|| mons.first()).cloned()
}

fn select_capture_monitor(screen: &str, mons: &[MonitorInfo]) -> Option<MonitorInfo> {
    select_capture_monitor_with(screen, mons, star_citizen_monitor, cursor_position)
}

pub fn capture_screen(method: &str, screen: &str) -> Result<CaptureResult, String> {
    let has_wayland = std::env::var("WAYLAND_DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    let has_display = std::env::var("DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    let has_dbus = has_dbus_session();

    let req_method = method.trim();
    let order: Vec<&str> = if !req_method.is_empty() && !req_method.eq_ignore_ascii_case("auto") {
        let lower = req_method.to_ascii_lowercase();
        let Some((canonical, _)) = ALL_CAPTURE_BACKENDS
            .iter()
            .find(|(name, _)| *name == lower.as_str())
        else {
            return Err(format!("unknown capture backend: {req_method}"));
        };
        if !backend_available(canonical, has_wayland, has_display, has_dbus) {
            return Err(format!(
                "capture backend '{canonical}' is not available in this session"
            ));
        }
        vec![*canonical]
    } else {
        let mut list: Vec<&str> = ALL_CAPTURE_BACKENDS
            .iter()
            .filter(|(_, wayland_only)| has_wayland || !*wayland_only)
            .map(|(name, _)| *name)
            .filter(|name| backend_available(name, has_wayland, has_display, has_dbus))
            .collect();
        let last_ok = LAST_CAPTURE_BACKEND
            .get_or_init(|| Mutex::new(None))
            .lock()
            .ok()
            .and_then(|g| g.clone());
        if let Some(ref preferred) = last_ok {
            if let Some(pos) = list.iter().position(|m| *m == preferred.as_str()) {
                let first = list.remove(pos);
                list.insert(0, first);
            }
        }
        list
    };

    let mons = list_monitors();
    let target_mon = select_capture_monitor(screen, &mons);
    let mut black_fallback: Option<CaptureResult> = None;
    let mut last_err = String::new();

    for backend in order {
        let mut already_targeted = false;
        let img_res = match backend {
            "grim" => {
                if let Some(ref mon) = target_mon {
                    if !mon.name.is_empty() {
                        match capture_via_stdout_png("grim", &["-o", &mon.name, "-t", "png", "-"]) {
                            Ok(i) => {
                                already_targeted = true;
                                Ok(i)
                            }
                            Err(_) => capture_via_stdout_png("grim", &["-t", "png", "-"]),
                        }
                    } else {
                        capture_via_stdout_png("grim", &["-t", "png", "-"])
                    }
                } else {
                    capture_via_stdout_png("grim", &["-t", "png", "-"])
                }
            }
            "spectacle" => capture_via_file_png("spectacle", &["-b", "-n", "-f", "-o", "{file}"]),
            "portal" => capture_via_portal(),
            "gnome-screenshot" => capture_via_file_png("gnome-screenshot", &["-f", "{file}"]),
            "flameshot" => capture_via_stdout_png("flameshot", &["full", "-r"]),
            "x11" => capture_via_x11(),
            "maim" => capture_via_stdout_png("maim", &[]),
            "scrot" => capture_via_file_png("scrot", &["-o", "{file}"]),
            "import" => capture_via_stdout_png("import", &["-window", "root", "png:-"]),
            other => Err(format!("unknown capture backend: {other}")),
        };
        let mut img = match img_res {
            Ok(i) => i,
            Err(e) => {
                last_err = e;
                continue;
            }
        };
        if img.width() < 200 || img.height() < 200 {
            continue;
        }

        let mut backend_label = if already_targeted {
            if let Some(ref mon) = target_mon {
                format!("{backend}, {}", mon.name)
            } else {
                backend.to_string()
            }
        } else {
            backend.to_string()
        };
        // Crop to target monitor BEFORE black-frame rejection so a bright secondary monitor
        // never masks a black Star Citizen capture on the target monitor.
        if !already_targeted {
            if let Some(ref mon) = target_mon {
                if let Some(cropped) = crop_image_to_monitor(&img, mon, &mons) {
                    img = cropped;
                    backend_label = format!("{backend}, {}", mon.name);
                }
            }
        }
        if max_luma_thumb(&img) < 8 {
            if black_fallback.is_none() {
                black_fallback = Some(CaptureResult {
                    image: img,
                    backend: backend_label,
                });
            }
            continue;
        }
        if let Ok(mut g) = LAST_CAPTURE_BACKEND.get_or_init(|| Mutex::new(None)).lock() {
            *g = Some(backend.to_string());
        }
        return Ok(CaptureResult {
            image: img,
            backend: backend_label,
        });
    }

    if let Some(fb) = black_fallback {
        return Ok(fb);
    }
    if last_err.is_empty() {
        Err("no working Linux screenshot backend found (install grim, spectacle, or enable XDG portal)".to_string())
    } else {
        Err(format!("screen capture failed ({last_err})"))
    }
}

fn is_star_citizen_window(class_str: &str, title_str: &str) -> bool {
    let cls = class_str.to_ascii_lowercase();
    let title = title_str.trim().to_ascii_lowercase();
    const REJECT_CLS: &[&str] = &[
        "chrome",
        "chromium",
        "firefox",
        "brave",
        "vivaldi",
        "opera",
        "edge",
        "discord",
        "vesktop",
        "launcher",
        "vscode",
        "code",
        "konsole",
        "kitty",
        "alacritty",
        "cargodeck",
    ];
    if REJECT_CLS.iter().any(|bad| cls.contains(bad)) {
        return false;
    }
    if title.contains("rsi launcher") || title.contains("cargodeck") {
        return false;
    }
    cls.contains("starcitizen") || title.starts_with("star citizen")
}

fn proc_has_star_citizen() -> bool {
    let Ok(entries) = fs::read_dir("/proc") else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let cmdline_path = entry.path().join("cmdline");
        if let Ok(mut f) = File::open(cmdline_path) {
            let mut buf = [0u8; 512];
            if let Ok(n) = f.read(&mut buf) {
                let s = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                if s.contains("starcitizen.exe") {
                    return true;
                }
            }
        }
    }
    false
}

fn x11_window_string_prop(conn: &RustConnection, win: u32, atom: u32) -> String {
    let Ok(cookie) = conn.get_property(false, win, atom, AtomEnum::ANY, 0, 256) else {
        return String::new();
    };
    let Ok(reply) = cookie.reply() else {
        return String::new();
    };
    String::from_utf8_lossy(&reply.value)
        .replace('\0', " ")
        .trim()
        .to_string()
}

pub fn is_star_citizen_foreground() -> bool {
    // 1. Hyprland active window check: prefer direct Unix socket IPC over spawning hyprctl.
    if std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
    {
        let active_raw = hyprland_ipc_request("j/activewindow", Duration::from_millis(200))
            .map(String::into_bytes)
            .or_else(|| {
                which_in_path("hyprctl").and_then(|_| {
                    run_cmd_capture_timeout(
                        "hyprctl",
                        &["activewindow", "-j"],
                        Duration::from_millis(450),
                    )
                })
            });
        if let Some(raw) = active_raw {
            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&raw) {
                let cls = format!(
                    "{} {}",
                    v.get("class").and_then(|s| s.as_str()).unwrap_or(""),
                    v.get("initialClass").and_then(|s| s.as_str()).unwrap_or("")
                );
                let title = v.get("title").and_then(|s| s.as_str()).unwrap_or("");
                return is_star_citizen_window(&cls, title);
            }
        }
    }

    // 2. X11 _NET_ACTIVE_WINDOW check (also works for XWayland games when X11 session is active).
    let has_display = std::env::var("DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    let has_wayland = std::env::var("WAYLAND_DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    if has_display {
        if let Ok((conn, screen_num)) = RustConnection::connect(None) {
            if let Some(root) = conn.setup().roots.get(screen_num).map(|s| s.root) {
                if let Some(atom_active) = x11_intern_atom(&conn, "_NET_ACTIVE_WINDOW") {
                    if let Ok(reply) = conn
                        .get_property(false, root, atom_active, AtomEnum::WINDOW, 0, 1)
                        .and_then(|c| {
                            c.reply()
                                .map_err(|_| x11rb::errors::ConnectionError::UnknownError)
                        })
                    {
                        if let Some(win) = reply.value32().and_then(|mut it| it.next()) {
                            if win != 0 {
                                let wm_class =
                                    x11_window_string_prop(&conn, win, u32::from(AtomEnum::WM_CLASS));
                                let net_name = x11_intern_atom(&conn, "_NET_WM_NAME")
                                    .map(|a| x11_window_string_prop(&conn, win, a))
                                    .unwrap_or_default();
                                let wm_name = if net_name.is_empty() {
                                    x11_window_string_prop(&conn, win, u32::from(AtomEnum::WM_NAME))
                                } else {
                                    net_name
                                };
                                if is_star_citizen_window(&wm_class, &wm_name) {
                                    return true;
                                }
                            }
                            if !has_wayland {
                                return false;
                            }
                        }
                    }
                }
            }
        }
    }

    // 3. Fallback when running on Wayland compositors that do not expose active window title.
    proc_has_star_citizen()
}

fn hyprland_socket_path() -> Option<PathBuf> {
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let sig = sig.trim();
    if sig.is_empty() || sig.contains('/') || sig.contains("..") {
        return None;
    }
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed)
                .join("hypr")
                .join(sig)
                .join(".socket.sock");
            if p.exists() {
                return Some(p);
            }
        }
    }
    let legacy = PathBuf::from("/tmp/hypr").join(sig).join(".socket.sock");
    legacy.exists().then_some(legacy)
}

fn hyprland_ipc_request(cmd: &str, timeout: Duration) -> Option<String> {
    let sock_path = hyprland_socket_path()?;
    let mut stream = UnixStream::connect(&sock_path).ok()?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    stream.write_all(cmd.as_bytes()).ok()?;
    let _ = stream.flush();
    let mut buf = Vec::with_capacity(256);
    stream.take(1024 * 1024).read_to_end(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}

fn parse_hyprland_cursorpos(txt: &str) -> Option<(i32, i32)> {
    let (xs, ys) = txt.trim().split_once(',')?;
    let x = xs.trim().parse::<f64>().ok()?;
    let y = ys.trim().parse::<f64>().ok()?;
    if x.is_finite() && y.is_finite() {
        Some((x.round() as i32, y.round() as i32))
    } else {
        None
    }
}

pub fn star_citizen_monitor() -> Option<String> {
    if std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
    {
        let clients_raw = hyprland_ipc_request("j/clients", Duration::from_millis(400))
            .map(String::into_bytes)
            .or_else(|| {
                which_in_path("hyprctl").and_then(|_| {
                    run_cmd_capture_timeout("hyprctl", &["clients", "-j"], Duration::from_millis(800))
                })
            });
        let mons_raw = hyprland_ipc_request("j/monitors", Duration::from_millis(400))
            .map(String::into_bytes)
            .or_else(|| {
                which_in_path("hyprctl").and_then(|_| {
                    run_cmd_capture_timeout(
                        "hyprctl",
                        &["monitors", "-j"],
                        Duration::from_millis(800),
                    )
                })
            });
        if let (Some(clients_raw), Some(mons_raw)) = (clients_raw, mons_raw) {
            if let (Ok(serde_json::Value::Array(clients)), Ok(serde_json::Value::Array(mons))) = (
                serde_json::from_slice::<serde_json::Value>(&clients_raw),
                serde_json::from_slice::<serde_json::Value>(&mons_raw),
            ) {
                let mon_by_id: HashMap<i64, String> = mons
                    .iter()
                    .filter_map(|m| {
                        Some((
                            m.get("id")?.as_i64()?,
                            m.get("name")?.as_str()?.to_string(),
                        ))
                    })
                    .collect();
                for cl in &clients {
                    let cls = format!(
                        "{} {}",
                        cl.get("class").and_then(|s| s.as_str()).unwrap_or(""),
                        cl.get("initialClass").and_then(|s| s.as_str()).unwrap_or("")
                    );
                    let title = cl.get("title").and_then(|s| s.as_str()).unwrap_or("");
                    if is_star_citizen_window(&cls, title) {
                        if let Some(mid) = cl.get("monitor").and_then(|v| v.as_i64()) {
                            if let Some(name) = mon_by_id.get(&mid) {
                                return Some(name.clone());
                            }
                        }
                    }
                }
            }
        }
    }

    // Do NOT fall back to primary here so select_capture_monitor can fall through to
    // cursor_position() on KDE/GNOME/X11 multi-monitor setups.
    None
}

fn normalize_xwayland_cursor(
    raw_x: i32,
    raw_y: i32,
    x11_root: (u32, u32),
    wayland_logical: Option<BoundsRect>,
) -> (i32, i32) {
    let Some((wl_x0, wl_y0, wl_w, wl_h)) = wayland_logical else {
        return (raw_x, raw_y);
    };
    let (rw, rh) = x11_root;
    if rw == 0 || rh == 0 || wl_w == 0 || wl_h == 0 {
        return (raw_x, raw_y);
    }
    // Rescale XWayland physical/scaled cursor coordinates back into Wayland logical space
    // (e.g., KDE Plasma 6 "Apply scaling themselves" HiDPI mode).
    if rw > wl_w.saturating_add(16) || rh > wl_h.saturating_add(16) {
        let sx = (wl_w as f64) / (rw as f64);
        let sy = (wl_h as f64) / (rh as f64);
        let nx = wl_x0.saturating_add(((raw_x as f64) * sx).round() as i32);
        let ny = wl_y0.saturating_add(((raw_y as f64) * sy).round() as i32);
        (nx, ny)
    } else {
        (wl_x0.saturating_add(raw_x), wl_y0.saturating_add(raw_y))
    }
}

fn query_x11_root_size(conn: &RustConnection, root: u32, fallback: (u32, u32)) -> (u32, u32) {
    match conn.get_geometry(root).and_then(|c| {
        c.reply()
            .map_err(|_| x11rb::errors::ConnectionError::UnknownError)
    }) {
        Ok(geom) if geom.width > 0 && geom.height > 0 => (geom.width as u32, geom.height as u32),
        _ => fallback,
    }
}

fn query_x11_cursor_position() -> Option<(i32, i32)> {
    let cache = X11_POINTER_CONN.get_or_init(|| Mutex::new(None));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());

    let raw_and_root = if let Some((ref conn, root, ref mut rw, ref mut rh, ref mut geom_ts)) =
        *guard
    {
        if geom_ts.elapsed() >= Duration::from_secs(3) {
            let (nw, nh) = query_x11_root_size(conn, root, (*rw, *rh));
            *rw = nw;
            *rh = nh;
            *geom_ts = Instant::now();
        }
        let dims = (*rw, *rh);
        if let Ok(reply) = conn.query_pointer(root).and_then(|c| {
            c.reply()
                .map_err(|_| x11rb::errors::ConnectionError::UnknownError)
        }) {
            Some(((reply.root_x as i32, reply.root_y as i32), dims))
        } else {
            *guard = None;
            None
        }
    } else {
        None
    };

    let ((raw_x, raw_y), root_size) = match raw_and_root {
        Some(v) => v,
        None => {
            let (conn, screen_num) = RustConnection::connect(None).ok()?;
            let screen = conn.setup().roots.get(screen_num)?;
            let root = screen.root;
            let fallback = (screen.width_in_pixels as u32, screen.height_in_pixels as u32);
            let (rw, rh) = query_x11_root_size(&conn, root, fallback);
            let reply = conn
                .query_pointer(root)
                .and_then(|c| {
                    c.reply()
                        .map_err(|_| x11rb::errors::ConnectionError::UnknownError)
                })
                .ok()?;
            let pos = (reply.root_x as i32, reply.root_y as i32);
            *guard = Some((conn, root, rw, rh, Instant::now()));
            (pos, (rw, rh))
        }
    };
    drop(guard);

    let on_wayland = std::env::var("WAYLAND_DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    if on_wayland {
        let wl_bounds = WAYLAND_LOGICAL_BOUNDS
            .get_or_init(|| Mutex::new(None))
            .lock()
            .ok()
            .and_then(|g| *g);
        if wl_bounds.is_some() {
            return Some(normalize_xwayland_cursor(raw_x, raw_y, root_size, wl_bounds));
        }
    }
    Some((raw_x, raw_y))
}

pub fn cursor_position() -> Option<(i32, i32)> {
    if std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
    {
        // Fast path: query Hyprland IPC Unix socket directly (zero subprocess fork at 16 Hz).
        if let Some(txt) = hyprland_ipc_request("cursorpos", Duration::from_millis(150)) {
            if let Some(pos) = parse_hyprland_cursorpos(&txt) {
                return Some(pos);
            }
        }
        if which_in_path("hyprctl").is_some() {
            if let Some(raw) =
                run_cmd_capture_timeout("hyprctl", &["cursorpos"], Duration::from_millis(350))
            {
                let txt = String::from_utf8_lossy(&raw);
                if let Some(pos) = parse_hyprland_cursorpos(&txt) {
                    return Some(pos);
                }
            }
        }
    }

    if std::env::var("DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
    {
        return query_x11_cursor_position();
    }

    None
}

fn is_gamescope_from_env(gamescope_wl: Option<&str>, desktop: Option<&str>) -> bool {
    if let Some(v) = gamescope_wl {
        if !v.trim().is_empty() {
            return true;
        }
    }
    if let Some(d) = desktop {
        if d.to_ascii_lowercase().contains("gamescope") {
            return true;
        }
    }
    false
}

pub fn is_gamescope() -> bool {
    let gs = std::env::var("GAMESCOPE_WAYLAND_DISPLAY").ok();
    let desk = std::env::var("XDG_CURRENT_DESKTOP").ok();
    is_gamescope_from_env(gs.as_deref(), desk.as_deref())
}

// ============================================================================
// 6. Audio, Autostart, URL, Notifications
// ============================================================================

fn spawn_detached<S: AsRef<OsStr>>(bin: &str, args: &[S]) {
    let Ok(mut child) = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };
    // Reap child in background so detached helpers never leave zombie processes.
    thread::spawn(move || {
        let _ = child.wait();
    });
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn ensure_cached_wav_file(
    cache: &mut HashMap<(u64, usize), PathBuf>,
    wav: &[u8],
) -> Result<PathBuf, String> {
    let key = (fnv1a_64(wav), wav.len());
    if let Some(existing) = cache.get(&key) {
        if existing.is_file() {
            return Ok(existing.clone());
        }
    }
    let dir = private_temp_dir()?;
    let target = dir.join(format!("snd-{:016x}-{}.wav", key.0, key.1));
    let (guard, mut tmp_file) = create_private_temp_file("sndtmp", "wav")?;
    tmp_file
        .write_all(wav)
        .map_err(|e| format!("audio temp write failed: {e}"))?;
    drop(tmp_file);
    fs::rename(guard.path(), &target).map_err(|e| format!("audio temp rename failed: {e}"))?;
    cache.insert(key, target.clone());
    Ok(target)
}

fn play_wav_file_path(path: &Path) {
    let Some(path_str) = path.to_str() else {
        return;
    };
    let timeout = Duration::from_secs(5);
    // Always pass a real WAV file path (never stdin "-") to avoid PipeWire <0.3.71 raw-PCM static.
    if which_in_path("pw-play").is_some()
        && run_cmd_status_timeout("pw-play", &[path_str], timeout)
    {
        return;
    }
    if which_in_path("paplay").is_some()
        && run_cmd_status_timeout("paplay", &[path_str], timeout)
    {
        return;
    }
    if which_in_path("aplay").is_some() {
        let _ = run_cmd_status_timeout("aplay", &["-q", path_str], timeout);
    }
}

fn run_audio_worker(rx: mpsc::Receiver<Vec<u8>>) {
    let mut cache: HashMap<(u64, usize), PathBuf> = HashMap::new();
    while let Ok(wav) = rx.recv() {
        if wav.is_empty() {
            continue;
        }
        if let Ok(path) = ensure_cached_wav_file(&mut cache, &wav) {
            play_wav_file_path(&path);
        }
    }
    for (_, path) in cache {
        let _ = fs::remove_file(path);
    }
}

pub fn play_wav_async(wav: Vec<u8>) {
    if wav.is_empty() {
        return;
    }
    let tx = AUDIO_WORKER_TX.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(4);
        let _ = thread::Builder::new()
            .name("cd-audio".to_string())
            .spawn(move || run_audio_worker(rx));
        tx
    });
    let _ = tx.try_send(wav);
}

fn autostart_desktop_path() -> PathBuf {
    let base = if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            PathBuf::from(xdg)
        } else {
            home_dir().join(".config")
        }
    } else {
        home_dir().join(".config")
    };
    base.join("autostart").join("cargodeck-scanner.desktop")
}

fn home_dir() -> PathBuf {
    std::env::var("HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    let path = autostart_desktop_path();
    set_autostart_at(&path, enabled)
}

fn resolve_autostart_exec(
    local_bin: PathBuf,
    appimage_env: Option<PathBuf>,
    current_exe: std::io::Result<PathBuf>,
) -> PathBuf {
    // Prefer the stable installed ~/.local/bin/cargodeck-scanner launcher (or $APPIMAGE)
    // over ephemeral AppImage FUSE mount paths from std::env::current_exe().
    if local_bin.is_file() {
        return local_bin;
    }
    if let Some(ai) = appimage_env.filter(|p| !p.as_os_str().is_empty() && p.is_file()) {
        return ai;
    }
    current_exe
        .ok()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(local_bin)
}

fn escape_desktop_exec_arg(raw: &str) -> Result<String, String> {
    if raw.contains(['\n', '\r', '\0']) {
        return Err("autostart executable path contains forbidden control characters".to_string());
    }
    // Freedesktop Desktop Entry two-pass escaping: general string-value unescaping runs before
    // quoted Exec= unescaping, so each escaped character needs a double backslash prefix.
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str(r"\\\\"),
            '"' => out.push_str(r#"\\""#),
            '$' => out.push_str(r"\\$"),
            '`' => out.push_str(r"\\`"),
            '%' => out.push_str("%%"),
            _ => out.push(ch),
        }
    }
    Ok(out)
}

fn set_autostart_at(path: &Path, enabled: bool) -> Result<(), String> {
    if !enabled {
        match fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("autostart remove failed: {e}")),
        }
    }
    let parent = path
        .parent()
        .ok_or_else(|| "invalid autostart path".to_string())?;
    fs::create_dir_all(parent).map_err(|e| format!("autostart dir failed: {e}"))?;

    let default_bin = home_dir().join(".local").join("bin").join("cargodeck-scanner");
    let appimage_env = std::env::var_os("APPIMAGE").map(PathBuf::from);
    let exec_bin = resolve_autostart_exec(default_bin, appimage_env, std::env::current_exe());
    let exec_escaped = escape_desktop_exec_arg(&exec_bin.to_string_lossy())?;
    let content = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=SC CargoDeck Capture\n\
         Comment=Read Star Citizen trade terminals and send prices to Cargo Deck\n\
         Comment[de]=Star Citizen Handelsterminal lesen und Preise an Cargo Deck senden\n\
         Exec=\"{exec_escaped}\" --minimized\n\
         Icon=cargodeck-scanner\n\
         X-GNOME-Autostart-enabled=true\n"
    );

    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(
        ".autostart-{}-{seq}.tmp",
        std::process::id()
    ));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o644)
            .open(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644))?;
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("autostart write failed: {e}"));
    }
    Ok(())
}

fn is_safe_http_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

pub fn open_url(url: &str) {
    let trimmed = url.trim();
    if !is_safe_http_url(trimmed) {
        return;
    }
    if which_in_path("xdg-open").is_some() {
        spawn_detached("xdg-open", &[trimmed]);
    }
}

fn run_clipboard_tool(
    bin: &str,
    args: &[&str],
    text: &str,
    timeout: Duration,
) -> Result<(), String> {
    if which_in_path(bin).is_none() {
        return Err(format!("{bin} not found"));
    }
    // Redirect stdout/stderr to null because wl-copy and xclip fork background selection holders.
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{bin} spawn failed: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        if let Err(e) = stdin.write_all(text.as_bytes()).and_then(|()| stdin.flush()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{bin} write failed: {e}"));
        }
    }

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                return Err(format!("{bin} exited with {status}"));
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{bin} timed out"));
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{bin} wait failed: {e}"));
            }
        }
    }
}

pub fn set_clipboard_text(text: &str) -> Result<(), String> {
    let has_wayland = std::env::var("WAYLAND_DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    let has_x11 = std::env::var("DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);

    let mut tools: Vec<(&str, &[&str])> = Vec::with_capacity(3);
    if has_wayland {
        tools.push(("wl-copy", &[]));
    }
    if has_x11 {
        tools.push(("xclip", &["-selection", "clipboard"]));
        tools.push(("xsel", &["--clipboard", "--input"]));
    }
    if tools.is_empty() {
        return Err("no display session available for clipboard".to_string());
    }

    let timeout = Duration::from_secs(2);
    let mut last_err = String::new();
    for (bin, args) in tools {
        match run_clipboard_tool(bin, args, text, timeout) {
            Ok(()) => return Ok(()),
            Err(e) => last_err = e,
        }
    }
    Err(if last_err.is_empty() {
        "no Linux clipboard utility found (install wl-copy, xclip, or xsel)".to_string()
    } else {
        last_err
    })
}

pub fn send_notification(title: &str, body: &str) {
    if which_in_path("notify-send").is_none() {
        return;
    }
    spawn_detached(
        "notify-send",
        &["-a", TRAY_TITLE, "-t", "3500", "--", title, body],
    );
}

fn sanitize_dialog_title(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string();
    if cleaned.is_empty() {
        "Select Folder".to_string()
    } else {
        cleaned
    }
}

fn resolve_dialog_start_dir(start_dir: Option<&str>, fallback: &Path) -> PathBuf {
    if let Some(raw) = start_dir.map(str::trim).filter(|s| !s.is_empty()) {
        let p = Path::new(raw);
        if p.is_dir() {
            return p.to_path_buf();
        }
        if p.is_file() {
            if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
                return parent.to_path_buf();
            }
        }
        if let Some(parent) = p.parent().filter(|d| d.is_dir()) {
            return parent.to_path_buf();
        }
    }
    fallback.to_path_buf()
}

fn parse_dialog_output(success: bool, stdout: &[u8]) -> Option<String> {
    if !success {
        return None;
    }
    let text = String::from_utf8_lossy(stdout);
    let trimmed = text.trim_end_matches(['\r', '\n']).trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub fn pick_folder_or_file(title: &str, start_dir: Option<&str>) -> Option<String> {
    let safe_title = sanitize_dialog_title(title);
    let start = resolve_dialog_start_dir(start_dir, &home_dir());

    if which_in_path("kdialog").is_some() {
        if let Ok(output) = Command::new("kdialog")
            .arg("--getexistingdirectory")
            .arg(&start)
            .arg("--title")
            .arg(&safe_title)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
        {
            return parse_dialog_output(output.status.success(), &output.stdout);
        }
    }

    if which_in_path("zenity").is_some() {
        let mut cmd = Command::new("zenity");
        cmd.arg("--file-selection")
            .arg("--directory")
            .arg(format!("--title={safe_title}"));
        let start_str = start.to_string_lossy();
        if !start_str.is_empty() {
            let zenity_dir = if start_str.ends_with('/') {
                start_str.into_owned()
            } else {
                format!("{start_str}/")
            };
            cmd.arg(format!("--filename={zenity_dir}"));
        }
        if let Ok(output) = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
        {
            return parse_dialog_output(output.status.success(), &output.stdout);
        }
    }

    None
}

// ============================================================================
// OS-Layout OEM Key Resolver (for Ctrl+OEM shortcuts when Event::Text is suppressed)
// ============================================================================

fn normalize_xkb_layout(raw: &str) -> Option<String> {
    let first = raw
        .split(',')
        .next()?
        .trim()
        .split(['(', '-', '_', ' '])
        .next()?
        .trim()
        .to_ascii_lowercase();
    if first.is_empty() || first == "(unset)" || first == "n/a" || first == "none" {
        None
    } else {
        Some(first)
    }
}

fn parse_setxkbmap_layout(stdout: &str) -> Option<String> {
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("layout:") {
            if let Some(layout) = normalize_xkb_layout(rest) {
                return Some(layout);
            }
        }
    }
    None
}

fn parse_localectl_layout(stdout: &str) -> Option<String> {
    let mut vc_fallback: Option<String> = None;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("X11 Layout:") {
            if let Some(layout) = normalize_xkb_layout(rest) {
                return Some(layout);
            }
        } else if vc_fallback.is_none() {
            if let Some(rest) = trimmed.strip_prefix("VC Keymap:") {
                vc_fallback = normalize_xkb_layout(rest);
            }
        }
    }
    vc_fallback
}

fn probe_setxkbmap_layout() -> Option<String> {
    let has_display = std::env::var("DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    if !has_display || which_in_path("setxkbmap").is_none() {
        return None;
    }
    let raw = run_cmd_capture_timeout("setxkbmap", &["-query"], Duration::from_secs(1))?;
    parse_setxkbmap_layout(&String::from_utf8_lossy(&raw))
}

fn probe_localectl_layout() -> Option<String> {
    which_in_path("localectl")?;
    let raw = run_cmd_capture_timeout("localectl", &["status"], Duration::from_secs(1))?;
    parse_localectl_layout(&String::from_utf8_lossy(&raw))
}

fn probe_linux_keyboard_layout() -> Option<String> {
    let xkb_env = std::env::var("XKB_DEFAULT_LAYOUT")
        .ok()
        .and_then(|v| normalize_xkb_layout(&v));
    let on_wayland = std::env::var("WAYLAND_DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);

    if on_wayland {
        xkb_env
            .or_else(probe_localectl_layout)
            .or_else(probe_setxkbmap_layout)
    } else {
        probe_setxkbmap_layout()
            .or(xkb_env)
            .or_else(probe_localectl_layout)
    }
}

fn detect_linux_keyboard_layout() -> Option<&'static str> {
    DETECTED_XKB_LAYOUT
        .get_or_init(probe_linux_keyboard_layout)
        .as_deref()
}

fn is_german_umlaut_layout_code(layout: &str) -> bool {
    matches!(layout, "de" | "at" | "ch")
}

fn keymap_has_base_odiaeresis(per_kc: u8, keysyms: &[u32]) -> bool {
    per_kc > 0
        && keysyms
            .chunks_exact(per_kc as usize)
            .any(|row| row[0] == 0x00f6)
}

fn x11_keymap_has_odiaeresis() -> bool {
    let has_display = std::env::var("DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    if !has_display {
        return false;
    }
    let Ok((conn, _)) = RustConnection::connect(None) else {
        return false;
    };
    let (_min_kc, per_kc, keysyms) = build_x11_keymap(&conn);
    keymap_has_base_odiaeresis(per_kc, &keysyms)
}

pub fn has_german_umlaut_layout() -> bool {
    static CACHED: OnceLock<bool> = OnceLock::new();
    *CACHED.get_or_init(|| {
        if detect_linux_keyboard_layout().is_some_and(is_german_umlaut_layout_code) {
            return true;
        }
        x11_keymap_has_odiaeresis()
    })
}

fn resolve_oem_key_for_layout(us_token: &str, layout: &str) -> Option<&'static str> {
    let tok = us_token.trim();
    let is_oem = matches!(
        tok,
        ";" | "'" | "[" | "]" | "-" | "=" | "/" | "\\" | "`" | "," | "."
    );
    if !is_oem {
        return None;
    }
    match layout {
        "de" | "at" => Some(match tok {
            ";" => "ö",
            "'" => "ä",
            "[" => "ü",
            "-" => "ß",
            "]" => "+",
            "\\" => "#",
            "/" => "-",
            "=" => "´",
            "`" => "^",
            "," => ",",
            "." => ".",
            _ => unreachable!(),
        }),
        "ch" => Some(match tok {
            ";" => "ö",
            "'" => "ä",
            "[" => "ü",
            "-" => "'",
            "]" => "¨",
            "\\" => "$",
            "/" => "-",
            "=" => "^",
            "`" => "§",
            "," => ",",
            "." => ".",
            _ => unreachable!(),
        }),
        "fr" => Some(match tok {
            ";" => "m",
            "'" => "ù",
            "[" => "^",
            "]" => "$",
            "-" => ")",
            "=" => "=",
            "\\" => "*",
            "`" => "²",
            "," => ";",
            "." => ":",
            "/" => "!",
            _ => unreachable!(),
        }),
        _ => Some(match tok {
            ";" => ";",
            "'" => "'",
            "[" => "[",
            "]" => "]",
            "-" => "-",
            "=" => "=",
            "/" => "/",
            "\\" => "\\",
            "`" => "`",
            "," => ",",
            "." => ".",
            _ => unreachable!(),
        }),
    }
}

pub fn resolve_oem_key_from_us_physical(us_token: &str, lang_hint: &str) -> Option<(String, u32)> {
    let layout = detect_linux_keyboard_layout()
        .map(str::to_string)
        .or_else(|| normalize_xkb_layout(lang_hint))
        .unwrap_or_else(|| "us".to_string());
    resolve_oem_key_for_layout(us_token, &layout).map(|tok| (tok.to_string(), 0))
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_parser_handles_combos_and_symbols() {
        let (m, k) = parse_hotkey_combo("<ctrl>+ö");
        assert!(m.ctrl && !m.alt && !m.shift && !m.cmd);
        assert_eq!(k, "ö");

        let (m, k) = parse_hotkey_combo("<ctrl>+<alt>+O");
        assert!(m.ctrl && m.alt && !m.shift);
        assert_eq!(k, "o");

        let (m, k) = parse_hotkey_combo("<f8>");
        assert_eq!(m.count(), 0);
        assert_eq!(k, "f8");

        let (m, k) = parse_hotkey_combo("<ctrl>++");
        assert!(m.ctrl);
        assert_eq!(k, "+");

        let (m, k) = parse_hotkey_combo("<shift>+<less>");
        assert!(m.shift);
        assert_eq!(k, "<");

        // Extra Shift is allowed on single symbol keys but rejected on letters.
        let ctrl_only = ModFlags {
            ctrl: true,
            ..Default::default()
        };
        let ctrl_shift = ModFlags {
            ctrl: true,
            shift: true,
            ..Default::default()
        };
        assert!(ctrl_only.matches(ctrl_shift, "+"));
        assert!(!ctrl_only.matches(ctrl_shift, "o"));
    }

    #[test]
    fn portal_trigger_mapping_matches_freedesktop_spec() {
        assert_eq!(
            combo_to_portal_trigger("<ctrl>+ö").as_deref(),
            Some("CTRL+odiaeresis")
        );
        assert_eq!(
            combo_to_portal_trigger("<ctrl>+<alt>+o").as_deref(),
            Some("CTRL+ALT+o")
        );
        assert_eq!(combo_to_portal_trigger("<f8>").as_deref(), Some("F8"));
        assert_eq!(
            combo_to_portal_trigger("<ctrl>+<shift>++").as_deref(),
            Some("CTRL+SHIFT+plus")
        );
        assert_eq!(combo_to_portal_trigger(""), None);
    }

    #[test]
    fn keysym_mapping_covers_modifiers_fkeys_and_umlauts() {
        assert_eq!(keysym_to_key_name(0xffe3).as_deref(), Some("ctrl_l"));
        assert_eq!(keysym_to_key_name(0xffc5).as_deref(), Some("f8"));
        assert_eq!(keysym_to_key_name(0x00f6).as_deref(), Some("ö"));
        assert_eq!(keysym_to_key_name(0x00d6).as_deref(), Some("ö"));
        assert_eq!(keysym_to_key_name(0xff53).as_deref(), Some("right"));
        assert_eq!(keysym_to_key_name(0xff0d).as_deref(), Some("enter"));
    }

    #[test]
    fn xrandr_monitor_parsing_handles_primary_and_negative_offsets() {
        let sample = "\
Monitors: 2
 0: +*DP-1 2560/597x1440/336+0+0  DP-1
 1: +HDMI-A-1 1920/527x1080/296+-1920+180  HDMI-A-1
";
        let mons = parse_xrandr_monitors(sample);
        assert_eq!(mons.len(), 2);
        assert_eq!(mons[0].name, "DP-1");
        assert!(mons[0].primary);
        assert_eq!((mons[0].x, mons[0].y, mons[0].width, mons[0].height), (0, 0, 2560, 1440));
        assert_eq!(mons[1].name, "HDMI-A-1");
        assert!(!mons[1].primary);
        assert_eq!(
            (mons[1].x, mons[1].y, mons[1].width, mons[1].height),
            (-1920, 180, 1920, 1080)
        );
    }

    #[test]
    fn kscreen_doctor_parsing_strips_ansi_and_reads_priority() {
        let sample = "\
\x1b[01;32mOutput: 1 DP-2\x1b[0m
\tenabled
\tconnected
\tpriority 10
\tModes:  1:2560x1440@144*! 2:1920x1080@60
\tGeometry: 1920,0 2048x1152
\tScale: 1.25
Output: 2 HDMI-1
\tenabled
\tconnected
\tpriority 1
\tGeometry: 0,0 1920x1080
\tScale: 1
Output: 3 DP-3
\tdisabled
\tconnected
\tpriority 3
\tGeometry: 0,0 1920x1080
\tScale: 1
Output: 4 DP-4
\tenabled
\tdisconnected
\tGeometry: 0,0 1920x1080
\tScale: 1
";
        let mons = parse_kscreen_monitors(sample);
        assert_eq!(mons.len(), 2);
        assert_eq!(mons[0].name, "DP-2");
        // priority 10 must NOT match priority 1!
        assert!(!mons[0].primary);
        assert_eq!(
            (mons[0].x, mons[0].y, mons[0].width, mons[0].height),
            (1920, 0, 2560, 1440)
        );
        assert!((mons[0].scale - 1.25).abs() < 0.01);
        assert_eq!(mons[1].name, "HDMI-1");
        assert!(mons[1].primary);
        assert_eq!(
            (mons[1].x, mons[1].y, mons[1].width, mons[1].height),
            (0, 0, 1920, 1080)
        );
    }

    #[test]
    fn hyprctl_monitor_parsing_handles_json() {
        let sample = r#"[
            {"id": 0, "name": "DP-1", "x": 0, "y": 0, "width": 3440, "height": 1440, "scale": 1.0, "focused": true},
            {"id": 1, "name": "HDMI-A-1", "x": 3440, "y": 0, "width": 1920, "height": 1080, "scale": 1.5, "focused": false}
        ]"#;
        let mons = parse_hyprctl_monitors(sample);
        assert_eq!(mons.len(), 2);
        assert_eq!(mons[0].name, "DP-1");
        assert!(mons[0].primary);
        assert_eq!(mons[0].width, 3440);
        assert_eq!(mons[1].name, "HDMI-A-1");
        assert!(!mons[1].primary);
        assert!((mons[1].scale - 1.5).abs() < 0.01);
    }

    #[test]
    fn overlay_zones_map_to_wayland_anchors_and_margins() {
        let (a, m) = zone_to_anchor_margins("mid_right", None, 2560, 1440, 320, 200);
        assert_eq!(a, Anchor::TOP | Anchor::RIGHT);
        assert_eq!(m, (576, 68, 0, 0));

        let (a, m) = zone_to_anchor_margins("top_left", None, 1920, 1080, 320, 200);
        assert_eq!(a, Anchor::TOP | Anchor::LEFT);
        assert_eq!(m, (52, 0, 0, 68));

        let (a, m) = zone_to_anchor_margins("mid_left", None, 1920, 1080, 320, 200);
        assert_eq!(a, Anchor::TOP | Anchor::LEFT);
        assert_eq!(m, (367, 0, 0, 68));

        let (a, m) = zone_to_anchor_margins("bot_right", None, 1920, 1080, 320, 200);
        assert_eq!(a, Anchor::BOTTOM | Anchor::RIGHT);
        assert_eq!(m, (0, 68, 56, 0));

        let (a, m) = zone_to_anchor_margins("uw_left", None, 3440, 1440, 320, 200);
        assert_eq!(a, Anchor::LEFT);
        assert_eq!(m, (0, 0, 0, 76));

        let (a, m) = zone_to_anchor_margins("uw_right", None, 3440, 1440, 320, 200);
        assert_eq!(a, Anchor::RIGHT);
        assert_eq!(m, (0, 76, 0, 0));

        let (a, m) = zone_to_anchor_margins("custom", Some((5000, -20)), 1920, 1080, 320, 200);
        assert_eq!(a, Anchor::TOP | Anchor::LEFT);
        assert_eq!(m, (0, 0, 0, 1600));
    }

    #[test]
    fn premul_alpha_scaling_preserves_premultiplication() {
        let src = [100u8, 150, 200, 200, 50, 50, 50, 255];
        let mut dst = [0u8; 8];
        scale_premul_bgra(&src, &mut dst, 128);
        assert_eq!(dst[0], 50);
        assert_eq!(dst[3], 100);
        assert!(dst[0] <= dst[3] && dst[1] <= dst[3] && dst[2] <= dst[3]);

        scale_premul_bgra(&src, &mut dst, 255);
        assert_eq!(dst, src);

        scale_premul_bgra(&src, &mut dst, 0);
        assert_eq!(dst, [0u8; 8]);
    }

    #[test]
    fn gamescope_detection_checks_env_and_desktop() {
        assert!(!is_gamescope_from_env(None, Some("KDE")));
        assert!(is_gamescope_from_env(Some("gamescope-0"), Some("KDE")));
        assert!(is_gamescope_from_env(None, Some("gamescope")));
        assert!(!is_gamescope_from_env(Some("  "), Some("Hyprland")));
    }

    #[test]
    fn safe_url_validation_blocks_non_http_and_controls() {
        assert!(is_safe_http_url("https://sccargodeck.com/app"));
        assert!(is_safe_http_url("http://127.0.0.1:29430/"));
        assert!(!is_safe_http_url("file:///etc/passwd"));
        assert!(!is_safe_http_url("javascript:alert(1)"));
        assert!(!is_safe_http_url("https://sccargodeck.com\n--evil"));
        assert!(!is_safe_http_url(""));
    }

    #[test]
    fn file_uri_percent_decoding_handles_spaces_and_utf8() {
        let p = percent_decode_file_uri("file:///home/user/Bilder/Bildschirm%20%C3%96.png")
            .expect("valid uri");
        assert_eq!(p, PathBuf::from("/home/user/Bilder/Bildschirm Ö.png"));
        assert!(percent_decode_file_uri("https://example.com/a.png").is_none());
    }

    #[test]
    fn star_citizen_window_matcher_rejects_browsers_and_launcher() {
        assert!(is_star_citizen_window("starcitizen.exe", "Star Citizen"));
        assert!(is_star_citizen_window("steam_app_0", "Star Citizen LIVE"));
        assert!(!is_star_citizen_window("firefox", "Star Citizen - Cargo Deck"));
        assert!(!is_star_citizen_window("rsilauncher.exe", "RSI Launcher"));
        assert!(!is_star_citizen_window("cargodeck-scanner", "SC CargoDeck Capture"));
    }

    #[test]
    fn tray_icon_png_decodes_to_256x256_argb32() {
        let icons = decode_tray_icon_pixmap();
        assert_eq!(icons.len(), 1);
        assert_eq!(icons[0].width, 256);
        assert_eq!(icons[0].height, 256);
        assert_eq!(icons[0].data.len(), 256 * 256 * 4);
    }

    #[test]
    fn single_instance_flock_and_ipc_roundtrip_in_temp_dir() {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cd-platform-linux-test-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let lock_path = dir.join(".instance.lock");
        let sock_dir = dir.join("sockdir");
        let sock_path = sock_dir.join("test.sock");
        let (tx, rx) = mpsc::channel();

        let guard = acquire_single_instance_at(
            lock_path.clone(),
            sock_path.clone(),
            true,
            false,
            tx.clone(),
        )
        .expect("first instance acquires lock");

        // Private socket directory must be 0o700 and socket must be 0o600.
        let dir_mode = fs::symlink_metadata(&sock_dir)
            .expect("sock dir exists")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        let mode = fs::metadata(&sock_path)
            .expect("sock exists")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);

        // Second instance must fail immediately when restart_wait is false AND send IPC "show".
        let second =
            acquire_single_instance_at(lock_path.clone(), sock_path.clone(), true, false, tx);
        assert!(second.is_err());
        let show_ev = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("second instance must send IPC show to first instance");
        assert_eq!(show_ev, PlatformEvent::IpcShow);

        let commands = [
            ("show", PlatformEvent::IpcShow),
            ("scan", PlatformEvent::IpcScan),
            ("pin", PlatformEvent::IpcPin),
            ("compact", PlatformEvent::IpcCompact),
            ("overlay", PlatformEvent::IpcToggleOverlay),
            ("overlay-lock", PlatformEvent::IpcToggleLock),
            ("overlay-zen", PlatformEvent::IpcToggleZen),
        ];
        for (cmd, expected) in commands {
            send_ipc_command_at(&sock_path, cmd).expect("send ipc command");
            let got = rx
                .recv_timeout(Duration::from_secs(2))
                .expect("receive ipc event");
            assert_eq!(got, expected);
        }

        drop(guard);
        assert!(!sock_path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ipc_socket_spec_uses_xdg_or_private_tmp_subdir() {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!(
            "cd-sock-spec-test-{}-{seq}",
            std::process::id()
        ));
        let fake_xdg = base.join("xdg-run");
        let fake_tmp = base.join("tmp-root");
        let _ = fs::create_dir_all(&fake_xdg);
        let _ = fs::create_dir_all(&fake_tmp);

        // With XDG_RUNTIME_DIR set, keep v1.14.1 flat filename for CLI compatibility.
        let xdg_spec = ipc_socket_spec_for(fake_xdg.to_str(), &fake_tmp, 1000);
        assert_eq!(xdg_spec.path, fake_xdg.join("cargodeck-scanner-1000.sock"));
        assert!(!xdg_spec.require_private_parent);

        // Without XDG_RUNTIME_DIR (or when pointing at /tmp), confine to 0700 per-user subdir.
        let unset_spec = ipc_socket_spec_for(None, &fake_tmp, 1000);
        assert_eq!(
            unset_spec.path,
            fake_tmp
                .join("cargodeck-scanner-1000")
                .join("cargodeck-scanner-1000.sock")
        );
        assert!(unset_spec.require_private_parent);

        let same_tmp_spec = ipc_socket_spec_for(fake_tmp.to_str(), &fake_tmp, 1000);
        assert_eq!(same_tmp_spec, unset_spec);

        let missing_spec = ipc_socket_spec_for(Some("/nonexistent-cd-xdg-dir"), &fake_tmp, 1000);
        assert_eq!(missing_spec, unset_spec);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn ensure_private_user_dir_enforces_0700_and_rejects_symlinks_and_wrong_uid() {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!(
            "cd-priv-dir-test-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&base);
        let uid = current_euid();

        // Newly created dir gets 0o700 atomically.
        let fresh = base.join("fresh");
        ensure_private_user_dir(&fresh, uid).expect("create private dir");
        assert_eq!(
            fs::symlink_metadata(&fresh).unwrap().permissions().mode() & 0o777,
            0o700
        );

        // Existing overly permissive dir owned by us is tightened to 0o700.
        let loose = base.join("loose");
        fs::create_dir(&loose).unwrap();
        fs::set_permissions(&loose, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(verify_private_user_dir(&loose, uid).is_err());
        ensure_private_user_dir(&loose, uid).expect("tighten dir to 0700");
        assert!(verify_private_user_dir(&loose, uid).is_ok());

        // Wrong expected UID must be rejected.
        assert!(ensure_private_user_dir(&fresh, uid.wrapping_add(1)).is_err());

        // Symlinked directory must be rejected to prevent /tmp symlink hijacking.
        let target = base.join("real-target");
        fs::create_dir(&target).unwrap();
        let link = base.join("evil-link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(ensure_private_user_dir(&link, uid).is_err());
        assert!(verify_private_user_dir(&link, uid).is_err());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn wayland_drag_throttles_stale_deltas_clamps_and_emits_only_on_release() {
        let mon = (0, 0, 1920, 1080);
        let win = (300, 200);
        let t0 = Instant::now();
        let mut origin = (100, 100);
        let mut drag = WaylandDragState::default();

        // Click with <3px hand jitter must NOT start drag and must emit Click on release.
        drag.on_press((50.0, 50.0), origin);
        assert_eq!(drag.on_motion((52.0, 51.0), &mut origin, win, mon, t0), None);
        assert_eq!(drag.on_release(&mut origin), DragReleaseOutcome::Click);
        assert_eq!(origin, (100, 100));

        // Real drag: first motion commits +10/+5, stale queued motion before frame ack is ignored.
        drag.on_press((50.0, 50.0), origin);
        let m1 = drag.on_motion((60.0, 55.0), &mut origin, win, mon, t0);
        assert_eq!(m1, Some((110, 105)));
        // Before frame ack, `origin` has not been mutated by stale queued deltas.
        assert_eq!(origin, (100, 100));
        assert_eq!(
            drag.on_motion((62.0, 56.0), &mut origin, win, mon, t0 + Duration::from_millis(2)),
            None
        );
        assert_eq!(origin, (100, 100));

        // Compositor acks commit: origin advances cleanly to (110, 105).
        assert!(drag.on_commit_acked(&mut origin));
        assert_eq!(origin, (110, 105));

        // Next motion relative to new surface pos (110, 105) advances cleanly to (125, 115).
        let m2 = drag.on_motion((65.0, 60.0), &mut origin, win, mon, t0 + Duration::from_millis(16));
        assert_eq!(m2, Some((125, 115)));
        assert!(drag.on_commit_acked(&mut origin));
        assert_eq!(origin, (125, 115));

        // Dragging past output bounds clamps cleanly to (1920 - 300, 1080 - 200).
        let m3 = drag.on_motion((5000.0, 5000.0), &mut origin, win, mon, t0 + Duration::from_millis(32));
        assert_eq!(m3, Some((1620, 880)));

        // Release adopts the pending committed origin and emits Moved ONCE.
        assert_eq!(drag.on_release(&mut origin), DragReleaseOutcome::Moved(1620, 880));
        assert_eq!(origin, (1620, 880));

        // Dragging away and back within 2px of start emits DragNoOp (no spurious Click or Moved).
        drag.on_press((50.0, 50.0), origin);
        assert_eq!(drag.on_motion((40.0, 50.0), &mut origin, win, mon, t0), Some((1610, 880)));
        assert!(drag.on_commit_acked(&mut origin));
        assert_eq!(
            drag.on_motion((59.0, 50.0), &mut origin, win, mon, t0 + Duration::from_millis(16)),
            Some((1619, 880))
        );
        assert_eq!(drag.on_release(&mut origin), DragReleaseOutcome::DragNoOp);
    }

    #[test]
    fn x11_drag_clamps_to_workarea_and_emits_only_on_release() {
        let mon = (-1920, 0, 1920, 1080);
        let workarea = (-1920, 32, 3840, 1008);
        let bounds = intersect_bounds(mon, workarea).expect("overlapping workarea");
        assert_eq!(bounds, (-1920, 32, 1920, 1008));

        let win = (320, 200);
        let mut origin = (-1800, 200);
        let mut drag = X11DragState::default();

        // <3px movement stays Click.
        drag.on_press((-1700, 250), origin, bounds);
        assert_eq!(drag.on_motion((-1698, 251), &mut origin, win), None);
        assert_eq!(drag.on_release(origin), DragReleaseOutcome::Click);

        // Drag far negative clamps to (bounds.x, bounds.y).
        drag.on_press((-1700, 250), origin, bounds);
        assert_eq!(
            drag.on_motion((-2500, -500), &mut origin, win),
            Some((-1920, 32))
        );
        // Drag far positive clamps to (bounds.x + bounds.w - win.w, bounds.y + bounds.h - win.h).
        assert_eq!(
            drag.on_motion((1000, 2000), &mut origin, win),
            Some((-320, 840))
        );
        assert_eq!(drag.on_release(origin), DragReleaseOutcome::Moved(-320, 840));

        // Dragging away and back within 2px emits DragNoOp.
        drag.on_press((-200, 900), origin, bounds);
        assert_eq!(drag.on_motion((-220, 900), &mut origin, win), Some((-340, 840)));
        assert_eq!(drag.on_motion((-201, 900), &mut origin, win), Some((-321, 840)));
        assert_eq!(drag.on_release(origin), DragReleaseOutcome::DragNoOp);
    }

    #[test]
    fn peek_watchdog_single_thread_handles_autorepeat_debounce_and_timeout() {
        let cfg = Config::default();
        let shared = Arc::new(Mutex::new(HotkeyShared::new(&cfg)));
        let peek_timer: PeekTimer = Arc::new((Mutex::new(PeekTimerState::default()), Condvar::new()));
        let (tx, rx) = mpsc::channel();

        let wd = {
            let s = Arc::clone(&shared);
            let t = Arc::clone(&peek_timer);
            let e = tx.clone();
            thread::spawn(move || run_peek_watchdog_thread(s, t, e))
        };

        // Simulate 30 rapid X11 auto-repeat press/release cycles faster than debounce window.
        for _ in 0..30 {
            trigger_peek_on_with_timeout(&shared, &peek_timer, &tx, Duration::from_secs(5));
            schedule_peek_off_with_timeout(&shared, &peek_timer, Duration::from_millis(80));
            thread::sleep(Duration::from_millis(5));
        }
        // Only one HotkeyPeek(true) should have fired and NO HotkeyPeek(false) yet.
        assert_eq!(
            rx.recv_timeout(Duration::from_millis(50)).ok(),
            Some(PlatformEvent::HotkeyPeek(true))
        );
        assert!(rx.try_recv().is_err());

        // After stopping auto-repeat, debounce expires and fires HotkeyPeek(false) once.
        assert_eq!(
            rx.recv_timeout(Duration::from_millis(500)).ok(),
            Some(PlatformEvent::HotkeyPeek(false))
        );

        // Stuck-key watchdog fires HotkeyPeek(false) even when no release arrives.
        trigger_peek_on_with_timeout(&shared, &peek_timer, &tx, Duration::from_millis(60));
        assert_eq!(
            rx.recv_timeout(Duration::from_millis(50)).ok(),
            Some(PlatformEvent::HotkeyPeek(true))
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_millis(500)).ok(),
            Some(PlatformEvent::HotkeyPeek(false))
        );

        // Clean shutdown wakes condvar immediately and joins without hanging.
        if let Ok(mut st) = peek_timer.0.lock() {
            st.stop = true;
        }
        peek_timer.1.notify_all();
        wd.join().expect("watchdog thread joins cleanly");
    }

    #[test]
    fn x11_record_disable_slot_prevents_stop_race() {
        let stop = AtomicBool::new(true);
        let slot = Mutex::new(None);
        let mut called = false;
        let res = arm_x11_disable_slot(&stop, &slot, 42, || {
            called = true;
            Some("cookie")
        });
        assert!(res.is_none());
        assert!(!called);
        assert_eq!(*slot.lock().unwrap(), None);

        stop.store(false, Ordering::SeqCst);
        let res = arm_x11_disable_slot(&stop, &slot, 42, || {
            called = true;
            Some("cookie")
        });
        assert_eq!(res, Some("cookie"));
        assert!(called);
        assert_eq!(*slot.lock().unwrap(), Some(42));
    }

    #[test]
    fn autostart_atomic_write_and_remove_in_temp_dir() {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cd-autostart-test-{}-{seq}",
            std::process::id()
        ));
        let path = dir.join("cargodeck-scanner.desktop");
        set_autostart_at(&path, true).expect("write autostart");
        let raw = fs::read_to_string(&path).expect("read desktop entry");
        assert!(raw.contains("[Desktop Entry]"));
        assert!(raw.contains("--minimized"));
        let expected_bin = resolve_autostart_exec(
            home_dir().join(".local").join("bin").join("cargodeck-scanner"),
            std::env::var_os("APPIMAGE").map(PathBuf::from),
            std::env::current_exe(),
        );
        let expected = escape_desktop_exec_arg(&expected_bin.to_string_lossy()).expect("escape");
        assert!(raw.contains(&format!("Exec=\"{expected}\" --minimized")));
        let mode = fs::metadata(&path).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o644);

        set_autostart_at(&path, false).expect("remove autostart");
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn autostart_prefers_local_bin_and_appimage_over_ephemeral_current_exe() {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!(
            "cd-autostart-resolve-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&base);
        let local_bin = base.join("cargodeck-scanner");
        let appimage = base.join("CargoDeck.AppImage");
        let ephemeral_exe = PathBuf::from("/tmp/.mount_CargoD12345/usr/bin/cargodeck-capture");

        // When neither ~/.local/bin/cargodeck-scanner nor $APPIMAGE exists, use current_exe.
        assert_eq!(
            resolve_autostart_exec(
                local_bin.clone(),
                Some(appimage.clone()),
                Ok(ephemeral_exe.clone()),
            ),
            ephemeral_exe
        );

        // When $APPIMAGE exists as a file, prefer it over ephemeral /tmp/.mount_* current_exe.
        fs::write(&appimage, b"appimage").unwrap();
        assert_eq!(
            resolve_autostart_exec(
                local_bin.clone(),
                Some(appimage.clone()),
                Ok(ephemeral_exe.clone()),
            ),
            appimage
        );

        // When ~/.local/bin/cargodeck-scanner exists as a file, prefer it over both.
        fs::write(&local_bin, b"launcher").unwrap();
        assert_eq!(
            resolve_autostart_exec(
                local_bin.clone(),
                Some(appimage.clone()),
                Ok(ephemeral_exe.clone()),
            ),
            local_bin
        );

        // When current_exe errors, fall back to local_bin.
        let err = Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no exe"));
        assert_eq!(
            resolve_autostart_exec(base.join("missing"), None, err),
            base.join("missing")
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn wayland_hidpi_geometry_padded_copy_and_configure_gate() {
        // 100%, 200%, 150% odd-height, 125% odd-width/height, and <=0 scale clamp.
        assert_eq!(wayland_surface_geometry(388, 240, 1), (1, 388, 240, 388, 240));
        assert_eq!(wayland_surface_geometry(388, 240, 0), (1, 388, 240, 388, 240));
        assert_eq!(wayland_surface_geometry(388, 240, -2), (1, 388, 240, 388, 240));
        assert_eq!(wayland_surface_geometry(776, 480, 2), (2, 388, 240, 776, 480));
        assert_eq!(wayland_surface_geometry(582, 361, 2), (2, 291, 181, 582, 362));
        assert_eq!(wayland_surface_geometry(485, 301, 2), (2, 243, 151, 486, 302));
        assert_eq!(wayland_surface_geometry(1164, 720, 3), (3, 388, 240, 1164, 720));

        // Padded row copy preserves row stride without skew and keeps padding pixels transparent.
        let src = [
            10u8, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, // row 0 (3 px)
            11, 21, 31, 255, 41, 51, 61, 255, 71, 81, 91, 255, // row 1 (3 px)
            12, 22, 32, 255, 42, 52, 62, 255, 72, 82, 92, 255, // row 2 (3 px)
        ];
        let mut dst = vec![0xFFu8; 4 * 4 * 4];
        copy_premul_bgra_padded(&src, 3, 3, &mut dst, 4, 4, 255);
        // Row 0 pixels 0..3 match, col 3 is transparent padding.
        assert_eq!(&dst[0..12], &src[0..12]);
        assert_eq!(&dst[12..16], &[0, 0, 0, 0]);
        // Row 1 starts cleanly at byte 16 (not byte 12).
        assert_eq!(&dst[16..28], &src[12..24]);
        assert_eq!(&dst[28..32], &[0, 0, 0, 0]);
        // Bottom padding row (row 3) is completely transparent.
        assert!(dst[48..64].iter().all(|&b| b == 0));

        // Configure gating: initial configure always commits; stale pre-resize configure is skipped;
        // matching resize configure and explicit compositor clamps commit.
        assert!(should_commit_on_configure(false, None, Some((388, 240)), (388, 240)));
        assert!(should_commit_on_configure(false, None, Some((388, 240)), (0, 0)));
        assert!(!should_commit_on_configure(
            true,
            Some((388, 240)),
            Some((388, 500)),
            (388, 240)
        ));
        assert!(should_commit_on_configure(
            true,
            Some((388, 240)),
            Some((388, 500)),
            (388, 500)
        ));
        assert!(should_commit_on_configure(
            true,
            Some((388, 240)),
            Some((388, 900)),
            (388, 600)
        ));
    }

    #[test]
    fn portal_bindings_ignore_lang_change_so_portal_never_rebinds() {
        let cfg_de = Config {
            lang: "de".to_string(),
            ..Config::default()
        };
        let cfg_en = Config {
            lang: "en".to_string(),
            ..cfg_de.clone()
        };
        let cfg_fr = Config {
            lang: "fr".to_string(),
            ..cfg_de.clone()
        };

        let b_de = HotkeyBindings::from_cfg(&cfg_de);
        let b_en = HotkeyBindings::from_cfg(&cfg_en);
        let b_fr = HotkeyBindings::from_cfg(&cfg_fr);
        assert_eq!(b_de, b_en);
        assert_eq!(b_de, b_fr);

        let cfg_changed = Config {
            ovl_key: "<ctrl>+ä".to_string(),
            ..cfg_en.clone()
        };
        assert_ne!(b_en, HotkeyBindings::from_cfg(&cfg_changed));
    }

    #[test]
    fn x11_dispatch_does_not_swallow_ctrl_ae_with_unused_auto_key() {
        let mut cfg = Config {
            auto_key: "<ctrl>+ä".to_string(),
            ovl_key: "<ctrl>+ä".to_string(),
            ..Config::default()
        };
        let bindings = HotkeyBindings::from_cfg(&cfg);
        let shared = Arc::new(Mutex::new(HotkeyShared::new(&cfg)));
        let peek_timer: PeekTimer = Arc::new((Mutex::new(PeekTimerState::default()), Condvar::new()));
        let (tx, rx) = mpsc::channel();
        let ctrl = ModFlags {
            ctrl: true,
            ..Default::default()
        };

        // Even while running == false, Ctrl+Ä must fire Overlay (never swallowed by auto_key).
        dispatch_x11_keypress(&bindings, "ä", ctrl, &shared, &peek_timer, &tx);
        assert_eq!(rx.try_recv().ok(), Some(PlatformEvent::HotkeyToggleOverlay));

        // Same check when Lock is rebound to Ctrl+Ä.
        cfg.ovl_key = "<ctrl>+<alt>+o".to_string();
        cfg.lock_key = "<ctrl>+ä".to_string();
        let bindings_lock = HotkeyBindings::from_cfg(&cfg);
        dispatch_x11_keypress(&bindings_lock, "ä", ctrl, &shared, &peek_timer, &tx);
        assert_eq!(rx.try_recv().ok(), Some(PlatformEvent::HotkeyToggleLock));
    }

    #[test]
    fn shortcut_settings_cmds_include_gnome_fallback_after_kde() {
        assert_eq!(
            SHORTCUT_SETTINGS_CMDS,
            &[
                &["kcmshell6", "kcm_keys"][..],
                &["systemsettings", "kcm_keys"][..],
                &["kcmshell5", "kcm_keys"][..],
                &["gnome-control-center", "keyboard"][..],
            ]
        );
    }

    #[test]
    fn dialog_helpers_sanitize_title_resolve_start_dir_and_parse_output() {
        assert_eq!(sanitize_dialog_title("Pick\nGame.log\r\0"), "PickGame.log");
        assert_eq!(sanitize_dialog_title("   "), "Select Folder");

        assert_eq!(
            parse_dialog_output(true, b"/home/pilot/StarCitizen/LIVE\n"),
            Some("/home/pilot/StarCitizen/LIVE".to_string())
        );
        assert_eq!(parse_dialog_output(false, b"/home/pilot/StarCitizen/LIVE\n"), None);
        assert_eq!(parse_dialog_output(true, b"  \n"), None);

        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cd-dialog-dir-test-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let log_file = dir.join("Game.log");
        let _ = fs::write(&log_file, "test");
        let fb = PathBuf::from("/tmp");

        assert_eq!(resolve_dialog_start_dir(dir.to_str(), &fb), dir);
        assert_eq!(resolve_dialog_start_dir(log_file.to_str(), &fb), dir);
        assert_eq!(resolve_dialog_start_dir(Some("/nonexistent/path/xyz"), &fb), fb);
        assert_eq!(resolve_dialog_start_dir(None, &fb), fb);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn black_frame_and_single_monitor_crop_guard() {
        let black = RgbImage::new(320, 200);
        assert!(max_luma_thumb(&black) < 8);

        let mut bright = RgbImage::new(1920, 1080);
        for p in bright.pixels_mut() {
            *p = image::Rgb([180, 180, 180]);
        }
        assert!(max_luma_thumb(&bright) >= 150);

        let mons = vec![
            MonitorInfo {
                id: "DP-1".into(),
                name: "DP-1".into(),
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
                ..Default::default()
            },
            MonitorInfo {
                id: "HDMI-1".into(),
                name: "HDMI-1".into(),
                x: 1920,
                y: 0,
                width: 1920,
                height: 1080,
                primary: false,
                ..Default::default()
            },
        ];
        // A 1920x1080 single-monitor capture on a 3840x1080 desktop must NOT be cropped again.
        assert!(crop_image_to_monitor(&bright, &mons[0], &mons).is_none());

        // A full 3840x1080 dual-monitor capture crops cleanly to the selected monitor.
        let dual = RgbImage::new(3840, 1080);
        let cropped = crop_image_to_monitor(&dual, &mons[1], &mons).expect("crop dual monitor");
        assert_eq!((cropped.width(), cropped.height()), (1920, 1080));
    }

    #[test]
    fn kscreen_doctor_is_gated_strictly_on_non_empty_wayland_display() {
        assert!(!should_query_kscreen(None));
        assert!(!should_query_kscreen(Some("")));
        assert!(!should_query_kscreen(Some("   ")));
        assert!(should_query_kscreen(Some("wayland-0")));
    }

    #[test]
    fn xkb_layout_parsers_extract_primary_layout_cleanly() {
        let setxkb_de = "rules:      evdev\nmodel:      pc105\nlayout:     de,us\nvariant:    nodeadkeys,\n";
        assert_eq!(parse_setxkbmap_layout(setxkb_de).as_deref(), Some("de"));

        let setxkb_fr = "layout: fr(oss)\n";
        assert_eq!(parse_setxkbmap_layout(setxkb_fr).as_deref(), Some("fr"));

        let localectl_x11 = "   System Locale: LANG=de_DE.UTF-8\n       VC Keymap: us\n      X11 Layout: de,us\n";
        assert_eq!(parse_localectl_layout(localectl_x11).as_deref(), Some("de"));

        let localectl_vc = "       VC Keymap: fr-latin9\n      X11 Layout: (unset)\n";
        assert_eq!(parse_localectl_layout(localectl_vc).as_deref(), Some("fr"));

        assert_eq!(normalize_xkb_layout("  (unset) "), None);
        assert_eq!(normalize_xkb_layout(""), None);
    }

    #[test]
    fn oem_key_resolver_maps_de_fr_and_us_layouts_accurately() {
        // German QWERTZ
        assert_eq!(resolve_oem_key_for_layout(";", "de"), Some("ö"));
        assert_eq!(resolve_oem_key_for_layout("'", "de"), Some("ä"));
        assert_eq!(resolve_oem_key_for_layout("[", "de"), Some("ü"));
        assert_eq!(resolve_oem_key_for_layout("-", "de"), Some("ß"));
        assert_eq!(resolve_oem_key_for_layout("]", "de"), Some("+"));
        assert_eq!(resolve_oem_key_for_layout("\\", "de"), Some("#"));
        assert_eq!(resolve_oem_key_for_layout("/", "de"), Some("-"));
        assert_eq!(resolve_oem_key_for_layout("=", "de"), Some("´"));
        assert_eq!(resolve_oem_key_for_layout("`", "de"), Some("^"));
        assert_eq!(resolve_oem_key_for_layout(",", "de"), Some(","));
        assert_eq!(resolve_oem_key_for_layout(".", "de"), Some("."));

        // French AZERTY
        assert_eq!(resolve_oem_key_for_layout(";", "fr"), Some("m"));
        assert_eq!(resolve_oem_key_for_layout("'", "fr"), Some("ù"));
        assert_eq!(resolve_oem_key_for_layout("[", "fr"), Some("^"));
        assert_eq!(resolve_oem_key_for_layout("]", "fr"), Some("$"));
        assert_eq!(resolve_oem_key_for_layout("-", "fr"), Some(")"));
        assert_eq!(resolve_oem_key_for_layout("=", "fr"), Some("="));
        assert_eq!(resolve_oem_key_for_layout("\\", "fr"), Some("*"));
        assert_eq!(resolve_oem_key_for_layout("`", "fr"), Some("²"));
        assert_eq!(resolve_oem_key_for_layout(",", "fr"), Some(";"));
        assert_eq!(resolve_oem_key_for_layout(".", "fr"), Some(":"));
        assert_eq!(resolve_oem_key_for_layout("/", "fr"), Some("!"));

        // US / unknown layout preserves physical US token
        for tok in [";", "'", "[", "]", "-", "=", "/", "\\", "`", ",", "."] {
            assert_eq!(resolve_oem_key_for_layout(tok, "us"), Some(tok));
            assert_eq!(resolve_oem_key_for_layout(tok, "gb"), Some(tok));
        }

        // Non-OEM keys return None
        assert_eq!(resolve_oem_key_for_layout("a", "de"), None);
        assert_eq!(resolve_oem_key_for_layout("<f9>", "de"), None);
        assert_eq!(resolve_oem_key_for_layout("", "us"), None);
    }

    #[test]
    fn portal_trigger_handles_ctrl_f_strict_fkeys_and_european_oem_symbols() {
        assert_eq!(
            combo_to_portal_trigger("<ctrl>+f").as_deref(),
            Some("CTRL+f")
        );
        assert_eq!(combo_to_portal_trigger("f").as_deref(), Some("f"));
        assert_eq!(combo_to_portal_trigger("<f1>").as_deref(), Some("F1"));
        assert_eq!(combo_to_portal_trigger("<f24>").as_deref(), Some("F24"));
        assert_eq!(combo_to_portal_trigger("<f0>"), None);
        assert_eq!(combo_to_portal_trigger("<f25>"), None);
        assert_eq!(
            combo_to_portal_trigger("<ctrl>+´").as_deref(),
            Some("CTRL+acute")
        );
        assert_eq!(
            combo_to_portal_trigger("<ctrl>+¨").as_deref(),
            Some("CTRL+diaeresis")
        );
        assert_eq!(
            combo_to_portal_trigger("<ctrl>+§").as_deref(),
            Some("CTRL+section")
        );
        assert_eq!(
            combo_to_portal_trigger("<ctrl>+²").as_deref(),
            Some("CTRL+twosuperior")
        );
    }

    #[test]
    fn hotkey_parser_handles_standalone_plus_and_xkb_dead_keysyms() {
        let (m, k) = parse_hotkey_combo("+");
        assert_eq!(m.count(), 0);
        assert_eq!(k, "+");
        assert_eq!(combo_to_portal_trigger("+").as_deref(), Some("plus"));

        assert_eq!(keysym_to_key_name(0xfe50).as_deref(), Some("`"));
        assert_eq!(keysym_to_key_name(0xfe51).as_deref(), Some("´"));
        assert_eq!(keysym_to_key_name(0xfe52).as_deref(), Some("^"));
        assert_eq!(keysym_to_key_name(0xfe53).as_deref(), Some("~"));
        assert_eq!(keysym_to_key_name(0xfe57).as_deref(), Some("¨"));
    }

    #[test]
    fn x11_non_modifier_press_prunes_stale_held_mods() {
        let mut held: HashMap<String, (&'static str, Instant)> = HashMap::new();
        let now = Instant::now();
        held.insert("alt_l".to_string(), ("alt", now));
        held.insert("ctrl_l".to_string(), ("ctrl", now));

        // After Alt+Tab swallowed Alt release, X11 reports only Ctrl pressed in kp.state.
        let state = ModFlags {
            ctrl: true,
            alt: false,
            shift: false,
            cmd: false,
        };
        let eff = resolve_x11_non_modifier_press_mods(state, &mut held);
        assert_eq!(eff, state);
        assert!(held.contains_key("ctrl_l"));
        assert!(!held.contains_key("alt_l"));
    }

    #[test]
    fn kscreen_hidpi_plasma6_1440p_1080p_and_hyprland_rotated_monitors() {
        let plasma6 = "\
Output: 1 DP-1
\tenabled
\tconnected
\tpriority 1
\tModes:  1:2560x1440@144*! 2:1920x1080@60
\tGeometry: 0,0 1707x960
\tScale: 1.5
Output: 2 DP-2
\tenabled
\tconnected
\tpriority 2
\tGeometry: 1707,0 1280x720
\tScale: 2
Output: 3 HDMI-A-1
\tenabled
\tconnected
\tpriority 3
\tGeometry: 2987,0 1280x720
\tScale: 1.5
Output: 4 DP-4
\tdisabled
\tconnected
\tGeometry: 0,0 1920x1080
\tScale: 1
";
        let mons = parse_kscreen_monitors(plasma6);
        assert_eq!(mons.len(), 3);
        // 1440p @ 150% snapped to exact 2560x1440 from active mode
        assert_eq!(
            (mons[0].x, mons[0].width, mons[0].height, mons[0].work_h),
            (0, 2560, 1440, 1440)
        );
        // 1440p @ 200% (1280x720 * 2.0 = 2560x1440)
        assert_eq!(
            (mons[1].x, mons[1].width, mons[1].height, mons[1].work_h),
            (1707, 2560, 1440, 1440)
        );
        // 1080p @ 150% (1280x720 * 1.5 = 1920x1080)
        assert_eq!(
            (mons[2].x, mons[2].width, mons[2].height, mons[2].work_h),
            (2987, 1920, 1080, 1080)
        );

        // Hyprland rotated monitor (transform = 1 swaps width/height) and disabled monitor skip.
        let hypr = r#"[
            {"id": 0, "name": "DP-1", "x": 0, "y": 0, "width": 2560, "height": 1440, "scale": 1.0, "transform": 1, "focused": true},
            {"id": 1, "name": "HDMI-1", "x": 1440, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": 0, "disabled": true}
        ]"#;
        let h_mons = parse_hyprctl_monitors(hypr);
        assert_eq!(h_mons.len(), 1);
        assert_eq!((h_mons[0].width, h_mons[0].height), (1440, 2560));

        // Mixed-DPI KDE dual monitor crop works for both logical & scaled full-desktop shots,
        // while guarding both physical and logical single-monitor captures against re-cropping.
        let mixed = vec![
            MonitorInfo {
                id: "DP-1".into(),
                name: "DP-1".into(),
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
                work_x: 0,
                work_y: 0,
                work_w: 2560,
                work_h: 1440,
                scale: 1.5,
                primary: true,
            },
            MonitorInfo {
                id: "HDMI-1".into(),
                name: "HDMI-1".into(),
                x: 1707,
                y: 0,
                width: 1920,
                height: 1080,
                work_x: 1707,
                work_y: 0,
                work_w: 1920,
                work_h: 1080,
                scale: 1.0,
                primary: false,
            },
        ];
        // Logical full-desktop shot (1707 + 1920 = 3627 x 1080)
        let log_full = RgbImage::new(3627, 1080);
        let c0 = crop_image_to_monitor(&log_full, &mixed[0], &mixed).expect("crop DP-1 logical");
        assert_eq!((c0.width(), c0.height()), (1707, 960));
        let c1 = crop_image_to_monitor(&log_full, &mixed[1], &mixed).expect("crop HDMI-1 logical");
        assert_eq!((c1.width(), c1.height()), (1920, 1080));

        // Scaled 1.5x full-desktop shot (5441 x 1620)
        let phys_full = RgbImage::new(5441, 1620);
        let p0 = crop_image_to_monitor(&phys_full, &mixed[0], &mixed).expect("crop DP-1 physical");
        assert!((p0.width() as i32 - 2560).abs() <= 1);
        assert_eq!(p0.height(), 1440);

        // Single-monitor physical (2560x1440) and logical (1707x960) shots must NOT be re-cropped.
        assert!(crop_image_to_monitor(&RgbImage::new(2560, 1440), &mixed[0], &mixed).is_none());
        assert!(crop_image_to_monitor(&RgbImage::new(1707, 960), &mixed[0], &mixed).is_none());
    }

    #[test]
    fn xrandr_geom_parses_all_signed_negative_offsets() {
        assert_eq!(
            parse_xrandr_geom("2560/597x1440/336+0+0"),
            Some((2560, 1440, 0, 0))
        );
        assert_eq!(
            parse_xrandr_geom("1920/527x1080/296+-1920+180"),
            Some((1920, 1080, -1920, 180))
        );
        assert_eq!(
            parse_xrandr_geom("1920/527x1080/296-1920+0"),
            Some((1920, 1080, -1920, 0))
        );
        assert_eq!(
            parse_xrandr_geom("1920/527x1080/296+0-1080"),
            Some((1920, 1080, 0, -1080))
        );
        assert_eq!(
            parse_xrandr_geom("1920/527x1080/296-1920-1080"),
            Some((1920, 1080, -1920, -1080))
        );
        assert_eq!(
            parse_xrandr_geom("1920/527x1080/296+-1920+-1080"),
            Some((1920, 1080, -1920, -1080))
        );
        assert_eq!(parse_xrandr_geom("0x1080+0+0"), None);
    }

    #[test]
    fn x11_zpixmap_unpack_handles_24bpp_scanline_padding() {
        // 3px wide @ 24bpp = 9 bytes/row, padded to 4-byte boundary (scanline_pad=32) -> 12 bytes/row.
        let mut raw = Vec::new();
        // Row 0: BGR pixels (10,20,30), (40,50,60), (70,80,90) + 3 padding bytes
        raw.extend_from_slice(&[30, 20, 10, 60, 50, 40, 90, 80, 70, 0xAA, 0xBB, 0xCC]);
        // Row 1: BGR pixels (1,2,3), (4,5,6), (7,8,9) + 3 padding bytes
        raw.extend_from_slice(&[3, 2, 1, 6, 5, 4, 9, 8, 7, 0xDD, 0xEE, 0xFF]);

        let img = unpack_x11_zpixmap(
            &raw,
            3,
            2,
            24,
            32,
            0x00ff_0000,
            0x0000_ff00,
            0x0000_00ff,
        )
        .expect("unpack 24bpp padded zpixmap");
        assert_eq!(img.get_pixel(0, 0), &image::Rgb([10, 20, 30]));
        assert_eq!(img.get_pixel(2, 0), &image::Rgb([70, 80, 90]));
        // Row 1 must start after the 3 padding bytes (zero horizontal skew).
        assert_eq!(img.get_pixel(0, 1), &image::Rgb([1, 2, 3]));
        assert_eq!(img.get_pixel(2, 1), &image::Rgb([7, 8, 9]));
    }

    #[test]
    fn wayland_drag_leave_emits_moved_and_xwayland_cursor_normalizes_hidpi() {
        let mon = (0, 0, 1920, 1080);
        let win = (300, 200);
        let t0 = Instant::now();
        let mut origin = (100, 100);
        let mut drag = WaylandDragState::default();

        drag.on_press((50.0, 50.0), origin);
        assert_eq!(
            drag.on_motion((80.0, 90.0), &mut origin, win, mon, t0),
            Some((130, 140))
        );
        assert_eq!(drag.on_leave(&mut origin), DragReleaseOutcome::Moved(130, 140));
        assert_eq!(origin, (130, 140));
        assert!(!drag.pressing);

        // KDE 1440p @ 150%: Wayland logical 1707x960 vs XWayland root 2560x1440.
        assert_eq!(
            normalize_xwayland_cursor(1280, 720, (2560, 1440), Some((0, 0, 1707, 960))),
            (854, 480)
        );
        // KDE 1440p @ 200%: Wayland logical 1280x720 vs XWayland root 2560x1440.
        assert_eq!(
            normalize_xwayland_cursor(2000, 1000, (2560, 1440), Some((0, 0, 1280, 720))),
            (1000, 500)
        );
        // 100% scale: unchanged.
        assert_eq!(
            normalize_xwayland_cursor(1280, 720, (2560, 1440), Some((0, 0, 2560, 1440))),
            (1280, 720)
        );
    }

    #[test]
    fn custom_zone_monitor_picker_ipc_aliases_tray_icon_and_shortcut_priority() {
        let mons = vec![
            MonitorInfo {
                id: "DP-1".into(),
                name: "DP-1".into(),
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
                work_x: 0,
                work_y: 0,
                work_w: 2560,
                work_h: 1440,
                scale: 1.0,
                primary: true,
            },
            MonitorInfo {
                id: "HDMI-1".into(),
                name: "HDMI-1".into(),
                x: 2560,
                y: 0,
                width: 1920,
                height: 1080,
                work_x: 2560,
                work_y: 0,
                work_w: 1920,
                work_h: 1080,
                scale: 1.0,
                primary: false,
            },
        ];
        // Custom coordinates on Monitor 2 must pick HDMI-1 (not snap back to DP-1).
        let picked = pick_monitor_info(&mons, "auto", "custom", Some((2600, 120)));
        assert_eq!(picked.name, "HDMI-1");

        // Short & long IPC aliases for lock and zen.
        assert_eq!(parse_ipc_command("lock"), Some(PlatformEvent::IpcToggleLock));
        assert_eq!(
            parse_ipc_command("overlay-lock"),
            Some(PlatformEvent::IpcToggleLock)
        );
        assert_eq!(parse_ipc_command("zen"), Some(PlatformEvent::IpcToggleZen));
        assert_eq!(
            parse_ipc_command("overlay-zen"),
            Some(PlatformEvent::IpcToggleZen)
        );

        // Tray icon_name must be empty so Waybar/SwayNC render embedded icon_pixmap.
        let (tx, _rx) = mpsc::channel();
        let tray = CargoDeckTray {
            state: TrayState::default(),
            tx,
        };
        assert!(ksni::Tray::icon_name(&tray).is_empty());
        assert!(ksni::Tray::tool_tip(&tray).icon_name.is_empty());

        // ShortcutsChanged label extraction prioritizes ["scan", "overlay", "lock", "peek"].
        let mut m_peek = HashMap::new();
        m_peek.insert(
            "trigger_description".to_string(),
            OwnedValue::from(zbus::zvariant::Str::from("F8")),
        );
        let mut m_scan = HashMap::new();
        m_scan.insert(
            "trigger_description".to_string(),
            OwnedValue::from(zbus::zvariant::Str::from("Ctrl+Ö")),
        );
        let list = vec![
            ("peek".to_string(), m_peek),
            ("scan".to_string(), m_scan),
        ];
        assert_eq!(extract_bound_label_from_list(&list), "Ctrl+Ö");
    }

    #[test]
    fn x11_xkb_group_shifted_keypad_azerty_and_peek_release_candidates() {
        // Table with per_kc = 4 (group 0 col 0/1, group 1 col 2/3):
        // kc 10: group 0 = (';', ':'), group 1 = ('ö', 'Ö')
        // kc 11: group 0 = ('&', '1'), group 1 = (0, 0)  [AZERTY digit 1]
        // kc 12: group 0 = (XK_KP_End 0xff9c, XK_KP_1 0xffb1), group 1 = (0, 0)
        // kc 13: group 0 = ('=', '+'), group 1 = (0, 0)
        let syms: Vec<u32> = vec![
            0x003b, 0x003a, 0x00f6, 0x00d6, // kc 10
            0x0026, 0x0031, 0, 0, // kc 11
            0xff9c, 0xffb1, 0, 0, // kc 12
            0x003d, 0x002b, 0, 0, // kc 13
        ];

        // Group 0 vs Group 1 (bit 13 = 1 << 13 = 0x2000).
        assert_eq!(
            x11_candidate_key_names(10, 4, &syms, 10, KeyButMask::from(0u16)),
            vec![";"]
        );
        assert_eq!(
            x11_candidate_key_names(10, 4, &syms, 10, KeyButMask::from(1u16 << 13)),
            vec!["ö"]
        );
        // Group 2 empty falls back cleanly to group 0.
        assert_eq!(
            x11_candidate_key_names(10, 4, &syms, 10, KeyButMask::from(2u16 << 13)),
            vec![";"]
        );

        // AZERTY without Shift returns col 0 '&' and fallback col 1 ASCII digit '1'.
        assert_eq!(
            x11_candidate_key_names(10, 4, &syms, 11, KeyButMask::from(0u16)),
            vec!["&", "1"]
        );

        // Keypad key with NumLock (MOD2) resolves shifted XK_KP_1 -> "1".
        assert_eq!(
            x11_candidate_key_names(10, 4, &syms, 12, KeyButMask::MOD2),
            vec!["1"]
        );

        // Shift + '=' resolves shifted '+' first, then '=' fallback.
        assert_eq!(
            x11_candidate_key_names(10, 4, &syms, 13, KeyButMask::SHIFT),
            vec!["+", "="]
        );

        // Peek release matches both unshifted and shifted levels even if Shift was released early.
        assert_eq!(
            x11_release_key_names(10, 4, &syms, 13, KeyButMask::from(0u16)),
            vec!["=", "+"]
        );
    }

    #[test]
    fn desktop_exec_escaping_backend_gating_cursor_offset_and_small_zone_clamping() {
        // Desktop Exec= two-pass escaping rejects control chars and escapes \, ", $, `, %.
        assert!(escape_desktop_exec_arg("/bin/app\nExec=evil").is_err());
        assert!(escape_desktop_exec_arg("/bin/app\rfoo").is_err());
        assert!(escape_desktop_exec_arg("/bin/app\0foo").is_err());
        assert_eq!(
            escape_desktop_exec_arg(r#"/opt/a\b"c$d`e%f"#).expect("escaped"),
            r#"/opt/a\\\\b\\"c\\$d\\`e%%f"#
        );

        // X11 base-column ö detection ignores AltGr / secondary-group ö keysyms.
        assert!(!keymap_has_base_odiaeresis(0, &[0x00f6]));
        assert!(!keymap_has_base_odiaeresis(
            6,
            &[0x003b, 0x003a, 0x00f6, 0x00d6, 0x00f6, 0x00d6]
        ));
        assert!(keymap_has_base_odiaeresis(
            6,
            &[0x0061, 0x0041, 0, 0, 0, 0, 0x00f6, 0x00d6, 0, 0, 0, 0]
        ));

        // Core X11 keymap group >= 2 falls back to row[0..2] instead of AltGr columns 4..5.
        let syms_6: Vec<u32> = vec![
            0x0071, 0x0051, // col 0..2: group 0 ('q', 'Q')
            0x0061, 0x0041, // col 2..4: group 1 ('a', 'A')
            0x0040, 0x20ac, // col 4..6: AltGr ('@', '€')
        ];
        assert_eq!(
            keycode_to_keysym_levels(10, 6, &syms_6, 10, KeyButMask::from(0u16)),
            (0x0071, 0x0051)
        );
        assert_eq!(
            keycode_to_keysym_levels(10, 6, &syms_6, 10, KeyButMask::from(1u16 << 13)),
            (0x0061, 0x0041)
        );
        assert_eq!(
            keycode_to_keysym_levels(10, 6, &syms_6, 10, KeyButMask::from(2u16 << 13)),
            (0x0071, 0x0051)
        );
        assert_eq!(
            keycode_to_keysym_levels(10, 6, &syms_6, 10, KeyButMask::from(3u16 << 13)),
            (0x0071, 0x0051)
        );

        // Monotonic DragFrameTag generation rejects stale pre-configure / prior-frame acks.
        let mon: BoundsRect = (0, 0, 1920, 1080);
        let win = (300, 200);
        let t0 = Instant::now();
        let mut origin = (100, 100);
        let mut drag = WaylandDragState::default();
        drag.on_press((50.0, 50.0), origin);
        assert_eq!(drag.on_motion((70.0, 60.0), &mut origin, win, mon, t0), Some((120, 110)));
        let pre_cfg_gen = drag.active_frame_gen();
        // KWin configure() advances the frame generation before acking the move.
        let post_cfg_gen = drag.next_frame_gen();
        assert_ne!(pre_cfg_gen, post_cfg_gen);
        // Stale pre-configure frame callback (or old background redraw) must NOT ack the commit!
        assert!(!drag.on_commit_acked_gen(pre_cfg_gen, &mut origin));
        assert_eq!(origin, (100, 100));
        assert!(drag.commit_pending);
        // Matching post-configure DragFrameTag acks cleanly and advances origin.
        assert!(drag.on_commit_acked_gen(post_cfg_gen, &mut origin));
        assert_eq!(origin, (120, 110));
        assert!(!drag.commit_pending);

        // Unified capture backend gating.
        assert!(backend_available_with("grim", true, false, false, |_| true));
        assert!(!backend_available_with("grim", false, true, false, |_| true));
        assert!(backend_available_with("maim", false, true, false, |_| true));
        assert!(!backend_available_with("maim", true, false, false, |_| true));
        assert!(!backend_available_with("scrot", true, false, false, |_| true));
        assert!(!backend_available_with("import", true, false, false, |_| true));
        assert!(backend_available_with("portal", true, false, true, |_| false));
        assert!(!backend_available_with("portal", false, true, true, |_| false));
        assert!(!backend_available_with("unknown", true, true, true, |_| true));

        // 100% scale XWayland cursor adds negative wl_x0/wl_y0 offset.
        assert_eq!(
            normalize_xwayland_cursor(100, 50, (3840, 1080), Some((-1920, -100, 3840, 1080))),
            (-1820, -50)
        );

        // Small logical HiDPI output clamps mid_right inside [0, sh - wh].
        let (anchor, margins) = zone_to_anchor_margins("mid_right", None, 960, 540, 320, 520);
        assert_eq!(anchor, Anchor::TOP | Anchor::RIGHT);
        assert_eq!(margins.0, 20);
        assert!(is_german_umlaut_layout_code("de"));
        assert!(is_german_umlaut_layout_code("at"));
        assert!(is_german_umlaut_layout_code("ch"));
        assert!(!is_german_umlaut_layout_code("us"));
    }

    #[test]
    fn run_cmd_capture_timeout_kills_process_group_without_hanging() {
        let ok = run_cmd_capture_timeout("sh", &["-c", "printf hello"], Duration::from_secs(2));
        assert_eq!(ok.as_deref(), Some(&b"hello"[..]));

        // Grandchild keeps stdout open after parent sleeps; process-group SIGKILL must return promptly.
        let started = Instant::now();
        let timed_out = run_cmd_capture_timeout(
            "sh",
            &["-c", "sleep 30 & exec sleep 30"],
            Duration::from_millis(150),
        );
        assert!(timed_out.is_none());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "process-group timeout hung for {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn select_capture_monitor_handles_case_index_and_disconnected_fallback() {
        let mons = vec![
            MonitorInfo {
                id: "DP-1".into(),
                name: "DP-1".into(),
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
                work_x: 0,
                work_y: 0,
                work_w: 2560,
                work_h: 1440,
                scale: 1.0,
                primary: true,
            },
            MonitorInfo {
                id: "HDMI-A-1".into(),
                name: "HDMI-A-1".into(),
                x: 2560,
                y: 0,
                width: 1920,
                height: 1080,
                work_x: 2560,
                work_y: 0,
                work_w: 1920,
                work_h: 1080,
                scale: 1.0,
                primary: false,
            },
        ];

        assert!(select_capture_monitor_with(" ALL ", &mons, || None, || None).is_none());
        assert_eq!(
            select_capture_monitor_with(" hdmi-a-1 ", &mons, || None, || None)
                .expect("case-insensitive name")
                .id,
            "HDMI-A-1"
        );
        assert_eq!(
            select_capture_monitor_with("1", &mons, || None, || None)
                .expect("0-based index")
                .id,
            "HDMI-A-1"
        );
        // Disconnected explicit monitor falls through to auto selection instead of returning None.
        assert_eq!(
            select_capture_monitor_with(
                "DP-99",
                &mons,
                || Some("hdmi-a-1".to_string()),
                || None,
            )
            .expect("fallthrough to sc monitor")
            .id,
            "HDMI-A-1"
        );
        assert_eq!(
            select_capture_monitor_with(" AUTO ", &mons, || None, || Some((2700, 100)))
                .expect("fallthrough to cursor monitor")
                .id,
            "HDMI-A-1"
        );
        assert_eq!(
            select_capture_monitor_with("9", &mons, || None, || None)
                .expect("fallthrough to primary")
                .id,
            "DP-1"
        );
    }

    #[test]
    fn run_clipboard_tool_reports_exit_status_cleanly() {
        assert!(run_clipboard_tool("sh", &["-c", "cat >/dev/null"], "hello", Duration::from_secs(2)).is_ok());
        assert!(run_clipboard_tool("sh", &["-c", "exit 1"], "hello", Duration::from_secs(2)).is_err());
        assert!(run_clipboard_tool("nonexistent-clipboard-bin-cd", &[], "hello", Duration::from_secs(1)).is_err());
    }
}
