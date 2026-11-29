//! チャット: オーナーが決めたチャンネルに書いた文を companion へ渡し、相棒の返事をそのチャンネルに書く。
//! 受けるのはオーナーの書き込みだけ（ほかの人・bot の文は読まない）。

/// Discord の 1 通の上限（2000 字）より少し短く
pub const MAX_POST_CHARS: usize = 1900;

/// 受けてよい書き込みか。
pub fn accept(cfg_channel: Option<u64>, channel: u64, author: u64, owner: u64, author_is_bot: bool) -> bool {
    cfg_channel == Some(channel) && author == owner && !author_is_bot
}

/// 長い返事を、1 通に収まる長さに分ける（改行の位置で分けられれば、そこで分ける）。
pub fn split(text: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest: Vec<char> = text.trim().chars().collect();
    while rest.len() > max {
        let cut = rest[..max].iter().rposition(|&c| c == '\n').filter(|&i| i > max / 2).map(|i| i + 1).unwrap_or(max);
        out.push(rest[..cut].iter().collect::<String>().trim_end().to_string());
        rest.drain(..cut);
    }
    let last: String = rest.into_iter().collect();
    if !last.trim().is_empty() {
        out.push(last);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_the_owner_in_the_chat_channel() {
        assert!(accept(Some(7), 7, 1, 1, false));
        assert!(!accept(Some(7), 8, 1, 1, false), "ほかのチャンネル");
        assert!(!accept(Some(7), 7, 2, 1, false), "ほかの人");
        assert!(!accept(Some(7), 7, 1, 1, true), "bot");
        assert!(!accept(None, 7, 1, 1, false), "チャットを使わない設定");
    }

    #[test]
    fn splits_long_replies() {
        assert_eq!(split("  やあ  ", 10), vec!["やあ"]);
        assert!(split("   ", 10).is_empty());
        let s = "あ".repeat(25);
        let p = split(&s, 10);
        assert_eq!(p.iter().map(|x| x.chars().count()).collect::<Vec<_>>(), vec![10, 10, 5]);
        let p = split("一行目です。\n二行目です。", 10);
        assert_eq!(p, vec!["一行目です。", "二行目です。"], "改行で分ける");
    }
}
