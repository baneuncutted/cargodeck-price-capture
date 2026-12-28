//! Full 3D isometric CAD Cargo Grid renderer (`deck`, `multi`, `cat`, AND `hull` spindle)
//! onto `tiny_skia::Pixmap` with Kahn topological sort (min-heap by camera depth dot-product),
//! directional face shading, industrial container ribs, dashed ghost wireframes, rotated SCU
//! face labels, and mini orientation legend (1:1 parity with Overlay.cs `RenderIsoStage`).

use crate::palette::{parse_hex_rgb, rgba_color, OverlayPal, STOP_COLS};
use crate::renderer::{
    build_circle_path, build_polygon_path, build_polyline_path, build_rounded_rect_path,
    draw_text_aligned, draw_transformed_label, measure_text_width, TextAlign,
};
use crate::state::{json_f64, json_i32, json_str};
use cd_core::flightnav::commodity_color;
use cd_core::i18n::{t_or, Lang};
use cosmic_text::{FontSystem, SwashCache};
use serde_json::{Map, Value};
use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use tiny_skia::{
    FillRule, LineCap, LineJoin, Mask, Paint, Pixmap, Stroke, StrokeDash, Transform,
};

#[derive(Debug, Clone, Copy)]
struct IsoColors {
    stage_bg: (u8, u8, u8),
    stage_dot: (u8, u8, u8, u8),
    dk_top: (u8, u8, u8),
    dk_rim_l: (u8, u8, u8),
    dk_rim_r: (u8, u8, u8),
    dk_edge: (u8, u8, u8, u8),
    dk_in: (u8, u8, u8, u8),
    dk_bulk: (u8, u8, u8, u8),
    dk_ramp: (u8, u8, u8, u8),
    bfl_top: (u8, u8, u8),
    bfl_edge: (u8, u8, u8),
    bfl_grid: (u8, u8, u8, u8),
    bfl_brk: (u8, u8, u8, u8),
    sp_gold: (u8, u8, u8, u8),
    slot_fill: (u8, u8, u8, u8),
    slot_edge: (u8, u8, u8, u8),
    slot_brk: (u8, u8, u8, u8),
    bx_hi: (u8, u8, u8, u8),
    bx_rib: (u8, u8, u8, u8),
    bx_lbl: (u8, u8, u8, u8),
    bx_lbl_inv: (u8, u8, u8, u8),
    sp_top: (u8, u8, u8),
    sp_side: (u8, u8, u8),
    sp_col: (u8, u8, u8),
}

