#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod controller;
mod icons;
mod theme;
mod ui;

pub(crate) const APP_WINDOW_TITLE: &str = "SC CargoDeck Capture";

use cd_core::config::Config;
use cd_core::flightnav::AutoLoadCache;
use cd_ocr::{prepare_ocr_image, HdrStatus, PaddleEngine};
use cd_overlay::{sample_test_data, OverlayRenderer, OverlaySnapshot, OverlayTheme};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct LaunchOpts {
    tray: bool,
    minimized: bool,
    run: bool,
    was_running: bool,
    restart: bool,
    updated: bool,
    page: usize,
    ui_shot: Option<PathBuf>,
    theme: Option<String>,
    lang: Option<String>,
    mini: bool,
    demo_paired: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CliAction {
    Version,
    OcrTest {
        input: String,
        output: String,
    },
    ShotTest,
    OverlayShot {
        output: String,
        mode: u8,
        theme: String,
    },
    Ipc(&'static str),
    Launch(LaunchOpts),
}

fn ipc_flag_to_cmd(flag: &str) -> Option<&'static str> {
    match flag {
        "--scan" => Some("scan"),
        "--show" => Some("show"),
        "--pin" => Some("pin"),
        "--compact" => Some("compact"),
        "--overlay" => Some("overlay"),
        "--overlay-lock" => Some("overlay-lock"),
        "--overlay-zen" => Some("overlay-zen"),
        _ => None,
    }
}

fn parse_theme_arg(raw: &str) -> String {
    if raw.trim().eq_ignore_ascii_case("light") {
        "light".to_string()
    } else {
        "dark".to_string()
    }
}

fn parse_lang_arg(raw: &str) -> Option<String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "de" => Some("de".to_string()),
        "en" => Some("en".to_string()),
        "fr" => Some("fr".to_string()),
        _ => None,
    }
}

fn parse_cli(args: &[String]) -> Result<CliAction, String> {
    let mut launch = LaunchOpts::default();
    let mut overlay_mode: Option<u8> = None;
    let mut i = 0usize;

    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--version" | "-V" => return Ok(CliAction::Version),
            "--shot-test" => return Ok(CliAction::ShotTest),
            "--ocr-test" => {
                let input = args
                    .get(i + 1)
                    .ok_or_else(|| "missing <inImage> for --ocr-test".to_string())?
                    .clone();
                let output = args
                    .get(i + 2)
                    .ok_or_else(|| "missing <outJson> for --ocr-test".to_string())?
                    .clone();
                return Ok(CliAction::OcrTest { input, output });
            }
            "--overlay-shot" => {
                let output = args
                    .get(i + 1)
                    .ok_or_else(|| "missing <outPng> for --overlay-shot".to_string())?
                    .clone();
                let mut mode: u8 = overlay_mode.unwrap_or(0);
                let mut theme = launch.theme.unwrap_or_else(|| "dark".to_string());
                let mut j = i + 2;
                while j < args.len() {
                    match args[j].as_str() {
                        "--mode" => {
                            let raw = args
                                .get(j + 1)
                                .ok_or_else(|| "missing <mode> for --mode".to_string())?;
                            mode = raw.parse::<u8>().unwrap_or(0).min(4);
                            j += 2;
                            continue;
                        }
                        "--theme" => {
                            let raw = args
                                .get(j + 1)
                                .ok_or_else(|| "missing <theme> for --theme".to_string())?;
                            theme = parse_theme_arg(raw);
                            j += 2;
                            continue;
                        }
                        other if other.starts_with("--") => {
                            return Err(format!("unknown flag: {other}"));
                        }
                        _ => {}
                    }
                    j += 1;
                }
                return Ok(CliAction::OverlayShot {
                    output,
                    mode,
                    theme,
                });
            }
            "--mode" => {
                let raw = args
                    .get(i + 1)
                    .ok_or_else(|| "missing <mode> for --mode".to_string())?;
                overlay_mode = Some(raw.parse::<u8>().unwrap_or(0).min(4));
                i += 1;
            }
            "--ui-shot" => {
                let out = args
                    .get(i + 1)
                    .ok_or_else(|| "missing <outPng> for --ui-shot".to_string())?;
                launch.ui_shot = Some(PathBuf::from(out));
                i += 1;
            }
            "--theme" => {
                if let Some(raw) = args.get(i + 1) {
                    launch.theme = Some(parse_theme_arg(raw));
                    i += 1;
                }
            }
            "--lang" => {
                if let Some(raw) = args.get(i + 1) {
                    launch.lang = parse_lang_arg(raw);
                    i += 1;
                }
            }
            "--mini" => launch.mini = true,
            "--demo-paired" => launch.demo_paired = true,
            "--tray" => launch.tray = true,
            "--minimized" => launch.minimized = true,
            "--run" => launch.run = true,
            "--was-running" => launch.was_running = true,
            "--restart" => launch.restart = true,
            "--updated" => launch.updated = true,
            "--page" => {
                if let Some(raw) = args.get(i + 1) {
                    if let Ok(p) = raw.parse::<usize>() {
                        launch.page = p.min(9);
                    }
                    i += 1;
                }
            }
            other => {
                if let Some(cmd) = ipc_flag_to_cmd(other) {
                    return Ok(CliAction::Ipc(cmd));
                }
                if other.starts_with("--") {
                    return Err(format!("unknown flag: {other}"));
                }
            }
        }
        i += 1;
    }

    Ok(CliAction::Launch(launch))
}

