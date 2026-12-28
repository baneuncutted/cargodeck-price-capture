//! Complete 6-page Flight Deck UI and Compact Mini mode (`eframe::App`)
//! with 1:1 pixel, hex, vector-icon, layout, and functional parity with CargoDeck Capture v1.14.1.

use crate::controller::{
    build_diagnostics_text, format_hotkey_label, AppController, HotkeySlot, ScannerStatus,
    UiCommand, UiSnapshot,
};
use crate::icons::{draw_icon, IconKind};
use crate::theme::{self, AppPalette, BtnStyle};
use cd_core::config::{is_valid_pair_code, normalize_site_url, sanitize_pair_code, Config};
use cd_core::i18n::{t_or, tf, Lang};
use cd_core::{TelemetryState, TelemetryStatus};
use chrono::Local;
use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align, Color32, CursorIcon, DragValue, Event, FontId, Frame, Key, Label, Layout, Margin,
    Modifiers, Rect, RichText, Rounding, ScrollArea, Sense, Stroke, SystemTheme, TextEdit, Ui, Vec2,
    ViewportCommand, WindowLevel,
};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const FULL_SIZE: [f32; 2] = [1020.0, 748.0];
pub const MIN_FULL_SIZE: [f32; 2] = [840.0, 580.0];
pub const COMPACT_SIZE: [f32; 2] = [336.0, 178.0];

const HEADER_H: f32 = 56.0;
const SIDEBAR_W: f32 = 216.0;
const MAX_LOG_LINES: usize = 160;
const COPY_FEEDBACK_MS: u64 = 1600;
const DIAG_COPY_FEEDBACK_MS: u64 = 2500;
const COPY_ERR_FEEDBACK_MS: u64 = 3500;
const HOTKEY_FEEDBACK_SECS: u64 = 4;

/// Reserved Win32 VKs for overlay route navigation (`Ctrl+Alt+R/N/Arrows/Enter`).
const RESERVED_OVL_VKS: &[u32] = &[0x52, 0x4E, 0x25, 0x26, 0x27, 0x28, 0x0D];

/// Physical VKs polled via read-only `GetAsyncKeyState` on Windows during hotkey recording:
/// Numpad (`0x60..=0x6F`), ISO OEM_102 (`0xE2`), and Edit/Clipboard (`Insert`, `Delete`, `C`, `X`, `V`).
#[cfg(any(windows, test))]
const WINDOWS_POLLED_CAPTURE_VKS: &[u32] = &[
    0x60, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x6B, 0x6C, 0x6D, 0x6E, 0x6F,
    0xE2, 0x2D, 0x2E, 0x43, 0x58, 0x56,
];

/// Tracks monotonic in-flight local commits for an editable text field so delayed controller
/// snapshots from an earlier edit never clobber a newer local draft.
#[derive(Debug, Default, Clone)]
struct PendingDraftField {
    gen: u64,
    in_flight: VecDeque<(u64, String)>,
}

impl PendingDraftField {
    fn latest_value(&self) -> Option<&str> {
        self.in_flight.back().map(|(_, v)| v.as_str())
    }

    fn is_empty(&self) -> bool {
        self.in_flight.is_empty()
    }

    fn record_commit(&mut self, value: String) -> u64 {
        self.gen = self.gen.wrapping_add(1);
        self.in_flight.push_back((self.gen, value));
        while self.in_flight.len() > 16 {
            self.in_flight.pop_front();
        }
        self.gen
    }

    fn sync(&mut self, cfg_val: &str, synced: &mut String, draft: &mut String) {
        if cfg_val == synced.as_str() {
            if let Some((_, front)) = self.in_flight.front() {
                if front == cfg_val {
                    self.in_flight.pop_front();
                }
            }
            return;
        }
        if let Some(pos) = self.in_flight.iter().position(|(_, v)| v == cfg_val) {
            for _ in 0..=pos {
                self.in_flight.pop_front();
            }
            *synced = cfg_val.to_string();
            return;
        }
        if *draft == *synced {
            *draft = cfg_val.to_string();
        }
        *synced = cfg_val.to_string();
        self.in_flight.clear();
    }
}

const ZONE_KEYS: &[(&str, &str)] = &[
    ("mid_right", "zone_mid_right"),
    ("top_left", "zone_top_left"),
    ("mid_left", "zone_mid_left"),
    ("bot_right", "zone_bot_right"),
    ("uw_left", "zone_uw_left"),
    ("uw_right", "zone_uw_right"),
    ("custom", "zone_custom"),
];

#[cfg(windows)]
fn find_app_hwnd() -> isize {
    #[link(name = "user32")]
    extern "system" {
        fn GetActiveWindow() -> isize;
        fn FindWindowW(lp_class_name: *const u16, lp_window_name: *const u16) -> isize;
        fn GetWindowThreadProcessId(hwnd: isize, lpdw_process_id: *mut u32) -> u32;
    }

    let own_pid = std::process::id();
    let title: Vec<u16> = crate::APP_WINDOW_TITLE
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: NUL-terminated UTF-16 window title; verifies owning PID before returning HWND.
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if hwnd != 0 {
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == own_pid {
                return hwnd;
            }
        }
        let active = GetActiveWindow();
        if active != 0 {
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(active, &mut pid);
            if pid == own_pid {
                return active;
            }
        }
    }
    0
}

#[cfg(not(windows))]
fn find_app_hwnd() -> isize {
    0
}

/// Normalizes optional or string-like snapshot fields without assuming Option vs String storage.
trait OptText {
    fn as_non_empty(&self) -> Option<&str>;
}

