//! Overlay runtime snapshot, mode/visibility predicates, hit-zone testing,
//! and realistic built-in demo payloads for in-app overlay testing.

use crate::palette::OverlayTheme;
use cd_core::config::Config;
use cd_core::flightnav::{norm_loc_match, pick_nav_stop_idx, resolve_astro, AutoLoadCache};
use cd_core::i18n::Lang;
use cd_core::telemetry::{StopVisitTracker, TelemetryState};
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct HitZone {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub cmd: String,
    pub id: String,
}

impl HitZone {
    pub fn new(
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        cmd: impl Into<String>,
        id: impl Into<String>,
    ) -> Self {
        Self {
            x,
            y,
            w,
            h,
            cmd: cmd.into(),
            id: id.into(),
        }
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

#[derive(Debug, Clone)]
pub struct OverlaySnapshot {
    // Config flags
    pub theme: OverlayTheme,
    pub opacity: u8,
    pub ship_bar: bool,
    pub ghost: bool,
    pub autohide: bool,
    pub zen: bool,
    pub oled: bool,
    pub zone: String,
    pub speed_unit: String,

    // Runtime state
    pub lang: Lang,
    pub locked: bool,
    pub peeking: bool,
    pub test_mode: bool,
    pub sc_focused: Option<bool>,
    pub picker: bool,
    pub picker_sel: usize,
    pub grid_override: Option<bool>,
    pub grid_manual: bool,
    pub grid_stage: usize,
    pub grid_stage_manual: bool,
    pub grid_cam: u8,
    pub note: Option<String>,
    pub ghost_mul: f64,
    pub oled_dim: bool,
    pub oled_shift: (i32, i32),
    pub cm_rev: u64,
    pub grid_hold_active: bool,

    // Telemetry + route/cargoMap JSON
    pub tel: Option<TelemetryState>,
    pub data: Value,
}

impl Default for OverlaySnapshot {
    fn default() -> Self {
        Self {
            theme: OverlayTheme::Dark,
            opacity: 88,
            ship_bar: true,
            ghost: true,
            autohide: true,
            zen: false,
            oled: false,
            zone: "mid_right".to_string(),
            speed_unit: "kmh".to_string(),
            lang: Lang::En,
            locked: false,
            peeking: false,
            test_mode: false,
            sc_focused: None,
            picker: false,
            picker_sel: 0,
            grid_override: None,
            grid_manual: false,
            grid_stage: 0,
            grid_stage_manual: false,
            grid_cam: 0,
            note: None,
            ghost_mul: 1.0,
            oled_dim: false,
            oled_shift: (0, 0),
            cm_rev: 0,
            grid_hold_active: false,
            tel: None,
            data: Value::Null,
        }
    }
}

impl OverlaySnapshot {
    pub fn from_config(cfg: &Config, lang: Lang) -> Self {
        Self {
            theme: OverlayTheme::from_str_lossy(&cfg.ovl_theme),
            opacity: cfg.ovl_opacity,
            ship_bar: cfg.ovl_ship_bar,
            ghost: cfg.ovl_ghost,
            autohide: cfg.ovl_autohide,
            zen: cfg.ovl_zen,
            oled: cfg.ovl_oled,
            zone: if cfg.ovl_zone.trim().is_empty() {
                "mid_right".to_string()
            } else {
                cfg.ovl_zone.clone()
            },
            speed_unit: if cfg.tel_speed_unit == "ms" {
                "ms".to_string()
            } else {
                "kmh".to_string()
            },
            lang,
            locked: cfg.ovl_locked,
            ..Self::default()
        }
    }

    pub fn phase(&self) -> &str {
        self.tel
            .as_ref()
            .map(|t| {
                let p = t.phase.trim();
                if p.is_empty() {
                    "ground"
                } else {
                    p
                }
            })
            .unwrap_or("ground")
    }

    /// True when the player opened Star Citizen's ESC pause menu while auto-hide is disabled,
    /// temporarily unlocking drag repositioning without toggling the persistent lock setting.
    pub fn esc_drag(&self) -> bool {
        self.tel
            .as_ref()
            .is_some_and(|t| t.in_game && t.in_menu)
            && !self.autohide
    }

    /// Effective click-through lock state (ESC-menu drag and Route Picker temporarily override lock).
    pub fn eff_locked(&self) -> bool {
        self.locked && !self.esc_drag() && !self.picker
    }

    /// True ONLY on actual weapon hit or incoming missile warning in a ship — never in peaceful SCM flight.
    pub fn in_escape_mode(&self) -> bool {
        self.tel
            .as_ref()
            .is_some_and(|t| t.in_ship && (t.hit || t.misl))
    }

    pub fn should_auto_hide(&self) -> bool {
        if self.peeking || self.test_mode {
            return false;
        }
        if !self.autohide || !self.locked {
            return false;
        }
        if self.sc_focused == Some(false) {
            return true;
        }
        let Some(t) = self.tel.as_ref() else {
            return false;
        };
        if !t.in_game || t.in_menu {
            return true;
        }
        if t.in_combat && !self.in_escape_mode() {
            return true;
        }
        false
    }

    pub fn is_auto_load_here(
        &self,
        auto_load: &AutoLoadCache,
        visit_tracker: Option<&StopVisitTracker>,
    ) -> bool {
        let loc_cur = self.tel.as_ref().map(|t| t.loc.trim()).unwrap_or("");
        if let Some(act) = self.data.get("active").and_then(Value::as_object) {
            if let Some(stops) = act.get("stops").and_then(Value::as_array) {
                if !stops.is_empty() {
                    let step = json_usize(act.get("step"), 0).min(stops.len() - 1);
                    let aid = json_str(act.get("id"));
                    let idx = pick_nav_stop_idx(stops, step, self.tel.as_ref(), visit_tracker, aid);
                    if stop_matches_current_loc(self.tel.as_ref(), loc_cur, &stops[idx]) {
                        return auto_load.stop_auto_load(&stops[idx]);
                    }
                    if idx != step
                        && stop_matches_current_loc(self.tel.as_ref(), loc_cur, &stops[step])
                    {
                        return auto_load.stop_auto_load(&stops[step]);
                    }
                }
            }
        }
        if !loc_cur.is_empty() {
            let (place, sys) = if let Some(t) = self.tel.as_ref() {
                let place = t.loc_path.join(" ");
                let mut cur_parts: Vec<&str> = Vec::with_capacity(t.loc_path.len() + 1);
                cur_parts.push(loc_cur);
                for p in &t.loc_path {
                    cur_parts.push(p.as_str());
                }
                let (resolved_sys, _, _) = resolve_astro(&t.system, &cur_parts);
                let sys = if resolved_sys.is_empty() {
                    t.system.clone()
                } else {
                    resolved_sys
                };
                (place, sys)
            } else {
                (String::new(), String::new())
            };
            return auto_load.stop_auto_load_by_name(loc_cur, &place, "", &sys);
        }
        false
    }

    pub(crate) fn want_cargo_grid_with_tracker(
        &self,
        auto_load: &AutoLoadCache,
        visit_tracker: Option<&StopVisitTracker>,
    ) -> bool {
        if !has_cargo_map_plan(&self.data) {
            return false;
        }
        if let Some(ov) = self.grid_override {
            return ov;
        }
        if self.grid_manual {
            return true;
        }
        // Never auto-open the 3D manual load grid at Auto-Load stations/cities.
        if self.is_auto_load_here(auto_load, visit_tracker) {
            return false;
        }
        let Some(tel) = self.tel.as_ref() else {
            return false;
        };
        if tel.landed == Some(true) && tel.doors_open == Some(true) {
            return true;
        }
        if tel.landed == Some(true) && !tel.loc.trim().is_empty() {
            let loc_cur = tel.loc.trim();
            if let Some(act) = self.data.get("active").and_then(Value::as_object) {
                if let Some(stops) = act.get("stops").and_then(Value::as_array) {
                    if !stops.is_empty() {
                        let step = json_usize(act.get("step"), 0).min(stops.len() - 1);
                        let aid = json_str(act.get("id"));
                        let idx = pick_nav_stop_idx(stops, step, Some(tel), visit_tracker, aid);
                        if stop_matches_current_loc(Some(tel), loc_cur, &stops[idx])
                            && !auto_load.stop_auto_load(&stops[idx])
                        {
                            return true;
                        }
                        if idx != step
                            && stop_matches_current_loc(Some(tel), loc_cur, &stops[step])
                            && !auto_load.stop_auto_load(&stops[step])
                        {
                            return true;
                        }
                    }
                }
            }
        }
        self.grid_hold_active && tel.landed == Some(true)
    }

    pub fn want_cargo_grid(&self, auto_load: &AutoLoadCache) -> bool {
        self.want_cargo_grid_with_tracker(auto_load, None)
    }

    pub(crate) fn is_zen_with_tracker(
        &self,
        auto_load: &AutoLoadCache,
        visit_tracker: Option<&StopVisitTracker>,
    ) -> bool {
        self.zen
            && self.eff_locked()
            && !self.peeking
            && !self.picker
            && !self.in_escape_mode()
            && !self.want_cargo_grid_with_tracker(auto_load, visit_tracker)
    }

    pub fn is_zen(&self, auto_load: &AutoLoadCache) -> bool {
        self.is_zen_with_tracker(auto_load, None)
    }

    /// Background surface opacity decoupled from crisp 252-alpha text.
    pub fn target_bg_alpha(&self, _auto_load: &AutoLoadCache) -> f64 {
        let b = (f64::from(self.opacity) / 100.0).clamp(0.30, 0.98);
        if self.theme == OverlayTheme::Light {
            return b.max(0.86);
        }
        let ph = self.phase();
        if matches!(ph, "mining" | "salvage") {
            return b.min(0.78);
        }
        if self.eff_locked() && ph == "atmo" {
            return b.min(0.86);
        }
        b
    }

    /// Global layered window constant alpha combining hover-ghost fade and OLED idle dim.
    pub fn effective_global_alpha(&self) -> u8 {
        let mul = if self.ghost_mul.is_finite() {
            self.ghost_mul.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let dim = if self.oled_dim { 0.55 } else { 1.0 };
        ((255.0 * mul * dim).round() as i32).clamp(10, 255) as u8
    }

    /// Active OLED pixel-shift offset clamped to `[-2, 2]`, or `(0, 0)` when OLED protection is off.
    pub fn effective_oled_shift(&self) -> (i32, i32) {
        if self.oled {
            (self.oled_shift.0.clamp(-2, 2), self.oled_shift.1.clamp(-2, 2))
        } else {
            (0, 0)
        }
    }

    /// Returns the matching interactive hit zone for window-local cursor coordinates `(px, py)`,
    /// honoring click-through lock state. `RenderedOverlay::hit_zones` already include any
    /// active OLED pixel-shift so raw pointer coordinates are tested directly.
    pub fn hit_test<'a>(
        &self,
        hit_zones: &'a [HitZone],
        px: f32,
        py: f32,
    ) -> Option<&'a HitZone> {
        if self.eff_locked() {
            return None;
        }
        hit_zones.iter().find(|hz| hz.contains(px, py))
    }
}

/// Generates realistic demo `(TelemetryState, data)` pairs for in-app "Test real overlay":
/// - `0`: Orbit (`Drake Ironclad`, Stanton -> Pyro route)
/// - `1`: Quantum Travel (`Drake Ironclad`, QT to Endgame)
/// - `2`: 3D Load Plan (`C2 Hercules`, `deck` bay with Beryl + Gold stages)
/// - `3`: 3D Hull C Spindle (`MISC Hull C`, `hull` 3-ring radial spindle with 3 stages)
/// - `4`: 3D Caterpillar (`Drake Caterpillar`, `cat` 5-bay modular cargo deck with 3 stages)
pub fn sample_test_data(mode: u8) -> (TelemetryState, Value) {
    let cargo_map = if mode == 3 {
        json!({
            "id": "demo-hull-c",
            "ship": "MISC Hull C",
            "kind": "hull",
            "used": 1280,
            "cap": 4608,
            "maxH": 4,
            "bays": [
                { "ring": 0, "arm": 0, "col": 0, "w": 4, "l": 8, "h": 4, "lbl": "R1-T" },
                { "ring": 0, "arm": 1, "col": 0, "w": 4, "l": 8, "h": 4, "lbl": "R1-R" },
                { "ring": 0, "arm": 2, "col": 0, "w": 4, "l": 8, "h": 4, "lbl": "R1-B" },
                { "ring": 0, "arm": 3, "col": 0, "w": 4, "l": 8, "h": 4, "lbl": "R1-L" },
                { "ring": 1, "arm": 0, "col": 0, "w": 4, "l": 8, "h": 4, "lbl": "R2-T" },
                { "ring": 1, "arm": 1, "col": 0, "w": 4, "l": 8, "h": 4, "lbl": "R2-R" },
                { "ring": 1, "arm": 2, "col": 0, "w": 4, "l": 8, "h": 4, "lbl": "R2-B" },
                { "ring": 1, "arm": 3, "col": 0, "w": 4, "l": 8, "h": 4, "lbl": "R2-L" },
                { "ring": 2, "arm": 0, "col": 0, "w": 4, "l": 8, "h": 4, "lbl": "R3-T" },
                { "ring": 2, "arm": 1, "col": 0, "w": 4, "l": 8, "h": 4, "lbl": "R3-R" },
                { "ring": 2, "arm": 2, "col": 0, "w": 4, "l": 8, "h": 4, "lbl": "R3-B" },
                { "ring": 2, "arm": 3, "col": 0, "w": 4, "l": 8, "h": 4, "lbl": "R3-L" }
            ],
            "blocks": [
                [0, 0, 0, 0, 2, 2, 4, 128, 1, 1],
                [1, 0, 0, 0, 2, 2, 4, 128, 1, 1],
                [2, 0, 0, 0, 2, 2, 4, 128, 1, 1],
                [3, 0, 0, 0, 2, 2, 4, 128, 1, 1],
                [4, 0, 0, 0, 2, 2, 4, 128, 2, 2],
                [5, 0, 0, 0, 2, 2, 4, 128, 2, 2],
                [6, 0, 0, 0, 2, 2, 4, 128, 2, 2],
                [7, 0, 0, 0, 2, 2, 4, 128, 2, 2],
                [8, 0, 0, 0, 2, 2, 4, 128, 3, 3],
                [9, 0, 0, 0, 2, 2, 4, 128, 3, 3]
            ],
            "seq": [
                { "s": 1, "item": "Titanium", "scu": 512, "bx": "16x32", "pos": "R1", "dest": "Orison" },
                { "s": 2, "item": "Beryl", "scu": 512, "bx": "16x32", "pos": "R2", "dest": "Orison" },
                { "s": 3, "item": "Gold", "scu": 256, "bx": "8x32", "pos": "R3", "dest": "Area18" }
            ]
        })
    } else if mode == 4 {
        json!({
            "id": "demo-cat",
            "ship": "Drake Caterpillar",
            "kind": "cat",
            "used": 296,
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
                [0, 0, 0, 0, 2, 2, 4, 16, 1, 1],
                [0, 2, 0, 0, 2, 2, 4, 16, 1, 1],
                [1, 0, 0, 0, 2, 2, 6, 24, 1, 1],
                [1, 2, 0, 0, 2, 2, 6, 24, 1, 1],
                [1, 4, 0, 0, 2, 2, 6, 24, 1, 1],
                [2, 0, 0, 0, 2, 2, 6, 24, 2, 2],
                [2, 2, 0, 0, 2, 2, 6, 24, 2, 2],
                [2, 4, 0, 0, 2, 2, 6, 24, 2, 2],
                [2, 0, 2, 0, 2, 1, 4, 8, 2, 2],
                [3, 0, 0, 0, 2, 2, 6, 24, 2, 2],
                [3, 2, 0, 0, 2, 2, 6, 24, 2, 2],
                [4, 0, 0, 0, 2, 2, 4, 16, 3, 3],
                [4, 2, 0, 0, 2, 2, 4, 16, 3, 3],
                [4, 4, 0, 0, 2, 2, 4, 16, 3, 3],
                [4, 0, 0, 4, 2, 2, 2, 8, 3, 3],
                [4, 2, 0, 4, 2, 2, 2, 8, 3, 3]
            ],
            "seq": [
                { "s": 1, "item": "Titanium", "scu": 104, "bx": "3x24 + 2x16", "pos": "NOSE · M4", "dest": "Lorville" },
                { "s": 2, "item": "Beryl", "scu": 128, "bx": "5x24 + 1x8", "pos": "M3 · M2", "dest": "Area18" },
                { "s": 3, "item": "Gold", "scu": 64, "bx": "3x16 + 2x8", "pos": "M1", "dest": "Area18" }
            ]
        })
    } else {
        json!({
            "id": "demo-grid",
            "ship": "C2 Hercules",
            "kind": "deck",
            "used": 176,
            "cap": 696,
            "maxH": 4,
            "bays": [
                { "w": 6, "l": 14, "h": 4, "lbl": "Main" }
            ],
            "blocks": [
                [0, 0, 0, 0, 2, 2, 4, 32, 1, 1],
                [0, 2, 0, 0, 2, 2, 4, 32, 1, 1],
                [0, 4, 0, 0, 2, 2, 4, 32, 1, 1],
                [0, 0, 0, 5, 2, 2, 4, 32, 2, 2],
                [0, 2, 0, 5, 2, 2, 4, 32, 2, 2],
                [0, 4, 0, 5, 2, 1, 4, 16, 2, 2]
            ],
            "seq": [
                { "s": 1, "item": "Beryl", "scu": 96, "bx": "3x32", "pos": "BUG", "dest": "Area18" },
                { "s": 2, "item": "Gold", "scu": 80, "bx": "2x32 + 1x16", "pos": "MITTE", "dest": "Area18" }
            ]
        })
    };

