use image::{
    imageops::{resize, FilterType},
    RgbImage,
};
use once_cell::sync::Lazy;
use regex::Regex;

static CJK_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"[\u{3000}-\u{9fff}\u{ff00}-\u{ffef}]").expect("valid CJK_RE"));

// Prefix is case-sensitive so `Ä`/`ä`/`a` misreads of `¤` are repaired while uppercase `A`
// (which can be a misread digit `4` like `A4,500 / SCU`) is left intact for server decoding.
static PRICE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"^([\s¤$€£@°*+~•·'`"Ääa]*)([0-9][0-9.,' ]*[kKmM]?)((?i)\s*/\s*(?:[S5$][CcGgOo0][UuVv0l1]?|[Uu][NnMmRr][Ii1l][Tt]).*)$"#)
        .expect("valid PRICE_RE")
});

static SUFFIX_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^(\s*/\s*)[S5$][CcGgOo0][A-Za-z0-9]{0,2}").expect("valid SUFFIX_RE")
});

static UNIT_SUFFIX_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^(\s*/\s*)[Uu][NnMmRr][Ii1l][Tt]").expect("valid UNIT_SUFFIX_RE"));

static ZERO_DEC_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^0[.,][0-9]{1,4}$").expect("valid ZERO_DEC_RE"));

static THOU_DEC_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^[0-9]{1,3}(?:[.,' ][0-9]{3})+[.,][0-9]{1,2}$").expect("valid THOU_DEC_RE")
});

static THOU_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[0-9]{1,3}(?:[.,' ][0-9]{3})+$").expect("valid THOU_RE"));

static DEC_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[0-9]+[.,][0-9]{1,2}$").expect("valid DEC_RE"));

static LONG_DEC_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"[.,][0-9]{3,}$").expect("valid LONG_DEC_RE"));

static TERMINAL_WORDS_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)COMMODIT|SH[O0]P\s*[I1L]NVENT[O0]R|L[O0]CAL\s*MARKET|[I1L]N\s*DEMAND|N[O0]\s*DEMAND|CANN[O0]T\s*SELL|Y[O0]UR\s*[I1L]NVENT[O0]R|SH[O0]P\s*QUANT[I1L]T|AVA[I1L]LABLE\s*CARG[O0]|(?:LOW|MED(?:IUM)?|H[I1L]GH|MAX)\s*[I1L]NVENT[O0]R|[O0]UT\s*[O0]F\s*ST[O0]CK|QU[I1L]CK\s*(?:BUY|SELL)|\d\s*/\s*(?:SCU|UN[I1L]T)",
    )
    .expect("valid TERMINAL_WORDS_RE")
});

/// Strips leading ASCII zeros that are immediately followed by another ASCII digit
/// (equivalent to regex `^0+(?=\d)` without lookahead).
fn strip_leading_zeros_before_digit(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() && bytes[i] == b'0' && bytes[i + 1].is_ascii_digit() {
        i += 1;
    }
    &s[i..]
}