impl OptText for str {
    fn as_non_empty(&self) -> Option<&str> {
        let s = self.trim();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
}

impl OptText for String {
    fn as_non_empty(&self) -> Option<&str> {
        self.as_str().as_non_empty()
    }
}

impl OptText for Option<String> {
    fn as_non_empty(&self) -> Option<&str> {
        self.as_deref().and_then(OptText::as_non_empty)
    }
}

impl OptText for PathBuf {
    fn as_non_empty(&self) -> Option<&str> {
        self.to_str().and_then(OptText::as_non_empty)
    }
}

impl OptText for Option<PathBuf> {
    fn as_non_empty(&self) -> Option<&str> {
        self.as_deref()
            .and_then(|p| p.to_str())
            .and_then(OptText::as_non_empty)
    }
}

/// Strips trailing/stray Unicode arrow/symbol glyphs from translated strings because every arrow
/// and indicator in v2.0 is rendered crisply via `crate::icons::IconKind`.
fn strip_ui_arrows(s: &str) -> &str {
    s.trim_end_matches([' ', '\u{00a0}', '→', '▸', '▶', '■', '›', '‹', '×', '✓', '↻', '↺'])
}

/// Returns exact v1.14.1 Flight Deck strings (DE/EN/FR) with zero Unicode arrows/tofu glyphs.
pub(crate) fn tr(lang: Lang, key: &'static str) -> &'static str {
    let pick = |de: &'static str, en: &'static str, fr: &'static str| match lang {
        Lang::De => de,
        Lang::En => en,
        Lang::Fr => fr,
    };
    let raw = match key {
        "open_site" => pick(
            "sccargodeck.com öffnen",
            "Open sccargodeck.com",
            "Ouvrir sccargodeck.com",
        ),
        "ovl_dark" => "Obsidian Dark",
        "ovl_theme" => pick("Design Stil", "Theme", "Style"),
        "ovl_m_grid" => pick("Ladeplan", "Load Plan", "Plan SCU"),
        "ovl_prot_card" => pick("Schutzfunktionen", "Protection", "Protections"),
        "tel_unit" => pick("Geschwindigkeit", "Speed unit", "Unité de vitesse"),
        "deck_open" => pick("Im Browser öffnen", "Open in browser", "Ouvrir navigateur"),
        "upd_check" => pick(
            "Auf Updates prüfen",
            "Check for updates",
            "Vérifier les mises à jour",
        ),
        "news_btn" => pick("Neuheiten", "What's new", "Nouveautés"),
        "upd_title" => pick(
            "Version und Updates",
            "Version and updates",
            "Version et mises à jour",
        ),
        "tel_card" => pick(
            "Star Citizen 5.0 Live Telemetrie",
            "Star Citizen 5.0 Live Telemetry",
            "Télémétrie Star Citizen 5.0",
        ),
        "tel_pass" => pick(
            "Telemetrie Passphrase (aus SC Einstellungen)",
            "Telemetry passphrase (from SC Settings)",
            "Phrase secrète (paramètres SC)",
        ),
        "tel_privacy_hint" => pick(
            "Passphrase, Pausenmenü, Kampf und Mausposition bleiben 100 % lokal auf deinem PC.",
            "Passphrase, pause menu, combat and mouse stay 100% local on your PC.",
            "Phrase secrète, menu, combat et souris restent 100 % locaux.",
        ),
        "sync_card" => pick(
            "Website & OBS Co Pilot Sync (Opt In)",
            "Website & OBS Co-Pilot Sync (Opt-In)",
            "Synchro Site & OBS Co-Pilot (Opt-In)",
        ),
        "sync_autostep" => pick(
            "Auto Stopp bei Landung am Ziel",
            "Auto-advance stop on landing",
            "Étape auto à l'atterrissage",
        ),
        "sync_contract" => pick(
            "Getrackter Hauling Auftrag",
            "Tracked hauling contract",
            "Contrat de fret suivi",
        ),
        "sync_loc" => pick(
            "Standort, System & Orbit Phase",
            "Location, system & orbit phase",
            "Lieu, système et phase orbitale",
        ),
        "sync_session" => pick(
            "Session Gewinn (aUEC)",
            "Session profit (aUEC)",
            "Profit de session (aUEC)",
        ),
        "sync_budget_hint" => pick(
            "Dein Kontostand wird nie gespeichert und nie im OBS Stream Overlay angezeigt.",
            "Wallet is never saved to disk and never exposed in OBS stream overlays.",
            "Le solde n'est jamais enregistré ni exposé dans l'overlay OBS.",
        ),
        "ov_zone" => pick("Overlay Position", "Overlay position", "Position overlay"),
        "zone_mid_right" => pick(
            "Mitte Rechts (SC 5.0 Safe)",
            "Mid Right (SC 5.0 Safe)",
            "Milieu Droite (SC 5.0)",
        ),
        "zone_top_left" => pick("Oben Links", "Top Left", "Haut Gauche"),
        "zone_mid_left" => pick("Mitte Links", "Mid Left", "Milieu Gauche"),
        "zone_bot_right" => pick("Unten Rechts", "Bottom Right", "Bas Droite"),
        "doc_btn" => pick(
            "Telemetrie Doktor (3 Stufen Test)",
            "Telemetry Doctor (3-step check)",
            "Docteur Télémétrie (3 étapes)",
        ),
        "doc_busy" => pick("Prüfe Telemetrie…", "Checking telemetry…", "Diagnostic…"),
        "pg_tel_sub" => pick(
            "Lokale Star Citizen 5.0 Live Telemetrie und freiwilliger Website Sync.",
            "Local Star Citizen 5.0 live telemetry and opt-in website sync.",
            "Télémétrie locale Star Citizen 5.0 et synchro volontaire.",
        ),
        "pg_sc_sub" if !cfg!(windows) => pick(
            "Kopplungscode, Terminal Scan Taste, Bildschirm und allgemeine App Optionen.",
            "Pairing code, terminal scan hotkey, display and general app options.",
            "Code d'appairage, touche de scan, écran et options générales.",
        ),
        "h2" if !cfg!(windows) => pick(
            "Füge den Code hier unter Einstellungen ein und drücke Starten. Unter Wayland einmal den System-Dialog für die Taste bestätigen.",
            "Paste the code under Settings and press Start. On Wayland, confirm the system dialog once for the hotkey.",
            "Colle le code dans Paramètres puis clique sur Démarrer. Sous Wayland, confirme une fois le dialogue système.",
        ),
        "h4_t" => pick("Im Browser übernehmen", "Review and apply", "Valider sur le site"),
        "h4" => pick(
            "Der Scan-Check öffnet sich auf Cargo Deck und fasst alle Bilder einer Serie zusammen. Kurz prüfen, übernehmen, fertig.",
            "Scan Check opens on Cargo Deck and merges every shot in your series. Review once, apply, done.",
            "Le Scan Check s'ouvre sur Cargo Deck et regroupe toutes tes captures. Vérifie, valide, terminé.",
        ),
        "shot_testing" => pick("Teste…", "Testing…", "Test…"),
        "copy_err" => pick(
            "Zwischenablage nicht erreichbar",
            "Clipboard unavailable",
            "Presse-papiers indisponible",
        ),
        _ => t_or(lang, key),
    };
    strip_ui_arrows(raw)
}

fn step3_body(lang: Lang, hotkey_label: &str) -> String {
    let tpl = match lang {
        Lang::De => {
            "Drücke {k} vor dem Handelsterminal. Ein leiser Ton bestätigt die Aufnahme. Bei langen Listen einfach runterscrollen und erneut drücken."
        }
        Lang::En => {
            "Press {k} in front of the trade terminal. A soft tone confirms capture. Scroll down and press again for long lists."
        }
        Lang::Fr => {
            "Appuie sur {k} devant le terminal. Un son discret confirme la capture. Fais défiler et réappuie pour les longues listes."
        }
    };
    tpl.replace("{k}", hotkey_label)
}

fn ui_semibold(ui: &Ui, size: f32) -> FontId {
    let target = theme::font_semibold(size);
    if ui.fonts(|f| f.families().contains(&target.family)) {
        target
    } else {
        FontId::proportional(size)
    }
}

fn ui_mono_semibold(ui: &Ui, size: f32) -> FontId {
    let target = theme::font_mono_semibold(size);
    if ui.fonts(|f| f.families().contains(&target.family)) {
        target
    } else {
        FontId::monospace(size)
    }
}

fn patch_overlay_empty(save_now: bool) -> UiCommand {
    UiCommand::PatchOverlay {
        zone: None,
        monitor: None,
        theme: None,
        opacity: None,
        ship_bar: None,
        ghost: None,
        autohide: None,
        zen: None,
        oled: None,
        exclude_capture: None,
        audio_copilot: None,
        save_now,
    }
}

fn patch_app_empty(save_now: bool) -> UiCommand {
    UiCommand::PatchAppOption {
        topmost: None,
        sounds: None,
        notify: None,
        autostart: None,
        mode: None,
        interval: None,
        shot: None,
        screen: None,
        save_now,
    }
}

fn patch_tel_sync_empty() -> UiCommand {
    UiCommand::PatchTelSync {
        ship: None,
        loc: None,
        autostep: None,
        contract: None,
        session: None,
        budget: None,
    }
}

fn is_overlay_slot(slot: HotkeySlot) -> bool {
    matches!(
        slot,
        HotkeySlot::Overlay | HotkeySlot::Lock | HotkeySlot::Peek
    )
}

/// Lays out two responsive columns sequentially so each branch can borrow `&mut self` without aliasing.
macro_rules! two_columns {
    ($ui:expr, $ratio:expr, |$lui:ident| $left:block, |$rui:ident| $right:block $(,)?) => {{
        let avail = $ui.available_width();
        if avail < 520.0 {
            {
                let $lui: &mut egui::Ui = $ui;
                $left
            }
            $ui.add_space(12.0);
            {
                let $rui: &mut egui::Ui = $ui;
                $right
            }
        } else {
            let gap = 14.0_f32;
            let left_w = ((avail - gap) * $ratio).floor().max(220.0);
            let right_w = (avail - gap - left_w).max(220.0);
            $ui.horizontal_top(|row| {
                row.spacing_mut().item_spacing.x = 0.0;
                row.allocate_ui_with_layout(
                    Vec2::new(left_w, 0.0),
                    Layout::top_down(Align::Min),
                    |$lui| {
                        $lui.set_width(left_w);
                        $left
                    },
                );
                row.add_space(gap);
                row.allocate_ui_with_layout(
                    Vec2::new(right_w, 0.0),
                    Layout::top_down(Align::Min),
                    |$rui| {
                        $rui.set_width(right_w);
                        $right
                    },
                );
            });
        }
    }};
}

fn extract_win32_hwnd(cc: &eframe::CreationContext<'_>) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    if let Ok(handle) = cc.window_handle() {
        if let RawWindowHandle::Win32(h) = handle.as_raw() {
            return h.hwnd.get();
        }
    }
    find_app_hwnd()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CopyTarget {
    Diag,
    Deck,
    Cli,
}

fn has_linux_display() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("WAYLAND_DISPLAY")
            .is_some_and(|v| !v.to_string_lossy().trim().is_empty())
            || std::env::var_os("DISPLAY")
                .is_some_and(|v| !v.to_string_lossy().trim().is_empty())
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

fn copy_text_with_fallback_impl<F>(
    ctx: &egui::Context,
    text: &str,
    platform_copy: F,
    linux_display_available: bool,
) -> Result<(), String>
where
    F: FnOnce(&str) -> Result<(), String>,
{
    match platform_copy(text) {
        Ok(()) => Ok(()),
        Err(err) => {
            if linux_display_available {
                // Linux desktops without wl-copy/xclip/xsel still work via eframe's native clipboard.
                ctx.copy_text(text.to_string());
                Ok(())
            } else {
                Err(err)
            }
        }
    }
}

fn copy_text_with_fallback(ctx: &egui::Context, text: &str) -> Result<(), String> {
    copy_text_with_fallback_impl(
        ctx,
        text,
        cd_platform::set_clipboard_text,
        has_linux_display(),
    )
}

pub struct CargoDeckApp {
    controller: AppController,
    instance_guard: Option<cd_platform::SingleInstanceGuard>,
    app_hwnd: isize,
    page: usize,
    // Editable text drafts kept local so live snapshot polls never clobber in-progress typing.
    draft_url: String,
    draft_code: String,
    draft_tel_pass: String,
    synced_url: String,
    synced_code: String,
    synced_tel_pass: String,
    pending_url: PendingDraftField,
    pending_code: PendingDraftField,
    pending_tel_pass: PendingDraftField,
    tel_pass_shown: bool,
    copied_deck_until: Option<Instant>,
    copied_cli_until: Option<Instant>,
    copied_diag_until: Option<Instant>,
    copy_err: Option<(CopyTarget, Instant)>,
    recording_slot: Option<HotkeySlot>,
    recording_started_frame: bool,
    recording_ended_frame: bool,
    recording_row_rect: Option<Rect>,
    pre_held_vks: HashSet<u32>,
    hotkey_feedback: Option<(HotkeySlot, String, bool, Instant)>,
    ovl_phase: u8,
    ovl_ship: u8,
    last_synced_test: (bool, u8),
    boot_time: String,
    pending_initial_hide: bool,
    dwm_theme_applied: Option<bool>,
    last_applied_theme: String,
    last_topmost: Option<bool>,
    last_compact: Option<bool>,
    compact_unmax_wait_frames: u8,
    ui_shot: Option<PathBuf>,
    ui_shot_frames: u32,
    ui_shot_requested: bool,
    ui_shot_saved: bool,
}

impl CargoDeckApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        controller: AppController,
        initial_page: usize,
        start_hidden: bool,
        init_compact: bool,
        init_topmost: bool,
        ui_shot: Option<PathBuf>,
        instance_guard: Option<cd_platform::SingleInstanceGuard>,
    ) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        controller.attach_egui_ctx(cc.egui_ctx.clone());
        let snap = controller.snapshot();
        let pal = AppPalette::for_theme(&snap.cfg.app_theme);
        theme::apply_egui_style(&cc.egui_ctx, &pal);
        cc.egui_ctx.send_viewport_cmd(ViewportCommand::SetTheme(
            if pal.dark {
                SystemTheme::Dark
            } else {
                SystemTheme::Light
            },
        ));

        let app_hwnd = extract_win32_hwnd(cc);
        let dwm_theme_applied = if app_hwnd != 0 {
            cd_platform::register_app_hwnd(app_hwnd);
            cd_platform::apply_dwm_titlebar_theme(app_hwnd, pal.dark);
            if ui_shot.is_none() {
                cd_platform::apply_main_window_capture_exclusion(app_hwnd, true);
            }
            Some(pal.dark)
        } else {
            None
        };

        let ovl_phase = snap.ovl_test_kind.min(2);
        let ovl_ship = snap.ovl_test_ship.min(2);
        let last_synced_test = (snap.ovl_test_mode, snap.ovl_test_kind);

        Self {
            controller,
            instance_guard,
            app_hwnd,
            page: initial_page.min(5),
            draft_url: snap.cfg.url.clone(),
            draft_code: snap.cfg.code.clone(),
            draft_tel_pass: snap.cfg.tel_pass.clone(),
            synced_url: snap.cfg.url.clone(),
            synced_code: snap.cfg.code.clone(),
            synced_tel_pass: snap.cfg.tel_pass.clone(),
            pending_url: PendingDraftField::default(),
            pending_code: PendingDraftField::default(),
            pending_tel_pass: PendingDraftField::default(),
            tel_pass_shown: false,
            copied_deck_until: None,
            copied_cli_until: None,
            copied_diag_until: None,
            copy_err: None,
            recording_slot: None,
            recording_started_frame: false,
            recording_ended_frame: false,
            recording_row_rect: None,
            pre_held_vks: HashSet::new(),
            hotkey_feedback: None,
            ovl_phase,
            ovl_ship,
            last_synced_test,
            boot_time: Local::now().format("%H:%M:%S").to_string(),
            pending_initial_hide: start_hidden,
            dwm_theme_applied,
            last_applied_theme: snap.cfg.app_theme,
            // Seed from actual ViewportBuilder geometry so frame 1 reconciles any TOCTOU drift.
            last_topmost: Some(init_topmost),
            last_compact: Some(init_compact),
            compact_unmax_wait_frames: 0,
            ui_shot,
            ui_shot_frames: 0,
            ui_shot_requested: false,
            ui_shot_saved: false,
        }
    }

    fn set_page(&mut self, page: usize) {
        let clamped = page.min(5);
        if self.page != clamped {
            self.stop_recording();
            self.page = clamped;
        }
    }

    fn try_copy_text(&mut self, ctx: &egui::Context, target: CopyTarget, text: &str) {
        match copy_text_with_fallback(ctx, text) {
            Ok(()) => {
                let now = Instant::now();
                match target {
                    CopyTarget::Diag => {
                        self.copied_diag_until =
                            Some(now + Duration::from_millis(DIAG_COPY_FEEDBACK_MS));
                    }
                    CopyTarget::Deck => {
                        self.copied_deck_until =
                            Some(now + Duration::from_millis(COPY_FEEDBACK_MS));
                    }
                    CopyTarget::Cli => {
                        self.copied_cli_until =
                            Some(now + Duration::from_millis(COPY_FEEDBACK_MS));
                    }
                }
                if self.copy_err.is_some_and(|(t, _)| t == target) {
                    self.copy_err = None;
                }
            }
            Err(err) => {
                let kind = match target {
                    CopyTarget::Diag => {
                        self.copied_diag_until = None;
                        "diagnostics"
                    }
                    CopyTarget::Deck => {
                        self.copied_deck_until = None;
                        "deck url"
                    }
                    CopyTarget::Cli => {
                        self.copied_cli_until = None;
                        "cli command"
                    }
                };
                tracing::warn!(error = %err, target = kind, "clipboard copy failed");
                self.copy_err = Some((
                    target,
                    Instant::now() + Duration::from_millis(COPY_ERR_FEEDBACK_MS),
                ));
            }
        }
    }

    fn render_copy_error(&mut self, ui: &mut Ui, pal: &AppPalette, lang: Lang, target: CopyTarget) {
        let now = Instant::now();
        if self.copy_err.is_some_and(|(_, until)| now >= until) {
            self.copy_err = None;
        }
        if self.copy_err.is_some_and(|(t, _)| t == target) {
            ui.add(
                Label::new(
                    RichText::new(tr(lang, "copy_err"))
                        .font(ui_semibold(ui, 12.0))
                        .color(pal.bad),
                )
                .wrap(),
            );
        }
    }

    fn start_recording(&mut self, slot: HotkeySlot) {
        self.recording_slot = Some(slot);
        self.recording_started_frame = true;
        self.recording_row_rect = None;
        self.pre_held_vks.clear();
        #[cfg(windows)]
        for &vk in WINDOWS_POLLED_CAPTURE_VKS {
            if cd_platform::is_vk_currently_down(vk) {
                self.pre_held_vks.insert(vk);
            }
        }
        self.hotkey_feedback = None;
        self.controller.send(UiCommand::SetCapturingKey(true));
    }

    fn stop_recording(&mut self) {
        if self.recording_slot.take().is_some() {
            self.recording_started_frame = false;
            self.recording_row_rect = None;
            self.pre_held_vks.clear();
            self.controller.send(UiCommand::SetCapturingKey(false));
        }
    }

    fn selected_ovl_test_kind(&self) -> u8 {
        match self.ovl_phase {
            0 => 0,
            1 => 1,
            _ => 2 + self.ovl_ship.min(2),
        }
    }

    fn poll_hotkey_capture(&mut self, ctx: &egui::Context, snap: &UiSnapshot, lang: Lang) {
        let Some(slot) = self.recording_slot else {
            return;
        };
        if snap.cfg.compact {
            self.stop_recording();
            return;
        }

        let (events, mods, clicked_pos, is_focused) = ctx.input(|i| {
            let pos = if i.pointer.any_pressed() {
                i.pointer.interact_pos()
            } else {
                None
            };
            (i.events.clone(), i.modifiers, pos, i.focused)
        });
        let _ = is_focused;

        // Cancel cleanly when user clicks outside the active hotkey row on any subsequent frame.
        if !self.recording_started_frame {
            if let (Some(pos), Some(row_r)) = (clicked_pos, self.recording_row_rect) {
                if !row_r.contains(pos) {
                    self.stop_recording();
                    return;
                }
            }
        }
        self.recording_started_frame = false;

        // On Windows, egui-winit merges Numpad keys, drops Numpad * (0x6A) & ISO `<` (0xE2),
        // and eats Ctrl+C/X/V/Insert/Delete (including empty-clipboard Ctrl+V).
        // Edge-detect physical VKs via `pre_held_vks` while focused without requiring `Event::Key`.
        #[cfg(windows)]
        let outcome = {
            let is_esc = events.iter().any(|ev| {
                matches!(
                    ev,
                    Event::Key {
                        key: Key::Escape,
                        pressed: true,
                        ..
                    }
                )
            });
            if is_esc {
                Some(CaptureOutcome::Cancelled)
            } else if let Some(polled) = capture_windows_polled_vk(
                slot,
                is_focused,
                mods,
                &snap.cfg,
                lang,
                &mut self.pre_held_vks,
                cd_platform::is_vk_currently_down,
                cd_platform::poll_pressed_numpad_or_iso_vk,
                cd_platform::poll_pressed_clipboard_or_edit_vk,
                cd_platform::vk_char_label,
            ) {
                Some(polled)
            } else {
                capture_hotkey_from_events(slot, &events, mods, &snap.cfg, lang, true)
            }
        };
        #[cfg(not(windows))]
        let outcome = capture_hotkey_from_events(slot, &events, mods, &snap.cfg, lang, false);

        if let Some(outcome) = outcome {
            // Suppress focused-button Space/Enter activation from re-entering recording on the same frame.
            self.recording_ended_frame = true;
            match outcome {
                CaptureOutcome::Cancelled => {
                    self.stop_recording();
                }
                CaptureOutcome::Bound { combo, vk, pretty } => {
                    self.controller.send(UiCommand::PatchHotkey { slot, combo, vk });
                    self.stop_recording();
                    let msg = t_or(lang, "hk_saved").replace("{k}", &pretty);
                    self.hotkey_feedback = Some((
                        slot,
                        msg,
                        false,
                        Instant::now() + Duration::from_secs(HOTKEY_FEEDBACK_SECS),
                    ));
                }
                CaptureOutcome::Rejected(err_msg) => {
                    self.stop_recording();
                    self.hotkey_feedback = Some((
                        slot,
                        err_msg,
                        true,
                        Instant::now() + Duration::from_secs(HOTKEY_FEEDBACK_SECS),
                    ));
                }
            }
        } else {
            #[cfg(windows)]
            ctx.request_repaint_after(Duration::from_millis(25));
        }
    }

    fn render_hotkey_record_row(
        &mut self,
        ui: &mut Ui,
        pal: &AppPalette,
        lang: Lang,
        label: &str,
        keys_text: &str,
        slot: HotkeySlot,
    ) {
        let btn_h = if is_overlay_slot(slot) { 28.0 } else { 30.0 };
        let is_rec = self.recording_slot == Some(slot);
        let row_w = ui.available_width().max(120.0);
        let btn_lbl = if is_rec { "Esc" } else { tr(lang, "record") };
        let badge_txt = if is_rec {
            tr(lang, "press")
        } else {
            keys_text
        };
        let label_font = theme::resolve_medium(ui, 13.0);
        let label_w = ui.fonts(|f| {
            f.layout_no_wrap(label.to_string(), label_font, pal.text)
                .rect
                .width()
        });
        let badge_w = ui.fonts(|f| {
            f.layout_no_wrap(badge_txt.to_string(), FontId::monospace(12.0), pal.text)
                .rect
                .width()
        }) + 22.0;
        let btn_w = measure_vec_btn_w(ui, BtnStyle::Small, false, btn_lbl, 60.0);
        let need_stack = row_w < label_w + badge_w + btn_w + 20.0;

        let row_resp = if need_stack {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(
                    RichText::new(label)
                        .font(theme::resolve_medium(ui, 13.0))
                        .color(pal.text),
                );
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    theme::kbd_badge_h(ui, pal, badge_txt, btn_h);
                    if theme::vec_button(
                        ui,
                        pal,
                        BtnStyle::Small,
                        None,
                        false,
                        btn_lbl,
                        Vec2::new(0.0, btn_h),
                    )
                    .clicked()
                        && !self.recording_ended_frame
                    {
                        if is_rec {
                            self.stop_recording();
                        } else {
                            self.start_recording(slot);
                        }
                    }
                });
            })
        } else {
            ui.allocate_ui_with_layout(
                Vec2::new(row_w, btn_h),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.label(
                        RichText::new(label)
                            .font(theme::resolve_medium(ui, 13.0))
                            .color(pal.text),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if theme::vec_button(
                            ui,
                            pal,
                            BtnStyle::Small,
                            None,
                            false,
                            btn_lbl,
                            Vec2::new(0.0, btn_h),
                        )
                        .clicked()
                            && !self.recording_ended_frame
                        {
                            if is_rec {
                                self.stop_recording();
                            } else {
                                self.start_recording(slot);
                            }
                        }
                        theme::kbd_badge_h(ui, pal, badge_txt, btn_h);
                    });
                },
            )
        };
        if is_rec {
            self.recording_row_rect = Some(row_resp.response.rect);
        }
    }

    fn render_hotkey_feedback(&mut self, ui: &mut Ui, pal: &AppPalette, overlay_group: bool) {
        let now = Instant::now();
        if self
            .hotkey_feedback
            .as_ref()
            .is_some_and(|(_, _, _, until)| now >= *until)
        {
            self.hotkey_feedback = None;
        }
        if let Some((slot, msg, is_err, _)) = &self.hotkey_feedback {
            if is_overlay_slot(*slot) == overlay_group {
                ui.add_space(4.0);
                let col = if *is_err { pal.warn } else { pal.good };
                ui.label(
                    RichText::new(msg)
                        .font(ui_semibold(ui, 12.0))
                        .color(col),
                );
            }
        }
    }

    fn sync_drafts_from_cfg(&mut self, cfg: &Config) {
        self.pending_url
            .sync(&cfg.url, &mut self.synced_url, &mut self.draft_url);
        self.pending_code
            .sync(&cfg.code, &mut self.synced_code, &mut self.draft_code);
        self.pending_tel_pass.sync(
            &cfg.tel_pass,
            &mut self.synced_tel_pass,
            &mut self.draft_tel_pass,
        );
    }

    fn sync_viewport(&mut self, ctx: &egui::Context, snap: &UiSnapshot, pal: &AppPalette) -> bool {
        if snap.quit_requested {
            self.stop_recording();
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return true;
        }

        if let Some(req_page) = snap.switch_page_req {
            self.commit_all_drafts(snap);
            self.set_page(req_page);
            self.controller.send(UiCommand::ClearSwitchPageReq);
        }

        if snap.cfg.app_theme != self.last_applied_theme {
            theme::apply_egui_style(ctx, pal);
            ctx.send_viewport_cmd(ViewportCommand::SetTheme(if pal.dark {
                SystemTheme::Dark
            } else {
                SystemTheme::Light
            }));
            self.last_applied_theme = snap.cfg.app_theme.clone();
            self.dwm_theme_applied = None;
        }

        if self.app_hwnd == 0 {
            let hwnd = find_app_hwnd();
            if hwnd != 0 {
                self.app_hwnd = hwnd;
                cd_platform::register_app_hwnd(hwnd);
                if self.ui_shot.is_none() {
                    cd_platform::apply_main_window_capture_exclusion(hwnd, true);
                }
            }
        }

        if self.dwm_theme_applied != Some(pal.dark) && self.app_hwnd != 0 {
            cd_platform::apply_dwm_titlebar_theme(self.app_hwnd, pal.dark);
            self.dwm_theme_applied = Some(pal.dark);
        }

        if snap.show_window_req {
            self.pending_initial_hide = false;
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            if self.app_hwnd != 0 && self.ui_shot.is_none() {
                cd_platform::apply_main_window_capture_exclusion(self.app_hwnd, true);
            }
            self.controller.send(UiCommand::ClearShowWindowReq);
        } else if self.pending_initial_hide {
            // Overrides eframe's `is_first_frame` automatic `set_visible(true)` when started in tray.
            self.pending_initial_hide = false;
            if snap.is_wayland {
                if !snap.cfg.compact && !snap.cfg.topmost {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                }
            } else {
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            }
        }

        // Honor Pin toggle independently in BOTH Full and Mini modes.
        let want_topmost = snap.cfg.topmost;
        if self.last_topmost != Some(want_topmost) {
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if want_topmost {
                WindowLevel::AlwaysOnTop
            } else {
                WindowLevel::Normal
            }));
            self.last_topmost = Some(want_topmost);
        }

        let want_compact = snap.cfg.compact;
        if self.last_compact != Some(want_compact) {
            if want_compact {
                if self.compact_unmax_wait_frames == 0 {
                    self.commit_all_drafts(snap);
                }
                self.stop_recording();
                let is_maximized = ctx.input(|i| i.viewport().maximized == Some(true));
                if is_maximized && self.compact_unmax_wait_frames < 5 {
                    if self.compact_unmax_wait_frames == 0 {
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
                    }
                    self.compact_unmax_wait_frames =
                        self.compact_unmax_wait_frames.saturating_add(1);
                    ctx.request_repaint();
                    return false;
                }
                self.compact_unmax_wait_frames = 0;
                ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
                ctx.send_viewport_cmd(ViewportCommand::Resizable(false));
                ctx.send_viewport_cmd(ViewportCommand::EnableButtons {
                    close: true,
                    minimized: true,
                    maximize: false,
                });
                ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(Vec2::from(COMPACT_SIZE)));
                ctx.send_viewport_cmd(ViewportCommand::MaxInnerSize(Vec2::from(COMPACT_SIZE)));
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::from(COMPACT_SIZE)));
            } else {
                self.compact_unmax_wait_frames = 0;
                ctx.send_viewport_cmd(ViewportCommand::Resizable(true));
                ctx.send_viewport_cmd(ViewportCommand::EnableButtons {
                    close: true,
                    minimized: true,
                    maximize: true,
                });
                ctx.send_viewport_cmd(ViewportCommand::MaxInnerSize(Vec2::INFINITY));
                ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(Vec2::from(MIN_FULL_SIZE)));
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::from(FULL_SIZE)));
            }
            self.last_compact = Some(want_compact);
        } else {
            self.compact_unmax_wait_frames = 0;
        }

        false
    }

    fn handle_ui_shot_events(&mut self, ctx: &egui::Context) -> bool {
        let Some(ref out_path) = self.ui_shot else {
            return false;
        };
        if self.ui_shot_saved {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return true;
        }
        let shot_img = ctx.input(|i| {
            i.events.iter().find_map(|ev| match ev {
                Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = shot_img {
            let exit_code = if let Err(e) = save_screenshot_png(out_path, &image) {
                eprintln!("failed to save --ui-shot PNG {}: {e}", out_path.display());
                tracing::error!("failed to save --ui-shot PNG {}: {e}", out_path.display());
                1
            } else {
                println!(
                    "UI shot saved: {}x{} -> {}",
                    image.size[0],
                    image.size[1],
                    out_path.display()
                );
                0
            };
            self.ui_shot_saved = true;
            self.controller.shutdown();
            std::process::exit(exit_code);
        }
        false
    }

    fn advance_ui_shot_trigger(&mut self, ctx: &egui::Context) {
        if self.ui_shot.is_none() || self.ui_shot_saved {
            return;
        }
        self.ui_shot_frames = self.ui_shot_frames.saturating_add(1);
        if self.ui_shot_frames >= 2 && !self.ui_shot_requested {
            self.ui_shot_requested = true;
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::UserData::default()));
        }
        ctx.request_repaint();
    }

    fn commit_tel_pass(&mut self, snap: &UiSnapshot) -> bool {
        let trimmed = self.draft_tel_pass.trim().to_string();
        let baseline = self
            .pending_tel_pass
            .latest_value()
            .unwrap_or(&snap.cfg.tel_pass);
        if trimmed != baseline {
            self.draft_tel_pass = trimmed.clone();
            self.pending_tel_pass.record_commit(trimmed.clone());
            self.controller.send(UiCommand::PatchTelPass(trimmed));
            true
        } else {
            false
        }
    }

    fn commit_code(&mut self, snap: &UiSnapshot) -> bool {
        let clean = sanitize_pair_code(&self.draft_code);
        let baseline = self.pending_code.latest_value().unwrap_or(&snap.cfg.code);
        if !clean.is_empty() && !is_valid_pair_code(&clean) {
            // Keep draft aligned with persisted state so the paired badge never disagrees with the field.
            self.draft_code = baseline.to_string();
            return false;
        }
        self.draft_code = clean.clone();
        let reverify_stale =
            snap.pair_stale && is_valid_pair_code(&clean) && self.pending_code.is_empty();
        if clean != baseline || reverify_stale {
            self.pending_code.record_commit(clean.clone());
            self.controller.send(UiCommand::PatchCode(clean));
            true
        } else {
            false
        }
    }

    fn commit_url(&mut self, snap: &UiSnapshot) -> bool {
        let clean = normalize_site_url(&self.draft_url);
        let baseline = self.pending_url.latest_value().unwrap_or(&snap.cfg.url);
        self.draft_url = clean.clone();
        if clean != baseline {
            self.pending_url.record_commit(clean.clone());
            self.controller.send(UiCommand::PatchUrl(clean));
            true
        } else {
            false
        }
    }

    fn commit_all_drafts(&mut self, snap: &UiSnapshot) -> bool {
        let c1 = self.commit_code(snap);
        let c2 = self.commit_url(snap);
        let c3 = self.commit_tel_pass(snap);
        c1 || c2 || c3
    }

    fn render_full(
        &mut self,
        ctx: &egui::Context,
        snap: &UiSnapshot,
        pal: &AppPalette,
        lang: Lang,
    ) {
        self.render_header(ctx, snap, pal, lang);
        self.render_sidebar(ctx, snap, pal, lang);

        let central_frame = Frame::none().fill(pal.bg).inner_margin(Margin {
            left: 24.0,
            top: 18.0,
            right: 22.0,
            bottom: 14.0,
        });
        egui::CentralPanel::default()
            .frame(central_frame)
            .show(ctx, |ui| {
                // Banners sit ABOVE ScrollArea and are strictly mutually exclusive.
                self.render_top_banners(ui, snap, pal, lang);

                ScrollArea::vertical()
                    .id_salt(("page_scroll", self.page))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        match self.page {
                            0 => self.render_page_overview(ui, snap, pal, lang),
                            1 => self.render_page_overlay(ui, snap, pal, lang),
                            2 => self.render_page_telemetry(ui, snap, pal, lang),
                            3 => self.render_page_deck(ui, snap, pal, lang),
                            4 => self.render_page_scanner(ui, snap, pal, lang),
                            _ => self.render_page_help(ui, snap, pal, lang),
                        }
                    });
            });
    }

    // ---- Top Header (56px, pal.panel, 1px bottom line) ----
    fn render_header(
        &mut self,
        ctx: &egui::Context,
        snap: &UiSnapshot,
        pal: &AppPalette,
        lang: Lang,
    ) {
        let header_frame = Frame::none().fill(pal.panel);
        egui::TopBottomPanel::top("cd_header")
            .exact_height(HEADER_H)
            .show_separator_line(false)
            .frame(header_frame)
            .show(ctx, |ui| {
                let panel_rect = ui.max_rect();
                ui.painter().line_segment(
                    [
                        egui::pos2(panel_rect.left(), panel_rect.bottom() - 0.5),
                        egui::pos2(panel_rect.right(), panel_rect.bottom() - 0.5),
                    ],
                    Stroke::new(1.0_f32, pal.line),
                );

                Frame::none()
                    .inner_margin(Margin::symmetric(16.0, 0.0))
                    .show(ui, |ui| {
                        ui.set_min_size(Vec2::new(
                            (panel_rect.width() - 32.0).max(0.0),
                            panel_rect.height(),
                        ));
                        ui.horizontal_centered(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            theme::logo_mark(ui, pal, 36.0);
                            ui.add_space(2.0);

                            ui.vertical(|ui| {
                                ui.spacing_mut().interact_size.y = 0.0;
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.add_space(7.0);
                                theme::wordmark(ui, pal);
                                ui.label(
                                    RichText::new(format!(
                                        "{} · v{}",
                                        tr(lang, "subtitle"),
                                        cd_core::APP_VERSION
                                    ))
                                    .font(theme::resolve_medium(ui, 12.0))
                                    .color(pal.dim),
                                );
                            });

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;

                                if theme::header_icon_button(
                                    ui,
                                    pal,
                                    IconKind::Compact,
                                    false,
                                    tr(lang, "compact_tip"),
                                )
                                .clicked()
                                {
                                    self.commit_all_drafts(snap);
                                    self.controller.send(UiCommand::ToggleCompact);
                                }

                                let pin_tip = tr(
                                    lang,
                                    if snap.cfg.topmost {
                                        "pin_off_tip"
                                    } else {
                                        "pin_on_tip"
                                    },
                                );
                                if theme::header_icon_button(
                                    ui,
                                    pal,
                                    IconKind::Pin,
                                    snap.cfg.topmost,
                                    pin_tip,
                                )
                                .clicked()
                                {
                                    self.controller.send(UiCommand::ToggleTopmost);
                                }

                                let theme_tip = tr(
                                    lang,
                                    if pal.dark {
                                        "theme_to_light"
                                    } else {
                                        "theme_to_dark"
                                    },
                                );
                                if theme::header_icon_button(
                                    ui,
                                    pal,
                                    if pal.dark {
                                        IconKind::Sun
                                    } else {
                                        IconKind::Moon
                                    },
                                    false,
                                    theme_tip,
                                )
                                .clicked()
                                {
                                    self.controller.send(UiCommand::ToggleTheme);
                                }

                                let mut lang_code = lang.code().to_string();
                                if theme::seg_control(
                                    ui,
                                    pal,
                                    &[("de", "DE"), ("en", "EN"), ("fr", "FR")],
                                    &mut lang_code,
                                    32.0,
                                    false,
                                ) {
                                    self.controller.send(UiCommand::SetLang(lang_code));
                                }
                            });
                        });
                    });
            });
    }

    // ---- Left Sidebar (216px, pal.bg2, 1px right border) ----
    fn render_sidebar(
        &mut self,
        ctx: &egui::Context,
        snap: &UiSnapshot,
        pal: &AppPalette,
        lang: Lang,
    ) {
        let paired = snap.cfg.is_valid_code() && !snap.pair_stale;
        let sb_frame = Frame::none().fill(pal.bg2);
        egui::SidePanel::left("cd_sidebar")
            .exact_width(SIDEBAR_W)
            .resizable(false)
            .show_separator_line(false)
            .frame(sb_frame)
            .show(ctx, |ui| {
                let panel_rect = ui.max_rect();
                ui.painter().line_segment(
                    [
                        egui::pos2(panel_rect.right() - 0.5, panel_rect.top()),
                        egui::pos2(panel_rect.right() - 0.5, panel_rect.bottom()),
                    ],
                    Stroke::new(1.0_f32, pal.line),
                );

                Frame::none()
                    .inner_margin(Margin {
                        left: 12.0,
                        right: 13.0,
                        top: 10.0,
                        bottom: 14.0,
                    })
                    .show(ui, |ui| {
                        ui.set_min_size(Vec2::new(
                            (panel_rect.width() - 25.0).max(0.0),
                            (panel_rect.height() - 24.0).max(0.0),
                        ));
                        ui.spacing_mut().item_spacing.y = 2.0;

                        sidebar_section_label(ui, pal, tr(lang, "sec_start"));
                        if theme::nav_button(
                            ui,
                            pal,
                            IconKind::Overview,
                            tr(lang, "nav_overview"),
                            self.page == 0,
                            None,
                        )
                        .clicked()
                        {
                            self.commit_all_drafts(snap);
                            self.set_page(0);
                        }

                        ui.add_space(8.0);
                        sidebar_section_label(ui, pal, tr(lang, "sec_modules"));
                        if theme::nav_button(
                            ui,
                            pal,
                            IconKind::Overlay,
                            tr(lang, "nav_overlay"),
                            self.page == 1,
                            None,
                        )
                        .clicked()
                        {
                            self.commit_all_drafts(snap);
                            self.set_page(1);
                        }

                        let tel_dot = match snap.tel_status {
                            TelemetryStatus::AuthErr => Some(pal.bad),
                            TelemetryStatus::NeedPass => Some(pal.warn),
                            _ => None,
                        };
                        if theme::nav_button(
                            ui,
                            pal,
                            IconKind::Telemetry,
                            tr(lang, "nav_telemetry"),
                            self.page == 2,
                            tel_dot,
                        )
                        .clicked()
                        {
                            self.commit_all_drafts(snap);
                            self.set_page(2);
                        }

                        if theme::nav_button(
                            ui,
                            pal,
                            IconKind::Deck,
                            tr(lang, "nav_deck"),
                            self.page == 3,
                            None,
                        )
                        .clicked()
                        {
                            self.commit_all_drafts(snap);
                            self.set_page(3);
                        }

                        ui.add_space(8.0);
                        sidebar_section_label(ui, pal, tr(lang, "sec_system"));
                        let pair_dot = if !paired { Some(pal.warn) } else { None };
                        if theme::nav_button(
                            ui,
                            pal,
                            IconKind::Camera,
                            tr(lang, "nav_scanner"),
                            self.page == 4,
                            pair_dot,
                        )
                        .clicked()
                        {
                            self.commit_all_drafts(snap);
                            self.set_page(4);
                        }

                        if theme::nav_button(
                            ui,
                            pal,
                            IconKind::Help,
                            tr(lang, "nav_help_sys"),
                            self.page == 5,
                            None,
                        )
                        .clicked()
                        {
                            self.commit_all_drafts(snap);
                            self.set_page(5);
                        }

                        // Bottom-pinned footer (added bottom-up).
                        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                            ui.spacing_mut().interact_size.y = 16.0;
                            ui.spacing_mut().item_spacing.y = 3.0;

                            ui.horizontal(|ui| {
                                ui.add_space(6.0);
                                if theme::link_button(ui, pal, tr(lang, "open_site"), false)
                                    .clicked()
                                {
                                    self.controller.send(UiCommand::OpenWebsite);
                                }
                            });

                            ui.horizontal(|ui| {
                                ui.add_space(6.0);
                                if snap.ocr_ready {
                                    ui.label(
                                        RichText::new("OCR: PaddleOCR")
                                            .size(12.0)
                                            .color(pal.dim),
                                    );
                                } else if let Some(err) = snap.ocr_error.as_non_empty() {
                                    ui.label(
                                        RichText::new(format!("OCR: {}", truncate_chars(err, 22)))
                                            .size(12.0)
                                            .color(pal.bad),
                                    )
                                    .on_hover_text(err);
                                } else {
                                    ui.label(
                                        RichText::new(format!(
                                            "OCR: {}",
                                            tr(lang, "engine_load")
                                        ))
                                        .size(12.0)
                                        .color(pal.dim),
                                    );
                                }
                            });

                            let pair_col = if paired { pal.good } else { pal.warn };
                            let pair_txt = pair_status_label(lang, snap);
                            let pair_resp = ui
                                .horizontal(|ui| {
                                    ui.add_space(6.0);
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    theme::status_dot(ui, pair_col, 10.0);
                                    ui.add(
                                        Label::new(
                                            RichText::new(pair_txt).size(12.0).color(pal.muted),
                                        )
                                        .sense(Sense::click()),
                                    )
                                })
                                .inner
                                .on_hover_cursor(CursorIcon::PointingHand);
                            if pair_resp.clicked() {
                                self.commit_all_drafts(snap);
                                self.set_page(4);
                            }

                            ui.add_space(4.0);
                            theme::h_divider(ui, pal);
                        });
                    });
            });
    }

    // ---- Top Banners (auto-boot news suppressed when update banner is active; forced news always shown) ----
    fn render_top_banners(
        &mut self,
        ui: &mut Ui,
        snap: &UiSnapshot,
        pal: &AppPalette,
        lang: Lang,
    ) {
        if let Some(rel) = snap.available_update.as_ref().filter(|_| !snap.is_packaged) {
            theme::banner_frame(pal).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        ui.add_enabled_ui(!snap.update_downloading, |ui| {
                            if theme::vec_button(
                                ui,
                                pal,
                                BtnStyle::Small,
                                None,
                                false,
                                tr(lang, "upd_btn"),
                                Vec2::new(0.0, 32.0),
                            )
                            .clicked()
                            {
                                self.controller.send(UiCommand::InstallUpdate);
                            }
                        });
                        let rem_w = ui.available_width().max(120.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(rem_w, 0.0),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    RichText::new(tf(lang, "upd_avail", &[&rel.version]))
                                        .font(ui_semibold(ui, 14.0))
                                        .color(pal.warn),
                                );
                                let sub = if (snap.update_downloading || snap.update_err)
                                    && snap.update_msg.as_non_empty().is_some()
                                {
                                    snap.update_msg.clone()
                                } else {
                                    first_release_note(rel, lang)
                                };
                                if !sub.is_empty() {
                                    let sub_col = if snap.update_err { pal.bad } else { pal.muted };
                                    ui.add(
                                        Label::new(RichText::new(sub).size(12.0).color(sub_col))
                                            .wrap(),
                                    );
                                }
                            },
                        );
                    });
                });
            });
            ui.add_space(12.0);
            if !(snap.show_news && snap.news_forced) {
                return;
            }
        }

        if snap.show_news {
            theme::banner_frame(pal).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(tf(lang, "news_title", &[cd_core::APP_VERSION]))
                            .font(ui_semibold(ui, 14.0))
                            .color(pal.good),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::vec_button(
                            ui,
                            pal,
                            BtnStyle::Small,
                            None,
                            false,
                            tr(lang, "news_ok"),
                            Vec2::new(0.0, 28.0),
                        )
                        .clicked()
                        {
                            self.controller.send(UiCommand::DismissNews);
                        }
                    });
                });
                for note in current_whats_new(&snap.cfg.pending_notes, lang) {
                    bullet_line(ui, pal, &note, pal.muted);
                }
            });
            ui.add_space(12.0);
        }
    }

    // ---- Page 0: Übersicht (Hero | 3 Module Cards | Bottom 2:3 Row filling remaining height) ----
    fn render_page_overview(
        &mut self,
        ui: &mut Ui,
        snap: &UiSnapshot,
        pal: &AppPalette,
        lang: Lang,
    ) {
        let paired = snap.cfg.is_valid_code() && !snap.pair_stale;
        ui.spacing_mut().item_spacing.y = 0.0;

        page_header(ui, pal, tr(lang, "nav_overview"), tr(lang, "pg_ov_sub"));
        ui.add_space(14.0);

        // Zone 1: Full-width Hero Card.
        theme::hero_card_frame(pal).show(ui, |ui| {
            let avail_w = ui.available_width().max(320.0);
            ui.set_min_width(avail_w);
            ui.spacing_mut().item_spacing.y = 0.0;

            let (dot_col, badge_txt, badge_fg) = status_visuals(snap.status, pal, lang);
            let start_lbl = tr(lang, if snap.running { "stop" } else { "start" });
            let scan_lbl = tr(lang, "scan_now");
            let start_style = if snap.running {
                BtnStyle::Stop
            } else {
                BtnStyle::Primary
            };
            let start_ico = if snap.running {
                IconKind::Stop
            } else {
                IconKind::Play
            };

            let w_start = measure_vec_btn_w(ui, start_style, true, start_lbl, 134.0);
            let w_scan = measure_vec_btn_w(ui, BtnStyle::Secondary, true, scan_lbl, 144.0);
            let right_w = w_start + 14.0 + w_scan;
            let stacked = avail_w < right_w + 360.0;

            let mut clicked_start = false;
            let mut clicked_scan = false;

            if stacked {
                ui.vertical(|ui| {
                    ui.set_width(avail_w);
                    ui.spacing_mut().item_spacing.y = 5.0;
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        theme::status_dot(ui, dot_col, 12.0);
                        ui.label(
                            RichText::new(&snap.status_title)
                                .font(ui_semibold(ui, 16.0))
                                .color(pal.text),
                        );
                        theme::pill_badge(ui, pal, badge_txt, badge_fg);
                        theme::kbd_badge(ui, pal, &scan_hotkey_label(&snap.cfg, lang));
                    });
                    ui.add(
                        Label::new(
                            RichText::new(&snap.status_sub)
                                .size(12.0)
                                .color(pal.muted),
                        )
                        .wrap(),
                    );
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 14.0;
                        if theme::vec_button(
                            ui,
                            pal,
                            start_style,
                            Some(start_ico),
                            false,
                            start_lbl,
                            Vec2::new(134.0, 38.0),
                        )
                        .clicked()
                        {
                            clicked_start = true;
                        }
                        if theme::vec_button(
                            ui,
                            pal,
                            BtnStyle::Secondary,
                            Some(IconKind::Camera),
                            false,
                            scan_lbl,
                            Vec2::new(144.0, 38.0),
                        )
                        .clicked()
                        {
                            clicked_scan = true;
                        }
                    });
                });
            } else {
                let left_w = (avail_w - right_w - 14.0).max(180.0);
                ui.horizontal_top(|row| {
                    row.spacing_mut().item_spacing.x = 0.0;
                    let left_resp = row.allocate_ui_with_layout(
                        Vec2::new(left_w, 0.0),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.set_width(left_w);
                            ui.spacing_mut().item_spacing.y = 5.0;
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                theme::status_dot(ui, dot_col, 12.0);
                                ui.label(
                                    RichText::new(&snap.status_title)
                                        .font(ui_semibold(ui, 16.0))
                                        .color(pal.text),
                                );
                                theme::pill_badge(ui, pal, badge_txt, badge_fg);
                                theme::kbd_badge(ui, pal, &scan_hotkey_label(&snap.cfg, lang));
                            });
                            ui.add(
                                Label::new(
                                    RichText::new(&snap.status_sub)
                                        .size(12.0)
                                        .color(pal.muted),
                                )
                                .wrap(),
                            );
                        },
                    );

                    let top_pad = ((left_resp.response.rect.height() - 38.0) * 0.5).max(0.0);
                    row.add_space(14.0);
                    row.vertical(|ui| {
                        if top_pad > 0.0 {
                            ui.add_space(top_pad);
                        }
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 14.0;
                            if theme::vec_button(
                                ui,
                                pal,
                                start_style,
                                Some(start_ico),
                                false,
                                start_lbl,
                                Vec2::new(134.0, 38.0),
                            )
                            .clicked()
                            {
                                clicked_start = true;
                            }

                            // Always enabled so users can queue up to 6 manual terminal scans back-to-back.
                            if theme::vec_button(
                                ui,
                                pal,
                                BtnStyle::Secondary,
                                Some(IconKind::Camera),
                                false,
                                scan_lbl,
                                Vec2::new(144.0, 38.0),
                            )
                            .clicked()
                            {
                                clicked_scan = true;
                            }
                        });
                    });
                });
            }

            if clicked_start {
                self.controller.send(if snap.running {
                    UiCommand::StopScanner
                } else {
                    UiCommand::StartScanner
                });
            }
            if clicked_scan {
                self.controller.send(UiCommand::ScanNow { auto: false });
            }

            if !paired {
                ui.add_space(12.0);
                theme::warn_strip_frame(pal).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if theme::link_button(ui, pal, tr(lang, "hero_enter_code"), true)
                                .clicked()
                            {
                                self.commit_all_drafts(snap);
                                self.set_page(4);
                            }
                            let msg_w = ui.available_width().max(120.0);
                            ui.allocate_ui_with_layout(
                                Vec2::new(msg_w, 0.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let dot_c = if snap.pair_stale { pal.bad } else { pal.warn };
                                    theme::status_dot(ui, dot_c, 10.0);
                                    let msg = if snap.pair_stale {
                                        tr(lang, "pair_stale_ovl")
                                    } else {
                                        tr(lang, "hero_need_code")
                                    };
                                    ui.add(
                                        Label::new(
                                            RichText::new(msg)
                                                .font(ui_semibold(ui, 13.0))
                                                .color(pal.text),
                                        )
                                        .wrap(),
                                    );
                                },
                            );
                        });
                    });
                });
            }

            if cfg!(windows) {
                ui.add_space(10.0);
                theme::h_divider(ui, pal);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let mut auto_on = snap.cfg.mode == "auto";
                    if theme::toggle_switch(ui, pal, &mut auto_on).changed() {
                        let mut cmd = patch_app_empty(true);
                        if let UiCommand::PatchAppOption { ref mut mode, .. } = cmd {
                            *mode = Some(if auto_on {
                                "auto".to_string()
                            } else {
                                "hotkey".to_string()
                            });
                        }
                        self.controller.send(cmd);
                    }
                    ui.label(
                        RichText::new(tr(lang, "auto"))
                            .font(ui_semibold(ui, 13.0))
                            .color(pal.text),
                    );
                    ui.add_space(8.0);
                    ui.label(RichText::new(tr(lang, "every")).size(12.0).color(pal.muted));
                    let mut interval = snap.cfg.interval.clamp(3, 60);
                    let dv_resp = ui.add(DragValue::new(&mut interval).range(3..=60).speed(0.2));
                    if dv_resp.changed() || dv_resp.drag_stopped() {
                        let save_now =
                            dv_resp.drag_stopped() || dv_resp.lost_focus() || !dv_resp.dragged();
                        let mut cmd = patch_app_empty(save_now);
                        if let UiCommand::PatchAppOption {
                            interval: ref mut iv,
                            ..
                        } = cmd
                        {
                            *iv = if dv_resp.changed() {
                                Some(interval)
                            } else {
                                None
                            };
                        }
                        self.controller.send(cmd);
                    }
                    ui.label(
                        RichText::new(tr(lang, "seconds"))
                            .size(12.0)
                            .color(pal.muted),
                    );
                });
            }
        });

        ui.add_space(14.0);
        {
            let mut fmt = TextFormat::simple(ui_semibold(ui, 11.0), pal.dim);
            fmt.extra_letter_spacing = 0.6;
            let job = LayoutJob::single_section(tr(lang, "sec_modules").to_owned(), fmt);
            ui.label(job);
        }
        ui.add_space(14.0);

        // Zone 2: 3 equal-width Module Cards at >= 680px, stacked cleanly to 1 column when narrow
        // (eliminating header/footer overlap at 840x580 across DE/EN/FR).
        let avail_w = ui.available_width().max(320.0);
        let mod_gap = 12.0;
        let stack_zone2 = avail_w < 680.0;
        let card_w = if stack_zone2 {
            avail_w
        } else {
            ((avail_w - 2.0 * mod_gap) / 3.0).floor().max(180.0)
        };
        let card3_w = if stack_zone2 {
            avail_w
        } else {
            (avail_w - 2.0 * mod_gap - 2.0 * card_w).max(180.0)
        };
        let iw1 = (card_w - 32.0).max(120.0);
        let iw3 = (card3_w - 32.0).max(120.0);

        let ovl_theme_lbl = tr(
            lang,
            if snap.cfg.ovl_theme == "light" {
                "ovl_light"
            } else {
                "ovl_dark"
            },
        );
        let (ovl_val_txt, ovl_meta_txt) = if snap.ovl_test_mode {
            (
                tr(lang, "ovl_test_active").to_string(),
                format!(
                    "{} · {}",
                    zone_short_label(&snap.cfg.ovl_zone, lang),
                    ovl_theme_lbl
                ),
            )
        } else if snap.cfg.overlay {
            let state = tr(
                lang,
                if snap.ovl_locked {
                    "tile_ovl_locked"
                } else {
                    "tile_ovl_free"
                },
            );
            (
                state.to_string(),
                format!(
                    "{} · {}",
                    zone_short_label(&snap.cfg.ovl_zone, lang),
                    ovl_theme_lbl
                ),
            )
        } else {
            (
                tr(lang, "mod_ovl_off").to_string(),
                tr(lang, "r_ovl_on_d").to_string(),
            )
        };

        let (tel_val_txt, tel_meta_txt, tel_meta_good) = if snap.tel_status == TelemetryStatus::Live
        {
            if let Some(ts) = snap.tel_state.as_ref().filter(|t| t.in_game) {
                let ship = if ts.ship.trim().is_empty() {
                    "—"
                } else {
                    ts.ship.trim()
                };
                let loc = if !ts.loc.trim().is_empty() {
                    ts.loc.trim()
                } else {
                    ts.system.trim()
                };
                let val = if !loc.is_empty() {
                    format!("{ship} · {loc}")
                } else {
                    ship.to_string()
                };
                let ph = if ts.phase.trim().is_empty() {
                    "GROUND".to_string()
                } else {
                    ts.phase.trim().to_uppercase()
                };
                let sp = format_speed(ts.speed_ms.unwrap_or(0.0), &snap.cfg.tel_speed_unit);
                let profit = ts.session_profit.unwrap_or(0);
                if profit > 0 {
                    (
                        val,
                        format!("{ph} · {sp} · +{} aUEC", fmt_thousands(profit, lang)),
                        true,
                    )
                } else {
                    (val, format!("{ph} · {sp}"), false)
                }
            } else {
                (
                    tr(lang, "mod_tel_idle").to_string(),
                    snap.cfg.tel_addr.clone(),
                    false,
                )
            }
        } else {
            (
                tr(lang, "mod_tel_idle").to_string(),
                snap.cfg.tel_addr.clone(),
                false,
            )
        };

        let (dk_val_txt, dk_meta_txt) = if snap.deck_active {
            let mode_lbl = tr(
                lang,
                if snap.cfg.deck_lan {
                    "tile_deck_lan"
                } else {
                    "tile_deck_local"
                },
            );
            let safe_url = deck_safe_display_url(snap).unwrap_or("—");
            (mode_lbl, safe_url)
        } else {
            (tr(lang, "mod_dk_idle"), tr(lang, "tile_deck_off"))
        };

        let header_h = ui.spacing().interact_size.y.max(22.0);
        let font_12 = FontId::proportional(12.0);
        let font_12_semi = ui_semibold(ui, 12.0);
        let font_14_semi = ui_semibold(ui, 14.0);
        let font_11_semi = ui_semibold(ui, 11.0);
        let measure_link_w = |ui: &Ui, lbl: &str| -> f32 {
            ui.painter()
                .layout_no_wrap(lbl.to_owned(), font_12_semi.clone(), pal.accent)
                .size()
                .x
                + 18.0
        };
        let measure_pill_w = |ui: &Ui, lbl: &str| -> f32 {
            ui.painter()
                .layout_no_wrap(lbl.to_owned(), font_11_semi.clone(), pal.text)
                .size()
                .x
                + 18.0
        };

        let ovl_footer_left_w = if snap.ovl_test_mode {
            measure_vec_btn_w(ui, BtnStyle::Small, false, tr(lang, "ovl_test_off"), 0.0)
        } else if snap.cfg.overlay {
            let lock_lbl = tr(
                lang,
                if snap.ovl_locked {
                    "ovl_lock_on"
                } else {
                    "ovl_lock_off"
                },
            );
            measure_vec_btn_w(ui, BtnStyle::Small, false, lock_lbl, 0.0)
        } else {
            0.0
        };
        let (tel_lbl, tel_col) = tel_status_badge(snap.tel_status, pal, lang);
        let dk_pill_lbl = tr(lang, if snap.deck_active { "tile_on" } else { "tile_off" });
        let dk_pill_col = if snap.deck_active {
            pal.good
        } else {
            pal.muted
        };

        let ovl_footer_stack = ovl_footer_left_w > 0.0
            && ovl_footer_left_w + 8.0 + measure_link_w(ui, tr(lang, "mod_configure")) > iw1;
        let tel_footer_stack =
            measure_pill_w(ui, tel_lbl) + 8.0 + measure_link_w(ui, tr(lang, "mod_setup")) > iw1;
        let dk_footer_stack =
            measure_pill_w(ui, dk_pill_lbl) + 8.0 + measure_link_w(ui, tr(lang, "mod_open_qr"))
                > iw3;

        let ovl_hdr_stack = ui
            .painter()
            .layout_no_wrap(tr(lang, "tile_ovl").to_owned(), font_14_semi.clone(), pal.text)
            .size()
            .x
            + 48.0
            > iw1;
        let tel_hdr_stack = ui
            .painter()
            .layout_no_wrap(tr(lang, "tile_tel").to_owned(), font_14_semi.clone(), pal.text)
            .size()
            .x
            + 48.0
            > iw1;
        let dk_hdr_stack = ui
            .painter()
            .layout_no_wrap(tr(lang, "tile_deck").to_owned(), font_14_semi.clone(), pal.text)
            .size()
            .x
            + 48.0
            > iw3;

        let measure_card_inner_h =
            |val: &str, meta: &str, meta_semi: bool, iw: f32, hdr_stack: bool, ftr_stack: bool| -> f32 {
                let vh = ui
                    .painter()
                    .layout(val.to_owned(), font_12.clone(), pal.muted, iw)
                    .size()
                    .y
                    .ceil();
                let mf = if meta_semi {
                    font_12_semi.clone()
                } else {
                    font_12.clone()
                };
                let mh = ui
                    .painter()
                    .layout(meta.to_owned(), mf, pal.dim, iw)
                    .size()
                    .y
                    .ceil();
                let hh = if hdr_stack { header_h + 26.0 } else { header_h };
                let fh = if ftr_stack { 54.0 } else { 28.0 };
                hh + 8.0 + vh + 8.0 + mh + 8.0 + 6.0 + fh
            };
        let uniform_inner_h = if stack_zone2 {
            0.0
        } else {
            128.0_f32
                .max(measure_card_inner_h(
                    &ovl_val_txt,
                    &ovl_meta_txt,
                    false,
                    iw1,
                    ovl_hdr_stack,
                    ovl_footer_stack,
                ))
                .max(measure_card_inner_h(
                    &tel_val_txt,
                    &tel_meta_txt,
                    tel_meta_good,
                    iw1,
                    tel_hdr_stack,
                    tel_footer_stack,
                ))
                .max(measure_card_inner_h(
                    dk_val_txt,
                    dk_meta_txt,
                    false,
                    iw3,
                    dk_hdr_stack,
                    dk_footer_stack,
                ))
                .ceil()
        };

        let render_card1 = |app: &mut Self, ui: &mut Ui| {
            theme::card_frame(pal).show(ui, |ui| {
                ui.set_min_size(Vec2::new(iw1, uniform_inner_h));
                ui.set_max_width(iw1);
                ui.spacing_mut().item_spacing.y = 8.0;

                let top_y = ui.cursor().top();
                let mut ovl_on = snap.cfg.overlay;
                if ovl_hdr_stack {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.label(
                            RichText::new(tr(lang, "tile_ovl"))
                                .font(ui_semibold(ui, 14.0))
                                .color(pal.text),
                        );
                        if theme::toggle_switch(ui, pal, &mut ovl_on).changed() {
                            app.controller.send(UiCommand::SetOverlayOn(ovl_on));
                        }
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(tr(lang, "tile_ovl"))
                                .font(ui_semibold(ui, 14.0))
                                .color(pal.text),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::toggle_switch(ui, pal, &mut ovl_on).changed() {
                                app.controller.send(UiCommand::SetOverlayOn(ovl_on));
                            }
                        });
                    });
                }

                ui.add(Label::new(RichText::new(&ovl_val_txt).size(12.0).color(pal.muted)).wrap());
                ui.add(Label::new(RichText::new(&ovl_meta_txt).size(12.0).color(pal.dim)).wrap());

                let ftr_h = if ovl_footer_stack { 54.0 } else { 28.0 };
                if uniform_inner_h > 0.0 {
                    let used_h = ui.cursor().top() - top_y;
                    let pad = (uniform_inner_h - used_h - ftr_h).max(4.0);
                    ui.add_space(pad);
                } else {
                    ui.add_space(4.0);
                }

                if ovl_footer_stack {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        if snap.ovl_test_mode {
                            if theme::vec_button(
                                ui,
                                pal,
                                BtnStyle::Small,
                                None,
                                false,
                                tr(lang, "ovl_test_off"),
                                Vec2::new(0.0, 28.0),
                            )
                            .clicked()
                            {
                                app.controller.send(UiCommand::ToggleOverlayTest {
                                    kind: snap.ovl_test_kind,
                                });
                            }
                        } else if snap.cfg.overlay {
                            let lock_lbl = tr(
                                lang,
                                if snap.ovl_locked {
                                    "ovl_lock_on"
                                } else {
                                    "ovl_lock_off"
                                },
                            );
                            if theme::vec_button(
                                ui,
                                pal,
                                BtnStyle::Small,
                                None,
                                false,
                                lock_lbl,
                                Vec2::new(0.0, 28.0),
                            )
                            .clicked()
                            {
                                app.controller
                                    .send(UiCommand::SetOverlayLocked(!snap.ovl_locked));
                            }
                        }
                        if theme::link_button(ui, pal, tr(lang, "mod_configure"), true).clicked() {
                            app.commit_all_drafts(snap);
                            app.set_page(1);
                        }
                    });
                } else {
                    ui.allocate_ui_with_layout(
                        Vec2::new(iw1, 28.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            if snap.ovl_test_mode {
                                if theme::vec_button(
                                    ui,
                                    pal,
                                    BtnStyle::Small,
                                    None,
                                    false,
                                    tr(lang, "ovl_test_off"),
                                    Vec2::new(0.0, 28.0),
                                )
                                .clicked()
                                {
                                    app.controller.send(UiCommand::ToggleOverlayTest {
                                        kind: snap.ovl_test_kind,
                                    });
                                }
                            } else if snap.cfg.overlay {
                                let lock_lbl = tr(
                                    lang,
                                    if snap.ovl_locked {
                                        "ovl_lock_on"
                                    } else {
                                        "ovl_lock_off"
                                    },
                                );
                                if theme::vec_button(
                                    ui,
                                    pal,
                                    BtnStyle::Small,
                                    None,
                                    false,
                                    lock_lbl,
                                    Vec2::new(0.0, 28.0),
                                )
                                .clicked()
                                {
                                    app.controller
                                        .send(UiCommand::SetOverlayLocked(!snap.ovl_locked));
                                }
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if theme::link_button(ui, pal, tr(lang, "mod_configure"), true)
                                    .clicked()
                                {
                                    app.commit_all_drafts(snap);
                                    app.set_page(1);
                                }
                            });
                        },
                    );
                }
            });
        };

        let render_card2 = |app: &mut Self, ui: &mut Ui| {
            theme::card_frame(pal).show(ui, |ui| {
                ui.set_min_size(Vec2::new(iw1, uniform_inner_h));
                ui.set_max_width(iw1);
                ui.spacing_mut().item_spacing.y = 8.0;

                let top_y = ui.cursor().top();
                let mut tel_on = snap.cfg.tel_on;
                if tel_hdr_stack {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.label(
                            RichText::new(tr(lang, "tile_tel"))
                                .font(ui_semibold(ui, 14.0))
                                .color(pal.text),
                        );
                        if theme::toggle_switch(ui, pal, &mut tel_on).changed() {
                            app.controller.send(UiCommand::SetTelemetryOn(tel_on));
                        }
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(tr(lang, "tile_tel"))
                                .font(ui_semibold(ui, 14.0))
                                .color(pal.text),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::toggle_switch(ui, pal, &mut tel_on).changed() {
                                app.controller.send(UiCommand::SetTelemetryOn(tel_on));
                            }
                        });
                    });
                }

                ui.add(Label::new(RichText::new(&tel_val_txt).size(12.0).color(pal.muted)).wrap());
                let meta_rt = if tel_meta_good {
                    RichText::new(&tel_meta_txt)
                        .font(ui_semibold(ui, 12.0))
                        .color(pal.good)
                } else {
                    RichText::new(&tel_meta_txt).size(12.0).color(pal.dim)
                };
                ui.add(Label::new(meta_rt).wrap());

                let ftr_h = if tel_footer_stack { 54.0 } else { 28.0 };
                if uniform_inner_h > 0.0 {
                    let used_h = ui.cursor().top() - top_y;
                    let pad = (uniform_inner_h - used_h - ftr_h).max(4.0);
                    ui.add_space(pad);
                } else {
                    ui.add_space(4.0);
                }

                if tel_footer_stack {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        theme::pill_badge(ui, pal, tel_lbl, tel_col);
                        if theme::link_button(ui, pal, tr(lang, "mod_setup"), true).clicked() {
                            app.commit_all_drafts(snap);
                            app.set_page(2);
                        }
                    });
                } else {
                    ui.allocate_ui_with_layout(
                        Vec2::new(iw1, 28.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            theme::pill_badge(ui, pal, tel_lbl, tel_col);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if theme::link_button(ui, pal, tr(lang, "mod_setup"), true)
                                    .clicked()
                                {
                                    app.commit_all_drafts(snap);
                                    app.set_page(2);
                                }
                            });
                        },
                    );
                }
            });
        };

        let render_card3 = |app: &mut Self, ui: &mut Ui| {
            theme::card_frame(pal).show(ui, |ui| {
                ui.set_min_size(Vec2::new(iw3, uniform_inner_h));
                ui.set_max_width(iw3);
                ui.spacing_mut().item_spacing.y = 8.0;

                let top_y = ui.cursor().top();
                let mut deck_on = snap.cfg.deck_on;
                if dk_hdr_stack {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.label(
                            RichText::new(tr(lang, "tile_deck"))
                                .font(ui_semibold(ui, 14.0))
                                .color(pal.text),
                        );
                        if theme::toggle_switch(ui, pal, &mut deck_on).changed() {
                            app.controller.send(UiCommand::SetDeckOn(deck_on));
                        }
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(tr(lang, "tile_deck"))
                                .font(ui_semibold(ui, 14.0))
                                .color(pal.text),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::toggle_switch(ui, pal, &mut deck_on).changed() {
                                app.controller.send(UiCommand::SetDeckOn(deck_on));
                            }
                        });
                    });
                }

                ui.add(Label::new(RichText::new(dk_val_txt).size(12.0).color(pal.muted)).wrap());
                ui.add(Label::new(RichText::new(dk_meta_txt).size(12.0).color(pal.dim)).wrap());

                let ftr_h = if dk_footer_stack { 54.0 } else { 28.0 };
                if uniform_inner_h > 0.0 {
                    let used_h = ui.cursor().top() - top_y;
                    let pad = (uniform_inner_h - used_h - ftr_h).max(4.0);
                    ui.add_space(pad);
                } else {
                    ui.add_space(4.0);
                }

                if dk_footer_stack {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        theme::pill_badge(ui, pal, dk_pill_lbl, dk_pill_col);
                        if theme::link_button(ui, pal, tr(lang, "mod_open_qr"), true).clicked() {
                            app.commit_all_drafts(snap);
                            app.set_page(3);
                        }
                    });
                } else {
                    ui.allocate_ui_with_layout(
                        Vec2::new(iw3, 28.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            theme::pill_badge(ui, pal, dk_pill_lbl, dk_pill_col);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if theme::link_button(ui, pal, tr(lang, "mod_open_qr"), true)
                                    .clicked()
                                {
                                    app.commit_all_drafts(snap);
                                    app.set_page(3);
                                }
                            });
                        },
                    );
                }
            });
        };

        if stack_zone2 {
            ui.vertical(|col| {
                col.spacing_mut().item_spacing.y = mod_gap;
                render_card1(self, col);
                render_card2(self, col);
                render_card3(self, col);
            });
        } else {
            ui.horizontal_top(|row| {
                row.spacing_mut().item_spacing.x = 0.0;

                row.allocate_ui_with_layout(
                    Vec2::new(card_w, 0.0),
                    Layout::top_down(Align::LEFT),
                    |ui| render_card1(self, ui),
                );
                row.add_space(mod_gap);
                row.allocate_ui_with_layout(
                    Vec2::new(card_w, 0.0),
                    Layout::top_down(Align::LEFT),
                    |ui| render_card2(self, ui),
                );
                row.add_space(mod_gap);
                row.allocate_ui_with_layout(
                    Vec2::new(card3_w, 0.0),
                    Layout::top_down(Align::LEFT),
                    |ui| render_card3(self, ui),
                );
            });
        }

        ui.add_space(14.0);

        // Zone 3: Bottom 2:3 Row (40% Letzter Scan | 60% Verlauf), filling remaining height cleanly.
        let bot_gap = 14.0;
        let left_w = ((avail_w - bot_gap) * 0.40).floor().max(220.0);
        let right_w = (avail_w - bot_gap - left_w).max(260.0);
        let bot_h = (ui.available_height() - 2.0).max(185.0);
        let bot_inner_h = (bot_h - 28.0).max(150.0);

        ui.horizontal_top(|row| {
            row.spacing_mut().item_spacing.x = 0.0;

            // Left 40%: Letzter Scan.
            row.allocate_ui_with_layout(
                Vec2::new(left_w, bot_h),
                Layout::top_down(Align::LEFT),
                |ui| {
                    theme::card_frame(pal).show(ui, |ui| {
                        let iw = (left_w - 32.0).max(160.0);
                        ui.set_min_size(Vec2::new(iw, bot_inner_h));
                        ui.set_max_width(iw);
                        ui.spacing_mut().item_spacing.y = 8.0;

                        if iw < 235.0 {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                card_title_inline(ui, pal, tr(lang, "last_title"));
                                if theme::link_button(ui, pal, tr(lang, "open_site"), false)
                                    .clicked()
                                {
                                    self.controller.send(UiCommand::OpenWebsite);
                                }
                            });
                        } else {
                            ui.horizontal(|ui| {
                                card_title_inline(ui, pal, tr(lang, "last_title"));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if theme::link_button(ui, pal, tr(lang, "open_site"), false)
                                        .clicked()
                                    {
                                        self.controller.send(UiCommand::OpenWebsite);
                                    }
                                });
                            });
                        }

                        ui.add(
                            Label::new(
                                RichText::new(&snap.last_scan_title)
                                    .font(ui_semibold(ui, 14.0))
                                    .color(pal.text),
                            )
                            .wrap(),
                        );

                        if !snap.last_scan_sub.trim().is_empty() {
                            ui.add(
                                Label::new(
                                    RichText::new(&snap.last_scan_sub)
                                        .size(12.0)
                                        .color(pal.muted),
                                )
                                .wrap(),
                            );
                        }

                        if snap.pending_count > 0 {
                            ui.add_space(4.0);
                            let q_lbl = format!("{} ({})", tr(lang, "q_open"), snap.pending_count);
                            if theme::vec_button(
                                ui,
                                pal,
                                BtnStyle::Primary,
                                Some(IconKind::ArrowR),
                                true,
                                &q_lbl,
                                Vec2::new(0.0, 34.0),
                            )
                            .clicked()
                            {
                                self.controller.send(UiCommand::OpenWebsite);
                            }
                        }
                    });
                },
            );

            row.add_space(bot_gap);

            // Right 60%: Verlauf + PaddleOCR pill + inset monospace log ScrollArea.
            row.allocate_ui_with_layout(
                Vec2::new(right_w, bot_h),
                Layout::top_down(Align::LEFT),
                |ui| {
                    theme::card_frame(pal).show(ui, |ui| {
                        let iw = (right_w - 32.0).max(200.0);
                        ui.set_min_size(Vec2::new(iw, bot_inner_h));
                        ui.set_max_width(iw);
                        ui.spacing_mut().item_spacing.y = 8.0;

                        let card_top = ui.cursor().top();
                        let title_txt = tr(lang, "log");
                        let (eng_txt, eng_col) = if snap.ocr_ready {
                            (tr(lang, "engine_paddle_short"), pal.good)
                        } else if snap.ocr_error.as_non_empty().is_some() {
                            (tr(lang, "badge_err"), pal.bad)
                        } else {
                            (tr(lang, "engine_load"), pal.muted)
                        };
                        let diag_copied = self
                            .copied_diag_until
                            .is_some_and(|until| Instant::now() < until);
                        let diag_lbl = if diag_copied {
                            tr(lang, "diag_copied")
                        } else {
                            tr(lang, "copy_diag")
                        };
                        let title_w = ui
                            .painter()
                            .layout_no_wrap(
                                title_txt.to_owned(),
                                ui_semibold(ui, 12.0),
                                pal.muted,
                            )
                            .size()
                            .x
                            .ceil();
                        let pill_w = (ui
                            .painter()
                            .layout_no_wrap(eng_txt.to_owned(), ui_semibold(ui, 12.0), eng_col)
                            .size()
                            .x
                            + 22.0)
                            .ceil();
                        let diag_btn_w =
                            measure_vec_btn_w(ui, BtnStyle::Small, false, diag_lbl, 0.0);
                        // Stack controls onto row 2 when DE/FR labels exceed narrow 840px card width.
                        let stack_header = title_w + diag_btn_w + pill_w + 16.0 > iw;
                        let mut copy_diag_clicked = false;

                        if stack_header {
                            card_title_inline(ui, pal, title_txt);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                                let pill = theme::pill_badge(ui, pal, eng_txt, eng_col);
                                if let Some(err) = snap.ocr_error.as_non_empty() {
                                    pill.on_hover_text(err);
                                }
                                if theme::vec_button(
                                    ui,
                                    pal,
                                    BtnStyle::Small,
                                    None,
                                    false,
                                    diag_lbl,
                                    Vec2::new(0.0, 24.0),
                                )
                                .clicked()
                                {
                                    copy_diag_clicked = true;
                                }
                            });
                        } else {
                            ui.horizontal(|ui| {
                                card_title_inline(ui, pal, title_txt);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let pill = theme::pill_badge(ui, pal, eng_txt, eng_col);
                                    if let Some(err) = snap.ocr_error.as_non_empty() {
                                        pill.on_hover_text(err);
                                    }
                                    if theme::vec_button(
                                        ui,
                                        pal,
                                        BtnStyle::Small,
                                        None,
                                        false,
                                        diag_lbl,
                                        Vec2::new(0.0, 24.0),
                                    )
                                    .clicked()
                                    {
                                        copy_diag_clicked = true;
                                    }
                                });
                            });
                        }

                        if copy_diag_clicked {
                            let diag_text = build_diagnostics_text(snap);
                            self.try_copy_text(ui.ctx(), CopyTarget::Diag, &diag_text);
                        }
                        self.render_copy_error(ui, pal, lang, CopyTarget::Diag);

                        let used_h = ui.cursor().top() - card_top;
                        let inset_outer_h = (bot_inner_h - used_h).max(110.0);
                        let inset_inner_h = (inset_outer_h - 16.0).max(90.0);

                        theme::inset_box_frame(pal).show(ui, |ui| {
                            let log_iw = (iw - 20.0).max(160.0);
                            ui.set_min_size(Vec2::new(log_iw, inset_inner_h));
                            ui.set_max_width(log_iw);
                            ScrollArea::vertical()
                                .id_salt("overview_activity_log")
                                .max_height(inset_inner_h)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    for line in snap.log_lines.iter().take(MAX_LOG_LINES) {
                                        ui.add(
                                            Label::new(
                                                RichText::new(line)
                                                    .font(FontId::monospace(12.0))
                                                    .color(pal.muted),
                                            )
                                            .wrap(),
                                        );
                                    }
                                    if snap.log_lines.is_empty() {
                                        let ready_line =
                                            format!("{}  {}", self.boot_time, tr(lang, "ready"));
                                        ui.label(
                                            RichText::new(ready_line)
                                                .font(FontId::monospace(12.0))
                                                .color(pal.muted),
                                        );
                                        if snap.ocr_ready {
                                            let ocr_line = format!(
                                                "{}  {}",
                                                self.boot_time,
                                                tr(lang, "engine_paddle")
                                            );
                                            ui.add(
                                                Label::new(
                                                    RichText::new(ocr_line)
                                                        .font(FontId::monospace(12.0))
                                                        .color(pal.muted),
                                                )
                                                .wrap(),
                                            );
                                        } else if let Some(err) = snap.ocr_error.as_non_empty() {
                                            let err_line = format!("{}  {}", self.boot_time, err);
                                            ui.add(
                                                Label::new(
                                                    RichText::new(err_line)
                                                        .font(FontId::monospace(12.0))
                                                        .color(pal.bad),
                                                )
                                                .wrap(),
                                            );
                                        }
                                    }
                                });
                        });
                    });
                },
            );
        });
    }

    // ---- Page 1: Ingame Overlay (50/50 2-col split, 14px gutter, 12px card spacing) ----
    fn render_page_overlay(
        &mut self,
        ui: &mut Ui,
        snap: &UiSnapshot,
        pal: &AppPalette,
        lang: Lang,
    ) {
        // Keep local phase/ship controls synchronized only when test-mode state actually changes,
        // avoiding a 1-frame flicker while an async `SetOverlayTestKind` command is in flight.
        let cur_test = (snap.ovl_test_mode, snap.ovl_test_kind);
        if cur_test != self.last_synced_test {
            self.last_synced_test = cur_test;
            if snap.ovl_test_mode {
                self.ovl_phase = snap.ovl_test_kind.min(2);
                if snap.ovl_test_kind >= 2 {
                    self.ovl_ship = (snap.ovl_test_kind - 2).min(2);
                }
            }
        }

        ui.spacing_mut().item_spacing.y = 0.0;
        page_header(ui, pal, tr(lang, "nav_overlay"), tr(lang, "pg_ovl_sub"));
        ui.add_space(14.0);

        two_columns!(
            ui,
            0.5,
            |ui| {
                ui.spacing_mut().item_spacing.y = 12.0;

                // Left Card 1: Darstellung & Position.
                theme::card_frame(pal).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 10.0;
                    card_title_inline(ui, pal, tr(lang, "ovl_base_card"));
                    ui.add_space(2.0);

                    let mut ovl_on = snap.cfg.overlay;
                    if theme::toggle_row(
                        ui,
                        pal,
                        tr(lang, "r_ovl_on_t"),
                        tr(lang, "r_ovl_on_d"),
                        &mut ovl_on,
                    ) {
                        self.controller.send(UiCommand::SetOverlayOn(ovl_on));
                    }

                    theme::h_divider(ui, pal);

                    let mut ovl_locked = snap.ovl_locked;
                    if theme::toggle_row(
                        ui,
                        pal,
                        tr(lang, "r_ovl_lck_t"),
                        tr(lang, "r_ovl_lck_d"),
                        &mut ovl_locked,
                    ) {
                        self.controller
                            .send(UiCommand::SetOverlayLocked(ovl_locked));
                    }

                    theme::h_divider(ui, pal);

                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.label(
                            RichText::new(tr(lang, "ov_zone"))
                                .size(12.0)
                                .color(pal.muted),
                        );
                        let zone_items: Vec<(String, String)> = ZONE_KEYS
                            .iter()
                            .map(|&(k, i18n_k)| (k.to_string(), tr(lang, i18n_k).to_string()))
                            .collect();
                        let mut cur_zone = snap.cfg.ovl_zone.clone();
                        let sel_lbl = zone_label(&cur_zone, lang);
                        if theme::styled_combo(
                            ui,
                            pal,
                            "ovl_zone_combo",
                            sel_lbl,
                            0.0,
                            &zone_items,
                            &mut cur_zone,
                        ) {
                            let mut cmd = patch_overlay_empty(true);
                            if let UiCommand::PatchOverlay { ref mut zone, .. } = cmd {
                                *zone = Some(cur_zone);
                            }
                            self.controller.send(cmd);
                        }
                    });

                    if snap.monitors.len() > 1 {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 8.0;
                            ui.label(
                                RichText::new(tr(lang, "ov_mon"))
                                    .size(12.0)
                                    .color(pal.muted),
                            );
                            let mut mon_items = Vec::with_capacity(snap.monitors.len() + 1);
                            mon_items
                                .push(("auto".to_string(), tr(lang, "ov_mon_auto").to_string()));
                            for (idx, m) in snap.monitors.iter().enumerate() {
                                mon_items.push((
                                    m.id.clone(),
                                    format!(
                                        "Monitor {}: {} ({}\u{00d7}{})",
                                        idx + 1,
                                        m.name,
                                        m.width,
                                        m.height
                                    ),
                                ));
                            }
                            let mut cur_mon =
                                find_matching_monitor(&snap.cfg.ovl_monitor, &snap.monitors)
                                    .map(|(_, m)| m.id.clone())
                                    .unwrap_or_else(|| "auto".to_string());
                            let sel_lbl =
                                monitor_display_label(&snap.cfg.ovl_monitor, &snap.monitors, lang);
                            if theme::styled_combo(
                                ui,
                                pal,
                                "ovl_mon_combo",
                                &sel_lbl,
                                0.0,
                                &mon_items,
                                &mut cur_mon,
                            ) {
                                let mut cmd = patch_overlay_empty(true);
                                if let UiCommand::PatchOverlay {
                                    ref mut monitor, ..
                                } = cmd
                                {
                                    *monitor = Some(cur_mon);
                                }
                                self.controller.send(cmd);
                            }
                        });
                    }

                    let theme_avail_w = ui.available_width();
                    let mut cur_theme = snap.cfg.ovl_theme.clone();
                    let theme_opts = [
                        ("dark", tr(lang, "ovl_dark")),
                        ("light", tr(lang, "ovl_light")),
                    ];
                    let theme_changed = if theme_avail_w < 305.0 {
                        let mut changed = false;
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 6.0;
                            ui.label(
                                RichText::new(tr(lang, "ovl_theme"))
                                    .font(theme::resolve_medium(ui, 13.0))
                                    .color(pal.text),
                            );
                            if theme::seg_control(ui, pal, &theme_opts, &mut cur_theme, 32.0, true)
                            {
                                changed = true;
                            }
                        });
                        changed
                    } else {
                        let mut changed = false;
                        ui.allocate_ui_with_layout(
                            Vec2::new(theme_avail_w, 32.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.label(
                                    RichText::new(tr(lang, "ovl_theme"))
                                        .font(theme::resolve_medium(ui, 13.0))
                                        .color(pal.text),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if theme::seg_control(
                                        ui,
                                        pal,
                                        &theme_opts,
                                        &mut cur_theme,
                                        32.0,
                                        false,
                                    ) {
                                        changed = true;
                                    }
                                });
                            },
                        );
                        changed
                    };
                    if theme_changed {
                        let mut cmd = patch_overlay_empty(true);
                        if let UiCommand::PatchOverlay { ref mut theme, .. } = cmd {
                            *theme = Some(cur_theme);
                        }
                        self.controller.send(cmd);
                    }

                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        let mut op = snap.cfg.ovl_opacity.clamp(30, 98);
                        let trans = 100u8.saturating_sub(op);
                        ui.label(
                            RichText::new(tf(
                                lang,
                                "ovl_op_lbl",
                                &[&trans.to_string(), &op.to_string()],
                            ))
                            .size(12.0)
                            .color(pal.muted),
                        );
                        let sl_resp = theme::amber_slider(ui, pal, &mut op, 30..=98);
                        if sl_resp.changed() || sl_resp.drag_stopped() {
                            let save_now =
                                sl_resp.drag_stopped() || sl_resp.clicked() || !sl_resp.dragged();
                            let mut cmd = patch_overlay_empty(save_now);
                            if let UiCommand::PatchOverlay {
                                ref mut opacity, ..
                            } = cmd
                            {
                                *opacity = if sl_resp.changed() { Some(op) } else { None };
                            }
                            self.controller.send(cmd);
                        }
                    });
                });

                // Left Card 2: Overlay Tastenkürzel.
                theme::card_frame(pal).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 8.0;

                    ui.horizontal(|ui| {
                        card_title_inline(ui, pal, tr(lang, "ovl_keys_card"));
                        if snap.is_wayland {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let mut btn_resp = theme::vec_button(
                                    ui,
                                    pal,
                                    BtnStyle::Small,
                                    None,
                                    false,
                                    tr(lang, "ov_sys_keys"),
                                    Vec2::new(0.0, 26.0),
                                );
                                if let Some(hk_st) = snap.hotkey_status.as_non_empty() {
                                    btn_resp = btn_resp.on_hover_text(hk_st);
                                }
                                if btn_resp.clicked() {
                                    self.controller.send(UiCommand::ConfigureSystemShortcuts);
                                }
                            });
                        }
                    });
                    ui.add_space(2.0);

                    let ovl_k = overlay_hotkey_label(&snap.cfg, lang);
                    self.render_hotkey_record_row(
                        ui,
                        pal,
                        lang,
                        tr(lang, "k_ovl"),
                        &ovl_k,
                        HotkeySlot::Overlay,
                    );
                    theme::h_divider(ui, pal);

                    let lock_k = lock_hotkey_label(&snap.cfg, lang);
                    self.render_hotkey_record_row(
                        ui,
                        pal,
                        lang,
                        tr(lang, "k_lock"),
                        &lock_k,
                        HotkeySlot::Lock,
                    );
                    theme::h_divider(ui, pal);

                    let peek_k = peek_hotkey_label(&snap.cfg, lang);
                    self.render_hotkey_record_row(
                        ui,
                        pal,
                        lang,
                        tr(lang, "k_peek"),
                        &peek_k,
                        HotkeySlot::Peek,
                    );

                    self.render_hotkey_feedback(ui, pal, true);
                });
            },
            |ui| {
                ui.spacing_mut().item_spacing.y = 12.0;

                // Right Card 1: Position & Echt Vorschau.
                theme::card_frame(pal).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 8.0;

                    let prev_w = ui.available_width().max(180.0);
                    let show_reset = snap.cfg.ovl_zone == "custom" || snap.cfg.ovl_x.is_some();
                    let test_lbl = tr(
                        lang,
                        if snap.ovl_test_mode {
                            "ovl_test_off"
                        } else {
                            "ovl_test_on"
                        },
                    );
                    let prev_title_font = ui_semibold(ui, 14.0);
                    let prev_title_w = ui.fonts(|f| {
                        f.layout_no_wrap(
                            tr(lang, "ovl_prev_card").to_string(),
                            prev_title_font,
                            pal.text,
                        )
                        .rect
                        .width()
                    });
                    let test_btn_w = measure_vec_btn_w(ui, BtnStyle::Small, false, test_lbl, 80.0);
                    let reset_btn_w = if show_reset {
                        measure_vec_btn_w(
                            ui,
                            BtnStyle::Small,
                            false,
                            tr(lang, "ov_pos_reset"),
                            56.0,
                        ) + 6.0
                    } else {
                        0.0
                    };
                    if prev_w < prev_title_w + test_btn_w + reset_btn_w + 16.0 {
                        card_title_inline(ui, pal, tr(lang, "ovl_prev_card"));
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if theme::vec_button(
                                ui,
                                pal,
                                BtnStyle::Small,
                                None,
                                false,
                                test_lbl,
                                Vec2::new(0.0, 26.0),
                            )
                            .clicked()
                            {
                                let kind = self.selected_ovl_test_kind();
                                self.controller.send(UiCommand::ToggleOverlayTest { kind });
                            }
                            if show_reset
                                && theme::vec_button(
                                    ui,
                                    pal,
                                    BtnStyle::Small,
                                    None,
                                    false,
                                    tr(lang, "ov_pos_reset"),
                                    Vec2::new(0.0, 26.0),
                                )
                                .clicked()
                            {
                                self.controller.send(UiCommand::ResetOverlayPosition);
                            }
                        });
                    } else {
                        ui.horizontal(|ui| {
                            card_title_inline(ui, pal, tr(lang, "ovl_prev_card"));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if theme::vec_button(
                                    ui,
                                    pal,
                                    BtnStyle::Small,
                                    None,
                                    false,
                                    test_lbl,
                                    Vec2::new(0.0, 26.0),
                                )
                                .clicked()
                                {
                                    let kind = self.selected_ovl_test_kind();
                                    self.controller.send(UiCommand::ToggleOverlayTest { kind });
                                }

                                if show_reset
                                    && theme::vec_button(
                                        ui,
                                        pal,
                                        BtnStyle::Small,
                                        None,
                                        false,
                                        tr(lang, "ov_pos_reset"),
                                        Vec2::new(0.0, 26.0),
                                    )
                                    .clicked()
                                {
                                    self.controller.send(UiCommand::ResetOverlayPosition);
                                }
                            });
                        });
                    }
                    ui.add_space(2.0);

                    theme::overlay_preview_widget(
                        ui,
                        pal,
                        snap.cfg.overlay || snap.ovl_test_mode,
                        snap.ovl_locked,
                        &snap.cfg.ovl_zone,
                        &snap.cfg.ovl_theme,
                        snap.cfg.ovl_opacity,
                        snap.cfg.ovl_zen,
                        tr(lang, "ovl_prev_off"),
                        tr(lang, "ov_free_prev"),
                        tr(lang, "ov_zen_prev"),
                    );

                    let mut phase_str = match self.ovl_phase {
                        0 => "orbit".to_string(),
                        1 => "qt".to_string(),
                        _ => "grid".to_string(),
                    };
                    if theme::seg_control(
                        ui,
                        pal,
                        &[
                            ("orbit", tr(lang, "ovl_m_orbit")),
                            ("qt", tr(lang, "ovl_m_qt")),
                            ("grid", tr(lang, "ovl_m_grid")),
                        ],
                        &mut phase_str,
                        30.0,
                        true,
                    ) {
                        self.ovl_phase = match phase_str.as_str() {
                            "orbit" => 0,
                            "qt" => 1,
                            _ => 2,
                        };
                        let kind = self.selected_ovl_test_kind();
                        self.controller.send(UiCommand::SetOverlayTestKind(kind));
                    }

                    if self.ovl_phase == 2 {
                        let mut ship_str = self.ovl_ship.min(2).to_string();
                        if theme::seg_control(
                            ui,
                            pal,
                            &[
                                ("0", "C2 Hercules"),
                                ("1", "Hull C"),
                                ("2", "Caterpillar"),
                            ],
                            &mut ship_str,
                            28.0,
                            true,
                        ) {
                            if let Ok(idx) = ship_str.parse::<u8>() {
                                self.ovl_ship = idx.min(2);
                                let kind = 2 + self.ovl_ship;
                                self.controller.send(UiCommand::SetOverlayTestKind(kind));
                            }
                        }
                    }

                    ui.add(
                        Label::new(
                            RichText::new(tr(lang, "ovl_test_hint"))
                                .size(12.0)
                                .color(pal.dim),
                        )
                        .wrap(),
                    );

                    if snap.is_gamescope {
                        theme::warn_strip_frame(pal).show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.add(
                                Label::new(
                                    RichText::new(tr(lang, "gamescope_warn"))
                                        .size(12.0)
                                        .color(pal.warn),
                                )
                                .wrap(),
                            );
                        });
                    }
                });

                // Right Card 2: Schutzfunktionen.
                theme::card_frame(pal).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 10.0;
                    card_title_inline(ui, pal, tr(lang, "ovl_prot_card"));
                    ui.add_space(2.0);

                    let mut ship_bar = snap.cfg.ovl_ship_bar;
                    if theme::toggle_row(
                        ui,
                        pal,
                        tr(lang, "r_ovl_ship_t"),
                        tr(lang, "r_ovl_ship_d"),
                        &mut ship_bar,
                    ) {
                        let mut cmd = patch_overlay_empty(true);
                        if let UiCommand::PatchOverlay {
                            ship_bar: ref mut f,
                            ..
                        } = cmd
                        {
                            *f = Some(ship_bar);
                        }
                        self.controller.send(cmd);
                    }

                    theme::h_divider(ui, pal);

                    let mut ghost = snap.cfg.ovl_ghost;
                    if theme::toggle_row(
                        ui,
                        pal,
                        tr(lang, "r_ovl_ghost_t"),
                        tr(lang, "r_ovl_ghost_d"),
                        &mut ghost,
                    ) {
                        let mut cmd = patch_overlay_empty(true);
                        if let UiCommand::PatchOverlay {
                            ghost: ref mut f, ..
                        } = cmd
                        {
                            *f = Some(ghost);
                        }
                        self.controller.send(cmd);
                    }

                    theme::h_divider(ui, pal);

                    let mut autohide = snap.cfg.ovl_autohide;
                    if theme::toggle_row(
                        ui,
                        pal,
                        tr(lang, "r_ovl_hide_t"),
                        tr(lang, "r_ovl_hide_d"),
                        &mut autohide,
                    ) {
                        let mut cmd = patch_overlay_empty(true);
                        if let UiCommand::PatchOverlay {
                            autohide: ref mut f,
                            ..
                        } = cmd
                        {
                            *f = Some(autohide);
                        }
                        self.controller.send(cmd);
                    }
                });

                // Right Collapsible Card 3: Erweiterte Modi (collapsed by default).
                theme::collapsible_card(
                    ui,
                    pal,
                    "ovl_adv_modes",
                    tr(lang, "col_ovl_adv_t"),
                    tr(lang, "col_ovl_adv_s"),
                    |ui| {
                        let mut zen = snap.cfg.ovl_zen;
                        if theme::toggle_row(
                            ui,
                            pal,
                            tr(lang, "r_ovl_zen_t"),
                            tr(lang, "r_ovl_zen_d"),
                            &mut zen,
                        ) {
                            let mut cmd = patch_overlay_empty(true);
                            if let UiCommand::PatchOverlay {
                                zen: ref mut f, ..
                            } = cmd
                            {
                                *f = Some(zen);
                            }
                            self.controller.send(cmd);
                        }

                        theme::h_divider(ui, pal);

                        let mut oled = snap.cfg.ovl_oled;
                        if theme::toggle_row(
                            ui,
                            pal,
                            tr(lang, "r_ovl_oled_t"),
                            tr(lang, "r_ovl_oled_d"),
                            &mut oled,
                        ) {
                            let mut cmd = patch_overlay_empty(true);
                            if let UiCommand::PatchOverlay {
                                oled: ref mut f, ..
                            } = cmd
                            {
                                *f = Some(oled);
                            }
                            self.controller.send(cmd);
                        }

                        theme::h_divider(ui, pal);

                        let mut audio = snap.cfg.audio_copilot;
                        if theme::toggle_row(
                            ui,
                            pal,
                            tr(lang, "r_audio_t"),
                            tr(lang, "r_audio_d"),
                            &mut audio,
                        ) {
                            let mut cmd = patch_overlay_empty(true);
                            if let UiCommand::PatchOverlay {
                                audio_copilot: ref mut f,
                                ..
                            } = cmd
                            {
                                *f = Some(audio);
                            }
                            self.controller.send(cmd);
                        }

                        if cfg!(windows) {
                            theme::h_divider(ui, pal);
                            let mut excl = snap.cfg.ovl_exclude_capture;
                            if theme::toggle_row(
                                ui,
                                pal,
                                tr(lang, "ov_excl_cap"),
                                "",
                                &mut excl,
                            ) {
                                let mut cmd = patch_overlay_empty(true);
                                if let UiCommand::PatchOverlay {
                                    exclude_capture: ref mut f,
                                    ..
                                } = cmd
                                {
                                    *f = Some(excl);
                                }
                                self.controller.send(cmd);
                            }
                        }
                    },
                );
            },
        );
    }

    // ---- Page 2: Telemetrie & Sync (max_width 740px, 14px spacing) ----
    fn render_page_telemetry(
        &mut self,
        ui: &mut Ui,
        snap: &UiSnapshot,
        pal: &AppPalette,
        lang: Lang,
    ) {
        let sheet_w = ui.available_width().clamp(280.0, 740.0);
        ui.allocate_ui_with_layout(
            Vec2::new(sheet_w, 0.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.set_width(sheet_w);
                ui.spacing_mut().item_spacing.y = 14.0;

                page_header(ui, pal, tr(lang, "nav_telemetry"), tr(lang, "pg_tel_sub"));

                // Card 1: Star Citizen 5.0 Live Telemetrie.
                theme::card_frame(pal).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 10.0;

                    let (tel_lbl, tel_col) = tel_status_badge(snap.tel_status, pal, lang);
                    ui.horizontal(|ui| {
                        card_title_inline(ui, pal, tr(lang, "tel_card"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            theme::pill_badge(ui, pal, tel_lbl, tel_col);
                        });
                    });

                    let mut tel_on = snap.cfg.tel_on;
                    if theme::toggle_row(
                        ui,
                        pal,
                        tr(lang, "r_tel_on_t"),
                        tr(lang, "r_tel_on_d"),
                        &mut tel_on,
                    ) {
                        self.controller.send(UiCommand::SetTelemetryOn(tel_on));
                    }

                    theme::h_divider(ui, pal);

                    // Horizontal row: left Passphrase + Zeigen/Verbergen | right Geschwindigkeit km/h | m/s.
                    let row_w = ui.available_width().max(260.0);
                    let unit_col_w = 112.0;
                    let pw_col_w = (row_w - unit_col_w - 14.0).max(160.0);
                    ui.horizontal_top(|row| {
                        row.spacing_mut().item_spacing.x = 0.0;
                        row.allocate_ui_with_layout(
                            Vec2::new(pw_col_w, 0.0),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                ui.set_width(pw_col_w);
                                ui.spacing_mut().item_spacing.y = 5.0;
                                ui.label(
                                    RichText::new(tr(lang, "tel_pass"))
                                        .size(12.0)
                                        .color(pal.muted),
                                );
                                let eye_lbl = tr(
                                    lang,
                                    if self.tel_pass_shown {
                                        "ovl_hide_pw"
                                    } else {
                                        "ovl_show_pw"
                                    },
                                );
                                let eye_w = measure_vec_btn_w(ui, BtnStyle::Small, false, eye_lbl, 68.0);
                                let edit_w = (pw_col_w - eye_w - 8.0).max(100.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let resp = ui.add_sized(
                                        Vec2::new(edit_w, 34.0),
                                        TextEdit::singleline(&mut self.draft_tel_pass)
                                            .min_size(Vec2::new(edit_w, 34.0))
                                            .password(!self.tel_pass_shown)
                                            .char_limit(128)
                                            .margin(Margin::symmetric(11.0, 8.0))
                                            .vertical_align(Align::Center)
                                            .hint_text(
                                                RichText::new(tr(lang, "tel_pass_ph"))
                                                    .color(pal.dim),
                                            ),
                                    );
                                    let enter = resp.lost_focus()
                                        && ui.input(|i| i.key_pressed(Key::Enter));
                                    if resp.lost_focus() || enter {
                                        self.commit_tel_pass(snap);
                                    }
                                    if theme::vec_button(
                                        ui,
                                        pal,
                                        BtnStyle::Small,
                                        None,
                                        false,
                                        eye_lbl,
                                        Vec2::new(eye_w, 34.0),
                                    )
                                    .clicked()
                                    {
                                        self.tel_pass_shown = !self.tel_pass_shown;
                                    }
                                });
                            },
                        );

                        row.add_space(14.0);

                        row.allocate_ui_with_layout(
                            Vec2::new(unit_col_w, 0.0),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                ui.set_width(unit_col_w);
                                ui.spacing_mut().item_spacing.y = 5.0;
                                ui.label(
                                    RichText::new(tr(lang, "tel_unit"))
                                        .size(12.0)
                                        .color(pal.muted),
                                );
                                let mut unit = snap.cfg.tel_speed_unit.clone();
                                if theme::seg_control(
                                    ui,
                                    pal,
                                    &[("kmh", "km/h"), ("ms", "m/s")],
                                    &mut unit,
                                    34.0,
                                    true,
                                ) {
                                    self.controller.send(UiCommand::PatchTelSpeedUnit(unit));
                                }
                            },
                        );
                    });

                    ui.add(
                        Label::new(
                            RichText::new(tr(lang, "tel_privacy_hint"))
                                .size(12.0)
                                .color(pal.dim),
                        )
                        .wrap(),
                    );
                });

                // Card 2: Website & OBS Co Pilot Sync (Opt In) — 2-col x 3-row compact_toggle_cell grid.
                theme::card_frame(pal).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 10.0;
                    card_title_inline(ui, pal, tr(lang, "sync_card"));

                    let gw = ui.available_width().max(260.0);
                    let col_gap = 24.0;
                    let col_w = ((gw - col_gap) * 0.5).floor().max(120.0);
                    let col2_w = (gw - col_gap - col_w).max(120.0);

                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 12.0;
                        ui.add_space(2.0);

                        // Row 0: Ship | Loc
                        ui.horizontal_top(|row| {
                            row.spacing_mut().item_spacing.x = 0.0;
                            row.allocate_ui_with_layout(
                                Vec2::new(col_w, 0.0),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    ui.set_width(col_w);
                                    let mut v = snap.cfg.tel_sync_ship;
                                    if theme::compact_toggle_cell(
                                        ui,
                                        pal,
                                        tr(lang, "sync_ship"),
                                        &mut v,
                                    ) {
                                        let mut cmd = patch_tel_sync_empty();
                                        if let UiCommand::PatchTelSync { ref mut ship, .. } = cmd {
                                            *ship = Some(v);
                                        }
                                        self.controller.send(cmd);
                                    }
                                },
                            );
                            row.add_space(col_gap);
                            row.allocate_ui_with_layout(
                                Vec2::new(col2_w, 0.0),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    ui.set_width(col2_w);
                                    let mut v = snap.cfg.tel_sync_loc;
                                    if theme::compact_toggle_cell(
                                        ui,
                                        pal,
                                        tr(lang, "sync_loc"),
                                        &mut v,
                                    ) {
                                        let mut cmd = patch_tel_sync_empty();
                                        if let UiCommand::PatchTelSync { ref mut loc, .. } = cmd {
                                            *loc = Some(v);
                                        }
                                        self.controller.send(cmd);
                                    }
                                },
                            );
                        });

                        // Row 1: Autostep | Contract
                        ui.horizontal_top(|row| {
                            row.spacing_mut().item_spacing.x = 0.0;
                            row.allocate_ui_with_layout(
                                Vec2::new(col_w, 0.0),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    ui.set_width(col_w);
                                    let mut v = snap.cfg.tel_autostep;
                                    if theme::compact_toggle_cell(
                                        ui,
                                        pal,
                                        tr(lang, "sync_autostep"),
                                        &mut v,
                                    ) {
                                        let mut cmd = patch_tel_sync_empty();
                                        if let UiCommand::PatchTelSync {
                                            ref mut autostep, ..
                                        } = cmd
                                        {
                                            *autostep = Some(v);
                                        }
                                        self.controller.send(cmd);
                                    }
                                },
                            );
                            row.add_space(col_gap);
                            row.allocate_ui_with_layout(
                                Vec2::new(col2_w, 0.0),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    ui.set_width(col2_w);
                                    let mut v = snap.cfg.tel_sync_contract;
                                    if theme::compact_toggle_cell(
                                        ui,
                                        pal,
                                        tr(lang, "sync_contract"),
                                        &mut v,
                                    ) {
                                        let mut cmd = patch_tel_sync_empty();
                                        if let UiCommand::PatchTelSync {
                                            ref mut contract, ..
                                        } = cmd
                                        {
                                            *contract = Some(v);
                                        }
                                        self.controller.send(cmd);
                                    }
                                },
                            );
                        });

                        // Row 2: Session | Budget
                        ui.horizontal_top(|row| {
                            row.spacing_mut().item_spacing.x = 0.0;
                            row.allocate_ui_with_layout(
                                Vec2::new(col_w, 0.0),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    ui.set_width(col_w);
                                    let mut v = snap.cfg.tel_sync_session;
                                    if theme::compact_toggle_cell(
                                        ui,
                                        pal,
                                        tr(lang, "sync_session"),
                                        &mut v,
                                    ) {
                                        let mut cmd = patch_tel_sync_empty();
                                        if let UiCommand::PatchTelSync {
                                            ref mut session, ..
                                        } = cmd
                                        {
                                            *session = Some(v);
                                        }
                                        self.controller.send(cmd);
                                    }
                                },
                            );
                            row.add_space(col_gap);
                            row.allocate_ui_with_layout(
                                Vec2::new(col2_w, 0.0),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    ui.set_width(col2_w);
                                    let mut v = snap.cfg.tel_sync_budget;
                                    if theme::compact_toggle_cell(
                                        ui,
                                        pal,
                                        tr(lang, "sync_budget"),
                                        &mut v,
                                    ) {
                                        let mut cmd = patch_tel_sync_empty();
                                        if let UiCommand::PatchTelSync { ref mut budget, .. } = cmd
                                        {
                                            *budget = Some(v);
                                        }
                                        self.controller.send(cmd);
                                    }
                                },
                            );
                        });

                        ui.add_space(2.0);
                    });

                    ui.add(
                        Label::new(
                            RichText::new(tr(lang, "sync_budget_hint"))
                                .size(12.0)
                                .color(pal.dim),
                        )
                        .wrap(),
                    );
                });

                // Card 3: Game.log Auto Preise.
                theme::card_frame(pal).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 10.0;

                    let (gl_badge_txt, gl_badge_col) = gamelog_status_badge(snap, pal, lang);
                    ui.horizontal(|ui| {
                        card_title_inline(ui, pal, tr(lang, "glog_card"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            theme::pill_badge(ui, pal, &gl_badge_txt, gl_badge_col);
                        });
                    });

                    let mut gl_on = snap.cfg.gamelog;
                    if theme::toggle_row(
                        ui,
                        pal,
                        tr(lang, "glog_on_t"),
                        tr(lang, "glog_on_d"),
                        &mut gl_on,
                    ) {
                        self.controller.send(UiCommand::SetGameLogOn(gl_on));
                    }

                    theme::h_divider(ui, pal);

                    let pick_lbl = tr(lang, if cfg!(windows) { "gl_pick" } else { "glog_pick" });
                    let auto_lbl = tr(lang, "glog_auto");
                    let pick_w = measure_vec_btn_w(ui, BtnStyle::Small, false, pick_lbl, 0.0);
                    let auto_w = measure_vec_btn_w(ui, BtnStyle::Small, false, auto_lbl, 0.0);
                    let path_w = (ui.available_width() - pick_w - auto_w - 16.0).max(120.0);
                    let (disp, col) = gamelog_path_display(snap, pal, lang);
                    let inner_w = (path_w - 20.0).max(80.0);
                    let text_h = ui
                        .painter()
                        .layout(disp.clone(), FontId::monospace(12.0), col, inner_w)
                        .size()
                        .y
                        .ceil();
                    // 32px total outer height minus 12px top/bottom inset margin = 20px min inner height.
                    let box_inner_h = text_h.max(20.0);

                    ui.horizontal_top(|row| {
                        row.spacing_mut().item_spacing.x = 0.0;
                        row.allocate_ui_with_layout(
                            Vec2::new(path_w, 0.0),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                theme::inset_box_frame(pal)
                                    .inner_margin(Margin::symmetric(10.0, 6.0))
                                    .show(ui, |ui| {
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(inner_w, box_inner_h),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.set_min_size(Vec2::new(inner_w, box_inner_h));
                                                ui.add(
                                                    Label::new(
                                                        RichText::new(&disp)
                                                            .font(FontId::monospace(12.0))
                                                            .color(col),
                                                    )
                                                    .wrap(),
                                                );
                                            },
                                        );
                                    });
                            },
                        );

                        row.add_space(8.0);
                        if theme::vec_button(
                            row,
                            pal,
                            BtnStyle::Small,
                            None,
                            false,
                            pick_lbl,
                            Vec2::new(pick_w, 32.0),
                        )
                        .clicked()
                        {
                            self.controller.send(UiCommand::PickGameLogFolder);
                        }

                        row.add_space(8.0);
                        if theme::vec_button(
                            row,
                            pal,
                            BtnStyle::Small,
                            None,
                            false,
                            auto_lbl,
                            Vec2::new(auto_w, 32.0),
                        )
                        .clicked()
                        {
                            self.controller
                                .send(UiCommand::SetGameLogPath(String::new()));
                        }
                    });
                });

                // Collapsible Card 4: Diagnose & Profi Tipps (collapsed by default).
                theme::collapsible_card(
                    ui,
                    pal,
                    "tel_diag_col",
                    tr(lang, "col_diag_t"),
                    tr(lang, "col_diag_s"),
                    |ui| {
                        ui.add(
                            Label::new(
                                RichText::new(tr(lang, "doc_disp_hint"))
                                    .size(12.0)
                                    .color(pal.dim),
                            )
                            .wrap(),
                        );

                        let doc_lbl = if snap.tel_diag_busy {
                            tr(lang, "doc_busy")
                        } else {
                            tr(lang, "doc_btn")
                        };
                        ui.add_enabled_ui(!snap.tel_diag_busy, |ui| {
                            if theme::vec_button(
                                ui,
                                pal,
                                BtnStyle::Small,
                                None,
                                false,
                                doc_lbl,
                                Vec2::new(ui.available_width(), 34.0),
                            )
                            .clicked()
                            {
                                self.commit_tel_pass(snap);
                                self.controller.send(UiCommand::RunTelemetryDoctor);
                            }
                        });

                        if !snap.tel_diag.is_empty() {
                            theme::inset_box_frame(pal).show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.spacing_mut().item_spacing.y = 4.0;
                                for step in &snap.tel_diag {
                                    ui.horizontal_top(|ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        if step.ok && !step.warn {
                                            let (ico_r, _) = ui.allocate_exact_size(
                                                Vec2::new(16.0, 16.0),
                                                Sense::hover(),
                                            );
                                            if ui.is_rect_visible(ico_r) {
                                                draw_icon(
                                                    ui.painter(),
                                                    ico_r.center(),
                                                    14.0,
                                                    IconKind::Check,
                                                    pal.good,
                                                    1.8,
                                                    false,
                                                );
                                            }
                                        } else {
                                            let (tag, col) = if step.warn {
                                                ("[!]", pal.warn)
                                            } else {
                                                ("[X]", pal.bad)
                                            };
                                            ui.label(
                                                RichText::new(tag)
                                                    .font(ui_mono_semibold(ui, 12.0))
                                                    .color(col),
                                            );
                                        }
                                        ui.add(
                                            Label::new(
                                                RichText::new(&step.text)
                                                    .font(FontId::monospace(12.0))
                                                    .color(pal.text),
                                            )
                                            .wrap(),
                                        );
                                    });
                                }
                            });
                        }
                    },
                );
            },
        );
    }

    // ---- Page 3: Handy & Tablet (50/50 2-col split, 14px gutter) ----
    fn render_page_deck(
        &mut self,
        ui: &mut Ui,
        snap: &UiSnapshot,
        pal: &AppPalette,
        lang: Lang,
    ) {
        ui.spacing_mut().item_spacing.y = 0.0;
        page_header(ui, pal, tr(lang, "nav_deck"), tr(lang, "pg_dk_sub"));
        ui.add_space(14.0);

        two_columns!(
            ui,
            0.5,
            |ui| {
                ui.spacing_mut().item_spacing.y = 12.0;

                // Left Card 1: Lokaler Flight Deck Server.
                theme::card_frame(pal).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 10.0;

                    let (dk_lbl, dk_col) = if snap.deck_active {
                        (
                            tr(
                                lang,
                                if snap.cfg.deck_lan {
                                    "tile_deck_lan"
                                } else {
                                    "tile_deck_local"
                                },
                            ),
                            pal.good,
                        )
                    } else {
                        (tr(lang, "tile_off"), pal.muted)
                    };
                    let iw = ui.available_width().max(120.0);
                    let title_txt = tr(lang, "deck_srv_card");
                    let title_w = ui
                        .painter()
                        .layout_no_wrap(title_txt.to_owned(), ui_semibold(ui, 12.0), pal.muted)
                        .size()
                        .x;
                    let pill_w = ui
                        .painter()
                        .layout_no_wrap(dk_lbl.to_owned(), ui_semibold(ui, 11.0), dk_col)
                        .size()
                        .x
                        + 18.0;
                    if title_w + 8.0 + pill_w > iw {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            card_title_inline(ui, pal, title_txt);
                            theme::pill_badge(ui, pal, dk_lbl, dk_col);
                        });
                    } else {
                        ui.horizontal(|ui| {
                            card_title_inline(ui, pal, title_txt);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                theme::pill_badge(ui, pal, dk_lbl, dk_col);
                            });
                        });
                    }
                    ui.add_space(2.0);

                    let mut deck_on = snap.cfg.deck_on;
                    if theme::toggle_row(
                        ui,
                        pal,
                        tr(lang, "r_dk_on_t"),
                        tr(lang, "r_dk_on_d"),
                        &mut deck_on,
                    ) {
                        self.controller.send(UiCommand::SetDeckOn(deck_on));
                    }

                    theme::h_divider(ui, pal);

                    let mut deck_lan = snap.cfg.deck_lan;
                    if theme::toggle_row(
                        ui,
                        pal,
                        tr(lang, "r_dk_lan_t"),
                        tr(lang, "r_dk_lan_d"),
                        &mut deck_lan,
                    ) {
                        self.controller.send(UiCommand::SetDeckLan(deck_lan));
                    }
                });

                // Left Card 2: Direktzugriff & Browser Link.
                theme::card_frame(pal).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 10.0;
                    card_title_inline(ui, pal, tr(lang, "deck_link_card"));
                    ui.add_space(2.0);

                    let shown_url = if snap.deck_active {
                        deck_safe_display_url(snap).unwrap_or("—")
                    } else {
                        "—"
                    };
                    theme::inset_box_frame(pal)
                        .inner_margin(Margin::symmetric(10.0, 6.0))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.add(
                                Label::new(
                                    RichText::new(shown_url)
                                        .font(FontId::monospace(12.0))
                                        .color(pal.text),
                                )
                                .wrap(),
                            );
                        });

                    let deck_url_opt = snap.deck_url.as_non_empty().filter(|_| snap.deck_active);
                    let row_w = ui.available_width().max(140.0);
                    let copied = self
                        .copied_deck_until
                        .is_some_and(|until| Instant::now() < until);
                    let open_lbl = tr(lang, "deck_open");
                    let cp_lbl = if copied {
                        tr(lang, "copied")
                    } else {
                        tr(lang, "deck_copy")
                    };
                    let w_open = measure_vec_btn_w(ui, BtnStyle::Small, false, open_lbl, 80.0);
                    let w_copy = measure_vec_btn_w(ui, BtnStyle::Small, false, cp_lbl, 80.0);
                    let stack_btns = w_open + 8.0 + w_copy > row_w;

                    ui.add_enabled_ui(deck_url_opt.is_some(), |ui| {
                        if stack_btns {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 8.0;
                                if theme::vec_button(
                                    ui,
                                    pal,
                                    BtnStyle::Small,
                                    None,
                                    false,
                                    open_lbl,
                                    Vec2::new(row_w, 34.0),
                                )
                                .clicked()
                                {
                                    if let Some(url) = deck_url_opt {
                                        self.controller.send(UiCommand::OpenUrl(url.to_string()));
                                    }
                                }
                                if theme::vec_button(
                                    ui,
                                    pal,
                                    BtnStyle::Small,
                                    None,
                                    false,
                                    cp_lbl,
                                    Vec2::new(row_w, 34.0),
                                )
                                .clicked()
                                {
                                    if let Some(url) = deck_url_opt {
                                        self.try_copy_text(ui.ctx(), CopyTarget::Deck, url);
                                    }
                                }
                            });
                        } else {
                            let half_w = ((row_w - 8.0) * 0.5).floor().max(80.0);
                            let left_w = half_w.max(w_open).min(row_w - 8.0 - w_copy);
                            let right_w = (row_w - 8.0 - left_w).max(80.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if theme::vec_button(
                                    ui,
                                    pal,
                                    BtnStyle::Small,
                                    None,
                                    false,
                                    open_lbl,
                                    Vec2::new(left_w, 34.0),
                                )
                                .clicked()
                                {
                                    if let Some(url) = deck_url_opt {
                                        self.controller.send(UiCommand::OpenUrl(url.to_string()));
                                    }
                                }
                                if theme::vec_button(
                                    ui,
                                    pal,
                                    BtnStyle::Small,
                                    None,
                                    false,
                                    cp_lbl,
                                    Vec2::new(right_w, 34.0),
                                )
                                .clicked()
                                {
                                    if let Some(url) = deck_url_opt {
                                        self.try_copy_text(ui.ctx(), CopyTarget::Deck, url);
                                    }
                                }
                            });
                        }
                    });
                    self.render_copy_error(ui, pal, lang, CopyTarget::Deck);
                });
            },
            |ui| {
                // Right Card: QR Code für Handy & iPad.
                theme::card_frame(pal).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 12.0;
                    card_title_inline(ui, pal, tr(lang, "deck_qr_card"));
                    ui.add_space(2.0);

                    let qr_url = snap.deck_url.as_deref().filter(|_| snap.deck_active);
                    theme::qr_code_widget(ui, pal, qr_url, tr(lang, "deck_qr_idle"));

                    if snap.deck_active {
                        ui.vertical_centered(|ui| {
                            let cap = tr(
                                lang,
                                if snap.cfg.deck_lan {
                                    "deck_qr_lan_cap"
                                } else {
                                    "deck_qr_loc_cap"
                                },
                            );
                            ui.add(Label::new(RichText::new(cap).size(12.0).color(pal.dim)).wrap());
                        });
                    }
                });
            },
        );
    }

    // ---- Page 4: Verbindung & App (max_width 740px, 11px spacing) ----
    fn render_page_scanner(
        &mut self,
        ui: &mut Ui,
        snap: &UiSnapshot,
        pal: &AppPalette,
        lang: Lang,
    ) {
        let paired = snap.cfg.is_valid_code() && !snap.pair_stale;
        let sheet_w = ui.available_width().clamp(280.0, 740.0);

        ui.allocate_ui_with_layout(
            Vec2::new(sheet_w, 0.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.set_width(sheet_w);
                ui.spacing_mut().item_spacing.y = 11.0;

                page_header(ui, pal, tr(lang, "nav_scanner"), tr(lang, "pg_sc_sub"));

                // Card 1: Verbindung (3:2 side-by-side Kopplungscode | Website Adresse).
                theme::card_frame(pal).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 8.0;

                    let pair_col = if paired {
                        pal.good
                    } else if snap.pair_stale {
                        pal.bad
                    } else {
                        pal.warn
                    };
                    ui.horizontal(|ui| {
                        card_title_inline(ui, pal, tr(lang, "conn_title"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            theme::pill_badge(ui, pal, pair_status_label(lang, snap), pair_col);
                        });
                    });

                    let row_w = ui.available_width().max(260.0);
                    let in_gap = 12.0;
                    let code_w = ((row_w - in_gap) * 0.60).floor().max(150.0);
                    let url_w = (row_w - in_gap - code_w).max(120.0);

                    ui.horizontal_top(|row| {
                        row.spacing_mut().item_spacing.x = 0.0;

                        row.allocate_ui_with_layout(
                            Vec2::new(code_w, 0.0),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                ui.set_width(code_w);
                                ui.spacing_mut().item_spacing.y = 4.0;
                                ui.label(
                                    RichText::new(tr(lang, "code_lbl"))
                                        .size(12.0)
                                        .color(pal.muted),
                                );
                                let code_font = ui_mono_semibold(ui, 14.0);
                                let code_col = pal.text;
                                let mut code_layouter =
                                    |ui: &Ui, text: &str, wrap_width: f32| {
                                        let mut fmt =
                                            TextFormat::simple(code_font.clone(), code_col);
                                        fmt.extra_letter_spacing = 2.0;
                                        let mut job =
                                            LayoutJob::single_section(text.to_owned(), fmt);
                                        job.wrap.max_width = wrap_width;
                                        ui.fonts(|f| f.layout_job(job))
                                    };
                                let code_resp = ui.add_sized(
                                    Vec2::new(code_w, 36.0),
                                    TextEdit::singleline(&mut self.draft_code)
                                        .min_size(Vec2::new(code_w, 36.0))
                                        .font(code_font.clone())
                                        .layouter(&mut code_layouter)
                                        .margin(Margin::symmetric(12.0, 8.0))
                                        .vertical_align(Align::Center)
                                        .hint_text(
                                            RichText::new("XXXX XXXX XXXX").color(pal.dim),
                                        ),
                                );
                                if code_resp.changed() {
                                    self.draft_code = sanitize_pair_code(&self.draft_code);
                                }
                                let enter = code_resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(Key::Enter));
                                if code_resp.lost_focus() || enter {
                                    self.commit_code(snap);
                                }
                            },
                        );

                        row.add_space(in_gap);

                        row.allocate_ui_with_layout(
                            Vec2::new(url_w, 0.0),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                ui.set_width(url_w);
                                ui.spacing_mut().item_spacing.y = 4.0;
                                ui.label(
                                    RichText::new(tr(lang, "site"))
                                        .size(12.0)
                                        .color(pal.muted),
                                );
                                let url_resp = ui.add_sized(
                                    Vec2::new(url_w, 36.0),
                                    TextEdit::singleline(&mut self.draft_url)
                                        .min_size(Vec2::new(url_w, 36.0))
                                        .margin(Margin::symmetric(11.0, 8.0))
                                        .vertical_align(Align::Center),
                                );
                                let enter = url_resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(Key::Enter));
                                if url_resp.lost_focus() || enter {
                                    self.commit_url(snap);
                                }
                            },
                        );
                    });

                    ui.add(
                        Label::new(
                            RichText::new(tr(lang, "code_hint"))
                                .size(12.0)
                                .color(pal.dim),
                        )
                        .wrap(),
                    );

                    if snap.pending_count > 0 {
                        ui.add(
                            Label::new(
                                RichText::new(tf(
                                    lang,
                                    "q_code",
                                    &[&snap.pending_count.to_string()],
                                ))
                                .font(ui_semibold(ui, 12.0))
                                .color(pal.warn),
                            )
                            .wrap(),
                        );
                    }
                });

                // Card 2: Terminal Scan & Texterkennung.
                theme::card_frame(pal).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 8.0;
                    card_title_inline(ui, pal, tr(lang, "scan_card"));

                    let scan_disp = scan_hotkey_label(&snap.cfg, lang);
                    self.render_hotkey_record_row(
                        ui,
                        pal,
                        lang,
                        tr(lang, "k_scan"),
                        &scan_disp,
                        HotkeySlot::Scan,
                    );

                    if cfg!(windows) {
                        theme::h_divider(ui, pal);
                        let auto_disp = auto_hotkey_label(&snap.cfg, lang);
                        self.render_hotkey_record_row(
                            ui,
                            pal,
                            lang,
                            tr(lang, "key_auto"),
                            &auto_disp,
                            HotkeySlot::Auto,
                        );
                        theme::h_divider(ui, pal);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(tr(lang, "auto"))
                                    .font(theme::resolve_medium(ui, 13.0))
                                    .color(pal.text),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let mut auto_on = snap.cfg.mode == "auto";
                                if theme::toggle_switch(ui, pal, &mut auto_on).changed() {
                                    let mut cmd = patch_app_empty(true);
                                    if let UiCommand::PatchAppOption { ref mut mode, .. } = cmd {
                                        *mode = Some(if auto_on {
                                            "auto".to_string()
                                        } else {
                                            "hotkey".to_string()
                                        });
                                    }
                                    self.controller.send(cmd);
                                }
                                ui.label(
                                    RichText::new(tr(lang, "seconds"))
                                        .size(12.0)
                                        .color(pal.muted),
                                );
                                let mut iv = snap.cfg.interval.clamp(3, 60);
                                let dv_resp =
                                    ui.add(DragValue::new(&mut iv).range(3..=60).speed(0.2));
                                if dv_resp.changed() || dv_resp.drag_stopped() {
                                    let save_now = dv_resp.drag_stopped()
                                        || dv_resp.lost_focus()
                                        || !dv_resp.dragged();
                                    let mut cmd = patch_app_empty(save_now);
                                    if let UiCommand::PatchAppOption {
                                        ref mut interval, ..
                                    } = cmd
                                    {
                                        *interval =
                                            if dv_resp.changed() { Some(iv) } else { None };
                                    }
                                    self.controller.send(cmd);
                                }
                                ui.label(
                                    RichText::new(tr(lang, "every"))
                                        .size(12.0)
                                        .color(pal.muted),
                                );
                            });
                        });
                    }

                    self.render_hotkey_feedback(ui, pal, false);

                    // Linux-only capture backend & display controls.
                    if !cfg!(windows) {
                        theme::h_divider(ui, pal);
                        let shot_row_w = ui.available_width().max(120.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(shot_row_w, 34.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.label(
                                    RichText::new(tr(lang, "shot"))
                                        .font(theme::resolve_medium(ui, 13.0))
                                        .color(pal.text),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let shot_lbl = if snap.shot_busy {
                                        tr(lang, "shot_testing")
                                    } else {
                                        tr(lang, "testshot")
                                    };
                                    ui.add_enabled_ui(!snap.shot_busy, |ui| {
                                        if theme::vec_button(
                                            ui,
                                            pal,
                                            BtnStyle::Small,
                                            None,
                                            false,
                                            shot_lbl,
                                            Vec2::new(0.0, 32.0),
                                        )
                                        .clicked()
                                        {
                                            self.controller.send(UiCommand::TestScreenshot);
                                        }
                                    });

                                    let mut shot_items =
                                        Vec::with_capacity(snap.shot_backends.len() + 1);
                                    shot_items.push(("auto".to_string(), "auto".to_string()));
                                    for b in &snap.shot_backends {
                                        if b != "auto" {
                                            shot_items.push((b.clone(), b.clone()));
                                        }
                                    }
                                    let mut cur_shot = snap.cfg.shot.clone();
                                    if theme::styled_combo(
                                        ui,
                                        pal,
                                        "capture_backend_combo",
                                        &snap.cfg.shot,
                                        140.0,
                                        &shot_items,
                                        &mut cur_shot,
                                    ) {
                                        let mut cmd = patch_app_empty(true);
                                        if let UiCommand::PatchAppOption { ref mut shot, .. } = cmd
                                        {
                                            *shot = Some(cur_shot);
                                        }
                                        self.controller.send(cmd);
                                    }
                                });
                            },
                        );

                        if let Some((ok, ref msg)) = snap.last_shot_msg {
                            ui.add(
                                Label::new(
                                    RichText::new(msg)
                                        .size(12.0)
                                        .color(if ok { pal.good } else { pal.bad }),
                                )
                                .wrap(),
                            );
                        }

                        if snap.monitors.len() > 1 {
                            let scr_row_w = ui.available_width().max(120.0);
                            ui.allocate_ui_with_layout(
                                Vec2::new(scr_row_w, 34.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(tr(lang, "screen"))
                                            .font(theme::resolve_medium(ui, 13.0))
                                            .color(pal.text),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let mut scr_items =
                                            Vec::with_capacity(snap.monitors.len() + 2);
                                        scr_items.push((
                                            "auto".to_string(),
                                            tr(lang, "scr_auto").to_string(),
                                        ));
                                        scr_items.push((
                                            "all".to_string(),
                                            tr(lang, "scr_all").to_string(),
                                        ));
                                        for m in &snap.monitors {
                                            scr_items.push((
                                                m.id.clone(),
                                                format!("{}  ({}x{})", m.name, m.width, m.height),
                                            ));
                                        }
                                        let mut cur_scr = if snap
                                            .cfg
                                            .screen
                                            .trim()
                                            .eq_ignore_ascii_case("all")
                                        {
                                            "all".to_string()
                                        } else {
                                            find_matching_monitor(&snap.cfg.screen, &snap.monitors)
                                                .map(|(_, m)| m.id.clone())
                                                .unwrap_or_else(|| "auto".to_string())
                                        };
                                        let sel_lbl = screen_display_label(
                                            &snap.cfg.screen,
                                            &snap.monitors,
                                            lang,
                                        );
                                        if theme::styled_combo(
                                            ui,
                                            pal,
                                            "capture_screen_combo",
                                            &sel_lbl,
                                            220.0,
                                            &scr_items,
                                            &mut cur_scr,
                                        ) {
                                            let mut cmd = patch_app_empty(true);
                                            if let UiCommand::PatchAppOption {
                                                ref mut screen, ..
                                            } = cmd
                                            {
                                                *screen = Some(cur_scr);
                                            }
                                            self.controller.send(cmd);
                                        }
                                    });
                                },
                            );
                        }
                    }

                    theme::h_divider(ui, pal);

                    ui.horizontal(|ui| {
                        ui.spacing_mut().interact_size.y = 16.0;
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let (dot_col, txt, txt_col) = if snap.ocr_ready {
                            (pal.good, tr(lang, "engine_paddle").to_string(), pal.good)
                        } else if let Some(err) = snap.ocr_error.as_non_empty() {
                            let detail = format_ocr_error_display(lang, err);
                            (pal.bad, detail, pal.bad)
                        } else {
                            (pal.warn, tr(lang, "engine_load").to_string(), pal.muted)
                        };
                        theme::status_dot(ui, dot_col, 12.0);
                        ui.add(Label::new(RichText::new(txt).size(12.0).color(txt_col)).wrap());
                    });
                });

                // Card 3: App Verhalten (exact 2x2 toggle_row grid: 24px col gap, 10px row gap).
                theme::card_frame(pal).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 10.0;
                    card_title_inline(ui, pal, tr(lang, "app_opt_card"));

                    let gw = ui.available_width().max(260.0);
                    let col_gap = 24.0;
                    let col_w = ((gw - col_gap) * 0.5).floor().max(120.0);

                    // Row 0: Immer im Vordergrund | Bestätigungstöne
                    ui.horizontal_top(|row| {
                        row.spacing_mut().item_spacing.x = 0.0;
                        row.allocate_ui_with_layout(
                            Vec2::new(col_w, 0.0),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                ui.set_width(col_w);
                                let mut v = snap.cfg.topmost;
                                if theme::toggle_row(
                                    ui,
                                    pal,
                                    tr(lang, "r_top_t"),
                                    tr(lang, "r_top_d"),
                                    &mut v,
                                ) {
                                    let mut cmd = patch_app_empty(true);
                                    if let UiCommand::PatchAppOption {
                                        ref mut topmost, ..
                                    } = cmd
                                    {
                                        *topmost = Some(v);
                                    }
                                    self.controller.send(cmd);
                                }
                            },
                        );
                        row.add_space(col_gap);
                        row.allocate_ui_with_layout(
                            Vec2::new(col_w, 0.0),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                ui.set_width(col_w);
                                let mut v = snap.cfg.sounds;
                                if theme::toggle_row(
                                    ui,
                                    pal,
                                    tr(lang, "r_snd_t"),
                                    tr(lang, "r_snd_d"),
                                    &mut v,
                                ) {
                                    let mut cmd = patch_app_empty(true);
                                    if let UiCommand::PatchAppOption { ref mut sounds, .. } = cmd {
                                        *sounds = Some(v);
                                    }
                                    self.controller.send(cmd);
                                }
                            },
                        );
                    });

                    // Row 1: Benachrichtigungen | Mit dem System starten
                    ui.horizontal_top(|row| {
                        row.spacing_mut().item_spacing.x = 0.0;
                        row.allocate_ui_with_layout(
                            Vec2::new(col_w, 0.0),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                ui.set_width(col_w);
                                let mut v = snap.cfg.notify;
                                if theme::toggle_row(
                                    ui,
                                    pal,
                                    tr(lang, "r_not_t"),
                                    tr(lang, "r_not_d"),
                                    &mut v,
                                ) {
                                    let mut cmd = patch_app_empty(true);
                                    if let UiCommand::PatchAppOption { ref mut notify, .. } = cmd {
                                        *notify = Some(v);
                                    }
                                    self.controller.send(cmd);
                                }
                            },
                        );
                        row.add_space(col_gap);
                        row.allocate_ui_with_layout(
                            Vec2::new(col_w, 0.0),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                ui.set_width(col_w);
                                let mut v = snap.cfg.autostart;
                                if theme::toggle_row(
                                    ui,
                                    pal,
                                    tr(lang, "r_auto_t"),
                                    tr(lang, "r_auto_d"),
                                    &mut v,
                                ) {
                                    let mut cmd = patch_app_empty(true);
                                    if let UiCommand::PatchAppOption {
                                        ref mut autostart, ..
                                    } = cmd
                                    {
                                        *autostart = Some(v);
                                    }
                                    self.controller.send(cmd);
                                }
                            },
                        );
                    });
                });

                // Collapsible Card 4 (Linux only, collapsed by default): Wayland Systembefehl.
                if !cfg!(windows) {
                    theme::collapsible_card(
                        ui,
                        pal,
                        "wl_sys_cmd_col",
                        tr(lang, "col_wl_t"),
                        tr(lang, "col_wl_s"),
                        |ui| {
                            ui.add(
                                Label::new(
                                    RichText::new(tr(lang, "keys_hint"))
                                        .size(12.0)
                                        .color(pal.dim),
                                )
                                .wrap(),
                            );

                            let cmd_str = "cargodeck-scanner --scan";
                            ui.horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let copied = self
                                        .copied_cli_until
                                        .is_some_and(|until| Instant::now() < until);
                                    let cp_lbl = if copied {
                                        tr(lang, "copied")
                                    } else {
                                        tr(lang, "copy_cmd")
                                    };
                                    if theme::vec_button(
                                        ui,
                                        pal,
                                        BtnStyle::Small,
                                        None,
                                        false,
                                        cp_lbl,
                                        Vec2::new(0.0, 32.0),
                                    )
                                    .clicked()
                                    {
                                        self.try_copy_text(ui.ctx(), CopyTarget::Cli, cmd_str);
                                    }

                                    let box_w = ui.available_width().max(120.0);
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(box_w, 0.0),
                                        Layout::top_down(Align::LEFT),
                                        |ui| {
                                            theme::inset_box_frame(pal).show(ui, |ui| {
                                                ui.set_min_width((box_w - 20.0).max(80.0));
                                                ui.label(
                                                    RichText::new(cmd_str)
                                                        .font(FontId::monospace(12.0))
                                                        .color(pal.text),
                                                );
                                            });
                                        },
                                    );
                                });
                            });
                            self.render_copy_error(ui, pal, lang, CopyTarget::Cli);

                            ui.add(
                                Label::new(
                                    RichText::new(tr(lang, "keys_ovl_cmds"))
                                        .size(12.0)
                                        .color(pal.dim),
                                )
                                .wrap(),
                            );

                            if let Some(hk_st) = snap.hotkey_status.as_non_empty() {
                                ui.add(
                                    Label::new(RichText::new(hk_st).size(12.0).color(pal.dim))
                                        .wrap(),
                                );
                            }
                        },
                    );
                }
            },
        );
    }

    fn render_help_update_buttons(
        &mut self,
        ui: &mut Ui,
        snap: &UiSnapshot,
        pal: &AppPalette,
        lang: Lang,
    ) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;

            if !snap.is_packaged {
                if snap.available_update.is_some() {
                    ui.add_enabled_ui(!snap.update_downloading, |ui| {
                        if theme::vec_button(
                            ui,
                            pal,
                            BtnStyle::Primary,
                            None,
                            false,
                            tr(lang, "upd_btn"),
                            Vec2::new(0.0, 32.0),
                        )
                        .clicked()
                        {
                            self.controller.send(UiCommand::InstallUpdate);
                        }
                    });
                } else {
                    let lbl = if snap.update_checking {
                        tr(lang, "upd_checking")
                    } else {
                        tr(lang, "upd_check")
                    };
                    ui.add_enabled_ui(!snap.update_checking, |ui| {
                        if theme::vec_button(
                            ui,
                            pal,
                            BtnStyle::Small,
                            None,
                            false,
                            lbl,
                            Vec2::new(0.0, 32.0),
                        )
                        .clicked()
                        {
                            self.controller.send(UiCommand::CheckUpdates);
                        }
                    });
                }
            }

            if theme::vec_button(
                ui,
                pal,
                BtnStyle::Small,
                None,
                false,
                tr(lang, "news_btn"),
                Vec2::new(0.0, 32.0),
            )
            .clicked()
            {
                self.controller.send(UiCommand::ShowNews);
            }

            if theme::vec_button(
                ui,
                pal,
                BtnStyle::Secondary,
                Some(IconKind::ArrowR),
                true,
                tr(lang, "open_site"),
                Vec2::new(0.0, 32.0),
            )
            .clicked()
            {
                self.controller.send(UiCommand::OpenWebsite);
            }
        });
    }

    // ---- Page 5: Hilfe & Updates (max_width 760px, 14px spacing) ----
    fn render_page_help(
        &mut self,
        ui: &mut Ui,
        snap: &UiSnapshot,
        pal: &AppPalette,
        lang: Lang,
    ) {
        let sheet_w = ui.available_width().clamp(280.0, 760.0);

        ui.allocate_ui_with_layout(
            Vec2::new(sheet_w, 0.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.set_width(sheet_w);
                ui.spacing_mut().item_spacing.y = 14.0;

                page_header(ui, pal, tr(lang, "nav_help_sys"), tr(lang, "pg_hlp_sub"));

                // Card 1: Version und Updates (responsive left-to-right bar, stacking on narrow widths).
                theme::card_frame(pal).show(ui, |ui| {
                    let avail_w = ui.available_width().max(240.0);
                    ui.set_min_width(avail_w);

                    let upd_btn_w = if !snap.is_packaged {
                        if snap.available_update.is_some() {
                            measure_vec_btn_w(ui, BtnStyle::Primary, false, tr(lang, "upd_btn"), 0.0)
                        } else {
                            let lbl = if snap.update_checking {
                                tr(lang, "upd_checking")
                            } else {
                                tr(lang, "upd_check")
                            };
                            measure_vec_btn_w(ui, BtnStyle::Small, false, lbl, 0.0)
                        }
                    } else {
                        0.0
                    };
                    let news_btn_w =
                        measure_vec_btn_w(ui, BtnStyle::Small, false, tr(lang, "news_btn"), 0.0);
                    let site_btn_w = measure_vec_btn_w(
                        ui,
                        BtnStyle::Secondary,
                        true,
                        tr(lang, "open_site"),
                        0.0,
                    );
                    let btns_w = if upd_btn_w > 0.0 {
                        upd_btn_w + 10.0 + news_btn_w + 10.0 + site_btn_w
                    } else {
                        news_btn_w + 10.0 + site_btn_w
                    };

                    let (badge_txt, badge_col) = if snap.update_checking {
                        (tr(lang, "upd_checking").to_string(), pal.muted)
                    } else if snap.update_err {
                        let err_lbl = match lang {
                            Lang::De => "Fehler",
                            Lang::En => "Error",
                            Lang::Fr => "Erreur",
                        };
                        (err_lbl.to_string(), pal.bad)
                    } else if let Some(rel) = snap
                        .available_update
                        .as_ref()
                        .filter(|_| !snap.is_packaged)
                    {
                        (tf(lang, "upd_badge_new", &[&rel.version]), pal.warn)
                    } else {
                        (tr(lang, "upd_current").to_string(), pal.good)
                    };

                    let (sub_txt, sub_col) = if snap.is_packaged {
                        (tr(lang, "upd_store").to_string(), pal.dim)
                    } else if let Some(msg) = snap.update_msg.as_non_empty() {
                        (
                            msg.to_string(),
                            if snap.update_err { pal.bad } else { pal.dim },
                        )
                    } else {
                        (
                            format!("SC CargoDeck Capture · v{}", cd_core::APP_VERSION),
                            pal.dim,
                        )
                    };

                    let upd_title_font = ui_semibold(ui, 14.0);
                    let upd_title_w = ui.fonts(|f| {
                        f.layout_no_wrap(
                            tr(lang, "upd_title").to_string(),
                            upd_title_font,
                            pal.text,
                        )
                        .rect
                        .width()
                    });
                    let upd_badge_w = ui.fonts(|f| {
                        f.layout_no_wrap(badge_txt.clone(), FontId::proportional(11.0), badge_col)
                            .rect
                            .width()
                    }) + 22.0;
                    let left_hdr_w = (upd_title_w + 8.0 + upd_badge_w).max(220.0);

                    if avail_w >= btns_w + left_hdr_w + 16.0 {
                        let left_w = (avail_w - btns_w - 12.0).max(left_hdr_w);
                        ui.horizontal_top(|row| {
                            row.spacing_mut().item_spacing.x = 0.0;
                            let left_resp = row.allocate_ui_with_layout(
                                Vec2::new(left_w, 0.0),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    ui.set_width(left_w);
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(left_w, 24.0),
                                        Layout::left_to_right(Align::Center),
                                        |ui| {
                                            ui.spacing_mut().item_spacing.x = 8.0;
                                            ui.label(
                                                RichText::new(tr(lang, "upd_title"))
                                                    .font(ui_semibold(ui, 14.0))
                                                    .color(pal.text),
                                            );
                                            theme::pill_badge(ui, pal, &badge_txt, badge_col);
                                        },
                                    );
                                    ui.add(
                                        Label::new(
                                            RichText::new(&sub_txt).size(12.0).color(sub_col),
                                        )
                                        .wrap(),
                                    );
                                },
                            );

                            let left_h = left_resp.response.rect.height().max(32.0);
                            let top_pad = ((left_h - 32.0) * 0.5).max(0.0);
                            row.add_space(12.0);
                            row.vertical(|ui| {
                                if top_pad > 0.0 {
                                    ui.add_space(top_pad);
                                }
                                self.render_help_update_buttons(ui, snap, pal, lang);
                            });
                        });
                    } else {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.allocate_ui_with_layout(
                                Vec2::new(avail_w, 24.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    ui.label(
                                        RichText::new(tr(lang, "upd_title"))
                                            .font(ui_semibold(ui, 14.0))
                                            .color(pal.text),
                                    );
                                    theme::pill_badge(ui, pal, &badge_txt, badge_col);
                                },
                            );
                            ui.add(
                                Label::new(RichText::new(&sub_txt).size(12.0).color(sub_col))
                                    .wrap(),
                            );
                            ui.add_space(7.0);
                            self.render_help_update_buttons(ui, snap, pal, lang);
                        });
                    }
                });

                // Card 2: In 4 Schritten startklar (3-col KPI bar + 4 step rows).
                theme::card_frame(pal).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 10.0;
                    card_title_inline(ui, pal, tr(lang, "help_title"));

                    let row_w = ui.available_width().max(260.0);
                    let col_w = ((row_w - 26.0 - 24.0) / 3.0).floor().max(80.0);
                    ui.horizontal_top(|row| {
                        row.spacing_mut().item_spacing.x = 12.0;
                        let kpis = [
                            ("stat1_v", "stat1_l"),
                            ("stat2_v", "stat2_l"),
                            ("stat3_v", "stat3_l"),
                        ];
                        for (idx, (vk, lk)) in kpis.iter().enumerate() {
                            if idx > 0 {
                                theme::v_divider(row, pal, 34.0);
                            }
                            row.allocate_ui_with_layout(
                                Vec2::new(col_w, 0.0),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    ui.set_width(col_w);
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    ui.label(
                                        RichText::new(tr(lang, vk))
                                            .font(ui_semibold(ui, 14.0))
                                            .color(pal.text),
                                    );
                                    ui.label(RichText::new(tr(lang, lk)).size(12.0).color(pal.dim));
                                },
                            );
                        }
                    });
                    ui.add_space(4.0);

                    theme::h_divider(ui, pal);

                    let live_key = scan_hotkey_label(&snap.cfg, lang);
                    let steps = [
                        (1u8, tr(lang, "h1_t"), tr(lang, "h1").to_string()),
                        (2u8, tr(lang, "h2_t"), tr(lang, "h2").to_string()),
                        (3u8, tr(lang, "h3_t"), step3_body(lang, &live_key)),
                        (4u8, tr(lang, "h4_t"), tr(lang, "h4").to_string()),
                    ];
                    for (idx, (num, title, body)) in steps.iter().enumerate() {
                        if idx > 0 {
                            theme::h_divider(ui, pal);
                        }
                        ui.horizontal_top(|row| {
                            row.spacing_mut().item_spacing.x = 12.0;
                            theme::step_badge(row, pal, *num);
                            let tx_w = (row.available_width()).max(120.0);
                            row.allocate_ui_with_layout(
                                Vec2::new(tx_w, 0.0),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(tx_w, 24.0),
                                        Layout::left_to_right(Align::Center),
                                        |ui| {
                                            ui.label(
                                                RichText::new(*title)
                                                    .font(ui_semibold(ui, 14.0))
                                                    .color(pal.text),
                                            );
                                        },
                                    );
                                    ui.add(
                                        Label::new(
                                            RichText::new(body).size(12.0).color(pal.muted),
                                        )
                                        .wrap(),
                                    );
                                },
                            );
                        });
                    }
                });

                // Bottom Row: 2 side-by-side independent collapsible cards (both collapsed by default).
                two_columns!(
                    ui,
                    0.5,
                    |ui| {
                        theme::collapsible_card(
                            ui,
                            pal,
                            "help_tips_col",
                            tr(lang, "tips_title"),
                            tips_collapsible_subtitle(lang, cfg!(windows)),
                            |ui| {
                                let tips: &[(&str, &str)] = if cfg!(windows) {
                                    &[("tip1_k", "tip1"), ("tip2_k", "tip2")]
                                } else {
                                    &[
                                        ("tip1_k", "tip1"),
                                        ("tip2_k", "tip2"),
                                        ("tip3_k", "tip3"),
                                        ("tip4_k", "tip4"),
                                    ]
                                };
                                for (idx, (kk, dk)) in tips.iter().enumerate() {
                                    if idx > 0 {
                                        theme::h_divider(ui, pal);
                                    }
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        ui.label(
                                            RichText::new(tr(lang, kk))
                                                .font(ui_semibold(ui, 12.0))
                                                .color(pal.text),
                                        );
                                        ui.add(
                                            Label::new(
                                                RichText::new(tr(lang, dk))
                                                    .size(12.0)
                                                    .color(pal.muted),
                                            )
                                            .wrap(),
                                        );
                                    });
                                }
                            },
                        );
                    },
                    |ui| {
                        theme::collapsible_card(
                            ui,
                            pal,
                            "help_eac_col",
                            tr(lang, "eac_card"),
                            tr(lang, "col_eac_s"),
                            |ui| {
                                for ek in ["eac_p1", "eac_p2", "eac_p3", "eac_p4"] {
                                    bullet_line(ui, pal, tr(lang, ek), pal.muted);
                                }
                            },
                        );
                    },
                );
            },
        );
    }

    // ---- Compact / Mini Mode (336x178) ----
    fn render_compact(
        &mut self,
        ctx: &egui::Context,
        snap: &UiSnapshot,
        pal: &AppPalette,
        lang: Lang,
    ) {
        let outer_frame = Frame::none().fill(pal.bg).inner_margin(Margin::same(8.0));
        egui::CentralPanel::default()
            .frame(outer_frame)
            .show(ctx, |ui| {
                let card_frame = Frame::none()
                    .fill(pal.panel)
                    .stroke(Stroke::new(1.0_f32, pal.line))
                    .rounding(Rounding::same(12.0))
                    .inner_margin(Margin {
                        left: 14.0,
                        top: 12.0,
                        right: 12.0,
                        bottom: 12.0,
                    });
                card_frame.show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    ui.spacing_mut().item_spacing.y = 8.0;

                    let (dot_col, _, _) = status_visuals(snap.status, pal, lang);

                    // Top row: dot + state title left, Pin + Expand right; subtext spans full width below.
                    let top_avail_w = ui.available_width().max(240.0);
                    let btns_w = 32.0 + 8.0 + 32.0;
                    let tx_w = (top_avail_w - btns_w - 8.0).max(120.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().interact_size.y = 0.0;
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.allocate_ui_with_layout(
                                Vec2::new(tx_w, 32.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    theme::status_dot(ui, dot_col, 12.0);
                                    ui.label(
                                        RichText::new(truncate_chars(&snap.status_title, 24))
                                            .font(ui_semibold(ui, 14.0))
                                            .color(pal.text),
                                    );
                                },
                            );

                            let pin_tip = tr(
                                lang,
                                if snap.cfg.topmost {
                                    "pin_off_tip"
                                } else {
                                    "pin_on_tip"
                                },
                            );
                            if theme::header_icon_button(
                                ui,
                                pal,
                                IconKind::Pin,
                                snap.cfg.topmost,
                                pin_tip,
                            )
                            .clicked()
                            {
                                self.controller.send(UiCommand::ToggleTopmost);
                            }

                            if theme::header_icon_button(
                                ui,
                                pal,
                                IconKind::Expand,
                                false,
                                tr(lang, "expand_tip"),
                            )
                            .clicked()
                            {
                                self.controller.send(UiCommand::ToggleCompact);
                            }
                        });
                        let mut fmt = TextFormat::simple(FontId::proportional(12.0), pal.muted);
                        fmt.line_height = Some(15.0);
                        let mut job = LayoutJob::single_section(
                            truncate_chars(&snap.status_sub, 88),
                            fmt,
                        );
                        job.wrap.max_width = top_avail_w;
                        job.wrap.max_rows = 2;
                        ui.add(Label::new(job).wrap());
                    });

                    // Action row (36px height, 8px gap).
                    let act_w = ui.available_width().max(240.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let run_style = if snap.running {
                            BtnStyle::Stop
                        } else {
                            BtnStyle::Secondary
                        };
                        let run_ico = if snap.running {
                            IconKind::Stop
                        } else {
                            IconKind::Play
                        };

                        if cfg!(windows) {
                            let paired = snap.cfg.is_valid_code() && !snap.pair_stale;
                            let w_scan = ((act_w - 16.0) * 0.44).floor().max(96.0);
                            let w_auto = ((act_w - 16.0) * 0.30).floor().max(64.0);
                            let w_run = (act_w - 16.0 - w_scan - w_auto).max(48.0);

                            if theme::vec_button(
                                ui,
                                pal,
                                BtnStyle::Primary,
                                Some(IconKind::Camera),
                                false,
                                tr(lang, "scan_short"),
                                Vec2::new(w_scan, 36.0),
                            )
                            .clicked()
                            {
                                self.controller.send(UiCommand::ScanNow { auto: false });
                            }

                            let auto_on = snap.cfg.mode == "auto";
                            let auto_style = if auto_on {
                                BtnStyle::Primary
                            } else {
                                BtnStyle::Secondary
                            };
                            if theme::vec_button(
                                ui,
                                pal,
                                auto_style,
                                Some(IconKind::Scanner),
                                false,
                                tr(lang, "auto_short"),
                                Vec2::new(w_auto, 36.0),
                            )
                            .clicked()
                            {
                                if !auto_on && !paired {
                                    // Unpaired: expand & route to Page 4 without enabling auto mode.
                                    self.controller.send(UiCommand::StartScanner);
                                } else {
                                    if !auto_on && !snap.running {
                                        self.controller.send(UiCommand::StartScanner);
                                    }
                                    let mut cmd = patch_app_empty(true);
                                    if let UiCommand::PatchAppOption { ref mut mode, .. } = cmd {
                                        *mode = Some(if auto_on {
                                            "hotkey".to_string()
                                        } else {
                                            "auto".to_string()
                                        });
                                    }
                                    self.controller.send(cmd);
                                }
                            }

                            let run_tip = tr(lang, if snap.running { "stop" } else { "start" });
                            if theme::vec_button(
                                ui,
                                pal,
                                run_style,
                                Some(run_ico),
                                false,
                                "",
                                Vec2::new(w_run, 36.0),
                            )
                            .on_hover_text(run_tip)
                            .clicked()
                            {
                                self.controller.send(UiCommand::ToggleScanner);
                            }
                        } else {
                            // Linux 3:2 split: Scannen | Starten/Stoppen.
                            let w_scan = ((act_w - 8.0) * 0.60).floor().max(110.0);
                            let w_run = (act_w - 8.0 - w_scan).max(80.0);

                            if theme::vec_button(
                                ui,
                                pal,
                                BtnStyle::Primary,
                                Some(IconKind::Camera),
                                false,
                                tr(lang, "scan_short"),
                                Vec2::new(w_scan, 36.0),
                            )
                            .clicked()
                            {
                                self.controller.send(UiCommand::ScanNow { auto: false });
                            }

                            let run_lbl = tr(lang, if snap.running { "stop" } else { "start" });
                            if theme::vec_button(
                                ui,
                                pal,
                                run_style,
                                Some(run_ico),
                                false,
                                run_lbl,
                                Vec2::new(w_run, 36.0),
                            )
                            .clicked()
                            {
                                self.controller.send(UiCommand::ToggleScanner);
                            }
                        }
                    });

                    // Bottom status line vertically centered inside remaining card height.
                    let rem_w = ui.available_width().max(120.0);
                    let rem_h = ui.available_height().max(16.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(rem_w, rem_h),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.label(
                                RichText::new(truncate_chars(&snap.last_scan_title, 44))
                                    .size(12.0)
                                    .color(pal.dim),
                            );
                        },
                    );
                });
            });
    }
}

