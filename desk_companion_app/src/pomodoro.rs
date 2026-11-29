//! r107: ポモドーロ（既定オン、`--no-pomodoro` で外す。起動しただけではタイマーは動かない。オーナーの話 2026-11-11「ポモドーロだっけ、30分毎に5分取ったりするやつ、
//! それはあっても面白そうかも」「うん、試してみてほしい」）。
//!
//! 流れ（長さは分。既定 25 分の作業・5 分の休憩、4 回の作業のあとは 15 分の長い休憩。`--pomodoro-work` などで替えられる）:
//! 1. 声の「ポモドーロ始めて」か、窓のキー F で始める（作業 1 回目）。「ポモドーロ止めて」か、もう一度 F で止める
//!    - r153: 「ポモドーロ50分で始めて」「50分のポモドーロ」「ポモドーロ45分」（漢数字「十」「二十五」「五十」なども）で、
//!      その回だけの作業の長さを指定して始められる（5〜240 分に丸める。休憩は設定のまま。状態ファイルにも残す）
//! 2. 作業の時間が終わると休憩（`cycles` 回目の作業のあとは長い休憩）、休憩が終わると次の作業。止めるまで繰り返す
//!    - r153: 休憩・長い休憩中に「休憩スキップ」「もう再開」「休憩おわり」と言うとすぐ次の作業へ進む
//! 3. 区切りのたびに決めた一言（`break_text`・`long_break_text`・`RESUME_TEXT`）を、待っている間に 1 回話す（`take_cue`）。
//!    r153: 休憩のひとことは完了回数で順に回す（`BREAK_SUGGESTIONS`）。
//!    話している途中・聞き取りの途中に区切りが来たら、終わるまで後に回す（声は割り込まない）
//! 4. 作業の間は `quiet()`。run.rs が知らせ（集中中と同じ扱い）・ラジオの一言・外のイベント（priority high を除く）を控える
//! 5. 「あと何分？」には、今の作業・休憩の残りを分で答える（`remaining_text`）
//!    - r153: ポモドーロが止まっている間の「座りっぱなし」（`sitting_long`）には 1 日 1 回だけ「ポモドーロで区切るのもいいかも。」を添える（`ext.rs`）
//!
//! この型は時刻と状態だけを持つ（声・マイク・記憶は run.rs）。時刻は UNIX 秒で、呼ぶ側が渡す（`notice::Clock` から。
//! `--sim-clock`・`--sim-speed` で確かめられる）。状態ファイル（`--pomodoro-state`）には、今の段・終わりの時刻・回数（と指定した作業分数）だけを
//! 0600 で書く（`run::open_private`）。会話の文は持たない。記憶には「ポモドーロ」の種類と回数だけを数える（run.rs）。

use std::path::PathBuf;

use crate::wake::normalize;

/// 長さ（分）の上限（これより長い値は引数ではじく）
pub const MAX_MINUTES: u32 = 240;
/// 長い休憩までの作業の回数の上限
pub const MAX_CYCLES: u32 = 12;
/// 立て直したとき、終わりの時刻をこれより過ぎていたら続けない（秒。長く止まっていた間の区切りは数えない）
pub const RESUME_GRACE_S: i64 = 10 * 60;
/// 声の頼みとみなす文の長さの上限（揃えた字数。長い文の中の「ポモドーロ」は話題とみなして普段どおり答える）
pub const MAX_INTENT_CHARS: usize = 24;

pub const BREAK_TEXT: &str = "休憩しよっか。";
/// r153: 完了回数で順に回す休憩のひとこと（どれも `BREAK_TEXT` で始まり 30 字以内）
pub const BREAK_SUGGESTIONS: &[&str] = &[
    "休憩しよっか。少し立って伸びをしよう。",
    "休憩しよっか。お水飲んでね。",
    "休憩しよっか。遠くを見て目を休めよう。",
];
pub const RESUME_TEXT: &str = "再開だよ。";
/// r153: 休憩をスキップして作業へ戻るときの返事
pub const SKIP_BREAK_TEXT: &str = "再開だよ。次の作業を始めよう。";
pub const NOT_IN_BREAK_TEXT: &str = "今は休憩中じゃないよ。";
pub const STOPPED_TEXT: &str = "ポモドーロおしまいにするね。おつかれさま。";
pub const NOT_RUNNING_TEXT: &str = "今はポモドーロしてないよ。";

/// r153: 終えた作業の回数で休憩のひとことを順に選ぶ
pub fn break_text(done: u32) -> &'static str {
    let idx = done.saturating_sub(1) as usize % BREAK_SUGGESTIONS.len();
    BREAK_SUGGESTIONS[idx]
}

/// 長い休憩の始まりの一言（`n` は長い休憩までの作業の回数）
pub fn long_break_text(n: u32) -> String {
    format!("{n}回おつかれさま。長めに休憩しよっか。")
}

/// 始めたときの一言
pub fn started_text(work_min: u32) -> String {
    format!("ポモドーロ始めるね。まずは{work_min}分がんばろう。")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PomodoroCfg {
    /// 作業の長さ（分）
    pub work_min: u32,
    /// 休憩の長さ（分）
    pub break_min: u32,
    /// 長い休憩の長さ（分）
    pub long_break_min: u32,
    /// 長い休憩までの作業の回数
    pub cycles: u32,
    /// 状態ファイル（無ければメモリの中だけ。立て直すと止まる）
    pub state_file: Option<PathBuf>,
}

impl Default for PomodoroCfg {
    fn default() -> Self {
        Self {
            work_min: 25,
            break_min: 5,
            long_break_min: 15,
            cycles: 4,
            state_file: None,
        }
    }
}

/// 引数の長さ（分）。1〜`MAX_MINUTES` だけ
pub fn parse_minutes(v: &str) -> Option<u32> {
    v.trim()
        .parse::<u32>()
        .ok()
        .filter(|m| (1..=MAX_MINUTES).contains(m))
}

/// 引数の回数。1〜`MAX_CYCLES` だけ
pub fn parse_cycles(v: &str) -> Option<u32> {
    v.trim()
        .parse::<u32>()
        .ok()
        .filter(|n| (1..=MAX_CYCLES).contains(n))
}

/// 今の段
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Off,
    Work,
    Break,
    LongBreak,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::Off => "止めている",
            Stage::Work => "作業",
            Stage::Break => "休憩",
            Stage::LongBreak => "長い休憩",
        }
    }
    fn code(self) -> &'static str {
        match self {
            Stage::Off => "off",
            Stage::Work => "work",
            Stage::Break => "break",
            Stage::LongBreak => "long",
        }
    }
    fn from_code(s: &str) -> Option<Self> {
        Some(match s {
            "off" => Stage::Off,
            "work" => Stage::Work,
            "break" => Stage::Break,
            "long" => Stage::LongBreak,
            _ => return None,
        })
    }
}

