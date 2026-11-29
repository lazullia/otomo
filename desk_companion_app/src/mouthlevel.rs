//! r53: 声の強さから口の開きを 3 段で決める（`--mouth-voice-level`、既定オフ）。
//!
//! 考え方は myradio（https://github.com/monoradio102/myradio、MIT）の `voiceLevel()` に倣った:
//! 鳴らしている位置のまわりの RMS を、最近の大きさの上限（自動の利得）で割って 0〜1 にし、
//! しきい値で 0（閉じ）〜3（大きく開く）の段に分ける。上げるときと下げるときのしきい値をずらして（ヒステリシス）、
//! 段の境目でぱたぱたしないようにする。コードは写しておらず、考え方だけをこの作りに合わせて書いた（`NOTICE.md`）。

/// 段 0〜3 の口の開き（ParamMouthOpenY）。0 は閉じ。
pub const OPEN_BY_LEVEL: [f32; 4] = [0.0, 0.35, 0.65, 1.0];
/// 段を上げるしきい値（自動の利得で割った後の 0〜1）。`UP[k]` 以上で段 k+1 以上
pub const UP: [f32; 3] = [0.12, 0.35, 0.65];
/// 下げるときはしきい値からこれだけ下がるまで今の段にとどまる
pub const HYST: f32 = 0.06;
/// これより小さい RMS（0〜1、i16 の最大が 1）は無音として閉じる（約 −46 dBFS）
pub const SILENCE: f32 = 0.005;
/// 自動の利得の上限の下限（小さな声や雑音を大きく開きすぎないため。約 −30 dBFS）
pub const PEAK_FLOOR: f32 = 0.03;
/// 上限が下がっていく時定数（秒）
pub const PEAK_DECAY_S: f32 = 1.5;
/// RMS を取る窓（ms。鳴らしている位置を中心に）
pub const WINDOW_MS: u64 = 40;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceLevel {
    peak: f32,
    level: u8,
}

impl Default for VoiceLevel {
    fn default() -> Self {
        Self {
            peak: PEAK_FLOOR,
            level: 0,
        }
    }
}

impl VoiceLevel {
    /// 今の段（0〜3）
    pub fn level(&self) -> u8 {
        self.level
    }

    /// 1 こま進める。`rms` は 0〜1、`dt` は秒。新しい段を返す
    pub fn step(&mut self, rms: f32, dt: f32) -> u8 {
        let rms = if rms.is_finite() { rms.max(0.0) } else { 0.0 };
        self.peak = (self.peak * (-dt.max(0.0) / PEAK_DECAY_S).exp())
            .max(rms)
            .max(PEAK_FLOOR);
        if rms < SILENCE {
            self.level = 0;
            return 0;
        }
        let n = rms / self.peak;
        let mut l = self.level as usize;
        while l < 3 && n >= UP[l] {
            l += 1;
        }
        while l > 0 && n < UP[l - 1] - HYST {
            l -= 1;
        }
        self.level = l as u8;
        self.level
    }

    /// 段に当たる口の開き
    pub fn open(&self) -> f32 {
        OPEN_BY_LEVEL[self.level as usize]
    }
}

/// `samples` の `pos_ms` を中心に `win_ms` の RMS（0〜1）。範囲の外や空なら 0
pub fn rms_at(samples: &[i16], rate: u32, pos_ms: u64, win_ms: u64) -> f32 {
    if rate == 0 || samples.is_empty() {
        return 0.0;
    }
    let center = pos_ms.saturating_mul(rate as u64) / 1000;
    let half = (win_ms * rate as u64 / 2000).max(1);
    let a = center.saturating_sub(half) as usize;
    let b = (center + half).min(samples.len() as u64) as usize;
    if a >= b {
        return 0.0;
    }
    let sq: f64 = samples[a..b].iter().map(|&x| (x as f64) * (x as f64)).sum();
    ((sq / (b - a) as f64).sqrt() / 32768.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    #[test]
    fn silence_closes() {
        let mut v = VoiceLevel::default();
        assert_eq!(v.step(0.0, DT), 0);
        assert_eq!(v.open(), 0.0);
        v.step(0.3, DT);
        assert_eq!(v.level(), 3);
        assert_eq!(v.step(0.001, DT), 0);
    }

    #[test]
    fn loud_opens_fully_and_steps_follow_level() {
        let mut v = VoiceLevel::default();
        // 上限を 0.3 にしておく
        assert_eq!(v.step(0.3, DT), 3);
        assert_eq!(v.open(), 1.0);
        // 0.5 倍 → 段 2、0.2 倍 → 段 1
        assert_eq!(v.step(0.15, DT), 2);
        assert_eq!(v.step(0.06, DT), 1);
    }

    #[test]
    fn hysteresis_holds_near_threshold() {
        let mut v = VoiceLevel::default();
        v.step(0.3, DT);
        v.step(0.15, DT); // 段 2（n≈0.5）
        assert_eq!(v.level(), 2);
        // UP[1]=0.35 を少し下回っても（n≈0.32）段 2 のまま
        assert_eq!(v.step(0.3 * 0.32, DT), 2);
        // HYST を越えて下回れば段 1
        assert_eq!(v.step(0.3 * 0.25, DT), 1);
        // UP[1] を少し下回る値では上がらない
        assert_eq!(v.step(0.3 * 0.33, DT), 1);
    }

    #[test]
    fn auto_gain_follows_quiet_voice() {
        let mut v = VoiceLevel::default();
        v.step(0.5, DT);
        // 5 秒間、小さめの声（0.08）が続くと上限が下がり、段 3 まで開くようになる
        for _ in 0..299 {
            v.step(0.08, DT);
        }
        assert_eq!(v.step(0.08, DT), 3);
    }

    #[test]
    fn peak_floor_keeps_faint_noise_small() {
        let mut v = VoiceLevel::default();
        for _ in 0..599 {
            v.step(0.006, DT);
        }
        // 0.006 / 0.03 = 0.2 → 段 1 まで
        assert_eq!(v.step(0.006, DT), 1);
    }

    #[test]
    fn rms_at_window() {
        let s: Vec<i16> = (0..16_000)
            .map(|i| if i < 8000 { 0 } else { 16384 })
            .collect();
        assert_eq!(rms_at(&s, 16_000, 100, 40), 0.0);
        assert!((rms_at(&s, 16_000, 900, 40) - 0.5).abs() < 1e-3);
        assert_eq!(rms_at(&s, 16_000, 5_000, 40), 0.0);
        assert_eq!(rms_at(&[], 16_000, 0, 40), 0.0);
        assert_eq!(rms_at(&s, 0, 0, 40), 0.0);
    }
}
