use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::PathBuf;

use flate2::write::GzEncoder;
use flate2::Compression;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    let embed_win_ort = env::var_os("CARGO_FEATURE_EMBED_WIN_ORT").is_some();
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if !embed_win_ort || target_os != "windows" {
        return;
    }

    println!("cargo:rerun-if-changed=vendor/onnxruntime.dll");

    let manifest_dir = PathBuf::from(
        env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set by Cargo"),
    );
    let dll_path = manifest_dir.join("vendor").join("onnxruntime.dll");
    let raw = fs::read(&dll_path).unwrap_or_else(|err| {
        panic!(
            "Failed to read {} (required by feature `embed-win-ort` on Windows): {err}. \
             Download Microsoft ONNX Runtime 1.20.1 win-x64 and place onnxruntime.dll at crates/cd-ocr/vendor/onnxruntime.dll.",
            dll_path.display()
        );
    });
    assert!(
        raw.len() >= 0x40 && raw[0..2] == *b"MZ",
        "vendor/onnxruntime.dll at {} is not a valid PE binary (missing MZ header)",
        dll_path.display()
    );
    let pe_off = u32::from_le_bytes([raw[0x3c], raw[0x3d], raw[0x3e], raw[0x3f]]) as usize;
    assert!(
        pe_off.checked_add(6).is_some_and(|end| end <= raw.len())
            && raw[pe_off..pe_off + 4] == *b"PE\0\0",
        "vendor/onnxruntime.dll at {} has invalid PE signature at offset {pe_off:#x}",
        dll_path.display()
    );
    let machine = u16::from_le_bytes([raw[pe_off + 4], raw[pe_off + 5]]);
    assert_eq!(
        machine,
        0x8664,
        "vendor/onnxruntime.dll at {} must be AMD64 (0x8664), got {machine:#06x}",
        dll_path.display()
    );

    let sha256_hex = sha256_hex(&raw);
    assert_eq!(sha256_hex.len(), 64, "SHA-256 digest must be 64 hex chars");
    println!(
        "cargo:rustc-env=CD_EMBED_ORT_FILENAME=onnxruntime-1.20.1-{}.dll",
        &sha256_hex[..12]
    );

    let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(&raw)
        .expect("compress vendor/onnxruntime.dll");
    let compressed = encoder
        .finish()
        .expect("finish gzip stream for vendor/onnxruntime.dll");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR must be set by Cargo"));
    fs::write(out_dir.join("onnxruntime.dll.gz"), compressed)
        .expect("write $OUT_DIR/onnxruntime.dll.gz");
    fs::write(out_dir.join("onnxruntime.dll.sha256"), sha256_hex)
        .expect("write $OUT_DIR/onnxruntime.dll.sha256");
}

// Standalone FIPS 180-4 SHA-256 so build.rs needs no extra build-dependency beyond flate2.
fn sha256_hex(data: &[u8]) -> String {
    let mut state: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    let (blocks, rem) = data.as_chunks::<64>();
    for block in blocks {
        compress_block(&mut state, block);
    }

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut tail = [0u8; 128];
    tail[..rem.len()].copy_from_slice(rem);
    tail[rem.len()] = 0x80;
    let tail_len = if rem.len() < 56 { 64 } else { 128 };
    tail[tail_len - 8..tail_len].copy_from_slice(&bit_len.to_be_bytes());
    for block in tail[..tail_len].as_chunks::<64>().0 {
        compress_block(&mut state, block);
    }

    let mut out = String::with_capacity(64);
    for word in state {
        let _ = write!(&mut out, "{word:08x}");
    }
    out
}

fn compress_block(state: &mut [u32; 8], block: &[u8; 64]) {
    #[rustfmt::skip]
    const K: [u32; 64] = [
        0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4, 0xab1c_5ed5,
        0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7, 0xc19b_f174,
        0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da,
        0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7, 0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967,
        0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc, 0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85,
        0xa2bf_e8a1, 0xa81a_664b, 0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070,
        0x19a4_c116, 0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
        0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
    ];

    let mut w = [0u32; 64];
    for (slot, chunk) in w.iter_mut().take(16).zip(block.as_chunks::<4>().0) {
        *slot = u32::from_be_bytes(*chunk);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }

    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for (&k, &wi) in K.iter().zip(w.iter()) {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(k)
            .wrapping_add(wi);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }

    let vals = [a, b, c, d, e, f, g, h];
    for (dst, add) in state.iter_mut().zip(vals) {
        *dst = dst.wrapping_add(add);
    }
}
