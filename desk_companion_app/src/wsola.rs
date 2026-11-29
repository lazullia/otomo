//! r134: 声の高さを変えずに、時間だけ縮める・延ばす（WSOLA: Waveform Similarity Overlap-Add）。純 Rust・外のクレートなし。
//!
//! - 入力を 20 ms の窓（Hann・半分ずつ重ねる）で切り、出力では一定の間隔（窓の半分）で重ね合わせる。
//!   入力の読み位置だけを `速さ` 倍ずつ進めるので、長さは約 1/速さ になり、波の形（高さ）はそのまま残る。
//! - 窓ごとに、前の窓の「自然な続き」にいちばん似た所（±`SEARCH_MS` の中）を選んでつなぐので、つなぎ目で波の位相がずれにくい。
//! - 重ねた窓の重みの合計で割るので、始めと終わりで音が小さくならない。
//!
//! 2026-11-13 の調べ（history 149）では、今の再生は遅れたときに音を捨てていない（足りないときは無音で埋めて待つ）ため、
//! まだ再生の流れにはつないでいない（部品と試験だけ）。

/// 速めるときの上限の目安（1.15 倍）
pub const MAX_SPEED: f32 = 1.15;
/// 窓の長さ（ms）
pub const FRAME_MS: u32 = 20;
/// 似た所を探す幅（±ms）。低い声の 1 周期（〜8 ms）を含む
pub const SEARCH_MS: u32 = 6;

/// `input`（モノラル・`rate` Hz）を、声の高さを保ったまま `speed` 倍の速さにする（長さは約 `len / speed`）。
/// `speed` は 0.5〜2.0 に収める。1.0 ならそのまま写す。窓より短い入力は縮めずにそのまま返す。
pub fn stretch(input: &[f32], rate: u32, speed: f32) -> Vec<f32> {
    let speed = if speed.is_finite() {
        speed.clamp(0.5, 2.0)
    } else {
        1.0
    };
    if (speed - 1.0).abs() < 1e-4 {
        return input.to_vec();
    }
    stretch_core(input, rate, speed)
}

fn hann(n: usize) -> Vec<f32> {
    // 周期の Hann（半分ずつ重ねると合計がちょうど 1）
    (0..n)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n as f32).cos())
        .collect()
}

fn stretch_core(input: &[f32], rate: u32, speed: f32) -> Vec<f32> {
    let n = ((rate as u64 * FRAME_MS as u64 / 1000) as usize).max(16) & !1;
    if input.len() < 2 * n {
        return input.to_vec();
    }
    let hs = n / 2; // 出力の間隔
    let delta = (rate as u64 * SEARCH_MS as u64 / 1000) as usize;
    let win = hann(n);
    let target = (input.len() as f64 / speed as f64).round() as usize;
    let mut out = vec![0f32; target + n];
    let mut wsum = vec![0f32; target + n];
    let at = |i: isize| -> f32 {
        if i < 0 {
            0.0
        } else {
            input.get(i as usize).copied().unwrap_or(0.0)
        }
    };
    let last_start = input.len().saturating_sub(n) as isize;
    let mut prev: isize = 0; // 前の窓に選んだ入力の位置
    let mut k = 0usize;
    while k * hs < target {
        let nominal = (k as f64 * hs as f64 * speed as f64).round() as isize;
        let pos = if k == 0 {
            0
        } else {
            // 前の窓の自然な続き（prev + hs から n 標本）にいちばん似た所を、nominal ± delta の中で探す
            let natural = prev + hs as isize;
            let lo = (nominal - delta as isize).max(0);
            let hi = (nominal + delta as isize).min(last_start).max(lo);
            let mut best = nominal.clamp(lo, hi);
            let mut best_c = f32::NEG_INFINITY;
            for cand in lo..=hi {
                let (mut c, mut e) = (0f32, 0f32);
                // 2 標本おきに見る（重さを半分に）
                let mut j = 0;
                while j < n {
                    let a = at(natural + j as isize);
                    let b = at(cand + j as isize);
                    c += a * b;
                    e += b * b;
                    j += 2;
                }
                let score = if e > 1e-9 { c / e.sqrt() } else { 0.0 };
                if score > best_c {
                    best_c = score;
                    best = cand;
                }
            }
            best
        };
        let o = k * hs;
        for j in 0..n {
            let w = win[j];
            out[o + j] += w * at(pos + j as isize);
            wsum[o + j] += w;
        }
        prev = pos;
        k += 1;
    }
    out.truncate(target);
    for (x, w) in out.iter_mut().zip(wsum.iter()) {
        if *w > 1e-3 {
            *x /= *w;
        }
    }
    out
}

