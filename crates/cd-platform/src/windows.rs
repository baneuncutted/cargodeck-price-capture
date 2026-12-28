//! Native Windows (Win32 + DWM + WinRT) platform backend for CargoDeck Capture v2.0.
//!
//! Security & anti-cheat invariants:
//! - Hotkeys use 100% read-only `GetAsyncKeyState` polling (zero hooks, zero `RegisterHotKey`, EAC-safe).
//! - Overlay uses `WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW` + `WM_MOUSEACTIVATE -> MA_NOACTIVATE`
//!   so Star Citizen never loses focus, and `WDA_EXCLUDEFROMCAPTURE` when configured.
//! - URL opening strictly validates `http://` or `https://` before invoking `ShellExecuteW`.
//! - All GDI handles (`HDC`, `HBITMAP`), Win32 `HANDLE`s, and registry keys use RAII drop guards.

use crate::{CaptureResult, InstanceExists, MonitorInfo, OverlayWindowConfig, PlatformEvent, TrayState};
use cd_core::{Config, Lang};
use cd_overlay::{HitZone, RenderedOverlay};
use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tracing::{debug, warn};
use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::ApplicationModel::Activation::ActivationKind;
use windows::ApplicationModel::{AppInstance, StartupTask, StartupTaskState};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, BOOL, COLORREF, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS,
    ERROR_CLASS_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE, HINSTANCE, HMODULE,
    HWND, LPARAM, LRESULT, POINT, RECT, SIZE, TRUE, WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_CLOAKED,
    DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject,
    EnumDisplayMonitors, GetDC, GetDIBits, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow,
    ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, HMONITOR, MONITORINFO, MONITORINFOEXW,
    MONITOR_DEFAULTTONEAREST, SRCCOPY,
};
use windows::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_SYNC};
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, SetDefaultDllDirectories, SetDllDirectoryW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenMutexW, OpenProcess, QueryFullProcessImageNameW, ReleaseMutex,
    WaitForSingleObject, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    SYNCHRONIZATION_SYNCHRONIZE,
};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwareness, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI, PROCESS_PER_MONITOR_DPI_AWARE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyboardLayout, MapVirtualKeyExW, ReleaseCapture, ToUnicodeEx, VkKeyScanW,
    HKL, MAPVK_VK_TO_CHAR, MAPVK_VSC_TO_VK_EX,
};
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, ChangeWindowMessageFilterEx, CreatePopupMenu,
    CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW, EnumWindows,
    FindWindowW, GetClassNameW, GetCursorPos, GetForegroundWindow, GetMessageW, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, LoadCursorW, LoadIconW, MessageBoxW, PostMessageW, PostQuitMessage,
    RegisterClassExW, RegisterWindowMessageW, SendMessageW, SetCursor, SetForegroundWindow,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, ShowWindowAsync,
    TrackPopupMenu, TranslateMessage, UpdateLayeredWindow, ASFW_ANY, GWLP_USERDATA, GWL_EXSTYLE,
    HCURSOR, HICON, HMENU, HTCAPTION, HWND_BROADCAST, HWND_TOPMOST, IDC_ARROW, IDC_HAND,
    IDC_SIZEALL, IDI_APPLICATION, MA_NOACTIVATE, MB_ICONERROR, MB_OK, MF_CHECKED, MF_SEPARATOR,
    MF_STRING, MF_UNCHECKED, MONITORINFOF_PRIMARY, MSG, MSGFLT_ALLOW, PW_RENDERFULLCONTENT,
    SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE,
    SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    ULW_ALPHA, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_APP, WM_CANCELMODE, WM_CLOSE, WM_CONTEXTMENU,
    WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCDESTROY, WM_NCLBUTTONDOWN, WM_NULL, WM_RBUTTONUP,
    WM_SETCURSOR, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_OVERLAPPED, WS_POPUP,
};

// Link kernel32/user32 symbols directly when optional Win32 Cargo features are not enabled.
#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(
        lp_mutex_attributes: *const c_void,
        b_initial_owner: BOOL,
        lp_name: PCWSTR,
    ) -> HANDLE;
    fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> *mut c_void;
    fn GlobalLock(h_mem: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(h_mem: *mut c_void) -> BOOL;
    fn GlobalFree(h_mem: *mut c_void) -> *mut c_void;
}

#[link(name = "user32")]
extern "system" {
    fn OpenClipboard(h_wnd_new_owner: HWND) -> BOOL;
    fn CloseClipboard() -> BOOL;
    fn EmptyClipboard() -> BOOL;
    fn SetClipboardData(u_format: u32, h_mem: *mut c_void) -> *mut c_void;
}

// `RtlGetVersion` reports the true OS build even without version-lie manifest entries.
#[repr(C)]
struct OsVersionInfoW {
    dw_os_version_info_size: u32,
    dw_major_version: u32,
    dw_minor_version: u32,
    dw_build_number: u32,
    dw_platform_id: u32,
    sz_csd_version: [u16; 128],
}

#[link(name = "ntdll")]
extern "system" {
    fn RtlGetVersion(lp_version_information: *mut OsVersionInfoW) -> i32;
}

// Custom WM_APP notifications for cross-thread synchronization onto Win32 pump threads.
const WM_APP_OVL_SYNC: u32 = WM_APP + 1;
const WM_APP_TRAY_CALLBACK: u32 = WM_APP + 10;
const WM_APP_TRAY_NOTIFY: u32 = WM_APP + 11;

// Tray popup menu command identifiers.
const ID_TRAY_OPEN: u32 = 1001;
const ID_TRAY_SCAN: u32 = 1002;
const ID_TRAY_AUTO: u32 = 1003;
const ID_TRAY_TOPMOST: u32 = 1004;
const ID_TRAY_COMPACT: u32 = 1005;
const ID_TRAY_OVERLAY: u32 = 1006;
const ID_TRAY_LOCK: u32 = 1007;
const ID_TRAY_QUIT: u32 = 1008;

// Virtual key constants for read-only polling.
const VK_LCONTROL: i32 = 0xA2;
const VK_RCONTROL: i32 = 0xA3;
const VK_LMENU: i32 = 0xA4;
const VK_RMENU: i32 = 0xA5;
const VK_LEFT: i32 = 0x25;
const VK_UP: i32 = 0x26;
const VK_RIGHT: i32 = 0x27;
const VK_DOWN: i32 = 0x28;
const VK_RETURN: i32 = 0x0D;
const VK_N: i32 = 0x4E;
const VK_R: i32 = 0x52;

const MAX_CAPTURE_DIM: i32 = 16_384;
const MIN_CAPTURE_W: i32 = 400;
const MIN_CAPTURE_H: i32 = 300;

/// Global main application HWND so tray/IPC wakeups and native file dialogs can target it directly.
static APP_HWND: AtomicIsize = AtomicIsize::new(0);

/// Global overlay HWND so `capture_screen` can skip our own overlay if it happens to be foreground.
static OVERLAY_HWND: AtomicIsize = AtomicIsize::new(0);

/// Global tray HWND so `send_notification` can deliver balloon tips on the tray's owner thread.
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);

/// Pending notification balloon `(title, body)` consumed by the tray message thread.
static PENDING_BALLOON: Mutex<Option<(String, String)>> = Mutex::new(None);

/// Bounded sender into the dedicated OS audio thread so `PlaySoundW` never stalls Tokio workers.
static AUDIO_TX: OnceLock<Option<mpsc::SyncSender<Vec<u8>>>> = OnceLock::new();

// ---------------------------------------------------------------------------
// Process DPI, App HWND Wakeups, OS Version Guard, MSIX Startup Detection
// ---------------------------------------------------------------------------

/// Hardens the Win32 DLL search order at process startup so untrusted working directories
/// cannot hijack delayed-load system DLLs (`SetDefaultDllDirectories` + `SetDllDirectoryW("")`).
pub fn harden_windows_dll_search() {
    // SAFETY: Standard Win32 process-wide DLL search-path hardening calls; harmless if unsupported.
    unsafe {
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
        let _ = SetDllDirectoryW(w!(""));
    }
}

/// Enables Per-Monitor V2 DPI awareness before any Win32/egui window is created so 1440p/4K
/// displays render crisp UI and GDI screenshots use physical coordinates.
pub fn init_dpi_awareness() {
    // SAFETY: Benign error if the embedded RT_MANIFEST already configured PerMonitorV2.
    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_err() {
            let _ = SetProcessDpiAwareness(PROCESS_PER_MONITOR_DPI_AWARE);
        }
    }
}

pub fn register_app_hwnd(hwnd: isize) {
    APP_HWND.store(hwnd, Ordering::Release);
}

/// Restores a hidden (`--tray` / autostart) or minimized main window and brings it to foreground.
pub fn wake_app_window_show() {
    let raw = APP_HWND.load(Ordering::Acquire);
    if raw == 0 {
        return;
    }
    let hwnd = HWND(raw as *mut c_void);
    // SAFETY: Uses non-blocking `ShowWindowAsync` on our own registered main window handle.
    unsafe {
        let _ = ShowWindowAsync(hwnd, SW_SHOW);
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Posts `WM_CLOSE` to our main window so hidden tray-mode instances wake their event loop and exit.
pub fn wake_app_window_close() {
    let raw = APP_HWND.load(Ordering::Acquire);
    if raw == 0 {
        return;
    }
    let hwnd = HWND(raw as *mut c_void);
    // SAFETY: Moves hidden/minimized window off-screen and shows it asynchronously so Win32
    // delivers `WM_PAINT` to wake `eframe 0.30` and run `on_exit()` upon `WM_CLOSE`.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            let _ = SetWindowPos(
                hwnd,
                HWND::default(),
                -32000,
                -32000,
                0,
                0,
                SWP_NOSIZE
                    | SWP_NOZORDER
                    | SWP_NOACTIVATE
                    | SWP_SHOWWINDOW
                    | SWP_ASYNCWINDOWPOS,
            );
        }
        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

/// Returns true iff this MSIX packaged process was launched by Windows `StartupTask` activation.
pub fn started_by_startup_task() -> bool {
    if !cd_core::updater::is_msix_packaged() {
        return false;
    }
    AppInstance::GetActivatedEventArgs()
        .and_then(|args| args.Kind())
        .map(|kind| kind == ActivationKind::StartupTask)
        .unwrap_or(false)
}

#[inline]
fn is_build_win10_2004_or_newer(major: u32, build: u32) -> bool {
    major > 10 || (major == 10 && build >= 19041)
}

/// `WDA_EXCLUDEFROMCAPTURE` requires Windows 10 2004 (build 19041+); older builds turn excluded
/// windows into opaque black boxes in captures.
fn is_win10_2004_or_newer() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        let mut info = OsVersionInfoW {
            dw_os_version_info_size: size_of::<OsVersionInfoW>() as u32,
            dw_major_version: 0,
            dw_minor_version: 0,
            dw_build_number: 0,
            dw_platform_id: 0,
            sz_csd_version: [0u16; 128],
        };
        // SAFETY: `RtlGetVersion` populates `OsVersionInfoW` when `dw_os_version_info_size` is valid.
        let status = unsafe { RtlGetVersion(&mut info) };
        status == 0 && is_build_win10_2004_or_newer(info.dw_major_version, info.dw_build_number)
    })
}

/// Applies or clears `WDA_EXCLUDEFROMCAPTURE` on the main app window (guarded by Win10 2004+).
pub fn apply_main_window_capture_exclusion(hwnd_raw: isize, exclude: bool) {
    if hwnd_raw == 0 || !is_win10_2004_or_newer() {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);
    let affinity = if exclude {
        WDA_EXCLUDEFROMCAPTURE
    } else {
        WDA_NONE
    };
    // SAFETY: Targets the caller-provided main window HWND on Win10 2004+.
    unsafe {
        if let Err(err) = SetWindowDisplayAffinity(hwnd, affinity) {
            debug!("SetWindowDisplayAffinity(main, {exclude}) failed: {err}");
        }
    }
}

// ---------------------------------------------------------------------------
// RAII Win32 / GDI guards & pure helpers
// ---------------------------------------------------------------------------

fn lock_or_recover<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct HandleGuard(HANDLE);
impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Handle is owned exclusively by this guard.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct RegKeyGuard(HKEY);
impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Key was opened with `RegOpenKeyExW` and is owned by this guard.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}

struct ScreenDcGuard(HDC);
impl Drop for ScreenDcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Obtained from `GetDC(HWND::default())`.
            unsafe {
                let _ = ReleaseDC(HWND::default(), self.0);
            }
        }
    }
}

struct MemDcGuard(HDC);
impl Drop for MemDcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Obtained from `CreateCompatibleDC` and no longer has owned bitmaps selected.
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

struct GdiObjGuard(HGDIOBJ);
impl Drop for GdiObjGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Caller guarantees object is deselected before this guard drops.
            unsafe {
                let _ = DeleteObject(self.0);
            }
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    let mut out: Vec<u16> = s.encode_utf16().collect();
    out.push(0);
    out
}

fn write_wide_fixed<const N: usize>(dst: &mut [u16; N], s: &str) {
    dst.fill(0);
    if N <= 1 {
        return;
    }
    let mut i = 0usize;
    for unit in s.encode_utf16() {
        if i + 1 >= N {
            break;
        }
        dst[i] = unit;
        i += 1;
    }
    dst[i] = 0;
}

fn utf16_to_string(slice: &[u16]) -> String {
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..end])
}

fn current_hinstance() -> HINSTANCE {
    // SAFETY: Null module name returns the current executable's HMODULE.
    unsafe { GetModuleHandleW(PCWSTR::null()).map(HINSTANCE::from).unwrap_or_default() }
}

fn register_window_class(class_name: PCWSTR, wnd_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT) -> bool {
    let hinstance = current_hinstance();
    // SAFETY: Standard Win32 class registration; `ERROR_CLASS_ALREADY_EXISTS` is benign on re-init.
    unsafe {
        let cursor = LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            hCursor: cursor,
            lpszClassName: class_name,
            ..Default::default()
        };
        let atom = RegisterClassExW(&wc);
        atom != 0 || GetLastError() == ERROR_CLASS_ALREADY_EXISTS
    }
}

#[inline]
fn get_x_lparam(lp: LPARAM) -> i32 {
    (lp.0 as i16) as i32
}

#[inline]
fn get_y_lparam(lp: LPARAM) -> i32 {
    ((lp.0 >> 16) as i16) as i32
}

/// Validates that a URL uses an explicit `http://` or `https://` scheme with no control characters.
fn is_valid_http_url(url: &str) -> bool {
    let s = url.trim();
    if s.len() < 10 || s.len() > 2048 {
        return false;
    }
    let rest = if let Some(r) = s.get(..8) {
        if r.eq_ignore_ascii_case("https://") {
            &s[8..]
        } else if s.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("http://")) {
            &s[7..]
        } else {
            return false;
        }
    } else {
        return false;
    };
    if rest.is_empty() || rest.starts_with('/') || rest.starts_with('\\') {
        return false;
    }
    !s.chars().any(|c| c.is_control() || c == '"' || c == '\'' || c == '<' || c == '>')
}

/// Returns true iff an image path ends with `starcitizen.exe` (case-insensitive).
fn is_star_citizen_exe_path(path: &str) -> bool {
    let file_name = path
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
        .trim();
    file_name.eq_ignore_ascii_case("starcitizen.exe")
}

/// Converts a top-down 32-bit BGRA buffer to packed 24-bit RGB bytes.
fn bgra_to_rgb(bgra: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| "capture dimensions overflow".to_string())?;
    let expected = pixels
        .checked_mul(4)
        .ok_or_else(|| "capture byte size overflow".to_string())?;
    if bgra.len() < expected {
        return Err(format!("short BGRA buffer: {} < {expected}", bgra.len()));
    }
    let rgb_len = pixels
        .checked_mul(3)
        .ok_or_else(|| "RGB buffer size overflow".to_string())?;
    let mut rgb = Vec::with_capacity(rgb_len);
    for px in bgra[..expected].as_chunks::<4>().0 {
        rgb.push(px[2]); // R
        rgb.push(px[1]); // G
        rgb.push(px[0]); // B
    }
    Ok(rgb)
}

/// Converts a cropped rectangle `(crop_x, crop_y, crop_w, crop_h)` from a top-down 32-bit BGRA
/// buffer of dimensions `(full_w, full_h)` into packed 24-bit RGB bytes.
fn bgra_to_rgb_crop(
    bgra: &[u8],
    full_w: u32,
    full_h: u32,
    crop_x: u32,
    crop_y: u32,
    crop_w: u32,
    crop_h: u32,
) -> Result<Vec<u8>, String> {
    if crop_x == 0 && crop_y == 0 && crop_w == full_w && crop_h == full_h {
        return bgra_to_rgb(bgra, full_w, full_h);
    }
    let end_x = crop_x
        .checked_add(crop_w)
        .ok_or_else(|| "crop X overflow".to_string())?;
    let end_y = crop_y
        .checked_add(crop_h)
        .ok_or_else(|| "crop Y overflow".to_string())?;
    if crop_w == 0 || crop_h == 0 || end_x > full_w || end_y > full_h {
        return Err(format!(
            "crop rect ({crop_x},{crop_y} {crop_w}x{crop_h}) out of bounds ({full_w}x{full_h})"
        ));
    }
    let full_bytes = (full_w as usize)
        .checked_mul(full_h as usize)
        .and_then(|p| p.checked_mul(4))
        .ok_or_else(|| "capture byte size overflow".to_string())?;
    if bgra.len() < full_bytes {
        return Err(format!("short BGRA buffer: {} < {full_bytes}", bgra.len()));
    }
    let rgb_len = (crop_w as usize)
        .checked_mul(crop_h as usize)
        .and_then(|p| p.checked_mul(3))
        .ok_or_else(|| "RGB buffer size overflow".to_string())?;
    let mut rgb = Vec::with_capacity(rgb_len);
    let stride = (full_w as usize) * 4;
    let row_start_off = (crop_x as usize) * 4;
    let row_len = (crop_w as usize) * 4;
    for y in crop_y..end_y {
        let off = (y as usize) * stride + row_start_off;
        for px in bgra[off..off + row_len].as_chunks::<4>().0 {
            rgb.push(px[2]); // R
            rgb.push(px[1]); // G
            rgb.push(px[0]); // B
        }
    }
    Ok(rgb)
}

/// Computes the clamped crop rectangle inside a `PrintWindow` buffer rendered from `GetWindowRect`
/// `(wr_left, wr_top, full_w, full_h)` corresponding to screen clip rect `(clip_left, clip_top, clip_w, clip_h)`.
#[allow(clippy::too_many_arguments)]
fn compute_printwindow_crop(
    wr_left: i32,
    wr_top: i32,
    full_w: i32,
    full_h: i32,
    clip_left: i32,
    clip_top: i32,
    clip_w: i32,
    clip_h: i32,
) -> Option<(u32, u32, u32, u32)> {
    if full_w <= 0 || full_h <= 0 || clip_w <= 0 || clip_h <= 0 {
        return None;
    }
    let rel_x0 = clip_left.saturating_sub(wr_left).clamp(0, full_w);
    let rel_y0 = clip_top.saturating_sub(wr_top).clamp(0, full_h);
    let rel_x1 = clip_left
        .saturating_add(clip_w)
        .saturating_sub(wr_left)
        .clamp(rel_x0, full_w);
    let rel_y1 = clip_top
        .saturating_add(clip_h)
        .saturating_sub(wr_top)
        .clamp(rel_y0, full_h);
    let cw = rel_x1.saturating_sub(rel_x0);
    let ch = rel_y1.saturating_sub(rel_y0);
    if cw <= 0 || ch <= 0 {
        return None;
    }
    Some((rel_x0 as u32, rel_y0 as u32, cw as u32, ch as u32))
}

