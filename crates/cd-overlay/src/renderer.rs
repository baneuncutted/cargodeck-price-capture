//! Complete CPU-rendered Flight-Deck Overlay engine (`tiny_skia` + `cosmic_text` + `wuff`)
//! with decoupled background alpha vs crisp 252-alpha text, 3D CAD offscreen pixmap cache,
//! and premultiplied RGBA + BGRA output for Win32 `UpdateLayeredWindow` and Wayland `wl_shm`.

use crate::cargo3d::render_iso_stage;
use crate::palette::{parse_hex_rgb, rgba_color, OverlayPal, STOP_COLS};
use crate::state::{
    has_cargo_map_plan, json_f64, json_i32, json_str, json_usize, stop_matches_current_loc,
    HitZone, OverlaySnapshot,
};
use cd_core::flightnav::{
    build_nav_plan, clean_item_name, commodity_color, extract_inline_crates, fallback_crate_chips,
    fmt_num_apostrophe, infer_max_box, norm_loc_match, parse_crate_chips, parse_contract_nav,
    pick_nav_stop_idx, update_leg_progress, AutoLoadCache, LegProgressTracker,
};
use cd_core::i18n::{t_or, tf, Lang};
use cd_core::telemetry::{StopVisitTracker, TelemetryState};
use cosmic_text::{
    fontdb, Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, SwashContent, Weight,
    Wrap,
};
use serde_json::{Map, Value};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};
use tiny_skia::{
    FillRule, LineCap, LineJoin, Mask, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Stroke,
    StrokeDash, Transform,
};

const W_CARD: f32 = 388.0;
const W_COMPACT: f32 = 328.0;
const W_ZEN: f32 = 468.0;
const CRISP_ALPHA: u8 = 252;

const FONT_INTER_400: &[u8] = include_bytes!("../../../fonts/inter-400.woff2");
const FONT_INTER_600: &[u8] = include_bytes!("../../../fonts/inter-600.woff2");
const FONT_INTER_700: &[u8] = include_bytes!("../../../fonts/inter-700.woff2");

static EMBEDDED_TTFS: OnceLock<Vec<Vec<u8>>> = OnceLock::new();

fn decompressed_embedded_fonts() -> &'static [Vec<u8>] {
    EMBEDDED_TTFS.get_or_init(|| {
        let mut out = Vec::with_capacity(3);
        for (name, bytes) in [
            ("inter-400.woff2", FONT_INTER_400),
            ("inter-600.woff2", FONT_INTER_600),
            ("inter-700.woff2", FONT_INTER_700),
        ] {
            match wuff::decompress_woff2(bytes) {
                Ok(ttf) => out.push(ttf),
                Err(e) => tracing::warn!("failed to decompress embedded {name}: {e:?}"),
            }
        }
        out
    })
}

