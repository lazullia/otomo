//! 会話がうまくいったか・いかなかったかの印（`--memory-reflect`、既定オフ。`--memory-dir` と `--memory-daily` がそろったときだけ）。
//!
//! 自己改善の段階 1。LLM には聞かず、言葉と時間だけで決める（返事の時間は増えない）。まずは実際の数を見るためのもの:
//! - 返事をしたターンごとに、聞いた文がその前の返事へのどんな反応だったかを決める（続いた・言い直された・否定された・お礼）
//! - 返事の声を割り込みで止めたとき・聞き返したときも数える
//! - 数は `DIR/sig/YYYY-MM-DD.json` に日ごとの回数だけ置く（本文は持たない）。要約ができても消さず、`SIG_KEEP_DAYS` 日で消す
//! - 週のふりかえり（`--memory-dream`）に、その週の数を書き足す。`companion memory signals` でも見られる
//!
//! 言葉の一覧は仮置き（`mood.rs` と同じく、聞き取った文の言葉で分ける）。

use std::collections::BTreeMap;
use std::fs;

use super::date::{date_of, day_number, week_monday};
use super::store::{make_private_dir, mode_of, Store};

/// 前の返事からこの秒数より後に話しかけられたら、反応とはみなさない（別の話）。
/// 返事を保存するのは話し始める前なので、話している時間（長くて 20 秒ほど）も含めて広めにとる
pub const REACT_S: i64 = 90;
/// 割り込みを前の返事のものとみなす長さ（秒）。返事を保存してから話し終えるまでの長さの上限の見込み
pub const BARGE_S: i64 = 120;
/// 日ごとの数を残す日数
pub const SIG_KEEP_DAYS: i64 = 120;
/// 言い直しとみなす近さ（2 字の組の重なり、Dice）。言い直しは語順が少し変わることが多いので、同じ文だけにはしない
pub const REPHRASE_MIN: f64 = 0.5;
/// 言い直しを見る文の長さの下限（字）。「うん」「そう」の繰り返しを言い直しにしない
pub const REPHRASE_MIN_CHARS: usize = 4;

pub const SIG_DIR: &str = "sig";

/// 印の種類。並びは表示の順
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sig {
    /// 返事をした（割合の分母）
    Replied,
    /// 前の返事のあと、`REACT_S` 秒以内に話しかけられた
    Continued,
    /// 前の返事へのお礼・感心
    Thanked,
    /// 返事の声を割り込みで止めた
    Barged,
    /// 前とよく似た文を言い直された
    Rephrased,
    /// 前の返事を否定された
    Denied,
    /// 聞き取りが崩れて聞き返した
    AskedBack,
}

impl Sig {
    pub const ALL: [Sig; 7] = [
        Sig::Replied,
        Sig::Continued,
        Sig::Thanked,
        Sig::Barged,
        Sig::Rephrased,
        Sig::Denied,
        Sig::AskedBack,
    ];

    /// 置き場の鍵（変えない）
    pub fn key(self) -> &'static str {
        match self {
            Sig::Replied => "replied",
            Sig::Continued => "continued",
            Sig::Thanked => "thanked",
            Sig::Barged => "barged",
            Sig::Rephrased => "rephrased",
            Sig::Denied => "denied",
            Sig::AskedBack => "asked_back",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Sig::Replied => "返事",
            Sig::Continued => "続いた",
            Sig::Thanked => "お礼",
            Sig::Barged => "割り込まれた",
            Sig::Rephrased => "言い直された",
            Sig::Denied => "否定された",
            Sig::AskedBack => "聞き返した",
        }
    }

    fn from_key(k: &str) -> Option<Sig> {
        Sig::ALL.into_iter().find(|s| s.key() == k)
    }
}