    let data = json!({
        "active": {
            "id": match mode {
                3 => "demo-hull-c",
                4 => "demo-cat",
                _ => "demo-1",
            },
            "ship": match mode {
                3 => "MISC Hull C",
                4 => "Drake Caterpillar",
                2 => "C2 Hercules",
                _ => "Drake Ironclad",
            },
            "step": 0,
            "profit": 2_960_000,
            "stops": [
                {
                    "name": if mode >= 2 { "HDMS Bezdek" } else { "Baijini Point" },
                    "place": if mode >= 2 { "Arial" } else { "ArcCorp" },
                    "sys": "Stanton",
                    "autoLoad": mode < 2,
                    "buy": [
                        { "item": "Scrap", "qty": 2017, "price": 3109, "bx": "126x16 + 1x1" },
                        { "item": "Titanium", "qty": 176, "price": 7681, "bx": "5x24 + 7x8" },
                        { "item": "Hephaestanite", "qty": 7, "price": 4453, "bx": "1x4 + 1x2 + 1x1" }
                    ]
                },
                {
                    "name": "Endgame",
                    "place": "Terminus",
                    "sys": "Pyro",
                    "autoLoad": true,
                    "sell": [
                        { "item": "Scrap", "qty": 2017, "price": 4400 },
                        { "item": "Titanium", "qty": 176, "price": 9200 }
                    ]
                }
            ]
        },
        "pins": [
            {
                "id": "demo-1",
                "title": "Baijini Point → Endgame",
                "ship": "Drake Ironclad",
                "profit": 2_960_000,
                "stops": [{ "name": "Baijini Point" }, { "name": "Endgame" }]
            },
            {
                "id": "demo-2",
                "title": "HDMS Bezdek → Area18",
                "ship": "C2 Hercules",
                "profit": 640_000,
                "stops": [{ "name": "HDMS Bezdek" }, { "name": "Area18" }]
            }
        ],
        "cargoMap": cargo_map
    });

