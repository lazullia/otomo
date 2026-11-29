//! r58: 思い出す仕組み（`--memory-recall`、既定オフ）。r60 でひらがな・カタカナと、どこにでも出る語の扱いを直した。
//!
//! 聞き取った文の語で、残っている要約（日次・週・月。7 日より前の日次も）を探し、当たったものだけを入れる。
//! LLM・外の検索・SQLite は使わない。語は隣り合う 2 字の組:
//! - 漢字・英数字が続く所の組（例: 「蕎麦屋」→「蕎麦」「麦屋」）は `STRONG` 点
//! - かな（カタカナはひらがなにそろえる。「ソバ」＝「そば」）が続く所の組は `KANA` 点。よく出る組（`KANA_STOP`）は数えない
//! - 漢字とかなをまたぐ組（「屋に」）は作らない。よく出る漢字の組（`STOP`）も数えない
//! - r67: 前後が漢字でない 1 字の漢字のうち、人・動物・体の言葉（`SOLO`。「姉」「猫」「歯」）は 1 字で `STRONG` 点
//! - r67: 2 字以上のカタカナの言葉は、組とは別に言葉ごと `STRONG` 点（「ミケ」「カナダ」）。言葉どうしでだけ重なる
//!   （「ソバ」は「おそば」の組とは今まで通り `KANA` 点）
//! - 探す相手が `DF_MIN_POOL` 件以上あるとき、半分より多くの要約に出る組は 0 点（どの話にも出る語）
//!
//! 点の合計が `MIN_SCORE` 以上のものを、点の多い順・新しい順に `MAX_HITS` 件まで。2 字のひらがなの語だけ（「そば」）では
//! 当たらない（「おそば」「そばや」なら当たる）。照合の語・当たった文は記録に出さない（字数・件数だけ）。

use super::*;

/// 1 回に入れる当たりの数の上限
pub const MAX_HITS: usize = 2;
/// 漢字・英数字の組の点
pub const STRONG: u32 = 2;
/// かなの組の点
pub const KANA: u32 = 1;
/// 当たりとみなす点の下限（漢字の組 1 つ、またはかなの組 2 つ）
pub const MIN_SCORE: u32 = 2;
/// どこにでも出る組を 0 点にするのは、探す相手がこの件数以上のときだけ
pub const DF_MIN_POOL: usize = 4;

/// 数えない漢字の組（日付・時の言葉、どの話にも出る言葉）
pub const STOP: &[&str] = &[
    "今日", "昨日", "明日", "今週", "先週", "来週", "今月", "先月", "来月", "今年", "去年", "来年",
    "毎日", "時間", "今度", "前回", "最近", "自分", "一緒", "本当", "大丈", "丈夫", "全然", "何か",
    "一番", "一日", "午前", "午後", "今朝", "今夜", "週末", "思い", "覚え", "記憶", "天気",
];

/// 数えないかなの組（助詞・語尾・指示の言葉など。ひらがなにそろえたあとの形）
pub const KANA_STOP: &[&str] = &[
    "して", "した", "しい", "しま", "ます", "まし", "ませ", "せん", "です", "でし", "だよ", "だっ",
    "だけ", "った", "って", "てる", "てい", "いる", "いた", "ある", "あっ", "ない", "なか", "なっ",
    "なる", "なに", "から", "まで", "より", "けど", "けれ", "れど", "ので", "のは", "のが", "のを",
    "のに", "のも", "には", "では", "とは", "とか", "など", "よね", "よう", "そう", "こと", "もの",
    "この", "その", "あの", "どう", "これ", "それ", "あれ", "ここ", "そこ", "たい", "たら", "たり",
    "れる", "られ", "させ", "かな", "かも", "でも", "しか", "ちゃ", "じゃ", "いい", "うん", "ねえ",
    "まあ", "ちょ", "ょっ", "っと", "すご", "ごい", "とて", "ても", "くて", "くな", "かっ", "がと",
    "あり", "りが", "とう", "ござ", "ざい", "いま",
    // r67: 本物の要約の語尾（「〜んだって」「〜てみた」「〜なきゃ」など）が 1 点ずつ積み上がって外れが入っていた
    "んだ", "んで", "んが", "れて", "てた", "たよ", "ゃっ", "ゅっ", "きた", "でき", "うか", "いね",
    "てみ", "みた", "きゃ", "いや",
];