/// Normalizes a recognized OCR text line: strips spurious CJK glyphs and repairs commodity
/// price prefixes, numeric formatting, and `/ SCU` or `/ UNIT` suffixes.
pub fn tidy_line(raw: &str) -> String {
    let cleaned = CJK_RE.replace_all(raw, "");
    let mut t = cleaned.trim().to_string();

    if let Some(caps) = PRICE_RE.captures(&t) {
        let prefix = caps.get(1).map_or("", |m| m.as_str());
        let raw_n = caps.get(2).map_or("", |m| m.as_str()).trim();
        let suffix_raw = caps.get(3).map_or("", |m| m.as_str());

        let had_cur = prefix
            .chars()
            .any(|c| matches!(c, '¤' | '$' | '€' | '£' | 'Ä' | 'ä' | 'a'));

        let n: String = if raw_n
            .bytes()
            .last()
            .is_some_and(|b| matches!(b, b'k' | b'K' | b'm' | b'M'))
        {
            let filtered: String = raw_n
                .chars()
                .map(|c| if c == ',' { '.' } else { c })
                .filter(|c| c.is_ascii_digit() || matches!(c, '.' | 'k' | 'K' | 'm' | 'M'))
                .collect();
            strip_leading_zeros_before_digit(&filtered).to_string()
        } else if ZERO_DEC_RE.is_match(raw_n) {
            raw_n.replace(',', ".")
        } else if THOU_DEC_RE.is_match(raw_n) {
            let sep = raw_n.rfind(['.', ',']).unwrap_or(0);
            let int_digits: String = raw_n[..sep]
                .chars()
                .filter(|c| !matches!(c, '.' | ',' | '\'' | ' '))
                .collect();
            let int_trimmed = strip_leading_zeros_before_digit(&int_digits);
            let int_part = if int_trimmed.is_empty() {
                "0"
            } else {
                int_trimmed
            };
            format!("{int_part}.{}", &raw_n[sep + 1..])
        } else if THOU_RE.is_match(raw_n) {
            let stripped: String = raw_n
                .chars()
                .filter(|c| !matches!(c, '.' | ',' | '\'' | ' '))
                .collect();
            stripped.trim_start_matches('0').to_string()
        } else if DEC_RE.is_match(raw_n) {
            let dotted = raw_n.replace(',', ".");
            strip_leading_zeros_before_digit(&dotted).to_string()
        } else if !raw_n.contains(' ') && !LONG_DEC_RE.is_match(raw_n) {
            // Guard against fusing space-separated columns or stripping 3+ decimal digits.
            let digits: String = raw_n.chars().filter(|c| c.is_ascii_digit()).collect();
            digits.trim_start_matches('0').to_string()
        } else {
            String::new()
        };

        if !n.is_empty() {
            let suf1 = SUFFIX_RE.replace(suffix_raw, "${1}SCU");
            let suf2 = UNIT_SUFFIX_RE.replace(&suf1, "${1}UNIT");
            t = format!("{}{}{}", if had_cur { "¤" } else { "" }, n, suf2);
        }
    }

    t
}

/// Returns true if the combined OCR text contains Star Citizen trade terminal vocabulary.
pub fn matches_terminal_words(text: &str) -> bool {
    TERMINAL_WORDS_RE.is_match(text)
}

