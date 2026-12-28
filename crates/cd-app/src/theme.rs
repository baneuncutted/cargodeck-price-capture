//! CargoDeck Flight Deck v1.14.1 theme tokens, embedded fonts, and reusable `egui` widgets.
//! 1:1 pixel & hex parity with `DESIGN_SYSTEM.md` (§0.2, §1.9, §2) and v1.14.1 `APP_PALETTES`/`build_qss`.

use crate::icons::{draw_icon, IconKind};
use egui::{
    pos2, vec2, Align, Align2, Color32, CursorIcon, FontData, FontDefinitions, FontFamily, FontId,
    Frame, IconData, Key, Label, Layout, Margin, Painter, Rect, Response, RichText, Rounding,
    ScrollArea, Sense, Shadow, Shape, Stroke, Style, TextStyle, Theme, Ui, Vec2, Visuals,
    WidgetInfo, WidgetType,
};
use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex, OnceLock};

const INTER_400_WOFF2: &[u8] = include_bytes!("../../../fonts/inter-400.woff2");
const INTER_500_WOFF2: &[u8] = include_bytes!("../../../fonts/inter-500.woff2");
const INTER_600_WOFF2: &[u8] = include_bytes!("../../../fonts/inter-600.woff2");
const INTER_700_WOFF2: &[u8] = include_bytes!("../../../fonts/inter-700.woff2");
const JBMONO_400_WOFF2: &[u8] = include_bytes!("../../../fonts/jbmono-400.woff2");
const JBMONO_600_WOFF2: &[u8] = include_bytes!("../../../fonts/jbmono-600.woff2");
const APP_ICON_PNG: &[u8] = include_bytes!("../../../linux/cargodeck-scanner.png");

const FONT_INTER_400: &str = "inter-400";
const FONT_INTER_500: &str = "inter-500";
const FONT_INTER_600: &str = "inter-600";
const FONT_INTER_700: &str = "inter-700";
const FONT_JBMONO_400: &str = "jbmono-400";
const FONT_JBMONO_600: &str = "jbmono-600";

const FAMILY_INTER_MEDIUM: &str = "inter-medium";
const FAMILY_INTER_SEMIBOLD: &str = "inter-semibold";
const FAMILY_INTER_BOLD: &str = "inter-bold";
const FAMILY_JBMONO_SEMIBOLD: &str = "jbmono-semibold";

/// Exact gap between `Cargo` and `Deck` locked in `DESIGN_SYSTEM.md` §0.1.
const WORDMARK_GAP_PX: f32 = 4.0;

type QrCacheEntry = (String, Option<(usize, Vec<bool>)>);
static QR_CACHE: OnceLock<Mutex<Option<QrCacheEntry>>> = OnceLock::new();

/// Locked CargoDeck v1.14.1 color palette for Obsidian Dark and ROG Cyberpunk White.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub struct AppPalette {
    pub dark: bool,
    pub bg: Color32,
    pub bg2: Color32,
    /// Alias for `bg2` retained for compatibility with older call sites.
    pub bg_in: Color32,
    pub panel: Color32,
    pub panel2: Color32,
    pub panel3: Color32,
    pub sel: Color32,
    pub line: Color32,
    pub line2: Color32,
    pub line3: Color32,
    /// Alias for `line3` retained for compatibility with older call sites.
    pub line_hover: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub acc_hover: Color32,
    pub acc_press: Color32,
    pub acc_fg: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub bad: Color32,
    pub info: Color32,
    pub pyro: Color32,
    pub nyx: Color32,
    pub knob_off: Color32,
}

impl Default for AppPalette {
    fn default() -> Self {
        Self::dark()
    }
}

impl AppPalette {
    /// Obsidian Dark palette (`DESIGN_SYSTEM.md` §0.2 & v1.14.1 `APP_PALETTES["dark"]`).
    pub const fn dark() -> Self {
        let bg2 = Color32::from_rgb(0x0c, 0x0c, 0x0d);
        let line3 = Color32::from_rgb(0x3f, 0x3f, 0x47);
        Self {
            dark: true,
            bg: Color32::from_rgb(0x07, 0x07, 0x08),
            bg2,
            bg_in: bg2,
            panel: Color32::from_rgb(0x10, 0x10, 0x12),
            panel2: Color32::from_rgb(0x16, 0x16, 0x19),
            panel3: Color32::from_rgb(0x1e, 0x1e, 0x22),
            sel: Color32::from_rgb(0x16, 0x16, 0x19),
            line: Color32::from_rgb(0x20, 0x20, 0x24),
            line2: Color32::from_rgb(0x2e, 0x2e, 0x34),
            line3,
            line_hover: line3,
            text: Color32::from_rgb(0xf3, 0xf3, 0xf4),
            muted: Color32::from_rgb(0xb2, 0xb2, 0xba),
            dim: Color32::from_rgb(0x86, 0x86, 0x8f),
            accent: Color32::from_rgb(0xe2, 0xa8, 0x4b),
            acc_hover: Color32::from_rgb(0xc5, 0x89, 0x2b),
            acc_press: Color32::from_rgb(0xb2, 0x78, 0x20),
            acc_fg: Color32::from_rgb(0x07, 0x07, 0x08),
            good: Color32::from_rgb(0x38, 0xc9, 0x7a),
            warn: Color32::from_rgb(0xfb, 0xbf, 0x24),
            bad: Color32::from_rgb(0xe0, 0x5a, 0x5a),
            info: Color32::from_rgb(0x84, 0xb6, 0xcc),
            pyro: Color32::from_rgb(0xd9, 0x87, 0x57),
            nyx: Color32::from_rgb(0x9d, 0xa4, 0xc4),
            knob_off: Color32::from_rgb(0xf3, 0xf3, 0xf4),
        }
    }

    /// ROG Cyberpunk White palette (`DESIGN_SYSTEM.md` §0.2 & v1.14.1 `APP_PALETTES["light"]`).
    pub const fn light() -> Self {
        let bg2 = Color32::from_rgb(0xe9, 0xee, 0xf5);
        let line3 = Color32::from_rgb(0x94, 0xa3, 0xb8);
        Self {
            dark: false,
            bg: Color32::from_rgb(0xf2, 0xf5, 0xf9),
            bg2,
            bg_in: bg2,
            panel: Color32::from_rgb(0xff, 0xff, 0xff),
            panel2: Color32::from_rgb(0xe4, 0xea, 0xf2),
            panel3: Color32::from_rgb(0xd8, 0xe0, 0xec),
            sel: Color32::from_rgb(0xee, 0xf3, 0xfb),
            line: Color32::from_rgb(0xd4, 0xdc, 0xe7),
            line2: Color32::from_rgb(0xb8, 0xc4, 0xd4),
            line3,
            line_hover: line3,
            text: Color32::from_rgb(0x0d, 0x11, 0x17),
            muted: Color32::from_rgb(0x47, 0x55, 0x69),
            dim: Color32::from_rgb(0x55, 0x64, 0x79),
            accent: Color32::from_rgb(0x9a, 0x5a, 0x06),
            acc_hover: Color32::from_rgb(0x7c, 0x47, 0x04),
            acc_press: Color32::from_rgb(0x68, 0x3b, 0x03),
            acc_fg: Color32::from_rgb(0xff, 0xff, 0xff),
            good: Color32::from_rgb(0x0c, 0x75, 0x40),
            warn: Color32::from_rgb(0x9a, 0x4a, 0x08),
            bad: Color32::from_rgb(0xc2, 0x30, 0x30),
            info: Color32::from_rgb(0x25, 0x5d, 0x78),
            pyro: Color32::from_rgb(0xad, 0x4e, 0x20),
            nyx: Color32::from_rgb(0x49, 0x52, 0x75),
            knob_off: Color32::from_rgb(0xff, 0xff, 0xff),
        }
    }

    /// Selects the Light or Dark palette from a persisted theme name.
    pub fn for_theme(name: &str) -> Self {
        if name.trim().eq_ignore_ascii_case("light") {
            Self::light()
        } else {
            Self::dark()
        }
    }
}

/// Visual button variants matching v1.14.1 QSS (`primaryBtn`, `stopBtn`, `secBtn`, `smallBtn`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BtnStyle {
    Primary,
    Stop,
    Secondary,
    Small,
}

#[inline]
fn with_alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// Straight sRGB channel lerp matching Qt `QPainter` compositing over an opaque background.
#[inline]
fn srgb_blend(fg: Color32, bg: Color32, alpha: u8) -> Color32 {
    let a = u16::from(alpha);
    let inv = 255 - a;
    let lerp = |f: u8, b: u8| -> u8 { ((u16::from(f) * a + u16::from(b) * inv + 127) / 255) as u8 };
    Color32::from_rgb(
        lerp(fg.r(), bg.r()),
        lerp(fg.g(), bg.g()),
        lerp(fg.b(), bg.b()),
    )
}

/// Painter without egui's disabled `fade_to_color` tint so custom disabled tokens never double-fade.
fn unfaded_painter(ui: &Ui) -> Painter {
    let mut p = Painter::new(ui.ctx().clone(), ui.layer_id(), ui.clip_rect());
    p.set_opacity(ui.painter().opacity());
    p
}

#[inline]
fn stroke(width: f32, color: Color32) -> Stroke {
    Stroke { width, color }
}

fn load_woff2(name: &str, bytes: &[u8]) -> Option<Arc<FontData>> {
    match wuff::decompress_woff2(bytes) {
        Ok(ttf) if !ttf.is_empty() => Some(Arc::new(FontData::from_owned(ttf))),
        Ok(_) => {
            tracing::warn!("embedded font {name} decompressed to empty buffer");
            None
        }
        Err(err) => {
            tracing::warn!("failed to decompress embedded WOFF2 font {name}: {err:?}");
            None
        }
    }
}

/// Builds `egui::FontDefinitions` with embedded Inter & JetBrains Mono WOFF2 fonts
/// placed ahead of `egui`'s default fallback fonts.
fn build_font_definitions() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();

    let prop_fallbacks = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mono_fallbacks = fonts
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();

    let has_inter_400 = if let Some(data) = load_woff2(FONT_INTER_400, INTER_400_WOFF2) {
        fonts.font_data.insert(FONT_INTER_400.to_owned(), data);
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, FONT_INTER_400.to_owned());
        true
    } else {
        false
    };

    let has_inter_500 = if let Some(data) = load_woff2(FONT_INTER_500, INTER_500_WOFF2) {
        fonts.font_data.insert(FONT_INTER_500.to_owned(), data);
        true
    } else {
        false
    };

    let has_inter_600 = if let Some(data) = load_woff2(FONT_INTER_600, INTER_600_WOFF2) {
        fonts.font_data.insert(FONT_INTER_600.to_owned(), data);
        true
    } else {
        false
    };

    let has_inter_700 = if let Some(data) = load_woff2(FONT_INTER_700, INTER_700_WOFF2) {
        fonts.font_data.insert(FONT_INTER_700.to_owned(), data);
        true
    } else {
        false
    };

    let has_jbmono_400 = if let Some(data) = load_woff2(FONT_JBMONO_400, JBMONO_400_WOFF2) {
        fonts.font_data.insert(FONT_JBMONO_400.to_owned(), data);
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, FONT_JBMONO_400.to_owned());
        true
    } else {
        false
    };

    let has_jbmono_600 = if let Some(data) = load_woff2(FONT_JBMONO_600, JBMONO_600_WOFF2) {
        fonts.font_data.insert(FONT_JBMONO_600.to_owned(), data);
        true
    } else {
        false
    };

    // Dedicated weight families let controls, headings, wordmark, and key badges render real 500/600/700 glyphs.
    let mut medium_chain = Vec::with_capacity(prop_fallbacks.len() + 2);
    if has_inter_500 {
        medium_chain.push(FONT_INTER_500.to_owned());
    }
    if has_inter_400 {
        medium_chain.push(FONT_INTER_400.to_owned());
    }
    medium_chain.extend(prop_fallbacks.iter().cloned());
    if !medium_chain.is_empty() {
        fonts.families.insert(
            FontFamily::Name(FAMILY_INTER_MEDIUM.into()),
            medium_chain,
        );
    }

    let mut semibold_chain = Vec::with_capacity(prop_fallbacks.len() + 3);
    if has_inter_600 {
        semibold_chain.push(FONT_INTER_600.to_owned());
    }
    if has_inter_500 {
        semibold_chain.push(FONT_INTER_500.to_owned());
    }
    if has_inter_400 {
        semibold_chain.push(FONT_INTER_400.to_owned());
    }
    semibold_chain.extend(prop_fallbacks.iter().cloned());
    if !semibold_chain.is_empty() {
        fonts.families.insert(
            FontFamily::Name(FAMILY_INTER_SEMIBOLD.into()),
            semibold_chain,
        );
    }

    let mut bold_chain = Vec::with_capacity(prop_fallbacks.len() + 3);
    if has_inter_700 {
        bold_chain.push(FONT_INTER_700.to_owned());
    }
    if has_inter_600 {
        bold_chain.push(FONT_INTER_600.to_owned());
    }
    if has_inter_400 {
        bold_chain.push(FONT_INTER_400.to_owned());
    }
    bold_chain.extend(prop_fallbacks);
    if !bold_chain.is_empty() {
        fonts
            .families
            .insert(FontFamily::Name(FAMILY_INTER_BOLD.into()), bold_chain);
    }

    let mut mono_bold_chain = Vec::with_capacity(mono_fallbacks.len() + 2);
    if has_jbmono_600 {
        mono_bold_chain.push(FONT_JBMONO_600.to_owned());
    }
    if has_jbmono_400 {
        mono_bold_chain.push(FONT_JBMONO_400.to_owned());
    }
    mono_bold_chain.extend(mono_fallbacks);
    if !mono_bold_chain.is_empty() {
        fonts.families.insert(
            FontFamily::Name(FAMILY_JBMONO_SEMIBOLD.into()),
            mono_bold_chain,
        );
    }

    fonts
}

/// Decompresses embedded Inter & JetBrains Mono WOFF2 fonts and installs them
/// ahead of `egui`'s default fallback fonts so symbols and non-Latin glyphs still resolve.
pub fn install_fonts(ctx: &egui::Context) {
    ctx.set_fonts(build_font_definitions());
}

