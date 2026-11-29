//! r21: 届いた声（区切り 1 つ分）の中の欠けを数える。メモリの中の波形をその場で見て、数だけを返す（声は書かない。DC-ADR-3）。
//!
//! - 中の欠け: 声のある所にはさまれた、ほぼ 0（|x| ≦ 2）が 20 ms 以上続く所（ふつうの声の間は小さな揺れが残るので、
//!   ほぼ 0 が続くのは作り手か受け渡しの欠けとみなす）
//! - 終わりの切れ: 最後の 10 ms が大きい（-30 dBFS より上）＝声の途中で切れた
//! - 始まりの立ち上がり: 最初の 5 ms が大きい（-30 dBFS より上）＝前の区切りとのつなぎ目で音がとぶ

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Glitch {
    pub dropouts: usize,
    pub cut_end: bool,
    pub loud_start: bool,
}

const ZERO: i16 = 2;
const LOUD_DB: f64 = -30.0;

fn db(s: &[i16]) -> f64 {
    if s.is_empty() {
        return -120.0;
    }
    let e = s.iter().map(|&x| (x as f64) * (x as f64)).sum::<f64>() / s.len() as f64;
    20.0 * (e.sqrt() / 32768.0 + 1e-9).log10()
}

pub fn analyze(samples: &[i16], rate: u32) -> Glitch {
    let ms = |n: u32| (rate as usize * n as usize / 1000).max(1);
    let min_run = ms(20);
    let first = samples.iter().position(|&x| x.abs() > ZERO);
    let last = samples.iter().rposition(|&x| x.abs() > ZERO);
    let mut dropouts = 0;
    if let (Some(a), Some(b)) = (first, last) {
        let mut run = 0usize;
        for &x in &samples[a..=b] {
            if x.abs() <= ZERO {
                run += 1;
            } else {
                if run >= min_run {
                    dropouts += 1;
                }
                run = 0;
            }
        }
    }
    let n = samples.len();
    Glitch {
        dropouts,
        cut_end: n >= ms(10) && db(&samples[n - ms(10)..]) > LOUD_DB,
        loud_start: n >= ms(5) && db(&samples[..ms(5)]) > LOUD_DB,
    }
}

/// r23b: 区切りの終わりの様子（数だけ）。`last_db` は最後の 10 ms、`drop_db` はその前の 50 ms からの落ち（正なら下がった）、
/// `last_abs` は最後の標本の大きさ。最後の 10 ms が大きい（`LOUD_DB` より上）なら、声の途中で切れてブツッと聞こえうる
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tail {
    pub last_db: f64,
    pub drop_db: f64,
    pub last_abs: i16,
}

impl Tail {
    pub fn cut(&self) -> bool {
        self.last_db > LOUD_DB
    }
}

pub fn tail(samples: &[i16], rate: u32) -> Tail {
    let ms = |n: u32| (rate as usize * n as usize / 1000).max(1);
    let n = samples.len();
    let a = n.saturating_sub(ms(10));
    let b = a.saturating_sub(ms(50));
    let last_db = db(&samples[a..]);
    Tail {
        last_db,
        drop_db: db(&samples[b..a]) - last_db,
        last_abs: samples.last().map(|x| x.saturating_abs()).unwrap_or(0),
    }
}

/// r25: `--tail-fade` の既定（ms）。切れている区切りの最後をこの長さで 0 まで下げる。0 は下げない（`--tail-fade 0`）
pub const DEFAULT_TAIL_FADE_MS: u32 = 50;

/// r23b: 終わりが大きい（切れている）区切りだけ、最後の `fade_ms` を直線で 0 まで下げる。`fade_ms` が 0 なら下げない。下げたら true
pub fn fade_tail(samples: &mut [i16], rate: u32, fade_ms: u32) -> bool {
    if fade_ms == 0 || !tail(samples, rate).cut() {
        return false;
    }
    let n = samples.len();
    let k = (rate as usize * fade_ms as usize / 1000).clamp(1, n);
    for (i, x) in samples[n - k..].iter_mut().enumerate() {
        let g = 1.0 - (i + 1) as f64 / k as f64;
        *x = (*x as f64 * g).round() as i16;
    }
    true
}

