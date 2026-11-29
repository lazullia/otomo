//! 入れる塊の組み立て（外のイベントの数え上げ・枠・字数）と、過去を指す語。

use super::*;

/// 外のイベントの `source` を記憶での呼び名に
pub fn ext_label(source: &str) -> &'static str {
    EXT_KINDS
        .iter()
        .find(|(s, _)| *s == source)
        .map(|(_, l)| *l)
        .unwrap_or(EXT_OTHER)
}

/// 種類ごとの回数を決まった順の 1 文に（LLM を使わない）。空なら None
pub fn ext_sentence(counts: &BTreeMap<String, u64>) -> Option<String> {
    let mut parts = Vec::new();
    for l in EXT_KINDS.iter().map(|(_, l)| *l).chain([EXT_OTHER]) {
        if let Some(n) = counts.get(l).filter(|n| **n > 0) {
            parts.push(format!("{l}{n}回"));
        }
    }
    (!parts.is_empty()).then(|| format!("知らせ: {}", parts.join("、")))
}

/// 中身を枠の中に置ける形にする（制御文字は空白、`[` `]` は全角）
pub fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '[' => '［',
            ']' => '］',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// 字数の上限で切る（文の区切り「。！？」があればそこまで）
pub fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let head: String = s.chars().take(max).collect();
    match head.rfind(['。', '！', '？']) {
        Some(i) if i > 0 => head[..i + '。'.len_utf8()].to_string(),
        _ => head,
    }
}

/// 差し込む塊（枠付き）。中身（枠の間）は `MEMORY_CHARS` 字以内。外の数え上げを先に確保し、要約を残りに切る
pub fn compose(label: &str, summary: &str, ext: Option<&str>) -> Option<String> {
    compose_max(label, summary, ext, MEMORY_CHARS)
}

/// `compose` の上限を変えられる形（`--memory-max-chars`。KV の実測用。段階 1 の既定は `MEMORY_CHARS`）
pub fn compose_max(label: &str, summary: &str, ext: Option<&str>, max: usize) -> Option<String> {
    let ext_line = ext.map(|e| format!("- {label}の{}\n", sanitize(e)));
    let used = ext_line.as_ref().map(|l| l.chars().count()).unwrap_or(0);
    let head = format!("- {label}: ");
    let room = max
        .saturating_sub(used)
        .saturating_sub(head.chars().count() + 1);
    let s = clip(&sanitize(summary), room);
    let mut inner = String::new();
    if !s.is_empty() && room > 0 {
        inner.push_str(&format!("{head}{s}\n"));
    }
    if let Some(l) = ext_line {
        inner.push_str(&clip(&l, max));
    }
    if inner.trim().is_empty() {
        return None;
    }
    Some(format!("{FRAME_HEAD}{inner}{FRAME_TAIL}"))
}

/// 日次を先に、余った字数へ週・月を入れる。1 件だけのときは `compose_max` と同じ文字列
pub fn compose_pieces(
    pieces: &[(&str, &str)],
    ext_label: &str,
    ext: Option<&str>,
    max: usize,
) -> Option<String> {
    if pieces.len() == 1 && pieces[0].0 == ext_label {
        return compose_max(pieces[0].0, pieces[0].1, ext, max);
    }
    let ext_line = ext
        .filter(|_| !ext_label.is_empty())
        .map(|e| format!("- {ext_label}の{}\n", sanitize(e)));
    let ext_cost = ext_line.as_ref().map(|l| l.chars().count()).unwrap_or(0);
    let mut lines = String::new();
    if ext_cost <= max {
        let mut left = max - ext_cost;
        for (label, text) in pieces {
            let head = format!("- {label}: ");
            let room = left.saturating_sub(head.chars().count() + 1);
            if room == 0 {
                break;
            }
            let s = clip(&sanitize(text), room);
            if s.is_empty() {
                continue;
            }
            let line = format!("{head}{s}\n");
            let n = line.chars().count();
            if n > left {
                break;
            }
            lines.push_str(&line);
            left -= n;
        }
    }
    let mut inner = lines;
    if let Some(l) = ext_line {
        inner.push_str(&clip(&l, max));
    }
    if inner.trim().is_empty() {
        return None;
    }
    Some(format!("{FRAME_HEAD}{inner}{FRAME_TAIL}"))
}

