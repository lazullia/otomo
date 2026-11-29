//! r77・r80・r135: つなぎの言葉と、聞いている間のあいづち（前もって作った声）

use super::*;

/// r135: 聞いている間のあいづちの頻度の段（`--backchannel-level low|mid|high`、既定 low）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BcLevel {
    Low,
    Mid,
    High,
}

/// r135: 段ごとの値（ms と回数）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BcPace {
    /// 話し始めからこれだけ話してからの息継ぎで言う
    pub first_ms: u64,
    /// 1 回言ったら、これだけ言わない（話しかけをまたいでも数える）
    pub every_ms: u64,
    /// 1 回の話しかけ（長い話しかけの区切りも含めた 1 つのターン）あたりの上限
    pub max_per_turn: u32,
}

impl BcLevel {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "low" => Some(Self::Low),
            "mid" => Some(Self::Mid),
            "high" => Some(Self::High),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Mid => "mid",
            Self::High => "high",
        }
    }
    pub fn pace(self) -> BcPace {
        match self {
            Self::Low => BcPace {
                first_ms: 6_000,
                every_ms: 10_000,
                max_per_turn: 2,
            },
            Self::Mid => BcPace {
                first_ms: 5_000,
                every_ms: 8_000,
                max_per_turn: 2,
            },
            Self::High => BcPace {
                first_ms: 4_000,
                every_ms: 6_000,
                max_per_turn: 3,
            },
        }
    }
}

/// r135: あいづちの言葉（短いものだけ。順に使い、続けて同じにならない）
/// 2026-11-22: 「そっか」「ふんふん」「ほー」を足した（同じ音が続かない順）
pub const BC_TEXTS: &[&str] = &["うん", "うんうん", "へえ", "なるほど", "そっか", "ふんふん", "ほー"];
/// r135: 息継ぎとみなす黙り（ms）。話し終えの待ち（既定 700）より短く、下見（既定 250）より後
pub const BC_BREATH_MS: u64 = 400;
/// r135: あいづちの音の長さに足して、マイクを数えないでおく長さ（ms。出口を開ける遅れと残響の分）
pub const BC_HOLD_TAIL_MS: u64 = 250;
/// r135: あいづちの声の大きさ（返事の声に対して。r80 の 0.6 より少し小さく）
pub const BC_GAIN: f32 = 0.55;

/// r135（r80 を置き換え）: 聞いている間のあいづち（既定オン、`--no-backchannel` で None）。相手が長めに話している途中の
/// 息継ぎ（`EndpointEvent::Breath`）で、前もって作った小さめの声を 1 回鳴らす。言ってよいか（会話の中か・黙らせる等）は
/// 呼ぶ側が決め、ここは段の値（最初に待つ長さ・間隔・1 回の話しかけの上限）と言葉の順番だけを見る
pub struct Backchannel {
    /// (文, 標本, 周波数)。順に使う。空なら言わない（声を作れなかった）
    pub voices: Vec<(String, Vec<i16>, u32)>,
    pub level: BcLevel,
    pub next: usize,
    /// 最後に言った時刻（ms）
    pub last_at: Option<u64>,
    /// 今のターンの番号と、そのターンで言った回数
    pub turn: u64,
    pub in_turn: u32,
    /// 起動してから言った回数（終わりのまとめ）
    pub total: u32,
}

impl Backchannel {
    pub fn new(voices: Vec<(String, Vec<i16>, u32)>, level: BcLevel) -> Self {
        Self {
            voices,
            level,
            next: 0,
            last_at: None,
            turn: 0,
            in_turn: 0,
            total: 0,
        }
    }

    /// 段の値で、今の息継ぎで言ってよいか（言ってよい条件はほかに呼ぶ側が見る）。状態は変えない
    pub fn due(&self, turn: u64, talk_ms: u64, now: u64) -> bool {
        let p = self.level.pace();
        let in_turn = if turn == self.turn { self.in_turn } else { 0 };
        !self.voices.is_empty()
            && talk_ms >= p.first_ms
            && in_turn < p.max_per_turn
            && self.last_at.is_none_or(|t| now >= t + p.every_ms)
    }

