//! 声から母音と音量を取り出す部分（std だけ。純粋な計算）。
//!
//! - `synth_vowel`: 確かめ用に、母音の声をメモリの中で合成する（パルス列を共鳴の 3 段に通す）
//! - `analyze`: 窓ごとに音量（RMS）を出し、声があれば LPC で第 1・第 2 フォルマントを推し量り、
//!   いちばん近い日本語の母音を選ぶ。結果は `lipsync::LipEvent` の並び
//!
//! 母音の基準のフォルマントの値は、成人の日本語の母音のおおよその値として作業者が置いた仮置き。
//! 実際の声（オーナーの声・作った声）で合うかは未確認。

use crate::lipsync::{Cue, LipEvent};
use crate::state::Vowel;

/// 母音ごとの基準 (F1, F2)（Hz。仮置き）。
pub const REFERENCE: [(Vowel, f32, f32); 5] = [
    (Vowel::A, 800.0, 1200.0),
    (Vowel::I, 300.0, 2300.0),
    (Vowel::U, 350.0, 1400.0),
    (Vowel::E, 500.0, 1900.0),
    (Vowel::O, 500.0, 850.0),
];

pub fn reference(v: Vowel) -> (f32, f32) {
    let r = REFERENCE
        .iter()
        .find(|r| r.0 == v)
        .expect("all vowels listed");
    (r.1, r.2)
}

/// 2 次の共鳴（フォルマント 1 つ分）。
struct Resonator {
    a: f32,
    b: f32,
    c: f32,
    y1: f32,
    y2: f32,
}

impl Resonator {
    fn new(freq: f32, bw: f32, sr: f32) -> Self {
        let t = 1.0 / sr;
        let c = -(-2.0 * std::f32::consts::PI * bw * t).exp();
        let b = 2.0
            * (-std::f32::consts::PI * bw * t).exp()
            * (2.0 * std::f32::consts::PI * freq * t).cos();
        let a = 1.0 - b - c;
        Self {
            a,
            b,
            c,
            y1: 0.0,
            y2: 0.0,
        }
    }
    fn step(&mut self, x: f32) -> f32 {
        let y = self.a * x + self.b * self.y1 + self.c * self.y2;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// 確かめ用の母音の合成。f1・f2 は Hz、f0 は声の高さ。最大の振幅を `peak`（0〜1）にそろえる。
pub fn synth_formants(f1: f32, f2: f32, f0: f32, sample_rate: u32, ms: u64, peak: f32) -> Vec<i16> {
    let sr = sample_rate as f32;
    let n = (sample_rate as u64 * ms / 1000) as usize;
    if n == 0 || sr <= 0.0 || f0 <= 0.0 {
        return vec![0; n];
    }
    let mut rs = [
        Resonator::new(f1, 80.0, sr),
        Resonator::new(f2, 100.0, sr),
        Resonator::new(2800.0, 150.0, sr),
    ];
    let period = sr / f0;
    let mut next_pulse = 0.0f32;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let x = if i as f32 >= next_pulse {
            next_pulse += period;
            1.0
        } else {
            0.0
        };
        // 共鳴は直列。
        let mut y = x;
        for r in rs.iter_mut() {
            y = r.step(y);
        }
        out.push(y);
    }
    let max = out.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    let scale = if max > 0.0 {
        peak.clamp(0.0, 1.0) * i16::MAX as f32 / max
    } else {
        0.0
    };
    out.into_iter().map(|v| (v * scale) as i16).collect()
}

/// 基準の値で母音を合成する。
pub fn synth_vowel(v: Vowel, f0: f32, sample_rate: u32, ms: u64) -> Vec<i16> {
    let (f1, f2) = reference(v);
    synth_formants(f1, f2, f0, sample_rate, ms, 0.6)
}

/// 取り出しの設定（値は仮置き）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VowelConfig {
    /// 窓の長さ（ms）。窓は重ねない。
    pub window_ms: u64,
    /// この RMS（0〜1）未満は無音。
    pub silence_rms: f32,
    /// 基準からの距離（対数の周波数の空間）がこれを超えたら母音を決めず、音量だけを返す。
    pub max_distance: f32,
    /// 声の主に合わせて基準のフォルマントを何倍にするか（1.0 で r2〜r5 と同じ）。`estimate_scale` で推し量る。
    pub scale: f32,
    /// r11: 声の主ごとの母音の基準 (F1, F2)（あ・い・う・え・お の順）。あれば `scale` の代わりにこれと比べる。`calibrate_refs` で作る。
    pub refs: Option<VowelRefs>,
    /// r11: 母音の決まった窓を、前後 `smooth` 窓の中でいちばん多い母音に揃える（0 で r10 と同じ。移り変わりの短い取り違いを減らす）。
    pub smooth: usize,
}