/// Inter Medium (`500`) font helper (requires `install_fonts` on the active `egui::Context`).
#[inline]
#[allow(dead_code)]
pub fn font_medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(FAMILY_INTER_MEDIUM.into()))
}

/// Inter SemiBold (`600`) font helper (requires `install_fonts` on the active `egui::Context`).
#[inline]
#[allow(dead_code)]
pub fn font_semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(FAMILY_INTER_SEMIBOLD.into()))
}

/// Inter Bold (`700`) font helper (requires `install_fonts` on the active `egui::Context`).
#[inline]
#[allow(dead_code)]
pub fn font_bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(FAMILY_INTER_BOLD.into()))
}

/// JetBrains Mono SemiBold (`600`) font helper (requires `install_fonts` on the active `egui::Context`).
#[inline]
#[allow(dead_code)]
pub fn font_mono_semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(FAMILY_JBMONO_SEMIBOLD.into()))
}

/// Resolves a named weight family only when installed; falls back cleanly to built-in families
/// so custom widgets never panic if `install_fonts` was skipped (e.g. headless tests).
fn resolve_font(ui: &Ui, named: &'static str, fallback: FontFamily, size: f32) -> FontId {
    let target = FontFamily::Name(named.into());
    let registered = ui.fonts(|f| f.families().contains(&target));
    FontId::new(size, if registered { target } else { fallback })
}

/// Resolves Inter Medium (`500`) if installed, otherwise falls back safely to `Proportional`.
#[inline]
pub fn resolve_medium(ui: &Ui, size: f32) -> FontId {
    resolve_font(ui, FAMILY_INTER_MEDIUM, FontFamily::Proportional, size)
}

#[inline]
fn resolve_semibold(ui: &Ui, size: f32) -> FontId {
    resolve_font(ui, FAMILY_INTER_SEMIBOLD, FontFamily::Proportional, size)
}

#[inline]
fn resolve_bold(ui: &Ui, size: f32) -> FontId {
    resolve_font(ui, FAMILY_INTER_BOLD, FontFamily::Proportional, size)
}

#[inline]
fn resolve_mono_semibold(ui: &Ui, size: f32) -> FontId {
    resolve_font(ui, FAMILY_JBMONO_SEMIBOLD, FontFamily::Monospace, size)
}

/// Applies the full CargoDeck v1.14.1 Flight Deck style (`Visuals`, thin 6px scrollbars,
/// crisp 8px rounding, `bg2` text edits, `1px line` borders, and `accent` focus/selection).
pub fn apply_egui_style(ctx: &egui::Context, pal: &AppPalette) {
    let theme = if pal.dark { Theme::Dark } else { Theme::Light };
    ctx.set_theme(theme);

    let mut visuals = if pal.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    visuals.dark_mode = pal.dark;
    visuals.override_text_color = None;
    visuals.panel_fill = pal.bg;
    visuals.window_fill = pal.bg;
    visuals.window_stroke = stroke(1.0, pal.line2);
    visuals.window_rounding = Rounding::same(12.0);
    visuals.menu_rounding = Rounding::same(8.0);
    // In egui 0.30, `TextEdit` fills its background from `extreme_bg_color`.
    visuals.extreme_bg_color = pal.bg2;
    visuals.faint_bg_color = pal.panel2;
    visuals.code_bg_color = pal.bg2;
    visuals.hyperlink_color = pal.accent;
    visuals.warn_fg_color = pal.warn;
    visuals.error_fg_color = pal.bad;
    visuals.window_highlight_topmost = false;
    visuals.button_frame = true;
    visuals.collapsing_header_frame = false;
    visuals.indent_has_left_vline = false;
    visuals.slider_trailing_fill = true;
    visuals.interact_cursor = Some(CursorIcon::PointingHand);
    visuals.text_cursor.stroke = stroke(1.5, pal.accent);

    let float_shadow = if pal.dark {
        Shadow {
            offset: vec2(0.0, 10.0),
            blur: 24.0,
            spread: 0.0,
            color: Color32::from_black_alpha(120),
        }
    } else {
        Shadow {
            offset: vec2(0.0, 8.0),
            blur: 20.0,
            spread: 0.0,
            color: Color32::from_rgba_unmultiplied(13, 17, 23, 30),
        }
    };
    visuals.window_shadow = float_shadow;
    visuals.popup_shadow = float_shadow;

    // `selection.stroke` paints the focused `TextEdit` border in egui 0.30 (`accent`), while
    // translucent `accent` keeps selected text legible since egui does not invert glyph color.
    visuals.selection.bg_fill = with_alpha(pal.accent, if pal.dark { 80 } else { 56 });
    visuals.selection.stroke = stroke(1.0, pal.accent);

    let ctl_round = Rounding::same(8.0);

    visuals.widgets.noninteractive.bg_fill = pal.panel;
    visuals.widgets.noninteractive.weak_bg_fill = pal.panel;
    visuals.widgets.noninteractive.bg_stroke = stroke(1.0, pal.line);
    visuals.widgets.noninteractive.fg_stroke = stroke(1.0, pal.text);
    visuals.widgets.noninteractive.rounding = ctl_round;
    visuals.widgets.noninteractive.expansion = 0.0;

    // `ScrollArea` (with `foreground_color = false`) uses `widgets.{inactive,hovered,active}.bg_fill`
    // for the scrollbar thumb (`line2` idle, `line3` hover/drag) while buttons read `weak_bg_fill`.
    visuals.widgets.inactive.bg_fill = pal.line2;
    visuals.widgets.inactive.weak_bg_fill = pal.panel2;
    visuals.widgets.inactive.bg_stroke = stroke(1.0, pal.line);
    visuals.widgets.inactive.fg_stroke = stroke(1.0, pal.text);
    visuals.widgets.inactive.rounding = ctl_round;
    visuals.widgets.inactive.expansion = 0.0;

    visuals.widgets.hovered.bg_fill = pal.line3;
    visuals.widgets.hovered.weak_bg_fill = pal.panel3;
    visuals.widgets.hovered.bg_stroke = stroke(1.0, pal.line2);
    visuals.widgets.hovered.fg_stroke = stroke(1.0, pal.text);
    visuals.widgets.hovered.rounding = ctl_round;
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = pal.line3;
    visuals.widgets.active.weak_bg_fill = pal.panel3;
    visuals.widgets.active.bg_stroke = stroke(1.0, pal.accent);
    visuals.widgets.active.fg_stroke = stroke(1.0, pal.text);
    visuals.widgets.active.rounding = ctl_round;
    visuals.widgets.active.expansion = 0.0;

    visuals.widgets.open.bg_fill = pal.panel2;
    visuals.widgets.open.weak_bg_fill = pal.panel2;
    visuals.widgets.open.bg_stroke = stroke(1.0, pal.line2);
    visuals.widgets.open.fg_stroke = stroke(1.0, pal.text);
    visuals.widgets.open.rounding = ctl_round;
    visuals.widgets.open.expansion = 0.0;

    let mut style = Style {
        visuals,
        animation_time: 0.12,
        ..Style::default()
    };

    style.spacing.item_spacing = vec2(8.0, 8.0);
    style.spacing.button_padding = vec2(12.0, 6.0);
    style.spacing.window_margin = Margin::same(14.0);
    style.spacing.menu_margin = Margin::same(4.0);
    style.spacing.interact_size = vec2(32.0, 24.0);
    style.spacing.slider_rail_height = 4.0;
    style.spacing.scroll = egui::style::ScrollStyle {
        floating: false,
        bar_width: 6.0,
        floating_width: 6.0,
        floating_allocated_width: 8.0,
        handle_min_length: 28.0,
        bar_inner_margin: 4.0,
        bar_outer_margin: 0.0,
        foreground_color: false,
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.0,
        interact_background_opacity: 0.0,
        dormant_handle_opacity: 1.0,
        active_handle_opacity: 1.0,
        interact_handle_opacity: 1.0,
    };

    let text_styles: BTreeMap<TextStyle, FontId> = [
        (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(13.0, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(13.0, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(12.0, FontFamily::Monospace)),
        (TextStyle::Heading, FontId::new(20.0, FontFamily::Proportional)),
    ]
    .into_iter()
    .collect();
    style.text_styles = text_styles;

    let style = Arc::new(style);
    ctx.set_style_of(theme, Arc::clone(&style));
    ctx.set_style(style);
}

/// Full-width `1px` horizontal hairline divider in `pal.line`.
#[allow(dead_code)]
pub fn h_divider(ui: &mut Ui, pal: &AppPalette) {
    let w = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        // Snap to pixel center so 1px hairlines never feather across two pixel rows.
        let y = rect.center().y.floor() + 0.5;
        ui.painter().hline(rect.x_range(), y, stroke(1.0, pal.line));
    }
}

/// Vertical `1px` hairline divider in `pal.line`.
#[allow(dead_code)]
pub fn v_divider(ui: &mut Ui, pal: &AppPalette, height: f32) {
    let h = height.max(1.0);
    let (rect, _) = ui.allocate_exact_size(vec2(1.0, h), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().rect_filled(rect, Rounding::ZERO, pal.line);
    }
}

/// Standard Flight Deck card (`12px` radius, `pal.panel` fill, `1px pal.line`, `16px L/R, 14px T/B`).
pub fn card_frame(pal: &AppPalette) -> Frame {
    Frame::none()
        .fill(pal.panel)
        .stroke(stroke(1.0, pal.line))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::symmetric(16.0, 14.0))
}

/// Hero status card (`12px` radius, `pal.panel` fill, `1px pal.line`, `18px L/R, 16px T/B`).
#[allow(dead_code)]
pub fn hero_card_frame(pal: &AppPalette) -> Frame {
    Frame::none()
        .fill(pal.panel)
        .stroke(stroke(1.0, pal.line))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::symmetric(18.0, 16.0))
}

/// Update / What's New banner frame (`12px` radius, `pal.panel` fill, `1px pal.line2`, `14px L/R, 12px T/B`).
#[allow(dead_code)]
pub fn banner_frame(pal: &AppPalette) -> Frame {
    Frame::none()
        .fill(pal.panel)
        .stroke(stroke(1.0, pal.line2))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::symmetric(14.0, 12.0))
}

/// Monospace / command / log inset container (`6px` radius, `pal.bg2` fill, `1px pal.line`, `10px L/R, 8px T/B`).
#[allow(dead_code)]
pub fn inset_box_frame(pal: &AppPalette) -> Frame {
    Frame::none()
        .fill(pal.bg2)
        .stroke(stroke(1.0, pal.line))
        .rounding(Rounding::same(6.0))
        .inner_margin(Margin::symmetric(10.0, 8.0))
}

/// Neutral callout strip (`8px` radius, `pal.bg2` fill, `1px pal.line2`, `12px L/R, 8px T/B`).
#[allow(dead_code)]
pub fn warn_strip_frame(pal: &AppPalette) -> Frame {
    Frame::none()
        .fill(pal.bg2)
        .stroke(stroke(1.0, pal.line2))
        .rounding(Rounding::same(8.0))
        .inner_margin(Margin::symmetric(12.0, 8.0))
}

/// Exact v1.14.1 4-cell CargoDeck grid logo mark (`36×36` default geometry, `r=8px`).
pub fn logo_mark(ui: &mut Ui, pal: &AppPalette, size: f32) {
    let s = size.max(12.0);
    let (rect, _resp) = ui.allocate_exact_size(vec2(s, s), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }

    let p = ui.painter();
    p.rect(
        rect.shrink(0.5),
        Rounding::same(8.0),
        pal.panel,
        stroke(1.0, pal.line),
    );

    let pad = s * 0.22;
    let gap = s * 0.09;
    let q = ((s - 2.0 * pad - gap) * 0.5).max(1.0);
    let cell_r = Rounding::same((q * 0.22).max(2.0));

    let x0 = rect.left() + pad;
    let y0 = rect.top() + pad;
    let x1 = x0 + q + gap;
    let y1 = y0 + q + gap;

    // TL & BL filled text, TR filled accent, BR hollow 1.6px dim stroke inset 0.8px.
    p.rect_filled(Rect::from_min_size(pos2(x0, y0), vec2(q, q)), cell_r, pal.text);
    p.rect_filled(Rect::from_min_size(pos2(x1, y0), vec2(q, q)), cell_r, pal.accent);
    p.rect_filled(Rect::from_min_size(pos2(x0, y1), vec2(q, q)), cell_r, pal.text);

    let br_side = (q - 1.6).max(1.0);
    let br_rect = Rect::from_min_size(pos2(x1 + 0.8, y1 + 0.8), vec2(br_side, br_side));
    p.rect_stroke(br_rect, cell_r, stroke(1.6, pal.dim));
}

/// Locked `Cargo Deck` wordmark: `Cargo` (`pal.text`) + exact `4.0px` gap + `Deck` (`pal.accent`), 17px bold.
pub fn wordmark(ui: &mut Ui, pal: &AppPalette) {
    let font = resolve_bold(ui, 17.0);
    let g_cargo = ui
        .painter()
        .layout_no_wrap("Cargo".to_owned(), font.clone(), pal.text);
    let g_deck = ui
        .painter()
        .layout_no_wrap("Deck".to_owned(), font, pal.accent);

    let total_w = g_cargo.size().x + WORDMARK_GAP_PX + g_deck.size().x;
    let total_h = g_cargo.size().y.max(g_deck.size().y);
    let (rect, _resp) = ui.allocate_exact_size(vec2(total_w, total_h), Sense::hover());

    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let cargo_w = g_cargo.size().x;
        let cargo_y = rect.center().y - g_cargo.size().y * 0.5;
        let deck_y = rect.center().y - g_deck.size().y * 0.5;
        p.galley(pos2(rect.left(), cargo_y), g_cargo, pal.text);
        p.galley(
            pos2(rect.left() + cargo_w + WORDMARK_GAP_PX, deck_y),
            g_deck,
            pal.accent,
        );
    }
}