impl eframe::App for CargoDeckApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.recording_ended_frame = false;
        if self.handle_ui_shot_events(ctx) {
            return;
        }

        let snap = self.controller.snapshot();
        self.sync_drafts_from_cfg(&snap.cfg);

        let pal = AppPalette::for_theme(&snap.cfg.app_theme);
        if self.sync_viewport(ctx, &snap, &pal) {
            return;
        }

        let lang = snap.cfg.effective_lang();
        self.poll_hotkey_capture(ctx, &snap, lang);

        if snap.cfg.compact {
            self.render_compact(ctx, &snap, &pal, lang);
        } else {
            self.render_full(ctx, &snap, &pal, lang);
        }

        self.advance_ui_shot_trigger(ctx);
        // Only wake the idle GUI when a transient feedback banner or copy confirmation is pending.
        let now = Instant::now();
        if let Some(wait) = next_ui_deadline(
            now,
            [
                self.copied_deck_until,
                self.copied_cli_until,
                self.copied_diag_until,
                self.copy_err.map(|(_, until)| until),
                self.hotkey_feedback.as_ref().map(|(_, _, _, until)| *until),
            ],
        ) {
            ctx.request_repaint_after(wait);
        }
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.window_fill().to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop_recording();
        self.controller.commit_drafts_sync(
            &self.draft_code,
            &self.draft_url,
            &self.draft_tel_pass,
        );
        cd_platform::register_app_hwnd(0);
        // Shut down Tokio, Deck HTTP server (port 29430), tray, hotkeys, and overlay BEFORE releasing
        // the single-instance lock so a waiting `--restart` child never races on port or file locks.
        self.controller.shutdown();
        self.instance_guard.take();
    }
}