/// 文の頭にあり、そのあとが文の終わり・区切り・`DENY_END` なら否定とみなす言葉（「違う色がいい」は数えない）
const DENY_WORD: &[&str] = &["違う", "ちがう"];
const DENY_END: &str = "、。，よってのねんぞわ!?！？…ー";
/// 文の頭にあれば否定とみなす言葉
const DENY_HEAD: &[&str] = &[
    "違くて",
    "ちがくて",
    "違います",
    "ちがいます",
    "そうじゃな",
    "そういうことじゃな",
];
/// どこにあっても否定とみなす言葉
const DENY_ANY: &[&str] = &[
    "そうじゃなくて",
    "そういう意味じゃ",
    "そういうことじゃなくて",
    "聞いてない",
    "聞いてる？",
    "話聞いて",
    "話を聞いて",
    "わかってない",
    "分かってない",
    "何言ってる",
    "なに言ってる",
    "何言ってんの",
    "なに言ってんの",
];
const THANKS: &[&str] = &[
    "ありがとう",
    "ありがと",
    "サンキュー",
    "助かった",
    "助かる",
    "なるほど",
    "さすが",
    "うれしい",
    "嬉しい",
    "おもしろい",
    "面白い",
];

fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && !"、。，．,.!?！？・…ー〜~「」".contains(*c))
        .collect()
}

pub fn is_denial(heard: &str) -> bool {
    let t: String = heard.chars().filter(|c| !c.is_whitespace()).collect();
    // 「えっ、」「あ、」のような頭のつなぎは飛ばす
    let head = t.trim_start_matches(|c: char| "えあうんっ、。，".contains(c));
    let head = head
        .strip_prefix("いや")
        .unwrap_or(head)
        .trim_start_matches('、');
    let word = DENY_WORD.iter().any(|w| {
        head.strip_prefix(w)
            .is_some_and(|rest| rest.chars().next().is_none_or(|c| DENY_END.contains(c)))
    });
    word || DENY_HEAD.iter().any(|w| head.starts_with(w)) || DENY_ANY.iter().any(|w| t.contains(w))
}

pub fn is_thanks(heard: &str) -> bool {
    THANKS.iter().any(|w| heard.contains(w))
}

/// 2 字の組の重なり（Dice 係数、0〜1）
pub fn similarity(a: &str, b: &str) -> f64 {
    let pairs = |s: &str| -> Vec<(char, char)> {
        let c: Vec<char> = norm(s).chars().collect();
        c.windows(2).map(|w| (w[0], w[1])).collect()
    };
    let (pa, mut pb) = (pairs(a), pairs(b));
    if pa.is_empty() || pb.is_empty() {
        return 0.0;
    }
    let total = pa.len() + pb.len();
    let mut hit = 0;
    for p in &pa {
        if let Some(i) = pb.iter().position(|q| q == p) {
            pb.swap_remove(i);
            hit += 1;
        }
    }
    2.0 * hit as f64 / total as f64
}

pub fn is_rephrase(prev: &str, heard: &str) -> bool {
    norm(prev).chars().count() >= REPHRASE_MIN_CHARS
        && norm(heard).chars().count() >= REPHRASE_MIN_CHARS
        && similarity(prev, heard) >= REPHRASE_MIN
}

/// 前に返事をしたターン（聞いた文と、返事を保存した時刻）
#[derive(Debug, Clone, PartialEq)]
struct Last {
    heard: String,
    at_s: i64,
}

/// その日のうちの、前の返事を覚えておく（メモリの中だけ。起動し直したら忘れる）
#[derive(Debug, Default)]
pub struct Tracker {
    last: Option<Last>,
}

impl Tracker {
    /// 返事をしたターン。聞いた文から、前の返事への反応の印を決めて返す（`Replied` を含む）
    pub fn on_reply(&mut self, heard: &str, now_s: i64) -> Vec<Sig> {
        let mut out = vec![Sig::Replied];
        if let Some(l) = self
            .last
            .as_ref()
            .filter(|l| (0..=REACT_S).contains(&(now_s - l.at_s)))
        {
            out.push(Sig::Continued);
            if is_thanks(heard) {
                out.push(Sig::Thanked);
            }
            if is_denial(heard) {
                out.push(Sig::Denied);
            }
            if is_rephrase(&l.heard, heard) {
                out.push(Sig::Rephrased);
            }
        }
        self.last = Some(Last {
            heard: heard.to_string(),
            at_s: now_s,
        });
        out
    }

    /// 返事の声を割り込みで止めた。数える返事があれば true
    pub fn on_barged(&mut self, now_s: i64) -> bool {
        self.last
            .as_ref()
            .is_some_and(|l| (0..=BARGE_S).contains(&(now_s - l.at_s)))
    }