/// Compact `32×32px` header vector icon button matching v1.14.1 `IconButton` (Sun/Moon/Pin/Compact/Expand).
#[allow(dead_code)]
pub fn header_icon_button(
    ui: &mut Ui,
    pal: &AppPalette,
    kind: IconKind,
    active: bool,
    tooltip: &str,
) -> Response {
    let enabled = ui.is_enabled();
    let (rect, mut response) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, enabled, active, tooltip));

    let hovered = response.hovered() && enabled;
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    if ui.is_rect_visible(rect) {
        let (bg, bd, fg) = if !enabled {
            (pal.bg2, pal.line, pal.dim)
        } else if active {
            (
                pal.panel2,
                if hovered { pal.line3 } else { pal.line2 },
                pal.text,
            )
        } else if hovered {
            (pal.panel2, pal.line2, pal.text)
        } else {
            (pal.bg2, pal.line, pal.muted)
        };

        let owned_p;
        let p = if enabled {
            ui.painter()
        } else {
            owned_p = unfaded_painter(ui);
            &owned_p
        };
        let draw_r = rect.shrink(0.5);
        p.rect(draw_r, Rounding::same(8.0), bg, stroke(1.0, bd));
        if response.has_focus() {
            p.rect_stroke(draw_r, Rounding::same(8.0), stroke(1.5, pal.accent));
        }
        draw_icon(p, rect.center(), 16.0, kind, fg, 1.6, active);
    }

    if !tooltip.is_empty() {
        response = response.on_hover_text(tooltip);
    }
    response
}

/// Full-width `38px` sidebar navigation item matching v1.14.1 `SideNavButton`.
/// Active uses calm `pal.sel` + `1px pal.line2` + `pal.accent` icon (no vertical left bar).
pub fn nav_button(
    ui: &mut Ui,
    pal: &AppPalette,
    kind: IconKind,
    label: &str,
    selected: bool,
    status_dot: Option<Color32>,
) -> Response {
    let enabled = ui.is_enabled();
    let width = ui.available_width().max(48.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 38.0), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, enabled, selected, label)
    });

    let hovered = response.hovered() && enabled;
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    if ui.is_rect_visible(rect) {
        let p = ui.painter_at(rect);
        let draw_r = rect.shrink(0.5);
        if selected {
            p.rect(draw_r, Rounding::same(8.0), pal.sel, stroke(1.0, pal.line2));
        } else if hovered {
            p.rect(draw_r, Rounding::same(8.0), pal.panel2, stroke(1.0, pal.line));
        }

        if response.has_focus() {
            p.rect_stroke(draw_r, Rounding::same(8.0), stroke(1.5, pal.accent));
        }

        let ico_col = if selected {
            pal.accent
        } else if hovered {
            pal.text
        } else {
            pal.muted
        };
        let txt_col = if selected || hovered {
            pal.text
        } else {
            pal.muted
        };

        let cy = rect.center().y;
        draw_icon(&p, pos2(rect.left() + 18.0, cy), 16.0, kind, ico_col, 1.5, false);

        let font = if selected {
            resolve_semibold(ui, 13.0)
        } else {
            resolve_medium(ui, 13.0)
        };
        let right_pad = if status_dot.is_some() { 22.0 } else { 10.0 };
        let text_left = rect.left() + 33.0;
        let text_right = (rect.right() - right_pad).max(text_left + 4.0);
        let text_clip = Rect::from_min_max(pos2(text_left, rect.top()), pos2(text_right, rect.bottom()));
        let tp = ui.painter_at(text_clip);
        let galley = tp.layout_no_wrap(label.to_owned(), font, txt_col);
        tp.galley(pos2(text_left, cy - galley.size().y * 0.5), galley, txt_col);

        if let Some(dot_col) = status_dot {
            // Exact v1.14.1 `QRectF(w - 15.0, iy - 3.2, 6.4, 6.4)` -> center at `right - 11.8`.
            p.circle_filled(pos2(rect.right() - 11.8, cy), 3.2, dot_col);
        }
    }

    response
}

/// Vector-icon push button matching v1.14.1 `VecButton` (`Primary`, `Stop`, `Secondary`, `Small`).
pub fn vec_button(
    ui: &mut Ui,
    pal: &AppPalette,
    style: BtnStyle,
    icon: Option<IconKind>,
    icon_right: bool,
    label: &str,
    min_size: Vec2,
) -> Response {
    let enabled = ui.is_enabled();
    let (font, pad_x, default_h) = match style {
        BtnStyle::Primary | BtnStyle::Stop => (resolve_semibold(ui, 14.0), 16.0, 36.0),
        BtnStyle::Secondary => (resolve_medium(ui, 13.0), 14.0, 34.0),
        BtnStyle::Small => (resolve_medium(ui, 12.0), 12.0, 30.0),
    };

    let fg = if !enabled {
        pal.dim
    } else if matches!(style, BtnStyle::Primary) {
        pal.acc_fg
    } else {
        pal.text
    };

    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, fg);
    let tw = galley.size().x;
    let ico_slot = 13.0;
    let gap = 7.0;
    let content_w = if icon.is_some() {
        if label.is_empty() {
            ico_slot
        } else {
            tw + gap + ico_slot
        }
    } else {
        tw
    };

    let target_h = if min_size.y > 0.0 {
        min_size.y
    } else {
        default_h
    };
    let desired = vec2(
        (content_w + pad_x * 2.0).max(min_size.x).ceil(),
        target_h.max(galley.size().y + 6.0).ceil(),
    );

    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));

    let hovered = response.hovered() && enabled;
    let pressed = response.is_pointer_button_down_on() && enabled;
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    if ui.is_rect_visible(rect) {
        let (bg, bd) = match style {
            BtnStyle::Primary => {
                if !enabled {
                    (pal.panel3, pal.line)
                } else if pressed {
                    (pal.acc_press, pal.acc_press)
                } else if hovered {
                    (pal.acc_hover, pal.acc_hover)
                } else {
                    (pal.accent, pal.accent)
                }
            }
            BtnStyle::Stop => {
                if !enabled {
                    (pal.bg2, pal.line)
                } else if hovered || pressed {
                    (pal.panel3, pal.line3)
                } else {
                    (pal.panel2, pal.line2)
                }
            }
            BtnStyle::Secondary => {
                if !enabled {
                    (pal.bg2, pal.line)
                } else if hovered || pressed {
                    (pal.panel2, pal.line3)
                } else {
                    (pal.panel, pal.line2)
                }
            }
            BtnStyle::Small => {
                if !enabled {
                    (pal.bg2, pal.line)
                } else if hovered || pressed {
                    (pal.panel3, pal.line3)
                } else {
                    (pal.panel2, pal.line2)
                }
            }
        };

        let border = if response.has_focus() {
            stroke(
                1.5,
                if matches!(style, BtnStyle::Primary) {
                    pal.text
                } else {
                    pal.accent
                },
            )
        } else {
            stroke(1.0, bd)
        };

        let owned_p;
        let p = if enabled {
            ui.painter()
        } else {
            owned_p = unfaded_painter(ui);
            &owned_p
        };
        p.rect(rect.shrink(0.5), Rounding::same(8.0), bg, border);

        let cy = rect.center().y;
        if let Some(kind) = icon {
            if label.is_empty() {
                draw_icon(p, rect.center(), 16.0, kind, fg, 1.8, false);
            } else {
                let tot = tw + gap + ico_slot;
                let x0 = rect.center().x - tot * 0.5;
                let (ix, tx) = if icon_right {
                    (x0 + tw + gap + ico_slot * 0.5, x0)
                } else {
                    (x0 + ico_slot * 0.5, x0 + ico_slot + gap)
                };
                draw_icon(p, pos2(ix, cy), 16.0, kind, fg, 1.8, false);
                p.galley(pos2(tx, cy - galley.size().y * 0.5), galley, fg);
            }
        } else {
            p.galley(
                pos2(rect.center().x - tw * 0.5, cy - galley.size().y * 0.5),
                galley,
                fg,
            );
        }
    }

    response
}

/// Primary amber CTA helper delegating to [`vec_button`] (`BtnStyle::Primary`).
#[allow(dead_code)]
pub fn primary_button(ui: &mut Ui, pal: &AppPalette, label: &str) -> Response {
    vec_button(ui, pal, BtnStyle::Primary, None, false, label, vec2(76.0, 34.0))
}

/// Neutral secondary button helper (`pal.accent` label when `active`, else `pal.text`).
#[allow(dead_code)]
pub fn secondary_button(ui: &mut Ui, pal: &AppPalette, label: &str, active: bool) -> Response {
    if !active {
        return vec_button(
            ui,
            pal,
            BtnStyle::Small,
            None,
            false,
            label,
            vec2(64.0, 32.0),
        );
    }

    let enabled = ui.is_enabled();
    let fg = if enabled { pal.accent } else { pal.dim };
    let font = resolve_semibold(ui, 13.0);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, fg);
    let desired = vec2(
        (galley.size().x + 24.0).max(64.0).ceil(),
        (galley.size().y + 12.0).max(32.0).ceil(),
    );
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, enabled, true, label));

    let hovered = response.hovered() && enabled;
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    if ui.is_rect_visible(rect) {
        let bg = if hovered || (response.is_pointer_button_down_on() && enabled) {
            pal.panel3
        } else {
            pal.panel2
        };
        let bd = if response.has_focus() {
            stroke(1.5, pal.accent)
        } else if hovered {
            stroke(1.0, pal.line3)
        } else {
            stroke(1.0, pal.line2)
        };
        let owned_p;
        let p = if enabled {
            ui.painter()
        } else {
            owned_p = unfaded_painter(ui);
            &owned_p
        };
        p.rect(rect.shrink(0.5), Rounding::same(8.0), bg, bd);
        p.galley(
            pos2(
                rect.center().x - galley.size().x * 0.5,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            fg,
        );
    }

    response
}

/// Transparent accent link button (`12px` semibold `pal.accent`, hover `pal.text`,
/// optional crisp vector `IconKind::ArrowR` with `5px` gap).
#[allow(dead_code)]
pub fn link_button(ui: &mut Ui, pal: &AppPalette, label: &str, with_arrow: bool) -> Response {
    let enabled = ui.is_enabled();
    let font = resolve_semibold(ui, 12.0);
    let probe = ui.painter().layout_no_wrap(label.to_owned(), font.clone(), pal.accent);
    let tw = probe.size().x;
    let th = probe.size().y;
    let ico_s = 12.0;
    let gap = 5.0;
    let total_w = if with_arrow { tw + gap + ico_s } else { tw };
    let total_h = (th + 4.0).max(20.0);

    let (rect, response) = ui.allocate_exact_size(vec2(total_w.ceil(), total_h.ceil()), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));

    let hovered = response.hovered() && enabled;
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    if ui.is_rect_visible(rect) {
        let fg = if !enabled {
            pal.dim
        } else if hovered {
            pal.text
        } else {
            pal.accent
        };
        let owned_p;
        let p = if enabled {
            ui.painter()
        } else {
            owned_p = unfaded_painter(ui);
            &owned_p
        };
        let galley = p.layout_no_wrap(label.to_owned(), font, fg);
        let cy = rect.center().y;
        p.galley(pos2(rect.left(), cy - galley.size().y * 0.5), galley, fg);
        if with_arrow {
            draw_icon(
                p,
                pos2(rect.left() + tw + gap + ico_s * 0.5, cy),
                ico_s,
                IconKind::ArrowR,
                fg,
                1.6,
                false,
            );
        }
        if response.has_focus() {
            p.rect_stroke(rect.expand(2.0), Rounding::same(4.0), stroke(1.0, pal.accent));
        }
    }

    response
}

/// Neutral status pill (`24px` tall, `r=6px`, strictly `pal.panel2` fill + `1px pal.line2` + `12px` semibold `fg`).
/// Never uses muddy tinted backgrounds (`DESIGN_SYSTEM.md` §1.9).
pub fn pill_badge(ui: &mut Ui, pal: &AppPalette, text: &str, fg: Color32) -> Response {
    let font = resolve_semibold(ui, 12.0);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, fg);
    let size = vec2((galley.size().x + 22.0).ceil(), 24.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect(
            rect.shrink(0.5),
            Rounding::same(6.0),
            pal.panel2,
            stroke(1.0, pal.line2),
        );
        p.galley(
            pos2(
                rect.center().x - galley.size().x * 0.5,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            fg,
        );
    }
    resp
}

/// Keycap badge (`24px` tall, `r=6px`, `pal.bg2` fill + `1px pal.line2` + `pal.accent` mono `12px` semibold).
pub fn kbd_badge(ui: &mut Ui, pal: &AppPalette, text: &str) {
    kbd_badge_h(ui, pal, text, 24.0);
}

/// Keycap badge with configurable height (`r=6px`, `pal.bg2` fill + `1px pal.line2` + `pal.accent` mono `12px` semibold).
pub fn kbd_badge_h(ui: &mut Ui, pal: &AppPalette, text: &str, height: f32) {
    let font = resolve_mono_semibold(ui, 12.0);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, pal.accent);
    let h = height.max(20.0);
    let size = vec2((galley.size().x + 18.0).max(26.0).ceil(), h);
    let (rect, _resp) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect(
            rect.shrink(0.5),
            Rounding::same(6.0),
            pal.bg2,
            stroke(1.0, pal.line2),
        );
        p.galley(
            pos2(
                rect.center().x - galley.size().x * 0.5,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            pal.accent,
        );
    }
}

/// Calm solid `8.0px` status dot centered inside `box_size × box_size` (no stroke, no glow).
pub fn status_dot(ui: &mut Ui, color: Color32, box_size: f32) {
    let side = box_size.max(8.0);
    let (rect, _resp) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().circle_filled(rect.center(), 4.0, color);
    }
}