// ============================================================================
// Screenshot Save Helper (`--ui-shot`)
// ============================================================================

fn save_screenshot_png(path: &Path, img: &egui::ColorImage) -> Result<(), String> {
    let w = img.size[0] as u32;
    let h = img.size[1] as u32;
    if w == 0 || h == 0 {
        return Err("empty screenshot image".to_string());
    }
    let mut rgba = Vec::with_capacity(img.pixels.len() * 4);
    for px in &img.pixels {
        rgba.extend_from_slice(&px.to_srgba_unmultiplied());
    }
    let buf = image::RgbaImage::from_raw(w, h, rgba)
        .ok_or_else(|| "screenshot buffer size mismatch".to_string())?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    buf.save(path).map_err(|e| e.to_string())
}

// ============================================================================
// Layout & Display Helpers
// ============================================================================

fn sidebar_section_label(ui: &mut Ui, pal: &AppPalette, title: &str) {
    Frame::none()
        .inner_margin(Margin {
            left: 8.0,
            top: 6.0,
            bottom: 3.0,
            right: 0.0,
        })
        .show(ui, |ui| {
            let mut fmt = TextFormat::simple(ui_semibold(ui, 10.0), pal.dim);
            fmt.extra_letter_spacing = 0.9;
            let job = LayoutJob::single_section(title.to_uppercase(), fmt);
            ui.label(job);
        });
}

