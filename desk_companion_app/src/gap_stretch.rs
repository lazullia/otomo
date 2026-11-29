//! r141: 文と文の間の待ちを、今の文の終わりを少しだけ延ばして薄くする（`--gap-stretch`、既定オフ）。
//!
//! 返事の声は文（区切り）ごとに作って届いたそばから出口へ渡す。次の文の声が今の文が鳴り終えるまでに届かないと、
//! 文と文の間に無音の待ちが出る（r21 の「途切れの数え」の隙間）。オンのときは:
//!
//! 1. 次の文がまだある区切り（`done` でない）が届いたら、終わりの `TAIL_MAX_MS`（短ければ区切りの全部）を手元に残し、
//!    前の分（少なくとも `KEEP_MS`）を出口へ渡す（`GapState::on_chunk`）。残せる長さが `TAIL_MIN_MS` より短ければ残さない。
//! 2. 次の区切りが届いたら、残した分をそのまま前に付けて渡す（届いた声の並びはオフと同じ）。
//! 3. 出口に溜まった残り（渡した分 − 鳴らした分）が `LEAD_MS` を切っても次が届いていなければ、「間が空きそう」とみなし、
//!    残した分の終わりを WSOLA（`wsola::stretch_i16`、声の高さは変えない）で `ratio` 倍の速さに延ばして渡す
//!    （`GapState::on_tick`）。延ばす長さは 1 文あたり `MAX_EXTRA_MS` まで、1 回の返事で `MAX_PER_TURN` 回まで。
//!    上限を使い切っていたら、残した分をそのまま渡す。
//! 4. 次が無い（作り終えた）と分かったら、残した分をそのまま渡す（最後の文は延ばさない）。
//!
//! オフ（`ratio` が None）のときは何も残さず、渡す声はそのまま（ビット単位で同じ）。

/// 延ばす速さの既定（0.9 倍 = 長くする向き）
pub const DEFAULT_RATIO: f32 = 0.9;
/// `--gap-stretch-ratio` を収める幅
pub const RATIO_MIN: f32 = 0.85;
pub const RATIO_MAX: f32 = 1.0;
/// 手元に残す文の終わりの長さ（ms）の上限
pub const TAIL_MAX_MS: u64 = 1_000;
/// 残す長さの下限（ms）。これより短くしか残せない区切りは残さない（延ばしても薄くならない・WSOLA の窓 2 つ分より十分長く）
pub const TAIL_MIN_MS: u64 = 300;
/// 区切りの頭は少なくともこれだけ（ms）すぐ渡す（区切りを丸ごと残して、届いてすぐ延ばす、にならないように）
pub const KEEP_MS: u64 = 200;
/// 出口に溜まった残りがこれを切ったら、次が届いていないかを見る（ms）
pub const LEAD_MS: u64 = 120;
/// 1 文あたり延ばす長さの上限（ms）
pub const MAX_EXTRA_MS: u64 = 300;
/// 1 回の返事で延ばす回数の上限
pub const MAX_PER_TURN: u32 = 3;

/// 延ばしの数え（`timing::Latency` の名前）
pub const STRETCH_COUNT: &str = "間を延ばした";
pub const STRETCH_MS: &str = "延ばした長さ";

/// `--gap-stretch-ratio` を 0.85〜1.0 に丸める（数でなければ None）
pub fn fit_ratio(v: f32) -> Option<f32> {
    v.is_finite().then(|| v.clamp(RATIO_MIN, RATIO_MAX))
}

/// フラグから、使う速さを決める。オフ・1.0 倍（延ばさない）なら None
pub fn active_ratio(on: bool, ratio: f32) -> Option<f32> {
    let r = fit_ratio(ratio)?;
    (on && r < RATIO_MAX - 1e-3).then_some(r)
}

/// 区切り `len` 標本（`rate` Hz）のうち、終わりに残す標本数（0 は残さない）
pub fn hold_len(len: usize, rate: u32) -> usize {
    if rate == 0 {
        return 0;
    }
    let n = |ms: u64| (rate as u64 * ms / 1000) as usize;
    let h = len.saturating_sub(n(KEEP_MS)).min(n(TAIL_MAX_MS));
    if h < n(TAIL_MIN_MS) {
        return 0;
    }
    h
}

/// 出口の残りが少なくなった（次が届いていなければ間が空く）か
pub fn due(buffered_ms: u64) -> bool {
    buffered_ms <= LEAD_MS
}

/// 延ばしてよいか（この返事でまだ上限まで延ばしていない）
pub fn may_stretch(used: u32) -> bool {
    used < MAX_PER_TURN
}

