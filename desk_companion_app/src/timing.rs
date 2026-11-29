//! 応答の時間の区切り（r5）。r3 の `timeline` と同じ考え方で、作りながら鳴らす形のために「最初の声が届いた」を足した。
//!
//! 応答の時間 = 話し終え（入力の最後の音を渡し終えた時刻）→ 声の出始め（再生の位置が 0 を超えた最初の時刻）。
//! 「文を渡してから声の出始め」= 聞き取りの結果（返答の文を声の作り手に渡した時刻）→ 声の出始め（r3・r4 と同じ測り方）。

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    SpeechEnd,
    /// r12: 聞き取りの結果が出た（返事を考える前）。無いときは `Recognized` と同じとみなす
    Heard,
    /// 返答の文ができて声の作り手に渡した
    Recognized,
    /// r133: LLM の最初の字が届いた（`--llm-stream` の返事だけ。返事が届いた時刻から、頼んでからの時間の差で戻して付ける）
    LlmFirst,
    VoiceFirst,
    VoiceDone,
    SoundStart,
}

#[derive(Debug, Default, Clone)]
pub struct Timing {
    marks: Vec<(Mark, u64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Breakdown {
    /// 話し終え → 返答の文（r12 から、聞き取り＋返事を考える）
    pub recognize_ms: u64,
    /// r12: 話し終え → 聞き取りの結果
    pub asr_ms: u64,
    /// r12: 聞き取りの結果 → 返答の文（返事を考える時間。固定の返事なら 0 に近い）
    pub think_ms: u64,
    /// 文を渡す → 最初の声が届く
    pub first_voice_ms: u64,
    /// 最初の声が届く → 声の出始め
    pub start_ms: u64,
    /// 文を渡す → 声の出始め
    pub text_to_sound_ms: u64,
    /// 話し終え → 声の出始め（応答の時間）
    pub total_ms: u64,
}

impl Breakdown {
    pub fn within_2s(&self) -> bool {
        self.total_ms <= 2_000
    }
}

impl Timing {
    pub fn mark(&mut self, m: Mark, at: u64) -> bool {
        if self.get(m).is_some() {
            return false;
        }
        self.marks.push((m, at));
        true
    }

    pub fn get(&self, m: Mark) -> Option<u64> {
        self.marks.iter().find(|(x, _)| *x == m).map(|(_, t)| *t)
    }

    /// 声を作り終えるのは声の出始めの後でもよい（作りながら鳴らすため）。
    pub fn breakdown(&self) -> Option<Breakdown> {
        let e = self.get(Mark::SpeechEnd)?;
        let r = self.get(Mark::Recognized)?;
        let f = self.get(Mark::VoiceFirst)?;
        let s = self.get(Mark::SoundStart)?;
        let h = self.get(Mark::Heard).unwrap_or(r);
        if !(e <= h && h <= r && r <= f && f <= s) {
            return None;
        }
        Some(Breakdown {
            recognize_ms: r - e,
            asr_ms: h - e,
            think_ms: r - h,
            first_voice_ms: f - r,
            start_ms: s - f,
            text_to_sound_ms: s - r,
            total_ms: s - e,
        })
    }
}

/// 最小・中央・最大。
pub fn summarize(v: &[u64]) -> Option<(u64, u64, u64)> {
    if v.is_empty() {
        return None;
    }
    let mut w = v.to_vec();
    w.sort_unstable();
    Some((w[0], w[w.len() / 2], w[w.len() - 1]))
}

/// r133: 区間ごとに持つ件数（直近）。これより古い分は捨てる
pub const LATENCY_KEEP: usize = 512;

/// r133: 1 回の話しかけの区間。LLM の 2 つは聞き取りの結果から測る（流れでない返事とも比べられるように）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Span {
    /// 話し終え → 聞き取りの結果
    Asr,
    /// 聞き取りの結果 → LLM の最初の字（`--llm-stream` の LLM の返事だけ）
    LlmFirst,
    /// 聞き取りの結果 → LLM の終わり（LLM の返事だけ）
    LlmDone,
    /// 返答の文を渡す → 最初の声が届く
    TtsFirst,
    /// 最初の声が届く → スピーカーに出し始める
    OutStart,
    /// 話し終え → スピーカーに出し始める
    Total,
}

impl Span {
    pub const ALL: [Span; 6] = [
        Span::Asr,
        Span::LlmFirst,
        Span::LlmDone,
        Span::TtsFirst,
        Span::OutStart,
        Span::Total,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Span::Asr => "聞き取り",
            Span::LlmFirst => "LLM の最初の字",
            Span::LlmDone => "LLM の終わり",
            Span::TtsFirst => "最初の声",
            Span::OutStart => "出し始め",
            Span::Total => "合計",
        }
    }
}

