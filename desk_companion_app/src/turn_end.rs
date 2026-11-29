//! r77: 話し終えを早く当てる（`docs/records/duplex-design-r75.md` 5 章。`--early-end`、既定オフ）。
//!
//! 話している途中で `early_ms`（既定 250 ms）黙ったら、そこまでの音を下見で聞き取り、文の終わり方で待ちを変える:
//! - 言い終えらしい（「〜ね」「〜よ」「〜です」「〜ました」「？」など）: その場で話し終えにする
//! - 途中らしい（「〜けど」「〜から」「〜て、」「えっと」、助詞・読点で終わる）: 話し終えまでの黙りを `hang_incomplete_ms`（既定 1200）に延ばす
//! - どちらでもない（名詞・漢字で終わるなど）: 今まで通り（`--hang`、既定 700）
//!
//! 「〜て」は「教えて」（頼み）と「行って、」（途中）の両方があるので、読点が付いたときだけ途中とみなす。
//! 下見の文は判定に使うだけで、記録には言い終えらしいか・途中らしいかと字数だけを出す（中身は出さない）。

/// 黙ってから下見するまで（ms）
pub const DEFAULT_EARLY_MS: u64 = 250;
/// 途中らしいときの話し終えまでの黙り（ms）。r71 の離れた声の中の間（最長 880 ms）より長く
pub const DEFAULT_HANG_INCOMPLETE_MS: u64 = 1_200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// 言い終えらしい
    Complete,
    /// 途中らしい
    Incomplete,
    /// どちらでもない
    Unknown,
}

impl Ending {
    pub fn label(self) -> &'static str {
        match self {
            Ending::Complete => "言い終えらしい",
            Ending::Incomplete => "途中らしい",
            Ending::Unknown => "どちらでもない",
        }
    }
}

/// 言い終えらしい終わり方（揃えた後のひらがな。長いものから見る）
const COMPLETE: &[&str] = &[
    "ください",
    "ちょうだい",
    "でした",
    "ました",
    "ません",
    "でしょ",
    "だよね",
    "だよ",
    "だね",
    "かな",
    "よね",
    "です",
    "ます",
    "じゃん",
    "ね",
    "よ",
    "わ",
    "か",
    "ぞ",
    "た",
    "だ",
];

/// 途中らしい終わり方（同じく。「言い終えらしい」より先に見る）
const INCOMPLETE: &[&str] = &[
    "けれども",
    "けれど",
    "えっと",
    "ええと",
    "だから",
    "けど",
    "から",
    "ので",
    "のに",
    "たら",
    "れば",
    "ても",
    "でも",
    "とか",
    "あの",
    "その",
    "えと",
    "が",
    "は",
    "を",
    "に",
    "へ",
    "も",
    "し",
    "と",
    "で",
];

/// 揃える: カタカナ→ひらがな、かな・漢字・英数字だけ残す（`wake::normalize` と同じ）
fn hira(s: &str) -> String {
    crate::wake::normalize(s)
}

/// 下見の文の終わり方を見る。
pub fn classify(text: &str) -> Ending {
    let t = text.trim();
    let Some(last) = t.chars().last() else {
        return Ending::Unknown;
    };
    match last {
        '？' | '?' | '！' | '!' | '。' => return Ending::Complete,
        '、' | ',' | '，' | '…' => return Ending::Incomplete,
        _ => {}
    }
    // r99: 語尾を伸ばした「〜のー」「〜でー」「〜ってさー」は、言いかけて考えている形（2026-11-08 23:37「あしたのー」で切れた）
    let core = t.trim_end_matches(STRETCH);
    if core.len() < t.len() {
        let h = hira(core);
        if STRETCHED_INCOMPLETE.iter().any(|w| h.ends_with(w))
            || INCOMPLETE.iter().any(|w| h.ends_with(w))
        {
            return Ending::Incomplete;
        }
    }
    let h = hira(t);
    if h.is_empty() {
        return Ending::Unknown;
    }
    if GREETINGS.iter().any(|w| h.ends_with(w)) {
        return Ending::Complete;
    }
    // 「〜の」で終わる問いかけ・「〜な」「〜さ」「〜って」は、名詞や途中の形と分けられないので「どちらでもない」に任せる
    if INCOMPLETE.iter().any(|w| h.ends_with(w)) {
        return Ending::Incomplete;
    }
    if COMPLETE.iter().any(|w| h.ends_with(w)) {
        return Ending::Complete;
    }
    Ending::Unknown
}

