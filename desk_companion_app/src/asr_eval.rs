//! r162: オーナーが自分の声で読み上げの文を録り、Haas の聞き違いを見る道具（`companion asr-eval`）。
//!
//! - 既定オフ。オーナーがターミナルから `companion asr-eval` を動かしたときだけ動く。live・run-all.sh からは呼ばない
//! - 録った音（WAV）と正しい文は、その場のフォルダ（0700）に 0600 で書くだけ。送らない・LLM に渡さない・ネットに出さない
//! - 採点（字の誤り CER・誤りの種類）は `eval/asr/run.py` の揃え方・編集距離を Rust に移したもの（Python は要らない）
//!
//! この中はマイクを開かない（録る部分は [`Recorder`] で受け、本物のマイクは companion 側が渡す）。
//! 試験は偽の [`Recorder`]・[`Transcribe`] と合成の WAV だけで回す。

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use desk_companion_proto::audio::AudioBuffer;

use crate::run::open_private;
use crate::wav16::{encode_wav16, parse_wav16};

/// 読み上げの台本（オーナーがルナにふだん話す形。1 文ずつ見せる。録ったものではなく、ただの文）。
/// 呼びかけ・ふだんの頼み・終わり方・天気・CO2・予定・株・作業の頼み・数と時刻・名前を入れてある
pub const SCRIPT: &[&str] = &[
    "ルナ",
    "ルナ、おはよう",
    "ねえルナ、ちょっと聞いて",
    "ルナ、明日の天気おしえて",
    "今日って雨降るかな",
    "東京の週末の天気はどうかな",
    "ルナ、今の二酸化炭素どれくらい？",
    "CO2が高いなら換気したほうがいいよね",
    "ちょっと窓開けて換気するね",
    "部屋の温度って26度くらいだよね",
    "ルナ、今日の予定おしえて",
    "明日の予定って何時からだっけ",
    "14時から打ち合わせが入ってるよね",
    "23時になったら教えてくれる？",
    "3分たったら教えて",
    "タイマー5分でお願い",
    "ポモドーロ始めて",
    "あと何分？",
    "ルナ、株の値動きはどうなってる？",
    "アップルの株、今日は上がってるかな",
    "日経平均が3割も下がったらさすがに困るよね",
    "1400円まで下がったら教えてくれる？",
    "Claudeに頼んで、この資料まとめておいて",
    "Geminiに調べてもらって",
    "横浜の美味しいラーメン屋さん調べて",
    "さっきの依頼やめて",
    "Claudeの依頼キャンセル",
    "コハクは今日もかわいいね",
    "コハクにご飯あげたよ",
    "iPhoneには追加できたよ",
    "Macのブルートゥースで拾えないの？",
    "ホームアシスタントの画面が変わってない",
    "大阪に行くなら新幹線かな",
    "渋谷の駅って混んでるよね",
    "うん、それでいいよ",
    "ちがう、そうじゃなくて",
    "ちょっと待って",
    "やっぱりやめとく",
    "なんでそうなるの？",
    "えっとね、今日はちょっと疲れたかも",
    "おやすみ、ルナ",
    "ルナ、今の聞こえてた？",
    "音楽ちょっと小さくしてくれる？",
    "電気消しておいてくれる？",
    "明日は7時に起こしてくれる？",
    "今月の電気代っていくらくらいかな",
    "二酸化炭素が1000を超えたら教えて",
    "お昼ごはん何にしようかな",
    "今日もありがとうね、ルナ",
    "じゃあまた明日ね",
];

/// r164: `--prompts FILE` の中身を台本にする（1 行 1 文。前後の空白は落とし、空の行と `#` で始まる行は飛ばす）。
/// 同じ文が 2 度あれば 2 つめは落とす（採点の数が偏らないよう）。既定の台本（[`SCRIPT`]）は変えない
pub fn parse_prompts(text: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    text.lines()
        .map(|l| l.trim().trim_start_matches('\u{feff}').trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter(|l| seen.insert(l.to_string()))
        .map(String::from)
        .collect()
}

/// r164: `--prompts FILE` を読む。無い・読めない・文が 1 つも無いときは理由を返す（マイクを開く前に呼ぶ）
pub fn load_prompts(p: &Path) -> Result<Vec<String>, String> {
    let t = std::fs::read_to_string(p).map_err(|e| {
        format!(
            "--prompts {} を読めない: {e}（マイクは開かない）",
            p.display()
        )
    })?;
    let v = parse_prompts(&t);
    if v.is_empty() {
        return Err(format!(
            "--prompts {} に文が無い（空の行と # の行だけ）。マイクは開かない",
            p.display()
        ));
    }
    Ok(v)
}

/// 録る・聞き取りに渡す音の標本化周波数（live の Haas と同じ）
pub const RATE: u32 = 16_000;
/// 1 文の録音の上限（ms）。Enter を押し忘れてもここで止める（「長すぎて止めた」と記録する）
pub const MAX_RECORD_MS: u64 = 30_000;
/// 前後の静かな間を落とすときに残す間（ms。live の話し始めの前の分と同じくらい）
pub const TRIM_MARGIN_MS: u64 = 300;
/// 台本・頼みの記録の名前
pub const MANIFEST: &str = "manifest.jsonl";
/// 採点の結果の名前（人が読む形と 1 行 1 文の JSON）
pub const REPORT_TXT: &str = "score.txt";
pub const REPORT_JSONL: &str = "score.jsonl";

// ───────────────────────── 文の揃え方・字の誤り ─────────────────────────

/// 揃えるときに消す記号（`eval/asr/run.py` の `norm` と同じ並び＋全角の「～」を半角にした「~」）
const DROP: &str = "、。，．,.!?！？「」ー〜～~・…";

/// `eval/asr/run.py` の `norm` を移したもの: NFKC のうち全角の英数・記号を半角に（ほかの NFKC は扱わない）・
/// 小文字に・空白と記号を消す・カタカナをひらがなに。呼びかけの別の書き方（瑠那 など）は先に「ルナ」にする
/// （live の呼びかけの照合はどれも受け付けるので、聞き違いとは数えない）
pub fn norm(s: &str) -> String {
    let mut t = s.to_string();
    for p in crate::wake::DEFAULT_PHRASES.split('|') {
        if p != "ルナ" && p != "るな" {
            t = t.replace(p, "ルナ");
        }
    }
    let mut out = String::new();
    for c in t.chars() {
        let c = match c as u32 {
            0xFF01..=0xFF5E => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            0x3000 => ' ',
            _ => c,
        };
        for c in c.to_lowercase() {
            if c.is_whitespace() || DROP.contains(c) {
                continue;
            }
            out.push(if ('ァ'..='ヶ').contains(&c) {
                char::from_u32(c as u32 - 0x60).unwrap_or(c)
            } else {
                c
            });
        }
    }
    out
}

/// 正しい文の別の書き方（`run.py` と同じく「明日」は「あした」も、加えて「今日」は「きょう」も正しいとする）。
/// 字の誤りはいちばん近い書き方で数える
const REF_ALTS: &[(&str, &str)] = &[("明日", "あした"), ("今日", "きょう")];

pub fn ref_variants(r: &str) -> Vec<String> {
    let mut v = vec![r.to_string()];
    for (a, b) in REF_ALTS {
        let add: Vec<String> = v
            .iter()
            .filter(|x| x.contains(a))
            .map(|x| x.replace(a, b))
            .collect();
        v.extend(add);
    }
    v
}

// ───────────────────────── 数字などの書き分けを揃える（r162 の追い） ─────────────────────────

/// 1 字の漢数字だけで数とみなす後ろの字（「三分」「七時」「三割」。「五角」「二酸化」は言葉なのでそのまま）
pub const NUM_UNITS: &str = "時分秒度割円%個回人日月年歳階本枚件週号番倍点つ";

fn kanji_digit(c: char) -> Option<u64> {
    Some(match c {
        '〇' | '零' => 0,
        '一' => 1,
        '二' => 2,
        '三' => 3,
        '四' => 4,
        '五' => 5,
        '六' => 6,
        '七' => 7,
        '八' => 8,
        '九' => 9,
        _ => return None,
    })
}

fn kanji_mult(c: char) -> Option<u64> {
    Some(match c {
        '十' => 10,
        '百' => 100,
        '千' => 1000,
        '万' => 10_000,
        _ => return None,
    })
}

fn is_num_run_char(c: char) -> bool {
    c.is_ascii_digit() || kanji_digit(c).is_some() || kanji_mult(c).is_some()
}

#[derive(Clone, Copy)]
enum NumTok {
    /// 漢数字 1 字（0〜9）か、続いた半角の数字（そのままの値）
    Digit(u64, bool),
    Mult(u64),
}

/// 十・百・千・万を使った並びを読む（「二十三」「千四百」「二千二十」「一万四千」「1万4千」「百五」「百〇五」）。
/// 決まりに合わない並び（「二三十」「十十」「万一」「二万三万」など）は None（そのまま残す）
fn parse_mult_run(toks: &[NumTok]) -> Option<u64> {
    let mut total: Option<u64> = None;
    let mut section = 0u64;
    let mut last = u64::MAX;
    let mut pending: Option<u64> = None;
    for t in toks {
        match *t {
            // 「百〇五」「二千〇二十」の〇は位の空きを示すだけ
            NumTok::Digit(0, true) if pending.is_none() && (section > 0 || total.is_some()) => {}
            NumTok::Digit(v, _) => {
                if pending.is_some() {
                    return None;
                }
                pending = Some(v);
            }
            NumTok::Mult(10_000) => {
                let coef = section + pending.take().unwrap_or(0);
                if coef == 0 || coef >= 10_000 || total.is_some() {
                    return None;
                }
                total = Some(coef * 10_000);
                section = 0;
                last = u64::MAX;
            }
            NumTok::Mult(m) => {
                let coef = pending.take().unwrap_or(1);
                if coef == 0 || coef >= 10 || m >= last {
                    return None;
                }
                section += coef * m;
                last = m;
            }
        }
    }
    if let Some(p) = pending {
        let limit = if last == u64::MAX { 10_000 } else { last };
        if p >= limit {
            return None;
        }
        section += p;
    }
    Some(total.unwrap_or(0) + section)
}

/// 数字と漢数字の続いた 1 かたまりを数字にする。決めかねるものは None（そのまま残す）。
/// `next` はかたまりのすぐ後ろの字
fn convert_num_run(run: &[char], next: Option<char>) -> Option<String> {
    if !run.iter().any(|&c| !c.is_ascii_digit()) {
        return None; // 数字だけ（もう揃っている）
    }
    let mut toks = Vec::new();
    let mut i = 0;
    while i < run.len() {
        let c = run[i];
        if c.is_ascii_digit() {
            let mut v = 0u64;
            while i < run.len() && run[i].is_ascii_digit() {
                v = v.checked_mul(10)?.checked_add(run[i] as u64 - '0' as u64)?;
                i += 1;
            }
            toks.push(NumTok::Digit(v, false));
            continue;
        }
        if let Some(d) = kanji_digit(c) {
            toks.push(NumTok::Digit(d, true));
        } else if let Some(m) = kanji_mult(c) {
            toks.push(NumTok::Mult(m));
        }
        i += 1;
    }
    if toks.iter().any(|t| matches!(t, NumTok::Mult(_))) {
        // 「万」だけ（万が一・万全）は言葉のことが多いので残す（parse は coef 0 で None）
        return parse_mult_run(&toks).map(|v| v.to_string());
    }
    // 十・百・千・万が無い: 漢数字だけのときに限る
    if run.iter().any(|c| c.is_ascii_digit()) {
        return None;
    }
    if run.len() == 1 {
        // 1 字は、後ろが数の単位のときだけ（「三分」→ 3分。「五角」「二酸化炭素」は残す）
        return next
            .filter(|&n| NUM_UNITS.contains(n))
            .map(|_| kanji_digit(run[0]).unwrap_or(0).to_string());
    }
    // 「二〇二六」のように〇・零の入った位取りは読める。「二三日」（2、3 日）は決めかねるので残す
    if run.iter().any(|&c| c == '〇' || c == '零') {
        return Some(
            run.iter()
                .map(|&c| char::from_digit(kanji_digit(c).unwrap_or(0) as u32, 10).unwrap_or('0'))
                .collect(),
        );
    }
    None
}

/// 書き分けを揃える字の置き換え（[`norm`] のあとの形に掛ける。「パーセント」は norm で「ぱせんと」になる）
const UNIT_ALTS: &[(&str, &str)] = &[("ぱせんと", "%"), ("℃", "度"), ("°c", "度"), ("°", "度")];

/// 採点のための揃え（[`norm`] のあとに掛ける）: 漢数字を数字に（廿 も）、「パーセント」を「%」に、
/// 「℃」を「度」に、「14:00」「14:30」を「14時」「14時30分」に。単位の字（時・分・度・割・円…）はそのまま
/// 残すので、数字の書き分けだけが違うときは同じ字になる。決めかねる並び（「二三日」・1 字の漢数字の後ろが
/// 単位でない「五角」・「万」だけ・決まりに合わない並び）は変えない（そのまま誤りに数える）。
/// カタカナとひらがなは [`norm`] がもう揃えている
pub fn num_norm(s: &str) -> String {
    let mut t = s.replace('廿', "二十");
    for (a, b) in UNIT_ALTS {
        t = t.replace(a, b);
    }
    let cs: Vec<char> = t.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < cs.len() {
        if !is_num_run_char(cs[i]) {
            out.push(cs[i]);
            i += 1;
            continue;
        }
        let s0 = i;
        while i < cs.len() && is_num_run_char(cs[i]) {
            i += 1;
        }
        let run = &cs[s0..i];
        match convert_num_run(run, cs.get(i).copied()) {
            Some(v) => out += &v,
            None => out.extend(run),
        }
    }
    colon_time(&out)
}

/// 「14:00」→「14時」、「14:30」→「14時30分」（数字 1〜2 桁 ':' 数字 2 桁のときだけ）
fn colon_time(s: &str) -> String {
    let cs: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < cs.len() {
        let d = |k: usize| cs.get(k).is_some_and(|c| c.is_ascii_digit());
        if cs[i] == ':' && i > 0 && d(i - 1) && d(i + 1) && d(i + 2) && !d(i + 3) {
            let h_start = {
                let mut k = i;
                while k > 0 && d(k - 1) {
                    k -= 1;
                }
                k
            };
            if i - h_start <= 2 {
                out.push('時');
                if !(cs[i + 1] == '0' && cs[i + 2] == '0') {
                    if cs[i + 1] != '0' {
                        out.push(cs[i + 1]);
                    }
                    out.push(cs[i + 2]);
                    out.push('分');
                }
                i += 3;
                continue;
            }
        }
        out.push(cs[i]);
        i += 1;
    }
    out
}

// ───────────────────────── 名前の読みを揃える（r162 の追い・3 つめの数） ─────────────────────────

/// 英字の名前と、その正しい読み（[`norm`] のあとの形: 小文字・ひらがな・「ー」は消えている）。
/// 「クロード」と書いても「Claude」と書いても同じ名前なので、3 つめの数（読みを揃えたあと）では誤りにしない。
/// live の頼みごと（task-ask）も「クロード」を受け付ける
pub const NAME_ALIASES: &[(&str, &str)] = &[
    ("claude", "くろど"),
    ("mac", "まっく"),
    ("gemini", "じぇみに"),
];

/// 採点のための名前の揃え（[`num_norm`] のあとに、正しい文・聞いた文の両方へ掛ける）: 英字だけのひと続き
/// （前後が英字でない）が [`NAME_ALIASES`] の英字と同じときだけ、その読みのかなにする。控えめにしてある:
/// - かなの側は変えない（「まっくら」の「まっく」などを英字にしない）。英字を読みにするだけ
/// - ひと続きの英字の一部は変えない（「macbook」「imac」「claudecode」はそのまま）
/// - 読みが違えば誤りのまま（「コード」は「くろど」でない、「ゼミ」は「じぇみに」でない）
pub fn alias_norm(s: &str) -> String {
    let cs: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < cs.len() {
        if !cs[i].is_ascii_alphabetic() {
            out.push(cs[i]);
            i += 1;
            continue;
        }
        let s0 = i;
        while i < cs.len() && cs[i].is_ascii_alphabetic() {
            i += 1;
        }
        let word: String = cs[s0..i].iter().collect::<String>().to_ascii_lowercase();
        match NAME_ALIASES.iter().find(|(a, _)| *a == word) {
            Some((_, kana)) => out += kana,
            None => out.extend(&cs[s0..i]),
        }
    }
    out
}

/// 揃えた 1 字ごとの違い
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Same(char),
    /// 正しい字 → 聞いた字
    Sub(char, char),
    /// 正しい字が抜けた
    Del(char),
    /// 聞いた字が余分に入った
    Ins(char),
}