fn page_header(ui: &mut Ui, pal: &AppPalette, title: &str, sub: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(
            RichText::new(title)
                .font(ui_semibold(ui, 20.0))
                .color(pal.text),
        );
        ui.add(Label::new(RichText::new(sub).size(12.0).color(pal.muted)).wrap());
    });
    ui.add_space(4.0);
}

fn card_title_inline(ui: &mut Ui, pal: &AppPalette, title: &str) {
    ui.label(
        RichText::new(title)
            .font(ui_semibold(ui, 12.0))
            .color(pal.muted),
    );
}

fn bullet_line(ui: &mut Ui, pal: &AppPalette, text: &str, color: Color32) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.label(
            RichText::new("·")
                .font(ui_semibold(ui, 14.0))
                .color(pal.accent),
        );
        ui.add(Label::new(RichText::new(text).size(12.0).color(color)).wrap());
    });
}

fn measure_vec_btn_w(ui: &Ui, style: BtnStyle, has_icon: bool, label: &str, min_w: f32) -> f32 {
    let (font, pad_x) = match style {
        BtnStyle::Primary | BtnStyle::Stop => (ui_semibold(ui, 14.0), 16.0),
        BtnStyle::Secondary => (theme::resolve_medium(ui, 13.0), 14.0),
        BtnStyle::Small => (theme::resolve_medium(ui, 12.0), 12.0),
    };
    let tw = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::WHITE)
        .size()
        .x;
    let content_w = if has_icon {
        if label.is_empty() {
            13.0
        } else {
            tw + 20.0
        }
    } else {
        tw
    };
    (content_w + pad_x * 2.0).max(min_w).ceil()
}