/// 枠の間の字数（記録用）
pub fn inner_chars(block: &str) -> usize {
    block
        .strip_prefix(FRAME_HEAD)
        .and_then(|b| b.strip_suffix(FRAME_TAIL))
        .map(|b| b.chars().count())
        .unwrap_or_else(|| block.chars().count())
}

/// 聞き取った文が過去を指すか
pub fn mentions_past(heard: &str) -> bool {
    PAST_WORDS.iter().any(|w| heard.contains(w))
}

/// r63: 要約の日から見た日の言葉（語, 要約の日からのずれ, 朝・夜）。長い語を先に見る（「一昨日」を「昨日」より先）
const DAY_WORDS: [(&str, i64, &str); 9] = [
    ("一昨日", -2, ""),
    ("明後日", 2, ""),
    ("昨日", -1, ""),
    ("本日", 0, ""),
    ("今日", 0, ""),
    ("明日", 1, ""),
    ("今朝", 0, "朝"),
    ("今夜", 0, "夜"),
    ("今晩", 0, "夜"),
];

/// 今日から `days` 日前（負なら先）の言い方
fn day_word(days: i64) -> String {
    match days {
        0 => "今日".into(),
        1 => "昨日".into(),
        2 => "おととい".into(),
        -1 => "明日".into(),
        -2 => "あさって".into(),
        n if n > 0 => format!("{n}日前"),
        n => format!("{}日後", -n),
    }
}

/// 要約の日から `k` 日ずれた日の言い方（`ago` は要約の日が今日から何日前か。None は「その日」の形）
fn rebased(k: i64, part: &str, ago: Option<i64>) -> String {
    match ago {
        Some(n) => {
            let target = n - k;
            match (target, part) {
                (0, "朝") => "今朝".into(),
                (0, "夜") => "今夜".into(),
                (t, "") => day_word(t),
                (t, p) => format!("{}の{p}", day_word(t)),
            }
        }
        None => {
            let base = match k {
                0 => "その日".to_string(),
                -1 => "前の日".into(),
                1 => "次の日".into(),
                k if k < 0 => format!("その{}日前", -k),
                k => format!("その{k}日後"),
            };
            if part.is_empty() {
                base
            } else {
                format!("{base}の{part}")
            }
        }
    }
}