/// 待っている間に話す一言の種類
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cue {
    /// 始めた（窓のキー F。声で始めたときはその場で答える）
    Started,
    /// 止めた（窓のキー F）
    Stopped,
    /// 作業 → 休憩
    Break,
    /// 作業 → 長い休憩
    LongBreak,
    /// 休憩 → 作業
    Resume,
}

/// 声の頼み
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Start,
    /// r153: 作業の長さ（分）を指定して始める
    StartFor(u32),
    Stop,
    Remaining,
    /// r153: 休憩をスキップして次の作業を始める
    SkipBreak,
}

/// 「ポモドーロ」の書き方（`wake::normalize` で揃えた後。ーと記号は落ち、カタカナはひらがなになる）。Haas の揺れも少し
pub const WORDS: &[&str] = &[
    "ぽもどろ",
    "ぽもどおろ",
    "ぽもどうろ",
    "ぽむどろ",
    "ぼもどろ",
    "ぽもどら",
    "pomodoro",
];
/// 2026-11-11: 「ポ」が落ちて崩れた書き方（常駐で「も道路始めて」「クモどろはじめて?」「この道路始めて」と聞き取った）。
/// ふつうの言葉（「もどろう」「道路」）にもなるので、すぐ後に始める・止める・残りの言い方が続くときだけ取る
/// r127: 「こもの」（「ポモドーロ」の崩れ）も、同じくすぐ後に始める・止める・残りの言い方が続くときだけ取る
pub const LOOSE_WORDS: &[&str] = &[
    "もどろ",
    "もどうろ",
    "もどおろ",
    "むどろ",
    "どうろ",
    "道路",
    "こもの",
];

/// 崩れた書き方のすぐ後（「を」「の」は飛ばす）に、頼みの言い方が続くか
fn loose_hit(n: &str) -> bool {
    LOOSE_WORDS.iter().any(|w| {
        n.match_indices(w).any(|(i, _)| {
            let rest = &n[i + w.len()..];
            let rest = rest
                .strip_prefix('を')
                .or_else(|| rest.strip_prefix('の'))
                .unwrap_or(rest);
            [STOP_WORDS, START_WORDS, REMAIN_Q]
                .iter()
                .any(|l| l.iter().any(|v| rest.starts_with(v)))
                || rest.starts_with("残り")
                || rest.starts_with("のこり")
        })
    })
}

/// 止める言い方（始めるより先に見る。「停止して」の「して」を始めると取らないため）
pub const STOP_WORDS: &[&str] = &[
    "止め",
    "とめ",
    "停め",
    "やめ",
    "止まって",
    "とまって",
    "終わり",
    "終わら",
    "終わっ",
    "おわり",
    "おわら",
    "おわっ",
    "終了",
    "停止",
    "すとっぷ",
    "おしまい",
    "しないで",
    "きって",
    "切って",
    "off",
];
/// 始める言い方
pub const START_WORDS: &[&str] = &[
    "始め",
    "はじめ",
    "始まり",
    "開始",
    // r127: 「起動して」（2026-11-12 の常駐で、始めてのかわりに言った）
    "起動",
    "きどう",
    "すたと",
    "して",
    "しよ",
    "する",
    "やろ",
    "やる",
    "やって",
    "つけて",
    "せっと",
    "おねがい",
    "お願い",
    "start",
];
/// 残りを聞く言い方（問い）
pub const REMAIN_Q: &[&str] = &[
    "何分",
    "なんぷん",
    "なんふん",
    "いつまで",
    "どれくらい",
    "どのくらい",
    "どれぐらい",
    "どのぐらい",
];
/// 残りを聞く言い方（何の残りか）。ポモドーロの言葉が無いときは、動いている間だけ、問いとこれの両方で取る
pub const REMAIN_CTX: &[&str] = &[
    "あと",
    "後",
    "残り",
    "のこり",
    "休憩",
    "きゅうけい",
    "作業",
    "さぎょう",
    "集中",
    "しゅうちゅう",
];
/// 話題として聞いている言い方（頼みとはみなさない）
pub const ASK_ABOUT: &[&str] = &["ってなに", "って何", "とは", "について", "ってどう"];

/// r153: 算用数字・漢数字の並びを読む（「50」「十」「二十五」など）。読めた値と使った字数
fn parse_num_prefix(cs: &[char]) -> Option<(u32, usize)> {
    let mut i = 0;
    let mut val: u32 = 0;
    while i < cs.len() {
        let d = match cs[i] {
            '0'..='9' => cs[i] as u32 - '0' as u32,
            '０'..='９' => cs[i] as u32 - '０' as u32,
            _ => break,
        };
        val = val.saturating_mul(10).saturating_add(d);
        i += 1;
    }
    if i > 0 {
        return Some((val, i));
    }
    let kd = |c: char| -> Option<u32> {
        Some(match c {
            '〇' | '零' => 0,
            '一' => 1,
            '二' => 2,
            '三' => 3,
            '四' => 4,
            '五' => 5,
            '六' => 6,
            '七' => 7,
            '八' => 8,
            '九' => 9,
            _ => return None,
        })
    };
    let (mut total, mut cur, mut used) = (0u32, None::<u32>, 0usize);
    while used < cs.len() {
        let c = cs[used];
        if let Some(d) = kd(c) {
            cur = Some(cur.unwrap_or(0).saturating_mul(10).saturating_add(d));
        } else if c == '十' {
            total = total.saturating_add(cur.unwrap_or(1).saturating_mul(10));
            cur = None;
        } else if c == '百' {
            total = total.saturating_add(cur.unwrap_or(1).saturating_mul(100));
            cur = None;
        } else {
            break;
        }
        used += 1;
    }
    (used > 0).then(|| (total.saturating_add(cur.unwrap_or(0)), used))
}