fn status_visuals(
    status: ScannerStatus,
    pal: &AppPalette,
    lang: Lang,
) -> (Color32, &'static str, Color32) {
    match status {
        ScannerStatus::Live => (pal.good, tr(lang, "badge_live"), pal.good),
        ScannerStatus::Reading => (pal.info, tr(lang, "badge_busy"), pal.info),
        ScannerStatus::Waiting => (pal.warn, tr(lang, "badge_wait"), pal.warn),
        ScannerStatus::Warn => (pal.warn, tr(lang, "badge_err"), pal.warn),
        ScannerStatus::Bad => (pal.bad, tr(lang, "badge_err"), pal.bad),
        ScannerStatus::Idle => (pal.dim, tr(lang, "badge_idle"), pal.muted),
    }
}

fn tel_status_badge(
    status: TelemetryStatus,
    pal: &AppPalette,
    lang: Lang,
) -> (&'static str, Color32) {
    match status {
        TelemetryStatus::Live => (tr(lang, "tel_st_live"), pal.good),
        TelemetryStatus::Waiting => (tr(lang, "tel_st_wait"), pal.warn),
        TelemetryStatus::NeedPass => (tr(lang, "tel_st_need"), pal.warn),
        TelemetryStatus::AuthErr => (tr(lang, "tel_st_auth"), pal.bad),
        TelemetryStatus::Off => (tr(lang, "tel_st_off"), pal.muted),
    }
}

fn pair_status_label(lang: Lang, snap: &UiSnapshot) -> &'static str {
    if snap.pair_stale {
        tr(lang, "pair_stale")
    } else if snap.cfg.is_valid_code() {
        tr(lang, "pair_ok")
    } else {
        tr(lang, "pair_missing")
    }
}

fn zone_label(zone: &str, lang: Lang) -> &'static str {
    for &(z_key, i18n_key) in ZONE_KEYS {
        if z_key == zone {
            return tr(lang, i18n_key);
        }
    }
    tr(lang, "zone_mid_right")
}

fn zone_short_label(zone: &str, lang: Lang) -> &'static str {
    let full = zone_label(zone, lang);
    full.split(" (").next().unwrap_or(full)
}

/// Matches a configured monitor preference (`id`, `name`, or 0-based index, trimmed & case-insensitive)
/// identically to `cd_platform::resolve_overlay_monitor`.
fn find_matching_monitor<'a>(
    pref: &str,
    monitors: &'a [cd_platform::MonitorInfo],
) -> Option<(usize, &'a cd_platform::MonitorInfo)> {
    let p = pref.trim();
    if p.is_empty() || p.eq_ignore_ascii_case("auto") {
        return None;
    }
    if let Some((idx, m)) = monitors
        .iter()
        .enumerate()
        .find(|(_, m)| m.id.eq_ignore_ascii_case(p) || m.name.eq_ignore_ascii_case(p))
    {
        return Some((idx, m));
    }
    if let Ok(idx) = p.parse::<usize>() {
        if let Some(m) = monitors.get(idx) {
            return Some((idx, m));
        }
    }
    None
}

fn monitor_display_label(cur: &str, monitors: &[cd_platform::MonitorInfo], lang: Lang) -> String {
    if let Some((idx, m)) = find_matching_monitor(cur, monitors) {
        return format!(
            "Monitor {}: {} ({}\u{00d7}{})",
            idx + 1,
            m.name,
            m.width,
            m.height
        );
    }
    tr(lang, "ov_mon_auto").to_string()
}

fn screen_display_label(cur: &str, monitors: &[cd_platform::MonitorInfo], lang: Lang) -> String {
    let trimmed = cur.trim();
    if trimmed.eq_ignore_ascii_case("all") {
        return tr(lang, "scr_all").to_string();
    }
    if let Some((_, m)) = find_matching_monitor(trimmed, monitors) {
        return format!("{}  ({}x{})", m.name, m.width, m.height);
    }
    tr(lang, "scr_auto").to_string()
}

fn format_ocr_error_display(lang: Lang, err: &str) -> String {
    let trimmed = err.trim();
    if let Some(rest) = trimmed.strip_prefix("ONNX Runtime library not found") {
        let detail = rest.trim().strip_prefix(':').unwrap_or(rest).trim();
        if detail.is_empty() {
            t_or(lang, "engine_missing")
                .replace(" ({0})", "")
                .replace("({0})", "")
                .trim()
                .to_string()
        } else {
            tf(lang, "engine_missing", &[detail])
        }
    } else {
        tf(lang, "ocr_err", &[trimmed])
    }
}

fn tips_collapsible_subtitle(lang: Lang, is_windows: bool) -> &'static str {
    if is_windows {
        match lang {
            Lang::De => "Anpinnen und Stationserkennung",
            Lang::En => "Pinning and station matching",
            Lang::Fr => "Épinglage et reconnaissance de station",
        }
    } else {
        tr(lang, "col_tips_s")
    }
}

fn deck_safe_display_url(snap: &UiSnapshot) -> Option<&str> {
    if let Some(d) = snap.deck_display_url.as_non_empty() {
        return Some(d);
    }
    snap.deck_url
        .as_non_empty()
        .map(|u| u.split(['#', '?']).next().unwrap_or(u))
}

pub(crate) fn gamelog_channel_from_path(path: &str) -> &'static str {
    let upper = path.to_ascii_uppercase();
    for ch in ["TECH-PREVIEW", "EPTU", "HOTFIX", "PTU", "LIVE"] {
        if upper.contains(ch) {
            return ch;
        }
    }
    "LIVE"
}

fn gamelog_status_badge(snap: &UiSnapshot, pal: &AppPalette, lang: Lang) -> (String, Color32) {
    if !snap.cfg.gamelog {
        return (tr(lang, "glog_off").to_string(), pal.muted);
    }
    if let Some(path) = snap.gamelog_path.as_non_empty() {
        let ch = gamelog_channel_from_path(path);
        return (t_or(lang, "glog_found").replace("{ch}", ch), pal.good);
    }
    (tr(lang, "glog_none").to_string(), pal.warn)
}

fn next_ui_deadline(
    now: Instant,
    deadlines: impl IntoIterator<Item = Option<Instant>>,
) -> Option<Duration> {
    let mut earliest: Option<Instant> = None;
    for d in deadlines.into_iter().flatten() {
        if d > now {
            earliest = Some(match earliest {
                Some(cur) => cur.min(d),
                None => d,
            });
        }
    }
    earliest.map(|t| t.saturating_duration_since(now) + Duration::from_millis(16))
}

fn is_windows_drive_path(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn shorten_home_path_with(path: &str, home: &str) -> String {
    let trimmed_home = home.trim_end_matches(['/', '\\']);
    if trimmed_home.is_empty() {
        return path.to_string();
    }
    let win_ci = is_windows_drive_path(trimmed_home) && trimmed_home.is_ascii();
    if path == trimmed_home
        || (win_ci && path.is_ascii() && path.eq_ignore_ascii_case(trimmed_home))
    {
        return "~".to_string();
    }
    let rest_opt = path.strip_prefix(trimmed_home).or_else(|| {
        if win_ci
            && path.len() >= trimmed_home.len()
            && path.is_char_boundary(trimmed_home.len())
            && path.as_bytes()[..trimmed_home.len()]
                .eq_ignore_ascii_case(trimmed_home.as_bytes())
        {
            Some(&path[trimmed_home.len()..])
        } else {
            None
        }
    });
    if let Some(rest) = rest_opt {
        if rest.starts_with('/') || rest.starts_with('\\') {
            return format!("~{rest}");
        }
    }
    path.to_string()
}

fn shorten_home_path(path: &str) -> String {
    let home = if cfg!(windows) {
        std::env::var("USERPROFILE")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| std::env::var("HOME").ok().filter(|v| !v.trim().is_empty()))
    } else {
        std::env::var("HOME")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                std::env::var("USERPROFILE")
                    .ok()
                    .filter(|v| !v.trim().is_empty())
            })
    };
    if let Some(home) = home {
        return shorten_home_path_with(path, &home);
    }
    path.to_string()
}

fn gamelog_path_display(snap: &UiSnapshot, pal: &AppPalette, lang: Lang) -> (String, Color32) {
    if let Some(found) = snap.gamelog_path.as_non_empty() {
        let ch = gamelog_channel_from_path(found);
        return (
            format!("[{ch}]  {}", shorten_home_path(found)),
            pal.text,
        );
    }
    if let Some(custom) = snap.cfg.gamelog_path.as_non_empty() {
        if !snap.cfg.gamelog {
            return (shorten_home_path(custom), pal.text);
        }
        return (
            format!("{} ({})", shorten_home_path(custom), tr(lang, "glog_none")),
            pal.text,
        );
    }
    (tr(lang, "glog_none").to_string(), pal.text)
}

pub(crate) fn format_speed(speed_ms: f32, unit: &str) -> String {
    let ms = if speed_ms.is_finite() {
        speed_ms.max(0.0)
    } else {
        0.0
    };
    if unit.eq_ignore_ascii_case("ms") {
        format!("{:.0} m/s", ms)
    } else {
        format!("{:.0} km/h", ms * 3.6)
    }
}

pub(crate) fn fmt_thousands(val: i64, lang: Lang) -> String {
    let sep = match lang {
        Lang::De => '.',
        Lang::Fr => ' ',
        Lang::En => ',',
    };
    let digits = val.unsigned_abs().to_string();
    let len = digits.len();
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(ch);
    }
    out
}

/// Formats a non-sensitive live telemetry summary (never exposes wallet or passphrase).
#[allow(dead_code)]
pub(crate) fn format_live_tel_summary(ts: &TelemetryState) -> Option<String> {
    let mut parts = Vec::with_capacity(4);
    if !ts.ship.trim().is_empty() {
        parts.push(ts.ship.trim().to_string());
    }
    if !ts.loc.trim().is_empty() {
        parts.push(ts.loc.trim().to_string());
    } else if !ts.system.trim().is_empty() {
        parts.push(ts.system.trim().to_string());
    }
    if !ts.phase.trim().is_empty() {
        parts.push(ts.phase.trim().to_uppercase());
    }
    if let Some(fps) = ts.server_fps.filter(|v| v.is_finite() && *v > 0.0) {
        parts.push(format!("SRV {:.0} FPS", fps));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}

pub(crate) fn default_whats_new(lang: Lang) -> Vec<String> {
    match lang {
        Lang::De => vec![
            "Live Telemetrie direkt an Scans und Game.log Trades angehängt, mit voller Pyro und Nyx Systemerkennung".into(),
            "Schutz vor veralteten Game.log Orten, präzises Auto Step und sauberer Session Gewinn ohne Null Ausreißer".into(),
            "1 Klick Diagnose kopieren im Verlauf mit automatischer Bereinigung und sofortige Paar Wiederherstellung".into(),
            "Geparkte Schiffe aktualisieren SCU, Update Neustarts öffnen zuverlässig und Game.log teilt bei 30 Trades".into(),
        ],
        Lang::Fr => vec![
            "Télémétrie en direct jointe aux scans et aux échanges Game.log avec reconnaissance complète Pyro et Nyx".into(),
            "Protection contre les lieux Game.log obsolètes, Auto Step vérifié et profit de session sans pics à zéro".into(),
            "Bouton Copier le diagnostic en un clic avec masquage auto des secrets et reprise d'appairage expiré".into(),
            "Vaisseaux garés avec SCU à jour, réouverture fiable après mise à jour et envois Game.log par lots de 30".into(),
        ],
        Lang::En => vec![
            "Live telemetry attached directly to terminal scans and Game.log trades with full Pyro and Nyx support".into(),
            "Stale Game.log location guard, step checked Auto Step, and clean session profit without zero glitches".into(),
            "One click Copy diagnostics in Activity with automatic redaction plus automatic stale pair recovery".into(),
            "Parked ships refresh SCU counts, update restarts show the window reliably, and trades split cleanly at 30".into(),
        ],
    }
}

pub(crate) fn current_whats_new(
    pending_notes: &BTreeMap<String, Vec<String>>,
    lang: Lang,
) -> Vec<String> {
    for code in [lang.code(), "en", "de"] {
        if let Some(list) = pending_notes.get(code) {
            if !list.is_empty() {
                return list.iter().take(4).cloned().collect();
            }
        }
    }
    default_whats_new(lang)
}

fn first_release_note(rel: &cd_core::updater::ReleaseInfo, lang: Lang) -> String {
    for code in [lang.code(), "en", "de"] {
        if let Some(list) = rel.notes.get(code) {
            if let Some(first) = list.first() {
                return first.clone();
            }
        }
    }
    rel.body
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or("")
        .to_string()
}

pub(crate) fn scan_hotkey_label(cfg: &Config, lang: Lang) -> String {
    if cfg!(windows) {
        format_hotkey_label(&cfg.scan_key, cfg.scan_vk, lang, Some("ctrl"))
    } else {
        format_hotkey_label(&cfg.scan_key, cfg.scan_vk, lang, None)
    }
}

pub(crate) fn auto_hotkey_label(cfg: &Config, lang: Lang) -> String {
    if cfg!(windows) {
        format_hotkey_label(&cfg.auto_key, cfg.auto_vk, lang, Some("ctrl"))
    } else {
        format_hotkey_label(&cfg.auto_key, cfg.auto_vk, lang, None)
    }
}

pub(crate) fn overlay_hotkey_label(cfg: &Config, lang: Lang) -> String {
    if cfg!(windows) {
        format_hotkey_label(&cfg.ovl_key, cfg.ovl_key_vk, lang, Some("ctrl+alt"))
    } else {
        format_hotkey_label(&cfg.ovl_key, cfg.ovl_key_vk, lang, None)
    }
}

pub(crate) fn lock_hotkey_label(cfg: &Config, lang: Lang) -> String {
    if cfg!(windows) {
        format_hotkey_label(&cfg.lock_key, cfg.lock_key_vk, lang, Some("ctrl+alt"))
    } else {
        format_hotkey_label(&cfg.lock_key, cfg.lock_key_vk, lang, None)
    }
}

pub(crate) fn peek_hotkey_label(cfg: &Config, lang: Lang) -> String {
    if cfg!(windows) {
        format_hotkey_label(&cfg.peek_key, cfg.ovl_peek_vk, lang, Some(""))
    } else {
        format_hotkey_label(&cfg.peek_key, cfg.ovl_peek_vk, lang, None)
    }
}

// ============================================================================
// Interactive Hotkey Recording (`Event::Key` + `Event::Text` umlaut support)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CaptureOutcome {
    Cancelled,
    Bound {
        combo: String,
        vk: u32,
        pretty: String,
    },
    Rejected(String),
}

#[cfg(any(windows, test))]
#[allow(clippy::too_many_arguments)]
fn capture_windows_polled_vk(
    slot: HotkeySlot,
    is_focused: bool,
    mods: Modifiers,
    cfg: &Config,
    lang: Lang,
    pre_held_vks: &mut HashSet<u32>,
    is_vk_down: impl Fn(u32) -> bool,
    poll_numpad_iso: impl Fn() -> Option<u32>,
    poll_clip_edit: impl Fn() -> Option<u32>,
    vk_label: impl Fn(u32) -> Option<String>,
) -> Option<CaptureOutcome> {
    pre_held_vks.retain(|&vk| is_vk_down(vk));
    if !is_focused {
        return None;
    }
    if let Some(np_vk) = poll_numpad_iso() {
        if !pre_held_vks.contains(&np_vk) {
            let (tok, disp) = match np_vk {
                0x60..=0x69 => {
                    let d = np_vk - 0x60;
                    (format!("num{d}"), format!("Num {d}"))
                }
                0x6A => ("num*".to_string(), "Num *".to_string()),
                0x6B => ("num+".to_string(), "Num +".to_string()),
                0x6D => ("num-".to_string(), "Num -".to_string()),
                0x6E => ("num.".to_string(), "Num .".to_string()),
                0x6F => ("num/".to_string(), "Num /".to_string()),
                0xE2 => {
                    let lbl = vk_label(0xE2)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "<".to_string());
                    let tok = if lbl == "<" {
                        "<less>".to_string()
                    } else {
                        lbl.to_lowercase()
                    };
                    (tok, lbl)
                }
                _ => (format!("vk_{np_vk:#x}"), format!("VK {np_vk:#04X}")),
            };
            return Some(resolve_recorded_parts(
                slot,
                RecordedKey {
                    vk: np_vk,
                    linux_token: tok,
                    display_name: disp,
                },
                mods,
                cfg,
                lang,
                true,
            ));
        }
    }
    if mods.ctrl || mods.shift {
        if let Some(ed_vk) = poll_clip_edit() {
            if !pre_held_vks.contains(&ed_vk) {
                let (tok, disp) = match ed_vk {
                    0x2D => ("<insert>", "Insert"),
                    0x2E => ("<delete>", "Delete"),
                    0x43 => ("c", "C"),
                    0x58 => ("x", "X"),
                    0x56 => ("v", "V"),
                    _ => return None,
                };
                return Some(resolve_recorded_parts(
                    slot,
                    RecordedKey {
                        vk: ed_vk,
                        linux_token: tok.to_string(),
                        display_name: disp.to_string(),
                    },
                    mods,
                    cfg,
                    lang,
                    true,
                ));
            }
        }
    }
    None
}

fn map_umlaut_text(text: &str, is_windows: bool) -> Option<(u32, &'static str, &'static str)> {
    let mut chars = text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let resolve_or_linux = |key: &str, linux_vk: u32| -> Option<u32> {
        if is_windows {
            cd_platform::resolve_key_vk(key)
        } else {
            Some(linux_vk)
        }
    };
    match ch {
        'ö' | 'Ö' => Some((resolve_or_linux("ö", 0xC0)?, "ö", "Ö")),
        'ä' | 'Ä' => Some((resolve_or_linux("ä", 0xDE)?, "ä", "Ä")),
        'ü' | 'Ü' => Some((resolve_or_linux("ü", 0xBA)?, "ü", "Ü")),
        'ß' => Some((resolve_or_linux("ß", 0xDB)?, "ß", "ß")),
        '<' => Some((resolve_or_linux("<", 0xE2)?, "<less>", "<")),
        _ => None,
    }
}

/// Maps an `egui::Key` to `(win32_vk, linux_key_token, display_name)`.
pub(crate) fn map_egui_key(key: Key) -> Option<(u32, &'static str, &'static str)> {
    Some(match key {
        Key::A => (0x41, "a", "A"),
        Key::B => (0x42, "b", "B"),
        Key::C => (0x43, "c", "C"),
        Key::D => (0x44, "d", "D"),
        Key::E => (0x45, "e", "E"),
        Key::F => (0x46, "f", "F"),
        Key::G => (0x47, "g", "G"),
        Key::H => (0x48, "h", "H"),
        Key::I => (0x49, "i", "I"),
        Key::J => (0x4A, "j", "J"),
        Key::K => (0x4B, "k", "K"),
        Key::L => (0x4C, "l", "L"),
        Key::M => (0x4D, "m", "M"),
        Key::N => (0x4E, "n", "N"),
        Key::O => (0x4F, "o", "O"),
        Key::P => (0x50, "p", "P"),
        Key::Q => (0x51, "q", "Q"),
        Key::R => (0x52, "r", "R"),
        Key::S => (0x53, "s", "S"),
        Key::T => (0x54, "t", "T"),
        Key::U => (0x55, "u", "U"),
        Key::V => (0x56, "v", "V"),
        Key::W => (0x57, "w", "W"),
        Key::X => (0x58, "x", "X"),
        Key::Y => (0x59, "y", "Y"),
        Key::Z => (0x5A, "z", "Z"),
        Key::Num0 => (0x30, "0", "0"),
        Key::Num1 => (0x31, "1", "1"),
        Key::Num2 => (0x32, "2", "2"),
        Key::Num3 => (0x33, "3", "3"),
        Key::Num4 => (0x34, "4", "4"),
        Key::Num5 => (0x35, "5", "5"),
        Key::Num6 => (0x36, "6", "6"),
        Key::Num7 => (0x37, "7", "7"),
        Key::Num8 => (0x38, "8", "8"),
        Key::Num9 => (0x39, "9", "9"),
        Key::F1 => (0x70, "<f1>", "F1"),
        Key::F2 => (0x71, "<f2>", "F2"),
        Key::F3 => (0x72, "<f3>", "F3"),
        Key::F4 => (0x73, "<f4>", "F4"),
        Key::F5 => (0x74, "<f5>", "F5"),
        Key::F6 => (0x75, "<f6>", "F6"),
        Key::F7 => (0x76, "<f7>", "F7"),
        Key::F8 => (0x77, "<f8>", "F8"),
        Key::F9 => (0x78, "<f9>", "F9"),
        Key::F10 => (0x79, "<f10>", "F10"),
        Key::F11 => (0x7A, "<f11>", "F11"),
        Key::F12 => (0x7B, "<f12>", "F12"),
        Key::F13 => (0x7C, "<f13>", "F13"),
        Key::F14 => (0x7D, "<f14>", "F14"),
        Key::F15 => (0x7E, "<f15>", "F15"),
        Key::F16 => (0x7F, "<f16>", "F16"),
        Key::F17 => (0x80, "<f17>", "F17"),
        Key::F18 => (0x81, "<f18>", "F18"),
        Key::F19 => (0x82, "<f19>", "F19"),
        Key::F20 => (0x83, "<f20>", "F20"),
        Key::F21 => (0x84, "<f21>", "F21"),
        Key::F22 => (0x85, "<f22>", "F22"),
        Key::F23 => (0x86, "<f23>", "F23"),
        Key::F24 => (0x87, "<f24>", "F24"),
        Key::ArrowLeft => (0x25, "<left>", "Left"),
        Key::ArrowUp => (0x26, "<up>", "Up"),
        Key::ArrowRight => (0x27, "<right>", "Right"),
        Key::ArrowDown => (0x28, "<down>", "Down"),
        Key::Enter => (0x0D, "<enter>", "Enter"),
        Key::Tab => (0x09, "<tab>", "Tab"),
        Key::Space => (0x20, "<space>", "Space"),
        Key::Backspace => (0x08, "<backspace>", "Backspace"),
        Key::Insert => (0x2D, "<insert>", "Insert"),
        Key::Delete => (0x2E, "<delete>", "Delete"),
        Key::Home => (0x24, "<home>", "Home"),
        Key::End => (0x23, "<end>", "End"),
        Key::PageUp => (0x21, "<page_up>", "PageUp"),
        Key::PageDown => (0x22, "<page_down>", "PageDown"),
        Key::Semicolon => (0xBA, ";", ";"),
        Key::Colon => (0xBF, ":", ":"),
        Key::Plus => (0xBB, "<plus>", "+"),
        Key::Equals => (0xBB, "=", "="),
        Key::Comma => (0xBC, ",", ","),
        Key::Minus => (0xBD, "-", "-"),
        Key::Period => (0xBE, ".", "."),
        Key::Slash | Key::Questionmark => (0xBF, "/", "/"),
        Key::Backtick => (0xC0, "`", "`"),
        Key::OpenBracket => (0xDB, "[", "["),
        Key::Backslash | Key::Pipe => (0xDC, "\\", "\\"),
        Key::CloseBracket => (0xDD, "]", "]"),
        Key::Quote => (0xDE, "'", "'"),
        _ => return None,
    })
}

fn us_oem_key_token(key: Key) -> Option<&'static str> {
    Some(match key {
        Key::Semicolon => ";",
        Key::Quote => "'",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::Minus => "-",
        Key::Equals => "=",
        Key::Slash | Key::Questionmark => "/",
        Key::Backslash | Key::Pipe => "\\",
        Key::Backtick => "`",
        Key::Comma => ",",
        Key::Period => ".",
        _ => return None,
    })
}

fn format_oem_token(os_tok: &str, default_vk: u32) -> (String, String, u32) {
    match os_tok {
        "ö" | "Ö" => ("ö".to_string(), "Ö".to_string(), 0xC0),
        "ä" | "Ä" => ("ä".to_string(), "Ä".to_string(), 0xDE),
        "ü" | "Ü" => ("ü".to_string(), "Ü".to_string(), 0xBA),
        "ß" => ("ß".to_string(), "ß".to_string(), 0xDB),
        "+" => ("<plus>".to_string(), "+".to_string(), 0xBB),
        other => {
            let disp = if other.chars().count() == 1 {
                other.to_uppercase()
            } else {
                other.to_string()
            };
            let vk = if other.len() == 1 {
                let b = other.as_bytes()[0].to_ascii_uppercase();
                if b.is_ascii_alphanumeric() {
                    u32::from(b)
                } else {
                    default_vk
                }
            } else {
                default_vk
            };
            (other.to_string(), disp, vk)
        }
    }
}

