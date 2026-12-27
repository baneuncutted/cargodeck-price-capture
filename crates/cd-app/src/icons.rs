use egui::{Color32, Mesh, Painter, Pos2, Rect, Rounding, Shape, Stroke, Vec2};

/// Pure-vector CargoDeck v1.14.1 icon set rendered via `egui::Painter`
/// with zero Unicode glyph dependencies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconKind {
    Sun,
    Moon,
    Pin,
    Compact,
    Expand,
    Overview,
    Overlay,
    Telemetry,
    Deck,
    Camera,
    Scanner,
    Help,
    Play,
    Stop,
    ArrowR,
    ChevronR,
    ChevronD,
    Check,
}

const MOON_SEGMENTS: usize = 32;

/// Maps logical `0..24` vector coordinates onto screen space centered at `center`.
#[derive(Debug, Clone, Copy)]
struct Canvas {
    center: Pos2,
    scale: f32,
}

impl Canvas {
    #[inline]
    fn new(center: Pos2, size: f32) -> Self {
        Self {
            center,
            scale: size / 24.0,
        }
    }

    #[inline]
    fn pt(&self, x: f32, y: f32) -> Pos2 {
        Pos2::new(
            self.center.x + (x - 12.0) * self.scale,
            self.center.y + (y - 12.0) * self.scale,
        )
    }

    #[inline]
    fn rect(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(self.pt(x, y), Vec2::new(w * self.scale, h * self.scale))
    }

    #[inline]
    fn len(&self, units: f32) -> f32 {
        units * self.scale
    }
}

