//! r17: 聞き取った文と返事の文から、話すときの感情を決める（言葉で分ける。LLM には聞かないので応答の時間は増えない）。
//!
//! 順に見て、最初に当たったものにする: 照れ → 悲しい → 眠い → 困った → 驚き → 嬉しい → 穏やか。
//! 照れは、相手に褒められた・好意を言われたとき（聞き取った文）か、返事に照れの言葉があるとき。
//! 眠いは、聞き取った文か返事に眠気の言葉があるとき（r156）。
//! 言葉の一覧は仮置き（返事は r14 の文法で漢字とかなだけ。全角の！？は使わないので、？・！の記号に頼らない）。
//! r156: `--sleepy-hours HH:MM-HH:MM` の時間帯判定（日またぎ可）と、`Calm` を `Sleepy` に寄せる文脈判定も持つ。

use desk_companion_proto::look::{Emotion, EyeFlash};

const SHY_HEARD: &[&str] = &[
    "かわいい",
    "可愛い",
    "かわいいね",
    "好き",
    "大好き",
    "えらい",
    "偉い",
    "天才",
    "賢い",
    "かしこい",
    "素敵",
    "すてき",
];
const SHY: &[&str] = &["照れ", "てれ", "恥ずかし", "はずかし", "べ、別に", "別にいい", "しょうがない", "しかたない", "仕方ない", "ふん"];
const SAD: &[&str] = &[
    "悲し",
    "かなし",
    "寂し",
    "さびし",
    "さみし",
    "泣",
    "つらい",
    "辛い",
    "しんどい",
    "残念",
];
/// r156: 眠い（照れ・悲しいの後、困ったの前に見る）
const SLEEPY: &[&str] = &[
    "眠い",
    "ねむ",
    "眠た",
    "おやすみ",
    "あくび",
    "ふぁ",
    "うとうと",
    "おねむ",
    "まぶた",
    "ぼーっと",
];
const TROUBLED: &[&str] = &[
    "ごめん",
    "すみません",
    "申し訳",
    "困っ",
    "困る",
    "わからな",
    "分からな",
    "わかんな",
    "大変",
    "心配",
    "疲れ",
    "つかれ",
    "だるい",
    "難し",
    "むずかし",
];
const SURPRISED: &[&str] = &[
    "えっ",
    "ええっ",
    "まさか",
    "びっくり",
    "驚",
    "本当に",
    "ほんとに",
    "すごい",
    "すごっ",
    "なんと",
];
const HAPPY: &[&str] = &[
    "嬉し",
    "うれし",
    "楽し",
    "たのし",
    "よかった",
    "良かった",
    "いいね",
    "いいよ",
    "やった",
    "おめでと",
    "ありがと",
    "最高",
    "素敵",
    "すてき",
    "きれい",
    "綺麗",
    "おいし",
    "美味し",
    "わくわく",
    "ワクワク",
    "笑",
    "頑張",
    "がんば",
    "応援",
    "助かった",
    "助かる",
    "おつかれ",
    "お疲れ",
];

fn has(text: &str, words: &[&str]) -> bool {
    words.iter().any(|w| text.contains(w))
}

fn is_troubled(reply: &str) -> bool {
    let cleaned = reply.replace("おつかれ", "").replace("お疲れ", "");
    has(&cleaned, TROUBLED)
}

pub fn classify(heard: Option<&str>, reply: &str) -> Emotion {
    let heard = heard.unwrap_or("");
    if has(heard, SHY_HEARD) || has(reply, SHY) {
        Emotion::Shy
    } else if has(reply, SAD) {
        Emotion::Sad
    } else if has(heard, SLEEPY) || has(reply, SLEEPY) {
        Emotion::Sleepy
    } else if is_troubled(reply) {
        Emotion::Troubled
    } else if has(reply, SURPRISED) {
        Emotion::Surprised
    } else if has(reply, HAPPY) || reply.contains('！') || reply.contains('!') {
        Emotion::Happy
    } else {
        Emotion::Calm
    }
}

/// 2026-11-11: 目の切り替え（`gesture`）。照れは「好き」と言われたらハート目、ほかは ＞＜。
/// 困ったは、わからない・困ったのときだけぐるぐる目（「ごめん」「心配」では出さない）
const PUZZLED: &[&str] = &["わからな", "分からな", "わかんな", "困っ", "困る"];

pub fn flash(heard: Option<&str>, reply: &str, e: Emotion) -> Option<EyeFlash> {
    let heard = heard.unwrap_or("");
    match e {
        Emotion::Shy if heard.contains("好き") => Some(EyeFlash::Heart),
        Emotion::Shy => Some(EyeFlash::Squint),
        Emotion::Troubled if has(reply, PUZZLED) || has(heard, PUZZLED) => Some(EyeFlash::Dizzy),
        _ => None,
    }
}