#[cfg(target_os = "linux")]
fn resolve_oem_key_for_capture(us_tok: &str, lang_code: &str) -> Option<(String, u32)> {
    let res = cd_platform::resolve_oem_key_from_us_physical(us_tok, lang_code);
    if let Some((ref tok, 0)) = res {
        if tok == us_tok {
            // Swiss (`ch`) and Austrian (`at`) QWERTZ share German umlaut OEM key positions.
            if let Ok(xkb) = std::env::var("XKB_DEFAULT_LAYOUT") {
                let primary = xkb
                    .split(',')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                let is_ch_qwertz = (primary == "ch" || primary.starts_with("ch("))
                    && !primary.contains("fr");
                let is_at_qwertz = primary == "at" || primary.starts_with("at(");
                if is_ch_qwertz {
                    let mapped = match us_tok {
                        ";" => Some("ö"),
                        "'" => Some("ä"),
                        "[" => Some("ü"),
                        "/" => Some("-"),
                        _ => None,
                    };
                    if let Some(m) = mapped {
                        return Some((m.to_string(), 0));
                    }
                } else if is_at_qwertz {
                    let mapped = match us_tok {
                        ";" => Some("ö"),
                        "'" => Some("ä"),
                        "[" => Some("ü"),
                        "-" => Some("ß"),
                        "]" => Some("+"),
                        "\\" => Some("#"),
                        "/" => Some("-"),
                        "=" => Some("´"),
                        "`" => Some("^"),
                        _ => None,
                    };
                    if let Some(m) = mapped {
                        return Some((m.to_string(), 0));
                    }
                }
            }
        }
    }
    res
}

#[cfg(not(target_os = "linux"))]
fn resolve_oem_key_for_capture(us_tok: &str, lang_code: &str) -> Option<(String, u32)> {
    cd_platform::resolve_oem_key_from_us_physical(us_tok, lang_code)
}

fn canonical_combo(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed == "+" {
        return "plus".to_string();
    }
    let trailing_plus = trimmed.ends_with("++");
    let parse_slice = if trailing_plus {
        &trimmed[..trimmed.len() - 1]
    } else {
        trimmed
    };
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut cmd = false;
    let mut key = String::new();
    for part in parse_slice.split('+') {
        let p = part.trim();
        if p == "<" {
            key = "less".to_string();
            continue;
        }
        let tok = p
            .trim_matches(|c| c == '<' || c == '>')
            .to_lowercase();
        if tok.is_empty() {
            continue;
        }
        match tok.as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" => alt = true,
            "shift" => shift = true,
            "super" | "meta" | "win" | "cmd" => cmd = true,
            other => key = other.to_string(),
        }
    }
    if trailing_plus {
        key = "plus".to_string();
    }
    let mut out = Vec::with_capacity(5);
    if ctrl {
        out.push("ctrl");
    }
    if alt {
        out.push("alt");
    }
    if shift {
        out.push("shift");
    }
    if cmd {
        out.push("cmd");
    }
    if !key.is_empty() {
        out.push(&key);
    }
    out.join("+")
}

#[derive(Debug, Clone)]
pub(crate) struct RecordedKey {
    pub vk: u32,
    pub linux_token: String,
    pub display_name: String,
}

pub(crate) fn resolve_recorded_parts(
    slot: HotkeySlot,
    key: RecordedKey,
    modifiers: Modifiers,
    cfg: &Config,
    lang: Lang,
    is_windows: bool,
) -> CaptureOutcome {
    let RecordedKey {
        vk,
        linux_token,
        display_name,
    } = key;
    if is_windows {
        match slot {
            HotkeySlot::Overlay => {
                let pretty = format_hotkey_label(&display_name, vk, lang, Some("ctrl+alt"));
                if RESERVED_OVL_VKS.contains(&vk)
                    || vk == cfg.lock_key_vk
                    || vk == cfg.ovl_peek_vk
                {
                    return CaptureOutcome::Rejected(t_or(lang, "hk_dup").replace("{k}", &pretty));
                }
                return CaptureOutcome::Bound {
                    combo: format!("<ctrl>+<alt>+{linux_token}"),
                    vk,
                    pretty,
                };
            }
            HotkeySlot::Lock => {
                let pretty = format_hotkey_label(&display_name, vk, lang, Some("ctrl+alt"));
                if RESERVED_OVL_VKS.contains(&vk)
                    || vk == cfg.ovl_key_vk
                    || vk == cfg.ovl_peek_vk
                {
                    return CaptureOutcome::Rejected(t_or(lang, "hk_dup").replace("{k}", &pretty));
                }
                return CaptureOutcome::Bound {
                    combo: format!("<ctrl>+<alt>+{linux_token}"),
                    vk,
                    pretty,
                };
            }
            HotkeySlot::Peek => {
                let pretty = format_hotkey_label(&display_name, vk, lang, Some(""));
                if vk == cfg.ovl_key_vk || vk == cfg.lock_key_vk {
                    return CaptureOutcome::Rejected(t_or(lang, "hk_dup").replace("{k}", &pretty));
                }
                return CaptureOutcome::Bound {
                    combo: linux_token,
                    vk,
                    pretty,
                };
            }
            HotkeySlot::Scan => {
                if vk == cfg.auto_vk {
                    return CaptureOutcome::Rejected(t_or(lang, "same_key").to_string());
                }
                let pretty = format_hotkey_label(&display_name, vk, lang, Some("ctrl"));
                return CaptureOutcome::Bound {
                    combo: display_name,
                    vk,
                    pretty,
                };
            }
            HotkeySlot::Auto => {
                if vk == cfg.scan_vk {
                    return CaptureOutcome::Rejected(t_or(lang, "same_key").to_string());
                }
                let pretty = format_hotkey_label(&display_name, vk, lang, Some("ctrl"));
                return CaptureOutcome::Bound {
                    combo: display_name,
                    vk,
                    pretty,
                };
            }
        }
    }

    // Linux combo recording: Scan/Overlay/Lock require Ctrl/Alt or F1..F24; Peek allows standalone keys.
    let is_fn = (0x70..=0x87).contains(&vk);
    let has_ctrl = modifiers.ctrl;
    let has_alt = modifiers.alt;
    let has_shift = modifiers.shift;

    if slot != HotkeySlot::Peek && !has_ctrl && !has_alt && !is_fn {
        return CaptureOutcome::Rejected(t_or(lang, "hk_need_mod").to_string());
    }

    let mut parts: Vec<&str> = Vec::with_capacity(4);
    if has_ctrl {
        parts.push("<ctrl>");
    }
    if has_alt {
        parts.push("<alt>");
    }
    if has_shift {
        parts.push("<shift>");
    }
    parts.push(&linux_token);
    let combo = parts.join("+");
    let pretty = format_hotkey_label(&combo, vk, lang, None);

    if has_ctrl && has_alt && !has_shift && RESERVED_OVL_VKS.contains(&vk) {
        return CaptureOutcome::Rejected(t_or(lang, "hk_dup").replace("{k}", &pretty));
    }

    let new_canon = canonical_combo(&combo);
    let existing = [
        (HotkeySlot::Scan, cfg.scan_key.as_str()),
        (HotkeySlot::Overlay, cfg.ovl_key.as_str()),
        (HotkeySlot::Lock, cfg.lock_key.as_str()),
        (HotkeySlot::Peek, cfg.peek_key.as_str()),
    ];
    for (other_slot, other_raw) in existing {
        if other_slot != slot
            && !other_raw.trim().is_empty()
            && canonical_combo(other_raw) == new_canon
        {
            return CaptureOutcome::Rejected(t_or(lang, "hk_dup").replace("{k}", &pretty));
        }
    }

    let safe_vk = match slot {
        HotkeySlot::Overlay => {
            if !RESERVED_OVL_VKS.contains(&vk) && vk != cfg.lock_key_vk && vk != cfg.ovl_peek_vk {
                vk
            } else {
                0
            }
        }
        HotkeySlot::Lock => {
            if !RESERVED_OVL_VKS.contains(&vk) && vk != cfg.ovl_key_vk && vk != cfg.ovl_peek_vk {
                vk
            } else {
                0
            }
        }
        HotkeySlot::Peek => {
            if vk != cfg.ovl_key_vk && vk != cfg.lock_key_vk {
                vk
            } else {
                0
            }
        }
        HotkeySlot::Scan => {
            if vk != cfg.auto_vk {
                vk
            } else {
                0
            }
        }
        HotkeySlot::Auto => {
            if vk != cfg.scan_vk {
                vk
            } else {
                0
            }
        }
    };

    CaptureOutcome::Bound {
        combo,
        vk: safe_vk,
        pretty,
    }
}

pub(crate) fn capture_hotkey_from_events_with_oem<F>(
    slot: HotkeySlot,
    events: &[Event],
    current_mods: Modifiers,
    cfg: &Config,
    lang: Lang,
    is_windows: bool,
    oem_resolver: F,
) -> Option<CaptureOutcome>
where
    F: Fn(&str, &str) -> Option<(String, u32)>,
{
    for ev in events {
        if let Event::Key {
            key: Key::Escape,
            pressed: true,
            ..
        } = ev
        {
            return Some(CaptureOutcome::Cancelled);
        }
    }

    // Prioritize umlaut text events (e.g. DE keyboard `ö` emits Text("ö") alongside Key::Semicolon).
    for ev in events {
        if let Event::Text(text) = ev {
            if let Some((vk, linux_token, display_name)) = map_umlaut_text(text, is_windows) {
                return Some(resolve_recorded_parts(
                    slot,
                    RecordedKey {
                        vk,
                        linux_token: linux_token.to_string(),
                        display_name: display_name.to_string(),
                    },
                    current_mods,
                    cfg,
                    lang,
                    is_windows,
                ));
            }
        }
    }

    // egui-winit intercepts Ctrl/Cmd+C/X/V (even with Alt held) as Copy/Cut/Paste events without Event::Key.
    if current_mods.ctrl || current_mods.command {
        for ev in events {
            let clipboard_key = match ev {
                Event::Copy => Some((0x43, "c", "C")),
                Event::Cut => Some((0x58, "x", "X")),
                Event::Paste(_) => Some((0x56, "v", "V")),
                _ => None,
            };
            if let Some((vk, linux_token, display_name)) = clipboard_key {
                return Some(resolve_recorded_parts(
                    slot,
                    RecordedKey {
                        vk,
                        linux_token: linux_token.to_string(),
                        display_name: display_name.to_string(),
                    },
                    current_mods,
                    cfg,
                    lang,
                    is_windows,
                ));
            }
        }
    }

    for ev in events {
        if let Event::Key {
            key,
            physical_key,
            pressed: true,
            repeat: false,
            modifiers,
        } = ev
        {
            // egui-winit suppresses Event::Text while Ctrl/Cmd is held; resolve physical US OEM keys via OS layout.
            // On Linux, skip OEM remapping when winit already resolved a distinct active-layout logical key
            // (`physical_key.is_some()` and `*key != phys`), and never remap `/` -> `-` when `*key == Key::Slash`
            // so `Ctrl + Numpad /` stays `/` on DE/AT/CH keyboards.
            let phys = physical_key.unwrap_or(*key);
            let allow_oem_remap = is_windows || physical_key.is_none() || *key == phys;
            if allow_oem_remap {
                if let Some(us_tok) = us_oem_key_token(phys) {
                    if let Some((os_tok, os_vk)) = oem_resolver(us_tok, lang.code()) {
                        let skip_slash_to_minus =
                            !is_windows && *key == Key::Slash && us_tok == "/" && os_tok == "-";
                        if !skip_slash_to_minus {
                            let default_vk = map_egui_key(phys).map(|(vk, _, _)| vk).unwrap_or(0);
                            let (linux_token, display_name, fallback_vk) =
                                format_oem_token(&os_tok, default_vk);
                            let resolved_vk = if os_vk != 0 {
                                os_vk
                            } else if is_windows {
                                cd_platform::resolve_key_vk(&os_tok).unwrap_or(fallback_vk)
                            } else {
                                fallback_vk
                            };
                            return Some(resolve_recorded_parts(
                                slot,
                                RecordedKey {
                                    vk: resolved_vk,
                                    linux_token,
                                    display_name,
                                },
                                *modifiers,
                                cfg,
                                lang,
                                is_windows,
                            ));
                        }
                    }
                }
            }

            if let Some((vk, linux_token, display_name)) = map_egui_key(*key) {
                let resolved_vk = if is_windows {
                    cd_platform::resolve_key_vk(linux_token).unwrap_or(vk)
                } else {
                    vk
                };
                return Some(resolve_recorded_parts(
                    slot,
                    RecordedKey {
                        vk: resolved_vk,
                        linux_token: linux_token.to_string(),
                        display_name: display_name.to_string(),
                    },
                    *modifiers,
                    cfg,
                    lang,
                    is_windows,
                ));
            }
        }
    }

    None
}

/// Captures a hotkey from a frame's `egui::Event` stream, handling `Event::Text` umlauts
/// AND OS-layout physical OEM resolution when Ctrl suppresses `Event::Text`.
pub(crate) fn capture_hotkey_from_events(
    slot: HotkeySlot,
    events: &[Event],
    current_mods: Modifiers,
    cfg: &Config,
    lang: Lang,
    is_windows: bool,
) -> Option<CaptureOutcome> {
    capture_hotkey_from_events_with_oem(
        slot,
        events,
        current_mods,
        cfg,
        lang,
        is_windows,
        resolve_oem_key_for_capture,
    )
}