/// r11: 母音ごとの基準 (F1, F2)（Hz）。並びは `REFERENCE` と同じ あ・い・う・え・お。
pub type VowelRefs = [(f32, f32); 5];

impl Default for VowelConfig {
    fn default() -> Self {
        Self {
            window_ms: 30,
            silence_rms: 0.02,
            max_distance: 0.45,
            scale: 1.0,
            refs: None,
            smooth: 0,
        }
    }
}

/// 倍率を掛けた既定の基準。
pub fn scaled_refs(scale: f32) -> VowelRefs {
    let mut r = [(0.0, 0.0); 5];
    for (i, x) in REFERENCE.iter().enumerate() {
        r[i] = (x.1 * scale, x.2 * scale);
    }
    r
}

fn vowel_index(v: Vowel) -> usize {
    REFERENCE
        .iter()
        .position(|r| r.0 == v)
        .expect("all vowels listed")
}

fn log_dist(f1: f32, f2: f32, r: (f32, f32)) -> f32 {
    let a = (f1 / r.0).ln();
    let b = (f2 / r.1).ln();
    (a * a + b * b).sqrt()
}

/// 基準の組 `refs` でいちばん近い母音と距離。
pub fn classify_refs(f1: f32, f2: f32, refs: &VowelRefs) -> (Vowel, f32) {
    REFERENCE
        .iter()
        .enumerate()
        .map(|(i, r)| (r.0, log_dist(f1, f2, refs[i])))
        .min_by(|x, y| x.1.total_cmp(&y.1))
        .expect("non-empty")
}

/// 設定に合わせて分ける（`refs` があればそれ、無ければ倍率を掛けた既定の基準）。
pub fn classify_cfg(f1: f32, f2: f32, cfg: &VowelConfig) -> (Vowel, f32) {
    match &cfg.refs {
        Some(r) => classify_refs(f1, f2, r),
        None => classify_scaled(f1, f2, cfg.scale),
    }
}

/// r11: 合わせ用の声 `samples` と、その正解の母音の並び `truth`（同じ母音の続きは 1 つにまとめる）から、
/// 声の主ごとの母音の基準を作る。初めは `scaled_refs(scale)`。声のある窓を前から順に正解の母音へ割り当て
/// （1 つの母音に 1 窓以上、順を崩さない。動的計画法）、母音ごとの中央の値を新しい基準にする（`iters` 回くり返す）。
/// 合わせ用の声に無い母音と、初めの基準から `max_shift`（対数の距離）より離れた母音は、初めの基準のまま。
/// 声のある窓が正解の母音の数の 3 倍に満たなければ None。
pub fn calibrate_refs(
    samples: &[i16],
    sample_rate: u32,
    truth: &[Vowel],
    scale: f32,
    iters: usize,
    max_shift: f32,
) -> Option<VowelRefs> {
    let fs: Vec<(f32, f32)> = analyze_frames(samples, sample_rate, VowelConfig::default())
        .iter()
        .filter_map(|f| f.formants)
        .collect();
    calibrate_refs_from(&fs, truth, scale, iters, max_shift)
}

