//! 1 回の話しかけの状態（`Turn`・`Phase`）と、声を鳴らし始める時の待ち

use super::*;
use crate::audio_out::CpalOut;

/// r115: 待っている間、声の作り手を温める間隔（秒。鳴らさない）。2026-11-12 朝、02:00 から 5 時間頼みが無く、
/// 朝の一言の最初の声に 25 秒かかった（温まっていれば 2〜3 秒）
pub const VOICE_KEEP_WARM_S: u64 = 900;

pub(super) enum Phase {
    Gap {
        until: u64,
    },
    /// r17: マイクで話し始めを待っている（常駐）
    Waiting,
    Recognizing,
    /// r12: 返事を考えている（LLM）
    Thinking,
    Speaking,
    Done,
}

/// この回のあと、ループの残り（窓の描きなど）へ進むか、すぐ次の回へ移るか
pub(super) enum Flow {
    Go,
    Next,
}

/// r21: 途切れの数えの 1 行（数だけ）。
pub(super) fn gap_line(
    pb: Option<&StreamPlayback>,
    g: &crate::glitch::Count,
    reopened: u32,
) -> String {
    let (n, total, max) = pb.map(|p| p.gaps()).unwrap_or((0, 0, 0));
    format!(
        "途切れの数え: 文と文の間の隙間 {n} 回（合計 {total} ms・最長 {max} ms）、届いた声の中の欠け {} 回・終わりの切れ {} 回・つなぎ目の立ち上がり {} 回（区切り {} 個）、音の出口の開き直し {reopened} 回",
        g.dropouts, g.cut_ends, g.loud_joins, g.chunks
    )
}

/// r18: 声が届いてから、出口が動き出さないとみなすまでの時間（ms）。ふだんの出し始めは 2〜11 ms（r18 の Mac の記録）
pub const REOPEN_AFTER_MS: u64 = 400;

/// r21: 次の区切りが届くまでの見込み（ms）。Mac の測定で、2 つ目の区切りは最初の区切りが届いてから 0.9〜1.6 秒で届いた
pub const NEXT_CHUNK_GUESS_MS: u64 = 1_700;

/// r22: 見積もりの待ちの上限（ms）
pub const HOLD_ADAPTIVE_MAX_MS: u64 = 600;
/// r22: 見積もりに足す余裕（ms）
pub const HOLD_MARGIN_MS: u64 = 150;

/// r22: 次の区切りの生成にかかる時間の見積もり。初めの値は r21 の Mac の記録（長さの予測ありの区切り 240 本ほど）の
/// 字数ごとの中央（4 字 940・8 字台 1293・12 字台 1396・16 字台 1594 ms）に合わせた `700 + 55×字数` ms。
/// 実際にかかった時間との比を移動平均（重み 0.3）で持ち、見積もりに掛ける（0.6〜2.0 倍に収める）。記録は数と時間だけ
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NextGuess {
    pub ratio: f64,
    pub seen: u32,
}

impl Default for NextGuess {
    fn default() -> Self {
        Self {
            ratio: 1.0,
            seen: 0,
        }
    }
}

impl NextGuess {
    pub fn base_ms(chars: usize) -> u64 {
        700 + 55 * chars as u64
    }
    pub fn estimate_ms(&self, chars: usize) -> u64 {
        (Self::base_ms(chars) as f64 * self.ratio).round() as u64
    }
    pub fn learn(&mut self, chars: usize, actual_ms: u64) {
        let r = (actual_ms as f64 / Self::base_ms(chars) as f64).clamp(0.6, 2.0);
        self.ratio = if self.seen == 0 {
            r
        } else {
            0.7 * self.ratio + 0.3 * r
        };
        self.seen += 1;
    }
    /// 最初の区切りの声（`first_voice_ms`）が鳴り終わるまでに次の区切りが届かない見込みの分だけ待つ（上限 `max`）。
    /// 次の区切りが無い（`next_chars` が None）ときは待たない
    pub fn hold_ms(&self, first_voice_ms: u64, next_chars: Option<usize>, max: u64) -> u64 {
        self.hold_ms_with(first_voice_ms, next_chars, HOLD_MARGIN_MS, max)
    }
    pub fn hold_ms_with(
        &self,
        first_voice_ms: u64,
        next_chars: Option<usize>,
        margin: u64,
        max: u64,
    ) -> u64 {
        match next_chars {
            Some(n) => (self.estimate_ms(n) + margin)
                .saturating_sub(first_voice_ms)
                .min(max),
            None => 0,
        }
    }
}