/// Paints an icon centered at `center` with logical canvas `size` (default `16.0`)
/// using exact `0..24` CargoDeck v1.14.1 vector geometry.
/// When `filled_active` is `true` (e.g. active Pin button), fills the pushpin head cleanly.
pub fn draw_icon(
    painter: &Painter,
    center: Pos2,
    size: f32,
    kind: IconKind,
    color: Color32,
    stroke_width: f32,
    filled_active: bool,
) {
    if !size.is_finite() || size <= 0.0 || !center.x.is_finite() || !center.y.is_finite() {
        return;
    }

    let c = Canvas::new(center, size);
    let sw = if stroke_width.is_finite() {
        stroke_width.max(0.0)
    } else {
        1.5
    };
    let stroke = Stroke::new(sw, color);

    match kind {
        IconKind::Sun => {
            painter.circle_stroke(c.pt(12.0, 12.0), c.len(4.95), stroke);
            for k in 0..8u8 {
                let angle = f32::from(k) * std::f32::consts::FRAC_PI_4;
                let (sin, cos) = angle.sin_cos();
                painter.line_segment(
                    [
                        c.pt(12.0 + cos * 7.8, 12.0 + sin * 7.8),
                        c.pt(12.0 + cos * 10.2, 12.0 + sin * 10.2),
                    ],
                    stroke,
                );
            }
        }
        IconKind::Moon => {
            let ppp = painter.ctx().pixels_per_point();
            let aa = (0.75 / if ppp.is_finite() { ppp.max(1.0) } else { 1.0 })
                .min(0.25 * c.len(7.2));
            painter.add(Shape::mesh(build_moon_mesh(c, color, aa)));
        }
        IconKind::Pin => {
            draw_pin(painter, c, color, stroke, filled_active);
        }
        IconKind::Compact => {
            painter.rect_stroke(
                c.rect(2.25, 3.75, 19.5, 16.5),
                Rounding::same(c.len(3.0)),
                stroke,
            );
            painter.rect_stroke(
                c.rect(12.45, 12.45, 6.6, 5.4),
                Rounding::same(c.len(1.5)),
                stroke,
            );
            painter.line_segment([c.pt(5.7, 7.2), c.pt(10.8, 11.4)], stroke);
        }
        IconKind::Expand => {
            painter.rect_stroke(
                c.rect(2.25, 3.75, 19.5, 16.5),
                Rounding::same(c.len(3.0)),
                stroke,
            );
            painter.line_segment([c.pt(9.75, 14.25), c.pt(18.3, 5.7)], stroke);
            painter.add(Shape::line(
                vec![c.pt(13.2, 5.7), c.pt(18.3, 5.7), c.pt(18.3, 10.8)],
                stroke,
            ));
        }
        IconKind::Overview => {
            let rounding = Rounding::same(c.len(1.8));
            for &(x, y) in &[(3.0, 3.0), (13.5, 3.0), (3.0, 13.5), (13.5, 13.5)] {
                painter.rect_stroke(c.rect(x, y, 7.5, 7.5), rounding, stroke);
            }
        }
        IconKind::Overlay => {
            painter.rect_stroke(
                c.rect(2.4, 4.2, 19.2, 15.6),
                Rounding::same(c.len(3.0)),
                stroke,
            );
            painter.line_segment([c.pt(6.6, 9.6), c.pt(17.4, 9.6)], stroke);
            painter.line_segment([c.pt(6.6, 14.7), c.pt(14.1, 14.7)], stroke);
        }
        IconKind::Telemetry => {
            painter.add(Shape::line(
                vec![
                    c.pt(2.25, 12.75),
                    c.pt(7.2, 12.75),
                    c.pt(9.9, 4.8),
                    c.pt(14.1, 19.2),
                    c.pt(16.8, 12.75),
                    c.pt(21.75, 12.75),
                ],
                stroke,
            ));
        }
        IconKind::Deck => {
            painter.rect_stroke(
                c.rect(5.4, 2.4, 13.2, 19.2),
                Rounding::same(c.len(2.7)),
                stroke,
            );
            painter.line_segment([c.pt(9.75, 17.7), c.pt(14.25, 17.7)], stroke);
        }
        IconKind::Camera => {
            painter.rect_stroke(
                c.rect(2.7, 5.4, 18.6, 13.8),
                Rounding::same(c.len(3.0)),
                stroke,
            );
            painter.circle_stroke(c.pt(12.0, 12.3), c.len(3.45), stroke);
        }
        IconKind::Scanner => {
            for bracket in [
                [(4.2, 8.1), (4.2, 4.2), (8.1, 4.2)],
                [(15.9, 4.2), (19.8, 4.2), (19.8, 8.1)],
                [(19.8, 15.9), (19.8, 19.8), (15.9, 19.8)],
                [(8.1, 19.8), (4.2, 19.8), (4.2, 15.9)],
            ] {
                painter.add(Shape::line(
                    vec![
                        c.pt(bracket[0].0, bracket[0].1),
                        c.pt(bracket[1].0, bracket[1].1),
                        c.pt(bracket[2].0, bracket[2].1),
                    ],
                    stroke,
                ));
            }
            painter.line_segment([c.pt(7.2, 12.0), c.pt(16.8, 12.0)], stroke);
        }
        IconKind::Help => {
            painter.circle_stroke(c.pt(12.0, 12.0), c.len(9.0), stroke);
            painter.line_segment([c.pt(12.0, 10.8), c.pt(12.0, 16.8)], stroke);
            painter.circle_filled(c.pt(12.0, 7.5), c.len(1.35), color);
        }
        IconKind::Play => {
            painter.add(Shape::convex_polygon(
                vec![c.pt(6.75, 4.5), c.pt(19.5, 12.0), c.pt(6.75, 19.5)],
                color,
                Stroke::NONE,
            ));
        }
        IconKind::Stop => {
            painter.rect_filled(
                c.rect(5.7, 5.7, 12.6, 12.6),
                Rounding::same(c.len(2.4)),
                color,
            );
        }
        IconKind::ArrowR => {
            painter.line_segment([c.pt(4.5, 12.0), c.pt(19.2, 12.0)], stroke);
            painter.add(Shape::line(
                vec![c.pt(13.2, 6.0), c.pt(19.2, 12.0), c.pt(13.2, 18.0)],
                stroke,
            ));
        }
        IconKind::ChevronR => {
            painter.add(Shape::line(
                vec![c.pt(9.0, 6.0), c.pt(15.3, 12.0), c.pt(9.0, 18.0)],
                stroke,
            ));
        }
        IconKind::ChevronD => {
            painter.add(Shape::line(
                vec![c.pt(6.75, 9.3), c.pt(12.0, 14.7), c.pt(17.25, 9.3)],
                stroke,
            ));
        }
        IconKind::Check => {
            painter.add(Shape::line(
                vec![c.pt(5.4, 12.45), c.pt(10.2, 17.4), c.pt(19.2, 6.9)],
                stroke,
            ));
        }
    }
}