pub(crate) fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORBIDDEN_GLYPHS: [char; 10] = ['→', '▸', '▶', '■', '›', '‹', '×', '✓', '↻', '↺'];

    #[test]
    fn tr_never_emits_forbidden_unicode_arrows_or_symbols() {
        let keys = [
            "open_site",
            "hero_enter_code",
            "mod_configure",
            "mod_setup",
            "mod_open_qr",
            "ovl_dark",
            "ovl_light",
            "ovl_theme",
            "ovl_m_orbit",
            "ovl_m_qt",
            "ovl_m_grid",
            "ovl_prot_card",
            "tel_unit",
            "deck_open",
            "deck_copy",
            "copy_diag",
            "diag_copied",
            "copy_err",
            "upd_check",
            "news_btn",
            "upd_title",
            "tel_card",
            "tel_pass",
            "sync_card",
            "doc_btn",
            "zone_mid_right",
            "zone_top_left",
            "zone_mid_left",
            "zone_bot_right",
        ];
        for lang in [Lang::De, Lang::En, Lang::Fr] {
            for key in keys {
                let text = tr(lang, key);
                assert!(!text.is_empty(), "empty tr({lang:?}, {key})");
                for bad in FORBIDDEN_GLYPHS {
                    assert!(
                        !text.contains(bad),
                        "forbidden glyph {bad:?} found in tr({lang:?}, {key}) = {text:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn default_whats_new_covers_all_languages() {
        for lang in [Lang::De, Lang::En, Lang::Fr] {
            let notes = default_whats_new(lang);
            assert_eq!(notes.len(), 4);
            assert!(notes
                .iter()
                .all(|n| !n.trim().is_empty() && n.chars().count() <= 136));
        }
    }

    #[test]
    fn current_whats_new_prefers_pending_notes_and_caps_at_four() {
        let mut pending = BTreeMap::new();
        pending.insert(
            "de".to_string(),
            vec![
                "Punkt 1".into(),
                "Punkt 2".into(),
                "Punkt 3".into(),
                "Punkt 4".into(),
                "Punkt 5".into(),
            ],
        );
        let de_notes = current_whats_new(&pending, Lang::De);
        assert_eq!(de_notes.len(), 4);
        assert_eq!(de_notes[0], "Punkt 1");

        let fr_notes = current_whats_new(&pending, Lang::Fr);
        assert_eq!(fr_notes[0], "Punkt 1");

        let empty = BTreeMap::new();
        assert_eq!(
            current_whats_new(&empty, Lang::En),
            default_whats_new(Lang::En)
        );
    }

    #[test]
    fn zone_labels_and_short_labels_cover_all_seven_zones() {
        for &(key, _) in ZONE_KEYS {
            for lang in [Lang::De, Lang::En, Lang::Fr] {
                assert!(!zone_label(key, lang).is_empty());
                assert!(!zone_short_label(key, lang).contains('('));
            }
        }
        assert_eq!(zone_short_label("mid_right", Lang::De), "Mitte Rechts");
        assert_eq!(
            zone_label("unknown_zone", Lang::En),
            zone_label("mid_right", Lang::En)
        );
    }

    #[test]
    fn live_telemetry_summary_and_formatting_never_leak_wallet() {
        let ts = TelemetryState {
            ship: "Drake Caterpillar".to_string(),
            loc: "Port Tressler".to_string(),
            system: "Stanton".to_string(),
            phase: "orbit".to_string(),
            server_fps: Some(29.6),
            uec: Some(9_876_543),
            ..TelemetryState::default()
        };
        let summary = format_live_tel_summary(&ts).expect("summary present");
        assert!(summary.contains("Drake Caterpillar"));
        assert!(summary.contains("Port Tressler"));
        assert!(summary.contains("ORBIT"));
        assert!(summary.contains("SRV 30 FPS"));
        assert!(!summary.contains("9876543"));
        assert!(!summary.contains("9,876,543"));

        assert_eq!(format_speed(100.0, "kmh"), "360 km/h");
        assert_eq!(format_speed(100.0, "ms"), "100 m/s");
        assert_eq!(fmt_thousands(215_000, Lang::De), "215.000");
        assert_eq!(fmt_thousands(215_000, Lang::En), "215,000");
        assert_eq!(fmt_thousands(215_000, Lang::Fr), "215 000");
    }

    #[test]
    fn gamelog_channel_detection_matches_sc_channels() {
        assert_eq!(
            gamelog_channel_from_path("/games/StarCitizen/LIVE/Game.log"),
            "LIVE"
        );
        assert_eq!(
            gamelog_channel_from_path("/games/StarCitizen/PTU/Game.log"),
            "PTU"
        );
        assert_eq!(
            gamelog_channel_from_path("/games/StarCitizen/EPTU/Game.log"),
            "EPTU"
        );
        assert_eq!(
            gamelog_channel_from_path("/games/StarCitizen/TECH-PREVIEW/Game.log"),
            "TECH-PREVIEW"
        );
        assert_eq!(
            gamelog_channel_from_path("/games/StarCitizen/HOTFIX/Game.log"),
            "HOTFIX"
        );
    }

    #[test]
    fn opt_text_and_truncate_chars_handle_edges() {
        assert_eq!("  ".as_non_empty(), None);
        assert_eq!("ok".as_non_empty(), Some("ok"));
        assert_eq!(String::from("  ").as_non_empty(), None);
        assert_eq!(Option::<String>::None.as_non_empty(), None);
        assert_eq!(
            Some(PathBuf::from("/tmp/Game.log")).as_non_empty(),
            Some("/tmp/Game.log")
        );
        assert_eq!(truncate_chars("Übersicht", 5), "Übers…");
        assert_eq!(truncate_chars("OK", 5), "OK");
    }

    #[test]
    fn hotkey_capture_supports_umlaut_text_events_escape_and_windows_linux_guards() {
        let mut cfg = Config {
            scan_key: "<ctrl>+<f9>".to_string(),
            ovl_key: "<ctrl>+<alt>+o".to_string(),
            lock_key: "<ctrl>+<alt>+l".to_string(),
            peek_key: "<f8>".to_string(),
            ..Config::default()
        };
        cfg.normalize();

        // Escape cancels cleanly.
        let esc_ev = vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }];
        assert_eq!(
            capture_hotkey_from_events(
                HotkeySlot::Scan,
                &esc_ev,
                Modifiers::NONE,
                &cfg,
                Lang::De,
                false
            ),
            Some(CaptureOutcome::Cancelled)
        );

        // German umlaut Text("ö") with Ctrl held binds `<ctrl>+ö` even when Key::Semicolon also fires.
        let ctrl_mod = Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        };
        let umlaut_evs = vec![
            Event::Key {
                key: Key::Semicolon,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: ctrl_mod,
            },
            Event::Text("ö".to_string()),
        ];
        assert_eq!(
            capture_hotkey_from_events(
                HotkeySlot::Scan,
                &umlaut_evs,
                ctrl_mod,
                &cfg,
                Lang::De,
                false
            ),
            Some(CaptureOutcome::Bound {
                combo: "<ctrl>+ö".to_string(),
                vk: 0xC0,
                pretty: "Strg + Ö".to_string(),
            })
        );

        // Windows reserved overlay nav keys (`R`, `N`, arrows, `Enter`) are blocked.
        for reserved in [Key::R, Key::N, Key::ArrowLeft, Key::ArrowRight, Key::Enter] {
            let evs = vec![Event::Key {
                key: reserved,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }];
            assert!(matches!(
                capture_hotkey_from_events(
                    HotkeySlot::Overlay,
                    &evs,
                    Modifiers::NONE,
                    &cfg,
                    Lang::En,
                    true
                ),
                Some(CaptureOutcome::Rejected(_))
            ));
        }

        // Windows Scan == Auto conflict rejected.
        let f10_ev = vec![Event::Key {
            key: Key::F10,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }];
        assert!(matches!(
            capture_hotkey_from_events(
                HotkeySlot::Scan,
                &f10_ev,
                Modifiers::NONE,
                &cfg,
                Lang::En,
                true
            ),
            Some(CaptureOutcome::Rejected(_))
        ));

        // Linux bare non-Fn letter rejected for Scan, allowed for Peek.
        let bare_p = vec![Event::Key {
            key: Key::P,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }];
        assert!(matches!(
            capture_hotkey_from_events(
                HotkeySlot::Scan,
                &bare_p,
                Modifiers::NONE,
                &cfg,
                Lang::En,
                false
            ),
            Some(CaptureOutcome::Rejected(_))
        ));
        assert!(matches!(
            capture_hotkey_from_events(
                HotkeySlot::Peek,
                &bare_p,
                Modifiers::NONE,
                &cfg,
                Lang::En,
                false
            ),
            Some(CaptureOutcome::Bound { .. })
        ));
    }

    #[test]
    fn save_screenshot_png_writes_valid_png_file() {
        let img = egui::ColorImage::new([4, 4], Color32::from_rgb(0xe2, 0xa8, 0x4b));
        let path = std::env::temp_dir().join(format!(
            "cd-ui-shot-test-{}.png",
            std::process::id()
        ));
        let _ = fs::remove_file(&path);
        save_screenshot_png(&path, &img).expect("save screenshot png");
        let loaded = image::open(&path).expect("re-open saved png").to_rgba8();
        assert_eq!(loaded.dimensions(), (4, 4));
        assert_eq!(loaded.get_pixel(0, 0).0, [0xe2, 0xa8, 0x4b, 255]);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn ctrl_oem_without_text_event_resolves_german_umlauts_on_linux_and_windows() {
        let mut cfg = Config {
            scan_key: "<ctrl>+<f9>".to_string(),
            ovl_key: "<ctrl>+<alt>+o".to_string(),
            lock_key: "<ctrl>+<alt>+l".to_string(),
            peek_key: "<f8>".to_string(),
            ..Config::default()
        };
        cfg.normalize();

        let ctrl_mod = Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        };
        let ctrl_alt_mod = Modifiers {
            ctrl: true,
            alt: true,
            ..Modifiers::NONE
        };

        let de_linux_oem = |us_tok: &str, _lang: &str| -> Option<(String, u32)> {
            let mapped = match us_tok {
                ";" => "ö",
                "'" => "ä",
                "[" => "ü",
                "-" => "ß",
                "]" => "+",
                _ => us_tok,
            };
            Some((mapped.to_string(), 0))
        };

        // Ctrl + physical Semicolon with NO Event::Text resolves to <ctrl>+ö on Linux DE.
        let ctrl_semi = vec![Event::Key {
            key: Key::Semicolon,
            physical_key: Some(Key::Semicolon),
            pressed: true,
            repeat: false,
            modifiers: ctrl_mod,
        }];
        assert_eq!(
            capture_hotkey_from_events_with_oem(
                HotkeySlot::Scan,
                &ctrl_semi,
                ctrl_mod,
                &cfg,
                Lang::De,
                false,
                de_linux_oem,
            ),
            Some(CaptureOutcome::Bound {
                combo: "<ctrl>+ö".to_string(),
                vk: 0xC0,
                pretty: "Strg + Ö".to_string(),
            })
        );

        // Ctrl + Ä / Ü / ß / + and Ctrl + Alt + Ö also resolve accurately without Event::Text.
        for (phys_key, expected_combo, expected_vk) in [
            (Key::Quote, "<ctrl>+ä", 0xDE),
            (Key::OpenBracket, "<ctrl>+ü", 0xBA),
            (Key::Minus, "<ctrl>+ß", 0xDB),
            (Key::CloseBracket, "<ctrl>+<plus>", 0xBB),
        ] {
            let evs = vec![Event::Key {
                key: phys_key,
                physical_key: Some(phys_key),
                pressed: true,
                repeat: false,
                modifiers: ctrl_mod,
            }];
            match capture_hotkey_from_events_with_oem(
                HotkeySlot::Scan,
                &evs,
                ctrl_mod,
                &cfg,
                Lang::De,
                false,
                de_linux_oem,
            ) {
                Some(CaptureOutcome::Bound { combo, vk, .. }) => {
                    assert_eq!(combo, expected_combo);
                    assert_eq!(vk, expected_vk);
                }
                other => panic!("unexpected outcome for {phys_key:?}: {other:?}"),
            }
        }

        let ctrl_alt_semi = vec![Event::Key {
            key: Key::Semicolon,
            physical_key: Some(Key::Semicolon),
            pressed: true,
            repeat: false,
            modifiers: ctrl_alt_mod,
        }];
        assert_eq!(
            capture_hotkey_from_events_with_oem(
                HotkeySlot::Overlay,
                &ctrl_alt_semi,
                ctrl_alt_mod,
                &cfg,
                Lang::De,
                false,
                de_linux_oem,
            ),
            Some(CaptureOutcome::Bound {
                combo: "<ctrl>+<alt>+ö".to_string(),
                vk: 0xC0,
                pretty: "Strg + Alt + Ö".to_string(),
            })
        );

        // Windows path uses os_vk directly when non-zero instead of resolve_key_vk(";").
        let de_win_oem = |us_tok: &str, _lang: &str| -> Option<(String, u32)> {
            match us_tok {
                ";" => Some(("ö".to_string(), 0xC0)),
                "[" => Some(("ü".to_string(), 0xBA)),
                _ => None,
            }
        };
        assert_eq!(
            capture_hotkey_from_events_with_oem(
                HotkeySlot::Scan,
                &ctrl_semi,
                ctrl_mod,
                &cfg,
                Lang::De,
                true,
                de_win_oem,
            ),
            Some(CaptureOutcome::Bound {
                combo: "Ö".to_string(),
                vk: 0xC0,
                pretty: "Strg + Ö".to_string(),
            })
        );

        // Direct capture_hotkey_from_events path with no Event::Text under Lang::De.
        let direct = capture_hotkey_from_events(
            HotkeySlot::Scan,
            &ctrl_semi,
            ctrl_mod,
            &cfg,
            Lang::De,
            false,
        );
        match direct {
            Some(CaptureOutcome::Bound { combo, .. }) => {
                // Respect whichever physical OS layout the test runner uses (DE/CH/AT -> 'ö', US -> ';').
                let expected_tok = resolve_oem_key_for_capture(";", "de")
                    .map(|(tok, _)| tok)
                    .unwrap_or_else(|| ";".to_string());
                assert_eq!(combo, format!("<ctrl>+{expected_tok}"));
                let xkb = std::env::var("XKB_DEFAULT_LAYOUT")
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if xkb.starts_with("de")
                    || (xkb.starts_with("ch") && !xkb.contains("fr"))
                    || xkb.starts_with("at")
                {
                    assert_eq!(combo, "<ctrl>+ö");
                }
            }
            other => panic!("expected Bound for Ctrl+Semicolon, got {other:?}"),
        }
    }

    #[test]
    fn commit_all_drafts_saves_pending_code_url_passphrase_and_reverts_partial_code() {
        let mut cfg = Config {
            code: "CARGODECK234".to_string(),
            url: "https://sccargodeck.com".to_string(),
            tel_pass: String::new(),
            ..Config::default()
        };
        cfg.normalize();

        let (tx, rx) = std::sync::mpsc::channel();
        let ctrl = AppController::start_with_mode(cfg.clone(), true, false, tx, rx, true);

        let mut app = CargoDeckApp {
            controller: ctrl,
            instance_guard: None,
            app_hwnd: 0,
            page: 4,
            draft_url: "  https://beta.sccargodeck.com/  ".to_string(),
            draft_code: "  abcd - ef23 - 4567  ".to_string(),
            draft_tel_pass: "  secret-pass-50  ".to_string(),
            synced_url: cfg.url.clone(),
            synced_code: cfg.code.clone(),
            synced_tel_pass: String::new(),
            pending_url: PendingDraftField::default(),
            pending_code: PendingDraftField::default(),
            pending_tel_pass: PendingDraftField::default(),
            tel_pass_shown: false,
            copied_deck_until: None,
            copied_cli_until: None,
            copied_diag_until: None,
            copy_err: None,
            recording_slot: None,
            recording_started_frame: false,
            recording_ended_frame: false,
            recording_row_rect: None,
            pre_held_vks: HashSet::new(),
            hotkey_feedback: None,
            ovl_phase: 0,
            ovl_ship: 0,
            last_synced_test: (false, 0),
            boot_time: "12:00:00".to_string(),
            pending_initial_hide: false,
            dwm_theme_applied: None,
            last_applied_theme: cfg.app_theme.clone(),
            last_topmost: Some(cfg.topmost),
            last_compact: Some(cfg.compact),
            compact_unmax_wait_frames: 0,
            ui_shot: None,
            ui_shot_frames: 0,
            ui_shot_requested: false,
            ui_shot_saved: false,
        };

        let snap0 = app.controller.snapshot();
        assert!(app.commit_all_drafts(&snap0));
        std::thread::sleep(Duration::from_millis(60));

        let snap1 = app.controller.snapshot();
        assert_eq!(snap1.cfg.code, "ABCDEF234567");
        assert_eq!(snap1.cfg.url, "https://beta.sccargodeck.com");
        assert_eq!(snap1.cfg.tel_pass, "secret-pass-50");

        // Partial invalid code reverts cleanly to persisted code without desyncing UI badge.
        app.draft_code = "ABCD".to_string();
        assert!(!app.commit_code(&snap1));
        assert_eq!(app.draft_code, "ABCDEF234567");

        // Re-submitting the SAME valid code while `pair_stale == true` re-triggers PatchCode.
        app.sync_drafts_from_cfg(&snap1.cfg);
        let mut stale_snap = snap1.clone();
        stale_snap.pair_stale = true;
        assert!(
            app.commit_code(&stale_snap),
            "re-submitting valid code while pair_stale must re-verify"
        );

        app.controller.shutdown();
    }

    #[test]
    fn recording_ended_frame_prevents_same_frame_reentry_on_space_or_enter() {
        let mut cfg = Config {
            code: "CARGODECK234".to_string(),
            scan_key: "<ctrl>+<f9>".to_string(),
            ..Config::default()
        };
        cfg.normalize();

        let (tx, rx) = std::sync::mpsc::channel();
        let ctrl = AppController::start_with_mode(cfg.clone(), true, false, tx, rx, true);

        let mut app = CargoDeckApp {
            controller: ctrl,
            instance_guard: None,
            app_hwnd: 0,
            page: 4,
            draft_url: cfg.url.clone(),
            draft_code: cfg.code.clone(),
            draft_tel_pass: String::new(),
            synced_url: cfg.url.clone(),
            synced_code: cfg.code.clone(),
            synced_tel_pass: String::new(),
            pending_url: PendingDraftField::default(),
            pending_code: PendingDraftField::default(),
            pending_tel_pass: PendingDraftField::default(),
            tel_pass_shown: false,
            copied_deck_until: None,
            copied_cli_until: None,
            copied_diag_until: None,
            copy_err: None,
            recording_slot: Some(HotkeySlot::Scan),
            recording_started_frame: false,
            recording_ended_frame: false,
            recording_row_rect: None,
            pre_held_vks: HashSet::new(),
            hotkey_feedback: None,
            ovl_phase: 0,
            ovl_ship: 0,
            last_synced_test: (false, 0),
            boot_time: "12:00:00".to_string(),
            pending_initial_hide: false,
            dwm_theme_applied: None,
            last_applied_theme: cfg.app_theme.clone(),
            last_topmost: Some(cfg.topmost),
            last_compact: Some(cfg.compact),
            compact_unmax_wait_frames: 0,
            ui_shot: None,
            ui_shot_frames: 0,
            ui_shot_requested: false,
            ui_shot_saved: false,
        };

        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let pal = AppPalette::dark();
        theme::apply_egui_style(&ctx, &pal);
        let snap = app.controller.snapshot();

        // Frame 1: render row while recording so we capture the active row rect.
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(600.0, 200.0))),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    app.render_hotkey_record_row(
                        ui,
                        &pal,
                        Lang::De,
                        tr(Lang::De, "k_scan"),
                        "Strg + F9",
                        HotkeySlot::Scan,
                    );
                });
            },
        );
        let row_rect = app.recording_row_rect.expect("recording row rect captured");
        // Button sits on the right side of the row.
        let btn_pos = egui::pos2(row_rect.right() - 20.0, row_rect.center().y);

        // Frame 2: Ctrl+Space finishes recording in poll_hotkey_capture AND a same-frame click hits the button.
        let ctrl_mod = Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        };
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(600.0, 200.0))),
                modifiers: ctrl_mod,
                events: vec![
                    Event::Key {
                        key: Key::Space,
                        physical_key: Some(Key::Space),
                        pressed: true,
                        repeat: false,
                        modifiers: ctrl_mod,
                    },
                    Event::PointerMoved(btn_pos),
                    Event::PointerButton {
                        pos: btn_pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                    Event::PointerButton {
                        pos: btn_pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..egui::RawInput::default()
            },
            |ctx| {
                app.recording_ended_frame = false;
                app.poll_hotkey_capture(ctx, &snap, Lang::De);
                assert!(app.recording_ended_frame);
                assert_eq!(app.recording_slot, None);
                egui::CentralPanel::default().show(ctx, |ui| {
                    app.render_hotkey_record_row(
                        ui,
                        &pal,
                        Lang::De,
                        tr(Lang::De, "k_scan"),
                        "Strg + Leertaste",
                        HotkeySlot::Scan,
                    );
                });
            },
        );
        assert_eq!(
            app.recording_slot, None,
            "same-frame button activation must not re-enter hotkey recording"
        );

        app.controller.shutdown();
    }

    #[test]
    fn gamelog_path_display_uses_text_color_and_omits_not_found_when_disabled() {
        let mut cfg = Config {
            gamelog: false,
            gamelog_path: "/games/StarCitizen/LIVE/Game.log".to_string(),
            ..Config::default()
        };
        cfg.normalize();
        let (tx, rx) = std::sync::mpsc::channel();
        let ctrl = AppController::start_with_mode(cfg, true, false, tx, rx, true);
        let mut snap = ctrl.snapshot();
        snap.gamelog_path = None;

        let pal = AppPalette::dark();
        let (disp_off, col_off) = gamelog_path_display(&snap, &pal, Lang::De);
        assert_eq!(disp_off, "/games/StarCitizen/LIVE/Game.log");
        assert_eq!(col_off, pal.text);
        assert!(!disp_off.contains(tr(Lang::De, "glog_none")));

        snap.cfg.gamelog = true;
        let (disp_on, col_on) = gamelog_path_display(&snap, &pal, Lang::De);
        assert_eq!(col_on, pal.text);
        assert!(disp_on.contains(tr(Lang::De, "glog_none")));

        ctrl.shutdown();
    }

    #[test]
    fn headless_egui_renders_all_six_pages_and_compact_in_both_themes_and_languages() {
        // 10-second deadlock watchdog protecting against nested egui RwLock regressions.
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done_w = std::sync::Arc::clone(&done);
        let watchdog = std::thread::spawn(move || {
            let start = Instant::now();
            while !done_w.load(std::sync::atomic::Ordering::Acquire) {
                if start.elapsed() >= Duration::from_secs(10) {
                    eprintln!("WATCHDOG: headless egui render test deadlocked (>10s) — aborting!");
                    std::process::abort();
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });

        let mut cfg = Config {
            code: "CARGODECK234".to_string(),
            overlay: true,
            tel_on: true,
            deck_on: true,
            deck_lan: true,
            gamelog: true,
            ..Config::default()
        };
        cfg.normalize();

        let (tx, rx) = std::sync::mpsc::channel();
        let ctrl = AppController::start_with_mode(cfg.clone(), true, false, tx, rx, true);

        let mut app = CargoDeckApp {
            controller: ctrl,
            instance_guard: None,
            app_hwnd: 0,
            page: 0,
            draft_url: cfg.url.clone(),
            draft_code: cfg.code.clone(),
            draft_tel_pass: String::new(),
            synced_url: cfg.url.clone(),
            synced_code: cfg.code.clone(),
            synced_tel_pass: String::new(),
            pending_url: PendingDraftField::default(),
            pending_code: PendingDraftField::default(),
            pending_tel_pass: PendingDraftField::default(),
            tel_pass_shown: false,
            copied_deck_until: None,
            copied_cli_until: None,
            copied_diag_until: None,
            copy_err: None,
            recording_slot: None,
            recording_started_frame: false,
            recording_ended_frame: false,
            recording_row_rect: None,
            pre_held_vks: HashSet::new(),
            hotkey_feedback: None,
            ovl_phase: 2,
            ovl_ship: 1,
            last_synced_test: (false, 0),
            boot_time: "15:53:30".to_string(),
            pending_initial_hide: false,
            dwm_theme_applied: None,
            last_applied_theme: cfg.app_theme.clone(),
            last_topmost: Some(cfg.topmost),
            last_compact: Some(cfg.compact),
            compact_unmax_wait_frames: 0,
            ui_shot: None,
            ui_shot_frames: 0,
            ui_shot_requested: false,
            ui_shot_saved: false,
        };

        let monitors = vec![
            cd_platform::MonitorInfo {
                id: "DP-1".to_string(),
                name: "Primary Ultrawide".to_string(),
                x: 0,
                y: 0,
                width: 3440,
                height: 1440,
                scale: 1.0,
                primary: true,
                ..cd_platform::MonitorInfo::default()
            },
            cd_platform::MonitorInfo {
                id: "HDMI-1".to_string(),
                name: "Side Panel".to_string(),
                x: 3440,
                y: 0,
                width: 1920,
                height: 1080,
                scale: 1.0,
                primary: false,
                ..cd_platform::MonitorInfo::default()
            },
        ];

        let mut snap = app.controller.snapshot();
        snap.running = true;
        snap.status = ScannerStatus::Live;
        snap.show_news = true;
        snap.news_forced = true;
        snap.update_err = true;
        snap.update_msg = "Update check failed".to_string();
        snap.is_wayland = true;
        snap.is_gamescope = true;
        snap.pending_count = 2;
        snap.monitors = monitors.clone();
        snap.log_lines = vec![
            "15:54:01  Everus Harbor · 12 Preise gesendet".to_string(),
            "15:53:40  Game.log gefunden".to_string(),
        ];
        snap.hotkey_status = "Global Shortcuts (Strg + F9)".to_string();
        snap.gamelog_path = Some("/games/StarCitizen/LIVE/Game.log".to_string());
        snap.ovl_locked = true;
        snap.deck_active = true;
        snap.deck_port = 31234;
        snap.deck_url = Some("http://192.168.1.42:31234/#t=demo".to_string());
        snap.deck_display_url = Some("http://192.168.1.42:31234/".to_string());
        snap.tel_status = TelemetryStatus::Live;
        snap.tel_state = Some(TelemetryState {
            in_game: true,
            ship: "C2 Hercules".to_string(),
            loc: "Everus Harbor".to_string(),
            phase: "orbit".to_string(),
            speed_ms: Some(120.0),
            session_profit: Some(215_000),
            ..TelemetryState::default()
        });
        snap.tel_diag = vec![
            cd_core::telemetry::TelemetryDiagLine {
                ok: true,
                warn: false,
                text: "Star Citizen process detected".to_string(),
            },
            cd_core::telemetry::TelemetryDiagLine {
                ok: false,
                warn: true,
                text: "Server FPS debug flag optional".to_string(),
            },
        ];
        snap.available_update = Some(cd_core::updater::ReleaseInfo {
            tag: "v2.0.1".to_string(),
            version: "2.0.1".to_string(),
            body: "Patch release".to_string(),
            notes: BTreeMap::new(),
            asset: cd_core::updater::ReleaseAsset {
                name: "cargodeck-capture.tar.gz".to_string(),
                url: "https://github.com/baneuncutted/cargodeck-price-capture/releases/download/v2.0.1/cargodeck-capture.tar.gz".to_string(),
                size: 1024,
            },
            sha_url: String::new(),
        });

        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);

        for theme_name in ["dark", "light"] {
            let pal = AppPalette::for_theme(theme_name);
            theme::apply_egui_style(&ctx, &pal);
            for lang in [Lang::De, Lang::En, Lang::Fr] {
                for size in [FULL_SIZE, MIN_FULL_SIZE] {
                    for pg in 0..=5 {
                        app.page = pg;
                        let out = ctx.run(
                            egui::RawInput {
                                screen_rect: Some(Rect::from_min_size(
                                    egui::Pos2::ZERO,
                                    Vec2::from(size),
                                )),
                                ..egui::RawInput::default()
                            },
                            |ctx| app.render_full(ctx, &snap, &pal, lang),
                        );
                        assert!(
                            !out.shapes.is_empty(),
                            "page {pg} ({theme_name}, {lang:?}, {size:?}) produced shapes"
                        );
                    }
                }

                let out_compact = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            Vec2::from(COMPACT_SIZE),
                        )),
                        ..egui::RawInput::default()
                    },
                    |ctx| app.render_compact(ctx, &snap, &pal, lang),
                );
                assert!(
                    !out_compact.shapes.is_empty(),
                    "compact ({theme_name}, {lang:?}) produced shapes"
                );
            }
        }

        // Exercise all error/stale/test-mode/custom/busy/packaged/recording_slot branches.
        let pal = AppPalette::dark();
        theme::apply_egui_style(&ctx, &pal);
        let mut edge_snap = snap.clone();
        edge_snap.ocr_ready = false;
        edge_snap.ocr_error = Some("ONNX Runtime library not found: libonnxruntime.so".to_string());
        edge_snap.pair_stale = true;
        edge_snap.running = false;
        edge_snap.status = ScannerStatus::Warn;
        edge_snap.ovl_test_mode = true;
        edge_snap.ovl_locked = false;
        edge_snap.cfg.ovl_zone = "custom".to_string();
        edge_snap.cfg.ovl_x = Some(40);
        edge_snap.cfg.ovl_y = Some(60);
        edge_snap.cfg.ovl_monitor = "DP-1".to_string();
        edge_snap.tel_diag_busy = true;
        edge_snap.shot_busy = true;
        edge_snap.last_shot_msg = Some((false, "Capture failed".to_string()));
        edge_snap.update_checking = true;
        edge_snap.update_downloading = false;
        edge_snap.is_packaged = false;

        for kind in 0..=4u8 {
            edge_snap.ovl_test_kind = kind;
            for pg in 0..=5 {
                app.page = pg;
                let out = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            Vec2::from(MIN_FULL_SIZE),
                        )),
                        ..egui::RawInput::default()
                    },
                    |ctx| app.render_full(ctx, &edge_snap, &pal, Lang::De),
                );
                assert!(!out.shapes.is_empty());
            }
        }

        // Also exercise `ocr_error: None` loading state, `update_downloading: true`, and `is_packaged: true`.
        edge_snap.ocr_error = None;
        edge_snap.update_checking = false;
        edge_snap.update_downloading = true;
        edge_snap.is_packaged = true;
        for pg in [0, 4, 5] {
            app.page = pg;
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::from(FULL_SIZE),
                    )),
                    ..egui::RawInput::default()
                },
                |ctx| app.render_full(ctx, &edge_snap, &pal, Lang::En),
            );
            assert!(!out.shapes.is_empty());
        }

        // Exercise every `recording_slot` across pages 1 and 4.
        for slot in [
            HotkeySlot::Scan,
            HotkeySlot::Auto,
            HotkeySlot::Overlay,
            HotkeySlot::Lock,
            HotkeySlot::Peek,
        ] {
            app.recording_slot = Some(slot);
            app.page = if is_overlay_slot(slot) { 1 } else { 4 };
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::from(MIN_FULL_SIZE),
                    )),
                    ..egui::RawInput::default()
                },
                |ctx| app.render_full(ctx, &edge_snap, &pal, Lang::Fr),
            );
            assert!(!out.shapes.is_empty());
        }
        app.recording_slot = None;

        app.controller.shutdown();
        done.store(true, std::sync::atomic::Ordering::Release);
        let _ = watchdog.join();
    }

    /// Scans Rust source code (ignoring comments and string literals) and returns line numbers
    /// where a `.fonts(|` closure nests another `.fonts(`, `fonts_mut(`, `ui_semibold(`,
    /// `ui_mono_semibold(`, `resolve_medium(`, `resolve_semibold(`, `resolve_bold(`,
    /// `resolve_mono_semibold(`, or `.painter().layout` call (preventing egui `RwLock` deadlocks).
    fn find_nested_fonts_lock_lines(src: &str) -> Vec<(usize, String)> {
        let bytes = src.as_bytes();
        let mut clean = String::with_capacity(src.len());
        let mut i = 0usize;
        while i < bytes.len() {
            // Line comment
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
                while i < bytes.len() && bytes[i] != b'\n' {
                    clean.push(' ');
                    i += 1;
                }
                continue;
            }
            // Block comment
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                clean.push_str("  ");
                i += 2;
                let mut depth = 1usize;
                while i < bytes.len() && depth > 0 {
                    if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                        depth += 1;
                        clean.push_str("  ");
                        i += 2;
                    } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        depth -= 1;
                        clean.push_str("  ");
                        i += 2;
                    } else if bytes[i] == b'\n' {
                        clean.push('\n');
                        i += 1;
                    } else {
                        clean.push(' ');
                        i += 1;
                    }
                }
                continue;
            }
            // Raw string literal r#*"..."#*
            if bytes[i] == b'r' {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j] == b'#' {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'"' {
                    let hashes = j - (i + 1);
                    let prev_ident = i > 0
                        && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
                    if !prev_ident {
                        while i <= j {
                            clean.push(' ');
                            i += 1;
                        }
                        while i < bytes.len() {
                            if bytes[i] == b'"' {
                                let mut k = 0usize;
                                while k < hashes && i + 1 + k < bytes.len() && bytes[i + 1 + k] == b'#' {
                                    k += 1;
                                }
                                if k == hashes {
                                    for _ in 0..=hashes {
                                        clean.push(' ');
                                        i += 1;
                                    }
                                    break;
                                }
                            }
                            if bytes[i] == b'\n' {
                                clean.push('\n');
                            } else {
                                clean.push(' ');
                            }
                            i += 1;
                        }
                        continue;
                    }
                }
            }
            // Normal string literal
            if bytes[i] == b'"' {
                clean.push(' ');
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        clean.push(' ');
                        clean.push(if bytes[i + 1] == b'\n' { '\n' } else { ' ' });
                        i += 2;
                    } else if bytes[i] == b'"' {
                        clean.push(' ');
                        i += 1;
                        break;
                    } else {
                        clean.push(if bytes[i] == b'\n' { '\n' } else { ' ' });
                        i += 1;
                    }
                }
                continue;
            }
            // Char literal
            if bytes[i] == b'\'' {
                let mut j = i + 1;
                if j < bytes.len() && bytes[j] == b'\\' {
                    j += 2;
                } else {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'\'' {
                    while i <= j {
                        clean.push(' ');
                        i += 1;
                    }
                    continue;
                }
            }
            let ch = src[i..].chars().next().unwrap();
            clean.push(ch);
            i += ch.len_utf8();
        }

        const FORBIDDEN_INNER: &[&str] = &[
            ".fonts(",
            ".fonts_mut(",
            "ui_semibold(",
            "ui_mono_semibold(",
            "resolve_medium(",
            "resolve_semibold(",
            "resolve_bold(",
            "resolve_mono_semibold(",
            ".painter().layout",
        ];

        let mut violations = Vec::new();
        let mut search_from = 0usize;
        while let Some(rel) = clean[search_from..].find(".fonts(|") {
            let start = search_from + rel;
            let open_paren = start + ".fonts".len();
            let mut depth = 0usize;
            let mut end = clean.len();
            for (offset, ch) in clean[open_paren..].char_indices() {
                match ch {
                    '(' => depth += 1,
                    ')' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            end = open_paren + offset;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let inner = &clean[open_paren + 1..end];
            for pat in FORBIDDEN_INNER {
                if let Some(hit) = inner.find(pat) {
                    let abs_pos = open_paren + 1 + hit;
                    let line = clean[..abs_pos].bytes().filter(|&b| b == b'\n').count() + 1;
                    violations.push((line, (*pat).to_string()));
                }
            }
            search_from = open_paren + 1;
        }
        violations
    }

    #[test]
    fn no_nested_fonts_lock_in_ui_and_theme_sources() {
        // Self-test proves scanner catches nested font-lock calls inside `.fonts(|`.
        let bad_sample = "fn f(ui: &Ui) { ui.fonts(|f| { let ft = ui_semibold(ui, 12.0); ui.fonts(|g| g.families()); }); }";
        let sample_hits = find_nested_fonts_lock_lines(bad_sample);
        assert!(
            sample_hits.len() >= 2,
            "scanner must detect nested ui_semibold and .fonts( calls: {sample_hits:?}"
        );

        let ui_hits = find_nested_fonts_lock_lines(include_str!("ui.rs"));
        assert!(
            ui_hits.is_empty(),
            "nested egui fonts RwLock calls found in ui.rs: {ui_hits:?}"
        );
        let theme_hits = find_nested_fonts_lock_lines(include_str!("theme.rs"));
        assert!(
            theme_hits.is_empty(),
            "nested egui fonts RwLock calls found in theme.rs: {theme_hits:?}"
        );
    }

    #[test]
    fn hotkey_capture_handles_colon_slash_iso_less_and_windows_polled_vks() {
        let mut cfg = Config {
            scan_key: "<ctrl>+<f9>".to_string(),
            ovl_key: "<ctrl>+<alt>+o".to_string(),
            lock_key: "<ctrl>+<alt>+l".to_string(),
            peek_key: "<f8>".to_string(),
            ..Config::default()
        };
        cfg.normalize();

        // `canonical_combo` handles raw `<` identically to `<less>`.
        assert_eq!(canonical_combo("<ctrl>+<"), "ctrl+less");
        assert_eq!(canonical_combo("<ctrl>+<less>"), "ctrl+less");
        assert_eq!(canonical_combo("<"), "less");

        // `Key::Colon` maps to (0xBF, ":", ":") distinct from `Key::Semicolon`.
        assert_eq!(map_egui_key(Key::Colon), Some((0xBF, ":", ":")));
        assert_eq!(map_egui_key(Key::Semicolon), Some((0xBA, ";", ";")));

        // Linux: when winit already resolved `key != physical_key`, preserve `key` instead of OEM remap.
        let ctrl_mod = Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        };
        let de_oem = |us_tok: &str, _lang: &str| -> Option<(String, u32)> {
            match us_tok {
                ";" => Some(("ö".to_string(), 0)),
                "/" => Some(("-".to_string(), 0)),
                _ => None,
            }
        };
        let azerty_colon = vec![Event::Key {
            key: Key::Colon,
            physical_key: Some(Key::Semicolon),
            pressed: true,
            repeat: false,
            modifiers: ctrl_mod,
        }];
        assert_eq!(
            capture_hotkey_from_events_with_oem(
                HotkeySlot::Scan,
                &azerty_colon,
                ctrl_mod,
                &cfg,
                Lang::Fr,
                false,
                de_oem,
            ),
            Some(CaptureOutcome::Bound {
                combo: "<ctrl>+:".to_string(),
                vk: 0xBF,
                pretty: "Ctrl + :".to_string(),
            })
        );

        // Linux: `Ctrl + Key::Slash` (e.g. Numpad `/`) must stay `/` instead of remapping to `-`.
        let ctrl_slash = vec![Event::Key {
            key: Key::Slash,
            physical_key: Some(Key::Slash),
            pressed: true,
            repeat: false,
            modifiers: ctrl_mod,
        }];
        assert_eq!(
            capture_hotkey_from_events_with_oem(
                HotkeySlot::Scan,
                &ctrl_slash,
                ctrl_mod,
                &cfg,
                Lang::De,
                false,
                de_oem,
            ),
            Some(CaptureOutcome::Bound {
                combo: "<ctrl>+/".to_string(),
                vk: 0xBF,
                pretty: "Strg + /".to_string(),
            })
        );

        // Windows polled VK edge-detection: pre-held key suppressed until released; Numpad *, 0xE2, Ctrl+Insert work.
        for required_vk in [0x60u32, 0x6A, 0x6F, 0xE2, 0x2D, 0x2E, 0x43, 0x58, 0x56] {
            assert!(WINDOWS_POLLED_CAPTURE_VKS.contains(&required_vk));
        }
        let mut pre_held = HashSet::from([0x6Au32]);
        assert_eq!(
            capture_windows_polled_vk(
                HotkeySlot::Scan,
                true,
                Modifiers::NONE,
                &cfg,
                Lang::De,
                &mut pre_held,
                |vk| vk == 0x6A,
                || Some(0x6A),
                || None,
                |_| None,
            ),
            None,
            "pre-held Numpad * must not misfire"
        );
        // Once released and pressed anew, Numpad * binds cleanly without Event::Key.
        assert_eq!(
            capture_windows_polled_vk(
                HotkeySlot::Scan,
                true,
                Modifiers::NONE,
                &cfg,
                Lang::De,
                &mut pre_held,
                |_| false,
                || None,
                || None,
                |_| None,
            ),
            None
        );
        assert!(pre_held.is_empty());
        assert!(matches!(
            capture_windows_polled_vk(
                HotkeySlot::Scan,
                true,
                Modifiers::NONE,
                &cfg,
                Lang::De,
                &mut pre_held,
                |vk| vk == 0x6A,
                || Some(0x6A),
                || None,
                |_| None,
            ),
            Some(CaptureOutcome::Bound { vk: 0x6A, .. })
        ));
        // 0xE2 uses vk_char_label with `<` fallback.
        assert!(matches!(
            capture_windows_polled_vk(
                HotkeySlot::Scan,
                true,
                ctrl_mod,
                &cfg,
                Lang::De,
                &mut pre_held,
                |vk| vk == 0xE2,
                || Some(0xE2),
                || None,
                |_| None,
            ),
            Some(CaptureOutcome::Bound { vk: 0xE2, ref combo, .. }) if combo == "<"
        ));
        // Focused Ctrl+Insert binds VK 0x2D cleanly instead of clipboard letter.
        assert!(matches!(
            capture_windows_polled_vk(
                HotkeySlot::Scan,
                true,
                ctrl_mod,
                &cfg,
                Lang::En,
                &mut pre_held,
                |vk| vk == 0x2D,
                || None,
                || Some(0x2D),
                |_| None,
            ),
            Some(CaptureOutcome::Bound { vk: 0x2D, .. })
        ));
    }

    #[test]
    fn pending_draft_field_preserves_newer_draft_across_overlapping_commits() {
        let mut field = PendingDraftField::default();
        let mut synced = "https://a.com".to_string();
        field.record_commit("https://b.com".to_string());

        // User edits again to `c.com` before `b.com` echoes back from Tokio.
        let mut draft = "https://c.com".to_string();
        field.record_commit("https://c.com".to_string());

        // Delayed snapshot for `b.com` must NOT clobber `draft` (`c.com`).
        field.sync("https://b.com", &mut synced, &mut draft);
        assert_eq!(synced, "https://b.com");
        assert_eq!(draft, "https://c.com");
        assert!(!field.is_empty());

        // Final snapshot for `c.com` completes cleanly.
        field.sync("https://c.com", &mut synced, &mut draft);
        assert_eq!(synced, "https://c.com");
        assert_eq!(draft, "https://c.com");
        assert!(field.is_empty());
    }

    #[test]
    fn monitor_matching_ocr_error_and_windows_tips_subtitle() {
        let monitors = vec![
            cd_platform::MonitorInfo {
                id: "DP-1".to_string(),
                name: "Primary".to_string(),
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
                scale: 1.0,
                primary: true,
                ..cd_platform::MonitorInfo::default()
            },
            cd_platform::MonitorInfo {
                id: "HDMI-2".to_string(),
                name: "Side".to_string(),
                x: 2560,
                y: 0,
                width: 1920,
                height: 1080,
                scale: 1.0,
                primary: false,
                ..cd_platform::MonitorInfo::default()
            },
        ];
        assert_eq!(find_matching_monitor(" dp-1 ", &monitors).map(|(i, _)| i), Some(0));
        assert_eq!(find_matching_monitor("side", &monitors).map(|(i, _)| i), Some(1));
        assert_eq!(find_matching_monitor("1", &monitors).map(|(i, _)| i), Some(1));
        assert!(monitor_display_label("side", &monitors, Lang::De).contains("Monitor 2: Side"));
        assert!(screen_display_label(" 1 ", &monitors, Lang::En).contains("Side"));

        assert_eq!(
            format_ocr_error_display(Lang::De, "ONNX Runtime library not found"),
            "ONNX Runtime nicht gefunden"
        );
        assert_eq!(
            format_ocr_error_display(Lang::En, "ONNX Runtime library not found: libonnxruntime.so"),
            "ONNX Runtime not found (libonnxruntime.so)"
        );
        assert!(!tips_collapsible_subtitle(Lang::De, true).contains("Wayland"));
        assert!(!tips_collapsible_subtitle(Lang::En, true).contains("Wayland"));
        assert!(!tips_collapsible_subtitle(Lang::Fr, true).contains("Wayland"));
        assert!(tips_collapsible_subtitle(Lang::De, false).contains("Wayland"));
    }

    #[test]
    fn shorten_home_path_enforces_separator_boundaries() {
        assert_eq!(shorten_home_path_with("/home/marc", "/home/marc"), "~");
        assert_eq!(shorten_home_path_with("/home/marc", "/home/marc/"), "~");
        assert_eq!(
            shorten_home_path_with("/home/marc/Games/Game.log", "/home/marc"),
            "~/Games/Game.log"
        );
        assert_eq!(
            shorten_home_path_with("/home/marc/Games/Game.log", "/home/marc/"),
            "~/Games/Game.log"
        );
        // Sibling home prefix without separator must NOT be mangled into `~bane/...`.
        assert_eq!(
            shorten_home_path_with("/home/marcbane/Games/Game.log", "/home/marc"),
            "/home/marcbane/Games/Game.log"
        );
        assert_eq!(
            shorten_home_path_with(r"C:\Users\Marc\Games\Game.log", r"C:\Users\Marc\"),
            r"~\Games\Game.log"
        );
        assert_eq!(
            shorten_home_path_with(r"c:\users\marc\Games\Game.log", r"C:\Users\Marc\"),
            r"~\Games\Game.log"
        );
        assert_eq!(
            shorten_home_path_with(r"c:\users\marc", r"C:\Users\Marc"),
            "~"
        );
        assert_eq!(
            shorten_home_path_with(r"C:\Users\Marcus\Games\Game.log", r"C:\Users\Marc"),
            r"C:\Users\Marcus\Games\Game.log"
        );
        assert_eq!(shorten_home_path_with("/etc/hosts", "/"), "/etc/hosts");
        assert_eq!(shorten_home_path_with("/tmp/x", ""), "/tmp/x");

        let now = Instant::now();
        assert_eq!(next_ui_deadline(now, [None, None]), None);
        let past = now.checked_sub(Duration::from_secs(1));
        assert_eq!(next_ui_deadline(now, [past]), None);
        let soon = now + Duration::from_millis(200);
        let later = now + Duration::from_millis(900);
        assert_eq!(
            next_ui_deadline(now, [Some(later), Some(soon), None]),
            Some(Duration::from_millis(216))
        );
    }

    #[test]
    fn overview_renders_copy_diagnostics_button_in_idle_and_copied_states() {
        let mut cfg = Config {
            code: "CARGODECK234".to_string(),
            ..Config::default()
        };
        cfg.normalize();

        let (tx, rx) = std::sync::mpsc::channel();
        let ctrl = AppController::start_with_mode(cfg.clone(), false, false, tx, rx, true);
        let mut app = CargoDeckApp {
            controller: ctrl,
            instance_guard: None,
            app_hwnd: 0,
            page: 0,
            draft_url: cfg.url.clone(),
            draft_code: cfg.code.clone(),
            draft_tel_pass: String::new(),
            synced_url: cfg.url.clone(),
            synced_code: cfg.code.clone(),
            synced_tel_pass: String::new(),
            pending_url: PendingDraftField::default(),
            pending_code: PendingDraftField::default(),
            pending_tel_pass: PendingDraftField::default(),
            tel_pass_shown: false,
            copied_deck_until: None,
            copied_cli_until: None,
            copied_diag_until: None,
            copy_err: None,
            recording_slot: None,
            recording_started_frame: false,
            recording_ended_frame: false,
            recording_row_rect: None,
            pre_held_vks: HashSet::new(),
            hotkey_feedback: None,
            ovl_phase: 0,
            ovl_ship: 0,
            last_synced_test: (false, 0),
            boot_time: "12:00:00".to_string(),
            pending_initial_hide: false,
            dwm_theme_applied: None,
            last_applied_theme: cfg.app_theme.clone(),
            last_topmost: Some(cfg.topmost),
            last_compact: Some(cfg.compact),
            compact_unmax_wait_frames: 0,
            ui_shot: None,
            ui_shot_frames: 0,
            ui_shot_requested: false,
            ui_shot_saved: false,
        };
        let snap = app.controller.snapshot();
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let pal = AppPalette::dark();
        theme::apply_egui_style(&ctx, &pal);

        for lang in [Lang::De, Lang::En, Lang::Fr] {
            for copied in [false, true] {
                app.copied_diag_until = if copied {
                    Some(Instant::now() + Duration::from_secs(5))
                } else {
                    None
                };
                for size in [FULL_SIZE, MIN_FULL_SIZE] {
                    let out = ctx.run(
                        egui::RawInput {
                            screen_rect: Some(Rect::from_min_size(
                                egui::Pos2::ZERO,
                                Vec2::from(size),
                            )),
                            ..egui::RawInput::default()
                        },
                        |ctx| app.render_full(ctx, &snap, &pal, lang),
                    );
                    assert!(!out.shapes.is_empty());
                }
            }
        }
        app.controller.shutdown();
    }

    #[test]
    fn copy_text_with_fallback_uses_egui_only_when_linux_display_present() {
        let ctx = egui::Context::default();

        // Direct platform clipboard success leaves egui fallback untouched.
        let mut res_ok = Err(String::new());
        let out_ok = ctx.run(egui::RawInput::default(), |ctx| {
            res_ok = copy_text_with_fallback_impl(ctx, "diag-text", |_| Ok(()), true);
        });
        assert!(res_ok.is_ok());
        assert!(out_ok.platform_output.copied_text.is_empty());

        // Platform failure with active Linux display falls back to egui native copy_text.
        let mut res_fb = Err(String::new());
        let out_fb = ctx.run(egui::RawInput::default(), |ctx| {
            res_fb = copy_text_with_fallback_impl(
                ctx,
                "fallback-text",
                |_| Err("no clipboard utility".to_string()),
                true,
            );
        });
        assert!(res_fb.is_ok());
        assert_eq!(out_fb.platform_output.copied_text, "fallback-text");

        // Platform failure without Linux display returns Err and leaves copied_text empty.
        let mut res_err = Ok(());
        let out_err = ctx.run(egui::RawInput::default(), |ctx| {
            res_err = copy_text_with_fallback_impl(
                ctx,
                "blocked-text",
                |_| Err("clipboard locked".to_string()),
                false,
            );
        });
        assert_eq!(res_err.as_ref().map_err(String::as_str), Err("clipboard locked"));
        assert!(out_err.platform_output.copied_text.is_empty());
    }
}