/// r153: 算用数字・漢数字を単独で読む（「50」「二十五」など）
pub fn parse_kanji_or_arabic(s: &str) -> Option<u32> {
    let cs: Vec<char> = s.trim().chars().collect();
    if cs.is_empty() {
        return None;
    }
    let (v, used) = parse_num_prefix(&cs)?;
    (used == cs.len()).then_some(v)
}

/// r153: 揃えた文から「<数>分」を探す。1 以上なら `5..=MAX_MINUTES` に丸める（0 や単位なしは無視）
fn parse_voice_work_min(n: &str) -> Option<u32> {
    let cs: Vec<char> = n.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        let Some((v, used)) = parse_num_prefix(&cs[i..]) else {
            i += 1;
            continue;
        };
        let rest = &cs[i + used..];
        let has_unit = rest.first() == Some(&'分')
            || rest.starts_with(&['ふ', 'ん'])
            || rest.starts_with(&['ぷ', 'ん']);
        if has_unit && v > 0 {
            return Some(v.clamp(5, MAX_MINUTES));
        }
        i += used;
    }
    None
}

/// r153: 休憩スキップの言い方か
fn is_skip_break(n: &str) -> bool {
    let has_break = n.contains("休憩") || n.contains("きゅうけい");
    let has_pomo = WORDS.iter().any(|w| n.contains(w));
    if n.contains("もう再開") || n.contains("もうさいかい") {
        return true;
    }
    if (n.contains("再開") || n.contains("さいかい"))
        && (has_break || has_pomo || n.contains("作業") || n.contains("さぎょう"))
    {
        return true;
    }
    if has_break
        && [
            "すきっぷ",
            "おわり",
            "終わり",
            "おわる",
            "終わる",
            "終了",
            "とばし",
            "飛ばし",
            "やめ",
            "きりあげ",
            "切り上げ",
        ]
        .iter()
        .any(|w| n.contains(w))
    {
        return true;
    }
    has_pomo && n.contains("すきっぷ")
}

/// 聞き取った文が、ポモドーロの頼みか。`running` は今動いているか（「あと何分？」だけのときに使う）
pub fn intent(heard: &str, running: bool) -> Option<Intent> {
    let n = normalize(heard);
    if n.is_empty() || n.chars().count() > MAX_INTENT_CHARS {
        return None;
    }
    let has = |list: &[&str]| list.iter().any(|w| n.contains(w));
    if has(ASK_ABOUT) {
        return None;
    }
    // 止まっている間は「ポモドーロ」の語があるときだけ（普段の「もう再開」「休憩おわり」を頼みと取り違えない）
    if is_skip_break(&n) && (running || WORDS.iter().any(|w| n.contains(w))) {
        return Some(Intent::SkipBreak);
    }
    if WORDS.iter().any(|w| n.contains(w)) || loose_hit(&n) {
        if has(STOP_WORDS) {
            return Some(Intent::Stop);
        }
        if has(REMAIN_Q) || n.contains("残り") || n.contains("のこり") {
            return Some(Intent::Remaining);
        }
        if let Some(m) = parse_voice_work_min(&n) {
            return Some(Intent::StartFor(m));
        }
        if has(START_WORDS) {
            return Some(Intent::Start);
        }
        return None;
    }
    (running && has(REMAIN_Q) && has(REMAIN_CTX)).then_some(Intent::Remaining)
}

/// 始めた・止めたの結果
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Started,
    AlreadyRunning,
    Stopped,
    NotRunning,
}

/// ポモドーロの状態（時刻と回数だけ）
#[derive(Debug, Clone)]
pub struct Pomodoro {
    pub cfg: PomodoroCfg,
    /// 時計（地域の時刻の記録・`--sim-clock`）。状態の機械そのものは渡された時刻だけで動く
    pub clock: crate::notice::Clock,
    stage: Stage,
    /// 今の段の終わり（UNIX 秒）
    until: i64,
    /// 今の組の何回目の作業か（1 始まり。休憩の間は終えた回）
    round: u32,
    /// 始めてから終えた作業の回数
    done: u32,
    /// まだ話していない一言（新しい区切りが来たら上書き）
    cue: Option<Cue>,
    /// r153: この回だけの作業の長さ（分）。None なら `cfg.work_min`
    session_work_min: Option<u32>,
}

impl Pomodoro {
    /// 状態ファイルがあれば読む（終わりから `RESUME_GRACE_S` 以上過ぎていれば続けない）。記録の一言も返す
    pub fn new(cfg: PomodoroCfg, clock: crate::notice::Clock, t: i64) -> (Self, Option<String>) {
        let mut p = Self {
            cfg,
            clock,
            stage: Stage::Off,
            until: 0,
            round: 0,
            done: 0,
            cue: None,
            session_work_min: None,
        };
        let note = p.load(t);
        (p, note)
    }

    pub fn stage(&self) -> Stage {
        self.stage
    }
    pub fn running(&self) -> bool {
        self.stage != Stage::Off
    }
    /// 作業の間（自分からのおしゃべりを控える）
    pub fn quiet(&self) -> bool {
        self.stage == Stage::Work
    }
    /// 始めてから終えた作業の回数
    pub fn done(&self) -> u32 {
        self.done
    }
    /// 今の組の何回目か
    pub fn round(&self) -> u32 {
        self.round
    }
    /// 今の段の残り（秒）。止めていれば None
    pub fn remaining_s(&self, t: i64) -> Option<i64> {
        self.running().then(|| (self.until - t).max(0))
    }

    /// r108: 画面に出す値（止めていれば None）
    pub fn view(&self, t: i64) -> Option<desk_companion_proto::look::TimerView> {
        use desk_companion_proto::look::{TimerKind, TimerView};
        let left = self.remaining_s(t)?;
        let kind = match self.stage {
            Stage::Work => TimerKind::Work,
            Stage::Break => TimerKind::Break,
            Stage::LongBreak => TimerKind::LongBreak,
            Stage::Off => return None,
        };
        let len = self.len_s(self.stage).max(1);
        Some(TimerView {
            kind,
            left: left as f32 / len as f32,
            secs_left: left.clamp(0, u32::MAX as i64) as u32,
            secs_in: (len - left).clamp(0, u32::MAX as i64) as u32,
            round: self.round,
            cycles: self.cfg.cycles,
        })
    }

    /// r153: この回で有効な作業の長さ（分）
    pub fn active_work_min(&self) -> u32 {
        self.session_work_min.unwrap_or(self.cfg.work_min)
    }