/// r67: 前後が漢字でないときだけ 1 字で数える漢字（人・動物・体の言葉。「姉と」「猫の」「歯が」）
pub const SOLO: &[char] = &[
    '姉', '兄', '弟', '妹', '母', '父', '祖', '夫', '妻', '娘', '孫', '猫', '犬', '歯', '喉', '腰', '肩', '膝',
];

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Strong,
    Kana,
    Other,
}

fn class(c: char) -> Class {
    match c {
        '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' | '々' | '〆' | 'a'..='z' | '0'..='9' => {
            Class::Strong
        }
        '\u{3041}'..='\u{3096}' | 'ー' => Class::Kana,
        _ => Class::Other,
    }
}

/// 1 字をそろえる（全角の英数字→半角・小文字、カタカナ→ひらがな）
fn fold(c: char) -> char {
    let c = match c {
        'Ａ'..='Ｚ' | 'ａ'..='ｚ' | '０'..='９' => {
            char::from_u32(c as u32 - 0xFEE0).unwrap_or(c)
        }
        '\u{30A1}'..='\u{30F6}' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
        _ => c,
    };
    c.to_ascii_lowercase()
}

/// 文の語（2 字の組）と、その点
pub fn terms(s: &str) -> BTreeMap<String, u32> {
    let norm: Vec<(char, Class)> = s
        .chars()
        .flat_map(|c| c.to_lowercase())
        .map(fold)
        .map(|c| (c, class(c)))
        .collect();
    let mut out = BTreeMap::new();
    for w in norm.windows(2) {
        let ((a, ca), (b, cb)) = (w[0], w[1]);
        if ca != cb || ca == Class::Other || (a == 'ー' && b == 'ー') {
            continue;
        }
        let t: String = [a, b].iter().collect();
        let (stop, pts) = match ca {
            Class::Strong => (STOP, STRONG),
            _ => (KANA_STOP, KANA),
        };
        if !stop.contains(&t.as_str()) {
            out.insert(t, pts);
        }
    }
    for (i, &(c, _)) in norm.iter().enumerate() {
        let strong = |j: Option<usize>| j.and_then(|j| norm.get(j)).is_some_and(|x| x.1 == Class::Strong);
        if SOLO.contains(&c) && !strong(i.checked_sub(1)) && !strong(Some(i + 1)) {
            out.insert(c.to_string(), STRONG);
        }
    }
    for w in katakana_words(s) {
        out.insert(format!("[{w}]"), STRONG);
    }
    out
}

/// r67: 2 字以上のカタカナの言葉（長音「ー」を含む。ひらがなにそろえた形）
fn katakana_words(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut run = String::new();
    for c in s.chars().chain(std::iter::once(' ')) {
        if ('\u{30A1}'..='\u{30F6}').contains(&c) || (c == 'ー' && !run.is_empty()) {
            run.push(fold(c));
        } else {
            if run.chars().count() >= 2 {
                words.push(run.clone());
            }
            run.clear();
        }
    }
    words
}

/// 探す相手の 1 つ（要約 1 つ）
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// 塊に書く日付の言葉（「3日前」「10月6日からの週」「10月」）
    pub label: String,
    pub text: String,
    /// 含む一番新しい日（日の番号。新しい順に並べるため）
    pub day: i64,
    terms: BTreeSet<String>,
}

impl Candidate {
    pub fn new(label: String, text: String, day: i64) -> Self {
        let terms = terms(&text).into_keys().collect();
        Self {
            label,
            text,
            day,
            terms,
        }
    }
}

/// 照合の結果（確かめ用の `companion memory recall-check` にも使う。語そのものは持たない）
#[derive(Debug, Clone, PartialEq)]
pub struct Scored<'a> {
    pub cand: &'a Candidate,
    pub score: u32,
    /// 重なった組の数（0 点にしたものも含む）
    pub matched: usize,
    /// どこにでも出るので 0 点にした組の数
    pub common: usize,
}