/// Packs raw WAV bytes into an aligned `Vec<u16>` so `PlaySoundW(SND_MEMORY)` gets a 2-byte aligned pointer.
fn bytes_to_aligned_u16(bytes: &[u8]) -> Vec<u16> {
    let mut out = Vec::with_capacity(bytes.len().div_ceil(2));
    let (chunks, rem) = bytes.as_chunks::<2>();
    for pair in chunks {
        out.push(u16::from_ne_bytes(*pair));
    }
    if let Some(&last) = rem.first() {
        out.push(u16::from_ne_bytes([last, 0]));
    }
    out
}

/// Checks if a local client-space point hits any interactive overlay zone (half-open bounds).
fn find_hit_zone(zones: &[HitZone], px: i32, py: i32) -> Option<&HitZone> {
    let fx = px as f32;
    let fy = py as f32;
    zones
        .iter()
        .find(|hz| hz.w > 0.0 && hz.h > 0.0 && hz.contains(fx, fy))
}

// ---------------------------------------------------------------------------
// 1. Single-Instance Mutex + Custom Window Messages
// ---------------------------------------------------------------------------

struct IpcMessages {
    show: u32,
    scan: u32,
    pin: u32,
    compact: u32,
    toggle_overlay: u32,
    toggle_lock: u32,
    toggle_zen: u32,
}

impl IpcMessages {
    fn register() -> Self {
        // SAFETY: `RegisterWindowMessageW` takes valid NUL-terminated static UTF-16 literals.
        unsafe {
            Self {
                show: RegisterWindowMessageW(w!("CargoDeckScanner_ShowMe")),
                scan: RegisterWindowMessageW(w!("CargoDeckScanner_ScanNow")),
                pin: RegisterWindowMessageW(w!("CargoDeckScanner_Pin")),
                compact: RegisterWindowMessageW(w!("CargoDeckScanner_Compact")),
                toggle_overlay: RegisterWindowMessageW(w!("CargoDeckScanner_ToggleOverlay")),
                toggle_lock: RegisterWindowMessageW(w!("CargoDeckScanner_ToggleLock")),
                toggle_zen: RegisterWindowMessageW(w!("CargoDeckScanner_ToggleZen")),
            }
        }
    }

    fn all_nonzero(&self) -> [u32; 7] {
        [
            self.show,
            self.scan,
            self.pin,
            self.compact,
            self.toggle_overlay,
            self.toggle_lock,
            self.toggle_zen,
        ]
    }
}

struct IpcWndState {
    tx: Sender<PlatformEvent>,
    msgs: IpcMessages,
}

pub struct WinInstanceGuard {
    mutex_raw: isize,
    ipc_hwnd: isize,
    ipc_thread: Option<JoinHandle<()>>,
}

fn join_with_timeout(handle: JoinHandle<()>, max_wait: Duration) {
    let deadline = std::time::Instant::now() + max_wait;
    while !handle.is_finished() && std::time::Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    if handle.is_finished() {
        let _ = handle.join();
    }
}