/// 延ばす元の長さ（標本）。延びる分 `len × (1/ratio − 1)` が `MAX_EXTRA_MS` を超えないように縮める
pub fn stretch_src_len(held: usize, rate: u32, ratio: f32) -> usize {
    let r = ratio as f64;
    if !(r > 0.0 && r < 1.0) || rate == 0 {
        return 0;
    }
    let cap = (MAX_EXTRA_MS as f64 * rate as f64 / 1000.0) * r / (1.0 - r);
    held.min(cap.floor() as usize)
}

/// 残した終わり `tail` の後ろを延ばす。戻り値は 渡す声・延びた ms
pub fn stretch_tail(tail: &[i16], rate: u32, ratio: f32) -> (Vec<i16>, u64) {
    let n = stretch_src_len(tail.len(), rate, ratio);
    if n == 0 {
        return (tail.to_vec(), 0);
    }
    let (head, src) = tail.split_at(tail.len() - n);
    let mut out = head.to_vec();
    let mut st = crate::wsola::stretch_i16(src, rate, ratio);
    // WSOLA の初めの半窓は元の声をそのまま写したもの（窓が 1 つしか掛からない）。ただし窓の端の重みがほぼ 0 の数標本は
    // 割らずに 0 のまま残るので、つなぎ目で音が欠けないよう、初めの半窓は元の声で置き換える
    let half = ((rate as u64 * crate::wsola::FRAME_MS as u64 / 1000) as usize / 2)
        .min(st.len())
        .min(src.len());
    st[..half].copy_from_slice(&src[..half]);
    out.extend(st);
    let extra = out.len().saturating_sub(tail.len()) as u64 * 1000 / rate as u64;
    (out, extra)
}

/// 延ばした 1 回の様子（記録の 1 行用。数だけ）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stretched {
    pub src_ms: u64,
    pub out_ms: u64,
    pub extra_ms: u64,
    /// この返事で何回目か
    pub nth: u32,
}

/// 1 回の返事の間の、残した終わりと延ばした数え
#[derive(Debug, Clone, Default)]
pub struct GapState {
    pending: Option<(Vec<i16>, u32)>,
    /// この返事で延ばした回数・延びた合計 ms
    pub stretched: u32,
    pub extra_ms: u64,
}

impl GapState {
    /// 今、終わりを残しているか
    pub fn holding(&self) -> bool {
        self.pending.is_some()
    }

    /// 残した終わりを捨てる（黙らせた・割り込まれたとき）
    pub fn drop_pending(&mut self) {
        self.pending = None;
    }

    /// 区切りが届いたとき。残していた終わりを前に付け、`more`（次の区切りがある）なら新しい終わりを残す。
    /// 戻り値はいま出口へ渡す声。`ratio` が None（オフ）なら `samples` をそのまま返す
    pub fn on_chunk(
        &mut self,
        ratio: Option<f32>,
        mut samples: Vec<i16>,
        rate: u32,
        more: bool,
    ) -> Vec<i16> {
        if let Some((mut prev, _)) = self.pending.take() {
            prev.extend_from_slice(&samples);
            samples = prev;
        }
        if ratio.is_none() || !more {
            return samples;
        }
        let h = hold_len(samples.len(), rate);
        if h > 0 {
            let tail = samples.split_off(samples.len() - h);
            self.pending = Some((tail, rate));
        }
        samples
    }