    let is_grid = matches!(mode, 2..=4);
    let is_qt = mode == 1;
    let ship_name = match mode {
        3 => "MISC Hull C",
        4 => "Drake Caterpillar",
        2 => "C2 Hercules",
        _ => "Drake Ironclad",
    };
    let loc_name = if is_grid {
        "HDMS Bezdek"
    } else {
        "Pyro Gateway"
    };

    let tel = TelemetryState {
        in_game: true,
        in_ship: true,
        is_pilot: true,
        phase: if is_qt {
            "qt".to_string()
        } else if is_grid {
            "ground".to_string()
        } else {
            "orbit".to_string()
        },
        ship: ship_name.to_string(),
        system: "Stanton".to_string(),
        loc: loc_name.to_string(),
        loc_path: vec!["Stanton System".to_string(), loc_name.to_string()],
        landed: Some(is_grid),
        doors_open: Some(is_grid),
        master_mode: "NAV".to_string(),
        shields_on: Some(true),
        weapons_on: Some(false),
        shield_pct: Some(100),
        qt_pct: Some(82),
        h2_pct: Some(94),
        speed_ms: Some(if is_qt {
            148_000_000.0
        } else if is_grid {
            0.0
        } else {
            225.0
        }),
        qt_state: if is_qt {
            "traveling".to_string()
        } else {
            "idle".to_string()
        },
        qt_spool: if is_qt { 1.0 } else { 0.0 },
        qt_calib: if is_qt { 1.0 } else { 0.0 },
        qt_dest: if is_qt {
            "Endgame".to_string()
        } else {
            "Baijini Point".to_string()
        },
        qt_eta: if is_qt { Some(42.0) } else { None },
        qt_dist_m: Some(if is_qt { 18_400_000.0 } else { 124_000.0 }),
        server_fps: Some(29.8),
        server_health: "green".to_string(),
        has_debug: true,
        session_profit: Some(1_420_000),
        ..TelemetryState::default()
    };

