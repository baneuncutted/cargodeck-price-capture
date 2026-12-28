use cd_core::{Config, Lang, SoundKind};
use cd_overlay::RenderedOverlay;
use std::sync::mpsc::Sender;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(windows)]
pub mod windows;

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    pub id: String,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub work_x: i32,
    pub work_y: i32,
    pub work_w: u32,
    pub work_h: u32,
    pub scale: f32,
    pub primary: bool,
}

impl Default for MonitorInfo {
    fn default() -> Self {
        Self {
            id: "primary".to_string(),
            name: "Primary".to_string(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            work_x: 0,
            work_y: 0,
            work_w: 1920,
            work_h: 1080,
            scale: 1.0,
            primary: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatformEvent {
    HotkeyScan,
    HotkeyAuto,
    HotkeyToggleOverlay,
    HotkeyToggleLock,
    HotkeyPeek(bool),
    HotkeyPicker,
    HotkeyNext,
    HotkeyPrev,
    HotkeyReplan,
    HotkeyUp,
    HotkeyDown,
    HotkeyEnter,
    OverlayHit { cmd: String, id: String },
    OverlayMoved { x: i32, y: i32 },
    DisplaysChanged,
    TrayOpen,
    TrayScan,
    TrayToggleAuto,
    TrayToggleTopmost,
    TrayToggleCompact,
    TrayToggleOverlay,
    TrayToggleLock,
    TrayQuit,
    IpcShow,
    IpcScan,
    IpcPin,
    IpcCompact,
    IpcToggleOverlay,
    IpcToggleLock,
    IpcToggleZen,
}

#[derive(Debug, Clone)]
pub struct TrayState {
    pub auto_mode: bool,
    pub topmost: bool,
    pub compact: bool,
    pub overlay_on: bool,
    pub overlay_locked: bool,
    pub lang: Lang,
}

impl Default for TrayState {
    fn default() -> Self {
        Self {
            auto_mode: false,
            topmost: false,
            compact: false,
            overlay_on: false,
            overlay_locked: true,
            lang: Lang::En,
        }
    }
}

#[derive(Debug, Clone)]
pub struct OverlayWindowConfig {
    pub visible: bool,
    pub click_through: bool,
    pub exclude_capture: bool,
    pub zone: String,
    pub monitor: String,
    pub custom_x: Option<i32>,
    pub custom_y: Option<i32>,
    pub global_alpha: u8,
}

impl Default for OverlayWindowConfig {
    fn default() -> Self {
        Self {
            visible: false,
            click_through: true,
            exclude_capture: true,
            zone: "mid_right".to_string(),
            monitor: "auto".to_string(),
            custom_x: None,
            custom_y: None,
            global_alpha: 255,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CaptureResult {
    pub image: image::RgbImage,
    pub backend: String,
}

#[derive(Debug)]
pub struct InstanceExists;

pub struct SingleInstanceGuard {
    #[cfg(target_os = "linux")]
    _inner: linux::LinuxInstanceGuard,
    #[cfg(windows)]
    _inner: windows::WinInstanceGuard,
}

pub struct TrayHandle {
    #[cfg(target_os = "linux")]
    inner: linux::LinuxTrayHandle,
    #[cfg(windows)]
    inner: windows::WinTrayHandle,
}

impl TrayHandle {
    pub fn update(&self, state: TrayState) {
        #[cfg(target_os = "linux")]
        self.inner.update(state);
        #[cfg(windows)]
        self.inner.update(state);
    }

    pub fn close(&self) {
        #[cfg(target_os = "linux")]
        self.inner.close();
        #[cfg(windows)]
        self.inner.close();
    }
}

pub struct HotkeyHandle {
    #[cfg(target_os = "linux")]
    inner: linux::LinuxHotkeyHandle,
    #[cfg(windows)]
    inner: windows::WinHotkeyHandle,
}

impl HotkeyHandle {
    pub fn update_config(&self, cfg: &Config, running: bool, overlay_visible: bool, capturing_key: bool) {
        #[cfg(target_os = "linux")]
        self.inner.update_config(cfg, running, overlay_visible, capturing_key);
        #[cfg(windows)]
        self.inner.update_config(cfg, running, overlay_visible, capturing_key);
    }

    pub fn backend_status(&self) -> String {
        #[cfg(target_os = "linux")]
        {
            self.inner.backend_status()
        }
        #[cfg(windows)]
        {
            self.inner.backend_status()
        }
    }

    pub fn stop(&self) {
        #[cfg(target_os = "linux")]
        self.inner.stop();
        #[cfg(windows)]
        self.inner.stop();
    }
}

pub struct OverlayWindowHandle {
    #[cfg(target_os = "linux")]
    inner: linux::LinuxOverlayHandle,
    #[cfg(windows)]
    inner: windows::WinOverlayHandle,
}

impl OverlayWindowHandle {
    pub fn update_frame(&self, frame: RenderedOverlay, cfg: OverlayWindowConfig) {
        #[cfg(target_os = "linux")]
        self.inner.update_frame(frame, cfg);
        #[cfg(windows)]
        self.inner.update_frame(frame, cfg);
    }

    pub fn update_alpha(&self, global_alpha: u8) {
        #[cfg(target_os = "linux")]
        self.inner.update_alpha(global_alpha);
        #[cfg(windows)]
        self.inner.update_alpha(global_alpha);
    }

    pub fn hide(&self) {
        #[cfg(target_os = "linux")]
        self.inner.hide();
        #[cfg(windows)]
        self.inner.hide();
    }

    pub fn bounds(&self) -> Option<(i32, i32, u32, u32)> {
        #[cfg(target_os = "linux")]
        {
            self.inner.bounds()
        }
        #[cfg(windows)]
        {
            self.inner.bounds()
        }
    }

    pub fn backend_name(&self) -> &'static str {
        #[cfg(target_os = "linux")]
        {
            self.inner.backend_name()
        }
        #[cfg(windows)]
        {
            self.inner.backend_name()
        }
    }

    pub fn render_scale(&self, monitor: &str) -> Option<f32> {
        #[cfg(target_os = "linux")]
        {
            self.inner.render_scale(monitor)
        }
        #[cfg(windows)]
        {
            self.inner.render_scale(monitor)
        }
    }

    pub fn shutdown(&self) {
        #[cfg(target_os = "linux")]
        self.inner.shutdown();
        #[cfg(windows)]
        self.inner.shutdown();
    }
}

pub fn acquire_single_instance(
    restart_wait: bool,
    tx: Sender<PlatformEvent>,
) -> Result<SingleInstanceGuard, InstanceExists> {
    #[cfg(target_os = "linux")]
    {
        linux::acquire_single_instance(restart_wait, tx).map(|_inner| SingleInstanceGuard { _inner })
    }
    #[cfg(windows)]
    {
        windows::acquire_single_instance(restart_wait, tx)
            .map(|_inner| SingleInstanceGuard { _inner })
    }
}

pub fn send_ipc_command(cmd: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        linux::send_ipc_command(cmd)
    }
    #[cfg(windows)]
    {
        windows::send_ipc_command(cmd)
    }
}

pub fn list_monitors() -> Vec<MonitorInfo> {
    #[cfg(target_os = "linux")]
    {
        linux::list_monitors()
    }
    #[cfg(windows)]
    {
        windows::list_monitors()
    }
}

pub fn list_capture_backends() -> Vec<String> {
    #[cfg(target_os = "linux")]
    {
        linux::list_capture_backends()
    }
    #[cfg(windows)]
    {
        vec![
            "auto".to_string(),
            "printwindow".to_string(),
            "gdi".to_string(),
        ]
    }
}

pub fn capture_screen(method: &str, screen: &str) -> Result<CaptureResult, String> {
    #[cfg(target_os = "linux")]
    {
        linux::capture_screen(method, screen)
    }
    #[cfg(windows)]
    {
        windows::capture_screen(method, screen)
    }
}

pub fn is_star_citizen_foreground() -> bool {
    #[cfg(target_os = "linux")]
    {
        linux::is_star_citizen_foreground()
    }
    #[cfg(windows)]
    {
        windows::is_star_citizen_foreground()
    }
}

pub fn star_citizen_monitor() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        linux::star_citizen_monitor()
    }
    #[cfg(windows)]
    {
        windows::star_citizen_monitor()
    }
}

pub fn cursor_position() -> Option<(i32, i32)> {
    #[cfg(target_os = "linux")]
    {
        linux::cursor_position()
    }
    #[cfg(windows)]
    {
        windows::cursor_position()
    }
}

pub fn play_sound(kind: SoundKind) {
    let wav = cd_core::sound::synth_wav(kind);
    #[cfg(target_os = "linux")]
    linux::play_wav_async(wav);
    #[cfg(windows)]
    windows::play_wav_async(wav);
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        linux::set_autostart(enabled)
    }
    #[cfg(windows)]
    {
        windows::set_autostart(enabled)
    }
}

pub fn open_url(url: &str) {
    #[cfg(target_os = "linux")]
    linux::open_url(url);
    #[cfg(windows)]
    windows::open_url(url);
}

pub fn set_clipboard_text(text: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        linux::set_clipboard_text(text)
    }
    #[cfg(windows)]
    {
        windows::set_clipboard_text(text)
    }
}

pub fn send_notification(title: &str, body: &str) {
    #[cfg(target_os = "linux")]
    linux::send_notification(title, body);
    #[cfg(windows)]
    windows::send_notification(title, body);
}

pub fn spawn_tray(initial: TrayState, tx: Sender<PlatformEvent>) -> TrayHandle {
    #[cfg(target_os = "linux")]
    {
        TrayHandle {
            inner: linux::spawn_tray(initial, tx),
        }
    }
    #[cfg(windows)]
    {
        TrayHandle {
            inner: windows::spawn_tray(initial, tx),
        }
    }
}

pub fn spawn_hotkeys(cfg: &Config, tx: Sender<PlatformEvent>) -> HotkeyHandle {
    #[cfg(target_os = "linux")]
    {
        HotkeyHandle {
            inner: linux::spawn_hotkeys(cfg, tx),
        }
    }
    #[cfg(windows)]
    {
        HotkeyHandle {
            inner: windows::spawn_hotkeys(cfg, tx),
        }
    }
}

pub fn spawn_overlay_window(tx: Sender<PlatformEvent>) -> OverlayWindowHandle {
    #[cfg(target_os = "linux")]
    {
        OverlayWindowHandle {
            inner: linux::spawn_overlay_window(tx),
        }
    }
    #[cfg(windows)]
    {
        OverlayWindowHandle {
            inner: windows::spawn_overlay_window(tx),
        }
    }
}

pub fn configure_system_shortcuts() {
    #[cfg(target_os = "linux")]
    linux::configure_system_shortcuts();
}

pub fn is_gamescope() -> bool {
    #[cfg(target_os = "linux")]
    {
        linux::is_gamescope()
    }
    #[cfg(windows)]
    {
        false
    }
}

pub fn is_wayland() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::env::var("WAYLAND_DISPLAY")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
    }
    #[cfg(windows)]
    {
        false
    }
}

