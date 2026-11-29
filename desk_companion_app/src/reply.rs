//! 返答の文。生成の呼び出しは進めていない（K43）ので、仮の固定文を返す。

/// 聞き取った文に対する仮の返答。空のときは聞き返す。
pub fn fixed_reply(heard: &str) -> &'static str {
    if heard.trim().is_empty() {
        "ごめんなさい、よく聞こえませんでした。"
    } else {
        "はい、聞こえました。今はお試しの返事です。"
    }
}

/// r129: 聞き取りが崩れて LLM が「よく分からない」と返したときに、代わりに言う聞き返し
pub const ASK_BACK: &str = "ん？ごめん、もう一回言ってくれる？";

/// r129: 「よく分からない」だけの短い返事（問いになっていない）なら聞き返しに替える。
/// 「それは分からないな」のような、問いへの答えとしての「分からない」は替えない
pub fn as_ask_back(reply: &str) -> Option<&'static str> {
    const LOST: [&str; 6] = [
        "よく分からない",
        "よくわからない",
        "よく分かんない",
        "よくわかんない",
        "意味が分からない",
        "よく聞き取れな",
    ];
    let short = reply.chars().count() <= 24;
    let asks = reply.contains(['？', '?']);
    (short && !asks && LOST.iter().any(|w| reply.contains(w))).then_some(ASK_BACK)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r129_lost_replies_become_an_ask_back() {
        for r in [
            "ごめん、よく分からないな。",
            "うーん、よくわからないや。",
            "ごめんね、よく聞き取れなかった。",
        ] {
            assert_eq!(as_ask_back(r), Some(ASK_BACK), "{r}");
        }
        for r in [
            "それは分からないな。",
            "よく分からないけど、どういうこと？",
            "明日の天気はよく分からないけど、傘があると安心だよ。晴れるといいね。",
            "うん、明日は出社だね。",
        ] {
            assert_eq!(as_ask_back(r), None, "{r}");
        }
    }

    #[test]
    fn empty_and_non_empty() {
        assert_eq!(fixed_reply("  "), "ごめんなさい、よく聞こえませんでした。");
        assert_eq!(
            fixed_reply("こんにちは"),
            "はい、聞こえました。今はお試しの返事です。"
        );
    }
}