    (tel, data)
}

pub(crate) fn has_cargo_map_plan(data: &Value) -> bool {
    let Some(cm) = data.get("cargoMap").and_then(Value::as_object) else {
        return false;
    };
    let has_bays = cm
        .get("bays")
        .and_then(Value::as_array)
        .is_some_and(|b| !b.is_empty());
    if !has_bays {
        return false;
    }
    let has_blocks = cm
        .get("blocks")
        .and_then(Value::as_array)
        .is_some_and(|b| !b.is_empty());
    let used = json_i32(cm.get("used"), 0);
    has_blocks || used > 0
}

pub(crate) fn stop_matches_current_loc(
    tel: Option<&TelemetryState>,
    loc_cur: &str,
    stop: &Value,
) -> bool {
    if loc_cur.is_empty() || !norm_loc_match(loc_cur, json_str(stop.get("name"))) {
        return false;
    }
    let Some(t) = tel else {
        return true;
    };
    let mut cur_parts: Vec<&str> = Vec::with_capacity(t.loc_path.len() + 1);
    cur_parts.push(loc_cur);
    for p in &t.loc_path {
        cur_parts.push(p.as_str());
    }
    let (cur_sys, _, _) = resolve_astro(&t.system, &cur_parts);
    let stop_parts = [
        json_str(stop.get("name")),
        json_str(stop.get("place")),
        json_str(stop.get("key")),
    ];
    let (stop_sys, _, _) = resolve_astro(json_str(stop.get("sys")), &stop_parts);
    cur_sys.is_empty() || stop_sys.is_empty() || cur_sys.eq_ignore_ascii_case(&stop_sys)
}