/// どこにでも出る組（探す相手が `DF_MIN_POOL` 件以上のときだけ。半分より多くに出るもの）
fn common_terms(pool: &[Candidate]) -> BTreeSet<&str> {
    if pool.len() < DF_MIN_POOL {
        return BTreeSet::new();
    }
    let mut df: BTreeMap<&str, usize> = BTreeMap::new();
    for c in pool {
        for t in &c.terms {
            *df.entry(t.as_str()).or_default() += 1;
        }
    }
    df.into_iter()
        .filter(|(_, n)| n * 2 > pool.len())
        .map(|(t, _)| t)
        .collect()
}

/// すべての相手の点（点の多い順・新しい順）。重なりの無いものは入れない
pub fn score_all<'a>(query: &BTreeMap<String, u32>, pool: &'a [Candidate]) -> Vec<Scored<'a>> {
    let common = common_terms(pool);
    let mut v: Vec<Scored> = pool
        .iter()
        .filter_map(|c| {
            let hit: Vec<(&String, &u32)> =
                query.iter().filter(|(t, _)| c.terms.contains(*t)).collect();
            if hit.is_empty() {
                return None;
            }
            let n_common = hit
                .iter()
                .filter(|(t, _)| common.contains(t.as_str()))
                .count();
            let score = hit
                .iter()
                .filter(|(t, _)| !common.contains(t.as_str()))
                .map(|(_, p)| **p)
                .sum();
            Some(Scored {
                cand: c,
                score,
                matched: hit.len(),
                common: n_common,
            })
        })
        .collect();
    v.sort_by(|a, b| b.score.cmp(&a.score).then(b.cand.day.cmp(&a.cand.day)));
    v
}

/// 当たり（`MIN_SCORE` 以上を、多い順・新しい順に `max` 件まで）
pub fn pick<'a>(
    query: &BTreeMap<String, u32>,
    pool: &'a [Candidate],
    max: usize,
) -> Vec<&'a Candidate> {
    score_all(query, pool)
        .into_iter()
        .filter(|s| s.score >= MIN_SCORE)
        .take(max)
        .map(|s| s.cand)
        .collect()
}

/// 探す相手を置き場から読む（今日より前の日次（日数の制限なし）・週・月）。壊れたものは知らせて飛ばす
pub fn load_pool(store: &Store, today: &str, warn: &mut Vec<String>) -> Vec<Candidate> {
    let Some(t) = day_number(today) else {
        return Vec::new();
    };
    let mut pool = Vec::new();
    for d in store.dates_in("summary", "json") {
        let Some(n) = day_number(&d).filter(|n| *n < t) else {
            continue;
        };
        match store.read_summary(&d) {
            Ok(Some(s)) => pool.push(Candidate::new(
                ago_label(t - n),
                rebase_summary(&s.text, Some((n, t))),
                n,
            )),
            Ok(None) => {}
            Err(e) => warn.push(e),
        }
    }
    for id in store.week_ids() {
        let Some((label, day)) = week_label(&id, t).filter(|(_, d)| *d < t) else {
            continue;
        };
        match store.read_week(&id) {
            Ok(Some(text)) => pool.push(Candidate::new(label, text, day)),
            Ok(None) => {}
            Err(e) => warn.push(e),
        }
    }
    // r69: 週を残した月は、その週のほうが細かいので探す相手にしない（同じ話が 2 度入らないように）
    let weeks = store.week_ids();
    for id in store.month_ids() {
        if weeks.iter().any(|w| week_month(w).as_deref() == Some(id.as_str())) {
            continue;
        }
        let Some((label, day)) = month_label(&id, t) else {
            continue;
        };
        match store.read_month(&id) {
            Ok(Some(text)) => pool.push(Candidate::new(label, text, day)),
            Ok(None) => {}
            Err(e) => warn.push(e),
        }
    }
    pool
}

/// 週の日付の言葉（「10月6日からの週」。年が違えば年も）
pub fn week_label(id: &str, today: i64) -> Option<(String, i64)> {
    let mon = week_monday(id)?;
    let (y, m, d) = ymd_of_day(mon);
    let (ty, _, _) = ymd_of_day(today);
    let year = if y != ty {
        format!("{y}年")
    } else {
        String::new()
    };
    Some((format!("{year}{m}月{d}日からの週"), mon + 6))
}