/// r133: 直近 `cap` 件だけ持つ輪。足すのは配列への 1 回の書き込みだけ
#[derive(Debug, Clone)]
pub struct Ring {
    buf: Vec<u64>,
    next: usize,
    cap: usize,
}

impl Ring {
    pub fn new(cap: usize) -> Self {
        Self {
            buf: Vec::new(),
            next: 0,
            cap: cap.max(1),
        }
    }
    pub fn push(&mut self, v: u64) {
        if self.buf.len() < self.cap {
            self.buf.push(v);
        } else {
            self.buf[self.next] = v;
        }
        self.next = (self.next + 1) % self.cap;
    }
    pub fn values(&self) -> &[u64] {
        &self.buf
    }
}

/// r133: 小さい方から数えて `p` %（最も近い順位。並べて `ceil(p×n/100)` 番目）。空なら None
pub fn percentile(v: &[u64], p: u32) -> Option<u64> {
    if v.is_empty() {
        return None;
    }
    let mut w = v.to_vec();
    w.sort_unstable();
    Some(w[pct_index(w.len(), p)])
}

fn pct_index(n: usize, p: u32) -> usize {
    let rank = (p.min(100) as usize * n).div_ceil(100).max(1);
    rank - 1
}

/// p50 と p95（並べるのは 1 回）
pub fn p50_p95(v: &[u64]) -> Option<(u64, u64)> {
    if v.is_empty() {
        return None;
    }
    let mut w = v.to_vec();
    w.sort_unstable();
    Some((w[pct_index(w.len(), 50)], w[pct_index(w.len(), 95)]))
}

/// r136: 出口の音切れ（話し始めた後、終わりを知らせる前に、届いた声が足りず無音で埋めたコールバックの回数）の数えの名前
pub const UNDERRUN_COUNT: &str = "出口の音切れ";