    /// 聞き返した。聞き返したあとの言い直しは頼んだものなので、言い直しに数えないよう前の返事を忘れる
    pub fn on_asked_back(&mut self) {
        self.last = None;
    }

    /// 日が替わった
    pub fn reset(&mut self) {
        self.last = None;
    }
}

/// 日ごと・週ごとの数
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts(pub BTreeMap<Sig, u64>);

impl Counts {
    pub fn get(&self, s: Sig) -> u64 {
        self.0.get(&s).copied().unwrap_or(0)
    }

    pub fn add(&mut self, other: &Counts) {
        for (k, v) in &other.0 {
            *self.0.entry(*k).or_default() += v;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.values().all(|v| *v == 0)
    }

    fn to_json(&self) -> String {
        let m: BTreeMap<&str, u64> = self.0.iter().map(|(k, v)| (k.key(), *v)).collect();
        serde_json::to_string(&m).unwrap_or_else(|_| "{}".into())
    }

    fn from_json(s: &str) -> Counts {
        let m = serde_json::from_str::<BTreeMap<String, u64>>(s).unwrap_or_default();
        Counts(
            m.into_iter()
                .filter_map(|(k, v)| Sig::from_key(&k).map(|s| (s, v)))
                .collect(),
        )
    }

    /// 1 行の説明（「返事 10 回。続いた 6（60%）・お礼 1（10%）。割り込まれた 1（10%）・…・聞き返した 0（0%）」）
    pub fn line(&self) -> String {
        let r = self.get(Sig::Replied);
        let pct = |n: u64| {
            (n * 100)
                .checked_div(r)
                .map(|p| format!("（{p}%）"))
                .unwrap_or_default()
        };
        let part = |ss: &[Sig]| {
            ss.iter()
                .map(|s| format!("{} {}{}", s.label(), self.get(*s), pct(self.get(*s))))
                .collect::<Vec<_>>()
                .join("・")
        };
        format!(
            "返事 {r} 回。{}。{}",
            part(&[Sig::Continued, Sig::Thanked]),
            part(&[Sig::Barged, Sig::Rephrased, Sig::Denied, Sig::AskedBack])
        )
    }
}

impl Store {
    fn sig_path(&self, date: &str) -> std::path::PathBuf {
        self.path(SIG_DIR, date, "json")
    }

    pub fn read_sig(&self, date: &str) -> Counts {
        fs::read_to_string(self.sig_path(date))
            .map(|b| Counts::from_json(&b))
            .unwrap_or_default()
    }

    /// その日の数に印を足す。フォルダは初めて使うときに 0700 で作る（緩ければ書かない）
    pub fn count_sig(&self, date: &str, sigs: &[Sig]) -> Result<(), String> {
        if sigs.is_empty() {
            return Ok(());
        }
        let dir = self.dir.join(SIG_DIR);
        let fresh = !dir.exists();
        make_private_dir(&dir).map_err(|e| format!("置き場を作れない: {e}"))?;
        match mode_of(&dir) {
            Some(m) if m & 0o077 == 0 => {}
            Some(m) => return Err(format!("印のフォルダの権限が緩い（{m:o}）")),
            None => return Err("印のフォルダを読めない".into()),
        }
        let p = self.sig_path(date);
        let new_day = !p.exists();
        let mut c = self.read_sig(date);
        for s in sigs {
            *c.0.entry(*s).or_default() += 1;
        }
        self.write_atomic(&p, &c.to_json())?;
        if new_day && !fresh {
            self.prune_sig(date);
        }
        Ok(())
    }

    /// `SIG_KEEP_DAYS` 日より古い数を消す
    fn prune_sig(&self, today: &str) {
        let Some(t) = day_number(today) else { return };
        for d in self.sig_dates() {
            if day_number(&d).is_some_and(|n| t - n > SIG_KEEP_DAYS) {
                let _ = fs::remove_file(self.sig_path(&d));
            }
        }
    }

    pub fn sig_dates(&self) -> Vec<String> {
        self.dates_in(SIG_DIR, "json")
    }