/// `calibrate_refs` の中身（推し量った F1・F2 の並びから）。
pub fn calibrate_refs_from(
    fs: &[(f32, f32)],
    truth: &[Vowel],
    scale: f32,
    iters: usize,
    max_shift: f32,
) -> Option<VowelRefs> {
    let mut t: Vec<Vowel> = Vec::new();
    for &v in truth {
        if t.last() != Some(&v) {
            t.push(v);
        }
    }
    let (n, k) = (fs.len(), t.len());
    if k == 0 || n < 3 * k {
        return None;
    }
    let init = scaled_refs(scale);
    let mut refs = init;
    for _ in 0..iters.max(1) {
        // 正解の j 番目の母音に、続いた窓 s..=e を割り当てる（1 つの区切りは `min_len` 窓以上）。区切りの距離の和が最小の割り当てを探す
        let min_len = (n / (3 * k)).max(1);
        let cost = |i: usize, j: usize, r: &VowelRefs| {
            log_dist(fs[i].0, fs[i].1, r[vowel_index(t[j])]).min(0.8)
        };
        let mut pre = vec![0.0f32; k * (n + 1)];
        for j in 0..k {
            for i in 0..n {
                pre[j * (n + 1) + i + 1] = pre[j * (n + 1) + i] + cost(i, j, &refs);
            }
        }
        let seg = |j: usize, s0: usize, e: usize| pre[j * (n + 1) + e + 1] - pre[j * (n + 1) + s0];
        let inf = f32::INFINITY;
        // dp[j][e]: 正解 0..=j を窓 0..=e に割り当てた最小（j 番目は e で終わる）。start[j][e]: その区切りの始まり
        let mut dp = vec![inf; k * n];
        let mut start = vec![0usize; k * n];
        for (e, d) in dp.iter_mut().enumerate().take(n) {
            if e + 1 >= min_len {
                *d = seg(0, 0, e);
            }
        }
        for j in 1..k {
            for e in 0..n {
                let mut best = inf;
                let mut bs = 0;
                for s0 in (j * min_len)..=(e + 1).saturating_sub(min_len) {
                    let prev = dp[(j - 1) * n + s0 - 1];
                    if prev.is_finite() {
                        let c = prev + seg(j, s0, e);
                        if c < best {
                            best = c;
                            bs = s0;
                        }
                    }
                }
                dp[j * n + e] = best;
                start[j * n + e] = bs;
            }
        }
        if !dp[(k - 1) * n + n - 1].is_finite() {
            return None;
        }
        let mut assign = vec![0usize; n];
        let mut e = n - 1;
        for j in (0..k).rev() {
            let s0 = if j == 0 { 0 } else { start[j * n + e] };
            for x in assign.iter_mut().take(e + 1).skip(s0) {
                *x = j;
            }
            if j > 0 {
                e = s0 - 1;
            }
        }
        let mut next = init;
        for (vi, slot) in next.iter_mut().enumerate() {
            let mut a: Vec<f32> = Vec::new();
            let mut b: Vec<f32> = Vec::new();
            for i in 0..n {
                if vowel_index(t[assign[i]]) == vi {
                    a.push(fs[i].0);
                    b.push(fs[i].1);
                }
            }
            if a.len() >= 2 {
                a.sort_by(f32::total_cmp);
                b.sort_by(f32::total_cmp);
                let m = (a[a.len() / 2], b[b.len() / 2]);
                if log_dist(m.0, m.1, init[vi]) <= max_shift {
                    *slot = m;
                }
            }
        }
        refs = next;
    }
    Some(refs)
}

/// 基準を何倍にするかの候補（0.80〜1.50、0.02 刻み）。
fn scale_grid() -> impl Iterator<Item = f32> {
    (0..=35).map(|i| 0.80 + i as f32 * 0.02)
}

/// 声の主に合わせる倍率を、母音がいろいろ入った声（例: 「あいうえお」）から推し量る。
/// 声のある窓ごとに、倍率を掛けた基準へのいちばん近い距離（0.6 で頭打ち）を足し、合計が最小の倍率を返す。
/// 声のある窓が `min_frames` 未満なら None。同じ距離なら 1.0 に近い方。
pub fn estimate_scale(
    samples: &[i16],
    sample_rate: u32,
    cfg: VowelConfig,
    min_frames: usize,
) -> Option<f32> {
    let base = VowelConfig { scale: 1.0, ..cfg };
    let fs: Vec<(f32, f32)> = analyze_frames(samples, sample_rate, base)
        .iter()
        .filter_map(|f| f.formants)
        .collect();
    estimate_scale_from(&fs, min_frames)
}