/// 編集距離（`run.py` の `ed` と同じ数）と、その並び。1 文は短いので表を丸ごと持つ
pub fn align(r: &[char], h: &[char]) -> Vec<Op> {
    let (n, m) = (r.len(), h.len());
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=m {
        d[0][j] = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let sub = d[i - 1][j - 1] + usize::from(r[i - 1] != h[j - 1]);
            d[i][j] = sub.min(d[i - 1][j] + 1).min(d[i][j - 1] + 1);
        }
    }
    let (mut i, mut j) = (n, m);
    let mut ops = Vec::new();
    while i > 0 || j > 0 {
        if i > 0 && j > 0 && d[i][j] == d[i - 1][j - 1] + usize::from(r[i - 1] != h[j - 1]) {
            ops.push(if r[i - 1] == h[j - 1] {
                Op::Same(r[i - 1])
            } else {
                Op::Sub(r[i - 1], h[j - 1])
            });
            i -= 1;
            j -= 1;
        } else if i > 0 && d[i][j] == d[i - 1][j] + 1 {
            ops.push(Op::Del(r[i - 1]));
            i -= 1;
        } else {
            ops.push(Op::Ins(h[j - 1]));
            j -= 1;
        }
    }
    ops.reverse();
    ops
}

pub fn edits(ops: &[Op]) -> usize {
    ops.iter().filter(|o| !matches!(o, Op::Same(_))).count()
}

/// 誤りの種類（つながった誤りの字のかたまりごとに 1 つ。上から順に先に当たったもの）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Cat {
    /// 名前（[`PROPER_NOUNS`] のどれかに重なる）
    Proper,
    /// 数（正しい字か聞いた字に数字・漢数字がある）
    Number,
    /// 文の終わり（正しい文の最後の [`ENDING_CHARS`] 字に掛かる）
    Ending,
    /// 助詞（1 字だけの違いで、どちらかが [`PARTICLES`] の字）
    Particle,
    /// 抜け（聞いた字が無い。上のどれでもないか、文の半分より多くが抜けた。半分のときは名前・終わり方より先）
    Deletion,
    Other,
}

impl Cat {
    pub const ALL: [Cat; 6] = [
        Cat::Proper,
        Cat::Number,
        Cat::Ending,
        Cat::Particle,
        Cat::Deletion,
        Cat::Other,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Cat::Proper => "名前",
            Cat::Number => "数",
            Cat::Ending => "終わり方",
            Cat::Particle => "助詞",
            Cat::Deletion => "抜け",
            Cat::Other => "ほか",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Cat::Proper => "proper",
            Cat::Number => "number",
            Cat::Ending => "ending",
            Cat::Particle => "particle",
            Cat::Deletion => "deletion",
            Cat::Other => "other",
        }
    }
}

/// 名前とみなす言葉（台本に出るもの。揃えてから正しい文の中を探す）
pub const PROPER_NOUNS: &[&str] = &[
    "ルナ",
    "コハク",
    "Claude",
    "Gemini",
    "iPhone",
    "Mac",
    "ホームアシスタント",
    "ブルートゥース",
    "ポモドーロ",
    "アップル",
    "日経",
    "東京",
    "大阪",
    "横浜",
    "渋谷",
    "新幹線",
];
/// 文の終わりとみなす字数（揃えたあと）
pub const ENDING_CHARS: usize = 3;
/// 助詞とみなす字（1 字の違いのときだけ見る）
pub const PARTICLES: &str = "はがをにでとへものやかね";

fn is_num(c: char) -> bool {
    c.is_ascii_digit() || "〇零一二三四五六七八九十百千万".contains(c)
}

/// 誤りのかたまり
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub cat: Cat,
    /// 正しい文の側の字（揃えたあと。余分に入っただけなら空）
    pub want: String,
    /// 聞いた側の字（抜けなら空）
    pub got: String,
}

/// 揃えた正しい文 `r` と並び `ops` から、誤りのかたまりと種類を出す（決め方は [`Cat`] の順。簡単な見立て）
pub fn categorize(r: &str, ops: &[Op]) -> Vec<Span> {
    let rc: Vec<char> = r.chars().collect();
    let n = rc.len();
    let mut nouns: Vec<(usize, usize)> = Vec::new();
    // 読みを揃えたあとの文（[`alias_norm`]）でも名前が見つかるよう、読みの形も探す
    for w in PROPER_NOUNS.iter().flat_map(|w| {
        let a = norm(w);
        let b = alias_norm(&a);
        if a == b {
            vec![a]
        } else {
            vec![a, b]
        }
    }) {
        let w: Vec<char> = w.chars().collect();
        if w.is_empty() || w.len() > n {
            continue;
        }
        for s in 0..=n - w.len() {
            if rc[s..s + w.len()] == w[..] && !nouns.contains(&(s, s + w.len())) {
                nouns.push((s, s + w.len()));
            }
        }
    }
    let classify = |start: usize, want: &str, got: &str| -> Cat {
        let wl = want.chars().count();
        let end = start + wl;
        let in_noun = nouns.iter().any(|&(ps, pe)| {
            if wl == 0 {
                ps < start && start < pe
            } else {
                start < pe && ps < end
            }
        });
        if got.is_empty() && n > 0 && wl * 2 >= n {
            // 文の半分より多くが抜けた（聞き取れない・途中で切れた）は、名前・終わり方より先に抜け
            Cat::Deletion
        } else if in_noun {
            Cat::Proper
        } else if want.chars().chain(got.chars()).any(is_num) {
            Cat::Number
        } else if end + ENDING_CHARS > n {
            Cat::Ending
        } else if wl <= 1
            && got.chars().count() <= 1
            && want
                .chars()
                .chain(got.chars())
                .any(|c| PARTICLES.contains(c))
        {
            Cat::Particle
        } else if got.is_empty() {
            Cat::Deletion
        } else {
            Cat::Other
        }
    };
    let mut out = Vec::new();
    let mut ri = 0usize;
    let mut cur: Option<(usize, String, String)> = None;
    let close = |cur: &mut Option<(usize, String, String)>, out: &mut Vec<Span>| {
        if let Some((s, want, got)) = cur.take() {
            out.push(Span {
                cat: classify(s, &want, &got),
                want,
                got,
            });
        }
    };
    for op in ops {
        match *op {
            Op::Same(_) => {
                close(&mut cur, &mut out);
                ri += 1;
            }
            Op::Sub(a, b) => {
                let c = cur.get_or_insert((ri, String::new(), String::new()));
                c.1.push(a);
                c.2.push(b);
                ri += 1;
            }
            Op::Del(a) => {
                cur.get_or_insert((ri, String::new(), String::new()))
                    .1
                    .push(a);
                ri += 1;
            }
            Op::Ins(b) => cur
                .get_or_insert((ri, String::new(), String::new()))
                .2
                .push(b),
        }
    }
    close(&mut cur, &mut out);
    out
}

/// 字の誤りの数（誤りの字 / 正しい字の数）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cer {
    pub edits: usize,
    pub ref_len: usize,
}

impl Cer {
    pub fn cer(&self) -> f64 {
        self.edits as f64 / self.ref_len.max(1) as f64
    }
}

/// 1 文の採点（それぞれいちばん近い正しい書き方で）。
/// `raw` は今までどおり（[`norm`] だけ）、`norm` は [`num_norm`] で数字などの書き分けを揃えたあと。
/// 誤りの種類は揃えたあと（`spans`）で数える（「三十」と「30」の違いだけなら数の誤りにしない）
#[derive(Debug, Clone, PartialEq)]
pub struct Scored {
    pub raw: Cer,
    pub norm: Cer,
    /// 3 つめの数: 数字などを揃えたあと、さらに名前の読み（[`alias_norm`]。Claude↔クロード など）を揃えたあと
    pub alias: Cer,
    /// 揃えたあとの誤りのかたまり（誤りの種類はこれで数える。読みを揃える前）
    pub spans: Vec<Span>,
    /// 揃える前の誤りのかたまり（比べる用）
    pub raw_spans: Vec<Span>,
    /// 読みも揃えたあとの誤りのかたまり（比べる用）
    pub alias_spans: Vec<Span>,
    /// 揃えたあとの正しい文・聞いた文（いちばん近い書き方）
    pub norm_ref: String,
    pub norm_heard: String,
}

/// どの揃え方の数か
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 揃える前（[`norm`] だけ）
    Raw,
    /// 数字などを揃えたあと（[`num_norm`]）
    Norm,
    /// 名前の読みも揃えたあと（[`alias_norm`]）
    Alias,
}