fn parse_hhmm(t: &str) -> Option<u16> {
    let (h, m) = t.trim().split_once(':')?;
    if h.is_empty() || h.len() > 2 || m.len() != 2 {
        return None;
    }
    if !h.bytes().all(|b| b.is_ascii_digit()) || !m.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let h: u16 = h.parse().ok()?;
    let m: u16 = m.parse().ok()?;
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// r156: ローカル時刻の深夜 0 時からの経過分（0〜1439）。
pub fn minutes_since_midnight(unix_s: i64, offset_s: i64) -> u16 {
    ((unix_s + offset_s).rem_euclid(86_400) / 60) as u16
}

/// r156: 眠い時間帯（`HH:MM-HH:MM`。日またぎ可、`[start, end)`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepyHours {
    pub start_min: u16,
    pub end_min: u16,
}

impl SleepyHours {
    pub fn parse(s: &str) -> Option<Self> {
        let (a, b) = s.trim().split_once('-')?;
        let start_min = parse_hhmm(a)?;
        let end_min = parse_hhmm(b)?;
        Some(Self { start_min, end_min })
    }

    pub fn contains(&self, min_since_midnight: u16) -> bool {
        let m = min_since_midnight % 1440;
        let (a, b) = (self.start_min, self.end_min);
        match a.cmp(&b) {
            std::cmp::Ordering::Equal => false,
            std::cmp::Ordering::Less => m >= a && m < b,
            std::cmp::Ordering::Greater => m >= a || m < b,
        }
    }

    pub fn is_active_at(&self, unix_s: i64, offset_s: i64) -> bool {
        self.contains(minutes_since_midnight(unix_s, offset_s))
    }

    pub fn describe(&self) -> String {
        format!(
            "{:02}:{:02}-{:02}:{:02}",
            self.start_min / 60,
            self.start_min % 60,
            self.end_min / 60,
            self.end_min % 60
        )
    }
}

/// r156: 眠い時間帯の会話時の感情調整（`Calm` だけ `Sleepy` にし、ほかの感情はそのまま保つ）。
pub fn with_sleepy_hours(feeling: Emotion, in_sleepy_hours: bool) -> Emotion {
    if in_sleepy_hours && feeling == Emotion::Calm {
        Emotion::Sleepy
    } else {
        feeling
    }
}