/// `estimate_scale` の中身（推し量った F1・F2 の並びから）。
pub fn estimate_scale_from(formants: &[(f32, f32)], min_frames: usize) -> Option<f32> {
    if formants.len() < min_frames.max(1) {
        return None;
    }
    scale_grid()
        .map(|a| {
            let cost: f32 = formants
                .iter()
                .map(|&(f1, f2)| classify_scaled(f1, f2, a).1.min(0.6))
                .sum();
            (a, cost + 1e-3 * (a - 1.0).abs())
        })
        .min_by(|x, y| x.1.total_cmp(&y.1))
        .map(|x| x.0)
}

/// 1 つの窓の結果（確かめ用に中の値も返す）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameResult {
    pub at_ms: u64,
    pub rms: f32,
    pub formants: Option<(f32, f32)>,
    pub vowel: Option<Vowel>,
}

pub fn rms(frame: &[i16]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    let s: f64 = frame.iter().map(|&x| (x as f64) * (x as f64)).sum();
    ((s / frame.len() as f64).sqrt() / i16::MAX as f64).min(1.0) as f32
}

/// Levinson-Durbin で LPC の係数（a[0]=1）を出す。
fn lpc(frame: &[f64], order: usize) -> Option<Vec<f64>> {
    let n = frame.len();
    if n <= order {
        return None;
    }
    let r: Vec<f64> = (0..=order)
        .map(|k| (0..n - k).map(|i| frame[i] * frame[i + k]).sum())
        .collect();
    if r[0] <= 0.0 {
        return None;
    }
    let mut a = vec![0.0; order + 1];
    a[0] = 1.0;
    let mut err = r[0] * (1.0 + 1e-9);
    for i in 1..=order {
        let mut acc = r[i];
        for j in 1..i {
            acc += a[j] * r[i - j];
        }
        let k = -acc / err;
        let prev = a.clone();
        for j in 1..i {
            a[j] = prev[j] + k * prev[i - j];
        }
        a[i] = k;
        err *= 1.0 - k * k;
        if err <= 0.0 {
            return None;
        }
    }
    Some(a)
}

/// 16kHz に近くなるよう整数分の 1 に間引く（窓つき sinc の低域通過のあと）。返り値は (標本, 標本化周波数)。
pub fn decimate_to_about_16k(frame: &[i16], sample_rate: u32) -> (Vec<i16>, u32) {
    let factor = (sample_rate / 16_000).max(1) as usize;
    if factor == 1 {
        return (frame.to_vec(), sample_rate);
    }
    let taps = 8 * factor + 1;
    let mid = (taps / 2) as f64;
    let cutoff = 0.45 / factor as f64; // 標本化周波数に対する割合
    let h: Vec<f64> = (0..taps)
        .map(|i| {
            let x = i as f64 - mid;
            let sinc = if x == 0.0 {
                2.0 * cutoff
            } else {
                (2.0 * std::f64::consts::PI * cutoff * x).sin() / (std::f64::consts::PI * x)
            };
            let w = 0.54 - 0.46 * (2.0 * std::f64::consts::PI * i as f64 / (taps - 1) as f64).cos();
            sinc * w
        })
        .collect();
    let out = (0..frame.len() / factor)
        .map(|k| {
            let c = k * factor;
            let mut acc = 0.0;
            for (j, hj) in h.iter().enumerate() {
                let idx = c as isize + j as isize - mid as isize;
                if idx >= 0 && (idx as usize) < frame.len() {
                    acc += hj * frame[idx as usize] as f64;
                }
            }
            acc.clamp(i16::MIN as f64, i16::MAX as f64) as i16
        })
        .collect();
    (out, sample_rate / factor as u32)
}