/// Numbered step circle (`24×24`, `pal.bg2` fill, `1px pal.line2`, `pal.accent` `12px` semibold numeral).
pub fn step_badge(ui: &mut Ui, pal: &AppPalette, num: u8) {
    let (rect, _resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.circle(rect.center(), 11.5, pal.bg2, stroke(1.0, pal.line2));
        let font = resolve_semibold(ui, 12.0);
        let galley = p.layout_no_wrap(num.to_string(), font, pal.accent);
        p.galley(
            pos2(
                rect.center().x - galley.size().x * 0.5,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            pal.accent,
        );
    }
}

/// Exact v1.14.1 `40×22px` pill switch (`ToggleSwitch`, `r=11px`, `16×16` knob at `x=3` OFF / `x=21` ON).
pub fn toggle_switch(ui: &mut Ui, pal: &AppPalette, value: &mut bool) -> Response {
    let enabled = ui.is_enabled();
    let (rect, mut response) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::click());

    if response.clicked() && enabled {
        *value = !*value;
        response.mark_changed();
    }

    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, enabled, *value, ""));

    if response.hovered() && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    if ui.is_rect_visible(rect) {
        let how_on = ui.ctx().animate_bool_responsive(response.id, *value);
        let radius = 11.0;
        let (track_fill, track_border) = if *value {
            (pal.accent, pal.accent)
        } else {
            (pal.panel3, pal.line2)
        };

        let p = ui.painter();
        p.rect(
            rect.shrink(0.5),
            Rounding::same(radius),
            track_fill,
            stroke(1.0, track_border),
        );

        if response.has_focus() {
            p.rect_stroke(
                rect.expand(1.0),
                Rounding::same(radius + 1.0),
                stroke(1.5, with_alpha(pal.accent, 160)),
            );
        }

        // `d = 16` (`r = 8`): OFF center at `left + 3 + 8 = left + 11`, ON center at `left + 21 + 8 = left + 29`.
        let knob_x = egui::lerp((rect.left() + 11.0)..=(rect.left() + 29.0), how_on);
        let center = pos2(knob_x, rect.center().y);
        if *value {
            p.circle_filled(center, 8.0, pal.acc_fg);
        } else {
            p.circle(center, 7.6, pal.knob_off, stroke(0.8, pal.line2));
        }
    }

    response
}

/// Settings row with `13px` medium title + optional `12px` dim description on the left
/// and a top-aligned `toggle_switch` on the right. Returns `true` when toggled.
pub fn toggle_row(
    ui: &mut Ui,
    pal: &AppPalette,
    title: &str,
    desc: &str,
    value: &mut bool,
) -> bool {
    let mut changed = false;
    let avail_w = ui.available_width().max(80.0);
    let text_w = (avail_w - 40.0 - 14.0).max(40.0);

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        ui.allocate_ui_with_layout(
            vec2(text_w, 0.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(
                    Label::new(
                        RichText::new(title)
                            .font(resolve_medium(ui, 13.0))
                            .color(pal.text),
                    )
                    .wrap(),
                );
                if !desc.is_empty() {
                    ui.add(Label::new(RichText::new(desc).size(12.0).color(pal.dim)).wrap());
                }
            },
        );
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            if toggle_switch(ui, pal, value).changed() {
                changed = true;
            }
        });
    });

    changed
}

/// Compact 2×3 grid toggle cell (`13px` medium `pal.text` left + vertically centered `toggle_switch` right).
#[allow(dead_code)]
pub fn compact_toggle_cell(ui: &mut Ui, pal: &AppPalette, title: &str, value: &mut bool) -> bool {
    let mut changed = false;
    let avail_w = ui.available_width().max(80.0);
    let gap = 10.0;
    let text_w = (avail_w - 40.0 - gap).max(30.0);
    let font = resolve_medium(ui, 13.0);
    let galley = ui
        .painter()
        .layout(title.to_owned(), font, pal.text, text_w);
    let row_h = galley.size().y.max(22.0);

    // Allocate exact row height instead of `ui.horizontal` + zero-height child to eliminate vertical drop.
    ui.allocate_ui_with_layout(
        vec2(avail_w, row_h),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let (text_rect, text_resp) =
                ui.allocate_exact_size(vec2(text_w, row_h), Sense::hover());
            text_resp.widget_info(|| WidgetInfo::labeled(WidgetType::Label, ui.is_enabled(), title));
            if ui.is_rect_visible(text_rect) {
                let p = ui.painter_at(text_rect);
                p.galley(
                    pos2(
                        text_rect.left(),
                        text_rect.center().y - galley.size().y * 0.5,
                    ),
                    galley,
                    pal.text,
                );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if toggle_switch(ui, pal, value).changed() {
                    changed = true;
                }
            });
        },
    );

    changed
}

/// Exact v1.14.1 horizontal slider: `4px` groove `pal.panel3` (`r=2px`), filled amber left track,
/// and `18px` circular handle (`pal.panel` fill + `2px pal.accent` stroke, `pal.text` on hover/drag).
#[allow(dead_code)]
pub fn amber_slider(
    ui: &mut Ui,
    pal: &AppPalette,
    value: &mut u8,
    range: RangeInclusive<u8>,
) -> Response {
    let enabled = ui.is_enabled();
    let min_v = *range.start();
    let max_v = (*range.end()).max(min_v);
    let span = f32::from(max_v - min_v);

    let width = ui.available_width().max(80.0);
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, 22.0), Sense::click_and_drag());

    let handle_r = 9.0;
    let track_left = rect.left() + handle_r;
    let track_right = (rect.right() - handle_r).max(track_left + 1.0);
    let track_w = track_right - track_left;

    if enabled && (response.clicked() || response.dragged()) {
        if let Some(pos) = ui.ctx().pointer_interact_pos() {
            let t = ((pos.x - track_left) / track_w).clamp(0.0, 1.0);
            let next = (f32::from(min_v) + t * span)
                .round()
                .clamp(f32::from(min_v), f32::from(max_v)) as u8;
            if next != *value {
                *value = next;
                response.mark_changed();
            }
        }
    }

    if enabled && response.has_focus() {
        let delta: i16 = if ui.input(|i| i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::ArrowUp)) {
            1
        } else if ui.input(|i| i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::ArrowDown)) {
            -1
        } else {
            0
        };
        if delta != 0 {
            let next = (i16::from(*value) + delta).clamp(i16::from(min_v), i16::from(max_v)) as u8;
            if next != *value {
                *value = next;
                response.mark_changed();
            }
        }
    }

    response.widget_info(|| WidgetInfo::slider(enabled, f64::from(*value), ""));

    if enabled {
        if response.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
    }

    if ui.is_rect_visible(rect) {
        let clamped = (*value).clamp(min_v, max_v);
        let t = if span > 0.0 {
            ((f32::from(clamped) - f32::from(min_v)) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cy = rect.center().y;
        let handle_x = (track_left + t * track_w).clamp(track_left, track_right);

        let owned_p;
        let p = if enabled {
            ui.painter()
        } else {
            owned_p = unfaded_painter(ui);
            &owned_p
        };

        let groove = Rect::from_min_max(pos2(rect.left(), cy - 2.0), pos2(rect.right(), cy + 2.0));
        p.rect_filled(groove, Rounding::same(2.0), pal.panel3);

        let fill_col = if enabled { pal.accent } else { pal.line3 };
        if handle_x > rect.left() {
            let filled = Rect::from_min_max(pos2(rect.left(), cy - 2.0), pos2(handle_x, cy + 2.0));
            p.rect_filled(filled, Rounding::same(2.0), fill_col);
        }

        let handle_stroke = if !enabled {
            pal.line3
        } else if response.hovered() || response.dragged() {
            pal.text
        } else {
            pal.accent
        };
        // `radius = 8.0` with `2px` centered stroke spans `7..9px` -> exact `18px` outer diameter.
        p.circle(pos2(handle_x, cy), 8.0, pal.panel, stroke(2.0, handle_stroke));
    }

    response
}

/// Computes per-segment widths inside `inner_w`.
/// Keeps uniform equal-width segments whenever every label fits cleanly (`equal_w >= max_lbl_w + 4.0`);
/// otherwise distributes proportionally to measured label widths so longer labels do not clip.
fn compute_seg_widths(inner_w: f32, gap: f32, lbl_widths: &[f32], fill_width: bool) -> Vec<f32> {
    let count = lbl_widths.len();
    if count == 0 {
        return Vec::new();
    }
    let total_gap = gap * (count.saturating_sub(1) as f32);
    let usable = (inner_w - total_gap).max(count as f32 * 12.0);
    let equal_w = (usable / count as f32).max(12.0);
    let max_lbl_w = lbl_widths.iter().copied().fold(0.0_f32, f32::max);

    if fill_width && equal_w < max_lbl_w + 4.0 {
        let weights: Vec<f32> = lbl_widths.iter().map(|w| w.max(8.0) + 6.0).collect();
        let weight_sum: f32 = weights.iter().sum::<f32>().max(1.0);
        let mut widths = Vec::with_capacity(count);
        let mut used = 0.0_f32;
        for (idx, w) in weights.iter().enumerate() {
            let sw = if idx + 1 == count {
                (usable - used).max(12.0)
            } else {
                ((usable * (*w / weight_sum)).floor()).max(12.0)
            };
            used += sw;
            widths.push(sw);
        }
        widths
    } else {
        vec![equal_w; count]
    }
}

/// Concentric segmented control matching v1.14.1 `#langWrap`/`#langBtn`
/// (`pal.bg2` + `1px pal.line`, `r=8px`, `2px` inner pad, `2px` gap; active `pal.panel2` + `1px pal.line2` `r=6px`).
/// Returns `true` if `current` changed.
pub fn seg_control(
    ui: &mut Ui,
    pal: &AppPalette,
    options: &[(&str, &str)],
    current: &mut String,
    height: f32,
    fill_width: bool,
) -> bool {
    if options.is_empty() {
        return false;
    }

    let font_active = resolve_semibold(ui, 12.0);
    let font_idle = FontId::new(12.0, FontFamily::Proportional);

    let lbl_widths: Vec<f32> = options
        .iter()
        .map(|(_, lbl)| {
            ui.painter()
                .layout_no_wrap((*lbl).to_owned(), font_active.clone(), pal.text)
                .size()
                .x
        })
        .collect();
    let max_lbl_w = lbl_widths.iter().copied().fold(16.0_f32, f32::max);

    // `pad = 3.0` gives exact 2px inner margin inside the 1px outer border stroke.
    let pad = 3.0;
    let gap = 2.0;
    let count = options.len() as f32;
    let total_gap = gap * (count - 1.0);
    let min_seg_w = (max_lbl_w + 16.0).max(32.0);
    let natural_w = (min_seg_w * count + total_gap + pad * 2.0).ceil();

    let min_outer_w = count * 24.0 + total_gap + pad * 2.0;
    let avail_w = ui.available_width();
    let total_w = if fill_width {
        let base = if avail_w.is_finite() {
            avail_w
        } else {
            natural_w
        };
        base.max(min_outer_w)
    } else if avail_w.is_finite() && avail_w > 0.0 {
        natural_w.min(avail_w)
    } else {
        natural_w
    };
    let total_h = height.max(24.0);

    let (outer_rect, outer_resp) = ui.allocate_exact_size(vec2(total_w, total_h), Sense::hover());
    let base_id = outer_resp.id;

    if ui.is_rect_visible(outer_rect) {
        ui.painter().rect(
            outer_rect.shrink(0.5),
            Rounding::same(8.0),
            pal.bg2,
            stroke(1.0, pal.line),
        );
    }

    let inner = outer_rect.shrink(pad);
    let seg_widths = compute_seg_widths(inner.width(), gap, &lbl_widths, fill_width);
    let mut cur_x = inner.left();
    let mut changed = false;

    for (idx, ((val, lbl), &seg_w)) in options.iter().zip(seg_widths.iter()).enumerate() {
        let seg_rect = Rect::from_min_size(pos2(cur_x, inner.top()), vec2(seg_w, inner.height()));
        cur_x += seg_w + gap;
        let resp = ui.interact(seg_rect, base_id.with(idx), Sense::click());
        let is_selected = current.as_str() == *val;

        resp.widget_info(|| {
            WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), is_selected, *lbl)
        });

        if resp.hovered() && ui.is_enabled() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }

        if resp.clicked() && ui.is_enabled() && !is_selected {
            *current = (*val).to_owned();
            changed = true;
        }

        if ui.is_rect_visible(seg_rect) {
            let p = ui.painter_at(seg_rect);
            let now_selected = current.as_str() == *val;
            if now_selected {
                p.rect(
                    seg_rect.shrink(0.5),
                    Rounding::same(6.0),
                    pal.panel2,
                    stroke(1.0, pal.line2),
                );
            }
            if resp.has_focus() {
                p.rect_stroke(seg_rect.shrink(0.5), Rounding::same(6.0), stroke(1.5, pal.accent));
            }
            let fg = if now_selected || resp.hovered() {
                pal.text
            } else {
                pal.dim
            };
            let font = if now_selected {
                font_active.clone()
            } else {
                font_idle.clone()
            };
            let galley = p.layout_no_wrap((*lbl).to_owned(), font, fg);
            p.galley(
                pos2(
                    seg_rect.center().x - galley.size().x * 0.5,
                    seg_rect.center().y - galley.size().y * 0.5,
                ),
                galley,
                fg,
            );
        }
    }

    changed
}