    /// 毎回の見回り。`buffered_ms` は出口に溜まった残り（出口が無ければ None）、`done` は次の区切りがもう無い。
    /// 渡す声があれば返す（延ばしたらその様子も）。残していなければ None
    pub fn on_tick(
        &mut self,
        ratio: Option<f32>,
        buffered_ms: Option<u64>,
        done: bool,
    ) -> Option<(Vec<i16>, Option<Stretched>)> {
        self.pending.as_ref()?;
        let plain = done || ratio.is_none() || buffered_ms.is_none();
        if !plain && !due(buffered_ms.unwrap_or(0)) {
            return None;
        }
        let (tail, rate) = self.pending.take()?;
        let r = match ratio {
            Some(r) if !plain && may_stretch(self.stretched) => r,
            _ => return Some((tail, None)),
        };
        let (out, extra) = stretch_tail(&tail, rate, r);
        if extra == 0 {
            return Some((tail, None));
        }
        self.stretched += 1;
        self.extra_ms += extra;
        let ms = |n: usize| n as u64 * 1000 / rate.max(1) as u64;
        let s = Stretched {
            src_ms: ms(stretch_src_len(tail.len(), rate, r)),
            out_ms: ms(out.len() - (tail.len() - stretch_src_len(tail.len(), rate, r))),
            extra_ms: extra,
            nth: self.stretched,
        };
        Some((out, Some(s)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 24_000;

    /// 声らしい音（220 Hz と 2 倍音、ゆっくり大きさが変わる）
    fn voice(ms: u64, seed: u32) -> Vec<i16> {
        let n = (RATE as u64 * ms / 1000) as usize;
        (0..n)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                let a = 0.4 + 0.2 * (2.0 * std::f32::consts::PI * 3.0 * t + seed as f32).sin();
                let x = (2.0 * std::f32::consts::PI * 220.0 * t).sin()
                    + 0.3 * (2.0 * std::f32::consts::PI * 440.0 * t).sin();
                (a * x * 12_000.0) as i16
            })
            .collect()
    }

    fn ms(n: usize) -> u64 {
        n as u64 * 1000 / RATE as u64
    }

    #[test]
    fn ratio_is_fitted_and_one_means_off() {
        assert_eq!(fit_ratio(0.9), Some(0.9));
        assert_eq!(fit_ratio(0.5), Some(0.85));
        assert_eq!(fit_ratio(1.3), Some(1.0));
        assert_eq!(fit_ratio(f32::NAN), None);
        assert_eq!(active_ratio(false, 0.9), None, "オフ");
        assert_eq!(active_ratio(true, 0.9), Some(0.9));
        assert_eq!(active_ratio(true, 0.7), Some(0.85));
        assert_eq!(active_ratio(true, 1.0), None, "1.0 倍は延ばさない");
        assert_eq!(active_ratio(true, 2.0), None);
        assert_eq!(active_ratio(true, f32::NAN), None);
    }

    #[test]
    fn hold_only_long_enough_chunks_and_at_most_one_second() {
        let n = |ms: usize| RATE as usize * ms / 1000;
        assert_eq!(hold_len(n(100), RATE), 0, "100 ms は残さない");
        assert_eq!(
            hold_len(n(499), RATE),
            0,
            "頭 200 ms を渡すと 300 ms 残せない"
        );
        assert_eq!(hold_len(n(500), RATE), n(300));
        assert_eq!(hold_len(n(900), RATE), n(700));
        assert_eq!(hold_len(n(1_200), RATE), n(1_000));
        assert_eq!(hold_len(n(3_000), RATE), n(1_000));
        assert_eq!(hold_len(1_000, 0), 0);
        assert!(due(0) && due(LEAD_MS) && !due(LEAD_MS + 1));
    }

    #[test]
    fn decide_stretches_only_when_next_is_late() {
        let r = Some(0.9);
        // 次の区切りが間に合った: 残した分はそのまま前に付く。延ばさない
        let mut g = GapState::default();
        let a = voice(2_000, 1);
        let b = voice(1_500, 2);
        let now = g.on_chunk(r, a.clone(), RATE, true);
        assert_eq!(ms(now.len()), 1_000);
        assert!(g.holding());
        assert_eq!(g.on_tick(r, Some(500), false), None, "まだ溜まっている");
        let next = g.on_chunk(r, b.clone(), RATE, false);
        assert_eq!(next.len(), RATE as usize + b.len());
        assert!(!g.holding(), "最後の文は残さない");
        assert_eq!(g.on_tick(r, Some(0), false), None);
        assert_eq!(g.stretched, 0);
        // 次がまだ: 残りが少なくなったら延ばす
        let mut g = GapState::default();
        g.on_chunk(r, a.clone(), RATE, true);
        let (out, s) = g.on_tick(r, Some(LEAD_MS), false).unwrap();
        let s = s.unwrap();
        assert!(out.len() > RATE as usize);
        assert_eq!((s.nth, g.stretched), (1, 1));
        assert!((100..=120).contains(&s.extra_ms), "{s:?}");
        assert_eq!(g.extra_ms, s.extra_ms);
        assert_eq!(s.src_ms, 1_000);
        // 作り終えた（最後）と分かったら延ばさずに渡す
        let mut g = GapState::default();
        g.on_chunk(r, a.clone(), RATE, true);
        let (out, s) = g.on_tick(r, Some(0), true).unwrap();
        assert_eq!((out.len(), s), (RATE as usize, None));
        // 出口が無ければ延ばさずに渡す
        let mut g = GapState::default();
        g.on_chunk(r, a.clone(), RATE, true);
        let (_, s) = g.on_tick(r, None, false).unwrap();
        assert_eq!(s, None);
        // 黙らせたら捨てる
        let mut g = GapState::default();
        g.on_chunk(r, a, RATE, true);
        g.drop_pending();
        assert_eq!(g.on_tick(r, Some(0), false), None);
    }

    #[test]
    fn limits_per_sentence_and_per_turn() {
        // 1 文あたり: 0.85 倍で 1 秒延ばすと 176 ms、上限 300 ms を超えない
        for r in [0.85f32, 0.9, 0.95, 0.99] {
            let (out, extra) = stretch_tail(&voice(1_000, 3), RATE, r);
            assert!(extra <= MAX_EXTRA_MS, "{r}: {extra}");
            assert_eq!(extra, ms(out.len() - RATE as usize));
        }
        // 元が長くても延びる分は上限で止める（0.5 倍なら 300 ms ぶんの元だけ延ばす）
        assert_eq!(
            stretch_src_len(RATE as usize * 10, RATE, 0.5),
            RATE as usize * 3 / 10
        );
        let (_, extra) = stretch_tail(&voice(1_000, 3), RATE, 0.5);
        assert!((280..=MAX_EXTRA_MS).contains(&extra), "{extra}");
        assert_eq!(stretch_src_len(1_000, RATE, 1.0), 0);
        // 1 回の返事: MAX_PER_TURN 回まで。そのあとはそのまま渡す
        let r = Some(0.9);
        let mut g = GapState::default();
        for i in 0..MAX_PER_TURN + 2 {
            g.on_chunk(r, voice(1_200, i), RATE, true);
            let (out, s) = g.on_tick(r, Some(0), false).unwrap();
            if i < MAX_PER_TURN {
                assert_eq!(s.unwrap().nth, i + 1);
            } else {
                assert_eq!((s, out.len()), (None, RATE as usize), "上限の後");
            }
        }
        assert_eq!(g.stretched, MAX_PER_TURN);
        assert!(g.extra_ms <= MAX_EXTRA_MS * MAX_PER_TURN as u64);
    }

    /// 区切りの並びを流したときに出口へ渡す声（届く・見回りの順を決めた偽の流れ）
    fn feed(ratio: Option<f32>, late: bool) -> (Vec<i16>, Vec<i16>, GapState) {
        let chunks = [
            voice(1_800, 1),
            voice(250, 2),
            voice(900, 3),
            voice(1_400, 4),
        ];
        let mut g = GapState::default();
        let mut out = Vec::new();
        let mut all = Vec::new();
        for (i, c) in chunks.iter().enumerate() {
            all.extend_from_slice(c);
            let more = i + 1 < chunks.len();
            out.extend(g.on_chunk(ratio, c.clone(), RATE, more));
            // 次が届く前の見回り（遅い回は出口の残りが 0 まで減る）
            for b in [800u64, 300, if late { 0 } else { 200 }] {
                if let Some((s, _)) = g.on_tick(ratio, Some(b), false) {
                    out.extend(s);
                }
            }
        }
        if let Some((s, _)) = g.on_tick(ratio, Some(0), true) {
            out.extend(s);
        }
        (out, all, g)
    }

    #[test]
    fn off_is_bit_identical() {
        for late in [false, true] {
            let (out, all, g) = feed(None, late);
            assert_eq!(out, all, "オフはそのまま");
            assert_eq!((g.stretched, g.extra_ms), (0, 0));
        }
        // オンでも次が間に合えば、届いた声の並びは同じ
        let (out, all, g) = feed(Some(0.9), false);
        assert_eq!(out, all);
        assert_eq!(g.stretched, 0);
        // 1.0 倍はオフと同じ
        let (out, all, _) = feed(active_ratio(true, 1.0), true);
        assert_eq!(out, all);
    }

    #[test]
    fn late_next_stretches_by_the_ratio() {
        let (out, all, g) = feed(Some(0.9), true);
        // 延ばすのは次がある 3 文のうち、残せる長さのもの（250 ms の区切りは残さない。900 ms は 700 ms を残す）
        assert_eq!(g.stretched, 2);
        // 延びた長さは数えた合計と同じ（1 回ごとに ms へ切り捨てるので、その分だけ許す）
        let diff = ms(out.len() - all.len());
        assert!(
            (g.extra_ms..=g.extra_ms + g.stretched as u64).contains(&diff),
            "{diff} vs {}",
            g.extra_ms
        );
        // 最後の文の声は延ばさない（終わりがそのまま）
        let last = voice(1_400, 4);
        assert_eq!(&out[out.len() - last.len()..], &last[..]);
    }

    #[test]
    fn wsola_length_follows_the_ratio() {
        for r in [0.85f32, 0.9, 0.95] {
            for src_ms in [300u64, 600, 1_000] {
                let tail = voice(src_ms, 5);
                let (out, extra) = stretch_tail(&tail, RATE, r);
                let n = stretch_src_len(tail.len(), RATE, r);
                assert_eq!(n, tail.len(), "1 秒までは全部延ばす");
                let want = tail.len() as f64 / r as f64;
                let got = out.len() as f64;
                assert!((got - want).abs() <= 2.0, "{r} {src_ms}: {got} vs {want}");
                assert_eq!(extra, ms(out.len() - tail.len()));
                // 延ばした頭は元とつながる（初めの半窓はそのまま）
                assert_eq!(&out[..100], &tail[..100]);
            }
        }
    }
}