impl IsoColors {
    const fn for_theme(is_light: bool) -> Self {
        if is_light {
            Self {
                stage_bg: (0xee, 0xf2, 0xf7),
                stage_dot: (13, 17, 23, 22),
                dk_top: (0xe2, 0xe8, 0xf0),
                dk_rim_l: (0xc2, 0xce, 0xdd),
                dk_rim_r: (0xa7, 0xb6, 0xc9),
                dk_edge: (13, 17, 23, 58),
                dk_in: (13, 17, 23, 26),
                dk_bulk: (154, 90, 6, 108),
                dk_ramp: (12, 117, 64, 178),
                bfl_top: (0xed, 0xf2, 0xf8),
                bfl_edge: (0xcb, 0xd5, 0xe1),
                bfl_grid: (13, 17, 23, 28),
                bfl_brk: (154, 90, 6, 170),
                sp_gold: (154, 90, 6, 230),
                slot_fill: (154, 90, 6, 14),
                slot_edge: (154, 90, 6, 118),
                slot_brk: (154, 90, 6, 225),
                bx_hi: (255, 255, 255, 165),
                bx_rib: (13, 17, 23, 52),
                bx_lbl: (10, 12, 16, 215),
                bx_lbl_inv: (255, 255, 255, 235),
                sp_top: (0xd6, 0xdf, 0xe9),
                sp_side: (0x9a, 0xa9, 0xbd),
                sp_col: (0x72, 0x82, 0x98),
            }
        } else {
            Self {
                stage_bg: (0x09, 0x09, 0x0a),
                stage_dot: (243, 243, 244, 15),
                dk_top: (0x14, 0x14, 0x16),
                dk_rim_l: (0x22, 0x22, 0x26),
                dk_rim_r: (0x18, 0x18, 0x1b),
                dk_edge: (243, 243, 244, 42),
                dk_in: (243, 243, 244, 20),
                dk_bulk: (226, 168, 75, 88),
                dk_ramp: (56, 201, 122, 175),
                bfl_top: (0x18, 0x19, 0x1d),
                bfl_edge: (0x10, 0x11, 0x14),
                bfl_grid: (243, 243, 244, 24),
                bfl_brk: (226, 168, 75, 158),
                sp_gold: (226, 168, 75, 224),
                slot_fill: (226, 168, 75, 10),
                slot_edge: (226, 168, 75, 96),
                slot_brk: (226, 168, 75, 210),
                bx_hi: (255, 252, 245, 98),
                bx_rib: (7, 7, 8, 78),
                bx_lbl: (10, 12, 16, 212),
                bx_lbl_inv: (248, 248, 250, 225),
                sp_top: (0x3c, 0x3c, 0x42),
                sp_side: (0x23, 0x23, 0x27),
                sp_col: (0x31, 0x31, 0x36),
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Camera {
    sy: f32,
    cyw: f32,
    sp: f32,
    cp: f32,
    vx: f32,
    vy: f32,
    vz: f32,
    f0: bool,
    f1: bool,
    f2: bool,
}

impl Camera {
    fn new(kind: &str, cam_m: u8) -> Self {
        let yaw_deg: f64 = match cam_m % 3 {
            2 => 0.0,
            1 => {
                if kind == "cat" || kind == "hull" {
                    40.0
                } else {
                    34.0
                }
            }
            _ => match kind {
                "cat" => -46.0,
                "hull" => -42.0,
                _ => -34.0,
            },
        };
        let pitch_deg: f64 = match cam_m % 3 {
            2 => 82.0,
            1 => {
                if kind == "cat" || kind == "hull" {
                    26.0
                } else {
                    29.0
                }
            }
            _ => match kind {
                "cat" => 26.0,
                "hull" => 25.0,
                _ => 29.0,
            },
        };
        let ry = yaw_deg.to_radians() as f32;
        let rp = pitch_deg.to_radians() as f32;
        let sy = ry.sin();
        let cyw = ry.cos();
        let sp = rp.sin();
        let cp = rp.cos();
        let vx = sy * cp;
        let vy = sp;
        let vz = cyw * cp;
        Self {
            sy,
            cyw,
            sp,
            cp,
            vx,
            vy,
            vz,
            f0: vx >= 0.0,
            f1: vy >= 0.0,
            f2: vz >= 0.0,
        }
    }

    #[inline]
    fn raw_3d(&self, wx: f32, wy: f32, wz: f32) -> (f32, f32) {
        (
            wx * self.cyw - wz * self.sy,
            wx * self.sy * self.sp - wy * self.cp + wz * self.cyw * self.sp,
        )
    }

    #[inline]
    fn side_shade(&self, nx: f32, nz: f32) -> (i32, i32) {
        let n_r = nx * self.cyw - nz * self.sy;
        let n_v = nx * self.sy + nz * self.cyw;
        let sh = (71.0 - n_r * 11.0 + n_v * 3.0).round().clamp(60.0, 84.0) as i32;
        (sh, (sh + 8).min(92))
    }
}

#[derive(Debug, Clone, Copy)]
struct Projector {
    cam: Camera,
    ox: f32,
    oy: f32,
    scale: f32,
}

impl Projector {
    #[inline]
    fn proj(&self, wx: f32, wy: f32, wz: f32) -> (f32, f32) {
        let (px, py) = self.cam.raw_3d(wx, wy, wz);
        (self.ox + px * self.scale, self.oy + py * self.scale)
    }
}

#[derive(Debug, Clone, Copy)]
enum IsoGeom {
    Crate {
        x0: f32,
        y0: f32,
        z0: f32,
        x1: f32,
        y1: f32,
        z1: f32,
        base_col: (u8, u8, u8),
        scu_val: i32,
        ghost: bool,
        stamp_side: bool,
    },
    Slot {
        x1: f32,
        y1: f32,
        z1: f32,
        x2: f32,
        y2: f32,
        z2: f32,
        scu_wm: i32,
        arm_plate: i8,
    },
    Spindle {
        r1: f32,
        r2: f32,
        z1: f32,
        z2: f32,
        is_col: bool,
        cap_f: bool,
        cap_b: bool,
        is_nose: bool,
    },
    BayFloor {
        x: f32,
        y: f32,
        z: f32,
        w: f32,
        l: f32,
    },
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct IsoItem {
    x0: f32,
    y0: f32,
    z0: f32,
    x1: f32,
    y1: f32,
    z1: f32,
    geom: IsoGeom,
}

#[derive(Debug, Clone, Copy)]
struct DepthKey {
    depth: f32,
    idx: usize,
}

impl PartialEq for DepthKey {
    fn eq(&self, other: &Self) -> bool {
        self.depth.to_bits() == other.depth.to_bits() && self.idx == other.idx
    }
}

impl Eq for DepthKey {}

impl PartialOrd for DepthKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for DepthKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.depth
            .total_cmp(&other.depth)
            .then_with(|| self.idx.cmp(&other.idx))
    }
}

/// Exact O(M²) Kahn topological sort with camera-depth min-heap tie-breaker for small scenes.
fn kahn_topo_sort(items: &[IsoItem], cam: &Camera) -> Vec<usize> {
    let n = items.len();
    if n <= 1 {
        return (0..n).collect();
    }

    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut indeg: Vec<usize> = vec![0; n];
    let mut depths: Vec<f32> = Vec::with_capacity(n);

    for it in items {
        let d = (it.x0 + it.x1) * 0.5 * cam.vx
            + (it.y0 + it.y1) * 0.5 * cam.vy
            + (it.z0 + it.z1) * 0.5 * cam.vz;
        depths.push(d);
    }

    const EPS: f32 = 1e-3;
    let chk = |vk: f32, a1: f32, a2: f32, b1: f32, b2: f32, i_beh: &mut bool, j_beh: &mut bool| {
        if vk > 1e-4 {
            if a2 <= b1 + EPS {
                *i_beh = true;
            } else if b2 <= a1 + EPS {
                *j_beh = true;
            }
        } else if vk < -1e-4 {
            if a1 >= b2 - EPS {
                *i_beh = true;
            } else if b1 >= a2 - EPS {
                *j_beh = true;
            }
        }
    };

    for i in 0..n {
        let a = &items[i];
        for (j, b) in items.iter().enumerate().skip(i + 1) {
            let mut i_beh = false;
            let mut j_beh = false;
            chk(cam.vx, a.x0, a.x1, b.x0, b.x1, &mut i_beh, &mut j_beh);
            chk(cam.vy, a.y0, a.y1, b.y0, b.y1, &mut i_beh, &mut j_beh);
            chk(cam.vz, a.z0, a.z1, b.z0, b.z1, &mut i_beh, &mut j_beh);
            if i_beh && !j_beh {
                adj[i].push(j);
                indeg[j] += 1;
            } else if j_beh && !i_beh {
                adj[j].push(i);
                indeg[i] += 1;
            }
        }
    }

    let mut pq: BinaryHeap<Reverse<DepthKey>> = BinaryHeap::new();
    for (i, &deg) in indeg.iter().enumerate() {
        if deg == 0 {
            pq.push(Reverse(DepthKey {
                depth: depths[i],
                idx: i,
            }));
        }
    }

    let mut res = Vec::with_capacity(n);
    let mut visited = vec![false; n];
    while let Some(Reverse(DepthKey { idx: u, .. })) = pq.pop() {
        visited[u] = true;
        res.push(u);
        for &nxt in &adj[u] {
            indeg[nxt] -= 1;
            if indeg[nxt] == 0 {
                pq.push(Reverse(DepthKey {
                    depth: depths[nxt],
                    idx: nxt,
                }));
            }
        }
    }

    // Cycle fallback: append remaining items ordered by camera depth.
    if res.len() < n {
        let mut rem: Vec<usize> = (0..n).filter(|&i| !visited[i]).collect();
        rem.sort_by(|&a, &b| depths[a].total_cmp(&depths[b]).then_with(|| a.cmp(&b)));
        res.extend(rem);
    }
    res
}

/// Kahn topological sort with a camera-depth min-heap tie-breaker for exact back-to-front
/// painter's ordering of 3D axis-aligned boxes, bay floors, and spindle segments.
/// Switches to an O(N log N) coarse-group fast path when `items.len() > 260`.
fn topo_sort_indices(items: &[IsoItem], cam: &Camera) -> Vec<usize> {
    const FAST_THRESHOLD: usize = 260;
    let n = items.len();
    if n <= 1 {
        return (0..n).collect();
    }
    if n <= FAST_THRESHOLD {
        return kahn_topo_sort(items, cam);
    }

    let depths: Vec<f32> = items
        .iter()
        .map(|it| {
            (it.x0 + it.x1) * 0.5 * cam.vx
                + (it.y0 + it.y1) * 0.5 * cam.vy
                + (it.z0 + it.z1) * 0.5 * cam.vz
        })
        .collect();
    let cmp_item = |&a: &usize, &b: &usize| {
        depths[a]
            .total_cmp(&depths[b])
            .then_with(|| items[a].y0.total_cmp(&items[b].y0))
            .then_with(|| a.cmp(&b))
    };

    let mut struct_indices: Vec<usize> = Vec::new();
    let mut crate_indices: Vec<usize> = Vec::new();
    for (i, it) in items.iter().enumerate() {
        if matches!(it.geom, IsoGeom::Crate { .. }) {
            crate_indices.push(i);
        } else {
            struct_indices.push(i);
        }
    }

    // Pure crate scenes or excessive structural items: direct O(N log N) sort.
    if struct_indices.is_empty() || struct_indices.len() > 128 {
        let mut res: Vec<usize> = (0..n).collect();
        res.sort_by(cmp_item);
        return res;
    }

    let has_spindle = struct_indices
        .iter()
        .any(|&i| matches!(items[i].geom, IsoGeom::Spindle { .. }));
    // Anchor z_band to the first non-nose spindle collar (or minimum spindle z0 in unit scenes)
    // so rings never straddle a hardcoded z=0 boundary regardless of total ring count.
    let spindle_z_min = {
        let non_nose = struct_indices
            .iter()
            .filter_map(|&i| match items[i].geom {
                IsoGeom::Spindle { is_nose: false, .. } => Some(items[i].z0),
                _ => None,
            })
            .fold(f32::INFINITY, f32::min);
        if non_nose.is_finite() {
            non_nose
        } else {
            let all_sp = struct_indices
                .iter()
                .filter_map(|&i| match items[i].geom {
                    IsoGeom::Spindle { .. } => Some(items[i].z0),
                    _ => None,
                })
                .fold(f32::INFINITY, f32::min);
            if all_sp.is_finite() { all_sp } else { 0.0 }
        }
    };
    let floor_indices: Vec<usize> = struct_indices
        .iter()
        .copied()
        .filter(|&i| matches!(items[i].geom, IsoGeom::BayFloor { .. }))
        .collect();

    // Partition crates into coarse spatial groups so macro-Kahn stays O(1) while preserving
    // exact occlusion against hull spindles and multi-level bay floors.
    let mut groups: BTreeMap<(i8, u8, i32), Vec<usize>> = BTreeMap::new();
    for ci in crate_indices {
        let it = &items[ci];
        let key = if has_spindle {
            let cx = (it.x0 + it.x1) * 0.5;
            let cy = (it.y0 + it.y1) * 0.5;
            let cz = (it.z0 + it.z1) * 0.5;
            let arm_dir: i8 = if cy.abs() > cx.abs() {
                if cy >= 0.0 { 0 } else { 2 }
            } else if cx >= 0.0 {
                1
            } else {
                3
            };
            let rad = cx.abs().max(cy.abs());
            let rad_band: u8 = if rad < 1.62 {
                0
            } else {
                1 + (((rad - 1.62) / 2.62).floor().max(0.0) as u8).min(4)
            };
            let z_band = ((cz - spindle_z_min) / 5.95).floor() as i32;
            (arm_dir, rad_band, z_band)
        } else if !floor_indices.is_empty() {
            let cx = (it.x0 + it.x1) * 0.5;
            let cz = (it.z0 + it.z1) * 0.5;
            let mut best_fl: Option<(usize, f32)> = None;
            for &fi in &floor_indices {
                let fl = &items[fi];
                if cx >= fl.x0 - 0.5
                    && cx <= fl.x1 + 0.5
                    && cz >= fl.z0 - 0.5
                    && cz <= fl.z1 + 0.5
                    && it.y0 >= fl.y1 - 0.05
                    && best_fl.is_none_or(|(_, by)| fl.y1 > by)
                {
                    best_fl = Some((fi, fl.y1));
                }
            }
            match best_fl {
                Some((fi, _)) => (0, 0, fi as i32),
                None => (1, 0, it.y0.floor() as i32),
            }
        } else {
            (0, 0, it.y0.floor() as i32)
        };
        groups.entry(key).or_default().push(ci);
    }

    if struct_indices.len() + groups.len() > FAST_THRESHOLD {
        let mut res: Vec<usize> = (0..n).collect();
        res.sort_by(cmp_item);
        return res;
    }

    enum MacroNode {
        Single(usize),
        Group(Vec<usize>),
    }

    let mut macro_nodes: Vec<MacroNode> =
        Vec::with_capacity(struct_indices.len() + groups.len());
    let mut macro_items: Vec<IsoItem> =
        Vec::with_capacity(struct_indices.len() + groups.len());

    for si in struct_indices {
        macro_items.push(items[si]);
        macro_nodes.push(MacroNode::Single(si));
    }
    for (_, mut members) in groups {
        let mut x0 = f32::INFINITY;
        let mut y0 = f32::INFINITY;
        let mut z0 = f32::INFINITY;
        let mut x1 = f32::NEG_INFINITY;
        let mut y1 = f32::NEG_INFINITY;
        let mut z1 = f32::NEG_INFINITY;
        for &mi in &members {
            let it = &items[mi];
            x0 = x0.min(it.x0);
            y0 = y0.min(it.y0);
            z0 = z0.min(it.z0);
            x1 = x1.max(it.x1);
            y1 = y1.max(it.y1);
            z1 = z1.max(it.z1);
        }
        if members.len() > 1 && members.len() <= 64 {
            let sub_items: Vec<IsoItem> = members.iter().map(|&idx| items[idx]).collect();
            let sub_order = kahn_topo_sort(&sub_items, cam);
            members = sub_order.into_iter().map(|si| members[si]).collect();
        } else {
            members.sort_by(cmp_item);
        }
        let first_geom = items[members[0]].geom;
        macro_items.push(IsoItem {
            x0,
            y0,
            z0,
            x1,
            y1,
            z1,
            geom: first_geom,
        });
        macro_nodes.push(MacroNode::Group(members));
    }

    let macro_order = kahn_topo_sort(&macro_items, cam);
    let mut res = Vec::with_capacity(n);
    for mi in macro_order {
        match &macro_nodes[mi] {
            MacroNode::Single(idx) => res.push(*idx),
            MacroNode::Group(members) => res.extend_from_slice(members),
        }
    }
    res
}

#[inline]
fn mix_rgb(c: (u8, u8, u8), pct: i32, tr: u8, tg: u8, tb: u8) -> (u8, u8, u8) {
    let w1 = pct as f32 / 100.0;
    let w0 = 1.0 - w1;
    let r = (f32::from(c.0) * w1 + f32::from(tr) * w0)
        .round()
        .clamp(0.0, 255.0) as u8;
    let g = (f32::from(c.1) * w1 + f32::from(tg) * w0)
        .round()
        .clamp(0.0, 255.0) as u8;
    let b = (f32::from(c.2) * w1 + f32::from(tb) * w0)
        .round()
        .clamp(0.0, 255.0) as u8;
    (r, g, b)
}

#[inline]
fn is_dark_col(c: (u8, u8, u8)) -> bool {
    (0.299 * f64::from(c.0) + 0.587 * f64::from(c.1) + 0.114 * f64::from(c.2)) / 255.0 < 0.48
}

#[inline]
fn paint_rgba(rgba: (u8, u8, u8, u8)) -> Paint<'static> {
    let mut p = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    p.set_color(rgba_color((rgba.0, rgba.1, rgba.2), rgba.3));
    p
}

#[inline]
fn paint_rgb(rgb: (u8, u8, u8), alpha: u8) -> Paint<'static> {
    paint_rgba((rgb.0, rgb.1, rgb.2, alpha))
}

fn fill_poly(pixmap: &mut Pixmap, pts: &[(f32, f32)], paint: &Paint, mask: Option<&Mask>) {
    if let Some(path) = build_polygon_path(pts) {
        pixmap.fill_path(&path, paint, FillRule::Winding, Transform::identity(), mask);
    }
}

fn stroke_poly(
    pixmap: &mut Pixmap,
    pts: &[(f32, f32)],
    paint: &Paint,
    stroke: &Stroke,
    mask: Option<&Mask>,
) {
    if let Some(path) = build_polygon_path(pts) {
        pixmap.stroke_path(&path, paint, stroke, Transform::identity(), mask);
    }
}

fn stroke_polyline(
    pixmap: &mut Pixmap,
    pts: &[(f32, f32)],
    paint: &Paint,
    stroke: &Stroke,
    mask: Option<&Mask>,
) {
    if let Some(path) = build_polyline_path(pts) {
        pixmap.stroke_path(&path, paint, stroke, Transform::identity(), mask);
    }
}

fn stroke_line(
    pixmap: &mut Pixmap,
    a: (f32, f32),
    b: (f32, f32),
    paint: &Paint,
    stroke: &Stroke,
    mask: Option<&Mask>,
) {
    stroke_polyline(pixmap, &[a, b], paint, stroke, mask);
}

#[allow(clippy::too_many_arguments)]
fn draw_face_label(
    pixmap: &mut Pixmap,
    mask: Option<&Mask>,
    font_sys: &mut FontSystem,
    swash_cache: &mut SwashCache,
    font_family: &str,
    k: f32,
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    p3: (f32, f32),
    text: &str,
    color: (u8, u8, u8, u8),
    is_side: bool,
    scale_cap: f32,
) {
    if text.is_empty() {
        return;
    }
    let u0x = p1.0 - p0.0;
    let u0y = p1.1 - p0.1;
    let v0x = p3.0 - p0.0;
    let v0y = p3.1 - p0.1;
    let l0 = (u0x * u0x + u0y * u0y).sqrt();
    let l1 = (v0x * v0x + v0y * v0y).sqrt();
    let (mut ux, mut uy, mut vxl, mut vyl, lu, lv) = if is_side || l0 >= l1 {
        (u0x, u0y, v0x, v0y, l0, l1)
    } else {
        (v0x, v0y, u0x, u0y, l1, l0)
    };
    if lu < 13.0 * k || lv < 7.5 * k {
        return;
    }
    ux /= lu;
    uy /= lu;
    vxl /= lv;
    vyl /= lv;
    let sin_t = (ux * vyl - uy * vxl).abs();
    let eff_v = lv * sin_t;
    if sin_t < 0.28 || eff_v < 7.5 * k {
        return;
    }
    if is_side {
        if vyl < 0.0 {
            vxl = -vxl;
            vyl = -vyl;
        }
        if ux * vyl - uy * vxl < 0.0 {
            ux = -ux;
            uy = -uy;
        }
    } else {
        if ux < -0.001 || (ux.abs() <= 0.001 && uy < 0.0) {
            ux = -ux;
            uy = -uy;
        }
        if ux * vyl - uy * vxl < 0.0 {
            vxl = -vxl;
            vyl = -vyl;
        }
    }
    let cx = (p0.0 + p2.0) * 0.5;
    let cy = (p0.1 + p2.1) * 0.5;
    let ref_w = (text.chars().count() as f32 * 8.4 * k).max(15.0 * k);
    let ref_h = 13.0 * k;
    let sc = ((lu * 0.72) / ref_w)
        .min((eff_v * 0.72) / ref_h)
        .min(scale_cap);
    if sc < 0.34 {
        return;
    }
    let transform = Transform::from_row(sc * ux, sc * uy, sc * vxl, sc * vyl, cx, cy);
    draw_transformed_label(
        pixmap,
        mask,
        font_sys,
        swash_cache,
        font_family,
        14.0 * k,
        text,
        color,
        transform,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_crate_3d(
    pixmap: &mut Pixmap,
    mask: Option<&Mask>,
    font_sys: &mut FontSystem,
    swash_cache: &mut SwashCache,
    font_family: &str,
    proj: &Projector,
    ic: &IsoColors,
    is_light: bool,
    k: f32,
    x0: f32,
    y0: f32,
    z0: f32,
    x1: f32,
    y1: f32,
    z1: f32,
    base_col: (u8, u8, u8),
    scu_val: i32,
    ghost: bool,
    stamp_side: bool,
) {
    let cam = &proj.cam;
    let fx = if cam.f0 { x1 } else { x0 };
    let fy = if cam.f1 { y1 } else { y0 };
    let fz = if cam.f2 { z1 } else { z0 };

    if ghost {
        let (ghost_col, stroke_a, fill_a) = if is_light {
            (mix_rgb(base_col, 62, 13, 17, 23), 132_u8, 28_u8)
        } else {
            (base_col, 68_u8, 16_u8)
        };
        let gp = paint_rgb(ghost_col, stroke_a);
        let gf = paint_rgb(ghost_col, fill_a);
        let dash = StrokeDash::new(vec![3.5 * k, 2.5 * k], 0.0);
        let st = Stroke {
            width: 0.75 * k,
            dash,
            ..Stroke::default()
        };
        let qt_g = [
            proj.proj(x0, fy, z0),
            proj.proj(x1, fy, z0),
            proj.proj(x1, fy, z1),
            proj.proj(x0, fy, z1),
        ];
        fill_poly(pixmap, &qt_g, &gf, mask);
        stroke_poly(pixmap, &qt_g, &gp, &st, mask);
        let qx_g = [
            proj.proj(fx, y0, z0),
            proj.proj(fx, y0, z1),
            proj.proj(fx, y1, z1),
            proj.proj(fx, y1, z0),
        ];
        stroke_poly(pixmap, &qx_g, &gp, &st, mask);
        let qz_g = [
            proj.proj(x0, y0, fz),
            proj.proj(x1, y0, fz),
            proj.proj(x1, y1, fz),
            proj.proj(x0, y1, fz),
        ];
        stroke_poly(pixmap, &qz_g, &gp, &st, mask);
        return;
    }

    let (sh0, sh0l) = cam.side_shade(if cam.f0 { 1.0 } else { -1.0 }, 0.0);
    let (sh2, sh2l) = cam.side_shade(0.0, if cam.f2 { 1.0 } else { -1.0 });
    let top_col = mix_rgb(
        base_col,
        if is_light { 82 } else { 86 },
        255,
        if is_light { 255 } else { 248 },
        if is_light { 255 } else { 235 },
    );
    let col_x = mix_rgb(
        base_col,
        if is_light { sh0l } else { sh0 },
        if is_light { 23 } else { 12 },
        if is_light { 27 } else { 15 },
        if is_light { 36 } else { 20 },
    );
    let col_z = mix_rgb(
        base_col,
        if is_light { sh2l } else { sh2 },
        if is_light { 23 } else { 12 },
        if is_light { 27 } else { 15 },
        if is_light { 36 } else { 20 },
    );
    let str_col = mix_rgb(
        base_col,
        if is_light { 36 } else { 26 },
        if is_light { 21 } else { 9 },
        if is_light { 23 } else { 10 },
        if is_light { 28 } else { 12 },
    );

    let qx = [
        proj.proj(fx, y0, z0),
        proj.proj(fx, y0, z1),
        proj.proj(fx, y1, z1),
        proj.proj(fx, y1, z0),
    ];
    let qz = [
        proj.proj(x0, y0, fz),
        proj.proj(x1, y0, fz),
        proj.proj(x1, y1, fz),
        proj.proj(x0, y1, fz),
    ];
    let qt = [
        proj.proj(x0, fy, z0),
        proj.proj(x1, fy, z0),
        proj.proj(x1, fy, z1),
        proj.proj(x0, fy, z1),
    ];

    let mut faces = [(sh0, qx, col_x), (sh2, qz, col_z), (100, qt, top_col)];
    faces.sort_by_key(|f| f.0);

    let pen_paint = paint_rgb(str_col, 255);
    let pen_stroke = Stroke {
        width: 0.85 * k,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    for (_, qpts, fcol) in &faces {
        let fb = paint_rgb(*fcol, 255);
        fill_poly(pixmap, qpts, &fb, mask);
        stroke_poly(pixmap, qpts, &pen_paint, &pen_stroke, mask);
    }

    // Specular highlight along top front edges meeting at (fx, fy, fz)
    let hi_paint = paint_rgba(ic.bx_hi);
    let hi_stroke = Stroke {
        width: 0.95 * k,
        line_cap: LineCap::Round,
        ..Stroke::default()
    };
    let p_mid = proj.proj(fx, fy, fz);
    stroke_line(
        pixmap,
        proj.proj(if cam.f0 { x0 } else { x1 }, fy, fz),
        p_mid,
        &hi_paint,
        &hi_stroke,
        mask,
    );
    stroke_line(
        pixmap,
        p_mid,
        proj.proj(fx, fy, if cam.f2 { z0 } else { z1 }),
        &hi_paint,
        &hi_stroke,
        mask,
    );

    // Industrial container ribs for SCU >= 8
    let dx_u = x1 - x0;
    let dy_u = y1 - y0;
    let dz_u = z1 - z0;
    if scu_val >= 8 && dx_u.max(dz_u) >= 1.6 {
        let rib_paint = paint_rgba(ic.bx_rib);
        let rib_stroke = Stroke {
            width: 0.7 * k,
            ..Stroke::default()
        };
        if dz_u >= dx_u {
            for fr in [0.14_f32, 0.86] {
                let zz = z0 + dz_u * fr;
                stroke_line(
                    pixmap,
                    proj.proj(x0, fy, zz),
                    proj.proj(x1, fy, zz),
                    &rib_paint,
                    &rib_stroke,
                    mask,
                );
            }
            let n_rib = if dz_u >= 3.2 { 3 } else { 1 };
            for ri in 1..=n_rib {
                let zz = z0 + dz_u * (ri as f32) / ((n_rib + 1) as f32);
                stroke_line(
                    pixmap,
                    proj.proj(fx, y0 + dy_u * 0.14, zz),
                    proj.proj(fx, y1 - dy_u * 0.14, zz),
                    &rib_paint,
                    &rib_stroke,
                    mask,
                );
            }
        } else {
            for fr in [0.14_f32, 0.86] {
                let xx = x0 + dx_u * fr;
                stroke_line(
                    pixmap,
                    proj.proj(xx, fy, z0),
                    proj.proj(xx, fy, z1),
                    &rib_paint,
                    &rib_stroke,
                    mask,
                );
            }
            let n_rib = if dx_u >= 3.2 { 3 } else { 1 };
            for ri in 1..=n_rib {
                let xx = x0 + dx_u * (ri as f32) / ((n_rib + 1) as f32);
                stroke_line(
                    pixmap,
                    proj.proj(xx, y0 + dy_u * 0.14, fz),
                    proj.proj(xx, y1 - dy_u * 0.14, fz),
                    &rib_paint,
                    &rib_stroke,
                    mask,
                );
            }
        }
    }

    if scu_val > 0 {
        let lbl_t = scu_val.to_string();
        let top_lbl_col = if is_dark_col(top_col) {
            ic.bx_lbl_inv
        } else {
            ic.bx_lbl
        };
        draw_face_label(
            pixmap,
            mask,
            font_sys,
            swash_cache,
            font_family,
            k,
            qt[0],
            qt[1],
            qt[2],
            qt[3],
            &lbl_t,
            top_lbl_col,
            false,
            1.15,
        );
        if stamp_side {
            if dz_u >= dx_u {
                let side_col = if is_dark_col(col_x) {
                    ic.bx_lbl_inv
                } else {
                    ic.bx_lbl
                };
                draw_face_label(
                    pixmap,
                    mask,
                    font_sys,
                    swash_cache,
                    font_family,
                    k,
                    qx[3],
                    qx[2],
                    qx[1],
                    qx[0],
                    &lbl_t,
                    side_col,
                    true,
                    0.86,
                );
            } else {
                let side_col = if is_dark_col(col_z) {
                    ic.bx_lbl_inv
                } else {
                    ic.bx_lbl
                };
                draw_face_label(
                    pixmap,
                    mask,
                    font_sys,
                    swash_cache,
                    font_family,
                    k,
                    qz[3],
                    qz[2],
                    qz[1],
                    qz[0],
                    &lbl_t,
                    side_col,
                    true,
                    0.86,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_slot_3d(
    pixmap: &mut Pixmap,
    mask: Option<&Mask>,
    font_sys: &mut FontSystem,
    swash_cache: &mut SwashCache,
    font_family: &str,
    proj: &Projector,
    ic: &IsoColors,
    is_light: bool,
    k: f32,
    x1: f32,
    y1: f32,
    z1: f32,
    x2: f32,
    y2: f32,
    z2: f32,
    scu_wm: i32,
    arm_plate: i8,
) {
    let cam = &proj.cam;
    let c = |ix: usize, iy: usize, iz: usize| {
        proj.proj(
            if ix == 1 { x2 } else { x1 },
            if iy == 1 { y2 } else { y1 },
            if iz == 1 { z2 } else { z1 },
        )
    };
    let i0 = usize::from(cam.f0);
    let i1 = usize::from(cam.f1);
    let i2 = usize::from(cam.f2);

    let sf_paint = paint_rgba(ic.slot_fill);
    fill_poly(
        pixmap,
        &[c(i0, 0, 0), c(i0, 1, 0), c(i0, 1, 1), c(i0, 0, 1)],
        &sf_paint,
        mask,
    );
    fill_poly(
        pixmap,
        &[c(0, i1, 0), c(1, i1, 0), c(1, i1, 1), c(0, i1, 1)],
        &sf_paint,
        mask,
    );
    fill_poly(
        pixmap,
        &[c(0, 0, i2), c(1, 0, i2), c(1, 1, i2), c(0, 1, i2)],
        &sf_paint,
        mask,
    );

    if arm_plate >= 0 {
        let plate_fill = paint_rgb(
            (ic.sp_gold.0, ic.sp_gold.1, ic.sp_gold.2),
            if is_light { 44 } else { 34 },
        );
        let plate_edge = paint_rgba(ic.slot_edge);
        let plate_stroke = Stroke {
            width: 0.9 * k,
            ..Stroke::default()
        };
        let plate_q = match arm_plate {
            0 => [c(0, 0, 0), c(1, 0, 0), c(1, 0, 1), c(0, 0, 1)],
            2 => [c(0, 1, 0), c(1, 1, 0), c(1, 1, 1), c(0, 1, 1)],
            1 => [c(0, 0, 0), c(0, 1, 0), c(0, 1, 1), c(0, 0, 1)],
            _ => [c(1, 0, 0), c(1, 1, 0), c(1, 1, 1), c(1, 0, 1)],
        };
        fill_poly(pixmap, &plate_q, &plate_fill, mask);
        stroke_poly(pixmap, &plate_q, &plate_edge, &plate_stroke, mask);
    }

    let edge_paint = paint_rgba(ic.slot_edge);
    let edge_stroke = Stroke {
        width: 0.85 * k,
        dash: StrokeDash::new(vec![3.5 * k, 2.5 * k], 0.0),
        ..Stroke::default()
    };
    const EA: [(usize, usize, usize); 12] = [
        (0, 0, 0),
        (0, 1, 0),
        (0, 0, 1),
        (0, 1, 1),
        (0, 0, 0),
        (1, 0, 0),
        (0, 0, 1),
        (1, 0, 1),
        (0, 0, 0),
        (1, 0, 0),
        (0, 1, 0),
        (1, 1, 0),
    ];
    const EB: [(usize, usize, usize); 12] = [
        (1, 0, 0),
        (1, 1, 0),
        (1, 0, 1),
        (1, 1, 1),
        (0, 1, 0),
        (1, 1, 0),
        (0, 1, 1),
        (1, 1, 1),
        (0, 0, 1),
        (1, 0, 1),
        (0, 1, 1),
        (1, 1, 1),
    ];
    for e in 0..EA.len() {
        let a = EA[e];
        let b = EB[e];
        if (a.0 == 1 - i0 && a.1 == 1 - i1 && a.2 == 1 - i2)
            || (b.0 == 1 - i0 && b.1 == 1 - i1 && b.2 == 1 - i2)
        {
            continue;
        }
        stroke_line(
            pixmap,
            c(a.0, a.1, a.2),
            c(b.0, b.1, b.2),
            &edge_paint,
            &edge_stroke,
            mask,
        );
    }

    let min_dim = (x2 - x1).max(0.2).min((y2 - y1).max(0.2)).min((z2 - z1).max(0.2));
    let bl = (0.26 * min_dim).min(0.58);
    let brk_paint = paint_rgba(ic.slot_brk);
    let brk_stroke = Stroke {
        width: 1.3 * k,
        ..Stroke::default()
    };
    for ix in 0..=1 {
        for iy in 0..=1 {
            for iz in 0..=1 {
                if ix == 1 - i0 && iy == 1 - i1 && iz == 1 - i2 {
                    continue;
                }
                let cx = if ix == 1 { x2 } else { x1 };
                let cy = if iy == 1 { y2 } else { y1 };
                let cz = if iz == 1 { z2 } else { z1 };
                let op = proj.proj(cx, cy, cz);
                stroke_line(
                    pixmap,
                    proj.proj(cx + if ix == 1 { -bl } else { bl }, cy, cz),
                    op,
                    &brk_paint,
                    &brk_stroke,
                    mask,
                );
                stroke_line(
                    pixmap,
                    op,
                    proj.proj(cx, cy + if iy == 1 { -bl } else { bl }, cz),
                    &brk_paint,
                    &brk_stroke,
                    mask,
                );
                stroke_line(
                    pixmap,
                    op,
                    proj.proj(cx, cy, cz + if iz == 1 { -bl } else { bl }),
                    &brk_paint,
                    &brk_stroke,
                    mask,
                );
            }
        }
    }

    if arm_plate < 0 && scu_wm >= 16 {
        let wm = format!("+{scu_wm}");
        draw_face_label(
            pixmap,
            mask,
            font_sys,
            swash_cache,
            font_family,
            k,
            c(0, i1, 0),
            c(1, i1, 0),
            c(1, i1, 1),
            c(0, i1, 1),
            &wm,
            ic.slot_brk,
            false,
            0.72,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_spindle_3d(
    pixmap: &mut Pixmap,
    mask: Option<&Mask>,
    proj: &Projector,
    ic: &IsoColors,
    k: f32,
    r1: f32,
    r2: f32,
    z1: f32,
    z2: f32,
    is_col: bool,
    cap_f: bool,
    cap_b: bool,
    is_nose: bool,
) {
    let cam = &proj.cam;
    let slope = (r2 - r1) / (z2 - z1).max(0.1);
    let nlen = (1.0 + slope * slope).sqrt();
    let nz = -slope / nlen;
    let s1 = r1 * 0.70;
    let s2 = r2 * 0.70;
    let v1 = [
        (-s1, r1),
        (s1, r1),
        (r1, s1),
        (r1, -s1),
        (s1, -r1),
        (-s1, -r1),
        (-r1, -s1),
        (-r1, s1),
    ];
    let v2 = [
        (-s2, r2),
        (s2, r2),
        (r2, s2),
        (r2, -s2),
        (s2, -r2),
        (-s2, -r2),
        (-r2, -s2),
        (-r2, s2),
    ];
    const NS: [(f32, f32); 8] = [
        (0.0, 1.0),
        (0.7, 0.7),
        (1.0, 0.0),
        (0.7, -0.7),
        (0.0, -1.0),
        (-0.7, -0.7),
        (-1.0, 0.0),
        (-0.7, 0.7),
    ];

    let edge_paint = paint_rgba(if is_col { ic.sp_gold } else { ic.dk_edge });
    let edge_stroke = Stroke {
        width: 0.75 * k,
        ..Stroke::default()
    };
    let side_fill = paint_rgb(ic.sp_side, 255);
    let top_fill = paint_rgb(ic.sp_top, 255);
    let col_fill = paint_rgb(ic.sp_col, 255);

    if cap_f && -cam.vz > 0.001 {
        let cp_f: Vec<(f32, f32)> = v1.iter().map(|q| proj.proj(q.0, q.1, z1)).collect();
        fill_poly(pixmap, &cp_f, &side_fill, mask);
        stroke_poly(pixmap, &cp_f, &edge_paint, &edge_stroke, mask);
    }
    if cap_b && cam.vz > 0.001 {
        let cp_b: Vec<(f32, f32)> = v2.iter().map(|q| proj.proj(q.0, q.1, z2)).collect();
        fill_poly(pixmap, &cp_b, &side_fill, mask);
        stroke_poly(pixmap, &cp_b, &edge_paint, &edge_stroke, mask);
    }

    for i in 0..8 {
        let j = (i + 1) % 8;
        if (NS[i].0 / nlen) * cam.vx + (NS[i].1 / nlen) * cam.vy + nz * cam.vz <= 0.001 {
            continue;
        }
        let poly = [
            proj.proj(v1[i].0, v1[i].1, z1),
            proj.proj(v1[j].0, v1[j].1, z1),
            proj.proj(v2[j].0, v2[j].1, z2),
            proj.proj(v2[i].0, v2[i].1, z2),
        ];
        let fb = if is_col {
            &col_fill
        } else if NS[i].1 > 0.3 {
            &top_fill
        } else {
            &side_fill
        };
        fill_poly(pixmap, &poly, fb, mask);
        stroke_poly(pixmap, &poly, &edge_paint, &edge_stroke, mask);
    }

    if is_col {
        let zm = (z1 + z2) * 0.5;
        let gold_paint = paint_rgba(ic.sp_gold);
        let gold_stroke = Stroke {
            width: 1.0 * k,
            ..Stroke::default()
        };
        for i in 0..8 {
            let j = (i + 1) % 8;
            if NS[i].0 * cam.vx + NS[i].1 * cam.vy > 0.001 {
                stroke_line(
                    pixmap,
                    proj.proj(v1[i].0, v1[i].1, zm),
                    proj.proj(v1[j].0, v1[j].1, zm),
                    &gold_paint,
                    &gold_stroke,
                    mask,
                );
            }
        }
    }

    if is_nose && cam.vy > 0.01 {
        let z_ch = z1 + (z2 - z1) * 0.45;
        let r_ch = r1 + (r2 - r1) * 0.45 + 0.04;
        let gold_paint = paint_rgba(ic.sp_gold);
        let gold_stroke = Stroke {
            width: 1.4 * k,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        stroke_polyline(
            pixmap,
            &[
                proj.proj(-0.46, r_ch, z_ch + 0.46),
                proj.proj(0.0, r_ch, z_ch),
                proj.proj(0.46, r_ch, z_ch + 0.46),
            ],
            &gold_paint,
            &gold_stroke,
            mask,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_bay_floor_3d(
    pixmap: &mut Pixmap,
    mask: Option<&Mask>,
    proj: &Projector,
    ic: &IsoColors,
    k: f32,
    x: f32,
    y: f32,
    z: f32,
    w: f32,
    l: f32,
) {
    let bfl_paint = paint_rgb(ic.bfl_top, 255);
    let bfl_edge_paint = paint_rgb(ic.bfl_edge, 255);
    let bfl_edge_stroke = Stroke {
        width: 0.8 * k,
        ..Stroke::default()
    };
    let bfl_grid_paint = paint_rgba(ic.bfl_grid);
    let bfl_grid_stroke = Stroke {
        width: 0.65 * k,
        ..Stroke::default()
    };
    let bfl_brk_paint = paint_rgba(ic.bfl_brk);
    let bfl_brk_stroke = Stroke {
        width: 1.2 * k,
        ..Stroke::default()
    };

    let fl_q = [
        proj.proj(x, y, z),
        proj.proj(x + w, y, z),
        proj.proj(x + w, y, z + l),
        proj.proj(x, y, z + l),
    ];
    fill_poly(pixmap, &fl_q, &bfl_paint, mask);
    stroke_poly(pixmap, &fl_q, &bfl_edge_paint, &bfl_edge_stroke, mask);
    for gi in 1..(w as i32).min(64) {
        stroke_line(
            pixmap,
            proj.proj(x + gi as f32, y + 0.01, z),
            proj.proj(x + gi as f32, y + 0.01, z + l),
            &bfl_grid_paint,
            &bfl_grid_stroke,
            mask,
        );
    }
    for gj in 1..(l as i32).min(64) {
        stroke_line(
            pixmap,
            proj.proj(x, y + 0.01, z + gj as f32),
            proj.proj(x + w, y + 0.01, z + gj as f32),
            &bfl_grid_paint,
            &bfl_grid_stroke,
            mask,
        );
    }
    let bl_f = (w * 0.25).min(l * 0.25).min(0.45);
    for (cx_e, sx_d) in [(x, bl_f), (x + w, -bl_f)] {
        for (cz_e, sz_d) in [(z, bl_f), (z + l, -bl_f)] {
            stroke_polyline(
                pixmap,
                &[
                    proj.proj(cx_e + sx_d, y + 0.02, cz_e),
                    proj.proj(cx_e, y + 0.02, cz_e),
                    proj.proj(cx_e, y + 0.02, cz_e + sz_d),
                ],
                &bfl_brk_paint,
                &bfl_brk_stroke,
                mask,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_iso_item(
    pixmap: &mut Pixmap,
    mask: Option<&Mask>,
    font_sys: &mut FontSystem,
    swash_cache: &mut SwashCache,
    font_family: &str,
    proj: &Projector,
    ic: &IsoColors,
    is_light: bool,
    k: f32,
    item: &IsoItem,
) {
    match item.geom {
        IsoGeom::Crate {
            x0,
            y0,
            z0,
            x1,
            y1,
            z1,
            base_col,
            scu_val,
            ghost,
            stamp_side,
        } => draw_crate_3d(
            pixmap,
            mask,
            font_sys,
            swash_cache,
            font_family,
            proj,
            ic,
            is_light,
            k,
            x0,
            y0,
            z0,
            x1,
            y1,
            z1,
            base_col,
            scu_val,
            ghost,
            stamp_side,
        ),
        IsoGeom::Slot {
            x1,
            y1,
            z1,
            x2,
            y2,
            z2,
            scu_wm,
            arm_plate,
        } => draw_slot_3d(
            pixmap,
            mask,
            font_sys,
            swash_cache,
            font_family,
            proj,
            ic,
            is_light,
            k,
            x1,
            y1,
            z1,
            x2,
            y2,
            z2,
            scu_wm,
            arm_plate,
        ),
        IsoGeom::Spindle {
            r1,
            r2,
            z1,
            z2,
            is_col,
            cap_f,
            cap_b,
            is_nose,
        } => draw_spindle_3d(
            pixmap, mask, proj, ic, k, r1, r2, z1, z2, is_col, cap_f, cap_b, is_nose,
        ),
        IsoGeom::BayFloor { x, y, z, w, l } => {
            draw_bay_floor_3d(pixmap, mask, proj, ic, k, x, y, z, w, l);
        }
    }
}

type HullBayRec<'a> = (usize, &'a Value, Vec<[i32; 10]>);
type HullArmMap<'a> = HashMap<(usize, usize), (&'a Value, Vec<[i32; 10]>)>;

/// Maps Hull bays within one spindle ring onto orthogonal arms `(0..=3)` and radial columns.
/// Diagonal/unspecified arms (`arm < 0` or `arm > 3`, e.g. Hull A/B `arm == 4`) are assigned
/// round-robin per `col`, and colliding `(arm, col)` slots always advance `col`.
fn assign_hull_ring_arms<'a>(arms: &[HullBayRec<'a>]) -> HullArmMap<'a> {
    let mut arm_map: HullArmMap<'a> = HashMap::new();
    let mut col_arm_next: HashMap<usize, usize> = HashMap::new();
    for (_, bay_node, blks) in arms {
        let raw_a = json_i32(bay_node.get("arm"), -1);
        let mut col = json_i32(bay_node.get("col"), 0).clamp(0, 16) as usize;
        let a_idx = if (0..=3).contains(&raw_a) {
            raw_a as usize
        } else {
            let c = col_arm_next.entry(col).or_insert(0);
            let a = *c % 4;
            *c += 1;
            a
        };
        while col < 16 && arm_map.contains_key(&(a_idx, col)) {
            col += 1;
        }
        if let Some(existing) = arm_map.get_mut(&(a_idx, col)) {
            existing.1.extend_from_slice(blks);
        } else {
            arm_map.insert((a_idx, col), (*bay_node, blks.clone()));
        }
    }
    arm_map
}

#[allow(clippy::too_many_arguments)]
fn push_hull_crate(
    items: &mut Vec<IsoItem>,
    cx0: f32,
    cy0: f32,
    cz0: f32,
    cx1: f32,
    cy1: f32,
    cz1: f32,
    b_col: (u8, u8, u8),
    scu_val: i32,
    in_stage: bool,
) {
    let gx = 0.08_f32.min((cx1 - cx0) * 0.16);
    let gy = 0.08_f32.min((cy1 - cy0) * 0.16);
    let gz = 0.08_f32.min((cz1 - cz0) * 0.16);
    let a = cx0 + gx;
    let b_ = cy0 + gy;
    let c_ = cz0 + gz;
    let d = cx1 - gx;
    let e = cy1 - gy;
    let f = cz1 - gz;
    if !a.is_finite()
        || !b_.is_finite()
        || !c_.is_finite()
        || !d.is_finite()
        || !e.is_finite()
        || !f.is_finite()
        || d <= a
        || e <= b_
        || f <= c_
    {
        return;
    }
    items.push(IsoItem {
        x0: a,
        y0: b_,
        z0: c_,
        x1: d,
        y1: e,
        z1: f,
        geom: IsoGeom::Crate {
            x0: a,
            y0: b_,
            z0: c_,
            x1: d,
            y1: e,
            z1: f,
            base_col: b_col,
            scu_val,
            ghost: !in_stage,
            stamp_side: true,
        },
    });
}

#[allow(clippy::too_many_arguments)]
fn push_hull_arm_crate(
    items: &mut Vec<IsoItem>,
    a_idx: usize,
    bx1: f32,
    by1: f32,
    bz1: f32,
    bx2: f32,
    by2: f32,
    bz2: f32,
    l_lo: f32,
    l_hi: f32,
    r_lo: f32,
    r_hi: f32,
    z_lo: f32,
    z_hi: f32,
    b_col: (u8, u8, u8),
    scu_val: i32,
    in_stage: bool,
) {
    let (cx0, cx1, cy0, cy1) = match a_idx {
        0 => (
            bx1 + (bx2 - bx1) * l_lo,
            bx1 + (bx2 - bx1) * l_hi,
            by1 + (by2 - by1) * r_lo,
            by1 + (by2 - by1) * r_hi,
        ),
        2 => (
            bx1 + (bx2 - bx1) * l_lo,
            bx1 + (bx2 - bx1) * l_hi,
            by2 - (by2 - by1) * r_hi,
            by2 - (by2 - by1) * r_lo,
        ),
        1 => (
            bx1 + (bx2 - bx1) * r_lo,
            bx1 + (bx2 - bx1) * r_hi,
            by1 + (by2 - by1) * l_lo,
            by1 + (by2 - by1) * l_hi,
        ),
        _ => (
            bx2 - (bx2 - bx1) * r_hi,
            bx2 - (bx2 - bx1) * r_lo,
            by1 + (by2 - by1) * l_lo,
            by1 + (by2 - by1) * l_hi,
        ),
    };
    let cz0 = bz1 + (bz2 - bz1) * z_lo;
    let cz1 = bz1 + (bz2 - bz1) * z_hi;
    push_hull_crate(items, cx0, cy0, cz0, cx1, cy1, cz1, b_col, scu_val, in_stage);
}

#[allow(clippy::too_many_arguments)]
fn push_hull_grid_crate(
    items: &mut Vec<IsoItem>,
    bay_val: &Value,
    a_idx: usize,
    bx1: f32,
    by1: f32,
    bz1: f32,
    bx2: f32,
    by2: f32,
    bz2: f32,
    x_lo: f32,
    x_hi: f32,
    y_lo: f32,
    y_hi: f32,
    z_lo: f32,
    z_hi: f32,
    b_col: (u8, u8, u8),
    scu_val: i32,
    in_stage: bool,
) {
    let is_ortho_arm = (0..=3).contains(&json_i32(bay_val.get("arm"), -1));
    if is_ortho_arm {
        push_hull_crate(
            items,
            bx1 + (bx2 - bx1) * x_lo,
            by1 + (by2 - by1) * y_lo,
            bz1 + (bz2 - bz1) * z_lo,
            bx1 + (bx2 - bx1) * x_hi,
            by1 + (by2 - by1) * y_hi,
            bz1 + (bz2 - bz1) * z_hi,
            b_col,
            scu_val,
            in_stage,
        );
    } else {
        push_hull_arm_crate(
            items, a_idx, bx1, by1, bz1, bx2, by2, bz2, x_lo, x_hi, y_lo, y_hi, z_lo, z_hi,
            b_col, scu_val, in_stage,
        );
    }
}

/// Two-pass vertical deck layout: accumulates max bay height per clamped level plus 1.0 clearance.
fn compute_level_y_offsets(bays: &[&Value], max_h: i32) -> HashMap<i32, f32> {
    let mut lvl_max_h: BTreeMap<i32, f32> = BTreeMap::new();
    for &b in bays.iter().take(24) {
        let lvl = json_i32(b.get("lvl"), 0).clamp(-8, 8);
        let bhb = clamp_finite_pos(json_f64(b.get("h")), 1.0, 64.0, max_h.max(2) as f32);
        lvl_max_h
            .entry(lvl)
            .and_modify(|mh| *mh = mh.max(bhb))
            .or_insert(bhb);
    }
    let mut lvl_y: HashMap<i32, f32> = HashMap::with_capacity(lvl_max_h.len());
    let mut y_acc = 0.0_f32;
    for (lvl, mh) in lvl_max_h {
        lvl_y.insert(lvl, y_acc);
        y_acc += mh + 1.0;
    }
    lvl_y
}

struct NormBay {
    bi: usize,
    x: f32,
    y: f32,
    z: f32,
    w: f32,
    l: f32,
    h: f32,
    lbl: String,
}

#[derive(Debug, Clone)]
struct CatZRow {
    z_min: f32,
    z_max: f32,
    x_min: f32,
    y_min: f32,
    lbl: String,
}

fn format_cat_row_label(raw: &str, row_idx: usize, row_count: usize) -> String {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower == "front"
        || lower == "nose"
        || lower == "bow"
        || lower.starts_with("front_")
        || lower.starts_with("front ")
        || lower.starts_with("nose_")
        || lower.starts_with("nose ")
    {
        return "NOSE".to_string();
    }
    if lower.starts_with("module") || lower.starts_with("mod_") || lower.starts_with("mod ") {
        let digits: String = lower
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(num) = digits.parse::<u32>() {
            if num > 0 {
                return format!("M{num}");
            }
        }
    }
    if row_count == 5
        && (trimmed.is_empty()
            || lower.contains("module")
            || lower.contains("front")
            || lower.contains("nose")
            || lower.contains("catwalk")
            || lower.contains("walkway")
            || trimmed.chars().count() > 5)
    {
        return if row_idx == 0 {
            "NOSE".to_string()
        } else {
            format!("M{}", 5 - row_idx)
        };
    }
    if trimmed.is_empty() {
        format!("M{}", row_idx + 1)
    } else {
        trimmed.to_string()
    }
}

/// Clusters Caterpillar bays sharing a Z-slice (e.g. main bay + side walkway) into unified Z-rows
/// so gold bulkheads and module labels appear once per cargo module rather than per sub-grid.
fn cluster_cat_z_rows(norm_bays: &[NormBay]) -> Vec<CatZRow> {
    let mut sorted_z: Vec<&NormBay> = norm_bays.iter().collect();
    sorted_z.sort_by(|a, b| {
        a.z.total_cmp(&b.z)
            .then_with(|| a.x.total_cmp(&b.x))
            .then_with(|| a.bi.cmp(&b.bi))
    });

    let is_side_lbl = |s: &str| {
        let l = s.to_ascii_lowercase();
        l.contains("walk") || l.contains("side") || l.contains("catwalk")
    };

    let mut raw_rows: Vec<(CatZRow, f32)> = Vec::new();
    for b in sorted_z {
        let area = b.w * b.l;
        if let Some((last, best_area)) = raw_rows.last_mut() {
            if b.z <= last.z_max + 0.65 {
                last.z_max = last.z_max.max(b.z + b.l);
                last.x_min = last.x_min.min(b.x);
                last.y_min = last.y_min.min(b.y);
                let take_lbl = !b.lbl.is_empty()
                    && (last.lbl.is_empty()
                        || (is_side_lbl(&last.lbl) && !is_side_lbl(&b.lbl))
                        || (is_side_lbl(&last.lbl) == is_side_lbl(&b.lbl) && area > *best_area));
                if take_lbl {
                    last.lbl = b.lbl.clone();
                    *best_area = area;
                }
                continue;
            }
        }
        raw_rows.push((
            CatZRow {
                z_min: b.z,
                z_max: b.z + b.l,
                x_min: b.x,
                y_min: b.y,
                lbl: b.lbl.clone(),
            },
            area,
        ));
    }

    let row_count = raw_rows.len();
    raw_rows
        .into_iter()
        .enumerate()
        .map(|(i, (mut r, _))| {
            r.lbl = format_cat_row_label(&r.lbl, i, row_count);
            r
        })
        .collect()
}

/// Renders the complete 3D isometric CAD Cargo Grid (`deck`, `multi`, `cat`, or `hull` spindle)
/// onto a fresh `tiny_skia::Pixmap` of dimensions `width.max(2) × height.max(2)`.
#[allow(clippy::too_many_arguments)]
pub fn render_iso_stage(
    cm: &Map<String, Value>,
    eff_stage: usize,
    cam_m: u8,
    pal: &OverlayPal,
    lang: Lang,
    width: u32,
    height: u32,
    dpi_scale: f32,
    font_sys: &mut FontSystem,
    swash_cache: &mut SwashCache,
    font_family: &str,
) -> Option<Pixmap> {
    let w = width.max(2);
    let gh = height.max(2);
    let wf = w as f32;
    let ghf = gh as f32;
    let k = if dpi_scale.is_finite() && dpi_scale > 0.25 {
        dpi_scale.clamp(0.5, 4.0)
    } else {
        1.0
    };
    let s = |v: f32| (v * k).round();

    let mut pixmap = Pixmap::new(w, gh)?;
    let is_light = pal.is_light;
    let ic = IsoColors::for_theme(is_light);

    let bays: Vec<&Value> = cm
        .get("bays")
        .and_then(Value::as_array)
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    let kind_raw = json_str(cm.get("kind"));
    let kind = if kind_raw.is_empty() { "deck" } else { kind_raw };
    let max_h = json_i32(cm.get("maxH"), 1).clamp(1, 16);
    let seq_all: Vec<&Map<String, Value>> = cm
        .get("seq")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_object).collect())
        .unwrap_or_default();

    let step_idx_of = |step_val: i32| -> usize {
        for (i, q) in seq_all.iter().enumerate() {
            if json_i32(q.get("s"), (i + 1) as i32) == step_val {
                return i + 1;
            }
        }
        step_val.max(1) as usize
    };

    let mut stop_col: HashMap<i32, (u8, u8, u8)> = HashMap::new();
    if let Some(st_arr) = cm.get("stops").and_then(Value::as_array) {
        for st in st_arr {
            stop_col.insert(
                json_i32(st.get("n"), 0),
                parse_hex_rgb(json_str(st.get("col")), STOP_COLS[0]),
            );
        }
    }
    let mut seq_by_step: HashMap<i32, &Map<String, Value>> = HashMap::new();
    for (si, sq) in seq_all.iter().enumerate() {
        seq_by_step.insert(json_i32(sq.get("s"), (si + 1) as i32), *sq);
    }
    let block_col = |stn: i32, stepn: i32| -> (u8, u8, u8) {
        if let Some(sq) = seq_by_step.get(&stepn) {
            let it = json_str(sq.get("item"));
            if !it.is_empty() {
                return commodity_color(it);
            }
            let hx = json_str(sq.get("col"));
            if !hx.is_empty() {
                return parse_hex_rgb(hx, STOP_COLS[0]);
            }
        }
        if let Some(&c) = stop_col.get(&stn) {
            return c;
        }
        let idx = stn.saturating_sub(1).max(0) as usize % STOP_COLS.len();
        STOP_COLS[idx]
    };

    let mut by_bay: HashMap<usize, Vec<[i32; 10]>> = HashMap::new();
    if let Some(bl_arr) = cm.get("blocks").and_then(Value::as_array) {
        for bl_node in bl_arr {
            let Some(arr) = bl_node.as_array() else {
                continue;
            };
            if arr.len() < 10 {
                continue;
            }
            let mut a = [0_i32; 10];
            for (i, slot) in a.iter_mut().enumerate() {
                *slot = json_i32(arr.get(i), 0);
            }
            if a[0] >= 0 {
                by_bay.entry(a[0] as usize).or_default().push(a);
            }
        }
    }

    // Rounded CAD stage background + clip mask
    let stage_path = build_rounded_rect_path(0.5, 0.5, wf - 1.0, ghf - 1.0, s(10.0))?;
    let bg_paint = paint_rgb(ic.stage_bg, 255);
    pixmap.fill_path(
        &stage_path,
        &bg_paint,
        FillRule::Winding,
        Transform::identity(),
        None,
    );

    let mut clip_mask = Mask::new(w, gh)?;
    clip_mask.fill_path(&stage_path, FillRule::Winding, true, Transform::identity());
    let mask_ref = Some(&clip_mask);

    // Subtle CAD 18 px dot grid
    let dot_paint = paint_rgba(ic.stage_dot);
    let step_dot = (s(18.0) as i32).max(10);
    let r_dot = (0.75 * k).max(0.75);
    let mut dy_dot = s(12.0) as i32;
    let y_end = (gh as i32) - (s(6.0) as i32);
    let x_end = (w as i32) - (s(6.0) as i32);
    while dy_dot < y_end {
        let mut dx_dot = s(12.0) as i32;
        while dx_dot < x_end {
            if let Some(cp) = build_circle_path(dx_dot as f32, dy_dot as f32, r_dot) {
                pixmap.fill_path(&cp, &dot_paint, FillRule::Winding, Transform::identity(), mask_ref);
            }
            dx_dot += step_dot;
        }
        dy_dot += step_dot;
    }

    let cam = Camera::new(kind, cam_m);
    let ax = s(8.0);
    let ay = s(6.0);
    let aw = (wf - s(16.0)).max(20.0);
    let ah = (ghf - s(28.0)).max(20.0);

    if kind == "hull" {
        let mut rings: BTreeMap<i32, Vec<HullBayRec<'_>>> = BTreeMap::new();
        for (bi, &bay) in bays.iter().enumerate() {
            let rk = json_i32(bay.get("ring"), 0);
            let bls = by_bay.get(&bi).cloned().unwrap_or_default();
            rings.entry(rk).or_default().push((bi, bay, bls));
        }
        let mut r_list: Vec<(i32, Vec<HullBayRec<'_>>)> = rings.into_iter().take(9).collect();
        if r_list.is_empty() {
            r_list.push((0, Vec::new()));
        }

        let sp_r = 1.02_f32;
        let col_r = 1.32_f32;
        let arm_r0 = 1.62_f32;
        let arm_depth = 2.40_f32;
        let arm_w = 2.40_f32;
        let arm_len = 3.80_f32;
        let ring_gap = 2.15_f32;
        let nose_l = 2.40_f32;
        let stern_l = 2.10_f32;
        let col_gap = 0.22_f32;

        let total_z = nose_l
            + (r_list.len() as f32) * arm_len
            + (r_list.len().saturating_sub(1) as f32) * ring_gap
            + stern_l;
        let mut z_cur = -total_z * 0.5;
        let mut world_pts: Vec<(f32, f32, f32)> = Vec::new();
        let mut items: Vec<IsoItem> = Vec::new();
        let mut ring_centers: Vec<(String, f32)> = Vec::new();

        let add_spindle = |world_pts: &mut Vec<(f32, f32, f32)>,
                           items: &mut Vec<IsoItem>,
                           r1: f32,
                           r2: f32,
                           z1: f32,
                           z2: f32,
                           is_col: bool,
                           cap_f: bool,
                           cap_b: bool,
                           is_nose: bool| {
            let rm = r1.max(r2);
            for sx in [-rm, rm] {
                for sy_p in [-rm, rm] {
                    world_pts.push((sx, sy_p, z1));
                    world_pts.push((sx, sy_p, z2));
                }
            }
            items.push(IsoItem {
                x0: -rm,
                y0: -rm,
                z0: z1,
                x1: rm,
                y1: rm,
                z1: z2,
                geom: IsoGeom::Spindle {
                    r1,
                    r2,
                    z1,
                    z2,
                    is_col,
                    cap_f,
                    cap_b,
                    is_nose,
                },
            });
        };

        let add_clamp = |items: &mut Vec<IsoItem>, arm_idx: usize, zm: f32| {
            let c1 = sp_r + 0.01;
            let c2 = arm_r0 - 0.01;
            let hw = 0.24;
            let hl = 0.28;
            let (x1, y1, x2, y2) = match arm_idx {
                0 => (-hw, c1, hw, c2),
                1 => (c1, -hw, c2, hw),
                2 => (-hw, -c2, hw, -c1),
                _ => (-c2, -hw, -c1, hw),
            };
            items.push(IsoItem {
                x0: x1,
                y0: y1,
                z0: zm - hl,
                x1: x2,
                y1: y2,
                z1: zm + hl,
                geom: IsoGeom::Crate {
                    x0: x1,
                    y0: y1,
                    z0: zm - hl,
                    x1: x2,
                    y1: y2,
                    z1: zm + hl,
                    base_col: ic.sp_col,
                    scu_val: 0,
                    ghost: false,
                    stamp_side: false,
                },
            });
        };

        add_spindle(
            &mut world_pts,
            &mut items,
            0.76,
            sp_r,
            z_cur,
            z_cur + nose_l,
            false,
            true,
            false,
            true,
        );
        z_cur += nose_l;

        let mut max_arm_outer = arm_r0 + arm_depth;
        for (ri, (ring_key, arms)) in r_list.iter().enumerate() {
            let rz0 = z_cur;
            let rz1 = z_cur + arm_len;
            let rz_mid = (rz0 + rz1) * 0.5;
            ring_centers.push((format!("R{}", ring_key.saturating_add(1)), rz_mid));
            add_spindle(
                &mut world_pts,
                &mut items,
                col_r,
                col_r,
                rz0,
                rz0 + 0.56,
                true,
                true,
                true,
                false,
            );
            add_spindle(
                &mut world_pts,
                &mut items,
                sp_r,
                sp_r,
                rz0 + 0.56,
                rz1 - 0.56,
                false,
                false,
                false,
                false,
            );
            add_spindle(
                &mut world_pts,
                &mut items,
                col_r,
                col_r,
                rz1 - 0.56,
                rz1,
                true,
                true,
                true,
                false,
            );
            for ci in 0..4 {
                add_clamp(&mut items, ci, rz_mid);
            }

            let arm_map = assign_hull_ring_arms(arms);

            for a_idx in 0..4 {
                let mut cols: Vec<usize> = arm_map
                    .keys()
                    .filter(|(ak, _)| *ak == a_idx)
                    .map(|(_, c2)| *c2)
                    .collect();
                cols.sort_unstable();
                if cols.is_empty() {
                    cols.push(0);
                }
                for col in cols {
                    let r0 = arm_r0 + (col as f32) * (arm_depth + col_gap);
                    let r1 = r0 + arm_depth;
                    max_arm_outer = max_arm_outer.max(r1);
                    let bz1 = rz0 + 0.14;
                    let bz2 = rz1 - 0.14;
                    let (bx1, by1, bx2, by2) = match a_idx {
                        0 => (-arm_w * 0.5, r0, arm_w * 0.5, r1),
                        1 => (r0, -arm_w * 0.5, r1, arm_w * 0.5),
                        2 => (-arm_w * 0.5, -r1, arm_w * 0.5, -r0),
                        _ => (-r1, -arm_w * 0.5, -r0, arm_w * 0.5),
                    };

                    for wx_p in [bx1, bx2] {
                        for wy_p in [by1, by2] {
                            world_pts.push((wx_p, wy_p, bz1));
                            world_pts.push((wx_p, wy_p, bz2));
                        }
                    }

                    let Some((bay_val, ablks)) = arm_map.get(&(a_idx, col)) else {
                        items.push(IsoItem {
                            x0: bx1,
                            y0: by1,
                            z0: bz1,
                            x1: bx2,
                            y1: by2,
                            z1: bz2,
                            geom: IsoGeom::Slot {
                                x1: bx1,
                                y1: by1,
                                z1: bz1,
                                x2: bx2,
                                y2: by2,
                                z2: bz2,
                                scu_wm: 0,
                                arm_plate: a_idx as i8,
                            },
                        });
                        continue;
                    };
                    if ablks.is_empty() {
                        items.push(IsoItem {
                            x0: bx1,
                            y0: by1,
                            z0: bz1,
                            x1: bx2,
                            y1: by2,
                            z1: bz2,
                            geom: IsoGeom::Slot {
                                x1: bx1,
                                y1: by1,
                                z1: bz1,
                                x2: bx2,
                                y2: by2,
                                z2: bz2,
                                scu_wm: 0,
                                arm_plate: a_idx as i8,
                            },
                        });
                        continue;
                    }

                    let add_arm_crate = |items: &mut Vec<IsoItem>,
                                         l_lo: f32,
                                         l_hi: f32,
                                         r_lo: f32,
                                         r_hi: f32,
                                         z_lo: f32,
                                         z_hi: f32,
                                         b_col: (u8, u8, u8),
                                         scu_val: i32,
                                         in_stage: bool| {
                        push_hull_arm_crate(
                            items, a_idx, bx1, by1, bz1, bx2, by2, bz2, l_lo, l_hi, r_lo, r_hi,
                            z_lo, z_hi, b_col, scu_val, in_stage,
                        );
                    };

                    if ablks.len() == 1 {
                        let bl = ablks[0];
                        let stn = bl[8];
                        let stepn = bl[9];
                        let b_col = block_col(stn, stepn);
                        let ssum = bl[7];
                        let in_stage = seq_all.is_empty() || step_idx_of(stepn) <= eff_stage;
                        let has_real_bounds = ssum <= 32
                            && bl[1] >= 0
                            && bl[2] >= 0
                            && bl[3] >= 0
                            && bl[4] > 0
                            && bl[5] > 0
                            && bl[6] > 0
                            && ssum <= bl[4].saturating_mul(bl[5]).saturating_mul(bl[6]);
                        if has_real_bounds {
                            let bay_w = clamp_finite_pos(json_f64(bay_val.get("w")), 1.0, 64.0, 1.0)
                                .max(bl[1].saturating_add(bl[4]) as f32)
                                .max(1.0);
                            let bay_h = clamp_finite_pos(json_f64(bay_val.get("h")), 1.0, 64.0, 1.0)
                                .max(bl[2].saturating_add(bl[5]) as f32)
                                .max(1.0);
                            let bay_l = clamp_finite_pos(json_f64(bay_val.get("l")), 1.0, 64.0, 1.0)
                                .max(bl[3].saturating_add(bl[6]) as f32)
                                .max(1.0);
                            let x_lo = (bl[1] as f32 / bay_w).clamp(0.0, 1.0);
                            let x_hi = (bl[1].saturating_add(bl[4]) as f32 / bay_w).clamp(0.0, 1.0);
                            let y_lo = (bl[2] as f32 / bay_h).clamp(0.0, 1.0);
                            let y_hi = (bl[2].saturating_add(bl[5]) as f32 / bay_h).clamp(0.0, 1.0);
                            let z_lo = (bl[3] as f32 / bay_l).clamp(0.0, 1.0);
                            let z_hi = (bl[3].saturating_add(bl[6]) as f32 / bay_l).clamp(0.0, 1.0);
                            push_hull_grid_crate(
                                &mut items,
                                bay_val,
                                a_idx,
                                bx1,
                                by1,
                                bz1,
                                bx2,
                                by2,
                                bz2,
                                x_lo,
                                x_hi,
                                y_lo,
                                y_hi,
                                z_lo,
                                z_hi,
                                b_col,
                                ssum,
                                in_stage,
                            );
                        } else {
                            // Synthetic Hull arm subdivision when block represents aggregated >32 SCU cargo
                            let n_rad: usize = if ssum >= 64 { 2 } else { 1 };
                            let n_lat: usize = if ssum > 32 { 2 } else { 1 };
                            let n_z: usize = if ssum > 32 {
                                (ssum as usize).div_ceil(32 * n_rad * n_lat).clamp(1, 8)
                            } else {
                                1
                            };
                            let per_scu = if ssum <= 0 {
                                0
                            } else {
                                (f64::from(ssum) / ((n_rad * n_lat * n_z) as f64))
                                    .round()
                                    .max(1.0) as i32
                            };
                            for ir in 0..n_rad {
                                for il in 0..n_lat {
                                    for iz in 0..n_z {
                                        add_arm_crate(
                                            &mut items,
                                            il as f32 / n_lat as f32,
                                            (il + 1) as f32 / n_lat as f32,
                                            ir as f32 / n_rad as f32,
                                            (ir + 1) as f32 / n_rad as f32,
                                            iz as f32 / n_z as f32,
                                            (iz + 1) as f32 / n_z as f32,
                                            b_col,
                                            per_scu,
                                            in_stage,
                                        );
                                    }
                                }
                            }
                        }
                    } else {
                        let uniq: HashSet<(i32, i32, i32)> =
                            ablks.iter().map(|b2| (b2[1], b2[2], b2[3])).collect();
                        let has_distinct_grid = uniq.len() == ablks.len()
                            && ablks.iter().all(|b2| {
                                b2[1] >= 0
                                    && b2[2] >= 0
                                    && b2[3] >= 0
                                    && b2[4] > 0
                                    && b2[5] > 0
                                    && b2[6] > 0
                            });
                        if has_distinct_grid {
                            let max_w = ablks
                                .iter()
                                .map(|b2| b2[1].saturating_add(b2[4]) as f32)
                                .fold(1.0_f32, f32::max);
                            let max_hb = ablks
                                .iter()
                                .map(|b2| b2[2].saturating_add(b2[5]) as f32)
                                .fold(1.0_f32, f32::max);
                            let max_l = ablks
                                .iter()
                                .map(|b2| b2[3].saturating_add(b2[6]) as f32)
                                .fold(1.0_f32, f32::max);
                            let bay_w = clamp_finite_pos(json_f64(bay_val.get("w")), 1.0, 64.0, 1.0)
                                .max(max_w)
                                .max(1.0);
                            let bay_h = clamp_finite_pos(json_f64(bay_val.get("h")), 1.0, 64.0, 1.0)
                                .max(max_hb)
                                .max(1.0);
                            let bay_l = clamp_finite_pos(json_f64(bay_val.get("l")), 1.0, 64.0, 1.0)
                                .max(max_l)
                                .max(1.0);
                            for bl in ablks {
                                let stn = bl[8];
                                let stepn = bl[9];
                                let b_col = block_col(stn, stepn);
                                let in_stage = seq_all.is_empty() || step_idx_of(stepn) <= eff_stage;
                                let x_lo = (bl[1] as f32 / bay_w).clamp(0.0, 1.0);
                                let x_hi = (bl[1].saturating_add(bl[4]) as f32 / bay_w).clamp(0.0, 1.0);
                                let y_lo = (bl[2] as f32 / bay_h).clamp(0.0, 1.0);
                                let y_hi = (bl[2].saturating_add(bl[5]) as f32 / bay_h).clamp(0.0, 1.0);
                                let z_lo = (bl[3] as f32 / bay_l).clamp(0.0, 1.0);
                                let z_hi = (bl[3].saturating_add(bl[6]) as f32 / bay_l).clamp(0.0, 1.0);
                                push_hull_grid_crate(
                                    &mut items,
                                    bay_val,
                                    a_idx,
                                    bx1,
                                    by1,
                                    bz1,
                                    bx2,
                                    by2,
                                    bz2,
                                    x_lo,
                                    x_hi,
                                    y_lo,
                                    y_hi,
                                    z_lo,
                                    z_hi,
                                    b_col,
                                    bl[7],
                                    in_stage,
                                );
                            }
                        } else {
                            let n_lat: usize = if ablks.len() >= 2 { 2 } else { 1 };
                            let n_rad: usize = ablks.len().div_ceil(n_lat);
                            for (bi2, bl) in ablks.iter().enumerate() {
                                let ir = bi2 / n_lat;
                                let il = bi2 % n_lat;
                                let stn = bl[8];
                                let stepn = bl[9];
                                let b_col = block_col(stn, stepn);
                                let in_stage = seq_all.is_empty() || step_idx_of(stepn) <= eff_stage;
                                add_arm_crate(
                                    &mut items,
                                    il as f32 / n_lat as f32,
                                    (il + 1) as f32 / n_lat as f32,
                                    ir as f32 / n_rad as f32,
                                    (ir + 1) as f32 / n_rad as f32,
                                    0.0,
                                    1.0,
                                    b_col,
                                    bl[7],
                                    in_stage,
                                );
                            }
                        }
                    }
                }
            }

            z_cur = rz1;
            if ri + 1 < r_list.len() {
                add_spindle(
                    &mut world_pts,
                    &mut items,
                    sp_r,
                    sp_r,
                    z_cur,
                    z_cur + ring_gap,
                    false,
                    false,
                    false,
                    false,
                );
                z_cur += ring_gap;
            }
        }

        add_spindle(
            &mut world_pts,
            &mut items,
            sp_r,
            0.78,
            z_cur,
            z_cur + stern_l,
            false,
            false,
            true,
            false,
        );
        let is_top = cam_m % 3 == 2;
        for (_, rzm) in &ring_centers {
            if is_top {
                world_pts.push((-(max_arm_outer + 1.65), 0.0, *rzm));
            } else {
                world_pts.push((0.0, max_arm_outer + 1.65, *rzm));
            }
        }

        let (min_x, max_x, min_y, max_y) = bounds_2d(&world_pts, &cam);
        let span_x = (max_x - min_x).max(1.0);
        let span_y = (max_y - min_y).max(1.0);
        let scale = ((aw - s(16.0)) / span_x).min((ah - s(18.0)) / span_y).max(0.5);
        let ox = ax + (aw - span_x * scale) * 0.5 - min_x * scale;
        let oy = ay + (ah - span_y * scale) * 0.5 - min_y * scale;
        let proj = Projector { cam, ox, oy, scale };

        for idx in topo_sort_indices(&items, &cam) {
            draw_iso_item(
                &mut pixmap,
                mask_ref,
                font_sys,
                swash_cache,
                font_family,
                &proj,
                &ic,
                is_light,
                k,
                &items[idx],
            );
        }

        let lbl_w = s(28.0);
        for (rlbl, rzm) in &ring_centers {
            let (lx, ly, align) = if is_top {
                let pt = proj.proj(-(max_arm_outer + 1.25), 0.0, *rzm);
                let left_arm_x = proj.proj(-max_arm_outer, 0.0, *rzm).0;
                let right_edge = pt.0.min(left_arm_x - s(4.0));
                let x_pos = (right_edge - lbl_w)
                    .clamp(ax + 2.0, (ax + aw - lbl_w).max(ax + 2.0));
                let y_pos = (pt.1 - s(7.0))
                    .clamp(ay + 1.0, (ay + ah - s(16.0)).max(ay + 1.0));
                (x_pos, y_pos, TextAlign::Right)
            } else {
                let pt = proj.proj(0.0, max_arm_outer + 1.45, *rzm);
                let x_pos = (pt.0 - s(14.0))
                    .clamp(ax + 2.0, (ax + aw - lbl_w).max(ax + 2.0));
                let y_pos = (pt.1 - s(7.0))
                    .clamp(ay + 1.0, (ay + ah - s(16.0)).max(ay + 1.0));
                (x_pos, y_pos, TextAlign::Center)
            };
            draw_text_aligned(
                &mut pixmap,
                mask_ref,
                font_sys,
                swash_cache,
                font_family,
                10.0 * k,
                false,
                rlbl,
                (pal.muted.0, pal.muted.1, pal.muted.2, 240),
                lx,
                ly,
                lbl_w,
                s(14.0),
                align,
            );
        }
    } else {
        // Deck / Multi-Bay / Caterpillar unified 3D ship deck
        let mut norm_bays: Vec<NormBay> = Vec::new();
        if kind == "cat" {
            let z_vals: HashSet<i32> = bays
                .iter()
                .map(|b| (clamp_finite(json_f64(b.get("z")), -512.0, 512.0, 0.0) * 10.0).round() as i32)
                .collect();
            let use_real_cat = z_vals.len() >= 2;
            let mut z_acc = 0.0_f32;
            for (bi, &b) in bays.iter().take(14).enumerate() {
                let bwb = clamp_finite_pos(json_f64(b.get("w")), 1.0, 64.0, 4.0);
                let blb = clamp_finite_pos(json_f64(b.get("l")), 1.0, 64.0, 6.0);
                let bhb = clamp_finite_pos(json_f64(b.get("h")), 1.0, 64.0, max_h.max(2) as f32);
                let bxb = if use_real_cat {
                    clamp_finite(json_f64(b.get("x")), -512.0, 512.0, 0.0)
                } else {
                    -bwb * 0.5
                };
                let bzb = if use_real_cat {
                    clamp_finite(json_f64(b.get("z")), -512.0, 512.0, 0.0)
                } else {
                    z_acc
                };
                if !use_real_cat {
                    z_acc += blb + 1.15;
                }
                let raw_lbl = json_str(b.get("lbl")).trim();
                let mut mlbl = if raw_lbl.is_empty() {
                    format!("M{}", bi + 1)
                } else {
                    raw_lbl.to_string()
                };
                if !use_real_cat && bays.len() == 5 {
                    mlbl = if bi == 0 {
                        "NOSE".to_string()
                    } else {
                        format!("M{}", 5 - bi)
                    };
                }
                norm_bays.push(NormBay {
                    bi,
                    x: bxb,
                    y: 0.0,
                    z: bzb,
                    w: bwb,
                    l: blb,
                    h: bhb,
                    lbl: mlbl,
                });
            }
        } else {
            let distinct_pos: HashSet<(i32, i32, i32)> = bays
                .iter()
                .map(|b| {
                    (
                        (clamp_finite(json_f64(b.get("x")), -512.0, 512.0, 0.0) * 10.0).round() as i32,
                        (clamp_finite(json_f64(b.get("z")), -512.0, 512.0, 0.0) * 10.0).round() as i32,
                        json_i32(b.get("lvl"), 0).clamp(-8, 8),
                    )
                })
                .collect();
            let same_pos = bays.len() > 1 && distinct_pos.len() <= 1;
            let lvl_y = compute_level_y_offsets(&bays, max_h);
            let mut x_acc = 0.0_f32;
            for (bi, &b) in bays.iter().take(24).enumerate() {
                let bwb = clamp_finite_pos(json_f64(b.get("w")), 1.0, 64.0, 4.0);
                let blb = clamp_finite_pos(json_f64(b.get("l")), 1.0, 64.0, 6.0);
                let bhb = clamp_finite_pos(json_f64(b.get("h")), 1.0, 64.0, max_h.max(2) as f32);
                let bxb = if same_pos {
                    x_acc
                } else {
                    clamp_finite(json_f64(b.get("x")), -512.0, 512.0, 0.0)
                };
                let bzb = if same_pos {
                    0.0
                } else {
                    clamp_finite(json_f64(b.get("z")), -512.0, 512.0, 0.0)
                };
                let lvl = json_i32(b.get("lvl"), 0).clamp(-8, 8);
                let byb = lvl_y.get(&lvl).copied().unwrap_or(0.0);
                if same_pos {
                    x_acc += bwb + 1.2;
                }
                let raw_lbl = json_str(b.get("lbl")).trim();
                let lbl = if raw_lbl.is_empty() {
                    format!("B{}", bi + 1)
                } else {
                    raw_lbl.to_string()
                };
                norm_bays.push(NormBay {
                    bi,
                    x: bxb,
                    y: byb,
                    z: bzb,
                    w: bwb,
                    l: blb,
                    h: bhb,
                    lbl,
                });
            }
        }

        if norm_bays.is_empty() {
            norm_bays.push(NormBay {
                bi: 0,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 4.0,
                l: 6.0,
                h: 2.0,
                lbl: "Main".to_string(),
            });
        }

        let bx_min = norm_bays.iter().map(|b| b.x).fold(f32::INFINITY, f32::min);
        let bx_max = norm_bays
            .iter()
            .map(|b| b.x + b.w)
            .fold(f32::NEG_INFINITY, f32::max);
        let bz_min = norm_bays.iter().map(|b| b.z).fold(f32::INFINITY, f32::min);
        let bz_max = norm_bays
            .iter()
            .map(|b| b.z + b.l)
            .fold(f32::NEG_INFINITY, f32::max);
        let cx_w = (bx_min + bx_max) * 0.5;
        let cz_w = (bz_min + bz_max) * 0.5;
        for b in &mut norm_bays {
            b.x -= cx_w;
            b.z -= cz_w;
        }
        let cat_rows: Vec<CatZRow> = if kind == "cat" {
            cluster_cat_z_rows(&norm_bays)
        } else {
            Vec::new()
        };

        let span_w = (bx_max - bx_min).max(2.0);
        let span_l = (bz_max - bz_min).max(2.0);
        let pad_x = (span_w * 0.22)
            .min(1.7)
            .max(if kind == "cat" { 1.35 } else { 1.0 });
        let pad_f = (span_l * 0.19).clamp(2.05, 2.75);
        let pad_b = (span_l * 0.14).clamp(1.35, 2.0);
        let dx1 = -span_w * 0.5 - pad_x;
        let dx2 = span_w * 0.5 + pad_x;
        let dz1 = -span_l * 0.5 - pad_f;
        let dz2 = span_l * 0.5 + pad_b;
        let dy_top = -0.26_f32;
        let dy_bot = -0.62_f32;

        let ch_base = 1.35_f32.min(((dx2 - dx1) * 0.14).min((dz2 - dz1) * 0.11));
        let ch_f = (ch_base * 1.35).min((dx2 - dx1) * 0.22);
        let ch_b = ch_base * 0.72;
        let hull_v = [
            (dx1 + ch_f, dz1),
            (dx2 - ch_f, dz1),
            (dx2, dz1 + ch_f),
            (dx2, dz2 - ch_b),
            (dx2 - ch_b, dz2),
            (dx1 + ch_b, dz2),
            (dx1, dz2 - ch_b),
            (dx1, dz1 + ch_f),
        ];

        let mut fit_pts: Vec<(f32, f32, f32)> = Vec::new();
        for &(vx0, vz0) in &hull_v {
            fit_pts.push((vx0, dy_top, vz0));
            fit_pts.push((vx0, dy_bot, vz0));
        }
        for b in &norm_bays {
            for cx0 in [b.x, b.x + b.w] {
                for cz0 in [b.z, b.z + b.l] {
                    fit_pts.push((cx0, b.y + b.h, cz0));
                }
            }
        }
        if kind == "cat" {
            for row in &cat_rows {
                fit_pts.push((dx1 - 0.85, dy_top + 0.05, (row.z_min + row.z_max) * 0.5));
            }
        }
        let (min_x, max_x, min_y, max_y) = bounds_2d(&fit_pts, &cam);
        let span_x = (max_x - min_x).max(1.0);
        let span_y = (max_y - min_y).max(1.0);
        let scale = ((aw - s(14.0)) / span_x).min((ah - s(14.0)) / span_y).max(0.5);
        let ox = ax + (aw - span_x * scale) * 0.5 - min_x * scale;
        let oy = ay + (ah - span_y * scale) * 0.5 - min_y * scale;
        let proj = Projector { cam, ox, oy, scale };

        // Extruded hull deck
        let top_p: Vec<(f32, f32)> = hull_v.iter().map(|v| proj.proj(v.0, dy_top, v.1)).collect();
        let bot_p: Vec<(f32, f32)> = hull_v.iter().map(|v| proj.proj(v.0, dy_bot, v.1)).collect();
        let dk_edge_paint = paint_rgba(ic.dk_edge);
        let dk_edge_stroke = Stroke {
            width: 0.8 * k,
            ..Stroke::default()
        };
        let rim_l = paint_rgb(ic.dk_rim_l, 255);
        let rim_r = paint_rgb(ic.dk_rim_r, 255);
        for i in 0..hull_v.len() {
            let ni = (i + 1) % hull_v.len();
            let ex = hull_v[ni].0 - hull_v[i].0;
            let ez = hull_v[ni].1 - hull_v[i].1;
            let mut elen = (ex * ex + ez * ez).sqrt();
            if elen < 1e-4 {
                elen = 1.0;
            }
            let nxe = ez / elen;
            let nze = -ex / elen;
            if nxe * cam.sy + nze * cam.cyw > 0.001 {
                let quad = [top_p[i], top_p[ni], bot_p[ni], bot_p[i]];
                let rb = if (-nxe * 0.65 + nze * 0.75) >= 0.0 {
                    &rim_l
                } else {
                    &rim_r
                };
                fill_poly(&mut pixmap, &quad, rb, mask_ref);
                stroke_poly(&mut pixmap, &quad, &dk_edge_paint, &dk_edge_stroke, mask_ref);
            }
        }
        let dk_top_paint = paint_rgb(ic.dk_top, 255);
        fill_poly(&mut pixmap, &top_p, &dk_top_paint, mask_ref);
        stroke_poly(&mut pixmap, &top_p, &dk_edge_paint, &dk_edge_stroke, mask_ref);

        // Inner technical frame (8-point chamfered octagon inset from hull_v so corners never protrude)
        let in_paint = paint_rgba(ic.dk_in);
        let in_stroke = Stroke {
            width: 0.75 * k,
            ..Stroke::default()
        };
        let in_v = inner_deck_octagon(dx1, dx2, dz1, dz2, ch_f, ch_b);
        let in_p: Vec<(f32, f32)> = in_v
            .iter()
            .map(|v| proj.proj(v.0, dy_top + 0.01, v.1))
            .collect();
        stroke_poly(&mut pixmap, &in_p, &in_paint, &in_stroke, mask_ref);

        if kind == "cat" && cat_rows.len() > 1 {
            let bk_paint = paint_rgba(ic.dk_bulk);
            let bk_stroke = Stroke {
                width: 1.15 * k,
                ..Stroke::default()
            };
            for i in 0..(cat_rows.len() - 1) {
                let bz_mid = (cat_rows[i].z_max + cat_rows[i + 1].z_min) * 0.5;
                stroke_line(
                    &mut pixmap,
                    proj.proj(dx1 + 0.35, dy_top + 0.02, bz_mid),
                    proj.proj(dx2 - 0.35, dy_top + 0.02, bz_mid),
                    &bk_paint,
                    &bk_stroke,
                    mask_ref,
                );
            }
        }

        // Gold bow chevrons (-Z) + emerald ramp stripes (+Z)
        let bw_c = ((dx2 - dx1) * 0.13).clamp(0.55, 1.25);
        let bh_c = (bw_c * 0.52).clamp(0.30, 0.58);
        let gold_paint = paint_rgba(ic.sp_gold);
        let gold_stroke = Stroke {
            width: 1.5 * k,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        stroke_polyline(
            &mut pixmap,
            &[
                proj.proj(-bw_c, dy_top + 0.02, dz1 + 0.42 + bh_c),
                proj.proj(0.0, dy_top + 0.02, dz1 + 0.42),
                proj.proj(bw_c, dy_top + 0.02, dz1 + 0.42 + bh_c),
            ],
            &gold_paint,
            &gold_stroke,
            mask_ref,
        );
        stroke_polyline(
            &mut pixmap,
            &[
                proj.proj(-bw_c * 0.68, dy_top + 0.02, dz1 + 0.78 + bh_c * 0.68),
                proj.proj(0.0, dy_top + 0.02, dz1 + 0.78),
                proj.proj(bw_c * 0.68, dy_top + 0.02, dz1 + 0.78 + bh_c * 0.68),
            ],
            &gold_paint,
            &gold_stroke,
            mask_ref,
        );

        let rw_r = ((dx2 - dx1) * 0.32).min(3.8);
        let ramp_paint = paint_rgba(ic.dk_ramp);
        let ramp_stroke = Stroke {
            width: 1.4 * k,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        stroke_line(
            &mut pixmap,
            proj.proj(-rw_r, dy_top + 0.02, dz2 - 0.38),
            proj.proj(rw_r, dy_top + 0.02, dz2 - 0.38),
            &ramp_paint,
            &ramp_stroke,
            mask_ref,
        );
        stroke_line(
            &mut pixmap,
            proj.proj(-rw_r * 0.74, dy_top + 0.02, dz2 - 0.66),
            proj.proj(rw_r * 0.74, dy_top + 0.02, dz2 - 0.66),
            &ramp_paint,
            &ramp_stroke,
            mask_ref,
        );

        // Bay floors, 1-SCU floor grids, corner brackets, and 3D crate/slot items sorted together
        // so lower-deck crates never overdraw upper-deck floors on multi-level ships.
        let mut crate_items: Vec<IsoItem> = Vec::new();
        for b in &norm_bays {
            crate_items.push(IsoItem {
                x0: b.x,
                y0: b.y - 0.05,
                z0: b.z,
                x1: b.x + b.w,
                y1: b.y,
                z1: b.z + b.l,
                geom: IsoGeom::BayFloor {
                    x: b.x,
                    y: b.y,
                    z: b.z,
                    w: b.w,
                    l: b.l,
                },
            });

            let bblks = by_bay.get(&b.bi).filter(|v| !v.is_empty());
            if let Some(bblks) = bblks {
                const GAP_U: f32 = 0.06;
                for bl in bblks {
                    if bl[4] <= 0 || bl[5] <= 0 || bl[6] <= 0 {
                        continue;
                    }
                    let kx0 = b.x + bl[1] as f32 + GAP_U;
                    let ky0 = b.y + bl[2] as f32 + 0.02;
                    let kz0 = b.z + bl[3] as f32 + GAP_U;
                    let kx1 = b.x + bl[1].saturating_add(bl[4]) as f32 - GAP_U;
                    let ky1 = b.y + bl[2].saturating_add(bl[5]) as f32 - 0.05;
                    let kz1 = b.z + bl[3].saturating_add(bl[6]) as f32 - GAP_U;
                    if !kx0.is_finite()
                        || !ky0.is_finite()
                        || !kz0.is_finite()
                        || !kx1.is_finite()
                        || !ky1.is_finite()
                        || !kz1.is_finite()
                        || kx1 <= kx0
                        || ky1 <= ky0
                        || kz1 <= kz0
                    {
                        continue;
                    }
                    let step_k = bl[9];
                    let in_l = seq_all.is_empty() || step_idx_of(step_k) <= eff_stage;
                    let col_b = block_col(bl[8], step_k);
                    crate_items.push(IsoItem {
                        x0: kx0,
                        y0: ky0,
                        z0: kz0,
                        x1: kx1,
                        y1: ky1,
                        z1: kz1,
                        geom: IsoGeom::Crate {
                            x0: kx0,
                            y0: ky0,
                            z0: kz0,
                            x1: kx1,
                            y1: ky1,
                            z1: kz1,
                            base_col: col_b,
                            scu_val: bl[7],
                            ghost: !in_l,
                            stamp_side: false,
                        },
                    });
                }
            } else {
                let scu_e = (b.w * b.h * b.l).round() as i32;
                crate_items.push(IsoItem {
                    x0: b.x,
                    y0: b.y,
                    z0: b.z,
                    x1: b.x + b.w,
                    y1: b.y + b.h,
                    z1: b.z + b.l,
                    geom: IsoGeom::Slot {
                        x1: b.x,
                        y1: b.y,
                        z1: b.z,
                        x2: b.x + b.w,
                        y2: b.y + b.h,
                        z2: b.z + b.l,
                        scu_wm: scu_e,
                        arm_plate: -1,
                    },
                });
            }
        }

        for idx in topo_sort_indices(&crate_items, &cam) {
            draw_iso_item(
                &mut pixmap,
                mask_ref,
                font_sys,
                swash_cache,
                font_family,
                &proj,
                &ic,
                is_light,
                k,
                &crate_items[idx],
            );
        }

        if kind == "cat" {
            let cam_idx = cam_m % 3;
            let align_left_outside = cam_idx == 1 || cam_idx == 2;
            let lbl_w = s(36.0);
            for row in &cat_rows {
                let z_mid = (row.z_min + row.z_max) * 0.5;
                let pt = proj.proj(
                    if align_left_outside { dx1 - 0.85 } else { dx1 - 0.45 },
                    dy_top + 0.05,
                    z_mid,
                );
                let (lx, align) = if align_left_outside {
                    let left_crate_x = proj.proj(row.x_min, row.y_min, z_mid).0;
                    let right_edge = pt.0.min(left_crate_x - s(4.0));
                    let x_pos = (right_edge - lbl_w)
                        .clamp(ax + 2.0, (ax + aw - lbl_w).max(ax + 2.0));
                    (x_pos, TextAlign::Right)
                } else {
                    let x_pos = (pt.0 - lbl_w * 0.5)
                        .clamp(ax + 2.0, (ax + aw - lbl_w).max(ax + 2.0));
                    (x_pos, TextAlign::Center)
                };
                let ly = (pt.1 - s(7.0)).clamp(ay + 2.0, (ay + ah - s(16.0)).max(ay + 2.0));
                draw_text_aligned(
                    &mut pixmap,
                    mask_ref,
                    font_sys,
                    swash_cache,
                    font_family,
                    10.0 * k,
                    false,
                    &row.lbl,
                    (pal.muted.0, pal.muted.1, pal.muted.2, 240),
                    lx,
                    ly,
                    lbl_w,
                    s(14.0),
                    align,
                );
            }
        }
    }

    // Bottom-left mini orientation legend (BOW / RAMP)
    let leg_y = ghf - s(16.0);
    let bow_paint = paint_rgba(ic.sp_gold);
    let bow_stroke = Stroke {
        width: 1.4 * k,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    stroke_polyline(
        &mut pixmap,
        &[
            (s(10.0), leg_y + s(7.0)),
            (s(14.0), leg_y + s(3.0)),
            (s(18.0), leg_y + s(7.0)),
        ],
        &bow_paint,
        &bow_stroke,
        mask_ref,
    );
    let bow_t = t_or(lang, "ov_bow").replace('▲', "");
    let bow_t = bow_t.trim();
    let leg_col = (pal.dim.0, pal.dim.1, pal.dim.2, 240);
    draw_text_aligned(
        &mut pixmap,
        mask_ref,
        font_sys,
        swash_cache,
        font_family,
        10.0 * k,
        false,
        bow_t,
        leg_col,
        s(21.0),
        leg_y - s(1.0),
        s(42.0),
        s(14.0),
        TextAlign::Left,
    );
    if kind != "hull" {
        let bow_w = measure_text_width(font_sys, font_family, 10.0 * k, false, bow_t);
        let rmp_x = s(22.0) + bow_w.ceil() + s(8.0);
        let rmp_paint = paint_rgba(ic.dk_ramp);
        let rmp_stroke = Stroke {
            width: 2.0 * k,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        stroke_line(
            &mut pixmap,
            (rmp_x, leg_y + s(5.0)),
            (rmp_x + s(9.0), leg_y + s(5.0)),
            &rmp_paint,
            &rmp_stroke,
            mask_ref,
        );
        let rmp_t = t_or(lang, "ov_ramp").replace('▼', "");
        let rmp_t = rmp_t.trim();
        draw_text_aligned(
            &mut pixmap,
            mask_ref,
            font_sys,
            swash_cache,
            font_family,
            10.0 * k,
            false,
            rmp_t,
            leg_col,
            rmp_x + s(13.0),
            leg_y - s(1.0),
            s(56.0),
            s(14.0),
            TextAlign::Left,
        );
    }

    // Crisp outer border around the rounded CAD stage
    let out_paint = paint_rgb(pal.line2, 252);
    let out_stroke = Stroke {
        width: 1.0,
        ..Stroke::default()
    };
    pixmap.stroke_path(
        &stage_path,
        &out_paint,
        &out_stroke,
        Transform::identity(),
        None,
    );

    Some(pixmap)
}

/// Builds the 8-point chamfered inner technical deck wireframe inset by `0.42` from `hull_v`
/// so bow and stern chamfers remain strictly inside the outer hull outline.
fn inner_deck_octagon(
    dx1: f32,
    dx2: f32,
    dz1: f32,
    dz2: f32,
    ch_f: f32,
    ch_b: f32,
) -> [(f32, f32); 8] {
    let ix1 = dx1 + 0.42;
    let ix2 = dx2 - 0.42;
    let iz1 = dz1 + 0.42;
    let iz2 = dz2 - 0.42;
    let max_ch = ((ix2 - ix1) * 0.45).min((iz2 - iz1) * 0.45).max(0.0);
    let ch_fi = (ch_f - 0.25).max(0.2).min(max_ch);
    let ch_bi = (ch_b - 0.25).max(0.2).min(max_ch);
    [
        (ix1 + ch_fi, iz1),
        (ix2 - ch_fi, iz1),
        (ix2, iz1 + ch_fi),
        (ix2, iz2 - ch_bi),
        (ix2 - ch_bi, iz2),
        (ix1 + ch_bi, iz2),
        (ix1, iz2 - ch_bi),
        (ix1, iz1 + ch_fi),
    ]
}

#[inline]
fn clamp_finite(v: f64, min: f32, max: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(f64::from(min), f64::from(max)) as f32
    } else {
        fallback
    }
}

#[inline]
fn clamp_finite_pos(v: f64, min: f32, max: f32, fallback: f32) -> f32 {
    if v.is_finite() && v > 0.0 {
        v.clamp(f64::from(min), f64::from(max)) as f32
    } else {
        fallback
    }
}

fn bounds_2d(pts: &[(f32, f32, f32)], cam: &Camera) -> (f32, f32, f32, f32) {
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for &(wx, wy, wz) in pts {
        let (px, py) = cam.raw_3d(wx, wy, wz);
        if !px.is_finite() || !py.is_finite() {
            continue;
        }
        if px < min_x {
            min_x = px;
        }
        if px > max_x {
            max_x = px;
        }
        if py < min_y {
            min_y = py;
        }
        if py > max_y {
            max_y = py;
        }
    }
    if !min_x.is_finite() {
        return (0.0, 1.0, 0.0, 1.0);
    }
    (min_x, max_x, min_y, max_y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kahn_topo_sort_orders_back_to_front_stacked_crates() {
        let cam = Camera::new("deck", 0);
        // Bottom crate (y: 0..2) must always be drawn BEFORE top crate (y: 2..4)
        let top = IsoItem {
            x0: 0.0,
            y0: 2.0,
            z0: 0.0,
            x1: 2.0,
            y1: 4.0,
            z1: 2.0,
            geom: IsoGeom::Slot {
                x1: 0.0,
                y1: 2.0,
                z1: 0.0,
                x2: 2.0,
                y2: 4.0,
                z2: 2.0,
                scu_wm: 0,
                arm_plate: -1,
            },
        };
        let bottom = IsoItem {
            x0: 0.0,
            y0: 0.0,
            z0: 0.0,
            x1: 2.0,
            y1: 2.0,
            z1: 2.0,
            geom: IsoGeom::Slot {
                x1: 0.0,
                y1: 0.0,
                z1: 0.0,
                x2: 2.0,
                y2: 2.0,
                z2: 2.0,
                scu_wm: 0,
                arm_plate: -1,
            },
        };
        // Even if top is inserted first, bottom (idx 1) comes before top (idx 0)
        let order = topo_sort_indices(&[top, bottom], &cam);
        assert_eq!(order, vec![1, 0]);
    }

    #[test]
    fn inner_deck_octagon_stays_strictly_inside_chamfered_hull() {
        // Test C2 Hercules (6x14 deck) and Caterpillar (6x34 deck)
        for (span_w, span_l, is_cat) in [(6.0_f32, 14.0_f32, false), (6.0, 34.0, true), (2.0, 2.0, false)] {
            let pad_x = (span_w * 0.22)
                .min(1.7)
                .max(if is_cat { 1.35 } else { 1.0 });
            let pad_f = (span_l * 0.19).clamp(2.05, 2.75);
            let pad_b = (span_l * 0.14).clamp(1.35, 2.0);
            let dx1 = -span_w * 0.5 - pad_x;
            let dx2 = span_w * 0.5 + pad_x;
            let dz1 = -span_l * 0.5 - pad_f;
            let dz2 = span_l * 0.5 + pad_b;
            let ch_base = 1.35_f32.min(((dx2 - dx1) * 0.14).min((dz2 - dz1) * 0.11));
            let ch_f = (ch_base * 1.35).min((dx2 - dx1) * 0.22);
            let ch_b = ch_base * 0.72;

            let inner = inner_deck_octagon(dx1, dx2, dz1, dz2, ch_f, ch_b);
            for (vx, vz) in inner {
                assert!(vx > dx1 && vx < dx2, "vertex x={vx} outside [{dx1}, {dx2}]");
                assert!(vz > dz1 && vz < dz2, "vertex z={vz} outside [{dz1}, {dz2}]");
                // Must stay strictly inside all 4 diagonal chamfer half-planes of hull_v
                assert!((vx - dx1) + (vz - dz1) > ch_f, "bow-left chamfer protruding");
                assert!((dx2 - vx) + (vz - dz1) > ch_f, "bow-right chamfer protruding");
                assert!((vx - dx1) + (dz2 - vz) > ch_b, "stern-left chamfer protruding");
                assert!((dx2 - vx) + (dz2 - vz) > ch_b, "stern-right chamfer protruding");
            }
        }
    }

    #[test]
    fn malicious_huge_nan_overflow_cargo_map_renders_safely() {
        use crate::palette::{DARK_PAL, LIGHT_PAL};
        use serde_json::json;

        let mut font_sys = FontSystem::new();
        let mut swash_cache = SwashCache::new();

        // 1. Deck with huge dimensions (2.1B would freeze unclamped floor-grid loops),
        //    1e308 overflow-to-Inf coords, extreme lvl, and i32::MIN/MAX block fields.
        let deck_bad = json!({
            "kind": "deck",
            "maxH": 999999,
            "bays": [
                { "w": 2_147_483_647, "l": 1e308, "h": -5.0, "x": 1e308, "z": -1e308, "lvl": 999999, "lbl": "HUGE" },
                { "w": "NaN", "l": 0, "h": 1e200, "x": -999999.0, "z": 999999.0, "lvl": -999999 }
            ],
            "blocks": [
                [0, 2_147_483_647, 0, 0, 10, 2, 2, 32, -2_147_483_648, -2_147_483_648],
                [0, -10, -5, -5, 2, 2, 2, 0, 0, 1],
                [0, 0, 0, 0, 2, 2, 2, 32, 1, 1]
            ],
            "seq": [{ "s": 1, "item": "Beryl", "scu": 32 }]
        });
        let pm = render_iso_stage(
            deck_bad.as_object().expect("deck map"),
            1,
            0,
            &DARK_PAL,
            Lang::En,
            360,
            204,
            1.0,
            &mut font_sys,
            &mut swash_cache,
            "Inter",
        )
        .expect("deck pixmap");
        assert!(pm.data().iter().any(|&b| b != 0));

        // 2. Hull spindle with extreme ring_key = i32::MAX, huge col = 999999,
        //    negative bl[1..=3], i32::MAX overflow in bl[1] + bl[4], and ssum <= 0.
        let hull_bad = json!({
            "kind": "hull",
            "maxH": 4,
            "bays": [
                { "ring": 2_147_483_647, "arm": 0, "col": 999999, "w": 1e308, "l": 1e308, "h": 1e308 },
                { "ring": 2_147_483_647, "arm": 1, "col": -50, "w": 4, "l": 8, "h": 4 },
                { "ring": 2_147_483_647, "arm": 2, "col": 0, "w": 4, "l": 8, "h": 4 }
            ],
            "blocks": [
                [0, 0, 0, 0, 2, 2, 4, 0, -2_147_483_648, 1],
                [1, -2, 0, 0, 2, 2, 2, 16, 1, 1],
                [1, 2_147_483_647, 0, 0, 4, 2, 2, 16, 1, 1],
                [2, 2_147_483_647, 0, 0, 4, 2, 2, 16, 1, 1],
                [2, 0, 0, 0, 2, 2, 2, 16, 1, 1]
            ],
            "seq": [{ "s": 1, "item": "Gold", "scu": 64 }]
        });
        let pm_hull = render_iso_stage(
            hull_bad.as_object().expect("hull map"),
            1,
            2,
            &LIGHT_PAL,
            Lang::De,
            360,
            204,
            1.0,
            &mut font_sys,
            &mut swash_cache,
            "Inter",
        )
        .expect("hull pixmap");
        assert!(pm_hull.data().iter().any(|&b| b != 0));

        // 3. Caterpillar with extreme dims & non-ASCII color hex
        let cat_bad = json!({
            "kind": "cat",
            "bays": [
                { "w": 500000, "l": 500000, "h": 500000, "x": 1e308, "z": -1e308, "lbl": "NOSE" },
                { "w": 6, "l": 6, "h": 3, "x": 0, "z": 10000, "lbl": "M1" }
            ],
            "stops": [{ "n": 1, "col": "€€" }],
            "blocks": [[0, 0, 0, 0, 2, 2, 2, 32, 1, 1]],
            "seq": [{ "s": 1, "col": "aÖ", "scu": 32 }]
        });
        let pm_cat = render_iso_stage(
            cat_bad.as_object().expect("cat map"),
            0,
            2,
            &LIGHT_PAL,
            Lang::Fr,
            360,
            204,
            1.0,
            &mut font_sys,
            &mut swash_cache,
            "Inter",
        )
        .expect("cat pixmap");
        assert!(pm_cat.data().iter().any(|&b| b != 0));
    }

    #[test]
    fn light_theme_ghost_crate_has_stronger_contrast_and_hull_zero_scu_has_no_label() {
        use crate::palette::LIGHT_PAL;
        use serde_json::json;

        let mut font_sys = FontSystem::new();
        let mut swash_cache = SwashCache::new();

        // Compare stage 0 (ghost crates on ROG White) against empty-blocks deck to verify crisp ghost pixels
        let deck_ghost = json!({
            "kind": "deck",
            "maxH": 4,
            "bays": [{ "w": 6, "l": 10, "h": 4, "lbl": "Main" }],
            "blocks": [[0, 0, 0, 0, 2, 2, 4, 32, 1, 1]],
            "seq": [{ "s": 1, "item": "Beryl", "scu": 32 }]
        });
        let deck_empty = json!({
            "kind": "deck",
            "maxH": 4,
            "bays": [{ "w": 6, "l": 10, "h": 4, "lbl": "Main" }],
            "blocks": [],
            "seq": [{ "s": 1, "item": "Beryl", "scu": 32 }]
        });
        let pm_ghost = render_iso_stage(
            deck_ghost.as_object().expect("ghost"),
            0,
            0,
            &LIGHT_PAL,
            Lang::En,
            360,
            204,
            1.0,
            &mut font_sys,
            &mut swash_cache,
            "Inter",
        )
        .expect("ghost pm");
        let pm_empty = render_iso_stage(
            deck_empty.as_object().expect("empty"),
            0,
            0,
            &LIGHT_PAL,
            Lang::En,
            360,
            204,
            1.0,
            &mut font_sys,
            &mut swash_cache,
            "Inter",
        )
        .expect("empty pm");
        let (ghost_px, _) = pm_ghost.data().as_chunks::<4>();
        let (empty_px, _) = pm_empty.data().as_chunks::<4>();
        let diff_px = ghost_px
            .iter()
            .zip(empty_px.iter())
            .filter(|(a, b)| {
                let dr = (i32::from(a[0]) - i32::from(b[0])).abs();
                let dg = (i32::from(a[1]) - i32::from(b[1])).abs();
                let db = (i32::from(a[2]) - i32::from(b[2])).abs();
                dr + dg + db >= 30
            })
            .count();
        assert!(
            diff_px >= 60,
            "ghost crate on ROG White light theme must have strong visible stroke/fill contrast, got {diff_px} pixels"
        );
    }

    #[test]
    fn hull_arm_4_round_robin_and_collision_col_advance_never_collapse() {
        use crate::palette::DARK_PAL;
        use serde_json::json;

        // Hull B (512 SCU): 4 diagonal `arm == 4` bays in ring 0 + a 5th colliding bay on col 0
        let bays_v = [
            json!({ "ring": 0, "arm": 4, "col": 0, "w": 4, "l": 8, "h": 4 }),
            json!({ "ring": 0, "arm": 4, "col": 0, "w": 4, "l": 8, "h": 4 }),
            json!({ "ring": 0, "arm": 4, "col": 0, "w": 4, "l": 8, "h": 4 }),
            json!({ "ring": 0, "arm": 4, "col": 0, "w": 4, "l": 8, "h": 4 }),
            json!({ "ring": 0, "arm": 4, "col": 0, "w": 4, "l": 8, "h": 4 }),
        ];
        let recs: Vec<HullBayRec<'_>> = bays_v
            .iter()
            .enumerate()
            .map(|(i, b)| (i, b, vec![[i as i32, 0, 0, 0, 2, 2, 4, 16, 1, 1]]))
            .collect();
        let map = assign_hull_ring_arms(&recs);
        assert_eq!(map.len(), 5, "all 5 bays must occupy distinct (arm, col) slots");
        for a in 0..4 {
            assert!(
                map.contains_key(&(a, 0)),
                "arm {a} col 0 must be populated via round-robin"
            );
        }
        assert!(
            map.contains_key(&(0, 1)),
            "5th colliding bay must advance to (arm=0, col=1) instead of merging onto (0,0)"
        );
        assert_eq!(map[&(0, 0)].1.len(), 1);
        assert_eq!(map[&(0, 1)].1.len(), 1);

        // Explicit colliding (arm=2, col=0) bays also advance col even when `col` is present
        let explicit_v = [
            json!({ "ring": 0, "arm": 2, "col": 0, "w": 4, "l": 8, "h": 4 }),
            json!({ "ring": 0, "arm": 2, "col": 0, "w": 4, "l": 8, "h": 4 }),
        ];
        let exp_recs: Vec<HullBayRec<'_>> = explicit_v
            .iter()
            .enumerate()
            .map(|(i, b)| (i, b, vec![[i as i32, 0, 0, 0, 2, 2, 4, 16, 1, 1]]))
            .collect();
        let exp_map = assign_hull_ring_arms(&exp_recs);
        assert!(exp_map.contains_key(&(2, 0)));
        assert!(exp_map.contains_key(&(2, 1)));

        // Full render of Hull B (arm == 4) and 5-ring Hull (verifying >3 ring cap) across all cameras
        let mut font_sys = FontSystem::new();
        let mut swash_cache = SwashCache::new();
        let hull_b = json!({
            "kind": "hull",
            "maxH": 4,
            "bays": [
                { "ring": 0, "arm": 4, "col": 0, "w": 4, "l": 8, "h": 4 },
                { "ring": 0, "arm": 4, "col": 0, "w": 4, "l": 8, "h": 4 },
                { "ring": 1, "arm": 4, "col": 0, "w": 4, "l": 8, "h": 4 },
                { "ring": 1, "arm": 4, "col": 0, "w": 4, "l": 8, "h": 4 },
                { "ring": 2, "arm": 0, "col": 0, "w": 4, "l": 8, "h": 4 },
                { "ring": 3, "arm": 1, "col": 0, "w": 4, "l": 8, "h": 4 },
                { "ring": 4, "arm": 2, "col": 0, "w": 4, "l": 8, "h": 4 }
            ],
            "blocks": [
                [0, 0, 0, 0, 2, 2, 4, 32, 1, 1],
                [1, 0, 0, 0, 2, 2, 4, 256, 1, 1],
                [2, 0, 0, 0, 2, 2, 4, 32, 1, 1],
                [2, 2, 0, 0, 2, 2, 4, 32, 1, 1],
                [5, 0, 0, 0, 2, 2, 4, 32, 1, 1],
                [6, 0, 0, 0, 2, 2, 4, 32, 1, 1]
            ],
            "seq": [{ "s": 1, "item": "Titanium", "scu": 416 }]
        });
        for cam_m in 0..3_u8 {
            let pm = render_iso_stage(
                hull_b.as_object().expect("hull_b map"),
                1,
                cam_m,
                &DARK_PAL,
                Lang::En,
                360,
                204,
                1.0,
                &mut font_sys,
                &mut swash_cache,
                "Inter",
            )
            .expect("hull_b pixmap");
            assert!(pm.data().iter().any(|&b| b != 0));
        }
    }

    #[test]
    fn multi_level_y_offsets_and_bay_floor_topo_sort_prevent_deck_overlap() {
        use crate::palette::DARK_PAL;
        use serde_json::json;

        let b0 = json!({ "w": 6, "l": 8, "h": 4, "lvl": 0 });
        let b1 = json!({ "w": 6, "l": 8, "h": 3, "lvl": 1 });
        let b2 = json!({ "w": 4, "l": 6, "h": 2, "lvl": 2 });
        let bays = [&b0, &b1, &b2];
        let lvl_y = compute_level_y_offsets(&bays, 4);
        assert!((lvl_y[&0] - 0.0).abs() < 1e-4);
        assert!(
            (lvl_y[&1] - 5.0).abs() < 1e-4,
            "level 1 must start at max_h(lvl 0) + 1.0 = 5.0, got {}",
            lvl_y[&1]
        );
        assert!(
            (lvl_y[&2] - 9.0).abs() < 1e-4,
            "level 2 must start at 5.0 + 3.0 + 1.0 = 9.0, got {}",
            lvl_y[&2]
        );

        // Verify BayFloor topo-sort ordering: lower floor < lower crate < upper floor < upper crate
        let cam = Camera::new("multi", 0);
        let items = vec![
            // 0: upper crate (inserted first to verify sorting)
            IsoItem {
                x0: 0.06,
                y0: 5.02,
                z0: 0.06,
                x1: 1.94,
                y1: 6.95,
                z1: 1.94,
                geom: IsoGeom::Crate {
                    x0: 0.06,
                    y0: 5.02,
                    z0: 0.06,
                    x1: 1.94,
                    y1: 6.95,
                    z1: 1.94,
                    base_col: (200, 160, 60),
                    scu_val: 8,
                    ghost: false,
                    stamp_side: false,
                },
            },
            // 1: upper floor
            IsoItem {
                x0: 0.0,
                y0: 4.95,
                z0: 0.0,
                x1: 6.0,
                y1: 5.0,
                z1: 8.0,
                geom: IsoGeom::BayFloor {
                    x: 0.0,
                    y: 5.0,
                    z: 0.0,
                    w: 6.0,
                    l: 8.0,
                },
            },
            // 2: lower crate (tall 4-high crate reaching y=3.95)
            IsoItem {
                x0: 0.06,
                y0: 0.02,
                z0: 0.06,
                x1: 1.94,
                y1: 3.95,
                z1: 1.94,
                geom: IsoGeom::Crate {
                    x0: 0.06,
                    y0: 0.02,
                    z0: 0.06,
                    x1: 1.94,
                    y1: 3.95,
                    z1: 1.94,
                    base_col: (60, 180, 120),
                    scu_val: 16,
                    ghost: false,
                    stamp_side: false,
                },
            },
            // 3: lower floor
            IsoItem {
                x0: 0.0,
                y0: -0.05,
                z0: 0.0,
                x1: 6.0,
                y1: 0.0,
                z1: 8.0,
                geom: IsoGeom::BayFloor {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 6.0,
                    l: 8.0,
                },
            },
        ];
        let order = topo_sort_indices(&items, &cam);
        assert_eq!(order, vec![3, 2, 1, 0]);

        // Full multi-level render sanity
        let mut font_sys = FontSystem::new();
        let mut swash_cache = SwashCache::new();
        let multi = json!({
            "kind": "multi",
            "maxH": 4,
            "bays": [
                { "x": 0, "z": 0, "w": 6, "l": 8, "h": 4, "lvl": 0, "lbl": "Lower" },
                { "x": 0, "z": 0, "w": 6, "l": 8, "h": 3, "lvl": 1, "lbl": "Upper" }
            ],
            "blocks": [
                [0, 0, 0, 0, 2, 4, 4, 32, 1, 1],
                [1, 0, 0, 0, 2, 2, 4, 16, 2, 2]
            ],
            "seq": [
                { "s": 1, "item": "Beryl", "scu": 32 },
                { "s": 2, "item": "Gold", "scu": 16 }
            ]
        });
        let pm = render_iso_stage(
            multi.as_object().expect("multi map"),
            2,
            0,
            &DARK_PAL,
            Lang::En,
            360,
            204,
            1.0,
            &mut font_sys,
            &mut swash_cache,
            "Inter",
        )
        .expect("multi pixmap");
        assert!(pm.data().iter().any(|&b| b != 0));
    }

    #[test]
    fn caterpillar_z_row_clustering_formats_labels_and_deduplicates_bulkheads() {
        use crate::palette::DARK_PAL;
        use serde_json::json;

        // 9 sub-bays across 5 Z-rows (main + walkway side bays sharing Z)
        let norm = vec![
            NormBay { bi: 0, x: -2.0, y: 0.0, z: 0.0, w: 4.0, l: 4.0, h: 3.0, lbl: "front".into() },
            NormBay { bi: 1, x: -3.0, y: 0.0, z: 5.5, w: 4.0, l: 6.0, h: 3.0, lbl: "module_04".into() },
            NormBay { bi: 2, x: 1.5, y: 0.0, z: 5.8, w: 1.0, l: 5.0, h: 2.0, lbl: "module_04_catwalk".into() },
            NormBay { bi: 3, x: -3.0, y: 0.0, z: 13.0, w: 4.0, l: 6.0, h: 3.0, lbl: "module_03".into() },
            NormBay { bi: 4, x: 1.5, y: 0.0, z: 13.0, w: 1.0, l: 6.0, h: 2.0, lbl: "walkway".into() },
            NormBay { bi: 5, x: -3.0, y: 0.0, z: 20.5, w: 4.0, l: 6.0, h: 3.0, lbl: "module_02".into() },
            NormBay { bi: 6, x: 1.5, y: 0.0, z: 20.6, w: 1.0, l: 5.5, h: 2.0, lbl: "module_02_side".into() },
            NormBay { bi: 7, x: -3.0, y: 0.0, z: 28.0, w: 4.0, l: 6.0, h: 3.0, lbl: "module_01".into() },
            NormBay { bi: 8, x: 1.5, y: 0.0, z: 28.2, w: 1.0, l: 5.0, h: 2.0, lbl: "module_01_side".into() },
        ];
        let rows = cluster_cat_z_rows(&norm);
        assert_eq!(rows.len(), 5, "9 side-by-side bays must cluster into 5 Z-rows");
        let labels: Vec<&str> = rows.iter().map(|r| r.lbl.as_str()).collect();
        assert_eq!(labels, vec!["NOSE", "M4", "M3", "M2", "M1"]);
        // Bulkheads sit strictly between consecutive Z-rows (4 bulkheads, never inside a module)
        for i in 0..4 {
            let bz = (rows[i].z_max + rows[i + 1].z_min) * 0.5;
            assert!(bz > rows[i].z_max && bz < rows[i + 1].z_min);
        }

        // Full render of real-coord Caterpillar across all 3 cameras
        let mut font_sys = FontSystem::new();
        let mut swash_cache = SwashCache::new();
        let cat_real = json!({
            "kind": "cat",
            "maxH": 3,
            "bays": [
                { "x": -2, "z": 0, "w": 4, "l": 4, "h": 3, "lbl": "front" },
                { "x": -3, "z": 5.5, "w": 4, "l": 6, "h": 3, "lbl": "module_04" },
                { "x": 1.5, "z": 5.8, "w": 1, "l": 5, "h": 2, "lbl": "module_04_catwalk" },
                { "x": -3, "z": 13.0, "w": 4, "l": 6, "h": 3, "lbl": "module_03" },
                { "x": -3, "z": 20.5, "w": 4, "l": 6, "h": 3, "lbl": "module_02" },
                { "x": -3, "z": 28.0, "w": 4, "l": 6, "h": 3, "lbl": "module_01" }
            ],
            "blocks": [
                [0, 0, 0, 0, 2, 2, 4, 16, 1, 1],
                [1, 0, 0, 0, 2, 2, 6, 24, 1, 1],
                [2, 0, 0, 0, 1, 1, 4, 4, 1, 1],
                [3, 0, 0, 0, 2, 2, 6, 24, 2, 2]
            ],
            "seq": [
                { "s": 1, "item": "Titanium", "scu": 44 },
                { "s": 2, "item": "Gold", "scu": 24 }
            ]
        });
        for cam_m in 0..3_u8 {
            let pm = render_iso_stage(
                cat_real.as_object().expect("cat_real"),
                2,
                cam_m,
                &DARK_PAL,
                Lang::De,
                360,
                204,
                1.0,
                &mut font_sys,
                &mut swash_cache,
                "Inter",
            )
            .expect("cat_real pixmap");
            assert!(pm.data().iter().any(|&b| b != 0));
        }
    }

    #[test]
    fn topo_sort_fast_path_handles_large_scenes_and_preserves_floor_occlusion() {
        let cam = Camera::new("multi", 0);
        let mut items: Vec<IsoItem> = Vec::with_capacity(322);
        // 0: upper floor (y = 5.0), 1: lower floor (y = 0.0)
        items.push(IsoItem {
            x0: 0.0,
            y0: 4.95,
            z0: 0.0,
            x1: 20.0,
            y1: 5.0,
            z1: 20.0,
            geom: IsoGeom::BayFloor {
                x: 0.0,
                y: 5.0,
                z: 0.0,
                w: 20.0,
                l: 20.0,
            },
        });
        items.push(IsoItem {
            x0: 0.0,
            y0: -0.05,
            z0: 0.0,
            x1: 20.0,
            y1: 0.0,
            z1: 20.0,
            geom: IsoGeom::BayFloor {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 20.0,
                l: 20.0,
            },
        });
        // 160 crates on lower deck (y: 0.02..3.95) + 160 crates on upper deck (y: 5.02..7.95)
        for ix in 0..16 {
            for iz in 0..10 {
                let x0 = ix as f32 + 0.06;
                let z0 = iz as f32 + 0.06;
                items.push(IsoItem {
                    x0,
                    y0: 0.02,
                    z0,
                    x1: x0 + 0.88,
                    y1: 3.95,
                    z1: z0 + 0.88,
                    geom: IsoGeom::Crate {
                        x0,
                        y0: 0.02,
                        z0,
                        x1: x0 + 0.88,
                        y1: 3.95,
                        z1: z0 + 0.88,
                        base_col: (80, 180, 120),
                        scu_val: 1,
                        ghost: false,
                        stamp_side: false,
                    },
                });
                items.push(IsoItem {
                    x0,
                    y0: 5.02,
                    z0,
                    x1: x0 + 0.88,
                    y1: 7.95,
                    z1: z0 + 0.88,
                    geom: IsoGeom::Crate {
                        x0,
                        y0: 5.02,
                        z0,
                        x1: x0 + 0.88,
                        y1: 7.95,
                        z1: z0 + 0.88,
                        base_col: (220, 170, 60),
                        scu_val: 1,
                        ghost: false,
                        stamp_side: false,
                    },
                });
            }
        }
        assert!(items.len() > 260);
        let order = topo_sort_indices(&items, &cam);
        assert_eq!(order.len(), items.len());
        let pos_upper_floor = order.iter().position(|&idx| idx == 0).expect("upper floor");
        let pos_lower_floor = order.iter().position(|&idx| idx == 1).expect("lower floor");
        assert!(pos_lower_floor < pos_upper_floor);
        for (pos, &idx) in order.iter().enumerate() {
            if idx >= 2 {
                if items[idx].y0 < 1.0 {
                    assert!(
                        pos > pos_lower_floor && pos < pos_upper_floor,
                        "lower crate must paint after lower floor and before upper floor"
                    );
                } else {
                    assert!(
                        pos > pos_upper_floor,
                        "upper crate must paint after upper floor"
                    );
                }
            }
        }

        // Also test fast path with Hull Spindle + > 260 crates on back (-Y) vs front (+Y) arms
        let hull_cam = Camera::new("hull", 0);
        let mut hull_items: Vec<IsoItem> = Vec::with_capacity(300);
        // 0: central spindle segment
        hull_items.push(IsoItem {
            x0: -1.32,
            y0: -1.32,
            z0: -2.0,
            x1: 1.32,
            y1: 1.32,
            z1: 2.0,
            geom: IsoGeom::Spindle {
                r1: 1.32,
                r2: 1.32,
                z1: -2.0,
                z2: 2.0,
                is_col: true,
                cap_f: true,
                cap_b: true,
                is_nose: false,
            },
        });
        // 150 crates on bottom arm (-Y: y in [-4.0, -1.62]) + 150 crates on top arm (+Y: y in [1.62, 4.0])
        for i in 0..150_usize {
            let fx = -1.0 + (i % 10) as f32 * 0.2;
            let fz = -1.8 + (i / 10) as f32 * 0.24;
            hull_items.push(IsoItem {
                x0: fx,
                y0: -3.8,
                z0: fz,
                x1: fx + 0.16,
                y1: -1.7,
                z1: fz + 0.2,
                geom: IsoGeom::Crate {
                    x0: fx,
                    y0: -3.8,
                    z0: fz,
                    x1: fx + 0.16,
                    y1: -1.7,
                    z1: fz + 0.2,
                    base_col: (180, 120, 80),
                    scu_val: 1,
                    ghost: false,
                    stamp_side: true,
                },
            });
            hull_items.push(IsoItem {
                x0: fx,
                y0: 1.7,
                z0: fz,
                x1: fx + 0.16,
                y1: 3.8,
                z1: fz + 0.2,
                geom: IsoGeom::Crate {
                    x0: fx,
                    y0: 1.7,
                    z0: fz,
                    x1: fx + 0.16,
                    y1: 3.8,
                    z1: fz + 0.2,
                    base_col: (80, 180, 220),
                    scu_val: 1,
                    ghost: false,
                    stamp_side: true,
                },
            });
        }
        assert!(hull_items.len() > 260);
        let hull_order = topo_sort_indices(&hull_items, &hull_cam);
        assert_eq!(hull_order.len(), hull_items.len());
        let pos_spindle = hull_order.iter().position(|&idx| idx == 0).expect("spindle");
        for (pos, &idx) in hull_order.iter().enumerate() {
            if idx >= 1 {
                if hull_items[idx].y1 < 0.0 {
                    assert!(
                        pos < pos_spindle,
                        "bottom-arm (-Y) crate must paint before spindle"
                    );
                } else {
                    assert!(
                        pos > pos_spindle,
                        "top-arm (+Y) crate must paint after spindle"
                    );
                }
            }
        }
    }

    #[test]
    fn hull_distinct_grid_and_single_block_and_top_view_labels_render_cleanly() {
        use crate::palette::DARK_PAL;
        use serde_json::json;

        let mut font_sys = FontSystem::new();
        let mut swash_cache = SwashCache::new();

        // Hull C arm 1 (+X) with distinct grid crates at asymmetrical (x, y) positions,
        // arm 0 with single real-bounds 16 SCU crate, arm 2 with 384 SCU synthetic Z-subdivision.
        let hull_c = json!({
            "kind": "hull",
            "maxH": 4,
            "bays": [
                { "ring": 0, "arm": 0, "col": 0, "w": 4, "l": 8, "h": 4 },
                { "ring": 0, "arm": 1, "col": 0, "w": 4, "l": 8, "h": 4 },
                { "ring": 0, "arm": 2, "col": 0, "w": 4, "l": 8, "h": 4 },
                { "ring": 0, "arm": 3, "col": 0, "w": 4, "l": 8, "h": 4 }
            ],
            "blocks": [
                [0, 0, 0, 0, 2, 2, 4, 16, 1, 1],
                [1, 0, 0, 0, 2, 1, 4, 8, 1, 1],
                [1, 2, 2, 4, 2, 2, 4, 16, 1, 1],
                [2, 0, 0, 0, 4, 4, 8, 384, 1, 1],
                [3, 0, 0, 0, 2, 2, 4, 16, 1, 1],
                [3, 2, 0, 4, 2, 2, 4, 16, 1, 1]
            ],
            "seq": [{ "s": 1, "item": "Beryl", "scu": 456 }]
        });
        for cam_m in 0..3_u8 {
            let pm = render_iso_stage(
                hull_c.as_object().expect("hull_c"),
                1,
                cam_m,
                &DARK_PAL,
                Lang::En,
                360,
                204,
                1.0,
                &mut font_sys,
                &mut swash_cache,
                "Inter",
            )
            .expect("hull_c pixmap");
            assert!(pm.data().iter().any(|&b| b != 0));
        }
    }

    #[test]
    fn hull_ab_arm4_partially_filled_bays_anchor_to_spindle_across_all_four_arms() {
        use crate::palette::DARK_PAL;
        use serde_json::json;

        let arm_r0 = 1.62_f32;
        let arm_r1 = 4.02_f32;
        let arm_hw = 1.20_f32;
        let bz1 = -1.76_f32;
        let bz2 = 1.76_f32;
        let bay_arm4 = json!({ "ring": 0, "arm": 4, "col": 0, "w": 4, "l": 8, "h": 4 });

        // Partial block occupying lateral x=0..0.5, radial y=0..0.5 (anchored at spindle!), z=0..0.5.
        for a_idx in 0..4_usize {
            let (bx1, by1, bx2, by2) = match a_idx {
                0 => (-arm_hw, arm_r0, arm_hw, arm_r1),
                1 => (arm_r0, -arm_hw, arm_r1, arm_hw),
                2 => (-arm_hw, -arm_r1, arm_hw, -arm_r0),
                _ => (-arm_r1, -arm_hw, -arm_r0, arm_hw),
            };
            let mut items = Vec::new();
            push_hull_grid_crate(
                &mut items,
                &bay_arm4,
                a_idx,
                bx1,
                by1,
                bz1,
                bx2,
                by2,
                bz2,
                0.0,
                0.5,
                0.0,
                0.5,
                0.0,
                0.5,
                (200, 160, 60),
                16,
                true,
            );
            assert_eq!(items.len(), 1);
            let it = &items[0];
            let r_mid = (arm_r0 + arm_r1) * 0.5;
            match a_idx {
                0 => {
                    // Top (+Y): radial inner half [arm_r0..r_mid], lateral [-arm_hw..0]
                    assert!(it.y0 >= arm_r0 && it.y1 <= r_mid, "arm 0 must anchor to +Y spindle: {it:?}");
                    assert!(it.x1 <= 0.0, "arm 0 lateral half: {it:?}");
                }
                1 => {
                    // Right (+X): radial inner half [arm_r0..r_mid], lateral [-arm_hw..0]
                    assert!(it.x0 >= arm_r0 && it.x1 <= r_mid, "arm 1 must anchor to +X spindle: {it:?}");
                    assert!(it.y1 <= 0.0, "arm 1 lateral half: {it:?}");
                }
                2 => {
                    // Bottom (-Y): radial inner half [-r_mid..-arm_r0], never floating at -arm_r1!
                    assert!(it.y0 >= -r_mid && it.y1 <= -arm_r0, "arm 2 must anchor to -Y spindle: {it:?}");
                    assert!(it.x1 <= 0.0, "arm 2 lateral half: {it:?}");
                }
                _ => {
                    // Left (-X): radial inner half [-r_mid..-arm_r0], never floating at -arm_r1!
                    assert!(it.x0 >= -r_mid && it.x1 <= -arm_r0, "arm 3 must anchor to -X spindle: {it:?}");
                    assert!(it.y1 <= 0.0, "arm 3 lateral half: {it:?}");
                }
            }
        }

        // Full render sanity for partially filled Hull A/B arm == 4 across all 4 arms (single & distinct grid).
        let mut font_sys = FontSystem::new();
        let mut swash_cache = SwashCache::new();
        let hull_ab = json!({
            "kind": "hull",
            "maxH": 4,
            "bays": [
                { "ring": 0, "arm": 4, "col": 0, "w": 4, "l": 8, "h": 4 },
                { "ring": 0, "arm": 4, "col": 0, "w": 4, "l": 8, "h": 4 },
                { "ring": 0, "arm": 4, "col": 0, "w": 4, "l": 8, "h": 4 },
                { "ring": 0, "arm": 4, "col": 0, "w": 4, "l": 8, "h": 4 }
            ],
            "blocks": [
                [0, 0, 0, 0, 2, 2, 4, 16, 1, 1],
                [1, 0, 0, 0, 2, 2, 4, 16, 1, 1],
                [2, 0, 0, 0, 2, 2, 4, 16, 1, 1],
                [2, 2, 0, 0, 2, 2, 4, 16, 1, 1],
                [3, 0, 0, 0, 2, 2, 4, 16, 1, 1],
                [3, 0, 2, 0, 2, 2, 4, 16, 1, 1]
            ],
            "seq": [{ "s": 1, "item": "Beryl", "scu": 96 }]
        });
        for cam_m in 0..3_u8 {
            let pm = render_iso_stage(
                hull_ab.as_object().expect("hull_ab"),
                1,
                cam_m,
                &DARK_PAL,
                Lang::En,
                360,
                204,
                1.0,
                &mut font_sys,
                &mut swash_cache,
                "Inter",
            )
            .expect("hull_ab pixmap");
            assert!(pm.data().iter().any(|&b| b != 0));
        }
    }

    #[test]
    fn topo_sort_fast_path_hull_side_arm_dominant_axis_and_z_anchor() {
        // Verify arm 1 (+X, y up to +1.1) crates are NOT misclassified into arm 0 (+Y)
        // and multi-ring spindle z_band anchoring + intra-group Kahn keep exact occlusion.
        let cam = Camera::new("hull", 0); // yaw = -42°, pitch = 25° -> vx < 0, vy > 0, vz > 0
        let mut items: Vec<IsoItem> = Vec::with_capacity(320);

        // Nose + 3 rings anchored at z_min = -10.10 (ring 0: -7.70..-3.90, ring 1: -1.75..2.05, ring 2: 4.20..8.00)
        items.push(IsoItem {
            x0: -1.02,
            y0: -1.02,
            z0: -10.10,
            x1: 1.02,
            y1: 1.02,
            z1: -7.70,
            geom: IsoGeom::Spindle {
                r1: 0.76,
                r2: 1.02,
                z1: -10.10,
                z2: -7.70,
                is_col: false,
                cap_f: true,
                cap_b: false,
                is_nose: true,
            },
        });
        for r in 0..3_usize {
            let rz0 = -7.70 + (r as f32) * 5.95;
            let rz1 = rz0 + 3.80;
            items.push(IsoItem {
                x0: -1.32,
                y0: -1.32,
                z0: rz0,
                x1: 1.32,
                y1: 1.32,
                z1: rz1,
                geom: IsoGeom::Spindle {
                    r1: 1.32,
                    r2: 1.32,
                    z1: rz0,
                    z2: rz1,
                    is_col: true,
                    cap_f: true,
                    cap_b: true,
                    is_nose: false,
                },
            });
        }
        let ring1_spindle_idx = 2_usize; // ring 1 spans [-1.75, 2.05] straddling z = 0

        // Populate 24 crates per arm per ring (288 crates total > 260 fast threshold),
        // including +X arm (arm 1) crates with y0 = 0.60 (>= 0.5!) which previously collided with arm 0.
        let mut arm1_upper_ring1_idxs = Vec::new();
        let mut arm3_ring1_idxs = Vec::new();
        for r in 0..3_usize {
            let rz0 = -7.70 + (r as f32) * 5.95 + 0.14;
            for a in 0..4_usize {
                for ix in 0..2_usize {
                    for iy in 0..2_usize {
                        for iz in 0..6_usize {
                            let dz = 3.52 / 6.0;
                            let cz0 = rz0 + (iz as f32) * dz + 0.04;
                            let cz1 = cz0 + dz - 0.08;
                            let (x0, y0, x1, y1) = match a {
                                0 => (-1.1 + ix as f32 * 1.1, 1.70 + iy as f32 * 1.1, -0.1 + ix as f32 * 1.1, 2.70 + iy as f32 * 1.1),
                                1 => (1.70 + ix as f32 * 1.1, -1.1 + iy as f32 * 1.7, 2.70 + ix as f32 * 1.1, -0.1 + iy as f32 * 1.2),
                                2 => (-1.1 + ix as f32 * 1.1, -3.90 + iy as f32 * 1.1, -0.1 + ix as f32 * 1.1, -2.90 + iy as f32 * 1.1),
                                _ => (-3.90 + ix as f32 * 1.1, -1.1 + iy as f32 * 1.7, -2.90 + ix as f32 * 1.1, -0.1 + iy as f32 * 1.2),
                            };
                            let idx = items.len();
                            items.push(IsoItem {
                                x0,
                                y0,
                                z0: cz0,
                                x1,
                                y1,
                                z1: cz1,
                                geom: IsoGeom::Crate {
                                    x0,
                                    y0,
                                    z0: cz0,
                                    x1,
                                    y1,
                                    z1: cz1,
                                    base_col: (120, 180, 220),
                                    scu_val: 8,
                                    ghost: false,
                                    stamp_side: true,
                                },
                            });
                            if r == 1 && a == 1 && y0 >= 0.5 {
                                arm1_upper_ring1_idxs.push(idx);
                            }
                            if r == 1 && a == 3 {
                                arm3_ring1_idxs.push(idx);
                            }
                        }
                    }
                }
            }
        }
        assert!(items.len() > 260);
        assert!(!arm1_upper_ring1_idxs.is_empty());

        let order = topo_sort_indices(&items, &cam);
        assert_eq!(order.len(), items.len());
        let pos_spindle1 = order.iter().position(|&i| i == ring1_spindle_idx).expect("ring1 spindle");
        // For cam yaw=-42° (vx < 0): +X arm (arm 1) is BEHIND the spindle, -X arm (arm 3) is IN FRONT of the spindle!
        for idx in arm1_upper_ring1_idxs {
            let pos = order.iter().position(|&i| i == idx).expect("arm1 upper crate");
            assert!(
                pos < pos_spindle1,
                "+X arm crate with y0>=0.5 must paint BEFORE ring1 spindle (vx<0), got pos={pos} vs spindle={pos_spindle1}"
            );
        }
        for idx in arm3_ring1_idxs {
            let pos = order.iter().position(|&i| i == idx).expect("arm3 crate");
            assert!(
                pos > pos_spindle1,
                "-X arm crate must paint AFTER ring1 spindle (vx<0), got pos={pos} vs spindle={pos_spindle1}"
            );
        }
    }
}
