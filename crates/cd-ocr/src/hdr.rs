use base64::{engine::general_purpose::STANDARD as BASE64_STD, Engine as _};
use image::{
    codecs::jpeg::JpegEncoder,
    imageops::{resize, FilterType},
    RgbImage,
};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

const SAMPLE_W: u32 = 96;
const SAMPLE_H: u32 = 54;
const SAMPLE_N: usize = (SAMPLE_W * SAMPLE_H) as usize; // 5184

// Exact integer percentile indices matching `(int)(5184 * p)` in MainForm.cs.
const IDX_P2: usize = 103;
const IDX_P5: usize = 259;
const IDX_P99: usize = 5132;
const MAX_PROOF_BASE64_BYTES: usize = 2_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HdrStatus {
    Normal,
    Hdr,
    Black,
}

#[derive(Debug, Clone)]
pub struct HdrResult<'a> {
    pub status: HdrStatus,
    pub image: Option<Cow<'a, RgbImage>>,
}

fn hdr_env_value_enabled(val: &str) -> bool {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return false;
    }
    !matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "0" | "false" | "off" | "no"
    )
}

fn hdr_env_active() -> bool {
    ["DXVK_HDR", "PROTON_ENABLE_HDR", "ENABLE_HDR_WSI"]
        .iter()
        .any(|key| {
            std::env::var(key)
                .map(|v| hdr_env_value_enabled(&v))
                .unwrap_or(false)
        })
}

/// Inspects a captured frame for black/DRM frames or washed-out HDR tonemapping and applies a
/// uniform linear RGB stretch when HDR is detected.
pub fn prepare_ocr_image(src: &RgbImage) -> HdrResult<'_> {
    prepare_ocr_image_inner(src, hdr_env_active())
}

fn hist_percentile(hist: &[u64; 256], total: u64, num: u64, den: u64) -> i32 {
    if total == 0 {
        return 0;
    }
    let target = ((total * num) / den).min(total - 1);
    let mut acc = 0u64;
    for (v, &count) in hist.iter().enumerate() {
        acc += count;
        if acc > target {
            return v as i32;
        }
    }
    255
}