/// Computes a 40x24 (960-byte) 32-level quantized grayscale fingerprint for auto-scan deduplication.
pub fn fingerprint_40x24(img: &RgbImage) -> Vec<u8> {
    if img.width() == 0 || img.height() == 0 {
        return vec![0u8; 960];
    }
    let small = resize(img, 40, 24, FilterType::Triangle);
    let mut out = Vec::with_capacity(960);
    for &[r, g, b] in small.as_raw().as_chunks::<3>().0 {
        let sum = r as u16 + g as u16 + b as u16;
        out.push((sum / 24).min(31) as u8);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    #[test]
    fn tidy_strips_cjk_and_trims() {
        assert_eq!(tidy_line("　中文 Laranite テスト　"), "Laranite");
        // Greedy numeric group absorbs the space before `/`, matching PaddleOcr.cs Tidy exactly.
        assert_eq!(tidy_line("  ¤ 1,250 / 5C0  "), "¤1250/ SCU");
        assert_eq!(tidy_line("¤1,250/5C0"), "¤1250/SCU");
    }

    #[test]
    fn tidy_preserves_decimals_and_sub_unit_prices() {
        assert_eq!(tidy_line("¤0.45 / SCU"), "¤0.45/ SCU");
        assert_eq!(tidy_line("¤0,125 / UNIT"), "¤0.125/ UNIT");
        assert_eq!(tidy_line("¤1,234.50 / SCU"), "¤1234.50/ SCU");
        assert_eq!(tidy_line("¤1.234,50 / SCU"), "¤1234.50/ SCU");
        assert_eq!(tidy_line("¤0012.50 / SCU"), "¤12.50/ SCU");
        assert_eq!(tidy_line("¤00.50 / SCU"), "¤0.50/ SCU");
    }

    #[test]
    fn tidy_handles_km_suffixes_and_repairs_scu_unit() {
        assert_eq!(tidy_line("¤1,25k / 5GU"), "¤1.25k / SCU");
        assert_eq!(tidy_line("¤00.5M / $cV"), "¤0.5M / SCU");
        assert_eq!(tidy_line("$420 / UM1T"), "¤420/ UNIT");
        assert_eq!(tidy_line("* 2 500 / SCU"), "2500/ SCU");
    }

    #[test]
    fn tidy_repairs_currency_misreads_umlaut_and_lowercase_a() {
        assert_eq!(tidy_line("Ä1,250 / 5C0"), "¤1250/ SCU");
        assert_eq!(tidy_line("Ä1,250/5C0"), "¤1250/SCU");
        assert_eq!(tidy_line("ä 1,250 / 5C0"), "¤1250/ SCU");
        assert_eq!(tidy_line("a1,250 / 5C0"), "¤1250/ SCU");
        assert_eq!(tidy_line("a0.45 / UN1T"), "¤0.45/ UNIT");
        // Digit-like uppercase letters must never be stripped as currency prefixes.
        assert_eq!(tidy_line("A4,500 / SCU"), "A4,500 / SCU");
        assert_eq!(tidy_line("B,500 / SCU"), "B,500 / SCU");
        assert_eq!(tidy_line("l4,500 / SCU"), "l4,500 / SCU");
    }

    #[test]
    fn tidy_wave1_space_and_long_decimal_guards_prevent_corruption() {
        // Non-thousands space-separated digits must NOT be fused into one giant number.
        assert_eq!(tidy_line("¤12 34 / SCU"), "¤12 34 / SCU");
        // 3+ digit decimal that isn't a valid thousands grouping must NOT lose its decimal point.
        assert_eq!(tidy_line("¤1.2345 / SCU"), "¤1.2345 / SCU");
        // All-zero thousands ("0,000,000") yields empty n so line stays untouched rather than "¤/ SCU".
        assert_eq!(tidy_line("¤0,000,000 / SCU"), "¤0,000,000 / SCU");
        // Sub-unit zero-decimal ("0,000") matches ZeroDecRe and normalizes comma to dot.
        assert_eq!(tidy_line("¤0,000 / SCU"), "¤0.000/ SCU");
    }

    #[test]
    fn terminal_words_matches_wave1_expanded_vocabulary() {
        assert!(matches_terminal_words("COMMODITIES"));
        assert!(matches_terminal_words("SH0P 1NVENT0RY"));
        assert!(matches_terminal_words("L0CAL MARKET"));
        assert!(matches_terminal_words("1N DEMAND"));
        assert!(matches_terminal_words("N0 DEMAND"));
        assert!(matches_terminal_words("CANN0T SELL"));
        assert!(matches_terminal_words("Y0UR 1NVENTORY"));
        assert!(matches_terminal_words("SH0P QUANT1TY"));
        assert!(matches_terminal_words("AVA1LABLE CARG0"));
        assert!(matches_terminal_words("MED INVENTORY"));
        assert!(matches_terminal_words("MEDIUM 1NVENT0RY"));
        assert!(matches_terminal_words("H1GH INVENT0RY"));
        assert!(matches_terminal_words("0UT 0F ST0CK"));
        assert!(matches_terminal_words("QU1CK BUY"));
        assert!(matches_terminal_words("QUICK SELL"));
        assert!(matches_terminal_words("42 / UN1T"));
        assert!(matches_terminal_words("9 / SCU"));
        assert!(!matches_terminal_words("WELCOME TO AREA18 HANGAR"));
    }

    #[test]
    fn fingerprint_has_exact_size_and_quantization_range() {
        let mut img = RgbImage::from_pixel(160, 90, Rgb([0, 0, 0]));
        for y in 0..90 {
            for x in 80..160 {
                img.put_pixel(x, y, Rgb([255, 255, 255]));
            }
        }
        let fp = fingerprint_40x24(&img);
        assert_eq!(fp.len(), 960);
        assert!(fp.iter().all(|&b| b <= 31));
        assert_eq!(fp[0], 0);
        assert_eq!(fp[39], 31);

        let empty_fp = fingerprint_40x24(&RgbImage::new(0, 0));
        assert_eq!(empty_fp.len(), 960);
    }
}