impl Scored {
    pub fn cer_of(&self, k: Kind) -> Cer {
        match k {
            Kind::Raw => self.raw,
            Kind::Norm => self.norm,
            Kind::Alias => self.alias,
        }
    }
    pub fn spans_of(&self, k: Kind) -> &[Span] {
        match k {
            Kind::Raw => &self.raw_spans,
            Kind::Norm => &self.spans,
            Kind::Alias => &self.alias_spans,
        }
    }
}

impl Scored {
    /// 揃えたあとの字の誤り
    pub fn cer(&self) -> f64 {
        self.norm.cer()
    }
}

fn best_score(reference: &str, h: &str, f: impl Fn(&str) -> String) -> (Cer, Vec<Span>, String) {
    let hc: Vec<char> = h.chars().collect();
    let mut best: Option<(Cer, Vec<Span>, String)> = None;
    for r in ref_variants(reference) {
        let rn = f(&r);
        let rc: Vec<char> = rn.chars().collect();
        let ops = align(&rc, &hc);
        let c = Cer {
            edits: edits(&ops),
            ref_len: rc.len(),
        };
        if best.as_ref().is_none_or(|b| c.cer() < b.0.cer()) {
            let spans = categorize(&rn, &ops);
            best = Some((c, spans, rn));
        }
    }
    best.unwrap_or_default()
}

pub fn score_text(reference: &str, heard: &str) -> Scored {
    let h_raw = norm(heard);
    let h_norm = num_norm(&h_raw);
    let (raw, raw_spans, _) = best_score(reference, &h_raw, norm);
    let (n, spans, norm_ref) = best_score(reference, &h_norm, |r| num_norm(&norm(r)));
    let (alias, alias_spans, _) = best_score(reference, &alias_norm(&h_norm), |r| {
        alias_norm(&num_norm(&norm(r)))
    });
    Scored {
        raw,
        norm: n,
        alias,
        spans,
        raw_spans,
        alias_spans,
        norm_ref,
        norm_heard: h_norm,
    }
}

// ───────────────────────── 音 ─────────────────────────

fn frame_db(s: &[i16]) -> f32 {
    let sq: f64 = s.iter().map(|&x| (x as f64) * (x as f64)).sum();
    crate::listen::rms_dbfs(sq, s.len() as u64)
}

/// 前後の静かな間を落とす範囲（標本の位置 `[a, b)`）。20 ms の窓の強さで、下から 1 割の強さ + 12 dB を超える窓を声とみなし、
/// 最初と最後の声の窓の前後に [`TRIM_MARGIN_MS`] を残す。声の窓が無ければ全部残す
pub fn trim_silence(s: &[i16], rate: u32) -> (usize, usize) {
    let fl = (rate / 50).max(1) as usize;
    let dbs: Vec<f32> = s.chunks(fl).map(frame_db).collect();
    if dbs.len() < 3 {
        return (0, s.len());
    }
    let mut sorted = dbs.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let thr = sorted[sorted.len() / 10] + 12.0;
    let (Some(first), Some(last)) = (
        dbs.iter().position(|d| *d > thr),
        dbs.iter().rposition(|d| *d > thr),
    ) else {
        return (0, s.len());
    };
    let margin = (rate as u64 * TRIM_MARGIN_MS / 1000) as usize;
    let a = (first * fl).saturating_sub(margin);
    let b = ((last + 1) * fl + margin).min(s.len());
    (a, b)
}

// ───────────────────────── 置き場 ─────────────────────────

/// 録音の置き場の根（`--out` が無いとき）: `$DC_TRIAL/asr-eval`、無ければ `$T/asr-eval`、
/// どちらも無ければ `$HOME/desk-companion-proto-trial/asr-eval`。git の作業木の中なら使わない（録音を間違えて入れないため）
pub fn default_root(env: impl Fn(&str) -> Option<String>) -> Result<PathBuf, String> {
    let root = env("DC_TRIAL")
        .filter(|v| !v.is_empty())
        .map(|v| PathBuf::from(v).join("asr-eval"))
        .or_else(|| {
            env("T")
                .filter(|v| !v.is_empty())
                .map(|v| PathBuf::from(v).join("asr-eval"))
        })
        .or_else(|| {
            env("HOME")
                .filter(|v| !v.is_empty())
                .map(|v| PathBuf::from(v).join("desk-companion-proto-trial/asr-eval"))
        })
        .ok_or("置き場が決まらない（--out DIR で渡す）")?;
    if let Some(g) = inside_git(&root) {
        return Err(format!(
            "既定の置き場 {} は git の作業木（{}）の中。録音を入れないよう --out DIR で外の置き場を渡す",
            root.display(),
            g.display()
        ));
    }
    Ok(root)
}

/// `p`（まだ無くてもよい）が git の作業木の中なら、その根
pub fn inside_git(p: &Path) -> Option<PathBuf> {
    let mut cur = Some(p);
    while let Some(d) = cur {
        if d.join(".git").exists() {
            return Some(d.to_path_buf());
        }
        cur = d.parent();
    }
    None
}

/// 1 回の録音の置き場の名前（地域の時刻で `YYYY-MM-DD-HHMM`）
pub fn session_name(unix_s: i64, offset_s: i64) -> String {
    let local = unix_s + offset_s;
    let hm = local.rem_euclid(86_400);
    format!(
        "{}-{:02}{:02}",
        crate::memory::date_of(unix_s, offset_s),
        hm / 3600,
        hm % 3600 / 60
    )
}

#[cfg(unix)]
fn set_mode(p: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode))
}
#[cfg(not(unix))]
fn set_mode(_: &Path, _: u32) -> io::Result<()> {
    Ok(())
}

/// 根の下に新しい置き場を 0700 で作る（同じ分に 2 回なら `-2`・`-3`…）。根が無ければ根も 0700 で作る。
/// 前からある根の権限は変えない（`--out /tmp` などを締めないため）
pub fn new_session_dir(root: &Path, name: &str) -> io::Result<PathBuf> {
    if !root.exists() {
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(root)?;
        set_mode(root, 0o700)?;
    }
    for k in 1..1000 {
        let d = if k == 1 {
            root.join(name)
        } else {
            root.join(format!("{name}-{k}"))
        };
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        match b.create(&d) {
            Ok(()) => {
                set_mode(&d, 0o700)?;
                return Ok(d);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("置き場の名前が尽きた"))
}

/// 結果だけの置き場（`--score-out`）: 無ければ 0700 で作る（前からあれば権限は変えない）。中の結果は上書きする
pub fn private_dir(p: &Path) -> io::Result<()> {
    if p.is_dir() {
        return Ok(());
    }
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(p)?;
    set_mode(p, 0o700)
}

/// 0600 で書く（一時の名前に書いてから入れ替える。途中で落ちても半端な WAV を残さない）
pub fn write_private(p: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = p.with_extension("part");
    {
        let mut f = open_private(&tmp, false)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, p)?;
    set_mode(p, 0o600)
}

// ───────────────────────── 記録（manifest） ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Kept,
    Skipped,
}

/// manifest の 1 行（1 文に 1 行。同じ番号が 2 行あれば後ろの行が勝つ）
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub index: usize,
    /// 置き場の中の WAV の名前（飛ばしたら None）
    pub wav: Option<String>,
    pub reference: String,
    pub status: Status,
    /// 録り直した回数
    pub redone: u32,
    /// 上限（[`MAX_RECORD_MS`]）で止めた
    pub capped: bool,
    /// `--freeform`（正しい文はオーナーが打った）
    pub freeform: bool,
    /// 残した音の長さ（ms）
    pub ms: u64,
}

impl Entry {
    pub fn to_json(&self) -> String {
        serde_json::json!({
            "index": self.index,
            "wav": self.wav,
            "ref": self.reference,
            "status": match self.status { Status::Kept => "kept", Status::Skipped => "skipped" },
            "redone": self.redone,
            "capped": self.capped,
            "freeform": self.freeform,
            "ms": self.ms,
        })
        .to_string()
    }

    pub fn from_json(line: &str) -> Option<Entry> {
        let v: serde_json::Value = serde_json::from_str(line).ok()?;
        Some(Entry {
            index: v.get("index")?.as_u64()? as usize,
            wav: v.get("wav").and_then(|w| w.as_str()).map(String::from),
            reference: v.get("ref")?.as_str()?.to_string(),
            status: match v.get("status")?.as_str()? {
                "kept" => Status::Kept,
                "skipped" => Status::Skipped,
                _ => return None,
            },
            redone: v.get("redone").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
            capped: v.get("capped").and_then(|x| x.as_bool()).unwrap_or(false),
            freeform: v.get("freeform").and_then(|x| x.as_bool()).unwrap_or(false),
            ms: v.get("ms").and_then(|x| x.as_u64()).unwrap_or(0),
        })
    }
}

/// manifest に 1 行足し、すぐ書き切る（0600）
pub fn append_entry(dir: &Path, e: &Entry) -> io::Result<()> {
    let mut f = open_private(&dir.join(MANIFEST), true)?;
    writeln!(f, "{}", e.to_json())?;
    f.sync_all()
}

/// manifest を読む（番号の順。同じ番号は後ろの行。読めない行は数えて飛ばす）
pub fn read_manifest(dir: &Path) -> Result<(Vec<Entry>, usize), String> {
    let p = dir.join(MANIFEST);
    let t = std::fs::read_to_string(&p).map_err(|e| format!("{} を読めない: {e}", p.display()))?;
    let mut by: std::collections::BTreeMap<usize, Entry> = Default::default();
    let mut bad = 0;
    for l in t.lines().filter(|l| !l.trim().is_empty()) {
        match Entry::from_json(l) {
            Some(e) => {
                by.insert(e.index, e);
            }
            None => bad += 1,
        }
    }
    Ok((by.into_values().collect(), bad))
}

// ───────────────────────── 録る流れ ─────────────────────────

/// 録る口。本物は companion 側（既定の入力の cpal。live と同じ開き方）、試験は偽物
pub trait Recorder {
    /// 録り始める（前に溜まった分は捨てる）。本物は最初の呼び出しでマイクを開く
    fn start(&mut self) -> Result<(), String>;
    /// 届いた分
    fn take(&mut self) -> Vec<i16>;
    /// 録るのをやめる（届いた分は捨てる）
    fn stop(&mut self);
    fn rate(&self) -> u32;
}

/// 見せた文を読む前の選び
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ready {
    Record,
    Skip,
    Quit,
}

pub fn parse_ready(s: &str) -> Option<Ready> {
    match s.trim() {
        "" => Some(Ready::Record),
        "s" | "S" | "ｓ" => Some(Ready::Skip),
        "q" | "Q" | "ｑ" => Some(Ready::Quit),
        _ => None,
    }
}

/// 録ったあとの選び（Enter = 残す、r = 録り直す、s = 飛ばす）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Review {
    Keep,
    Redo,
    Skip,
}

pub fn parse_review(s: &str) -> Option<Review> {
    match s.trim() {
        "" => Some(Review::Keep),
        "r" | "R" | "ｒ" => Some(Review::Redo),
        "s" | "S" | "ｓ" => Some(Review::Skip),
        _ => None,
    }
}

pub struct SessionCfg {
    /// 台本（`--freeform` では使わない）
    pub items: Vec<String>,
    /// 自由に話し、録ったあとで言いたかった文を打つ
    pub freeform: bool,
    pub max_ms: u64,
}

