//! 音声をメモリの中だけで持つ型と、音声の出口・入口・聞き取りの継ぎ目（seam）。
//!
//! DC-ADR-3: 音声は入力も出力もメモリの中だけで扱い、ファイルに書く経路を作らない。
//! このモジュールはファイルや通信の API を使わない（`std::fs`・`std::net` を使っていない）。
//!
//! 継ぎ目（trait）の本物の実装（Mac のスピーカー・マイク・OS の音声認識）は箱では書いて確かめられない。
//! ここに実装しているのはテスト用のメモリの中の偽物だけ（README の「Mac で確認が必要」を参照）。

/// 16bit の音声（モノラル）。メモリの中だけ。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AudioBuffer {
    sample_rate: u32,
    samples: Vec<i16>,
}

impl AudioBuffer {
    pub fn new(sample_rate: u32, samples: Vec<i16>) -> Self {
        Self {
            sample_rate,
            samples,
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn samples(&self) -> &[i16] {
        &self.samples
    }

    pub fn duration_ms(&self) -> u64 {
        if self.sample_rate == 0 {
            return 0;
        }
        self.samples.len() as u64 * 1000 / self.sample_rate as u64
    }

    /// 中身を 0 で上書きしてから空にする（使い終わった音声を残さないため）。
    pub fn wipe(&mut self) {
        for s in self.samples.iter_mut() {
            *s = 0;
        }
        self.samples.clear();
    }

    /// 線形補間で標本化周波数を変える（メモリの中だけ）。
    pub fn resampled(&self, to_rate: u32) -> AudioBuffer {
        if self.sample_rate == 0 || to_rate == 0 || self.samples.is_empty() {
            return AudioBuffer {
                sample_rate: to_rate,
                samples: Vec::new(),
            };
        }
        if to_rate == self.sample_rate {
            return self.clone();
        }
        let n_out = (self.samples.len() as u64 * to_rate as u64 / self.sample_rate as u64) as usize;
        let step = self.sample_rate as f64 / to_rate as f64;
        let last = self.samples.len() - 1;
        let samples = (0..n_out)
            .map(|i| {
                let pos = i as f64 * step;
                let j = (pos.floor() as usize).min(last);
                let k = (j + 1).min(last);
                let frac = pos - j as f64;
                (self.samples[j] as f64 * (1.0 - frac) + self.samples[k] as f64 * frac).round()
                    as i16
            })
            .collect();
        AudioBuffer {
            sample_rate: to_rate,
            samples,
        }
    }

    /// 続けてつなぐ（同じ標本化周波数のときだけ）。
    pub fn append(&mut self, other: &AudioBuffer) -> bool {
        if other.sample_rate != self.sample_rate {
            return false;
        }
        self.samples.extend_from_slice(&other.samples);
        true
    }

    /// 確かめ用の音: 指定の周波数の正弦波を、オン / オフの区間で並べる（純粋な計算）。
    pub fn tone_bursts(sample_rate: u32, freq_hz: f32, pattern_ms: &[(u64, bool)]) -> Self {
        let mut samples = Vec::new();
        let mut n: u64 = 0;
        for &(len_ms, on) in pattern_ms {
            let count = sample_rate as u64 * len_ms / 1000;
            for _ in 0..count {
                let v = if on && sample_rate > 0 {
                    let t = n as f32 / sample_rate as f32;
                    (t * freq_hz * std::f32::consts::TAU).sin() * 0.6 * i16::MAX as f32
                } else {
                    0.0
                };
                samples.push(v as i16);
                n += 1;
            }
        }
        Self {
            sample_rate,
            samples,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioError {
    /// 機器や OS の呼び出しが使えない（偽物で試すためのもの）。
    Unavailable,
    /// 聞き取れなかった。
    NotRecognized,
}

/// 継ぎ目: 作った音声を出す（本物は Mac 側。未実装）。
pub trait AudioOut {
    fn play(&mut self, buf: &AudioBuffer) -> Result<(), AudioError>;
}

/// 継ぎ目: 入力の音声を取る（本物は Mac のマイク。未実装）。
pub trait AudioIn {
    /// 次の塊。終わりなら None。
    fn next_chunk(&mut self) -> Option<AudioBuffer>;
}

/// 継ぎ目: 聞き取り（声を文にする。本物は OS の音声認識。未実装）。外へ出してよいのは文だけ（K3）。
pub trait SpeechRecognizer {
    fn recognize(&mut self, buf: &AudioBuffer) -> Result<String, AudioError>;
}

/// 偽物: 渡された音声の長さだけを数える（中身は持たない）。
#[derive(Debug, Default)]
pub struct MemoryAudioOut {
    pub played: Vec<u64>,
    pub fail: bool,
}

impl AudioOut for MemoryAudioOut {
    fn play(&mut self, buf: &AudioBuffer) -> Result<(), AudioError> {
        if self.fail {
            return Err(AudioError::Unavailable);
        }
        self.played.push(buf.duration_ms());
        Ok(())
    }
}

/// 偽物: 先に積んだ塊を順に返す。
#[derive(Debug, Default)]
pub struct QueueAudioIn {
    chunks: std::collections::VecDeque<AudioBuffer>,
}

impl QueueAudioIn {
    pub fn new(chunks: Vec<AudioBuffer>) -> Self {
        Self {
            chunks: chunks.into(),
        }
    }
}

impl AudioIn for QueueAudioIn {
    fn next_chunk(&mut self) -> Option<AudioBuffer> {
        self.chunks.pop_front()
    }
}

/// 偽物: 音が入っていれば決めておいた文を返し、無音なら聞き取れないとする。
#[derive(Debug)]
pub struct ScriptedRecognizer {
    pub reply: String,
}

impl SpeechRecognizer for ScriptedRecognizer {
    fn recognize(&mut self, buf: &AudioBuffer) -> Result<String, AudioError> {
        if buf.samples().iter().any(|&s| s != 0) {
            Ok(self.reply.clone())
        } else {
            Err(AudioError::NotRecognized)
        }
    }
}

/// 入力の塊を順に聞き取り、文だけを返す。使った音声は消す（DC-ADR-3）。
pub fn transcribe_all<I: AudioIn, R: SpeechRecognizer>(input: &mut I, rec: &mut R) -> Vec<String> {
    let mut out = Vec::new();
    while let Some(mut chunk) = input.next_chunk() {
        if let Ok(text) = rec.recognize(&chunk) {
            out.push(text);
        }
        chunk.wipe();
    }
    out
}

/// 少しずつ届く音（作りながらの声）を、続けて線形補間で別の標本化周波数にする（r5）。
/// 塊の境目でも位置を持ち越すので、まとめて `resampled` したときとほぼ同じ並びになる。
#[derive(Debug, Clone)]
pub struct StreamResampler {
    from: u32,
    to: u32,
    /// 次に出す標本の、入力の中の位置（今までに受け取った全体の先頭から数える）。
    pos: f64,
    /// 受け取った標本の数の合計。
    consumed: u64,
    /// 前の塊の最後の標本（境目の補間用）。
    last: Option<i16>,
}

impl StreamResampler {
    pub fn new(from: u32, to: u32) -> Self {
        Self {
            from: from.max(1),
            to: to.max(1),
            pos: 0.0,
            consumed: 0,
            last: None,
        }
    }

    /// 1 つの塊を変換して返す（-1.0〜1.0 の f32）。
    pub fn push(&mut self, chunk: &[i16]) -> Vec<f32> {
        let step = self.from as f64 / self.to as f64;
        let base = self.consumed as f64; // この塊の先頭の位置
        let get = |idx: i64, last: Option<i16>| -> Option<f64> {
            if idx < base as i64 {
                last.map(|v| v as f64)
            } else {
                chunk.get((idx - base as i64) as usize).map(|v| *v as f64)
            }
        };
        let mut out = Vec::new();
        let end = base + chunk.len() as f64;
        while self.pos + 1.0 < end {
            let j = self.pos.floor() as i64;
            let frac = self.pos - j as f64;
            let (Some(a), Some(b)) = (get(j, self.last), get(j + 1, self.last)) else {
                break;
            };
            out.push(((a * (1.0 - frac) + b * frac) / i16::MAX as f64) as f32);
            self.pos += step;
        }
        self.consumed += chunk.len() as u64;
        if let Some(v) = chunk.last() {
            self.last = Some(*v);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn stream_resampler_matches_whole() {
        let src: Vec<i16> = (0..2205)
            .map(|i| ((i as f32 * 0.05).sin() * 10000.0) as i16)
            .collect();
        let whole = super::AudioBuffer::new(22_050, src.clone()).resampled(48_000);
        let mut r = super::StreamResampler::new(22_050, 48_000);
        let mut got = Vec::new();
        for c in src.chunks(301) {
            got.extend(r.push(c));
        }
        // 最後の 1 標本ぶんの補間は次の塊を待つので、少しだけ短い
        assert!(got.len() + 3 >= whole.samples().len() && got.len() <= whole.samples().len());
        for (a, b) in got.iter().zip(whole.samples()) {
            assert!((a * i16::MAX as f32 - *b as f32).abs() <= 2.0);
        }
    }

    use super::*;

    #[test]
    fn duration_and_zero_rate() {
        assert_eq!(AudioBuffer::new(1000, vec![0; 250]).duration_ms(), 250);
        assert_eq!(AudioBuffer::new(0, vec![0; 250]).duration_ms(), 0);
    }

    #[test]
    fn resample_keeps_duration_and_shape() {
        let b = AudioBuffer::new(16_000, (0..1_600).map(|i| (i % 100) as i16 * 100).collect());
        let up = b.resampled(48_000);
        assert_eq!(up.sample_rate(), 48_000);
        assert_eq!(up.samples().len(), 4_800);
        assert_eq!(up.duration_ms(), b.duration_ms());
        assert_eq!(up.samples()[0], 0);
        assert_eq!(up.samples()[3], 100); // 元の 1 番目
        let down = up.resampled(16_000);
        assert_eq!(down.samples().len(), 1_600);
        assert_eq!(b.resampled(16_000), b);
        assert!(AudioBuffer::new(0, vec![1])
            .resampled(8_000)
            .samples()
            .is_empty());
    }

    #[test]
    fn append_requires_same_rate() {
        let mut a = AudioBuffer::new(1_000, vec![1, 2]);
        assert!(a.append(&AudioBuffer::new(1_000, vec![3])));
        assert!(!a.append(&AudioBuffer::new(2_000, vec![4])));
        assert_eq!(a.samples(), &[1, 2, 3]);
    }

    #[test]
    fn wipe_clears() {
        let mut b = AudioBuffer::new(8000, vec![5; 10]);
        b.wipe();
        assert!(b.samples().is_empty());
    }

    #[test]
    fn tone_bursts_layout() {
        let b = AudioBuffer::tone_bursts(1000, 100.0, &[(10, false), (20, true)]);
        assert_eq!(b.samples().len(), 30);
        assert!(b.samples()[..10].iter().all(|&s| s == 0));
        assert!(b.samples()[10..].iter().any(|&s| s != 0));
    }

    #[test]
    fn fake_out_records_or_fails() {
        let mut out = MemoryAudioOut::default();
        out.play(&AudioBuffer::new(1000, vec![0; 100])).unwrap();
        assert_eq!(out.played, vec![100]);
        out.fail = true;
        assert_eq!(
            out.play(&AudioBuffer::default()),
            Err(AudioError::Unavailable)
        );
    }

    #[test]
    fn transcribe_returns_text_only_and_skips_silence() {
        let mut input = QueueAudioIn::new(vec![
            AudioBuffer::new(1000, vec![0; 10]),
            AudioBuffer::new(1000, vec![3; 10]),
        ]);
        let mut rec = ScriptedRecognizer {
            reply: "こんにちは".to_string(),
        };
        assert_eq!(
            transcribe_all(&mut input, &mut rec),
            vec!["こんにちは".to_string()]
        );
        assert!(input.next_chunk().is_none());
    }
}
