pub mod hdr;
pub mod paddle;
pub mod tab;
pub mod tidy;

use serde::{Deserialize, Serialize};

pub use hdr::{encode_proof_jpeg, prepare_ocr_image, HdrResult, HdrStatus};
pub use paddle::{find_ocr_dir, find_ort_dylib, OcrError, PaddleEngine};
pub use tab::{detect_tab_highlight, TabHint};
pub use tidy::{fingerprint_40x24, matches_terminal_words, tidy_line};

/// Single recognized text line matching `/api/pair/scan` JSON schema.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrLine {
    pub t: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub c: f32,
    pub a: f32,
}

/// Single OCR pass output matching `/api/pair/scan` JSON schema.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrPass {
    pub name: String,
    pub w: u32,
    pub h: u32,
    pub angle: f32,
    pub lines: Vec<OcrLine>,
}

/// Full OCR result matching `/api/pair/scan` JSON schema.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrOutput {
    pub ok: bool,
    pub engine: String,
    pub passes: Vec<OcrPass>,
    #[serde(rename = "tabHint", skip_serializing_if = "Option::is_none")]
    pub tab_hint: Option<String>,
    #[serde(rename = "tabConf", skip_serializing_if = "Option::is_none")]
    pub tab_conf: Option<f32>,
}

impl OcrOutput {
    /// Serializes this OCR output into a JSON value matching `/api/pair/scan`'s `ocr` payload.
    pub fn to_json_value(&self) -> Result<serde_json::Value, serde_json::Error> {
        serde_json::to_value(self)
    }
}

/// Joins all recognized line texts across all passes for terminal-keyword gating.
pub fn joined_text(out: &OcrOutput) -> String {
    let total_lines: usize = out.passes.iter().map(|p| p.lines.len()).sum();
    let mut parts = Vec::with_capacity(total_lines);
    for pass in &out.passes {
        for line in &pass.lines {
            parts.push(line.t.as_str());
        }
    }
    parts.join(" ")
}

/// Crate readiness marker.
pub fn ready() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ocr_output_schema_matches_server_contract() {
        let out = OcrOutput {
            ok: true,
            engine: "paddle".to_string(),
            passes: vec![OcrPass {
                name: "paddle".to_string(),
                w: 1920,
                h: 1080,
                angle: 0.0,
                lines: vec![OcrLine {
                    t: "¤1250 / SCU".to_string(),
                    x: 100,
                    y: 200,
                    w: 140,
                    h: 24,
                    c: 0.96,
                    a: -0.0125,
                }],
            }],
            tab_hint: Some("SELLS".to_string()),
            tab_conf: Some(0.88),
        };
        let v = serde_json::to_value(&out).expect("serialize OcrOutput");
        assert_eq!(v["ok"], true);
        assert_eq!(v["engine"], "paddle");
        assert_eq!(v["tabHint"], "SELLS");
        assert_eq!(v["tabConf"], serde_json::json!(0.88_f32));
        assert_eq!(v["passes"][0]["name"], "paddle");
        assert_eq!(v["passes"][0]["w"], 1920);
        assert_eq!(v["passes"][0]["h"], 1080);
        assert_eq!(v["passes"][0]["lines"][0]["t"], "¤1250 / SCU");

        // Optional tabHint/tabConf must be omitted when None.
        let out_no_tab = OcrOutput {
            tab_hint: None,
            tab_conf: None,
            ..out.clone()
        };
        let v2 = serde_json::to_value(&out_no_tab).expect("serialize without tab");
        assert!(v2.get("tabHint").is_none());
        assert!(v2.get("tabConf").is_none());
    }

    #[test]
    fn joined_text_concatenates_all_passes() {
        let out = OcrOutput {
            ok: true,
            engine: "paddle".to_string(),
            passes: vec![
                OcrPass {
                    name: "paddle".to_string(),
                    w: 1920,
                    h: 1080,
                    angle: 0.0,
                    lines: vec![OcrLine {
                        t: "COMMODITY".to_string(),
                        x: 0,
                        y: 0,
                        w: 80,
                        h: 20,
                        c: 0.99,
                        a: 0.0,
                    }],
                },
                OcrPass {
                    name: "paddle-t".to_string(),
                    w: 1920,
                    h: 1080,
                    angle: 0.0,
                    lines: vec![OcrLine {
                        t: "SHOP INVENTORY".to_string(),
                        x: 0,
                        y: 30,
                        w: 120,
                        h: 20,
                        c: 0.98,
                        a: 0.0,
                    }],
                },
            ],
            tab_hint: None,
            tab_conf: None,
        };
        let joined = joined_text(&out);
        assert_eq!(joined, "COMMODITY SHOP INVENTORY");
        assert!(matches_terminal_words(&joined));
    }
}