/// r63: 要約の中の「今日」「明日」「昨日」「今朝」「今夜」など（要約した日から見た言葉）を、
/// 入れる日から見た言い方に直す（昨日の要約の「明日」→「今日」）。`ago` が None なら「その日」「次の日」の形（週・月に縮める入力）。
/// 保存した要約は書き換えない。読むたびに直す
pub fn rebase_day_words(text: &str, ago: Option<i64>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'outer: while let Some(c) = rest.chars().next() {
        for (w, k, part) in DAY_WORDS {
            if let Some(r) = rest.strip_prefix(w) {
                out.push_str(&rebased(k, part, ago));
                rest = r;
                continue 'outer;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// r66: 要約の日から見た週・月の言葉（語, ずれ, 週か）。長い語を先に見る
const PERIOD_WORDS: [(&str, i64, bool); 10] = [
    ("再来週", 2, true),
    ("先々週", -2, true),
    ("今週", 0, true),
    ("来週", 1, true),
    ("先週", -1, true),
    ("再来月", 2, false),
    ("先々月", -2, false),
    ("今月", 0, false),
    ("来月", 1, false),
    ("先月", -1, false),
];

/// 月曜はじまりの週の通し番号（1970-01-01 は木曜）
fn week_index(day: i64) -> i64 {
    (day + 3).div_euclid(7)
}

fn month_index(day: i64) -> i64 {
    let (y, m, _) = ymd_of_day(day);
    y * 12 + m as i64 - 1
}

/// 今から `off` 週（月）ずれた言い方（負は前）
fn period_word(off: i64, week: bool) -> String {
    let (now, next, prev, next2, prev2, unit) = if week {
        ("今週", "来週", "先週", "再来週", "先々週", "週間")
    } else {
        ("今月", "来月", "先月", "再来月", "先々月", "か月")
    };
    match off {
        0 => now.into(),
        1 => next.into(),
        -1 => prev.into(),
        2 => next2.into(),
        -2 => prev2.into(),
        n if n > 0 => format!("{n}{unit}後"),
        n => format!("{}{unit}前", -n),
    }
}

/// 要約の週（月）から `k` ずれた言い方の「その週」の形
fn period_neutral(k: i64, week: bool) -> String {
    let (base, unit) = if week { ("週", "週間") } else { ("月", "か月") };
    match k {
        0 => format!("その{base}"),
        1 => format!("次の{base}"),
        -1 => format!("前の{base}"),
        k if k > 0 => format!("その{k}{unit}後"),
        k => format!("その{}{unit}前", -k),
    }
}

/// r66: 「今週」「来週」「先週」「今月」「来月」「先月」など（要約した日から見た言葉）を、今日から見た言い方に直す。
/// `days` は (要約の日, 今日) の通し日。None なら「その週」「次の月」の形。曜日（「金曜」など）は日によらないので直さない
pub fn rebase_period_words(text: &str, days: Option<(i64, i64)>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'outer: while let Some(c) = rest.chars().next() {
        for (w, k, week) in PERIOD_WORDS {
            if let Some(r) = rest.strip_prefix(w) {
                out.push_str(&match days {
                    Some((d, t)) => {
                        let diff = if week {
                            week_index(d) - week_index(t)
                        } else {
                            month_index(d) - month_index(t)
                        };
                        period_word(k + diff, week)
                    }
                    None => period_neutral(k, week),
                });
                rest = r;
                continue 'outer;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// r66: 要約の文の日・週・月の言葉を、入れる日から見た言い方に（`rebase_day_words` と `rebase_period_words`）。
/// `days` は (要約の日, 今日) の通し日。None なら「その日」「その週」の形（週・月に縮める入力）
pub fn rebase_summary(text: &str, days: Option<(i64, i64)>) -> String {
    let t = rebase_day_words(text, days.map(|(d, t)| t - d));
    rebase_period_words(&t, days)
}

/// r68: 「2026-10-12」「2026-W41」のような日付・週の名前を含むか（週・月の要約が入力の行の続きを作ったしるし）
pub fn has_date_label(text: &str) -> bool {
    let c: Vec<char> = text.chars().collect();
    c.windows(5)
        .any(|w| w[..4].iter().all(|x| x.is_ascii_digit()) && matches!(w[4], '-' | '/'))
}

/// r68: 記憶に残す文から、中国語の字・言葉（`llm::is_foreign_char`・`llm::has_zh_word`）を含む文を落とす。返事の
/// `keep_japanese` と違い、「本屋でいい本找到了かな。」のようにかなのある文も落とす。戻り値は (残した文, 落とした文の数)
pub fn japanese_sentences(text: &str) -> (String, usize) {
    let mut out = String::new();
    let mut dropped = 0;
    let mut cur = String::new();
    let mut flush = |cur: &mut String| {
        if !cur.trim().is_empty() {
            let foreign =
                cur.chars().any(crate::llm::is_foreign_char) || crate::llm::has_zh_word(cur);
            if !foreign {
                out.push_str(cur);
            } else {
                dropped += 1;
            }
        }
        cur.clear();
    };
    for ch in text.chars() {
        cur.push(ch);
        if matches!(ch, '。' | '！' | '？' | '!' | '?') {
            flush(&mut cur);
        }
    }
    flush(&mut cur);
    (out, dropped)
}