/// i16 の声をそのまま縮める（`stretch` の包み）
pub fn stretch_i16(input: &[i16], rate: u32, speed: f32) -> Vec<i16> {
    let f: Vec<f32> = input.iter().map(|&x| x as f32 / 32768.0).collect();
    stretch(&f, rate, speed)
        .into_iter()
        .map(|x| (x * 32768.0).round().clamp(-32768.0, 32767.0) as i16)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, hz: f32, secs: f32) -> Vec<f32> {
        let n = (rate as f32 * secs) as usize;
        (0..n)
            .map(|i| 0.5 * (2.0 * std::f32::consts::PI * hz * i as f32 / rate as f32).sin())
            .collect()
    }

    /// 上がりのゼロ交差の数（端の 30 ms は数えない）
    fn rising(x: &[f32], rate: u32) -> usize {
        let m = (rate * 30 / 1000) as usize;
        let s = &x[m..x.len() - m];
        s.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count()
    }

    fn hz_of(x: &[f32], rate: u32) -> f32 {
        let m = (rate * 30 / 1000) as usize;
        rising(x, rate) as f32 / ((x.len() - 2 * m) as f32 / rate as f32)
    }

    #[test]
    fn speed_one_keeps_length_and_content() {
        let x = sine(24_000, 220.0, 1.0);
        assert_eq!(stretch(&x, 24_000, 1.0), x);
        // 縮めの中身を 1.0 で通しても、長さは同じで中身もほぼ同じ
        let y = stretch_core(&x, 24_000, 1.0);
        assert_eq!(y.len(), x.len());
        let err = x
            .iter()
            .zip(&y)
            .skip(480)
            .take(x.len() - 960)
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        assert!(err < 1e-3, "{err}");
    }

    #[test]
    fn max_speed_shortens_and_keeps_pitch() {
        for &rate in &[24_000u32, 44_100, 48_000] {
            for &hz in &[120.0f32, 220.0, 440.0] {
                let x = sine(rate, hz, 1.0);
                let y = stretch(&x, rate, MAX_SPEED);
                let want = x.len() as f32 / MAX_SPEED;
                assert!((y.len() as f32 - want).abs() <= 2.0, "{} {}", y.len(), want);
                let (a, b) = (hz_of(&x, rate), hz_of(&y, rate));
                assert!((a - b).abs() / a < 0.03, "{rate} {hz}: {a} → {b}");
                // 音の大きさもほぼ同じ（窓の重みで割っている）
                let peak = y.iter().fold(0f32, |m, v| m.max(v.abs()));
                assert!((0.4..0.6).contains(&peak), "{peak}");
            }
        }
    }

    #[test]
    fn slowing_down_also_keeps_pitch() {
        let x = sine(24_000, 200.0, 0.5);
        let y = stretch(&x, 24_000, 0.9);
        assert!((y.len() as f32 - x.len() as f32 / 0.9).abs() <= 2.0);
        assert!((hz_of(&x, 24_000) - hz_of(&y, 24_000)).abs() < 6.0);
    }

    #[test]
    fn silence_short_and_odd_inputs_do_not_break() {
        assert!(stretch(&[], 24_000, MAX_SPEED).is_empty());
        let short = vec![0.3f32; 100];
        assert_eq!(stretch(&short, 24_000, MAX_SPEED), short);
        let z = vec![0f32; 24_000];
        let y = stretch(&z, 24_000, MAX_SPEED);
        assert!(y.iter().all(|v| *v == 0.0));
        assert!((y.len() as f32 - 24_000.0 / MAX_SPEED).abs() <= 2.0);
        // 窓 2 つ分ちょうど・ちょっと超えた長さ・無茶な速さ・周波数 0
        for len in [960usize, 961, 1_500] {
            let x = sine(24_000, 300.0, len as f32 / 24_000.0);
            let y = stretch(&x, 24_000, MAX_SPEED);
            assert!(y.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
        }
        let x = sine(24_000, 300.0, 0.2);
        assert!(!stretch(&x, 24_000, f32::NAN).is_empty());
        assert!(stretch(&x, 24_000, 100.0).len() >= x.len() / 2 - 1);
        assert!(stretch(&x, 0, MAX_SPEED).iter().all(|v| v.is_finite()));
    }

    #[test]
    fn i16_wrapper_keeps_range() {
        let x: Vec<i16> = sine(24_000, 220.0, 0.3)
            .iter()
            .map(|v| (v * 65_000.0) as i16)
            .collect();
        let y = stretch_i16(&x, 24_000, MAX_SPEED);
        assert!((y.len() as f32 - x.len() as f32 / MAX_SPEED).abs() <= 2.0);
    }

    /// 重さ: 1 秒の声を 1.15 倍に縮めるのにかかる時間（--release で測る。実時間の 1/5 より速いこと）
    #[test]
    fn one_second_is_much_faster_than_real_time() {
        for &rate in &[24_000u32, 44_100, 48_000] {
            let x = sine(rate, 180.0, 1.0);
            let t = std::time::Instant::now();
            let y = stretch(&x, rate, MAX_SPEED);
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            eprintln!("wsola: {rate} Hz の 1 秒を {MAX_SPEED} 倍に縮めるのに {ms:.1} ms");
            assert!(!y.is_empty());
            if !cfg!(debug_assertions) {
                assert!(ms < 200.0, "{rate}: {ms} ms");
            }
        }
    }
}
