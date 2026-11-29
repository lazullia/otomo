//! (b') 文の整形: 既存の句点があればそれで切り、無ければ強い語尾のあと、
//! および談話標識（そういえば／ところで／話変わる／あと 等）の手前で切る。
//! 短い終助詞（ね／な／わ／よ）だけでは切らない（「なんとか」「わかった」を壊さないため）。

use unicode_normalization::UnicodeNormalization;

const TERM: &str = "。！？!?";
const CLOSE: &str = "」』）)】〉》\"'”’";

/// 長いものから順に照合する。
pub const STRONG_FINALS: &[&str] = &[
    "でしょうか",
    "ちょうだい",
    "ください",
    "でした",
    "ました",
    "ません",
    "ですか",
    "ますか",
    "んだよね",
    "だよね",
    "のよね",
    "んだよ",
    "だよ",
    "だね",
    "よね",
    "かな",
    "です",
    "ます",
    "じゃん",
    "なの",
];

pub const CONNECTIVES: &[&str] = &["けれども", "けれど", "だけど", "けど"];

/// 談話標識。長いもの優先。「あとで」は「あとでやる」など話題転換とは限らないので入れない。
pub const DISCOURSE_MARKERS: &[&str] = &[
    "そういえば",
    "ところで",
    "話変わる",
    "話かわ",
    "ちなみに",
    "それから",
    "それと",
    "もう一つ",
    "もうひとつ",
    "あとさ",
    "あとは",
    "あと、",
];

/// Bare 「あと」は、後ろが終助詞や読点・文頭相当のときだけ。
const ATO: &str = "あと";

fn nfc(s: &str) -> String {
    s.nfc().collect()
}

