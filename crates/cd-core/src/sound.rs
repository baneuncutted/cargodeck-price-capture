use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SoundKind {
    On,
    Off,
    Success,
    Error,
    Queued,
    Shot,
    Ramp,
    Qt10,
    Fuel,
    SrvBad,
    HdrWarn,
}

/// Synthesizes soft 44.1 kHz 16-bit mono PCM WAV cues matching `Sound.cs` exactly.
pub fn synth_wav(kind: SoundKind) -> Vec<u8> {
    let notes: &[(f64, f64, f64)] = match kind {
        SoundKind::On => &[(660.0, 0.0, 0.09), (880.0, 0.07, 0.14)],
        SoundKind::Off => &[(740.0, 0.0, 0.09), (554.0, 0.07, 0.14)],
        SoundKind::Success => &[(784.0, 0.0, 0.08), (988.0, 0.06, 0.08), (1319.0, 0.12, 0.18)],
        SoundKind::Queued => &[(698.0, 0.0, 0.12)],
        SoundKind::Shot => &[(1175.0, 0.0, 0.05), (1568.0, 0.04, 0.06)],
        SoundKind::Ramp => &[(440.0, 0.0, 0.08), (587.0, 0.10, 0.11)],
        SoundKind::Qt10 => &[(880.0, 0.0, 0.06), (1175.0, 0.07, 0.12)],
        SoundKind::Fuel => &[(392.0, 0.0, 0.10), (349.0, 0.12, 0.14)],
        SoundKind::SrvBad => &[(294.0, 0.0, 0.11), (262.0, 0.13, 0.16)],
        SoundKind::HdrWarn => &[(370.0, 0.0, 0.09), (311.0, 0.11, 0.14)],
        SoundKind::Error => &[(330.0, 0.0, 0.16)],
    };

    const RATE: u32 = 44_100;
    const VOL: f64 = 0.07;

    let total = notes
        .iter()
        .map(|(_, start, len)| start + len)
        .fold(0.0_f64, f64::max)
        + 0.03;
    let count = (total * RATE as f64) as usize;
    let mut samples = vec![0.0_f64; count];

    for &(freq, start, len) in notes {
        let s0 = (start * RATE as f64) as usize;
        let n = (len * RATE as f64) as usize;
        for i in 0..n {
            let idx = s0 + i;
            if idx >= count {
                break;
            }
            let t = i as f64 / RATE as f64;
            let env = (t / 0.008).min(1.0)
                * (-t * 18.0 / len.max(0.05) * 0.35).exp()
                * ((n - i) as f64 / (0.02 * RATE as f64)).min(1.0);
            samples[idx] += env * ((2.0 * PI * freq * t).sin() + 0.25 * (4.0 * PI * freq * t).sin());
        }
    }

    let data_len = (count * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for v in samples {
        let s = (v * VOL * 32_767.0).clamp(-32_767.0, 32_767.0) as i16;
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthesizes_valid_riff_wav_for_all_kinds() {
        for kind in [
            SoundKind::On,
            SoundKind::Off,
            SoundKind::Success,
            SoundKind::Error,
            SoundKind::Queued,
            SoundKind::Shot,
            SoundKind::Ramp,
            SoundKind::Qt10,
            SoundKind::Fuel,
            SoundKind::SrvBad,
            SoundKind::HdrWarn,
        ] {
            let wav = synth_wav(kind);
            assert!(wav.len() > 44);
            assert_eq!(&wav[0..4], b"RIFF");
            assert_eq!(&wav[8..12], b"WAVE");
        }
    }
}