impl Drop for WinInstanceGuard {
    fn drop(&mut self) {
        if self.ipc_hwnd != 0 {
            // SAFETY: Posting `WM_CLOSE` to our own hidden listener HWND shuts down its message pump.
            unsafe {
                let _ = PostMessageW(
                    HWND(self.ipc_hwnd as *mut c_void),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        if let Some(th) = self.ipc_thread.take() {
            join_with_timeout(th, Duration::from_millis(300));
        }
        if self.mutex_raw != 0 {
            let handle = HANDLE(self.mutex_raw as *mut c_void);
            // SAFETY: Handle belongs exclusively to this guard and was acquired with ownership.
            unsafe {
                let _ = ReleaseMutex(handle);
                let _ = CloseHandle(handle);
            }
            self.mutex_raw = 0;
        }
    }
}

fn notify_existing_instance_show() {
    // SAFETY: Broadcasts/posts the registered show wakeup message to the existing instance.
    unsafe {
        let msg = RegisterWindowMessageW(w!("CargoDeckScanner_ShowMe"));
        if msg != 0 {
            // Grant the existing instance permission to take foreground focus on wakeup.
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let target = FindWindowW(w!("CargoDeckIpcV2"), PCWSTR::null())
                .ok()
                .filter(|h| !h.is_invalid())
                .unwrap_or(HWND_BROADCAST);
            let _ = PostMessageW(target, msg, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn acquire_single_instance(
    restart_wait: bool,
    tx: Sender<PlatformEvent>,
) -> Result<WinInstanceGuard, InstanceExists> {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    // SAFETY: Passing `bInitialOwner = TRUE` atomically grants ownership to the creator so no
    // concurrent launcher can race between `CreateMutexW` and `WaitForSingleObject`.
    let handle = unsafe {
        loop {
            let handle = CreateMutexW(std::ptr::null(), TRUE, w!("CargoDeckScanner_single"));
            if handle.is_invalid() {
                if GetLastError() == ERROR_ACCESS_DENIED {
                    if restart_wait && std::time::Instant::now() < deadline {
                        thread::sleep(Duration::from_millis(75));
                        continue;
                    }
                    if !restart_wait {
                        notify_existing_instance_show();
                    }
                }
                return Err(InstanceExists);
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                if restart_wait {
                    let remaining_ms = deadline
                        .saturating_duration_since(std::time::Instant::now())
                        .as_millis()
                        .min(u128::from(u32::MAX - 1)) as u32;
                    let wait = WaitForSingleObject(handle, remaining_ms);
                    if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
                        break handle;
                    }
                    let _ = CloseHandle(handle);
                    return Err(InstanceExists);
                } else {
                    notify_existing_instance_show();
                    let _ = CloseHandle(handle);
                    return Err(InstanceExists);
                }
            }
            break handle;
        }
    };

    let (ready_tx, ready_rx) = mpsc::sync_channel::<isize>(1);
    let ipc_thread = thread::Builder::new()
        .name("cd-win-ipc".to_string())
        .spawn(move || run_ipc_message_loop(tx, ready_tx))
        .ok();
    let ipc_hwnd = ready_rx.recv().unwrap_or(0);

    Ok(WinInstanceGuard {
        mutex_raw: handle.0 as isize,
        ipc_hwnd,
        ipc_thread,
    })
}

fn run_ipc_message_loop(tx: Sender<PlatformEvent>, ready_tx: mpsc::SyncSender<isize>) {
    let class_name = w!("CargoDeckIpcV2");
    if !register_window_class(class_name, ipc_wnd_proc) {
        let _ = ready_tx.send(0);
        return;
    }

    let msgs = IpcMessages::register();
    let hinstance = current_hinstance();

    // Top-level zero-size hidden window (NOT HWND_MESSAGE) so `HWND_BROADCAST` reaches it!
    // SAFETY: Standard hidden top-level Win32 window on dedicated thread.
    let hwnd = unsafe {
        match CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class_name,
            w!("CargoDeck IPC"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            HWND::default(),
            HMENU::default(),
            hinstance,
            None,
        ) {
            Ok(h) if !h.is_invalid() => h,
            _ => {
                let _ = ready_tx.send(0);
                return;
            }
        }
    };

    // Allow broadcasts across UIPI boundaries (e.g. elevated vs unelevated invocations).
    for m in msgs.all_nonzero() {
        if m != 0 {
            // SAFETY: Valid HWND and registered message ID.
            unsafe {
                let _ = ChangeWindowMessageFilterEx(hwnd, m, MSGFLT_ALLOW, None);
            }
        }
    }

    let state = Box::new(IpcWndState { tx, msgs });
    // SAFETY: State pointer is reclaimed on `WM_NCDESTROY`.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
    }

    let _ = ready_tx.send(hwnd.0 as isize);

    let mut msg = MSG::default();
    // SAFETY: Standard Win32 message loop (`> 0` exits on both `WM_QUIT` (0) and error (-1)).
    unsafe {
        while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn ipc_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    if raw == 0 {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    if msg == WM_NCDESTROY {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Box::from_raw(raw as *mut IpcWndState));
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    if msg == WM_CLOSE {
        let _ = DestroyWindow(hwnd);
        return LRESULT(0);
    }

    if msg == WM_DESTROY {
        PostQuitMessage(0);
        return LRESULT(0);
    }

    let state = &*(raw as *const IpcWndState);
    if msg != 0 {
        let ev = if msg == state.msgs.show {
            Some(PlatformEvent::IpcShow)
        } else if msg == state.msgs.scan {
            Some(PlatformEvent::IpcScan)
        } else if msg == state.msgs.pin {
            Some(PlatformEvent::IpcPin)
        } else if msg == state.msgs.compact {
            Some(PlatformEvent::IpcCompact)
        } else if msg == state.msgs.toggle_overlay {
            Some(PlatformEvent::IpcToggleOverlay)
        } else if msg == state.msgs.toggle_lock {
            Some(PlatformEvent::IpcToggleLock)
        } else if msg == state.msgs.toggle_zen {
            Some(PlatformEvent::IpcToggleZen)
        } else {
            None
        };
        if let Some(event) = ev {
            let _ = state.tx.send(event);
            return LRESULT(0);
        }
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn ipc_command_message_name(cmd: &str) -> Result<(PCWSTR, bool), String> {
    match cmd.trim().to_ascii_lowercase().as_str() {
        "scan" => Ok((w!("CargoDeckScanner_ScanNow"), false)),
        "show" => Ok((w!("CargoDeckScanner_ShowMe"), true)),
        "pin" => Ok((w!("CargoDeckScanner_Pin"), false)),
        "compact" => Ok((w!("CargoDeckScanner_Compact"), false)),
        "overlay" => Ok((w!("CargoDeckScanner_ToggleOverlay"), false)),
        "lock" | "overlay-lock" => Ok((w!("CargoDeckScanner_ToggleLock"), false)),
        "zen" | "overlay-zen" => Ok((w!("CargoDeckScanner_ToggleZen"), false)),
        other => Err(format!("unknown IPC command: {other}")),
    }
}

fn has_running_instance_mutex() -> bool {
    // SAFETY: Probes the named single-instance mutex without taking ownership.
    unsafe {
        match OpenMutexW(
            SYNCHRONIZATION_SYNCHRONIZE,
            false,
            w!("CargoDeckScanner_single"),
        ) {
            Ok(h) if !h.is_invalid() => {
                let _guard = HandleGuard(h);
                true
            }
            Ok(_) => false,
            Err(_) => GetLastError() == ERROR_ACCESS_DENIED,
        }
    }
}

pub fn send_ipc_command(cmd: &str) -> Result<(), String> {
    let (msg_name, allow_fg) = ipc_command_message_name(cmd)?;
    // SAFETY: Static UTF-16 message name, targeted IPC HWND lookup, and verified mutex fallback.
    unsafe {
        let msg = RegisterWindowMessageW(msg_name);
        if msg == 0 {
            return Err("RegisterWindowMessageW failed".to_string());
        }
        if allow_fg {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
        }
        if let Ok(hwnd) = FindWindowW(w!("CargoDeckIpcV2"), PCWSTR::null()) {
            if !hwnd.is_invalid() {
                return PostMessageW(hwnd, msg, WPARAM(0), LPARAM(0))
                    .map_err(|e| format!("PostMessageW failed: {e}"));
            }
        }
        if !has_running_instance_mutex() {
            return Err("no running CargoDeck Capture instance found".to_string());
        }
        PostMessageW(HWND_BROADCAST, msg, WPARAM(0), LPARAM(0))
            .map_err(|e| format!("PostMessageW failed: {e}"))
    }
}

// ---------------------------------------------------------------------------
// 2. Native Win32 Layered Overlay Window
// ---------------------------------------------------------------------------

type SharedBounds = Arc<Mutex<Option<(i32, i32, u32, u32)>>>;

struct OverlaySharedState {
    pending_frame: Option<(RenderedOverlay, OverlayWindowConfig)>,
    pending_alpha: Option<u8>,
    pending_hide: bool,
}

pub struct WinOverlayHandle {
    hwnd: Arc<AtomicIsize>,
    shared: Arc<Mutex<OverlaySharedState>>,
    bounds: SharedBounds,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl WinOverlayHandle {
    fn wake(&self) {
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw != 0 {
            // SAFETY: Posting custom WM_APP message to our own overlay window.
            unsafe {
                let _ = PostMessageW(HWND(raw as *mut c_void), WM_APP_OVL_SYNC, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn update_frame(&self, frame: RenderedOverlay, cfg: OverlayWindowConfig) {
        {
            let mut st = lock_or_recover(&self.shared);
            st.pending_frame = Some((frame, cfg));
            st.pending_alpha = None;
            st.pending_hide = false;
        }
        self.wake();
    }

    pub fn update_alpha(&self, global_alpha: u8) {
        {
            let mut st = lock_or_recover(&self.shared);
            st.pending_alpha = Some(global_alpha);
        }
        self.wake();
    }

    pub fn hide(&self) {
        {
            let mut st = lock_or_recover(&self.shared);
            st.pending_hide = true;
            st.pending_frame = None;
            st.pending_alpha = None;
        }
        self.wake();
    }

    pub fn bounds(&self) -> Option<(i32, i32, u32, u32)> {
        *lock_or_recover(&self.bounds)
    }

    pub fn backend_name(&self) -> &'static str {
        "win32-layered"
    }

    pub fn render_scale(&self, _monitor: &str) -> Option<f32> {
        None
    }

    pub fn shutdown(&self) {
        let raw = self.hwnd.swap(0, Ordering::AcqRel);
        if raw != 0 {
            let hwnd = HWND(raw as *mut c_void);
            // SAFETY: Exit any modal drag loop (`WM_CANCELMODE`) before posting `WM_CLOSE`
            // so `thread.join()` cannot deadlock on shutdown.
            unsafe {
                let _ = PostMessageW(hwnd, WM_CANCELMODE, WPARAM(0), LPARAM(0));
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(th) = lock_or_recover(&self.thread).take() {
            if th.thread().id() != thread::current().id() {
                join_with_timeout(th, Duration::from_millis(300));
            }
        }
    }
}

impl Drop for WinOverlayHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Owned 32-bit top-down BGRA GDI DIB section backing the layered overlay window.
/// Disposes handles automatically on drop so GDI allocation/cleanup can run outside
/// `RefCell<OverlayWndState>` borrows without leaking on early exit.
struct DibSurface {
    mem_dc: HDC,
    h_bmp: HBITMAP,
    old_bmp: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
}

impl Default for DibSurface {
    fn default() -> Self {
        Self {
            mem_dc: HDC::default(),
            h_bmp: HBITMAP::default(),
            old_bmp: HGDIOBJ::default(),
            bits: std::ptr::null_mut(),
            w: 0,
            h: 0,
        }
    }
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl DibSurface {
    fn is_valid_for(&self, w: i32, h: i32) -> bool {
        !self.mem_dc.is_invalid() && !self.bits.is_null() && self.w == w && self.h == h
    }

    fn take(&mut self) -> Self {
        Self {
            mem_dc: std::mem::take(&mut self.mem_dc),
            h_bmp: std::mem::take(&mut self.h_bmp),
            old_bmp: std::mem::take(&mut self.old_bmp),
            bits: std::mem::replace(&mut self.bits, std::ptr::null_mut()),
            w: std::mem::take(&mut self.w),
            h: std::mem::take(&mut self.h),
        }
    }

    fn dispose(&mut self) {
        // SAFETY: All GDI handles were created on this same overlay thread.
        unsafe {
            if !self.mem_dc.is_invalid() && !self.old_bmp.is_invalid() {
                SelectObject(self.mem_dc, self.old_bmp);
                self.old_bmp = HGDIOBJ::default();
            }
            if !self.h_bmp.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.h_bmp.0));
                self.h_bmp = HBITMAP::default();
            }
            if !self.mem_dc.is_invalid() {
                let _ = DeleteDC(self.mem_dc);
                self.mem_dc = HDC::default();
            }
        }
        self.bits = std::ptr::null_mut();
        self.w = 0;
        self.h = 0;
    }

    /// Allocates a new 32-bit top-down BGRA DIB section on the overlay UI thread.
    unsafe fn allocate(w: i32, h: i32) -> Option<Self> {
        let sdc = GetDC(HWND::default());
        if sdc.is_invalid() {
            return None;
        }
        let _sdc_guard = ScreenDcGuard(sdc);

        let mem_dc = CreateCompatibleDC(sdc);
        if mem_dc.is_invalid() {
            return None;
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // Negative height = top-down row order matching bgra_premul.
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut c_void = std::ptr::null_mut();
        let h_bmp = match CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(b) if !b.is_invalid() && !bits.is_null() => b,
            Ok(b) => {
                // Guard against the edge case where a handle is returned with a null pixel pointer.
                if !b.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(b.0));
                }
                let _ = DeleteDC(mem_dc);
                return None;
            }
            Err(_) => {
                let _ = DeleteDC(mem_dc);
                return None;
            }
        };

        let old_bmp = SelectObject(mem_dc, HGDIOBJ(h_bmp.0));
        if old_bmp.is_invalid() || old_bmp.0 == (-1isize as *mut c_void) {
            let _ = DeleteObject(HGDIOBJ(h_bmp.0));
            let _ = DeleteDC(mem_dc);
            return None;
        }
        Some(Self {
            mem_dc,
            h_bmp,
            old_bmp,
            bits: bits.cast::<u8>(),
            w,
            h,
        })
    }
}

struct OverlayWndState {
    tx: Sender<PlatformEvent>,
    shared: Arc<Mutex<OverlaySharedState>>,
    bounds: SharedBounds,
    dib: DibSurface,
    pos_x: i32,
    pos_y: i32,
    visible: bool,
    is_dragging: bool,
    click_through: bool,
    exclude_capture: bool,
    affinity_applied: bool,
    global_alpha: u8,
    hit_zones: Vec<HitZone>,
    cursor_hand: HCURSOR,
    cursor_move: HCURSOR,
}

impl OverlayWndState {
    fn sync_bounds_cache(&self) {
        let mut guard = lock_or_recover(&self.bounds);
        *guard = if self.visible && self.dib.w >= 2 && self.dib.h >= 2 {
            Some((self.pos_x, self.pos_y, self.dib.w as u32, self.dib.h as u32))
        } else {
            None
        };
    }
}

/// Runs `f` with a short-lived shared borrow of `OverlayWndState`, re-fetching `GWLP_USERDATA`
/// every time so no reference ever lives across a potentially re-entrant Win32 call.
unsafe fn with_overlay_state<R>(hwnd: HWND, f: impl FnOnce(&OverlayWndState) -> R) -> Option<R> {
    let raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    if raw == 0 {
        return None;
    }
    let cell = &*(raw as *const RefCell<OverlayWndState>);
    let guard = cell.try_borrow().ok()?;
    Some(f(&guard))
}

/// Runs `f` with a short-lived mutable borrow of `OverlayWndState`, re-fetching `GWLP_USERDATA`
/// every time so no `&mut` ever lives across a potentially re-entrant Win32 call.
unsafe fn with_overlay_state_mut<R>(
    hwnd: HWND,
    f: impl FnOnce(&mut OverlayWndState) -> R,
) -> Option<R> {
    let raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    if raw == 0 {
        return None;
    }
    let cell = &*(raw as *const RefCell<OverlayWndState>);
    let mut guard = cell.try_borrow_mut().ok()?;
    Some(f(&mut guard))
}

unsafe fn apply_overlay_click_through_win32(hwnd: HWND, click_through: bool) {
    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    let base = (WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW).0 as isize;
    let trans = WS_EX_TRANSPARENT.0 as isize;
    let next = if click_through {
        (ex | base) | trans
    } else {
        (ex | base) & !trans
    };
    if next != ex {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

unsafe fn push_layered_win32(
    hwnd: HWND,
    mem_dc: HDC,
    dib_w: i32,
    dib_h: i32,
    pos: Option<(i32, i32)>,
    alpha: u8,
) {
    if mem_dc.is_invalid() || dib_w < 2 || dib_h < 2 {
        return;
    }
    let sdc = GetDC(HWND::default());
    if sdc.is_invalid() {
        return;
    }
    let _sdc_guard = ScreenDcGuard(sdc);
    let sz = SIZE {
        cx: dib_w,
        cy: dib_h,
    };
    let src_pt = POINT { x: 0, y: 0 };
    let dst_pt = pos.map(|(x, y)| POINT { x, y });
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: alpha,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let _ = UpdateLayeredWindow(
        hwnd,
        sdc,
        dst_pt.as_ref().map(|p| p as *const POINT),
        Some(&sz as *const SIZE),
        mem_dc,
        Some(&src_pt as *const POINT),
        COLORREF(0),
        Some(&blend as *const BLENDFUNCTION),
        ULW_ALPHA,
    );
}

unsafe fn try_apply_overlay_affinity(hwnd: HWND, exclude_capture: bool) -> bool {
    if exclude_capture && !is_win10_2004_or_newer() {
        return false;
    }
    let affinity = if exclude_capture {
        WDA_EXCLUDEFROMCAPTURE
    } else {
        WDA_NONE
    };
    match SetWindowDisplayAffinity(hwnd, affinity) {
        Ok(()) => true,
        Err(err) => {
            debug!("SetWindowDisplayAffinity({exclude_capture}) failed: {err}");
            false
        }
    }
}

/// Processes queued overlay hide/frame/alpha updates without holding any borrow of
/// `OverlayWndState` across potentially re-entrant Win32 calls.
unsafe fn handle_overlay_sync(hwnd: HWND) {
    let Some(shared) = with_overlay_state(hwnd, |st| Arc::clone(&st.shared)) else {
        return;
    };
    let (hide, frame_cfg, alpha_only) = {
        let mut st = lock_or_recover(&shared);
        let hide = st.pending_hide;
        let frame_cfg = st.pending_frame.take();
        let alpha_only = st.pending_alpha.take();
        st.pending_hide = false;
        (hide, frame_cfg, alpha_only)
    };

    if hide {
        let was_visible = with_overlay_state(hwnd, |st| st.visible).unwrap_or(false);
        if was_visible {
            let _ = ShowWindow(hwnd, SW_HIDE);
            let _ = with_overlay_state_mut(hwnd, |st| {
                st.visible = false;
                st.affinity_applied = false;
                st.sync_bounds_cache();
            });
        }
        return;
    }

    if let Some((frame, cfg)) = frame_cfg {
        let need_click_through = with_overlay_state_mut(hwnd, |st| {
            if st.click_through == cfg.click_through {
                false
            } else {
                st.click_through = cfg.click_through;
                true
            }
        })
        .unwrap_or(false);
        if need_click_through {
            apply_overlay_click_through_win32(hwnd, cfg.click_through);
        }

        let alpha = alpha_only.unwrap_or(cfg.global_alpha);
        let Some(was_visible) = with_overlay_state_mut(hwnd, |st| {
            st.hit_zones = frame.hit_zones;
            st.global_alpha = alpha;
            st.visible
        }) else {
            return;
        };

        if !cfg.visible {
            if was_visible {
                let _ = ShowWindow(hwnd, SW_HIDE);
                let _ = with_overlay_state_mut(hwnd, |st| {
                    st.visible = false;
                    st.affinity_applied = false;
                    st.sync_bounds_cache();
                });
            }
            return;
        }

        let want_w = (frame.width as i32).clamp(2, MAX_CAPTURE_DIM);
        let want_h = (frame.height as i32).clamp(2, MAX_CAPTURE_DIM);
        let has_dib = with_overlay_state(hwnd, |st| st.dib.is_valid_for(want_w, want_h))
            .unwrap_or(false);
        if !has_dib {
            let Some(new_dib) = DibSurface::allocate(want_w, want_h) else {
                return;
            };
            // Swap DIB inside a short borrow; previous DIB drops (disposes GDI) outside the borrow.
            let old_dib = with_overlay_state_mut(hwnd, |st| {
                let old = st.dib.take();
                st.dib = new_dib;
                old
            });
            drop(old_dib);
            if !with_overlay_state(hwnd, |st| st.dib.is_valid_for(want_w, want_h))
                .unwrap_or(false)
            {
                return;
            }
        }

        let copied_dims = with_overlay_state_mut(hwnd, |st| {
            if !st.dib.is_valid_for(want_w, want_h) {
                return None;
            }
            let byte_len = (st.dib.w as usize)
                .saturating_mul(st.dib.h as usize)
                .saturating_mul(4);
            // SAFETY: `st.dib.bits` is valid for `byte_len` bytes allocated by `CreateDIBSection`.
            if frame.bgra_premul.len() >= byte_len {
                std::ptr::copy_nonoverlapping(
                    frame.bgra_premul.as_ptr(),
                    st.dib.bits,
                    byte_len,
                );
            } else {
                std::ptr::write_bytes(st.dib.bits, 0, byte_len);
                if !frame.bgra_premul.is_empty() {
                    std::ptr::copy_nonoverlapping(
                        frame.bgra_premul.as_ptr(),
                        st.dib.bits,
                        frame.bgra_premul.len(),
                    );
                }
            }
            Some((st.dib.w as u32, st.dib.h as u32))
        })
        .flatten();

        let Some((dib_w_u32, dib_h_u32)) = copied_dims else {
            return;
        };

        // Never overwrite window position while the user is actively dragging the overlay.
        let is_dragging = with_overlay_state(hwnd, |st| st.is_dragging).unwrap_or(false);
        let (pos, mem_dc, dib_w, dib_h, was_visible) = if is_dragging {
            let Some((mem_dc, dib_w, dib_h, was_visible)) = with_overlay_state(hwnd, |st| {
                (st.dib.mem_dc, st.dib.w, st.dib.h, st.visible)
            }) else {
                return;
            };
            (None, mem_dc, dib_w, dib_h, was_visible)
        } else {
            let monitors = list_monitors();
            let sc_mon = if !cfg.zone.trim().eq_ignore_ascii_case("custom")
                && cfg.monitor.trim().eq_ignore_ascii_case("auto")
            {
                star_citizen_monitor()
            } else {
                None
            };
            let mon = crate::resolve_overlay_monitor(
                &monitors,
                &cfg.zone,
                &cfg.monitor,
                cfg.custom_x,
                cfg.custom_y,
                sc_mon.as_deref(),
            )
            .unwrap_or_default();
            let (x, y) = cd_overlay::zone_position(
                &cfg.zone,
                mon.work_x,
                mon.work_y,
                mon.work_w,
                mon.work_h,
                dib_w_u32,
                dib_h_u32,
                cfg.custom_x,
                cfg.custom_y,
                mon.scale,
            );

            let Some((mem_dc, dib_w, dib_h, was_visible)) = with_overlay_state_mut(hwnd, |st| {
                st.pos_x = x;
                st.pos_y = y;
                (st.dib.mem_dc, st.dib.w, st.dib.h, st.visible)
            }) else {
                return;
            };
            (Some((x, y)), mem_dc, dib_w, dib_h, was_visible)
        };

        push_layered_win32(hwnd, mem_dc, dib_w, dib_h, pos, alpha);

        if !was_visible {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }

        // Apply/re-apply capture affinity AFTER ShowWindow on hidden -> visible transitions,
        // and only latch `affinity_applied = true` when Win32 reports success.
        let need_affinity = if cfg.exclude_capture && !is_win10_2004_or_newer() {
            false
        } else if !was_visible {
            true
        } else {
            with_overlay_state(hwnd, |st| {
                !st.affinity_applied || st.exclude_capture != cfg.exclude_capture
            })
            .unwrap_or(false)
        };
        if need_affinity {
            let applied = try_apply_overlay_affinity(hwnd, cfg.exclude_capture);
            let _ = with_overlay_state_mut(hwnd, |st| {
                st.exclude_capture = cfg.exclude_capture;
                st.affinity_applied = applied;
            });
        } else if cfg.exclude_capture && !is_win10_2004_or_newer() {
            let _ = with_overlay_state_mut(hwnd, |st| {
                st.exclude_capture = cfg.exclude_capture;
                st.affinity_applied = false;
            });
        }

        let _ = with_overlay_state_mut(hwnd, |st| {
            st.visible = true;
            st.sync_bounds_cache();
        });
        return;
    }

    if let Some(alpha) = alpha_only {
        let push_info = with_overlay_state_mut(hwnd, |st| {
            st.global_alpha = alpha;
            if st.visible {
                Some((st.dib.mem_dc, st.dib.w, st.dib.h))
            } else {
                None
            }
        })
        .flatten();

        if let Some((mem_dc, dib_w, dib_h)) = push_info {
            // Zero-redraw fast path for 60fps ghost fade & OLED dim.
            push_layered_win32(hwnd, mem_dc, dib_w, dib_h, None, alpha);
        }
    }
}

pub fn spawn_overlay_window(tx: Sender<PlatformEvent>) -> WinOverlayHandle {
    let hwnd_atom = Arc::new(AtomicIsize::new(0));
    let shared = Arc::new(Mutex::new(OverlaySharedState {
        pending_frame: None,
        pending_alpha: None,
        pending_hide: false,
    }));
    let bounds = Arc::new(Mutex::new(None));

    let (ready_tx, ready_rx) = mpsc::sync_channel::<isize>(1);
    let hwnd_clone = Arc::clone(&hwnd_atom);
    let shared_clone = Arc::clone(&shared);
    let bounds_clone = Arc::clone(&bounds);

    let thread = thread::Builder::new()
        .name("cd-win-overlay".to_string())
        .spawn(move || {
            run_overlay_message_loop(tx, hwnd_clone, shared_clone, bounds_clone, ready_tx);
        })
        .ok();

    // Wait until the pump thread finishes storing the HWND into `hwnd_atom`.
    let _ = ready_rx.recv();

    WinOverlayHandle {
        hwnd: hwnd_atom,
        shared,
        bounds,
        thread: Mutex::new(thread),
    }
}

fn run_overlay_message_loop(
    tx: Sender<PlatformEvent>,
    hwnd_atom: Arc<AtomicIsize>,
    shared: Arc<Mutex<OverlaySharedState>>,
    bounds: SharedBounds,
    ready_tx: mpsc::SyncSender<isize>,
) {
    let class_name = w!("CargoDeckOverlayV2");
    if !register_window_class(class_name, overlay_wnd_proc) {
        let _ = ready_tx.send(0);
        return;
    }

    let hinstance = current_hinstance();
    let ex_style = WS_EX_LAYERED
        | WS_EX_TOPMOST
        | WS_EX_NOACTIVATE
        | WS_EX_TOOLWINDOW
        | WS_EX_TRANSPARENT;

    // SAFETY: Borderless layered popup window owned by this dedicated message-pump thread.
    let hwnd = unsafe {
        match CreateWindowExW(
            ex_style,
            class_name,
            w!("Cargo Deck Overlay"),
            WS_POPUP,
            0,
            0,
            2,
            2,
            HWND::default(),
            HMENU::default(),
            hinstance,
            None,
        ) {
            Ok(h) if !h.is_invalid() => h,
            _ => {
                let _ = ready_tx.send(0);
                return;
            }
        }
    };

    // SAFETY: Loading standard system cursors for unlocked hover feedback.
    let (cursor_hand, cursor_move) = unsafe {
        (
            LoadCursorW(HINSTANCE::default(), IDC_HAND).unwrap_or_default(),
            LoadCursorW(HINSTANCE::default(), IDC_SIZEALL).unwrap_or_default(),
        )
    };

    let state = Box::new(RefCell::new(OverlayWndState {
        tx,
        shared,
        bounds,
        dib: DibSurface::default(),
        pos_x: 0,
        pos_y: 0,
        visible: false,
        is_dragging: false,
        click_through: true,
        exclude_capture: true,
        affinity_applied: false,
        global_alpha: 255,
        hit_zones: Vec::new(),
        cursor_hand,
        cursor_move,
    }));

    // SAFETY: State pointer is freed in `WM_NCDESTROY`.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
    }

    let raw = hwnd.0 as isize;
    hwnd_atom.store(raw, Ordering::Release);
    OVERLAY_HWND.store(raw, Ordering::Release);
    let _ = ready_tx.send(raw);

    let mut msg = MSG::default();
    // SAFETY: Dedicated Win32 message loop (`> 0` exits on both `WM_QUIT` (0) and error (-1)).
    unsafe {
        while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    OVERLAY_HWND.compare_exchange(raw, 0, Ordering::AcqRel, Ordering::Acquire).ok();
    hwnd_atom.store(0, Ordering::Release);
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Never steal focus from Star Citizen on mouse clicks!
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }

    if GetWindowLongPtrW(hwnd, GWLP_USERDATA) == 0 {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    if msg == WM_NCDESTROY {
        let raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
        if raw != 0 {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let boxed = Box::from_raw(raw as *mut RefCell<OverlayWndState>);
            drop(boxed);
        }
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    if msg == WM_CLOSE {
        let _ = DestroyWindow(hwnd);
        return LRESULT(0);
    }

    if msg == WM_DESTROY {
        let old_dib = with_overlay_state_mut(hwnd, |st| {
            st.visible = false;
            st.sync_bounds_cache();
            st.dib.take()
        });
        drop(old_dib);
        PostQuitMessage(0);
        return LRESULT(0);
    }

    if msg == WM_APP_OVL_SYNC {
        handle_overlay_sync(hwnd);
        return LRESULT(0);
    }

    if msg == WM_DPICHANGED || msg == WM_DISPLAYCHANGE {
        if let Some(tx) = with_overlay_state(hwnd, |st| st.tx.clone()) {
            let _ = tx.send(PlatformEvent::DisplaysChanged);
        }
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    if msg == WM_LBUTTONDOWN {
        let px = get_x_lparam(lparam);
        let py = get_y_lparam(lparam);

        enum ClickAction {
            Ignore,
            Hit(Sender<PlatformEvent>, String, String),
            Drag,
        }

        // Borrow state briefly and release BEFORE sending events or entering the modal
        // `WM_NCLBUTTONDOWN` drag loop so re-entrant callbacks cannot alias state.
        let action = with_overlay_state(hwnd, |st| {
            if st.click_through {
                ClickAction::Ignore
            } else if let Some(hz) = find_hit_zone(&st.hit_zones, px, py) {
                ClickAction::Hit(st.tx.clone(), hz.cmd.clone(), hz.id.clone())
            } else {
                ClickAction::Drag
            }
        })
        .unwrap_or(ClickAction::Ignore);

        match action {
            ClickAction::Ignore => return LRESULT(0),
            ClickAction::Hit(tx, cmd, id) => {
                let _ = tx.send(PlatformEvent::OverlayHit { cmd, id });
                return LRESULT(0);
            }
            ClickAction::Drag => {
                let mut before = RECT::default();
                let had_before = GetWindowRect(hwnd, &mut before).is_ok();
                let _ = ReleaseCapture();
                let _ = with_overlay_state_mut(hwnd, |st| {
                    st.is_dragging = true;
                });
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
                let _ = with_overlay_state_mut(hwnd, |st| {
                    st.is_dragging = false;
                });

                // `with_overlay_state_mut` re-fetches `GWLP_USERDATA` after the modal drag loop
                // in case the window closed during drag.
                if had_before {
                    let mut after = RECT::default();
                    if GetWindowRect(hwnd, &mut after).is_ok()
                        && ((after.left - before.left).abs() >= 3
                            || (after.top - before.top).abs() >= 3)
                    {
                        let tx = with_overlay_state_mut(hwnd, |st| {
                            st.pos_x = after.left;
                            st.pos_y = after.top;
                            st.sync_bounds_cache();
                            st.tx.clone()
                        });
                        if let Some(tx) = tx {
                            let _ = tx.send(PlatformEvent::OverlayMoved {
                                x: after.left,
                                y: after.top,
                            });
                        }
                    }
                }
                return LRESULT(0);
            }
        }
    }

    if msg == WM_MOUSEMOVE || msg == WM_SETCURSOR {
        let click_through = with_overlay_state(hwnd, |st| st.click_through).unwrap_or(true);
        if !click_through {
            let mut pt = POINT::default();
            let mut wr = RECT::default();
            if GetCursorPos(&mut pt).is_ok() && GetWindowRect(hwnd, &mut wr).is_ok() {
                let lx = pt.x - wr.left;
                let ly = pt.y - wr.top;
                let cursor = with_overlay_state(hwnd, |st| {
                    if find_hit_zone(&st.hit_zones, lx, ly).is_some() {
                        st.cursor_hand
                    } else {
                        st.cursor_move
                    }
                })
                .unwrap_or_default();
                if !cursor.is_invalid() {
                    SetCursor(cursor);
                    if msg == WM_SETCURSOR {
                        return LRESULT(1);
                    }
                }
            }
        }
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}

// ---------------------------------------------------------------------------
// 3. Win32 GDI & PrintWindow Screen Capture
// ---------------------------------------------------------------------------

struct ScWindowCandidate {
    hwnd: HWND,
    area: i64,
}

fn is_window_cloaked(hwnd: HWND) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    let mut cloaked: u32 = 0;
    // SAFETY: Queries DWM cloaked bitmask (`DWMWA_CLOAKED`) as a `u32`.
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast::<c_void>(),
            size_of::<u32>() as u32,
        )
        .is_ok()
    };
    ok && cloaked != 0
}

#[allow(clippy::too_many_arguments)]
fn clamp_rect_to_bounds(
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    bx: i32,
    by: i32,
    bw: i32,
    bh: i32,
) -> Option<(i32, i32, i32, i32)> {
    if bw <= 0 || bh <= 0 {
        let w = right.saturating_sub(left);
        let h = bottom.saturating_sub(top);
        return (w >= MIN_CAPTURE_W && h >= MIN_CAPTURE_H).then_some((left, top, w, h));
    }
    let bx2 = bx.saturating_add(bw);
    let by2 = by.saturating_add(bh);
    let cl = left.clamp(bx, bx2);
    let ct = top.clamp(by, by2);
    let cr = right.clamp(bx, bx2);
    let cb = bottom.clamp(by, by2);
    let w = cr.saturating_sub(cl);
    let h = cb.saturating_sub(ct);
    (w >= MIN_CAPTURE_W && h >= MIN_CAPTURE_H).then_some((cl, ct, w, h))
}

fn max_luma_thumb(img: &image::RgbImage) -> u8 {
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return 0;
    }
    // Skip top titlebar/chrome strip and sample centered interior grid cells so a bright
    // window frame or 1-2 stray cursor/artifact pixels never mask a black DirectX/Vulkan frame.
    let y0 = (h / 12).min(48);
    let y_span = h.saturating_sub(y0).max(1);
    let cols = 32u32.min(w);
    let rows = 18u32.min(y_span);
    let mut non_black = 0u32;
    let mut max_sig = 0u8;
    for gy in 0..rows {
        let y = (y0
            + (((u64::from(gy) * 2 + 1) * u64::from(y_span)) / (u64::from(rows) * 2)) as u32)
            .min(h - 1);
        for gx in 0..cols {
            let x = ((((u64::from(gx) * 2 + 1) * u64::from(w)) / (u64::from(cols) * 2)) as u32)
                .min(w - 1);
            let p = img.get_pixel(x, y);
            let luma =
                ((u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114) / 1000)
                    as u8;
            let max_ch = p[0].max(p[1]).max(p[2]);
            if luma >= 8 || max_ch >= 12 {
                non_black += 1;
                max_sig = max_sig.max(luma.max(max_ch));
            }
        }
    }
    if non_black >= 3 { max_sig } else { 0 }
}

unsafe extern "system" fn enum_sc_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if lparam.0 == 0 || hwnd.is_invalid() {
        return TRUE;
    }
    if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || is_window_cloaked(hwnd) {
        return TRUE;
    }
    let mut r = RECT::default();
    if GetWindowRect(hwnd, &mut r).is_err() {
        return TRUE;
    }
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    if w < 320 || h < 200 {
        return TRUE;
    }
    if !is_star_citizen_hwnd(hwnd) {
        return TRUE;
    }
    let area = i64::from(w) * i64::from(h);
    let best = &mut *(lparam.0 as *mut ScWindowCandidate);
    if area > best.area {
        best.hwnd = hwnd;
        best.area = area;
    }
    TRUE
}

fn find_star_citizen_window() -> Option<HWND> {
    // Fast path: CryENGINE top-level window class.
    // SAFETY: Standard Win32 window queries.
    unsafe {
        if let Ok(hwnd) = FindWindowW(w!("CryENGINE"), PCWSTR::null()) {
            if !hwnd.is_invalid()
                && IsWindowVisible(hwnd).as_bool()
                && !IsIconic(hwnd).as_bool()
                && !is_window_cloaked(hwnd)
                && is_star_citizen_hwnd(hwnd)
            {
                let mut r = RECT::default();
                if GetWindowRect(hwnd, &mut r).is_ok()
                    && (r.right - r.left) >= 320
                    && (r.bottom - r.top) >= 200
                {
                    return Some(hwnd);
                }
            }
        }

        // Fallback when class name differs or multiple CryENGINE windows exist: pick largest visible SC window.
        let mut best = ScWindowCandidate {
            hwnd: HWND::default(),
            area: 0,
        };
        let _ = EnumWindows(
            Some(enum_sc_window_proc),
            LPARAM(&mut best as *mut ScWindowCandidate as isize),
        );
        if best.area > 0 && !best.hwnd.is_invalid() {
            Some(best.hwnd)
        } else {
            None
        }
    }
}

fn capture_rect_for_window(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
    // SAFETY: Checks visibility/cloaking, reads DWM extended frame bounds with fallback to
    // `GetWindowRect`, and clamps to virtual desktop metrics.
    unsafe {
        if hwnd.is_invalid()
            || !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || is_window_cloaked(hwnd)
        {
            return None;
        }
        let mut r = RECT::default();
        let dwm_valid = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut r as *mut RECT).cast::<c_void>(),
            size_of::<RECT>() as u32,
        )
        .is_ok()
            && r.right.saturating_sub(r.left) >= MIN_CAPTURE_W
            && r.bottom.saturating_sub(r.top) >= MIN_CAPTURE_H;
        if !dwm_valid && GetWindowRect(hwnd, &mut r).is_err() {
            return None;
        }
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        clamp_rect_to_bounds(r.left, r.top, r.right, r.bottom, vx, vy, vw, vh)
    }
}

fn fallback_screen_rect() -> (i32, i32, i32, i32) {
    // SAFETY: Queries monitor under cursor, falling back to primary screen metrics.
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            if !hmon.is_invalid() {
                let mut mi = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                    let w = mi.rcMonitor.right - mi.rcMonitor.left;
                    let h = mi.rcMonitor.bottom - mi.rcMonitor.top;
                    if w > 0 && h > 0 {
                        return (mi.rcMonitor.left, mi.rcMonitor.top, w, h);
                    }
                }
            }
        }
        let w = GetSystemMetrics(SM_CXSCREEN).max(1);
        let h = GetSystemMetrics(SM_CYSCREEN).max(1);
        (0, 0, w, h)
    }
}

/// Matches a configured `screen` selector against enumerated monitors by device id, name,
/// or 0-based numeric index (consistent with `resolve_overlay_monitor`).
fn find_monitor_by_screen_spec<'a>(monitors: &'a [MonitorInfo], spec: &str) -> Option<&'a MonitorInfo> {
    let trimmed = spec.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("auto")
        || trimmed.eq_ignore_ascii_case("all")
    {
        return None;
    }
    monitors
        .iter()
        .find(|m| m.id.eq_ignore_ascii_case(trimmed) || m.name.eq_ignore_ascii_case(trimmed))
        .or_else(|| trimmed.parse::<usize>().ok().and_then(|i| monitors.get(i)))
}

fn is_desktop_shell_class(class_name: &str) -> bool {
    class_name.eq_ignore_ascii_case("Progman") || class_name.eq_ignore_ascii_case("WorkerW")
}

fn non_own_foreground_window() -> Option<HWND> {
    // SAFETY: Queries foreground HWND, class name, own PID, and overlay HWND without mutating state.
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() {
            return None;
        }
        let mut cls_buf = [0u16; 128];
        let cls_len = GetClassNameW(fg, &mut cls_buf);
        if cls_len > 0 {
            let cls = String::from_utf16_lossy(&cls_buf[..(cls_len as usize).min(cls_buf.len())]);
            if is_desktop_shell_class(&cls) {
                return None;
            }
        }
        let own_pid = GetCurrentProcessId();
        let ovl_raw = OVERLAY_HWND.load(Ordering::Acquire);
        let mut fg_pid: u32 = 0;
        GetWindowThreadProcessId(fg, Some(&mut fg_pid));
        if fg_pid != own_pid
            && (ovl_raw == 0 || fg.0 as isize != ovl_raw)
            && capture_rect_for_window(fg).is_some()
        {
            Some(fg)
        } else {
            None
        }
    }
}

fn resolve_capture_target(screen: &str) -> ((i32, i32, i32, i32), Option<HWND>) {
    let trimmed = screen.trim();
    if trimmed.eq_ignore_ascii_case("all") {
        // SAFETY: Reads virtual desktop bounds across all displays.
        unsafe {
            let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            if w >= MIN_CAPTURE_W && h >= MIN_CAPTURE_H {
                return ((x, y, w, h), None);
            }
        }
    } else if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("auto") {
        let monitors = list_monitors();
        if let Some(m) = find_monitor_by_screen_spec(&monitors, trimmed) {
            let on_monitor = |hwnd: HWND| {
                monitor_device_id_for_window(hwnd)
                    .is_some_and(|dev| dev.eq_ignore_ascii_case(&m.id))
            };
            let target_hwnd = find_star_citizen_window()
                .filter(|&hwnd| on_monitor(hwnd))
                .or_else(|| non_own_foreground_window().filter(|&hwnd| on_monitor(hwnd)));
            return ((m.x, m.y, m.width as i32, m.height as i32), target_hwnd);
        }
    }

    // Default auto mode: foreground window (unless own process/overlay or too small/taskbar)
    // -> Star Citizen window -> monitor under cursor.
    if let Some(fg) = non_own_foreground_window() {
        if let Some(rect) = capture_rect_for_window(fg) {
            return (rect, Some(fg));
        }
    }
    if let Some(sc_hwnd) = find_star_citizen_window() {
        if let Some(rect) = capture_rect_for_window(sc_hwnd) {
            return (rect, Some(sc_hwnd));
        }
    }
    (fallback_screen_rect(), None)
}

fn capture_rect_gdi(left: i32, top: i32, w: i32, h: i32) -> Result<image::RgbImage, String> {
    if w <= 0 || h <= 0 || w > MAX_CAPTURE_DIM || h > MAX_CAPTURE_DIM {
        return Err(format!("invalid capture bounds: {w}x{h}"));
    }

    let pixel_count = (w as usize)
        .checked_mul(h as usize)
        .ok_or_else(|| "capture dimensions overflow".to_string())?;
    let buf_len = pixel_count
        .checked_mul(4)
        .ok_or_else(|| "capture buffer overflow".to_string())?;
    let mut bgra = vec![0u8; buf_len];

    // SAFETY: Every GDI handle is released by its RAII guard, and `old_obj` is restored before drop.
    unsafe {
        let screen_dc = GetDC(HWND::default());
        if screen_dc.is_invalid() {
            return Err("GetDC(screen) failed".to_string());
        }
        let _screen_dc = ScreenDcGuard(screen_dc);

        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_invalid() {
            return Err("CreateCompatibleDC failed".to_string());
        }
        let _mem_dc = MemDcGuard(mem_dc);

        let h_bmp = CreateCompatibleBitmap(screen_dc, w, h);
        if h_bmp.is_invalid() {
            return Err("CreateCompatibleBitmap failed".to_string());
        }
        let _h_bmp = GdiObjGuard(HGDIOBJ(h_bmp.0));

        let old_obj = SelectObject(mem_dc, HGDIOBJ(h_bmp.0));
        if old_obj.is_invalid() || old_obj.0 == (-1isize as *mut c_void) {
            return Err("SelectObject failed".to_string());
        }
        let blt_res = BitBlt(mem_dc, 0, 0, w, h, screen_dc, left, top, SRCCOPY);

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // Top-down BGRA rows.
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let dib_lines = if blt_res.is_ok() {
            // Deselect bitmap before `GetDIBits` per MSDN contract.
            SelectObject(mem_dc, old_obj);
            GetDIBits(
                mem_dc,
                h_bmp,
                0,
                h as u32,
                Some(bgra.as_mut_ptr().cast::<c_void>()),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        } else {
            SelectObject(mem_dc, old_obj);
            0
        };

        if let Err(err) = blt_res {
            return Err(format!("BitBlt failed: {err}"));
        }
        if dib_lines != h {
            return Err(format!("GetDIBits returned {dib_lines} lines, expected {h}"));
        }
    }

    let rgb = bgra_to_rgb(&bgra, w as u32, h as u32)?;
    image::RgbImage::from_raw(w as u32, h as u32, rgb)
        .ok_or_else(|| "failed to assemble RgbImage from GDI buffer".to_string())
}

fn capture_window_printwindow(
    hwnd: HWND,
    clip_left: i32,
    clip_top: i32,
    clip_w: i32,
    clip_h: i32,
) -> Result<image::RgbImage, String> {
    if hwnd.is_invalid() {
        return Err("PrintWindow requires a valid target window".to_string());
    }
    if clip_w <= 0 || clip_h <= 0 || clip_w > MAX_CAPTURE_DIM || clip_h > MAX_CAPTURE_DIM {
        return Err(format!("invalid capture bounds: {clip_w}x{clip_h}"));
    }

    // `PrintWindow` always renders from `GetWindowRect`'s top-left (including invisible DWM
    // shadow borders), so allocate the full window dimensions and crop to the desired screen rect.
    let mut wr = RECT::default();
    // SAFETY: Valid HWND and output `RECT` pointer.
    unsafe {
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return Err("GetWindowRect failed for PrintWindow".to_string());
        }
    }
    let raw_w = wr.right.saturating_sub(wr.left);
    let raw_h = wr.bottom.saturating_sub(wr.top);
    if raw_w <= 0 || raw_h <= 0 {
        return Err(format!("invalid window bounds for PrintWindow: {raw_w}x{raw_h}"));
    }
    let full_w = raw_w.clamp(1, MAX_CAPTURE_DIM);
    let full_h = raw_h.clamp(1, MAX_CAPTURE_DIM);

    let pixel_count = (full_w as usize)
        .checked_mul(full_h as usize)
        .ok_or_else(|| "capture dimensions overflow".to_string())?;
    let buf_len = pixel_count
        .checked_mul(4)
        .ok_or_else(|| "capture buffer overflow".to_string())?;
    let mut bgra = vec![0u8; buf_len];

    // SAFETY: Every GDI handle is released by its RAII guard, and `old_obj` is restored before drop.
    unsafe {
        let screen_dc = GetDC(HWND::default());
        if screen_dc.is_invalid() {
            return Err("GetDC(screen) failed".to_string());
        }
        let _screen_dc = ScreenDcGuard(screen_dc);

        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_invalid() {
            return Err("CreateCompatibleDC failed".to_string());
        }
        let _mem_dc = MemDcGuard(mem_dc);

        let h_bmp = CreateCompatibleBitmap(screen_dc, full_w, full_h);
        if h_bmp.is_invalid() {
            return Err("CreateCompatibleBitmap failed".to_string());
        }
        let _h_bmp = GdiObjGuard(HGDIOBJ(h_bmp.0));

        let old_obj = SelectObject(mem_dc, HGDIOBJ(h_bmp.0));
        if old_obj.is_invalid() || old_obj.0 == (-1isize as *mut c_void) {
            return Err("SelectObject failed".to_string());
        }

        let pw_ok = PrintWindow(hwnd, mem_dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool();

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: full_w,
                biHeight: -full_h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let dib_lines = if pw_ok {
            SelectObject(mem_dc, old_obj);
            GetDIBits(
                mem_dc,
                h_bmp,
                0,
                full_h as u32,
                Some(bgra.as_mut_ptr().cast::<c_void>()),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        } else {
            SelectObject(mem_dc, old_obj);
            0
        };

        if !pw_ok {
            return Err("PrintWindow failed".to_string());
        }
        if dib_lines != full_h {
            return Err(format!(
                "GetDIBits returned {dib_lines} lines, expected {full_h}"
            ));
        }
    }

    let (cx, cy, cw, ch) =
        compute_printwindow_crop(wr.left, wr.top, full_w, full_h, clip_left, clip_top, clip_w, clip_h)
            .unwrap_or((0, 0, full_w as u32, full_h as u32));
    let rgb = bgra_to_rgb_crop(&bgra, full_w as u32, full_h as u32, cx, cy, cw, ch)?;
    image::RgbImage::from_raw(cw, ch, rgb)
        .ok_or_else(|| "failed to assemble RgbImage from PrintWindow buffer".to_string())
}

pub fn capture_screen(method: &str, screen: &str) -> Result<CaptureResult, String> {
    let req_method = method.trim().to_ascii_lowercase();
    match req_method.as_str() {
        "" | "auto" | "gdi" | "printwindow" => {}
        other => return Err(format!("unknown capture backend: {other}")),
    }

    let ((left, top, w, h), target_hwnd) = resolve_capture_target(screen);
    if w <= 0 || h <= 0 || w > MAX_CAPTURE_DIM || h > MAX_CAPTURE_DIM {
        return Err(format!("invalid capture bounds: {w}x{h}"));
    }

    match req_method.as_str() {
        "gdi" => {
            let image = capture_rect_gdi(left, top, w, h)?;
            Ok(CaptureResult {
                image,
                backend: "gdi".to_string(),
            })
        }
        "printwindow" => {
            let Some(hwnd) = target_hwnd else {
                return Err(
                    "PrintWindow requires a window target (switch screen to 'auto' or method to 'gdi')"
                        .to_string(),
                );
            };
            let image = capture_window_printwindow(hwnd, left, top, w, h)?;
            Ok(CaptureResult {
                image,
                backend: "printwindow".to_string(),
            })
        }
        "" | "auto" => match capture_rect_gdi(left, top, w, h) {
            Ok(gdi_img) => {
                if max_luma_thumb(&gdi_img) < 8 {
                    if let Some(hwnd) = target_hwnd {
                        if let Ok(pw_img) = capture_window_printwindow(hwnd, left, top, w, h) {
                            if max_luma_thumb(&pw_img) >= 8 {
                                return Ok(CaptureResult {
                                    image: pw_img,
                                    backend: "printwindow".to_string(),
                                });
                            }
                        }
                    }
                }
                Ok(CaptureResult {
                    image: gdi_img,
                    backend: "gdi".to_string(),
                })
            }
            Err(gdi_err) => {
                if let Some(hwnd) = target_hwnd {
                    if let Ok(pw_img) = capture_window_printwindow(hwnd, left, top, w, h) {
                        return Ok(CaptureResult {
                            image: pw_img,
                            backend: "printwindow".to_string(),
                        });
                    }
                }
                Err(gdi_err)
            }
        },
        _ => unreachable!(),
    }
}

// ---------------------------------------------------------------------------
// 4. Read-Only GetAsyncKeyState Hotkey Poller (100% EAC-safe)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct HotkeyPollConfig {
    scan_vk: i32,
    auto_vk: i32,
    ovl_key_vk: i32,
    lock_key_vk: i32,
    ovl_peek_vk: i32,
    running: bool,
    overlay_visible: bool,
    active_polling: bool,
    capturing_key: bool,
    suppress_once: bool,
}

impl HotkeyPollConfig {
    fn from_config(cfg: &Config, running: bool, overlay_visible: bool, capturing_key: bool) -> Self {
        Self {
            scan_vk: cfg.scan_vk as i32,
            auto_vk: cfg.auto_vk as i32,
            ovl_key_vk: if cfg.ovl_key_vk > 0 { cfg.ovl_key_vk as i32 } else { 0x4F },
            lock_key_vk: if cfg.lock_key_vk > 0 { cfg.lock_key_vk as i32 } else { 0x4C },
            ovl_peek_vk: cfg.ovl_peek_vk as i32,
            running,
            overlay_visible,
            active_polling: running || cfg.overlay || cfg.tel_on || cfg.gamelog || overlay_visible,
            capturing_key,
            suppress_once: capturing_key,
        }
    }

    /// Updates polling config while latching `suppress_once` across keybinding capture and VK changes
    /// so a fast tap (< 120ms poll interval) never misfires the newly bound hotkey on wakeup.
    fn apply_update(
        &mut self,
        cfg: &Config,
        running: bool,
        overlay_visible: bool,
        capturing_key: bool,
    ) {
        let next = Self::from_config(cfg, running, overlay_visible, capturing_key);
        let vk_changed = self.scan_vk != next.scan_vk
            || self.auto_vk != next.auto_vk
            || self.ovl_key_vk != next.ovl_key_vk
            || self.lock_key_vk != next.lock_key_vk
            || self.ovl_peek_vk != next.ovl_peek_vk;
        let suppress = self.suppress_once || self.capturing_key || capturing_key || vk_changed;
        *self = Self {
            suppress_once: suppress,
            ..next
        };
    }

    fn take_poll_snapshot(&mut self) -> Self {
        let snap = self.clone();
        if self.suppress_once && !self.capturing_key {
            self.suppress_once = false;
        }
        snap
    }
}

#[derive(Debug, Default)]
struct HotkeyStateMachine {
    was_scan: bool,
    was_auto: bool,
    was_peeking: bool,
    peek_wait_release: bool,
    was_ovl: bool,
    was_lock: bool,
    was_r: bool,
    was_n: bool,
    was_left: bool,
    was_up: bool,
    was_right: bool,
    was_down: bool,
    was_enter: bool,
}

impl HotkeyStateMachine {
    fn edge(slot: &mut bool, down: bool) -> bool {
        let rising = down && !*slot;
        *slot = down;
        rising
    }

    fn poll<F>(&mut self, cfg: &HotkeyPollConfig, is_down: F) -> Vec<PlatformEvent>
    where
        F: Fn(i32) -> bool,
    {
        let mut out = Vec::new();

        if cfg.capturing_key || cfg.suppress_once {
            // Suppress all hotkeys during/right after keybinding capture or VK change;
            // require key release before the next rising edge.
            self.was_scan = true;
            self.was_auto = true;
            self.was_ovl = true;
            self.was_lock = true;
            self.was_r = true;
            self.was_n = true;
            self.was_left = true;
            self.was_up = true;
            self.was_right = true;
            self.was_down = true;
            self.was_enter = true;
            self.peek_wait_release = true;
            if self.was_peeking {
                self.was_peeking = false;
                out.push(PlatformEvent::HotkeyPeek(false));
            }
            return out;
        }

        // Hold-to-Peek: standalone key with no Ctrl/Alt modifiers.
        let peek_key_down = cfg.ovl_peek_vk > 0 && is_down(cfg.ovl_peek_vk);
        let any_mod = is_down(VK_LCONTROL)
            || is_down(VK_RCONTROL)
            || is_down(VK_LMENU)
            || is_down(VK_RMENU);
        if !peek_key_down {
            self.peek_wait_release = false;
        } else if any_mod && !self.was_peeking {
            self.peek_wait_release = true;
        }
        let peeking = peek_key_down && !any_mod && !self.peek_wait_release;
        if peeking != self.was_peeking {
            self.was_peeking = peeking;
            out.push(PlatformEvent::HotkeyPeek(peeking));
        }

        // Left Ctrl without Left/Right Alt (excludes AltGr).
        // Latch `was_scan`/`was_auto` while Alt/AltGr + key are held so lifting Alt/AltGr
        // slightly before releasing the key never synthesizes a false rising edge.
        let any_alt = is_down(VK_LMENU) || is_down(VK_RMENU);
        let lctrl_only = is_down(VK_LCONTROL) && !any_alt;
        let scan_key_down = cfg.scan_vk > 0 && is_down(cfg.scan_vk);
        let auto_key_down = cfg.auto_vk > 0 && is_down(cfg.auto_vk);
        let auto_edge = if any_alt && auto_key_down {
            self.was_auto = true;
            false
        } else {
            Self::edge(&mut self.was_auto, lctrl_only && auto_key_down)
        };
        let scan_edge = if any_alt && scan_key_down {
            self.was_scan = true;
            false
        } else {
            Self::edge(&mut self.was_scan, lctrl_only && scan_key_down)
        };
        if cfg.running {
            if auto_edge {
                out.push(PlatformEvent::HotkeyAuto);
            }
            if scan_edge {
                out.push(PlatformEvent::HotkeyScan);
            }
        }

        // Left Ctrl + Left Alt excluding Right Alt / AltGr.
        let combo = is_down(VK_LCONTROL) && is_down(VK_LMENU) && !is_down(VK_RMENU);
        let ovl_vk = if cfg.ovl_key_vk > 0 { cfg.ovl_key_vk } else { 0x4F };
        let lock_vk = if cfg.lock_key_vk > 0 { cfg.lock_key_vk } else { 0x4C };

        if Self::edge(&mut self.was_ovl, combo && is_down(ovl_vk)) {
            out.push(PlatformEvent::HotkeyToggleOverlay);
        }
        if Self::edge(&mut self.was_lock, combo && is_down(lock_vk)) {
            out.push(PlatformEvent::HotkeyToggleLock);
        }

        let k_r = Self::edge(&mut self.was_r, combo && is_down(VK_R));
        let k_n = Self::edge(&mut self.was_n, combo && is_down(VK_N));
        let k_left = Self::edge(&mut self.was_left, combo && is_down(VK_LEFT));
        let k_up = Self::edge(&mut self.was_up, combo && is_down(VK_UP));
        let k_right = Self::edge(&mut self.was_right, combo && is_down(VK_RIGHT));
        let k_down = Self::edge(&mut self.was_down, combo && is_down(VK_DOWN));
        let k_enter = Self::edge(&mut self.was_enter, combo && is_down(VK_RETURN));

        if cfg.overlay_visible {
            if k_r {
                out.push(PlatformEvent::HotkeyPicker);
            }
            if k_n {
                out.push(PlatformEvent::HotkeyReplan);
            }
            if k_left {
                out.push(PlatformEvent::HotkeyPrev);
            }
            if k_up {
                out.push(PlatformEvent::HotkeyUp);
            }
            if k_right {
                out.push(PlatformEvent::HotkeyNext);
            }
            if k_down {
                out.push(PlatformEvent::HotkeyDown);
            }
            if k_enter {
                out.push(PlatformEvent::HotkeyEnter);
            }
        }

        out
    }
}

pub struct WinHotkeyHandle {
    config: Arc<Mutex<HotkeyPollConfig>>,
    stopped: Arc<AtomicBool>,
    uipi_blocked: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl WinHotkeyHandle {
    pub fn update_config(
        &self,
        cfg: &Config,
        running: bool,
        overlay_visible: bool,
        capturing_key: bool,
    ) {
        let mut guard = lock_or_recover(&self.config);
        guard.apply_update(cfg, running, overlay_visible, capturing_key);
    }

    pub fn backend_status(&self) -> String {
        if self.uipi_blocked.load(Ordering::Acquire) {
            "win32-uipi".to_string()
        } else {
            "win32-polling (EAC-safe)".to_string()
        }
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(th) = lock_or_recover(&self.thread).take() {
            if th.thread().id() != thread::current().id() {
                join_with_timeout(th, Duration::from_millis(300));
            }
        }
    }
}

impl Drop for WinHotkeyHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

#[inline]
fn key_down(vk: i32) -> bool {
    if vk <= 0 || vk > 255 {
        return false;
    }
    // SAFETY: Read-only Win32 key state query (zero hooks, zero `RegisterHotKey`).
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

pub fn spawn_hotkeys(cfg: &Config, tx: Sender<PlatformEvent>) -> WinHotkeyHandle {
    let config = Arc::new(Mutex::new(HotkeyPollConfig::from_config(
        cfg, false, false, false,
    )));
    let stopped = Arc::new(AtomicBool::new(false));
    let uipi_blocked = Arc::new(AtomicBool::new(false));
    let cfg_clone = Arc::clone(&config);
    let stop_clone = Arc::clone(&stopped);
    let uipi_clone = Arc::clone(&uipi_blocked);

    let thread = thread::Builder::new()
        .name("cd-win-hotkeys".to_string())
        .spawn(move || {
            let mut sm = HotkeyStateMachine::default();
            let mut last_fg_raw: isize = 0;
            // `WM_NULL` is explicitly exempt from Win32 UIPI filtering; register a private probe
            // message so `PostMessageW` reliably returns `ERROR_ACCESS_DENIED` against elevated SC.
            // SAFETY: Static NUL-terminated UTF-16 message name.
            let uipi_probe_msg: u32 = unsafe {
                let m = RegisterWindowMessageW(w!("CargoDeckScanner_UipiProbe"));
                if m != 0 { m } else { WM_APP + 0x7F0 }
            };
            while !stop_clone.load(Ordering::Acquire) {
                // SAFETY: Read-only foreground HWND check; probes UIPI once per foreground change to SC.
                unsafe {
                    let fg = GetForegroundWindow();
                    let fg_raw = fg.0 as isize;
                    if fg_raw != last_fg_raw {
                        last_fg_raw = fg_raw;
                        if !fg.is_invalid() && is_star_citizen_hwnd(fg) {
                            let blocked =
                                match PostMessageW(fg, uipi_probe_msg, WPARAM(0), LPARAM(0)) {
                                    Ok(()) => false,
                                    Err(err) => {
                                        err.code() == ERROR_ACCESS_DENIED.to_hresult()
                                            || GetLastError() == ERROR_ACCESS_DENIED
                                    }
                                };
                            uipi_clone.store(blocked, Ordering::Release);
                        }
                    }
                }
                let snap = lock_or_recover(&cfg_clone).take_poll_snapshot();
                let events = sm.poll(&snap, key_down);
                for ev in events {
                    if tx.send(ev).is_err() {
                        return;
                    }
                }
                let sleep_ms = if snap.active_polling { 20 } else { 50 };
                thread::sleep(Duration::from_millis(sleep_ms));
            }
        })
        .ok();

    WinHotkeyHandle {
        config,
        stopped,
        uipi_blocked,
        thread: Mutex::new(thread),
    }
}

// ---------------------------------------------------------------------------
// 5. Win32 System Tray
// ---------------------------------------------------------------------------

pub struct WinTrayHandle {
    hwnd: Arc<AtomicIsize>,
    state: Arc<Mutex<TrayState>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl WinTrayHandle {
    pub fn update(&self, state: TrayState) {
        *lock_or_recover(&self.state) = state;
    }

    pub fn close(&self) {
        let raw = self.hwnd.swap(0, Ordering::AcqRel);
        if raw != 0 {
            let hwnd = HWND(raw as *mut c_void);
            // SAFETY: Exit any open `TrackPopupMenu` modal loop (`WM_CANCELMODE`) before
            // posting `WM_CLOSE` so `NIM_DELETE` runs and `thread.join()` never hangs.
            unsafe {
                let _ = PostMessageW(hwnd, WM_CANCELMODE, WPARAM(0), LPARAM(0));
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(th) = lock_or_recover(&self.thread).take() {
            if th.thread().id() != thread::current().id() {
                join_with_timeout(th, Duration::from_millis(300));
            }
        }
    }
}

impl Drop for WinTrayHandle {
    fn drop(&mut self) {
        self.close();
    }
}

struct TrayWndState {
    tx: Sender<PlatformEvent>,
    tray_state: Arc<Mutex<TrayState>>,
    icon: HICON,
    taskbar_created_msg: u32,
}

fn tray_label(lang: Lang, key: &str, fallback: &'static str) -> &'static str {
    let val = cd_core::i18n::t(lang, key);
    if val.is_empty() { fallback } else { val }
}

fn load_app_icon() -> HICON {
    let hinst = current_hinstance();
    // Win32 MAKEINTRESOURCEW(1): integer resource ID 1 encoded as a non-dereferenceable PCWSTR.
    let res_id_1 = PCWSTR(std::ptr::without_provenance::<u16>(1));
    // SAFETY: Try embedded resource icon ID 1 first, then fallback to default system icon.
    unsafe {
        if let Ok(icon) = LoadIconW(hinst, res_id_1) {
            if !icon.is_invalid() {
                return icon;
            }
        }
        LoadIconW(HINSTANCE::default(), IDI_APPLICATION).unwrap_or_default()
    }
}

fn add_tray_icon(hwnd: HWND, icon: HICON) {
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_APP_TRAY_CALLBACK,
        hIcon: icon,
        ..Default::default()
    };
    write_wide_fixed(&mut nid.szTip, "SC CargoDeck Capture");
    // SAFETY: Standard Shell_NotifyIconW registration for this thread's HWND.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    // SAFETY: Removes the tray icon registered with `uID = 1`.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn show_tray_balloon(hwnd: HWND, title: &str, body: &str) {
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_INFO,
        ..Default::default()
    };
    write_wide_fixed(&mut nid.szInfoTitle, title);
    write_wide_fixed(&mut nid.szInfo, body);
    // SAFETY: Updates balloon tip on our active tray icon.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn append_menu_item(hmenu: HMENU, id: u32, label: &str, checked: Option<bool>) {
    let flags = match checked {
        Some(true) => MF_STRING | MF_CHECKED,
        Some(false) => MF_STRING | MF_UNCHECKED,
        None => MF_STRING,
    };
    let wide = to_wide_null(label);
    // SAFETY: Valid menu handle and NUL-terminated UTF-16 label.
    unsafe {
        let _ = AppendMenuW(hmenu, flags, id as usize, PCWSTR(wide.as_ptr()));
    }
}

fn show_tray_menu(hwnd: HWND, state: &TrayState, tx: &Sender<PlatformEvent>) {
    // SAFETY: Creates, tracks, and destroys a transient Win32 popup menu on the tray thread.
    unsafe {
        let Ok(hmenu) = CreatePopupMenu() else {
            return;
        };
        let lang = state.lang;
        append_menu_item(hmenu, ID_TRAY_OPEN, tray_label(lang, "tray_open", "Open"), None);
        append_menu_item(hmenu, ID_TRAY_SCAN, tray_label(lang, "scan_now", "Scan now"), None);
        append_menu_item(
            hmenu,
            ID_TRAY_AUTO,
            tray_label(lang, "auto", "Auto mode"),
            Some(state.auto_mode),
        );
        append_menu_item(
            hmenu,
            ID_TRAY_TOPMOST,
            tray_label(lang, "tray_pin", "Always on top"),
            Some(state.topmost),
        );
        append_menu_item(
            hmenu,
            ID_TRAY_COMPACT,
            tray_label(lang, "tray_compact", "Compact mode"),
            Some(state.compact),
        );
        append_menu_item(
            hmenu,
            ID_TRAY_OVERLAY,
            tray_label(lang, "ov_tray", "Overlay"),
            Some(state.overlay_on),
        );
        append_menu_item(
            hmenu,
            ID_TRAY_LOCK,
            tray_label(lang, "tray_lock", "Lock overlay"),
            Some(state.overlay_locked),
        );
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
        append_menu_item(hmenu, ID_TRAY_QUIT, tray_label(lang, "tray_quit", "Quit"), None);

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // MSDN requirement: foreground window before TrackPopupMenu so clicking outside dismisses it.
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            hmenu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        )
        .0 as u32;
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(hmenu);

        if let Some(ev) = tray_command_to_event(cmd) {
            let _ = tx.send(ev);
        }
    }
}

fn tray_command_to_event(cmd: u32) -> Option<PlatformEvent> {
    match cmd {
        ID_TRAY_OPEN => Some(PlatformEvent::TrayOpen),
        ID_TRAY_SCAN => Some(PlatformEvent::TrayScan),
        ID_TRAY_AUTO => Some(PlatformEvent::TrayToggleAuto),
        ID_TRAY_TOPMOST => Some(PlatformEvent::TrayToggleTopmost),
        ID_TRAY_COMPACT => Some(PlatformEvent::TrayToggleCompact),
        ID_TRAY_OVERLAY => Some(PlatformEvent::TrayToggleOverlay),
        ID_TRAY_LOCK => Some(PlatformEvent::TrayToggleLock),
        ID_TRAY_QUIT => Some(PlatformEvent::TrayQuit),
        _ => None,
    }
}

pub fn spawn_tray(initial: TrayState, tx: Sender<PlatformEvent>) -> WinTrayHandle {
    let hwnd_atom = Arc::new(AtomicIsize::new(0));
    let state = Arc::new(Mutex::new(initial));
    let (ready_tx, ready_rx) = mpsc::sync_channel::<isize>(1);

    let hwnd_clone = Arc::clone(&hwnd_atom);
    let state_clone = Arc::clone(&state);

    let thread = thread::Builder::new()
        .name("cd-win-tray".to_string())
        .spawn(move || {
            run_tray_message_loop(tx, hwnd_clone, state_clone, ready_tx);
        })
        .ok();

    // Wait until the tray pump thread finishes storing the HWND into `hwnd_atom`.
    let _ = ready_rx.recv();

    WinTrayHandle {
        hwnd: hwnd_atom,
        state,
        thread: Mutex::new(thread),
    }
}

fn run_tray_message_loop(
    tx: Sender<PlatformEvent>,
    hwnd_atom: Arc<AtomicIsize>,
    tray_state: Arc<Mutex<TrayState>>,
    ready_tx: mpsc::SyncSender<isize>,
) {
    let class_name = w!("CargoDeckTrayV2");
    if !register_window_class(class_name, tray_wnd_proc) {
        let _ = ready_tx.send(0);
        return;
    }

    let hinstance = current_hinstance();
    // SAFETY: Hidden top-level window for system tray callbacks and Explorer TaskbarCreated broadcasts.
    let hwnd = unsafe {
        match CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class_name,
            w!("CargoDeck Tray"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            HWND::default(),
            HMENU::default(),
            hinstance,
            None,
        ) {
            Ok(h) if !h.is_invalid() => h,
            _ => {
                let _ = ready_tx.send(0);
                return;
            }
        }
    };

    let icon = load_app_icon();
    // SAFETY: Static ASCII/UTF-16 TaskbarCreated broadcast name.
    let taskbar_created_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    if taskbar_created_msg != 0 {
        // Allow Explorer's TaskbarCreated broadcast across UIPI elevation boundaries.
        // SAFETY: Valid tray HWND and registered broadcast message ID.
        unsafe {
            let _ = ChangeWindowMessageFilterEx(hwnd, taskbar_created_msg, MSGFLT_ALLOW, None);
        }
    }
    let wnd_state = Box::new(TrayWndState {
        tx,
        tray_state,
        icon,
        taskbar_created_msg,
    });

    // SAFETY: Reclaimed on `WM_NCDESTROY`.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(wnd_state) as isize);
    }

    add_tray_icon(hwnd, icon);

    let raw = hwnd.0 as isize;
    hwnd_atom.store(raw, Ordering::Release);
    TRAY_HWND.store(raw, Ordering::Release);
    let _ = ready_tx.send(raw);

    let mut msg = MSG::default();
    // SAFETY: Dedicated tray Win32 message pump (`> 0` exits on both `WM_QUIT` (0) and error (-1)).
    unsafe {
        while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    TRAY_HWND.compare_exchange(raw, 0, Ordering::AcqRel, Ordering::Acquire).ok();
    hwnd_atom.store(0, Ordering::Release);
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    if raw == 0 {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    if msg == WM_NCDESTROY {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Box::from_raw(raw as *mut TrayWndState));
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    if msg == WM_CLOSE {
        let _ = DestroyWindow(hwnd);
        return LRESULT(0);
    }

    if msg == WM_DESTROY {
        remove_tray_icon(hwnd);
        PostQuitMessage(0);
        return LRESULT(0);
    }

    if msg == WM_APP_TRAY_NOTIFY {
        if let Some((title, body)) = lock_or_recover(&PENDING_BALLOON).take() {
            show_tray_balloon(hwnd, &title, &body);
        }
        return LRESULT(0);
    }

    if msg == WM_APP_TRAY_CALLBACK {
        let event_msg = (lparam.0 & 0xFFFF) as u32;
        if event_msg == WM_LBUTTONDBLCLK {
            let state = &*(raw as *const TrayWndState);
            let _ = state.tx.send(PlatformEvent::TrayOpen);
            return LRESULT(0);
        }
        if event_msg == WM_RBUTTONUP || event_msg == WM_CONTEXTMENU {
            // Snapshot state & clone Sender before entering modal `TrackPopupMenu` loop.
            let (snap, tx) = {
                let state = &*(raw as *const TrayWndState);
                (lock_or_recover(&state.tray_state).clone(), state.tx.clone())
            };
            show_tray_menu(hwnd, &snap, &tx);
            return LRESULT(0);
        }
        return LRESULT(0);
    }

    let taskbar_msg = {
        let state = &*(raw as *const TrayWndState);
        (state.taskbar_created_msg, state.icon)
    };
    if taskbar_msg.0 != 0 && msg == taskbar_msg.0 {
        add_tray_icon(hwnd, taskbar_msg.1);
        return LRESULT(0);
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}

// ---------------------------------------------------------------------------
// 6. Monitors, Focus, Cursor, Audio, Autostart, URL, Notification, DWM Theme
// ---------------------------------------------------------------------------

unsafe extern "system" fn enum_monitor_proc(
    hmon: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> BOOL {
    if data.0 == 0 {
        return TRUE;
    }
    let list = &mut *(data.0 as *mut Vec<MonitorInfo>);
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;

    if !GetMonitorInfoW(hmon, &mut mi.monitorInfo as *mut MONITORINFO).as_bool() {
        return TRUE;
    }

    let device = utf16_to_string(&mi.szDevice);
    let id = if device.is_empty() {
        format!("display-{}", list.len() + 1)
    } else {
        device.clone()
    };
    let primary = (mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
    let short_name = id.trim_start_matches(r"\\.\");
    let name = if primary {
        format!("{short_name} (Primary)")
    } else {
        short_name.to_string()
    };

    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    let scale = if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
        && dpi_x > 0
    {
        (dpi_x as f32 / 96.0).clamp(0.5, 4.0)
    } else {
        1.0
    };

    let rc = mi.monitorInfo.rcMonitor;
    let wk = mi.monitorInfo.rcWork;
    list.push(MonitorInfo {
        id,
        name,
        x: rc.left,
        y: rc.top,
        width: (rc.right - rc.left).max(0) as u32,
        height: (rc.bottom - rc.top).max(0) as u32,
        work_x: wk.left,
        work_y: wk.top,
        work_w: (wk.right - wk.left).max(0) as u32,
        work_h: (wk.bottom - wk.top).max(0) as u32,
        scale,
        primary,
    });
    TRUE
}

pub fn list_monitors() -> Vec<MonitorInfo> {
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    // SAFETY: `monitors` stays alive on the stack for the full synchronous `EnumDisplayMonitors` call.
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(enum_monitor_proc),
            LPARAM(&mut monitors as *mut Vec<MonitorInfo> as isize),
        );
    }
    if monitors.is_empty() {
        monitors.push(MonitorInfo::default());
    }
    monitors
}

fn matches_star_citizen_window_fallback(class_name: &str, title: &str) -> bool {
    class_name.trim().eq_ignore_ascii_case("cryengine")
        && title.to_ascii_lowercase().contains("star citizen")
}

fn is_star_citizen_hwnd(hwnd: HWND) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    // SAFETY: Opens target PID with minimal query rights and reads its image path,
    // falling back to zero-handle class/title matching when UIPI blocks `OpenProcess`.
    unsafe {
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return false;
        }
        if let Ok(proc_handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let _guard = HandleGuard(proc_handle);
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            if QueryFullProcessImageNameW(
                proc_handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok()
            {
                let n = (len as usize).min(buf.len());
                let path = String::from_utf16_lossy(&buf[..n]);
                return is_star_citizen_exe_path(&path);
            }
        }

        // Elevated StarCitizen.exe rejects OpenProcess from a standard process; verify
        // both CryENGINE window class and Star Citizen title without opening any handle.
        let mut cls_buf = [0u16; 128];
        let cls_len = GetClassNameW(hwnd, &mut cls_buf);
        if cls_len <= 0 {
            return false;
        }
        let mut title_buf = [0u16; 256];
        let title_len = GetWindowTextW(hwnd, &mut title_buf);
        if title_len <= 0 {
            return false;
        }
        let cls = String::from_utf16_lossy(&cls_buf[..(cls_len as usize).min(cls_buf.len())]);
        let title =
            String::from_utf16_lossy(&title_buf[..(title_len as usize).min(title_buf.len())]);
        matches_star_citizen_window_fallback(&cls, &title)
    }
}

pub fn is_star_citizen_foreground() -> bool {
    // SAFETY: Queries current foreground window visibility, cloaking, and process image name.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid()
            || !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || is_window_cloaked(hwnd)
        {
            return false;
        }
        is_star_citizen_hwnd(hwnd)
    }
}

fn monitor_device_id_for_window(hwnd: HWND) -> Option<String> {
    if hwnd.is_invalid() {
        return None;
    }
    // SAFETY: Queries monitor device name (`\\.\DISPLAYn`) hosting `hwnd`.
    unsafe {
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if hmon.is_invalid() {
            return None;
        }
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(hmon, &mut mi.monitorInfo as *mut MONITORINFO).as_bool() {
            return None;
        }
        let dev = utf16_to_string(&mi.szDevice);
        if dev.is_empty() { None } else { Some(dev) }
    }
}

pub fn star_citizen_monitor() -> Option<String> {
    // SAFETY: Resolves the monitor device name for the Star Citizen window.
    let target = unsafe {
        let fg = GetForegroundWindow();
        if !fg.is_invalid()
            && IsWindowVisible(fg).as_bool()
            && !IsIconic(fg).as_bool()
            && !is_window_cloaked(fg)
            && is_star_citizen_hwnd(fg)
        {
            fg
        } else {
            find_star_citizen_window()?
        }
    };
    monitor_device_id_for_window(target)
}

pub fn cursor_position() -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    // SAFETY: Valid output `POINT` pointer.
    unsafe { GetCursorPos(&mut pt).ok().map(|()| (pt.x, pt.y)) }
}

fn run_audio_worker(rx: mpsc::Receiver<Vec<u8>>) {
    while let Ok(wav) = rx.recv() {
        if wav.len() < 44 {
            continue;
        }
        let aligned = bytes_to_aligned_u16(&wav);
        // SAFETY: `aligned` stays alive for the full synchronous `PlaySoundW` call on this dedicated OS thread.
        unsafe {
            let _ = PlaySoundW(
                PCWSTR(aligned.as_ptr()),
                HMODULE::default(),
                SND_MEMORY | SND_SYNC | SND_NODEFAULT,
            );
        }
    }
}

fn audio_sender() -> Option<&'static mpsc::SyncSender<Vec<u8>>> {
    AUDIO_TX
        .get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(4);
            match thread::Builder::new()
                .name("cd-win-audio".to_string())
                .spawn(move || run_audio_worker(rx))
            {
                Ok(_) => Some(tx),
                Err(err) => {
                    warn!("Failed to spawn Windows audio worker thread: {err}");
                    None
                }
            }
        })
        .as_ref()
}

pub fn play_wav_async(wav: Vec<u8>) {
    if wav.len() < 44 {
        return;
    }
    if let Some(tx) = audio_sender() {
        // Non-blocking enqueue so callers/Tokio workers never stall on audio playback.
        let _ = tx.try_send(wav);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MsixAutostartAction {
    NoOp,
    RequestEnable,
    Disable,
}

fn plan_msix_autostart(state: StartupTaskState, enabled: bool) -> Result<MsixAutostartAction, String> {
    if enabled {
        match state {
            StartupTaskState::Enabled | StartupTaskState::EnabledByPolicy => {
                Ok(MsixAutostartAction::NoOp)
            }
            StartupTaskState::Disabled => Ok(MsixAutostartAction::RequestEnable),
            StartupTaskState::DisabledByUser => Err(
                "Autostart was disabled in Windows Startup Apps settings; re-enable it there"
                    .to_string(),
            ),
            StartupTaskState::DisabledByPolicy => {
                Err("Autostart is disabled by Windows group policy".to_string())
            }
            other => Err(format!("Unexpected MSIX StartupTask state: {other:?}")),
        }
    } else {
        match state {
            StartupTaskState::Disabled
            | StartupTaskState::DisabledByUser
            | StartupTaskState::DisabledByPolicy => Ok(MsixAutostartAction::NoOp),
            StartupTaskState::Enabled => Ok(MsixAutostartAction::Disable),
            StartupTaskState::EnabledByPolicy => Err(
                "Autostart is enforced by Windows group policy and cannot be disabled".to_string(),
            ),
            other => Err(format!("Unexpected MSIX StartupTask state: {other:?}")),
        }
    }
}

fn check_msix_enable_result(state: StartupTaskState) -> Result<(), String> {
    match state {
        StartupTaskState::Enabled | StartupTaskState::EnabledByPolicy => Ok(()),
        StartupTaskState::DisabledByUser => Err(
            "Autostart was declined or disabled in Windows Startup Apps settings".to_string(),
        ),
        StartupTaskState::DisabledByPolicy => {
            Err("Autostart is disabled by Windows group policy".to_string())
        }
        other => Err(format!("Autostart could not be enabled ({other:?})")),
    }
}

fn set_msix_autostart(enabled: bool) -> Result<(), String> {
    let id = HSTRING::from("CargoDeckScannerStartup");
    let task = StartupTask::GetAsync(&id)
        .and_then(|op| op.get())
        .map_err(|e| format!("StartupTask::GetAsync failed: {e}"))?;
    let state = task
        .State()
        .map_err(|e| format!("StartupTask::State failed: {e}"))?;
    match plan_msix_autostart(state, enabled)? {
        MsixAutostartAction::NoOp => Ok(()),
        MsixAutostartAction::RequestEnable => {
            let new_state = task
                .RequestEnableAsync()
                .and_then(|op| op.get())
                .map_err(|e| format!("StartupTask::RequestEnableAsync failed: {e}"))?;
            check_msix_enable_result(new_state)
        }
        MsixAutostartAction::Disable => task
            .Disable()
            .map_err(|e| format!("StartupTask::Disable failed: {e}")),
    }
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    if cd_core::updater::is_msix_packaged() {
        return set_msix_autostart(enabled).inspect_err(|e| {
            warn!("MSIX StartupTask update failed: {e}");
        });
    }

    let subkey = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    if enabled {
        let mut hkey = HKEY::default();
        // SAFETY: Creates or opens current user's Run key with write access only.
        let open_err = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey,
                0,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            )
        };
        if open_err != ERROR_SUCCESS {
            return Err(format!("RegCreateKeyExW failed: {}", open_err.0));
        }
        let _guard = RegKeyGuard(hkey);

        let exe = std::env::current_exe()
            .map_err(|e| format!("current_exe failed: {e}"))?;
        let cmd = format!("\"{}\" --tray", exe.display());
        let wide = to_wide_null(&cmd);
        let mut bytes = Vec::with_capacity(wide.len() * 2);
        for u in wide {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        // SAFETY: Valid open HKEY and NUL-terminated UTF-16 LE byte slice for `REG_SZ`.
        let set_err = unsafe {
            RegSetValueExW(hkey, w!("CargoDeckScanner"), 0, REG_SZ, Some(&bytes))
        };
        if set_err != ERROR_SUCCESS {
            return Err(format!("RegSetValueExW failed: {}", set_err.0));
        }
    } else {
        let mut hkey = HKEY::default();
        // SAFETY: Opens current user's Run key with write access only; missing key means disabled.
        let open_err = unsafe {
            RegOpenKeyExW(HKEY_CURRENT_USER, subkey, 0, KEY_SET_VALUE, &mut hkey)
        };
        if open_err == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if open_err != ERROR_SUCCESS {
            return Err(format!("RegOpenKeyExW failed: {}", open_err.0));
        }
        let _guard = RegKeyGuard(hkey);

        // SAFETY: Valid open HKEY; missing value is treated as already disabled.
        let del_err = unsafe { RegDeleteValueW(hkey, w!("CargoDeckScanner")) };
        if del_err != ERROR_SUCCESS && del_err != ERROR_FILE_NOT_FOUND {
            return Err(format!("RegDeleteValueW failed: {}", del_err.0));
        }
    }

    Ok(())
}

pub fn open_url(url: &str) {
    if !is_valid_http_url(url) {
        warn!("Refused to open non-HTTP(S) URL");
        return;
    }
    let wide = to_wide_null(url.trim());
    // SAFETY: URL is validated as `http://` or `https://` without control characters or quotes.
    unsafe {
        let _ = ShellExecuteW(
            HWND::default(),
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn send_notification(title: &str, body: &str) {
    let raw = TRAY_HWND.load(Ordering::Acquire);
    if raw == 0 {
        return;
    }
    *lock_or_recover(&PENDING_BALLOON) = Some((title.to_string(), body.to_string()));
    // SAFETY: Notifies our active tray thread to emit `Shell_NotifyIconW(NIM_MODIFY, NIF_INFO)`.
    unsafe {
        let _ = PostMessageW(
            HWND(raw as *mut c_void),
            WM_APP_TRAY_NOTIFY,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

/// Applies CargoDeck Obsidian Dark / ROG White native DWM titlebar styling and Windows 11 rounded corners.
pub fn apply_dwm_titlebar_theme(hwnd_raw: isize, dark: bool) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);
    let dark_val: i32 = if dark { 1 } else { 0 };
    let cap_bgr: u32 = if dark { 0x0008_0707 } else { 0x00F9_F5F2 };
    let corner_round: u32 = 2; // DWMWCP_ROUND

    // SAFETY: Optional DWM visual hints; failures on older Windows 10 builds are safely ignored.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark_val as *const i32).cast::<c_void>(),
            size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            (&cap_bgr as *const u32).cast::<c_void>(),
            size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner_round as *const u32).cast::<c_void>(),
            size_of::<u32>() as u32,
        );
    }
}

fn sanitize_dialog_title(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string();
    if cleaned.is_empty() {
        "Select Game.log".to_string()
    } else {
        cleaned
    }
}

fn resolve_dialog_start_dir(start_dir: Option<&str>) -> Option<String> {
    let raw = start_dir.map(str::trim).filter(|s| !s.is_empty())?;
    let p = Path::new(raw);
    if p.is_dir() {
        return Some(raw.to_string());
    }
    if p.is_file() {
        return p
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .map(|d| d.to_string_lossy().into_owned());
    }
    p.parent()
        .filter(|d| d.is_dir())
        .map(|d| d.to_string_lossy().into_owned())
}

/// Builds a double-NUL-terminated UTF-16 Win32 `OPENFILENAMEW.lpstrFilter` buffer.
fn build_open_file_filter() -> Vec<u16> {
    let mut out: Vec<u16> = "Game.log\0Game.log\0All Files (*.*)\0*.*\0"
        .encode_utf16()
        .collect();
    out.push(0);
    out
}

struct ComAptGuard {
    should_uninit: bool,
}

impl ComAptGuard {
    fn init_sta() -> Self {
        // SAFETY: Initializes COM STA on this dedicated short-lived file-dialog thread.
        let hr = unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
        };
        // MSDN: Call CoUninitialize iff CoInitializeEx returned S_OK or S_FALSE (`hr.is_ok()`).
        Self {
            should_uninit: hr.is_ok(),
        }
    }
}

impl Drop for ComAptGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: Paired with a successful `CoInitializeEx` on the same thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

struct TempOwnerHwndGuard(HWND);

impl Drop for TempOwnerHwndGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Destroys the temporary hidden owner window created on this same STA thread.
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
}

fn compute_rect_center(left: i32, top: i32, right: i32, bottom: i32) -> (i32, i32) {
    let cx = ((i64::from(left) + i64::from(right)) / 2).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    let cy = ((i64::from(top) + i64::from(bottom)) / 2).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    (cx, cy)
}

/// Creates a hidden 0x0 `WS_EX_TOPMOST | WS_EX_TOOLWINDOW` owner HWND on the caller's STA thread
/// centered over `APP_HWND` whenever `APP_HWND` is topmost, so the file dialog never opens behind
/// an AlwaysOnTop CargoDeck window and never triggers cross-thread modal input attachment deadlocks.
fn create_topmost_dialog_owner() -> TempOwnerHwndGuard {
    let app_raw = APP_HWND.load(Ordering::Acquire);
    if app_raw == 0 {
        return TempOwnerHwndGuard(HWND::default());
    }
    let app_hwnd = HWND(app_raw as *mut c_void);
    // SAFETY: Read-only window style/rect query on our app window, plus same-thread hidden STATIC owner creation.
    unsafe {
        let ex_style = GetWindowLongPtrW(app_hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOPMOST.0) == 0 {
            return TempOwnerHwndGuard(HWND::default());
        }
        let mut r = RECT::default();
        let (cx, cy) = if GetWindowRect(app_hwnd, &mut r).is_ok() {
            compute_rect_center(r.left, r.top, r.right, r.bottom)
        } else {
            (0, 0)
        };
        let owner = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            PCWSTR::null(),
            WS_POPUP,
            cx,
            cy,
            0,
            0,
            HWND::default(),
            HMENU::default(),
            HINSTANCE::default(),
            None,
        )
        .unwrap_or_default();
        TempOwnerHwndGuard(owner)
    }
}

/// Opens the native Win32 `comdlg32!GetOpenFileNameW` dialog on a dedicated STA thread.
/// Uses a same-thread hidden topmost owner HWND when `APP_HWND` is AlwaysOnTop so the dialog
/// stays above our window without cross-thread modal deadlocks.
pub fn pick_folder_or_file(title: &str, start_dir: Option<&str>) -> Option<String> {
    let safe_title = sanitize_dialog_title(title);
    let initial_dir = resolve_dialog_start_dir(start_dir);

    let handle = thread::Builder::new()
        .name("cd-win-file-dialog".to_string())
        .spawn(move || {
            let _com = ComAptGuard::init_sta();
            let owner_guard = create_topmost_dialog_owner();
            let title_wide = to_wide_null(&safe_title);
            let filter_wide = build_open_file_filter();
            let dir_wide = initial_dir.as_deref().map(to_wide_null);
            let mut file_buf = vec![0u16; 4096];

            let mut ofn = OPENFILENAMEW {
                lStructSize: size_of::<OPENFILENAMEW>() as u32,
                hwndOwner: owner_guard.0,
                lpstrFilter: PCWSTR(filter_wide.as_ptr()),
                nFilterIndex: 1,
                lpstrFile: PWSTR(file_buf.as_mut_ptr()),
                nMaxFile: file_buf.len() as u32,
                lpstrInitialDir: dir_wide
                    .as_ref()
                    .map(|d| PCWSTR(d.as_ptr()))
                    .unwrap_or(PCWSTR::null()),
                lpstrTitle: PCWSTR(title_wide.as_ptr()),
                Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
                ..Default::default()
            };

            // SAFETY: All wide buffers and `owner_guard` outlive synchronous `GetOpenFileNameW`.
            let ok = unsafe { GetOpenFileNameW(&mut ofn).as_bool() };
            if !ok {
                return None;
            }
            let selected = utf16_to_string(&file_buf);
            let trimmed = selected.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        })
        .ok()?;

    handle.join().ok().flatten()
}

fn resolve_static_key_vk(key: &str) -> Option<u32> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean = if trimmed.len() >= 3 && trimmed.starts_with('<') && trimmed.ends_with('>') {
        trimmed[1..trimmed.len() - 1].trim()
    } else {
        trimmed
    };
    if clean.is_empty() {
        return None;
    }
    if clean.len() == 1 {
        let b = clean.as_bytes()[0];
        if b.is_ascii_alphabetic() {
            return Some(u32::from(b.to_ascii_uppercase()));
        }
        if b.is_ascii_digit() {
            return Some(u32::from(b));
        }
    }
    let upper = clean.to_ascii_uppercase();
    if let Some(rest) = upper.strip_prefix('F') {
        if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(n) = rest.parse::<u32>() {
                if (1..=24).contains(&n) {
                    return Some(0x6F + n);
                }
            }
        }
    }
    None
}

fn extract_vk_from_key_scan(scanned: i16) -> Option<u32> {
    if scanned == -1 {
        return None;
    }
    let raw = scanned as u16;
    // Reject shifted / AltGr-modified characters so unshifted hotkey polling never binds a wrong VK.
    if (raw >> 8) != 0 {
        return None;
    }
    let vk = u32::from(raw & 0xFF);
    if vk == 0 || vk == 0xFF {
        None
    } else {
        Some(vk)
    }
}

/// Resolves `"F1".."F12"` (up to `F24`), `"A".."Z"`, `"0".."9"`, or a single layout character
/// (such as `"ö"` or `"ä"`) to its Win32 Virtual-Key code via `VkKeyScanW`.
pub fn resolve_key_vk(key: &str) -> Option<u32> {
    if let Some(vk) = resolve_static_key_vk(key) {
        return Some(vk);
    }
    let trimmed = key.trim();
    let mut chars = trimmed.chars();
    let (Some(ch), None) = (chars.next(), chars.next()) else {
        return None;
    };
    let lower_ch = ch.to_lowercase().next().unwrap_or(ch);
    let code_unit = u16::try_from(u32::from(lower_ch)).ok()?;
    // SAFETY: `VkKeyScanW` accepts any BMP UTF-16 code unit and returns -1 when unmapped.
    let scanned = unsafe { VkKeyScanW(code_unit) };
    extract_vk_from_key_scan(scanned)
}

/// Probes Numpad (`0x60..=0x6F`) and ISO OEM_102 (`0xE2`) VKs via read-only `GetAsyncKeyState`.
pub fn poll_pressed_numpad_or_iso_vk() -> Option<u32> {
    for vk in 0x60..=0x6F {
        if key_down(vk) {
            return Some(vk as u32);
        }
    }
    if key_down(0xE2) {
        return Some(0xE2);
    }
    None
}

fn select_pressed_clipboard_or_edit_vk(is_down: impl Fn(i32) -> bool) -> Option<u32> {
    // Check Insert/Delete BEFORE C/X/V so Ctrl+Insert / Ctrl+Shift+Delete are never misbound
    // as clipboard letters and Ctrl+V works even when the system clipboard is empty.
    const CANDIDATES: [i32; 5] = [0x2D, 0x2E, 0x43, 0x58, 0x56];
    CANDIDATES
        .into_iter()
        .find(|&vk| is_down(vk))
        .map(|vk| vk as u32)
}

/// Probes Insert (`0x2D`), Delete (`0x2E`), C (`0x43`), X (`0x58`), and V (`0x56`) via read-only
/// `GetAsyncKeyState` (checking Insert/Delete before C/X/V).
pub fn poll_pressed_clipboard_or_edit_vk() -> Option<u32> {
    select_pressed_clipboard_or_edit_vk(key_down)
}

/// Returns true iff `vk` is currently pressed (`GetAsyncKeyState` high bit set) so callers can
/// edge-detect pre-held keys cleanly during hotkey capture.
pub fn is_vk_currently_down(vk: u32) -> bool {
    i32::try_from(vk).ok().is_some_and(key_down)
}

/// Translates a Win32 Virtual-Key code to its active-layout printable character label.
pub fn vk_char_label(vk: u32) -> Option<String> {
    if vk == 0 || vk > 255 {
        return None;
    }
    // SAFETY: Read-only thread keyboard layout lookup.
    let mapped = unsafe { MapVirtualKeyExW(vk, MAPVK_VK_TO_CHAR, GetKeyboardLayout(0)) };
    extract_mapvk_char(mapped)
}

/// Writes UTF-16 text directly to the Win32 clipboard (`CF_UNICODETEXT`), retrying briefly if
/// another process momentarily holds the clipboard lock.
pub fn set_clipboard_text(text: &str) -> Result<(), String> {
    const GMEM_MOVEABLE: u32 = 0x0002;
    const CF_UNICODETEXT: u32 = 13;

    struct ClipboardGuard;
    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            // SAFETY: Guard is constructed only after OpenClipboard succeeds.
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    struct GlobalMemGuard(*mut c_void);
    impl Drop for GlobalMemGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: Freed only while still owned by this process (before SetClipboardData succeeds).
                unsafe {
                    let _ = GlobalFree(self.0);
                }
            }
        }
    }

    let wide = to_wide_null(text);
    let byte_len = wide
        .len()
        .checked_mul(size_of::<u16>())
        .ok_or_else(|| "clipboard text too large".to_string())?;

    // SAFETY: Standard Win32 clipboard sequence; RAII guards guarantee CloseClipboard and GlobalFree on error.
    unsafe {
        let mut opened = false;
        for attempt in 0..8 {
            if OpenClipboard(HWND::default()).as_bool() {
                opened = true;
                break;
            }
            if attempt + 1 < 8 {
                thread::sleep(Duration::from_millis(10));
            }
        }
        if !opened {
            return Err("OpenClipboard failed".to_string());
        }
        let _clip_guard = ClipboardGuard;

        if !EmptyClipboard().as_bool() {
            return Err("EmptyClipboard failed".to_string());
        }

        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if hmem.is_null() {
            return Err("GlobalAlloc failed".to_string());
        }
        let mut mem_guard = GlobalMemGuard(hmem);

        let dst = GlobalLock(hmem);
        if dst.is_null() {
            return Err("GlobalLock failed".to_string());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), dst.cast::<u16>(), wide.len());
        let _ = GlobalUnlock(hmem);

        if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
            return Err("SetClipboardData failed".to_string());
        }
        // OS owns the global memory block after SetClipboardData succeeds.
        mem_guard.0 = std::ptr::null_mut();
        Ok(())
    }
}