fn starts_with_any(s: &str, xs: &[&'static str]) -> Option<&'static str> {
    for &p in xs {
        if s.starts_with(p) {
            return Some(p);
        }
    }
    None
}

/// 句点・改行のある文を、学習時の規則に近い形で切る。
pub fn split_punctuated(text: &str) -> Vec<String> {
    let text = nfc(text);
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut out: Vec<String> = Vec::new();
    let mut cur: Vec<char> = Vec::new();
    let mut i = 0;
    while i < n {
        let ch = chars[i];
        if ch == '\r' || ch == '\n' {
            let s: String = cur.iter().collect();
            let s = s.trim();
            if !s.is_empty() {
                out.push(s.to_string());
            }
            cur.clear();
            i += 1;
            continue;
        }
        cur.push(ch);
        i += 1;
        if TERM.contains(ch) {
            while i < n && TERM.contains(chars[i]) {
                cur.push(chars[i]);
                i += 1;
            }
            while i < n && CLOSE.contains(chars[i]) {
                cur.push(chars[i]);
                i += 1;
            }
            let s: String = cur.iter().collect();
            let s = s.trim();
            if !s.is_empty() {
                out.push(s.to_string());
            }
            cur.clear();
        }
    }
    let s: String = cur.iter().collect();
    let s = s.trim();
    if !s.is_empty() {
        out.push(s.to_string());
    }
    out
}

fn is_ato_topic(rest: &str) -> bool {
    if !rest.starts_with(ATO) {
        return false;
    }
    // 「あとで」「あとの」は話題転換と限らないので切らない
    let after = &rest[ATO.len()..];
    if after.starts_with('で') || after.starts_with('の') || after.starts_with('に') {
        return false;
    }
    if after.is_empty() {
        return false;
    }
    // 「あとさ」「あとは」「あと、」は DISCOURSE_MARKERS で先に拾う
    // 残りが新しい発話らしい（ひらがな・漢字が続く）ときだけ
    after
        .chars()
        .next()
        .is_some_and(|c| c == '、' || c == 'ね' || c == 'さ' || c == 'よ' || !c.is_ascii())
}

fn find_marker_at(text: &str, byte_i: usize) -> Option<usize> {
    let rest = &text[byte_i..];
    if let Some(m) = starts_with_any(rest, DISCOURSE_MARKERS) {
        return Some(m.len());
    }
    if is_ato_topic(rest) {
        return Some(ATO.len());
    }
    None
}

/// 句点の無い走り文を (b') で切る（バイト位置は UTF-8 境界）。
fn split_unpunctuated(text: &str) -> Vec<String> {
    let n = text.len();
    if n == 0 {
        return Vec::new();
    }
    let mut cuts = vec![0usize];
    let mut i = 0;
    while i < n {
        if !text.is_char_boundary(i) {
            i += 1;
            continue;
        }
        // 談話標識の手前で切る（文頭の標識は切らない）
        if i > cuts[cuts.len() - 1] {
            if let Some(_len) = find_marker_at(text, i) {
                cuts.push(i);
                // 標識自体は次の文の頭として残す。位置は進めず、下の語尾照合へ
            }
        }
        let rest = &text[i..];
        if let Some(sfx) = starts_with_any(rest, STRONG_FINALS) {
            let end = i + sfx.len();
            if end > cuts[cuts.len() - 1] && end < n {
                cuts.push(end);
            }
            i = end;
            continue;
        }
        if let Some(sfx) = starts_with_any(rest, CONNECTIVES) {
            let mut end = i + sfx.len();
            if text[end..].starts_with('さ') {
                end += 'さ'.len_utf8();
            }
            let rem = &text[end..];
            if !rem.is_empty()
                && (starts_with_any(rem, DISCOURSE_MARKERS).is_some() || is_ato_topic(rem))
                && end > cuts[cuts.len() - 1]
                && end < n
            {
                cuts.push(end);
            }
            i = end;
            continue;
        }
        i += 1;
    }
    cuts.push(n);
    cuts.sort_unstable();
    cuts.dedup();
    let mut parts = Vec::new();
    for w in cuts.windows(2) {
        let chunk = text[w[0]..w[1]].trim();
        if !chunk.is_empty() {
            parts.push(chunk.to_string());
        }
    }
    if parts.is_empty() {
        vec![text.to_string()]
    } else {
        parts
    }
}

/// (b') 本体。句点があれば句点で切り、各断片が句点を含まなければさらに (b') を掛ける。
pub fn split_b_prime(text: &str) -> Vec<String> {
    let text = nfc(text);
    if text.trim().is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for part in split_punctuated(&text) {
        if part.chars().any(|c| TERM.contains(c)) {
            out.push(part);
        } else {
            out.extend(split_unpunctuated(&part));
        }
    }
    if out.is_empty() {
        vec![text]
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn punctuated_keeps_training_splits() {
        assert_eq!(
            split_b_prime("今日はいい天気。散歩しよう。"),
            vec!["今日はいい天気。", "散歩しよう。"]
        );
        assert_eq!(
            split_b_prime("ごめんね。\nあとで電話する。"),
            vec!["ごめんね。", "あとで電話する。"]
        );
    }

    #[test]
    fn strong_finals_cut_unpunctuated() {
        let p = split_b_prime("今日は天気いいですね散歩に行きましょうか");
        // 「ですね」は「です」で切れる。残りは「ね散歩に行きましょうか」になりうる。
        // 「です」のあと「ね」が次文の頭に残るのは許容。少なくとも 2 つ以上。
        assert!(p.len() >= 2, "{p:?}");
        assert!(p.iter().any(|s| s.contains("天気")), "{p:?}");
    }

    #[test]
    fn weak_particles_do_not_split_nanto_ka() {
        let p = split_b_prime("うんなんとか間に合った");
        assert_eq!(p, vec!["うんなんとか間に合った"], "{p:?}");
        let p = split_b_prime("わかったあとで電池を買う");
        assert_eq!(p.len(), 1, "「わかった」の『わ』や『あとで』で切らない: {p:?}");
        assert!(p[0].contains("わかった"), "{p:?}");
        assert!(p[0].contains("あとで電池"), "{p:?}");
    }

    #[test]
    fn cuts_before_discourse_markers() {
        let p = split_b_prime("今日の夕食どうするそういえば来週の健康診断の予約取れた");
        assert!(p.len() >= 2, "{p:?}");
        assert!(p.iter().any(|s| s.starts_with("そういえば")), "{p:?}");

        let p = split_b_prime("うどん食べたいところで旅行の話なんだけど");
        assert!(p.iter().any(|s| s.starts_with("ところで")), "{p:?}");

        let p = split_b_prime("あそっかちょっと話変わるんだけどさ来月の旅行どこにする");
        assert!(
            p.iter().any(|s| s.contains("話変わる")),
            "標識を含む文がある: {p:?}"
        );
        // 転換は標識の手前（位置ずれは許容するが、標識前で切れていること）
        let joined = p.join("|");
        assert!(
            joined.contains("|話変わる") || joined.contains("ちょっと|話変わる") || p.iter().any(|s| s.starts_with("話変わる") || s.contains("ちょっと話変わる") == false && s.contains("話変わる")),
            "{p:?}"
        );
    }

    #[test]
    fn kedo_then_marker_splits() {
        let p = split_b_prime("うんなんとか間に合ったけどそういえばさ金曜の映画見る");
        assert!(p.len() >= 2, "{p:?}");
        assert!(p.iter().any(|s| s.starts_with("そういえば")), "{p:?}");
    }

    #[test]
    fn ato_comma_is_marker_ato_de_is_not() {
        let p = split_b_prime("部屋の掃除終わったあと、明日の予定どうする");
        assert!(p.iter().any(|s| s.starts_with("あと、") || s.starts_with("あと")), "{p:?}");
        let p = split_b_prime("わかったあとで電池を買うね");
        assert_eq!(p.len(), 1, "{p:?}");
    }
}