/// LPC の包絡の山から F1・F2 を推し量る。16kHz を超える入力は先に間引く。
pub fn estimate_formants(frame: &[i16], sample_rate: u32) -> Option<(f32, f32)> {
    if sample_rate < 8_000 || frame.len() < 64 {
        return None;
    }
    let (frame, sample_rate) = decimate_to_about_16k(frame, sample_rate);
    let frame = frame.as_slice();
    if frame.len() < 64 {
        return None;
    }
    let sr = sample_rate as f64;
    let n = frame.len();
    // 高域の強調と Hamming の窓。
    let mut x = Vec::with_capacity(n);
    let mut prev = 0.0;
    for (i, &s) in frame.iter().enumerate() {
        let v = s as f64 / i16::MAX as f64;
        let w = 0.54 - 0.46 * (2.0 * std::f64::consts::PI * i as f64 / (n - 1) as f64).cos();
        x.push((v - 0.97 * prev) * w);
        prev = v;
    }
    let order = (2 + sample_rate / 1000).min(24) as usize;
    let a = lpc(&x, order)?;
    // 包絡を 10Hz ごとに測る。
    let env: Vec<(f64, f64)> = (15..=400)
        .map(|k| {
            let f = k as f64 * 10.0;
            let w = 2.0 * std::f64::consts::PI * f / sr;
            let (mut re, mut im) = (0.0, 0.0);
            for (j, aj) in a.iter().enumerate() {
                re += aj * (w * j as f64).cos();
                im -= aj * (w * j as f64).sin();
            }
            (f, 1.0 / (re * re + im * im).sqrt().max(1e-12))
        })
        .collect();
    let peaks: Vec<f64> = env
        .windows(3)
        .filter(|w| w[1].1 > w[0].1 && w[1].1 >= w[2].1)
        .map(|w| w[1].0)
        .filter(|&f| f >= 200.0)
        .collect();
    match peaks.as_slice() {
        [f1, f2, ..] => Some((*f1 as f32, *f2 as f32)),
        _ => None,
    }
}

/// (F1, F2) にいちばん近い母音と、その距離（対数の周波数の空間）。
pub fn classify(f1: f32, f2: f32) -> (Vowel, f32) {
    classify_scaled(f1, f2, 1.0)
}

/// 基準を `scale` 倍にして選ぶ。
pub fn classify_scaled(f1: f32, f2: f32, scale: f32) -> (Vowel, f32) {
    let d = |r: &(Vowel, f32, f32)| {
        let a = (f1 / (r.1 * scale)).ln();
        let b = (f2 / (r.2 * scale)).ln();
        (a * a + b * b).sqrt()
    };
    REFERENCE
        .iter()
        .map(|r| (r.0, d(r)))
        .min_by(|x, y| x.1.total_cmp(&y.1))
        .expect("non-empty")
}

/// 窓ごとの結果。
pub fn analyze_frames(samples: &[i16], sample_rate: u32, cfg: VowelConfig) -> Vec<FrameResult> {
    let mut fr = analyze_frames_raw(samples, sample_rate, cfg);
    smooth_vowels(&mut fr, cfg.smooth);
    fr
}

/// r11: 母音の決まった窓を、前後 `r` 窓の中でいちばん多い母音に揃える（同じ数なら元のまま）。
pub fn smooth_vowels(fr: &mut [FrameResult], r: usize) {
    if r == 0 {
        return;
    }
    let orig: Vec<Option<Vowel>> = fr.iter().map(|f| f.vowel).collect();
    for i in 0..fr.len() {
        let Some(cur) = orig[i] else { continue };
        let lo = i.saturating_sub(r);
        let hi = (i + r + 1).min(orig.len());
        let mut counts = [0usize; 5];
        for v in orig[lo..hi].iter().flatten() {
            counts[vowel_index(*v)] += 1;
        }
        let ci = vowel_index(cur);
        let (bi, bn) = counts
            .iter()
            .enumerate()
            .max_by_key(|x| *x.1)
            .map(|(i, n)| (i, *n))
            .unwrap_or((ci, 0));
        if bn > counts[ci] {
            fr[i].vowel = Some(REFERENCE[bi].0);
        }
    }
}

fn analyze_frames_raw(samples: &[i16], sample_rate: u32, cfg: VowelConfig) -> Vec<FrameResult> {
    if sample_rate == 0 || cfg.window_ms == 0 {
        return Vec::new();
    }
    let per = ((sample_rate as u64 * cfg.window_ms) / 1000).max(1) as usize;
    samples
        .chunks(per)
        .enumerate()
        .map(|(i, frame)| {
            let at_ms = i as u64 * cfg.window_ms;
            let level = rms(frame);
            if level < cfg.silence_rms {
                return FrameResult {
                    at_ms,
                    rms: level,
                    formants: None,
                    vowel: None,
                };
            }
            let formants = estimate_formants(frame, sample_rate);
            let vowel = formants.and_then(|(f1, f2)| {
                let (v, dist) = classify_cfg(f1, f2, &cfg);
                (dist <= cfg.max_distance).then_some(v)
            });
            FrameResult {
                at_ms,
                rms: level,
                formants,
                vowel,
            }
        })
        .collect()
}

