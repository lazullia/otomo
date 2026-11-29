//! 口の動きを声に合わせる部分のうち、純粋な計算だけ。
//! (時刻, 母音 / 音量 / 無音) の並びを、時刻ごとの口の形の並び（`LipTrack`）に写す。
//! 声から母音を取り出す方法と精度は未確認（タスク r16 §5 の 17）なので、ここでは入力として受け取るだけ。

use crate::state::{MouthShape, Vowel};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cue {
    /// 母音が分かっているとき。
    Vowel(Vowel),
    /// 音量だけが分かっているとき（0.0〜1.0。1.0 を超える値は 1.0 として扱う）。
    Amplitude(f32),
    /// 無音。
    Silence,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LipEvent {
    pub at_ms: u64,
    pub cue: Cue,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LipSyncError {
    /// 時刻が前の出来事より前（index は並びの位置）。
    Unsorted { index: usize },
    /// 音量が負または数でない。
    BadAmplitude { index: usize },
    /// しきい値が (0, 1] に無い。
    BadThreshold,
}

/// 音量からの写し方。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LipSyncConfig {
    open_threshold: f32,
}

impl LipSyncConfig {
    pub fn new(open_threshold: f32) -> Result<Self, LipSyncError> {
        if open_threshold.is_nan() || open_threshold <= 0.0 || open_threshold > 1.0 {
            return Err(LipSyncError::BadThreshold);
        }
        Ok(Self { open_threshold })
    }

    pub fn open_threshold(&self) -> f32 {
        self.open_threshold
    }

    fn shape_for(&self, cue: Cue) -> MouthShape {
        match cue {
            Cue::Vowel(v) => v.into(),
            Cue::Amplitude(a) if a >= self.open_threshold => MouthShape::Open,
            Cue::Amplitude(_) | Cue::Silence => MouthShape::Closed,
        }
    }
}

impl Default for LipSyncConfig {
    /// 仮置きの値: 0.1 以上で開く。
    fn default() -> Self {
        Self {
            open_threshold: 0.1,
        }
    }
}

/// 時刻ごとの口の形（変わる所だけを持つ）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LipTrack {
    keys: Vec<(u64, MouthShape)>,
}

impl LipTrack {
    pub fn build(events: &[LipEvent], cfg: LipSyncConfig) -> Result<Self, LipSyncError> {
        let mut keys: Vec<(u64, MouthShape)> = Vec::new();
        let mut last_at = 0u64;
        for (index, ev) in events.iter().enumerate() {
            if index > 0 && ev.at_ms < last_at {
                return Err(LipSyncError::Unsorted { index });
            }
            if let Cue::Amplitude(a) = ev.cue {
                if a.is_nan() || a < 0.0 {
                    return Err(LipSyncError::BadAmplitude { index });
                }
            }
            last_at = ev.at_ms;
            let shape = cfg.shape_for(ev.cue);
            match keys.last_mut() {
                // 同じ時刻の出来事は後のものを使う。
                Some((t, s)) if *t == ev.at_ms => *s = shape,
                Some((_, s)) if *s == shape => {}
                _ => keys.push((ev.at_ms, shape)),
            }
        }
        // 同じ時刻の上書きで前と同じ形になった所を詰める。
        keys.dedup_by(|b, a| a.1 == b.1);
        Ok(Self { keys })
    }

    /// その時刻の口の形。最初の出来事より前は閉じる。
    pub fn mouth_at(&self, t_ms: u64) -> MouthShape {
        match self.keys.partition_point(|(at, _)| *at <= t_ms) {
            0 => MouthShape::Closed,
            i => self.keys[i - 1].1,
        }
    }

    pub fn keys(&self) -> &[(u64, MouthShape)] {
        &self.keys
    }

    /// 0 から end_ms まで step_ms ごとに口の形を並べる（表示の部品へ渡す前の確認用）。
    pub fn sample(&self, end_ms: u64, step_ms: u64) -> Vec<(u64, MouthShape)> {
        let step = step_ms.max(1);
        (0..=end_ms / step)
            .map(|i| (i * step, self.mouth_at(i * step)))
            .collect()
    }
}