pub(crate) fn prepare_ocr_image_inner(src: &RgbImage, hdr_env: bool) -> HdrResult<'_> {
    if src.width() == 0 || src.height() == 0 {
        return HdrResult {
            status: HdrStatus::Black,
            image: None,
        };
    }

    let small = resize(src, SAMPLE_W, SAMPLE_H, FilterType::Triangle);
    let raw = small.as_raw();
    let mut lumas = Vec::with_capacity(SAMPLE_N);
    let mut max_chs = Vec::with_capacity(SAMPLE_N);
    let mut min_chs = Vec::with_capacity(SAMPLE_N);
    let mut luma_sum: u64 = 0;

    for &[r8, g8, b8] in raw.as_chunks::<3>().0 {
        let r = r8 as u32;
        let g = g8 as u32;
        let b = b8 as u32;
        let luma = (r * 299 + g * 587 + b * 114) / 1000;
        let max_ch = r8.max(g8).max(b8);
        let min_ch = r8.min(g8).min(b8);
        luma_sum += luma as u64;
        lumas.push(luma as u8);
        max_chs.push(max_ch);
        min_chs.push(min_ch);
    }

    let mean = luma_sum as f64 / SAMPLE_N as f64;
    let var = lumas
        .iter()
        .map(|&l| {
            let d = l as f64 - mean;
            d * d
        })
        .sum::<f64>()
        / SAMPLE_N as f64;

    max_chs.sort_unstable();
    let max_p99 = max_chs[IDX_P99] as i32;

    // Verify unblurred pixels before rejecting dark frames so thin red/amber Pyro text isn't dropped.
    if mean < 4.0 && var < 9.0 && max_p99 < 16 {
        let src_w = src.width() as usize;
        let src_h = src.height() as usize;
        let src_raw = src.as_raw();
        let row_stride = src_w * 3;
        let mut total = 0usize;
        let mut bright = 0usize;
        let mut y = 0usize;
        while y < src_h {
            let row = y * row_stride;
            let mut x = 0usize;
            while x < src_w {
                let off = row + x * 3;
                if src_raw[off].max(src_raw[off + 1]).max(src_raw[off + 2]) >= 40 {
                    bright += 1;
                }
                total += 1;
                x += 2;
            }
            y += 2;
        }
        if total == 0 || (bright as f64 / total as f64) < 0.0015 {
            return HdrResult {
                status: HdrStatus::Black,
                image: None,
            };
        }
    }

    lumas.sort_unstable();

    let luma_p5 = lumas[IDX_P5] as i32;
    let max_p5 = max_chs[IDX_P5] as i32;

    // Gate on max-channel p99 so Pyro red/orange SDR terminals (R=255, low Rec.601 luma)
    // never false-trigger HDR clipping.
    let trigger =
        ((max_p99 < 192 && luma_p5 > 22) || (hdr_env && max_p99 < 205)) && max_p99 > max_p5 + 24;

    if trigger {
        min_chs.sort_unstable();
        let small_min_p2 = min_chs[IDX_P2] as i32;

        let src_w = src.width() as usize;
        let src_h = src.height() as usize;
        let src_raw = src.as_raw();
        let row_stride = src_w * 3;
        let step = (src_w.max(src_h) / 480).max(1);
        let mut max_hist = [0u64; 256];
        let mut min_hist = [0u64; 256];
        let mut src_total = 0u64;
        let mut y = 0usize;
        while y < src_h {
            let row = y * row_stride;
            let mut x = 0usize;
            while x < src_w {
                let off = row + x * 3;
                let r = src_raw[off];
                let g = src_raw[off + 1];
                let b = src_raw[off + 2];
                max_hist[r.max(g).max(b) as usize] += 1;
                min_hist[r.min(g).min(b) as usize] += 1;
                src_total += 1;
                x += step;
            }
            y += step;
        }

        let src_max_p99 = hist_percentile(&max_hist, src_total, 99, 100);
        let src_max_p995 = hist_percentile(&max_hist, src_total, 995, 1000);
        let src_min_p2 = hist_percentile(&min_hist, src_total, 2, 100);
        let ceiling = if hdr_env { 205 } else { 192 };

        if src_max_p99 >= ceiling
            || (src_min_p2 == 0 && (242.0 / src_max_p995.max(1) as f32) <= 1.01)
        {
            return HdrResult {
                status: HdrStatus::Normal,
                image: Some(Cow::Borrowed(src)),
            };
        }

        // Use min-channel p2 as black floor so secondary/complementary text on tinted HDR screens is never crushed.
        let black_floor = src_min_p2.min(small_min_p2);
        let span = (src_max_p995 - black_floor).max(1) as f32;
        let scale = (242.0 / span).clamp(1.0, 2.2);
        let mut lut = [0u8; 256];
        for (i, slot) in lut.iter_mut().enumerate() {
            let v = ((i as f32 - black_floor as f32) * scale)
                .round()
                .clamp(0.0, 255.0) as u8;
            *slot = v;
        }

        let mut dst = src.clone();
        for ch in dst.as_mut() {
            *ch = lut[*ch as usize];
        }
        return HdrResult {
            status: HdrStatus::Hdr,
            image: Some(Cow::Owned(dst)),
        };
    }

    HdrResult {
        status: HdrStatus::Normal,
        image: Some(Cow::Borrowed(src)),
    }
}

fn fit_max_dim(src: &RgbImage, max_dim: u32) -> Option<RgbImage> {
    let longest = src.width().max(src.height());
    if max_dim == 0 || longest <= max_dim {
        return None;
    }
    let scale = max_dim as f64 / longest as f64;
    let dst_w = ((src.width() as f64 * scale).round() as u32).clamp(1, max_dim);
    let dst_h = ((src.height() as f64 * scale).round() as u32).clamp(1, max_dim);
    Some(resize(src, dst_w, dst_h, FilterType::CatmullRom))
}