/// r21: 最初の区切りの声の長さ（ms）から、出し始めを待つ時間（ms）を決める。
/// 声が `NEXT_CHUNK_GUESS_MS` より短ければ、その差だけ（最大 `max`）待つ。次の区切りが先に届けばそこで出し始める
pub fn hold_for(first_voice_ms: u64, max: u64) -> u64 {
    NEXT_CHUNK_GUESS_MS.saturating_sub(first_voice_ms).min(max)
}

/// 自分から話し始める回（話しかけを待たない一言・知らせ・調べものの結果など）の始まり。
/// マイクを止め、新しい回の話し終えと聞き取りの印を `now` に付ける（声の前の待ちを 0 として測る）
pub(super) fn own_turn(live: Option<&mut LiveCfg>, now: u64) -> Turn {
    if let Some(m) = live.and_then(|l| l.mic.as_mut()) {
        m.set_muted(true);
    }
    let mut t = Turn::default();
    t.timing.mark(Mark::SpeechEnd, now);
    t.timing.mark(Mark::Heard, now);
    t
}

pub(super) fn own_start(
    live: Option<&mut LiveCfg>,
    lip: &mut StreamLip,
    cut_now: &mut bool,
    out: &mut OutSlot,
    rate: u32,
    now: u64,
    log: &mut Logger,
) -> (Turn, Option<StreamPlayback>) {
    let t = own_turn(live, now);
    lip.wipe();
    *cut_now = false;
    (t, open_out(out, rate, log))
}

/// 声を作り始める。作れなければ記録し、窓の板に出す直近の誤りにする。
pub(super) fn begin_voice(
    voice: &mut dyn VoiceSource,
    text: &str,
    log: &mut Logger,
    now: u64,
    last_error: &mut Option<(String, u64)>,
) {
    if let Err(e) = voice.begin(text) {
        log.line(format!("声を作れない: {e}"));
        *last_error = Some((e, now));
    }
}

pub(super) fn open_out(out: &mut OutSlot, rate: u32, log: &mut Logger) -> Option<StreamPlayback> {
    let o = match out.get(log) {
        Ok(o) => o,
        Err(e) => {
            log.line(format!("音の出口を開けない: {e}（声が届いたら開き直す）"));
            return None;
        }
    };
    let mut r = o.start_stream(rate);
    // r136: `--out-buffer-frames` の大きさで作れず既定に戻したら 1 度だけ書く（ほかの所で開いたときの分もここで書く）
    if let Some(n) = o.take_note() {
        log.line(n);
    }
    // 2026-12-07: 開けなければ機器を探し直して 1 度だけ試す（USB のスピーカーがつながり直したとき）
    if let Err(e) = &r {
        let e = e.clone();
        if out.forget(&e, log) {
            r = match out.get(log) {
                Ok(o) => o.start_stream(rate),
                Err(e) => Err(e),
            };
        }
    }
    match r {
        Ok(p) => Some(p),
        Err(e) => {
            log.line(format!("音の出口を開けない: {e}（声が届いたら開き直す）"));
            None
        }
    }
}

/// r167: 音の出口。既定では起動時に機器を開かず、最初の声のときに開く。
/// `--startup-test-tone` のときだけ起動時に開く（一部のスピーカーは開いたときに機械音を出す）。
pub(super) struct OutSlot {
    inner: Option<CpalOut>,
    buffer_frames: Option<u32>,
    /// r180: `--audio-null`: 機器を開かない出口にする
    null: bool,
}

impl OutSlot {
    pub(super) fn new(buffer_frames: Option<u32>, null: bool) -> Self {
        Self {
            inner: None,
            buffer_frames,
            null,
        }
    }

    pub(super) fn open_now(&mut self, log: &mut Logger) -> Result<(), String> {
        self.get(log).map(|_| ())
    }

    pub(super) fn get(&mut self, log: &mut Logger) -> Result<&CpalOut, String> {
        if self.inner.is_none() {
            let mut o = if self.null {
                CpalOut::open_null()
            } else {
                CpalOut::open_default()?
            };
            if let Some(l) = o.set_buffer_frames(self.buffer_frames) {
                log.line(l);
            }
            log.line(format!("音の出口: {}", o.describe()));
            self.inner = Some(o);
        }
        Ok(self.inner.as_ref().unwrap())
    }

    pub(super) fn get_opt(&self) -> Option<&CpalOut> {
        self.inner.as_ref()
    }