fn draw_pin(painter: &Painter, c: Canvas, color: Color32, stroke: Stroke, filled_active: bool) {
    let head = [
        c.pt(6.3, 3.0),
        c.pt(17.7, 3.0),
        c.pt(16.2, 11.25),
        c.pt(20.25, 15.0),
        c.pt(3.75, 15.0),
        c.pt(7.8, 11.25),
    ];

    if filled_active {
        // Concave pushpin head is decomposed into two convex trapezoids sharing the waist edge
        // (7.8, 11.25)-(16.2, 11.25) inside one watertight mesh so no AA seam forms at the waist.
        let mut mesh = Mesh::default();
        mesh.reserve_vertices(6);
        mesh.reserve_triangles(4);
        for &v in &head {
            mesh.colored_vertex(v, color);
        }
        // Top trapezoid: (6.3, 3.0)-(17.7, 3.0)-(16.2, 11.25)-(7.8, 11.25)
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 5);
        // Bottom trapezoid: (7.8, 11.25)-(16.2, 11.25)-(20.25, 15.0)-(3.75, 15.0)
        mesh.add_triangle(5, 2, 3);
        mesh.add_triangle(5, 3, 4);
        painter.add(Shape::mesh(mesh));
    }

    // Individual segments + round vertex/tip caps match Qt.RoundJoin and avoid miter spikes at flange corners.
    let cap_r = stroke.width * 0.5;
    for i in 0..head.len() {
        painter.line_segment([head[i], head[(i + 1) % head.len()]], stroke);
    }
    if cap_r > 0.0 {
        for &pt in &head {
            painter.circle_filled(pt, cap_r, color);
        }
    }
    let tip = c.pt(12.0, 22.2);
    painter.line_segment([c.pt(12.0, 15.0), tip], stroke);
    if cap_r > 0.0 {
        painter.circle_filled(tip, cap_r, color);
    }
}

