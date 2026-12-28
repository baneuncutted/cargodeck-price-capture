//! CargoDeck Overlay color palettes (Obsidian Dark & ROG White), stop swatch colors,
//! and helmet-safe zone positioning (1:1 parity with Overlay.cs & MainForm.cs).

use tiny_skia::Color;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum OverlayTheme {
    #[default]
    Dark,
    Light,
}

impl OverlayTheme {
    pub fn from_str_lossy(s: &str) -> Self {
        if s.trim().eq_ignore_ascii_case("light") {
            Self::Light
        } else {
            Self::Dark
        }
    }

    pub const fn is_light(self) -> bool {
        matches!(self, Self::Light)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }
}

/// Complete overlay color palette.
/// Neutral pill surfaces (`*_bg = card2`, `*_bd = line2`) follow CargoDeck DESIGN_SYSTEM §1 rule 9
/// (no muddy tinted pill backgrounds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayPal {
    pub is_light: bool,
    pub bg: (u8, u8, u8),
    pub card: (u8, u8, u8),
    pub card2: (u8, u8, u8),
    pub line: (u8, u8, u8),
    pub line2: (u8, u8, u8),
    pub text: (u8, u8, u8),
    pub muted: (u8, u8, u8),
    pub dim: (u8, u8, u8),
    pub accent: (u8, u8, u8),
    pub accent_bg: (u8, u8, u8),
    pub accent_bd: (u8, u8, u8),
    pub good: (u8, u8, u8),
    pub good_bg: (u8, u8, u8),
    pub good_bd: (u8, u8, u8),
    pub bad: (u8, u8, u8),
    pub bad_bg: (u8, u8, u8),
    pub bad_bd: (u8, u8, u8),
    pub info: (u8, u8, u8),
    pub info_bg: (u8, u8, u8),
    pub info_bd: (u8, u8, u8),
    pub track: (u8, u8, u8),
    pub bar_fill: (u8, u8, u8),
}

pub const DARK_PAL: OverlayPal = OverlayPal {
    is_light: false,
    bg: (0x0a, 0x0b, 0x0d),
    card: (0x11, 0x12, 0x15),
    card2: (0x16, 0x16, 0x19),
    line: (0x20, 0x20, 0x24),
    line2: (0x2e, 0x2e, 0x34),
    text: (0xf3, 0xf3, 0xf4),
    muted: (0xb2, 0xb2, 0xba),
    dim: (0x86, 0x86, 0x8f),
    accent: (0xe2, 0xa8, 0x4b),
    accent_bg: (0x16, 0x16, 0x19),
    accent_bd: (0x2e, 0x2e, 0x34),
    good: (0x38, 0xc9, 0x7a),
    good_bg: (0x16, 0x16, 0x19),
    good_bd: (0x2e, 0x2e, 0x34),
    bad: (0xe0, 0x5a, 0x5a),
    bad_bg: (0x16, 0x16, 0x19),
    bad_bd: (0x2e, 0x2e, 0x34),
    info: (0x84, 0xb6, 0xcc),
    info_bg: (0x16, 0x16, 0x19),
    info_bd: (0x2e, 0x2e, 0x34),
    track: (0x1e, 0x1e, 0x22),
    bar_fill: (0x8f, 0x96, 0xa3),
};

pub const LIGHT_PAL: OverlayPal = OverlayPal {
    is_light: true,
    bg: (0xf2, 0xf5, 0xf9),
    card: (0xff, 0xff, 0xff),
    card2: (0xe4, 0xea, 0xf2),
    line: (0xd4, 0xdc, 0xe7),
    line2: (0xb8, 0xc4, 0xd4),
    text: (0x0d, 0x11, 0x17),
    muted: (0x47, 0x55, 0x69),
    dim: (0x55, 0x64, 0x79),
    accent: (0x9a, 0x5a, 0x06),
    accent_bg: (0xe4, 0xea, 0xf2),
    accent_bd: (0xb8, 0xc4, 0xd4),
    good: (0x0c, 0x75, 0x40),
    good_bg: (0xe4, 0xea, 0xf2),
    good_bd: (0xb8, 0xc4, 0xd4),
    bad: (0xc2, 0x30, 0x30),
    bad_bg: (0xe4, 0xea, 0xf2),
    bad_bd: (0xb8, 0xc4, 0xd4),
    info: (0x25, 0x5d, 0x78),
    info_bg: (0xe4, 0xea, 0xf2),
    info_bd: (0xb8, 0xc4, 0xd4),
    track: (0xd8, 0xe0, 0xec),
    bar_fill: (0x55, 0x64, 0x79),
};

impl OverlayPal {
    pub const fn for_theme(theme: OverlayTheme) -> Self {
        match theme {
            OverlayTheme::Dark => DARK_PAL,
            OverlayTheme::Light => LIGHT_PAL,
        }
    }
}

