//! r99: 会話の続きの窓の中で聞こえた「切れ端」（`--hold-fragments`、既定オフ）。
//!
//! 2026-11-08 夜の常駐の記録では、話の途中で切れた音（「この」「かな」）や聞き違えの短い音（「ニュー」「ブー」）にも
//! 1 回ずつ返事をして、「この何ですか？」「ニューヨークのことかな？」のような的外れな返事になっていた。
//! そこで、窓の中で呼びかけなしに聞こえた、かな（か英数字）だけで 3 字以下の文は、意味のある短い返事（`KEEP`）でなければ
//! 返事をせずに持っておき、`HOLD_MS` の間に次の話が来たら頭につないで 1 つの話として渡す。
//! 漢字を含む短い文（「天気」「時間」）は用件になりうるので切れ端にしない。話している途中の短い声が切れ端なら、話を止めない。

/// 切れ端とみなす長さの上限（揃えた字）
pub const MAX_CHARS: usize = 3;
/// 持っておいた切れ端を次の話につなぐ時間（ms）
pub const HOLD_MS: u64 = 10_000;

/// 3 字以下でも、それだけで返事になる言葉（揃えた後のひらがな・英小文字）
const KEEP: &[&str] = &[
    "はい",
    "うん",
    // r101: 「うん」が「うむ」と聞き取られることがある（合成の声で 7 つのうち 6 つ。§107）
    "うむ",
    "ええ",
    "いいえ",
    "いや",
    "いいよ",
    "だめ",
    "やだ",
    "ok",
    "おけ",
    "まって",
    "やめて",
    "ちがう",
    "そう",
    "そうだ",
    "ほんと",
    "まじ",
    "うそ",
    "なに",
    "なんで",
    "どこ",
    "だれ",
    "いつ",
    "どう",
    "どれ",
    "すごい",
    "いいね",
    "ねえ",
    "おはよ",
    "またね",
    "じゃあ",
    "よし",
];

/// 2026-11-21: 話の出だしの言葉（揃えた後）。これだけで話し終えたら、続きがまだ来るので返事をしない
/// （オーナーの話「そういえば。とか、話はじめ以外は反応スルーしてもらえる方がいいかも」。Discord の通話で）
const OPENERS: &[&str] = &[
    "そういえば",
    "ところで",
    "ちなみに",
    "えっと",
    "えと",
    "あのね",
    "あのさ",
    "あの",
    "なんか",
    "でさ",
    "それで",
    "それでさ",
    "あとさ",
    "あと",
    "てか",
    "ていうか",
    "というか",
    "さて",
    "実は",
    "じつは",
    "あそうだ",
    "そうそう",
    "まあ",
];

/// 出だしの言葉だけの文か（後ろの「さ」「ね」は外して見る。「そういえばさ」）。
pub fn is_opener(text: &str) -> bool {
    let n = crate::wake::normalize(text);
    let base = n.strip_suffix(['さ', 'ね']).unwrap_or(&n);
    OPENERS.contains(&n.as_str()) || OPENERS.contains(&base)
}

/// 切れ端か（窓の中・Discord の通話中の、呼びかけなしの文に使う）。出だしの言葉だけの文も切れ端とみなす。
pub fn is_fragment(text: &str) -> bool {
    if is_opener(text) {
        return true;
    }
    let n = crate::wake::normalize(text);
    let c = n.chars().count();
    if c == 0 || c > MAX_CHARS {
        return false;
    }
    let kana = n
        .chars()
        .all(|ch| matches!(ch as u32, 0x3041..=0x3096) || ch.is_ascii_alphanumeric());
    kana && !KEEP.contains(&n.as_str())
}

/// 持っておいた切れ端を次の話の頭につなぐ。
pub fn join(held: &str, text: &str) -> String {
    let h = held.trim_end_matches(['。', '、', '，', ',', ' ', '　']);
    format!("{h}、{text}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragments_from_the_log() {
        // 2026-11-08 23:37 の常駐で、1 回ずつ返事をしてしまった短い音
        for t in ["この", "かな", "ニュー", "ブー", "nan", "えー。"] {
            assert!(is_fragment(t), "{t}");
        }
    }

    #[test]
    fn short_answers_and_kanji_are_kept() {
        for t in [
            "はい",
            "うん。",
            "うむ",
            "いいよ",
            "まって",
            "なに？",
            "天気",
            "時間",
            "ありがとう",
            "ああごめん。",
            "よいしょ",
            "ok",
            "",
            "あしたのー",
        ] {
            assert!(!is_fragment(t), "{t}");
        }
    }

    #[test]
    fn join_puts_the_fragment_first() {
        assert_eq!(join("この。", "映画の話"), "この、映画の話");
    }

    #[test]
    fn openers_alone_are_held_but_not_when_more_follows() {
        for t in ["そういえば。", "ソウイエバ", "ところでさ", "えーっと", "あのね、", "ちなみに", "実は", "あ、そうだ"] {
            assert!(is_fragment(t), "{t}");
        }
        for t in ["そういえば明日雨だっけ", "ところで今何時", "はい", "そう", "天気", "なにしてる"] {
            assert!(!is_fragment(t), "{t}");
        }
    }
}
