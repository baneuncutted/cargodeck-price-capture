use image::RgbImage;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::OcrLine;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabHint {
    pub hint: String,
    pub conf: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TabTag {
    Buy,
    Sell,
    BuySell,
}

static BUY_TAG_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^[B8]UY$").expect("valid BUY_TAG_RE"));
static SELL_TAG_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^[S5$]E[L1I][L1I]$").expect("valid SELL_TAG_RE"));
static BUYSELL_TAG_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^[B8]UY(?:[\s|/\\\-•·:]+|\s+[Il1]\s+)?[S5$]E[L1I][L1I]$")
        .expect("valid BUYSELL_TAG_RE")
});

fn is_outer_wrapper(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '[' | ']'
                | '('
                | ')'
                | '{'
                | '}'
                | '<'
                | '>'
                | '|'
                | '/'
                | '\\'
                | '-'
                | '_'
                | '—'
                | '–'
                | '•'
                | '·'
                | ':'
                | ';'
                | '.'
                | ','
                | '!'
                | '?'
                | '\''
                | '"'
                | '`'
                | '~'
                | '*'
                | '+'
                | '='
                | '^'
                | '#'
                | '@'
        )
}

/// Classifies standalone `BUY`, `SELL`, or fused `BUY | SELL` tab labels while trimming outer
/// wrapper punctuation and optional whitespace-separated `I`/`l` border glyphs without stripping
/// interior digits or currency signs.
pub(crate) fn classify_tab_tag(s: &str) -> Option<TabTag> {
    let mut trimmed = s.trim_matches(is_outer_wrapper);
    loop {
        let before = trimmed;
        if let Some(rest) = trimmed
            .strip_prefix('I')
            .or_else(|| trimmed.strip_prefix('l'))
        {
            if rest.starts_with(char::is_whitespace) {
                trimmed = rest.trim_matches(is_outer_wrapper);
            }
        }
        if let Some(rest) = trimmed
            .strip_suffix('I')
            .or_else(|| trimmed.strip_suffix('l'))
        {
            if rest.ends_with(char::is_whitespace) {
                trimmed = rest.trim_matches(is_outer_wrapper);
            }
        }
        if trimmed == before {
            break;
        }
    }

    if BUY_TAG_RE.is_match(trimmed) {
        Some(TabTag::Buy)
    } else if SELL_TAG_RE.is_match(trimmed) {
        Some(TabTag::Sell)
    } else if BUYSELL_TAG_RE.is_match(trimmed) {
        Some(TabTag::BuySell)
    } else {
        None
    }
}