/// Custom-styled dropdown matching v1.14.1 `StyledComboBox` (`34px` tall `bg2` + `1px line` `r=8px`
/// with crisp vector `IconKind::ChevronD` and `pal.panel` popup highlighted with `pal.sel`).
#[allow(dead_code)]
pub fn styled_combo<T: PartialEq + Clone>(
    ui: &mut Ui,
    pal: &AppPalette,
    id: &str,
    selected_label: &str,
    width: f32,
    items: &[(T, String)],
    current: &mut T,
) -> bool {
    let enabled = ui.is_enabled();
    let btn_w = if width > 0.0 {
        width
    } else {
        ui.available_width().max(120.0)
    };
    let (rect, response) = ui.allocate_exact_size(vec2(btn_w, 34.0), Sense::click());
    let popup_id = ui.make_persistent_id(id);

    if response.clicked() && enabled {
        ui.memory_mut(|m| m.toggle_popup(popup_id));
    }

    let is_open = ui.memory(|m| m.is_popup_open(popup_id));
    let hovered = response.hovered() && enabled;
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let display_text = if !selected_label.is_empty() {
        selected_label
    } else {
        items
            .iter()
            .find(|(v, _)| v == current)
            .map(|(_, l)| l.as_str())
            .unwrap_or("")
    };

    response.widget_info(|| WidgetInfo::labeled(WidgetType::ComboBox, enabled, display_text));

    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let bd = if is_open || hovered || response.has_focus() {
            pal.line2
        } else {
            pal.line
        };
        p.rect(
            rect.shrink(0.5),
            Rounding::same(8.0),
            pal.bg2,
            stroke(1.0, bd),
        );

        let text_left = rect.left() + 10.0;
        let text_right = (rect.right() - 28.0).max(text_left + 8.0);
        let text_clip = Rect::from_min_max(pos2(text_left, rect.top()), pos2(text_right, rect.bottom()));
        let tp = ui.painter_at(text_clip);
        let txt_col = if enabled { pal.text } else { pal.dim };
        let galley = tp.layout_no_wrap(
            display_text.to_owned(),
            FontId::new(12.0, FontFamily::Proportional),
            txt_col,
        );
        tp.galley(
            pos2(text_left, rect.center().y - galley.size().y * 0.5),
            galley,
            txt_col,
        );

        let chev_col = if !enabled {
            pal.dim
        } else if hovered || is_open {
            pal.text
        } else {
            pal.muted
        };
        draw_icon(
            p,
            pos2(rect.right() - 14.0, rect.center().y + 0.5),
            16.0,
            IconKind::ChevronD,
            chev_col,
            1.6,
            false,
        );
    }

    let mut changed = false;
    if enabled && is_open {
        ui.scope(|ui| {
            // `Frame::popup` reads `window_fill`, `window_stroke`, `menu_rounding`, and `menu_margin`.
            let st = ui.style_mut();
            st.visuals.window_fill = pal.panel;
            st.visuals.window_stroke = stroke(1.0, pal.line2);
            st.visuals.menu_rounding = Rounding::same(8.0);
            st.spacing.menu_margin = Margin::same(4.0);

            egui::popup::popup_below_widget(
                ui,
                popup_id,
                &response,
                egui::popup::PopupCloseBehavior::CloseOnClickOutside,
                |ui| {
                    ui.set_min_width((rect.width() - 8.0).max(96.0));
                    ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for (val, lbl) in items {
                            let item_w = ui.available_width().max(88.0);
                            let (item_rect, item_resp) =
                                ui.allocate_exact_size(vec2(item_w, 28.0), Sense::click());
                            let is_sel = val == current;

                            if item_resp.hovered() {
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                            }

                            if ui.is_rect_visible(item_rect) {
                                let ip = ui.painter_at(item_rect);
                                if is_sel || item_resp.hovered() {
                                    ip.rect_filled(item_rect, Rounding::same(6.0), pal.sel);
                                }
                                let font = if is_sel {
                                    resolve_semibold(ui, 12.0)
                                } else {
                                    FontId::new(12.0, FontFamily::Proportional)
                                };
                                let g = ip.layout_no_wrap(lbl.clone(), font, pal.text);
                                ip.galley(
                                    pos2(
                                        item_rect.left() + 8.0,
                                        item_rect.center().y - g.size().y * 0.5,
                                    ),
                                    g,
                                    pal.text,
                                );
                            }

                            if item_resp.clicked() {
                                if !is_sel {
                                    *current = val.clone();
                                    changed = true;
                                }
                                ui.memory_mut(|m| m.close_popup());
                            }
                        }
                    });
                },
            );
        });
    }

    changed
}

/// Calm progressive-disclosure collapsible card matching v1.14.1 `CollapsibleSection`.
/// Collapsed by default; expansion state persists in `ui.ctx().memory`.
#[allow(dead_code)]
pub fn collapsible_card(
    ui: &mut Ui,
    pal: &AppPalette,
    id_salt: &str,
    title: &str,
    subtitle: &str,
    body: impl FnOnce(&mut Ui),
) {
    let mem_id = ui.make_persistent_id(id_salt);
    let mut expanded = ui.memory(|m| m.data.get_temp::<bool>(mem_id).unwrap_or(false));

    Frame::none()
        .fill(pal.panel)
        .stroke(stroke(1.0, pal.line))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::symmetric(12.0, 10.0))
        .show(ui, |ui| {
            let avail_w = ui.available_width().max(80.0);
            ui.set_min_width(avail_w);

            let bg_idx = ui.painter().add(Shape::Noop);
            let hdr_resp = Frame::none()
                .inner_margin(Margin::symmetric(6.0, 4.0))
                .show(ui, |ui| {
                    let inner_w = (avail_w - 12.0).max(48.0);
                    let text_w = (inner_w - 18.0 - 10.0).max(20.0);
                    // `horizontal_top` eliminates the `+12px` top void caused by centering a 0-height child.
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let text_resp = ui.allocate_ui_with_layout(
                            vec2(text_w, 0.0),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.add(
                                    Label::new(
                                        RichText::new(title)
                                            .font(resolve_medium(ui, 13.0))
                                            .color(pal.text),
                                    )
                                    .wrap()
                                    .selectable(false),
                                );
                                if !subtitle.is_empty() {
                                    ui.add(
                                        Label::new(
                                            RichText::new(subtitle).size(12.0).color(pal.dim),
                                        )
                                        .wrap()
                                        .selectable(false),
                                    );
                                }
                            },
                        );
                        let text_h = text_resp.response.rect.height().max(18.0);
                        let text_cy = text_resp.response.rect.center().y;
                        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                            let (chev_rect, _) =
                                ui.allocate_exact_size(vec2(18.0, text_h), Sense::hover());
                            if ui.is_rect_visible(chev_rect) {
                                let kind = if expanded {
                                    IconKind::ChevronD
                                } else {
                                    IconKind::ChevronR
                                };
                                draw_icon(
                                    ui.painter(),
                                    pos2(chev_rect.center().x, text_cy),
                                    16.0,
                                    kind,
                                    pal.muted,
                                    1.6,
                                    false,
                                );
                            }
                        });
                    });
                })
                .response;

            let head_rect = hdr_resp.rect;
            let click_resp = ui.interact(head_rect, mem_id.with("head"), Sense::click());
            click_resp.widget_info(|| {
                WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), expanded, title)
            });

            if click_resp.hovered() && ui.is_enabled() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                ui.painter().set(
                    bg_idx,
                    Shape::rect_filled(head_rect, Rounding::same(8.0), pal.sel),
                );
            }
            if click_resp.clicked() && ui.is_enabled() {
                expanded = !expanded;
                ui.memory_mut(|m| m.data.insert_temp(mem_id, expanded));
            }

            if expanded {
                Frame::none()
                    .inner_margin(Margin {
                        left: 6.0,
                        right: 6.0,
                        top: 10.0,
                        bottom: 4.0,
                    })
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 10.0;
                        h_divider(ui, pal);
                        ui.add_space(2.0);
                        body(ui);
                    });
            }
        });
}

/// Computes the exact v1.14.1 mini-HUD card rectangle inside the `134px` overlay preview canvas.
fn compute_preview_card_rect(canvas: Rect, ovl_zone: &str, ovl_zen: bool) -> Rect {
    let w = canvas.width();
    let h = canvas.height();
    let pad = 12.0;
    let cw: f32 = if ovl_zen { 136.0 } else { 108.0 };
    let cw = cw.min((w - pad * 2.0).max(40.0));
    let ch: f32 = if ovl_zen { 22.0 } else { 56.0 };
    let ch = ch.min((h - pad * 2.0).max(18.0));

    let (ox, oy) = match ovl_zone {
        "top_left" => (pad, pad),
        "mid_left" => (pad, h * 0.36),
        "bot_right" => (w - cw - pad, h - ch - pad),
        "uw_left" => (pad, (h - ch) * 0.5),
        "uw_right" => (w - cw - pad, (h - ch) * 0.5),
        "custom" => ((w - cw) * 0.5, 26.0),
        _ => (
            w - cw - pad,
            if ovl_zen { (h - ch) * 0.5 } else { 54.0 },
        ),
    };

    let clamped_x = ox.clamp(4.0, (w - cw - 4.0).max(4.0));
    let clamped_y = oy.clamp(4.0, (h - ch - 4.0).max(4.0));
    Rect::from_min_size(
        pos2(canvas.left() + clamped_x, canvas.top() + clamped_y),
        vec2(cw, ch),
    )
}

fn draw_dashed_rounded_rect(p: &Painter, r: Rect, radius: f32, s: Stroke, dash: f32, gap: f32) {
    let rad = radius.min(r.width() * 0.5).min(r.height() * 0.5).max(0.0);
    let mut pts = Vec::with_capacity(17);
    let corners = [
        (pos2(r.right() - rad, r.top() + rad), -std::f32::consts::FRAC_PI_2, 0.0),
        (pos2(r.right() - rad, r.bottom() - rad), 0.0, std::f32::consts::FRAC_PI_2),
        (pos2(r.left() + rad, r.bottom() - rad), std::f32::consts::FRAC_PI_2, std::f32::consts::PI),
        (pos2(r.left() + rad, r.top() + rad), std::f32::consts::PI, std::f32::consts::PI * 1.5),
    ];
    for (center, a0, a1) in corners {
        for step in 0..=3 {
            let a = a0 + (a1 - a0) * (step as f32 / 3.0);
            let (sin, cos) = a.sin_cos();
            pts.push(pos2(center.x + cos * rad, center.y + sin * rad));
        }
    }
    if let Some(&first) = pts.first() {
        pts.push(first);
    }
    let mut shapes = Vec::new();
    Shape::dashed_line_many(&pts, s, dash, gap, &mut shapes);
    p.extend(shapes);
}

/// Exact v1.14.1 `134px` live overlay preview (`OverlayPreviewWidget`): dark `#0a0c10` cockpit
/// canvas, horizon + reticle, 5 dashed Star Citizen 5.0 HUD safe zones, 7-zone positioned mini HUD
/// card, and neutral centered off-pill when disabled.
#[allow(clippy::too_many_arguments)]
pub fn overlay_preview_widget(
    ui: &mut Ui,
    pal: &AppPalette,
    ovl_on: bool,
    ovl_locked: bool,
    ovl_zone: &str,
    ovl_theme: &str,
    ovl_opacity: u8,
    ovl_zen: bool,
    off_label: &str,
    free_move_label: &str,
    zen_label: &str,
) {
    let w = ui.available_width().max(200.0);
    let h = 134.0;
    let (rect, _resp) = ui.allocate_exact_size(vec2(w, h), Sense::hover());

    if !ui.is_rect_visible(rect) {
        return;
    }

    let p = ui.painter_at(rect);

    // Always dark space cockpit backdrop even when the host app uses ROG White light theme.
    let cockpit_bg = Color32::from_rgb(0x0a, 0x0c, 0x10);
    p.rect(
        rect.shrink(0.5),
        Rounding::same(8.0),
        cockpit_bg,
        stroke(1.0, pal.line2),
    );

    // Pre-composite in straight sRGB to match Qt QPainter opacity without linear-RGB washout.
    let hor_stroke = stroke(1.0, srgb_blend(Color32::WHITE, cockpit_bg, 16));
    let hor_y = rect.top() + h * 0.52;
    p.line_segment(
        [pos2(rect.left() + 16.0, hor_y), pos2(rect.right() - 16.0, hor_y)],
        hor_stroke,
    );
    p.circle_stroke(pos2(rect.left() + w * 0.5, hor_y), 16.0, hor_stroke);

    // Five dashed Star Citizen 5.0 HUD safe zones.
    let dash_stroke = stroke(1.0, srgb_blend(Color32::WHITE, cockpit_bg, 24));
    let lbl_col = srgb_blend(Color32::from_rgb(180, 190, 205), cockpit_bg, 78);
    let tiny_font = FontId::new(8.0, FontFamily::Proportional);

    let zones: [(Rect, &str); 5] = [
        (
            Rect::from_min_size(pos2(rect.left() + 12.0, rect.top() + 8.0), vec2(56.0, 38.0)),
            "FPS MAP",
        ),
        (
            Rect::from_min_size(pos2(rect.right() - 92.0, rect.top() + 8.0), vec2(80.0, 38.0)),
            "MISSIONS",
        ),
        (
            Rect::from_min_size(pos2(rect.right() - 76.0, rect.bottom() - 30.0), vec2(64.0, 22.0)),
            "KEYS",
        ),
        (
            Rect::from_min_size(pos2(rect.left() + 12.0, rect.bottom() - 34.0), vec2(78.0, 24.0)),
            "CHAT",
        ),
        (
            Rect::from_min_size(pos2(rect.left() + w * 0.35, rect.bottom() - 20.0), vec2(w * 0.30, 10.0)),
            "",
        ),
    ];

    for (zr, lbl) in zones {
        draw_dashed_rounded_rect(&p, zr, 4.0, dash_stroke, 4.0, 3.0);
        if !lbl.is_empty() {
            p.text(zr.center(), Align2::CENTER_CENTER, lbl, tiny_font.clone(), lbl_col);
        }
    }

    // Mini HUD card styled from overlay theme (`PALETTE[ovl_theme]`).
    let is_ovl_light = ovl_theme.trim().eq_ignore_ascii_case("light");
    let (card_bg, card_line, card_line2, card_text, card_muted, card_dim) = if is_ovl_light {
        (
            Color32::from_rgb(0xff, 0xff, 0xff),
            Color32::from_rgb(0xd4, 0xdc, 0xe7),
            Color32::from_rgb(0xb8, 0xc4, 0xd4),
            Color32::from_rgb(0x0d, 0x11, 0x17),
            Color32::from_rgb(0x47, 0x55, 0x69),
            Color32::from_rgb(0x55, 0x64, 0x79),
        )
    } else {
        (
            Color32::from_rgb(0x11, 0x12, 0x15),
            Color32::from_rgb(0x20, 0x20, 0x24),
            Color32::from_rgb(0x2e, 0x2e, 0x34),
            Color32::from_rgb(0xf3, 0xf3, 0xf4),
            Color32::from_rgb(0xb2, 0xb2, 0xba),
            Color32::from_rgb(0x86, 0x86, 0x8f),
        )
    };

    let opacity = ovl_opacity.clamp(30, 98);
    let alpha_mul = (f32::from(opacity) / 100.0) * if ovl_on { 1.0 } else { 0.42 };
    let a = (255.0 * alpha_mul).round().clamp(0.0, 255.0) as u8;

    // Opaque sRGB-composited card occludes underlying safe-zone labels (e.g. KEYS) while matching Qt opacity.
    let comp_card_bg = srgb_blend(card_bg, cockpit_bg, a);
    let comp_card_bd = srgb_blend(card_line2, cockpit_bg, a);
    let comp_card_line = srgb_blend(card_line, comp_card_bg, a);
    let comp_card_text = srgb_blend(card_text, comp_card_bg, a);
    let comp_card_muted = srgb_blend(card_muted, comp_card_bg, a);
    let comp_card_dim = srgb_blend(card_dim, comp_card_bg, a);

    let card_r = compute_preview_card_rect(rect, ovl_zone, ovl_zen);
    let card_p = p.with_clip_rect(card_r);
    p.rect(
        card_r,
        Rounding::same(6.0),
        comp_card_bg,
        stroke(1.2, comp_card_bd),
    );

    let f_head = resolve_semibold(ui, 9.0);
    let f_sub = FontId::new(8.0, FontFamily::Proportional);

    if ovl_zen {
        let lbl = if zen_label.trim().is_empty() {
            "Zen HUD · 1 line"
        } else {
            zen_label
        };
        card_p.text(
            card_r.center(),
            Align2::CENTER_CENTER,
            lbl,
            f_head,
            comp_card_text,
        );
    } else {
        let ox = card_r.left();
        let oy = card_r.top();
        let cw = card_r.width();
        card_p.text(
            pos2(ox + 8.0, oy + 13.5),
            Align2::LEFT_CENTER,
            "Cargo Deck",
            f_head,
            comp_card_text,
        );
        card_p.line_segment(
            [pos2(ox + 8.0, oy + 22.0), pos2(ox + cw - 8.0, oy + 22.0)],
            stroke(1.0, comp_card_line),
        );
        card_p.text(
            pos2(ox + 8.0, oy + 32.5),
            Align2::LEFT_CENTER,
            "388 px · Live HUD",
            f_sub.clone(),
            comp_card_muted,
        );
        let lock_txt = if ovl_locked {
            "Smart Lock"
        } else if free_move_label.trim().is_empty() {
            "Free Move"
        } else {
            free_move_label
        };
        card_p.text(
            pos2(ox + 8.0, oy + 47.5),
            Align2::LEFT_CENTER,
            lock_txt,
            f_sub,
            comp_card_dim,
        );
    }

    if !ovl_on {
        let lbl = if off_label.trim().is_empty() {
            "Overlay Off"
        } else {
            off_label
        };
        let f_pill = resolve_semibold(ui, 11.0);
        let pill_fg = Color32::from_rgb(0xb2, 0xb2, 0xba);
        let galley = p.layout_no_wrap(lbl.to_owned(), f_pill, pill_fg);
        let pill_w = (galley.size().x + 24.0).clamp(170.0, (w - 24.0).max(170.0));
        let pill_r = Rect::from_center_size(rect.center(), vec2(pill_w, 24.0));
        p.rect(
            pill_r,
            Rounding::same(6.0),
            Color32::from_rgba_unmultiplied(16, 16, 18, 224),
            stroke(1.0, Color32::from_rgb(0x2e, 0x2e, 0x34)),
        );
        p.galley(
            pos2(
                pill_r.center().x - galley.size().x * 0.5,
                pill_r.center().y - galley.size().y * 0.5,
            ),
            galley,
            pill_fg,
        );
    }
}