/// メモリの中の音声（16bit）から、窓ごとの音量（RMS を 0〜1 にしたもの）の出来事を作る。
pub fn amplitude_events(samples: &[i16], sample_rate: u32, window_ms: u64) -> Vec<LipEvent> {
    if sample_rate == 0 || window_ms == 0 || samples.is_empty() {
        return Vec::new();
    }
    let per_window = ((sample_rate as u64 * window_ms) / 1000).max(1) as usize;
    samples
        .chunks(per_window)
        .enumerate()
        .map(|(i, chunk)| {
            let sum_sq: f64 = chunk.iter().map(|&s| (s as f64) * (s as f64)).sum();
            let rms = (sum_sq / chunk.len() as f64).sqrt() / i16::MAX as f64;
            LipEvent {
                at_ms: i as u64 * window_ms,
                cue: Cue::Amplitude(rms.min(1.0) as f32),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(at_ms: u64, cue: Cue) -> LipEvent {
        LipEvent { at_ms, cue }
    }

    #[test]
    fn empty_track_is_closed() {
        let tr = LipTrack::build(&[], LipSyncConfig::default()).unwrap();
        assert_eq!(tr.mouth_at(0), MouthShape::Closed);
        assert_eq!(tr.mouth_at(u64::MAX), MouthShape::Closed);
    }

    #[test]
    fn vowels_map_and_hold_until_next_event() {
        let tr = LipTrack::build(
            &[
                ev(100, Cue::Vowel(Vowel::A)),
                ev(200, Cue::Vowel(Vowel::I)),
                ev(300, Cue::Silence),
            ],
            LipSyncConfig::default(),
        )
        .unwrap();
        assert_eq!(tr.mouth_at(99), MouthShape::Closed);
        assert_eq!(tr.mouth_at(100), MouthShape::A);
        assert_eq!(tr.mouth_at(199), MouthShape::A);
        assert_eq!(tr.mouth_at(200), MouthShape::I);
        assert_eq!(tr.mouth_at(300), MouthShape::Closed);
    }

    #[test]
    fn amplitude_threshold_boundary() {
        let cfg = LipSyncConfig::new(0.5).unwrap();
        let tr = LipTrack::build(
            &[
                ev(0, Cue::Amplitude(0.49)),
                ev(10, Cue::Amplitude(0.5)),
                ev(20, Cue::Amplitude(7.0)),
                ev(30, Cue::Amplitude(0.0)),
            ],
            cfg,
        )
        .unwrap();
        assert_eq!(tr.mouth_at(0), MouthShape::Closed);
        assert_eq!(tr.mouth_at(10), MouthShape::Open);
        assert_eq!(tr.mouth_at(20), MouthShape::Open);
        assert_eq!(tr.mouth_at(30), MouthShape::Closed);
        // 変わる所だけが残る
        assert_eq!(
            tr.keys(),
            &[
                (0, MouthShape::Closed),
                (10, MouthShape::Open),
                (30, MouthShape::Closed)
            ]
        );
    }

    #[test]
    fn same_time_last_one_wins_and_dedups() {
        let tr = LipTrack::build(
            &[
                ev(0, Cue::Vowel(Vowel::O)),
                ev(10, Cue::Vowel(Vowel::E)),
                ev(10, Cue::Vowel(Vowel::O)),
            ],
            LipSyncConfig::default(),
        )
        .unwrap();
        assert_eq!(tr.keys(), &[(0, MouthShape::O)]);
    }

    #[test]
    fn rejects_unsorted_and_bad_amplitude() {
        let cfg = LipSyncConfig::default();
        assert_eq!(
            LipTrack::build(&[ev(10, Cue::Silence), ev(5, Cue::Silence)], cfg),
            Err(LipSyncError::Unsorted { index: 1 })
        );
        assert_eq!(
            LipTrack::build(&[ev(0, Cue::Amplitude(f32::NAN))], cfg),
            Err(LipSyncError::BadAmplitude { index: 0 })
        );
        assert_eq!(
            LipTrack::build(&[ev(0, Cue::Amplitude(-0.1))], cfg),
            Err(LipSyncError::BadAmplitude { index: 0 })
        );
    }

    #[test]
    fn config_rejects_bad_threshold() {
        assert_eq!(LipSyncConfig::new(0.0), Err(LipSyncError::BadThreshold));
        assert_eq!(LipSyncConfig::new(1.5), Err(LipSyncError::BadThreshold));
        assert_eq!(
            LipSyncConfig::new(f32::NAN),
            Err(LipSyncError::BadThreshold)
        );
        assert!(LipSyncConfig::new(1.0).is_ok());
    }

    #[test]
    fn sample_walks_the_track() {
        let tr =
            LipTrack::build(&[ev(50, Cue::Vowel(Vowel::U))], LipSyncConfig::default()).unwrap();
        assert_eq!(
            tr.sample(100, 50),
            vec![
                (0, MouthShape::Closed),
                (50, MouthShape::U),
                (100, MouthShape::U)
            ]
        );
        assert_eq!(tr.sample(0, 0), vec![(0, MouthShape::Closed)]);
    }

    #[test]
    fn amplitude_events_from_in_memory_samples() {
        // 1000Hz で 10ms 窓 = 10 サンプル。前半は無音、後半は最大。
        let mut samples = vec![0i16; 10];
        samples.extend(std::iter::repeat_n(i16::MAX, 10));
        let evs = amplitude_events(&samples, 1000, 10);
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[0], ev(0, Cue::Amplitude(0.0)));
        assert_eq!(evs[1], ev(10, Cue::Amplitude(1.0)));
        let tr = LipTrack::build(&evs, LipSyncConfig::default()).unwrap();
        assert_eq!(tr.mouth_at(5), MouthShape::Closed);
        assert_eq!(tr.mouth_at(15), MouthShape::Open);
    }

    #[test]
    fn amplitude_events_edge_inputs() {
        assert!(amplitude_events(&[], 1000, 10).is_empty());
        assert!(amplitude_events(&[1, 2], 0, 10).is_empty());
        assert!(amplitude_events(&[1, 2], 1000, 0).is_empty());
        // 窓より短い入力は 1 つの出来事
        assert_eq!(amplitude_events(&[i16::MIN], 1000, 10).len(), 1);
    }
}
