//! r144: 声のタイマー（既定オン、`--no-voice-timer` で外す）。「3分たったら教えて」「タイマー5分」「10分後に呼んで」で始め、
//! 時間になったら決めた一言を話す。「タイマー止めて」「タイマーあと何分？」にも決めた文で答える（LLM には渡さない）。
//!
//! - 1 本だけ持つ。動いている間に新しく頼まれたら、前のを消して置き換える
//! - 長さは `MIN_S` 秒〜`MAX_S` 秒。数字（3・３）と漢数字（三・二十五）、「1時間半」「2分30秒」「3分半」を読む
//! - 時間になった一言は、話しかけの途中・聞き取りの窓・割り込みの残りの間は後に回す（ポモドーロの一言と同じ）。
//!   黙らせている（M）間は取っておき、黙らせるのが終わったら話す
//! - 状態ファイル（`--voice-timer-state`、既定 $DC_TRIAL/voice-timer.tsv、0600）には終わりの時刻と長さだけを書く。
//!   立て直したとき、まだ時間前なら続け、`LATE_GRACE_S` 以内に過ぎていたら「時間になってたよ」と話す
//!
//! この型は時刻と状態だけを持つ（声・マイクは run）。時刻は UNIX 秒で、呼ぶ側が渡す。

use std::path::PathBuf;

use crate::wake::normalize;

/// 短すぎる長さ（秒）ははじく
pub const MIN_S: i64 = 5;
/// 長さの上限（秒。3 時間）
pub const MAX_S: i64 = 3 * 3600;
/// 立て直したとき、終わりをこれ以内に過ぎていたら「時間になってたよ」と話す（秒）
pub const LATE_GRACE_S: i64 = 10 * 60;
/// 声の頼みとみなす文の長さの上限（揃えた字数）
pub const MAX_INTENT_CHARS: usize = 30;

pub const CANCELED_TEXT: &str = "タイマー、止めたよ。";
pub const NOT_RUNNING_TEXT: &str = "今はタイマー動いてないよ。";
pub const TOO_LONG_TEXT: &str = "ごめん、タイマーは3時間までにしてね。";

/// 「タイマー」の書き方（`normalize` の後。ーは落ち、カタカナはひらがなになる）
const TIMER_WORDS: &[&str] = &["たいま", "timer"];
/// 時間がたったら知らせてほしい言い方（長さと一緒のときだけ頼みとみなす）
const NOTIFY_WORDS: &[&str] = &[
    "たったら",
    "経ったら",
    "後に",
    "ごに",
    "あとに",
    "したら",
    "なったら",
    "教えて",
    "おしえて",
    "知らせて",
    "しらせて",
    "呼んで",
    "よんで",
    "起こして",
    "おこして",
    "計って",
    "測って",
    "はかって",
    "数えて",
    "かぞえて",
];
/// 止める言い方
const STOP_WORDS: &[&str] = &[
    "止め",
    "とめ",
    "消し",
    "消して",
    "けして",
    "やめ",
    "きゃんせる",
    "きやんせる",
    "取り消",
    "とりけ",
    "解除",
    "いらない",
    "おしまい",
    "終わり",
    "おわり",
];
/// 残りを聞く言い方
const REMAIN_Q: &[&str] = &[
    "何分",
    "なんぷん",
    "なんふん",
    "何秒",
    "なんびょう",
    "残り",
    "のこり",
    "どれくらい",
    "どのくらい",
    "どれぐらい",
    "どのぐらい",
    "いつ",
];
/// 話題として聞いている言い方（頼みとはみなさない）
const ASK_ABOUT: &[&str] = &["ってなに", "って何", "とは", "について", "ってどう"];

/// 声の頼み
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    /// この秒でかける
    Set(i64),
    /// 長すぎる（上限を超えた）
    TooLong,
    Cancel,
    Remaining,
}

