//! 最小の WAV 読み（PCM 16bit。複数チャンネルは最初のチャンネル）。メモリの中だけで扱う。

use desk_companion_proto::audio::AudioBuffer;

pub fn parse_wav16(b: &[u8]) -> Option<AudioBuffer> {
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return None;
    }
    let (mut i, mut ch, mut rate, mut bits) = (12usize, 1usize, 0u32, 16u16);
    while i + 8 <= b.len() {
        let size = u32::from_le_bytes(b[i + 4..i + 8].try_into().ok()?) as usize;
        let body = i + 8;
        if &b[i..i + 4] == b"fmt " && body + 16 <= b.len() {
            ch = u16::from_le_bytes(b[body + 2..body + 4].try_into().ok()?) as usize;
            rate = u32::from_le_bytes(b[body + 4..body + 8].try_into().ok()?);
            bits = u16::from_le_bytes(b[body + 14..body + 16].try_into().ok()?);
        } else if &b[i..i + 4] == b"data" {
            if bits != 16 || rate == 0 {
                return None;
            }
            let end = (body + size).min(b.len());
            let s = b[body..end]
                .chunks_exact(2 * ch.max(1))
                .map(|f| i16::from_le_bytes([f[0], f[1]]))
                .collect();
            return Some(AudioBuffer::new(rate, s));
        }
        i = body + size + (size & 1);
    }
    None
}

/// r162: PCM 16bit・1ch の WAV にする（`companion asr-eval` がオーナーの手元の置き場に書くときだけ使う）
pub fn encode_wav16(a: &AudioBuffer) -> Vec<u8> {
    let rate = a.sample_rate();
    let data = (a.samples().len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + data as usize);
    v.extend(b"RIFF");
    v.extend((36 + data).to_le_bytes());
    v.extend(b"WAVEfmt ");
    v.extend(16u32.to_le_bytes());
    v.extend(1u16.to_le_bytes());
    v.extend(1u16.to_le_bytes());
    v.extend(rate.to_le_bytes());
    v.extend((rate * 2).to_le_bytes());
    v.extend(2u16.to_le_bytes());
    v.extend(16u16.to_le_bytes());
    v.extend(b"data");
    v.extend(data.to_le_bytes());
    for s in a.samples() {
        v.extend(s.to_le_bytes());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(rate: u32, ch: u16, bits: u16, data: &[i16]) -> Vec<u8> {
        let mut v = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        v.extend(16u32.to_le_bytes());
        v.extend(1u16.to_le_bytes());
        v.extend(ch.to_le_bytes());
        v.extend(rate.to_le_bytes());
        v.extend((rate * ch as u32 * 2).to_le_bytes());
        v.extend((ch * 2).to_le_bytes());
        v.extend(bits.to_le_bytes());
        v.extend(b"data");
        v.extend(((data.len() * 2) as u32).to_le_bytes());
        for s in data {
            v.extend(s.to_le_bytes());
        }
        v
    }

    #[test]
    fn mono_and_stereo() {
        let a = parse_wav16(&wav(16_000, 1, 16, &[1, -2, 3])).unwrap();
        assert_eq!(
            (a.sample_rate(), a.samples().to_vec()),
            (16_000, vec![1, -2, 3])
        );
        let b = parse_wav16(&wav(48_000, 2, 16, &[1, 9, 2, 9])).unwrap();
        assert_eq!(b.samples(), &[1, 2]);
    }

    #[test]
    fn encode_roundtrip() {
        let a = AudioBuffer::new(16_000, vec![0, 1, -1, i16::MAX, i16::MIN]);
        let b = encode_wav16(&a);
        assert_eq!(b.len(), 44 + 10);
        assert_eq!(parse_wav16(&b).unwrap(), a);
    }

    #[test]
    fn rejects_other() {
        assert!(parse_wav16(b"nope").is_none());
        assert!(parse_wav16(&wav(16_000, 1, 8, &[1])).is_none());
    }
}