/// r99: 伸ばした音の印
const STRETCH: &[char] = &['ー', '〜', '～', 'ｰ', '-'];
/// r99: 伸ばしたときだけ途中らしいとみなす終わり方（伸ばさなければ問いかけ・言い終えにもなる）
const STRETCHED_INCOMPLETE: &[&str] = &["の", "って", "さ"];

/// 助詞「は」で終わるが言い終えの挨拶
const GREETINGS: &[&str] = &["こんにちは", "こんばんは"];

/// r77: つなぎの言葉（`docs/records/duplex-design-r75.md` 7 章。オーナーの回答 Q3「問いかけの時と遅れる時だけ」）。
/// 聞いた文が問いかけか（「？」・問いの言葉・「〜の」「〜か」で終わる）。
pub fn is_question(text: &str) -> bool {
    let t = text.trim();
    if t.ends_with('？') || t.ends_with('?') {
        return true;
    }
    let h = hira(t);
    const WORDS: &[&str] = &[
        "なに",
        "なんで",
        "なんじ",
        "何",
        "どこ",
        "どう",
        "どれ",
        "どの",
        "だれ",
        "誰",
        "いつ",
        "いくつ",
        "いくら",
        "なぜ",
        "どうして",
        "教えて",
        "おしえて",
    ];
    const ENDS: &[&str] = &["かな", "の", "か", "ですか", "ますか"];
    WORDS.iter().any(|w| h.contains(w)) || ENDS.iter().any(|w| h.ends_with(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_endings() {
        for t in [
            "今日は寒いね",
            "明日晴れるかな",
            "ありがとう。",
            "いま何時？",
            "それでいいです",
            "昨日映画を見ました",
            "ご飯食べた",
            "そうなんだ",
            "電気を消してください",
        ] {
            assert_eq!(classify(t), Ending::Complete, "{t}");
        }
    }

    #[test]
    fn incomplete_endings() {
        for t in [
            "今日は",
            "行きたいんだけど",
            "雨が降ったから",
            "駅に着いたら",
            "えっと",
            "朝起きて、",
            "それで",
            "コーヒーと",
            "仕事が",
        ] {
            assert_eq!(classify(t), Ending::Incomplete, "{t}");
        }
    }

    #[test]
    fn stretched_endings_wait() {
        // r99: 伸ばした「〜のー」「〜でー」は途中。伸ばしても言い終えの形（「いいよー」）はそのまま
        for t in [
            "あしたのー",
            "それでー",
            "あのさー",
            "明日ってさー",
            "これって〜",
        ] {
            assert_eq!(classify(t), Ending::Incomplete, "{t}");
        }
        assert_eq!(classify("いいよー"), Ending::Complete);
        assert_eq!(classify("そうだねー"), Ending::Complete);
        assert_eq!(classify("あしたの"), Ending::Unknown);
    }

    #[test]
    fn unknown_endings() {
        // 頼みの「〜て」・名詞・漢字で終わるものは今まで通り待つ
        for t in [
            "今日の予定教えて",
            "いま何時",
            "明日の天気",
            "",
            "ルナ",
            "それでさ",
            "どこに行くの",
        ] {
            assert_eq!(classify(t), Ending::Unknown, "{t}");
        }
    }

    #[test]
    fn greetings_and_polite_endings() {
        assert_eq!(classify("いい天気ですね"), Ending::Complete);
        assert_eq!(classify("そうですよ"), Ending::Complete);
        assert_eq!(classify("こんにちは"), Ending::Complete);
        assert_eq!(classify("ルナ、こんばんは"), Ending::Complete);
        // 「は」で終わるふつうの文は途中のまま
        assert_eq!(classify("明日の天気は"), Ending::Incomplete);
    }

    #[test]
    fn questions() {
        for t in [
            "明日の天気は？",
            "いま何時",
            "どこに行くの",
            "おすすめ教えて",
            "雨降るかな",
            "これでいいですか",
        ] {
            assert!(is_question(t), "{t}");
        }
        for t in ["今日は寒いね", "ありがとう", "おやすみ"] {
            assert!(!is_question(t), "{t}");
        }
    }
}
