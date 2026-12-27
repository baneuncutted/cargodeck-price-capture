use base64::{engine::general_purpose::STANDARD as BASE64_STD, Engine as _};
use image::{
    codecs::jpeg::JpegEncoder,
    imageops::{resize, FilterType},
    RgbImage,
};
use serde::{Deserialize, Serialize};

const SAMPLE_W: u32 = 96;
const SAMPLE_H: u32 = 54;
const SAMPLE_N: usize = (SAMPLE_W * SAMPLE_H) as usize; // 5184

// Exact integer percentile indices matching `(int)(5184 * p)` in MainForm.cs.
const IDX_P2: usize = 103;
const IDX_P5: usize = 259;
const IDX_P99: usize = 5132;
const IDX_P995: usize = 5158;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HdrStatus {
    Normal,
    Hdr,
    Black,
}

#[derive(Debug, Clone)]
pub struct HdrResult {
    pub status: HdrStatus,
    pub image: Option<RgbImage>,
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
pub fn prepare_ocr_image(src: &RgbImage) -> HdrResult {
    prepare_ocr_image_inner(src, hdr_env_active())
}

pub(crate) fn prepare_ocr_image_inner(src: &RgbImage, hdr_env: bool) -> HdrResult {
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
    let mut luma_sum: u64 = 0;

    for &[r8, g8, b8] in raw.as_chunks::<3>().0 {
        let r = r8 as u32;
        let g = g8 as u32;
        let b = b8 as u32;
        let luma = (r * 299 + g * 587 + b * 114) / 1000;
        let max_ch = r8.max(g8).max(b8);
        luma_sum += luma as u64;
        lumas.push(luma as u8);
        max_chs.push(max_ch);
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

    if mean < 4.0 && var < 9.0 {
        return HdrResult {
            status: HdrStatus::Black,
            image: None,
        };
    }

    lumas.sort_unstable();
    max_chs.sort_unstable();

    let luma_p5 = lumas[IDX_P5] as i32;
    let max_p2 = max_chs[IDX_P2] as i32;
    let max_p5 = max_chs[IDX_P5] as i32;
    let max_p99 = max_chs[IDX_P99] as i32;
    let max_p995 = max_chs[IDX_P995] as i32;

    // Gate on max-channel p99 so Pyro red/orange SDR terminals (R=255, low Rec.601 luma)
    // never false-trigger HDR clipping.
    let trigger =
        ((max_p99 < 192 && luma_p5 > 22) || (hdr_env && max_p99 < 205)) && max_p99 > max_p5 + 24;

    if trigger {
        let span = (max_p995 - max_p2).max(1) as f32;
        let scale = (242.0 / span).clamp(1.0, 2.2);
        let mut lut = [0u8; 256];
        for (i, slot) in lut.iter_mut().enumerate() {
            let v = ((i as f32 - max_p2 as f32) * scale)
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
            image: Some(dst),
        };
    }

    HdrResult {
        status: HdrStatus::Normal,
        image: Some(src.clone()),
    }
}

/// Encodes an original unstretched proof frame as base64 JPEG, downscaling width to `max_width`
/// when exceeded (pass `1920, 78` for the default CargoDeck upload format).
pub fn encode_proof_jpeg(src: &RgbImage, max_width: u32, quality: u8) -> Result<String, String> {
    if src.width() == 0 || src.height() == 0 {
        return Err("empty image".to_string());
    }
    let quality = quality.clamp(1, 100);
    let resized;
    let img_ref: &RgbImage = if max_width > 0 && src.width() > max_width {
        let scale = max_width as f64 / src.width() as f64;
        let dst_w = ((src.width() as f64 * scale) as u32).max(1);
        let dst_h = ((src.height() as f64 * scale) as u32).max(1);
        resized = resize(src, dst_w, dst_h, FilterType::CatmullRom);
        &resized
    } else {
        src
    };

    let mut jpeg_bytes = Vec::with_capacity((img_ref.width() * img_ref.height() / 8) as usize);
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, quality);
    encoder
        .encode_image(img_ref)
        .map_err(|e| format!("jpeg encode failed: {e}"))?;

    Ok(BASE64_STD.encode(&jpeg_bytes))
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
        assert!(res.image.is_some());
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