/// Compares visual brightness/highlight of the `BUY` and `SELL` tabs (or a fused `"BUYSELL"` box)
/// directly in the terminal image and returns the station-perspective hint:
/// - `BUY` tab brighter -> player buys from station -> `"SELLS"`
/// - `SELL` tab brighter -> player sells to station -> `"BUYS"`
pub fn detect_tab_highlight(img: &RgbImage, lines: &[OcrLine], min_conf: f32) -> Option<TabHint> {
    let iw = img.width();
    let ih = img.height();
    if iw < 20 || ih < 20 || lines.is_empty() {
        return None;
    }

    let mut buys: Vec<&OcrLine> = Vec::new();
    let mut sells: Vec<&OcrLine> = Vec::new();
    let mut fused: Vec<&OcrLine> = Vec::new();
    let mut min_y = ih as i32;
    let mut max_y = 0i32;

    for l in lines {
        if l.t.is_empty() || l.c < min_conf || l.h <= 4 || l.w <= 4 {
            continue;
        }
        if l.y < min_y {
            min_y = l.y;
        }
        if l.y + l.h > max_y {
            max_y = l.y + l.h;
        }
        match classify_tab_tag(&l.t) {
            Some(TabTag::Buy) => buys.push(l),
            Some(TabTag::Sell) => sells.push(l),
            Some(TabTag::BuySell) if (l.w as f64) >= (l.h as f64) * 2.5 => fused.push(l),
            _ => {}
        }
    }

    if (buys.is_empty() || sells.is_empty()) && fused.is_empty() {
        return None;
    }

    let span_y = ((ih as f64) * 0.25).max((max_y - min_y) as f64);
    let y_lim = (min_y as f64) + span_y * 0.48;

    let mut best_b: Option<OcrLine> = None;
    let mut best_s: Option<OcrLine> = None;
    let mut best_dx = 0.0_f64;
    let mut best_y = f64::MAX;

    for b in &buys {
        let bcy = b.y as f64 + b.h as f64 * 0.5;
        let bcx = b.x as f64 + b.w as f64 * 0.5;
        if bcy > y_lim {
            continue;
        }
        for s in &sells {
            let scy = s.y as f64 + s.h as f64 * 0.5;
            let scx = s.x as f64 + s.w as f64 * 0.5;
            if scy > y_lim || bcx >= scx {
                continue;
            }
            let mh = b.h.max(s.h) as f64;
            let mw = b.w.max(s.w) as f64;
            let h_ratio = (b.h as f64) / (s.h as f64).max(1.0);
            if !(0.55..=1.85).contains(&h_ratio) {
                continue;
            }
            let dx = scx - bcx;
            if dx < mw * 1.05 || dx > mh * 28.0 {
                continue;
            }
            // Allow camera tilt across wide BUY/SELL tab headers.
            if (bcy - scy).abs() > (mh * 1.4).max(dx * 0.35) {
                continue;
            }
            let py = (bcy + scy) * 0.5;
            if py < best_y {
                best_y = py;
                best_b = Some((*b).clone());
                best_s = Some((*s).clone());
                best_dx = dx;
            }
        }
    }

    if (best_b.is_none() || best_s.is_none()) && !fused.is_empty() {
        let top_f = fused
            .iter()
            .copied()
            .filter(|f| (f.y as f64 + f.h as f64 * 0.5) <= y_lim)
            .min_by_key(|f| f.y);
        if let Some(f) = top_f {
            if f.w > 0 {
                let bw = (((f.w as f64) * 0.42).round() as i32).max(4);
                let (sa, ca) = (f.a as f64).sin_cos();
                let fcx = f.x as f64 + f.w as f64 * 0.5;
                let fcy = f.y as f64 + f.h as f64 * 0.5;
                let du = (f.w - bw) as f64 * 0.5;
                let bcx = fcx - du * ca;
                let bcy = fcy - du * sa;
                let scx = fcx + du * ca;
                let scy = fcy + du * sa;
                best_b = Some(OcrLine {
                    t: "BUY".to_string(),
                    x: (bcx - bw as f64 * 0.5).round() as i32,
                    y: (bcy - f.h as f64 * 0.5).round() as i32,
                    w: bw,
                    h: f.h,
                    c: f.c,
                    a: f.a,
                });
                best_s = Some(OcrLine {
                    t: "SELL".to_string(),
                    x: (scx - bw as f64 * 0.5).round() as i32,
                    y: (scy - f.h as f64 * 0.5).round() as i32,
                    w: bw,
                    h: f.h,
                    c: f.c,
                    a: f.a,
                });
                best_dx = ((f.w - bw) as f64 * ca.abs()).max(1.0);
            }
        }
    }

    let (buy_box, sell_box) = match (best_b, best_s) {
        (Some(b), Some(s)) => (b, s),
        _ => return None,
    };

    let raw = img.as_raw();
    let stride = (iw as usize) * 3;
    let box_score = |bx: &OcrLine| -> f64 {
        let cx = bx.x as f64 + bx.w as f64 * 0.5;
        let cy = bx.y as f64 + bx.h as f64 * 0.5;
        let pad_x = (best_dx * 0.42).min((bx.w as f64 * 0.9).max(bx.h as f64 * 1.5));
        let pad_y = (bx.h as f64 * 0.85).max(6.0);
        let x0 = ((cx - pad_x).floor() as i32).clamp(0, iw as i32 - 1) as usize;
        let x1 = ((cx + pad_x).ceil() as i32).clamp(0, iw as i32 - 1) as usize;
        let y0 = ((cy - pad_y).floor() as i32).clamp(0, ih as i32 - 1) as usize;
        let y1 = ((cy + pad_y).ceil() as i32).clamp(0, ih as i32 - 1) as usize;
        if x0 > x1 || y0 > y1 {
            return 0.0;
        }
        let step = (bx.h / 8).max(1) as usize;
        let mut n = 0usize;
        let mut bright = 0usize;
        let mut sum_l = 0.0_f64;
        let mut sum_m = 0.0_f64;

        let mut y = y0;
        while y <= y1 {
            let row = y * stride;
            let mut x = x0;
            while x <= x1 {
                let o = row + x * 3;
                if o + 2 < raw.len() {
                    let r = raw[o] as i32;
                    let g = raw[o + 1] as i32;
                    let b = raw[o + 2] as i32;
                    let mx = r.max(g).max(b);
                    sum_l += 0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64;
                    sum_m += mx as f64;
                    if mx >= 135 {
                        bright += 1;
                    }
                    n += 1;
                }
                x += step;
            }
            y += step;
        }
        if n == 0 {
            return 0.0;
        }
        let nf = n as f64;
        0.45 * (sum_l / nf) + 0.55 * (sum_m / nf) + 75.0 * (bright as f64 / nf)
    };

    let sb_val = box_score(&buy_box);
    let ss_val = box_score(&sell_box);
    let hi = sb_val.max(ss_val);
    let lo = sb_val.min(ss_val);
    let ratio = hi / lo.max(14.0);
    if (hi - lo) < 18.0 || ratio < 1.20 {
        return None;
    }

    let conf = ((((ratio - 1.12) / 0.55).clamp(0.55, 0.96) * 100.0).round() / 100.0) as f32;
    let hint = if sb_val > ss_val { "SELLS" } else { "BUYS" };
    Some(TabHint {
        hint: hint.to_string(),
        conf,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    fn mk_line(t: &str, x: i32, y: i32, w: i32, h: i32, c: f32) -> OcrLine {
        OcrLine {
            t: t.to_string(),
            x,
            y,
            w,
            h,
            c,
            a: 0.0,
        }
    }

    fn fill_rect(img: &mut RgbImage, x0: u32, y0: u32, x1: u32, y1: u32, color: [u8; 3]) {
        for y in y0..y1.min(img.height()) {
            for x in x0..x1.min(img.width()) {
                img.put_pixel(x, y, Rgb(color));
            }
        }
    }

    #[test]
    fn buy_tab_brighter_returns_station_sells() {
        let mut img = RgbImage::from_pixel(800, 600, Rgb([20, 24, 30]));
        fill_rect(&mut img, 120, 40, 260, 100, [40, 190, 230]); // bright BUY tab
        fill_rect(&mut img, 300, 40, 440, 100, [30, 40, 48]); // dim SELL tab
        let lines = vec![
            mk_line("BUY", 160, 60, 60, 22, 0.95),
            mk_line("SELL", 340, 60, 70, 22, 0.95),
            mk_line("COMMODITIES", 160, 520, 180, 24, 0.98),
        ];
        let hint = detect_tab_highlight(&img, &lines, 0.65).expect("tab hint");
        assert_eq!(hint.hint, "SELLS");
        assert!(hint.conf >= 0.55 && hint.conf <= 0.96);
    }

    #[test]
    fn sell_tab_brighter_returns_station_buys() {
        let mut img = RgbImage::from_pixel(800, 600, Rgb([20, 24, 30]));
        fill_rect(&mut img, 120, 40, 260, 100, [25, 32, 40]); // dim BUY tab
        fill_rect(&mut img, 300, 40, 440, 100, [240, 140, 35]); // bright Pyro SELL tab
        let lines = vec![
            mk_line("BUY", 160, 60, 60, 22, 0.92),
            mk_line("SELL", 340, 60, 70, 22, 0.92),
            mk_line("SHOP INVENTORY", 160, 500, 200, 24, 0.95),
        ];
        let hint = detect_tab_highlight(&img, &lines, 0.65).expect("tab hint");
        assert_eq!(hint.hint, "BUYS");
        assert!(hint.conf >= 0.55 && hint.conf <= 0.96);
    }

    #[test]
    fn tilted_tabs_within_wave2_tolerance_are_matched() {
        // dx = 220 -> dx * 0.35 = 77 px vertical tolerance; bcy - scy = 50 px (> 1.4*22 = 30.8, <= 77).
        let mut img = RgbImage::from_pixel(800, 600, Rgb([18, 20, 26]));
        fill_rect(&mut img, 120, 45, 250, 105, [210, 220, 230]);
        fill_rect(&mut img, 340, 95, 470, 155, [30, 34, 40]);
        let lines = vec![
            mk_line("BUY", 155, 65, 60, 22, 0.95),
            mk_line("SELL", 370, 115, 70, 22, 0.95),
            mk_line("SCRAP", 150, 540, 100, 22, 0.95),
        ];
        let hint = detect_tab_highlight(&img, &lines, 0.65).expect("tilted tab hint");
        assert_eq!(hint.hint, "SELLS");
    }

    #[test]
    fn fused_buysell_box_splits_42_42_fallback() {
        let mut img = RgbImage::from_pixel(800, 600, Rgb([15, 18, 22]));
        // Fused box [200..440], w=240, h=24 (>= 2.5*h): left 42% dim, right 42% bright.
        fill_rect(&mut img, 180, 40, 310, 100, [25, 28, 34]);
        fill_rect(&mut img, 330, 40, 470, 100, [60, 210, 240]);
        let lines = vec![
            mk_line("BUY SELL", 200, 60, 240, 24, 0.90),
            mk_line("COMMODITIES", 200, 520, 180, 24, 0.95),
        ];
        let hint = detect_tab_highlight(&img, &lines, 0.65).expect("fused tab hint");
        assert_eq!(hint.hint, "BUYS");
    }

    #[test]
    fn equal_brightness_returns_none() {
        let mut img = RgbImage::from_pixel(800, 600, Rgb([40, 45, 50]));
        fill_rect(&mut img, 120, 40, 260, 100, [140, 140, 140]);
        fill_rect(&mut img, 300, 40, 440, 100, [145, 145, 145]);
        let lines = vec![
            mk_line("BUY", 160, 60, 60, 22, 0.95),
            mk_line("SELL", 340, 60, 70, 22, 0.95),
            mk_line("COMMODITIES", 160, 520, 180, 24, 0.95),
        ];
        assert!(detect_tab_highlight(&img, &lines, 0.65).is_none());
    }

    #[test]
    fn low_confidence_tabs_are_ignored() {
        let mut img = RgbImage::from_pixel(800, 600, Rgb([20, 24, 30]));
        fill_rect(&mut img, 120, 40, 260, 100, [240, 240, 240]);
        let lines = vec![
            mk_line("BUY", 160, 60, 60, 22, 0.50),
            mk_line("SELL", 340, 60, 70, 22, 0.95),
        ];
        assert!(detect_tab_highlight(&img, &lines, 0.65).is_none());
    }

    #[test]
    fn classify_tab_tag_handles_ocr_lookalikes_and_rejects_prices() {
        assert_eq!(classify_tab_tag("BUY"), Some(TabTag::Buy));
        assert_eq!(classify_tab_tag("[8UY]"), Some(TabTag::Buy));
        assert_eq!(classify_tab_tag("I BUY I"), Some(TabTag::Buy));
        assert_eq!(classify_tab_tag("l buy l"), Some(TabTag::Buy));
        assert_eq!(classify_tab_tag("5ELL"), Some(TabTag::Sell));
        assert_eq!(classify_tab_tag("$ELL"), Some(TabTag::Sell));
        assert_eq!(classify_tab_tag("SEL1"), Some(TabTag::Sell));
        assert_eq!(classify_tab_tag("BUY I SELL"), Some(TabTag::BuySell));
        assert_eq!(classify_tab_tag("| 8UY • 5EL1 |"), Some(TabTag::BuySell));
        assert_eq!(classify_tab_tag("BUYSELL"), Some(TabTag::BuySell));

        assert_eq!(classify_tab_tag("BUY ¤1,250"), None);
        assert_eq!(classify_tab_tag("SELL 100"), None);
        assert_eq!(classify_tab_tag("QUICK BUY"), None);
        assert_eq!(classify_tab_tag("CANNOT SELL"), None);
    }

    #[test]
    fn tilted_fused_buysell_rotates_split_centers() {
        let mut img = RgbImage::from_pixel(800, 600, Rgb([15, 18, 22]));
        // Fused box centered at (320, 140), w=240, h=24, tilted by +0.35 rad (~20 deg).
        // du = (240 - 101) * 0.5 = 69.5; cos(0.35) ~= 0.939, sin(0.35) ~= 0.343
        // BUY center ~= (255, 116), SELL center ~= (385, 164).
        // Put dim glow at horizontal unrotated right (385, 140) and bright glow at rotated SELL (385, 164).
        fill_rect(&mut img, 215, 86, 295, 146, [25, 28, 34]);
        fill_rect(&mut img, 345, 140, 425, 200, [60, 215, 245]);
        let mut fused = mk_line("BUY I SELL", 200, 128, 240, 24, 0.92);
        fused.a = 0.35;
        let lines = vec![fused, mk_line("COMMODITIES", 200, 520, 180, 24, 0.95)];
        let hint = detect_tab_highlight(&img, &lines, 0.65).expect("tilted fused tab hint");
        assert_eq!(hint.hint, "BUYS");
    }
}