/// Applies non-destructive CLI overrides (e.g. `--demo-paired`, `--theme`, `--lang`, `--mini`)
/// purely in memory so user settings on disk are never clobbered during UI capture or demos.
fn apply_in_memory_overrides(cfg: &mut Config, opts: &LaunchOpts, show_news: &mut bool) {
    if opts.demo_paired {
        *cfg = Config::default();
        cfg.code = "CARGODECK234".to_string();
        cfg.overlay = true;
        cfg.ovl_locked = true;
        cfg.tel_on = true;
        cfg.deck_on = false;
        *show_news = false;
    }
    if let Some(ref th) = opts.theme {
        cfg.app_theme = th.clone();
    }
    if let Some(ref lg) = opts.lang {
        cfg.lang = lg.clone();
    }
    if opts.mini {
        cfg.compact = true;
    }
    cfg.normalize();
}

fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,cd_app=info,cd_core=info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
}

fn run_ocr_test(input: &str, output: &str) -> ExitCode {
    let img = match image::open(input) {
        Ok(dyn_img) => dyn_img.to_rgb8(),
        Err(e) => {
            let err_json =
                serde_json::json!({ "ok": false, "error": format!("open image failed: {e}") });
            let _ = fs::write(output, err_json.to_string());
            eprintln!("Failed to open image {input}: {e}");
            return ExitCode::FAILURE;
        }
    };

    let hdr = prepare_ocr_image(&img);
    if hdr.status == HdrStatus::Black {
        let err_json = serde_json::json!({ "ok": false, "status": "black", "passes": [] });
        let _ = fs::write(output, err_json.to_string());
        eprintln!("Black frame detected for {input}");
        return ExitCode::FAILURE;
    }

    let prepared = hdr.image.as_deref().unwrap_or(&img);
    let engine = PaddleEngine::new();
    match engine.read(prepared) {
        Ok(res) => {
            let total_lines: usize = res.passes.iter().map(|p| p.lines.len()).sum();
            let serialized = match serde_json::to_string_pretty(&res) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("Failed to serialize OCR output: {e}");
                    return ExitCode::FAILURE;
                }
            };
            if let Err(e) = fs::write(output, serialized) {
                eprintln!("Failed to write OCR JSON {output}: {e}");
                return ExitCode::FAILURE;
            }
            println!(
                "OCR ok: engine={} passes={} lines={} hdr={:?} tab={:?}",
                res.engine,
                res.passes.len(),
                total_lines,
                hdr.status,
                res.tab_hint
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            let err_json = serde_json::json!({ "ok": false, "error": e.to_string() });
            let _ = fs::write(output, err_json.to_string());
            eprintln!("OCR failed: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run_shot_test() -> ExitCode {
    match cd_platform::capture_screen("auto", "auto") {
        Ok(res) => {
            println!(
                "{} {}x{}",
                res.backend,
                res.image.width(),
                res.image.height()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("Screenshot failed: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Converts premultiplied RGBA from tiny-skia back to straight RGBA for PNG encoding.
fn unpremultiply_rgba(premul: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(premul.len());
    for px in premul.as_chunks::<4>().0 {
        let a = px[3];
        if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            out.extend_from_slice(px);
        } else {
            let a32 = u32::from(a);
            let half = a32 / 2;
            let r = ((u32::from(px[0]) * 255 + half) / a32).min(255) as u8;
            let g = ((u32::from(px[1]) * 255 + half) / a32).min(255) as u8;
            let b = ((u32::from(px[2]) * 255 + half) / a32).min(255) as u8;
            out.extend_from_slice(&[r, g, b, a]);
        }
    }
    out
}

fn render_overlay_to_rgba(mode: u8, theme: &str) -> Result<image::RgbaImage, String> {
    let (tel, data) = sample_test_data(mode.min(4));
    let snap = OverlaySnapshot {
        theme: OverlayTheme::from_str_lossy(theme),
        opacity: 88,
        ship_bar: true,
        ghost: false,
        autohide: false,
        zen: false,
        oled: false,
        lang: cd_core::detect_os_lang(),
        locked: false,
        test_mode: true,
        grid_manual: mode >= 2,
        tel: Some(tel),
        data,
        ..OverlaySnapshot::default()
    };
    let mut renderer = OverlayRenderer::new();
    let rendered = renderer.render(&snap, &AutoLoadCache::default(), 1.0, 0);
    let straight = unpremultiply_rgba(&rendered.rgba_premul);
    image::RgbaImage::from_raw(rendered.width, rendered.height, straight)
        .ok_or_else(|| "invalid rendered overlay dimensions".to_string())
}

fn run_overlay_shot(output: &str, mode: u8, theme: &str) -> ExitCode {
    let rgba = match render_overlay_to_rgba(mode, theme) {
        Ok(img) => img,
        Err(e) => {
            eprintln!("Overlay render failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(parent) = Path::new(output).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    if let Err(e) = rgba.save(output) {
        eprintln!("Failed to save overlay PNG {output}: {e}");
        return ExitCode::FAILURE;
    }
    println!(
        "Overlay shot saved: {}x{} mode={} theme={} -> {}",
        rgba.width(),
        rgba.height(),
        mode,
        theme,
        output
    );
    ExitCode::SUCCESS
}

#[cfg(any(windows, test))]
fn is_stale_staged_exe_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.starts_with("cargodeckpricecapture.new-") && low.ends_with(".exe")
}

/// Best-effort cleanup for orphaned `CargoDeckPriceCapture.new-*.exe` files left behind
/// by an interrupted Windows self-update swap, never deleting `current_exe` or non-files.
#[cfg(any(windows, test))]
fn cleanup_stale_staged_exes_in_dir(dir: &Path, current_exe: &Path) -> usize {
    let cur_name = current_exe.file_name().and_then(|s| s.to_str());
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_file() {
            continue;
        }
        let path = entry.path();
        if path == current_exe {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !is_stale_staged_exe_name(&name) {
            continue;
        }
        if cur_name.is_some_and(|c| c.eq_ignore_ascii_case(&name)) {
            continue;
        }
        if fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(windows)]
fn cleanup_stale_windows_staged_exes() {
    if cd_core::updater::is_msix_packaged() {
        return;
    }
    if let Ok(cur_exe) = std::env::current_exe() {
        if let Some(dir) = cur_exe.parent() {
            let _ = cleanup_stale_staged_exes_in_dir(dir, &cur_exe);
        }
    }
}

fn should_start_hidden(
    is_shot: bool,
    opts: &LaunchOpts,
    cfg_start_minimized: bool,
    started_by_startup_task: bool,
) -> bool {
    if is_shot || opts.updated {
        false
    } else {
        opts.tray || opts.minimized || cfg_start_minimized || started_by_startup_task
    }
}

fn launch_gui(opts: LaunchOpts) -> ExitCode {
    init_logging();

    let is_shot = opts.ui_shot.is_some();
    let is_ephemeral = is_shot || opts.demo_paired;

    let (instance_tx, instance_rx) = mpsc::channel();
    // Acquire single-instance lock BEFORE reading/writing config so `--restart` never races
    // with the exiting instance's final `on_exit()` config save.
    let instance_guard = if is_shot {
        None
    } else {
        match cd_platform::acquire_single_instance(opts.restart, instance_tx.clone()) {
            Ok(guard) => Some(guard),
            Err(cd_platform::InstanceExists) => return ExitCode::SUCCESS,
        }
    };

    #[cfg(windows)]
    if !is_shot {
        cleanup_stale_windows_staged_exes();
    }

    let config_existed = Config::config_path().exists();
    let mut cfg = if opts.demo_paired {
        Config::default()
    } else {
        Config::load()
    };
    let mut show_news =
        opts.updated || (config_existed && cfg.last_seen_ver != cd_core::APP_VERSION);
    if !is_ephemeral && !config_existed && cfg.last_seen_ver.is_empty() {
        cfg.last_seen_ver = cd_core::APP_VERSION.to_string();
        let _ = cfg.save();
    }
    apply_in_memory_overrides(&mut cfg, &opts, &mut show_news);

    let start_hidden = should_start_hidden(
        is_shot,
        &opts,
        cfg.start_minimized,
        cd_platform::started_by_startup_task(),
    );
    let auto_start = !is_shot && (opts.run || opts.was_running || start_hidden) && cfg.is_valid_code();

    let controller = controller::AppController::start_with_mode(
        cfg.clone(),
        show_news,
        auto_start,
        instance_tx,
        instance_rx,
        is_ephemeral,
    );

    // Defer creating the eframe/OpenGL window while hidden in the tray so autostart uses 0% CPU,
    // never flashes a window at login, and exits cleanly on Tray Quit or self-update.
    if start_hidden && !controller.wait_until_show_or_quit() {
        controller.shutdown();
        drop(instance_guard);
        return ExitCode::SUCCESS;
    }

    let snap_now = controller.snapshot();
    let cur_compact = snap_now.cfg.compact;
    let cur_topmost = snap_now.cfg.topmost;

    let init_size = if cur_compact {
        ui::COMPACT_SIZE
    } else {
        ui::FULL_SIZE
    };
    let min_size = if cur_compact {
        ui::COMPACT_SIZE
    } else {
        ui::MIN_FULL_SIZE
    };

    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(init_size)
        .with_min_inner_size(min_size)
        .with_resizable(!cur_compact)
        .with_maximize_button(!cur_compact)
        .with_visible(true)
        .with_app_id("io.github.baneuncutted.CargoDeckScanner");

    if cur_compact {
        viewport = viewport.with_max_inner_size(ui::COMPACT_SIZE);
    }
    if cur_topmost {
        viewport = viewport.with_always_on_top();
    }
    if let Some(icon) = theme::decode_app_icon() {
        viewport = viewport.with_icon(icon);
    }

    let native_options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        ..eframe::NativeOptions::default()
    };

    let initial_page = opts.page.min(5);
    let ui_shot = opts.ui_shot;
    match eframe::run_native(
        APP_WINDOW_TITLE,
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(ui::CargoDeckApp::new(
                cc,
                controller,
                initial_page,
                false,
                cur_compact,
                cur_topmost,
                ui_shot,
                instance_guard,
            )))
        }),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let msg = format!("SC CargoDeck Capture GUI failed to start: {e}");
            eprintln!("{msg}");
            let log_path = Config::data_dir().join("scanner-fehler.log");
            if let Some(parent) = log_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log_path)
                .and_then(|mut f| {
                    use std::io::Write as _;
                    writeln!(f, "[{}] {msg}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"))
                });
            if !is_shot {
                cd_platform::show_startup_error_dialog(APP_WINDOW_TITLE, &msg);
            }
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    cd_platform::harden_windows_dll_search();
    cd_platform::init_dpi_awareness();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let action = match parse_cli(&args) {
        Ok(a) => a,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::FAILURE;
        }
    };

    match action {
        CliAction::Version => {
            println!("{}", cd_core::APP_VERSION);
            ExitCode::SUCCESS
        }
        CliAction::OcrTest { input, output } => run_ocr_test(&input, &output),
        CliAction::ShotTest => run_shot_test(),
        CliAction::OverlayShot {
            output,
            mode,
            theme,
        } => run_overlay_shot(&output, mode, &theme),
        CliAction::Ipc(cmd) => match cd_platform::send_ipc_command(cmd) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("IPC command '{cmd}' failed: {e}");
                ExitCode::FAILURE
            }
        },
        CliAction::Launch(opts) => launch_gui(opts),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|v| (*v).to_string()).collect()
    }

    #[test]
    fn parse_cli_handles_version_and_test_flags() {
        assert_eq!(parse_cli(&s(&["--version"])), Ok(CliAction::Version));
        assert_eq!(parse_cli(&s(&["--shot-test"])), Ok(CliAction::ShotTest));
        assert_eq!(
            parse_cli(&s(&["--ocr-test", "in.png", "out.json"])),
            Ok(CliAction::OcrTest {
                input: "in.png".into(),
                output: "out.json".into(),
            })
        );
        assert!(parse_cli(&s(&["--ocr-test", "only_one.png"])).is_err());
        assert_eq!(
            parse_cli(&s(&[
                "--overlay-shot",
                "shot.png",
                "--mode",
                "2",
                "--theme",
                "light"
            ])),
            Ok(CliAction::OverlayShot {
                output: "shot.png".into(),
                mode: 2,
                theme: "light".into(),
            })
        );
        assert_eq!(
            parse_cli(&s(&["--overlay-shot", "shot.png", "--mode", "99"])),
            Ok(CliAction::OverlayShot {
                output: "shot.png".into(),
                mode: 4,
                theme: "dark".into(),
            })
        );
        // Flag order independence: `--mode` and `--theme` BEFORE `--overlay-shot`.
        assert_eq!(
            parse_cli(&s(&[
                "--mode",
                "3",
                "--theme",
                "light",
                "--overlay-shot",
                "out.png"
            ])),
            Ok(CliAction::OverlayShot {
                output: "out.png".into(),
                mode: 3,
                theme: "light".into(),
            })
        );
        // Unknown `--*` flags return Err instead of silently launching GUI.
        assert_eq!(
            parse_cli(&s(&["--scna"])),
            Err("unknown flag: --scna".to_string())
        );
        assert_eq!(
            parse_cli(&s(&["--overlay-shot", "out.png", "--bogus"])),
            Err("unknown flag: --bogus".to_string())
        );
    }

    #[test]
    fn cleanup_stale_staged_exes_removes_orphans_and_preserves_current_and_other_files() {
        let dir = std::env::temp_dir().join(format!(
            "cd-stale-exe-cleanup-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");

        let cur_exe = dir.join("CargoDeckPriceCapture.new-current.exe");
        let orphan1 = dir.join("CargoDeckPriceCapture.new-deadbeef.exe");
        let orphan2 = dir.join("cargodeckpricecapture.new-1234.EXE");
        let main_exe = dir.join("CargoDeckPriceCapture.exe");
        let other_file = dir.join("notes.txt");
        let fake_dir = dir.join("CargoDeckPriceCapture.new-dir.exe");

        for f in [&cur_exe, &orphan1, &orphan2, &main_exe, &other_file] {
            fs::write(f, b"stub").expect("write stub file");
        }
        fs::create_dir_all(&fake_dir).expect("create fake dir");

        let removed = cleanup_stale_staged_exes_in_dir(&dir, &cur_exe);
        assert_eq!(removed, 2);
        assert!(cur_exe.exists(), "must never delete current_exe itself");
        assert!(!orphan1.exists(), "stale orphan1 must be deleted");
        assert!(!orphan2.exists(), "stale orphan2 must be deleted");
        assert!(main_exe.exists(), "main exe must remain");
        assert!(other_file.exists(), "unrelated file must remain");
        assert!(fake_dir.is_dir(), "directories must not be deleted");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_cli_handles_ui_shot_and_demo_flags() {
        assert_eq!(
            parse_cli(&s(&[
                "--ui-shot",
                "/tmp/p0.png",
                "--page",
                "2",
                "--theme",
                "light",
                "--lang",
                "de",
                "--mini",
                "--demo-paired"
            ])),
            Ok(CliAction::Launch(LaunchOpts {
                page: 2,
                ui_shot: Some(PathBuf::from("/tmp/p0.png")),
                theme: Some("light".to_string()),
                lang: Some("de".to_string()),
                mini: true,
                demo_paired: true,
                ..LaunchOpts::default()
            }))
        );
        assert!(parse_cli(&s(&["--ui-shot"])).is_err());
    }

    #[test]
    fn demo_paired_override_sets_in_memory_demo_state_without_news() {
        let mut cfg = Config {
            code: "REALUSER9999".to_string(),
            deck_on: true,
            ..Config::default()
        };
        let mut show_news = true;
        let opts = LaunchOpts {
            demo_paired: true,
            theme: Some("light".to_string()),
            lang: Some("de".to_string()),
            mini: true,
            ..LaunchOpts::default()
        };
        apply_in_memory_overrides(&mut cfg, &opts, &mut show_news);
        assert_eq!(cfg.code, "CARGODECK234");
        assert!(cfg.overlay);
        assert!(cfg.tel_on);
        assert!(!cfg.deck_on);
        assert_eq!(cfg.app_theme, "light");
        assert_eq!(cfg.lang, "de");
        assert!(cfg.compact);
        assert!(!show_news);
    }

    #[test]
    fn parse_cli_handles_all_ipc_commands() {
        assert_eq!(parse_cli(&s(&["--scan"])), Ok(CliAction::Ipc("scan")));
        assert_eq!(parse_cli(&s(&["--show"])), Ok(CliAction::Ipc("show")));
        assert_eq!(parse_cli(&s(&["--pin"])), Ok(CliAction::Ipc("pin")));
        assert_eq!(parse_cli(&s(&["--compact"])), Ok(CliAction::Ipc("compact")));
        assert_eq!(parse_cli(&s(&["--overlay"])), Ok(CliAction::Ipc("overlay")));
        assert_eq!(
            parse_cli(&s(&["--overlay-lock"])),
            Ok(CliAction::Ipc("overlay-lock"))
        );
        assert_eq!(
            parse_cli(&s(&["--overlay-zen"])),
            Ok(CliAction::Ipc("overlay-zen"))
        );
    }

    #[test]
    fn parse_cli_handles_launch_flags_and_page_clamping() {
        assert_eq!(
            parse_cli(&s(&[
                "--tray",
                "--minimized",
                "--run",
                "--was-running",
                "--restart",
                "--updated",
                "--page",
                "4"
            ])),
            Ok(CliAction::Launch(LaunchOpts {
                tray: true,
                minimized: true,
                run: true,
                was_running: true,
                restart: true,
                updated: true,
                page: 4,
                ..LaunchOpts::default()
            }))
        );
        assert_eq!(
            parse_cli(&s(&["--page", "42"])),
            Ok(CliAction::Launch(LaunchOpts {
                page: 9,
                ..LaunchOpts::default()
            }))
        );
    }

    #[test]
    fn unpremultiply_rgba_preserves_transparent_opaque_and_half_alpha() {
        let premul = [
            0, 0, 0, 0, // fully transparent
            100, 150, 200, 255, // opaque
            64, 32, 16, 128, // ~50% alpha
        ];
        let straight = unpremultiply_rgba(&premul);
        assert_eq!(&straight[0..4], &[0, 0, 0, 0]);
        assert_eq!(&straight[4..8], &[100, 150, 200, 255]);
        assert_eq!(straight[8], 128);
        assert_eq!(straight[9], 64);
        assert_eq!(straight[10], 32);
        assert_eq!(straight[11], 128);
    }

    #[test]
    fn headless_overlay_shot_renders_all_modes_in_dark_and_light() {
        for mode in 0..=4 {
            for theme in ["dark", "light"] {
                let img = render_overlay_to_rgba(mode, theme).expect("headless overlay render");
                assert!(img.width() >= 300);
                assert!(img.height() >= 80);
            }
        }
    }

    #[test]
    fn updated_restart_never_starts_hidden_even_with_start_minimized() {
        let updated_opts = LaunchOpts {
            restart: true,
            updated: true,
            tray: true,
            minimized: true,
            ..LaunchOpts::default()
        };
        assert!(!should_start_hidden(false, &updated_opts, true, true));

        let normal_opts = LaunchOpts::default();
        assert!(should_start_hidden(false, &normal_opts, true, false));
        assert!(should_start_hidden(false, &normal_opts, false, true));
        assert!(!should_start_hidden(false, &normal_opts, false, false));
        assert!(!should_start_hidden(true, &normal_opts, true, true));
    }
}