/// 漢数字・数字の並びを読む（「二十五」「３」「100」）。読めた値と使った字数
fn read_number(cs: &[char]) -> Option<(i64, usize)> {
    let mut i = 0;
    let mut digits = String::new();
    while i < cs.len() {
        let c = cs[i];
        let d = match c {
            '0'..='9' => c as u32 - '0' as u32,
            '０'..='９' => c as u32 - '０' as u32,
            _ => break,
        };
        digits.push(char::from_digit(d, 10).unwrap_or('0'));
        i += 1;
    }
    if !digits.is_empty() {
        return digits.parse().ok().map(|v| (v, i));
    }
    // 漢数字（百・十の位まで）
    let kd = |c: char| -> Option<i64> {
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
    let (mut total, mut cur, mut used) = (0i64, None::<i64>, 0usize);
    while used < cs.len() {
        let c = cs[used];
        if let Some(d) = kd(c) {
            cur = Some(cur.unwrap_or(0) * 10 + d);
        } else if c == '十' {
            total += cur.unwrap_or(1) * 10;
            cur = None;
        } else if c == '百' {
            total += cur.unwrap_or(1) * 100;
            cur = None;
        } else {
            break;
        }
        used += 1;
    }
    (used > 0).then(|| (total + cur.unwrap_or(0), used))
}

/// 文の中の長さ（秒）を読む。「3分」「1時間半」「2分30秒」「三十秒」「半」。長さが無ければ None
pub fn parse_duration(n: &str) -> Option<i64> {
    let cs: Vec<char> = n.chars().collect();
    let (mut total, mut found, mut i) = (0i64, false, 0usize);
    let starts = |at: usize, w: &str| {
        let wc: Vec<char> = w.chars().collect();
        cs.len() >= at + wc.len() && cs[at..at + wc.len()] == wc[..]
    };
    while i < cs.len() {
        let Some((v, used)) = read_number(&cs[i..]) else {
            i += 1;
            continue;
        };
        let j = i + used;
        let (unit, ulen) = if starts(j, "時間") {
            (3600, 2)
        } else if starts(j, "じかん") {
            (3600, 3)
        } else if starts(j, "分") || starts(j, "ふん") || starts(j, "ぷん") {
            (60, if starts(j, "分") { 1 } else { 2 })
        } else if starts(j, "秒") {
            (1, 1)
        } else if starts(j, "びょう") {
            (1, 3)
        } else {
            i = j;
            continue;
        };
        total = total.saturating_add(v.saturating_mul(unit));
        found = true;
        i = j + ulen;
        if starts(i, "半") {
            total += unit / 2;
            i += 1;
        }
    }
    found.then_some(total)
}

/// 聞き取った文が、タイマーの頼みか。`running` はタイマーが動いているか、`pomo_running` はポモドーロが動いているか
/// （「あと何分？」だけのときは、タイマーだけが動いているならタイマーの残りと取る）
pub fn intent(heard: &str, running: bool, pomo_running: bool) -> Option<Intent> {
    let n = normalize(heard);
    if n.is_empty() || n.chars().count() > MAX_INTENT_CHARS {
        return None;
    }
    let has = |list: &[&str]| list.iter().any(|w| n.contains(w));
    if has(ASK_ABOUT) {
        return None;
    }
    let named = has(TIMER_WORDS);
    if named && has(STOP_WORDS) {
        return Some(Intent::Cancel);
    }
    let dur = parse_duration(&n);
    if let Some(s) = dur.filter(|_| named || has(NOTIFY_WORDS)) {
        return Some(if s > MAX_S {
            Intent::TooLong
        } else if s < MIN_S {
            return None;
        } else {
            Intent::Set(s)
        });
    }
    if dur.is_none() && has(REMAIN_Q) && (named || (running && !pomo_running && has(&["あと"]))) {
        return Some(Intent::Remaining);
    }
    None
}

/// 長さの言い方（「1時間30分」「2分30秒」「45秒」）
pub fn say_len(s: i64) -> String {
    let (h, m, sec) = (s / 3600, (s % 3600) / 60, s % 60);
    let mut t = String::new();
    if h > 0 {
        t += &format!("{h}時間");
    }
    if m > 0 {
        t += &format!("{m}分");
    }
    if sec > 0 || t.is_empty() {
        t += &format!("{sec}秒");
    }
    t
}

/// 残りの言い方（1 分以上は分で切り上げ、1 分を切ったら秒）
fn say_left(s: i64) -> String {
    if s >= 60 {
        say_len((s + 59) / 60 * 60)
    } else {
        format!("{}秒", s.max(1))
    }
}

pub fn set_text(len_s: i64, replaced: bool) -> String {
    if replaced {
        format!("前のタイマーは消して、{}にしたよ。", say_len(len_s))
    } else {
        format!("{}のタイマー、始めるね。", say_len(len_s))
    }
}

pub fn done_text(len_s: i64) -> String {
    format!("{}たったよ。時間だよ。", say_len(len_s))
}

pub fn late_text(len_s: i64) -> String {
    format!("さっきの{}のタイマー、時間になってたよ。", say_len(len_s))
}

/// 声のタイマーの状態（終わりの時刻と長さだけ）
#[derive(Debug, Clone)]
pub struct VoiceTimer {
    pub clock: crate::notice::Clock,
    state_file: Option<PathBuf>,
    /// 終わり（UNIX 秒）と長さ（秒）。動いていなければ None
    run: Option<(i64, i64)>,
    /// 時間になったのにまだ話していない一言
    cue: Option<String>,
}

impl VoiceTimer {
    /// 状態ファイルがあれば読む。記録の一言も返す
    pub fn new(
        clock: crate::notice::Clock,
        state_file: Option<PathBuf>,
        t: i64,
    ) -> (Self, Option<String>) {
        let mut v = Self {
            clock,
            state_file,
            run: None,
            cue: None,
        };
        let note = v.load(t);
        (v, note)
    }

    pub fn running(&self) -> bool {
        self.run.is_some()
    }

    pub fn remaining_s(&self, t: i64) -> Option<i64> {
        self.run.map(|(until, _)| (until - t).max(0))
    }

    /// かける（動いていれば置き換える）。答える文を返す
    pub fn set(&mut self, len_s: i64, t: i64) -> String {
        let replaced = self.running();
        self.run = Some((t + len_s, len_s));
        self.cue = None;
        self.save();
        set_text(len_s, replaced)
    }

    pub fn cancel(&mut self) -> String {
        if self.run.take().is_none() {
            return NOT_RUNNING_TEXT.into();
        }
        self.save();
        CANCELED_TEXT.into()
    }

    pub fn remaining_text(&self, t: i64) -> String {
        match self.remaining_s(t) {
            None => NOT_RUNNING_TEXT.into(),
            Some(s) => format!("タイマーはあと{}だよ。", say_left(s)),
        }
    }

    /// 声の頼みに答える文（状態も変える）
    pub fn answer(&mut self, i: Intent, t: i64) -> String {
        match i {
            Intent::Set(s) => self.set(s, t),
            Intent::TooLong => TOO_LONG_TEXT.into(),
            Intent::Cancel => self.cancel(),
            Intent::Remaining => self.remaining_text(t),
        }
    }

    /// 時刻を進める。時間になったら true（一言を待たせる）
    pub fn tick(&mut self, t: i64) -> bool {
        match self.run {
            Some((until, len)) if t >= until => {
                self.run = None;
                self.cue = Some(done_text(len));
                self.save();
                true
            }
            _ => false,
        }
    }

    /// 待っている一言を取る（話すときに 1 回だけ）
    pub fn take_cue(&mut self) -> Option<String> {
        self.cue.take()
    }

    pub fn has_cue(&self) -> bool {
        self.cue.is_some()
    }

    /// 記録・窓の題に出す今の様子
    pub fn status(&self, t: i64) -> String {
        match self.remaining_s(t) {
            None => "タイマー 止めている".into(),
            Some(s) => format!("タイマー あと{}", say_left(s)),
        }
    }

    /// 画面の下に出す値（動いていなければ None）
    pub fn view(&self, t: i64) -> Option<desk_companion_proto::look::TimerView> {
        use desk_companion_proto::look::{TimerKind, TimerView};
        let (until, len) = self.run?;
        let left = (until - t).clamp(0, len);
        Some(TimerView {
            kind: TimerKind::Timer,
            left: left as f32 / len.max(1) as f32,
            secs_left: left as u32,
            secs_in: (len - left) as u32,
            round: 1,
            cycles: 1,
        })
    }

    pub fn describe(&self) -> String {
        format!(
            "「3分たったら教えて」「タイマー5分」で始め、「タイマー止めて」で止め、「タイマーあと何分？」で残りを答える（{}〜{}、1 本だけ）。状態ファイル {}",
            say_len(MIN_S),
            say_len(MAX_S),
            self.state_file
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "なし（メモリの中だけ）".into())
        )
    }

    fn save(&self) {
        let Some(p) = &self.state_file else { return };
        if let Ok(mut f) = crate::run::open_private(p, false) {
            use std::io::Write;
            let body = match self.run {
                Some((until, len)) => format!("until\t{until}\nlen\t{len}\n"),
                None => "off\n".to_string(),
            };
            let _ = f.write_all(body.as_bytes());
        }
    }

    fn load(&mut self, t: i64) -> Option<String> {
        let p = self.state_file.clone()?;
        let body = std::fs::read_to_string(&p).ok()?;
        let (mut until, mut len) = (None, None);
        for l in body.lines() {
            match l.split_once('\t') {
                Some(("until", v)) => until = v.trim().parse::<i64>().ok(),
                Some(("len", v)) => len = v.trim().parse::<i64>().ok(),
                _ => {}
            }
        }
        let (Some(until), Some(len)) = (until, len.filter(|l| (1..=MAX_S).contains(l))) else {
            return None;
        };
        if t < until {
            self.run = Some((until, len));
            return Some(format!(
                "声のタイマー（r144）: 前の状態から続ける（{}）",
                self.status(t)
            ));
        }
        self.save();
        if t <= until + LATE_GRACE_S {
            self.cue = Some(late_text(len));
            return Some(format!(
                "声のタイマー（r144）: 止まっている間に {} のタイマーが時間になっていたので、空いたときに知らせる",
                say_len(len)
            ));
        }
        Some(format!(
            "声のタイマー（r144）: 前のタイマーは {} 分より前に時間になっていたので知らせない",
            LATE_GRACE_S / 60
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_800_000_000;

    fn clock() -> crate::notice::Clock {
        crate::notice::Clock::simulated(9 * 3600, (9, 0, 0), 1)
    }
    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("dc-timer-{}-{name}.tsv", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn reads_durations() {
        let d = |s: &str| parse_duration(&normalize(s));
        assert_eq!(d("3分たったら教えて"), Some(180));
        assert_eq!(d("３分"), Some(180));
        assert_eq!(d("三分"), Some(180));
        assert_eq!(d("二十五分"), Some(1500));
        assert_eq!(d("十分後に呼んで"), Some(600));
        assert_eq!(d("1時間半"), Some(5400));
        assert_eq!(d("2分30秒"), Some(150));
        assert_eq!(d("3分半"), Some(210));
        assert_eq!(d("三十秒"), Some(30));
        assert_eq!(d("90秒"), Some(90));
        assert_eq!(d("ごふん"), None, "かなの数は読まない");
        assert_eq!(d("こんにちは"), None);
    }

    #[test]
    fn intents() {
        let i = |s: &str| intent(s, false, false);
        assert_eq!(i("3分たったら教えて"), Some(Intent::Set(180)));
        assert_eq!(i("タイマー5分"), Some(Intent::Set(300)));
        assert_eq!(i("5分のタイマーかけて"), Some(Intent::Set(300)));
        assert_eq!(i("10分後に呼んで"), Some(Intent::Set(600)));
        assert_eq!(i("カップラーメン3分計って"), Some(Intent::Set(180)));
        assert_eq!(i("タイマー止めて"), Some(Intent::Cancel));
        assert_eq!(i("タイマーキャンセル"), Some(Intent::Cancel));
        assert_eq!(i("タイマーあと何分？"), Some(Intent::Remaining));
        assert_eq!(i("タイマー4時間"), Some(Intent::TooLong));
        // 頼みでないもの
        assert_eq!(i("3分くらい歩いた"), None);
        assert_eq!(i("タイマーって何？"), None);
        assert_eq!(i("5分前に着いたよ"), None);
        assert_eq!(i("タイマー2秒"), None, "短すぎる");
        assert_eq!(i("あと何分？"), None, "動いていなければ取らない");
        // 「あと何分？」だけ: タイマーだけ動いていれば取る、ポモドーロも動いていればポモドーロに任せる
        assert_eq!(intent("あと何分？", true, false), Some(Intent::Remaining));
        assert_eq!(intent("あと何分？", true, true), None);
        assert_eq!(
            intent("タイマーあと何分？", true, true),
            Some(Intent::Remaining)
        );
    }

    #[test]
    fn says_lengths() {
        assert_eq!(say_len(180), "3分");
        assert_eq!(say_len(5400), "1時間30分");
        assert_eq!(say_len(150), "2分30秒");
        assert_eq!(say_len(45), "45秒");
        assert_eq!(say_left(61), "2分");
        assert_eq!(say_left(59), "59秒");
    }

    #[test]
    fn set_tick_cancel_and_replace() {
        let (mut v, note) = VoiceTimer::new(clock(), None, T0);
        assert!(note.is_none() && !v.running());
        assert_eq!(v.answer(Intent::Cancel, T0), NOT_RUNNING_TEXT);
        assert_eq!(v.answer(Intent::Set(180), T0), "3分のタイマー、始めるね。");
        assert_eq!(v.remaining_text(T0 + 100), "タイマーはあと2分だよ。");
        assert_eq!(
            v.answer(Intent::Set(300), T0 + 10),
            "前のタイマーは消して、5分にしたよ。"
        );
        assert!(!v.tick(T0 + 309));
        assert!(v.view(T0 + 100).is_some());
        assert!(v.tick(T0 + 310));
        assert!(!v.running() && v.view(T0 + 310).is_none());
        assert_eq!(v.take_cue().as_deref(), Some("5分たったよ。時間だよ。"));
        assert!(v.take_cue().is_none());
        v.set(60, T0);
        assert_eq!(v.cancel(), CANCELED_TEXT);
        assert!(!v.tick(T0 + 1000), "止めたら鳴らない");
    }

    #[test]
    fn state_file_resumes_or_reports_late() {
        let p = tmp("resume");
        let (mut v, _) = VoiceTimer::new(clock(), Some(p.clone()), T0);
        v.set(600, T0);
        let body = std::fs::read_to_string(&p).unwrap();
        assert_eq!(body, format!("until\t{}\nlen\t600\n", T0 + 600));
        // 時間前に立て直す → 続ける
        let (v2, note) = VoiceTimer::new(clock(), Some(p.clone()), T0 + 100);
        assert!(note.unwrap().contains("続ける"));
        assert_eq!(v2.remaining_s(T0 + 100), Some(500));
        // 少し過ぎてから → 遅れて知らせる
        let (mut v3, note) = VoiceTimer::new(clock(), Some(p.clone()), T0 + 700);
        assert!(note.unwrap().contains("空いたときに知らせる"));
        assert_eq!(
            v3.take_cue().as_deref(),
            Some("さっきの10分のタイマー、時間になってたよ。")
        );
        // 知らせたら消えている
        let (v4, note) = VoiceTimer::new(clock(), Some(p.clone()), T0 + 700);
        assert!(note.is_none() && !v4.running() && !v4.has_cue());
        // ずっと過ぎてから → 知らせない
        let (mut v5, _) = VoiceTimer::new(clock(), Some(p.clone()), T0);
        v5.set(60, T0);
        let (mut v6, note) = VoiceTimer::new(clock(), Some(p.clone()), T0 + 60 + LATE_GRACE_S + 1);
        assert!(note.unwrap().contains("知らせない"));
        assert!(v6.take_cue().is_none());
        let _ = std::fs::remove_file(&p);
    }
}
