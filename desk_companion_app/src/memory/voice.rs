//! r59: 声で「今のは忘れて」（`--memory-forget-voice`、既定オフ）。
//!
//! 聞き取った文が**まるごと**決めた言い方（`REQUEST`）のときだけ、「今の話を忘れていい？」と聞き返し、
//! `CONFIRM_MS` 以内の次の 1 回が「うん」「はい」など（`YES`）なら、今日の会話の記録（`stm`）の最後の 1 件を消す。
//! 「いや」など（`NO`）なら消さない。どちらでもなければ消さずに普段どおり答える（聞き違いで消さないため）。
//! 照合は `wake::normalize`（カタカナ→ひらがな、記号・空白を落とす）でそろえた文の一致だけ。
//! 頼みの文・答え・消した中身は記録に出さない（件数だけ。`audit.log` にも件数だけ）。LLM には渡さない。

use crate::wake::normalize;

/// 聞き返してから答えを待つ時間（ms。聞き返しを話す時間と聞き取りの窓を含む）
pub const CONFIRM_MS: u64 = 20_000;

/// 頼みの言い方（この後に `SUFFIX` のどれかが付いてもよい）
pub const REQUEST: &[&str] = &[
    "今のは忘れて",
    "今の忘れて",
    "今のはわすれて",
    "今のわすれて",
    "いまのはわすれて",
    "いまのわすれて",
    "今の話は忘れて",
    "今の話忘れて",
    "今言ったことは忘れて",
    "今言ったこと忘れて",
    "今いったこと忘れて",
    "今のは覚えないで",
    "今の覚えないで",
    "今のは覚えなくていい",
    "今のはなし",
    "今のなし",
    "今のは無し",
    "今の無し",
];
pub const SUFFIX: &[&str] = &["", "ください", "ね", "よ", "ておいて", "てね", "でね"];

/// 消してよい答え
pub const YES: &[&str] = &[
    "うん",
    "はい",
    "ええ",
    "いいよ",
    "いい",
    "いいです",
    "いいですよ",
    "うんいいよ",
    "はいどうぞ",
    "おねがい",
    "お願い",
    "おねがいします",
    "お願いします",
    "けして",
    "消して",
    "けしていいよ",
    "消していいよ",
    "わすれて",
    "忘れて",
    "そうして",
    "おっけ",
    "ok",
    "okay",
];
/// 消さない答え
pub const NO: &[&str] = &[
    "いや",
    "いいえ",
    "ううん",
    "だめ",
    "やめて",
    "けさないで",
    "消さないで",
    "わすれないで",
    "忘れないで",
    "そのまま",
    "そのままで",
    "まって",
    "待って",
    "やっぱりいい",
    "やっぱりいいや",
    "やめとく",
    "なし",
];

pub const ASK: &str = "今の話を忘れていい？";
pub const FORGOT: &str = "うん、今の話は忘れたよ。";
pub const KEPT: &str = "わかった、そのままにしておくね。";
pub const NOTHING: &str = "今日はまだ覚えている話がないよ。";

fn one_of(n: &str, list: &[&str]) -> bool {
    list.iter().any(|w| normalize(w) == n)
}

/// 聞き取った文が「今のは忘れて」の頼みか
pub fn is_request(text: &str) -> bool {
    let n = normalize(text);
    !n.is_empty()
        && REQUEST.iter().any(|r| {
            let r = normalize(r);
            SUFFIX.iter().any(|s| format!("{r}{}", normalize(s)) == n)
        })
}

/// 聞き返しへの答え
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    /// どちらでもない（消さずに普段どおり答える）
    Other,
}

pub fn answer(text: &str) -> Answer {
    let n = normalize(text);
    if one_of(&n, NO) {
        Answer::No
    } else if one_of(&n, YES) {
        Answer::Yes
    } else {
        Answer::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_match_only_whole_phrase() {
        for t in [
            "今のは忘れて",
            "今のは忘れて。",
            "イマノハワスレテ",
            "今のは忘れてください！",
            "今のなしで",
        ] {
            if t == "今のなしで" {
                assert!(!is_request(t), "{t}: 決めた言い方の外");
            } else {
                assert!(is_request(t), "{t}");
            }
        }
        for t in [
            "",
            "今のは忘れてもいいけど明日は覚えてて",
            "忘れて",
            "昨日のは忘れて",
            "今の映画は忘れられない",
        ] {
            assert!(!is_request(t), "{t}");
        }
    }

    #[test]
    fn answers() {
        for t in ["うん", "はい。", "いいよ", "お願いします", "OK", "オッケー"] {
            assert_eq!(answer(t), Answer::Yes, "{t}");
        }
        for t in ["いや", "ううん", "だめ！", "消さないで", "やっぱりいい"] {
            assert_eq!(answer(t), Answer::No, "{t}");
        }
        for t in ["", "明日の天気は？", "うんでもやっぱり"] {
            assert_eq!(answer(t), Answer::Other, "{t}");
        }
    }
}
