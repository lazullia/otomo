//! 伏せ字フィルタ（Gemini ワーカー PR-1、既定オフ）。
//! メール・鍵らしい文字列・カード番号/電話/郵便番号らしい数字の並び・パスワード等の後の値を
//! `［伏せ字］` に置き換える。外部クレートは使わない。
//!
//! 対象外・残るリスク:
//! - 複数語のパスフレーズ（例: `パスワードは correct horse battery`）は先頭の 1 語だけを伏せる
//! - 非 ASCII のメールローカル部・`user:pass@host` 形式の URL は対象外
//! - 13〜19 桁の数字列は Luhn チェックを行わずすべてカード番号扱い（安全側）
//! - 住所・人名・口座番号などは検出しない

pub const MASK: &str = "［伏せ字］";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redacted {
    pub text: String,
    pub count: usize,
}

const KEY_PREFIXES: &[&str] = &[
    "sk-",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "AIza",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xoxs-",
    "xapp-",
];

fn to_digit(c: char) -> Option<u8> {
    if c.is_ascii_digit() {
        Some(c as u8 - b'0')
    } else if ('０'..='９').contains(&c) {
        Some((c as u32 - '０' as u32) as u8)
    } else {
        None
    }
}

fn is_digit(c: char) -> bool {
    to_digit(c).is_some()
}

fn is_fullwidth_ascii_letter(c: char) -> bool {
    ('Ａ'..='Ｚ').contains(&c) || ('ａ'..='ｚ').contains(&c)
}

/// ASCII または全角の英数字か
fn is_alnum(c: char) -> bool {
    c.is_ascii_alphanumeric() || is_digit(c) || is_fullwidth_ascii_letter(c)
}

fn is_token_alnum(c: char) -> bool {
    c.is_ascii_alphanumeric() || is_digit(c)
}

/// メール判定用に全角英数と全角ピリオド `．` を半角 ASCII へ寄せる
/// （非 ASCII のローカル部や `user:pass@host` の URL は対象外）
fn normalize_email_char(c: char) -> char {
    if ('Ａ'..='Ｚ').contains(&c) {
        char::from((c as u32 - 'Ａ' as u32) as u8 + b'A')
    } else if ('ａ'..='ｚ').contains(&c) {
        char::from((c as u32 - 'ａ' as u32) as u8 + b'a')
    } else if ('０'..='９').contains(&c) {
        char::from((c as u32 - '０' as u32) as u8 + b'0')
    } else if c == '．' {
        '.'
    } else {
        c
    }
}

fn is_email_alnum(c: char) -> bool {
    normalize_email_char(c).is_ascii_alphanumeric()
}

fn is_email_alpha(c: char) -> bool {
    normalize_email_char(c).is_ascii_alphabetic()
}

fn is_email_dot(c: char) -> bool {
    normalize_email_char(c) == '.'
}

fn is_email_local(c: char) -> bool {
    let a = normalize_email_char(c);
    a.is_ascii_alphanumeric() || matches!(a, '.' | '_' | '%' | '+' | '-')
}

fn is_hyphen(c: char) -> bool {
    matches!(
        c,
        '-'
            | '\u{2010}' // ‐
            | '\u{2011}' // ‑
            | '\u{2012}' // ‒
            | '\u{2013}' // –
            | '\u{2014}' // —
            | '\u{2212}' // −
            | '－'
            | 'ー'
            | 'ｰ'
    )
}

fn is_digit_sep(c: char) -> bool {
    is_hyphen(c) || matches!(c, ' ' | '　' | '\t' | '.' | '/' | '(' | ')' | '（' | '）')
}

fn is_unquoted_stop(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '、' | '。' | '，' | '．' | ',' | '!' | '?' | '！' | '？' | '」' | '』' | '）' | ')'
        )
}

fn matching_close_quote(c: char) -> Option<char> {
    match c {
        '「' => Some('」'),
        '『' => Some('』'),
        '"' => Some('"'),
        '\'' => Some('\''),
        '\u{201C}' => Some('\u{201D}'), // “ ”
        '\u{2018}' => Some('\u{2019}'), // ‘ ’
        '（' => Some('）'),
        '(' => Some(')'),
        '【' => Some('】'),
        '[' => Some(']'),
        _ => None,
    }
}

fn is_bearer_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '~' | '+' | '/' | '=' | '-')
}

fn is_base64url_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_')
}

fn starts_ascii(chars: &[(usize, char)], i: usize, pat: &str, ignore_case: bool) -> bool {
    let n = pat.len();
    if i + n > chars.len() {
        return false;
    }
    pat.bytes().enumerate().all(|(k, b)| {
        let c = chars[i + k].1;
        if ignore_case {
            c.is_ascii() && (c as u8).eq_ignore_ascii_case(&b)
        } else {
            c == char::from(b)
        }
    })
}

fn starts_chars(chars: &[(usize, char)], i: usize, pat: &[char]) -> bool {
    i + pat.len() <= chars.len() && pat.iter().enumerate().all(|(k, &c)| chars[i + k].1 == c)
}

fn match_ascii_word(chars: &[(usize, char)], i: usize, word: &str) -> Option<usize> {
    if i > 0 && (is_alnum(chars[i - 1].1) || chars[i - 1].1 == '_') {
        return None;
    }
    if !starts_ascii(chars, i, word, true) {
        return None;
    }
    let end = i + word.len();
    if end < chars.len() && (is_alnum(chars[end].1) || chars[end].1 == '_') {
        return None;
    }
    Some(end)
}