/// 口の動きに渡す出来事の並び。母音が取れた窓は母音、取れない窓は音量、静かな窓は無音。
pub fn analyze(samples: &[i16], sample_rate: u32, cfg: VowelConfig) -> Vec<LipEvent> {
    analyze_frames(samples, sample_rate, cfg)
        .into_iter()
        .map(|f| LipEvent {
            at_ms: f.at_ms,
            cue: match f.vowel {
                Some(v) => Cue::Vowel(v),
                None if f.rms < cfg.silence_rms => Cue::Silence,
                None => Cue::Amplitude(f.rms),
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn smoothing_removes_a_lone_wrong_frame() {
        use super::*;
        let f = |v: Option<Vowel>| FrameResult {
            at_ms: 0,
            rms: 0.1,
            formants: None,
            vowel: v,
        };
        let mut fr = vec![
            f(Some(Vowel::A)),
            f(Some(Vowel::A)),
            f(Some(Vowel::O)),
            f(Some(Vowel::A)),
            f(None),
            f(Some(Vowel::I)),
            f(Some(Vowel::I)),
        ];
        smooth_vowels(&mut fr, 1);
        let got: Vec<Option<Vowel>> = fr.iter().map(|x| x.vowel).collect();
        assert_eq!(
            got,
            vec![
                Some(Vowel::A),
                Some(Vowel::A),
                Some(Vowel::A),
                Some(Vowel::A),
                None,
                Some(Vowel::I),
                Some(Vowel::I)
            ]
        );
        let mut same = fr.clone();
        smooth_vowels(&mut same, 0);
        assert_eq!(same, fr);
    }

    #[test]
    fn calibrated_refs_follow_a_shifted_voice() {
        use super::*;
        // 基準から F1 を 1.3 倍・F2 を 1.1 倍にずらした声（倍率 1 つでは合わない）
        let shift = |v: Vowel| {
            let (f1, f2) = reference(v);
            (f1 * 1.3, f2 * 1.1)
        };
        let order = [Vowel::A, Vowel::I, Vowel::U, Vowel::E, Vowel::O];
        let mut cal = Vec::new();
        for v in order {
            let (f1, f2) = shift(v);
            cal.extend(synth_formants(f1, f2, 220.0, 16_000, 300, 0.5));
        }
        let sc = estimate_scale(&cal, 16_000, VowelConfig::default(), 10).unwrap_or(1.0);
        let refs = calibrate_refs(&cal, 16_000, &order, sc, 3, 0.6).expect("refs");
        let cfg = VowelConfig {
            refs: Some(refs),
            ..VowelConfig::default()
        };
        let mut ok_refs = 0;
        let mut ok_plain = 0;
        let mut n = 0;
        for v in [Vowel::O, Vowel::E, Vowel::A, Vowel::U, Vowel::I] {
            let (f1, f2) = shift(v);
            let s = synth_formants(f1, f2, 230.0, 16_000, 240, 0.4);
            for f in analyze_frames(&s, 16_000, cfg) {
                n += 1;
                ok_refs += usize::from(f.vowel == Some(v));
            }
            for f in analyze_frames(&s, 16_000, VowelConfig::default()) {
                ok_plain += usize::from(f.vowel == Some(v));
            }
        }
        assert!(
            ok_refs >= ok_plain,
            "refs {ok_refs} plain {ok_plain} of {n}"
        );
        assert!(ok_refs * 10 >= n * 7, "refs {ok_refs} of {n}");
        // 声が少なすぎるときは作らない
        assert!(calibrate_refs(&cal[..1000], 16_000, &order, 1.0, 3, 0.6).is_none());
    }

    use super::*;
    use crate::lipsync::{LipSyncConfig, LipTrack};
    use crate::state::MouthShape;

    const ALL: [Vowel; 5] = [Vowel::A, Vowel::I, Vowel::U, Vowel::E, Vowel::O];

    fn majority(frames: &[FrameResult]) -> Option<Vowel> {
        let mut counts = [0usize; 5];
        for f in frames {
            if let Some(v) = f.vowel {
                counts[ALL.iter().position(|x| *x == v).unwrap()] += 1;
            }
        }
        let (i, c) = counts.iter().enumerate().max_by_key(|x| x.1).unwrap();
        (*c > 0).then_some(ALL[i])
    }

    #[test]
    fn synth_has_expected_length_and_level() {
        let s = synth_vowel(Vowel::A, 120.0, 16_000, 300);
        assert_eq!(s.len(), 4_800);
        let peak = s.iter().map(|x| x.unsigned_abs()).max().unwrap();
        assert!((peak as f32 - 0.6 * i16::MAX as f32).abs() < 2.0);
        assert!(synth_formants(500.0, 1500.0, 0.0, 16_000, 10, 0.5)
            .iter()
            .all(|&x| x == 0));
    }

    #[test]
    fn classify_reference_points_exactly() {
        for v in ALL {
            let (f1, f2) = reference(v);
            let (got, d) = classify(f1, f2);
            assert_eq!(got, v);
            assert!(d < 1e-6);
        }
    }

    #[test]
    fn each_synthesized_vowel_is_recognized_male_pitch() {
        for v in ALL {
            let s = synth_vowel(v, 120.0, 16_000, 300);
            let frames = analyze_frames(&s, 16_000, VowelConfig::default());
            assert_eq!(majority(&frames), Some(v), "{v:?}: {frames:?}");
        }
    }

    #[test]
    fn each_synthesized_vowel_is_recognized_higher_pitch() {
        // 声が高め（f0=200Hz）。
        for v in ALL {
            let s = synth_vowel(v, 200.0, 16_000, 300);
            let frames = analyze_frames(&s, 16_000, VowelConfig::default());
            assert_eq!(majority(&frames), Some(v), "{v:?}: {frames:?}");
        }
    }

    #[test]
    fn each_synthesized_vowel_is_recognized_with_shifted_formants() {
        // フォルマントが基準より 1 割高い（声の主が違う場合の仮の例）。声は低め。
        for v in ALL {
            let (f1, f2) = reference(v);
            let s = synth_formants(f1 * 1.1, f2 * 1.1, 120.0, 16_000, 300, 0.5);
            let frames = analyze_frames(&s, 16_000, VowelConfig::default());
            assert_eq!(majority(&frames), Some(v), "{v:?}: {frames:?}");
        }
    }

    #[test]
    fn works_at_48k() {
        for v in ALL {
            let s = synth_vowel(v, 130.0, 48_000, 200);
            let frames = analyze_frames(&s, 48_000, VowelConfig::default());
            assert_eq!(majority(&frames), Some(v), "{v:?}: {frames:?}");
        }
    }

    #[test]
    fn silence_and_quiet_give_silence_cues() {
        let s = vec![0i16; 16_000];
        let evs = analyze(&s, 16_000, VowelConfig::default());
        assert!(evs.iter().all(|e| e.cue == Cue::Silence));
        let quiet = synth_formants(800.0, 1200.0, 120.0, 16_000, 100, 0.01);
        assert!(analyze(&quiet, 16_000, VowelConfig::default())
            .iter()
            .all(|e| e.cue == Cue::Silence));
    }

    #[test]
    fn far_from_all_references_gives_amplitude_only() {
        // F1・F2 がどの母音からも遠い（とても高い）。
        let s = synth_formants(1600.0, 3600.0, 120.0, 16_000, 300, 0.6);
        let evs = analyze(&s, 16_000, VowelConfig::default());
        assert!(
            evs.iter().all(|e| matches!(e.cue, Cue::Amplitude(_))),
            "{evs:?}"
        );
    }

    #[test]
    fn decimate_keeps_low_tone_and_rate() {
        let tone: Vec<i16> = (0..4_800)
            .map(|i| {
                ((i as f32 / 48_000.0 * 300.0 * std::f32::consts::TAU).sin() * 10_000.0) as i16
            })
            .collect();
        let (d, sr) = decimate_to_about_16k(&tone, 48_000);
        assert_eq!(sr, 16_000);
        assert_eq!(d.len(), 1_600);
        assert!((rms(&d) - rms(&tone)).abs() < 0.02);
        let (same, sr2) = decimate_to_about_16k(&tone, 16_000);
        assert_eq!((same.len(), sr2), (4_800, 16_000));
    }

    #[test]
    fn edge_inputs() {
        assert!(analyze(&[], 16_000, VowelConfig::default()).is_empty());
        assert!(analyze(&[1, 2, 3], 0, VowelConfig::default()).is_empty());
        let cfg = VowelConfig {
            window_ms: 0,
            ..VowelConfig::default()
        };
        assert!(analyze(&[1, 2, 3], 16_000, cfg).is_empty());
        assert_eq!(estimate_formants(&[100; 10], 16_000), None);
        assert_eq!(estimate_formants(&[100; 1000], 4_000), None);
        assert_eq!(estimate_formants(&[0; 1000], 16_000), None);
        assert_eq!(rms(&[]), 0.0);
    }

    #[test]
    fn aiueo_sequence_becomes_mouth_track() {
        // 「あいうえお」を 200ms ずつ、間に 100ms の無音。
        let mut s = Vec::new();
        for v in ALL {
            s.extend(synth_vowel(v, 120.0, 16_000, 210));
            s.extend(std::iter::repeat_n(0, 1_600));
        }
        let track = LipTrack::build(
            &analyze(&s, 16_000, VowelConfig::default()),
            LipSyncConfig::default(),
        )
        .unwrap();
        let expect = [
            MouthShape::A,
            MouthShape::I,
            MouthShape::U,
            MouthShape::E,
            MouthShape::O,
        ];
        for (i, m) in expect.iter().enumerate() {
            let start = i as u64 * 310;
            assert_eq!(
                track.mouth_at(start + 105),
                *m,
                "segment {i}: {:?}",
                track.keys()
            );
            assert_eq!(
                track.mouth_at(start + 270),
                MouthShape::Closed,
                "gap {i}: {:?}",
                track.keys()
            );
        }
    }

    fn aiueo(f0: f32, k: f32, ms: u64) -> Vec<i16> {
        let mut s = Vec::new();
        for v in ALL {
            let (f1, f2) = reference(v);
            s.extend(synth_formants(f1 * k, f2 * k, f0, 16_000, ms, 0.5));
        }
        s
    }

    #[test]
    fn scale_is_estimated_from_aiueo() {
        for (f0, k) in [(120.0, 1.0), (220.0, 1.2), (180.0, 1.1)] {
            let a = estimate_scale(&aiueo(f0, k, 300), 16_000, VowelConfig::default(), 10).unwrap();
            assert!((a - k).abs() <= 0.061, "f0 {f0} k {k}: {a}");
        }
        assert_eq!(
            estimate_scale(&[0; 1600], 16_000, VowelConfig::default(), 1),
            None
        );
    }

    #[test]
    fn high_voice_with_raised_formants_recognized_after_scaling() {
        // r2 で「い」を「え」とした組み合わせ（声が高め・フォルマント 1 割高）より強い 2 割高・f0 240Hz。
        let k = 1.2;
        let a = estimate_scale(&aiueo(240.0, k, 300), 16_000, VowelConfig::default(), 10).unwrap();
        let cfg = VowelConfig {
            scale: a,
            ..VowelConfig::default()
        };
        for v in ALL {
            let (f1, f2) = reference(v);
            let s = synth_formants(f1 * k, f2 * k, 240.0, 16_000, 300, 0.5);
            assert_eq!(
                majority(&analyze_frames(&s, 16_000, cfg)),
                Some(v),
                "{v:?} scale {a}"
            );
        }
    }

    #[test]
    fn same_input_same_output() {
        let s = synth_vowel(Vowel::E, 150.0, 16_000, 300);
        assert_eq!(
            analyze(&s, 16_000, VowelConfig::default()),
            analyze(&s, 16_000, VowelConfig::default())
        );
    }
}