    /// 言うと決めた。次の言葉（文, 標本, 周波数）を取り、数える
    pub fn take(&mut self, turn: u64, now: u64) -> Option<(String, Vec<i16>, u32)> {
        if self.voices.is_empty() {
            return None;
        }
        if turn != self.turn {
            self.turn = turn;
            self.in_turn = 0;
        }
        let v = self.voices[self.next % self.voices.len()].clone();
        self.next += 1;
        self.in_turn += 1;
        self.total += 1;
        self.last_at = Some(now);
        Some(v)
    }
}

impl Drop for Backchannel {
    fn drop(&mut self) {
        for (_, s, _) in self.voices.iter_mut() {
            s.fill(0);
        }
    }
}

/// r135: あいづちを今は言わない理由（無ければ言ってよい）。呼びかけが無く捨てる話・おやすみモード・ポモドーロの作業中・
/// 静かにする時間・黙らせている・集中中・外のイベントの夜間の無音。`heard` は、この話しかけが答える話か（呼びかけ無しで
/// 答える窓の中・`--wake-off`、または下見の文に呼びかけがあった）
pub fn bc_hold(l: &LiveCfg, heard: bool) -> Option<&'static str> {
    bc_hold_parts(
        heard,
        l.story.as_ref().is_some_and(|s| s.active()),
        l.pomodoro.as_ref(),
        l.inbox.as_ref(),
        l.ext.as_ref(),
    )
}

/// r135: `bc_hold` の中身（試験で `LiveCfg` を丸ごと作らないため）
fn bc_hold_parts(
    heard: bool,
    story: bool,
    pomodoro: Option<&crate::pomodoro::Pomodoro>,
    inbox: Option<&InboxCfg>,
    ext: Option<&ExtCfg>,
) -> Option<&'static str> {
    if !heard {
        return Some("呼びかけが無く、捨てる話かもしれない");
    }
    if story {
        return Some("おやすみモードの間");
    }
    if pomodoro.is_some_and(|p| p.quiet()) {
        return Some("ポモドーロの作業中");
    }
    if let Some(ic) = inbox {
        let t = ic.clock.now();
        if ic.gate.quiet.is_some_and(|q| q.contains(ic.clock.hour(t))) {
            return Some("静かにする時間");
        }
        if ic.gate.muted(t) {
            return Some("黙らせている");
        }
        if ic.gate.focused() {
            return Some("集中中");
        }
    }
    if let Some(x) = ext {
        let p = &x.gate.policy;
        let t = x.clock.now();
        let min = ((t + p.offset_s).rem_euclid(crate::notice::DAY_S) / 60) as u32;
        if p.quiet.is_some_and(|q| q.contains(min)) {
            return Some("外のイベントの夜間の無音");
        }
        if x.gate.focus {
            return Some("ポモドーロの作業中");
        }
    }
    None
}

/// r77: つなぎの言葉（`docs/records/duplex-design-r75.md` 7 章。オーナーの回答 Q3「問いかけの時と遅れる時だけ」）。
/// 起動時に前もって作った声（メモリの中だけ）。返事を考えている間に出口へ入れ、返事の声はその後ろに続ける
pub struct Fillers {
    /// 問いかけのとき（聞いた文が `turn_end::is_question`）。(文, 標本, 周波数)
    pub question: Vec<(String, Vec<i16>, u32)>,
    /// 遅れるとき（聞き取りから `delay_ms` たっても返事が来ない）
    pub delay: Vec<(String, Vec<i16>, u32)>,
    pub delay_ms: u64,
    pub next_q: usize,
    pub next_d: usize,
}

/// r77: 既定の、遅れるときのつなぎの言葉を出すまで（聞き取りから ms）。返事は中央 0.9 秒（§77 の記録）なので、遅い回だけ
pub const DEFAULT_FILLER_DELAY_MS: u64 = 2_000;
/// r77: つなぎの言葉の文
/// 2026-11-22: 「んー、そうだなあ」「えーっとね」「ちょっと考えるね」「んーとね、待ってて」を足した
pub const FILLER_QUESTION: &[&str] = &["えっとね", "んー、そうだなあ", "うーんとね", "えーっとね"];
pub const FILLER_DELAY: &[&str] = &["ちょっと待ってね", "ちょっと考えるね", "んーとね、待ってて"];