/// r156: 眠い時間帯の待機状態か（聞いている・話している・考えている間は false）。
pub fn is_idle_sleepy(
    in_sleepy_hours: bool,
    listening: bool,
    speaking: bool,
    thinking: bool,
) -> bool {
    in_sleepy_hours && !listening && !speaking && !thinking
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eye_flash_only_for_shy_and_puzzled() {
        let f = |h: &str, r: &str| flash(Some(h), r, classify(Some(h), r));
        assert_eq!(f("大好きだよ", "ありがとう。"), Some(EyeFlash::Heart));
        assert_eq!(f("かわいいね", "ありがとう。"), Some(EyeFlash::Squint));
        assert_eq!(
            f("これ何", "うーん、ちょっとわからないな。"),
            Some(EyeFlash::Dizzy)
        );
        assert_eq!(f("遅れる", "ごめんね、心配してたよ。"), None);
        assert_eq!(f("花火", "夏らしいね、きれいそう。"), None);
    }

    #[test]
    fn replies_from_the_r17_logs() {
        // r17 の確かめ（live-sim-a・b）で LLM が返した文
        assert_eq!(
            classify(Some("花火"), "夏らしいね、きれいそう。"),
            Emotion::Happy
        );
        assert_eq!(
            classify(Some("ソバ"), "冷やしソバとかいいよね、暑さ対策に。"),
            Emotion::Happy
        );
        assert_eq!(
            classify(Some("毎日"), "毎日、頑張ってるね。"),
            Emotion::Happy
        );
        assert_eq!(
            classify(None, "こんにちは。今日はどんな一日かな。"),
            Emotion::Calm
        );
    }

    #[test]
    fn each_kind() {
        assert_eq!(classify(Some("かわいいね"), "ありがとう。"), Emotion::Shy);
        assert_eq!(
            classify(Some("おはよう"), "なんだか照れちゃうな。"),
            Emotion::Shy
        );
        assert_eq!(
            classify(Some("試験に落ちた"), "それは悲しいね。"),
            Emotion::Sad
        );
        assert_eq!(
            classify(Some("？"), "ごめんね、よく分からなかった。"),
            Emotion::Troubled
        );
        assert_eq!(
            classify(Some("宝くじが当たった"), "えっ、本当に。すごいね。"),
            Emotion::Surprised
        );
        assert_eq!(
            classify(Some("ただいま"), "おかえりなさい。"),
            Emotion::Calm
        );
        // 悲しいは困ったより先（「ごめんね、悲しいね」は悲しい）
        assert_eq!(classify(None, "ごめんね、悲しいね。"), Emotion::Sad);
    }

    #[test]
    fn fixed_replies() {
        // 固定の返事（`reply`）
        assert_eq!(
            classify(None, "ごめんなさい、よく聞こえませんでした。"),
            Emotion::Troubled
        );
        assert_eq!(
            classify(
                Some("こんにちは"),
                "はい、聞こえました。今はお試しの返事です。"
            ),
            Emotion::Calm
        );
    }

    /// r156: 眠気の言葉が聞き取り・返事の両方から判定され、優先順（照れ・悲しいの後、困ったの前）に従う
    #[test]
    fn sleepy_words_and_precedence() {
        for w in [
            "眠い",
            "ねむ",
            "眠た",
            "おやすみ",
            "あくび",
            "ふぁ",
            "うとうと",
        ] {
            assert_eq!(classify(None, w), Emotion::Sleepy, "reply={w}");
            assert_eq!(classify(Some(w), "そうだね。"), Emotion::Sleepy, "heard={w}");
        }
        // 照れ・悲しいが先
        assert_eq!(classify(Some("かわいいね"), "おやすみ。"), Emotion::Shy);
        assert_eq!(classify(Some("眠いよ"), "悲しいね。"), Emotion::Sad);
        // 困った・驚き・嬉しいより先
        assert_eq!(classify(Some("眠い"), "ごめんね。"), Emotion::Sleepy);
        assert_eq!(classify(None, "おやすみ、すごいね！"), Emotion::Sleepy);
    }

    /// r156: 時間帯のパースと日またぎ判定
    #[test]
    fn sleepy_hours_parsing_and_wrap() {
        let w = SleepyHours::parse("00:30-05:00").unwrap();
        assert_eq!(w.describe(), "00:30-05:00");
        assert!(!w.contains(29));
        assert!(w.contains(30));
        assert!(w.contains(4 * 60 + 59));
        assert!(!w.contains(5 * 60));
        assert!(!w.contains(23 * 60 + 59));

        // 日またぎ
        let wrap = SleepyHours::parse("23:30-05:00").unwrap();
        assert!(!wrap.contains(23 * 60 + 29));
        assert!(wrap.contains(23 * 60 + 30));
        assert!(wrap.contains(0));
        assert!(wrap.contains(4 * 60 + 59));
        assert!(!wrap.contains(5 * 60));
        assert!(!wrap.contains(12 * 60));

        // JST (+09:00 = +32400s): 2026-01-01T15:30:00Z は JST 00:30
        let utc_1530 = 1_767_281_400i64;
        assert_eq!(minutes_since_midnight(utc_1530, 32_400), 30);
        assert!(w.is_active_at(utc_1530, 32_400));
        assert!(!w.is_active_at(utc_1530 - 60, 32_400));

        // 不正な書式
        assert!(SleepyHours::parse("25:00-05:00").is_none());
        assert!(SleepyHours::parse("00:60-05:00").is_none());
        assert!(SleepyHours::parse("0030-0500").is_none());
        assert!(SleepyHours::parse("00:3-05:00").is_none());
        assert!(SleepyHours::parse("abc").is_none());
        // 開始＝終了は空
        assert!(!SleepyHours::parse("01:00-01:00").unwrap().contains(60));
    }

    /// r156: 眠い時間帯の会話・待機調整
    #[test]
    fn sleepy_context_adjusts_calm_and_idle_only() {
        assert_eq!(with_sleepy_hours(Emotion::Calm, false), Emotion::Calm);
        assert_eq!(with_sleepy_hours(Emotion::Calm, true), Emotion::Sleepy);
        assert_eq!(with_sleepy_hours(Emotion::Happy, true), Emotion::Happy);
        assert_eq!(
            with_sleepy_hours(Emotion::Troubled, true),
            Emotion::Troubled
        );

        assert!(is_idle_sleepy(true, false, false, false));
        assert!(!is_idle_sleepy(false, false, false, false));
        assert!(!is_idle_sleepy(true, true, false, false));
        assert!(!is_idle_sleepy(true, false, true, false));
        assert!(!is_idle_sleepy(true, false, false, true));
    }

    #[test]
    fn tsundere_and_casual_keywords_classify_naturally() {
        assert_eq!(classify(None, "べ、別に気にしてないし。"), Emotion::Shy);
        assert_eq!(classify(None, "しょうがないわね。"), Emotion::Shy);
        assert_eq!(classify(None, "今日はおつかれさま。"), Emotion::Happy);
        assert_eq!(classify(Some("ちょっとまぶた重い"), "そうね。"), Emotion::Sleepy);
    }
}