    fn len_s(&self, s: Stage) -> i64 {
        60 * match s {
            Stage::Work => self.active_work_min(),
            Stage::Break => self.cfg.break_min,
            Stage::LongBreak => self.cfg.long_break_min,
            Stage::Off => 0,
        } as i64
    }

    /// 始める（作業 1 回目から）。動いていれば何もしない
    pub fn start(&mut self, t: i64) -> Outcome {
        self.start_inner(None, t)
    }

    /// r153: この回だけの作業の長さ（分、5〜`MAX_MINUTES` に丸める）で始める。動いていれば何もしない
    pub fn start_for(&mut self, work_min: u32, t: i64) -> Outcome {
        self.start_inner(Some(work_min.clamp(5, MAX_MINUTES)), t)
    }

    fn start_inner(&mut self, work_min: Option<u32>, t: i64) -> Outcome {
        if self.running() {
            return Outcome::AlreadyRunning;
        }
        self.session_work_min = work_min;
        self.stage = Stage::Work;
        self.until = t + self.len_s(Stage::Work);
        self.round = 1;
        self.done = 0;
        self.cue = None;
        self.save();
        Outcome::Started
    }

    /// 止める（待っている一言も捨てる）
    pub fn stop(&mut self) -> Outcome {
        if !self.running() {
            return Outcome::NotRunning;
        }
        self.stage = Stage::Off;
        self.until = 0;
        self.round = 0;
        self.cue = None;
        self.session_work_min = None;
        self.save();
        Outcome::Stopped
    }

    /// r153: 休憩・長い休憩中ならすぐ次の作業へ進める（進めたら true）
    pub fn skip_break(&mut self, t: i64) -> bool {
        match self.stage {
            Stage::Break => self.round += 1,
            Stage::LongBreak => self.round = 1,
            Stage::Off | Stage::Work => return false,
        }
        self.stage = Stage::Work;
        self.until = t + self.len_s(Stage::Work);
        self.cue = None;
        self.save();
        true
    }

    /// 窓のキー F: 止めていれば始め、動いていれば止める。話す一言を待たせる
    pub fn toggle_key(&mut self, t: i64) -> Outcome {
        let o = if self.running() {
            self.stop()
        } else {
            self.start(t)
        };
        self.cue = Some(match o {
            Outcome::Started => Cue::Started,
            _ => Cue::Stopped,
        });
        o
    }

    /// 時刻を進める。過ぎた区切りを順に返す（作業の終わりは `Cue::Break`・`Cue::LongBreak`）。最後の区切りを一言として待たせる
    pub fn tick(&mut self, t: i64) -> Vec<Cue> {
        let mut out = Vec::new();
        while self.running() && t >= self.until {
            let at = self.until;
            let cue = match self.stage {
                Stage::Work => {
                    self.done += 1;
                    if self.round >= self.cfg.cycles {
                        self.stage = Stage::LongBreak;
                        Cue::LongBreak
                    } else {
                        self.stage = Stage::Break;
                        Cue::Break
                    }
                }
                Stage::Break => {
                    self.stage = Stage::Work;
                    self.round += 1;
                    Cue::Resume
                }
                Stage::LongBreak => {
                    self.stage = Stage::Work;
                    self.round = 1;
                    Cue::Resume
                }
                Stage::Off => break,
            };
            self.until = at + self.len_s(self.stage);
            out.push(cue);
        }
        if let Some(c) = out.last() {
            self.cue = Some(*c);
            self.save();
        }
        out
    }

    /// 待っている一言を取る（話すときに 1 回だけ）
    pub fn take_cue(&mut self) -> Option<Cue> {
        self.cue.take()
    }
    /// 待っている一言があるか
    pub fn has_cue(&self) -> bool {
        self.cue.is_some()
    }

    /// 一言の文
    pub fn cue_text(&self, c: Cue) -> String {
        match c {
            Cue::Started => started_text(self.active_work_min()),
            Cue::Stopped => STOPPED_TEXT.to_string(),
            Cue::Break => break_text(self.done).to_string(),
            Cue::LongBreak => long_break_text(self.cfg.cycles),
            Cue::Resume => RESUME_TEXT.to_string(),
        }
    }

    /// 「あと何分？」の答え（分は切り上げ。1 分を切ったら「もうすぐ」）
    pub fn remaining_text(&self, t: i64) -> String {
        let Some(s) = self.remaining_s(t) else {
            return NOT_RUNNING_TEXT.to_string();
        };
        let what = match self.stage {
            Stage::Work => "作業",
            Stage::Break => "休憩",
            _ => "長い休憩",
        };
        if s < 60 {
            format!("{what}はもうすぐおしまいだよ。")
        } else {
            format!("{what}はあと{}分だよ。", (s + 59) / 60)
        }
    }

    /// 声の頼みに答える文（状態も変える）
    pub fn answer(&mut self, i: Intent, t: i64) -> String {
        match i {
            Intent::Start => match self.start(t) {
                Outcome::Started => started_text(self.active_work_min()),
                _ => format!("もう始まってるよ。{}", self.remaining_text(t)),
            },
            Intent::StartFor(m) => match self.start_for(m, t) {
                Outcome::Started => started_text(self.active_work_min()),
                _ => format!("もう始まってるよ。{}", self.remaining_text(t)),
            },
            Intent::Stop => match self.stop() {
                Outcome::Stopped => STOPPED_TEXT.to_string(),
                _ => NOT_RUNNING_TEXT.to_string(),
            },
            Intent::Remaining => self.remaining_text(t),
            Intent::SkipBreak => {
                if self.skip_break(t) {
                    SKIP_BREAK_TEXT.to_string()
                } else {
                    NOT_IN_BREAK_TEXT.to_string()
                }
            }
        }
    }

    /// 記録用の今の様子（窓の題にも）
    pub fn status(&self, t: i64) -> String {
        match self.remaining_s(t) {
            None => "ポモドーロ 止めている".into(),
            Some(s) => format!(
                "ポモドーロ {} {}/{} あと{}分",
                self.stage.label(),
                self.round,
                self.cfg.cycles,
                (s + 59) / 60
            ),
        }
    }