    /// 週（`YYYY-Www`）の数の合計。日の数
    pub fn week_sig(&self, week_id: &str) -> (Counts, usize) {
        let mut c = Counts::default();
        let mut days = 0;
        if let Some(mon) = week_monday(week_id) {
            for n in mon..mon + 7 {
                let d = self.read_sig(&date_of(n * 86_400, 0));
                if !d.is_empty() {
                    days += 1;
                    c.add(&d);
                }
            }
        }
        (c, days)
    }
}

/// 週のふりかえりに書き足す節（返事が 1 回も無ければ None）
pub fn week_section(store: &Store, week_id: &str) -> Option<String> {
    let (c, days) = store.week_sig(week_id);
    (c.get(Sig::Replied) > 0)
        .then(|| format!("{}（{days} 日分。言葉と時間だけで数えた目安）", c.line()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denial_only_at_head_or_fixed_phrases() {
        assert!(is_denial("違う、そうじゃなくて明日の話"));
        assert!(is_denial("えっ、ちがうよ"));
        assert!(is_denial("ねえ話聞いてる？"));
        assert!(is_denial("いや、違うって"));
        assert!(is_denial("違う"));
        assert!(is_denial("いや違くて"));
        assert!(
            !is_denial("違う色の服がほしい"),
            "文の途中の「違う」は数えない"
        );
        assert!(!is_denial("明日は雨らしいよ"));
    }

    #[test]
    fn thanks_words() {
        assert!(is_thanks("ありがとね"));
        assert!(is_thanks("なるほどねー"));
        assert!(!is_thanks("明日は雨らしいよ"));
    }

    #[test]
    fn rephrase_needs_closeness_and_length() {
        assert!(is_rephrase("明日の天気を教えて", "明日の天気教えてってば"));
        assert!(is_rephrase("ねえ明日の予定は", "明日の予定は？"));
        assert!(
            !is_rephrase("うん", "うん"),
            "短い相づちの繰り返しは言い直しにしない"
        );
        assert!(!is_rephrase("明日の天気を教えて", "猫がご飯を食べない"));
    }

    #[test]
    fn tracker_marks_reactions_only_within_window() {
        let mut t = Tracker::default();
        assert_eq!(t.on_reply("明日の天気を教えて", 1000), vec![Sig::Replied]);
        assert_eq!(
            t.on_reply("違う、明日の天気を教えて", 1030),
            vec![Sig::Replied, Sig::Continued, Sig::Denied, Sig::Rephrased]
        );
        assert_eq!(
            t.on_reply("ありがとう", 1060),
            vec![Sig::Replied, Sig::Continued, Sig::Thanked]
        );
        // 長く間が空いたら、前の返事への反応ではない
        assert_eq!(
            t.on_reply("違う話なんだけど", 1060 + REACT_S + 1),
            vec![Sig::Replied]
        );
    }

    #[test]
    fn barge_counts_only_soon_after_a_reply() {
        let mut t = Tracker::default();
        assert!(!t.on_barged(10), "返事が無いときは数えない");
        t.on_reply("こんにちは", 100);
        assert!(t.on_barged(110));
        assert!(!t.on_barged(100 + BARGE_S + 1));
    }

    #[test]
    fn asked_back_forgets_so_the_repeat_is_not_a_rephrase() {
        let mut t = Tracker::default();
        t.on_reply("明日の天気を教えて", 100);
        t.on_asked_back();
        assert_eq!(t.on_reply("明日の天気を教えて", 110), vec![Sig::Replied]);
    }

    #[test]
    fn line_shows_counts_and_rates() {
        let mut c = Counts::default();
        c.0.insert(Sig::Replied, 10);
        c.0.insert(Sig::Continued, 6);
        c.0.insert(Sig::Barged, 1);
        let l = c.line();
        assert!(
            l.starts_with("返事 10 回。続いた 6（60%）・お礼 0（0%）。"),
            "{l}"
        );
        assert!(l.contains("割り込まれた 1（10%）"), "{l}");
    }

    #[test]
    fn counts_json_roundtrip_ignores_unknown_keys() {
        let c = Counts::from_json(r#"{"replied":3,"barged":1,"future":9}"#);
        assert_eq!(c.get(Sig::Replied), 3);
        assert_eq!(c.get(Sig::Barged), 1);
        assert_eq!(Counts::from_json(&c.to_json()), c);
    }
}