/// 文字列中の `@`/`＠` を 1 度ずつ起点にして左右に広げ、メール候補の `(開始, 終了)` を線形時間で集める。
/// 非 ASCII のローカル部や `user:pass@host` の URL は対象外。
fn find_email_spans(chars: &[(usize, char)]) -> Vec<(usize, usize)> {
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut prev_end = 0usize;

    for (at, &(_, ch)) in chars.iter().enumerate() {
        if !matches!(ch, '@' | '＠') || at <= prev_end {
            continue;
        }
        let mut start = at;
        while start > prev_end && is_email_local(chars[start - 1].1) {
            start -= 1;
        }
        while start < at && is_email_dot(chars[start].1) {
            start += 1;
        }
        if start == at || is_email_dot(chars[at - 1].1) {
            continue;
        }

        let mut k = at + 1;
        let mut labels = 0usize;
        let mut last_start = k;
        let mut last_end = k;
        let mut bad_hyphen = false;
        loop {
            if k >= chars.len() || !is_email_alnum(chars[k].1) {
                break;
            }
            let l_start = k;
            while k < chars.len() && (is_email_alnum(chars[k].1) || chars[k].1 == '-') {
                k += 1;
            }
            if chars[k - 1].1 == '-' {
                bad_hyphen = true;
                break;
            }
            labels += 1;
            last_start = l_start;
            last_end = k;
            if k + 1 < chars.len() && is_email_dot(chars[k].1) && is_email_alnum(chars[k + 1].1) {
                k += 1;
            } else {
                break;
            }
        }
        if bad_hyphen || labels < 2 || last_end - last_start < 2 {
            continue;
        }
        if !chars[last_start..last_end]
            .iter()
            .all(|&(_, c)| is_email_alpha(c))
        {
            continue;
        }
        spans.push((start, last_end));
        prev_end = last_end;
    }
    spans
}

/// 鍵らしい文字列・`AKIA...`・`Bearer <token>`・JWT に一致したとき `(伏せる開始, 終了)` を返す。
fn try_key(chars: &[(usize, char)], i: usize) -> Option<(usize, usize)> {
    if i > 0 && is_alnum(chars[i - 1].1) {
        return None;
    }
    for &prefix in KEY_PREFIXES {
        if starts_ascii(chars, i, prefix, false) {
            let start = i + prefix.len();
            let mut j = start;
            while j < chars.len() && (is_token_alnum(chars[j].1) || matches!(chars[j].1, '_' | '-'))
            {
                j += 1;
            }
            if j - start >= 4 {
                return Some((i, j));
            }
        }
    }
    // AWS Access Key ID: `AKIA` + 12 文字以上の `[A-Z0-9]`
    if starts_ascii(chars, i, "AKIA", false) {
        let start = i + 4;
        let mut j = start;
        while j < chars.len() && (chars[j].1.is_ascii_uppercase() || chars[j].1.is_ascii_digit()) {
            j += 1;
        }
        if j - start >= 12 {
            return Some((i, j));
        }
    }
    // `Bearer ` / `bearer ` に続く 8 文字以上のトークン（`Bearer` 自体は残す）
    if (i == 0 || chars[i - 1].1 != '_') && starts_ascii(chars, i, "Bearer", true) {
        let mut j = i + 6;
        let space_start = j;
        while j < chars.len() && matches!(chars[j].1, ' ' | '\t') {
            j += 1;
        }
        if j > space_start {
            let tok_start = j;
            while j < chars.len() && is_bearer_token_char(chars[j].1) {
                j += 1;
            }
            if j - tok_start >= 8 {
                return Some((tok_start, j));
            }
        }
    }
    // JWT らしい形: `eyJ` + base64url、`.` がちょうど 2 個、全体 20 文字以上
    if starts_ascii(chars, i, "eyJ", false) {
        let mut j = i;
        while j < chars.len() && (is_base64url_char(chars[j].1) || chars[j].1 == '.') {
            j += 1;
        }
        while j > i && chars[j - 1].1 == '.' {
            j -= 1;
        }
        if j - i >= 20 {
            let mut dots = 0usize;
            let mut empty_seg = false;
            let mut seg_len = 0usize;
            for &(_, c) in &chars[i..j] {
                if c == '.' {
                    if seg_len == 0 {
                        empty_seg = true;
                        break;
                    }
                    dots += 1;
                    seg_len = 0;
                } else {
                    seg_len += 1;
                }
            }
            if !empty_seg && seg_len > 0 && dots == 2 {
                return Some((i, j));
            }
        }
    }
    None
}

/// キーワードに一致したとき `(キーワード直後, ASCII キーワードか)` を返す。
fn match_keyword(chars: &[(usize, char)], i: usize) -> Option<(usize, bool)> {
    for kw in ["password", "passcode", "pin"] {
        if let Some(end) = match_ascii_word(chars, i, kw) {
            return Some((end, true));
        }
    }
    // `暗証番号` は `暗証` より先に置く
    const JA_KEYWORDS: &[&[char]] = &[
        &['パ', 'ス', 'ワ', 'ー', 'ド'],
        &['パ', 'ス', 'コ', 'ー', 'ド'],
        &['ぱ', 'す', 'わ', 'ー', 'ど'],
        &['暗', '証', '番', '号'],
        &['暗', '証'],
        &['合', '言', '葉'],
    ];
    for kw in JA_KEYWORDS {
        if starts_chars(chars, i, kw) {
            return Some((i + kw.len(), false));
        }
    }
    None
}

/// キーワード直後（または間接形マーカー直後）の区切り・助詞・`is` を読み飛ばす。
/// 返り値は `(進んだ位置, 明示マーカー `: ： = ＝ is` を含んだか)`。
fn skip_kw_separators(chars: &[(usize, char)], mut j: usize) -> (usize, bool) {
    let mut saw_explicit = false;
    while j < chars.len() {
        let c = chars[j].1;
        if matches!(
            c,
            ' ' | '\t' | '　' | '\n' | '\r' | 'は' | 'が' | 'を' | 'も'
        ) {
            j += 1;
        } else if matches!(c, ':' | '：' | '=' | '＝') {
            saw_explicit = true;
            j += 1;
        } else if starts_chars(chars, j, &['っ', 'て']) {
            j += 2;
        } else if let Some(end) = match_ascii_word(chars, j, "is") {
            saw_explicit = true;
            j = end;
        } else {
            break;
        }
    }
    (j, saw_explicit)
}