    pub(super) fn start(
        &mut self,
        buf: &desk_companion_proto::audio::AudioBuffer,
        log: &mut Logger,
    ) -> Result<crate::audio_out::Playback, String> {
        match self.get(log)?.start(buf) {
            Err(e) if self.forget(&e, log) => self.get(log)?.start(buf),
            r => r,
        }
    }

    pub(super) fn start_stream(
        &mut self,
        rate: u32,
        log: &mut Logger,
    ) -> Result<StreamPlayback, String> {
        match self.get(log)?.start_stream(rate) {
            Err(e) if self.forget(&e, log) => self.get(log)?.start_stream(rate),
            r => r,
        }
    }

    /// 開けなかったら、覚えていた機器を手放す（次は既定の出力をもう一度探す）。手放したら true。
    fn forget(&mut self, e: &str, log: &mut Logger) -> bool {
        if self.null || self.inner.is_none() {
            return false;
        }
        self.inner = None;
        log.line(format!("音の出口を開けない（{e}）。機器を探し直す"));
        true
    }
}

/// 回す。`rec` は WAV の入力があるときに使う。戻り値は 1 回ごとの結果。
/// r49: 1 回のやり取り（聞き取り→考える→話す）ごとに初めに戻す値。r18〜r46 で `run` の 4 か所に同じ並びで写されていたもの。
pub(super) struct Turn {
    pub(super) timing: Timing,
    pub(super) started_speech: bool,
    pub(super) chunks: usize,
    /// r21: 届いた声の欠けの数え（数だけ。声は書かない）
    pub(super) glc: crate::glitch::Count,
    /// r21: 出し始めを待っている最初の区切り（標本・周波数・出し始める時刻）
    pub(super) held_first: Option<(Vec<i16>, u32, u64)>,
    /// r21: 出口に渡し始めた時刻
    pub(super) out_since: Option<u64>,
    /// r22: 今の回の「最初の区切りが届いた時刻・次の区切りの字数」
    pub(super) learn_from: Option<(u64, usize)>,
    /// r18: この回に出口へ渡した声（出口が動き出さないときに開き直して渡し直すため。メモリの中だけ）
    pub(super) sent: Vec<i16>,
    /// r18: 出口を開き直した回数
    pub(super) reopened: u32,
    pub(super) heard: Option<String>,
    /// r26: --llm-stream で先に作り始めた最初の区切り（考え始めからの ms）
    pub(super) early: Option<(String, u64)>,
    pub(super) rec_ms: Option<u128>,
    pub(super) think_ms: Option<u128>,
    pub(super) from_llm: bool,
    pub(super) mix: Option<&'static str>,
    pub(super) spoken_mix: Option<&'static str>,
    /// r17: 話すときの感情（返事が決まったら決める）
    pub(super) feeling: Emotion,
    pub(super) felt: bool,
    /// r77: つなぎの言葉を入れた（1 回に 1 度まで）。入れた声が鳴り終える見込みの時刻（ms）
    pub(super) filler: bool,
    pub(super) filler_end: Option<u64>,
    /// r104: この回の声を iPad の頁へ流すか（最初の区切りで決める。おやすみモードで、聞いている頁があるとき）
    pub(super) to_web: Option<bool>,
    /// 2026-11-11: 話している間の手（説明は人差し指、ポモドーロを始めるときは胸に手）と、返事の始めの目の切り替え
    pub(super) hand: Hand,
    pub(super) flash: Option<EyeFlash>,
    /// r116: 外のイベントの一言の区切りを集めている（`Config::ext_voice_gather`）
    pub(super) gather: Option<crate::voice::Gather>,
    /// r141: `--gap-stretch` で手元に残した文の終わりと、この回に延ばした数え
    pub(super) gap: crate::gap_stretch::GapState,
    /// r156: 話し始めに出す反応の仕草（1 度だけ取り出す）
    pub(super) react: Option<ReactionKind>,
    /// この回の返事を記憶に保存した（`--memory-reflect` で、割り込みをこの返事の印として数えるため）
    pub(super) remembered: bool,
}

impl Default for Turn {
    fn default() -> Self {
        Turn {
            timing: Timing::default(),
            started_speech: false,
            chunks: 0,
            glc: crate::glitch::Count::default(),
            held_first: None,
            out_since: None,
            learn_from: None,
            sent: Vec::new(),
            reopened: 0,
            heard: None,
            early: None,
            rec_ms: None,
            think_ms: None,
            from_llm: false,
            mix: None,
            spoken_mix: None,
            feeling: Emotion::Calm,
            felt: false,
            filler: false,
            filler_end: None,
            to_web: None,
            hand: Hand::Rest,
            flash: None,
            gather: None,
            gap: crate::gap_stretch::GapState::default(),
            react: None,
            remembered: false,
        }
    }
}