/// r133: 区間ごとの遅れ（直近 `LATENCY_KEEP` 件）。1 回の話しかけを終えたときに `record` する。
/// p50・p95 はまとめを出すときだけ数える。ほかの数え（出口の音切れ・追いつきなど）は `count` で名前ごとに足せる
#[derive(Debug, Clone)]
pub struct Latency {
    spans: [Ring; 6],
    keep: usize,
    /// 数えた話しかけの回数（上限で捨てた分も含む）
    pub turns: u64,
    /// 前の印より早く来た印（先回りで聞き取りより前に LLM が字を返した、など）を 0 ms として数えた回数
    pub early: u64,
    /// 名前ごとの数え（数だけ）
    pub counts: Vec<(&'static str, u64)>,
    /// r141: 名前ごとの長さの合計（ms。`--gap-stretch` の延ばした長さなど）
    pub ms_counts: Vec<(&'static str, u64)>,
}

impl Default for Latency {
    fn default() -> Self {
        Self::with_keep(LATENCY_KEEP)
    }
}

impl Latency {
    pub fn with_keep(keep: usize) -> Self {
        Self {
            spans: std::array::from_fn(|_| Ring::new(keep)),
            keep: keep.max(1),
            turns: 0,
            early: 0,
            counts: Vec::new(),
            ms_counts: Vec::new(),
        }
    }

    /// `Span` の並びは `Span::ALL` と同じ
    pub fn values(&self, s: Span) -> &[u64] {
        self.spans[s as usize].values()
    }

    /// 名前ごとの数えに `n` を足す（無ければ作る）
    pub fn count(&mut self, name: &'static str, n: u64) {
        match self.counts.iter_mut().find(|(k, _)| *k == name) {
            Some((_, v)) => *v += n,
            None => self.counts.push((name, n)),
        }
    }

    /// r141: 名前ごとの長さの合計に `ms` を足す（無ければ作る）。行の終わりに「、名前 合計 N ms」と出る
    pub fn count_ms(&mut self, name: &'static str, ms: u64) {
        match self.ms_counts.iter_mut().find(|(k, _)| *k == name) {
            Some((_, v)) => *v += ms,
            None => self.ms_counts.push((name, ms)),
        }
    }

    /// r141: `--gap-stretch` で文の終わりを延ばした回数と延びた合計 ms を足す（オンの回だけ呼ぶ。0 回でも名前は出る）
    pub fn record_stretch(&mut self, times: u32, extra_ms: u64) {
        self.count(crate::gap_stretch::STRETCH_COUNT, times as u64);
        self.count_ms(crate::gap_stretch::STRETCH_MS, extra_ms);
    }

    /// 1 回の話しかけの印から区間を足す。両端の印が揃う区間だけ数える。後ろの印が前の印より早ければ 0 ms とし、`early` を数える。
    /// `from_llm` でなければ（固定の返事・聞き取りが空など）LLM の 2 つは数えない
    pub fn record(&mut self, t: &Timing, from_llm: bool) {
        self.turns += 1;
        let e = t.get(Mark::SpeechEnd);
        let h = t.get(Mark::Heard);
        let r = t.get(Mark::Recognized);
        let f = t.get(Mark::VoiceFirst);
        let s = t.get(Mark::SoundStart);
        let lf = t.get(Mark::LlmFirst).filter(|_| from_llm);
        let lr = r.filter(|_| from_llm);
        for (span, a, b) in [
            (Span::Asr, e, h),
            (Span::LlmFirst, h, lf),
            (Span::LlmDone, h, lr),
            (Span::TtsFirst, r, f),
            (Span::OutStart, f, s),
            (Span::Total, e, s),
        ] {
            if let (Some(a), Some(b)) = (a, b) {
                if b < a {
                    self.early += 1;
                }
                self.spans[span as usize].push(b.saturating_sub(a));
            }
        }
    }

    /// r136: 返事 1 回の区間（`record`）と、その回の出口の音切れの数（`StreamPlayback::underruns`）を足す。
    /// 音切れは 0 回でも数えるので、返事を 1 回でも終えれば行の終わりに「、出口の音切れ N 回」が出る
    pub fn record_turn(&mut self, t: &Timing, from_llm: bool, underruns: usize) {
        self.record(t, from_llm);
        self.count(UNDERRUN_COUNT, underruns as u64);
    }

    /// まとめの文（日本語の 1 行）。`head` は行の頭（「まとめ（区間の遅れ）」など）
    pub fn line(&self, head: &str) -> String {
        let parts: Vec<String> = Span::ALL
            .iter()
            .map(|s| {
                let v = self.values(*s);
                match p50_p95(v) {
                    Some((p50, p95)) => {
                        format!("{} {} 件 p50 {p50}・p95 {p95} ms", s.label(), v.len())
                    }
                    None => format!("{} 0 件", s.label()),
                }
            })
            .collect();
        let mut l = format!(
            "{head}: {} 回（直近 {} 件まで）。{}。前の印より早く来て 0 ms とした {} 回",
            self.turns,
            self.keep,
            parts.join("、"),
            self.early
        );
        for (k, v) in &self.counts {
            l.push_str(&format!("、{k} {v} 回"));
        }
        for (k, v) in &self.ms_counts {
            l.push_str(&format!("、{k} 合計 {v} ms"));
        }
        l
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breakdown_allows_voice_done_after_sound() {
        let mut t = Timing::default();
        t.mark(Mark::SpeechEnd, 100);
        t.mark(Mark::Recognized, 900);
        t.mark(Mark::VoiceFirst, 1_000);
        t.mark(Mark::SoundStart, 1_020);
        t.mark(Mark::VoiceDone, 2_500);
        assert!(!t.mark(Mark::SpeechEnd, 5));
        let b = t.breakdown().unwrap();
        assert_eq!(
            b,
            Breakdown {
                recognize_ms: 800,
                asr_ms: 800,
                think_ms: 0,
                first_voice_ms: 100,
                start_ms: 20,
                text_to_sound_ms: 120,
                total_ms: 920
            }
        );
        assert!(b.within_2s());
        let mut t2 = t.clone();
        t2.marks.retain(|(m, _)| *m != Mark::Recognized);
        t2.mark(Mark::Heard, 300);
        t2.mark(Mark::Recognized, 900);
        let b = t2.breakdown().unwrap();
        assert_eq!(
            (b.asr_ms, b.think_ms, b.recognize_ms, b.total_ms),
            (200, 600, 800, 920)
        );
    }

    #[test]
    fn out_of_order_or_missing_is_none() {
        let mut t = Timing::default();
        t.mark(Mark::SpeechEnd, 100);
        assert!(t.breakdown().is_none());
        t.mark(Mark::Recognized, 50);
        t.mark(Mark::VoiceFirst, 60);
        t.mark(Mark::SoundStart, 70);
        assert!(t.breakdown().is_none());
        assert_eq!(summarize(&[3, 1, 2]), Some((1, 2, 3)));
        assert_eq!(summarize(&[]), None);
    }

    fn turn(marks: &[(Mark, u64)]) -> Timing {
        let mut t = Timing::default();
        for (m, at) in marks {
            t.mark(*m, *at);
        }
        t
    }

    #[test]
    fn r133_percentiles_empty_one_even_and_order() {
        assert_eq!(percentile(&[], 50), None);
        assert_eq!(p50_p95(&[]), None);
        assert_eq!(p50_p95(&[7]), Some((7, 7)));
        // 偶数件: p50 は下の真ん中（最も近い順位）、p95 は最大
        assert_eq!(p50_p95(&[40, 10, 30, 20]), Some((20, 40)));
        assert_eq!(percentile(&[40, 10, 30, 20], 0), Some(10));
        assert_eq!(percentile(&[40, 10, 30, 20], 100), Some(40));
        assert_eq!(percentile(&[40, 10, 30, 20], 200), Some(40));
        // 1..=100: p50=50、p95=95
        let v: Vec<u64> = (1..=100).rev().collect();
        assert_eq!(p50_p95(&v), Some((50, 95)));
        // 1..=20: p95 は 19 番目
        let v: Vec<u64> = (1..=20).collect();
        assert_eq!(p50_p95(&v), Some((10, 19)));
    }

    #[test]
    fn r133_ring_keeps_only_the_latest() {
        let mut r = Ring::new(3);
        for v in 1..=5 {
            r.push(v);
        }
        let mut got = r.values().to_vec();
        got.sort_unstable();
        assert_eq!(got, vec![3, 4, 5]);
        let mut l = Latency::with_keep(4);
        for i in 0..10u64 {
            l.record(
                &turn(&[(Mark::SpeechEnd, 0), (Mark::Heard, 100 * (i + 1))]),
                false,
            );
        }
        assert_eq!(l.turns, 10);
        assert_eq!(l.values(Span::Asr).len(), 4);
        assert_eq!(p50_p95(l.values(Span::Asr)), Some((800, 1_000)));
        assert!(Latency::default().line("x").contains("直近 512 件まで"));
    }

    #[test]
    fn r133_record_a_streamed_turn() {
        let mut l = Latency::default();
        l.record(
            &turn(&[
                (Mark::SpeechEnd, 1_000),
                (Mark::Heard, 1_300),
                (Mark::LlmFirst, 1_500),
                (Mark::Recognized, 1_900),
                (Mark::VoiceFirst, 2_400),
                (Mark::SoundStart, 2_410),
                (Mark::VoiceDone, 3_000),
            ]),
            true,
        );
        let got: Vec<&[u64]> = Span::ALL.iter().map(|s| l.values(*s)).collect();
        assert_eq!(
            got,
            vec![&[300u64][..], &[200], &[600], &[500], &[10], &[1_410]]
        );
        assert_eq!(l.early, 0);
    }

    #[test]
    fn r133_record_survives_odd_turns() {
        let mut l = Latency::default();
        // 声が返答の文より先に届いた（先に作り始めた区切り）: 0 ms として数える
        l.record(
            &turn(&[
                (Mark::SpeechEnd, 0),
                (Mark::Heard, 100),
                (Mark::VoiceFirst, 150),
                (Mark::Recognized, 200),
                (Mark::SoundStart, 160),
            ]),
            true,
        );
        assert_eq!(l.values(Span::TtsFirst), &[0]);
        assert_eq!(l.values(Span::OutStart), &[10]);
        assert_eq!(
            l.values(Span::LlmFirst),
            &[] as &[u64],
            "流れでなければ数えない"
        );
        assert_eq!(l.values(Span::LlmDone), &[100]);
        assert_eq!(l.early, 1);
        // 先回り: 聞き取りの結果より前に LLM の最初の字が届いていた → 0 ms
        l.record(
            &turn(&[
                (Mark::SpeechEnd, 0),
                (Mark::LlmFirst, 50),
                (Mark::Heard, 300),
                (Mark::Recognized, 400),
            ]),
            true,
        );
        assert_eq!(l.values(Span::LlmFirst), &[0]);
        assert_eq!(l.early, 2);
        // 聞き取りが空で固定の返事（LLM なし）: LLM の 2 つは数えない
        l.record(
            &turn(&[
                (Mark::SpeechEnd, 0),
                (Mark::Heard, 200),
                (Mark::LlmFirst, 210),
                (Mark::Recognized, 220),
            ]),
            false,
        );
        assert_eq!(l.values(Span::LlmDone).len(), 2);
        assert_eq!(l.values(Span::LlmFirst).len(), 1);
        assert_eq!(l.values(Span::Asr), &[100, 300, 200]);
        // 印が何も無い・声が出なかった回も壊れない（合計は数えない）
        l.record(&Timing::default(), true);
        l.record(&turn(&[(Mark::SpeechEnd, 5)]), true);
        assert_eq!(l.turns, 5);
        assert_eq!(l.values(Span::Total), &[160]);
    }

    #[test]
    fn r133_summary_line() {
        let mut l = Latency::default();
        assert_eq!(
            l.line("まとめ（区間の遅れ）"),
            "まとめ（区間の遅れ）: 0 回（直近 512 件まで）。聞き取り 0 件、LLM の最初の字 0 件、LLM の終わり 0 件、最初の声 0 件、出し始め 0 件、合計 0 件。前の印より早く来て 0 ms とした 0 回"
        );
        l.record(
            &turn(&[
                (Mark::SpeechEnd, 0),
                (Mark::Heard, 300),
                (Mark::Recognized, 900),
                (Mark::VoiceFirst, 1_200),
                (Mark::SoundStart, 1_205),
            ]),
            true,
        );
        l.count("出口の音切れ", 2);
        l.count("出口の音切れ", 1);
        assert_eq!(
            l.line("まとめ（区間の遅れ）"),
            "まとめ（区間の遅れ）: 1 回（直近 512 件まで）。聞き取り 1 件 p50 300・p95 300 ms、LLM の最初の字 0 件、LLM の終わり 1 件 p50 600・p95 600 ms、最初の声 1 件 p50 300・p95 300 ms、出し始め 1 件 p50 5・p95 5 ms、合計 1 件 p50 1205・p95 1205 ms。前の印より早く来て 0 ms とした 0 回、出口の音切れ 3 回"
        );
    }

    #[test]
    fn r141_record_stretch_adds_times_and_ms() {
        let t = turn(&[(Mark::SpeechEnd, 0), (Mark::SoundStart, 800)]);
        let mut l = Latency::default();
        // オフ（呼ばない）なら行は今までどおり
        l.record_turn(&t, false, 0);
        assert!(l.line("x").ends_with("、出口の音切れ 0 回"));
        assert!(l.ms_counts.is_empty());
        // オンなら 0 回でも名前が出て、回をまたいで足す
        l.record_stretch(0, 0);
        assert!(
            l.line("x")
                .ends_with("、出口の音切れ 0 回、間を延ばした 0 回、延ばした長さ 合計 0 ms"),
            "{}",
            l.line("x")
        );
        l.record_turn(&t, false, 1);
        l.record_stretch(2, 230);
        l.record_turn(&t, false, 0);
        l.record_stretch(1, 111);
        assert_eq!(l.counts[1], (crate::gap_stretch::STRETCH_COUNT, 3));
        assert_eq!(l.ms_counts, vec![(crate::gap_stretch::STRETCH_MS, 341)]);
        assert!(l
            .line("まとめ（区間の遅れ）")
            .ends_with("、出口の音切れ 1 回、間を延ばした 3 回、延ばした長さ 合計 341 ms"));
    }

    #[test]
    fn r136_record_turn_counts_underruns() {
        let t = turn(&[(Mark::SpeechEnd, 0), (Mark::SoundStart, 800)]);
        let mut l = Latency::default();
        // 音切れ 0 回の回でも数えの名前は出る（行の形は終わりに 1 つ足すだけ）
        l.record_turn(&t, false, 0);
        assert!(
            l.line("x").ends_with("0 ms とした 0 回、出口の音切れ 0 回"),
            "{}",
            l.line("x")
        );
        l.record_turn(&t, false, 4);
        l.record_turn(&t, false, 1);
        assert_eq!(l.turns, 3);
        assert_eq!(l.values(Span::Total), &[800, 800, 800]);
        assert_eq!(l.counts, vec![(UNDERRUN_COUNT, 5)]);
        assert!(l
            .line("まとめ（区間の遅れ）")
            .ends_with("、出口の音切れ 5 回"));
    }
}
