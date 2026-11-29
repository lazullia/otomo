//! 届いた分の声から口の並び（LipTrack）を作り直す。声はメモリの中だけで持ち、`wipe` で 0 にして消す。
//! r170: 再生位置より前の標本は、口の並びを残して捨てる（返事の全文を持ち続けない）。

use desk_companion_proto::lipsync::{LipEvent, LipSyncConfig, LipTrack};
use desk_companion_proto::vowel::{analyze, VowelConfig};

#[derive(Debug, Default)]
pub struct StreamLip {
    samples: Vec<i16>,
    /// 捨てた先頭の標本数（通算の長さ・出来事の時刻は始めから数える）
    origin: usize,
    rate: u32,
    /// 母音の取り出しの設定（r11: 声の主に合わせた倍率・母音ごとの基準・揃える窓。既定で r5 と同じ）
    pub cfg: VowelConfig,
    /// 捨てる前に確定した口の出来事（再生位置より前）
    prefix: Vec<LipEvent>,
}

impl StreamLip {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_scale(scale: f32) -> Self {
        Self::with_config(VowelConfig {
            scale,
            ..VowelConfig::default()
        })
    }

    pub fn with_config(cfg: VowelConfig) -> Self {
        Self {
            cfg,
            ..Self::default()
        }
    }

    pub fn push(&mut self, s: &[i16], rate: u32) {
        if rate != 0 {
            self.rate = rate;
        }
        self.samples.extend_from_slice(s);
    }

    pub fn duration_ms(&self) -> u64 {
        if self.rate == 0 {
            0
        } else {
            (self.origin as u64 + self.samples.len() as u64) * 1000 / self.rate as u64
        }
    }

    fn origin_ms(&self) -> u64 {
        if self.rate == 0 {
            0
        } else {
            self.origin as u64 * 1000 / self.rate as u64
        }
    }

    /// 残している標本から、原点を足した出来事。
    fn tail_events(&self) -> Vec<LipEvent> {
        if self.rate == 0 || self.samples.is_empty() {
            return Vec::new();
        }
        let off = self.origin_ms();
        analyze(&self.samples, self.rate, self.cfg)
            .into_iter()
            .map(|mut e| {
                e.at_ms = e.at_ms.saturating_add(off);
                e
            })
            .collect()
    }

    /// 今までの分の口の並び。
    pub fn track(&self) -> LipTrack {
        if self.rate == 0 && self.prefix.is_empty() {
            return LipTrack::default();
        }
        let mut ev = self.prefix.clone();
        ev.extend(self.tail_events());
        if ev.is_empty() {
            return LipTrack::default();
        }
        LipTrack::build(&ev, LipSyncConfig::default()).unwrap_or_default()
    }

    /// r53: 鳴らしている位置 `pos_ms` のまわりの RMS（0〜1。`--mouth-voice-level` のときだけ使う）
    pub fn rms_at(&self, pos_ms: u64) -> f32 {
        let rel = pos_ms.saturating_sub(self.origin_ms());
        crate::mouthlevel::rms_at(
            &self.samples,
            self.rate,
            rel,
            crate::mouthlevel::WINDOW_MS,
        )
    }

    /// r170: 再生位置より前の標本を、口の出来事を残して捨てる（窓と RMS の幅は残す）。
    pub fn release_before(&mut self, pos_ms: u64) {
        if self.rate == 0 || self.samples.is_empty() {
            return;
        }
        let keep_ms = self
            .cfg
            .window_ms
            .max(crate::mouthlevel::WINDOW_MS)
            .saturating_add(self.cfg.window_ms.saturating_mul(self.cfg.smooth as u64 + 1));
        let cut_ms = pos_ms.saturating_sub(keep_ms);
        let cut = (cut_ms * self.rate as u64 / 1000) as usize;
        let drop = cut.saturating_sub(self.origin);
        if drop == 0 {
            return;
        }
        let n = drop.min(self.samples.len());
        if n == 0 {
            return;
        }
        // 捨てる区間の出来事を prefix に移す（残す側の分析と時刻が重ならないように、切りは窓の境界へ）
        let per = ((self.rate as u64 * self.cfg.window_ms) / 1000).max(1) as usize;
        let n = (n / per) * per;
        if n == 0 {
            return;
        }
        let off = self.origin_ms();
        let head = &self.samples[..n];
        let mut ev = analyze(head, self.rate, self.cfg);
        for e in &mut ev {
            e.at_ms = e.at_ms.saturating_add(off);
        }
        self.prefix.extend(ev);
        self.samples[..n].fill(0);
        self.samples.drain(..n);
        self.origin += n;
        let slack = (self.rate as usize).max(1);
        let want = self.samples.len().saturating_add(slack);
        if self.samples.capacity() > want.saturating_mul(2) && self.samples.capacity() > want + slack
        {
            self.samples.shrink_to(want);
        }
    }

    pub fn wipe(&mut self) {
        self.samples.iter_mut().for_each(|x| *x = 0);
        self.samples.clear();
        self.samples.shrink_to_fit();
        self.origin = 0;
        self.prefix.clear();
        self.prefix.shrink_to_fit();
    }

    #[cfg(test)]
    pub fn sample_capacity(&self) -> usize {
        self.samples.capacity()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use desk_companion_proto::state::{MouthShape, Vowel};
    use desk_companion_proto::vowel::synth_vowel;

    #[test]
    fn grows_with_pushed_audio() {
        let mut l = StreamLip::new();
        assert!(l.track().keys().is_empty());
        let a = synth_vowel(Vowel::A, 120.0, 16_000, 300);
        l.push(&a[..2400], 16_000);
        let first = l.track();
        l.push(&a[2400..], 16_000);
        let all = l.track();
        assert_eq!(l.duration_ms(), 300);
        assert!(all.keys().iter().any(|(_, m)| *m == MouthShape::A));
        assert!(first.keys().len() <= all.keys().len() + 1);
        l.wipe();
        assert_eq!(l.duration_ms(), 0);
        assert_eq!(l.sample_capacity(), 0);
    }

    #[test]
    fn release_before_keeps_duration_and_track_and_shrinks() {
        let mut l = StreamLip::new();
        let a = synth_vowel(Vowel::A, 120.0, 16_000, 400);
        let i = synth_vowel(Vowel::I, 120.0, 16_000, 400);
        let mut all = a.clone();
        all.extend_from_slice(&i);
        l.push(&all, 16_000);
        assert_eq!(l.duration_ms(), 800);
        let before = l.track();
        let cap0 = l.sample_capacity();
        // 後半を残し、前半を捨てる（窓 30 ms + RMS 40 ms は残す）
        l.release_before(500);
        assert_eq!(l.duration_ms(), 800);
        assert!(l.sample_capacity() < cap0 || l.samples_len() < all.len());
        assert!(l.samples_len() < all.len());
        // 捨てたあとも、同じ時刻の口の形は同じ
        let after = l.track();
        for t in (0..=800).step_by(30) {
            assert_eq!(
                before.mouth_at(t),
                after.mouth_at(t),
                "t={t} before={:?} after={:?}",
                before.mouth_at(t),
                after.mouth_at(t)
            );
        }
        l.wipe();
        assert_eq!(l.sample_capacity(), 0);
        assert_eq!(l.duration_ms(), 0);
    }

    impl StreamLip {
        fn samples_len(&self) -> usize {
            self.samples.len()
        }
    }
}