/// 間接形の中で値マーカー (`は` `が` `って` `:` `：` `=` `＝` `is`) に一致したら `(直後, 明示マーカーか)` を返す。
fn match_indirect_marker(chars: &[(usize, char)], k: usize) -> Option<(usize, bool)> {
    let c = chars[k].1;
    if matches!(c, ':' | '：' | '=' | '＝') {
        Some((k + 1, true))
    } else if let Some(end) = match_ascii_word(chars, k, "is") {
        Some((end, true))
    } else if matches!(c, 'は' | 'が') {
        Some((k + 1, false))
    } else if starts_chars(chars, k, &['っ', 'て']) {
        Some((k + 2, false))
    } else {
        None
    }
}

/// キーワードに一致したとき `(キーワード直後, 伏せる値の開始・終了)` を返す。
/// 複数語のパスフレーズ（例: `パスワードは correct horse battery`）は先頭の 1 語だけを伏せる（残るリスク）。
fn try_keyword(chars: &[(usize, char)], i: usize) -> Option<(usize, Option<(usize, usize)>)> {
    let (kw_end, is_ascii) = match_keyword(chars, i)?;

    // 手順 2: 間接形（直後に `の` または空白後の `for` / `of`）
    let mut p = kw_end;
    while p < chars.len() && matches!(chars[p].1, ' ' | '\t' | '　') {
        p += 1;
    }
    if p >= chars.len() {
        return Some((kw_end, None));
    }

    let (after_marker, saw_explicit_indirect) = if chars[p].1 == 'の' {
        let mut k = p + 1;
        let limit = (k + 20).min(chars.len());
        let mut found = None;
        while k < limit {
            if matches!(chars[k].1, '\n' | '\r' | '。' | '！' | '？' | '!' | '?') {
                break;
            }
            if let Some(m) = match_indirect_marker(chars, k) {
                found = Some(m);
                break;
            }
            k += 1;
        }
        match found {
            Some(m) => m,
            None => return Some((kw_end, None)),
        }
    } else if let Some(ind_end) =
        match_ascii_word(chars, p, "for").or_else(|| match_ascii_word(chars, p, "of"))
    {
        let mut k = ind_end;
        let mut words = 0usize;
        let mut found = None;
        while k < chars.len() {
            while k < chars.len() && matches!(chars[k].1, ' ' | '\t' | '　') {
                k += 1;
            }
            if k >= chars.len()
                || matches!(chars[k].1, '\n' | '\r' | '。' | '！' | '？' | '!' | '?')
            {
                break;
            }
            if let Some(m) = match_indirect_marker(chars, k) {
                found = Some(m);
                break;
            }
            if words >= 4 {
                break;
            }
            let w_start = k;
            while k < chars.len()
                && !matches!(
                    chars[k].1,
                    ' ' | '\t'
                        | '　'
                        | '\n'
                        | '\r'
                        | ':'
                        | '：'
                        | '='
                        | '＝'
                        | '。'
                        | '！'
                        | '？'
                        | '!'
                        | '?'
                )
            {
                k += 1;
            }
            if k == w_start {
                break;
            }
            words += 1;
        }
        match found {
            Some(m) => m,
            None => return Some((kw_end, None)),
        }
    } else {
        (kw_end, false)
    };

    // 手順 1: 区切り・助詞・`is` を読み飛ばす
    let (j, saw_explicit_direct) = skip_kw_separators(chars, after_marker);
    let saw_explicit = saw_explicit_indirect || saw_explicit_direct;

    // 手順 5: ASCII キーワードは明示マーカー (`:` `：` `=` `＝` `is`) が必須
    if is_ascii && !saw_explicit {
        return Some((kw_end, None));
    }
    if j >= chars.len() {
        return Some((kw_end, None));
    }

    // 手順 3: 引用符・括弧で囲まれた値（同じ行内の閉じ記号まで中身を伏せ、括弧自体は残す）
    if let Some(close) = matching_close_quote(chars[j].1) {
        let inner_start = j + 1;
        let mut k = inner_start;
        let mut found_close = None;
        while k < chars.len() && !matches!(chars[k].1, '\n' | '\r') {
            if chars[k].1 == close {
                found_close = Some(k);
                break;
            }
            k += 1;
        }
        let inner_end = match found_close {
            Some(c_idx) => c_idx,
            None => {
                let mut e = inner_start;
                while e < chars.len() && !chars[e].1.is_whitespace() {
                    e += 1;
                }
                e
            }
        };
        if inner_end > inner_start
            && !chars[inner_start..inner_end]
                .iter()
                .all(|&(_, c)| c.is_whitespace())
        {
            return Some((kw_end, Some((inner_start, inner_end))));
        }
        return Some((kw_end, None));
    }

    // 手順 4: 括弧なしの値（ASCII または全角の英数字を 1 文字以上含むときだけ伏せる）
    let word_start = j;
    let mut word_end = j;
    while word_end < chars.len() && !is_unquoted_stop(chars[word_end].1) {
        word_end += 1;
    }
    if word_end > word_start
        && chars[word_start..word_end]
            .iter()
            .any(|&(_, c)| is_alnum(c))
    {
        Some((kw_end, Some((word_start, word_end))))
    } else {
        Some((kw_end, None))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DigitKind {
    None,
    CalendarDate,
    Postal,
    Phone,
    Card,
}

fn is_digit_ws(c: char) -> bool {
    matches!(c, ' ' | '　' | '\t')
}

/// 区切り並びが番号の内部区切りとして使えるか。
/// ` - ` / ` / ` / `. ` や ` (` のように空白と記号・開き括弧が混ざる並びは別トークン扱いとする。
fn is_internal_sep_run(chars: &[(usize, char)], start: usize, end: usize) -> bool {
    let mut has_ws = false;
    let mut has_joiner = false;
    for &(_, c) in &chars[start..end] {
        if is_digit_ws(c) {
            has_ws = true;
        } else if is_hyphen(c) || matches!(c, '/' | '.' | '(' | '（') {
            has_joiner = true;
        }
    }
    !(has_ws && has_joiner)
}

fn is_pure_ws_sep(chars: &[(usize, char)], start: usize, end: usize) -> bool {
    start < end && chars[start..end].iter().all(|&(_, c)| is_digit_ws(c))
}

fn sep_has_punct(chars: &[(usize, char)], start: usize, end: usize) -> bool {
    chars[start..end]
        .iter()
        .any(|&(_, c)| is_hyphen(c) || matches!(c, '.' | '/' | '．'))
}

fn parse_digits(slice: &[u8]) -> u32 {
    slice.iter().fold(0u32, |acc, &d| acc * 10 + u32::from(d))
}

/// 先頭 3 グループが `YYYY[-/.]MM[-/.]DD`（年 1900..=2199、月 1..=12、日 1..=31）の暦日付か。
fn starts_with_calendar_date(
    chars: &[(usize, char)],
    has_plus: bool,
    starts_with_paren: bool,
    digits: &[u8],
    groups: &[usize],
    sep_runs: &[(usize, usize)],
) -> bool {
    if has_plus || starts_with_paren || groups.len() < 3 || sep_runs.len() < 2 {
        return false;
    }
    if groups[0] != 4 || !(1..=2).contains(&groups[1]) || !(1..=2).contains(&groups[2]) {
        return false;
    }
    let (s0, e0) = sep_runs[0];
    let (s1, e1) = sep_runs[1];
    if e0 - s0 != 1 || e1 - s1 != 1 {
        return false;
    }
    let c0 = chars[s0].1;
    let c1 = chars[s1].1;
    let same_date_sep = (is_hyphen(c0) && is_hyphen(c1))
        || (c0 == '/' && c1 == '/')
        || (matches!(c0, '.' | '．') && matches!(c1, '.' | '．'));
    if !same_date_sep {
        return false;
    }
    let year = parse_digits(&digits[0..4]);
    let month = parse_digits(&digits[4..4 + groups[1]]);
    let day = parse_digits(&digits[4 + groups[1]..4 + groups[1] + groups[2]]);
    (1900..=2199).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day)
}

/// IPv4 アドレスや 4 部構成バージョン（`192.168.1.100`、`128.0.6613.119` 等）のように
/// `+` なしの 4 グループがすべて単一の `.` / `．` で区切られているか。
fn is_four_dotted_groups(
    chars: &[(usize, char)],
    has_plus: bool,
    groups: &[usize],
    sep_runs: &[(usize, usize)],
) -> bool {
    !has_plus
        && groups.len() == 4
        && sep_runs.len() == 3
        && sep_runs
            .iter()
            .all(|&(s, e)| e - s == 1 && matches!(chars[s].1, '.' | '．'))
}

fn classify_digit_run(
    chars: &[(usize, char)],
    has_plus: bool,
    starts_with_paren: bool,
    after_postal_mark: bool,
    digits: &[u8],
    groups: &[usize],
    sep_runs: &[(usize, usize)],
) -> DigitKind {
    if starts_with_calendar_date(chars, has_plus, starts_with_paren, digits, groups, sep_runs) {
        return DigitKind::CalendarDate;
    }
    let n = digits.len();
    let four_dotted = is_four_dotted_groups(chars, has_plus, groups, sep_runs);

    let phone = !four_dotted
        && ((has_plus && (8..=15).contains(&n))
            || ((10..=11).contains(&n) && (digits.first() == Some(&0) || groups.len() >= 3)));
    if phone {
        return DigitKind::Phone;
    }
    // 13〜19 桁は Luhn チェックなしでカード番号扱い（安全側）
    if (13..=19).contains(&n) {
        return DigitKind::Card;
    }
    let single_hyphen_sep = sep_runs.len() == 1
        && sep_runs[0].1 - sep_runs[0].0 == 1
        && is_hyphen(chars[sep_runs[0].0].1);
    let is_ddd_dddd = !has_plus && groups == [3, 4] && single_hyphen_sep;
    if is_ddd_dddd || (after_postal_mark && !has_plus && n == 7) {
        return DigitKind::Postal;
    }
    DigitKind::None
}

/// 極大の数字列（ハイフン類・空白・`.`・`/`・括弧の 1〜3 文字区切り、先頭 `(` / `+` / `(+` あり）を読み、
/// `(終了位置, 伏せるか)` を返す。
fn scan_digit_run(chars: &[(usize, char)], i: usize) -> Option<(usize, bool)> {
    let c0 = chars[i].1;
    let (starts_with_paren, has_plus, start_digits) = if matches!(c0, '(' | '（') {
        if i + 1 < chars.len() && matches!(chars[i + 1].1, '+' | '＋') {
            (true, true, i + 2)
        } else {
            (true, false, i + 1)
        }
    } else if matches!(c0, '+' | '＋') {
        if i + 1 < chars.len() && matches!(chars[i + 1].1, '(' | '（') {
            (false, true, i + 2)
        } else {
            (false, true, i + 1)
        }
    } else if is_digit(c0) {
        (false, false, i)
    } else {
        return None;
    };

    if start_digits >= chars.len() || !is_digit(chars[start_digits].1) {
        return None;
    }

    let after_postal_mark = (i >= 1 && chars[i - 1].1 == '〒')
        || (i >= 2 && chars[i - 2].1 == '〒' && matches!(chars[i - 1].1, ' ' | '　'));

    let mut j = start_digits;
    let mut digits: Vec<u8> = Vec::new();
    let mut groups: Vec<usize> = Vec::new();
    let mut group_ends: Vec<usize> = Vec::new();
    let mut group_digit_ends: Vec<usize> = Vec::new();
    let mut sep_runs: Vec<(usize, usize)> = Vec::new();

    loop {
        let g_start = digits.len();
        while j < chars.len() {
            if let Some(d) = to_digit(chars[j].1) {
                digits.push(d);
                j += 1;
            } else {
                break;
            }
        }
        groups.push(digits.len() - g_start);
        group_ends.push(j);
        group_digit_ends.push(digits.len());

        // 20 桁を超えたら以降の連結でカード・電話・郵便番号・日付にはならない
        if digits.len() > 19 {
            break;
        }

        let sep_start = j;
        let mut sep_len = 0usize;
        while j < chars.len() && sep_len < 3 && is_digit_sep(chars[j].1) {
            j += 1;
            sep_len += 1;
        }
        if sep_len == 0
            || j >= chars.len()
            || !is_digit(chars[j].1)
            || !is_internal_sep_run(chars, sep_start, j)
        {
            j = sep_start;
            break;
        }

        // 既にハイフン・`.`・`/` 区切りを含む列の後ろに純空白で別トークンを繋がない
        let next_is_pure_ws = is_pure_ws_sep(chars, sep_start, j);
        if next_is_pure_ws && sep_runs.iter().any(|&(s, e)| sep_has_punct(chars, s, e)) {
            j = sep_start;
            break;
        }

        // 純空白の直後に続くグループがハイフン・`.`・`/`・`(` で別列を組んでいるなら繋がない（`+` 付き国番号は除く）
        if next_is_pure_ws && !has_plus {
            let mut k = j;
            while k < chars.len() && is_digit(chars[k].1) {
                k += 1;
            }
            let peek_sep_start = k;
            let mut peek_len = 0usize;
            while k < chars.len() && peek_len < 3 && is_digit_sep(chars[k].1) {
                k += 1;
                peek_len += 1;
            }
            if peek_len >= 1
                && k < chars.len()
                && is_digit(chars[k].1)
                && is_internal_sep_run(chars, peek_sep_start, k)
                && chars[peek_sep_start..k]
                    .iter()
                    .any(|&(_, c)| is_hyphen(c) || matches!(c, '.' | '/' | '(' | '（'))
            {
                j = sep_start;
                break;
            }
        }

        // 既に電話・カード・郵便番号・暦日付として分類できるなら原則ここで止める。
        // ただし `090-1234` + `-5678`（電話の途中）や `+81-90-1234` + `-5678`（国際電話の途中）は続ける。
        let current_kind = classify_digit_run(
            chars,
            has_plus,
            starts_with_paren,
            after_postal_mark,
            &digits,
            &groups,
            &sep_runs,
        );
        let next_group_len = {
            let mut k = j;
            while k < chars.len() && is_digit(chars[k].1) {
                k += 1;
            }
            k - j
        };
        let keep_joining = match current_kind {
            DigitKind::None => true,
            DigitKind::CalendarDate | DigitKind::Card => false,
            DigitKind::Postal => {
                !after_postal_mark
                    && j - sep_start == 1
                    && is_hyphen(chars[sep_start].1)
                    && (10..=11).contains(&(digits.len() + next_group_len))
            }
            DigitKind::Phone => {
                if !has_plus || digits.len() + next_group_len > 15 {
                    false
                } else if !next_is_pure_ws {
                    true
                } else {
                    digits.len() < 10 && sep_runs.iter().all(|&(s, e)| is_pure_ws_sep(chars, s, e))
                }
            }
        };
        if !keep_joining {
            j = sep_start;
            break;
        }

        sep_runs.push((sep_start, j));
    }

    // 先頭の `(` / `（` は市外局番・国番号のような `(03)1234-...` / `(+81)90-...` のときだけ取り込む
    // （全体を括る `(090-1234-5678)` は外側の括弧を残すため、ここでは一致させず次の位置へ譲る）
    if starts_with_paren {
        let closes_first_group = sep_runs
            .first()
            .is_some_and(|&(s, _)| matches!(chars[s].1, ')' | '）'));
        if !closes_first_group {
            return None;
        }
    }

    let full_kind = classify_digit_run(
        chars,
        has_plus,
        starts_with_paren,
        after_postal_mark,
        &digits,
        &groups,
        &sep_runs,
    );
    match full_kind {
        DigitKind::Phone | DigitKind::Card | DigitKind::Postal => {
            return Some((j, true));
        }
        DigitKind::CalendarDate => {
            return Some((j, false));
        }
        DigitKind::None => {
            if is_four_dotted_groups(chars, has_plus, &groups, &sep_runs) {
                return Some((j, false));
            }
        }
    }

    // 全体が分類できないときは分類できる最長プレフィックスだけを伏せ（末尾区切りは含めない）、
    // どれも分類できなければ先頭グループだけ進めて後続の番号を見逃さないようにする。
    let min_k = if starts_with_paren { 2 } else { 1 };
    for k in (min_k..groups.len()).rev() {
        let sub_kind = classify_digit_run(
            chars,
            has_plus,
            starts_with_paren,
            after_postal_mark,
            &digits[..group_digit_ends[k - 1]],
            &groups[..k],
            &sep_runs[..k - 1],
        );
        if matches!(
            sub_kind,
            DigitKind::Phone | DigitKind::Card | DigitKind::Postal
        ) {
            return Some((group_ends[k - 1], true));
        }
    }

    Some((group_ends[0], false))
}

/// 伏せ字に当てはまる箇所を `［伏せ字］` に置き換え、置き換えた件数と一緒に返す。
/// 一致が無ければ元の文字列をバイト列までそのまま返す。
pub fn redact(s: &str) -> Redacted {
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let byte_at = |idx: usize| -> usize {
        if idx < chars.len() {
            chars[idx].0
        } else {
            s.len()
        }
    };

    let email_spans = find_email_spans(&chars);
    let mut email_idx = 0usize;

    let mut out = String::new();
    let mut last_byte = 0usize;
    let mut count = 0usize;
    let mut i = 0usize;
    let mut skip_digits_until = 0usize;

    while i < chars.len() {
        while email_idx < email_spans.len() && email_spans[email_idx].0 < i {
            email_idx += 1;
        }
        if email_idx < email_spans.len() && email_spans[email_idx].0 == i {
            let end = email_spans[email_idx].1;
            email_idx += 1;
            out.push_str(&s[last_byte..byte_at(i)]);
            out.push_str(MASK);
            count += 1;
            last_byte = byte_at(end);
            i = end;
            continue;
        }
        if let Some((ms, me)) = try_key(&chars, i) {
            out.push_str(&s[last_byte..byte_at(ms)]);
            out.push_str(MASK);
            count += 1;
            last_byte = byte_at(me);
            i = me;
            continue;
        }
        if let Some((kw_end, word)) = try_keyword(&chars, i) {
            if let Some((ws, we)) = word {
                let kw_b = byte_at(kw_end);
                let wb_s = byte_at(ws);
                let wb_e = byte_at(we);
                // キーワードと値の間にある秘密情報（メール・電話・鍵等）も漏らさないようキーワード直後の隙間だけを再帰的に伏せる
                let prefix = redact(&s[kw_b..wb_s]);
                let value_needs_mask = &s[wb_s..wb_e] != MASK;
                if prefix.count > 0 || value_needs_mask {
                    out.push_str(&s[last_byte..kw_b]);
                    out.push_str(&prefix.text);
                    count += prefix.count;
                    if value_needs_mask {
                        out.push_str(MASK);
                        count += 1;
                    } else {
                        out.push_str(&s[wb_s..wb_e]);
                    }
                } else {
                    out.push_str(&s[last_byte..wb_e]);
                }
                last_byte = wb_e;
                i = we;
            } else {
                i = kw_end;
            }
            continue;
        }
        if i < skip_digits_until {
            i += 1;
            continue;
        }
        if let Some((end, should_mask)) = scan_digit_run(&chars, i) {
            if should_mask {
                out.push_str(&s[last_byte..byte_at(i)]);
                out.push_str(MASK);
                count += 1;
                last_byte = byte_at(end);
                i = end;
                continue;
            }
            skip_digits_until = end;
        }
        i += 1;
    }

    if count == 0 {
        return Redacted {
            text: s.to_string(),
            count: 0,
        };
    }
    out.push_str(&s[last_byte..]);
    Redacted { text: out, count }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_emails() {
        let r = redact("連絡先は test.user+1@example.co.jp です");
        assert_eq!(r.text, format!("連絡先は {MASK} です"));
        assert_eq!(r.count, 1);

        let r = redact("宛先：user１２３＠example.com。");
        assert_eq!(r.text, format!("宛先：{MASK}。"));
        assert_eq!(r.count, 1);

        // 全角英数・全角ピリオドのメール（L1）
        for sample in [
            "ｔａｒｏ＠ｅｘａｍｐｌｅ．ｃｏｍ",
            "taro＠example．com",
            "taro@ｅｘａｍｐｌｅ.com",
        ] {
            let r = redact(sample);
            assert_eq!(r.text, MASK, "{sample}");
            assert_eq!(r.count, 1, "{sample}");
        }
    }

    #[test]
    fn email_scan_is_linear_on_repeated_dots() {
        let s = "a.".repeat(10_000);
        assert_eq!(s.len(), 20_000);
        let r = redact(&s);
        assert_eq!(r.text, s);
        assert_eq!(r.count, 0);
    }

    #[test]
    fn masks_phone_postal_and_card_numbers() {
        for sample in [
            "090-1234-5678",
            "09012345678",
            "03 1234 5678",
            "+81-90-1234-5678",
            "415-555-2671",
            "+1-415-555-2671",
            "+1.415.555.2671",
            "(03)1234-5678",
            "(+81)90-1234-5678",
            "+81(0)90-1234-5678",
            "03(1234)5678",
            "090ー1234ー5678",
            "090−1234−5678",
            "090–1234–5678",
            "090.1234.5678",
            "090/1234/5678",
            "090  1234  5678",
            "090\u{3000}1234\u{3000}5678",
            "１２３-４５６７",
            "100−0001",
            "4111 1111 1111 1111",
            "4111.1111.1111.1111",
            "4111  1111  1111  1111",
        ] {
            let r = redact(sample);
            assert_eq!(r.text, MASK, "{sample}");
            assert_eq!(r.count, 1, "{sample}");
        }

        let r = redact("〒1000001 東京都");
        assert_eq!(r.text, format!("〒{MASK} 東京都"));
        assert_eq!(r.count, 1);

        for sample in ["〒100\u{2010}0001", "〒100ー0001"] {
            let r = redact(sample);
            assert_eq!(r.text, format!("〒{MASK}"), "{sample}");
            assert_eq!(r.count, 1, "{sample}");
        }

        let r = redact("〒 1000001");
        assert_eq!(r.text, format!("〒 {MASK}"));
        assert_eq!(r.count, 1);

        // 末尾の区切り記号は巻き込まない
        let r = redact("電話 090-1234-5678.");
        assert_eq!(r.text, format!("電話 {MASK}."));
        assert_eq!(r.count, 1);

        // 隣接する番号同士が連結して 20 桁超になり両方漏れるのを防ぐ（M-1）
        for (input, expected, expected_count) in [
            ("090-1234-5678 080-9876-5432", format!("{MASK} {MASK}"), 2),
            (
                "090-1234-5678 / 080-9876-5432",
                format!("{MASK} / {MASK}"),
                2,
            ),
            ("03-1234-5678 (03)8765-4321", format!("{MASK} {MASK}"), 2),
            (
                "2026-11-21 4111-1111-1111-1111",
                format!("2026-11-21 {MASK}"),
                1,
            ),
            ("12345 4111-1111-1111-1111", format!("12345 {MASK}"), 1),
            (
                "4111-1111-1111-1111 090-1234-5678",
                format!("{MASK} {MASK}"),
                2,
            ),
        ] {
            let r = redact(input);
            assert_eq!(r.text, expected, "{input}");
            assert_eq!(r.count, expected_count, "{input}");
        }
    }

    #[test]
    fn masks_key_like_tokens() {
        for sample in [
            "sk-test-0000",
            "ghp_abcd1234",
            "ghr_abcd1234",
            "glpat-abcd1234",
            "AIzaSyTest0000",
            "github_pat_abcd1234",
            "xoxb-1234-5678",
            "xoxa-1234-5678",
            "xoxs-1234-5678",
            "xapp-1-abcd-1234",
            "AKIA000000000000",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ0ZXN0In0.sig12345678",
        ] {
            let s = format!("鍵は {sample} だよ");
            let r = redact(&s);
            assert_eq!(r.text, format!("鍵は {MASK} だよ"), "{sample}");
            assert_eq!(r.count, 1, "{sample}");
        }

        let r = redact("Authorization: Bearer tok_12345678");
        assert_eq!(r.text, format!("Authorization: Bearer {MASK}"));
        assert_eq!(r.count, 1);

        let r = redact("bearer tok.1234+56/78=");
        assert_eq!(r.text, format!("bearer {MASK}"));
        assert_eq!(r.count, 1);

        // `AKIA` の後が 12 字に足りない形（数字だけにすると 0 始まり 11 桁で電話として伏せられるので英大文字で試す）
        for unchanged in ["Bearer of news", "eyJ", "AKIAABCDEFGHIJK"] {
            let r = redact(unchanged);
            assert_eq!(r.text, unchanged, "{unchanged}");
            assert_eq!(r.count, 0, "{unchanged}");
        }
    }

    #[test]
    fn masks_secret_after_keywords() {
        let r = redact("パスワードはhunter2です");
        assert_eq!(r.text, format!("パスワードは{MASK}"));
        assert!(!r.text.contains("hunter2"));
        assert_eq!(r.count, 1);

        let r = redact("password: abc123");
        assert_eq!(r.text, format!("password: {MASK}"));
        assert_eq!(r.count, 1);

        let r = redact("PASSCODE is xyz999。");
        assert_eq!(r.text, format!("PASSCODE is {MASK}。"));
        assert_eq!(r.count, 1);

        let r = redact("暗証番号は1234");
        assert_eq!(r.text, format!("暗証番号は{MASK}"));
        assert_eq!(r.count, 1);

        let r = redact("暗証番号1234");
        assert_eq!(r.text, format!("暗証番号{MASK}"));
        assert_eq!(r.count, 1);

        // 括弧・引用符付きは中身だけを伏せて括弧を残す
        let r = redact("パスワードは 「hunter2」");
        assert_eq!(r.text, format!("パスワードは 「{MASK}」"));
        assert_eq!(r.count, 1);

        let r = redact("password: \"my secret\"");
        assert_eq!(r.text, format!("password: \"{MASK}\""));
        assert_eq!(r.count, 1);

        // 閉じ記号が無いときは次の空白・行末まで
        let r = redact("パスワードは 「hunter2 です");
        assert_eq!(r.text, format!("パスワードは 「{MASK} です"));
        assert_eq!(r.count, 1);

        // 改行を挟む値
        let r = redact("パスワードは\nhunter2");
        assert_eq!(r.text, format!("パスワードは\n{MASK}"));
        assert!(!r.text.contains("hunter2"));
        assert_eq!(r.count, 1);

        let r = redact("パスワード\nhunter2");
        assert_eq!(r.text, format!("パスワード\n{MASK}"));
        assert!(!r.text.contains("hunter2"));
        assert_eq!(r.count, 1);

        // 間接形（日本語 `の` / 英語 `for`・`of`）
        let r = redact("パスワードの初期値は abc123");
        assert_eq!(r.text, format!("パスワードの初期値は {MASK}"));
        assert_eq!(r.count, 1);

        let r = redact("the password for wifi is hunter2");
        assert_eq!(r.text, format!("the password for wifi is {MASK}"));
        assert_eq!(r.count, 1);

        let r = redact("the password of router is secret9");
        assert_eq!(r.text, format!("the password of router is {MASK}"));
        assert_eq!(r.count, 1);

        // キーワードと値の間にある秘密情報も合わせて伏せる（M-3）
        for (input, expected, leaked) in [
            (
                "the password for user@example.com is hunter2",
                format!("the password for {MASK} is {MASK}"),
                "user@example.com",
            ),
            (
                "パスワードの user@example.com は hunter2",
                format!("パスワードの {MASK} は {MASK}"),
                "user@example.com",
            ),
            (
                "password for 090-1234-5678 is 1234",
                format!("password for {MASK} is {MASK}"),
                "090-1234-5678",
            ),
            (
                "password for sk-test-0000 is hunter2",
                format!("password for {MASK} is {MASK}"),
                "sk-test-0000",
            ),
        ] {
            let r = redact(input);
            assert_eq!(r.text, expected, "{input}");
            assert!(!r.text.contains(leaked), "{input}");
            assert_eq!(r.count, 2, "{input}");
        }

        // L3 追加キーワード
        let r = redact("PIN: 4321");
        assert_eq!(r.text, format!("PIN: {MASK}"));
        assert_eq!(r.count, 1);

        let r = redact("合言葉は open-sesame");
        assert_eq!(r.text, format!("合言葉は {MASK}"));
        assert_eq!(r.count, 1);

        let r = redact("パスコードは 9999");
        assert_eq!(r.text, format!("パスコードは {MASK}"));
        assert_eq!(r.count, 1);

        let r = redact("ぱすわーどは secret1");
        assert_eq!(r.text, format!("ぱすわーどは {MASK}"));
        assert_eq!(r.count, 1);

        // 複数語パスフレーズ: 先頭の 1 語だけを伏せる（残るリスクとして文書化）
        let r = redact("パスワードは correct horse battery");
        assert_eq!(r.text, format!("パスワードは {MASK} horse battery"));
        assert_eq!(r.count, 1);

        // 後ろに値が無ければ伏せない
        let r = redact("パスワードは");
        assert_eq!(r.text, "パスワードは");
        assert_eq!(r.count, 0);

        // 2 回掛けても増えない
        let r2 = redact(&redact("パスワードはhunter2です").text);
        assert_eq!(r2.text, format!("パスワードは{MASK}"));
        assert_eq!(r2.count, 0);
    }

    #[test]
    fn leaves_ordinary_text_byte_identical() {
        for s in [
            "",
            "2026-11-21",
            "2026/11/21",
            "2026.11.21",
            "1.5.13",
            "192.168.0.1",
            "192.168.1.100",
            "192.168.10.20",
            "192.168.100.10",
            "255.255.255.0",
            "172.16.100.10",
            "2026-11-21 12:30",
            "2026/11/21 09:00",
            "2026-11-20 - 2026-11-21",
            "128.0.6613.119",
            "10.0.19045.10",
            "3.14",
            "12:30",
            "2026年",
            "3時",
            "100円",
            "12345",
            "明日の天気を調べて",
            "Gemini",
            "skip-it",
            "task-0000",
            "passwords are hard",
            "パスワードの管理方法を調べて",
            "パスワードを変更する手順を調べて",
            "パスワードって何",
            "best password manager 2026",
            "how to reset password",
            "pin the tab",
            "the password for a b c d e is hunter2",
        ] {
            let r = redact(s);
            assert_eq!(r.text, s, "{s}");
            assert_eq!(r.count, 0, "{s}");
        }
    }

    #[test]
    fn redacting_twice_is_idempotent() {
        for sample in [
            "パスワードは 「hunter2」",
            "パスワードは 「hunter2 です",
            "パスワードは\nhunter2",
            "パスワード\nhunter2",
            "パスワードの初期値は abc123",
            "the password for wifi is hunter2",
            "パスワードは correct horse battery",
            "PIN: 4321",
            "Authorization: Bearer tok_12345678",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ0ZXN0In0.sig12345678",
            "AKIA000000000000",
            "ｔａｒｏ＠ｅｘａｍｐｌｅ．ｃｏｍ",
            "(+81)90-1234-5678",
            "〒100\u{2010}0001",
            "4111.1111.1111.1111",
            "090-1234-5678 080-9876-5432",
            "090-1234-5678 / 080-9876-5432",
            "03-1234-5678 (03)8765-4321",
            "2026-11-21 4111-1111-1111-1111",
            "12345 4111-1111-1111-1111",
            "4111-1111-1111-1111 090-1234-5678",
            "the password for user@example.com is hunter2",
            "パスワードの user@example.com は hunter2",
            "password for 090-1234-5678 is 1234",
            "password for sk-test-0000 is hunter2",
        ] {
            let r1 = redact(sample);
            assert!(r1.count >= 1, "{sample}");
            let r2 = redact(&r1.text);
            assert_eq!(r2.text, r1.text, "{sample}");
            assert_eq!(r2.count, 0, "{sample}");
        }
    }

    #[test]
    fn repeated_quoted_keywords_stay_linear_and_idempotent() {
        let ja = "パスワードは「a」".repeat(30);
        let r_ja1 = redact(&ja);
        assert_eq!(r_ja1.count, 30);
        assert_eq!(r_ja1.text, format!("パスワードは「{MASK}」").repeat(30));
        assert!(!r_ja1.text.contains('a'));
        let r_ja2 = redact(&r_ja1.text);
        assert_eq!(r_ja2.count, 0);
        assert_eq!(r_ja2.text, r_ja1.text);

        let en = "password: \"a\" ".repeat(30);
        let r_en1 = redact(&en);
        assert_eq!(r_en1.count, 30);
        assert_eq!(r_en1.text, format!("password: \"{MASK}\" ").repeat(30));
        let r_en2 = redact(&r_en1.text);
        assert_eq!(r_en2.count, 0);
        assert_eq!(r_en2.text, r_en1.text);
        assert!(!r_en2.text.contains("\"a\""));

        // 既に伏せ済みの値と未伏せの値が混在しても前後のテキストが欠落しない
        let mixed = format!("パスワードは「{MASK}」 パスワードは「secret1」");
        let r_mixed = redact(&mixed);
        assert_eq!(
            r_mixed.text,
            format!("パスワードは「{MASK}」 パスワードは「{MASK}」")
        );
        assert_eq!(r_mixed.count, 1);
    }

    #[test]
    fn counts_multiple_matches_in_one_text() {
        let s = "test@example.com と 090-1234-5678 と sk-test-0000 と 暗証番号は1234";
        let r = redact(s);
        assert_eq!(
            r.text,
            format!("{MASK} と {MASK} と {MASK} と 暗証番号は{MASK}")
        );
        assert_eq!(r.count, 4);
    }
}