impl Fillers {
    /// 問いかけなら `question`、そうでなければ `delay` から順に 1 つ
    pub(super) fn pick(&mut self, question: bool) -> Option<(String, Vec<i16>, u32)> {
        let (list, next) = if question {
            (&self.question, &mut self.next_q)
        } else {
            (&self.delay, &mut self.next_d)
        };
        if list.is_empty() {
            return None;
        }
        let f = list[*next % list.len()].clone();
        *next += 1;
        Some(f)
    }
}

impl Drop for Fillers {
    fn drop(&mut self) {
        for (_, s, _) in self.question.iter_mut().chain(self.delay.iter_mut()) {
            s.fill(0);
        }
    }
}

/// r77: つなぎの言葉を選んで入れ、口を動かし始める。入れたら記録に 1 行
#[allow(clippy::too_many_arguments)]
pub(super) fn play_filler(
    fl: Option<&mut Fillers>,
    question: bool,
    expect: u32,
    pb: &mut Option<StreamPlayback>,
    lip: &mut StreamLip,
    c: &mut Conductor,
    turn: &mut Turn,
    last_lip_rebuild: &mut u64,
    now: u64,
    log: &mut Logger,
) {
    // Discord のチャットの回は声を出さない
    if crate::discord_audio::chat_turn() {
        return;
    }
    let Some((text, mut smp, rate)) = fl.and_then(|f| f.pick(question)) else {
        return;
    };
    turn.filler = true;
    match push_filler(&mut smp, rate, expect, pb, lip, turn) {
        Some(ms) => {
            turn.filler_end = Some(now + ms);
            if !turn.started_speech {
                turn.started_speech = c.start_speech(lip.track(), u64::MAX, now).is_ok();
                *last_lip_rebuild = now;
            }
            log.line(format!(
                "つなぎの言葉（{}）: 「{text}」（{ms} ms。前もって作った声）",
                if question { "問いかけ" } else { "遅れ" }
            ));
        }
        None => log.line("つなぎの言葉を入れられない（出口が無いか、声の周波数が違う）".into()),
    }
}

/// r77: つなぎの言葉を出口に入れる（口の動きにも入れる）。出口が無い・周波数が違うときは入れない。入れたら声の長さ（ms）
pub(super) fn push_filler(
    s: &mut [i16],
    rate: u32,
    expect: u32,
    pb: &mut Option<StreamPlayback>,
    lip: &mut StreamLip,
    turn: &mut Turn,
) -> Option<u64> {
    let p = pb.as_mut()?;
    if rate != expect || rate == 0 || s.is_empty() {
        s.fill(0);
        return None;
    }
    lip.push(s, rate);
    p.push(s);
    turn.sent.extend_from_slice(s);
    let ms = s.len() as u64 * 1000 / rate as u64;
    s.fill(0);
    Some(ms)
}

#[cfg(test)]
mod backchannel_tests {
    use super::*;

    fn voices() -> Vec<(String, Vec<i16>, u32)> {
        BC_TEXTS
            .iter()
            .map(|t| (t.to_string(), vec![100i16; 4_000], 16_000))
            .collect()
    }

    fn inbox(tag: &str, gate: crate::notice::NoticeGate, hms: (u32, u32, u32)) -> InboxCfg {
        let none = std::env::temp_dir().join(format!("dc-r135-{tag}-none"));
        InboxCfg {
            inbox: crate::inbox::Inbox::open(&none, &none.join("inbox-read.tsv")),
            every_ms: 1000,
            gate,
            clock: crate::notice::Clock::simulated(9 * 3600, hms, 1),
            after_talk_ms: 0,
        }
    }

    #[test]
    fn r135_level_values() {
        assert_eq!(BcLevel::parse("low"), Some(BcLevel::Low));
        assert_eq!(BcLevel::parse("mid"), Some(BcLevel::Mid));
        assert_eq!(BcLevel::parse("high"), Some(BcLevel::High));
        assert_eq!(BcLevel::parse("max"), None);
        let v = |l: BcLevel| {
            let p = l.pace();
            (p.first_ms, p.every_ms, p.max_per_turn)
        };
        assert_eq!(v(BcLevel::Low), (6_000, 10_000, 2));
        assert_eq!(v(BcLevel::Mid), (5_000, 8_000, 2));
        assert_eq!(v(BcLevel::High), (4_000, 6_000, 3));
        // 息継ぎは話し終えの待ち（既定 700）より短く、下見（既定 250）より後。声は返事より小さい
        let hang = EndpointConfig::default().hang_ms;
        assert!(crate::turn_end::DEFAULT_EARLY_MS < BC_BREATH_MS && BC_BREATH_MS < hang);
        assert!((0.5..=0.6).contains(&BC_GAIN));
        assert!(BC_TEXTS.iter().all(|t| t.chars().count() <= 4));
    }