/// Exact 8 stop swatch colors (matching Overlay.cs `StopCols`).
pub const STOP_COLS: [(u8, u8, u8); 8] = [
    (0x38, 0xc9, 0x7a), // #38c97a
    (0xe2, 0xa8, 0x4b), // #e2a84b
    (0x5b, 0xa4, 0xcf), // #5ba4cf
    (0x96, 0xbd, 0x68), // #96bd68
    (0xe0, 0x7a, 0x5f), // #e07a5f
    (0xd9, 0x77, 0x36), // #d97736
    (0x84, 0xb6, 0xcc), // #84b6cc
    (0xd9, 0x82, 0x90), // #d98290
];

#[inline]
pub fn rgba_color(rgb: (u8, u8, u8), alpha: u8) -> Color {
    Color::from_rgba8(rgb.0, rgb.1, rgb.2, alpha)
}

/// Parses `#RRGGBB` or `#RGB` hex strings without panicking on untrusted input.
pub fn parse_hex_rgb(hex: &str, fallback: (u8, u8, u8)) -> (u8, u8, u8) {
    let trimmed = hex.trim();
    let s = trimmed.strip_prefix('#').unwrap_or(trimmed);
    // Reject non-ASCII before byte-slicing so multi-byte UTF-8 (e.g. "€", "aÖ", "→") never panics.
    if !s.is_ascii() {
        return fallback;
    }
    let b = s.as_bytes();
    if !b.iter().all(u8::is_ascii_hexdigit) {
        return fallback;
    }
    if b.len() == 6 {
        let r = u8::from_str_radix(&s[0..2], 16);
        let g = u8::from_str_radix(&s[2..4], 16);
        let bl = u8::from_str_radix(&s[4..6], 16);
        if let (Ok(r), Ok(g), Ok(bl)) = (r, g, bl) {
            return (r, g, bl);
        }
    } else if b.len() == 3 {
        let r = u8::from_str_radix(&s[0..1], 16);
        let g = u8::from_str_radix(&s[1..2], 16);
        let bl = u8::from_str_radix(&s[2..3], 16);
        if let (Ok(r), Ok(g), Ok(bl)) = (r, g, bl) {
            return (r * 17, g * 17, bl * 17);
        }
    }
    fallback
}