fn cached_qr_modules(url: &str) -> Option<(usize, Vec<bool>)> {
    if url.is_empty() {
        return None;
    }
    let cell = QR_CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = match cell.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some((ref cached_url, ref cached_mat)) = *guard {
        if cached_url == url {
            return cached_mat.clone();
        }
    }
    let generated = cd_core::deck::generate_qr_modules(url);
    *guard = Some((url.to_owned(), generated.clone()));
    generated
}

/// Renders the CargoDeck Mobile Deck QR card (`234×234` centered white card with `10px` padding
/// and crisp integer-scaled `212×212` `#0a0b0d` ISO-18004 modules) or the `minHeight=232px`
/// neutral idle placeholder when `url` is `None`.
pub fn qr_code_widget(ui: &mut Ui, pal: &AppPalette, url: Option<&str>, idle_text: &str) {
    let encoded = url.and_then(cached_qr_modules).filter(|(w, m)| *w > 0 && m.len() == w * w);

    let Some((width, modules)) = encoded else {
        let avail_w = ui.available_width().max(120.0);
        let font = FontId::new(12.0, FontFamily::Proportional);
        let wrap_w = (avail_w - 48.0).max(60.0);
        let mut job = egui::text::LayoutJob::single_section(
            idle_text.to_owned(),
            egui::text::TextFormat::simple(font, pal.dim),
        );
        job.halign = Align::Center;
        job.wrap.max_width = wrap_w;
        let galley = ui.fonts(|f| f.layout_job(job));
        let h = (galley.size().y + 48.0).max(232.0);
        let (rect, _resp) = ui.allocate_exact_size(vec2(avail_w, h), Sense::hover());
        if ui.is_rect_visible(rect) {
            let p = ui.painter();
            p.rect(
                rect.shrink(0.5),
                Rounding::same(10.0),
                pal.bg2,
                stroke(1.0, pal.line),
            );
            p.galley(
                pos2(rect.center().x, rect.center().y - galley.size().y * 0.5),
                galley,
                pal.dim,
            );
        }
        return;
    };

    const CARD_SIDE: f32 = 234.0;
    const QR_INNER: f32 = 212.0;
    const QUIET_MODULES: usize = 4;

    let row_w = ui.available_width().max(CARD_SIDE);
    let (row_rect, _resp) = ui.allocate_exact_size(vec2(row_w, CARD_SIDE), Sense::hover());
    if !ui.is_rect_visible(row_rect) {
        return;
    }

    let card_rect = Rect::from_center_size(row_rect.center(), vec2(CARD_SIDE, CARD_SIDE));
    let p = ui.painter();
    p.rect(
        card_rect.shrink(0.5),
        Rounding::same(10.0),
        Color32::WHITE,
        stroke(1.0, pal.line2),
    );

    let tot = width + QUIET_MODULES * 2;
    // Integer module size avoids subpixel anti-aliasing seams between adjacent dark QR modules.
    let mod_px = (QR_INNER / tot as f32).floor().max(1.0);
    let grid_px = mod_px * tot as f32;
    let ox = card_rect.center().x - grid_px * 0.5;
    let oy = card_rect.center().y - grid_px * 0.5;
    let dark_col = Color32::from_rgb(0x0a, 0x0b, 0x0d);

    for r in 0..width {
        let y0 = oy + (r + QUIET_MODULES) as f32 * mod_px;
        let y1 = y0 + mod_px;
        let row_off = r * width;
        for c in 0..width {
            if modules[row_off + c] {
                let x0 = ox + (c + QUIET_MODULES) as f32 * mod_px;
                let x1 = x0 + mod_px;
                p.rect_filled(
                    Rect::from_min_max(pos2(x0, y0), pos2(x1, y1)),
                    Rounding::ZERO,
                    dark_col,
                );
            }
        }
    }
}