impl Default for SessionCfg {
    fn default() -> Self {
        Self {
            items: SCRIPT.iter().map(|s| s.to_string()).collect(),
            freeform: false,
            max_ms: MAX_RECORD_MS,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    pub kept: usize,
    pub skipped: usize,
    pub redone: u32,
    pub capped: usize,
    /// 標本がすべて 0 だった回（マイクの許可が無いときの形）
    pub silent: usize,
    /// 台本の途中で q か入力の終わりで止めた
    pub quit_early: bool,
}

enum Got {
    Line(String),
    Closed,
}

fn next_line(input: &Receiver<String>) -> Got {
    match input.recv() {
        Ok(l) => Got::Line(l),
        Err(_) => Got::Closed,
    }
}

/// 1 回の読み上げ。文を 1 つずつ見せ、Enter で録り始め、Enter で止め、Enter / r / s で決める。
/// 残すたびに WAV（0600）と manifest の 1 行をすぐ書く。`input` は 1 行ずつの入力（本物は標準入力を読むスレッド）。
/// 入力が尽きたら、そこまでを残して終わる
pub fn record_session(
    dir: &Path,
    cfg: &SessionCfg,
    rec: &mut dyn Recorder,
    input: &Receiver<String>,
    out: &mut dyn Write,
) -> io::Result<Summary> {
    let mut sum = Summary::default();
    let total = cfg.items.len();
    let mut i = 0usize;
    'session: loop {
        if !cfg.freeform && i >= total {
            break;
        }
        let idx = i + 1;
        let mut redone = 0u32;
        writeln!(out)?;
        if cfg.freeform {
            writeln!(out, "［自由 {idx}］ 好きなように話してください（録ったあとで、言いたかった文を打ちます）")?;
        } else {
            writeln!(out, "［{idx}/{total}］ 「{}」", cfg.items[i])?;
        }
        'item: loop {
            writeln!(out, "  Enter で録音を始める / s で飛ばす / q で終わる")?;
            out.flush()?;
            let ready = match next_line(input) {
                Got::Closed => {
                    sum.quit_early = !cfg.freeform;
                    break 'session;
                }
                Got::Line(l) => parse_ready(&l),
            };
            match ready {
                None => {
                    writeln!(out, "  Enter・s・q のどれか")?;
                    continue 'item;
                }
                Some(Ready::Quit) => {
                    sum.quit_early = !cfg.freeform;
                    break 'session;
                }
                Some(Ready::Skip) => {
                    skip(dir, idx, cfg, i, redone, &mut sum)?;
                    writeln!(out, "  飛ばした")?;
                    break 'item;
                }
                Some(Ready::Record) => {}
            }
            if let Err(e) = rec.start() {
                writeln!(out, "  録音を始められない: {e}")?;
                return Err(io::Error::other(e));
            }
            writeln!(out, "  ● 録音中… 読み終えたら Enter")?;
            out.flush()?;
            let rate = rec.rate().max(1);
            let cap = (rate as u64 * cfg.max_ms / 1000) as usize;
            let mut buf: Vec<i16> = Vec::new();
            let mut capped = false;
            let mut closed = false;
            loop {
                buf.extend(rec.take());
                if buf.len() >= cap {
                    capped = true;
                    buf.truncate(cap);
                    break;
                }
                match input.recv_timeout(Duration::from_millis(20)) {
                    Ok(_) => break,
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        closed = true;
                        break;
                    }
                }
            }
            if !capped && !closed {
                buf.extend(rec.take());
                buf.truncate(cap);
            }
            rec.stop();
            if closed {
                buf.fill(0);
                sum.quit_early = !cfg.freeform;
                break 'session;
            }
            let (a, b) = trim_silence(&buf, rate);
            let mut audio = AudioBuffer::new(rate, buf[a..b].to_vec());
            buf.fill(0);
            if rate != RATE {
                let r = audio.resampled(RATE);
                audio.wipe();
                audio = r;
            }
            let peak = audio.samples().iter().map(|s| s.saturating_abs()).max();
            let ms = audio.duration_ms();
            writeln!(
                out,
                "  録れた: {:.1} 秒{}",
                ms as f64 / 1000.0,
                if capped {
                    format!("（{} 秒の上限で止めた）", cfg.max_ms / 1000)
                } else {
                    String::new()
                }
            )?;
            if peak.unwrap_or(0) == 0 {
                sum.silent += 1;
                writeln!(out, "  音がすべて 0。マイクの許可を確かめてください（システム設定 → プライバシーとセキュリティ → マイク → ターミナル）")?;
            }
            let reference = if cfg.freeform {
                loop {
                    writeln!(out, "  言いたかった文を打って Enter")?;
                    out.flush()?;
                    match next_line(input) {
                        Got::Closed => {
                            audio.wipe();
                            break 'session;
                        }
                        Got::Line(l) if l.trim().is_empty() => continue,
                        Got::Line(l) => break l.trim().to_string(),
                    }
                }
            } else {
                cfg.items[i].clone()
            };
            loop {
                writeln!(out, "  Enter で残す / r で録り直す / s で飛ばす")?;
                out.flush()?;
                let l = match next_line(input) {
                    Got::Closed => {
                        audio.wipe();
                        sum.quit_early = !cfg.freeform;
                        break 'session;
                    }
                    Got::Line(l) => l,
                };
                match parse_review(&l) {
                    Some(Review::Keep) => {
                        let name = if cfg.freeform {
                            format!("free-{idx:02}.wav")
                        } else {
                            format!("{idx:02}.wav")
                        };
                        let mut bytes = encode_wav16(&audio);
                        write_private(&dir.join(&name), &bytes)?;
                        bytes.fill(0);
                        audio.wipe();
                        append_entry(
                            dir,
                            &Entry {
                                index: idx,
                                wav: Some(name.clone()),
                                reference,
                                status: Status::Kept,
                                redone,
                                capped,
                                freeform: cfg.freeform,
                                ms,
                            },
                        )?;
                        sum.kept += 1;
                        if capped {
                            sum.capped += 1;
                        }
                        writeln!(out, "  残した: {name}")?;
                        break 'item;
                    }
                    Some(Review::Redo) => {
                        audio.wipe();
                        redone += 1;
                        sum.redone += 1;
                        writeln!(out, "  録り直す")?;
                        continue 'item;
                    }
                    Some(Review::Skip) => {
                        audio.wipe();
                        skip(dir, idx, cfg, i, redone, &mut sum)?;
                        writeln!(out, "  飛ばした")?;
                        break 'item;
                    }
                    None => writeln!(out, "  Enter・r・s のどれか")?,
                }
            }
        }
        i += 1;
    }
    writeln!(
        out,
        "\n録音のまとめ: 残した {}・飛ばした {}・録り直し {} 回{}{}",
        sum.kept,
        sum.skipped,
        sum.redone,
        if sum.capped > 0 {
            format!("・上限で止めた {}", sum.capped)
        } else {
            String::new()
        },
        if sum.quit_early {
            "（途中で終えた）"
        } else {
            ""
        }
    )?;
    Ok(sum)
}

fn skip(
    dir: &Path,
    idx: usize,
    cfg: &SessionCfg,
    i: usize,
    redone: u32,
    sum: &mut Summary,
) -> io::Result<()> {
    sum.skipped += 1;
    append_entry(
        dir,
        &Entry {
            index: idx,
            wav: None,
            reference: if cfg.freeform {
                String::new()
            } else {
                cfg.items[i].clone()
            },
            status: Status::Skipped,
            redone,
            capped: false,
            freeform: cfg.freeform,
            ms: 0,
        },
    )
}

// ───────────────────────── 採点 ─────────────────────────

/// 聞き取りの結果
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    Text(String),
    /// 聞き取れない（Haas が文を返さない）。空の文として数える
    NotRecognized,
    /// 待つ上限を過ぎた。字の誤りには入れない
    TimedOut,
}

/// 聞き取りの口。本物は companion 側（live と同じ Haas・聞き直し）、試験は偽物
pub trait Transcribe {
    fn transcribe(&mut self, audio: AudioBuffer) -> (Heard, u128);
    /// 直前の聞き取りで聞き直し（KeywordRetry）が動いたか（測る用。動かない口は None）
    fn retry_note(&mut self) -> Option<RetryInfo> {
        None
    }
}