fn encode_jpeg_within_cap(img: &RgbImage, quality: u8) -> Result<Option<String>, String> {
    let mut jpeg_bytes = Vec::with_capacity((img.width() * img.height() / 8) as usize);
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, quality);
    encoder
        .encode_image(img)
        .map_err(|e| format!("jpeg encode failed: {e}"))?;
    if jpeg_bytes.len().div_ceil(3) * 4 <= MAX_PROOF_BASE64_BYTES {
        Ok(Some(BASE64_STD.encode(&jpeg_bytes)))
    } else {
        Ok(None)
    }
}

/// Encodes an original unstretched proof frame as base64 JPEG, constraining both width and height
/// to `max_width` and stepping down quality/dimensions to stay under the upload byte ceiling.
pub fn encode_proof_jpeg(src: &RgbImage, max_width: u32, quality: u8) -> Result<String, String> {
    if src.width() == 0 || src.height() == 0 {
        return Err("empty image".to_string());
    }
    let q0 = quality.clamp(1, 100);

    let initial_resized = fit_max_dim(src, max_width);
    let initial_img = initial_resized.as_ref().unwrap_or(src);
    let mut tried_q = 101u8;
    for q in [q0, 65, 50] {
        let q = q.min(q0);
        if q >= tried_q {
            continue;
        }
        tried_q = q;
        if let Some(b64) = encode_jpeg_within_cap(initial_img, q)? {
            return Ok(b64);
        }
    }

    let longest = src.width().max(src.height());
    for (step_dim, quals) in [(1280u32, &[65u8, 50u8][..]), (960u32, &[50u8][..])] {
        if longest <= step_dim || (max_width > 0 && step_dim >= max_width) {
            continue;
        }
        let resized = fit_max_dim(src, step_dim);
        let img_ref = resized.as_ref().unwrap_or(src);
        let mut last_q = 101u8;
        for &cand_q in quals {
            let q = cand_q.min(q0);
            if q >= last_q {
                continue;
            }
            last_q = q;
            if let Some(b64) = encode_jpeg_within_cap(img_ref, q)? {
                return Ok(b64);
            }
        }
    }

    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    fn make_solid(w: u32, h: u32, px: [u8; 3]) -> RgbImage {
        RgbImage::from_pixel(w, h, Rgb(px))
    }

    #[test]
    fn black_frame_is_rejected() {
        let black = make_solid(320, 180, [1, 2, 1]);
        let res = prepare_ocr_image_inner(&black, false);
        assert_eq!(res.status, HdrStatus::Black);
        assert!(res.image.is_none());
    }

    #[test]
    fn empty_image_returns_black() {
        let empty = RgbImage::new(0, 0);
        let res = prepare_ocr_image_inner(&empty, false);
        assert_eq!(res.status, HdrStatus::Black);
        assert!(res.image.is_none());
    }

    #[test]
    fn pyro_red_sdr_terminal_does_not_false_trigger_hdr() {
        // Pyro terminal: dark background + bright red/orange UI text (R=245, G=50, B=15 -> luma ~104, max=245).
        let mut img = make_solid(192, 108, [45, 30, 25]);
        for y in 20..50 {
            for x in 20..120 {
                img.put_pixel(x, y, Rgb([245, 55, 15]));
            }
        }
        let res = prepare_ocr_image_inner(&img, false);
        assert_eq!(res.status, HdrStatus::Normal);
        assert!(matches!(res.image, Some(Cow::Borrowed(_))));
    }

    #[test]
    fn washed_out_hdr_frame_triggers_uniform_rgb_stretch() {
        // Washed-out HDR frame: lifted blacks (luma ~45 > 22) and muted peak highlights (~150 < 192).
        let mut img = make_solid(192, 108, [48, 46, 44]);
        for y in 20..40 {
            for x in 20..120 {
                img.put_pixel(x, y, Rgb([152, 120, 90]));
            }
        }
        let res = prepare_ocr_image_inner(&img, false);
        assert_eq!(res.status, HdrStatus::Hdr);
        assert!(matches!(res.image, Some(Cow::Owned(_))));
        let stretched = res.image.expect("stretched image");
        // Background black floor pulled near zero, bright highlight pushed close to ~242.
        let bg = stretched.get_pixel(5, 5);
        let fg = stretched.get_pixel(50, 30);
        assert!(bg[0] < 10);
        assert!(fg[0] > 210);
        // Uniform RGB stretch preserves channel ordering (R > G > B).
        assert!(fg[0] > fg[1] && fg[1] > fg[2]);
    }

    #[test]
    fn hdr_env_relaxes_trigger_up_to_205_even_with_dark_blacks() {
        // Dark background (luma_p5 = 10 <= 22) and max_p99 = 198 (between 192 and 205).
        let mut img = make_solid(192, 108, [10, 10, 10]);
        for y in 10..40 {
            for x in 10..100 {
                img.put_pixel(x, y, Rgb([198, 198, 198]));
            }
        }
        assert_eq!(prepare_ocr_image_inner(&img, false).status, HdrStatus::Normal);
        assert_eq!(prepare_ocr_image_inner(&img, true).status, HdrStatus::Hdr);
    }

    #[test]
    fn flat_mid_gray_image_does_not_trigger_hdr() {
        // max_p99 == max_p5 (fails max_p99 > max_p5 + 24 guard).
        let gray = make_solid(192, 108, [90, 90, 90]);
        assert_eq!(prepare_ocr_image_inner(&gray, false).status, HdrStatus::Normal);
        assert_eq!(prepare_ocr_image_inner(&gray, true).status, HdrStatus::Normal);
    }

    #[test]
    fn encode_proof_jpeg_downscales_and_produces_valid_jpeg() {
        let wide = make_solid(2560, 1440, [40, 120, 200]);
        let b64 = encode_proof_jpeg(&wide, 1920, 78).expect("encode jpeg");
        let raw = BASE64_STD.decode(&b64).expect("decode base64");
        assert!(raw.len() > 200);
        assert_eq!(&raw[0..2], &[0xFF, 0xD8]); // JPEG SOI
        let decoded = image::load_from_memory(&raw).expect("decode jpeg").to_rgb8();
        assert_eq!(decoded.width(), 1920);
        assert_eq!(decoded.height(), 1080);
    }

    #[test]
    fn encode_proof_jpeg_rejects_empty() {
        let empty = RgbImage::new(0, 0);
        assert!(encode_proof_jpeg(&empty, 1920, 78).is_err());
    }

    #[test]
    fn dark_pyro_terminal_with_sparse_bright_text_is_not_black() {
        // Mostly pure black with thin bright orange/red glyph strokes (~0.6% of frame).
        let mut img = make_solid(384, 216, [0, 0, 0]);
        for row in (40..180).step_by(20) {
            for x in 40..120 {
                img.put_pixel(x, row, Rgb([210, 60, 20]));
            }
        }
        let res = prepare_ocr_image_inner(&img, false);
        assert_eq!(res.status, HdrStatus::Normal);
        assert!(res.image.is_some());
    }

    #[test]
    fn tinted_hdr_terminal_preserves_secondary_gray_text() {
        // Teal-tinted HDR background [20, 50, 76] (min=20, max=76), muted gray secondary text [64, 60, 56],
        // and washed-out primary highlights [156, 150, 142].
        let mut img = make_solid(192, 108, [20, 50, 76]);
        for y in 20..40 {
            for x in 20..120 {
                img.put_pixel(x, y, Rgb([156, 150, 142]));
            }
        }
        for y in 55..70 {
            for x in 20..100 {
                img.put_pixel(x, y, Rgb([64, 60, 56]));
            }
        }
        let res = prepare_ocr_image_inner(&img, false);
        assert_eq!(res.status, HdrStatus::Hdr);
        let stretched = res.image.expect("stretched image");
        // Under the old max_p2=76 black floor, [64, 60, 56] was crushed to [0, 0, 0].
        let gray = stretched.get_pixel(50, 60);
        assert!(
            gray[0] > 40 && gray[1] > 40 && gray[2] > 40,
            "secondary gray text must not be crushed: {gray:?}"
        );
    }

    #[test]
    fn encode_proof_jpeg_bounds_portrait_height_and_byte_cap() {
        let portrait = make_solid(1440, 2560, [30, 80, 140]);
        let b64 = encode_proof_jpeg(&portrait, 1920, 78).expect("encode portrait jpeg");
        let raw = BASE64_STD.decode(&b64).expect("decode portrait base64");
        let decoded = image::load_from_memory(&raw).expect("decode portrait").to_rgb8();
        assert_eq!(decoded.width(), 1080);
        assert_eq!(decoded.height(), 1920);
        assert!(b64.len() <= MAX_PROOF_BASE64_BYTES);

        // High-entropy noise image at quality 100 must step down quality/size to stay under 2 MB base64.
        let mut noisy = RgbImage::new(2000, 2000);
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        for px in noisy.as_mut() {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            *px = (state >> 56) as u8;
        }
        let b64_noisy = encode_proof_jpeg(&noisy, 1920, 100).expect("encode noisy jpeg");
        assert!(!b64_noisy.is_empty());
        assert!(
            b64_noisy.len() <= MAX_PROOF_BASE64_BYTES,
            "base64 length {} exceeded cap",
            b64_noisy.len()
        );
    }

    #[test]
    fn hdr_env_value_enabled_rejects_falsy_and_empty_values() {
        for off in [
            "", "   ", "0", " 0 ", "false", "FALSE", "False", "off", "OFF", "Off", "no", "NO",
            "No",
        ] {
            assert!(
                !hdr_env_value_enabled(off),
                "expected {off:?} to disable HDR env trigger"
            );
        }
        for on in ["1", "true", "TRUE", "on", "yes", " 1 "] {
            assert!(
                hdr_env_value_enabled(on),
                "expected {on:?} to enable HDR env trigger"
            );
        }
    }

    #[test]
    fn hdr_env_active_rejects_dxvk_hdr_zero_and_falsy_values() {
        const KEYS: [&str; 3] = ["DXVK_HDR", "PROTON_ENABLE_HDR", "ENABLE_HDR_WSI"];
        struct EnvGuard(Vec<(&'static str, Option<std::ffi::OsString>)>);
        impl Drop for EnvGuard {
            fn drop(&mut self) {
                for (k, v) in &self.0 {
                    match v {
                        Some(val) => std::env::set_var(k, val),
                        None => std::env::remove_var(k),
                    }
                }
            }
        }

        let _guard = EnvGuard(KEYS.iter().map(|&k| (k, std::env::var_os(k))).collect());
        for k in KEYS {
            std::env::remove_var(k);
        }
        assert!(!hdr_env_active());

        for off in ["0", "false", "FALSE", "off", "OFF", "no", "NO", "", "  "] {
            std::env::set_var("DXVK_HDR", off);
            assert!(
                !hdr_env_active(),
                "DXVK_HDR={off:?} must not trigger HDR mode"
            );
        }

        std::env::set_var("DXVK_HDR", "0");
        std::env::set_var("PROTON_ENABLE_HDR", "false");
        std::env::set_var("ENABLE_HDR_WSI", "off");
        assert!(!hdr_env_active());

        std::env::set_var("DXVK_HDR", "1");
        assert!(hdr_env_active());
    }
}