    pub fn describe(&self) -> String {
        format!(
            "作業 {} 分・休憩 {} 分、{} 回ごとに長い休憩 {} 分。「ポモドーロ始めて」か窓のキー F で始め、「ポモドーロ止めて」かもう一度 F で止める。作業の間は知らせ・ラジオの一言・外のイベント（priority high を除く）を控える。状態ファイル {}",
            self.cfg.work_min,
            self.cfg.break_min,
            self.cfg.cycles,
            self.cfg.long_break_min,
            self.cfg
                .state_file
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "なし（メモリの中だけ）".into())
        )
    }

    /// 状態ファイルの中身（段・終わりの時刻・回数だけ。文は入れない）
    fn state_body(&self) -> String {
        let mut s = format!(
            "stage\t{}\nuntil\t{}\nround\t{}\ndone\t{}\n",
            self.stage.code(),
            self.until,
            self.round,
            self.done
        );
        if let Some(m) = self.session_work_min {
            s.push_str(&format!("work_min\t{m}\n"));
        }
        s
    }

    /// 状態ファイルを 0600 で書く（`run::open_private`）
    fn save(&self) {
        let Some(p) = &self.cfg.state_file else {
            return;
        };
        if let Ok(mut f) = crate::run::open_private(p, false) {
            use std::io::Write;
            let _ = f.write_all(self.state_body().as_bytes());
        }
    }

    fn load(&mut self, t: i64) -> Option<String> {
        let p = self.cfg.state_file.clone()?;
        let body = std::fs::read_to_string(&p).ok()?;
        let mut stage = None;
        let (mut until, mut round, mut done, mut work_min) = (None, None, None, None);
        for l in body.lines() {
            match l.split_once('\t') {
                Some(("stage", v)) => stage = Stage::from_code(v.trim()),
                Some(("until", v)) => until = v.trim().parse::<i64>().ok(),
                Some(("round", v)) => round = v.trim().parse::<u32>().ok(),
                Some(("done", v)) => done = v.trim().parse::<u32>().ok(),
                Some(("work_min", v)) => work_min = parse_minutes(v).map(|m| m.clamp(5, MAX_MINUTES)),
                _ => {}
            }
        }
        if stage == Some(Stage::Off) {
            return None;
        }
        let (Some(stage), Some(until), Some(round), Some(done)) = (stage, until, round, done)
        else {
            return Some("ポモドーロ（r107）: 状態ファイルが読めないので止めた形で始める".into());
        };
        if t > until + RESUME_GRACE_S {
            self.session_work_min = None;
            self.save();
            return Some(format!(
                "ポモドーロ（r107）: 前の{}は {} 分より前に終わっていたので続けない（止めた形で始める）",
                stage.label(),
                RESUME_GRACE_S / 60
            ));
        }
        self.stage = stage;
        self.until = until;
        self.round = round.clamp(1, self.cfg.cycles);
        self.done = done;
        self.session_work_min = work_min;
        Some(format!(
            "ポモドーロ（r107）: 前の状態から続ける（{}）",
            self.status(t)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r127_kidou_starts_and_komono_is_a_loose_name() {
        for t in [
            "ポモドーロ起動して",
            "ポモドーロを起動",
            "じゃあも道路起動して",
            "こものを起動して",
        ] {
            assert_eq!(intent(t, false), Some(Intent::Start), "{t}");
        }
        // 「こもの」だけ・ほかの言葉が続くときは取らない
        for t in ["こものを片付けて", "小物を起動して", "パソコンを起動して"]
        {
            assert_eq!(intent(t, false), None, "{t}");
        }
    }

    const T0: i64 = 1_800_000_000;
    const MIN: i64 = 60;

    fn clock() -> crate::notice::Clock {
        crate::notice::Clock::simulated(9 * 3600, (9, 0, 0), 1)
    }
    fn pomo(cfg: PomodoroCfg) -> Pomodoro {
        Pomodoro::new(cfg, clock(), T0).0
    }
    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("dc-pomo-{}-{name}.tsv", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn defaults_are_25_5_15_4() {
        let c = PomodoroCfg::default();
        assert_eq!(
            (c.work_min, c.break_min, c.long_break_min, c.cycles),
            (25, 5, 15, 4)
        );
        assert!(c.state_file.is_none());
        assert_eq!(parse_minutes("30"), Some(30));
        for bad in ["0", "-5", "", "abc", "241", "2.5"] {
            assert_eq!(parse_minutes(bad), None, "{bad}");
        }
        assert_eq!(parse_cycles("4"), Some(4));
        assert_eq!(parse_cycles("0"), None);
        assert_eq!(parse_cycles("13"), None);
    }

    #[test]
    fn view_follows_the_stage_and_time_left() {
        use desk_companion_proto::look::TimerKind;
        let mut p = pomo(PomodoroCfg::default());
        assert!(p.view(T0).is_none(), "止めている間は出さない");
        p.start(T0);
        let v = p.view(T0).unwrap();
        assert_eq!(
            (v.kind, v.secs_left, v.secs_in, v.round, v.cycles),
            (TimerKind::Work, 25 * 60, 0, 1, 4)
        );
        assert!((v.left - 1.0).abs() < 1e-6);
        let v = p.view(T0 + 10 * MIN).unwrap();
        assert_eq!((v.secs_left, v.secs_in), (15 * 60, 10 * 60));
        assert!((v.left - 0.6).abs() < 1e-6);
        p.tick(T0 + 25 * MIN);
        let v = p.view(T0 + 25 * MIN + 60).unwrap();
        assert_eq!(
            (v.kind, v.secs_left, v.round),
            (TimerKind::Break, 4 * 60, 1)
        );
        p.stop();
        assert!(p.view(T0 + 26 * MIN).is_none());
    }

    #[test]
    fn starts_in_work_then_break_then_resume() {
        let mut p = pomo(PomodoroCfg::default());
        assert!(!p.running() && !p.quiet());
        assert!(p.tick(T0 + 100 * MIN).is_empty(), "止めている間は進まない");
        assert_eq!(p.start(T0), Outcome::Started);
        assert_eq!(p.stage(), Stage::Work);
        assert!(p.quiet(), "作業の間は控える");
        assert!(p.tick(T0 + 25 * MIN - 1).is_empty());
        assert_eq!(p.tick(T0 + 25 * MIN), vec![Cue::Break]);
        assert_eq!(p.stage(), Stage::Break);
        assert!(!p.quiet(), "休憩の間は控えない");
        assert_eq!(p.done(), 1);
        assert_eq!(p.take_cue(), Some(Cue::Break));
        assert_eq!(p.take_cue(), None, "一言は 1 回だけ");
        assert!(p.cue_text(Cue::Break).starts_with(BREAK_TEXT));
        assert_eq!(p.cue_text(Cue::Break), BREAK_SUGGESTIONS[0]);
        assert!(p.tick(T0 + 30 * MIN - 1).is_empty());
        assert_eq!(p.tick(T0 + 30 * MIN), vec![Cue::Resume]);
        assert_eq!((p.stage(), p.round()), (Stage::Work, 2));
        assert_eq!(p.cue_text(Cue::Resume), "再開だよ。");
    }

    #[test]
    fn long_break_after_four_cycles_then_round_one() {
        let mut p = pomo(PomodoroCfg::default());
        p.start(T0);
        let mut t = T0;
        let mut cues = Vec::new();
        for _ in 0..4 {
            t += 25 * MIN;
            cues.extend(p.tick(t));
            if p.stage() == Stage::Break {
                t += 5 * MIN;
                cues.extend(p.tick(t));
            }
        }
        assert_eq!(
            cues,
            vec![
                Cue::Break,
                Cue::Resume,
                Cue::Break,
                Cue::Resume,
                Cue::Break,
                Cue::Resume,
                Cue::LongBreak
            ]
        );
        assert_eq!((p.stage(), p.done()), (Stage::LongBreak, 4));
        assert_eq!(p.take_cue(), Some(Cue::LongBreak));
        assert_eq!(
            p.cue_text(Cue::LongBreak),
            "4回おつかれさま。長めに休憩しよっか。"
        );
        assert_eq!(p.remaining_s(t), Some(15 * MIN));
        assert_eq!(p.tick(t + 15 * MIN), vec![Cue::Resume]);
        assert_eq!((p.stage(), p.round(), p.done()), (Stage::Work, 1, 4));
    }

    #[test]
    fn thirty_and_five_minutes() {
        let mut p = pomo(PomodoroCfg {
            work_min: 30,
            break_min: 5,
            ..PomodoroCfg::default()
        });
        assert_eq!(
            p.answer(Intent::Start, T0),
            "ポモドーロ始めるね。まずは30分がんばろう。"
        );
        assert!(p.tick(T0 + 29 * MIN).is_empty());
        assert_eq!(p.tick(T0 + 30 * MIN), vec![Cue::Break]);
        assert_eq!(p.remaining_s(T0 + 30 * MIN), Some(5 * MIN));
        assert_eq!(p.tick(T0 + 35 * MIN), vec![Cue::Resume]);
        assert_eq!(p.remaining_s(T0 + 35 * MIN), Some(30 * MIN));
    }

    #[test]
    fn late_tick_catches_up_and_keeps_last_cue() {
        let mut p = pomo(PomodoroCfg::default());
        p.start(T0);
        // 話している間に作業の終わりと休憩の終わりを過ぎた: 両方数え、話すのは最後の「再開だよ」だけ
        assert_eq!(p.tick(T0 + 31 * MIN), vec![Cue::Break, Cue::Resume]);
        assert_eq!(p.take_cue(), Some(Cue::Resume));
        assert_eq!(p.done(), 1);
        // 終わりの時刻は区切りの時刻から数える（遅れても伸びない）
        assert_eq!(p.remaining_s(T0 + 31 * MIN), Some(24 * MIN));
    }

    #[test]
    fn stop_and_remaining() {
        let mut p = pomo(PomodoroCfg::default());
        assert_eq!(p.answer(Intent::Remaining, T0), NOT_RUNNING_TEXT);
        assert_eq!(p.answer(Intent::Stop, T0), NOT_RUNNING_TEXT);
        p.start(T0);
        assert_eq!(p.remaining_text(T0), "作業はあと25分だよ。");
        assert_eq!(p.remaining_text(T0 + 12 * MIN + 30), "作業はあと13分だよ。");
        assert_eq!(
            p.remaining_text(T0 + 25 * MIN - 30),
            "作業はもうすぐおしまいだよ。"
        );
        assert!(p
            .answer(Intent::Start, T0 + 60)
            .starts_with("もう始まってるよ。作業はあと24分"));
        p.tick(T0 + 25 * MIN);
        assert_eq!(p.remaining_text(T0 + 27 * MIN), "休憩はあと3分だよ。");
        assert_eq!(p.answer(Intent::Stop, T0 + 27 * MIN), STOPPED_TEXT);
        assert!(!p.running() && !p.quiet() && !p.has_cue());
        assert!(p.tick(T0 + 100 * MIN).is_empty(), "止めたら進まない");
        assert_eq!(p.remaining_s(T0), None);
    }

    #[test]
    fn key_f_toggles_and_queues_cue() {
        let mut p = pomo(PomodoroCfg::default());
        assert_eq!(p.toggle_key(T0), Outcome::Started);
        assert!(p.quiet());
        assert_eq!(p.take_cue(), Some(Cue::Started));
        assert_eq!(p.toggle_key(T0 + 60), Outcome::Stopped);
        assert!(!p.quiet());
        assert_eq!(p.take_cue(), Some(Cue::Stopped));
    }

    #[test]
    fn voice_intents_and_spellings() {
        use Intent::*;
        for (s, want) in [
            ("ポモドーロ始めて", Some(Start)),
            ("ルナ、ポモドーロはじめて", Some(Start)),
            ("ポモドーロ開始", Some(Start)),
            ("ポモドーロスタート", Some(Start)),
            ("ポモドーロして", Some(Start)),
            ("ポモドロお願い", Some(Start)),
            ("ぽもどーろやろう", Some(Start)),
            ("ポモドーロー始めて。", Some(Start)),
            ("ポモドオロ始めて", Some(Start)),
            ("ポモドーロ止めて", Some(Stop)),
            ("ポモドーロやめて", Some(Stop)),
            ("ポモドーロ停止して", Some(Stop)),
            ("ポモドーロ終わり", Some(Stop)),
            ("ポモドーロストップ", Some(Stop)),
            ("ポモドーロおしまい", Some(Stop)),
            ("ポモドーロあと何分？", Some(Remaining)),
            ("ポモドーロの残りは", Some(Remaining)),
            // 2026-11-11 の常駐で聞き取った崩れ方
            ("も道路始めて", Some(Start)),
            ("クモどろはじめて?", Some(Start)),
            ("この道路始めて", Some(Start)),
            ("モドーロ止めて", Some(Stop)),
            ("ポモドウロ、あと何分？", Some(Remaining)),
            ("もどろの残りは", Some(Remaining)),
            // 崩れた書き方だけ・ふつうの言葉は取らない
            ("桃道路", None),
            ("もどろになっちゃうかぁ", None),
            ("家にもどろうかな", None),
            ("道路が混んでた", None),
            ("この道路は初めて通った", None),
            ("ポモドーロって何？", None),
            ("ポモドーロ", None),
            ("今日は暑いね", None),
            (
                "ポモドーロを始めたいんだけどどういうふうにやったらいいのかよくわからなくて",
                None,
            ),
        ] {
            assert_eq!(intent(s, false), want, "{s}");
        }
        // 「あと何分？」だけは動いている間だけ
        for s in [
            "あと何分？",
            "残り何分",
            "休憩いつまで？",
            "あとどれくらい？",
        ] {
            assert_eq!(intent(s, true), Some(Remaining), "{s}");
            assert_eq!(intent(s, false), None, "{s}");
        }
        assert_eq!(intent("何分くらいかかる？", true), None);
    }

    #[test]
    #[cfg(unix)]
    fn state_file_is_0600_and_has_no_text() {
        use std::os::unix::fs::PermissionsExt;
        let st = tmp("mode");
        std::fs::write(&st, "stage\toff\n").unwrap();
        std::fs::set_permissions(&st, std::fs::Permissions::from_mode(0o644)).unwrap();
        let cfg = PomodoroCfg {
            state_file: Some(st.clone()),
            ..PomodoroCfg::default()
        };
        let (mut p, note) = Pomodoro::new(cfg.clone(), clock(), T0);
        assert!(note.is_none());
        p.start(T0);
        p.tick(T0 + 25 * MIN);
        let mode = std::fs::metadata(&st).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "状態ファイルは 0600 に締める");
        let body = std::fs::read_to_string(&st).unwrap();
        assert_eq!(
            body,
            format!(
                "stage\tbreak\nuntil\t{}\nround\t1\ndone\t1\n",
                T0 + 30 * MIN
            )
        );
        assert!(!body.contains("休憩しよっか"), "文は書かない");
        // 立て直し: 続きから
        let (q, note) = Pomodoro::new(cfg.clone(), clock(), T0 + 27 * MIN);
        assert!(note.unwrap().contains("続ける"));
        assert_eq!(
            (q.stage(), q.remaining_s(T0 + 27 * MIN)),
            (Stage::Break, Some(3 * MIN))
        );
        // 長く止まっていたら続けない
        let (q, note) = Pomodoro::new(cfg.clone(), clock(), T0 + 30 * MIN + RESUME_GRACE_S + 1);
        assert!(note.unwrap().contains("続けない"));
        assert!(!q.running());
        let (q, _) = Pomodoro::new(cfg, clock(), T0 + 31 * MIN);
        assert!(!q.running(), "続けないと決めたら止めた形を書く");
        let _ = std::fs::remove_file(&st);
    }

    #[test]
    fn memory_gets_kind_and_count_only() {
        // run.rs と同じく、作業を終えた区切り（休憩・長い休憩）ごとに「pomodoro」を 1 回数える
        let d = std::env::temp_dir().join(format!("dc-pomo-mem-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let s = crate::memory::Store::open(&d).unwrap();
        let mut p = pomo(PomodoroCfg::default());
        let said = p.answer(Intent::Start, T0);
        let mut t = T0;
        for _ in 0..8 {
            t += 30 * MIN;
            for c in p.tick(t) {
                if matches!(c, Cue::Break | Cue::LongBreak) {
                    s.count_ext("2026-11-11", "pomodoro").unwrap();
                }
            }
        }
        let m = s.read_ext("2026-11-11");
        assert_eq!(m.len(), 1);
        assert_eq!(m.get("ポモドーロ").copied(), Some(p.done() as u64));
        let body = std::fs::read_to_string(d.join("ext/2026-11-11.json")).unwrap();
        for text in [said.as_str(), BREAK_TEXT, RESUME_TEXT, "始めて"] {
            assert!(!body.contains(text), "{body}");
        }
        assert_eq!(
            crate::memory::ext_sentence(&m).as_deref(),
            Some(format!("知らせ: ポモドーロ{}回", p.done()).as_str())
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn r153_kanji_and_arabic_numerals() {
        for (s, want) in [
            ("50", Some(50)),
            ("４５", Some(45)),
            ("十", Some(10)),
            ("二十", Some(20)),
            ("二十五", Some(25)),
            ("三十", Some(30)),
            ("四十", Some(40)),
            ("四十五", Some(45)),
            ("五十", Some(50)),
            ("六十", Some(60)),
            ("百二十", Some(120)),
            ("", None),
            ("あ", None),
            ("五十あ", None),
        ] {
            assert_eq!(parse_kanji_or_arabic(s), want, "{s}");
        }
    }

    #[test]
    fn r153_custom_length_and_skip_intents() {
        use Intent::*;
        for (s, running, want) in [
            ("ポモドーロ50分で始めて", false, Some(StartFor(50))),
            ("50分のポモドーロ", false, Some(StartFor(50))),
            ("ポモドーロ45分", false, Some(StartFor(45))),
            ("ポモドーロ五十分で始めて", false, Some(StartFor(50))),
            ("二十五分のポモドーロ", false, Some(StartFor(25))),
            ("ポモドーロ三十分", false, Some(StartFor(30))),
            ("ポモドーロ十分で始めて", false, Some(StartFor(10))),
            ("ポモドーロ四十五分", false, Some(StartFor(45))),
            ("ポモドーロ六十分で始めて", false, Some(StartFor(60))),
            // 5..=MAX_MINUTES に丸める。0 や単位なしは無視
            ("ポモドーロ3分で始めて", false, Some(StartFor(5))),
            ("ポモドーロ300分", false, Some(StartFor(MAX_MINUTES))),
            ("ポモドーロ0分で始めて", false, Some(Start)),
            ("ポモドーロ0分", false, None),
            ("ポモドーロ2回目始めて", false, Some(Start)),
            ("ポモドーロ50分って何？", false, None),
            // 休憩スキップ（動いていても止まっていても拾う）
            ("休憩スキップ", true, Some(SkipBreak)),
            ("休憩スキップ", false, None),
            ("もう再開", false, None),
            ("ポモドーロの休憩スキップ", false, Some(SkipBreak)),
            ("もう再開", true, Some(SkipBreak)),
            ("休憩おわり", true, Some(SkipBreak)),
            ("ポモドーロの休憩おわり", true, Some(SkipBreak)),
            ("ポモドーロ終わり", true, Some(Stop)),
            ("休憩スキップって何？", true, None),
            (
                "今日はすごく集中できたからもう休憩スキップしてすぐ次の作業に進みたいな",
                true,
                None,
            ),
        ] {
            assert_eq!(intent(s, running), want, "{s} (running={running})");
        }
    }

    #[test]
    fn r153_start_for_flow_keeps_break_and_resets_after_stop() {
        let mut p = pomo(PomodoroCfg::default());
        assert_eq!(
            p.answer(Intent::StartFor(50), T0),
            "ポモドーロ始めるね。まずは50分がんばろう。"
        );
        assert_eq!(p.remaining_text(T0), "作業はあと50分だよ。");
        assert!(p
            .answer(Intent::StartFor(30), T0 + 60)
            .starts_with("もう始まってるよ。作業はあと49分"));
        assert!(p.tick(T0 + 49 * MIN).is_empty());
        assert_eq!(p.tick(T0 + 50 * MIN), vec![Cue::Break]);
        // 休憩は cfg 既定の 5 分のまま
        assert_eq!(p.remaining_s(T0 + 50 * MIN), Some(5 * MIN));
        assert_eq!(p.tick(T0 + 55 * MIN), vec![Cue::Resume]);
        // 同じ回の 2 周目も 50 分のまま
        assert_eq!(p.remaining_s(T0 + 55 * MIN), Some(50 * MIN));
        // 止めてから普通に始めると cfg 既定の 25 分に戻る
        assert_eq!(p.answer(Intent::Stop, T0 + 56 * MIN), STOPPED_TEXT);
        assert_eq!(
            p.answer(Intent::Start, T0 + 57 * MIN),
            "ポモドーロ始めるね。まずは25分がんばろう。"
        );
    }

    #[test]
    fn r153_skip_break_behavior() {
        let mut p = pomo(PomodoroCfg {
            cycles: 2,
            ..PomodoroCfg::default()
        });
        assert_eq!(p.answer(Intent::SkipBreak, T0), NOT_IN_BREAK_TEXT);
        assert!(!p.running());
        p.start_for(40, T0);
        assert_eq!(p.answer(Intent::SkipBreak, T0 + 10 * MIN), NOT_IN_BREAK_TEXT);
        assert_eq!(p.stage(), Stage::Work);
        // 1 回目の休憩をスキップ → 2 回目の作業へ（40 分）
        assert_eq!(p.tick(T0 + 40 * MIN), vec![Cue::Break]);
        assert_eq!(p.stage(), Stage::Break);
        assert_eq!(p.answer(Intent::SkipBreak, T0 + 41 * MIN), SKIP_BREAK_TEXT);
        assert_eq!((p.stage(), p.round()), (Stage::Work, 2));
        assert_eq!(p.remaining_s(T0 + 41 * MIN), Some(40 * MIN));
        assert!(!p.has_cue());
        // 長い休憩もスキップできる → 1 回目の作業へ
        assert_eq!(p.tick(T0 + 81 * MIN), vec![Cue::LongBreak]);
        assert_eq!(p.stage(), Stage::LongBreak);
        assert_eq!(p.answer(Intent::SkipBreak, T0 + 82 * MIN), SKIP_BREAK_TEXT);
        assert_eq!((p.stage(), p.round()), (Stage::Work, 1));
    }

    #[test]
    fn r153_break_suggestions_rotate_and_stay_short() {
        for s in BREAK_SUGGESTIONS {
            assert!(s.starts_with(BREAK_TEXT), "{s}");
            assert!(s.chars().count() <= 30, "{s}");
        }
        let mut p = pomo(PomodoroCfg {
            cycles: 6,
            ..PomodoroCfg::default()
        });
        p.start(T0);
        let mut t = T0;
        let mut got = Vec::new();
        for _ in 0..4 {
            t += 25 * MIN;
            p.tick(t);
            got.push(p.cue_text(Cue::Break));
            t += 5 * MIN;
            p.tick(t);
        }
        assert_eq!(
            got,
            vec![
                BREAK_SUGGESTIONS[0],
                BREAK_SUGGESTIONS[1],
                BREAK_SUGGESTIONS[2],
                BREAK_SUGGESTIONS[0],
            ]
        );
    }

    #[test]
    #[cfg(unix)]
    fn r153_state_file_roundtrip_and_old_format_compat() {
        let st = tmp("r153-custom");
        let cfg = PomodoroCfg {
            state_file: Some(st.clone()),
            ..PomodoroCfg::default()
        };
        let (mut p, _) = Pomodoro::new(cfg.clone(), clock(), T0);
        p.start_for(50, T0);
        let body = std::fs::read_to_string(&st).unwrap();
        assert!(body.contains("work_min\t50\n"), "{body}");
        // 再起動後も 50 分を保つ
        let (mut q, note) = Pomodoro::new(cfg.clone(), clock(), T0 + 10 * MIN);
        assert!(note.unwrap().contains("続ける"));
        assert_eq!(q.active_work_min(), 50);
        assert_eq!(q.remaining_s(T0 + 10 * MIN), Some(40 * MIN));
        let v = q.view(T0 + 10 * MIN).unwrap();
        assert_eq!(v.secs_in, 10 * 60);
        assert_eq!(v.secs_left, 40 * 60);
        // 休憩が終わって次の作業に入っても 50 分のまま
        q.tick(T0 + 50 * MIN);
        q.tick(T0 + 55 * MIN);
        assert_eq!(q.remaining_s(T0 + 55 * MIN), Some(50 * MIN));
        // 古い形式（work_min 行なし）もそのまま読める
        std::fs::write(
            &st,
            format!("stage\twork\nuntil\t{}\nround\t2\ndone\t1\n", T0 + 25 * MIN),
        )
        .unwrap();
        let (old, note) = Pomodoro::new(cfg, clock(), T0 + 5 * MIN);
        assert!(note.unwrap().contains("続ける"));
        assert_eq!(old.active_work_min(), 25);
        assert_eq!(
            (old.stage(), old.round(), old.done(), old.remaining_s(T0 + 5 * MIN)),
            (Stage::Work, 2, 1, Some(20 * MIN))
        );
        let _ = std::fs::remove_file(&st);
    }
}