/// 聞き直しの記録（測る用）
#[derive(Debug, Clone, PartialEq)]
pub enum RetryInfo {
    /// 聞き直した文を使った（`first` は最初の文）
    Used { first: String },
    /// 聞き直したが使わなかった（`retried` は聞き直した文）
    Unused { retried: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub index: usize,
    pub wav: String,
    pub reference: String,
    pub heard: Heard,
    pub ms: u128,
    /// 時間切れは None
    pub score: Option<Scored>,
    /// 聞き直しが動いたとき
    pub retry: Option<RetryInfo>,
}

/// 結果に添える揃え方の説明（1 行）
pub const NORM_NOTE: &str = "（揃え: 漢数字→数字〔十・百・千・万・〇・廿。1 字は単位の前だけ〕・パーセント→%・℃→度・14:00→14時。決めかねる並びはそのまま。カタカナ・ひらがなはどちらも揃える前から同じに扱う）";

/// 3 つめの数の説明（1 行）
pub const ALIAS_NOTE: &str = "（名前の読み: 英字だけのひと続きの Claude→クロード・Mac→マック・Gemini→ジェミニ を、正しい文・聞いた文の両方で読みのかなにしてから数える。読みが違えば〔コード・ゼミ〕誤りのまま。誤りの種類は読みを揃える前で数える）";

fn spans_text(spans: &[Span]) -> String {
    spans
        .iter()
        .map(|sp| {
            format!(
                "{}「{}→{}」",
                sp.cat.label(),
                if sp.want.is_empty() { "∅" } else { &sp.want },
                if sp.got.is_empty() { "∅" } else { &sp.got }
            )
        })
        .collect::<Vec<_>>()
        .join("・")
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub rows: Vec<Row>,
    pub skipped: usize,
    /// WAV を読めなかった
    pub unreadable: Vec<String>,
    /// manifest の読めない行
    pub bad_lines: usize,
}

impl Report {
    fn scored(&self) -> impl Iterator<Item = &Scored> {
        self.rows.iter().filter_map(|r| r.score.as_ref())
    }
    pub fn timed_out(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.heard == Heard::TimedOut)
            .count()
    }
    pub fn not_recognized(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.heard == Heard::NotRecognized)
            .count()
    }
    fn totals(&self, k: Kind) -> Cer {
        self.scored().fold(Cer::default(), |t, s| {
            let c = s.cer_of(k);
            Cer {
                edits: t.edits + c.edits,
                ref_len: t.ref_len + c.ref_len,
            }
        })
    }
    /// 全体の誤りの字・正しい字の合計
    pub fn totals_of(&self, k: Kind) -> Cer {
        self.totals(k)
    }
    pub fn overall(&self, k: Kind) -> Option<f64> {
        let t = self.totals(k);
        (t.ref_len > 0).then(|| t.cer())
    }
    pub fn mean(&self, k: Kind) -> Option<f64> {
        let v: Vec<f64> = self.scored().map(|s| s.cer_of(k).cer()).collect();
        (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
    }
    /// 全体の字の誤り（数字などを揃えたあと。誤りの字の合計 / 正しい字の合計）
    pub fn overall_cer(&self) -> Option<f64> {
        self.overall(Kind::Norm)
    }
    /// 1 文ごとの字の誤りの平均（揃えたあと。`run.py` の「平均」と同じ数え方）
    pub fn mean_cer(&self) -> Option<f64> {
        self.mean(Kind::Norm)
    }
    /// 全体の字の誤り（揃える前。r162 の最初の採点と同じ数）
    pub fn raw_overall_cer(&self) -> Option<f64> {
        self.overall(Kind::Raw)
    }
    pub fn raw_mean_cer(&self) -> Option<f64> {
        self.mean(Kind::Raw)
    }
    pub fn count_cats(&self, k: Kind) -> Vec<(Cat, usize)> {
        Cat::ALL
            .iter()
            .map(|&c| {
                (
                    c,
                    self.scored()
                        .flat_map(|s| s.spans_of(k).iter())
                        .filter(|sp| sp.cat == c)
                        .count(),
                )
            })
            .collect()
    }
    /// 誤りの種類ごとのかたまりの数（揃えたあと。[`Cat::ALL`] の順）
    pub fn categories(&self) -> Vec<(Cat, usize)> {
        self.count_cats(Kind::Norm)
    }
    /// 揃える前の誤りの種類（比べる用）
    pub fn raw_categories(&self) -> Vec<(Cat, usize)> {
        self.count_cats(Kind::Raw)
    }
    /// 読みも揃えたあとの誤りの種類（比べる用）
    pub fn alias_categories(&self) -> Vec<(Cat, usize)> {
        self.count_cats(Kind::Alias)
    }
    /// 聞き直しが動いた数・そのうち使った数
    pub fn retries(&self) -> (usize, usize) {
        let ran = self.rows.iter().filter(|r| r.retry.is_some()).count();
        let used = self
            .rows
            .iter()
            .filter(|r| matches!(r.retry, Some(RetryInfo::Used { .. })))
            .count();
        (ran, used)
    }
    /// 1 文の聞き取りにかかった時間の真ん中と 90%（時間切れを除く）
    pub fn latency(&self) -> Option<(u128, u128)> {
        let mut v: Vec<u128> = self
            .rows
            .iter()
            .filter(|r| r.heard != Heard::TimedOut)
            .map(|r| r.ms)
            .collect();
        if v.is_empty() {
            return None;
        }
        v.sort_unstable();
        let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
        Some((at(0.5), at(0.9)))
    }

    /// 人が読む形（標準出力と score.txt に同じものを出す）
    pub fn render(&self) -> String {
        let mut s = String::new();
        let pct = |x: f64| format!("{:.1}%", 100.0 * x);
        for r in &self.rows {
            let heard = match &r.heard {
                Heard::Text(t) => format!("「{t}」"),
                Heard::NotRecognized => "（聞き取れない）".into(),
                Heard::TimedOut => "（時間切れ）".into(),
            };
            match &r.score {
                Some(sc) => {
                    s += &format!(
                        "[{:>2}] 字の誤り 素 {}（{}/{}）・揃え {}（{}/{}）・読みも {}（{}/{}）、{} ms\n",
                        r.index,
                        pct(sc.raw.cer()),
                        sc.raw.edits,
                        sc.raw.ref_len,
                        pct(sc.norm.cer()),
                        sc.norm.edits,
                        sc.norm.ref_len,
                        pct(sc.alias.cer()),
                        sc.alias.edits,
                        sc.alias.ref_len,
                        r.ms
                    );
                    s += &format!("     正しい: 「{}」\n     聞いた: {heard}\n", r.reference);
                    if !sc.spans.is_empty() {
                        s += &format!("     誤り: {}\n", spans_text(&sc.spans));
                    }
                    if sc.raw_spans != sc.spans && !sc.raw_spans.is_empty() {
                        s += &format!("     （揃える前: {}）\n", spans_text(&sc.raw_spans));
                    }
                    if sc.alias_spans != sc.spans {
                        s += &format!(
                            "     （読みも揃えたあと: {}）\n",
                            if sc.alias_spans.is_empty() {
                                "誤り無し".to_string()
                            } else {
                                spans_text(&sc.alias_spans)
                            }
                        );
                    }
                    match &r.retry {
                        Some(RetryInfo::Used { first }) => {
                            s += &format!("     （聞き直した文を使った。最初の文「{first}」）\n")
                        }
                        Some(RetryInfo::Unused { retried }) => {
                            s += &format!(
                                "     （聞き直したが使わなかった。聞き直した文「{retried}」）\n"
                            )
                        }
                        None => {}
                    }
                }
                None => {
                    s += &format!(
                        "[{:>2}] 時間切れ\n     正しい: 「{}」\n",
                        r.index, r.reference
                    )
                }
            }
        }
        let n_scored = self.scored().count();
        s += &format!(
            "\nまとめ: 残した {}（採点 {n_scored}）・飛ばした {}・時間切れ {}・聞き取れない {}{}{}\n",
            self.rows.len(),
            self.skipped,
            self.timed_out(),
            self.not_recognized(),
            if self.unreadable.is_empty() {
                String::new()
            } else {
                format!("・WAV を読めない {}", self.unreadable.len())
            },
            if self.bad_lines > 0 {
                format!("・manifest の読めない行 {}", self.bad_lines)
            } else {
                String::new()
            }
        );
        for (k, name) in [
            (Kind::Raw, "揃える前（素）"),
            (Kind::Norm, "数字などを揃えたあと"),
            (Kind::Alias, "名前の読みも揃えたあと"),
        ] {
            match (self.overall(k), self.mean(k)) {
                (Some(o), Some(m)) => {
                    let t = self.totals(k);
                    s += &format!(
                        "字の誤り（CER・{name}）: 全体 {}（{}/{} 字）、1 文ごとの平均 {}\n",
                        pct(o),
                        t.edits,
                        t.ref_len,
                        pct(m)
                    );
                }
                _ => s += &format!("字の誤り（CER・{name}）: 採点できる文が無い\n"),
            }
        }
        s += NORM_NOTE;
        s.push('\n');
        s += ALIAS_NOTE;
        s.push('\n');
        let cats = |v: Vec<(Cat, usize)>| -> String {
            v.iter()
                .map(|(c, k)| format!("{} {k}", c.label()))
                .collect::<Vec<_>>()
                .join("・")
        };
        s += &format!(
            "誤りの種類（揃えたあと・かたまりの数）: {}\n",
            cats(self.categories())
        );
        s += &format!(
            "（揃える前の誤りの種類: {}）\n",
            cats(self.raw_categories())
        );
        s += &format!(
            "（名前の読みも揃えたあとの誤りの種類: {}）\n",
            cats(self.alias_categories())
        );
        let (ran, used) = self.retries();
        if let Some((p50, p90)) = self.latency() {
            s += &format!(
                "聞き取りの時間: 1 文の真ん中 {p50} ms・90% {p90} ms。聞き直し {ran} 回（使った {used}）\n"
            );
        }
        s
    }

    pub fn jsonl(&self) -> String {
        let mut s = String::new();
        for r in &self.rows {
            let (heard, status) = match &r.heard {
                Heard::Text(t) => (Some(t.as_str()), "heard"),
                Heard::NotRecognized => (None, "not_recognized"),
                Heard::TimedOut => (None, "timed_out"),
            };
            let mut v = serde_json::json!({
                "index": r.index,
                "wav": r.wav,
                "ref": r.reference,
                "heard": heard,
                "status": status,
                "ms": r.ms as u64,
            });
            if let Some(sc) = &r.score {
                let r3 = |x: f64| serde_json::json!((x * 1000.0).round() / 1000.0);
                let errs = |sp: &[Span]| -> serde_json::Value {
                    sp.iter()
                        .map(|sp| serde_json::json!({"cat": sp.cat.key(), "want": sp.want, "got": sp.got}))
                        .collect()
                };
                v["cer_raw"] = r3(sc.raw.cer());
                v["edits_raw"] = serde_json::json!(sc.raw.edits);
                v["ref_chars_raw"] = serde_json::json!(sc.raw.ref_len);
                v["cer_norm"] = r3(sc.norm.cer());
                v["edits_norm"] = serde_json::json!(sc.norm.edits);
                v["ref_chars_norm"] = serde_json::json!(sc.norm.ref_len);
                v["ref_norm"] = serde_json::json!(sc.norm_ref);
                v["heard_norm"] = serde_json::json!(sc.norm_heard);
                v["cer_alias"] = r3(sc.alias.cer());
                v["edits_alias"] = serde_json::json!(sc.alias.edits);
                v["ref_chars_alias"] = serde_json::json!(sc.alias.ref_len);
                v["errors"] = errs(&sc.spans);
                v["errors_raw"] = errs(&sc.raw_spans);
                v["errors_alias"] = errs(&sc.alias_spans);
            }
            match &r.retry {
                Some(RetryInfo::Used { first }) => {
                    v["retry"] = serde_json::json!({"used": true, "first": first})
                }
                Some(RetryInfo::Unused { retried }) => {
                    v["retry"] = serde_json::json!({"used": false, "retried": retried})
                }
                None => {}
            }
            s += &v.to_string();
            s.push('\n');
        }
        s
    }
}

/// 置き場の manifest にある残した WAV をすべて聞き取り、採点する（マイクは開かない）
pub fn score_session(dir: &Path, tr: &mut dyn Transcribe) -> Result<Report, String> {
    let (entries, bad_lines) = read_manifest(dir)?;
    let mut rep = Report {
        bad_lines,
        ..Report::default()
    };
    for e in entries {
        let Some(wav) = e.wav.as_ref().filter(|_| e.status == Status::Kept) else {
            rep.skipped += 1;
            continue;
        };
        let p = if Path::new(wav).is_absolute() {
            PathBuf::from(wav)
        } else {
            dir.join(wav)
        };
        let Some(audio) = std::fs::read(&p).ok().and_then(|mut b| {
            let a = parse_wav16(&b);
            b.fill(0);
            a
        }) else {
            rep.unreadable.push(wav.clone());
            continue;
        };
        let (heard, ms) = tr.transcribe(audio);
        let retry = tr.retry_note();
        let wav = wav.clone();
        rep.rows.push(scored_row(e, wav, heard, ms, retry));
    }
    Ok(rep)
}

fn scored_row(e: Entry, wav: String, heard: Heard, ms: u128, retry: Option<RetryInfo>) -> Row {
    let score = match &heard {
        Heard::Text(t) => Some(score_text(&e.reference, t)),
        Heard::NotRecognized => Some(score_text(&e.reference, "")),
        Heard::TimedOut => None,
    };
    Row {
        index: e.index,
        wav,
        reference: e.reference,
        heard,
        ms,
        score,
        retry,
    }
}

/// r162 の追い 3: 別に動かした聞き取り（whisper.cpp など。asr-eval の外）の文。1 行に
/// `{"id": 番号（数か数字の文字）, "hyp": 聞き取った文, "ms": かかった時間（任意・小数可）}`。
/// 同じ番号は後ろの行が勝つ。読めない行は数えて飛ばす
pub fn read_hyps(text: &str) -> (std::collections::BTreeMap<usize, (String, u128)>, usize) {
    let mut by = std::collections::BTreeMap::new();
    let mut bad = 0;
    for l in text.lines().filter(|l| !l.trim().is_empty()) {
        let row = serde_json::from_str::<serde_json::Value>(l)
            .ok()
            .and_then(|v| {
                let id = v.get("id")?;
                let id = id
                    .as_u64()
                    .or_else(|| id.as_str().and_then(|s| s.trim().parse().ok()))?
                    as usize;
                let hyp = v.get("hyp")?.as_str()?.trim().to_string();
                let ms = v.get("ms").and_then(|m| m.as_f64()).unwrap_or(0.0).max(0.0);
                Some((id, (hyp, ms.round() as u128)))
            });
        match row {
            Some((id, h)) => {
                by.insert(id, h);
            }
            None => bad += 1,
        }
    }
    (by, bad)
}

/// r162 の追い 3: [`read_hyps`] の文で、manifest の正しい文と同じ採点をする（WAV は読まない・聞き取りもしない）。
/// 空の文は聞き取れなかった（空の文）として数える。文が無い番号は読めなかった WAV に並べる
pub fn score_from_hyps(
    dir: &Path,
    hyps: &std::collections::BTreeMap<usize, (String, u128)>,
) -> Result<Report, String> {
    let (entries, bad_lines) = read_manifest(dir)?;
    let mut rep = Report {
        bad_lines,
        ..Report::default()
    };
    for e in entries {
        let Some(wav) = e.wav.clone().filter(|_| e.status == Status::Kept) else {
            rep.skipped += 1;
            continue;
        };
        let Some((hyp, ms)) = hyps.get(&e.index) else {
            rep.unreadable.push(format!("{wav}（聞き取りの文が無い）"));
            continue;
        };
        let heard = if hyp.is_empty() {
            Heard::NotRecognized
        } else {
            Heard::Text(hyp.clone())
        };
        rep.rows.push(scored_row(e, wav, heard, *ms, None));
    }
    Ok(rep)
}