/// Computes the top-left overlay window position in desktop pixels for all 7 zones
/// (`mid_right`, `top_left`, `mid_left`, `bot_right`, `uw_left`, `uw_right`, `custom`).
/// Helmet-safe margins (`mx=68`, `my=52`, ultrawide `mx=76`) scale by `dpi_scale`
/// and keep Mid-Right >= 40% vertical to clear Star Citizen's top-right mission tracker.
#[allow(clippy::too_many_arguments)]
pub fn zone_position(
    zone: &str,
    work_x: i32,
    work_y: i32,
    work_w: u32,
    work_h: u32,
    ww: u32,
    wh: u32,
    custom_x: Option<i32>,
    custom_y: Option<i32>,
    dpi_scale: f32,
) -> (i32, i32) {
    let k = if dpi_scale.is_finite() && dpi_scale > 0.25 {
        dpi_scale.clamp(0.5, 4.0)
    } else {
        1.0
    };
    let os = |v: f32| (v * k).round() as i32;

    let gw = i32::try_from(work_w).unwrap_or(i32::MAX / 2);
    let gh = i32::try_from(work_h).unwrap_or(i32::MAX / 2);
    let ww_i = i32::try_from(ww).unwrap_or(0);
    let wh_i = i32::try_from(wh).unwrap_or(0);
    let right = work_x.saturating_add(gw);
    let bottom = work_y.saturating_add(gh);
    let max_x = right.saturating_sub(ww_i).max(work_x);
    let max_y = bottom.saturating_sub(wh_i).max(work_y);

    if zone == "custom" {
        if let (Some(cx), Some(cy)) = (custom_x, custom_y) {
            return (cx.clamp(work_x, max_x), cy.clamp(work_y, max_y));
        }
    }

    let mx = os(68.0);
    let my = os(52.0);
    let uw_mx = os(76.0);

    let mut mid_y = work_y.saturating_add(os(390.0).max((gh as f32 * 0.40).round() as i32));
    if mid_y.saturating_add(wh_i).saturating_add(my) > bottom {
        mid_y = work_y
            .saturating_add(my)
            .max(bottom.saturating_sub(wh_i).saturating_sub(my));
    }

    let mut mid_left_y = work_y.saturating_add(os(240.0).max((gh as f32 * 0.34).round() as i32));
    if mid_left_y.saturating_add(wh_i).saturating_add(my) > bottom {
        mid_left_y = work_y
            .saturating_add(my)
            .max(bottom.saturating_sub(wh_i).saturating_sub(my));
    }

    let bot_margin = os(56.0).max((gh as f32 * 0.05).round() as i32);
    let bot_y = work_y
        .saturating_add(my)
        .max(bottom.saturating_sub(wh_i).saturating_sub(bot_margin));

    let uw_y = work_y.saturating_add(my.max((gh - wh_i) / 2));

    let right_x = right.saturating_sub(ww_i).saturating_sub(mx).max(work_x);
    let uw_right_x = right.saturating_sub(ww_i).saturating_sub(uw_mx).max(work_x);

    let (x, y) = match zone {
        "top_left" => (work_x.saturating_add(mx), work_y.saturating_add(my)),
        "mid_left" => (work_x.saturating_add(mx), mid_left_y),
        "bot_right" => (right_x, bot_y),
        "uw_left" => (work_x.saturating_add(uw_mx), uw_y),
        "uw_right" => (uw_right_x, uw_y),
        _ => (right_x, mid_y),
    };
    // Clamp all named zones so tall HiDPI overlays never clip outside monitor work bounds.
    (x.clamp(work_x, max_x), y.clamp(work_y, max_y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_pill_surfaces_in_both_themes() {
        for pal in [DARK_PAL, LIGHT_PAL] {
            assert_eq!(pal.accent_bg, pal.card2);
            assert_eq!(pal.good_bg, pal.card2);
            assert_eq!(pal.bad_bg, pal.card2);
            assert_eq!(pal.info_bg, pal.card2);
            assert_eq!(pal.accent_bd, pal.line2);
            assert_eq!(pal.good_bd, pal.line2);
            assert_eq!(pal.bad_bd, pal.line2);
            assert_eq!(pal.info_bd, pal.line2);
        }
    }

    #[test]
    fn zone_positions_1440p_and_custom_clamp() {
        // 2560x1440 @ 1.0x DPI, 388x300 overlay
        assert_eq!(
            zone_position("mid_right", 0, 0, 2560, 1440, 388, 300, None, None, 1.0),
            (2560 - 388 - 68, (1440.0_f32 * 0.40).round() as i32)
        );
        assert_eq!(
            zone_position("top_left", 0, 0, 2560, 1440, 388, 300, None, None, 1.0),
            (68, 52)
        );
        assert_eq!(
            zone_position("mid_left", 0, 0, 2560, 1440, 388, 300, None, None, 1.0),
            (68, (1440.0_f32 * 0.34).round() as i32)
        );
        assert_eq!(
            zone_position("bot_right", 0, 0, 2560, 1440, 388, 300, None, None, 1.0),
            (2560 - 388 - 68, 1440 - 300 - 72)
        );
        assert_eq!(
            zone_position("uw_left", 0, 0, 3440, 1440, 388, 300, None, None, 1.0),
            (76, (1440 - 300) / 2)
        );
        assert_eq!(
            zone_position("uw_right", 0, 0, 3440, 1440, 388, 300, None, None, 1.0),
            (3440 - 388 - 76, (1440 - 300) / 2)
        );
        // Custom clamps inside monitor work area
        assert_eq!(
            zone_position(
                "custom",
                100,
                50,
                1920,
                1080,
                388,
                300,
                Some(9999),
                Some(-20),
                1.0
            ),
            (100 + 1920 - 388, 50)
        );
        // DPI scaling 1.5x
        assert_eq!(
            zone_position("top_left", 0, 0, 3840, 2160, 582, 450, None, None, 1.5),
            (102, 78)
        );
    }

    #[test]
    fn zone_positions_clamp_tall_hidpi_overlays_inside_work_bounds() {
        let work_x = 100;
        let work_y = 40;
        let work_w = 1920;
        let work_h = 1040;
        let ww = 580;
        let wh = 1010;
        let max_x = work_x + work_w as i32 - ww as i32;
        let max_y = work_y + work_h as i32 - wh as i32;

        for zone in [
            "top_left",
            "mid_left",
            "mid_right",
            "bot_right",
            "uw_left",
            "uw_right",
        ] {
            let (x, y) = zone_position(
                zone, work_x, work_y, work_w, work_h, ww, wh, None, None, 1.5,
            );
            assert!(
                x >= work_x && x <= max_x,
                "zone {zone}: x={x} out of [{work_x}, {max_x}]"
            );
            assert!(
                y >= work_y && y <= max_y,
                "zone {zone}: y={y} out of [{work_y}, {max_y}]"
            );
        }
    }

    #[test]
    fn parse_hex_handles_valid_and_malformed() {
        let fb = (1, 2, 3);
        assert_eq!(parse_hex_rgb("#e2a84b", fb), (0xe2, 0xa8, 0x4b));
        assert_eq!(parse_hex_rgb("38c97a", fb), (0x38, 0xc9, 0x7a));
        assert_eq!(parse_hex_rgb("#abc", fb), (0xaa, 0xbb, 0xcc));
        assert_eq!(parse_hex_rgb("not-a-color", fb), fb);
        assert_eq!(parse_hex_rgb("", fb), fb);
        // Non-ASCII 3-byte and 6-byte UTF-8 strings must return fallback without panicking
        assert_eq!(parse_hex_rgb("€", fb), fb);
        assert_eq!(parse_hex_rgb("#€", fb), fb);
        assert_eq!(parse_hex_rgb("aÖ", fb), fb);
        assert_eq!(parse_hex_rgb("→", fb), fb);
        assert_eq!(parse_hex_rgb("€€", fb), fb);
        assert_eq!(parse_hex_rgb("#aÖbÜ", fb), fb);
        assert_eq!(parse_hex_rgb("+1+2+3", fb), fb);
    }
}