#[cfg(test)]
mod hold_tests {
    use super::*;

    #[test]
    fn history_grows_at_the_back_and_resets_after_a_gap() {
        let mut h = ConvHistory::default();
        // 送ったとおり（日付の塊つき）の文が入る。先回りで別の文を頼んでいたら、ふつうの形
        h.sent("あしたの予定", Some("（いまは …）\n"));
        h.push("あしたの予定", "月曜だね。", 1_000, 4);
        h.sent("下見の文", None);
        h.push("ちがう文", "そうなんだ。", 2_000, 4);
        let c = h.current(3_000);
        assert_eq!(c[0].0, "（いまは …）\n相手: あしたの予定");
        assert_eq!(c[1].0, "相手: ちがう文");
        // 上限を超えたら古い半分を落とす（1 組ずつ落とさない）
        for (i, t) in [3_000u64, 4_000, 5_000].iter().enumerate() {
            h.push(&format!("文{i}"), "うん。", *t, 4);
        }
        let c = h.current(5_500);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].0, "相手: 文1");
        // r101: 「今のは忘れて」で消したら、最後の 1 組を落とす
        h.forget_last();
        assert_eq!(h.current(5_500).len(), 1);
        // 10 分話さなければ別の会話
        assert!(h.current(5_000 + SESSION_GAP_MS + 1).is_empty());
        h.push("また話そう", "うん。", 5_000 + SESSION_GAP_MS + 1, 4);
        assert_eq!(h.current(5_000 + SESSION_GAP_MS + 2).len(), 1);
    }

    #[test]
    fn adaptive_hold_waits_only_what_playback_cannot_hide() {
        let g = NextGuess::default();
        // 実績なし: 16 字の次は 700+880=1580 ms の見込み。最初の声 1200 ms なら 1580+150-1200=530 ms 待つ
        assert_eq!(g.estimate_ms(16), 1_580);
        assert_eq!(g.hold_ms(1_200, Some(16), 600), 530);
        // 最初の区切りが長ければ待たない
        assert_eq!(g.hold_ms(4_000, Some(16), 600), 0);
        // 次が短ければ待ちも短い（4 字: 920+150-1200 → 0）
        assert_eq!(g.hold_ms(1_200, Some(4), 600), 0);
        // 次の区切りが無ければ待たない
        assert_eq!(g.hold_ms(300, None, 600), 0);
        // 上限を超えない
        assert_eq!(g.hold_ms(0, Some(40), 600), 600);
        // 余裕 0・上限 400
        assert_eq!(g.hold_ms_with(1_200, Some(16), 0, 400), 380);
        assert_eq!(g.hold_ms_with(0, Some(40), 0, 400), 400);
        for n in 0..60 {
            for ms in (0..5_000).step_by(250) {
                assert!(g.hold_ms(ms, Some(n), HOLD_ADAPTIVE_MAX_MS) <= HOLD_ADAPTIVE_MAX_MS);
            }
        }
    }

    #[test]
    fn adaptive_guess_learns_from_actual_times() {
        let mut g = NextGuess::default();
        g.learn(10, 2_500); // 基準 1250 の 2 倍
        assert_eq!(g.seen, 1);
        assert!((g.ratio - 2.0).abs() < 1e-9);
        g.learn(10, 1_250);
        assert!((g.ratio - 1.7).abs() < 1e-9);
        g.learn(10, 10); // 0.6 倍より下は 0.6 に収める
        assert!((g.ratio - (0.7 * 1.7 + 0.3 * 0.6)).abs() < 1e-9);
        // 実績で遅いと分かれば待ちが伸びる（上限まで）
        assert!(
            g.hold_ms(1_200, Some(10), 600) > NextGuess::default().hold_ms(1_200, Some(10), 600)
        );
    }

    #[test]
    fn short_first_chunk_waits_only_the_shortfall() {
        assert_eq!(hold_for(1_200, 600), 500);
        assert_eq!(hold_for(400, 600), 600);
        assert_eq!(hold_for(1_700, 600), 0);
        assert_eq!(hold_for(4_000, 600), 0);
        assert_eq!(hold_for(1_200, 0), 0);
    }
}