    #[test]
    fn r135_long_talk_only_and_interval_and_cap() {
        let mut b = Backchannel::new(voices(), BcLevel::High);
        // 短い話しかけ（最初に待つ 4 秒より前の息継ぎ）では言わない
        assert!(!b.due(1, 3_900, 10_000));
        assert!(b.due(1, 4_200, 10_000));
        let (t, _, _) = b.take(1, 10_000).unwrap();
        assert_eq!(t, "うん");
        // 間隔（6 秒）の中は言わない
        assert!(!b.due(1, 8_000, 15_999));
        assert!(b.due(1, 10_000, 16_000));
        assert_eq!(b.take(1, 16_000).unwrap().0, "うんうん");
        assert_eq!(b.take(1, 22_000).unwrap().0, "へえ");
        // 1 回の話しかけの上限（3 回）
        assert!(!b.due(1, 30_000, 40_000));
        // 次の話しかけでは数え直す（間隔は話しかけをまたいでも数える）
        assert!(!b.due(2, 9_000, 25_000));
        assert!(b.due(2, 9_000, 28_000));
        assert_eq!(b.take(2, 28_000).unwrap().0, "なるほど");
        assert_eq!(b.total, 4);
        // low は 2 回まで・10 秒あける
        let mut lo = Backchannel::new(voices(), BcLevel::Low);
        assert!(!lo.due(1, 5_000, 0));
        lo.take(1, 0);
        assert!(!lo.due(1, 20_000, 9_999));
        lo.take(1, 10_000);
        assert!(!lo.due(1, 40_000, 30_000));
    }

    #[test]
    fn r135_no_voices_never_says() {
        // 声を前もって作れなかったら言わない（話しかけの最中に作るのを待たない）
        let mut b = Backchannel::new(Vec::new(), BcLevel::High);
        assert!(!b.due(1, 60_000, 100_000));
        assert!(b.take(1, 100_000).is_none());
        assert_eq!(b.total, 0);
    }

    #[test]
    fn r135_hold_reasons() {
        let h = |heard: bool, story: bool, ic: Option<&InboxCfg>| {
            bc_hold_parts(heard, story, None, ic, None)
        };
        assert_eq!(h(true, false, None), None);
        // 呼びかけの無い話（捨てる話）の最中は言わない
        assert_eq!(
            h(false, false, None),
            Some("呼びかけが無く、捨てる話かもしれない")
        );
        assert_eq!(h(true, true, None), Some("おやすみモードの間"));
        // 黙らせている（M）
        let mut g = crate::notice::NoticeGate::new(None, 0, None);
        let c = crate::notice::Clock::simulated(9 * 3600, (9, 0, 0), 1);
        g.toggle_mute(c.now());
        assert_eq!(
            h(true, false, Some(&inbox("mute", g, (9, 0, 0)))),
            Some("黙らせている")
        );
        // 静かにする時間（夜）
        let g = crate::notice::NoticeGate::new(crate::inbox::Quiet::parse("23-7"), 9 * 3600, None);
        assert_eq!(
            h(true, false, Some(&inbox("quiet", g, (23, 30, 0)))),
            Some("静かにする時間")
        );
        // 集中中（F）
        let mut g = crate::notice::NoticeGate::new(None, 9 * 3600, None);
        g.toggle_focus();
        assert_eq!(
            h(true, false, Some(&inbox("focus", g, (9, 0, 0)))),
            Some("集中中")
        );
        // ポモドーロの作業中
        let clock = crate::notice::Clock::simulated(9 * 3600, (9, 0, 0), 1);
        let t = clock.now();
        let mut p = crate::pomodoro::Pomodoro::new(Default::default(), clock, t).0;
        p.start(t);
        assert!(p.quiet());
        assert_eq!(
            bc_hold_parts(true, false, Some(&p), None, None),
            Some("ポモドーロの作業中")
        );
    }
}