/// Triangulates the concave crescent `C1(12, 12, r=8.4) \ C2(16.8, 8.7, r=7.2)`
/// as a watertight radial quad strip between exact circle-circle intersection cusps,
/// plus a 1-device-pixel transparent feathering fringe for crisp anti-aliasing.
fn build_moon_mesh(c: Canvas, color: Color32, aa_fringe: f32) -> Mesh {
    let o1 = Vec2::new(12.0, 12.0);
    let r1: f32 = 8.4;
    let o2 = Vec2::new(16.8, 8.7);
    let r2: f32 = 7.2;

    let delta = o2 - o1;
    let dist = delta.length();
    let a1 = (r1 * r1 - r2 * r2 + dist * dist) / (2.0 * dist);
    let a2 = dist - a1;
    let base = delta.y.atan2(delta.x);
    let alpha1 = (a1 / r1).clamp(-1.0, 1.0).acos();
    let alpha2 = (a2 / r2).clamp(-1.0, 1.0).acos();

    let outer_start = base + alpha1;
    let outer_end = base + std::f32::consts::TAU - alpha1;
    let inner_start = base + std::f32::consts::PI - alpha2;
    let inner_end = base + std::f32::consts::PI + alpha2;

    let n = MOON_SEGMENTS;
    let mut mesh = Mesh::default();
    mesh.reserve_vertices(4 * n + 2);
    mesh.reserve_triangles(6 * n);

    let mut outer_idx = [0u32; MOON_SEGMENTS + 1];
    let mut inner_idx = [0u32; MOON_SEGMENTS + 1];
    let mut outer_pos = [Pos2::ZERO; MOON_SEGMENTS + 1];
    let mut inner_pos = [Pos2::ZERO; MOON_SEGMENTS + 1];
    let mut outer_norm = [Vec2::ZERO; MOON_SEGMENTS + 1];
    let mut inner_norm = [Vec2::ZERO; MOON_SEGMENTS + 1];

    for i in 0..=n {
        let t = i as f32 / n as f32;
        let theta = outer_start + (outer_end - outer_start) * t;
        let (tsin, tcos) = theta.sin_cos();
        let op = c.pt(o1.x + r1 * tcos, o1.y + r1 * tsin);
        outer_pos[i] = op;
        outer_norm[i] = Vec2::new(tcos, tsin);

        let oi = mesh.vertices.len() as u32;
        mesh.colored_vertex(op, color);
        outer_idx[i] = oi;

        let phi = inner_start + (inner_end - inner_start) * t;
        let (psin, pcos) = phi.sin_cos();
        // Outward normal from the crescent body into the cutout circle points toward O2.
        inner_norm[i] = Vec2::new(-pcos, -psin);

        if i == 0 || i == n {
            // Exact shared cusp vertex closes both crescent tips with zero gap.
            inner_pos[i] = op;
            inner_idx[i] = oi;
        } else {
            let ip = c.pt(o2.x + r2 * pcos, o2.y + r2 * psin);
            inner_pos[i] = ip;
            let ii = mesh.vertices.len() as u32;
            mesh.colored_vertex(ip, color);
            inner_idx[i] = ii;
        }
    }

    // Core crescent fill: 2 cusp triangles + (n - 2) interior quads.
    mesh.add_triangle(outer_idx[0], outer_idx[1], inner_idx[1]);
    for i in 1..(n - 1) {
        mesh.add_triangle(outer_idx[i], outer_idx[i + 1], inner_idx[i + 1]);
        mesh.add_triangle(outer_idx[i], inner_idx[i + 1], inner_idx[i]);
    }
    mesh.add_triangle(outer_idx[n - 1], outer_idx[n], inner_idx[n - 1]);

    // Outward-only transparent feather fringe matches epaint's AA without collapsing thin cusps.
    if aa_fringe > 0.0 {
        let mut outer_aa = [0u32; MOON_SEGMENTS + 1];
        let mut inner_aa = [0u32; MOON_SEGMENTS + 1];

        for i in 0..=n {
            let oai = mesh.vertices.len() as u32;
            mesh.colored_vertex(outer_pos[i] + outer_norm[i] * aa_fringe, Color32::TRANSPARENT);
            outer_aa[i] = oai;

            let iai = mesh.vertices.len() as u32;
            mesh.colored_vertex(inner_pos[i] + inner_norm[i] * aa_fringe, Color32::TRANSPARENT);
            inner_aa[i] = iai;
        }

        for i in 0..n {
            mesh.add_triangle(outer_idx[i], outer_aa[i], outer_aa[i + 1]);
            mesh.add_triangle(outer_idx[i], outer_aa[i + 1], outer_idx[i + 1]);

            mesh.add_triangle(inner_idx[i], inner_idx[i + 1], inner_aa[i + 1]);
            mesh.add_triangle(inner_idx[i], inner_aa[i + 1], inner_aa[i]);
        }

        // Close the exterior AA halo cleanly around both sharp cusp tips.
        mesh.add_triangle(outer_idx[0], inner_aa[0], outer_aa[0]);
        mesh.add_triangle(outer_idx[n], outer_aa[n], inner_aa[n]);
    }

    mesh
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Id, LayerId, Order, RawInput};

    const ALL_ICONS: [IconKind; 18] = [
        IconKind::Sun,
        IconKind::Moon,
        IconKind::Pin,
        IconKind::Compact,
        IconKind::Expand,
        IconKind::Overview,
        IconKind::Overlay,
        IconKind::Telemetry,
        IconKind::Deck,
        IconKind::Camera,
        IconKind::Scanner,
        IconKind::Help,
        IconKind::Play,
        IconKind::Stop,
        IconKind::ArrowR,
        IconKind::ChevronR,
        IconKind::ChevronD,
        IconKind::Check,
    ];

    fn render_single_icon(
        kind: IconKind,
        size: f32,
        stroke_width: f32,
        filled_active: bool,
        pixels_per_point: f32,
    ) -> (Vec<egui::epaint::ClippedShape>, Vec<egui::ClippedPrimitive>) {
        let ctx = Context::default();
        let output = ctx.run(RawInput::default(), |ctx| {
            let painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("icon_test")));
            draw_icon(
                &painter,
                Pos2::new(64.0, 64.0),
                size,
                kind,
                Color32::from_rgb(235, 240, 248),
                stroke_width,
                filled_active,
            );
        });
        let primitives = ctx.tessellate(output.shapes.clone(), pixels_per_point);
        (output.shapes, primitives)
    }

    #[test]
    fn all_18_icons_emit_non_empty_shapes_and_tessellate_cleanly() {
        for kind in ALL_ICONS {
            for filled_active in [false, true] {
                for ppp in [1.0_f32, 2.0_f32] {
                    let (shapes, primitives) =
                        render_single_icon(kind, 16.0, 1.5, filled_active, ppp);
                    assert!(
                        !shapes.is_empty(),
                        "{kind:?} (filled_active={filled_active}) produced zero shapes"
                    );
                    assert!(
                        !primitives.is_empty(),
                        "{kind:?} (filled_active={filled_active}, ppp={ppp}) tessellated to zero primitives"
                    );
                    for prim in &primitives {
                        if let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive {
                            assert!(mesh.is_valid(), "{kind:?} produced invalid mesh");
                            assert!(!mesh.indices.is_empty(), "{kind:?} produced empty mesh");
                            for v in &mesh.vertices {
                                assert!(
                                    v.pos.x.is_finite() && v.pos.y.is_finite(),
                                    "{kind:?} emitted non-finite vertex {:?}",
                                    v.pos
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn pin_filled_active_adds_watertight_two_trapezoid_mesh() {
        let (outline_shapes, _) = render_single_icon(IconKind::Pin, 16.0, 1.5, false, 1.0);
        let (filled_shapes, _) = render_single_icon(IconKind::Pin, 16.0, 1.5, true, 1.0);

        // 6 head segments + 6 vertex round caps + 1 needle segment + 1 tip round cap = 14 shapes.
        assert_eq!(outline_shapes.len(), 14);
        assert_eq!(filled_shapes.len(), 15);
        assert!(
            outline_shapes
                .iter()
                .all(|s| !matches!(s.shape, Shape::Path(_))),
            "Pin outline must use separate segments + round caps instead of mitered closed_line"
        );

        let fill_mesh = match &filled_shapes[0].shape {
            Shape::Mesh(m) => m,
            other => panic!("expected Pin fill Shape::Mesh, got {other:?}"),
        };
        assert!(fill_mesh.is_valid());
        assert_eq!(fill_mesh.vertices.len(), 6);
        assert_eq!(fill_mesh.indices.len(), 12);

        let (tris, rem) = fill_mesh.indices.as_chunks::<3>();
        assert!(rem.is_empty());
        for tri in tris {
            let a = fill_mesh.vertices[tri[0] as usize].pos;
            let b = fill_mesh.vertices[tri[1] as usize].pos;
            let c = fill_mesh.vertices[tri[2] as usize].pos;
            let area2 = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
            assert!(
                area2 > 0.0,
                "Pin fill triangle has non-positive area2={area2}"
            );
        }
    }

    #[test]
    fn compact_mini_window_is_hollow_outline() {
        let (shapes, _) = render_single_icon(IconKind::Compact, 16.0, 1.6, false, 1.0);
        assert_eq!(shapes.len(), 3);
        let mut rect_count = 0usize;
        for clipped in &shapes {
            if let Shape::Rect(rect_shape) = &clipped.shape {
                rect_count += 1;
                assert_eq!(
                    rect_shape.fill,
                    Color32::TRANSPARENT,
                    "Compact icon rectangles must be hollow strokes (Qt.NoBrush)"
                );
                assert!(rect_shape.stroke.width > 0.0);
            }
        }
        assert_eq!(rect_count, 2);
    }

    #[test]
    fn pin_round_join_caps_have_no_miter_overshoot() {
        let (_, primitives) = render_single_icon(IconKind::Pin, 16.0, 1.6, false, 1.0);
        // Canvas center is (64, 64), size = 16 -> bounds [56, 72] plus stroke/AA margin (~2px).
        let bound = Rect::from_center_size(Pos2::new(64.0, 64.0), Vec2::splat(20.0));
        for prim in &primitives {
            if let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive {
                for v in &mesh.vertices {
                    assert!(
                        bound.contains(v.pos),
                        "Pin vertex {:?} overshot icon bounds {:?}",
                        v.pos,
                        bound
                    );
                }
            }
        }
    }

    #[test]
    fn moon_crescent_triangulation_is_positive_winding_and_inside_crescent() {
        let canvas = Canvas::new(Pos2::new(12.0, 12.0), 24.0);
        let color = Color32::WHITE;
        let mesh = build_moon_mesh(canvas, color, 0.75);

        assert!(mesh.is_valid());
        assert_eq!(mesh.indices.len() % 3, 0);

        // Verify every core fill triangle has strictly positive clockwise area
        // and its centroid stays inside C1(12, 12, r=8.4) and outside C2(16.8, 8.7, r=7.2).
        let core_triangles = 2 * MOON_SEGMENTS - 2;
        let o1 = Pos2::new(12.0, 12.0);
        let o2 = Pos2::new(16.8, 8.7);
        for t in 0..core_triangles {
            let a = mesh.vertices[mesh.indices[t * 3] as usize];
            let b = mesh.vertices[mesh.indices[t * 3 + 1] as usize];
            let c = mesh.vertices[mesh.indices[t * 3 + 2] as usize];
            assert_eq!(a.color, color);
            assert_eq!(b.color, color);
            assert_eq!(c.color, color);

            let area2 =
                (b.pos.x - a.pos.x) * (c.pos.y - a.pos.y) - (b.pos.y - a.pos.y) * (c.pos.x - a.pos.x);
            assert!(
                area2 > 1e-4,
                "Moon core triangle {t} degenerate or flipped: area2={area2}"
            );

            let centroid = Pos2::new(
                (a.pos.x + b.pos.x + c.pos.x) / 3.0,
                (a.pos.y + b.pos.y + c.pos.y) / 3.0,
            );
            assert!(
                centroid.distance(o1) < 8.4,
                "Moon core triangle {t} centroid outside C1: d={}",
                centroid.distance(o1)
            );
            assert!(
                centroid.distance(o2) > 7.2,
                "Moon core triangle {t} centroid inside cutout C2: d={}",
                centroid.distance(o2)
            );
        }

        // Verify AA fringe vertices are transparent and finite.
        let core_vertex_count = 2 * MOON_SEGMENTS;
        for v in &mesh.vertices[core_vertex_count..] {
            assert_eq!(v.color, Color32::TRANSPARENT);
            assert!(v.pos.x.is_finite() && v.pos.y.is_finite());
        }
    }

    #[test]
    fn degenerate_inputs_do_not_panic() {
        let ctx = Context::default();
        let output = ctx.run(RawInput::default(), |ctx| {
            let painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("degen")));
            for kind in ALL_ICONS {
                draw_icon(&painter, Pos2::new(0.0, 0.0), 0.0, kind, Color32::WHITE, 1.5, true);
                draw_icon(&painter, Pos2::new(0.0, 0.0), -8.0, kind, Color32::WHITE, 1.5, false);
                draw_icon(&painter, Pos2::new(0.0, 0.0), f32::NAN, kind, Color32::WHITE, 1.5, false);
                draw_icon(
                    &painter,
                    Pos2::new(f32::INFINITY, 10.0),
                    16.0,
                    kind,
                    Color32::WHITE,
                    1.5,
                    false,
                );
            }
        });
        assert!(output.shapes.is_empty());

        // Tiny valid size + non-finite/negative stroke width must still render without panic.
        for kind in ALL_ICONS {
            let (shapes, _) = render_single_icon(kind, 1.0, f32::NAN, true, 1.0);
            assert!(!shapes.is_empty());
            let (shapes_zero, _) = render_single_icon(kind, 16.0, -2.0, false, 1.0);
            assert!(!shapes_zero.is_empty());
        }
    }

    #[test]
    fn canvas_coordinate_mapping_is_centered_and_proportional() {
        let c24 = Canvas::new(Pos2::new(100.0, 200.0), 24.0);
        assert_eq!(c24.pt(12.0, 12.0), Pos2::new(100.0, 200.0));
        assert_eq!(c24.pt(0.0, 0.0), Pos2::new(88.0, 188.0));
        assert_eq!(c24.pt(24.0, 24.0), Pos2::new(112.0, 212.0));

        let c16 = Canvas::new(Pos2::new(50.0, 50.0), 16.0);
        assert_eq!(c16.pt(12.0, 12.0), Pos2::new(50.0, 50.0));
        assert!((c16.len(12.0) - 8.0).abs() < 1e-6);
    }
}