pub fn apply_dwm_titlebar_theme(hwnd_raw: isize, dark: bool) {
    #[cfg(windows)]
    windows::apply_dwm_titlebar_theme(hwnd_raw, dark);
    #[cfg(not(windows))]
    {
        let _ = (hwnd_raw, dark);
    }
}

pub fn pick_folder_or_file(title: &str, start_dir: Option<&str>) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        linux::pick_folder_or_file(title, start_dir)
    }
    #[cfg(windows)]
    {
        windows::pick_folder_or_file(title, start_dir)
    }
}

pub fn resolve_key_vk(key: &str) -> Option<u32> {
    #[cfg(windows)]
    {
        windows::resolve_key_vk(key)
    }
    #[cfg(not(windows))]
    {
        let _ = key;
        None
    }
}

pub fn poll_pressed_numpad_or_iso_vk() -> Option<u32> {
    #[cfg(windows)]
    {
        windows::poll_pressed_numpad_or_iso_vk()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn poll_pressed_clipboard_or_edit_vk() -> Option<u32> {
    #[cfg(windows)]
    {
        windows::poll_pressed_clipboard_or_edit_vk()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn is_vk_currently_down(vk: u32) -> bool {
    #[cfg(windows)]
    {
        windows::is_vk_currently_down(vk)
    }
    #[cfg(not(windows))]
    {
        let _ = vk;
        false
    }
}

pub fn harden_windows_dll_search() {
    #[cfg(windows)]
    windows::harden_windows_dll_search();
}

pub fn vk_char_label(vk: u32) -> Option<String> {
    #[cfg(windows)]
    {
        windows::vk_char_label(vk)
    }
    #[cfg(not(windows))]
    {
        let _ = vk;
        None
    }
}

pub fn has_german_umlaut_layout() -> bool {
    #[cfg(target_os = "linux")]
    {
        linux::has_german_umlaut_layout()
    }
    #[cfg(windows)]
    {
        windows::resolve_key_vk("ö").is_some()
    }
}

pub fn show_startup_error_dialog(title: &str, msg: &str) {
    #[cfg(windows)]
    {
        windows::show_startup_error_dialog(title, msg);
    }
    #[cfg(not(windows))]
    {
        let _ = (title, msg);
    }
}

fn overlay_monitor_extent(m: &MonitorInfo) -> (i32, i32) {
    #[cfg(target_os = "linux")]
    {
        let scale = if m.scale.is_finite() && m.scale > 0.1 {
            f64::from(m.scale)
        } else {
            1.0
        };
        let w = (f64::from(m.width) / scale).round().max(1.0) as i32;
        let h = (f64::from(m.height) / scale).round().max(1.0) as i32;
        (w, h)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let w = i32::try_from(m.width).unwrap_or(i32::MAX).max(1);
        let h = i32::try_from(m.height).unwrap_or(i32::MAX).max(1);
        (w, h)
    }
}

/// Resolves the overlay's host monitor consistently across render scaling and window placement.
/// Priority: custom `(cx + 20, cy + 20)` nearest monitor -> explicit `monitor` (id/name or 0-based index)
/// -> detected Star Citizen monitor -> primary -> first.
pub fn resolve_overlay_monitor(
    monitors: &[MonitorInfo],
    zone: &str,
    monitor: &str,
    custom_x: Option<i32>,
    custom_y: Option<i32>,
    sc_monitor: Option<&str>,
) -> Option<MonitorInfo> {
    if monitors.is_empty() {
        return None;
    }

    if zone.trim().eq_ignore_ascii_case("custom") {
        if let (Some(cx), Some(cy)) = (custom_x, custom_y) {
            let probe_x = i64::from(cx) + 20;
            let probe_y = i64::from(cy) + 20;
            if let Some(m) = monitors.iter().min_by_key(|m| {
                let (w, h) = overlay_monitor_extent(m);
                let x0 = i64::from(m.x);
                let y0 = i64::from(m.y);
                let x1 = x0 + i64::from(w) - 1;
                let y1 = y0 + i64::from(h) - 1;
                let dx = if probe_x < x0 {
                    x0 - probe_x
                } else if probe_x > x1 {
                    probe_x - x1
                } else {
                    0
                };
                let dy = if probe_y < y0 {
                    y0 - probe_y
                } else if probe_y > y1 {
                    probe_y - y1
                } else {
                    0
                };
                dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy))
            }) {
                return Some(m.clone());
            }
        }
    }

    let pref = monitor.trim();
    if !pref.is_empty() && !pref.eq_ignore_ascii_case("auto") {
        if let Some(m) = monitors
            .iter()
            .find(|m| m.id.eq_ignore_ascii_case(pref) || m.name.eq_ignore_ascii_case(pref))
        {
            return Some(m.clone());
        }
        if let Ok(idx) = pref.parse::<usize>() {
            if let Some(m) = monitors.get(idx) {
                return Some(m.clone());
            }
        }
    }

    if let Some(sc_id) = sc_monitor.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(m) = monitors
            .iter()
            .find(|m| m.id.eq_ignore_ascii_case(sc_id) || m.name.eq_ignore_ascii_case(sc_id))
        {
            return Some(m.clone());
        }
    }

    monitors
        .iter()
        .find(|m| m.primary)
        .or_else(|| monitors.first())
        .cloned()
}

pub fn init_dpi_awareness() {
    #[cfg(target_os = "linux")]
    linux::init_dpi_awareness();
    #[cfg(windows)]
    windows::init_dpi_awareness();
}

pub fn register_app_hwnd(hwnd: isize) {
    #[cfg(target_os = "linux")]
    linux::register_app_hwnd(hwnd);
    #[cfg(windows)]
    windows::register_app_hwnd(hwnd);
}

pub fn wake_app_window_show() {
    #[cfg(target_os = "linux")]
    linux::wake_app_window_show();
    #[cfg(windows)]
    windows::wake_app_window_show();
}

pub fn wake_app_window_close() {
    #[cfg(target_os = "linux")]
    linux::wake_app_window_close();
    #[cfg(windows)]
    windows::wake_app_window_close();
}

pub fn apply_main_window_capture_exclusion(hwnd: isize, exclude: bool) {
    #[cfg(target_os = "linux")]
    linux::apply_main_window_capture_exclusion(hwnd, exclude);
    #[cfg(windows)]
    windows::apply_main_window_capture_exclusion(hwnd, exclude);
}

pub fn started_by_startup_task() -> bool {
    #[cfg(target_os = "linux")]
    {
        linux::started_by_startup_task()
    }
    #[cfg(windows)]
    {
        windows::started_by_startup_task()
    }
}

/// Resolves a physical US OEM key token (`;`, `'`, `[`, `]`, `-`, `=`, `/`, `\`, `` ` ``, `,`, `.`)
/// into `(lowercase_layout_token, win_vk)` when Ctrl suppresses `Event::Text` during hotkey capture.
pub fn resolve_oem_key_from_us_physical(us_token: &str, lang_hint: &str) -> Option<(String, u32)> {
    #[cfg(target_os = "linux")]
    {
        linux::resolve_oem_key_from_us_physical(us_token, lang_hint)
    }
    #[cfg(windows)]
    {
        windows::resolve_oem_key_from_us_physical(us_token, lang_hint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_monitors() -> Vec<MonitorInfo> {
        vec![
            MonitorInfo {
                id: r"\\.\DISPLAY1".to_string(),
                name: "DISPLAY1 (Primary)".to_string(),
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
                work_x: 0,
                work_y: 0,
                work_w: 1920,
                work_h: 1040,
                scale: 1.0,
                primary: true,
            },
            MonitorInfo {
                id: r"\\.\DISPLAY2".to_string(),
                name: "DISPLAY2".to_string(),
                x: 1920,
                y: 0,
                width: 2560,
                height: 1440,
                work_x: 1920,
                work_y: 0,
                work_w: 2560,
                work_h: 1400,
                scale: 1.5,
                primary: false,
            },
        ]
    }

    #[test]
    fn resolve_overlay_monitor_handles_custom_explicit_0based_sc_and_fallbacks() {
        let mons = sample_monitors();

        // Empty list yields None.
        assert!(resolve_overlay_monitor(&[], "mid_right", "auto", None, None, None).is_none());

        // Custom coordinates on DISPLAY2 override explicit DISPLAY1 setting (uses cx+20, cy+20 probe).
        let custom = resolve_overlay_monitor(
            &mons,
            "custom",
            r"\\.\DISPLAY1",
            Some(1910),
            Some(100),
            None,
        )
        .expect("custom monitor");
        assert_eq!(custom.id, r"\\.\DISPLAY2");
        assert_eq!(custom.scale, 1.5);

        // Slight bezel overhang past DISPLAY2 clamps to nearest secondary monitor instead of Primary.
        let overhang = resolve_overlay_monitor(
            &mons,
            "custom",
            "auto",
            Some(4600),
            Some(100),
            None,
        )
        .expect("bezel overhang nearest monitor");
        assert_eq!(overhang.id, r"\\.\DISPLAY2");

        // Explicit monitor matched case-insensitively by id or name.
        let by_id = resolve_overlay_monitor(
            &mons,
            "mid_right",
            r"\\.\display2",
            None,
            None,
            None,
        )
        .expect("id match");
        assert_eq!(by_id.id, r"\\.\DISPLAY2");

        let by_name = resolve_overlay_monitor(
            &mons,
            "mid_right",
            "display2",
            None,
            None,
            None,
        )
        .expect("name match");
        assert_eq!(by_name.id, r"\\.\DISPLAY2");

        // 0-based legacy v1.14 numeric index: "0" -> DISPLAY1, "1" -> DISPLAY2, out-of-range falls back.
        assert_eq!(
            resolve_overlay_monitor(&mons, "mid_right", "0", None, None, None)
                .expect("0-based first")
                .id,
            r"\\.\DISPLAY1"
        );
        assert_eq!(
            resolve_overlay_monitor(&mons, "mid_right", "1", None, None, None)
                .expect("0-based second")
                .id,
            r"\\.\DISPLAY2"
        );
        assert_eq!(
            resolve_overlay_monitor(&mons, "mid_right", "9", None, None, Some(r"\\.\DISPLAY2"))
                .expect("out-of-range falls back to sc")
                .id,
            r"\\.\DISPLAY2"
        );

        // Auto prefers Star Citizen monitor, then primary, then first.
        assert_eq!(
            resolve_overlay_monitor(&mons, "mid_right", "auto", None, None, Some(r"\\.\display2"))
                .expect("sc match")
                .id,
            r"\\.\DISPLAY2"
        );
        assert_eq!(
            resolve_overlay_monitor(&mons, "mid_right", "auto", None, None, None)
                .expect("primary fallback")
                .id,
            r"\\.\DISPLAY1"
        );

        let no_primary = vec![MonitorInfo {
            primary: false,
            ..mons[1].clone()
        }];
        assert_eq!(
            resolve_overlay_monitor(&no_primary, "mid_right", "auto", None, None, None)
                .expect("first fallback")
                .id,
            r"\\.\DISPLAY2"
        );

        // Linux HiDPI logical extent: 2560x1440@1.5 has logical width 1707, so x=1750 is on monitor 2.
        #[cfg(target_os = "linux")]
        {
            let hidpi_mons = vec![
                MonitorInfo {
                    id: "DP-1".to_string(),
                    name: "DP-1".to_string(),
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
                    id: "HDMI-1".to_string(),
                    name: "HDMI-1".to_string(),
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
            let on_second = resolve_overlay_monitor(
                &hidpi_mons,
                "custom",
                "auto",
                Some(1750),
                Some(100),
                None,
            )
            .expect("logical monitor 2");
            assert_eq!(on_second.id, "HDMI-1");
        }
    }
}