/// Decodes the embedded CargoDeck PNG icon into unmultiplied RGBA `egui::IconData`.
pub fn decode_app_icon() -> Option<IconData> {
    let rgba_img = image::load_from_memory(APP_ICON_PNG).ok()?.into_rgba8();
    let (width, height) = rgba_img.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    Some(IconData {
        rgba: rgba_img.into_raw(),
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_neutral_gray_or_slate(c: Color32) -> bool {
        let max_c = c.r().max(c.g()).max(c.b()) as i16;
        let min_c = c.r().min(c.g()).min(c.b()) as i16;
        // Neutral obsidian / cool slate surfaces never carry heavy chroma saturation.
        (max_c - min_c) <= 36
    }

    #[test]
    fn palette_hex_values_match_v1_14_1_locked_tokens() {
        let d = AppPalette::dark();
        assert!(d.dark);
        assert_eq!(d.bg, Color32::from_rgb(0x07, 0x07, 0x08));
        assert_eq!(d.bg2, Color32::from_rgb(0x0c, 0x0c, 0x0d));
        assert_eq!(d.bg_in, d.bg2);
        assert_eq!(d.panel, Color32::from_rgb(0x10, 0x10, 0x12));
        assert_eq!(d.panel2, Color32::from_rgb(0x16, 0x16, 0x19));
        assert_eq!(d.panel3, Color32::from_rgb(0x1e, 0x1e, 0x22));
        assert_eq!(d.sel, Color32::from_rgb(0x16, 0x16, 0x19));
        assert_eq!(d.line, Color32::from_rgb(0x20, 0x20, 0x24));
        assert_eq!(d.line2, Color32::from_rgb(0x2e, 0x2e, 0x34));
        assert_eq!(d.line3, Color32::from_rgb(0x3f, 0x3f, 0x47));
        assert_eq!(d.line_hover, d.line3);
        assert_eq!(d.text, Color32::from_rgb(0xf3, 0xf3, 0xf4));
        assert_eq!(d.muted, Color32::from_rgb(0xb2, 0xb2, 0xba));
        assert_eq!(d.dim, Color32::from_rgb(0x86, 0x86, 0x8f));
        assert_eq!(d.accent, Color32::from_rgb(0xe2, 0xa8, 0x4b));
        assert_eq!(d.acc_hover, Color32::from_rgb(0xc5, 0x89, 0x2b));
        assert_eq!(d.acc_press, Color32::from_rgb(0xb2, 0x78, 0x20));
        assert_eq!(d.acc_fg, Color32::from_rgb(0x07, 0x07, 0x08));
        assert_eq!(d.good, Color32::from_rgb(0x38, 0xc9, 0x7a));
        assert_eq!(d.warn, Color32::from_rgb(0xfb, 0xbf, 0x24));
        assert_eq!(d.bad, Color32::from_rgb(0xe0, 0x5a, 0x5a));
        assert_eq!(d.info, Color32::from_rgb(0x84, 0xb6, 0xcc));
        assert_eq!(d.pyro, Color32::from_rgb(0xd9, 0x87, 0x57));
        assert_eq!(d.nyx, Color32::from_rgb(0x9d, 0xa4, 0xc4));
        assert_eq!(d.knob_off, Color32::from_rgb(0xf3, 0xf3, 0xf4));

        let l = AppPalette::light();
        assert!(!l.dark);
        assert_eq!(l.bg, Color32::from_rgb(0xf2, 0xf5, 0xf9));
        assert_eq!(l.bg2, Color32::from_rgb(0xe9, 0xee, 0xf5));
        assert_eq!(l.bg_in, l.bg2);
        assert_eq!(l.panel, Color32::from_rgb(0xff, 0xff, 0xff));
        assert_eq!(l.panel2, Color32::from_rgb(0xe4, 0xea, 0xf2));
        assert_eq!(l.panel3, Color32::from_rgb(0xd8, 0xe0, 0xec));
        assert_eq!(l.sel, Color32::from_rgb(0xee, 0xf3, 0xfb));
        assert_eq!(l.line, Color32::from_rgb(0xd4, 0xdc, 0xe7));
        assert_eq!(l.line2, Color32::from_rgb(0xb8, 0xc4, 0xd4));
        assert_eq!(l.line3, Color32::from_rgb(0x94, 0xa3, 0xb8));
        assert_eq!(l.line_hover, l.line3);
        assert_eq!(l.text, Color32::from_rgb(0x0d, 0x11, 0x17));
        assert_eq!(l.muted, Color32::from_rgb(0x47, 0x55, 0x69));
        assert_eq!(l.dim, Color32::from_rgb(0x55, 0x64, 0x79));
        assert_eq!(l.accent, Color32::from_rgb(0x9a, 0x5a, 0x06));
        assert_eq!(l.acc_hover, Color32::from_rgb(0x7c, 0x47, 0x04));
        assert_eq!(l.acc_press, Color32::from_rgb(0x68, 0x3b, 0x03));
        assert_eq!(l.acc_fg, Color32::from_rgb(0xff, 0xff, 0xff));
        assert_eq!(l.good, Color32::from_rgb(0x0c, 0x75, 0x40));
        assert_eq!(l.warn, Color32::from_rgb(0x9a, 0x4a, 0x08));
        assert_eq!(l.bad, Color32::from_rgb(0xc2, 0x30, 0x30));
        assert_eq!(l.info, Color32::from_rgb(0x25, 0x5d, 0x78));
        assert_eq!(l.pyro, Color32::from_rgb(0xad, 0x4e, 0x20));
        assert_eq!(l.nyx, Color32::from_rgb(0x49, 0x52, 0x75));
        assert_eq!(l.knob_off, Color32::from_rgb(0xff, 0xff, 0xff));
    }

    #[test]
    fn frames_and_neutral_surface_invariants_match_spec() {
        assert_eq!(AppPalette::for_theme("dark"), AppPalette::dark());
        assert_eq!(AppPalette::for_theme("light"), AppPalette::light());
        assert_eq!(AppPalette::for_theme(" LIGHT "), AppPalette::light());
        assert_eq!(AppPalette::for_theme(""), AppPalette::dark());
        assert_eq!(AppPalette::for_theme("invalid"), AppPalette::dark());

        // Banned muddy tinted pill fills from DESIGN_SYSTEM §1.9 must never be used as surfaces.
        let banned_tints = [
            Color32::from_rgb(0x21, 0x1b, 0x0e),
            Color32::from_rgb(0x1f, 0x19, 0x10),
            Color32::from_rgb(0x10, 0x21, 0x18),
            Color32::from_rgb(0x24, 0x13, 0x15),
        ];

        for pal in [AppPalette::dark(), AppPalette::light()] {
            for surface in [
                pal.bg, pal.bg2, pal.panel, pal.panel2, pal.panel3, pal.sel, pal.line, pal.line2,
                pal.line3,
            ] {
                assert!(is_neutral_gray_or_slate(surface));
                for banned in banned_tints {
                    assert_ne!(surface, banned);
                }
            }

            let card = card_frame(&pal);
            assert_eq!(card.fill, pal.panel);
            assert_eq!(card.stroke, stroke(1.0, pal.line));
            assert_eq!(card.rounding, Rounding::same(12.0));
            assert_eq!(card.inner_margin, Margin::symmetric(16.0, 14.0));

            let hero = hero_card_frame(&pal);
            assert_eq!(hero.fill, pal.panel);
            assert_eq!(hero.stroke, stroke(1.0, pal.line));
            assert_eq!(hero.rounding, Rounding::same(12.0));
            assert_eq!(hero.inner_margin, Margin::symmetric(18.0, 16.0));

            let banner = banner_frame(&pal);
            assert_eq!(banner.fill, pal.panel);
            assert_eq!(banner.stroke, stroke(1.0, pal.line2));
            assert_eq!(banner.rounding, Rounding::same(12.0));
            assert_eq!(banner.inner_margin, Margin::symmetric(14.0, 12.0));

            let inset = inset_box_frame(&pal);
            assert_eq!(inset.fill, pal.bg2);
            assert_eq!(inset.stroke, stroke(1.0, pal.line));
            assert_eq!(inset.rounding, Rounding::same(6.0));
            assert_eq!(inset.inner_margin, Margin::symmetric(10.0, 8.0));

            let strip = warn_strip_frame(&pal);
            assert_eq!(strip.fill, pal.bg2);
            assert_eq!(strip.stroke, stroke(1.0, pal.line2));
            assert_eq!(strip.rounding, Rounding::same(8.0));
            assert_eq!(strip.inner_margin, Margin::symmetric(12.0, 8.0));
        }
    }

    #[test]
    fn woff2_fonts_decompress_cleanly_and_typography_helpers_match() {
        let embedded = [
            (FONT_INTER_400, INTER_400_WOFF2),
            (FONT_INTER_500, INTER_500_WOFF2),
            (FONT_INTER_600, INTER_600_WOFF2),
            (FONT_INTER_700, INTER_700_WOFF2),
            (FONT_JBMONO_400, JBMONO_400_WOFF2),
            (FONT_JBMONO_600, JBMONO_600_WOFF2),
        ];

        for (name, raw) in embedded {
            let decompressed = wuff::decompress_woff2(raw);
            assert!(decompressed.is_ok(), "failed to decompress {name}");
            let ttf = decompressed.unwrap_or_default();
            assert!(ttf.len() > 1024, "unexpectedly small SFNT for {name}");
            let magic = &ttf[..4];
            assert!(
                magic == [0x00, 0x01, 0x00, 0x00] || magic == b"OTTO" || magic == b"true",
                "unexpected SFNT header for {name}: {magic:?}"
            );
        }

        assert_eq!(
            font_medium(13.0),
            FontId::new(13.0, FontFamily::Name(FAMILY_INTER_MEDIUM.into()))
        );
        assert_eq!(
            font_semibold(14.0),
            FontId::new(14.0, FontFamily::Name(FAMILY_INTER_SEMIBOLD.into()))
        );
        assert_eq!(
            font_bold(17.0),
            FontId::new(17.0, FontFamily::Name(FAMILY_INTER_BOLD.into()))
        );
        assert_eq!(
            font_mono_semibold(12.0),
            FontId::new(12.0, FontFamily::Name(FAMILY_JBMONO_SEMIBOLD.into()))
        );

        let defs = build_font_definitions();
        for (name, _) in embedded {
            assert!(defs.font_data.contains_key(name), "missing font {name}");
        }
        assert_eq!(
            defs.families
                .get(&FontFamily::Proportional)
                .and_then(|l| l.first())
                .map(String::as_str),
            Some(FONT_INTER_400)
        );
        assert_eq!(
            defs.families
                .get(&FontFamily::Name(FAMILY_INTER_MEDIUM.into()))
                .and_then(|l| l.first())
                .map(String::as_str),
            Some(FONT_INTER_500)
        );
        assert_eq!(
            defs.families
                .get(&FontFamily::Monospace)
                .and_then(|l| l.first())
                .map(String::as_str),
            Some(FONT_JBMONO_400)
        );

        // Without install_fonts, resolve_medium falls back safely to Proportional.
        let bare_ctx = egui::Context::default();
        let _ = bare_ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                assert_eq!(
                    resolve_medium(ui, 13.0),
                    FontId::new(13.0, FontFamily::Proportional)
                );
            });
        });

        let ctx = egui::Context::default();
        install_fonts(&ctx);

        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            ctx.fonts(|f| {
                let fams = f.families();
                assert!(fams.contains(&FontFamily::Proportional));
                assert!(fams.contains(&FontFamily::Monospace));
                assert!(fams.contains(&FontFamily::Name(FAMILY_INTER_MEDIUM.into())));
                assert!(fams.contains(&FontFamily::Name(FAMILY_INTER_SEMIBOLD.into())));
                assert!(fams.contains(&FontFamily::Name(FAMILY_INTER_BOLD.into())));
                assert!(fams.contains(&FontFamily::Name(FAMILY_JBMONO_SEMIBOLD.into())));
            });
            egui::CentralPanel::default().show(ctx, |ui| {
                assert_eq!(resolve_medium(ui, 13.0), font_medium(13.0));
            });
        });
    }

    #[test]
    fn decode_app_icon_returns_valid_rgba() {
        let icon = decode_app_icon();
        assert!(icon.is_some(), "embedded PNG app icon must decode");
        if let Some(icon) = icon {
            assert!(icon.width >= 32, "icon width too small: {}", icon.width);
            assert!(icon.height >= 32, "icon height too small: {}", icon.height);
            assert_eq!(
                icon.rgba.len(),
                (icon.width as usize) * (icon.height as usize) * 4
            );
            assert!(
                icon.rgba.iter().any(|&b| b != 0),
                "decoded icon pixels should not be all zero"
            );
        }
    }

    #[test]
    fn overlay_preview_zones_stay_within_134px_canvas_and_match_quadrants() {
        let canvas = Rect::from_min_size(pos2(10.0, 20.0), vec2(320.0, 134.0));

        let tl = compute_preview_card_rect(canvas, "top_left", false);
        let ml = compute_preview_card_rect(canvas, "mid_left", false);
        let mr = compute_preview_card_rect(canvas, "mid_right", false);
        let br = compute_preview_card_rect(canvas, "bot_right", false);
        let uwl = compute_preview_card_rect(canvas, "uw_left", false);
        let uwr = compute_preview_card_rect(canvas, "uw_right", false);
        let cust = compute_preview_card_rect(canvas, "custom", false);
        let zen = compute_preview_card_rect(canvas, "mid_right", true);

        for r in [tl, ml, mr, br, uwl, uwr, cust, zen] {
            assert!(r.left() >= canvas.left());
            assert!(r.top() >= canvas.top());
            assert!(r.right() <= canvas.right());
            assert!(r.bottom() <= canvas.bottom());
        }

        assert_eq!(mr.size(), vec2(108.0, 56.0));
        assert_eq!(zen.size(), vec2(136.0, 22.0));
        assert!(tl.center().x < canvas.center().x);
        assert!(tl.center().y < ml.center().y);
        assert!(mr.center().x > canvas.center().x);
        assert!(br.center().y > mr.center().y);
        assert!(uwl.center().x < uwr.center().x);
        assert!((cust.center().x - canvas.center().x).abs() < 1.0);
        assert!(zen.height() < mr.height());
    }

    #[test]
    fn qr_cache_encodes_and_updates_without_panicking() {
        assert!(cached_qr_modules("").is_none());
        let first = cached_qr_modules("http://192.168.1.42:7842/#t=deadbeef");
        assert!(first.is_some());
        let second = cached_qr_modules("http://192.168.1.42:7842/#t=deadbeef");
        assert_eq!(first, second);
        let third = cached_qr_modules("http://10.0.0.5:7842/#t=cafebabe");
        assert!(third.is_some());
        assert_ne!(first, third);
    }

    #[test]
    fn headless_egui_renders_all_v1_14_1_widgets_in_both_themes_and_without_fonts() {
        // Verify widgets never panic even if install_fonts was skipped.
        let bare_ctx = egui::Context::default();
        let dark = AppPalette::dark();
        apply_egui_style(&bare_ctx, &dark);
        let _ = bare_ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                wordmark(ui, &dark);
                pill_badge(ui, &dark, "Active", dark.good);
                kbd_badge(ui, &dark, "F9");
                step_badge(ui, &dark, 1);
                let _ = vec_button(
                    ui,
                    &dark,
                    BtnStyle::Primary,
                    Some(IconKind::Play),
                    false,
                    "Start",
                    vec2(120.0, 38.0),
                );
                let _ = link_button(ui, &dark, "Open", true);
            });
        });

        // Verify the entire widget suite with embedded WOFF2 fonts in Obsidian Dark & ROG White.
        let ctx = egui::Context::default();
        install_fonts(&ctx);

        for pal in [AppPalette::dark(), AppPalette::light()] {
            apply_egui_style(&ctx, &pal);
            let mut toggle_val = true;
            let mut row_val = false;
            let mut cell_val = true;
            let mut opacity: u8 = 75;
            let mut seg_val = "dark".to_owned();
            let mut combo_val = "mid_right".to_owned();
            let combo_items = vec![
                ("mid_right".to_owned(), "Mid Right (SC 5.0 Safe)".to_owned()),
                ("top_left".to_owned(), "Top Left".to_owned()),
            ];

            let out = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    hero_card_frame(&pal).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            logo_mark(ui, &pal, 36.0);
                            wordmark(ui, &pal);
                            v_divider(ui, &pal, 24.0);
                            let _ = header_icon_button(ui, &pal, IconKind::Sun, false, "Light");
                            let _ = header_icon_button(ui, &pal, IconKind::Pin, true, "Pinned");
                            let _ = header_icon_button(ui, &pal, IconKind::Compact, false, "Mini");
                            let _ = header_icon_button(ui, &pal, IconKind::Expand, false, "Full");
                            status_dot(ui, pal.good, 12.0);
                            pill_badge(ui, &pal, "Live 20 Hz", pal.good);
                            kbd_badge(ui, &pal, "CTRL+F9");
                            step_badge(ui, &pal, 1);
                        });
                        h_divider(ui, &pal);
                        banner_frame(&pal).show(ui, |ui| {
                            ui.label("Update available");
                        });
                        inset_box_frame(&pal).show(ui, |ui| {
                            ui.label("http://127.0.0.1:7842");
                        });
                        warn_strip_frame(&pal).show(ui, |ui| {
                            let _ = link_button(ui, &pal, "Enter code", true);
                            let _ = link_button(ui, &pal, "Open site", false);
                        });
                        let _ = nav_button(
                            ui,
                            &pal,
                            IconKind::Overview,
                            "Overview",
                            true,
                            Some(pal.good),
                        );
                        let _ = nav_button(ui, &pal, IconKind::Overlay, "Overlay", false, None);
                        let _ = vec_button(
                            ui,
                            &pal,
                            BtnStyle::Primary,
                            Some(IconKind::Play),
                            false,
                            "Start",
                            vec2(140.0, 38.0),
                        );
                        let _ = vec_button(
                            ui,
                            &pal,
                            BtnStyle::Stop,
                            Some(IconKind::Stop),
                            false,
                            "Stop",
                            vec2(140.0, 38.0),
                        );
                        let _ = vec_button(
                            ui,
                            &pal,
                            BtnStyle::Secondary,
                            Some(IconKind::Camera),
                            false,
                            "Scan Now",
                            Vec2::ZERO,
                        );
                        let _ = vec_button(
                            ui,
                            &pal,
                            BtnStyle::Small,
                            Some(IconKind::ArrowR),
                            true,
                            "Open",
                            vec2(0.0, 28.0),
                        );
                        let _ = primary_button(ui, &pal, "Start");
                        let _ = secondary_button(ui, &pal, "Active", true);
                        let _ = secondary_button(ui, &pal, "Idle", false);
                        let _ = toggle_switch(ui, &pal, &mut toggle_val);
                        let _ = toggle_row(
                            ui,
                            &pal,
                            "Ingame Overlay",
                            "HUD overlay with smart click-through lock",
                            &mut row_val,
                        );
                        let _ = compact_toggle_cell(ui, &pal, "Ship Sync", &mut cell_val);
                        let _ = amber_slider(ui, &pal, &mut opacity, 30..=98);
                        let _ = seg_control(
                            ui,
                            &pal,
                            &[("de", "DE"), ("en", "EN"), ("fr", "FR")],
                            &mut seg_val,
                            28.0,
                            false,
                        );
                        let _ = seg_control(
                            ui,
                            &pal,
                            &[("dark", "Dark"), ("light", "Light")],
                            &mut seg_val,
                            32.0,
                            true,
                        );
                        let _ = styled_combo(
                            ui,
                            &pal,
                            "zone_combo",
                            "Mid Right (SC 5.0 Safe)",
                            220.0,
                            &combo_items,
                            &mut combo_val,
                        );
                        collapsible_card(
                            ui,
                            &pal,
                            "adv_card",
                            "Advanced",
                            "Diagnostics and capture paths",
                            |ui| {
                                ui.label("Hidden body");
                            },
                        );
                        overlay_preview_widget(
                            ui,
                            &pal,
                            true,
                            true,
                            "mid_right",
                            "dark",
                            80,
                            false,
                            "Overlay Off",
                            "Free Move",
                            "Zen HUD · 1 line",
                        );
                        overlay_preview_widget(
                            ui,
                            &pal,
                            false,
                            false,
                            "top_left",
                            "light",
                            60,
                            true,
                            "Overlay aus",
                            "Frei beweglich",
                            "Zen HUD · 1 Zeile",
                        );
                        qr_code_widget(
                            ui,
                            &pal,
                            Some("http://192.168.1.42:7842/#t=deadbeef"),
                            "Turn on Mobile Deck to generate QR",
                        );
                        qr_code_widget(ui, &pal, None, "Turn on Mobile Deck to generate QR");
                    });
                });
            });

            assert!(!out.shapes.is_empty(), "expected painted egui shapes");
            assert_eq!(ctx.style().visuals.dark_mode, pal.dark);
            assert_eq!(ctx.style().visuals.panel_fill, pal.bg);
            assert_eq!(ctx.style().visuals.window_fill, pal.bg);
            assert_eq!(ctx.style().visuals.extreme_bg_color, pal.bg2);
            let sc = ctx.style().spacing.scroll;
            assert!(!sc.floating);
            assert_eq!(sc.bar_width, 6.0);
            assert_eq!(sc.bar_inner_margin, 4.0);
            assert_eq!(sc.dormant_handle_opacity, 1.0);
        }
    }

    fn click_input(pos: egui::Pos2) -> [egui::RawInput; 2] {
        let down = egui::RawInput {
            events: vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let up = egui::RawInput {
            events: vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        [down, up]
    }

    #[test]
    fn interactive_widgets_respond_to_clicks_and_persist_state() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        let pal = AppPalette::dark();
        apply_egui_style(&ctx, &pal);

        // 1. ToggleSwitch flips state on click.
        let mut sw_val = false;
        let mut sw_center = pos2(0.0, 0.0);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let resp = toggle_switch(ui, &pal, &mut sw_val);
                sw_center = resp.rect.center();
            });
        });
        assert!(!sw_val);
        for inp in click_input(sw_center) {
            let _ = ctx.run(inp, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = toggle_switch(ui, &pal, &mut sw_val);
                });
            });
        }
        assert!(sw_val, "toggle_switch must flip to true when clicked");

        // 2. CollapsibleCard starts collapsed, expands on header click, collapses on second click.
        let mut body_runs = 0usize;
        let mut hdr_click_pos = pos2(0.0, 0.0);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let top = ui.cursor().min;
                collapsible_card(ui, &pal, "test_coll", "Diagnostics", "Logs & paths", |ui| {
                    body_runs += 1;
                    ui.label("Body content");
                });
                hdr_click_pos = pos2(top.x + 60.0, top.y + 24.0);
            });
        });
        assert_eq!(body_runs, 0, "collapsible_card must be collapsed by default");

        for inp in click_input(hdr_click_pos) {
            let _ = ctx.run(inp, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    collapsible_card(ui, &pal, "test_coll", "Diagnostics", "Logs & paths", |ui| {
                        body_runs += 1;
                        ui.label("Body content");
                    });
                });
            });
        }
        assert!(body_runs >= 1, "collapsible_card must expand when header is clicked");

        // 3. AmberSlider updates on click and handles degenerate range safely.
        let mut slider_val = 40u8;
        let mut slider_right_click = pos2(0.0, 0.0);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let r = amber_slider(ui, &pal, &mut slider_val, 30..=98).rect;
                slider_right_click = pos2(r.right() - 12.0, r.center().y);
                let mut fixed = 50u8;
                let _ = amber_slider(ui, &pal, &mut fixed, 50..=50);
            });
        });
        for inp in click_input(slider_right_click) {
            let _ = ctx.run(inp, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = amber_slider(ui, &pal, &mut slider_val, 30..=98);
                });
            });
        }
        assert!(slider_val > 85, "clicking right side of amber_slider must increase value (got {slider_val})");

        // 4. SegControl returns false on empty options and switches on click.
        let mut seg_val = "de".to_owned();
        let mut seg_click = pos2(0.0, 0.0);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                assert!(!seg_control(ui, &pal, &[], &mut seg_val, 28.0, false));
                let top = ui.cursor().min;
                let _ = seg_control(
                    ui,
                    &pal,
                    &[("de", "DE"), ("en", "EN"), ("fr", "FR")],
                    &mut seg_val,
                    28.0,
                    false,
                );
                let bottom = ui.cursor().min;
                seg_click = pos2(top.x + 88.0, (top.y + bottom.y) * 0.5 - 4.0);
            });
        });
        let mut changed = false;
        for inp in click_input(seg_click) {
            let _ = ctx.run(inp, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if seg_control(
                        ui,
                        &pal,
                        &[("de", "DE"), ("en", "EN"), ("fr", "FR")],
                        &mut seg_val,
                        28.0,
                        false,
                    ) {
                        changed = true;
                    }
                });
            });
        }
        assert!(changed && seg_val == "fr", "expected seg_control to switch to 'fr', got '{seg_val}'");
    }

    #[test]
    fn pixel_diff_audit_widget_geometry_and_color_invariants() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        let pal = AppPalette::dark();
        apply_egui_style(&ctx, &pal);

        // 1. srgb_blend boundary & Qt QPainter sRGB compositing accuracy.
        let cockpit = Color32::from_rgb(0x0a, 0x0c, 0x10);
        assert_eq!(srgb_blend(Color32::WHITE, cockpit, 0), cockpit);
        assert_eq!(srgb_blend(Color32::WHITE, cockpit, 255), Color32::WHITE);
        let hor = srgb_blend(Color32::WHITE, cockpit, 16);
        assert_eq!(hor.a(), 255);
        assert_eq!(hor, Color32::from_rgb(25, 27, 31));

        // 2. h_divider snaps to pixel center (.5) and paints a 1px horizontal line.
        let out_div = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.add_space(3.3);
                h_divider(ui, &pal);
            });
        });
        let found_snapped_hline = out_div.shapes.iter().any(|cs| {
            if let Shape::LineSegment { points, stroke: s } = &cs.shape {
                s.color == egui::epaint::ColorMode::Solid(pal.line)
                    && (points[0].y - points[1].y).abs() < 1e-6
                    && (points[0].y.fract() - 0.5).abs() < 1e-6
            } else {
                false
            }
        });
        assert!(found_snapped_hline, "h_divider must emit pixel-center-snapped hline");

        // 3. Disabled widgets paint exact unfaded tokens inside add_enabled_ui(false, ...).
        let mut slider_disabled = 60u8;
        let out_dis = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.add_enabled_ui(false, |ui| {
                    let _ = vec_button(
                        ui,
                        &pal,
                        BtnStyle::Secondary,
                        None,
                        false,
                        "Disabled",
                        Vec2::ZERO,
                    );
                    let _ = header_icon_button(ui, &pal, IconKind::Pin, false, "Pin");
                    let _ = link_button(ui, &pal, "Link", true);
                    let _ = amber_slider(ui, &pal, &mut slider_disabled, 30..=98);
                });
            });
        });
        let has_exact_disabled_bg = out_dis.shapes.iter().any(|cs| {
            matches!(cs.shape, Shape::Rect(ref r) if r.fill == pal.bg2 && r.stroke.color == pal.line)
        });
        let has_exact_disabled_slider_fill = out_dis.shapes.iter().any(|cs| {
            matches!(cs.shape, Shape::Rect(ref r) if r.fill == pal.line3)
        });
        assert!(
            has_exact_disabled_bg,
            "disabled vec_button/header_icon_button must preserve exact pal.bg2 + pal.line without double-fading"
        );
        assert!(
            has_exact_disabled_slider_fill,
            "disabled amber_slider must preserve exact pal.line3 fill without double-fading"
        );

        // 4. compact_toggle_cell allocates exact 22px height for single-line label (zero drop)
        //    and kbd_badge_h respects custom heights (28/30px).
        let mut cell_on = true;
        let mut cell_h = 0.0_f32;
        let mut badge28_h = 0.0_f32;
        let mut badge30_h = 0.0_f32;
        let mut pill_w = 0.0_f32;
        let mut expected_pill_w = 0.0_f32;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let y0 = ui.cursor().top();
                let _ = compact_toggle_cell(ui, &pal, "Ship Sync", &mut cell_on);
                let y1 = ui.cursor().top();
                cell_h = y1 - y0 - ui.spacing().item_spacing.y;

                let r28 = ui.horizontal(|ui| kbd_badge_h(ui, &pal, "F9", 28.0)).response.rect;
                badge28_h = r28.height();
                let r30 = ui.horizontal(|ui| kbd_badge_h(ui, &pal, "F10", 30.0)).response.rect;
                badge30_h = r30.height();

                let g = ui.painter().layout_no_wrap("Standby".to_owned(), resolve_semibold(ui, 12.0), pal.dim);
                expected_pill_w = (g.size().x + 22.0).ceil();
                let rp = ui.horizontal(|ui| pill_badge(ui, &pal, "Standby", pal.dim)).response.rect;
                pill_w = rp.width();
            });
        });
        assert!(
            (cell_h - 22.0).abs() <= 0.5,
            "compact_toggle_cell single-line height must be 22px, got {cell_h}"
        );
        assert!((badge28_h - 28.0).abs() <= 0.5, "kbd_badge_h(28) height mismatch: {badge28_h}");
        assert!((badge30_h - 30.0).abs() <= 0.5, "kbd_badge_h(30) height mismatch: {badge30_h}");
        assert!((pill_w - expected_pill_w).abs() <= 0.5, "pill_badge width mismatch: {pill_w} vs {expected_pill_w}");

        // 5. amber_slider groove spans full rect.left()..=rect.right().
        let mut sl = 55u8;
        let mut sl_rect = Rect::NOTHING;
        let out_sl = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                sl_rect = amber_slider(ui, &pal, &mut sl, 30..=98).rect;
            });
        });
        let full_width_groove = out_sl.shapes.iter().any(|cs| {
            if let Shape::Rect(ref r) = cs.shape {
                r.fill == pal.panel3
                    && (r.rect.left() - sl_rect.left()).abs() < 0.5
                    && (r.rect.right() - sl_rect.right()).abs() < 0.5
            } else {
                false
            }
        });
        assert!(full_width_groove, "amber_slider groove must span full rect.left()..=rect.right()");

        // 6. collapsible_card has symmetric 14px top/bottom padding (no +12px top void).
        let mut card_rect = Rect::NOTHING;
        let out_col = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let top = ui.cursor().top();
                collapsible_card(ui, &pal, "sym_card", "Diagnostics", "Paths & logs", |ui| {
                    ui.label("Hidden");
                });
                let bottom = ui.cursor().top() - ui.spacing().item_spacing.y;
                card_rect = Rect::from_min_max(pos2(0.0, top), pos2(300.0, bottom));
            });
        });
        let mut text_min_y = f32::INFINITY;
        let mut text_max_y = f32::NEG_INFINITY;
        for cs in &out_col.shapes {
            if let Shape::Text(ref ts) = cs.shape {
                let r = ts.visual_bounding_rect();
                text_min_y = text_min_y.min(r.top());
                text_max_y = text_max_y.max(r.bottom());
            }
        }
        let top_pad = text_min_y - card_rect.top();
        let bot_pad = card_rect.bottom() - text_max_y;
        assert!(
            (top_pad - bot_pad).abs() <= 4.0 && top_pad < 18.0,
            "collapsible_card top/bottom padding must be symmetric ~14px (top={top_pad}, bot={bot_pad})"
        );

        // 7. overlay_preview_widget paints opaque sRGB-composited card fill (no bleed-through).
        let out_ovl = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                overlay_preview_widget(
                    ui,
                    &pal,
                    true,
                    true,
                    "bot_right",
                    "dark",
                    60,
                    false,
                    "Off",
                    "Free",
                    "Zen",
                );
            });
        });
        let a60 = (255.0 * 0.60_f32).round() as u8;
        let expected_card_bg = srgb_blend(Color32::from_rgb(0x11, 0x12, 0x15), cockpit, a60);
        let found_opaque_card = out_ovl.shapes.iter().any(|cs| {
            matches!(cs.shape, Shape::Rect(ref r) if r.fill == expected_card_bg && r.fill.a() == 255)
        });
        assert!(found_opaque_card, "overlay_preview_widget card must use opaque sRGB-blended fill");

        // 8. qr_code_widget idle placeholder uses Align::Center layout job with pal.dim.
        let out_qr = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                qr_code_widget(ui, &pal, None, "Turn on Mobile Deck\nto generate QR code");
            });
        });
        let found_centered_dim = out_qr.shapes.iter().any(|cs| {
            if let Shape::Text(ref ts) = cs.shape {
                ts.galley.job.halign == Align::Center && ts.fallback_color == pal.dim
            } else {
                false
            }
        });
        assert!(
            found_centered_dim,
            "qr_code_widget idle placeholder must use Align::Center and pal.dim"
        );
    }

    #[test]
    fn seg_control_distributes_proportionally_when_fill_tight_and_clamps_natural_width() {
        // Equal widths preserved when all labels fit comfortably.
        let wide = compute_seg_widths(300.0, 2.0, &[30.0, 20.0, 70.0], true);
        assert_eq!(wide.len(), 3);
        assert!((wide[0] - wide[1]).abs() < 0.01);
        assert!((wide[1] - wide[2]).abs() < 0.01);

        // Tight fill_width switches to proportional allocation so long labels do not clip.
        let tight = compute_seg_widths(184.0, 2.0, &[36.0, 20.0, 90.0], true);
        assert_eq!(tight.len(), 3);
        assert!(tight[2] > tight[0] && tight[0] > tight[1]);
        assert!(tight[2] >= 90.0, "longest label must receive >= its measured width: {tight:?}");
        let sum: f32 = tight.iter().sum();
        assert!((sum - 180.0).abs() <= 1.0, "proportional widths must fill usable width");

        // Non-fill seg_control clamps total_w to finite available_width.
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        let pal = AppPalette::dark();
        apply_egui_style(&ctx, &pal);
        let mut cur = "a".to_string();
        let mut measured_w = 0.0_f32;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 120.0))),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.allocate_ui(vec2(140.0, 100.0), |ui| {
                        let start = ui.cursor().left();
                        let _ = seg_control(
                            ui,
                            &pal,
                            &[("a", "Very Long Label A"), ("b", "Very Long Label B")],
                            &mut cur,
                            32.0,
                            false,
                        );
                        measured_w = ui.min_rect().right() - start;
                    });
                });
            },
        );
        assert!(
            measured_w <= 141.0,
            "fill_width=false seg_control must clamp to available width (got {measured_w})"
        );
    }
}