#[cfg(test)]
mod tail_tests {
    use super::*;

    #[test]
    fn loud_end_is_cut_and_fade_brings_it_to_zero() {
        let r = 48_000;
        let mut v: Vec<i16> = (0..9600)
            .map(|i| ((i as f64 * 0.1).sin() * 8000.0) as i16)
            .collect();
        let t = tail(&v, r);
        assert!(t.cut() && t.drop_db.abs() < 3.0);
        assert!(fade_tail(&mut v, r, 15));
        assert_eq!(*v.last().unwrap(), 0);
        assert!(!tail(&v, r).cut() || tail(&v, r).last_db < t.last_db - 3.0);
        // 静かに終わる区切りには触らない
        let mut q = v.clone();
        q.extend(vec![0i16; 960]);
        let before = q.clone();
        assert!(!fade_tail(&mut q, r, 15));
        assert_eq!(q, before);
        // 0 ms なら何もしない（下げない）
        let mut z: Vec<i16> = vec![8000; 4800];
        let z0 = z.clone();
        assert!(!fade_tail(&mut z, r, 0));
        assert_eq!(z, z0);
    }

    #[test]
    fn default_tail_fade_is_50_ms_and_zero_disables() {
        assert_eq!(DEFAULT_TAIL_FADE_MS, 50);
        let r = 48_000;
        let loud = vec![8000i16; 4800];
        let mut off = loud.clone();
        assert!(!fade_tail(&mut off, r, 0));
        assert_eq!(off, loud);
        let mut on = loud.clone();
        assert!(fade_tail(&mut on, r, DEFAULT_TAIL_FADE_MS));
        assert_eq!(*on.last().unwrap(), 0);
        let k = (r as usize * DEFAULT_TAIL_FADE_MS as usize / 1000).clamp(1, on.len());
        assert_eq!(&on[..on.len() - k], &loud[..loud.len() - k]);
        assert_ne!(&on[on.len() - k..], &loud[loud.len() - k..]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(n: usize, amp: f64) -> Vec<i16> {
        (0..n)
            .map(|i| ((i as f64 * 0.1).sin() * amp) as i16)
            .collect()
    }

    #[test]
    fn finds_holes_and_cut_edges() {
        let r = 48_000;
        // ふつう: 静かに始まり、小さな揺れの間をはさみ、静かに終わる
        let mut v = vec![0i16; 480];
        v.extend(tone(4800, 8000.0));
        v.extend(tone(4800, 20.0)); // 声の間（小さな揺れ）
        v.extend(tone(4800, 8000.0));
        v.extend(vec![0i16; 960]);
        assert_eq!(analyze(&v, r), Glitch::default());
        // 中にほぼ 0 が 30 ms
        let mut w = tone(4800, 8000.0);
        w.extend(vec![1i16; 1440]);
        w.extend(tone(4800, 8000.0));
        let g = analyze(&w, r);
        assert_eq!(g.dropouts, 1);
        assert!(g.cut_end && g.loud_start);
        // 10 ms の 0 は数えない
        let mut x = vec![0i16; 480];
        x.extend(tone(4800, 8000.0));
        x.extend(vec![0i16; 480]);
        x.extend(tone(4800, 8000.0));
        x.extend(vec![0i16; 960]);
        assert_eq!(analyze(&x, r).dropouts, 0);
        assert_eq!(analyze(&[], r), Glitch::default());
    }
}

/// 1 回の話（区切りいくつか）の数え。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Count {
    pub chunks: usize,
    pub dropouts: usize,
    pub cut_ends: usize,
    /// 2 つ目からの区切りの始まりが大きい（つなぎ目）
    pub loud_joins: usize,
}

impl Count {
    pub fn add(&mut self, samples: &[i16], rate: u32) {
        let g = analyze(samples, rate);
        self.dropouts += g.dropouts;
        self.cut_ends += g.cut_end as usize;
        if self.chunks > 0 && g.loud_start {
            self.loud_joins += 1;
        }
        self.chunks += 1;
    }
}