pub(crate) fn json_str(v: Option<&Value>) -> &str {
    v.and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn json_i32(v: Option<&Value>, fb: i32) -> i32 {
    let Some(v) = v else { return fb };
    if let Some(i) = v.as_i64() {
        return i.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    }
    if let Some(f) = v.as_f64() {
        if f.is_finite() {
            return f.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
        }
    }
    if let Some(s) = v.as_str() {
        if let Ok(i) = s.trim().parse::<i32>() {
            return i;
        }
    }
    fb
}

pub(crate) fn json_usize(v: Option<&Value>, fb: usize) -> usize {
    let i = json_i32(v, fb as i32);
    if i < 0 {
        0
    } else {
        i as usize
    }
}

pub(crate) fn json_f64(v: Option<&Value>) -> f64 {
    let Some(v) = v else { return 0.0 };
    if let Some(f) = v.as_f64() {
        return if f.is_finite() { f } else { 0.0 };
    }
    if let Some(i) = v.as_i64() {
        return i as f64;
    }
    if let Some(s) = v.as_str() {
        if let Ok(f) = s.trim().parse::<f64>() {
            return if f.is_finite() { f } else { 0.0 };
        }
    }
    0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_mode_never_triggers_in_peaceful_scm() {
        let mut snap = OverlaySnapshot {
            tel: Some(TelemetryState {
                in_game: true,
                in_ship: true,
                master_mode: "SCM".to_string(),
                weapons_on: Some(true),
                in_combat: true,
                hit: false,
                misl: false,
                ..TelemetryState::default()
            }),
            ..OverlaySnapshot::default()
        };
        assert!(!snap.in_escape_mode());

        if let Some(t) = snap.tel.as_mut() {
            t.hit = true;
        }
        assert!(snap.in_escape_mode());

        if let Some(t) = snap.tel.as_mut() {
            t.hit = false;
            t.misl = true;
        }
        assert!(snap.in_escape_mode());
    }

    #[test]
    fn auto_load_suppresses_auto_3d_grid_but_manual_overrides() {
        let (mut tel, data) = sample_test_data(2);
        tel.loc = "Baijini Point".to_string();
        tel.landed = Some(true);
        tel.doors_open = Some(true);

        let auto_load = AutoLoadCache::default();
        let mut snap = OverlaySnapshot {
            tel: Some(tel),
            data,
            ..OverlaySnapshot::default()
        };
        // Baijini Point is an Auto-Load orbital station -> suppressed automatically
        assert!(!snap.want_cargo_grid(&auto_load));

        // Manual toggle still opens 3D load plan
        snap.grid_manual = true;
        assert!(snap.want_cargo_grid(&auto_load));

        // At manual outpost (HDMS Bezdek), auto-opens when landed + ramp open
        snap.grid_manual = false;
        if let Some(t) = snap.tel.as_mut() {
            t.loc = "HDMS Bezdek".to_string();
        }
        assert!(snap.want_cargo_grid(&auto_load));

        // Explicit grid_override = Some(false) closes 3D load plan even while landed + ramp open
        snap.grid_override = Some(false);
        assert!(!snap.want_cargo_grid(&auto_load));

        // Explicit grid_override = Some(true) opens 3D load plan even at Auto-Load station
        if let Some(t) = snap.tel.as_mut() {
            t.loc = "Baijini Point".to_string();
        }
        snap.grid_override = Some(true);
        assert!(snap.want_cargo_grid(&auto_load));

        // Still false if cargoMap has bays but empty blocks and used == 0 (empty hold)
        snap.data["cargoMap"]["blocks"] = json!([]);
        snap.data["cargoMap"]["used"] = json!(0);
        assert!(!snap.want_cargo_grid(&auto_load));

        // Still false if cargoMap has no bays
        snap.data["cargoMap"]["used"] = json!(32);
        snap.data["cargoMap"]["bays"] = json!([]);
        assert!(!snap.want_cargo_grid(&auto_load));
    }

    #[test]
    fn is_auto_load_here_uses_loc_path_and_resolved_system_for_outpost_subzones() {
        let mut auto_load = AutoLoadCache::default();
        auto_load.update_from_api_data(&json!({
            "tx": [
                { "shop": "Lorville Admin", "sys": "Stanton", "autoLoad": true },
                { "shop": "Pyro Gateway", "sys": "Stanton", "autoLoad": true },
                { "shop": "Pyro Gateway", "sys": "Nyx", "autoLoad": false }
            ]
        }));
        // Outpost sub-zone "Admin" inside "HDMS-Bezdek" must NOT match "Lorville Admin" as Auto-Load.
        let snap_outpost = OverlaySnapshot {
            tel: Some(TelemetryState {
                in_game: true,
                loc: "Admin".to_string(),
                loc_path: vec![
                    "Stanton".to_string(),
                    "Hurston".to_string(),
                    "Arial".to_string(),
                    "HDMS-Bezdek".to_string(),
                    "Admin".to_string(),
                ],
                ..TelemetryState::default()
            }),
            data: Value::Null,
            ..OverlaySnapshot::default()
        };
        assert!(!snap_outpost.is_auto_load_here(&auto_load, None));

        // "Pyro Gateway" with empty tel.system but "Nyx" in loc_path resolves Nyx (non-Auto-Load).
        let snap_nyx_gw = OverlaySnapshot {
            tel: Some(TelemetryState {
                in_game: true,
                system: String::new(),
                loc: "Pyro Gateway".to_string(),
                loc_path: vec!["Nyx System".to_string(), "Pyro Gateway".to_string()],
                ..TelemetryState::default()
            }),
            data: Value::Null,
            ..OverlaySnapshot::default()
        };
        assert!(!snap_nyx_gw.is_auto_load_here(&auto_load, None));

        // "Pyro Gateway" with empty tel.system and "Stanton" in loc_path resolves Stanton (Auto-Load).
        let snap_stanton_gw = OverlaySnapshot {
            tel: Some(TelemetryState {
                in_game: true,
                system: String::new(),
                loc: "Pyro Gateway".to_string(),
                loc_path: vec!["Stanton System".to_string(), "Pyro Gateway".to_string()],
                ..TelemetryState::default()
            }),
            data: Value::Null,
            ..OverlaySnapshot::default()
        };
        assert!(snap_stanton_gw.is_auto_load_here(&auto_load, None));
    }

    #[test]
    fn hit_test_uses_rendered_coords_without_double_oled_shift_and_respects_lock() {
        // RenderedOverlay::hit_zones already include oled_shift (+2, -1) on top of layout (100, 40).
        let zones = vec![HitZone::new(102.0, 39.0, 80.0, 24.0, "lock", "")];
        let mut snap = OverlaySnapshot {
            locked: false,
            oled: true,
            oled_shift: (2, -1),
            ..OverlaySnapshot::default()
        };
        // Raw window-local pointer at (102, 39) hits directly (would miss if oled_shift were subtracted again).
        assert_eq!(
            snap.hit_test(&zones, 102.0, 39.0).map(|z| z.cmd.as_str()),
            Some("lock")
        );
        assert_eq!(
            snap.hit_test(&zones, 181.5, 62.5).map(|z| z.cmd.as_str()),
            Some("lock")
        );
        assert!(snap.hit_test(&zones, 101.5, 39.0).is_none());
        assert!(snap.hit_test(&zones, 182.0, 39.0).is_none());

        // Locked without ESC menu -> click-through returns None
        snap.locked = true;
        assert!(snap.hit_test(&zones, 102.0, 39.0).is_none());

        // ESC menu with autohide=false temporarily unlocks drag & reset_pos hits
        snap.autohide = false;
        snap.tel = Some(TelemetryState {
            in_game: true,
            in_menu: true,
            ..TelemetryState::default()
        });
        assert!(snap.esc_drag());
        assert!(!snap.eff_locked());
        assert_eq!(
            snap.hit_test(&zones, 102.0, 39.0).map(|z| z.cmd.as_str()),
            Some("lock")
        );
    }

    #[test]
    fn global_alpha_combines_ghost_and_oled_dim() {
        let mut snap = OverlaySnapshot::default();
        assert_eq!(snap.effective_global_alpha(), 255);
        snap.ghost_mul = 0.05;
        assert_eq!(snap.effective_global_alpha(), 13);
        snap.oled_dim = true;
        // Clamped at minimum 10
        assert_eq!(snap.effective_global_alpha(), 10);
        snap.ghost_mul = 1.0;
        assert_eq!(snap.effective_global_alpha(), 140);
    }

    #[test]
    fn effective_oled_shift_gates_on_oled_flag_and_clamps_range() {
        let mut snap = OverlaySnapshot {
            oled: false,
            oled_shift: (2, -1),
            ..OverlaySnapshot::default()
        };
        assert_eq!(snap.effective_oled_shift(), (0, 0));

        snap.oled = true;
        assert_eq!(snap.effective_oled_shift(), (2, -1));

        snap.oled_shift = (15, -42);
        assert_eq!(snap.effective_oled_shift(), (2, -2));

        snap.oled_shift = (-3, 0);
        assert_eq!(snap.effective_oled_shift(), (-2, 0));
    }

    #[test]
    fn auto_hide_zen_and_bg_alpha_invariants() {
        let auto_load = AutoLoadCache::default();
        let (mut tel, data) = sample_test_data(0);
        tel.in_combat = true;
        let mut snap = OverlaySnapshot {
            locked: true,
            autohide: true,
            zen: true,
            opacity: 92,
            tel: Some(tel),
            data,
            ..OverlaySnapshot::default()
        };
        // Normal combat without hit/misl hides; peeking overrides hide
        assert!(snap.should_auto_hide());
        snap.peeking = true;
        assert!(!snap.should_auto_hide());
        assert!(!snap.is_zen(&auto_load));

        // Escape mode (hit/misl) overrides combat auto-hide AND disables Zen so Escape Shield Strip shows
        snap.peeking = false;
        if let Some(t) = snap.tel.as_mut() {
            t.misl = true;
        }
        assert!(!snap.should_auto_hide());
        assert!(!snap.is_zen(&auto_load));

        // Peaceful locked flight re-enables Zen HUD
        if let Some(t) = snap.tel.as_mut() {
            t.misl = false;
            t.in_combat = false;
        }
        assert!(snap.is_zen(&auto_load));

        // Weapon hit also suppresses Zen HUD
        if let Some(t) = snap.tel.as_mut() {
            t.hit = true;
        }
        assert!(!snap.is_zen(&auto_load));
        if let Some(t) = snap.tel.as_mut() {
            t.hit = false;
        }

        // Route Picker temporarily unlocks click-through even when locked
        snap.picker = true;
        assert!(!snap.eff_locked());
        assert!(!snap.is_zen(&auto_load));
        snap.picker = false;
        assert!(snap.eff_locked());

        // Target bg alpha clamps: Light >= 0.86, mining <= 0.78, locked atmo <= 0.86
        snap.opacity = 50;
        snap.theme = OverlayTheme::Light;
        assert!((snap.target_bg_alpha(&auto_load) - 0.86).abs() < 1e-6);

        snap.theme = OverlayTheme::Dark;
        snap.opacity = 95;
        if let Some(t) = snap.tel.as_mut() {
            t.phase = "mining".to_string();
        }
        assert!((snap.target_bg_alpha(&auto_load) - 0.78).abs() < 1e-6);

        if let Some(t) = snap.tel.as_mut() {
            t.phase = "atmo".to_string();
        }
        assert!((snap.target_bg_alpha(&auto_load) - 0.86).abs() < 1e-6);
    }

    #[test]
    fn sample_test_data_covers_all_five_modes() {
        for mode in 0..=4 {
            let (tel, data) = sample_test_data(mode);
            assert!(tel.in_game);
            assert!(data["active"]["stops"].as_array().is_some_and(|s| s.len() == 2));
            assert!(data["cargoMap"]["bays"].as_array().is_some_and(|b| !b.is_empty()));
            let used = data["cargoMap"]["used"].as_i64().expect("used int");
            let block_sum: i64 = data["cargoMap"]["blocks"]
                .as_array()
                .expect("blocks array")
                .iter()
                .map(|b| b[7].as_i64().unwrap_or(0))
                .sum();
            let seq_sum: i64 = data["cargoMap"]["seq"]
                .as_array()
                .expect("seq array")
                .iter()
                .map(|s| s["scu"].as_i64().unwrap_or(0))
                .sum();
            assert_eq!(used, block_sum, "mode {mode} cargoMap.used must match block sum");
            assert_eq!(used, seq_sum, "mode {mode} cargoMap.used must match seq sum");
        }
        let (hull_tel, hull_data) = sample_test_data(3);
        assert_eq!(hull_tel.ship, "MISC Hull C");
        assert_eq!(hull_data["cargoMap"]["kind"], "hull");
        assert_eq!(hull_data["cargoMap"]["used"], 1280);
        assert_eq!(hull_data["cargoMap"]["bays"].as_array().map(Vec::len), Some(12));

        let (cat_tel, cat_data) = sample_test_data(4);
        assert_eq!(cat_tel.ship, "Drake Caterpillar");
        assert_eq!(cat_tel.phase, "ground");
        assert_eq!(cat_tel.landed, Some(true));
        assert_eq!(cat_tel.doors_open, Some(true));
        assert_eq!(cat_data["cargoMap"]["kind"], "cat");
        assert_eq!(cat_data["cargoMap"]["cap"], 576);
        let bay_labels: Vec<&str> = cat_data["cargoMap"]["bays"]
            .as_array()
            .expect("cat bays array")
            .iter()
            .filter_map(|b| b.get("lbl").and_then(Value::as_str))
            .collect();
        assert_eq!(bay_labels, vec!["NOSE", "M4", "M3", "M2", "M1"]);
        let stages: Vec<&str> = cat_data["cargoMap"]["seq"]
            .as_array()
            .expect("cat seq array")
            .iter()
            .filter_map(|s| s.get("item").and_then(Value::as_str))
            .collect();
        assert_eq!(stages, vec!["Titanium", "Beryl", "Gold"]);
    }

    #[test]
    fn sample_test_data_mode_4_caterpillar_renders_cleanly() {
        let mut renderer = crate::OverlayRenderer::new();
        let auto_load = AutoLoadCache::default();
        let (tel, data) = sample_test_data(4);
        let base_snap = OverlaySnapshot {
            tel: Some(tel),
            data,
            locked: false,
            test_mode: true,
            ..OverlaySnapshot::default()
        };
        assert!(base_snap.want_cargo_grid(&auto_load));

        for theme in [OverlayTheme::Dark, OverlayTheme::Light] {
            for stage in 1..=3 {
                for cam in 0..=2 {
                    let snap = OverlaySnapshot {
                        theme,
                        grid_stage: stage,
                        grid_stage_manual: true,
                        grid_cam: cam,
                        ..base_snap.clone()
                    };
                    let out = renderer.render(&snap, &auto_load, 1.0, 1000);
                    assert_eq!(out.width, 388);
                    assert!(out.height >= 260, "expected full 3D cat overlay, got {}px", out.height);
                    assert_eq!(
                        out.bgra_premul.len(),
                        (out.width as usize) * (out.height as usize) * 4
                    );
                    assert!(out.bgra_premul.iter().any(|&b| b != 0));
                    assert!(!out.hit_zones.is_empty());
                }
            }
        }
    }
}