/// 採点の結果を置き場に 0600 で書く（前の結果は上書き）
pub fn write_report(dir: &Path, rep: &Report) -> io::Result<(PathBuf, PathBuf)> {
    let (a, b) = (dir.join(REPORT_TXT), dir.join(REPORT_JSONL));
    write_private(&a, rep.render().as_bytes())?;
    write_private(&b, rep.jsonl().as_bytes())?;
    Ok((a, b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dc-asr-eval-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[cfg(unix)]
    fn mode(p: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    fn tone(rate: u32, ms: u64, amp: i16) -> Vec<i16> {
        (0..rate as u64 * ms / 1000)
            .map(|i| ((i as f32 * 0.07).sin() * amp as f32) as i16)
            .collect()
    }

    fn quiet(rate: u32, ms: u64) -> Vec<i16> {
        (0..rate as u64 * ms / 1000)
            .map(|i| if i % 2 == 0 { 3 } else { -3 })
            .collect()
    }

    /// 偽の録る口: start のたびに次の音を 1 度だけ渡す
    struct FakeRec {
        clips: Vec<Vec<i16>>,
        next: usize,
        pending: Vec<i16>,
        starts: usize,
        rate: u32,
    }

    impl FakeRec {
        fn new(clips: Vec<Vec<i16>>) -> Self {
            Self {
                clips,
                next: 0,
                pending: Vec::new(),
                starts: 0,
                rate: RATE,
            }
        }
    }

    impl Recorder for FakeRec {
        fn start(&mut self) -> Result<(), String> {
            self.starts += 1;
            self.pending = self.clips[self.next % self.clips.len()].clone();
            self.next += 1;
            Ok(())
        }
        fn take(&mut self) -> Vec<i16> {
            std::mem::take(&mut self.pending)
        }
        fn stop(&mut self) {
            self.pending.clear();
        }
        fn rate(&self) -> u32 {
            self.rate
        }
    }

    fn lines(v: &[&str]) -> Receiver<String> {
        let (tx, rx) = channel();
        for l in v {
            tx.send(l.to_string()).unwrap();
        }
        rx
    }

    fn speech() -> Vec<i16> {
        let mut v = quiet(RATE, 600);
        v.extend(tone(RATE, 800, 8000));
        v.extend(quiet(RATE, 900));
        v
    }

    #[test]
    fn script_size_and_coverage() {
        assert!((40..=60).contains(&SCRIPT.len()), "{}", SCRIPT.len());
        let all = SCRIPT.join("\n");
        assert!(SCRIPT.contains(&"ルナ"), "呼びかけだけ");
        assert!(SCRIPT.iter().filter(|s| s.starts_with("ルナ、")).count() >= 3);
        for w in [
            "して",
            "てくれる",
            "かな",
            "だよね",
            "ちょっと",
            "天気",
            "CO2",
            "二酸化炭素",
            "換気",
            "予定",
            "明日",
            "今日",
            "株",
            "Claudeに頼んで",
            "調べて",
            "26度",
            "14時",
            "3割",
            "23時",
            "1400",
            "コハク",
            "東京",
            "iPhone",
        ] {
            assert!(all.contains(w), "台本に「{w}」が無い");
        }
        // 1 息で言える長さ・重なりなし
        assert!(SCRIPT.iter().all(|s| s.chars().count() <= 28), "長すぎる文");
        let set: std::collections::HashSet<_> = SCRIPT.iter().collect();
        assert_eq!(set.len(), SCRIPT.len());
    }

    /// r164: 既定の台本は SCRIPT のまま（`--prompts` が無いとき）
    #[test]
    fn default_cfg_uses_builtin_script() {
        let c = SessionCfg::default();
        assert_eq!(c.items.len(), SCRIPT.len());
        assert!(c.items.iter().zip(SCRIPT).all(|(a, b)| a == b));
    }

    /// r164: `--prompts` の中身。空の行・# の行・前後の空白・BOM・重なりを落とす
    #[test]
    fn parse_prompts_skips_comments_blank_and_dups() {
        let t = "\u{feff}# 見出し\n\nポモドーロを25分で始めて\n  # 字下げした注\n  コハクのご飯はもうあげた  \n\r\nポモドーロを25分で始めて\n";
        assert_eq!(
            parse_prompts(t),
            ["ポモドーロを25分で始めて", "コハクのご飯はもうあげた"]
        );
        assert!(parse_prompts("# だけ\n\n   \n").is_empty());
        let d = tmp("prompts");
        let e = load_prompts(&d.join("none.txt")).unwrap_err();
        assert!(
            e.contains("読めない") && e.contains("マイクは開かない"),
            "{e}"
        );
        std::fs::write(d.join("empty.txt"), "# 注だけ\n\n").unwrap();
        let e = load_prompts(&d.join("empty.txt")).unwrap_err();
        assert!(e.contains("文が無い"), "{e}");
        std::fs::write(d.join("ok.txt"), "# 注\nGeminiにこの語を調べてもらって\n").unwrap();
        assert_eq!(
            load_prompts(&d.join("ok.txt")).unwrap(),
            ["Geminiにこの語を調べてもらって"]
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// r164: `--prompts` の文で録り（偽の録る口）、その文で採点する
    #[test]
    fn prompts_file_records_and_scores_with_its_lines() {
        let d = tmp("prompts-rec");
        std::fs::write(
            d.join("p.txt"),
            "# 試し\nポモドーロを25分で始めて\n\nコハクのご飯はもうあげた\n",
        )
        .unwrap();
        let cfg = SessionCfg {
            items: load_prompts(&d.join("p.txt")).unwrap(),
            ..SessionCfg::default()
        };
        let dir = new_session_dir(&d, "s").unwrap();
        let mut rec = FakeRec::new(vec![speech()]);
        let input = lines(&["", "", "", "", "", ""]);
        let mut out = Vec::new();
        let sum = record_session(&dir, &cfg, &mut rec, &input, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(sum.kept, 2, "{text}");
        assert!(
            text.contains("［1/2］ 「ポモドーロを25分で始めて」"),
            "{text}"
        );
        let (e, _) = read_manifest(&dir).unwrap();
        let refs: Vec<_> = e.iter().map(|e| e.reference.as_str()).collect();
        assert_eq!(
            refs,
            ["ポモドーロを25分で始めて", "コハクのご飯はもうあげた"]
        );
        let mut tr = Fake(
            vec![
                Heard::Text("ポモドーロを25分で始めて".into()),
                Heard::Text("コハクのご飯はもうあげた".into()),
            ],
            0,
        );
        let rep = score_session(&dir, &mut tr).unwrap();
        assert_eq!(rep.rows.len(), 2);
        assert_eq!(rep.overall_cer(), Some(0.0));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn norm_matches_run_py() {
        assert_eq!(norm("ルナ、明日の天気おしえて。"), "るな明日の天気おしえて");
        assert_eq!(norm("ＣＯ２ が 高い！"), "co2が高い");
        assert_eq!(norm("コーヒー"), "こひ");
        assert_eq!(norm("瑠那、おはよう"), "るなおはよう");
    }

    /// 揃えたあと同じ字か
    fn same(a: &str, b: &str) -> bool {
        num_norm(&norm(a)) == num_norm(&norm(b))
    }

    #[test]
    fn num_norm_kanji_numerals() {
        let n = |s: &str| num_norm(&norm(s));
        // 十・百・千・万の組み立て
        for (k, a) in [
            ("三十", "30"),
            ("十四", "14"),
            ("十", "10"),
            ("二十三", "23"),
            ("百五", "105"),
            ("百〇五", "105"),
            ("百零五", "105"),
            ("千四百", "1400"),
            ("二千二十", "2020"),
            ("二千〇二十", "2020"),
            ("一万四千", "14000"),
            ("1万4千", "14000"),
            ("1万4000", "14000"),
            ("14万", "140000"),
            ("三千", "3000"),
            ("3千", "3000"),
            ("千", "1000"),
            ("百万", "1000000"),
            ("廿五", "25"),
            ("二〇二六", "2026"),
        ] {
            assert_eq!(n(k), a, "{k}");
        }
        // 書き分けだけなら同じ
        assert!(same("三十", "30"));
        assert!(same("十四時から", "14時から"));
        assert!(same(
            "部屋の温度って26度くらい",
            "部屋の温度って二十六度くらい"
        ));
        assert!(same("3割も下がったら", "三割も下がったら"));
        assert!(same("1400円まで", "千四百円まで"));
        assert!(same("3分たったら", "三分たったら"));
        assert!(same("7時に起こして", "七時に起こして"));
        assert!(same("1000を超えたら", "千を超えたら"));
        assert!(same("二千二十年", "2020年"));
        assert!(same("一万四千歩", "14000歩"));
        assert!(same("50%", "五十パーセント"));
        assert!(same("５０％", "50パーセント"));
        assert!(same("26℃", "二十六度"));
        assert!(same("14:00から", "十四時から"));
        assert!(same("14:30から", "14時30分から"));
        assert!(same("9:05", "九時五分"));
        // 全角・半角・記号・空白
        assert!(same("ＣＯ２ が 高い！", "co2が高い"));
        assert!(same("１４時", "14時"));
        assert!(same("1,400円", "千四百円"));
        assert!(same("ルナ、今の聞こえてた？", "ルナ今の聞こえてた"));
        // 数が違えば違う
        assert!(!same("三十", "二十"));
        assert!(!same("三十", "20"));
        assert!(!same("14時", "十三時"));
        assert!(!same("1400円", "千五百円"));
        assert!(!same("26度", "二十五度"));
        assert!(!same("3分", "分"));
    }

    #[test]
    fn num_norm_leaves_ambiguous_runs() {
        let n = |s: &str| num_norm(&norm(s));
        // 1 字の漢数字は単位の前だけ（言葉の中の字は残す）
        assert_eq!(n("二酸化炭素"), "二酸化炭素");
        assert_eq!(n("五角にごはん"), "五角にごはん");
        assert_eq!(n("一緒に"), "一緒に");
        assert_eq!(n("三分"), "3分");
        // 「二三日」（2、3 日）は決めかねる
        assert_eq!(n("二三日"), "二三日");
        // 「万」だけ・決まりに合わない並びは残す
        assert_eq!(n("万が一"), "万が一");
        assert_eq!(n("万全"), "万全");
        assert_eq!(n("二三十"), "二三十");
        assert_eq!(n("十十"), "十十");
        assert_eq!(n("百千"), "百千");
        assert_eq!(n("二万三万"), "二万三万");
        assert_eq!(n("十15"), "十15");
        assert_eq!(n("12千"), "12千");
        // 数字だけ・ほかの字はそのまま
        assert_eq!(n("1000をこえたら"), "1000をこえたら");
        assert_eq!(n("ルナおはよう"), "るなおはよう");
        assert_eq!(n("12:345"), "12:345");
    }

    #[test]
    fn raw_flags_number_spelling_normalized_does_not() {
        let s = score_text(
            "23時になったら教えてくれる？",
            "二十三時になったら教えてくれる",
        );
        assert_eq!((s.raw.edits, s.raw.ref_len), (3, 14));
        assert_eq!((s.norm.edits, s.norm.ref_len), (0, 14));
        assert_eq!(s.raw_spans[0].cat, Cat::Number);
        assert!(s.spans.is_empty());
        assert_eq!(s.norm_heard, "23時になったら教えてくれる");
        // 本当に違う数・抜けた数は揃えたあとも数の誤り
        let s = score_text("23時になったら教えて", "二十時になったら教えて");
        assert_eq!(s.norm.edits, 1);
        assert_eq!(
            s.spans.iter().map(|x| x.cat).collect::<Vec<_>>(),
            [Cat::Number]
        );
        let s = score_text("タイマー5分でお願い", "タイマー分でお願い");
        assert_eq!(
            s.spans.iter().map(|x| x.cat).collect::<Vec<_>>(),
            [Cat::Number]
        );
        // 数の書き分けは消え、残りの違いはほかの種類で数える
        let s = score_text(
            "二酸化炭素が1000を超えたら教えて",
            "二酸化炭素が千こえてたら教えて",
        );
        assert!(s.norm.edits < s.raw.edits, "{s:?}");
        assert!(s.spans.iter().all(|x| x.cat != Cat::Number), "{s:?}");
        assert!(s.raw_spans.iter().any(|x| x.cat == Cat::Number), "{s:?}");
    }

    #[test]
    fn cer_math() {
        let s = score_text("ルナ、明日の天気おしえて", "るな明日の天気おしえて");
        assert_eq!((s.raw.edits, s.raw.ref_len), (0, 11));
        assert_eq!(s.norm, s.raw);
        assert_eq!(s.cer(), 0.0);
        // 「を」が入り「おしえて」が「教えて」に
        let s = score_text("ルナ、明日の天気おしえて", "ルナ明日の天気を教えて");
        assert_eq!(s.raw.ref_len, 11);
        assert_eq!(s.raw.edits, 2);
        assert_eq!(s.norm.edits, 2);
        // 「あした」と書いてもよい（揃える前もあとも）
        assert_eq!(score_text("明日の予定", "あしたの予定").raw.edits, 0);
        assert_eq!(score_text("今日の予定", "きょうの予定").raw.edits, 0);
        assert_eq!(score_text("今日の予定", "きょうの予定").norm.edits, 0);
        // 聞き取れない（空）は全部の字の抜け
        let e = score_text("ちょっと待って", "");
        assert_eq!((e.raw.edits, e.raw.ref_len, e.cer()), (7, 7, 1.0));
        assert_eq!(
            e.spans.iter().map(|s| s.cat).collect::<Vec<_>>(),
            [Cat::Deletion]
        );
    }

    #[test]
    fn align_ops_and_distance() {
        let r: Vec<char> = "abcd".chars().collect();
        let h: Vec<char> = "axd".chars().collect();
        let ops = align(&r, &h);
        assert_eq!(edits(&ops), 2);
        assert_eq!(
            ops.iter().filter(|o| matches!(o, Op::Same(_))).count(),
            2,
            "{ops:?}"
        );
        assert_eq!(edits(&align(&[], &['a', 'b'])), 2);
    }

    fn cats(reference: &str, heard: &str) -> Vec<Cat> {
        score_text(reference, heard)
            .spans
            .iter()
            .map(|s| s.cat)
            .collect()
    }

    #[test]
    fn categories_heuristic() {
        // 名前
        assert_eq!(
            cats("コハクにご飯あげたよ", "小白にご飯あげたよ"),
            [Cat::Proper]
        );
        assert_eq!(
            cats("Claudeの依頼キャンセル", "クロードの依頼キャンセル"),
            [Cat::Proper]
        );
        // 数: 数字と漢数字の書き分けは、揃える前は数の誤り・揃えたあとは誤りにしない
        let w = score_text(
            "14時から打ち合わせが入ってるよね",
            "十四時から打ち合わせが入ってるよね",
        );
        assert_eq!(
            w.raw_spans.iter().map(|s| s.cat).collect::<Vec<_>>(),
            [Cat::Number]
        );
        assert_eq!(w.raw.edits, 2);
        assert!(w.spans.is_empty() && w.norm.edits == 0, "{w:?}");
        assert_eq!(
            cats(
                "14時から打ち合わせが入ってるよね",
                "十三時から打ち合わせが入ってるよね"
            ),
            [Cat::Number]
        );
        assert_eq!(
            cats(
                "部屋の温度って26度くらいだよね",
                "部屋の温度って25度くらいだよね"
            ),
            [Cat::Number]
        );
        // 終わり方
        assert_eq!(
            cats("今日って雨降るかな", "今日って雨降るかも"),
            [Cat::Ending]
        );
        assert_eq!(cats("ちょっと待って", "ちょっと待"), [Cat::Ending]);
        // 助詞（1 字）
        assert_eq!(
            cats("コハクにご飯あげたよ", "コハクにご飯をあげたよ"),
            [Cat::Particle]
        );
        assert_eq!(
            cats(
                "音楽ちょっと小さくしてくれる",
                "音楽ちょっと小さくしてくれる"
            ),
            []
        );
        assert_eq!(
            cats(
                "明日の予定って何時からだっけ",
                "明日が予定って何時からだっけ"
            ),
            [Cat::Particle]
        );
        // 抜け（2 字以上、ほかに当たらない）
        assert_eq!(cats("やっぱりやめとく", "やめとく"), [Cat::Deletion]);
        // ほか
        assert_eq!(
            cats("電気消しておいてくれる", "電機消しておいてくれる"),
            [Cat::Other]
        );
        // 1 文に 2 つ
        let c = cats("ルナ、今日の予定おしえて", "ルノア今日予定おしえて");
        assert_eq!(c, [Cat::Proper, Cat::Particle]);
    }

    #[test]
    fn trim_keeps_speech_and_margin() {
        let v = speech();
        let (a, b) = trim_silence(&v, RATE);
        let m = (RATE as u64 * TRIM_MARGIN_MS / 1000) as usize;
        let s0 = (RATE as usize) * 600 / 1000;
        let s1 = s0 + (RATE as usize) * 800 / 1000;
        assert!(a <= s0 && a + m + 320 >= s0, "{a}");
        assert!(b >= s1 && b <= s1 + m + 320, "{b}");
        // すべて 0・短すぎるものは全部残す
        assert_eq!(trim_silence(&[0; 4000], RATE), (0, 4000));
        assert_eq!(trim_silence(&[1, 2], RATE), (0, 2));
    }

    #[test]
    fn session_name_and_default_root() {
        // 2026-11-16 12:34 UTC = 21:34 JST
        let t = 1_794_832_440;
        assert_eq!(session_name(t, 9 * 3600), "2026-11-16-2134");
        let env = |m: &'static [(&'static str, &'static str)]| {
            move |k: &str| m.iter().find(|(a, _)| *a == k).map(|(_, v)| v.to_string())
        };
        let nogit = "/nonexistent-dc-asr";
        assert_eq!(
            default_root(env(&[("DC_TRIAL", "/nonexistent-dc-asr/a"), ("T", "/x")])).unwrap(),
            PathBuf::from(nogit).join("a/asr-eval")
        );
        assert_eq!(
            default_root(env(&[("T", "/nonexistent-dc-asr/t")])).unwrap(),
            PathBuf::from(nogit).join("t/asr-eval")
        );
        assert_eq!(
            default_root(env(&[("HOME", "/nonexistent-dc-asr/h")])).unwrap(),
            PathBuf::from(nogit).join("h/desk-companion-proto-trial/asr-eval")
        );
        assert!(default_root(env(&[])).is_err());
        // git の作業木の中は既定にしない（この試験はリポジトリの中で動く）
        let here = env!("CARGO_MANIFEST_DIR");
        assert!(inside_git(Path::new(here)).is_some());
        let r = default_root(move |k: &str| (k == "DC_TRIAL").then(|| here.to_string()));
        assert!(r.is_err(), "{r:?}");
    }

    #[test]
    fn keep_redo_skip_state_machine() {
        let d = tmp("sm");
        let dir = new_session_dir(&d, "s").unwrap();
        let cfg = SessionCfg {
            items: vec![
                "ルナ".into(),
                "ちょっと待って".into(),
                "やっぱりやめとく".into(),
                "うん".into(),
            ],
            freeform: false,
            max_ms: MAX_RECORD_MS,
        };
        let mut rec = FakeRec::new(vec![speech()]);
        // 1: 録る→止める→r→録る→止める→残す / 2: 前に s / 3: 録る→止める→s / 4: 変な入力→録る→止める→残す
        let input = lines(&[
            "", "", "r", "", "", "", "s", "", "", "s", "x", "", "", "?", "",
        ]);
        let mut out = Vec::new();
        let sum = record_session(&dir, &cfg, &mut rec, &input, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(
            sum,
            Summary {
                kept: 2,
                skipped: 2,
                redone: 1,
                capped: 0,
                silent: 0,
                quit_early: false
            },
            "{text}"
        );
        assert_eq!(rec.starts, 4);
        assert!(text.contains("［1/4］ 「ルナ」") && text.contains("録り直す"));
        assert!(text.contains("Enter・s・q のどれか") && text.contains("Enter・r・s のどれか"));
        let (e, bad) = read_manifest(&dir).unwrap();
        assert_eq!(bad, 0);
        assert_eq!(e.len(), 4);
        assert_eq!(
            (e[0].status, e[0].redone, e[0].wav.as_deref()),
            (Status::Kept, 1, Some("01.wav"))
        );
        assert_eq!((e[1].status, e[1].wav.as_deref()), (Status::Skipped, None));
        assert_eq!(
            (e[2].status, e[2].reference.as_str()),
            (Status::Skipped, "やっぱりやめとく")
        );
        assert_eq!(
            (e[3].status, e[3].wav.as_deref()),
            (Status::Kept, Some("04.wav"))
        );
        assert!(e[0].ms > 800 && e[0].ms < 1500, "{}", e[0].ms);
        assert!(!dir.join("02.wav").exists() && !dir.join("03.wav").exists());
        // 前後の静かな間を落として残す
        let a = parse_wav16(&std::fs::read(dir.join("01.wav")).unwrap()).unwrap();
        assert_eq!(a.sample_rate(), RATE);
        assert!(a.samples().len() < speech().len());
        #[cfg(unix)]
        {
            assert_eq!(mode(&dir), 0o700);
            for f in ["01.wav", "04.wav", MANIFEST] {
                assert_eq!(mode(&dir.join(f)), 0o600, "{f}");
            }
        }
        // 書いたのは置き場の中だけ（一時の名前も残さない）
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["01.wav", "04.wav", MANIFEST]);
        let top: Vec<_> = std::fs::read_dir(&d).unwrap().collect();
        assert_eq!(top.len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn quit_and_closed_input_keep_what_was_saved() {
        let d = tmp("quit");
        let dir = new_session_dir(&d, "s").unwrap();
        let cfg = SessionCfg {
            items: vec!["ルナ".into(), "うん".into(), "はい".into()],
            ..SessionCfg::default()
        };
        let mut rec = FakeRec::new(vec![speech()]);
        let sum = record_session(
            &dir,
            &cfg,
            &mut rec,
            &lines(&["", "", "", "q"]),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!((sum.kept, sum.quit_early), (1, true));
        // 録っている途中で入力が尽きたら、その音は残さない
        let dir2 = new_session_dir(&d, "s").unwrap();
        assert!(dir2.ends_with("s-2"));
        let (tx, rx) = channel();
        tx.send(String::new()).unwrap();
        drop(tx);
        let mut rec = FakeRec::new(vec![speech()]);
        let sum = record_session(&dir2, &cfg, &mut rec, &rx, &mut Vec::new()).unwrap();
        assert_eq!((sum.kept, sum.quit_early), (0, true));
        assert!(!dir2.join(MANIFEST).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cap_and_silent_and_resample() {
        let d = tmp("cap");
        let dir = new_session_dir(&d, "s").unwrap();
        let cfg = SessionCfg {
            items: vec!["ルナ".into(), "うん".into()],
            freeform: false,
            max_ms: 1000,
        };
        // 1: 48 kHz で上限より長い（止める Enter は要らない）/ 2: すべて 0
        let mut long = tone(48_000, 3000, 6000);
        long.extend(quiet(48_000, 100));
        let mut rec = FakeRec::new(vec![long, vec![0; 24_000]]);
        rec.rate = 48_000;
        let mut out = Vec::new();
        let sum = record_session(
            &dir,
            &cfg,
            &mut rec,
            &lines(&["", "", "", "", ""]),
            &mut out,
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!((sum.kept, sum.capped, sum.silent), (2, 1, 1), "{text}");
        assert!(text.contains("上限で止めた") && text.contains("マイクの許可"));
        let (e, _) = read_manifest(&dir).unwrap();
        assert!(e[0].capped && !e[1].capped);
        let a = parse_wav16(&std::fs::read(dir.join("01.wav")).unwrap()).unwrap();
        assert_eq!(a.sample_rate(), RATE);
        assert!(
            (990..=1010).contains(&a.duration_ms()),
            "{}",
            a.duration_ms()
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn freeform_takes_typed_reference() {
        let d = tmp("free");
        let dir = new_session_dir(&d, "s").unwrap();
        let cfg = SessionCfg {
            freeform: true,
            ..SessionCfg::default()
        };
        let mut rec = FakeRec::new(vec![speech()]);
        // 1: 録る→止める→（空はもう一度）→文→残す / 2: 録る→止める→文→r→録る→止める→文→残す / 3: s / q
        let input = lines(&[
            "",
            "",
            "",
            "ルナ、電気つけて",
            "",
            "",
            "",
            "最初の文",
            "r",
            "",
            "",
            "今日の天気は？",
            "",
            "s",
            "q",
        ]);
        let mut out = Vec::new();
        let sum = record_session(&dir, &cfg, &mut rec, &input, &mut out).unwrap();
        assert_eq!(
            (sum.kept, sum.skipped, sum.redone, sum.quit_early),
            (2, 1, 1, false)
        );
        let (e, _) = read_manifest(&dir).unwrap();
        assert_eq!(e.len(), 3);
        assert_eq!(
            (e[0].reference.as_str(), e[0].wav.as_deref(), e[0].freeform),
            ("ルナ、電気つけて", Some("free-01.wav"), true)
        );
        assert_eq!(
            (e[1].reference.as_str(), e[1].redone),
            ("今日の天気は？", 1)
        );
        assert_eq!(e[2].status, Status::Skipped);
        // 打った文と WAV でそのまま採点できる
        let mut tr = Fake(
            vec![
                Heard::Text("ルナ電気つけて".into()),
                Heard::Text("今日の天気は".into()),
            ],
            0,
        );
        let rep = score_session(&dir, &mut tr).unwrap();
        assert_eq!(rep.overall_cer(), Some(0.0));
        let _ = std::fs::remove_dir_all(&d);
    }

    struct Fake(Vec<Heard>, usize);
    impl Transcribe for Fake {
        fn transcribe(&mut self, mut audio: AudioBuffer) -> (Heard, u128) {
            assert_eq!(audio.sample_rate(), RATE);
            audio.wipe();
            let h = self.0[self.1 % self.0.len()].clone();
            self.1 += 1;
            (h, 42)
        }
    }

    #[test]
    fn score_only_on_fixtures() {
        let d = tmp("score");
        let dir = new_session_dir(&d, "s").unwrap();
        let wav = encode_wav16(&AudioBuffer::new(RATE, tone(RATE, 500, 5000)));
        for (i, r) in [
            (1, "ルナ、明日の天気おしえて"),
            (2, "コハクにご飯あげたよ"),
            (4, "14時から打ち合わせ"),
            (5, "ちょっと待って"),
        ] {
            let name = format!("{i:02}.wav");
            write_private(&dir.join(&name), &wav).unwrap();
            append_entry(
                &dir,
                &Entry {
                    index: i,
                    wav: Some(name),
                    reference: r.into(),
                    status: Status::Kept,
                    redone: 0,
                    capped: false,
                    freeform: false,
                    ms: 500,
                },
            )
            .unwrap();
        }
        append_entry(
            &dir,
            &Entry {
                index: 3,
                wav: None,
                reference: "うん".into(),
                status: Status::Skipped,
                redone: 0,
                capped: false,
                freeform: false,
                ms: 0,
            },
        )
        .unwrap();
        // 読めない WAV と壊れた行
        append_entry(
            &dir,
            &Entry {
                index: 6,
                wav: Some("missing.wav".into()),
                reference: "はい".into(),
                status: Status::Kept,
                redone: 0,
                capped: false,
                freeform: false,
                ms: 1,
            },
        )
        .unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join(MANIFEST))
            .unwrap()
            .write_all(b"{oops\n")
            .unwrap();
        let mut tr = Fake(
            vec![
                Heard::Text("るな、明日の天気教えて".into()),
                Heard::Text("小白にご飯あげたよ".into()),
                Heard::TimedOut,
                Heard::NotRecognized,
            ],
            0,
        );
        let rep = score_session(&dir, &mut tr).unwrap();
        assert_eq!(rep.rows.len(), 4);
        assert_eq!(
            (
                rep.skipped,
                rep.timed_out(),
                rep.not_recognized(),
                rep.bad_lines
            ),
            (1, 1, 1, 1)
        );
        assert_eq!(rep.unreadable, ["missing.wav"]);
        // 1: 「おし」→「教」で 2 字（11 字）、2: 「こはく」→「小白」で 3 字（10 字）、5: 全部抜け 7 字（7 字）。4 は時間切れで数えない
        let e: Vec<usize> = rep
            .rows
            .iter()
            .filter_map(|r| r.score.as_ref().map(|s| s.raw.edits))
            .collect();
        assert_eq!(e, [2, 3, 7]);
        let o = rep.overall_cer().unwrap();
        assert!((o - 12.0 / 28.0).abs() < 1e-9, "{o}");
        let m = rep.mean_cer().unwrap();
        assert!(
            (m - (2.0 / 11.0 + 3.0 / 10.0 + 1.0) / 3.0).abs() < 1e-9,
            "{m}"
        );
        let c: std::collections::HashMap<Cat, usize> = rep.categories().into_iter().collect();
        assert_eq!(
            (
                c[&Cat::Proper],
                c[&Cat::Number],
                c[&Cat::Ending],
                c[&Cat::Particle],
                c[&Cat::Deletion],
                c[&Cat::Other]
            ),
            (1, 0, 1, 0, 1, 0)
        );
        let txt = rep.render();
        assert!(
            txt.contains("[ 1] 字の誤り 素 18.2%（2/11）・揃え 18.2%（2/11）"),
            "{txt}"
        );
        assert_eq!(rep.raw_overall_cer(), rep.overall_cer());
        assert!(
            txt.contains("聞いた: 「小白にご飯あげたよ」") && txt.contains("名前「こはく→小白」"),
            "{txt}"
        );
        assert!(
            txt.contains("[ 4] 時間切れ") && txt.contains("（聞き取れない）"),
            "{txt}"
        );
        assert!(txt.contains("まとめ: 残した 4（採点 3）・飛ばした 1・時間切れ 1・聞き取れない 1・WAV を読めない 1"), "{txt}");
        assert!(
            txt.contains("字の誤り（CER・揃える前（素））: 全体 42.9%（12/28 字）")
                && txt.contains("字の誤り（CER・数字などを揃えたあと）: 全体 42.9%（12/28 字）"),
            "{txt}"
        );
        assert!(
            txt.contains("名前 1・数 0・終わり方 1・助詞 0・抜け 1・ほか 0"),
            "{txt}"
        );
        let (a, b) = write_report(&dir, &rep).unwrap();
        let j = std::fs::read_to_string(&b).unwrap();
        assert_eq!(j.lines().count(), 4);
        assert!(j.contains(r#""status":"timed_out""#) && j.contains(r#""cat":"proper""#));
        assert!(
            j.contains(r#""cer_raw":0.182"#)
                && j.contains(r#""cer_norm":0.182"#)
                && j.contains(r#""errors_raw":"#)
                && j.contains(r#""heard_norm":"#),
            "{j}"
        );
        #[cfg(unix)]
        {
            assert_eq!(mode(&a), 0o600);
            assert_eq!(mode(&b), 0o600);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn manifest_roundtrip_last_line_wins() {
        let e = Entry {
            index: 7,
            wav: Some("07.wav".into()),
            reference: "「引用」と\"記号\"".into(),
            status: Status::Kept,
            redone: 2,
            capped: true,
            freeform: false,
            ms: 1234,
        };
        assert_eq!(Entry::from_json(&e.to_json()), Some(e.clone()));
        let d = tmp("mf");
        append_entry(
            &d,
            &Entry {
                status: Status::Skipped,
                wav: None,
                ..e.clone()
            },
        )
        .unwrap();
        append_entry(&d, &e).unwrap();
        let (v, _) = read_manifest(&d).unwrap();
        assert_eq!(v, [e]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 送らない: この道具の中にネット・子の処理・LLM の呼び出しが無い
    #[test]
    fn no_network_no_upload() {
        let lib = include_str!("asr_eval.rs");
        let bin = include_str!("bin/companion/asr_eval.rs");
        let code = |s: &'static str| s.split("#[cfg(test)]").next().unwrap();
        for src in [code(lib), code(bin)] {
            for bad in [
                "TcpStream",
                "UdpSocket",
                "std::net",
                "http",
                "Command::new",
                "llm::",
                "curl",
                "reqwest",
            ] {
                assert!(!src.contains(bad), "{bad}");
            }
        }
    }

    // ───── r162 の追い: 名前の読み（3 つめの数） ─────

    #[test]
    fn alias_norm_is_conservative() {
        assert_eq!(alias_norm("claudeにたのんで"), "くろどにたのんで");
        assert_eq!(alias_norm("macのぶるとぅすで"), "まっくのぶるとぅすで");
        assert_eq!(alias_norm("gemini"), "じぇみに");
        assert_eq!(alias_norm("Claude"), "くろど");
        // ひと続きの英字の一部・かなの側は変えない
        assert_eq!(alias_norm("macbook"), "macbook");
        assert_eq!(alias_norm("imac"), "imac");
        assert_eq!(alias_norm("claudecode"), "claudecode");
        assert_eq!(alias_norm("まっくら"), "まっくら");
        assert_eq!(alias_norm("iphone"), "iphone");
    }

    #[test]
    fn aliases_count_readings_as_right_but_not_real_misses() {
        // Claude と クロード は同じ（読みを揃えたあと）。揃える前・数字を揃えたあとは今までどおり誤り
        let s = score_text(
            "Claudeに頼んで、この資料まとめておいて",
            "クロードに頼んで、この資料まとめておいて",
        );
        assert_eq!(s.alias.edits, 0);
        assert!(s.norm.edits > 0 && s.raw.edits > 0);
        assert!(s.alias_spans.is_empty());
        assert!(
            s.spans.iter().any(|sp| sp.cat == Cat::Proper),
            "{:?}",
            s.spans
        );
        // 聞いた文が英字でも同じ
        assert_eq!(score_text("クロードの依頼", "Claudeの依頼").alias.edits, 0);
        // Mac と マック
        let s = score_text(
            "Macのブルートゥースで拾えないの？",
            "マックのブルートゥースで拾えないの?",
        );
        assert_eq!(s.alias.edits, 0);
        // Gemini と ゼミ は違う（読みが違う）。名前の誤りのまま
        let s = score_text("Geminiに調べてもらって", "ゼミに調べてもらって");
        assert!(s.alias.edits > 0);
        assert!(
            s.alias_spans.iter().any(|sp| sp.cat == Cat::Proper),
            "{:?}",
            s.alias_spans
        );
        assert_eq!(score_text("Geminiに", "ジェミニに").alias.edits, 0);
        // クロード と コード は違う（本当の聞き違いを隠さない）
        let s = score_text("Claudeの依頼キャンセル", "コードの依頼キャンセル");
        assert!(s.alias.edits > 0);
        assert!(s.alias_spans.iter().any(|sp| sp.cat == Cat::Proper));
        // 英字の名前が無い文は、読みを揃えても数字を揃えたあとと同じ
        let s = score_text("14時から打ち合わせ", "十四時から打ち合わせ");
        assert_eq!((s.alias, s.alias_spans.clone()), (s.norm, s.spans.clone()));
    }

    #[test]
    fn report_has_three_cers_retries_and_latency() {
        let row = |i: usize, r: &str, h: &str, ms: u128, retry: Option<RetryInfo>| Row {
            index: i,
            wav: format!("{i:02}.wav"),
            reference: r.into(),
            heard: Heard::Text(h.into()),
            ms,
            score: Some(score_text(r, h)),
            retry,
        };
        let rep = Report {
            rows: vec![
                row(1, "Claudeの依頼", "クロードの依頼", 10, None),
                row(
                    2,
                    "ルナ",
                    "ルナ",
                    30,
                    Some(RetryInfo::Used {
                        first: "るの".into(),
                    }),
                ),
                row(
                    3,
                    "うん",
                    "うん",
                    20,
                    Some(RetryInfo::Unused {
                        retried: "うん".into(),
                    }),
                ),
            ],
            ..Report::default()
        };
        assert!(rep.overall(Kind::Raw).unwrap() > 0.0);
        assert_eq!(rep.overall(Kind::Alias), Some(0.0));
        assert_eq!(rep.retries(), (2, 1));
        assert_eq!(rep.latency(), Some((20, 30)));
        let t = rep.render();
        assert!(
            t.contains("字の誤り（CER・名前の読みも揃えたあと）: 全体 0.0%"),
            "{t}"
        );
        assert!(t.contains("聞き直し 2 回（使った 1）"), "{t}");
        assert!(
            t.contains("（聞き直した文を使った。最初の文「るの」）"),
            "{t}"
        );
        let j = rep.jsonl();
        assert!(
            j.contains("\"retry\":{\"first\":\"るの\",\"used\":true}"),
            "{j}"
        );
        assert!(j.contains("\"errors_alias\":[]"), "{j}");
    }

    /// r162 の追い 3: 別に動かした聞き取りの文（JSONL）で、Haas と同じ採点をする。WAV は読まない
    #[test]
    fn score_from_hyps_matches_score_session() {
        let (h, bad) = read_hyps(
            "{\"id\":1,\"hyp\":\" ルナ、明日の天気教えて\",\"ms\":12.6}\n\
             {\"id\":\"2\",\"hyp\":\"\"}\n\
             not json\n\
             {\"id\":\"x\",\"hyp\":\"a\"}\n\
             {\"hyp\":\"no id\"}\n\
             {\"id\":4,\"hyp\":\"first\"}\n\
             {\"id\":4,\"hyp\":\"14時から打ち合わせ\",\"ms\":7}\n",
        );
        assert_eq!(bad, 3);
        assert_eq!(h.len(), 3);
        assert_eq!(h[&1], ("ルナ、明日の天気教えて".to_string(), 13));
        assert_eq!(h[&2], (String::new(), 0));
        assert_eq!(h[&4].0, "14時から打ち合わせ", "後ろの行が勝つ");
        let d = tmp("hyps");
        let dir = new_session_dir(&d, "s").unwrap();
        for (i, r, kept) in [
            (1, "ルナ、明日の天気おしえて", true),
            (2, "コハク", true),
            (3, "飛ばした", false),
            (4, "14時から打ち合わせ", true),
            (5, "文が無い", true),
        ] {
            let e = Entry {
                index: i,
                // WAV は無くてよい（読まない）
                wav: kept.then(|| format!("{i:02}.wav")),
                reference: r.into(),
                status: if kept { Status::Kept } else { Status::Skipped },
                redone: 0,
                capped: false,
                freeform: false,
                ms: 500,
            };
            append_entry(&dir, &e).unwrap();
        }
        let rep = score_from_hyps(&dir, &h).unwrap();
        assert_eq!(rep.rows.len(), 3);
        assert_eq!(rep.skipped, 1);
        assert_eq!(
            rep.unreadable,
            vec!["05.wav（聞き取りの文が無い）".to_string()]
        );
        assert_eq!(
            rep.rows[0].heard,
            Heard::Text("ルナ、明日の天気教えて".into())
        );
        assert_eq!(rep.rows[0].ms, 13);
        assert_eq!(rep.rows[1].heard, Heard::NotRecognized);
        // 同じ文なら score_session と同じ数になる
        let a = rep.rows[0].score.as_ref().unwrap();
        let b = score_text("ルナ、明日の天気おしえて", "ルナ、明日の天気教えて");
        assert_eq!(a, &b);
        assert_eq!(rep.rows[1].score.as_ref().unwrap().cer(), 1.0);
        assert_eq!(rep.rows[2].score.as_ref().unwrap().cer(), 0.0);
        assert!(rep.rows.iter().all(|r| r.retry.is_none()));
        let _ = std::fs::remove_dir_all(&d);
    }
}