#[derive(Debug, Clone)]
pub struct RenderedOverlay {
    pub width: u32,
    pub height: u32,
    pub rgba_premul: Vec<u8>,
    pub bgra_premul: Vec<u8>,
    pub hit_zones: Vec<HitZone>,
    pub global_alpha: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GridCacheKey {
    cm_rev: u64,
    cm_hash: u64,
    id: String,
    used: i32,
    blocks_len: usize,
    eff_stage: usize,
    cam: u8,
    is_light: bool,
    w: u32,
    gh: u32,
    dpi_key: i32,
    lang: Lang,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextAlign {
    Left,
    Center,
    Right,
}

pub struct OverlayRenderer {
    font_sys: FontSystem,
    swash_cache: SwashCache,
    font_family: String,
    grid_cache: Option<(GridCacheKey, Pixmap)>,
    pub leg_track: LegProgressTracker,
    pub visit_tracker: StopVisitTracker,
}

impl Default for OverlayRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl OverlayRenderer {
    pub fn new() -> Self {
        let mut db = fontdb::Database::new();
        for ttf in decompressed_embedded_fonts() {
            db.load_font_data(ttf.clone());
        }
        let font_family = db
            .faces()
            .next()
            .and_then(|f| f.families.first())
            .map(|(n, _)| n.clone())
            .unwrap_or_else(|| "Inter".to_string());
        // Load system fonts afterwards as a last-resort fallback for rare glyphs (e.g. ★)
        // while keeping embedded Inter primary and drawing →, ↻/↺, and stepper ‹/› as vectors.
        db.load_system_fonts();
        db.set_sans_serif_family(&font_family);

        let font_sys = FontSystem::new_with_locale_and_db("en-US".to_string(), db);
        Self {
            font_sys,
            swash_cache: SwashCache::new(),
            font_family,
            grid_cache: None,
            leg_track: LegProgressTracker::default(),
            visit_tracker: StopVisitTracker::new(),
        }
    }

    pub fn invalidate_grid_cache(&mut self) {
        self.grid_cache = None;
    }

    pub fn reset_trackers(&mut self, aid: &str) {
        self.visit_tracker.reset(aid);
        self.leg_track.clear();
        self.grid_cache = None;
    }

    pub fn update_visit_tracker(
        &mut self,
        aid: &str,
        stop_name: &str,
        step: usize,
        tel: &TelemetryState,
        now_ms: u64,
    ) -> bool {
        self.visit_tracker.update(aid, stop_name, step, tel, now_ms)
    }

    pub fn want_cargo_grid(&self, snap: &OverlaySnapshot, auto_load: &AutoLoadCache) -> bool {
        snap.want_cargo_grid_with_tracker(auto_load, Some(&self.visit_tracker))
    }

    pub fn render(
        &mut self,
        snap: &OverlaySnapshot,
        auto_load: &AutoLoadCache,
        dpi_scale: f32,
        max_h: u32,
    ) -> RenderedOverlay {
        let k = if dpi_scale.is_finite() && dpi_scale > 0.25 {
            dpi_scale.clamp(0.5, 4.0)
        } else {
            1.0
        };
        let s = |v: f32| (v * k).round();

        let ph = snap.phase();
        let is_zen = snap.is_zen_with_tracker(auto_load, Some(&self.visit_tracker));
        let want_grid = self.want_cargo_grid(snap, auto_load);
        let want_w_logical = if is_zen {
            W_ZEN
        } else if matches!(ph, "mining" | "salvage")
            && !snap.picker
            && !want_grid
            && !snap.in_escape_mode()
        {
            W_COMPACT
        } else {
            W_CARD
        };
        let width = (s(want_w_logical) as u32).max(2);
        let min_h = (s(34.0) as u32).max(2);
        let max_h_eff = if max_h == 0 {
            (s(1200.0) as u32).max(min_h)
        } else {
            max_h.max((s(140.0) as u32).max(min_h))
        };

        // Pass 1: measure height without allocating pixel buffer.
        let mut dummy_hits = Vec::new();
        let measured_h = self.draw_pass(
            None,
            width,
            max_h_eff,
            max_h_eff as f32,
            snap,
            auto_load,
            k,
            &mut dummy_hits,
        );
        let height = (measured_h.ceil().max(2.0) as u32).clamp(min_h, max_h_eff);

        // Pass 2: render pixels & collect hit zones.
        let mut hit_zones = Vec::with_capacity(16);
        let mut pixmap = match Pixmap::new(width, height) {
            Some(p) => p,
            None => {
                return RenderedOverlay {
                    width: 2,
                    height: 2,
                    rgba_premul: vec![0; 16],
                    bgra_premul: vec![0; 16],
                    hit_zones,
                    global_alpha: snap.effective_global_alpha(),
                };
            }
        };

        self.draw_pass(
            Some(&mut pixmap),
            width,
            height,
            max_h_eff as f32,
            snap,
            auto_load,
            k,
            &mut hit_zones,
        );

        // Emit hit zones in rendered window-local coordinates so all platform backends
        // (Win32, Wayland, X11) hit-test accurately against raw pointer coordinates.
        let (ox, oy) = snap.effective_oled_shift();
        if (ox, oy) != (0, 0) {
            let sx = ox as f32;
            let sy = oy as f32;
            for hz in &mut hit_zones {
                hz.x += sx;
                hz.y += sy;
            }
        }
        let wf_bounds = width as f32;
        let hf_bounds = height as f32;
        hit_zones.retain_mut(|hz| {
            if hz.w <= 0.0 || hz.h <= 0.0 {
                return false;
            }
            let x0 = hz.x.max(0.0);
            let y0 = hz.y.max(0.0);
            let x1 = (hz.x + hz.w).min(wf_bounds);
            let y1 = (hz.y + hz.h).min(hf_bounds);
            hz.x = x0;
            hz.y = y0;
            hz.w = x1 - x0;
            hz.h = y1 - y0;
            hz.w > 0.0 && hz.h > 0.0
        });

        let rgba_premul = pixmap.take();
        let bgra_premul = rgba_to_bgra(&rgba_premul);

        RenderedOverlay {
            width,
            height,
            rgba_premul,
            bgra_premul,
            hit_zones,
            global_alpha: snap.effective_global_alpha(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_pass(
        &mut self,
        mut pixmap: Option<&mut Pixmap>,
        width: u32,
        height: u32,
        max_h_eff: f32,
        snap: &OverlaySnapshot,
        auto_load: &AutoLoadCache,
        k: f32,
        hits: &mut Vec<HitZone>,
    ) -> f32 {
        let draw = pixmap.is_some();
        if draw {
            hits.clear();
        }
        let pal = OverlayPal::for_theme(snap.theme);
        let lang = snap.lang;
        let wf = width as f32;
        let hf = height as f32;
        let s = |v: f32| (v * k).round();

        let pad = s(14.0);
        let x = pad;
        let w = (wf - 2.0 * pad).max(s(160.0));
        let mut y = s(12.0);
        let bg_a = (snap.target_bg_alpha(auto_load) * 255.0)
            .round()
            .clamp(76.0, 250.0) as u8;
        let (ox, oy) = snap.effective_oled_shift();
        let (sx, sy) = (ox as f32, oy as f32);

        // True 12 px rounded layered shell (2.5 px inset when OLED pixel-shift is active)
        if let Some(pm) = pixmap.as_deref_mut() {
            let ins = if snap.oled { 2.5 } else { 0.5 };
            if let Some(shell) = build_rounded_rect_path(
                ins + sx,
                ins + sy,
                (wf - ins * 2.0).max(2.0),
                (hf - ins * 2.0).max(2.0),
                s(12.0),
            ) {
                let fp = paint_rgb(pal.bg, bg_a);
                pm.fill_path(&shell, &fp, FillRule::Winding, Transform::identity(), None);
                let sp = paint_rgb(pal.line2, CRISP_ALPHA);
                let st = Stroke {
                    width: 1.0,
                    ..Stroke::default()
                };
                pm.stroke_path(&shell, &sp, &st, Transform::identity(), None);
            }
        }

        let ph = snap.phase();
        let unit = if snap.speed_unit == "ms" { "ms" } else { "kmh" };
        let act = snap.data.get("active").and_then(Value::as_object);
        let stops: Option<&[Value]> = act
            .and_then(|a| a.get("stops"))
            .and_then(Value::as_array)
            .map(Vec::as_slice);
        let step = stops
            .filter(|st| !st.is_empty())
            .map(|st| json_usize(act.and_then(|a| a.get("step")), 0).min(st.len() - 1))
            .unwrap_or(0);
        let aid = json_str(act.and_then(|a| a.get("id")));
        let eff_locked = snap.eff_locked();
        let esc_drag = snap.esc_drag();
        let want_grid = self.want_cargo_grid(snap, auto_load);
        let is_zen = snap.is_zen_with_tracker(auto_load, Some(&self.visit_tracker));

        // ---- 1-Line Zen HUD (~36 px)
        if is_zen {
            let (cz_d, cz_l, cz_a) = parse_contract_nav(snap.tel.as_ref().and_then(|t| t.contract.as_ref()));
            let z_idx = stops
                .filter(|st| !st.is_empty())
                .map(|st| pick_nav_stop_idx(st, step, snap.tel.as_ref(), Some(&self.visit_tracker), aid))
                .unwrap_or(0);
            let z_stop = stops.and_then(|st| st.get(z_idx));
            let z_nav = snap
                .tel
                .as_ref()
                .map(|t| build_nav_plan(t, z_stop, &cz_d, &cz_l, &cz_a, None, auto_load, lang));
            let mut segs: Vec<String> = Vec::new();
            let mut dest_seen = String::new();
            if ph == "qt" {
                if let Some(t) = snap.tel.as_ref() {
                    if let Some(eta) = t.qt_eta.filter(|v| v.is_finite()) {
                        segs.push(format!("QT {}", fmt_eta(eta)));
                    } else {
                        segs.push("QT".to_string());
                    }
                    if let Some(dm) = t.qt_dist_m.filter(|&v| v.is_finite() && v > 0.0) {
                        segs.push(fmt_dist(dm));
                    }
                    if !t.qt_dest.trim().is_empty() {
                        segs.push(t.qt_dest.clone());
                        dest_seen = t.qt_dest.trim().to_lowercase();
                    }
                }
            } else if let Some(zn) = z_nav.as_ref().filter(|n| n.cross_sys) {
                segs.push(format!("→ {}", zn.next_wp));
                if let Some(dm) = zn.show_dist.filter(|&v| v.is_finite() && v > 0.0) {
                    segs.push(fmt_dist(dm));
                }
                dest_seen = zn.next_wp.to_lowercase();
            } else if let Some(sp) = snap
                .tel
                .as_ref()
                .and_then(|t| t.speed_ms)
                .filter(|v| v.is_finite())
            {
                segs.push(fmt_speed(sp, unit));
                if let Some(dm) = z_nav
                    .as_ref()
                    .and_then(|n| n.show_dist)
                    .filter(|&v| v.is_finite() && v > 0.0)
                {
                    segs.push(fmt_dist(dm));
                }
            }
            if let Some(st_nm) = z_stop.map(|st| json_str(st.get("name")).trim()) {
                if !st_nm.is_empty() && st_nm.to_lowercase() != dest_seen {
                    segs.push(st_nm.to_string());
                }
            }
            let pr = json_f64(act.and_then(|a| a.get("profit")));
            if pr > 0.0 {
                segs.push(format!("+{}", fmt_big(pr)));
            }
            let srv_bad_lbl = snap
                .tel
                .as_ref()
                .filter(|t| t.server_health == "red")
                .map(|t| format_srv_bad(lang, t.server_fps));
            let joined: String = if segs.is_empty() {
                t_or(lang, "ov_active").to_string()
            } else {
                segs.into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("  ·  ")
            };
            let inner_w = (wf - s(24.0)).max(0.0);
            let mut right_reserved = 0.0_f32;
            if let Some(bad_s) = srv_bad_lbl {
                // Pin elevator-risk badge on the right so long station names cannot truncate it.
                let max_bad_w = (inner_w * 0.45).floor();
                let bw = (self.tw(&bad_s, 11.0 * k, true) + s(14.0)).min(max_bad_w);
                self.pill_capped(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    bg_a,
                    k,
                    wf - s(12.0) - bw,
                    s(8.0),
                    &bad_s,
                    pal.card2,
                    pal.line2,
                    pal.bad,
                    20.0,
                    bw,
                );
                right_reserved = bw + s(8.0);
            }
            self.txt(
                pixmap.as_deref_mut(),
                sx,
                sy,
                &joined,
                12.0 * k,
                true,
                pal.text,
                s(12.0),
                s(7.0),
                (inner_w - right_reserved).max(0.0),
                s(22.0),
                TextAlign::Left,
            );
            return s(36.0);
        }

        // ---- Pyro/Nyx Escape Strip (ONLY on actual hit or missile alert!)
        if snap.in_escape_mode() && !snap.picker {
            if let Some(t) = snap.tel.as_ref() {
                let pw = self.pill(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    bg_a,
                    k,
                    x,
                    y,
                    t_or(lang, "ov_esc_head"),
                    pal.bad_bg,
                    pal.bad_bd,
                    pal.bad,
                    20.0,
                );
                let tag = if t.misl {
                    "MISSILE!"
                } else if t.hit {
                    "HIT!"
                } else if !t.master_mode.is_empty() {
                    t.master_mode.as_str()
                } else {
                    "SCM"
                };
                self.txt(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    tag,
                    12.0 * k,
                    true,
                    pal.bad,
                    x + pw + s(8.0),
                    y,
                    (w - pw - s(8.0)).max(0.0),
                    s(20.0),
                    TextAlign::Right,
                );
                y += s(28.0);
                let sp_fb = t.shield_pct.unwrap_or(100);
                let flbls = ["F", "R", "B", "L"];
                let cw = ((w - s(18.0)) / 4.0).floor();
                for (i, fl) in flbls.iter().enumerate() {
                    let fv = t
                        .shield_faces
                        .get(i)
                        .copied()
                        .unwrap_or(t.shield_pct.unwrap_or(sp_fb));
                    let fc = if fv < 25 {
                        pal.bad
                    } else if fv < 60 {
                        pal.accent
                    } else {
                        pal.good
                    };
                    let fx = x + (i as f32) * (cw + s(6.0));
                    let fh = s(34.0);
                    draw_box(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        fx,
                        y,
                        cw,
                        fh,
                        pal.card,
                        bg_a,
                        if fv < 25 { pal.bad_bd } else { pal.line },
                        s(8.0),
                    );
                    let ftxt = format!("{fl} {fv}%");
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        &ftxt,
                        12.0 * k,
                        true,
                        fc,
                        fx,
                        y,
                        cw,
                        fh,
                        TextAlign::Center,
                    );
                }
                y += s(42.0);
                let mut meta: Vec<String> = Vec::new();
                if let Some(bp) = t.boost_pct {
                    meta.push(format!("Boost {bp}%"));
                }
                if t.decoy.is_some() || t.noise.is_some() {
                    let ds = t
                        .decoy
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "-".to_string());
                    let ns = t
                        .noise
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "-".to_string());
                    meta.push(format!("Decoy {ds} · Noise {ns}"));
                }
                if let Some(sp) = t.speed_ms.filter(|v| v.is_finite()) {
                    meta.push(fmt_speed(sp, unit));
                }
                let meta_s = if meta.is_empty() {
                    "SCM".to_string()
                } else {
                    meta.join("  ·  ")
                };
                self.txt(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    &meta_s,
                    12.0 * k,
                    false,
                    pal.muted,
                    x,
                    y,
                    w,
                    s(18.0),
                    TextAlign::Left,
                );
                return y + s(26.0);
            }
        }

        // ---- Mining / Salvage compact strip + Pinned SC 5.0 Blueprint Ores
        if matches!(ph, "mining" | "salvage") && !snap.picker && !want_grid {
            let pw = self.pill(
                pixmap.as_deref_mut(),
                sx,
                sy,
                bg_a,
                k,
                x,
                y,
                t_or(lang, if ph == "mining" { "ov_mining" } else { "ov_salvage" }),
                pal.card2,
                pal.line2,
                pal.text,
                20.0,
            );
            let loc_s = snap
                .tel
                .as_ref()
                .map(|t| {
                    if !t.loc.trim().is_empty() {
                        t.loc.as_str()
                    } else {
                        t.system.as_str()
                    }
                })
                .unwrap_or("");
            let rw = if eff_locked {
                self.tw(t_or(lang, "ov_locked_short"), 11.0 * k, false) + s(12.0)
            } else if esc_drag && snap.locked {
                let dlbl = t_or(lang, "ov_esc_drag");
                let dpw = self.tw(dlbl, 11.0 * k, true) + s(14.0);
                self.pill(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    bg_a,
                    k,
                    x + w - dpw,
                    y,
                    dlbl,
                    pal.card2,
                    pal.line2,
                    pal.accent,
                    20.0,
                );
                let mut rw_esc = dpw + s(8.0);
                if snap.zone == "custom" {
                    let rlbl = t_or(lang, "ov_pos_reset");
                    let rpw = self.tw(rlbl, 11.0 * k, true) + s(14.0);
                    let rx = x + w - dpw - rpw - s(6.0);
                    draw_box(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        rx,
                        y,
                        rpw,
                        s(20.0),
                        pal.card2,
                        bg_a,
                        pal.line2,
                        s(6.0),
                    );
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        rlbl,
                        11.0 * k,
                        true,
                        pal.text,
                        rx,
                        y,
                        rpw,
                        s(20.0),
                        TextAlign::Center,
                    );
                    if draw {
                        hits.push(HitZone::new(rx, y, rpw, s(20.0), "reset_pos", ""));
                    }
                    rw_esc += rpw + s(6.0);
                }
                rw_esc
            } else {
                self.lock_pill(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    bg_a,
                    k,
                    x,
                    w,
                    y,
                    &pal,
                    lang,
                    draw,
                    hits,
                ) + s(8.0)
            };
            if !loc_s.is_empty() {
                let loc_w = (w - pw - rw - s(8.0)).max(0.0);
                if loc_w > s(10.0) {
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        loc_s,
                        12.0 * k,
                        true,
                        pal.text,
                        x + pw + s(8.0),
                        y,
                        loc_w,
                        s(20.0),
                        TextAlign::Left,
                    );
                }
            }
            if eff_locked {
                self.txt(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    t_or(lang, "ov_locked_short"),
                    11.0 * k,
                    false,
                    pal.dim,
                    x,
                    y,
                    w,
                    s(20.0),
                    TextAlign::Right,
                );
            }
            y += s(28.0);
            let mut parts: Vec<String> = Vec::new();
            if let Some(t) = snap.tel.as_ref() {
                if let Some(sp) = t.speed_ms.filter(|v| v.is_finite()) {
                    parts.push(fmt_speed(sp, unit));
                }
                if let Some(h2) = t.h2_pct {
                    parts.push(format!("H2 {h2}%"));
                }
                if let Some(sp) = t.session_profit.filter(|&v| v != 0) {
                    let sgn = if sp > 0 { "+" } else { "" };
                    parts.push(format!("{sgn}{} aUEC", fmt_big(sp as f64)));
                }
            }
            let info_s = if parts.is_empty() {
                t_or(lang, "ov_mining_hint").to_string()
            } else {
                parts.join("  ·  ")
            };
            self.txt(
                pixmap.as_deref_mut(),
                sx,
                sy,
                &info_s,
                12.0 * k,
                false,
                pal.muted,
                x,
                y,
                w,
                s(18.0),
                TextAlign::Left,
            );
            y += s(22.0);
            if let Some(ores) = snap.data.get("pinnedOres").and_then(Value::as_array) {
                if !ores.is_empty() {
                    let ore_txt = ores
                        .iter()
                        .take(4)
                        .map(|o| {
                            let n = json_str(o.get("n"));
                            let sc = json_f64(o.get("s"));
                            if sc > 0.0 {
                                format!("{n} {}", fmt_one_dec(sc))
                            } else {
                                n.to_string()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(" · ");
                    let line = format!("★ {ore_txt}");
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        &line,
                        11.0 * k,
                        true,
                        pal.info,
                        x,
                        y,
                        w,
                        s(18.0),
                        TextAlign::Left,
                    );
                    y += s(20.0);
                }
            }
            return y + s(8.0);
        }

        // ---- Shared Header for Ground, Atmo, Orbit, Quantum, Picker
        let c_live = snap.tel.as_ref().and_then(|t| t.contract.as_ref());
        let (c_dest, c_leaf, c_act) = parse_contract_nav(c_live);
        let nxt_stop_idx = stops
            .filter(|st| !st.is_empty())
            .map(|st| pick_nav_stop_idx(st, step, snap.tel.as_ref(), Some(&self.visit_tracker), aid))
            .unwrap_or(0);
        let nav_stop = stops.and_then(|st| st.get(nxt_stop_idx));
        let after_stop = stops.and_then(|st| st.get(nxt_stop_idx + 1));
        let mut nav = snap.tel.as_ref().map(|t| {
            build_nav_plan(
                t,
                nav_stop,
                &c_dest,
                &c_leaf,
                &c_act,
                after_stop,
                auto_load,
                lang,
            )
        });
        if let (Some(n), Some(t)) = (nav.as_mut(), snap.tel.as_ref()) {
            n.target_idx = nxt_stop_idx;
            n.progress = if draw {
                update_leg_progress(&mut self.leg_track, n, t)
            } else {
                self.leg_track.max_prog
            };
        }

        let has_stops = stops.is_some_and(|st| !st.is_empty());
        let head = if snap.picker {
            t_or(lang, "ov_pins")
        } else if ph == "qt" {
            t_or(lang, "ov_qt_head")
        } else if matches!(ph, "orbit" | "atmo") {
            let has_nav_target = nav
                .as_ref()
                .is_some_and(|n| n.cross_sys || !n.dst_name.is_empty() || !n.next_wp.is_empty());
            t_or(
                lang,
                if has_nav_target {
                    "ov_nav_head"
                } else {
                    "ov_orbit_live"
                },
            )
        } else if has_stops {
            t_or(lang, "ov_active")
        } else if c_live.is_some_and(|c| !c.title.is_empty()) {
            t_or(lang, "ov_contract_head")
        } else {
            t_or(lang, "ov_active")
        };

        if eff_locked {
            let mut right_used = 0.0_f32;
            let max_pill_w = (w * 0.62).floor();
            let sh = snap
                .tel
                .as_ref()
                .map(|t| t.server_health.as_str())
                .unwrap_or("");
            let fps_opt = snap
                .tel
                .as_ref()
                .and_then(|t| t.server_fps)
                .filter(|v| v.is_finite());
            let srv_red = sh == "red";
            let srv_warn = srv_red || (sh == "amber" && fps_opt.is_some());
            if srv_warn
                || (!sh.is_empty()
                    && fps_opt.is_some()
                    && !nav.as_ref().is_some_and(|n| n.cross_sys))
            {
                let slbl = if srv_red {
                    format_srv_bad(lang, fps_opt)
                } else {
                    let fps_s = format!("{}", fps_opt.unwrap_or(0.0).round() as i64);
                    tf(
                        lang,
                        match sh {
                            "amber" => "ov_srv_warn",
                            _ => "ov_srv_ok",
                        },
                        &[&fps_s],
                    )
                };
                let sfg = match sh {
                    "red" => pal.bad,
                    "amber" => pal.accent,
                    _ => pal.good,
                };
                let spw = (self.tw(&slbl, 11.0 * k, true) + s(14.0)).min(max_pill_w);
                self.pill_capped(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    bg_a,
                    k,
                    x + w - spw,
                    y,
                    &slbl,
                    pal.card2,
                    pal.line2,
                    sfg,
                    20.0,
                    spw,
                );
                right_used = spw;
            } else if let Some(n) = nav.as_ref().filter(|n| !n.cur_sys.is_empty()) {
                let sys_lbl = if n.cross_sys {
                    format!("{} → {}", n.cur_sys, n.dst_sys)
                } else {
                    n.cur_sys.clone()
                };
                let spw = (self.tw(&sys_lbl, 11.0 * k, true) + s(14.0)).min(max_pill_w);
                self.pill_capped(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    bg_a,
                    k,
                    x + w - spw,
                    y,
                    &sys_lbl,
                    pal.card2,
                    pal.line2,
                    if n.cross_sys { pal.accent } else { pal.muted },
                    20.0,
                    spw,
                );
                right_used = spw;
            }
            let title_w = if right_used > 0.0 {
                (w - right_used - s(8.0)).max(0.0)
            } else {
                w
            };
            self.txt(
                pixmap.as_deref_mut(),
                sx,
                sy,
                head,
                13.0 * k,
                true,
                pal.text,
                x,
                y,
                title_w,
                s(20.0),
                TextAlign::Left,
            );
        } else if esc_drag && snap.locked {
            let dlbl = t_or(lang, "ov_esc_drag");
            let dpw = self.tw(dlbl, 11.0 * k, true) + s(14.0);
            self.pill(
                pixmap.as_deref_mut(),
                sx,
                sy,
                bg_a,
                k,
                x + w - dpw,
                y,
                dlbl,
                pal.card2,
                pal.line2,
                pal.accent,
                20.0,
            );
            let mut rw_esc = dpw + s(8.0);
            if snap.zone == "custom" {
                let rlbl = t_or(lang, "ov_pos_reset");
                let rpw = self.tw(rlbl, 11.0 * k, true) + s(14.0);
                let rx = x + w - dpw - rpw - s(6.0);
                draw_box(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    rx,
                    y,
                    rpw,
                    s(20.0),
                    pal.card2,
                    bg_a,
                    pal.line2,
                    s(6.0),
                );
                self.txt(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    rlbl,
                    11.0 * k,
                    true,
                    pal.text,
                    rx,
                    y,
                    rpw,
                    s(20.0),
                    TextAlign::Center,
                );
                if draw {
                    hits.push(HitZone::new(rx, y, rpw, s(20.0), "reset_pos", ""));
                }
                rw_esc += rpw + s(6.0);
            }
            self.txt(
                pixmap.as_deref_mut(),
                sx,
                sy,
                head,
                13.0 * k,
                true,
                pal.text,
                x,
                y,
                (w - rw_esc).max(0.0),
                s(20.0),
                TextAlign::Left,
            );
        } else if snap.picker && snap.locked {
            let l_lbl = t_or(lang, "ov_locked_short");
            let lw = self.tw(l_lbl, 11.0 * k, false) + s(8.0);
            self.txt(
                pixmap.as_deref_mut(),
                sx,
                sy,
                head,
                13.0 * k,
                true,
                pal.text,
                x,
                y,
                (w - lw).max(0.0),
                s(20.0),
                TextAlign::Left,
            );
            self.txt(
                pixmap.as_deref_mut(),
                sx,
                sy,
                l_lbl,
                11.0 * k,
                false,
                pal.dim,
                x,
                y,
                w,
                s(20.0),
                TextAlign::Right,
            );
        } else {
            let mut right_used = self.lock_pill(
                pixmap.as_deref_mut(),
                sx,
                sy,
                bg_a,
                k,
                x,
                w,
                y,
                &pal,
                lang,
                draw,
                hits,
            );
            let has_cm = has_cargo_map_plan(&snap.data);
            if has_cm && !snap.picker {
                let glbl = t_or(lang, "ov_grid_btn3");
                let bw = self.tw(glbl, 11.0 * k, true) + s(14.0);
                right_used += bw + s(6.0);
                let gx = x + w - right_used;
                draw_box(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    gx,
                    y,
                    bw,
                    s(20.0),
                    pal.card2,
                    bg_a,
                    pal.line2,
                    s(6.0),
                );
                self.txt(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    glbl,
                    11.0 * k,
                    true,
                    if want_grid { pal.accent } else { pal.text },
                    gx,
                    y,
                    bw,
                    s(20.0),
                    TextAlign::Center,
                );
                if draw {
                    hits.push(HitZone::new(gx, y, bw, s(20.0), "grid_toggle", ""));
                }
            }
            if snap.zone == "custom" {
                let rlbl = t_or(lang, "ov_pos_reset");
                let rpw = self.tw(rlbl, 11.0 * k, true) + s(14.0);
                right_used += rpw + s(6.0);
                let rx = x + w - right_used;
                draw_box(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    rx,
                    y,
                    rpw,
                    s(20.0),
                    pal.card2,
                    bg_a,
                    pal.line2,
                    s(6.0),
                );
                self.txt(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    rlbl,
                    11.0 * k,
                    true,
                    pal.text,
                    rx,
                    y,
                    rpw,
                    s(20.0),
                    TextAlign::Center,
                );
                if draw {
                    hits.push(HitZone::new(rx, y, rpw, s(20.0), "reset_pos", ""));
                }
            }
            self.txt(
                pixmap.as_deref_mut(),
                sx,
                sy,
                head,
                13.0 * k,
                true,
                pal.text,
                x,
                y,
                (w - right_used - s(8.0)).max(0.0),
                s(20.0),
                TextAlign::Left,
            );
        }
        y += s(28.0);

        if let Some(note) = snap.note.as_deref().filter(|n| !n.is_empty()) {
            self.txt(
                pixmap.as_deref_mut(),
                sx,
                sy,
                note,
                12.0 * k,
                false,
                pal.muted,
                x,
                y,
                w,
                s(18.0),
                TextAlign::Left,
            );
            y += s(22.0);
        }

        // ---- Pre-Flight / Piracy Safety Chips & Moon Environment on Foot (max 4)
        if let Some(t) = snap.tel.as_ref().filter(|_| !snap.picker) {
            let mut chips: Vec<(String, (u8, u8, u8))> = Vec::new();
            if t.in_ship {
                if t.doors_locked == Some(false) && !t.armistice {
                    chips.push((t_or(lang, "ov_unlocked").to_string(), pal.bad));
                }
                if t.landed == Some(true) && t.engines_on == Some(true) {
                    chips.push((t_or(lang, "ov_eng_on").to_string(), pal.accent));
                }
                if t.cruise == Some(true) && t.radar_alt_m.unwrap_or(9999.0) < 1500.0 {
                    chips.push((t_or(lang, "ov_cruise").to_string(), pal.accent));
                }
                if t.vtol == Some(true) {
                    chips.push((t_or(lang, "ov_vtol").to_string(), pal.info));
                }
                if t.prox_warn {
                    chips.push((t_or(lang, "ov_prox").to_string(), pal.bad));
                }
            } else {
                if let Some(o2) = t.o2_pct.filter(|&v| v < 85) {
                    chips.push((format!("O2 {o2}%"), if o2 < 35 { pal.bad } else { pal.text }));
                }
                if let Some(tmp) = t.ext_temp.filter(|&v| v > -265 && v.abs() > 55) {
                    chips.push((format!("{tmp} °C"), pal.accent));
                }
                if let Some(g) = t
                    .grav
                    .filter(|&v| v.is_finite() && v > 0.05 && !(0.75..=1.25).contains(&v))
                {
                    chips.push((format!("{g:.2}G"), pal.muted));
                }
                if t.breathable == Some(false) {
                    chips.push(("NO O2".to_string(), pal.accent));
                }
                if let Some(rad) = t.rad_rate.filter(|&v| v.is_finite() && v > 0.5) {
                    chips.push((format!("RAD {rad:.1}"), pal.bad));
                }
            }
            if !chips.is_empty() {
                let mut cx = x;
                for (lbl, fg_c) in chips.iter().take(4) {
                    let cwp = self.tw(lbl, 11.0 * k, true) + s(14.0);
                    if cx + cwp > x + w {
                        break;
                    }
                    self.pill(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        bg_a,
                        k,
                        cx,
                        y,
                        lbl,
                        pal.card2,
                        pal.line2,
                        *fg_c,
                        20.0,
                    );
                    cx += cwp + s(5.0);
                }
                y += s(26.0);
            }
        }

        // ---- Auto 3D SCU Cargo Grid Load Plan
        if want_grid && !snap.picker {
            if let Some(cm) = snap.data.get("cargoMap").and_then(Value::as_object) {
                y = self.draw_cargo_grid_block(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    bg_a,
                    k,
                    &pal,
                    snap,
                    auto_load,
                    cm,
                    x,
                    y,
                    w,
                    hits,
                );
                return y + s(10.0);
            }
        }

        // ---- In-Ship Status Bar ABOVE route (SHD · WPN/MOD · QT · H2)
        let mut ship_bar_shown = false;
        if let Some(t) = snap
            .tel
            .as_ref()
            .filter(|t| t.in_ship && snap.ship_bar && !snap.picker)
        {
            struct ShipBarCell<'a> {
                lbl: &'a str,
                val: String,
                col: (u8, u8, u8),
                pct: Option<f32>,
            }
            let mut sb_cells: Vec<ShipBarCell<'_>> = Vec::new();
            if t.shield_pct.is_some() || t.shields_on.is_some() {
                let shd_s = if t.shields_on == Some(false) {
                    t_or(lang, "ov_off_s").to_string()
                } else if let Some(sp) = t.shield_pct {
                    format!("{sp}%")
                } else {
                    t_or(lang, "ov_on_s").to_string()
                };
                let shd_c = if t.shields_on == Some(false) {
                    pal.dim
                } else if t.shield_pct.is_some_and(|p| p < 30) {
                    pal.bad
                } else if t.shield_pct.is_some_and(|p| p < 65) {
                    pal.accent
                } else {
                    pal.good
                };
                sb_cells.push(ShipBarCell {
                    lbl: "SHD",
                    val: shd_s,
                    col: shd_c,
                    pct: if t.shields_on == Some(false) {
                        None
                    } else {
                        t.shield_pct.map(|p| (p as f32 / 100.0).clamp(0.0, 1.0))
                    },
                });
            }
            if let Some(w_on) = t.weapons_on {
                let w_s = if w_on {
                    if !t.master_mode.is_empty() {
                        t.master_mode.clone()
                    } else {
                        t_or(lang, "ov_on_s").to_string()
                    }
                } else {
                    t_or(lang, "ov_off_s").to_string()
                };
                sb_cells.push(ShipBarCell {
                    lbl: "WPN",
                    val: w_s,
                    col: if w_on { pal.accent } else { pal.dim },
                    pct: None,
                });
            } else if !t.master_mode.is_empty() {
                sb_cells.push(ShipBarCell {
                    lbl: "MOD",
                    val: t.master_mode.clone(),
                    col: if t.master_mode == "SCM" {
                        pal.accent
                    } else {
                        pal.text
                    },
                    pct: None,
                });
            } else if t.decoy.is_some() || t.noise.is_some() {
                sb_cells.push(ShipBarCell {
                    lbl: "CM",
                    val: format!("{}/{}", t.decoy.unwrap_or(0), t.noise.unwrap_or(0)),
                    col: pal.text,
                    pct: None,
                });
            }
            if let Some(qp) = t.qt_pct {
                sb_cells.push(ShipBarCell {
                    lbl: "QT",
                    val: format!("{qp}%"),
                    col: if qp < 18 { pal.bad } else { pal.accent },
                    pct: Some(qp as f32 / 100.0),
                });
            }
            if let Some(hp) = t.h2_pct {
                sb_cells.push(ShipBarCell {
                    lbl: "H2",
                    val: format!("{hp}%"),
                    col: if hp < 20 { pal.bad } else { pal.info },
                    pct: Some(hp as f32 / 100.0),
                });
            }
            if !sb_cells.is_empty() {
                let sb_h = s(32.0);
                let gap_c = s(6.0);
                let n_cells = sb_cells.len();
                for (ci, cell) in sb_cells.iter().enumerate() {
                    let (cx_s, cw_r) = ship_bar_cell_span(x, w, gap_c, ci, n_cells);
                    draw_box(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        cx_s,
                        y,
                        cw_r,
                        sb_h,
                        pal.card,
                        bg_a,
                        pal.line,
                        s(8.0),
                    );
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        cell.lbl,
                        11.0 * k,
                        false,
                        pal.dim,
                        cx_s + s(8.0),
                        y + s(4.0),
                        s(32.0),
                        s(16.0),
                        TextAlign::Left,
                    );
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        &cell.val,
                        11.0 * k,
                        true,
                        cell.col,
                        cx_s + s(36.0),
                        y + s(4.0),
                        (cw_r - s(44.0)).max(s(16.0)),
                        s(16.0),
                        TextAlign::Right,
                    );
                    if let (Some(pct), Some(pm)) = (cell.pct, pixmap.as_deref_mut()) {
                        let pct_c = if pct.is_finite() {
                            pct.clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let bx_t = cx_s + s(8.0) + sx;
                        let by_t = y + s(24.0) + sy;
                        let bw_t = (cw_r - s(16.0)).max(2.0);
                        let bh_t = s(3.0).max(2.0);
                        if let Some(tr) = build_rounded_rect_path(bx_t, by_t, bw_t, bh_t, s(1.5)) {
                            let tb = paint_rgb(pal.track, bg_a.saturating_add(20));
                            pm.fill_path(&tr, &tb, FillRule::Winding, Transform::identity(), None);
                        }
                        if pct_c > 0.005 {
                            let fw = (bw_t * pct_c).round().max(s(3.0));
                            if let Some(fp) = build_rounded_rect_path(bx_t, by_t, fw, bh_t, s(1.5)) {
                                let fb = paint_rgb(cell.col, CRISP_ALPHA);
                                pm.fill_path(&fp, &fb, FillRule::Winding, Transform::identity(), None);
                            }
                        }
                    }
                }
                y += sb_h + s(8.0);
                ship_bar_shown = true;
            }
        }

        // ---- Route Picker (up to 6 pinned routes + Back button)
        if snap.picker {
            let pins = snap.data.get("pins").and_then(Value::as_array);
            if pins.is_none_or(Vec::is_empty) {
                let msg = t_or(lang, "ov_nopins");
                let line_h = s(16.0);
                let raw_h = self.measure_wrapped_height(msg, 12.0 * k, false, w, line_h);
                let msg_h = (raw_h.ceil() + s(2.0)).clamp(s(20.0), s(72.0));
                self.txt_wrapped(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    msg,
                    12.0 * k,
                    false,
                    pal.muted,
                    x,
                    y,
                    w,
                    msg_h,
                    line_h,
                );
                y += msg_h + s(8.0);
            } else if let Some(pins) = pins {
                let total_pins = pins.len().min(6);
                let sel = snap.picker_sel.min(total_pins.saturating_sub(1));
                let avail_h = (max_h_eff - y - s(44.0)).max(0.0);
                let max_vis = ((avail_h / s(58.0).max(1.0)).floor() as usize).clamp(1, 6);
                let vis_cnt = total_pins.min(max_vis);
                let win_start = if sel + 1 > vis_cnt {
                    (sel + 1 - vis_cnt).min(total_pins.saturating_sub(vis_cnt))
                } else {
                    0
                };
                let win_end = (win_start + vis_cnt).min(total_pins);
                for (i, pn) in pins.iter().enumerate().take(win_end).skip(win_start) {
                    let pid = json_str(pn.get("id"));
                    let pt_raw = json_str(pn.get("title"));
                    let pt = if pt_raw.is_empty() { "?" } else { pt_raw }
                        .replace(['➜', '→'], "›");
                    let pr = json_f64(pn.get("profit"));
                    let sh = json_str(pn.get("ship")).trim();
                    let sc = pn
                        .get("stops")
                        .and_then(Value::as_array)
                        .map(Vec::len)
                        .unwrap_or(0);
                    let rh = s(50.0);
                    draw_box(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        x,
                        y,
                        w,
                        rh,
                        pal.card,
                        bg_a,
                        if i == sel { pal.accent } else { pal.line },
                        s(10.0),
                    );
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        &pt,
                        12.0 * k,
                        true,
                        pal.text,
                        x + s(12.0),
                        y + s(6.0),
                        w - s(24.0),
                        s(18.0),
                        TextAlign::Left,
                    );
                    let sub = format_picker_subtitle(sh, sc, pr, lang);
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        &sub,
                        11.0 * k,
                        false,
                        pal.muted,
                        x + s(12.0),
                        y + s(26.0),
                        w - s(24.0),
                        s(18.0),
                        TextAlign::Left,
                    );
                    if draw {
                        hits.push(HitZone::new(x, y, w, rh, "pick", pid));
                    }
                    y += s(58.0);
                }
            }
            self.btn(
                pixmap.as_deref_mut(),
                sx,
                sy,
                bg_a,
                k,
                &pal,
                x,
                y,
                w,
                s(32.0),
                t_or(lang, "ov_back"),
                false,
                "picker",
                "",
                draw,
                hits,
            );
            return y + s(44.0);
        }

        // ---- 2-Step Live Progress Timeline
        let loc_cur = snap.tel.as_ref().map(|t| t.loc.trim()).unwrap_or("");
        let route_dest = nav_stop
            .map(|st| json_str(st.get("name")).trim())
            .unwrap_or("");
        let qt_dest = snap.tel.as_ref().map(|t| t.qt_dest.trim()).unwrap_or("");
        let nav_leaf: &str = if let Some(dn) = nav.as_ref().map(|n| n.dst_name.as_str()).filter(|s| !s.is_empty()) {
            dn
        } else if !qt_dest.is_empty() {
            qt_dest
        } else if !route_dest.is_empty() {
            route_dest
        } else {
            &c_leaf
        };
        let dist_m = match nav.as_ref() {
            Some(n) => n.show_dist,
            None => snap.tel.as_ref().and_then(|t| t.qt_dist_m),
        }
        .filter(|d| d.is_finite() && *d > 0.0);
        let at_dest = nav
            .as_ref()
            .map(|n| n.at_final)
            .unwrap_or_else(|| !nav_leaf.is_empty() && norm_loc_match(loc_cur, nav_leaf));
        let near_dest = nav.as_ref().map(|n| n.near_final).unwrap_or(at_dest);

        if let (Some(t), Some(n)) = (snap.tel.as_ref(), nav.as_ref()) {
            let show_timeline = matches!(ph, "atmo" | "orbit" | "qt")
                || (ph == "ground"
                    && (n.cross_sys || !n.step1.is_empty() || !n.step2.is_empty()));
            if show_timeline {
                let is_qt = ph == "qt";
                let is_flying = matches!(ph, "atmo" | "orbit" | "qt");
                let has_cm_avail = has_cargo_map_plan(&snap.data);
                let cur_node_s = if !n.cur_node.trim().is_empty() {
                    n.cur_node.trim()
                } else if !loc_cur.is_empty() {
                    loc_cur
                } else if !n.cur_sys.trim().is_empty() {
                    n.cur_sys.trim()
                } else if !t.ship.trim().is_empty() {
                    t.ship.trim()
                } else {
                    "Star Citizen"
                };
                let step1_s = n.step1.trim();
                let mut step2_s = n.step2.trim().to_string();
                if is_flying && near_dest && has_cm_avail && step2_s.is_empty() {
                    step2_s = t_or(lang, "ov_act_grid_hint").to_string();
                }
                let tip_line = if is_flying { n.tip.as_str() } else { "" };
                let prog = if !step1_s.is_empty() && !at_dest {
                    n.progress
                } else {
                    0.0
                };
                let in_transit = !step1_s.is_empty() && !at_dest && prog > 0.06;

                let cur_meta_s = if !at_dest
                    && !n.cur_sys.is_empty()
                    && !cur_node_s
                        .to_lowercase()
                        .contains(&n.cur_sys.to_lowercase())
                {
                    n.cur_sys.as_str()
                } else {
                    ""
                };

                let mut transit_parts: Vec<String> = Vec::new();
                if in_transit || is_qt || is_flying {
                    if is_qt {
                        if t.qt_state == "aligning" {
                            let sp_f = if t.qt_spool.is_finite() {
                                t.qt_spool.clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            transit_parts.push(format!("Spooling {}%", (sp_f * 100.0).round() as i32));
                        }
                        if let Some(dm) = dist_m.filter(|&v| v.is_finite() && v > 0.0) {
                            transit_parts.push(fmt_dist(dm));
                        }
                    } else if is_flying {
                        if let Some(sp) = t.speed_ms.filter(|&v| v.is_finite() && v > 1.0) {
                            transit_parts.push(fmt_speed(sp, unit));
                        }
                        if dist_m.is_none() && (t.alt_m.is_some() || t.radar_alt_m.is_some()) {
                            let av = match (t.radar_alt_m, t.alt_m) {
                                (Some(r), _) if r.is_finite() && r < 2500.0 => r,
                                (_, Some(a)) if a.is_finite() => a,
                                (Some(r), _) if r.is_finite() => r,
                                _ => f32::INFINITY,
                            };
                            if av < 35_000.0 {
                                let alt_fmt = fmt_alt(av);
                                transit_parts.push(tf(lang, "ov_alt_short", &[&alt_fmt]));
                            }
                        }
                    }
                    if is_flying && !ship_bar_shown {
                        if let Some(qp) = t.qt_pct {
                            transit_parts.push(format!("QT {qp}%"));
                        }
                    }
                }
                let transit_s = transit_parts.join(" · ");

                let gap01 = if !step1_s.is_empty() { s(26.0) } else { 0.0 };
                let y0 = y + s(9.0);
                let y1 = y0 + s(20.0) + gap01;
                let y2 = if !step1_s.is_empty() {
                    y1 + s(30.0)
                } else {
                    y0 + s(30.0)
                };
                let mut cur_bottom = y0 + s(20.0);
                if !step1_s.is_empty() {
                    cur_bottom = y1 + s(20.0);
                }
                if !step2_s.is_empty() {
                    cur_bottom = y2 + s(20.0);
                }
                let row_tip_h = if !tip_line.is_empty() { s(20.0) } else { 0.0 };
                let row_bar_h = if is_qt { s(12.0) } else { 0.0 };
                let card_h = (cur_bottom - y) + row_tip_h + row_bar_h + s(10.0);
                draw_box(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    x,
                    y,
                    w,
                    card_h,
                    pal.card,
                    bg_a,
                    pal.line2,
                    s(10.0),
                );

                let tx_dot = x + s(16.0);
                let s_x = x + s(30.0);
                let y0c = y0 + s(10.0);
                let y1c = y1 + s(10.0);
                let y2c = y2 + s(10.0);

                if let Some(pm) = pixmap.as_deref_mut() {
                    let dash_dim_paint = paint_rgb(pal.dim, 155);
                    let dash_dim_stroke = Stroke {
                        width: 1.6 * k,
                        dash: StrokeDash::new(vec![3.5 * k, 3.0 * k], 0.0),
                        line_cap: LineCap::Butt,
                        ..Stroke::default()
                    };
                    let dash_ok_paint = paint_rgb(pal.good, CRISP_ALPHA);
                    let dash_ok_stroke = Stroke {
                        width: 1.7 * k,
                        dash: StrokeDash::new(vec![3.5 * k, 2.5 * k], 0.0),
                        line_cap: LineCap::Butt,
                        ..Stroke::default()
                    };
                    let b_card = paint_rgb(pal.card, bg_a);
                    let b_halo = paint_rgb(pal.good, 52);
                    let b_good = paint_rgb(pal.good, CRISP_ALPHA);

                    let dline = |pm: &mut Pixmap, x1: f32, y1: f32, x2: f32, y2: f32, p: &Paint, st: &Stroke| {
                        if let Some(path) = build_polyline_path(&[(x1 + sx, y1 + sy), (x2 + sx, y2 + sy)]) {
                            pm.stroke_path(&path, p, st, Transform::identity(), None);
                        }
                    };
                    let dcirc = |pm: &mut Pixmap, cx: f32, cy: f32, r: f32, fill: &Paint, stroke: Option<(&Paint, f32)>| {
                        if let Some(cp) = build_circle_path(cx + sx, cy + sy, r) {
                            pm.fill_path(&cp, fill, FillRule::Winding, Transform::identity(), None);
                            if let Some((sp, sw)) = stroke {
                                let st = Stroke { width: sw, ..Stroke::default() };
                                pm.stroke_path(&cp, sp, &st, Transform::identity(), None);
                            }
                        }
                    };

                    if !step1_s.is_empty() {
                        if in_transit {
                            let norm_p = if prog.is_finite() {
                                ((prog - 0.06) / 0.88).clamp(0.0, 1.0) as f32
                            } else {
                                0.0
                            };
                            let y_dot = y0c + s(12.0) + (y1c - y0c - s(24.0)) * norm_p;
                            if y_dot - s(6.0) > y0c + s(5.0) {
                                dline(pm, tx_dot, y0c + s(5.0), tx_dot, y_dot - s(6.0), &dash_ok_paint, &dash_ok_stroke);
                            }
                            if y1c - s(6.0) > y_dot + s(6.0) {
                                dline(pm, tx_dot, y_dot + s(6.0), tx_dot, y1c - s(6.0), &dash_dim_paint, &dash_dim_stroke);
                            }
                            let p_anc = paint_rgb(pal.good, 140);
                            dcirc(pm, tx_dot, y0c, 3.0 * k, &b_card, Some((&p_anc, 1.4 * k)));
                            dcirc(pm, tx_dot, y_dot, 6.6 * k, &b_halo, None);
                            dcirc(pm, tx_dot, y_dot, 4.1 * k, &b_good, None);
                        } else {
                            dline(pm, tx_dot, y0c + s(6.5), tx_dot, y1c - s(6.0), &dash_dim_paint, &dash_dim_stroke);
                            dcirc(pm, tx_dot, y0c, 6.6 * k, &b_halo, None);
                            dcirc(pm, tx_dot, y0c, 4.1 * k, &b_good, None);
                        }
                        if !step2_s.is_empty() {
                            dline(pm, tx_dot, y1c + s(6.0), tx_dot, y2c - s(5.0), &dash_dim_paint, &dash_dim_stroke);
                        }
                        // Node 1 hollow diamond (Amber / Green, never a white dot)
                        let dr = 4.3 * k;
                        let dia = [
                            (tx_dot + sx, y1c - dr + sy),
                            (tx_dot + dr + sx, y1c + sy),
                            (tx_dot + sx, y1c + dr + sy),
                            (tx_dot - dr + sx, y1c + sy),
                        ];
                        if let Some(dp) = build_polygon_path(&dia) {
                            let p_m1 = paint_rgb(if near_dest { pal.good } else { pal.accent }, CRISP_ALPHA);
                            let st_m1 = Stroke { width: 1.6 * k, ..Stroke::default() };
                            pm.fill_path(&dp, &b_card, FillRule::Winding, Transform::identity(), None);
                            pm.stroke_path(&dp, &p_m1, &st_m1, Transform::identity(), None);
                        }
                    } else {
                        if !step2_s.is_empty() {
                            dline(
                                pm,
                                tx_dot,
                                y0c + s(6.5),
                                tx_dot,
                                y2c - s(5.0),
                                &dash_dim_paint,
                                &dash_dim_stroke,
                            );
                        }
                        dcirc(pm, tx_dot, y0c, 6.6 * k, &b_halo, None);
                        dcirc(pm, tx_dot, y0c, 4.1 * k, &b_good, None);
                    }

                    if !step2_s.is_empty() {
                        let p_m2 = paint_rgb(pal.dim, CRISP_ALPHA);
                        dcirc(pm, tx_dot, y2c, 3.1 * k, &b_card, Some((&p_m2, 1.4 * k)));
                    }
                }

                // Row 0: Current location
                let mut r0_w = 0.0_f32;
                if at_dest {
                    let ht_s = t_or(lang, "ov_nav_here_tag");
                    let hw = self.tw(ht_s, 11.0 * k, true) + s(14.0);
                    self.pill(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        bg_a,
                        k,
                        x + w - s(10.0) - hw,
                        y0,
                        ht_s,
                        pal.card2,
                        pal.line2,
                        pal.good,
                        20.0,
                    );
                    r0_w = hw + s(8.0);
                } else if !cur_meta_s.is_empty() {
                    r0_w = self.tw(cur_meta_s, 11.0 * k, false) + s(10.0);
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        cur_meta_s,
                        11.0 * k,
                        false,
                        pal.dim,
                        x + s(10.0),
                        y0,
                        w - s(20.0),
                        s(20.0),
                        TextAlign::Right,
                    );
                }
                self.txt(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    cur_node_s,
                    if in_transit { 12.0 * k } else { 13.0 * k },
                    true,
                    if in_transit { pal.muted } else { pal.text },
                    s_x,
                    y0,
                    (w - (s_x - x) - r0_w - s(10.0)).max(s(40.0)),
                    s(20.0),
                    TextAlign::Left,
                );

                // Transit subline next to dashed segment
                if !step1_s.is_empty() && !transit_s.is_empty() {
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        &transit_s,
                        11.0 * k,
                        false,
                        if in_transit { pal.good } else { pal.dim },
                        s_x,
                        y0 + s(23.0),
                        w - (s_x - x) - s(10.0),
                        s(18.0),
                        TextAlign::Left,
                    );
                }

                // Row 1: Next waypoint
                if !step1_s.is_empty() {
                    let bm = n.badge_mode.as_str();
                    let lead_w = match bm {
                        "qt" => {
                            self.pill(
                                pixmap.as_deref_mut(),
                                sx,
                                sy,
                                bg_a,
                                k,
                                s_x,
                                y1,
                                "QT",
                                pal.card2,
                                pal.line2,
                                pal.accent,
                                20.0,
                            ) + s(7.0)
                        }
                        "near" => {
                            self.pill(
                                pixmap.as_deref_mut(),
                                sx,
                                sy,
                                bg_a,
                                k,
                                s_x,
                                y1,
                                t_or(lang, "ov_near_dest"),
                                pal.card2,
                                pal.line2,
                                pal.good,
                                20.0,
                            ) + s(7.0)
                        }
                        "jump" => {
                            self.pill(
                                pixmap.as_deref_mut(),
                                sx,
                                sy,
                                bg_a,
                                k,
                                s_x,
                                y1,
                                t_or(lang, "ov_nav_jump"),
                                pal.card2,
                                pal.line2,
                                pal.accent,
                                20.0,
                            ) + s(7.0)
                        }
                        _ => 0.0,
                    };

                    let mut right_c = pal.accent;
                    let right_s = if is_qt {
                        if let Some(eta) = t.qt_eta.filter(|v| v.is_finite()) {
                            fmt_eta(eta)
                        } else {
                            let cal_f = if t.qt_calib.is_finite() {
                                t.qt_calib.clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            format!("{}%", (cal_f * 100.0).round() as i32)
                        }
                    } else if let Some(dm) = dist_m.filter(|&v| v.is_finite() && v > 0.0) {
                        right_c = if near_dest { pal.good } else { pal.accent };
                        fmt_dist(dm)
                    } else if bm == "atmo" {
                        t_or(lang, "ov_nav_climb").to_string()
                    } else if at_dest {
                        right_c = pal.dim;
                        t_or(lang, "ov_nav_then").to_string()
                    } else {
                        t_or(lang, "ov_nav_go").to_string()
                    };

                    let mut r1_x = x + w - s(10.0);
                    if !right_s.is_empty() {
                        let rw_t = self.tw(&right_s, 12.0 * k, true);
                        self.txt(
                            pixmap.as_deref_mut(),
                            sx,
                            sy,
                            &right_s,
                            12.0 * k,
                            true,
                            right_c,
                            x + s(10.0),
                            y1,
                            w - s(20.0),
                            s(20.0),
                            TextAlign::Right,
                        );
                        r1_x -= rw_t + s(6.0);
                    }
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        step1_s,
                        13.0 * k,
                        true,
                        pal.text,
                        s_x + lead_w,
                        y1,
                        (r1_x - (s_x + lead_w)).max(s(40.0)),
                        s(20.0),
                        TextAlign::Left,
                    );
                }

                // Row 2: After next waypoint + Tip + QT Bar
                let cy_n = cur_bottom + s(4.0);
                if !step2_s.is_empty() {
                    let end_lbl = t_or(
                        lang,
                        if n.step2_is_final {
                            "ov_nav_goal"
                        } else {
                            "ov_nav_then"
                        },
                    );
                    let tw_end = self.tw(end_lbl, 11.0 * k, false) + s(10.0);
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        &step2_s,
                        12.0 * k,
                        false,
                        pal.muted,
                        s_x,
                        y2,
                        (w - (s_x - x) - tw_end - s(10.0)).max(s(40.0)),
                        s(20.0),
                        TextAlign::Left,
                    );
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        end_lbl,
                        11.0 * k,
                        false,
                        pal.dim,
                        x + s(10.0),
                        y2,
                        w - s(20.0),
                        s(20.0),
                        TextAlign::Right,
                    );
                }
                if !tip_line.is_empty() {
                    let tip_s = format!("· {tip_line}");
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        &tip_s,
                        11.0 * k,
                        false,
                        pal.dim,
                        s_x,
                        cy_n,
                        w - (s_x - x) - s(10.0),
                        s(17.0),
                        TextAlign::Left,
                    );
                }
                if is_qt {
                    let bar_y = y + card_h - s(10.0);
                    let qbar_p = if t.qt_state == "aligning" {
                        t.qt_spool
                    } else {
                        prog as f32
                    };
                    draw_bar(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        bg_a,
                        k,
                        x + s(12.0),
                        bar_y,
                        w - s(24.0),
                        qbar_p,
                        pal.track,
                        if t.qt_state == "aligning" {
                            pal.accent
                        } else {
                            pal.good
                        },
                    );
                }
                y += card_h + s(8.0);
            }
        }

        // ---- Live Tracked SC Contract Card (always visible in ALL phases!)
        if let Some(c) = c_live.filter(|c| !c.title.is_empty()) {
            let obj_s = if !c.obj.trim().is_empty() {
                c.obj.trim()
            } else {
                c.giver.trim()
            };
            let extra_obj = c
                .objs
                .iter()
                .map(|o| o.trim())
                .find(|o| !o.is_empty() && *o != obj_s)
                .unwrap_or("");
            let obj_h = if !obj_s.is_empty() {
                let raw_h = self.measure_wrapped_height(
                    obj_s,
                    11.0 * k,
                    false,
                    (w - s(20.0)).max(s(80.0)),
                    s(15.0),
                );
                (raw_h.ceil() + s(2.0)).clamp(s(18.0), s(38.0))
            } else {
                0.0
            };
            let extra_h = if !extra_obj.is_empty() { s(18.0) } else { 0.0 };
            let c_at = !c_leaf.is_empty()
                && (norm_loc_match(loc_cur, &c_leaf)
                    || (dist_m.is_some_and(|d| d <= 2000.0) && norm_loc_match(nav_leaf, &c_leaf)));
            let c_near = c_at || (near_dest && !c_leaf.is_empty() && norm_loc_match(nav_leaf, &c_leaf));
            let c_hint = if (c_at
                || c_near
                || (ph == "ground" && snap.tel.as_ref().is_some_and(|t| t.doors_open == Some(true))))
                && !c_act.is_empty()
            {
                t_or(
                    lang,
                    if c_act == "deliver" {
                        "ov_act_deliver"
                    } else {
                        "ov_act_load"
                    },
                )
            } else {
                ""
            };
            let hint_h = if !c_hint.is_empty() { s(20.0) } else { 0.0 };
            let cr_h = s(34.0) + obj_h + extra_h + hint_h + s(6.0);
            draw_box(
                pixmap.as_deref_mut(),
                sx,
                sy,
                x,
                y,
                w,
                cr_h,
                pal.card,
                bg_a,
                if c_at { pal.good } else { pal.line },
                s(10.0),
            );
            let prog_s = if c.total > 0 {
                format!("{}/{}", c.done, c.total)
            } else {
                "SC".to_string()
            };
            let pw = self.pill(
                pixmap.as_deref_mut(),
                sx,
                sy,
                bg_a,
                k,
                x + s(10.0),
                y + s(7.0),
                &prog_s,
                pal.good_bg,
                pal.good_bd,
                pal.good,
                20.0,
            );
            let cd_s = fmt_cd(c.ends_ms);
            let cd_w = if !cd_s.is_empty() {
                self.tw(&cd_s, 11.0 * k, true) + s(10.0)
            } else {
                0.0
            };
            self.txt(
                pixmap.as_deref_mut(),
                sx,
                sy,
                &c.title,
                12.0 * k,
                true,
                pal.text,
                x + s(10.0) + pw + s(8.0),
                y + s(7.0),
                (w - pw - cd_w - s(28.0)).max(s(40.0)),
                s(20.0),
                TextAlign::Left,
            );
            if !cd_s.is_empty() {
                self.txt(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    &cd_s,
                    11.0 * k,
                    true,
                    pal.accent,
                    x + s(10.0),
                    y + s(7.0),
                    w - s(20.0),
                    s(20.0),
                    TextAlign::Right,
                );
            }
            let mut cy_c = y + s(31.0);
            if !obj_s.is_empty() {
                self.txt_wrapped(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    obj_s,
                    11.0 * k,
                    false,
                    pal.muted,
                    x + s(10.0),
                    cy_c,
                    w - s(20.0),
                    obj_h,
                    s(15.0),
                );
            }
            cy_c += obj_h;
            if !extra_obj.is_empty() {
                let extra_line = format!("· {extra_obj}");
                self.txt(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    &extra_line,
                    11.0 * k,
                    false,
                    pal.dim,
                    x + s(10.0),
                    cy_c,
                    w - s(20.0),
                    s(16.0),
                    TextAlign::Left,
                );
                cy_c += extra_h;
            }
            if !c_hint.is_empty() {
                let hint_line = format!("› {c_hint}");
                self.txt(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    &hint_line,
                    11.0 * k,
                    true,
                    pal.good,
                    x + s(10.0),
                    cy_c + s(1.0),
                    w - s(20.0),
                    s(18.0),
                    TextAlign::Left,
                );
            }
            y += cr_h + s(8.0);
        }

        // ---- Active Route Stop Card (Sell then Buy + commodity swatches + wrapped SCU crate chips)
        match stops.filter(|st| !st.is_empty()) {
            None => {
                if c_live.is_none_or(|c| c.title.is_empty())
                    && !(matches!(ph, "atmo" | "orbit" | "qt") && snap.locked)
                {
                    draw_box(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        x,
                        y,
                        w,
                        s(56.0),
                        pal.card,
                        bg_a,
                        pal.line,
                        s(10.0),
                    );
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        t_or(lang, "ov_none"),
                        13.0 * k,
                        true,
                        pal.text,
                        x + s(12.0),
                        y + s(9.0),
                        w - s(24.0),
                        s(20.0),
                        TextAlign::Left,
                    );
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        t_or(lang, "ov_none_sub"),
                        11.0 * k,
                        false,
                        pal.muted,
                        x + s(12.0),
                        y + s(30.0),
                        w - s(24.0),
                        s(18.0),
                        TextAlign::Left,
                    );
                    y += s(64.0);
                }
                if !snap.locked {
                    self.btn(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        bg_a,
                        k,
                        &pal,
                        x,
                        y,
                        w,
                        s(32.0),
                        t_or(lang, "ov_pins"),
                        true,
                        "picker",
                        "",
                        draw,
                        hits,
                    );
                    y += s(40.0);
                }
            }
            Some(stops) => {
                let idx = if matches!(ph, "atmo" | "orbit" | "qt") {
                    nxt_stop_idx
                } else {
                    step
                };
                let stop_val = &stops[idx];
                let cm_obj = snap.data.get("cargoMap").and_then(Value::as_object);
                let cm_seq = cm_obj.and_then(|c| c.get("seq")).and_then(Value::as_array);
                let ship_for_box = {
                    let a_sh = json_str(act.and_then(|a| a.get("ship")));
                    if !a_sh.is_empty() {
                        a_sh
                    } else {
                        let c_sh = json_str(cm_obj.and_then(|c| c.get("ship")));
                        if !c_sh.is_empty() {
                            c_sh
                        } else {
                            snap.tel.as_ref().map(|t| t.ship.as_str()).unwrap_or("")
                        }
                    }
                };
                let max_box_ship =
                    infer_max_box(ship_for_box, json_i32(cm_obj.and_then(|c| c.get("cap")), 0));

                let bx_for_move = |it_name: &str, qty_val: i32| -> String {
                    let k_it = clean_item_name(it_name).to_lowercase();
                    let Some(seq_arr) = cm_seq else {
                        return String::new();
                    };
                    if k_it.is_empty() {
                        return String::new();
                    }
                    let mut fb_bx = String::new();
                    for qn in seq_arr {
                        let Some(qo) = qn.as_object() else { continue };
                        let qbx = json_str(qo.get("bx"));
                        if qbx.is_empty() {
                            continue;
                        }
                        if clean_item_name(json_str(qo.get("item"))).to_lowercase() == k_it {
                            if (json_i32(qo.get("scu"), 0) - qty_val).abs() <= 2 {
                                return qbx.to_string();
                            }
                            if fb_bx.is_empty() {
                                fb_bx = qbx.to_string();
                            }
                        }
                    }
                    fb_bx
                };

                let stop_nm_raw = json_str(stop_val.get("name"));
                let stop_nm = if stop_nm_raw.is_empty() {
                    "?"
                } else {
                    stop_nm_raw
                };
                let here = (idx == step
                    && ph == "ground"
                    && (snap.tel.is_none()
                        || stop_matches_current_loc(snap.tel.as_ref(), loc_cur, stop_val)))
                    || (at_dest
                        && idx == nxt_stop_idx
                        && norm_loc_match(stop_nm, nav_leaf));
                let is_nxt = !here && idx == nxt_stop_idx;

                let raw_moves = collect_moves(stop_val);
                struct MoveRow {
                    sell: bool,
                    item: String,
                    qty: i32,
                    chips: Vec<String>,
                    row_h: f32,
                }
                let mut move_rows: Vec<MoveRow> = Vec::with_capacity(raw_moves.len());
                let mut full_rows_h = 0.0_f32;
                for (sell, raw_item, qty, bx_raw) in raw_moves {
                    let mut clean_it = clean_item_name(&raw_item);
                    if clean_it.is_empty() {
                        clean_it = raw_item.clone();
                    }
                    let mut bx_eff = if !bx_raw.is_empty() {
                        bx_raw
                    } else {
                        extract_inline_crates(&raw_item)
                    };
                    if bx_eff.is_empty() {
                        bx_eff = bx_for_move(&clean_it, qty);
                    }
                    let chips_m = if !bx_eff.is_empty() {
                        parse_crate_chips(&bx_eff, qty)
                    } else if qty > 0 {
                        fallback_crate_chips(qty, max_box_ship)
                    } else {
                        Vec::new()
                    };
                    let mut c_rows = 0usize;
                    if !chips_m.is_empty() {
                        c_rows = 1;
                        let mut cx_m = 0.0_f32;
                        for ch_s in &chips_m {
                            let cw_m = self.tw(ch_s, 11.0 * k, true) + s(12.0);
                            if cx_m > 0.0 && cx_m + cw_m > w - s(78.0) {
                                c_rows += 1;
                                cx_m = cw_m + s(4.0);
                            } else {
                                cx_m += cw_m + s(4.0);
                            }
                        }
                    }
                    let chip_h =
                        (c_rows as f32) * s(20.0) + if c_rows > 0 { s(3.0) } else { 0.0 };
                    let row_h = s(21.0) + chip_h;
                    full_rows_h += row_h;
                    move_rows.push(MoveRow {
                        sell,
                        item: clean_it,
                        qty,
                        chips: chips_m,
                        row_h,
                    });
                }

                // Cap visible commodity rows so Action Buttons & Footer ALWAYS remain inside max_h_eff.
                let after_h = if ph == "ground" && step + 1 < stops.len() {
                    s(20.0)
                } else {
                    0.0
                };
                let buttons_h = if !snap.locked { s(40.0) } else { 0.0 };
                let has_footer_profit = json_f64(act.and_then(|a| a.get("profit"))) > 0.0
                    || snap
                        .tel
                        .as_ref()
                        .and_then(|t| t.session_profit)
                        .is_some_and(|sp| sp != 0 && ph == "ground")
                    || !snap.locked;
                let footer_h = if has_footer_profit { s(22.0) } else { 0.0 };
                let tail_h = s(8.0) + after_h + buttons_h + footer_h + s(8.0);
                let max_card_h = (max_h_eff - y - tail_h).max(s(36.0));
                let full_ch = s(36.0)
                    + full_rows_h
                    + if !move_rows.is_empty() { s(6.0) } else { 0.0 };
                let more_row_h = s(18.0);
                let (visible_count, hidden_count, ch) = if full_ch <= max_card_h
                    || move_rows.is_empty()
                {
                    (move_rows.len(), 0usize, full_ch)
                } else {
                    let row_budget = (max_card_h - s(36.0) - s(6.0) - more_row_h).max(0.0);
                    let mut vis = 0usize;
                    let mut vis_h = 0.0_f32;
                    for mv in &move_rows {
                        if vis + 1 < move_rows.len() && vis_h + mv.row_h <= row_budget {
                            vis_h += mv.row_h;
                            vis += 1;
                        } else {
                            break;
                        }
                    }
                    let hid = move_rows.len().saturating_sub(vis);
                    let trunc_ch = s(36.0) + vis_h + more_row_h + s(6.0);
                    (vis, hid, trunc_ch)
                };
                draw_box(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    x,
                    y,
                    w,
                    ch,
                    pal.card,
                    bg_a,
                    if here || is_nxt { pal.line2 } else { pal.line },
                    s(10.0),
                );
                if let Some(pm) = pixmap.as_deref_mut() {
                    let dot_r = s(7.0) * 0.5;
                    if let Some(cp) =
                        build_circle_path(x + s(12.0) + dot_r + sx, y + s(14.0) + dot_r + sy, dot_r)
                    {
                        let db = paint_rgb(STOP_COLS[idx % STOP_COLS.len()], CRISP_ALPHA);
                        pm.fill_path(&cp, &db, FillRule::Winding, Transform::identity(), None);
                    }
                }
                let tag = if here {
                    t_or(lang, "ov_nav_here_tag")
                } else if near_dest && is_nxt {
                    t_or(lang, "ov_near_dest")
                } else if is_nxt {
                    t_or(lang, "ov_next")
                } else {
                    ""
                };
                let s_auto = auto_load.stop_auto_load(stop_val);
                let mut rx_st = x + w - s(12.0);
                if !tag.is_empty() {
                    let tag_c = if here || (near_dest && is_nxt) {
                        pal.good
                    } else if is_nxt {
                        pal.accent
                    } else {
                        pal.muted
                    };
                    let tw_t = self.tw(tag, 11.0 * k, true);
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        tag,
                        11.0 * k,
                        true,
                        tag_c,
                        x + s(12.0),
                        y + s(8.0),
                        w - s(24.0),
                        s(20.0),
                        TextAlign::Right,
                    );
                    rx_st -= tw_t + s(6.0);
                }
                if s_auto {
                    let al_s = t_or(lang, "ov_autoload");
                    let aw_s = self.tw(al_s, 11.0 * k, true) + s(14.0);
                    if rx_st - aw_s > x + s(90.0) {
                        rx_st -= aw_s;
                        self.pill(
                            pixmap.as_deref_mut(),
                            sx,
                            sy,
                            bg_a,
                            k,
                            rx_st,
                            y + s(8.0),
                            al_s,
                            pal.card2,
                            pal.line2,
                            pal.good,
                            20.0,
                        );
                        rx_st -= s(6.0);
                    }
                }
                self.txt(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    stop_nm,
                    13.0 * k,
                    true,
                    pal.text,
                    x + s(26.0),
                    y + s(8.0),
                    (rx_st - (x + s(26.0))).max(s(40.0)),
                    s(20.0),
                    TextAlign::Left,
                );

                let mut my = y + s(33.0);
                for mv in &move_rows[..visible_count] {
                    let qty_s = format!("{} SCU", fmt_num(f64::from(mv.qty)));
                    let qw = self.tw(&qty_s, 12.0 * k, true) + s(8.0);
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        t_or(lang, if mv.sell { "ov_sell" } else { "ov_buy" }),
                        12.0 * k,
                        true,
                        if mv.sell { pal.good } else { pal.muted },
                        x + s(12.0),
                        my,
                        s(52.0),
                        s(18.0),
                        TextAlign::Left,
                    );
                    if let Some(pm) = pixmap.as_deref_mut() {
                        if let Some(swp) = build_rounded_rect_path(
                            x + s(66.0) + sx,
                            my + s(5.5) + sy,
                            s(7.0),
                            s(7.0),
                            s(2.0),
                        ) {
                            let swb = paint_rgb(commodity_color(&mv.item), CRISP_ALPHA);
                            pm.fill_path(&swp, &swb, FillRule::Winding, Transform::identity(), None);
                        }
                    }
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        &mv.item,
                        12.0 * k,
                        false,
                        pal.text,
                        x + s(78.0),
                        my,
                        (w - s(90.0) - qw).max(s(30.0)),
                        s(18.0),
                        TextAlign::Left,
                    );
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        &qty_s,
                        12.0 * k,
                        true,
                        pal.text,
                        x + s(12.0),
                        my,
                        w - s(24.0),
                        s(18.0),
                        TextAlign::Right,
                    );
                    my += s(21.0);
                    if !mv.chips.is_empty() {
                        let mut cx_c = x + s(66.0);
                        for ch_s in &mv.chips {
                            let cw_c = self.tw(ch_s, 11.0 * k, true) + s(12.0);
                            if cx_c > x + s(66.0) && cx_c + cw_c > x + w - s(12.0) {
                                cx_c = x + s(66.0);
                                my += s(20.0);
                            }
                            draw_box(
                                pixmap.as_deref_mut(),
                                sx,
                                sy,
                                cx_c,
                                my,
                                cw_c,
                                s(17.0),
                                pal.card2,
                                bg_a,
                                pal.line2,
                                s(5.0),
                            );
                            self.txt(
                                pixmap.as_deref_mut(),
                                sx,
                                sy,
                                ch_s,
                                11.0 * k,
                                true,
                                pal.muted,
                                cx_c,
                                my,
                                cw_c,
                                s(17.0),
                                TextAlign::Center,
                            );
                            cx_c += cw_c + s(4.0);
                        }
                        my += s(23.0);
                    }
                }
                if hidden_count > 0 {
                    let more_lbl = match lang {
                        Lang::De => format!("+{hidden_count} weitere"),
                        Lang::En => format!("+{hidden_count} more"),
                        Lang::Fr => format!("+{hidden_count} autres"),
                    };
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        &more_lbl,
                        11.0 * k,
                        false,
                        pal.dim,
                        x + s(12.0),
                        my,
                        w - s(24.0),
                        s(16.0),
                        TextAlign::Left,
                    );
                }
                y += ch + s(8.0);

                if ph == "ground" && step + 1 < stops.len() {
                    let next_nm = json_str(stops[step + 1].get("name"));
                    let after_line = format!(
                        "{} › {}",
                        t_or(lang, "ov_after"),
                        if next_nm.is_empty() { "?" } else { next_nm }
                    );
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        &after_line,
                        11.0 * k,
                        false,
                        pal.muted,
                        x + s(2.0),
                        y - s(2.0),
                        w - s(4.0),
                        s(18.0),
                        TextAlign::Left,
                    );
                    y += s(20.0);
                }

                if !snap.locked {
                    let b1 = ((w - s(16.0)) * 0.27).floor();
                    let b2 = ((w - s(16.0)) * 0.33).floor();
                    let b3 = (w - s(16.0) - b1 - b2).max(s(60.0));
                    let bh = s(32.0);
                    self.btn(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        bg_a,
                        k,
                        &pal,
                        x,
                        y,
                        b1,
                        bh,
                        t_or(lang, "ov_prev"),
                        false,
                        "prev",
                        "",
                        draw,
                        hits,
                    );
                    self.btn(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        bg_a,
                        k,
                        &pal,
                        x + b1 + s(8.0),
                        y,
                        b2,
                        bh,
                        t_or(lang, "ov_replan"),
                        false,
                        "replan",
                        "",
                        draw,
                        hits,
                    );
                    let is_last = step >= stops.len() - 1;
                    self.btn(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        bg_a,
                        k,
                        &pal,
                        x + b1 + b2 + s(16.0),
                        y,
                        b3,
                        bh,
                        t_or(lang, if is_last { "ov_finish" } else { "ov_nextbtn" }),
                        true,
                        if is_last { "stop" } else { "next" },
                        "",
                        draw,
                        hits,
                    );
                    y += s(40.0);
                }
            }
        }

        // ---- Clean Footer
        let mut foot: Vec<String> = Vec::new();
        let profit = json_f64(act.and_then(|a| a.get("profit")));
        if profit > 0.0 {
            foot.push(format!("+{} aUEC", fmt_big(profit)));
        }
        let sess_profit = snap
            .tel
            .as_ref()
            .and_then(|t| t.session_profit)
            .filter(|&sp| sp != 0 && ph == "ground");
        if let Some(sp) = sess_profit {
            let sgn = if sp > 0 { "+" } else { "" };
            foot.push(format!("{} {sgn}{}", t_or(lang, "ov_sess"), fmt_big(sp as f64)));
        }
        if !foot.is_empty() || !snap.locked {
            let hint_r = if snap.locked {
                String::new()
            } else {
                format!("{} ›", t_or(lang, "ov_routes"))
            };
            let hint_w = if !hint_r.is_empty() {
                self.tw(&hint_r, 11.0 * k, false) + s(8.0)
            } else {
                0.0
            };
            if !foot.is_empty() {
                let avail_w = (w - hint_w).max(0.0);
                if profit > 0.0 && sess_profit.is_some_and(|sp| sp < 0) {
                    let p_txt = format!("+{} aUEC", fmt_big(profit));
                    let sep = "  ·  ";
                    let sp = sess_profit.unwrap_or(0);
                    let s_txt = format!("{} {}", t_or(lang, "ov_sess"), fmt_big(sp as f64));
                    let pw_f = self.tw(&p_txt, 11.0 * k, false);
                    let sw_f = self.tw(sep, 11.0 * k, false);
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        &p_txt,
                        11.0 * k,
                        false,
                        pal.good,
                        x,
                        y,
                        avail_w.min(pw_f + s(1.0)),
                        s(18.0),
                        TextAlign::Left,
                    );
                    let rem1 = (avail_w - pw_f).max(0.0);
                    if rem1 > sw_f {
                        self.txt(
                            pixmap.as_deref_mut(),
                            sx,
                            sy,
                            sep,
                            11.0 * k,
                            false,
                            pal.dim,
                            x + pw_f,
                            y,
                            rem1.min(sw_f + s(1.0)),
                            s(18.0),
                            TextAlign::Left,
                        );
                        let rem2 = (avail_w - pw_f - sw_f).max(0.0);
                        if rem2 > s(8.0) {
                            self.txt(
                                pixmap.as_deref_mut(),
                                sx,
                                sy,
                                &s_txt,
                                11.0 * k,
                                false,
                                pal.bad,
                                x + pw_f + sw_f,
                                y,
                                rem2,
                                s(18.0),
                                TextAlign::Left,
                            );
                        }
                    }
                } else {
                    let foot_col = if sess_profit.is_some_and(|sp| sp < 0) {
                        pal.bad
                    } else {
                        pal.good
                    };
                    let foot_s = foot.join("  ·  ");
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        &foot_s,
                        11.0 * k,
                        false,
                        foot_col,
                        x,
                        y,
                        avail_w,
                        s(18.0),
                        TextAlign::Left,
                    );
                }
            }
            if !hint_r.is_empty() {
                self.txt(
                    pixmap,
                    sx,
                    sy,
                    &hint_r,
                    11.0 * k,
                    false,
                    pal.accent,
                    x,
                    y,
                    w,
                    s(18.0),
                    TextAlign::Right,
                );
                if draw {
                    hits.push(HitZone::new(
                        x + (w - hint_w).max(0.0),
                        y - s(2.0),
                        hint_w,
                        s(22.0),
                        "picker",
                        "",
                    ));
                }
            }
            y += s(22.0);
        }

        y + s(8.0)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_cargo_grid_block(
        &mut self,
        mut pixmap: Option<&mut Pixmap>,
        sx: f32,
        sy: f32,
        bg_a: u8,
        k: f32,
        pal: &OverlayPal,
        snap: &OverlaySnapshot,
        auto_load: &AutoLoadCache,
        cm: &Map<String, Value>,
        x: f32,
        mut y: f32,
        w: f32,
        hits: &mut Vec<HitZone>,
    ) -> f32 {
        let draw = pixmap.is_some();
        let lang = snap.lang;
        let s = |v: f32| (v * k).round();
        let eff_locked = snap.eff_locked();

        let seq_all: Vec<&Map<String, Value>> = cm
            .get("seq")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_object).collect())
            .unwrap_or_default();
        let max_stage = seq_all.len();

        let eff_stage = if !snap.grid_stage_manual {
            let act = snap.data.get("active").and_then(Value::as_object);
            let stops_g = act.and_then(|a| a.get("stops")).and_then(Value::as_array);
            let step_g = stops_g
                .filter(|st| !st.is_empty())
                .map(|st| json_usize(act.and_then(|a| a.get("step")), 0).min(st.len() - 1))
                .unwrap_or(0);
            let aid_g = json_str(act.and_then(|a| a.get("id")));
            let t_idx_g = stops_g
                .filter(|st| !st.is_empty())
                .map(|st| {
                    pick_nav_stop_idx(st, step_g, snap.tel.as_ref(), Some(&self.visit_tracker), aid_g)
                })
                .unwrap_or(0);
            let cur_loc_g = snap.tel.as_ref().map(|t| t.loc.trim()).unwrap_or("");
            let phys_at_start = snap
                .tel
                .as_ref()
                .is_some_and(|t| !t.in_ship || t.landed == Some(true));
            let at_start_g = stops_g.and_then(|st| st.first()).is_some_and(|st0| {
                phys_at_start && stop_matches_current_loc(snap.tel.as_ref(), cur_loc_g, st0)
            });
            let has_cargo = snap.tel.is_none() || t_idx_g > 0 || at_start_g;
            if has_cargo {
                max_stage
            } else {
                0
            }
        } else {
            snap.grid_stage.min(max_stage)
        };

        // Header: "{ship} · SCU Load Plan" + optional Auto Load pill + "{loaded} / {cap} SCU" pill
        let ship_n = json_str(cm.get("ship")).trim();
        let head_lbl = if !ship_n.is_empty() {
            format!("{ship_n} · {}", t_or(lang, "ov_grid_head3"))
        } else {
            t_or(lang, "ov_grid_head3").to_string()
        };
        let (loaded_scu, cap_scu, meta_s) = format_cargo_scu_meta(cm, &seq_all, eff_stage);
        let mpw = self.tw(&meta_s, 11.0 * k, true) + s(14.0);
        let al_here = snap.is_auto_load_here(auto_load, Some(&self.visit_tracker));
        let alw = if al_here {
            self.tw(t_or(lang, "ov_autoload"), 10.0 * k, false) + s(12.0)
        } else {
            0.0
        };
        let right_used = mpw + if alw > 0.0 { alw + s(5.0) } else { 0.0 };
        self.txt(
            pixmap.as_deref_mut(),
            sx,
            sy,
            &head_lbl,
            12.0 * k,
            true,
            pal.text,
            x,
            y,
            (w - right_used - s(8.0)).max(0.0),
            s(22.0),
            TextAlign::Left,
        );
        if alw > 0.0 {
            let ax_p = x + w - mpw - alw - s(5.0);
            draw_box(
                pixmap.as_deref_mut(),
                sx,
                sy,
                ax_p,
                y + s(1.0),
                alw,
                s(20.0),
                pal.card2,
                bg_a,
                pal.line2,
                s(6.0),
            );
            self.txt(
                pixmap.as_deref_mut(),
                sx,
                sy,
                t_or(lang, "ov_autoload"),
                10.0 * k,
                false,
                pal.good,
                ax_p,
                y + s(1.0),
                alw,
                s(20.0),
                TextAlign::Center,
            );
        }
        let mx_p = x + w - mpw;
        draw_box(
            pixmap.as_deref_mut(),
            sx,
            sy,
            mx_p,
            y + s(1.0),
            mpw,
            s(20.0),
            pal.card2,
            bg_a,
            pal.line2,
            s(6.0),
        );
        self.txt(
            pixmap.as_deref_mut(),
            sx,
            sy,
            &meta_s,
            11.0 * k,
            true,
            pal.text,
            mx_p,
            y + s(1.0),
            mpw,
            s(20.0),
            TextAlign::Center,
        );
        y += s(24.0);

        // 3 px capacity progress bar
        if let Some(pm) = pixmap.as_deref_mut() {
            let pct = if cap_scu > 0 {
                (loaded_scu as f64 / cap_scu as f64).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            let bh = s(3.0).max(2.0);
            if let Some(tr) = build_rounded_rect_path(x + sx, y + sy, w, bh, s(1.5)) {
                let tb = paint_rgb(pal.track, 220);
                pm.fill_path(&tr, &tb, FillRule::Winding, Transform::identity(), None);
            }
            if pct > 0.01 {
                let fw = (w * pct).max(s(4.0));
                if let Some(fp) = build_rounded_rect_path(x + sx, y + sy, fw, bh, s(1.5)) {
                    let fb = paint_rgb(pal.accent, CRISP_ALPHA);
                    pm.fill_path(&fp, &fb, FillRule::Winding, Transform::identity(), None);
                }
            }
        }
        y += s(8.0);

        // Step-by-step loading stage selector (Empty -> 1. Item -> 2. Item ...)
        if !seq_all.is_empty() {
            let mut sx_st = x;
            if !eff_locked {
                for dlt in [-1_isize, 1_isize] {
                    let bw_st = s(22.0);
                    let bh_st = s(22.0);
                    let next_stg = eff_stage as isize + dlt;
                    let en_b = next_stg >= 0 && next_stg <= max_stage as isize;
                    draw_box(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        sx_st,
                        y,
                        bw_st,
                        bh_st,
                        if en_b { pal.card2 } else { pal.bg },
                        bg_a,
                        if en_b { pal.line2 } else { pal.line },
                        s(6.0),
                    );
                    if let Some(pm) = pixmap.as_deref_mut() {
                        draw_stepper_chevron(
                            pm,
                            sx_st + bw_st * 0.5 + sx,
                            y + bh_st * 0.5 + sy,
                            dlt > 0,
                            if en_b { pal.text } else { pal.dim },
                            k,
                        );
                    }
                    if draw && en_b {
                        hits.push(HitZone::new(
                            sx_st,
                            y,
                            bw_st,
                            bh_st,
                            "grid_stage",
                            next_stg.to_string(),
                        ));
                    }
                    sx_st += s(25.0);
                }
            }

            struct StagePill {
                idx: usize,
                lbl: String,
                col: Option<(u8, u8, u8)>,
                w_px: f32,
            }
            let empty_lbl = t_or(lang, "ov_empty").to_string();
            let empty_w = self.tw(&empty_lbl, 11.0 * k, true) + s(14.0);
            let mut stage_items: Vec<StagePill> = Vec::with_capacity(seq_all.len() + 1);
            stage_items.push(StagePill {
                idx: 0,
                lbl: empty_lbl,
                col: None,
                w_px: empty_w,
            });
            for (si, q) in seq_all.iter().enumerate() {
                let raw_it = json_str(q.get("item"));
                let mut it_n = if raw_it.is_empty() {
                    format!("#{}", si + 1)
                } else {
                    clean_item_name(raw_it)
                };
                if it_n.chars().count() > 11 {
                    it_n = it_n.chars().take(11).collect();
                }
                let col_q = if !raw_it.is_empty() {
                    commodity_color(raw_it)
                } else {
                    parse_hex_rgb(json_str(q.get("col")), STOP_COLS[si % STOP_COLS.len()])
                };
                let lbl = format!("{}. {it_n}", si + 1);
                let w_px = self.tw(&lbl, 11.0 * k, true) + s(22.0);
                stage_items.push(StagePill {
                    idx: si + 1,
                    lbl,
                    col: Some(col_q),
                    w_px,
                });
            }

            // Sliding window anchored on eff_stage so the active pill is always visible even on 5+ stages.
            let avail_w = (x + w - sx_st).max(0.0);
            let gap = s(4.0);
            let active_pos = eff_stage.min(stage_items.len().saturating_sub(1));
            let mut lo = active_pos;
            let mut hi = active_pos;
            let mut used_w = stage_items[active_pos].w_px;
            if used_w <= avail_w {
                loop {
                    let mut grew = false;
                    if lo > 0 {
                        let add = stage_items[lo - 1].w_px + gap;
                        if used_w + add <= avail_w {
                            lo -= 1;
                            used_w += add;
                            grew = true;
                        }
                    }
                    if hi + 1 < stage_items.len() {
                        let add = stage_items[hi + 1].w_px + gap;
                        if used_w + add <= avail_w {
                            hi += 1;
                            used_w += add;
                            grew = true;
                        }
                    }
                    if !grew {
                        break;
                    }
                }
            }

            for stg in &stage_items[lo..=hi] {
                let sw_p = stg.w_px.min((x + w - sx_st).max(0.0));
                if sw_p < s(16.0) {
                    break;
                }
                let is_on = eff_stage == stg.idx;
                draw_box(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    sx_st,
                    y,
                    sw_p,
                    s(22.0),
                    if is_on { pal.card2 } else { pal.bg },
                    bg_a,
                    if is_on { pal.line2 } else { pal.line },
                    s(6.0),
                );
                if let (Some(col), Some(pm)) = (stg.col, pixmap.as_deref_mut()) {
                    if let Some(sp) = build_rounded_rect_path(
                        sx_st + s(6.0) + sx,
                        y + s(7.5) + sy,
                        s(7.0),
                        s(7.0),
                        s(2.0),
                    ) {
                        let sb = paint_rgb(col, CRISP_ALPHA);
                        pm.fill_path(&sp, &sb, FillRule::Winding, Transform::identity(), None);
                    }
                }
                let tx_off = if stg.col.is_some() { s(17.0) } else { 0.0 };
                let fg_s = if is_on {
                    pal.text
                } else if stg.idx < eff_stage {
                    pal.muted
                } else {
                    pal.dim
                };
                self.txt(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    &stg.lbl,
                    11.0 * k,
                    true,
                    fg_s,
                    sx_st + tx_off,
                    y,
                    (sw_p - tx_off - if stg.col.is_some() { s(4.0) } else { 0.0 }).max(0.0),
                    s(22.0),
                    if stg.col.is_some() {
                        TextAlign::Left
                    } else {
                        TextAlign::Center
                    },
                );
                if draw && !eff_locked {
                    hits.push(HitZone::new(
                        sx_st,
                        y,
                        sw_p,
                        s(22.0),
                        "grid_stage",
                        stg.idx.to_string(),
                    ));
                }
                sx_st += sw_p + gap;
            }
            y += s(28.0);
        }

        // Cached 3D isometric CAD stage (204 px tall)
        let gh = s(204.0);
        let cam_m = snap.grid_cam % 3;
        if let Some(pm) = pixmap.as_deref_mut() {
            let cache_key = GridCacheKey {
                cm_rev: snap.cm_rev,
                cm_hash: hash_cargo_map(cm),
                id: json_str(cm.get("id")).to_string(),
                used: json_i32(cm.get("used"), 0),
                blocks_len: cm
                    .get("blocks")
                    .and_then(Value::as_array)
                    .map(Vec::len)
                    .unwrap_or(0),
                eff_stage,
                cam: cam_m,
                is_light: pal.is_light,
                w: (w.round() as u32).max(2),
                gh: (gh.round() as u32).max(2),
                dpi_key: (k * 100.0).round() as i32,
                lang,
            };
            let cache_hit = self
                .grid_cache
                .as_ref()
                .is_some_and(|(ck, _)| *ck == cache_key);
            if !cache_hit {
                let stage_pm = render_iso_stage(
                    cm,
                    eff_stage,
                    cam_m,
                    pal,
                    lang,
                    cache_key.w,
                    cache_key.gh,
                    k,
                    &mut self.font_sys,
                    &mut self.swash_cache,
                    &self.font_family,
                );
                self.grid_cache = stage_pm.map(|p| (cache_key, p));
            }
            if let Some((_, stage_pm)) = self.grid_cache.as_ref() {
                pm.draw_pixmap(
                    (x + sx).round() as i32,
                    (y + sy).round() as i32,
                    stage_pm.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            }

            if !eff_locked {
                let is_top = cam_m == 2;
                let pad_h = s(6.0);
                let icon_d = s(8.0);
                let gap_i = s(4.0);
                let ch_b = s(17.0);
                let cy_b = y + gh - s(23.0);
                let (cw_b, tw_3d) = if is_top {
                    (self.tw("Top", 10.0 * k, false) + pad_h * 2.0, 0.0)
                } else {
                    let tw_t = self.tw("3D", 10.0 * k, false);
                    (pad_h * 2.0 + tw_t + gap_i + icon_d, tw_t)
                };
                let cx_b = x + w - cw_b - s(7.0);
                draw_box(
                    Some(pm),
                    sx,
                    sy,
                    cx_b,
                    cy_b,
                    cw_b,
                    ch_b,
                    pal.card2,
                    bg_a,
                    pal.line2,
                    s(5.0),
                );
                if is_top {
                    self.txt(
                        Some(pm),
                        sx,
                        sy,
                        "Top",
                        10.0 * k,
                        false,
                        pal.muted,
                        cx_b,
                        cy_b,
                        cw_b,
                        ch_b,
                        TextAlign::Center,
                    );
                } else {
                    self.txt(
                        Some(pm),
                        sx,
                        sy,
                        "3D",
                        10.0 * k,
                        false,
                        pal.muted,
                        cx_b + pad_h,
                        cy_b,
                        tw_3d + s(1.0),
                        ch_b,
                        TextAlign::Left,
                    );
                    draw_rotate_icon(
                        pm,
                        cx_b + pad_h + tw_3d + gap_i + icon_d * 0.5 + sx,
                        cy_b + ch_b * 0.5 + sy,
                        3.4 * k,
                        cam_m == 0,
                        pal.muted,
                        k,
                    );
                }
                hits.push(HitZone::new(cx_b, cy_b, cw_b, ch_b, "grid_cam", ""));
            }
        }
        y += gh + s(8.0);

        // Active stage step card with wrapped SCU crate chips + Next preview
        if !seq_all.is_empty() {
            let cur_idx_q = if eff_stage > 0 {
                (eff_stage - 1).min(seq_all.len() - 1)
            } else {
                0
            };
            let cur_q = seq_all[cur_idx_q];
            let nxt_q = if eff_stage > 0 && cur_idx_q + 1 < seq_all.len() {
                Some(seq_all[cur_idx_q + 1])
            } else {
                None
            };
            let chips_q = parse_crate_chips(json_str(cur_q.get("bx")), json_i32(cur_q.get("scu"), 0));
            let mut chip_rows = usize::from(!chips_q.is_empty());
            if !chips_q.is_empty() {
                let mut cx_t = 0.0_f32;
                for ch_s in &chips_q {
                    let cw_t = self.tw(ch_s, 11.0 * k, true) + s(12.0);
                    if cx_t > 0.0 && cx_t + cw_t > w - s(34.0) {
                        chip_rows += 1;
                        cx_t = cw_t + s(5.0);
                    } else {
                        cx_t += cw_t + s(5.0);
                    }
                }
            }
            let chips_h = (chip_rows as f32) * s(21.0);
            let nxt_h = if nxt_q.is_some() { s(20.0) } else { 0.0 };
            let sc_h = s(26.0) + chips_h + nxt_h + s(6.0);
            draw_box(
                pixmap.as_deref_mut(),
                sx,
                sy,
                x,
                y,
                w,
                sc_h,
                pal.card,
                bg_a,
                pal.line,
                s(8.0),
            );

            let cur_it = json_str(cur_q.get("item"));
            let cur_col = if !cur_it.is_empty() {
                commodity_color(cur_it)
            } else {
                parse_hex_rgb(json_str(cur_q.get("col")), STOP_COLS[0])
            };
            if let Some(pm) = pixmap.as_deref_mut() {
                if let Some(pq) = build_rounded_rect_path(
                    x + s(10.0) + sx,
                    y + s(9.0) + sy,
                    s(8.0),
                    s(8.0),
                    s(2.0),
                ) {
                    let bq = paint_rgb(cur_col, CRISP_ALPHA);
                    pm.fill_path(&pq, &bq, FillRule::Winding, Transform::identity(), None);
                }
            }

            let pos_lbl = json_str(cur_q.get("pos")).trim();
            let pw_pos = if !pos_lbl.is_empty() {
                let nat_w = self.tw(pos_lbl, 11.0 * k, true) + s(12.0);
                let max_pw = (w * 0.40).floor().max(s(20.0));
                let pw_p = nat_w.min(max_pw);
                let px_p = x + w - pw_p - s(8.0);
                draw_box(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    px_p,
                    y + s(4.0),
                    pw_p,
                    s(18.0),
                    pal.card2,
                    bg_a,
                    pal.line2,
                    s(5.0),
                );
                let inset = if pw_p < nat_w { s(5.0) } else { 0.0 };
                self.txt(
                    pixmap.as_deref_mut(),
                    sx,
                    sy,
                    pos_lbl,
                    11.0 * k,
                    true,
                    pal.text,
                    px_p + inset,
                    y + s(4.0),
                    (pw_p - inset * 2.0).max(0.0),
                    s(18.0),
                    TextAlign::Center,
                );
                pw_p
            } else {
                0.0
            };

            let dest_raw = json_str(cur_q.get("dest"));
            let dest_s = if !dest_raw.is_empty() {
                format!(" → {dest_raw}")
            } else {
                String::new()
            };
            let q_scu = json_i32(cur_q.get("scu"), 0);
            let scu_s = if q_scu > 0 {
                format!(" · {} SCU", fmt_num(f64::from(q_scu)))
            } else {
                String::new()
            };
            let stg_pre = if eff_stage == 0 {
                format!("{} › 1/{}", t_or(lang, "ov_empty"), seq_all.len())
            } else {
                format!("{}/{}", cur_idx_q + 1, seq_all.len())
            };
            let step_line = format!("{stg_pre} · {cur_it}{scu_s}{dest_s}");
            self.txt(
                pixmap.as_deref_mut(),
                sx,
                sy,
                &step_line,
                12.0 * k,
                true,
                pal.text,
                x + s(24.0),
                y + s(3.0),
                (w - s(38.0) - pw_pos).max(s(40.0)),
                s(20.0),
                TextAlign::Left,
            );

            let mut cy_c = y + s(25.0);
            if !chips_q.is_empty() {
                let mut cx_c = x + s(24.0);
                for ch_s in &chips_q {
                    let cw_c = self.tw(ch_s, 11.0 * k, true) + s(12.0);
                    if cx_c > x + s(24.0) && cx_c + cw_c > x + w - s(10.0) {
                        cx_c = x + s(24.0);
                        cy_c += s(21.0);
                    }
                    draw_box(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        cx_c,
                        cy_c,
                        cw_c,
                        s(17.0),
                        pal.card2,
                        bg_a,
                        pal.line2,
                        s(5.0),
                    );
                    self.txt(
                        pixmap.as_deref_mut(),
                        sx,
                        sy,
                        ch_s,
                        11.0 * k,
                        true,
                        pal.text,
                        cx_c,
                        cy_c,
                        cw_c,
                        s(17.0),
                        TextAlign::Center,
                    );
                    cx_c += cw_c + s(5.0);
                }
                cy_c += s(21.0);
            }

            if let Some(nq) = nxt_q {
                let n_it = json_str(nq.get("item"));
                let n_col = if !n_it.is_empty() {
                    commodity_color(n_it)
                } else {
                    parse_hex_rgb(json_str(nq.get("col")), STOP_COLS[1])
                };
                if let Some(pm) = pixmap.as_deref_mut() {
                    if let Some(np) = build_rounded_rect_path(
                        x + s(11.0) + sx,
                        cy_c + s(5.0) + sy,
                        s(6.0),
                        s(6.0),
                        s(1.5),
                    ) {
                        let nb = paint_rgb(n_col, 165);
                        pm.fill_path(&np, &nb, FillRule::Winding, Transform::identity(), None);
                    }
                }
                let nbx = parse_crate_chips(json_str(nq.get("bx")), json_i32(nq.get("scu"), 0))
                    .join(" · ");
                let nbx_s = if !nbx.is_empty() {
                    format!(" ({nbx})")
                } else {
                    String::new()
                };
                let next_line = format!("{} › {n_it}{nbx_s}", t_or(lang, "ov_after"));
                self.txt(
                    pixmap,
                    sx,
                    sy,
                    &next_line,
                    11.0 * k,
                    false,
                    pal.muted,
                    x + s(24.0),
                    cy_c,
                    w - s(32.0),
                    s(18.0),
                    TextAlign::Left,
                );
            }
            y += sc_h + s(6.0);
        }

        y + s(2.0)
    }

    fn tw(&mut self, text: &str, px: f32, bold: bool) -> f32 {
        measure_text_width(&mut self.font_sys, &self.font_family, px, bold, text).ceil()
    }

    fn measure_wrapped_height(
        &mut self,
        text: &str,
        px: f32,
        bold: bool,
        max_w: f32,
        line_h: f32,
    ) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let sz = px.max(8.5);
        let lh = line_h.max(sz + 1.5);
        let metrics = Metrics::new(sz, lh);
        let mut buf = Buffer::new(&mut self.font_sys, metrics);
        let attrs = make_attrs(&self.font_family, bold);
        buf.set_wrap(&mut self.font_sys, Wrap::WordOrGlyph);
        buf.set_size(&mut self.font_sys, Some(max_w.max(10.0)), None);
        buf.set_text(&mut self.font_sys, text, attrs, Shaping::Advanced);
        buf.shape_until_scroll(&mut self.font_sys, true);
        let lines = buf.layout_runs().count().max(1);
        lines as f32 * lh
    }

    #[allow(clippy::too_many_arguments)]
    fn txt(
        &mut self,
        pixmap: Option<&mut Pixmap>,
        sx: f32,
        sy: f32,
        text: &str,
        px: f32,
        bold: bool,
        color: (u8, u8, u8),
        tx: f32,
        ty: f32,
        tw: f32,
        th: f32,
        align: TextAlign,
    ) {
        let Some(pm) = pixmap else { return };
        if tw <= 0.0 || text.is_empty() {
            return;
        }
        draw_text_aligned(
            pm,
            None,
            &mut self.font_sys,
            &mut self.swash_cache,
            &self.font_family,
            px,
            bold,
            text,
            (color.0, color.1, color.2, CRISP_ALPHA),
            tx + sx,
            ty + sy,
            tw,
            th,
            align,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn txt_wrapped(
        &mut self,
        pixmap: Option<&mut Pixmap>,
        sx: f32,
        sy: f32,
        text: &str,
        px: f32,
        bold: bool,
        color: (u8, u8, u8),
        tx: f32,
        ty: f32,
        tw: f32,
        max_h: f32,
        line_h: f32,
    ) {
        let Some(pm) = pixmap else { return };
        if tw <= 0.0 || max_h <= 0.0 || text.is_empty() {
            return;
        }
        let sz = px.max(8.5);
        let lh = line_h.max(sz + 1.5);
        let metrics = Metrics::new(sz, lh);
        let mut buf = Buffer::new(&mut self.font_sys, metrics);
        let attrs = make_attrs(&self.font_family, bold);
        buf.set_wrap(&mut self.font_sys, Wrap::WordOrGlyph);
        buf.set_size(&mut self.font_sys, Some(tw), Some(max_h));
        buf.set_text(&mut self.font_sys, text, attrs, Shaping::Advanced);
        buf.shape_until_scroll(&mut self.font_sys, true);

        let x0 = tx + sx;
        let y0 = ty + sy;
        let clip = (
            x0.floor() as i32,
            y0.floor() as i32,
            (x0 + tw).ceil() as i32,
            (y0 + max_h).ceil() as i32,
        );
        let rgba = (color.0, color.1, color.2, CRISP_ALPHA);
        for run in buf.layout_runs() {
            if run.line_top >= max_h || run.line_y > max_h {
                break;
            }
            for glyph in run.glyphs {
                let phys = glyph.physical((x0, y0 + run.line_y), 1.0);
                blit_swash_glyph(
                    pm,
                    None,
                    &mut self.font_sys,
                    &mut self.swash_cache,
                    phys.cache_key,
                    phys.x,
                    phys.y,
                    rgba,
                    clip,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn pill(
        &mut self,
        mut pixmap: Option<&mut Pixmap>,
        sx: f32,
        sy: f32,
        bg_a: u8,
        k: f32,
        tx: f32,
        ty: f32,
        label: &str,
        bg: (u8, u8, u8),
        bd: (u8, u8, u8),
        fg: (u8, u8, u8),
        h_logical: f32,
    ) -> f32 {
        let s = |v: f32| (v * k).round();
        let pw = self.tw(label, 11.0 * k, true) + s(14.0);
        let ph = s(h_logical);
        draw_box(pixmap.as_deref_mut(), sx, sy, tx, ty, pw, ph, bg, bg_a, bd, s(6.0));
        self.txt(
            pixmap,
            sx,
            sy,
            label,
            11.0 * k,
            true,
            fg,
            tx,
            ty,
            pw,
            ph,
            TextAlign::Center,
        );
        pw
    }

    #[allow(clippy::too_many_arguments)]
    fn pill_capped(
        &mut self,
        mut pixmap: Option<&mut Pixmap>,
        sx: f32,
        sy: f32,
        bg_a: u8,
        k: f32,
        tx: f32,
        ty: f32,
        label: &str,
        bg: (u8, u8, u8),
        bd: (u8, u8, u8),
        fg: (u8, u8, u8),
        h_logical: f32,
        max_w: f32,
    ) -> f32 {
        let s = |v: f32| (v * k).round();
        let nat_w = self.tw(label, 11.0 * k, true) + s(14.0);
        let pw = nat_w.min(max_w.max(s(20.0)));
        let ph = s(h_logical);
        draw_box(pixmap.as_deref_mut(), sx, sy, tx, ty, pw, ph, bg, bg_a, bd, s(6.0));
        let inset = if pw < nat_w { s(5.0) } else { 0.0 };
        self.txt(
            pixmap,
            sx,
            sy,
            label,
            11.0 * k,
            true,
            fg,
            tx + inset,
            ty,
            (pw - inset * 2.0).max(0.0),
            ph,
            TextAlign::Center,
        );
        pw
    }

    #[allow(clippy::too_many_arguments)]
    fn lock_pill(
        &mut self,
        mut pixmap: Option<&mut Pixmap>,
        sx: f32,
        sy: f32,
        bg_a: u8,
        k: f32,
        x: f32,
        w: f32,
        ty: f32,
        pal: &OverlayPal,
        lang: Lang,
        draw: bool,
        hits: &mut Vec<HitZone>,
    ) -> f32 {
        let s = |v: f32| (v * k).round();
        let lbl = t_or(lang, "ov_lock_btn");
        let pw = self.tw(lbl, 11.0 * k, true) + s(14.0);
        let ph = s(20.0);
        let lx = x + w - pw;
        draw_box(
            pixmap.as_deref_mut(),
            sx,
            sy,
            lx,
            ty,
            pw,
            ph,
            pal.card2,
            bg_a,
            pal.line2,
            s(6.0),
        );
        self.txt(
            pixmap,
            sx,
            sy,
            lbl,
            11.0 * k,
            true,
            pal.text,
            lx,
            ty,
            pw,
            ph,
            TextAlign::Center,
        );
        if draw {
            hits.push(HitZone::new(lx, ty, pw, ph, "lock", ""));
        }
        pw
    }

    #[allow(clippy::too_many_arguments)]
    fn btn(
        &mut self,
        mut pixmap: Option<&mut Pixmap>,
        sx: f32,
        sy: f32,
        bg_a: u8,
        k: f32,
        pal: &OverlayPal,
        rx: f32,
        ry: f32,
        rw: f32,
        rh: f32,
        label: &str,
        active: bool,
        cmd: &str,
        cid: &str,
        draw: bool,
        hits: &mut Vec<HitZone>,
    ) {
        let s = |v: f32| (v * k).round();
        draw_box(
            pixmap.as_deref_mut(),
            sx,
            sy,
            rx,
            ry,
            rw,
            rh,
            if active { pal.accent_bg } else { pal.card2 },
            bg_a,
            if active { pal.accent_bd } else { pal.line2 },
            s(8.0),
        );
        self.txt(
            pixmap,
            sx,
            sy,
            label,
            12.0 * k,
            true,
            if active { pal.accent } else { pal.text },
            rx,
            ry,
            rw,
            rh,
            TextAlign::Center,
        );
        if draw {
            hits.push(HitZone::new(rx, ry, rw, rh, cmd, cid));
        }
    }
}

// ---- Shared vector geometry & text helpers (used by both renderer.rs and cargo3d.rs) ----

#[inline]
fn paint_rgb(rgb: (u8, u8, u8), alpha: u8) -> Paint<'static> {
    let mut p = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    p.set_color(rgba_color(rgb, alpha));
    p
}

#[allow(clippy::too_many_arguments)]
fn draw_box(
    pixmap: Option<&mut Pixmap>,
    sx: f32,
    sy: f32,
    rx: f32,
    ry: f32,
    rw: f32,
    rh: f32,
    fill: (u8, u8, u8),
    bg_a: u8,
    line: (u8, u8, u8),
    rad: f32,
) {
    let Some(pm) = pixmap else { return };
    if rw < 2.0 || rh < 2.0 {
        return;
    }
    if let Some(path) =
        build_rounded_rect_path(rx + 0.5 + sx, ry + 0.5 + sy, rw - 1.0, rh - 1.0, rad)
    {
        let fb = paint_rgb(fill, bg_a);
        pm.fill_path(&path, &fb, FillRule::Winding, Transform::identity(), None);
        let sp = paint_rgb(line, CRISP_ALPHA);
        let st = Stroke {
            width: 1.0,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &sp, &st, Transform::identity(), None);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_bar(
    pixmap: Option<&mut Pixmap>,
    sx: f32,
    sy: f32,
    bg_a: u8,
    k: f32,
    tx: f32,
    ty: f32,
    bw: f32,
    frac: f32,
    track_col: (u8, u8, u8),
    fill_col: (u8, u8, u8),
) {
    let Some(pm) = pixmap else { return };
    let s = |v: f32| (v * k).round();
    if bw <= s(4.0) {
        return;
    }
    let frac = if frac.is_finite() {
        frac.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let bh = s(4.0).max(2.0);
    let rad = s(2.0);
    if let Some(tr) = build_rounded_rect_path(tx + sx, ty + sy, bw, bh, rad) {
        let tb = paint_rgb(track_col, bg_a.saturating_add(20));
        pm.fill_path(&tr, &tb, FillRule::Winding, Transform::identity(), None);
    }
    let fw = (bw * frac).round();
    if fw >= s(2.0) {
        if let Some(fp) = build_rounded_rect_path(tx + sx, ty + sy, fw, bh, rad) {
            let fb = paint_rgb(fill_col, CRISP_ALPHA);
            pm.fill_path(&fp, &fb, FillRule::Winding, Transform::identity(), None);
        }
    }
}

pub(crate) fn build_rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = r.max(0.0).min(w * 0.5).min(h * 0.5);
    let mut pb = PathBuilder::new();
    if r <= 0.01 {
        pb.move_to(x, y);
        pb.line_to(x + w, y);
        pb.line_to(x + w, y + h);
        pb.line_to(x, y + h);
        pb.close();
        return pb.finish();
    }
    // Standard cubic Bezier quarter-circle approximation constant
    const K: f32 = 0.552_284_8;
    let c = r * K;
    let x2 = x + w;
    let y2 = y + h;

    pb.move_to(x + r, y);
    pb.line_to(x2 - r, y);
    pb.cubic_to(x2 - r + c, y, x2, y + r - c, x2, y + r);
    pb.line_to(x2, y2 - r);
    pb.cubic_to(x2, y2 - r + c, x2 - r + c, y2, x2 - r, y2);
    pb.line_to(x + r, y2);
    pb.cubic_to(x + r - c, y2, x, y2 - r + c, x, y2 - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - c, x + r - c, y, x + r, y);
    pb.close();
    pb.finish()
}

pub(crate) fn build_polygon_path(pts: &[(f32, f32)]) -> Option<Path> {
    if pts.len() < 3 {
        return None;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(pts[0].0, pts[0].1);
    for &(px, py) in &pts[1..] {
        pb.line_to(px, py);
    }
    pb.close();
    pb.finish()
}

pub(crate) fn build_polyline_path(pts: &[(f32, f32)]) -> Option<Path> {
    if pts.len() < 2 {
        return None;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(pts[0].0, pts[0].1);
    for &(px, py) in &pts[1..] {
        pb.line_to(px, py);
    }
    pb.finish()
}

pub(crate) fn build_circle_path(cx: f32, cy: f32, r: f32) -> Option<Path> {
    if r <= 0.0 {
        return None;
    }
    PathBuilder::from_circle(cx, cy, r)
}

fn make_attrs(font_family: &str, bold: bool) -> Attrs<'_> {
    Attrs::new()
        .family(Family::Name(font_family))
        .weight(if bold { Weight::BOLD } else { Weight::NORMAL })
}

/// Computes pixel-aligned `(x, width)` for each cell in the In-Ship Status Bar so the final cell
/// sits 100% flush with `x + w` without any rounding overhang.
fn ship_bar_cell_span(x: f32, w: f32, gap: f32, idx: usize, count: usize) -> (f32, f32) {
    let n = count.max(1);
    let cw_s = (w - gap * (n.saturating_sub(1) as f32)) / (n as f32);
    let cx_s = (x + (idx as f32) * (cw_s + gap)).round();
    let cw_r = if idx + 1 >= n {
        (x + w - cx_s).max(1.0)
    } else {
        let next_x = (x + ((idx + 1) as f32) * (cw_s + gap)).round();
        (next_x - gap - cx_s).max(1.0)
    };
    (cx_s, cw_r)
}

/// Draws a symmetric 2-segment vector chevron centered exactly at `(cx, cy)` inside the 22×22
/// stage stepper buttons, avoiding baseline-shifted quotation glyph fallbacks.
fn draw_stepper_chevron(
    pixmap: &mut Pixmap,
    cx: f32,
    cy: f32,
    point_right: bool,
    color: (u8, u8, u8),
    k: f32,
) {
    let hx = 1.9 * k;
    let hy = 3.5 * k;
    let pts = if point_right {
        [(cx - hx, cy - hy), (cx + hx, cy), (cx - hx, cy + hy)]
    } else {
        [(cx + hx, cy - hy), (cx - hx, cy), (cx + hx, cy + hy)]
    };
    if let Some(path) = build_polyline_path(&pts) {
        let paint = paint_rgb(color, CRISP_ALPHA);
        let stroke = Stroke {
            width: (1.55 * k).max(1.2),
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

/// Draws a crisp circular-arrow vector icon next to `"3D"` in the camera button, eliminating
/// `↻` (`U+21BB`) / `↺` (`U+21BA`) system font fallbacks.
fn draw_rotate_icon(
    pixmap: &mut Pixmap,
    cx: f32,
    cy: f32,
    r: f32,
    clockwise: bool,
    color: (u8, u8, u8),
    k: f32,
) {
    let sign = if clockwise { 1.0_f32 } else { -1.0_f32 };
    let a_start = 35.0_f32.to_radians();
    let a_end = 330.0_f32.to_radians();
    const STEPS: usize = 18;
    let mut arc_pts = [(0.0_f32, 0.0_f32); STEPS + 1];
    for (i, slot) in arc_pts.iter_mut().enumerate() {
        let a = a_start + (a_end - a_start) * (i as f32 / STEPS as f32);
        *slot = (cx + sign * r * a.cos(), cy + r * a.sin());
    }
    let paint = paint_rgb(color, CRISP_ALPHA);
    let stroke = Stroke {
        width: (1.25 * k).max(1.0),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    if let Some(arc_path) = build_polyline_path(&arc_pts) {
        pixmap.stroke_path(&arc_path, &paint, &stroke, Transform::identity(), None);
    }
    let tx_rel = r * a_end.cos();
    let ty_rel = r * a_end.sin();
    let ah = (r * 0.68).max(2.1 * k);
    let b1 = 198.0_f32.to_radians();
    let b2 = 282.0_f32.to_radians();
    let head_pts = [
        (cx + sign * (tx_rel + ah * b1.cos()), cy + ty_rel + ah * b1.sin()),
        (cx + sign * tx_rel, cy + ty_rel),
        (cx + sign * (tx_rel + ah * b2.cos()), cy + ty_rel + ah * b2.sin()),
    ];
    if let Some(head_path) = build_polyline_path(&head_pts) {
        pixmap.stroke_path(&head_path, &paint, &stroke, Transform::identity(), None);
    }
}

#[inline]
fn inline_arrow_advance(px: f32) -> f32 {
    let sz = px.max(8.5);
    (sz * 0.86).round().max(8.0)
}

#[allow(clippy::too_many_arguments)]
fn draw_inline_right_arrow(
    pixmap: &mut Pixmap,
    mask: Option<&Mask>,
    x: f32,
    adv_w: f32,
    mid_y: f32,
    sz: f32,
    bold: bool,
    rgba: (u8, u8, u8, u8),
    clip_x0: f32,
    clip_x1: f32,
) {
    let pad = (sz * 0.10).max(1.0);
    let x_l = x + pad;
    let x_r = x + adv_w - pad;
    if x_l < clip_x0 || x_r > clip_x1 || x_r - x_l < 3.0 {
        return;
    }
    let head_x = (sz * 0.25).clamp(2.2, (x_r - x_l) * 0.48);
    let head_y = (sz * 0.23).max(2.1);
    let sw = if bold {
        (sz * 0.115).max(1.25)
    } else {
        (sz * 0.095).max(1.05)
    };
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color(rgba_color((rgba.0, rgba.1, rgba.2), rgba.3));
    let stroke = Stroke {
        width: sw,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    if let Some(shaft) = build_polyline_path(&[(x_l, mid_y), (x_r - sw * 0.35, mid_y)]) {
        pixmap.stroke_path(&shaft, &paint, &stroke, Transform::identity(), mask);
    }
    if let Some(head) = build_polyline_path(&[
        (x_r - head_x, mid_y - head_y),
        (x_r, mid_y),
        (x_r - head_x, mid_y + head_y),
    ]) {
        pixmap.stroke_path(&head, &paint, &stroke, Transform::identity(), mask);
    }
}

fn measure_plain_width(
    font_sys: &mut FontSystem,
    font_family: &str,
    px: f32,
    bold: bool,
    text: &str,
) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let sz = px.max(8.5);
    let mut buf = Buffer::new(font_sys, Metrics::new(sz, sz * 1.25));
    buf.set_wrap(font_sys, Wrap::None);
    buf.set_text(font_sys, text, make_attrs(font_family, bold), Shaping::Advanced);
    buf.shape_until_scroll(font_sys, true);
    buf.layout_runs()
        .map(|r| {
            let glyph_end = r
                .glyphs
                .iter()
                .map(|g| g.x + g.w)
                .fold(0.0_f32, f32::max);
            r.line_w.max(glyph_end)
        })
        .fold(0.0_f32, f32::max)
}

pub(crate) fn measure_text_width(
    font_sys: &mut FontSystem,
    font_family: &str,
    px: f32,
    bold: bool,
    text: &str,
) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    if !text.contains('→') {
        return measure_plain_width(font_sys, font_family, px, bold, text);
    }
    let arrow_w = inline_arrow_advance(px);
    let mut total = 0.0_f32;
    let mut first = true;
    for part in text.split('→') {
        if !first {
            total += arrow_w;
        }
        first = false;
        total += measure_plain_width(font_sys, font_family, px, bold, part);
    }
    total
}

fn truncate_ellipsis(
    font_sys: &mut FontSystem,
    font_family: &str,
    px: f32,
    bold: bool,
    text: &str,
    max_w: f32,
) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    let ell_w = measure_text_width(font_sys, font_family, px, bold, "…");
    if ell_w >= max_w {
        return "…".to_string();
    }
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let mut cand: String = chars[..mid].iter().collect();
        cand.push('…');
        if measure_text_width(font_sys, font_family, px, bold, &cand) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let mut out: String = chars[..lo].iter().collect();
    while out.ends_with(' ') {
        out.pop();
    }
    out.push('…');
    out
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_text_aligned(
    pixmap: &mut Pixmap,
    mask: Option<&Mask>,
    font_sys: &mut FontSystem,
    swash_cache: &mut SwashCache,
    font_family: &str,
    px: f32,
    bold: bool,
    text: &str,
    rgba: (u8, u8, u8, u8),
    tx: f32,
    ty: f32,
    tw: f32,
    th: f32,
    align: TextAlign,
) {
    if text.is_empty() || tw <= 0.0 || th <= 0.0 {
        return;
    }
    let sz = px.max(8.5);
    let lh = th.max(sz);
    let full_w = measure_text_width(font_sys, font_family, sz, bold, text);
    let owned_trimmed;
    let draw_s = if full_w > tw + 0.5 {
        owned_trimmed = truncate_ellipsis(font_sys, font_family, sz, bold, text, tw);
        owned_trimmed.as_str()
    } else {
        text
    };

    let clip = (
        tx.floor() as i32,
        ty.floor() as i32,
        (tx + tw).ceil() as i32,
        (ty + th).ceil() as i32,
    );

    if !draw_s.contains('→') {
        let mut buf = Buffer::new(font_sys, Metrics::new(sz, lh));
        buf.set_wrap(font_sys, Wrap::None);
        buf.set_text(
            font_sys,
            draw_s,
            make_attrs(font_family, bold),
            Shaping::Advanced,
        );
        buf.shape_until_scroll(font_sys, true);

        if let Some(run) = buf.layout_runs().next() {
            let x_start = match align {
                TextAlign::Left => tx,
                TextAlign::Center => tx + (tw - run.line_w) * 0.5,
                TextAlign::Right => tx + (tw - run.line_w),
            };
            let baseline_y = ty + run.line_y;
            for glyph in run.glyphs {
                let phys = glyph.physical((x_start, baseline_y), 1.0);
                blit_swash_glyph(
                    pixmap,
                    mask,
                    font_sys,
                    swash_cache,
                    phys.cache_key,
                    phys.x,
                    phys.y,
                    rgba,
                    clip,
                );
            }
        }
        return;
    }

    // Inline vector right-arrow path: split on '→' so zero '→' glyphs fall back to system fonts.
    let arrow_w = inline_arrow_advance(sz);
    let parts: Vec<&str> = draw_s.split('→').collect();
    let part_ws: Vec<f32> = parts
        .iter()
        .map(|p| measure_plain_width(font_sys, font_family, sz, bold, p))
        .collect();
    let total_w: f32 =
        part_ws.iter().sum::<f32>() + arrow_w * (parts.len().saturating_sub(1) as f32);
    let x_start = match align {
        TextAlign::Left => tx,
        TextAlign::Center => tx + (tw - total_w) * 0.5,
        TextAlign::Right => tx + (tw - total_w),
    };

    // Derive exact baseline from Inter's primary metrics so cap-height midline stays aligned.
    let baseline_y = {
        let mut ref_buf = Buffer::new(font_sys, Metrics::new(sz, lh));
        ref_buf.set_wrap(font_sys, Wrap::None);
        ref_buf.set_text(font_sys, "H", make_attrs(font_family, bold), Shaping::Advanced);
        ref_buf.shape_until_scroll(font_sys, true);
        ref_buf
            .layout_runs()
            .next()
            .map(|r| ty + r.line_y)
            .unwrap_or(ty + lh * 0.72)
    };
    let cap_mid_y = baseline_y - sz * 0.36;

    let mut cur_x = x_start;
    for (idx, (&part, &pw)) in parts.iter().zip(part_ws.iter()).enumerate() {
        if idx > 0 {
            if cur_x + arrow_w > tx && cur_x < tx + tw {
                draw_inline_right_arrow(
                    pixmap,
                    mask,
                    cur_x,
                    arrow_w,
                    cap_mid_y,
                    sz,
                    bold,
                    rgba,
                    tx,
                    tx + tw,
                );
            }
            cur_x += arrow_w;
        }
        if !part.is_empty() {
            let mut buf = Buffer::new(font_sys, Metrics::new(sz, lh));
            buf.set_wrap(font_sys, Wrap::None);
            buf.set_text(
                font_sys,
                part,
                make_attrs(font_family, bold),
                Shaping::Advanced,
            );
            buf.shape_until_scroll(font_sys, true);
            if let Some(run) = buf.layout_runs().next() {
                let by = ty + run.line_y;
                for glyph in run.glyphs {
                    let phys = glyph.physical((cur_x, by), 1.0);
                    blit_swash_glyph(
                        pixmap,
                        mask,
                        font_sys,
                        swash_cache,
                        phys.cache_key,
                        phys.x,
                        phys.y,
                        rgba,
                        clip,
                    );
                }
            }
            cur_x += pw;
        }
    }
}

/// Renders a rotated/sheared isometric crate face label using true glyph outlines
/// transformed by `transform` so text stays crisp at any camera angle.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_transformed_label(
    pixmap: &mut Pixmap,
    mask: Option<&Mask>,
    font_sys: &mut FontSystem,
    swash_cache: &mut SwashCache,
    font_family: &str,
    px: f32,
    text: &str,
    rgba: (u8, u8, u8, u8),
    transform: Transform,
) {
    if text.is_empty() {
        return;
    }
    let sz = px.max(8.5);
    let lh = sz * 1.4;
    let mut buf = Buffer::new(font_sys, Metrics::new(sz, lh));
    buf.set_wrap(font_sys, Wrap::None);
    buf.set_text(
        font_sys,
        text,
        make_attrs(font_family, true),
        Shaping::Advanced,
    );
    buf.shape_until_scroll(font_sys, true);

    let Some(run) = buf.layout_runs().next() else {
        return;
    };

    // Collect glyph outline points first so we can dead-center digits/symbols on the crate face
    // without empty descender space shifting labels upward.
    enum OutlineOp {
        Move(f32, f32),
        Line(f32, f32),
        Quad(f32, f32, f32, f32),
        Cubic(f32, f32, f32, f32, f32, f32),
        Close,
    }
    let mut ops: Vec<OutlineOp> = Vec::with_capacity(64);
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut extend_bounds = |x: f32, y: f32| {
        if x < min_x {
            min_x = x;
        }
        if x > max_x {
            max_x = x;
        }
        if y < min_y {
            min_y = y;
        }
        if y > max_y {
            max_y = y;
        }
    };

    for glyph in run.glyphs {
        let phys = glyph.physical((0.0, 0.0), 1.0);
        let gx_off = glyph.x + glyph.font_size * glyph.x_offset;
        let gy_off = glyph.y - glyph.font_size * glyph.y_offset;
        if let Some(cmds) = swash_cache.get_outline_commands(font_sys, phys.cache_key) {
            for &cmd in cmds {
                match cmd {
                    cosmic_text::Command::MoveTo(p) => {
                        let (x, y) = (gx_off + p.x, gy_off - p.y);
                        extend_bounds(x, y);
                        ops.push(OutlineOp::Move(x, y));
                    }
                    cosmic_text::Command::LineTo(p) => {
                        let (x, y) = (gx_off + p.x, gy_off - p.y);
                        extend_bounds(x, y);
                        ops.push(OutlineOp::Line(x, y));
                    }
                    cosmic_text::Command::QuadTo(c, p) => {
                        let (cx, cy) = (gx_off + c.x, gy_off - c.y);
                        let (x, y) = (gx_off + p.x, gy_off - p.y);
                        extend_bounds(cx, cy);
                        extend_bounds(x, y);
                        ops.push(OutlineOp::Quad(cx, cy, x, y));
                    }
                    cosmic_text::Command::CurveTo(c1, c2, p) => {
                        let (c1x, c1y) = (gx_off + c1.x, gy_off - c1.y);
                        let (c2x, c2y) = (gx_off + c2.x, gy_off - c2.y);
                        let (x, y) = (gx_off + p.x, gy_off - p.y);
                        extend_bounds(c1x, c1y);
                        extend_bounds(c2x, c2y);
                        extend_bounds(x, y);
                        ops.push(OutlineOp::Cubic(c1x, c1y, c2x, c2y, x, y));
                    }
                    cosmic_text::Command::Close => {
                        ops.push(OutlineOp::Close);
                    }
                }
            }
        }
    }
    if ops.is_empty() || !min_x.is_finite() {
        return;
    }
    let cx_off = (min_x + max_x) * 0.5;
    let cy_off = (min_y + max_y) * 0.5;
    let mut pb = PathBuilder::new();
    for op in ops {
        match op {
            OutlineOp::Move(x, y) => pb.move_to(x - cx_off, y - cy_off),
            OutlineOp::Line(x, y) => pb.line_to(x - cx_off, y - cy_off),
            OutlineOp::Quad(cx, cy, x, y) => {
                pb.quad_to(cx - cx_off, cy - cy_off, x - cx_off, y - cy_off);
            }
            OutlineOp::Cubic(c1x, c1y, c2x, c2y, x, y) => {
                pb.cubic_to(
                    c1x - cx_off,
                    c1y - cy_off,
                    c2x - cx_off,
                    c2y - cy_off,
                    x - cx_off,
                    y - cy_off,
                );
            }
            OutlineOp::Close => pb.close(),
        }
    }
    if let Some(path) = pb.finish() {
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color(rgba_color((rgba.0, rgba.1, rgba.2), rgba.3));
        pixmap.fill_path(&path, &paint, FillRule::Winding, transform, mask);
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_swash_glyph(
    pixmap: &mut Pixmap,
    mask: Option<&Mask>,
    font_sys: &mut FontSystem,
    swash_cache: &mut SwashCache,
    cache_key: cosmic_text::CacheKey,
    gx: i32,
    gy: i32,
    rgba: (u8, u8, u8, u8),
    clip: (i32, i32, i32, i32),
) {
    let Some(img) = swash_cache.get_image(font_sys, cache_key).as_ref() else {
        return;
    };
    let gw = img.placement.width as i32;
    let gh = img.placement.height as i32;
    if gw <= 0 || gh <= 0 {
        return;
    }
    let pm_w = pixmap.width() as i32;
    let pm_h = pixmap.height() as i32;
    let clip_x0 = clip.0.max(0);
    let clip_y0 = clip.1.max(0);
    let clip_x1 = clip.2.min(pm_w);
    let clip_y1 = clip.3.min(pm_h);
    if clip_x0 >= clip_x1 || clip_y0 >= clip_y1 {
        return;
    }

    let base_x = gx + img.placement.left;
    let base_y = gy - img.placement.top;
    let mask_data = mask.map(Mask::data);
    let pixels = pixmap.data_mut();
    let (sr, sg, sb, sa_base) = (
        u32::from(rgba.0),
        u32::from(rgba.1),
        u32::from(rgba.2),
        u32::from(rgba.3),
    );

    match img.content {
        SwashContent::Mask => {
            for row in 0..gh {
                let py = base_y + row;
                if py < clip_y0 || py >= clip_y1 {
                    continue;
                }
                let src_row = (row * gw) as usize;
                let dst_row = (py * pm_w) as usize;
                for col in 0..gw {
                    let px = base_x + col;
                    if px < clip_x0 || px >= clip_x1 {
                        continue;
                    }
                    let si = src_row + col as usize;
                    if si >= img.data.len() {
                        continue;
                    }
                    let cov = u32::from(img.data[si]);
                    if cov == 0 {
                        continue;
                    }
                    let mut sa = (cov * sa_base + 127) / 255;
                    let pix_idx = dst_row + px as usize;
                    if pix_idx * 4 + 3 >= pixels.len() {
                        continue;
                    }
                    if let Some(md) = mask_data {
                        let m = u32::from(md.get(pix_idx).copied().unwrap_or(0));
                        if m == 0 {
                            continue;
                        }
                        sa = (sa * m + 127) / 255;
                    }
                    if sa == 0 {
                        continue;
                    }
                    blend_premul_pixel(&mut pixels[pix_idx * 4..pix_idx * 4 + 4], sr, sg, sb, sa);
                }
            }
        }
        SwashContent::Color => {
            for row in 0..gh {
                let py = base_y + row;
                if py < clip_y0 || py >= clip_y1 {
                    continue;
                }
                let src_row = (row * gw) as usize;
                let dst_row = (py * pm_w) as usize;
                for col in 0..gw {
                    let px = base_x + col;
                    if px < clip_x0 || px >= clip_x1 {
                        continue;
                    }
                    let si = (src_row + col as usize) * 4;
                    if si + 3 >= img.data.len() {
                        continue;
                    }
                    let cr = u32::from(img.data[si]);
                    let cg = u32::from(img.data[si + 1]);
                    let cb = u32::from(img.data[si + 2]);
                    let mut sa = (u32::from(img.data[si + 3]) * sa_base + 127) / 255;
                    let pix_idx = dst_row + px as usize;
                    if pix_idx * 4 + 3 >= pixels.len() {
                        continue;
                    }
                    if let Some(md) = mask_data {
                        let m = u32::from(md.get(pix_idx).copied().unwrap_or(0));
                        if m == 0 {
                            continue;
                        }
                        sa = (sa * m + 127) / 255;
                    }
                    if sa == 0 {
                        continue;
                    }
                    blend_premul_pixel(&mut pixels[pix_idx * 4..pix_idx * 4 + 4], cr, cg, cb, sa);
                }
            }
        }
        SwashContent::SubpixelMask => {
            // Layered translucent surfaces have a single alpha channel, so collapse 32-bit RGBA
            // subpixel coverage to average grayscale coverage while keeping strict bounds checks.
            for row in 0..gh {
                let py = base_y + row;
                if py < clip_y0 || py >= clip_y1 {
                    continue;
                }
                let src_row = (row * gw) as usize;
                let dst_row = (py * pm_w) as usize;
                for col in 0..gw {
                    let px = base_x + col;
                    if px < clip_x0 || px >= clip_x1 {
                        continue;
                    }
                    let si = (src_row + col as usize) * 4;
                    if si + 3 >= img.data.len() {
                        continue;
                    }
                    let cov = (u32::from(img.data[si])
                        + u32::from(img.data[si + 1])
                        + u32::from(img.data[si + 2])
                        + 1)
                        / 3;
                    if cov == 0 {
                        continue;
                    }
                    let mut sa = (cov * sa_base + 127) / 255;
                    let pix_idx = dst_row + px as usize;
                    if pix_idx * 4 + 3 >= pixels.len() {
                        continue;
                    }
                    if let Some(md) = mask_data {
                        let m = u32::from(md.get(pix_idx).copied().unwrap_or(0));
                        if m == 0 {
                            continue;
                        }
                        sa = (sa * m + 127) / 255;
                    }
                    if sa == 0 {
                        continue;
                    }
                    blend_premul_pixel(&mut pixels[pix_idx * 4..pix_idx * 4 + 4], sr, sg, sb, sa);
                }
            }
        }
    }
}

/// Source-over blends straight-RGB `(sr, sg, sb)` with coverage alpha `sa` onto a premultiplied
/// RGBA destination pixel, strictly preserving the `channel <= alpha` invariant required by Win32 DWM.
#[inline]
fn blend_premul_pixel(dst: &mut [u8], sr: u32, sg: u32, sb: u32, sa: u32) {
    let inv = 255 - sa;
    let pr = (sr * sa + 127) / 255;
    let pg = (sg * sa + 127) / 255;
    let pb = (sb * sa + 127) / 255;

    let out_a = (sa + (u32::from(dst[3]) * inv + 127) / 255).min(255);
    let out_r = (pr + (u32::from(dst[0]) * inv + 127) / 255).min(out_a);
    let out_g = (pg + (u32::from(dst[1]) * inv + 127) / 255).min(out_a);
    let out_b = (pb + (u32::from(dst[2]) * inv + 127) / 255).min(out_a);

    dst[0] = out_r as u8;
    dst[1] = out_g as u8;
    dst[2] = out_b as u8;
    dst[3] = out_a as u8;
}

fn rgba_to_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut bgra = Vec::with_capacity(rgba.len());
    let (pixels, _) = rgba.as_chunks::<4>();
    for px in pixels {
        bgra.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }
    bgra
}

fn collect_moves(stop: &Value) -> Vec<(bool, String, i32, String)> {
    let mut out = Vec::new();
    if let Some(arr) = stop.get("sell").and_then(Value::as_array) {
        for m in arr {
            let item = json_str(m.get("item"));
            out.push((
                true,
                if item.is_empty() { "?" } else { item }.to_string(),
                json_i32(m.get("qty"), 0),
                json_str(m.get("bx")).to_string(),
            ));
        }
    }
    if let Some(arr) = stop.get("buy").and_then(Value::as_array) {
        for m in arr {
            let item = json_str(m.get("item"));
            out.push((
                false,
                if item.is_empty() { "?" } else { item }.to_string(),
                json_i32(m.get("qty"), 0),
                json_str(m.get("bx")).to_string(),
            ));
        }
    }
    out
}

// ---- Formatting helpers (1:1 parity with Overlay.cs) ----

fn fmt_num(v: f64) -> String {
    if !v.is_finite() {
        return "0".to_string();
    }
    fmt_num_apostrophe(v.round() as i64)
}

fn fmt_big(v: f64) -> String {
    if !v.is_finite() {
        return "0".to_string();
    }
    let av = v.abs();
    let sgn = if v < 0.0 { "-" } else { "" };
    if av >= 1e6 {
        format!("{sgn}{:.2} M", av / 1e6)
    } else if av >= 1e4 {
        format!("{sgn}{} k", (av / 1e3).round() as i64)
    } else {
        format!("{sgn}{}", fmt_num(av))
    }
}

fn fmt_one_dec(v: f64) -> String {
    let r = (v * 10.0).round() / 10.0;
    if (r - r.round()).abs() < 1e-6 {
        format!("{}", r.round() as i64)
    } else {
        format!("{r:.1}")
    }
}

fn fmt_eta(sec: f32) -> String {
    let s = sec.round().max(0.0) as u64;
    let m = s / 60;
    let r = s % 60;
    if m > 0 {
        format!("{m}:{r:02}")
    } else {
        format!("{r}s")
    }
}

fn fmt_dist(m: f64) -> String {
    let v = m.max(0.0);
    if v >= 1e9 {
        format!("{:.1} Gm", v / 1e9)
    } else if v >= 1e6 {
        format!("{:.1} Mm", v / 1e6)
    } else if v >= 1e5 {
        format!("{} km", (v / 1e3).round() as i64)
    } else if v >= 1e3 {
        format!("{:.1} km", v / 1e3)
    } else {
        format!("{} m", v.round() as i64)
    }
}

fn fmt_alt(m: f32) -> String {
    if m.abs() >= 1000.0 {
        format!("{:.1} km", m / 1000.0)
    } else {
        format!("{} m", m.round() as i64)
    }
}

fn fmt_speed(ms: f32, unit: &str) -> String {
    let v = ms.max(0.0);
    if v >= 3_000_000.0 {
        format!("{:.2} c", f64::from(v) / 299_792_458.0)
    } else if unit == "ms" {
        format!("{} m/s", v.round() as i64)
    } else {
        format!("{} km/h", fmt_num(f64::from(v) * 3.6))
    }
}

fn fmt_cd(ends_ms: i64) -> String {
    if ends_ms <= 0 {
        return String::new();
    }
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let rem = ends_ms.saturating_sub(now_ms) / 1000;
    if rem < -300 {
        return String::new();
    }
    if rem <= 0 {
        return "0:00".to_string();
    }
    let h = rem / 3600;
    let m = (rem % 3600) / 60;
    let s = rem % 60;
    if h > 0 {
        format!("{h}h {m:02}m")
    } else {
        format!("{m}:{s:02}")
    }
}

fn format_srv_bad(lang: Lang, fps_opt: Option<f32>) -> String {
    if let Some(fps) = fps_opt.filter(|v| v.is_finite()) {
        let fps_s = format!("{}", fps.round() as i64);
        tf(lang, "ov_srv_bad", &[&fps_s])
    } else {
        let tmpl = t_or(lang, "ov_srv_bad");
        tmpl.split(" · ").next().unwrap_or(tmpl).trim().to_string()
    }
}

fn format_picker_subtitle(sh: &str, stop_count: usize, profit: f64, lang: Lang) -> String {
    let sc_s = stop_count.to_string();
    let sub_stops = tf(lang, "ov_nstops", &[&sc_s]);
    let mut parts: Vec<String> = Vec::with_capacity(3);
    let sh_t = sh.trim();
    if !sh_t.is_empty() {
        parts.push(sh_t.to_string());
    }
    parts.push(sub_stops);
    if profit > 0.0 {
        parts.push(format!("+{} aUEC", fmt_big(profit)));
    }
    parts.join(" · ")
}

fn format_cargo_scu_meta(
    cm: &Map<String, Value>,
    seq_all: &[&Map<String, Value>],
    eff_stage: usize,
) -> (i64, i64, String) {
    let loaded_scu: i64 = if !seq_all.is_empty() {
        seq_all
            .iter()
            .take(eff_stage)
            .map(|q| i64::from(json_i32(q.get("scu"), 0).max(0)))
            .sum()
    } else {
        i64::from(json_i32(cm.get("used"), 0).max(0))
    };
    let cap_scu = i64::from(json_i32(cm.get("cap"), 0).max(0));
    let meta_s = format!(
        "{} / {} SCU",
        fmt_num_apostrophe(loaded_scu),
        fmt_num_apostrophe(cap_scu)
    );
    (loaded_scu, cap_scu, meta_s)
}

fn hash_json_value<H: Hasher>(v: &Value, state: &mut H, depth: u8) {
    if depth == 0 {
        0xff_u8.hash(state);
        return;
    }
    match v {
        Value::Null => 0_u8.hash(state),
        Value::Bool(b) => {
            1_u8.hash(state);
            b.hash(state);
        }
        Value::Number(n) => {
            2_u8.hash(state);
            if let Some(i) = n.as_i64() {
                0_u8.hash(state);
                i.hash(state);
            } else if let Some(u) = n.as_u64() {
                1_u8.hash(state);
                u.hash(state);
            } else if let Some(f) = n.as_f64() {
                2_u8.hash(state);
                f.to_bits().hash(state);
            }
        }
        Value::String(s) => {
            3_u8.hash(state);
            s.hash(state);
        }
        Value::Array(arr) => {
            4_u8.hash(state);
            arr.len().hash(state);
            for item in arr {
                hash_json_value(item, state, depth - 1);
            }
        }
        Value::Object(map) => {
            5_u8.hash(state);
            map.len().hash(state);
            for (k, val) in map {
                k.hash(state);
                hash_json_value(val, state, depth - 1);
            }
        }
    }
}

fn hash_cargo_map(cm: &Map<String, Value>) -> u64 {
    let mut hasher = DefaultHasher::new();
    for key in ["kind", "maxH", "bays", "blocks", "seq", "stops"] {
        key.hash(&mut hasher);
        match cm.get(key) {
            Some(v) => {
                1_u8.hash(&mut hasher);
                hash_json_value(v, &mut hasher, 16);
            }
            None => 0_u8.hash(&mut hasher),
        }
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::OverlayTheme;
    use crate::state::sample_test_data;
    use cd_core::telemetry::TelemetryContract;
    use serde_json::json;

    fn assert_valid_render(rendered: &RenderedOverlay, expect_w: u32) {
        assert_eq!(rendered.width, expect_w);
        assert!(rendered.height >= 34);
        let expected_len = (rendered.width as usize) * (rendered.height as usize) * 4;
        assert_eq!(rendered.rgba_premul.len(), expected_len);
        assert_eq!(rendered.bgra_premul.len(), expected_len);

        let mut non_empty = 0usize;
        let (rgba_px, _) = rendered.rgba_premul.as_chunks::<4>();
        let (bgra_px, _) = rendered.bgra_premul.as_chunks::<4>();
        for (rgba, bgra) in rgba_px.iter().zip(bgra_px.iter()) {
            // Verify premultiplied invariant (R,G,B <= A) and exact R<->B swap
            let a = rgba[3];
            assert!(rgba[0] <= a && rgba[1] <= a && rgba[2] <= a);
            assert_eq!(bgra, &[rgba[2], rgba[1], rgba[0], rgba[3]]);
            if a > 0 {
                non_empty += 1;
            }
        }
        assert!(non_empty > 500, "rendered overlay should have visible pixels");
    }

    #[test]
    fn renders_all_modes_dark_and_light() {
        let mut renderer = OverlayRenderer::new();
        let auto_load = AutoLoadCache::default();

        for theme in [OverlayTheme::Dark, OverlayTheme::Light] {
            // 1. Zen HUD (36 px single line, width 468)
            let (tel, data) = sample_test_data(1);
            let zen_snap = OverlaySnapshot {
                theme,
                zen: true,
                locked: true,
                tel: Some(tel),
                data,
                ..OverlaySnapshot::default()
            };
            let out = renderer.render(&zen_snap, &auto_load, 1.0, 900);
            assert_valid_render(&out, 468);
            assert_eq!(out.height, 36);
            assert!(out.hit_zones.is_empty());

            // 2. Escape Combat Strip
            let (mut tel, data) = sample_test_data(0);
            tel.hit = true;
            tel.misl = true;
            tel.shield_faces = vec![85, 42, 18, 92];
            tel.boost_pct = Some(64);
            tel.decoy = Some(12);
            tel.noise = Some(4);
            let esc_snap = OverlaySnapshot {
                theme,
                locked: true,
                tel: Some(tel),
                data,
                ..OverlaySnapshot::default()
            };
            let out = renderer.render(&esc_snap, &auto_load, 1.0, 900);
            assert_valid_render(&out, 388);

            // 3. Mining / Salvage Compact (+ pinned ores, width 328)
            let (mut tel, mut data) = sample_test_data(0);
            tel.phase = "mining".to_string();
            tel.loc = "Lyria".to_string();
            data["pinnedOres"] = json!([
                { "n": "Quantanium", "s": 42.5 },
                { "n": "Bexalite", "s": 28.0 },
                { "n": "Taranite", "s": 19.2 }
            ]);
            let mine_snap = OverlaySnapshot {
                theme,
                locked: false,
                tel: Some(tel),
                data,
                ..OverlaySnapshot::default()
            };
            let out = renderer.render(&mine_snap, &auto_load, 1.0, 900);
            assert_valid_render(&out, 328);
            assert!(out.hit_zones.iter().any(|h| h.cmd == "lock"));

            // 4. Orbit Card (unlocked -> lock, grid_toggle, prev, replan, next, picker)
            let (mut tel, data) = sample_test_data(0);
            tel.contract = Some(TelemetryContract {
                id: "c-1".to_string(),
                rev: 1,
                title: "Haul Medical Supplies".to_string(),
                giver: "Covalex".to_string(),
                obj: "Deliver 24 SCU Medical Supplies to Baijini Point".to_string(),
                objs: vec!["Confirm unload at freight elevator".to_string()],
                done: 1,
                total: 2,
                ends_ms: 0,
            });
            tel.vtol = Some(true);
            tel.doors_locked = Some(false);
            let orbit_snap = OverlaySnapshot {
                theme,
                locked: false,
                zone: "custom".to_string(),
                note: Some("Demo telemetry connected".to_string()),
                tel: Some(tel),
                data,
                ..OverlaySnapshot::default()
            };
            let out = renderer.render(&orbit_snap, &auto_load, 1.0, 1000);
            assert_valid_render(&out, 388);
            for expected_cmd in ["lock", "grid_toggle", "reset_pos", "prev", "replan", "next", "picker"] {
                assert!(
                    out.hit_zones.iter().any(|h| h.cmd == expected_cmd),
                    "missing hit zone '{expected_cmd}' in Orbit Card ({theme:?})"
                );
            }

            // 5. Quantum Card
            let (tel, data) = sample_test_data(1);
            let qt_snap = OverlaySnapshot {
                theme,
                locked: true,
                tel: Some(tel),
                data,
                ..OverlaySnapshot::default()
            };
            let out = renderer.render(&qt_snap, &auto_load, 1.0, 1000);
            assert_valid_render(&out, 388);

            // 6. Route Picker
            let (tel, data) = sample_test_data(0);
            let pick_snap = OverlaySnapshot {
                theme,
                locked: false,
                picker: true,
                picker_sel: 1,
                tel: Some(tel),
                data,
                ..OverlaySnapshot::default()
            };
            let out = renderer.render(&pick_snap, &auto_load, 1.0, 1000);
            assert_valid_render(&out, 388);
            assert!(out.hit_zones.iter().any(|h| h.cmd == "pick" && h.id == "demo-1"));
            assert!(out.hit_zones.iter().any(|h| h.cmd == "picker"));

            // 7. 3D Cargo Grid (C2 Hercules deck) across all 3 cameras & stages 0..=2
            let (tel, data) = sample_test_data(2);
            for cam in 0..3_u8 {
                for stage in 0..=2_usize {
                    let grid_snap = OverlaySnapshot {
                        theme,
                        locked: false,
                        grid_manual: true,
                        grid_stage: stage,
                        grid_stage_manual: true,
                        grid_cam: cam,
                        tel: Some(tel.clone()),
                        data: data.clone(),
                        ..OverlaySnapshot::default()
                    };
                    let out = renderer.render(&grid_snap, &auto_load, 1.0, 1000);
                    assert_valid_render(&out, 388);
                    assert!(out.hit_zones.iter().any(|h| h.cmd == "lock"));
                    assert!(out.hit_zones.iter().any(|h| h.cmd == "grid_cam"));
                    assert!(out.hit_zones.iter().any(|h| h.cmd == "grid_stage"));
                }
            }

            // 8. 3D Hull C Spindle across all 3 cameras & stages
            let (tel, data) = sample_test_data(3);
            for cam in 0..3_u8 {
                for stage in [0_usize, 2, 3] {
                    let hull_snap = OverlaySnapshot {
                        theme,
                        locked: false,
                        grid_manual: true,
                        grid_stage: stage,
                        grid_stage_manual: true,
                        grid_cam: cam,
                        tel: Some(tel.clone()),
                        data: data.clone(),
                        ..OverlaySnapshot::default()
                    };
                    let out = renderer.render(&hull_snap, &auto_load, 1.0, 1000);
                    assert_valid_render(&out, 388);
                    assert!(out.hit_zones.iter().any(|h| h.cmd == "grid_cam"));
                    assert!(out.hit_zones.iter().any(|h| h.cmd == "grid_stage"));
                }
            }
        }
    }

    #[test]
    fn renders_caterpillar_multi_bay_and_oled_hit_zones() {
        let mut renderer = OverlayRenderer::new();
        let auto_load = AutoLoadCache::default();
        let (mut tel, mut data) = sample_test_data(2);
        tel.ship = "Drake Caterpillar".to_string();
        data["cargoMap"] = json!({
            "id": "demo-cat",
            "ship": "Drake Caterpillar",
            "kind": "cat",
            "used": 192,
            "cap": 576,
            "maxH": 3,
            "bays": [
                { "w": 4, "l": 4, "h": 3, "lbl": "NOSE" },
                { "w": 6, "l": 6, "h": 3, "lbl": "M4" },
                { "w": 6, "l": 6, "h": 3, "lbl": "M3" },
                { "w": 6, "l": 6, "h": 3, "lbl": "M2" },
                { "w": 6, "l": 6, "h": 3, "lbl": "M1" }
            ],
            "blocks": [
                [1, 0, 0, 0, 2, 2, 4, 32, 1, 1],
                [2, 0, 0, 0, 2, 2, 4, 32, 2, 2]
            ],
            "seq": [
                { "s": 1, "item": "Laranite", "scu": 96, "bx": "3x32", "pos": "M4", "dest": "Lorville" },
                { "s": 2, "item": "Titanium", "scu": 96, "bx": "3x32", "pos": "M3", "dest": "Lorville" }
            ]
        });

        let base_snap = OverlaySnapshot {
            oled: true,
            oled_shift: (0, 0),
            locked: false,
            grid_manual: true,
            grid_stage: 1,
            grid_stage_manual: true,
            tel: Some(tel.clone()),
            data: data.clone(),
            ..OverlaySnapshot::default()
        };
        let base_out = renderer.render(&base_snap, &auto_load, 1.25, 1200);
        assert_valid_render(&base_out, (388.0 * 1.25_f32).round() as u32);

        let snap = OverlaySnapshot {
            oled_shift: (2, 1),
            ..base_snap.clone()
        };
        let out = renderer.render(&snap, &auto_load, 1.25, 1200);
        assert_valid_render(&out, (388.0 * 1.25_f32).round() as u32);

        // Every emitted hit zone must be shifted into rendered window-local coordinates.
        assert_eq!(out.hit_zones.len(), base_out.hit_zones.len());
        for (base_hz, shifted_hz) in base_out.hit_zones.iter().zip(out.hit_zones.iter()) {
            assert_eq!(base_hz.cmd, shifted_hz.cmd);
            assert_eq!(base_hz.id, shifted_hz.id);
            assert!((shifted_hz.x - (base_hz.x + 2.0)).abs() < 1e-4);
            assert!((shifted_hz.y - (base_hz.y + 1.0)).abs() < 1e-4);
            assert!((shifted_hz.w - base_hz.w).abs() < 1e-4);
            assert!((shifted_hz.h - base_hz.h).abs() < 1e-4);
        }

        // Raw window-local pointer coords hit the shifted rect directly (both via raw
        // `HitZone::contains` as Win32/Linux backends do and via `OverlaySnapshot::hit_test`
        // without double-subtracting `oled_shift`).
        let base_cam = base_out
            .hit_zones
            .iter()
            .find(|h| h.cmd == "grid_cam")
            .expect("baseline grid_cam hit zone present");
        let cam_hz = out
            .hit_zones
            .iter()
            .find(|h| h.cmd == "grid_cam")
            .expect("shifted grid_cam hit zone present");
        let raw_top_left_x = base_cam.x + 2.0;
        let raw_top_left_y = base_cam.y + 1.0;
        assert!(cam_hz.contains(raw_top_left_x, raw_top_left_y));
        assert!(!cam_hz.contains(base_cam.x, base_cam.y));
        assert_eq!(
            snap.hit_test(&out.hit_zones, raw_top_left_x, raw_top_left_y)
                .map(|z| z.cmd.as_str()),
            Some("grid_cam")
        );
        assert!(snap
            .hit_test(&out.hit_zones, base_cam.x, base_cam.y)
            .is_none());

        // Negative OLED shift also offsets early-return views (e.g. mining lock pill).
        let mut mine_tel = tel;
        mine_tel.phase = "mining".to_string();
        let mine_base = OverlaySnapshot {
            oled: true,
            oled_shift: (0, 0),
            locked: false,
            grid_manual: false,
            tel: Some(mine_tel),
            data,
            ..OverlaySnapshot::default()
        };
        let mine_shifted = OverlaySnapshot {
            oled_shift: (-2, -1),
            ..mine_base.clone()
        };
        let mb_out = renderer.render(&mine_base, &auto_load, 1.0, 900);
        let ms_out = renderer.render(&mine_shifted, &auto_load, 1.0, 900);
        let mb_lock = mb_out
            .hit_zones
            .iter()
            .find(|h| h.cmd == "lock")
            .expect("mining baseline lock pill");
        let ms_lock = ms_out
            .hit_zones
            .iter()
            .find(|h| h.cmd == "lock")
            .expect("mining shifted lock pill");
        assert!((ms_lock.x - (mb_lock.x - 2.0)).abs() < 1e-4);
        assert!((ms_lock.y - (mb_lock.y - 1.0)).abs() < 1e-4);
    }

    #[test]
    fn grid_cache_reuses_stage_pixmap_across_identical_renders() {
        let mut renderer = OverlayRenderer::new();
        let auto_load = AutoLoadCache::default();
        let (tel, data) = sample_test_data(2);
        let snap = OverlaySnapshot {
            locked: false,
            grid_manual: true,
            grid_stage: 2,
            grid_stage_manual: true,
            grid_cam: 0,
            cm_rev: 7,
            tel: Some(tel),
            data,
            ..OverlaySnapshot::default()
        };
        let r1 = renderer.render(&snap, &auto_load, 1.0, 1000);
        assert!(renderer.grid_cache.is_some());
        let r2 = renderer.render(&snap, &auto_load, 1.0, 1000);
        assert_eq!(r1.rgba_premul, r2.rgba_premul);
        assert_eq!(r1.bgra_premul, r2.bgra_premul);
    }

    #[test]
    fn embedded_inter_fonts_decompress_and_draw_vector_face_labels() {
        let ttfs = decompressed_embedded_fonts();
        assert_eq!(ttfs.len(), 3, "all three Inter WOFF2 weights must decompress");
        for ttf in ttfs {
            assert!(ttf.len() > 10_000, "decompressed TTF unexpectedly small");
        }

        let mut renderer = OverlayRenderer::new();
        let mut pm = Pixmap::new(64, 64).expect("64x64 pixmap");
        let xform = Transform::from_row(0.866, 0.5, -0.5, 0.866, 32.0, 32.0);
        draw_transformed_label(
            &mut pm,
            None,
            &mut renderer.font_sys,
            &mut renderer.swash_cache,
            &renderer.font_family,
            14.0,
            "32",
            (255, 255, 255, 255),
            xform,
        );
        let (pxs, _) = pm.data().as_chunks::<4>();
        let lit = pxs.iter().filter(|p| p[3] > 0).count();
        assert!(lit > 20, "rotated 3D crate face label must render visible pixels");
    }

    #[test]
    fn renders_all_languages_and_on_foot_environment_chips() {
        let mut renderer = OverlayRenderer::new();
        let auto_load = AutoLoadCache::default();
        for lang in [Lang::De, Lang::En, Lang::Fr] {
            let (mut tel, data) = sample_test_data(0);
            tel.in_ship = false;
            tel.phase = "ground".to_string();
            tel.o2_pct = Some(28);
            tel.ext_temp = Some(-110);
            tel.grav = Some(0.32);
            tel.breathable = Some(false);
            tel.rad_rate = Some(2.4);
            let snap = OverlaySnapshot {
                lang,
                locked: true,
                autohide: false,
                tel: Some(tel),
                data,
                ..OverlaySnapshot::default()
            };
            let out = renderer.render(&snap, &auto_load, 1.0, 900);
            assert_valid_render(&out, 388);
        }
    }

    #[test]
    fn ship_bar_cells_sit_flush_with_right_edge_across_dpi_and_counts() {
        for k in [1.0_f32, 1.25, 1.5, 2.0] {
            let pad = (14.0 * k).round();
            let wf = (W_CARD * k).round();
            let w = wf - 2.0 * pad;
            let gap = (6.0 * k).round();
            for count in 1..=4_usize {
                let mut prev_end: Option<f32> = None;
                for ci in 0..count {
                    let (cx, cw) = ship_bar_cell_span(pad, w, gap, ci, count);
                    if let Some(pe) = prev_end {
                        assert!(
                            ((cx - pe) - gap).abs() < 1e-4,
                            "gap mismatch at k={k} count={count} ci={ci}: {}",
                            cx - pe
                        );
                    } else {
                        assert!((cx - pad).abs() < 1e-4);
                    }
                    prev_end = Some(cx + cw);
                }
                assert!(
                    (prev_end.unwrap() - (pad + w)).abs() < 1e-4,
                    "right edge overhang at k={k} count={count}: end={:?} vs {}",
                    prev_end,
                    pad + w
                );
            }
        }
    }

    #[test]
    fn vector_stepper_chevrons_and_rotate_icons_are_symmetric_and_crisp() {
        // 22x22 stage stepper chevrons centered at (11, 11) must be balanced and vertically centered
        let mut left_pm = Pixmap::new(22, 22).expect("22x22 left");
        let mut right_pm = Pixmap::new(22, 22).expect("22x22 right");
        draw_stepper_chevron(&mut left_pm, 11.0, 11.0, false, (240, 240, 245), 1.0);
        draw_stepper_chevron(&mut right_pm, 11.0, 11.0, true, (240, 240, 245), 1.0);

        let stats = |pm: &Pixmap, dim: usize| -> (usize, f32, f32) {
            let mut lit = 0usize;
            let mut sum_a = 0.0_f32;
            let mut sum_x = 0.0_f32;
            let mut sum_y = 0.0_f32;
            for y in 0..dim {
                for x in 0..dim {
                    let a = pm.data()[(y * dim + x) * 4 + 3];
                    if a > 0 {
                        lit += 1;
                        let af = f32::from(a);
                        sum_a += af;
                        sum_x += (x as f32 + 0.5) * af;
                        sum_y += (y as f32 + 0.5) * af;
                    }
                }
            }
            (lit, sum_x / sum_a.max(1.0), sum_y / sum_a.max(1.0))
        };

        let (left_lit, lx, ly) = stats(&left_pm, 22);
        let (right_lit, rx, ry) = stats(&right_pm, 22);
        assert!(left_lit >= 12, "left chevron too faint: {left_lit}");
        assert_eq!(left_lit, right_lit, "left and right chevrons must have equal pixel mass");
        assert!((ly - 11.0).abs() < 0.15, "left chevron vertical center off: {ly}");
        assert!((ry - 11.0).abs() < 0.15, "right chevron vertical center off: {ry}");
        assert!(
            ((lx + rx) * 0.5 - 11.0).abs() < 0.15,
            "left/right chevron horizontal centers not mirrored around 11.0: {lx} vs {rx}"
        );

        // Clockwise & counter-clockwise 3D rotate icons must render cleanly and mirror each other
        let mut cw_pm = Pixmap::new(16, 16).expect("16x16 cw");
        let mut ccw_pm = Pixmap::new(16, 16).expect("16x16 ccw");
        draw_rotate_icon(&mut cw_pm, 8.0, 8.0, 3.4, true, (200, 200, 210), 1.0);
        draw_rotate_icon(&mut ccw_pm, 8.0, 8.0, 3.4, false, (200, 200, 210), 1.0);
        let (cw_lit, cwx, cwy) = stats(&cw_pm, 16);
        let (ccw_lit, ccwx, ccwy) = stats(&ccw_pm, 16);
        assert!(cw_lit >= 20, "rotate icon too faint: {cw_lit}");
        assert_eq!(cw_lit, ccw_lit);
        assert!((cwy - ccwy).abs() < 0.15);
        assert!(((cwx + ccwx) * 0.5 - 8.0).abs() < 0.15);
    }

    #[test]
    fn inline_vector_right_arrow_measures_and_aligns_to_cap_midline() {
        let mut renderer = OverlayRenderer::new();
        let w_no_space = measure_plain_width(&mut renderer.font_sys, &renderer.font_family, 12.0, true, "Jump");
        let w_trailing = measure_plain_width(&mut renderer.font_sys, &renderer.font_family, 12.0, true, "Jump ");
        assert!(
            w_trailing > w_no_space + 1.0,
            "trailing space width must be preserved before inline arrow ({w_trailing} vs {w_no_space})"
        );

        let w_arrow_str = measure_text_width(
            &mut renderer.font_sys,
            &renderer.font_family,
            12.0,
            true,
            "H → H",
        );
        let w_h_left = measure_plain_width(&mut renderer.font_sys, &renderer.font_family, 12.0, true, "H ");
        let w_h_right = measure_plain_width(&mut renderer.font_sys, &renderer.font_family, 12.0, true, " H");
        assert!((w_arrow_str - (w_h_left + inline_arrow_advance(12.0) + w_h_right)).abs() < 0.01);

        let mut pm = Pixmap::new(96, 24).expect("96x24 pixmap");
        draw_text_aligned(
            &mut pm,
            None,
            &mut renderer.font_sys,
            &mut renderer.swash_cache,
            &renderer.font_family,
            12.0,
            true,
            "H → H",
            (255, 255, 255, 255),
            4.0,
            2.0,
            88.0,
            20.0,
            TextAlign::Left,
        );

        // Compute vertical midpoint of left 'H' pixels vs vector arrow pixels
        let h_x_max = (4.0 + w_h_left).floor() as usize;
        let arr_x0 = (4.0 + w_h_left).floor() as usize;
        let arr_x1 = (4.0 + w_h_left + inline_arrow_advance(12.0)).ceil() as usize;
        let y_mid = |x0: usize, x1: usize| -> (usize, f32) {
            let mut min_y = usize::MAX;
            let mut max_y = 0usize;
            let mut count = 0usize;
            for y in 0..24_usize {
                for x in x0..x1.min(96) {
                    if pm.data()[(y * 96 + x) * 4 + 3] > 64 {
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                        count += 1;
                    }
                }
            }
            (count, (min_y as f32 + max_y as f32) * 0.5)
        };
        let (h_cnt, h_mid) = y_mid(4, h_x_max);
        let (a_cnt, a_mid) = y_mid(arr_x0, arr_x1);
        assert!(h_cnt >= 10, "expected visible 'H' glyph pixels");
        assert!(a_cnt >= 8, "expected visible inline vector arrow pixels");
        assert!(
            (h_mid - a_mid).abs() <= 1.2,
            "inline arrow midline ({a_mid}) must align to cap-height midline ({h_mid})"
        );

        // End-to-end render across cross-system header pill, Jump row, Zen HUD, and 3D leg footer
        let auto_load = AutoLoadCache::default();
        let (mut tel, mut data) = sample_test_data(0);
        data["active"]["step"] = json!(1); // Target stop = Endgame (Pyro) while at Pyro Gateway (Stanton)
        tel.server_fps = None;
        tel.server_health.clear();
        let cross_orbit = OverlaySnapshot {
            locked: true,
            tel: Some(tel.clone()),
            data: data.clone(),
            ..OverlaySnapshot::default()
        };
        assert_valid_render(&renderer.render(&cross_orbit, &auto_load, 1.0, 900), 388);

        let cross_zen = OverlaySnapshot {
            zen: true,
            locked: true,
            tel: Some(tel),
            data,
            ..OverlaySnapshot::default()
        };
        let zen_out = renderer.render(&cross_zen, &auto_load, 1.0, 900);
        assert_valid_render(&zen_out, 468);
        assert_eq!(zen_out.height, 36);
    }

    #[test]
    fn zen_and_mining_escape_mode_overrides_render_full_escape_strip() {
        let mut renderer = OverlayRenderer::new();
        let auto_load = AutoLoadCache::default();

        // Zen + Escape: must render 388px Escape Shield Strip, never 36px Zen HUD
        let (mut tel, data) = sample_test_data(0);
        tel.hit = true;
        tel.shield_faces = vec![40, 80, 15, 90];
        let zen_esc = OverlaySnapshot {
            zen: true,
            locked: true,
            tel: Some(tel),
            data,
            ..OverlaySnapshot::default()
        };
        let out_zen = renderer.render(&zen_esc, &auto_load, 1.0, 900);
        assert_valid_render(&out_zen, 388);
        assert!(out_zen.height > 80, "escape strip must override 36px zen HUD, got {}", out_zen.height);

        // Mining + Escape: must use W_CARD (388px), NOT W_COMPACT (328px)
        let (mut tel_m, data_m) = sample_test_data(0);
        tel_m.phase = "mining".to_string();
        tel_m.misl = true;
        let mine_esc = OverlaySnapshot {
            locked: true,
            tel: Some(tel_m),
            data: data_m,
            ..OverlaySnapshot::default()
        };
        let out_mine = renderer.render(&mine_esc, &auto_load, 1.0, 900);
        assert_valid_render(&out_mine, 388);

        // Mining + ESC-drag while locked: must NOT emit an inverted "lock" ("Sperren") button,
        // and must emit "reset_pos" when zone == "custom"
        let (mut tel_d, data_d) = sample_test_data(0);
        tel_d.phase = "mining".to_string();
        tel_d.in_menu = true;
        let mine_drag = OverlaySnapshot {
            locked: true,
            autohide: false,
            zone: "custom".to_string(),
            tel: Some(tel_d),
            data: data_d,
            ..OverlaySnapshot::default()
        };
        assert!(mine_drag.esc_drag());
        let out_drag = renderer.render(&mine_drag, &auto_load, 1.0, 900);
        assert_valid_render(&out_drag, 328);
        assert!(
            !out_drag.hit_zones.iter().any(|h| h.cmd == "lock"),
            "mining ESC-drag must never show inverted lock button"
        );
        assert!(
            out_drag.hit_zones.iter().any(|h| h.cmd == "reset_pos"),
            "mining ESC-drag in custom zone should show reset_pos button"
        );
    }

    #[test]
    fn twelve_commodity_stop_truncates_inside_max_h_and_keeps_footer_and_inbounds_hits() {
        let mut renderer = OverlayRenderer::new();
        let auto_load = AutoLoadCache::default();
        let (mut tel, mut data) = sample_test_data(0);
        tel.phase = "ground".to_string();
        tel.loc = "Baijini Point".to_string();
        tel.landed = Some(true);
        let buys: Vec<Value> = (1..=12)
            .map(|i| {
                json!({
                    "item": format!("Commodity-{i:02}"),
                    "qty": 32 * i,
                    "price": 1000 + i * 100,
                    "bx": "4x32 + 2x16 + 1x8"
                })
            })
            .collect();
        data["active"]["stops"][0]["buy"] = Value::Array(buys);

        for lang in [Lang::De, Lang::En, Lang::Fr] {
            let snap = OverlaySnapshot {
                lang,
                locked: false,
                tel: Some(tel.clone()),
                data: data.clone(),
                ..OverlaySnapshot::default()
            };
            let max_h = 460_u32;
            let out = renderer.render(&snap, &auto_load, 1.0, max_h);
            assert_valid_render(&out, 388);
            assert!(
                out.height <= max_h,
                "rendered height {} exceeded max_h {max_h}",
                out.height
            );
            // Action buttons and footer picker link must remain present & clickable
            for cmd in ["prev", "replan", "next", "picker"] {
                assert!(
                    out.hit_zones.iter().any(|h| h.cmd == cmd),
                    "truncated 12-commodity stop lost '{cmd}' button ({lang:?})"
                );
            }
            // Every hit zone must lie strictly within 0..width x 0..height
            for hz in &out.hit_zones {
                assert!(
                    hz.x >= 0.0
                        && hz.y >= 0.0
                        && hz.x + hz.w <= out.width as f32
                        && hz.y + hz.h <= out.height as f32,
                    "out-of-bounds hit zone {hz:?} for {}x{}",
                    out.width,
                    out.height
                );
            }
        }
    }

    #[test]
    fn cap_zero_formats_zero_of_zero_and_i64_loaded_scu_never_overflows() {
        let cm_zero = json!({
            "kind": "deck",
            "used": 0,
            "cap": 0,
            "bays": [{ "w": 4, "l": 4, "h": 2, "lbl": "Main" }],
            "blocks": [],
            "seq": []
        });
        let map_z = cm_zero.as_object().expect("zero map");
        let (loaded, cap, meta) = format_cargo_scu_meta(map_z, &[], 0);
        assert_eq!((loaded, cap), (0, 0));
        assert_eq!(meta, "0 / 0 SCU");

        // Sum of two i32::MAX SCU entries must not overflow i32
        let s1 = json!({ "s": 1, "item": "Scrap", "scu": i32::MAX });
        let s2 = json!({ "s": 2, "item": "Gold", "scu": i32::MAX });
        let seq_refs = vec![
            s1.as_object().expect("s1"),
            s2.as_object().expect("s2"),
        ];
        let (loaded_big, cap_big, _) = format_cargo_scu_meta(map_z, &seq_refs, 2);
        assert_eq!(loaded_big, i64::from(i32::MAX) * 2);
        assert_eq!(cap_big, 0);

        // Full render with cap: 0 must not divide by zero or panic
        let mut renderer = OverlayRenderer::new();
        let auto_load = AutoLoadCache::default();
        let (tel, mut data) = sample_test_data(2);
        data["cargoMap"] = cm_zero;
        let snap = OverlaySnapshot {
            locked: false,
            grid_override: Some(true),
            tel: Some(tel),
            data,
            ..OverlaySnapshot::default()
        };
        let out = renderer.render(&snap, &auto_load, 1.0, 900);
        assert_valid_render(&out, 388);
    }

    #[test]
    fn grid_cache_key_cm_hash_invalidates_when_cargo_map_contents_change() {
        let mut renderer = OverlayRenderer::new();
        let auto_load = AutoLoadCache::default();
        let (tel, data1) = sample_test_data(2);
        let mut data2 = data1.clone();
        // Keep cm_rev, id, used, and blocks.len() IDENTICAL, but change a crate commodity & position
        data2["cargoMap"]["seq"][0]["item"] = json!("Quantanium");
        data2["cargoMap"]["blocks"][0] = json!([0, 0, 0, 9, 2, 2, 4, 32, 1, 1]);

        let h1 = hash_cargo_map(data1["cargoMap"].as_object().expect("cm1"));
        let h2 = hash_cargo_map(data2["cargoMap"].as_object().expect("cm2"));
        assert_ne!(h1, h2, "cm_hash must change when blocks/seq change");

        let snap1 = OverlaySnapshot {
            locked: false,
            grid_manual: true,
            grid_stage: 2,
            grid_stage_manual: true,
            cm_rev: 42,
            tel: Some(tel.clone()),
            data: data1,
            ..OverlaySnapshot::default()
        };
        let snap2 = OverlaySnapshot {
            data: data2,
            ..snap1.clone()
        };
        let r1 = renderer.render(&snap1, &auto_load, 1.0, 1000);
        let r2 = renderer.render(&snap2, &auto_load, 1.0, 1000);
        assert_ne!(
            r1.rgba_premul, r2.rgba_premul,
            "3D stage cache must re-render when cm_hash changes despite identical cm_rev/id/used/blocks_len"
        );
    }

    #[test]
    fn stage_pills_window_active_stage_and_helper_regressions() {
        // 1. 7-stage load plan: active stage 6 must be visible and clickable in hit_zones
        let mut renderer = OverlayRenderer::new();
        let auto_load = AutoLoadCache::default();
        let (tel, mut data) = sample_test_data(2);
        let seq: Vec<Value> = (1..=7)
            .map(|i| {
                json!({
                    "s": i,
                    "item": format!("Hephaestanite{i}"),
                    "scu": 16,
                    "bx": "2x8",
                    "pos": "MAIN",
                    "dest": "Area18"
                })
            })
            .collect();
        data["cargoMap"]["seq"] = Value::Array(seq);
        let snap = OverlaySnapshot {
            locked: false,
            grid_override: Some(true),
            grid_stage: 6,
            grid_stage_manual: true,
            tel: Some(tel),
            data,
            ..OverlaySnapshot::default()
        };
        let out = renderer.render(&snap, &auto_load, 1.0, 1000);
        assert_valid_render(&out, 388);
        assert!(
            out.hit_zones
                .iter()
                .any(|h| h.cmd == "grid_stage" && h.id == "6"),
            "active stage 6 pill must be visible inside sliding pill window"
        );

        // 2. Server-red label without server_fps omits " · 0" in all 3 languages
        assert_eq!(format_srv_bad(Lang::De, None), "AUFZUG-RISIKO");
        assert_eq!(format_srv_bad(Lang::En, None), "ELEVATOR RISK");
        assert_eq!(format_srv_bad(Lang::Fr, None), "RISQUE ASC.");
        assert_eq!(format_srv_bad(Lang::De, Some(4.2)), "AUFZUG-RISIKO · 4");

        // 3. Picker subtitle omits leading " · " when ship name is empty
        assert_eq!(
            format_picker_subtitle("", 2, 500_000.0, Lang::En),
            "2 stops · +500 k aUEC"
        );
        assert_eq!(format_picker_subtitle("   ", 3, 0.0, Lang::De), "3 Stopps");

        // 4. Zen HUD keeps AUFZUG-RISIKO visible in red even with very long station name & None fps
        let (mut tel_z, mut data_z) = sample_test_data(1);
        tel_z.server_health = "red".to_string();
        tel_z.server_fps = None;
        tel_z.qt_dest = "Extremely Long Pyro Gateway Super Station Orbital Deck Alpha".to_string();
        data_z["active"]["stops"][0]["name"] = json!("Another Very Long Destination Name");
        let zen_red = OverlaySnapshot {
            zen: true,
            locked: true,
            tel: Some(tel_z),
            data: data_z,
            ..OverlaySnapshot::default()
        };
        let out_zr = renderer.render(&zen_red, &auto_load, 1.0, 900);
        assert_valid_render(&out_zr, 468);
        assert_eq!(out_zr.height, 36);
        // Verify red pixels (pal.bad = #e05a5a) appear on the right side of the Zen bar
        let right_red = (340..456_usize)
            .flat_map(|px| (8..28_usize).map(move |py| (px, py)))
            .filter(|&(px, py)| {
                let off = (py * out_zr.width as usize + px) * 4;
                let r = out_zr.rgba_premul[off];
                let g = out_zr.rgba_premul[off + 1];
                let b = out_zr.rgba_premul[off + 2];
                r > 160 && g < 110 && b < 110
            })
            .count();
        assert!(right_red >= 20, "Zen HUD must keep red AUFZUG-RISIKO badge visible on the right");

        // 5. Negative session profit renders red pixels in footer, and shields OFF + 0% QT renders cleanly
        let (mut tel_n, data_n) = sample_test_data(0);
        tel_n.phase = "ground".to_string();
        tel_n.session_profit = Some(-120_000);
        tel_n.shields_on = Some(false);
        tel_n.shield_pct = Some(100);
        tel_n.qt_pct = Some(0);
        tel_n.qt_spool = f32::NAN;
        tel_n.qt_calib = f32::INFINITY;
        let neg_snap = OverlaySnapshot {
            locked: false,
            tel: Some(tel_n),
            data: data_n,
            ..OverlaySnapshot::default()
        };
        let out_neg = renderer.render(&neg_snap, &auto_load, 1.0, 900);
        assert_valid_render(&out_neg, 388);
        // Footer must render negative session profit in pal.bad (red) rather than pal.good (green)
        let foot_y0 = (out_neg.height as usize).saturating_sub(32);
        let foot_y1 = (out_neg.height as usize).saturating_sub(6);
        let foot_red = (14..320_usize)
            .flat_map(|px| (foot_y0..foot_y1).map(move |py| (px, py)))
            .filter(|&(px, py)| {
                let off = (py * out_neg.width as usize + px) * 4;
                let r = out_neg.rgba_premul[off];
                let g = out_neg.rgba_premul[off + 1];
                let b = out_neg.rgba_premul[off + 2];
                r > 160 && g < 110 && b < 110
            })
            .count();
        assert!(foot_red >= 15, "negative session_profit must draw red pixels in footer, got {foot_red}");

        // 6. Picker clamps out-of-range picker_sel and works while locked without inverted Lock button
        let (tel_p, data_p) = sample_test_data(0);
        let pick_locked = OverlaySnapshot {
            locked: true,
            picker: true,
            picker_sel: 99,
            zone: "custom".to_string(),
            tel: Some(tel_p),
            data: data_p,
            ..OverlaySnapshot::default()
        };
        assert!(!pick_locked.eff_locked());
        let out_pick = renderer.render(&pick_locked, &auto_load, 1.0, 900);
        assert_valid_render(&out_pick, 388);
        assert!(out_pick.hit_zones.iter().any(|h| h.cmd == "pick"));
        assert!(
            !out_pick.hit_zones.iter().any(|h| h.cmd == "lock"),
            "locked Route Picker must not emit an inverted 'lock' HitZone"
        );
        assert!(
            !out_pick.hit_zones.iter().any(|h| h.cmd == "reset_pos"),
            "locked Route Picker must not emit a 'reset_pos' HitZone"
        );
        let pick_hz = out_pick
            .hit_zones
            .iter()
            .find(|h| h.cmd == "pick")
            .expect("pick hit zone");
        assert!(
            pick_locked
                .hit_test(&out_pick.hit_zones, pick_hz.x + 4.0, pick_hz.y + 4.0)
                .is_some(),
            "Route Picker must remain clickable even when overlay is locked"
        );
    }

    #[test]
    fn oled_shift_disabled_ignored_and_picker_empty_and_windowed_rows_and_pos_pill_regressions() {
        let mut renderer = OverlayRenderer::new();
        let auto_load = AutoLoadCache::default();

        // 1. oled=false ignores stale oled_shift; oled=true clamps to [-2, 2]
        let (tel, data) = sample_test_data(0);
        let base = OverlaySnapshot {
            oled: false,
            oled_shift: (0, 0),
            locked: false,
            tel: Some(tel.clone()),
            data: data.clone(),
            ..OverlaySnapshot::default()
        };
        let stale_off = OverlaySnapshot {
            oled: false,
            oled_shift: (9, -7),
            ..base.clone()
        };
        let out_base = renderer.render(&base, &auto_load, 1.0, 900);
        let out_stale = renderer.render(&stale_off, &auto_load, 1.0, 900);
        assert_eq!(out_base.hit_zones, out_stale.hit_zones);
        assert_eq!(out_base.rgba_premul, out_stale.rgba_premul);

        let clamped_on = OverlaySnapshot {
            oled: true,
            oled_shift: (9, -7),
            ..base.clone()
        };
        let exact_on = OverlaySnapshot {
            oled: true,
            oled_shift: (2, -2),
            ..base.clone()
        };
        let out_clamped = renderer.render(&clamped_on, &auto_load, 1.0, 900);
        let out_exact = renderer.render(&exact_on, &auto_load, 1.0, 900);
        assert_eq!(out_clamped.hit_zones, out_exact.hit_zones);

        // 2. Empty Route Picker wraps ov_nopins multi-line instead of clipping to 1 line
        let mut empty_data = data.clone();
        empty_data["pins"] = json!([]);
        let empty_pick = OverlaySnapshot {
            lang: Lang::De,
            picker: true,
            locked: false,
            tel: Some(tel.clone()),
            data: empty_data,
            ..OverlaySnapshot::default()
        };
        let out_empty_pick = renderer.render(&empty_pick, &auto_load, 1.0, 900);
        assert_valid_render(&out_empty_pick, 388);
        assert!(
            out_empty_pick.hit_zones.iter().any(|h| h.cmd == "picker"),
            "empty Route Picker must retain Back button"
        );
        // Single-line ov_nopins was 112px (12 top + 28 header + 28 msg + 44 back);
        // wrapped multi-line ov_nopins must grow taller than single-line layout.
        assert!(
            out_empty_pick.height > 112,
            "wrapped ov_nopins should expand picker height past 112px, got {}",
            out_empty_pick.height
        );

        // 3. Route Picker with 6 pins under tight max_h caps rows using sliding window anchored on sel
        //    so Back button always fits and selected pin is always rendered & clickable.
        let mut six_data = data.clone();
        six_data["pins"] = Value::Array(
            (1..=6)
                .map(|i| {
                    json!({
                        "id": format!("pin-{i}"),
                        "title": format!("Station {i} → Outpost {i}"),
                        "ship": "C2 Hercules",
                        "profit": i * 100_000,
                        "stops": [{ "name": "A" }, { "name": "B" }]
                    })
                })
                .collect(),
        );
        let tight_pick = OverlaySnapshot {
            picker: true,
            picker_sel: 5,
            locked: false,
            ship_bar: false,
            tel: Some(tel.clone()),
            data: six_data,
            ..OverlaySnapshot::default()
        };
        let max_h = 260_u32;
        let out_tight = renderer.render(&tight_pick, &auto_load, 1.0, max_h);
        assert_valid_render(&out_tight, 388);
        assert!(out_tight.height <= max_h);
        let pick_ids: Vec<&str> = out_tight
            .hit_zones
            .iter()
            .filter(|h| h.cmd == "pick")
            .map(|h| h.id.as_str())
            .collect();
        assert!(!pick_ids.is_empty() && pick_ids.len() < 6);
        assert!(
            pick_ids.contains(&"pin-6"),
            "sliding window must include selected pin-6, got {pick_ids:?}"
        );
        assert!(
            out_tight.hit_zones.iter().any(|h| h.cmd == "picker"),
            "Back button must remain present and clickable under tight max_h"
        );

        // 4. Partially clipped hit zones under tight max_h are intersected instead of dropped
        let out_clip = renderer.render(&base, &auto_load, 1.0, 140);
        assert_valid_render(&out_clip, 388);
        for hz in &out_clip.hit_zones {
            assert!(
                hz.w > 0.0
                    && hz.h > 0.0
                    && hz.x >= 0.0
                    && hz.y >= 0.0
                    && hz.x + hz.w <= out_clip.width as f32
                    && hz.y + hz.h <= out_clip.height as f32
            );
        }

        // 5. 3D stage step card caps overly long `pos` pill cleanly without panic/overflow
        let (tel_g, mut data_g) = sample_test_data(2);
        data_g["cargoMap"]["seq"][0]["pos"] = json!("NOSE · M4 · M3 · M2 · M1 · UPPER DECK");
        let grid_snap = OverlaySnapshot {
            locked: false,
            grid_manual: true,
            grid_stage: 1,
            grid_stage_manual: true,
            tel: Some(tel_g),
            data: data_g,
            ..OverlaySnapshot::default()
        };
        assert!(renderer.want_cargo_grid(&grid_snap, &auto_load));
        let out_grid = renderer.render(&grid_snap, &auto_load, 1.0, 1000);
        assert_valid_render(&out_grid, 388);
    }

    #[test]
    fn empty_hold_hides_3d_button_and_cross_system_namesake_stop_does_not_match() {
        let mut renderer = OverlayRenderer::new();
        let auto_load = AutoLoadCache::default();

        // 1. Empty cargoMap (bays present, blocks empty, used == 0) must not show 3D toggle button
        //    and must never auto-open the 3D load plan even while landed with ramp open.
        let (tel_empty, mut data_empty) = sample_test_data(2);
        data_empty["cargoMap"]["blocks"] = json!([]);
        data_empty["cargoMap"]["used"] = json!(0);
        let snap_empty = OverlaySnapshot {
            locked: false,
            tel: Some(tel_empty),
            data: data_empty,
            ..OverlaySnapshot::default()
        };
        assert!(!renderer.want_cargo_grid(&snap_empty, &auto_load));
        let out_empty = renderer.render(&snap_empty, &auto_load, 1.0, 1000);
        assert_valid_render(&out_empty, 388);
        assert!(
            !out_empty.hit_zones.iter().any(|h| h.cmd == "grid_toggle"),
            "3D toggle button must be hidden when cargoMap has no blocks and used == 0"
        );

        // 2. Cross-system namesake stop: player is at Pyro Gateway (Stanton), route starts at
        //    Pyro Gateway (Nyx) -> stop_matches_current_loc must return false, so both Stop Card
        //    `here` and 3D Load Plan `at_start_g` reject the wrong-system stop cleanly.
        let tel_stanton_gw = TelemetryState {
            in_game: true,
            in_ship: true,
            phase: "ground".to_string(),
            system: "Stanton".to_string(),
            loc: "Pyro Gateway".to_string(),
            loc_path: vec!["Stanton System".to_string(), "Pyro Gateway".to_string()],
            landed: Some(true),
            ..TelemetryState::default()
        };
        let stop_nyx_gw = json!({
            "name": "Pyro Gateway",
            "place": "Nyx",
            "sys": "Nyx",
            "buy": [{ "item": "Gold", "qty": 32, "price": 5000 }]
        });
        assert!(!stop_matches_current_loc(
            Some(&tel_stanton_gw),
            "Pyro Gateway",
            &stop_nyx_gw
        ));
        let stop_stanton_gw = json!({
            "name": "Pyro Gateway",
            "place": "Stanton",
            "sys": "Stanton",
            "buy": [{ "item": "Gold", "qty": 32, "price": 5000 }]
        });
        assert!(stop_matches_current_loc(
            Some(&tel_stanton_gw),
            "Pyro Gateway",
            &stop_stanton_gw
        ));
    }
}