/// Displays a native modal Win32 error box when startup fails before the GUI window opens.
pub fn show_startup_error_dialog(title: &str, msg: &str) {
    let title_w = to_wide_null(title);
    let msg_w = to_wide_null(msg);
    // SAFETY: Valid NUL-terminated UTF-16 buffers outlive synchronous `MessageBoxW`.
    unsafe {
        let _ = MessageBoxW(
            HWND::default(),
            PCWSTR(msg_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn us_oem_token_to_scancode(us_token: &str) -> Option<u32> {
    match us_token.trim() {
        ";" => Some(0x27),
        "'" => Some(0x28),
        "[" => Some(0x1A),
        "]" => Some(0x1B),
        "-" => Some(0x0C),
        "=" => Some(0x0D),
        "/" => Some(0x35),
        "\\" => Some(0x2B),
        "`" => Some(0x29),
        "," => Some(0x33),
        "." => Some(0x34),
        _ => None,
    }
}

fn extract_mapvk_char(mapped: u32) -> Option<String> {
    if mapped == 0 {
        return None;
    }
    let code_unit = (mapped & 0xFFFF) as u16;
    // Win32 flags dead keys in bit 31 (0x8000_0000); also guard 16-bit 0x8000 mask.
    let masked = if (mapped & 0x8000_0000) != 0 {
        code_unit & 0x7FFF
    } else if (code_unit & 0x8000) != 0 {
        return None;
    } else {
        code_unit
    };
    if masked == 0 {
        return None;
    }
    char::from_u32(u32::from(masked))
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .map(|c| c.to_lowercase().to_string())
}

unsafe fn translate_vk_to_char_fallback(vk: u32, scancode: u32, hkl: HKL) -> Option<String> {
    let key_state = [0u8; 256];
    let mut buf = [0u16; 8];
    // Bit 2 (0x4): do not modify OS dead-key state while probing (Win10 1607+).
    let rc = ToUnicodeEx(vk, scancode, &key_state, &mut buf, 4, hkl);
    let count = if rc > 0 {
        (rc as usize).min(buf.len())
    } else if rc < 0 {
        1
    } else {
        0
    };
    if count == 0 {
        return None;
    }
    let decoded = String::from_utf16_lossy(&buf[..count]);
    let ch = decoded.chars().next()?;
    if ch.is_control() || ch.is_whitespace() {
        return None;
    }
    Some(ch.to_lowercase().to_string())
}

/// Resolves a physical US OEM key token (`;`, `'`, `[`, `]`, `-`, `=`, `/`, `\`, `` ` ``, `,`, `.`)
/// to `(lowercase_layout_token, win_vk)` via the active Win32 keyboard layout (`GetKeyboardLayout` +
/// `MapVirtualKeyExW`), with `ToUnicodeEx` fallback for keys without direct `MAPVK_VK_TO_CHAR` mapping.
pub fn resolve_oem_key_from_us_physical(us_token: &str, _lang_hint: &str) -> Option<(String, u32)> {
    let scancode = us_oem_token_to_scancode(us_token)?;
    // SAFETY: `GetKeyboardLayout(0)`, `MapVirtualKeyExW`, and `ToUnicodeEx(..., wFlags=4, ...)`
    // are read-only thread keyboard layout queries.
    unsafe {
        let hkl = GetKeyboardLayout(0);
        let vk = MapVirtualKeyExW(scancode, MAPVK_VSC_TO_VK_EX, hkl);
        if vk == 0 {
            return None;
        }
        let mapped = MapVirtualKeyExW(vk, MAPVK_VK_TO_CHAR, hkl);
        let token = extract_mapvk_char(mapped)
            .or_else(|| translate_vk_to_char_fallback(vk, scancode, hkl))
            .unwrap_or_else(|| us_token.trim().to_string());
        Some((token, vk))
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn test_hotkey_cfg(running: bool, overlay_visible: bool, capturing_key: bool) -> HotkeyPollConfig {
        HotkeyPollConfig {
            scan_vk: 0x78,     // F9
            auto_vk: 0x79,     // F10
            ovl_key_vk: 0x4F,  // O
            lock_key_vk: 0x4C, // L
            ovl_peek_vk: 0x77, // F8
            running,
            overlay_visible,
            active_polling: running || overlay_visible,
            capturing_key,
            suppress_once: false,
        }
    }

    #[test]
    fn url_validation_accepts_http_and_rejects_unsafe_schemes() {
        assert!(is_valid_http_url("https://sccargodeck.com"));
        assert!(is_valid_http_url("http://127.0.0.1:29430/?t=abc"));
        assert!(is_valid_http_url("  HTTPS://sccargodeck.com/deck  "));

        assert!(!is_valid_http_url(""));
        assert!(!is_valid_http_url("file:///C:/Windows/System32/cmd.exe"));
        assert!(!is_valid_http_url("javascript:alert(1)"));
        assert!(!is_valid_http_url("cmd.exe /c calc"));
        assert!(!is_valid_http_url("https://sccargodeck.com\"\r\n"));
        assert!(!is_valid_http_url("https://"));
    }

    #[test]
    fn star_citizen_exe_matching_is_case_insensitive_and_exact() {
        assert!(is_star_citizen_exe_path(
            r"C:\Program Files\Roberts Space Industries\StarCitizen\LIVE\Bin64\StarCitizen.exe"
        ));
        assert!(is_star_citizen_exe_path(r"D:\SC\starcitizen.exe"));
        assert!(!is_star_citizen_exe_path(r"C:\Tools\StarCitizen_Launcher.exe"));
        assert!(!is_star_citizen_exe_path(r"C:\Windows\explorer.exe"));
        assert!(!is_star_citizen_exe_path(""));
    }

    #[test]
    fn bgra_to_rgb_swizzles_channels_and_guards_short_buffers() {
        let bgra = [10u8, 20, 30, 255, 40, 50, 60, 128];
        let rgb = bgra_to_rgb(&bgra, 2, 1).expect("valid 2x1 BGRA");
        assert_eq!(rgb, vec![30, 20, 10, 60, 50, 40]);

        assert!(bgra_to_rgb(&[1, 2, 3], 1, 1).is_err());
    }

    #[test]
    fn write_wide_fixed_clamps_and_always_null_terminates() {
        let mut buf = [0xFFFFu16; 6];
        write_wide_fixed(&mut buf, "CargoDeck Capture");
        assert_eq!(buf[5], 0);
        assert_eq!(utf16_to_string(&buf), "Cargo");

        let mut small = [0xFFFFu16; 1];
        write_wide_fixed(&mut small, "abc");
        assert_eq!(small[0], 0);
    }

    #[test]
    fn lparam_coordinate_extraction_handles_negative_values() {
        // (-12, -34) packed into Win32 LPARAM low/high 16-bit signed halves.
        let low = (-12i16 as u16) as usize;
        let high = ((-34i16 as u16) as usize) << 16;
        let lp = LPARAM((low | high) as isize);
        assert_eq!(get_x_lparam(lp), -12);
        assert_eq!(get_y_lparam(lp), -34);
    }

    #[test]
    fn hit_zone_matching_uses_half_open_f32_bounds() {
        let zones = vec![
            HitZone {
                x: 10.0,
                y: 20.0,
                w: 50.0,
                h: 24.0,
                cmd: "next".to_string(),
                id: "stop-2".to_string(),
            },
            HitZone {
                x: 80.0,
                y: 20.0,
                w: 0.0,
                h: 24.0,
                cmd: "invalid".to_string(),
                id: String::new(),
            },
        ];
        let hit = find_hit_zone(&zones, 10, 43).expect("inside half-open edge");
        assert_eq!(hit.cmd, "next");
        assert_eq!(hit.id, "stop-2");
        assert!(find_hit_zone(&zones, 10, 44).is_none());
        assert!(find_hit_zone(&zones, 60, 20).is_none());
        assert!(find_hit_zone(&zones, 9, 30).is_none());
        assert!(find_hit_zone(&zones, 80, 30).is_none());
    }

    #[test]
    fn win10_2004_build_guard_protects_against_black_box_affinity() {
        assert!(!is_build_win10_2004_or_newer(6, 9600));
        assert!(!is_build_win10_2004_or_newer(10, 17763));
        assert!(!is_build_win10_2004_or_newer(10, 18363));
        assert!(!is_build_win10_2004_or_newer(10, 19040));
        assert!(is_build_win10_2004_or_newer(10, 19041));
        assert!(is_build_win10_2004_or_newer(10, 22621));
        assert!(is_build_win10_2004_or_newer(11, 0));
    }

    #[test]
    fn ipc_command_mapping_supports_cli_aliases_and_foreground_flag() {
        let (_, show_fg) = ipc_command_message_name("show").expect("show");
        assert!(show_fg);
        assert!(ipc_command_message_name("lock").is_ok());
        assert!(ipc_command_message_name("overlay-lock").is_ok());
        assert!(ipc_command_message_name("zen").is_ok());
        assert!(ipc_command_message_name("overlay-zen").is_ok());
        assert!(ipc_command_message_name("scan").is_ok());
        assert!(ipc_command_message_name("pin").is_ok());
        assert!(ipc_command_message_name("compact").is_ok());
        assert!(ipc_command_message_name("overlay").is_ok());
        assert!(ipc_command_message_name("bogus").is_err());
    }

    #[test]
    fn hotkey_suppress_once_prevents_fast_tap_capture_race() {
        let mut cfg = Config {
            scan_vk: 0x78, // F9
            ..Default::default()
        };
        let mut poll_cfg = HotkeyPollConfig::from_config(&cfg, true, true, false);
        let mut sm = HotkeyStateMachine::default();

        // User starts capturing a key, then completes capture with a new VK before the poll thread wakes.
        poll_cfg.apply_update(&cfg, true, true, true);
        cfg.scan_vk = 0x77; // F8
        poll_cfg.apply_update(&cfg, true, true, false);
        assert!(poll_cfg.suppress_once);

        // Poll thread wakes up while LCtrl + F8 are still held: must NOT fire HotkeyScan!
        let snap1 = poll_cfg.take_poll_snapshot();
        assert!(snap1.suppress_once);
        assert!(!poll_cfg.suppress_once);
        assert!(sm
            .poll(&snap1, |vk| vk == VK_LCONTROL || vk == 0x77)
            .is_empty());

        // Still held on next poll -> still suppressed until released.
        let snap2 = poll_cfg.take_poll_snapshot();
        assert!(sm
            .poll(&snap2, |vk| vk == VK_LCONTROL || vk == 0x77)
            .is_empty());

        // Release and press again -> now fires cleanly.
        assert!(sm.poll(&snap2, |_| false).is_empty());
        assert_eq!(
            sm.poll(&snap2, |vk| vk == VK_LCONTROL || vk == 0x77),
            vec![PlatformEvent::HotkeyScan]
        );
    }

    #[test]
    fn msix_autostart_plan_and_enable_result_handle_all_policy_and_user_states() {
        assert_eq!(
            plan_msix_autostart(StartupTaskState::Disabled, true),
            Ok(MsixAutostartAction::RequestEnable)
        );
        assert_eq!(
            plan_msix_autostart(StartupTaskState::Enabled, true),
            Ok(MsixAutostartAction::NoOp)
        );
        assert_eq!(
            plan_msix_autostart(StartupTaskState::EnabledByPolicy, true),
            Ok(MsixAutostartAction::NoOp)
        );
        assert!(plan_msix_autostart(StartupTaskState::DisabledByUser, true).is_err());
        assert!(plan_msix_autostart(StartupTaskState::DisabledByPolicy, true).is_err());

        assert_eq!(
            plan_msix_autostart(StartupTaskState::Enabled, false),
            Ok(MsixAutostartAction::Disable)
        );
        assert_eq!(
            plan_msix_autostart(StartupTaskState::Disabled, false),
            Ok(MsixAutostartAction::NoOp)
        );
        assert_eq!(
            plan_msix_autostart(StartupTaskState::DisabledByUser, false),
            Ok(MsixAutostartAction::NoOp)
        );
        assert_eq!(
            plan_msix_autostart(StartupTaskState::DisabledByPolicy, false),
            Ok(MsixAutostartAction::NoOp)
        );
        assert!(plan_msix_autostart(StartupTaskState::EnabledByPolicy, false).is_err());

        assert!(check_msix_enable_result(StartupTaskState::Enabled).is_ok());
        assert!(check_msix_enable_result(StartupTaskState::EnabledByPolicy).is_ok());
        assert!(check_msix_enable_result(StartupTaskState::DisabledByUser).is_err());
        assert!(check_msix_enable_result(StartupTaskState::DisabledByPolicy).is_err());
        assert!(check_msix_enable_result(StartupTaskState::Disabled).is_err());
    }

    #[test]
    fn hotkeys_rising_edge_altgr_exclusion_and_capture_suspension() {
        let mut sm = HotkeyStateMachine::default();
        let cfg = test_hotkey_cfg(true, true, false);

        // Left Ctrl + F9 fires once on rising edge, not while held.
        let ev1 = sm.poll(&cfg, |vk| vk == VK_LCONTROL || vk == 0x78);
        assert_eq!(ev1, vec![PlatformEvent::HotkeyScan]);
        let ev2 = sm.poll(&cfg, |vk| vk == VK_LCONTROL || vk == 0x78);
        assert!(ev2.is_empty());

        // AltGr (LCtrl + RAlt) must NEVER trigger scan or overlay combos!
        let _ = sm.poll(&cfg, |_| false);
        let altgr_scan = sm.poll(&cfg, |vk| vk == VK_LCONTROL || vk == VK_RMENU || vk == 0x78);
        assert!(altgr_scan.is_empty());
        let altgr_ovl = sm.poll(&cfg, |vk| {
            vk == VK_LCONTROL || vk == VK_LMENU || vk == VK_RMENU || vk == 0x4F
        });
        assert!(altgr_ovl.is_empty());

        // Left Ctrl + Left Alt + O / L / nav keys fire when overlay is visible.
        let combo_ev = sm.poll(&cfg, |vk| {
            vk == VK_LCONTROL || vk == VK_LMENU || vk == 0x4F || vk == VK_RIGHT || vk == VK_R
        });
        assert_eq!(
            combo_ev,
            vec![
                PlatformEvent::HotkeyToggleOverlay,
                PlatformEvent::HotkeyPicker,
                PlatformEvent::HotkeyNext,
            ]
        );

        // Hold-to-Peek emits true on press and false on release; ignored when modifiers held,
        // and lifting a modifier before releasing the peek key must NOT trigger Peek.
        let _ = sm.poll(&cfg, |_| false);
        assert!(sm.poll(&cfg, |vk| vk == VK_LCONTROL || vk == 0x77).is_empty());
        assert!(sm.poll(&cfg, |vk| vk == 0x77).is_empty());
        assert!(sm.poll(&cfg, |_| false).is_empty());
        assert_eq!(
            sm.poll(&cfg, |vk| vk == 0x77),
            vec![PlatformEvent::HotkeyPeek(true)]
        );
        assert!(sm.poll(&cfg, |vk| vk == 0x77).is_empty());

        // Lifting Alt/AltGr before releasing scan/auto key must NOT synthesize a false rising edge.
        let _ = sm.poll(&cfg, |_| false);
        assert!(sm
            .poll(&cfg, |vk| vk == VK_LCONTROL || vk == VK_RMENU || vk == 0x78)
            .is_empty());
        assert!(sm.poll(&cfg, |vk| vk == VK_LCONTROL || vk == 0x78).is_empty());
        assert!(sm.poll(&cfg, |_| false).is_empty());
        assert_eq!(
            sm.poll(&cfg, |vk| vk == VK_LCONTROL || vk == 0x78),
            vec![PlatformEvent::HotkeyScan]
        );

        // Entering capturing_key releases active peek and suppresses all triggers.
        let _ = sm.poll(&cfg, |_| false);
        assert_eq!(
            sm.poll(&cfg, |vk| vk == 0x77),
            vec![PlatformEvent::HotkeyPeek(true)]
        );
        let cap_cfg = test_hotkey_cfg(true, true, true);
        assert_eq!(
            sm.poll(&cap_cfg, |vk| vk == 0x77 || vk == VK_LCONTROL || vk == 0x78),
            vec![PlatformEvent::HotkeyPeek(false)]
        );
        // Leaving capturing_key while F8 still held must wait for release before peeking again.
        assert!(sm.poll(&cfg, |vk| vk == 0x77).is_empty());
        assert!(sm.poll(&cfg, |_| false).is_empty());
        assert_eq!(
            sm.poll(&cfg, |vk| vk == 0x77),
            vec![PlatformEvent::HotkeyPeek(true)]
        );
    }

    #[test]
    fn nav_hotkeys_ignored_when_overlay_hidden_and_scan_ignored_when_stopped() {
        let mut sm = HotkeyStateMachine::default();
        let cfg_stopped = test_hotkey_cfg(false, false, false);

        let ev = sm.poll(&cfg_stopped, |vk| {
            vk == VK_LCONTROL || vk == 0x78 || vk == 0x79
        });
        assert!(ev.is_empty());

        let nav = sm.poll(&cfg_stopped, |vk| {
            vk == VK_LCONTROL || vk == VK_LMENU || vk == VK_N || vk == VK_UP || vk == VK_RETURN
        });
        assert!(nav.is_empty());
    }

    #[test]
    fn tray_menu_ids_map_to_expected_events() {
        assert_eq!(tray_command_to_event(ID_TRAY_OPEN), Some(PlatformEvent::TrayOpen));
        assert_eq!(tray_command_to_event(ID_TRAY_SCAN), Some(PlatformEvent::TrayScan));
        assert_eq!(tray_command_to_event(ID_TRAY_AUTO), Some(PlatformEvent::TrayToggleAuto));
        assert_eq!(tray_command_to_event(ID_TRAY_TOPMOST), Some(PlatformEvent::TrayToggleTopmost));
        assert_eq!(tray_command_to_event(ID_TRAY_COMPACT), Some(PlatformEvent::TrayToggleCompact));
        assert_eq!(tray_command_to_event(ID_TRAY_OVERLAY), Some(PlatformEvent::TrayToggleOverlay));
        assert_eq!(tray_command_to_event(ID_TRAY_LOCK), Some(PlatformEvent::TrayToggleLock));
        assert_eq!(tray_command_to_event(ID_TRAY_QUIT), Some(PlatformEvent::TrayQuit));
        assert_eq!(tray_command_to_event(0), None);
    }

    #[test]
    fn aligned_wav_packing_preserves_bytes_for_even_and_odd_lengths() {
        let even = b"RIFF1234";
        let packed = bytes_to_aligned_u16(even);
        assert_eq!(packed.len(), 4);
        assert_eq!(packed[0].to_ne_bytes(), [b'R', b'I']);
        assert_eq!(packed[3].to_ne_bytes(), [b'3', b'4']);

        let odd = [1u8, 2, 3];
        let packed_odd = bytes_to_aligned_u16(&odd);
        assert_eq!(packed_odd.len(), 2);
        assert_eq!(packed_odd[1].to_ne_bytes(), [3, 0]);
    }

    #[test]
    fn get_message_error_minus_one_exits_loop() {
        // `GetMessageW` returns >0 for messages, 0 for WM_QUIT, and -1 on error.
        // Using `.0 > 0` prevents an infinite loop on -1 (unlike `.as_bool()`).
        assert!(BOOL(1).0 > 0);
        assert!(!(BOOL(0).0 > 0));
        assert!(!(BOOL(-1).0 > 0));
    }

    #[test]
    fn overlay_state_refcell_bounds_cache_and_dib_take() {
        let (tx, _rx) = mpsc::channel();
        let shared = Arc::new(Mutex::new(OverlaySharedState {
            pending_frame: None,
            pending_alpha: None,
            pending_hide: false,
        }));
        let bounds: SharedBounds = Arc::new(Mutex::new(None));
        let cell = RefCell::new(OverlayWndState {
            tx,
            shared,
            bounds: Arc::clone(&bounds),
            dib: DibSurface::default(),
            pos_x: 120,
            pos_y: 80,
            visible: true,
            is_dragging: false,
            click_through: false,
            exclude_capture: true,
            affinity_applied: false,
            global_alpha: 255,
            hit_zones: Vec::new(),
            cursor_hand: HCURSOR::default(),
            cursor_move: HCURSOR::default(),
        });

        // Empty DIB never publishes bounds even when marked visible.
        {
            let st = cell.try_borrow().expect("short shared borrow");
            assert!(!st.dib.is_valid_for(388, 200));
            st.sync_bounds_cache();
        }
        assert_eq!(*lock_or_recover(&bounds), None);

        // Short mutable borrow updates dimensions; subsequent shared borrow succeeds cleanly.
        {
            let mut st = cell.try_borrow_mut().expect("short mutable borrow");
            st.dib.w = 388;
            st.dib.h = 240;
            st.sync_bounds_cache();
        }
        assert_eq!(*lock_or_recover(&bounds), Some((120, 80, 388, 240)));

        // Taking DIB clears cached size and drops cleanly outside the borrow.
        let taken = {
            let mut st = cell.try_borrow_mut().expect("short mutable borrow");
            let old = st.dib.take();
            st.visible = false;
            st.sync_bounds_cache();
            old
        };
        drop(taken);
        assert_eq!(*lock_or_recover(&bounds), None);
    }

    #[test]
    fn find_hit_zone_matches_oled_shifted_rendered_coords() {
        // Simulates a HitZone emitted by `cd-overlay` with OLED shift (+2, -1) baked in.
        let zones = vec![HitZone::new(102.0, 39.0, 60.0, 20.0, "lock", "")];
        assert_eq!(find_hit_zone(&zones, 102, 39).map(|z| z.cmd.as_str()), Some("lock"));
        assert!(find_hit_zone(&zones, 100, 40).is_none());
    }

    #[test]
    fn resolve_key_vk_handles_fkeys_alnum_and_vk_key_scan_extraction() {
        assert_eq!(resolve_static_key_vk("F1"), Some(0x70));
        assert_eq!(resolve_static_key_vk("f8"), Some(0x77));
        assert_eq!(resolve_static_key_vk("<f12>"), Some(0x7B));
        assert_eq!(resolve_static_key_vk("F0"), None);
        assert_eq!(resolve_static_key_vk("F25"), None);
        assert_eq!(resolve_static_key_vk("a"), Some(0x41));
        assert_eq!(resolve_static_key_vk("Z"), Some(0x5A));
        assert_eq!(resolve_static_key_vk("0"), Some(0x30));
        assert_eq!(resolve_static_key_vk("9"), Some(0x39));
        assert_eq!(resolve_static_key_vk(""), None);
        assert_eq!(resolve_static_key_vk("ö"), None);

        // VkKeyScanW returns low byte = VK, high byte = shift state (must be 0), or -1 on unmapped.
        assert_eq!(extract_vk_from_key_scan(-1), None);
        assert_eq!(extract_vk_from_key_scan(0x00C0), Some(0xC0));
        assert_eq!(extract_vk_from_key_scan(0x01C0), None);
        assert_eq!(extract_vk_from_key_scan(0x0651), None);
        assert_eq!(extract_vk_from_key_scan(0x0000), None);
    }

    #[test]
    fn clamp_rect_and_elevated_window_fallback_behave_accurately() {
        assert_eq!(
            clamp_rect_to_bounds(-10, -10, 1930, 1090, 0, 0, 1920, 1080),
            Some((0, 0, 1920, 1080))
        );
        // Window completely off-screen clamps to 0x0 -> None.
        assert_eq!(
            clamp_rect_to_bounds(-32000, -32000, -30000, -31000, 0, 0, 1920, 1080),
            None
        );

        assert!(matches_star_citizen_window_fallback("CryENGINE", "Star Citizen"));
        assert!(matches_star_citizen_window_fallback("cryengine", "Star Citizen LIVE"));
        assert!(!matches_star_citizen_window_fallback("Chrome_WidgetWin_1", "Star Citizen"));
        assert!(!matches_star_citizen_window_fallback("CryENGINE", "Other Game"));
    }

    #[test]
    fn picker_dialog_helpers_sanitize_title_and_build_double_nul_filter() {
        assert_eq!(sanitize_dialog_title("Pick\r\nGame.log"), "PickGame.log");
        assert_eq!(sanitize_dialog_title("  "), "Select Game.log");
        let filter = build_open_file_filter();
        assert!(filter.len() >= 4);
        assert_eq!(&filter[filter.len() - 2..], &[0, 0]);
        let parts: Vec<String> = filter[..filter.len() - 2]
            .split(|&u| u == 0)
            .map(String::from_utf16_lossy)
            .collect();
        assert_eq!(parts, vec!["Game.log", "Game.log", "All Files (*.*)", "*.*"]);
    }

    #[test]
    fn oem_scancode_table_and_mapvk_char_extraction_handle_all_physical_keys() {
        assert_eq!(us_oem_token_to_scancode(";"), Some(0x27));
        assert_eq!(us_oem_token_to_scancode("'"), Some(0x28));
        assert_eq!(us_oem_token_to_scancode("["), Some(0x1A));
        assert_eq!(us_oem_token_to_scancode("]"), Some(0x1B));
        assert_eq!(us_oem_token_to_scancode("-"), Some(0x0C));
        assert_eq!(us_oem_token_to_scancode("="), Some(0x0D));
        assert_eq!(us_oem_token_to_scancode("/"), Some(0x35));
        assert_eq!(us_oem_token_to_scancode("\\"), Some(0x2B));
        assert_eq!(us_oem_token_to_scancode("`"), Some(0x29));
        assert_eq!(us_oem_token_to_scancode(","), Some(0x33));
        assert_eq!(us_oem_token_to_scancode("."), Some(0x34));
        assert_eq!(us_oem_token_to_scancode("a"), None);
        assert_eq!(us_oem_token_to_scancode("<f9>"), None);

        // DE QWERTZ characters (Win32 returns uppercase for letters; lowercased cleanly)
        assert_eq!(extract_mapvk_char(u32::from('Ö')), Some("ö".to_string()));
        assert_eq!(extract_mapvk_char(u32::from('Ä')), Some("ä".to_string()));
        assert_eq!(extract_mapvk_char(u32::from('Ü')), Some("ü".to_string()));
        assert_eq!(extract_mapvk_char(u32::from('ß')), Some("ß".to_string()));
        assert_eq!(extract_mapvk_char(u32::from('+')), Some("+".to_string()));
        assert_eq!(extract_mapvk_char(u32::from('#')), Some("#".to_string()));
        assert_eq!(extract_mapvk_char(u32::from('-')), Some("-".to_string()));

        // Win32 dead-key bit 31 (e.g. DE ´ and ^) still yields the dead-key symbol
        assert_eq!(extract_mapvk_char(0x8000_00B4), Some("´".to_string()));
        assert_eq!(extract_mapvk_char(0x8000_005E), Some("^".to_string()));

        // Zero, bare 0x8000 dead bit, and control characters trigger ToUnicodeEx fallback
        assert_eq!(extract_mapvk_char(0), None);
        assert_eq!(extract_mapvk_char(0x8000), None);
        assert_eq!(extract_mapvk_char(0x000D), None);
    }

    #[test]
    fn clipboard_edit_vk_probe_checks_insert_delete_before_cxv() {
        assert_eq!(select_pressed_clipboard_or_edit_vk(|_| false), None);
        assert_eq!(select_pressed_clipboard_or_edit_vk(|vk| vk == 0x2D), Some(0x2D));
        assert_eq!(select_pressed_clipboard_or_edit_vk(|vk| vk == 0x2E), Some(0x2E));
        assert_eq!(select_pressed_clipboard_or_edit_vk(|vk| vk == 0x43), Some(0x43));
        assert_eq!(select_pressed_clipboard_or_edit_vk(|vk| vk == 0x58), Some(0x58));
        assert_eq!(select_pressed_clipboard_or_edit_vk(|vk| vk == 0x56), Some(0x56));
        // Insert/Delete must take precedence over C/X/V when both are reported down.
        assert_eq!(
            select_pressed_clipboard_or_edit_vk(|vk| vk == 0x2D || vk == 0x43),
            Some(0x2D)
        );
        assert_eq!(
            select_pressed_clipboard_or_edit_vk(|vk| vk == 0x2E || vk == 0x58),
            Some(0x2E)
        );
    }

    #[test]
    fn max_luma_thumb_ignores_titlebar_and_stray_pixels_but_accepts_dark_interior() {
        // 1. All-black 640x480 frame with bright white 40px Windows titlebar (y0 = min(40, 48) = 40)
        //    must still score 0 (< 8) so PrintWindow fallback engages!
        let mut titlebar_black = image::RgbImage::from_pixel(640, 480, image::Rgb([0, 0, 0]));
        for y in 0..40 {
            for x in 0..640 {
                titlebar_black.put_pixel(x, y, image::Rgb([245, 245, 245]));
            }
        }
        assert_eq!(max_luma_thumb(&titlebar_black), 0);

        // 2. Two stray bright interior sample pixels (< 3) still score 0.
        let mut two_dots = image::RgbImage::from_pixel(64, 100, image::Rgb([0, 0, 0]));
        // y0 = 8, y_span = 92; fill 2 small non-overlapping cells only.
        two_dots.put_pixel(1, 10, image::Rgb([255, 255, 255]));
        two_dots.put_pixel(3, 10, image::Rgb([255, 255, 255]));
        assert_eq!(max_luma_thumb(&two_dots), 0);

        // 3. Dark blue terminal interior (r=0, g=0, b=14 -> luma=1, max_ch=14 >= 12) across >= 3
        //    interior cells must score >= 8 (non-black).
        let dark_blue = image::RgbImage::from_pixel(640, 480, image::Rgb([0, 0, 14]));
        assert!(max_luma_thumb(&dark_blue) >= 8);
    }

    #[test]
    fn printwindow_crop_and_bgra_crop_strip_dwm_shadow_borders() {
        // Window with 7px invisible left/right/bottom DWM borders: GetWindowRect = (-7, 0, 1927, 1087),
        // DWM extended frame clip = (0, 0, 1920, 1080).
        assert_eq!(
            compute_printwindow_crop(-7, 0, 1934, 1087, 0, 0, 1920, 1080),
            Some((7, 0, 1920, 1080))
        );
        // Clip larger than window (e.g. pinned monitor capture of a windowed game) clamps cleanly.
        assert_eq!(
            compute_printwindow_crop(1993, 50, 1280, 720, 1920, 0, 2560, 1440),
            Some((0, 0, 1280, 720))
        );
        // Completely disjoint rect returns None.
        assert_eq!(
            compute_printwindow_crop(0, 0, 800, 600, 1920, 0, 1920, 1080),
            None
        );

        // Verify 4x3 BGRA cropped to (1, 1, 2, 1) extracts exact RGB pixels.
        let mut bgra = vec![0u8; 4 * 3 * 4];
        // Pixel (1, 1): B=10, G=20, R=30; Pixel (2, 1): B=40, G=50, R=60
        let p1 = (4 + 1) * 4;
        bgra[p1..p1 + 4].copy_from_slice(&[10, 20, 30, 255]);
        let p2 = (4 + 2) * 4;
        bgra[p2..p2 + 4].copy_from_slice(&[40, 50, 60, 255]);
        let rgb = bgra_to_rgb_crop(&bgra, 4, 3, 1, 1, 2, 1).expect("crop");
        assert_eq!(rgb, vec![30, 20, 10, 60, 50, 40]);
    }

    #[test]
    fn screen_spec_uses_0based_monitor_index_and_rect_center_handles_negatives() {
        let mons = vec![
            MonitorInfo {
                id: r"\\.\DISPLAY1".to_string(),
                name: "DISPLAY1".to_string(),
                ..MonitorInfo::default()
            },
            MonitorInfo {
                id: r"\\.\DISPLAY2".to_string(),
                name: "DISPLAY2".to_string(),
                x: 1920,
                primary: false,
                ..MonitorInfo::default()
            },
        ];
        assert_eq!(find_monitor_by_screen_spec(&mons, "0").map(|m| m.id.as_str()), Some(r"\\.\DISPLAY1"));
        assert_eq!(find_monitor_by_screen_spec(&mons, "1").map(|m| m.id.as_str()), Some(r"\\.\DISPLAY2"));
        assert!(find_monitor_by_screen_spec(&mons, "2").is_none());
        assert_eq!(
            find_monitor_by_screen_spec(&mons, r"\\.\display2").map(|m| m.id.as_str()),
            Some(r"\\.\DISPLAY2")
        );
        assert!(find_monitor_by_screen_spec(&mons, "auto").is_none());
        assert!(find_monitor_by_screen_spec(&mons, "all").is_none());

        assert_eq!(compute_rect_center(100, 200, 500, 600), (300, 400));
        assert_eq!(compute_rect_center(-1920, -1080, 0, 0), (-960, -540));

        assert!(is_desktop_shell_class("Progman"));
        assert!(is_desktop_shell_class("WorkerW"));
        assert!(is_desktop_shell_class("workerw"));
        assert!(!is_desktop_shell_class("CryENGINE"));
    }
}