/// 月の日付の言葉（「10月」。年が違えば年も）
pub fn month_label(id: &str, today: i64) -> Option<(String, i64)> {
    let (y, m) = parse_month(id)?;
    let (ty, _, _) = ymd_of_day(today);
    let next = if m == 12 {
        format!("{}-01-01", y + 1)
    } else {
        format!("{y}-{:02}-01", m + 1)
    };
    let last = day_number(&next)? - 1;
    let year = if y != ty {
        format!("{y}年")
    } else {
        String::new()
    };
    Some((format!("{year}{m}月"), last))
}

/// 当たりを枠に入れる（`compose_pieces` と同じ形。数え上げの文は付けない）
pub fn compose_hits(hits: &[&Candidate], max: usize) -> Option<String> {
    let view: Vec<(&str, &str)> = hits
        .iter()
        .map(|c| (c.label.as_str(), c.text.as_str()))
        .collect();
    compose_pieces(&view, "", None, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(d: &str) -> i64 {
        day_number(d).unwrap()
    }

    #[test]
    fn terms_points_and_folding() {
        let t = terms("今日は蕎麦屋でラーメンを食べたよ。ＧＰＵも");
        for (w, p) in [
            ("蕎麦", STRONG),
            ("麦屋", STRONG),
            ("らー", KANA),
            ("ーめ", KANA),
            ("めん", KANA),
            ("gp", STRONG),
            ("pu", STRONG),
        ] {
            assert_eq!(t.get(w), Some(&p), "{w} {t:?}");
        }
        assert!(!t.contains_key("今日"), "STOP は数えない");
        assert!(
            !t.contains_key("屋で") && !t.contains_key("は蕎"),
            "漢字とかなをまたがない"
        );
        assert!(!t.contains_key("たよ") || t.get("たよ") == Some(&KANA));
        let k = terms("おそばをたべてから");
        assert!(k.contains_key("おそ") && k.contains_key("そば"));
        assert!(!k.contains_key("から"), "KANA_STOP");
        let pairs = |t: BTreeMap<String, u32>| -> BTreeMap<String, u32> {
            t.into_iter().filter(|(k, _)| !k.starts_with('[')).collect()
        };
        assert_eq!(pairs(terms("ソバ")), terms("そば"), "カタカナの組はひらがなにそろえる");
        assert!(terms("食").is_empty() && terms("ーー").is_empty());
    }

    #[test]
    fn r67_solo_kanji_katakana_words_and_endings() {
        let t = terms("姉と猫の歯医者。");
        assert_eq!((t.get("姉"), t.get("猫")), (Some(&STRONG), Some(&STRONG)));
        assert!(!t.contains_key("歯"), "前後が漢字なら 1 字では数えない（歯医者）");
        assert!(!terms("食べた").contains_key("食"), "SOLO にない 1 字は数えない");
        let k = terms("ミケとカナダのラーメン");
        for w in ["[みけ]", "[かなだ]", "[らーめん]"] {
            assert_eq!(k.get(w), Some(&STRONG), "{w} {k:?}");
        }
        assert!(katakana_words("ーア").is_empty(), "1 字・長音で始まる所は言葉にしない");
        for e in ["んだ", "てみ", "みた", "きゃ", "れて"] {
            assert!(KANA_STOP.contains(&e));
        }
        assert!(terms("悪いんだって").keys().all(|k| k != "んだ"));
        assert!(!terms("いい天気").contains_key("天気"), "天気 は STOP");

        let mk = |l: &str, t: &str| Candidate::new(l.into(), t.into(), 0);
        let pool = vec![
            mk("a", "姉と箱根の温泉に行く約束をしたんだって。"),
            mk("b", "猫のミケが朝からご飯を食べないんだって。"),
            mk("c", "おそばを食べたんだって。"),
            mk("d", "英会話の先生がカナダの人なんだって。"),
        ];
        let first = |q: &str| pick(&terms(q), &pool, MAX_HITS).first().map(|c| c.label.clone());
        assert_eq!(first("姉からラインが来た。").as_deref(), Some("a"));
        assert_eq!(first("ミケの調子はどう？").as_deref(), Some("b"));
        assert_eq!(first("カナダに行ってみたいな。").as_deref(), Some("d"));
        assert_eq!(first("ソバ屋"), None, "カタカナの言葉はひらがなの組とは重ならない");
        assert_eq!(first("のどの調子が悪いんだ。"), None, "語尾の組だけでは当たらない");
    }

    #[test]
    fn pick_orders_by_score_then_newer_and_caps() {
        let pool = vec![
            Candidate::new("5日前".into(), "蕎麦屋に行った。".into(), day("2026-11-04")),
            Candidate::new(
                "20日前".into(),
                "蕎麦屋で天丼を食べた。".into(),
                day("2026-10-20"),
            ),
            Candidate::new("3日前".into(), "蕎麦屋の話。".into(), day("2026-11-06")),
        ];
        let q = terms("蕎麦屋の天丼");
        let hits = pick(&q, &pool, MAX_HITS);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].label, "20日前", "点が多いほうが先");
        assert_eq!(hits[1].label, "3日前", "同じ点なら新しいほう");
        assert!(pick(&terms("やあ、元気？"), &pool, MAX_HITS).is_empty());
        assert!(pick(&terms("今日の時間"), &pool, MAX_HITS).is_empty());
    }

    #[test]
    fn kana_needs_two_pairs() {
        let pool = vec![Candidate::new(
            "昨日".into(),
            "おそばを食べた。".into(),
            day("2026-11-08"),
        )];
        assert!(
            pick(&terms("そば"), &pool, MAX_HITS).is_empty(),
            "かなの組 1 つ（1 点）では当たらない"
        );
        assert_eq!(
            pick(&terms("おそばがいい"), &pool, MAX_HITS).len(),
            1,
            "おそ・そば で 2 点"
        );
        assert_eq!(pick(&terms("ソバ屋"), &pool, MAX_HITS).len(), 0);
        let s = score_all(&terms("そば"), &pool);
        assert_eq!((s[0].score, s[0].matched, s[0].common), (KANA, 1, 0));
    }

    #[test]
    fn terms_in_most_summaries_score_zero() {
        let mk = |l: &str, t: &str| Candidate::new(l.into(), t.into(), 0);
        let pool = vec![
            mk("a", "仕事で会議があった。"),
            mk("b", "仕事のあと散歩した。"),
            mk("c", "仕事が忙しかった。"),
            mk("d", "映画を見た。"),
        ];
        let q = terms("仕事の会議");
        let s = score_all(&q, &pool);
        assert_eq!(s[0].cand.label, "a");
        assert_eq!(
            (s[0].score, s[0].common),
            (STRONG, 1),
            "仕事 は 4 件中 3 件に出るので 0 点、会議 だけ"
        );
        assert_eq!(
            pick(&q, &pool, MAX_HITS).len(),
            1,
            "仕事 だけの b・c は当たらない"
        );
        assert_eq!(
            pick(&q, &pool[..3], 3).len(),
            3,
            "相手が少ないときは 0 点にしない"
        );
    }

    #[test]
    fn labels_for_week_and_month() {
        let t = day("2026-11-09");
        let (l, d) = week_label("2026-W44", t).unwrap();
        assert_eq!(l, "10月26日からの週");
        assert_eq!(d, day("2026-11-01"));
        assert_eq!(
            week_label("2025-W52", t).unwrap().0,
            "2025年12月22日からの週"
        );
        let (l, d) = month_label("2026-10", t).unwrap();
        assert_eq!((l.as_str(), d), ("10月", day("2026-10-31")));
        assert_eq!(
            month_label("2025-12", t).unwrap(),
            ("2025年12月".into(), day("2025-12-31"))
        );
        assert!(week_label("x", t).is_none() && month_label("2026-13", t).is_none());
    }

    #[test]
    fn compose_hits_stays_in_budget_and_frame() {
        let long = "蕎麦屋".repeat(60);
        let pool = vec![
            Candidate::new("20日前".into(), long.clone(), 1),
            Candidate::new("10月".into(), long, 0),
        ];
        let q = terms("蕎麦屋");
        let b = compose_hits(&pick(&q, &pool, MAX_HITS), MEMORY_CHARS).unwrap();
        assert!(b.starts_with(FRAME_HEAD) && b.ends_with(FRAME_TAIL));
        assert!(inner_chars(&b) <= MEMORY_CHARS, "{}", inner_chars(&b));
        assert!(b.contains("- 20日前: "));
        assert!(compose_hits(&[], MEMORY_CHARS).is_none());
    }
}
