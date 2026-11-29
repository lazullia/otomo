//! r158: 声や打った文で、短い作業を Claude Code か Gemini（agy）に頼む（`--task-ask`、既定オフ）。
//!
//! 調べもの（r81 の `delegate.rs`・`--delegate-search`）とは別のもの。あちらは Web の検索の言葉を渡して結果をその場で話す。
//! こちらは頼みの文を「作業の札」（job）にして置き場（`--task-queue DIR`）に置くだけで、実際に CLI を動かすのは
//! 別の常駐（`task-runner`、crate `desk_companion_task`）。結果は inbox（r18）に届き、いつもの知らせとして話す。
//!
//! 流れ:
//! 1. 「Claudeに〇〇頼んで」「Geminiに〜調べてもらって」「agyに〜して」のように、頼む先の名前・に/へ/で・頼みの中身・
//!    頼みの言い方（`DROP_TAILS`・`KEEP_TAILS`・`VERB_TAILS`）で終わる文だけを頼みとみなす（[`intent`]）。
//!    「Claude便利だよね」「Geminiって何」のような話題は頼みではない（普段どおり LLM が答える）
//! 2. 「〇〇って、Claudeに頼むね。いい？」と聞き返す。`confirm_ms` 以内の答えが「うん」「いいよ」など（`YES`）なら札を書く。
//!    「やめて」など（`NO`）ならやめる。どちらでもなければ 1 度だけ聞き直し、それでも分からなければやめる。時間が過ぎたらやめる
//! 3. 札は 1 件 1 ファイルの JSON（0600。`run::open_private`）。中身は id・時刻・頼む先・短い題・頼みの文だけ
//!    （声・記憶・予定・メール・設定・記録は入れない）
//!
//! 4. 止める: 「さっきの依頼やめて」「Claudeの依頼キャンセル」「Geminiの頼み止めて」のように、依頼・頼み（と名前）と
//!    止める言い方だけでできた文（[`cancel_intent`]。「やめて」だけ・頼みの文・関係ない話はとらない）なら、置き場の
//!    動いている札（`{id}.running`）を先に、無ければいちばん新しい待ちの札（`{id}.json`）に `{id}.cancel`（0600）を置き、
//!    「止めるね。」と返す（止まったとは言わない。止めるのは task-runner）。名前を言ったらその頼む先の札だけを見る。
//!    無ければ札を置かずに「今は止める依頼はないよ。」。聞き返しの最中の「やめて」「キャンセル」だけは、今までどおり聞き返しをやめるだけ
//!
//! 5. 様子を聞く: 「作業どうなってる？」「Claudeに頼んだやつ終わった？」「頼んだ作業の進み具合は？」のように、
//!    作業・依頼・頼み（と名前）と様子を聞く言い方だけでできた文（[`status_intent`]）なら、置き場の札を読んで一言で答える
//!    （[`status_text`]。動いている作業の件名とかかっている時間・待ちの数。何も無ければ、ここ数時間で最後に終わった作業の結末）。
//!    札にも置き場にも書かない。聞き返しの最中に聞かれても、聞き返しはそのまま続ける
//!
//! 記録には頼みの文を書かない（id・頼む先・字数・答えの種類・書けたかだけ）。この頼みのやり取りは記憶の会話にも入れない。
use std::path::{Path, PathBuf};

use crate::wake::{norm_map, normalize};

/// 頼みの文の長さの上限（字）。これより長い文は「短くして」と返して札を書かない
pub const MAX_REQUEST_CHARS: usize = 1000;
/// 頼みの中身の最低の長さ（揃えた字数。頼みの言い方の分を除く）。これより短ければ頼みとみなさない
pub const MIN_CORE_CHARS: usize = 2;
/// 聞き返しの答えを待つ時間の既定（秒）と、引数で選べる幅
pub const CONFIRM_S_DEFAULT: u64 = 60;
pub const CONFIRM_S_MIN: u64 = 10;
pub const CONFIRM_S_MAX: u64 = 600;
/// 置き場にまだ拾われていない札がこれだけあれば、新しく書かない（安い前の確かめ。回数の上限は task-runner が守る）
pub const MAX_PENDING_JOBS: usize = 3;
/// 札の短い題の長さ（字）
pub const TITLE_CHARS: usize = 24;
/// 聞き返しで読み上げる頼みの長さ（字）
pub const SAY_CHARS: usize = 30;

pub const ENQUEUED: &str = "頼んだよ。終わったら教えるね。";
pub const CANCELLED: &str = "わかった、やめとくね。";
pub const WRITE_FAILED: &str = "ごめんね、今はうまく頼めなかった。";
pub const BUSY: &str = "今は頼みごとがたまってるから、あとでまた言ってね。";
pub const TOO_LONG: &str = "ちょっと長すぎるから、短くして言ってね。";
pub const CANCEL_REQUESTED: &str = "止めるね。";
pub const CANCEL_NONE: &str = "今は止める依頼はないよ。";
/// 止める頼みの文の長さの上限（揃えた字数。これより長ければ止める頼みとみなさない）
pub const MAX_CANCEL_CHARS: usize = 40;
/// 止める札の拡張子（task-runner の `CANCEL_EXT` と同じ）
pub const CANCEL_EXT: &str = "cancel";

/// 頼む先
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// Claude Code（`claude -p`）
    Claude,
    /// Gemini（Antigravity の `agy -p --sandbox`）
    Agy,
}

impl Target {
    /// 札の `target` の値
    pub fn key(self) -> &'static str {
        match self {
            Target::Claude => "claude",
            Target::Agy => "agy",
        }
    }
    /// 声で言う名前
    pub fn say(self) -> &'static str {
        match self {
            Target::Claude => "Claude",
            Target::Agy => "Gemini",
        }
    }
}

/// 頼む先の呼び方（揃えてから照合する。長いものから試す）
const TARGETS: &[(&str, Target)] = &[
    ("Claude Code", Target::Claude),
    ("クロードコード", Target::Claude),
    ("Claude", Target::Claude),
    ("クロード", Target::Claude),
    ("Antigravity", Target::Agy),
    ("アンチグラビティ", Target::Agy),
    ("Gemini", Target::Agy),
    ("ジェミニ", Target::Agy),
    ("agy", Target::Agy),
];
/// 名前の後に付いてもよい呼び方
const HONORIFICS: &[&str] = &["さん", "くん", "ちゃん"];
/// 名前のすぐ後の助詞（これが無ければ頼みではない。「Claude便利」「Geminiって」をはじく）
const PARTICLES: &[char] = &['に', 'へ', 'で'];
/// 助詞「に」の後がこれなら話題（「Claudeについて」「Geminiに比べて」）
const NI_TOPIC: &[&str] = &[
    "ついて",
    "関して",
    "かんして",
    "対して",
    "たいして",
    "比べて",
    "くらべて",
    "よると",
    "よれば",
    "似て",
    "にて",
    "とって",
];
/// 助詞「で」の後がこの字なら話題（「Claudeでも」「Geminiでは」「Claudeです」「Claudeでしょ」）
const DE_TOPIC: &[char] = &['も', 'は', 'す', 'し'];

/// 頼みの言い方のうち、中身に残さないもの（「〇〇頼んで」→「〇〇」）
const DROP_TAILS: &[&str] = &[
    "頼んでおいて",
    "頼んどいて",
    "お願いしたい",
    "おねがいしたい",
    "頼みたい",
    "たのみたい",
    "頼んで",
    "頼む",
    "たのんでおいて",
    "たのんどいて",
    "たのんで",
    "たのむ",
    "お願いしておいて",
    "お願いしといて",
    "お願いして",
    "お願いできる",
    "お願い",
    "おねがいしておいて",
    "おねがいして",
    "おねがいできる",
    "おねがい",
    "任せて",
    "まかせて",
];
/// 頼みの言い方のうち、頭の「て」「で」だけ中身に残すもの（「天気調べてもらって」→「天気調べて」）
const KEEP_TAILS: &[&str] = &[
    "てもらって",
    "でもらって",
    "てもらえる",
    "でもらえる",
    "てもらえない",
    "でもらえない",
    "てもらおう",
    "でもらおう",
    "てもらいたい",
    "でもらいたい",
];
/// 頼みの言い方のうち、そのまま中身に残す動詞（「README要約して」）
const VERB_TAILS: &[&str] = &[
    "調べさせて",
    "やらせて",
    "調べて",
    "しらべて",
    "探して",
    "さがして",
    "まとめて",
    "考えて",
    "かんがえて",
    "読んで",
    "よんで",
    "見て",
    "やって",
    "して",
];
/// 頼みの言い方の後に付いてもよい言葉（2 つまで外して試す）
const ENDINGS: &[&str] = &[
    "ください",
    "くれる",
    "くれない",
    "くれ",
    "ちょうだい",
    "ほしい",
    "おいて",
    "といて",
    "みて",
    "ね",
    "よ",
    "な",
    "か",
];
/// 頭の言いよどみ・呼びかけ（頼みの中身に入れない）
const FILLERS: &[&str] = &[
    "ねえ",
    "あのね",
    "あの",
    "えっと",
    "じゃあ",
    "ちょっと",
    "ルナ",
];

/// 「頼んでいい？」への答え（揃えた文の丸ごとの一致）
pub const YES: &[&str] = &[
    "いいよ",
    "いいね",
    "いいです",
    "いいですよ",
    "はい",
    "うん",
    "うんいいよ",
    "ええ",
    "お願い",
    "おねがい",
    "お願いします",
    "おねがいします",
    "頼んで",
    "たのんで",
    "頼む",
    "やって",
    "そうして",
    "よろしく",
    "おk",
    "ok",
    "okay",
    "オッケー",
    "おっけ",
    "大丈夫",
    "だいじょうぶ",
];
pub const NO: &[&str] = &[
    "やめて",
    "やめよう",
    "やめとく",
    "やめとこう",
    "だめ",
    "ダメ",
    "キャンセル",
    "ちがう",
    "違う",
    "いい",
    "いいや",
    "いや",
    "いいえ",
    "ううん",
    "やっぱりいい",
    "やっぱりやめて",
    "なし",
    "まって",
    "待って",
    "ストップ",
];

/// 止める頼みの頭に付いてもよい言葉（いくつでも外す）
const CANCEL_LEADS: &[&str] = &[
    "ねえ",
    "あのね",
    "あの",
    "えっと",
    "じゃあ",
    "ちょっと",
    "ルナ",
    "やっぱり",
    "やっぱ",
    "ごめん",
    "ごめんね",
    "さっきの",
    "さっき",
    "この前の",
    "前の",
    "今の",
    "いまの",
    "その",
    "もう",
];
/// 名前と中身の間（「Claudeの依頼」「Claudeへの頼み」「Claudeに頼んだの」）
const CANCEL_JOINS: &[&str] = &["への", "にの", "の", "に", "へ"];
/// 止めるもの（名前が無ければ、`CANCEL_WORK` は使わない）
const CANCEL_NOUNS: &[&str] = &[
    "依頼したやつ",
    "依頼したの",
    "依頼",
    "頼みごと",
    "頼み",
    "たのみごと",
    "たのみ",
    "頼んだやつ",
    "頼んだこと",
    "頼んだ作業",
    "頼んだの",
    "たのんだやつ",
    "たのんだの",
    "お願いしたやつ",
    "お願いしたこと",
    "お願いしたの",
    "おねがいしたの",
];
/// 名前があるときだけ使える中身（「Claudeの作業止めて」。「作業やめて」だけは自分の作業のことかもしれない）
const CANCEL_WORK: &[&str] = &["作業"];
const CANCEL_PARTICLES: &[&str] = &["を", "は", "も"];
/// 止める言い方
const CANCEL_VERBS: &[&str] = &[
    "やめておいて",
    "やめといて",
    "やめて",
    "やめよう",
    "やめる",
    "やめ",
    "止めておいて",
    "止めといて",
    "止めて",
    "止めよう",
    "止める",
    "とめて",
    "とめよう",
    "キャンセルしておいて",
    "キャンセルしといて",
    "キャンセルして",
    "キャンセルする",
    "キャンセル",
    "中止して",
    "中止",
    "取り消して",
    "取り消し",
    "とりけして",
    "取りやめて",
    "とりやめて",
    "ストップして",
    "ストップ",
];

/// 止める頼み（頼む先を言ったときはその頼む先）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CancelAsk {
    pub target: Option<Target>,
}

/// `n` の `at` から `list` のどれかが合う終わりの位置（すべて）
fn match_any(n: &[char], at: &[usize], list: &[&str]) -> Vec<usize> {
    let mut v = Vec::new();
    for &i in at {
        for w in list {
            let w = chars(w);
            if starts_at(n, i, &w) {
                v.push(i + w.len());
            }
        }
    }
    v.sort_unstable();
    v.dedup();
    v
}

/// 聞き取った文が「（頼む先の）依頼を止めて」だけでできているか。新しい頼み・「やめて」だけ・関係ない話は None。
/// 文の丸ごとが [頭の言葉]* [頼む先 + の/への/に]? 依頼・頼み [を/は]? [やっぱり/もう]? 止める言い方 [終わりの言葉]* の形のときだけ
pub fn cancel_intent(text: &str) -> Option<CancelAsk> {
    let n = chars(text);
    if n.is_empty() || n.len() > MAX_CANCEL_CHARS {
        return None;
    }
    // 頭の言葉はいくつでも外す
    let heads = lead_positions(&n);
    let mut targets: Vec<(Vec<char>, Target)> =
        TARGETS.iter().map(|(w, t)| (chars(w), *t)).collect();
    targets.sort_by_key(|(w, _)| std::cmp::Reverse(w.len()));
    // 頼む先を言った道と、言わない道
    let mut paths: Vec<(Option<Target>, Vec<usize>)> = vec![(None, heads.clone())];
    for (w, t) in &targets {
        let after: Vec<usize> = heads
            .iter()
            .filter(|&&i| starts_at(&n, i, w))
            .map(|&i| i + w.len())
            .collect();
        if after.is_empty() {
            continue;
        }
        let mut a = after.clone();
        a.extend(match_any(&n, &after, HONORIFICS));
        let joined = match_any(&n, &a, CANCEL_JOINS);
        if !joined.is_empty() {
            paths.push((Some(*t), joined));
        }
    }
    let endings: Vec<&str> = ENDINGS.to_vec();
    // 頼む先を言ったものを先に
    paths.reverse();
    for (t, at) in paths {
        let mut nouns = match_any(&n, &at, CANCEL_NOUNS);
        if t.is_some() {
            nouns.extend(match_any(&n, &at, CANCEL_WORK));
        }
        if nouns.is_empty() {
            continue;
        }
        let mut p = nouns.clone();
        p.extend(match_any(&n, &nouns, CANCEL_PARTICLES));
        let mid = match_any(&n, &p, &["やっぱり", "やっぱ", "もう"]);
        p.extend(mid);
        let mut ends = match_any(&n, &p, CANCEL_VERBS);
        for _ in 0..2 {
            let more = match_any(&n, &ends, &endings);
            ends.extend(more);
        }
        if ends.contains(&n.len()) {
            return Some(CancelAsk { target: t });
        }
    }
    None
}

/// 止める札を置く相手: 動いている札（`{id}.running`）を先に、無ければいちばん新しい待ちの札（`{id}.json`・`{id}.held`）。
/// `target` があればその頼む先の札だけ。(id, 頼む先)
pub fn cancel_candidate(queue: &Path, target: Option<Target>) -> Option<(String, Target)> {
    let rd = std::fs::read_dir(queue).ok()?;
    // (動いているか, 作った時刻, 名前, 頼む先)
    let mut v: Vec<(bool, i64, String, Target)> = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let (stem, running) = if let Some(s) = name.strip_suffix(".running") {
            (s, true)
        } else if let Some(s) = name.strip_suffix(".json") {
            (s, false)
        } else if let Some(s) = name.strip_suffix(".held") {
            (s, false)
        } else {
            continue;
        };
        if stem.is_empty()
            || stem.len() > 64
            || !stem
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            continue;
        }
        if e.metadata().map(|m| m.len() > 16 * 1024).unwrap_or(true) {
            continue;
        }
        let Some(j) = std::fs::read_to_string(e.path())
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        else {
            continue;
        };
        let t = match j.get("target").and_then(|x| x.as_str()) {
            Some("claude") => Target::Claude,
            Some("agy") => Target::Agy,
            _ => continue,
        };
        if target.is_some_and(|w| w != t) {
            continue;
        }
        let created = j.get("created").and_then(|x| x.as_i64()).unwrap_or(0);
        v.push((running, created, stem.to_string(), t));
    }
    v.into_iter()
        .max_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)))
        .map(|(_, _, id, t)| (id, t))
}

/// 止める札（`{id}.cancel`、0600）を置く。中身は id と時刻だけ
pub fn write_cancel(queue: &Path, id: &str, now_unix: i64) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = queue.join(format!(".{id}.{CANCEL_EXT}.tmp"));
    let res = (|| {
        let mut f = crate::run::open_private(&tmp, false)?;
        let body = serde_json::json!({"id": id, "requested": now_unix});
        f.write_all(body.to_string().as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, queue.join(format!("{id}.{CANCEL_EXT}")))
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// 様子を聞く頼みの文の長さの上限（揃えた字数）
pub const MAX_STATUS_CHARS: usize = 40;
/// 動いても待ってもいないとき、終わった作業をこの秒数まで遡って答える
pub const RECENT_DONE_S: i64 = 6 * 3600;

/// 様子を聞くもの（「作業」は名前が無くてもよい。自分の作業を止めるのとは違い、聞くだけなので）
const STATUS_WORK: &[&str] = &["作業", "タスク"];
const STATUS_PARTICLES: &[&str] = &["は", "って", "の", "も"];
/// 様子を聞く言い方
const STATUS_VERBS: &[&str] = &[
    "どうなってる",
    "どうなってます",
    "どうなった",
    "どうなりました",
    "どう",
    "どんな感じ",
    "どんなかんじ",
    "どこまで進んだ",
    "どこまで進んでる",
    "どこまですすんだ",
    "どこまでいった",
    "どこまで",
    "進んでる",
    "すすんでる",
    "終わった",
    "おわった",
    "終わってる",
    "おわってる",
    "終わりました",
    "終わりそう",
    "まだ",
    "状況は",
    "状況はどう",
    "状況どう",
    "状況教えて",
    "状況を教えて",
    "状況",
    "進み具合は",
    "進み具合はどう",
    "進み具合どう",
    "進み具合",
    "進捗は",
    "進捗はどう",
    "進捗教えて",
    "進捗を教えて",
    "進み具合教えて",
    "進み具合を教えて",
    "様子教えて",
    "様子を教えて",
    "進捗どう",
    "進捗",
    "様子は",
    "様子はどう",
    "様子どう",
    "様子",
];
/// 様子を聞く言い方の後に付いてもよい言葉（ENDINGS に加えて）
const STATUS_ENDINGS: &[&str] = &["の", "かな", "ですか", "でしょう"];

/// 様子を聞く頼み（頼む先を言ったときはその頼む先）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusAsk {
    pub target: Option<Target>,
}

/// 頭の言葉をいくつでも外したあとの位置（すべて）
fn lead_positions(n: &[char]) -> Vec<usize> {
    let mut heads = vec![0usize];
    loop {
        let more: Vec<usize> = match_any(n, &heads, CANCEL_LEADS)
            .into_iter()
            .filter(|x| !heads.contains(x))
            .collect();
        if more.is_empty() {
            break;
        }
        heads.extend(more);
    }
    heads
}

/// 聞き取った文が「（頼む先の）作業どうなってる？」だけでできているか。関係ない話・新しい頼みは None。
/// 文の丸ごとが [頭の言葉]* [頼む先 + の/への/に]? 作業・依頼・頼み [は/って/の]? 様子を聞く言い方 [終わりの言葉]* の形のときだけ
pub fn status_intent(text: &str) -> Option<StatusAsk> {
    let n = chars(text);
    if n.is_empty() || n.len() > MAX_STATUS_CHARS {
        return None;
    }
    let heads = lead_positions(&n);
    let mut targets: Vec<(Vec<char>, Target)> =
        TARGETS.iter().map(|(w, t)| (chars(w), *t)).collect();
    targets.sort_by_key(|(w, _)| std::cmp::Reverse(w.len()));
    let mut paths: Vec<(Option<Target>, Vec<usize>)> = vec![(None, heads.clone())];
    for (w, t) in &targets {
        let after: Vec<usize> = heads
            .iter()
            .filter(|&&i| starts_at(&n, i, w))
            .map(|&i| i + w.len())
            .collect();
        if after.is_empty() {
            continue;
        }
        let mut a = after.clone();
        a.extend(match_any(&n, &after, HONORIFICS));
        let joined = match_any(&n, &a, CANCEL_JOINS);
        if !joined.is_empty() {
            paths.push((Some(*t), joined));
        }
    }
    let endings: Vec<&str> = ENDINGS.iter().chain(STATUS_ENDINGS).copied().collect();
    paths.reverse();
    for (t, at) in paths {
        let mut nouns = match_any(&n, &at, CANCEL_NOUNS);
        nouns.extend(match_any(&n, &at, STATUS_WORK));
        if nouns.is_empty() {
            continue;
        }
        let mut p = nouns.clone();
        p.extend(match_any(&n, &nouns, STATUS_PARTICLES));
        let mut ends = match_any(&n, &p, STATUS_VERBS);
        for _ in 0..2 {
            let more = match_any(&n, &ends, &endings);
            ends.extend(more);
        }
        if ends.contains(&n.len()) {
            return Some(StatusAsk { target: t });
        }
    }
    None
}

/// 置き場の札 1 枚の様子
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    state: &'static str,
    target: Target,
    title: String,
    /// 待ちは頼んだ時刻、動いている・終わった札は名前が替わった時刻（始め・終わり）
    at: i64,
}

/// 札の名前が替わった時刻（rename で変わる ctime。取れなければ書いた時刻）
fn renamed_at(m: &std::fs::Metadata) -> Option<i64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(m.ctime())
    }
    #[cfg(not(unix))]
    {
        m.modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs() as i64)
    }
}

fn scan_jobs(queue: &Path, target: Option<Target>) -> Vec<Seen> {
    const STATES: &[&str] = &[
        "running",
        "json",
        "held",
        "done",
        "failed",
        "cancelled",
        "skipped",
    ];
    let Ok(rd) = std::fs::read_dir(queue) else {
        return Vec::new();
    };
    let mut v = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Some((stem, state)) = STATES
            .iter()
            .find_map(|s| name.strip_suffix(&format!(".{s}")).map(|x| (x, *s)))
        else {
            continue;
        };
        if stem.is_empty()
            || stem.len() > 64
            || !stem
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            continue;
        }
        let Ok(m) = e.metadata() else { continue };
        if m.len() > 16 * 1024 {
            continue;
        }
        let Some(j) = std::fs::read_to_string(e.path())
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        else {
            continue;
        };
        let t = match j.get("target").and_then(|x| x.as_str()) {
            Some("claude") => Target::Claude,
            Some("agy") => Target::Agy,
            _ => continue,
        };
        if target.is_some_and(|w| w != t) {
            continue;
        }
        let title = tidy(j.get("title").and_then(|x| x.as_str()).unwrap_or(""));
        let title: String = title.chars().take(TITLE_CHARS).collect();
        let created = j.get("created").and_then(|x| x.as_i64()).unwrap_or(0);
        let at = match state {
            "json" | "held" => created,
            _ => renamed_at(&m).unwrap_or(created),
        };
        v.push(Seen {
            state,
            target: t,
            title,
            at,
        });
    }
    v
}

fn quoted(title: &str) -> String {
    if title.is_empty() {
        "作業".into()
    } else {
        format!("「{title}」")
    }
}

/// かかっている時間の言い方
fn since_text(secs: i64) -> String {
    let m = secs.max(0) / 60;
    if m < 1 {
        "始めたところだよ。".into()
    } else if m < 60 {
        format!("{m}分くらい前からやってるよ。")
    } else {
        format!("{}時間くらい前からやってるよ。", m / 60)
    }
}

/// 様子の答え（記録用の数も返す: 動いている数, 待ちの数, 最後に終わった札の状態）
pub fn status_text(
    queue: &Path,
    target: Option<Target>,
    now_unix: i64,
) -> (String, usize, usize, Option<&'static str>) {
    let mut v = scan_jobs(queue, target);
    v.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.title.cmp(&b.title)));
    let running: Vec<&Seen> = v.iter().filter(|s| s.state == "running").collect();
    let waiting = v
        .iter()
        .filter(|s| s.state == "json" || s.state == "held")
        .count();
    let held = v.iter().filter(|s| s.state == "held").count();
    let mut out = String::new();
    if let Some(r) = running.first() {
        out.push_str(&format!(
            "今は{}が{}をやってるところ。{}",
            r.target.say(),
            quoted(&r.title),
            since_text(now_unix - r.at)
        ));
        if running.len() > 1 {
            out.push_str(&format!("ほかにも{}件動いてるよ。", running.len() - 1));
        }
    }
    if waiting > 0 {
        let held_note = if held > 0 {
            format!("（うち{held}件は保留中）")
        } else {
            String::new()
        };
        if running.is_empty() {
            out.push_str(&format!("今は待ってる作業が{waiting}件あるよ{held_note}。"));
        } else {
            out.push_str(&format!("あと{waiting}件待ってるよ{held_note}。"));
        }
    }
    if !out.is_empty() {
        return (out, running.len(), waiting, None);
    }
    let base = match target {
        Some(t) => format!("今は{}に頼んでる作業はないよ。", t.say()),
        None => "今は頼んでる作業はないよ。".to_string(),
    };
    let last = v.iter().find(|s| {
        matches!(s.state, "done" | "failed" | "cancelled" | "skipped")
            && now_unix - s.at <= RECENT_DONE_S
    });
    let Some(l) = last else {
        return (base, 0, 0, None);
    };
    let end = match l.state {
        "done" => "終わってるよ",
        "failed" => "うまくいかなかったみたい",
        "cancelled" => "止めたよ",
        _ => "見送ったよ",
    };
    (
        format!("{base}最後に頼んだ{}は{end}。", quoted(&l.title)),
        0,
        0,
        Some(l.state),
    )
}

/// 頼み（頼む先と頼みの文）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub target: Target,
    pub request: String,
}

/// 聞き取った文の読み
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    Ask(Ask),
    /// 頼みだが長すぎる（`MAX_REQUEST_CHARS` 字より長い）
    TooLong(Target),
    /// 頼む先と頼みの言い方はあるが、中身が無い（「Geminiに頼みたい」）
    NeedRequest(Target),
}

/// 揃えた字の範囲 [a, b) のもとの文（前後の空白・句読点を落とす）。終わりは次の揃えた字の手前まで
/// （揃えると落ちる「ー」を切らないため。「エラー」）
fn span<'a>(orig: &'a str, ends: &[usize], a: usize, b: usize) -> &'a str {
    if a >= b {
        return "";
    }
    let start = if a == 0 { 0 } else { ends[a - 1] };
    let end = match ends.get(b) {
        Some(&e) => e - orig[..e].chars().next_back().map_or(0, char::len_utf8),
        None => orig.len(),
    };
    orig[start..end]
        .trim_matches(|c: char| c.is_whitespace() || "、。,.!！?？「」『』…".contains(c))
}

fn starts_at(n: &[char], i: usize, w: &[char]) -> bool {
    n.len() >= i + w.len() && n[i..i + w.len()] == *w
}

fn chars(s: &str) -> Vec<char> {
    normalize(s).chars().collect()
}

/// 終わりの頼みの言い方: (言い方の始まり, 中身に残す字数)
fn find_tail(n: &[char]) -> Option<(usize, usize)> {
    let tails = DROP_TAILS
        .iter()
        .map(|t| (chars(t), 0usize))
        .chain(KEEP_TAILS.iter().map(|t| (chars(t), 1)))
        .chain(VERB_TAILS.iter().map(|t| {
            let c = chars(t);
            let k = c.len();
            (c, k)
        }));
    let tails: Vec<(Vec<char>, usize)> = tails.collect();
    let endings: Vec<Vec<char>> = ENDINGS.iter().map(|e| chars(e)).collect();
    // 外す言葉なし・1 つ・2 つの順に試す
    let mut ends_at = vec![n.len()];
    for _ in 0..2 {
        let mut next = Vec::new();
        for &e in &ends_at {
            for w in &endings {
                if e > w.len() && n[e - w.len()..e] == **w {
                    next.push(e - w.len());
                }
            }
        }
        ends_at.extend(next);
    }
    for e in ends_at {
        // 長い言い方から
        let mut best: Option<(usize, usize)> = None;
        for (t, keep) in &tails {
            if e >= t.len() && n[e - t.len()..e] == **t {
                let start = e - t.len();
                if best.is_none_or(|(s, _)| start < s) {
                    best = Some((start, *keep));
                }
            }
        }
        if best.is_some() {
            return best;
        }
    }
    None
}

/// 頼む先の名前の出どころ: (名前の始まり, 助詞の後, 頼む先)。頼みの言い方より前で、いちばん後のもの
fn find_target(n: &[char], tail_start: usize) -> Option<(usize, usize, Target)> {
    let mut targets: Vec<(Vec<char>, Target)> =
        TARGETS.iter().map(|(w, t)| (chars(w), *t)).collect();
    targets.sort_by_key(|(w, _)| std::cmp::Reverse(w.len()));
    let honor: Vec<Vec<char>> = HONORIFICS.iter().map(|h| chars(h)).collect();
    let ni_topic: Vec<Vec<char>> = NI_TOPIC.iter().map(|h| chars(h)).collect();
    let mut found = None;
    let mut i = 0;
    while i < tail_start {
        let Some((w, t)) = targets.iter().find(|(w, _)| starts_at(n, i, w)) else {
            i += 1;
            continue;
        };
        let ascii = w[0].is_ascii_alphanumeric();
        if ascii && i > 0 && n[i - 1].is_ascii_alphanumeric() {
            i += 1;
            continue;
        }
        let mut j = i + w.len();
        if ascii && n.get(j).is_some_and(|c| c.is_ascii_alphanumeric()) {
            i += 1;
            continue;
        }
        if let Some(h) = honor.iter().find(|h| starts_at(n, j, h)) {
            j += h.len();
        }
        let ok = match n.get(j) {
            Some('に') => !ni_topic.iter().any(|x| starts_at(n, j + 1, x)),
            Some('で') => !n.get(j + 1).is_some_and(|c| DE_TOPIC.contains(c)),
            Some(c) => PARTICLES.contains(c),
            None => false,
        };
        if ok && j < tail_start {
            found = Some((i, j + 1, *t));
        }
        i += w.len();
    }
    found
}

fn strip_suffixes(n: &[char], a: usize, mut b: usize, list: &[&str]) -> usize {
    for s in list {
        let s = chars(s);
        if b >= a + s.len() && n[b - s.len()..b] == *s {
            b -= s.len();
            break;
        }
    }
    b
}

/// 聞き取った文が Claude / Gemini への作業の頼みか。頼みでなければ None（普段どおり答える）
pub fn intent(text: &str) -> Option<Parsed> {
    let (n, ends) = norm_map(text);
    let (tail_start, keep) = find_tail(&n)?;
    let (t_start, after_start, target) = find_target(&n, tail_start)?;
    // 頭の言いよどみを外す
    let mut skip = 0;
    for f in FILLERS {
        let f = chars(f);
        if starts_at(&n, skip, &f) && skip + f.len() <= t_start {
            skip += f.len();
        }
    }
    let after_end = tail_start + keep;
    let after = span(text, &ends, after_start, after_end);
    // 名前より前の部分（「天気のことをClaudeに頼んで」）。引用の「って」「と」は外し、後ろが無ければ「を」「は」も外す
    let mut b_end = strip_suffixes(&n, skip, t_start, &["って", "と"]);
    let after_core = tail_start.saturating_sub(after_start);
    if after_core == 0 {
        b_end = strip_suffixes(&n, skip, b_end, &["を", "は", "も"]);
    }
    let before = span(text, &ends, skip, b_end);
    // 後ろの部分だけのとき、頼みの言い方の前の「を」「は」は外す（「天気のことを頼んで」）
    let after = if keep == 0 {
        let mut a = after;
        for p in ["を", "は", "も"] {
            if let Some(x) = a.strip_suffix(p) {
                a = x.trim_end();
                break;
            }
        }
        a
    } else {
        after
    };
    let core = (b_end.saturating_sub(skip)) + after_core;
    if core < MIN_CORE_CHARS {
        return Some(Parsed::NeedRequest(target));
    }
    let joined = match (before.is_empty(), after.is_empty()) {
        (false, false) => format!("{before}{after}"),
        (false, true) => before.to_string(),
        _ => after.to_string(),
    };
    let request = tidy(&joined);
    if normalize(&request).chars().count() < MIN_CORE_CHARS {
        return Some(Parsed::NeedRequest(target));
    }
    if request.chars().count() > MAX_REQUEST_CHARS {
        return Some(Parsed::TooLong(target));
    }
    Some(Parsed::Ask(Ask { target, request }))
}

/// 制御文字を空白にし、続く空白を 1 つにまとめる
pub fn tidy(s: &str) -> String {
    s.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// 「頼んでいい？」への答え
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    Other,
}

pub fn answer(text: &str) -> Answer {
    let n = normalize(text);
    let one_of = |list: &[&str]| !n.is_empty() && list.iter().any(|w| normalize(w) == n);
    if one_of(NO) {
        Answer::No
    } else if one_of(YES) {
        Answer::Yes
    } else {
        Answer::Other
    }
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}

/// 聞き返しの文
pub fn confirm_text(a: &Ask) -> String {
    confirm_text_with(a, 0)
}

fn confirm_text_with(a: &Ask, redacted: usize) -> String {
    let notice = if redacted > 0 {
        "伏せたところがあるよ。"
    } else {
        ""
    };
    format!(
        "「{}」って、{}に頼むね。{notice}いい？",
        clip(&a.request, SAY_CHARS),
        a.target.say()
    )
}

/// 聞き直しの文
pub fn again_text(a: &Ask) -> String {
    format!(
        "{}に頼んでいい？「うん」か「やめて」で答えてね。",
        a.target.say()
    )
}

/// 中身が無いときの聞き返し（対象の名前を入れる）
pub fn need_request_text(t: Target) -> String {
    format!("{}に、何をお願いする？短い内容を言ってね。", t.say())
}

/// 札の JSON（頼みの文と最小の手がかりだけ）
pub fn job_json(id: &str, created: i64, a: &Ask) -> serde_json::Value {
    serde_json::json!({
        "version": 1,
        "id": id,
        "created": created,
        "target": a.target.key(),
        "title": a.request.chars().take(TITLE_CHARS).collect::<String>(),
        "request": a.request,
    })
}

/// 置き場にまだ拾われていない札（`*.json` と保留中の `*.held`、頭が `.` でないもの）の数
pub fn pending_jobs(queue: &Path) -> usize {
    std::fs::read_dir(queue)
        .map(|rd| {
            rd.flatten()
                .filter(|e| {
                    let n = e.file_name();
                    let n = n.to_string_lossy();
                    !n.starts_with('.') && (n.ends_with(".json") || n.ends_with(".held"))
                })
                .count()
        })
        .unwrap_or(0)
}

/// 札を 1 件書く（`.{id}.tmp` に 0600 で書いてから `{id}.json` へ名前を替える）。書いた id を返す
pub fn write_job(queue: &Path, created: i64, seq: &mut u32, a: &Ask) -> std::io::Result<String> {
    use std::io::Write;
    if !queue.is_dir() {
        std::fs::create_dir_all(queue)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(queue, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    let id = loop {
        *seq = seq.wrapping_add(1);
        let id = format!("ta-{created}-{:03}", *seq % 1000);
        if !queue.join(format!("{id}.json")).exists() {
            break id;
        }
    };
    let tmp = queue.join(format!(".{id}.tmp"));
    let res = (|| {
        let mut f = crate::run::open_private(&tmp, false)?;
        f.write_all(job_json(&id, created, a).to_string().as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
        std::fs::rename(&tmp, queue.join(format!("{id}.json")))
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(id)
}

/// 返事の種類（記録用）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Asked,
    AskedAgain,
    Enqueued,
    Cancelled,
    Busy,
    Failed,
    TooLong,
    /// 止める札を置いた
    CancelRequested,
    /// 止める札が無かった（札は置かない）
    CancelNone,
    /// 中身の無い頼み。何を頼むかを聞いた
    NeedRequest,
    /// 様子を聞かれて答えた（札は書かない）
    Status,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub text: String,
    pub kind: Kind,
    /// 話し終えたら答えを呼びかけなしで聞けるようにするか（聞き返したとき）
    pub wants_answer: bool,
}

#[derive(Debug, Clone)]
struct Pending {
    ask: Ask,
    until: u64,
    asked_again: bool,
}

/// 頼みの受け付け（聞き返しの最中かどうかを覚える）
#[derive(Debug, Clone)]
pub struct TaskAsk {
    pub queue: PathBuf,
    pub confirm_ms: u64,
    pub redact: bool,
    pending: Option<Pending>,
    /// 中身の無い頼みのあと、対象だけ覚えて次の文を中身として待つ
    pending_body: Option<(Target, u64)>,
    seq: u32,
}

impl TaskAsk {
    pub fn new(queue: PathBuf, confirm_s: u64) -> Self {
        Self {
            queue,
            confirm_ms: confirm_s.clamp(CONFIRM_S_MIN, CONFIRM_S_MAX) * 1000,
            redact: false,
            pending: None,
            pending_body: None,
            seq: 0,
        }
    }

    /// 聞き返しの前に頼みの文へ伏せ字を掛けるか（既定 false）
    pub fn with_redact(mut self, on: bool) -> Self {
        self.redact = on;
        self
    }

    /// 聞き返しの答えを待っているか
    pub fn awaiting(&self) -> bool {
        self.pending.is_some() || self.pending_body.is_some()
    }

    fn ask(&mut self, p: Parsed, now: u64, notes: &mut Vec<String>) -> Reply {
        self.pending_body = None;
        match p {
            Parsed::NeedRequest(t) => {
                notes.push(format!(
                    "作業の頼み（r158）: {} への頼みだが中身が無いので、何を頼むかを聞く",
                    t.key()
                ));
                self.pending_body = Some((t, now + self.confirm_ms));
                Reply {
                    text: need_request_text(t),
                    kind: Kind::NeedRequest,
                    wants_answer: true,
                }
            }
            Parsed::TooLong(t) => {
                notes.push(format!(
                    "作業の頼み（r158）: {} への頼みだが {MAX_REQUEST_CHARS} 字より長いので受けない",
                    t.key()
                ));
                Reply {
                    text: TOO_LONG.into(),
                    kind: Kind::TooLong,
                    wants_answer: false,
                }
            }
            Parsed::Ask(mut a) => {
                let redacted = if self.redact {
                    let r = desk_companion_task::redact::redact(&a.request);
                    a.request = r.text;
                    r.count
                } else {
                    0
                };
                let redact_note = if redacted > 0 {
                    format!("、伏せ字 {redacted} 件")
                } else {
                    String::new()
                };
                notes.push(format!(
                    "作業の頼み（r158）: {} への頼み（{} 字{redact_note}）。聞き返して {} 秒以内の答えを待つ",
                    a.target.key(),
                    a.request.chars().count(),
                    self.confirm_ms / 1000
                ));
                let text = confirm_text_with(&a, redacted);
                self.pending = Some(Pending {
                    ask: a,
                    until: now + self.confirm_ms,
                    asked_again: false,
                });
                Reply {
                    text,
                    kind: Kind::Asked,
                    wants_answer: true,
                }
            }
        }
    }

    fn enqueue(&mut self, a: Ask, now_unix: i64, notes: &mut Vec<String>) -> Reply {
        let waiting = pending_jobs(&self.queue);
        if waiting >= MAX_PENDING_JOBS {
            notes.push(format!(
                "作業の頼み（r158）: 答えは「頼んでよい」だが、置き場にまだ拾われていない札が {waiting} 件あるので書かない"
            ));
            return Reply {
                text: BUSY.into(),
                kind: Kind::Busy,
                wants_answer: false,
            };
        }
        match write_job(&self.queue, now_unix, &mut self.seq, &a) {
            Ok(id) => {
                notes.push(format!(
                    "作業の頼み（r158）: 答えは「頼んでよい」。札 {id} を書いた（{}、{} 字）",
                    a.target.key(),
                    a.request.chars().count()
                ));
                Reply {
                    text: ENQUEUED.into(),
                    kind: Kind::Enqueued,
                    wants_answer: false,
                }
            }
            Err(e) => {
                notes.push(format!(
                    "作業の頼み（r158）: 答えは「頼んでよい」だが札を書けなかった（{}）",
                    e.kind()
                ));
                Reply {
                    text: WRITE_FAILED.into(),
                    kind: Kind::Failed,
                    wants_answer: false,
                }
            }
        }
    }

    /// 様子を聞く頼み: 置き場を読んで答える（書かない）
    fn status(&self, a: StatusAsk, now_unix: i64, notes: &mut Vec<String>) -> Reply {
        let (text, running, waiting, last) = status_text(&self.queue, a.target, now_unix);
        notes.push(format!(
            "作業の頼み: event=status target={} running={running} waiting={waiting} last={}",
            a.target.map(Target::key).unwrap_or("-"),
            last.unwrap_or("-")
        ));
        Reply {
            text,
            kind: Kind::Status,
            wants_answer: false,
        }
    }

    /// 止める頼み: 札があれば止める札を置いて「止めるね。」。無ければ置かずに「今は止める依頼はないよ。」
    fn cancel(&mut self, c: CancelAsk, now_unix: i64, notes: &mut Vec<String>) -> Reply {
        let want = c.target.map(Target::key).unwrap_or("-");
        let Some((id, t)) = cancel_candidate(&self.queue, c.target) else {
            notes.push(format!(
                "作業の頼み（r158）: event=cancel-requested target={want} result=none（止める札は置かない）"
            ));
            // 名前を言って、ほかの頼む先の札だけあるときは「今は〇〇への依頼はないよ。」（ほかの札は止めない）
            let text = match c.target {
                Some(t) if cancel_candidate(&self.queue, None).is_some() => {
                    format!("今は{}への依頼はないよ。", t.say())
                }
                _ => CANCEL_NONE.into(),
            };
            return Reply {
                text,
                kind: Kind::CancelNone,
                wants_answer: false,
            };
        };
        match write_cancel(&self.queue, &id, now_unix) {
            Ok(()) => {
                notes.push(format!(
                    "作業の頼み（r158）: event=cancel-requested id={id} target={} result=ok",
                    t.key()
                ));
                Reply {
                    text: CANCEL_REQUESTED.into(),
                    kind: Kind::CancelRequested,
                    wants_answer: false,
                }
            }
            Err(e) => {
                notes.push(format!(
                    "作業の頼み（r158）: event=cancel-requested id={id} target={} result=fail err={:?}",
                    t.key(),
                    e.kind()
                ));
                Reply {
                    text: WRITE_FAILED.into(),
                    kind: Kind::Failed,
                    wants_answer: false,
                }
            }
        }
    }

    /// 聞き取った文を 1 つ見る。この機能が答えるなら返事を返す（LLM には渡さない）。
    /// `now` は聞き返しの時間を測る時計（ms）、`now_unix` は札の時刻
    pub fn step(
        &mut self,
        heard: &str,
        now: u64,
        now_unix: i64,
        notes: &mut Vec<String>,
    ) -> Option<Reply> {
        // 様子を聞かれたら、聞き返しや中身の待ちはそのままにして答える（待つ時間も延ばさない）
        if let Some(a) = status_intent(heard) {
            return Some(self.status(a, now_unix, notes));
        }
        if let Some((target, until)) = self.pending_body.take() {
            if now > until {
                notes.push("作業の頼み（r158）: 中身を待つ時間が過ぎたので頼まなかった".into());
            } else if let Some(c) = cancel_intent(heard) {
                return Some(self.cancel(c, now_unix, notes));
            } else if let Some(np) = intent(heard) {
                // 中身付きの新しい頼みなら、そちらを聞き返す
                return Some(self.ask(np, now, notes));
            } else {
                match answer(heard) {
                    Answer::No => {
                        notes.push("作業の頼み（r158）: 中身を待っている途中で「やめて」。頼まなかった".into());
                        return Some(Reply {
                            text: CANCELLED.into(),
                            kind: Kind::Cancelled,
                            wants_answer: false,
                        });
                    }
                    Answer::Yes | Answer::Other => {
                        let request = tidy(heard);
                        let n = normalize(&request).chars().count();
                        if n < MIN_CORE_CHARS {
                            notes.push("作業の頼み（r158）: 中身がまだ足りないので、もう一度聞く".into());
                            self.pending_body = Some((target, now + self.confirm_ms));
                            return Some(Reply {
                                text: need_request_text(target),
                                kind: Kind::NeedRequest,
                                wants_answer: true,
                            });
                        }
                        if request.chars().count() > MAX_REQUEST_CHARS {
                            return Some(self.ask(Parsed::TooLong(target), now, notes));
                        }
                        return Some(self.ask(
                            Parsed::Ask(Ask { target, request }),
                            now,
                            notes,
                        ));
                    }
                }
            }
        }
        if let Some(p) = self.pending.take() {
            if now > p.until {
                notes.push("作業の頼み（r158）: 答えを待つ時間が過ぎたので頼まなかった".into());
            } else {
                // 「さっきの依頼やめて」: もう頼んだ札を止める（聞き返し中の頼みもやめる）。札が無ければ聞き返しをやめるだけ
                if let Some(c) = cancel_intent(heard) {
                    let r = self.cancel(c, now_unix, notes);
                    if r.kind == Kind::CancelNone {
                        notes.push(
                            "作業の頼み（r158）: 止める札は無いので、聞き返し中の頼みをやめた"
                                .into(),
                        );
                        return Some(Reply {
                            text: CANCELLED.into(),
                            kind: Kind::Cancelled,
                            wants_answer: false,
                        });
                    }
                    notes.push("作業の頼み（r158）: 聞き返し中の頼みもやめた".into());
                    return Some(r);
                }
                if let Some(np) = intent(heard) {
                    notes.push("作業の頼み（r158）: 聞き返しの間に新しい頼みが来たので、前の頼みはやめて新しい方を聞き返す".into());
                    return Some(self.ask(np, now, notes));
                }
                match answer(heard) {
                    Answer::Yes => return Some(self.enqueue(p.ask, now_unix, notes)),
                    Answer::No => {
                        notes.push("作業の頼み（r158）: 答えは「やめて」。頼まなかった".into());
                        return Some(Reply {
                            text: CANCELLED.into(),
                            kind: Kind::Cancelled,
                            wants_answer: false,
                        });
                    }
                    Answer::Other if !p.asked_again => {
                        notes.push(
                            "作業の頼み（r158）: 答えが分からないので 1 度だけ聞き直す".into(),
                        );
                        let text = again_text(&p.ask);
                        self.pending = Some(Pending {
                            until: now + self.confirm_ms,
                            asked_again: true,
                            ask: p.ask,
                        });
                        return Some(Reply {
                            text,
                            kind: Kind::AskedAgain,
                            wants_answer: true,
                        });
                    }
                    Answer::Other => {
                        notes.push(
                            "作業の頼み（r158）: 聞き直しても答えが分からないので頼まなかった"
                                .into(),
                        );
                        return Some(Reply {
                            text: CANCELLED.into(),
                            kind: Kind::Cancelled,
                            wants_answer: false,
                        });
                    }
                }
            }
        }
        if let Some(c) = cancel_intent(heard) {
            return Some(self.cancel(c, now_unix, notes));
        }
        let p = intent(heard)?;
        Some(self.ask(p, now, notes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(s: &str) -> Ask {
        match intent(s) {
            Some(Parsed::Ask(a)) => a,
            other => panic!("{s}: {other:?}"),
        }
    }

    #[test]
    fn positive_requests() {
        let cases = [
            (
                "Claudeに明日の天気のこと頼んで",
                Target::Claude,
                "明日の天気のこと",
            ),
            ("Claudeに天気のことを頼んで。", Target::Claude, "天気のこと"),
            (
                "Claude Codeにこのエラーの意味をお願い",
                Target::Claude,
                "このエラーの意味",
            ),
            (
                "クロードにRustの所有権を調べてもらって",
                Target::Claude,
                "Rustの所有権を調べて",
            ),
            (
                "Geminiに来週の展示会の場所を調べてもらって",
                Target::Agy,
                "来週の展示会の場所を調べて",
            ),
            (
                "ジェミニに猫の飼い方調べて",
                Target::Agy,
                "猫の飼い方調べて",
            ),
            ("agyにREADMEの要約して", Target::Agy, "READMEの要約して"),
            (
                "Antigravityに新しいGPUの値段を調べてください",
                Target::Agy,
                "新しいGPUの値段を調べて",
            ),
            (
                "ねえ、Claudeさんに円安の理由をまとめてもらえる？",
                Target::Claude,
                "円安の理由をまとめて",
            ),
            ("天気のことをClaudeに頼んで", Target::Claude, "天気のこと"),
            (
                "明日の天気を調べてってGeminiに頼んでおいて",
                Target::Agy,
                "明日の天気を調べて",
            ),
            (
                "Claudeで論文の探し方を調べて",
                Target::Claude,
                "論文の探し方を調べて",
            ),
            (
                "Claudeへ京都の紅葉の見頃お願いね",
                Target::Claude,
                "京都の紅葉の見頃",
            ),
            ("Claudeにこのエラーお願い", Target::Claude, "このエラー"),
        ];
        for (s, t, r) in cases {
            let a = ask(s);
            assert_eq!(a.target, t, "{s}");
            assert_eq!(a.request, r, "{s}");
        }
    }

    #[test]
    fn negative_requests() {
        for s in [
            "Claude便利だよね",
            "Geminiって何",
            "Claudeについて調べて",
            "Geminiに比べてどう",
            "明日の天気を調べて",
            "お願いしていい？",
            "ポモドーロ始めて",
            "ClaudeとGeminiどっちがいい？",
            "Claudeでもできるか試して",
            "strategyに沿って考えて",
            "Claudeにお願いがあるんだけど",
            "",
        ] {
            assert_eq!(intent(s), None, "{s}");
        }
    }

    #[test]
    fn bodyless_ask_is_need_request() {
        for (s, t) in [
            ("Geminiに頼みたい", Target::Agy),
            ("ジェミニに頼みたい", Target::Agy),
            ("Claudeに頼んで", Target::Claude),
            ("Claudeにお願い", Target::Claude),
            ("Geminiに調べて", Target::Agy),
            ("agyにやって", Target::Agy),
            ("ルナ、Geminiに頼みたい", Target::Agy),
        ] {
            assert_eq!(intent(s), Some(Parsed::NeedRequest(t)), "{s}");
        }
    }

    #[test]
    fn need_request_asks_then_takes_the_next_utterance() {
        let d = tmp("need-req");
        let mut ta = TaskAsk::new(d.clone(), 60);
        let mut notes = Vec::new();
        let r = ta.step("Geminiに頼みたい", 0, 0, &mut notes).unwrap();
        assert_eq!(r.kind, Kind::NeedRequest);
        assert!(r.wants_answer);
        assert!(r.text.contains("Gemini"));
        assert!(notes.iter().any(|n| n.contains("中身が無い")));
        notes.clear();
        let r = ta.step("明日の天気を調べて", 1_000, 0, &mut notes).unwrap();
        assert_eq!(r.kind, Kind::Asked);
        assert_eq!(
            ta.pending.as_ref().map(|p| (p.ask.target, p.ask.request.as_str())),
            Some((Target::Agy, "明日の天気を調べて"))
        );
    }

    #[test]
    fn need_request_cancel_and_timeout() {
        let d = tmp("need-req-cancel");
        let mut ta = TaskAsk::new(d.clone(), 60);
        let mut notes = Vec::new();
        assert_eq!(
            ta.step("Claudeに頼みたい", 0, 0, &mut notes)
                .unwrap()
                .kind,
            Kind::NeedRequest
        );
        notes.clear();
        let r = ta.step("やめて", 1_000, 0, &mut notes).unwrap();
        assert_eq!(r.kind, Kind::Cancelled);
        assert!(!ta.awaiting());

        let r = ta.step("Geminiに頼みたい", 0, 0, &mut notes).unwrap();
        assert_eq!(r.kind, Kind::NeedRequest);
        notes.clear();
        // 待ち時間を過ぎたら、ただの文は捕まえない
        assert!(ta.step("明日の天気", 60_000 + 1, 0, &mut notes).is_none());
        assert!(!ta.awaiting());
    }

    #[test]
    fn too_long_is_reported() {
        let s = format!(
            "Claudeに{}を調べてもらって",
            "あ".repeat(MAX_REQUEST_CHARS + 5)
        );
        assert_eq!(intent(&s), Some(Parsed::TooLong(Target::Claude)));
        // 上限ちょうどは受ける（pomodoro の 24 字よりずっと長い）
        let s = format!("Claudeに{}調べて", "い".repeat(MAX_REQUEST_CHARS - 3));
        assert!(matches!(intent(&s), Some(Parsed::Ask(_))));
    }

    #[test]
    fn answers() {
        for y in [
            "いいよ",
            "はい",
            "うん",
            "お願い",
            "頼んで",
            "やって",
            "おk",
            "OK",
            "ok！",
            "大丈夫",
            "オッケー",
        ] {
            assert_eq!(answer(y), Answer::Yes, "{y}");
        }
        for n in [
            "やめて",
            "だめ",
            "キャンセル",
            "ちがう",
            "いい",
            "ううん",
            "やめとく",
            "いいえ",
        ] {
            assert_eq!(answer(n), Answer::No, "{n}");
        }
        for o in ["今日の天気は？", "", "うーんどうしよう"] {
            assert_eq!(answer(o), Answer::Other, "{o}");
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "dc-task-ask-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn jobs(d: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(d)
            .map(|rd| rd.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        v.sort();
        v
    }

    #[test]
    fn yes_enqueues_a_private_job_with_the_schema() {
        let d = tmp("yes");
        let mut ta = TaskAsk::new(d.clone(), 60);
        let mut notes = Vec::new();
        let r = ta
            .step(
                "Geminiに来週の天気を調べてもらって",
                1_000,
                1_763_190_000,
                &mut notes,
            )
            .unwrap();
        assert_eq!(r.kind, Kind::Asked);
        assert!(r.wants_answer);
        assert_eq!(r.text, "「来週の天気を調べて」って、Geminiに頼むね。いい？");
        assert!(ta.awaiting());
        assert!(jobs(&d).is_empty(), "聞き返しの前は書かない");
        let r = ta.step("うん", 5_000, 1_763_190_005, &mut notes).unwrap();
        assert_eq!(r.kind, Kind::Enqueued);
        assert_eq!(r.text, ENQUEUED);
        assert!(!ta.awaiting());
        let j = jobs(&d);
        assert_eq!(j.len(), 1);
        let p = &j[0];
        assert!(p.file_name().unwrap().to_str().unwrap().ends_with(".json"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(m, 0o600);
            let m = std::fs::metadata(&d).unwrap().permissions().mode() & 0o777;
            assert_eq!(m, 0o700);
        }
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
        let o = v.as_object().unwrap();
        let mut keys: Vec<&str> = o.keys().map(|k| k.as_str()).collect();
        keys.sort();
        assert_eq!(
            keys,
            ["created", "id", "request", "target", "title", "version"]
        );
        assert_eq!(v["target"], "agy");
        assert_eq!(v["request"], "来週の天気を調べて");
        assert_eq!(v["created"], 1_763_190_005);
        assert_eq!(
            format!("{}.json", v["id"].as_str().unwrap()),
            p.file_name().unwrap().to_str().unwrap()
        );
        // 記録には頼みの文が出ない
        assert!(notes.iter().all(|n| !n.contains("天気")), "{notes:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn no_and_timeout_cancel() {
        let d = tmp("no");
        let mut ta = TaskAsk::new(d.clone(), 60);
        let mut notes = Vec::new();
        ta.step("Claudeに天気のこと頼んで", 0, 0, &mut notes)
            .unwrap();
        let r = ta.step("やめて", 1_000, 1, &mut notes).unwrap();
        assert_eq!((r.kind, r.text.as_str()), (Kind::Cancelled, CANCELLED));
        assert!(!ta.awaiting());
        // 時間切れ: 答えは普段の文として扱う（「うん」だけなら何もしない）
        ta.step("Claudeに天気のこと頼んで", 10_000, 10, &mut notes)
            .unwrap();
        assert_eq!(ta.step("うん", 10_000 + 60_001, 71, &mut notes), None);
        assert!(!ta.awaiting());
        assert!(notes.iter().any(|n| n.contains("時間が過ぎた")));
        assert!(jobs(&d).is_empty());
    }

    #[test]
    fn ambiguous_asks_again_once_then_gives_up() {
        let d = tmp("again");
        let mut ta = TaskAsk::new(d.clone(), 60);
        let mut n = Vec::new();
        ta.step("Claudeに天気のこと頼んで", 0, 0, &mut n).unwrap();
        let r = ta.step("えーと", 1_000, 1, &mut n).unwrap();
        assert_eq!(r.kind, Kind::AskedAgain);
        assert!(r.wants_answer);
        let r = ta.step("なんだっけ", 2_000, 2, &mut n).unwrap();
        assert_eq!((r.kind, r.text.as_str()), (Kind::Cancelled, CANCELLED));
        assert!(jobs(&d).is_empty());
        // 聞き直しの後の「はい」は書く
        ta.step("Claudeに天気のこと頼んで", 3_000, 3, &mut n)
            .unwrap();
        ta.step("えーと", 4_000, 4, &mut n).unwrap();
        assert_eq!(
            ta.step("はい", 5_000, 5, &mut n).unwrap().kind,
            Kind::Enqueued
        );
        assert_eq!(jobs(&d).len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn unrelated_speech_is_not_taken() {
        let d = tmp("unrelated");
        let mut ta = TaskAsk::new(d.clone(), 60);
        let mut n = Vec::new();
        for s in ["うん", "はい", "Claude便利だよね", "今日の天気は？"] {
            assert_eq!(ta.step(s, 0, 0, &mut n), None, "{s}");
        }
        assert!(n.is_empty());
    }

    #[test]
    fn busy_queue_and_write_failure_say_short_errors() {
        let d = tmp("busy");
        std::fs::create_dir_all(&d).unwrap();
        for k in 0..MAX_PENDING_JOBS {
            std::fs::write(d.join(format!("old-{k}.json")), "{}").unwrap();
        }
        let mut ta = TaskAsk::new(d.clone(), 60);
        let mut n = Vec::new();
        ta.step("Claudeに天気のこと頼んで", 0, 0, &mut n).unwrap();
        let r = ta.step("いいよ", 1, 1, &mut n).unwrap();
        assert_eq!((r.kind, r.text.as_str()), (Kind::Busy, BUSY));
        let _ = std::fs::remove_dir_all(&d);
        // 置き場の場所がファイル（書けない）
        let f = tmp("fail");
        std::fs::write(&f, "x").unwrap();
        let mut ta = TaskAsk::new(f.join("q"), 60);
        ta.step("Claudeに天気のこと頼んで", 0, 0, &mut n).unwrap();
        let r = ta.step("いいよ", 1, 1, &mut n).unwrap();
        assert_eq!((r.kind, r.text.as_str()), (Kind::Failed, WRITE_FAILED));
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn new_request_while_waiting_replaces_the_old_one() {
        let d = tmp("replace");
        let mut ta = TaskAsk::new(d.clone(), 60);
        let mut n = Vec::new();
        ta.step("Claudeに天気のこと頼んで", 0, 0, &mut n).unwrap();
        let r = ta.step("Geminiに株のこと頼んで", 1, 1, &mut n).unwrap();
        assert_eq!(r.kind, Kind::Asked);
        assert!(r.text.contains("Gemini"));
        ta.step("うん", 2, 2, &mut n).unwrap();
        let j = jobs(&d);
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&j[0]).unwrap()).unwrap();
        assert_eq!(v["target"], "agy");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn job_file_is_read_by_task_runner() {
        let d = tmp("contract");
        let mut ta = TaskAsk::new(d.clone(), 60);
        let mut n = Vec::new();
        ta.step(
            "クロードにRustの所有権を調べてもらって",
            0,
            1_763_190_000,
            &mut n,
        );
        ta.step("お願い", 1, 1_763_190_001, &mut n);
        let p = &jobs(&d)[0];
        let stem = p.file_stem().unwrap().to_str().unwrap();
        let j =
            desk_companion_task::job::parse(stem, &std::fs::read_to_string(p).unwrap()).unwrap();
        assert_eq!(j.target, desk_companion_task::job::Target::Claude);
        assert_eq!(j.request, "Rustの所有権を調べて");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn task_runner_inbox_item_is_read_by_the_inbox() {
        let d = tmp("inbox");
        let long = "明日は晴れ。".repeat(40);
        let p = desk_companion_task::write_inbox(
            &d,
            "ta-1-001",
            Some(desk_companion_task::job::Target::Agy),
            &desk_companion_task::summarize(&long),
            "done",
            1_763_190_000,
        )
        .unwrap();
        let it =
            crate::inbox::parse("task-ta-1-001", &std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(it.title, "Geminiへの作業");
        assert_eq!(it.summary.chars().count(), crate::inbox::SUMMARY_CHARS);
        assert_eq!(it.importance, crate::inbox::Importance::Normal);
        assert_eq!(it.status, "done");
        assert_eq!(it.created, "2025-11-15T07:00:00Z");
        assert_eq!(
            crate::inbox::fixed_text(&it),
            "Geminiへの作業が終わったよ。明日は晴れ。"
        );
        // 頭が「.」の書きかけは inbox が読まない（名前を替えて置く）
        let mut ib = crate::inbox::Inbox::open(&d, &d.join("inbox-read.tsv"));
        assert_eq!(ib.unread_at(1_763_190_000).0.len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cancel_intent_positive() {
        let cases = [
            ("さっきの依頼やめて", None),
            ("Claudeの依頼キャンセル", Some(Target::Claude)),
            ("Geminiの依頼やめて", Some(Target::Agy)),
            ("agyの依頼やめて", Some(Target::Agy)),
            ("ジェミニの頼み止めて", Some(Target::Agy)),
            ("さっきの頼みキャンセル", None),
            ("依頼を止めて", None),
            ("依頼を止めて。", None),
            ("ねえ、さっきの依頼やっぱりやめて", None),
            ("やっぱりさっきの依頼やめてください", None),
            ("Claudeへの依頼を取り消して", Some(Target::Claude)),
            ("Claudeに頼んだのやめて", Some(Target::Claude)),
            ("クロードさんの作業止めて", Some(Target::Claude)),
            ("Claude Codeの依頼をキャンセルして", Some(Target::Claude)),
            ("頼んだやつキャンセルしといて", None),
            ("依頼中止", None),
            ("さっきの依頼、止めてくれる？", None),
        ];
        for (s, t) in cases {
            assert_eq!(cancel_intent(s), Some(CancelAsk { target: t }), "{s}");
        }
    }

    #[test]
    fn cancel_intent_negative() {
        for s in [
            "やめて",
            "キャンセル",
            "だめ",
            "ストップ",
            "それやめて",
            "くすぐるのやめて",
            "ゲームやめて",
            "作業やめて",
            "お願いやめて",
            "依頼",
            "Claudeの依頼",
            "依頼をキャンセルする方法を調べて",
            "Claudeに依頼のキャンセルの仕方を調べてもらって",
            "Claudeに天気のこと頼んで",
            "依頼やめてから散歩しよう",
            "Claude便利だよね",
            "今日は作業をやめて寝よう",
            "",
        ] {
            assert_eq!(cancel_intent(s), None, "{s}");
        }
        // 新しい頼みは止める頼みではない（どちらか一方だけ）
        assert!(intent("Claudeに依頼のキャンセルの仕方を調べてもらって").is_some());
        let long = format!("さっきの{}依頼やめて", "とても".repeat(20));
        assert_eq!(cancel_intent(&long), None, "長すぎる");
    }

    fn put(d: &Path, name: &str, target: &str, created: i64) {
        std::fs::create_dir_all(d).unwrap();
        let id = name.split('.').next().unwrap();
        let v = serde_json::json!({"version":1,"id":id,"created":created,"target":target,"title":"秘密の題","request":"秘密の頼みQZX"});
        std::fs::write(d.join(name), v.to_string()).unwrap();
    }

    fn cancels(d: &Path) -> Vec<String> {
        jobs(d)
            .iter()
            .filter_map(|p| p.file_name()?.to_str().map(String::from))
            .filter(|n| n.ends_with(".cancel"))
            .collect()
    }

    #[test]
    fn cancel_prefers_running_then_newest_pending_and_target() {
        let d = tmp("cancel-pick");
        put(&d, "ta-100-001.json", "claude", 100);
        put(&d, "ta-200-001.json", "agy", 200);
        put(&d, "ta-050-001.running", "claude", 50);
        put(&d, "ta-300-001.done", "agy", 300);
        let mut ta = TaskAsk::new(d.clone(), 60);
        let mut n = Vec::new();
        let r = ta.step("さっきの依頼やめて", 0, 400, &mut n).unwrap();
        assert_eq!(
            (r.kind, r.text.as_str()),
            (Kind::CancelRequested, "止めるね。")
        );
        assert!(!r.wants_answer);
        assert_eq!(cancels(&d), ["ta-050-001.cancel"], "動いている札が先");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(d.join("ta-050-001.cancel"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(m, 0o600);
        }
        // 動いている札が無ければ、いちばん新しい待ちの札
        std::fs::remove_file(d.join("ta-050-001.running")).unwrap();
        std::fs::remove_file(d.join("ta-050-001.cancel")).unwrap();
        ta.step("依頼を止めて", 0, 400, &mut n).unwrap();
        assert_eq!(cancels(&d), ["ta-200-001.cancel"]);
        std::fs::remove_file(d.join("ta-200-001.cancel")).unwrap();
        // 名前を言えばその頼む先
        ta.step("Claudeの依頼キャンセル", 0, 400, &mut n).unwrap();
        assert_eq!(cancels(&d), ["ta-100-001.cancel"]);
        std::fs::remove_file(d.join("ta-100-001.json")).unwrap();
        std::fs::remove_file(d.join("ta-100-001.cancel")).unwrap();
        // Claude の札が無ければ、Gemini の札は止めない
        let r = ta.step("Claudeの依頼やめて", 0, 400, &mut n).unwrap();
        assert_eq!(
            (r.kind, r.text.as_str()),
            (Kind::CancelNone, "今はClaudeへの依頼はないよ。")
        );
        assert!(cancels(&d).is_empty());
        // 記録に頼みの文・題は出ない。id と頼む先は出る
        assert!(n.iter().all(|x| !x.contains("秘密")), "{n:?}");
        assert!(
            n.iter()
                .any(|x| x.contains("event=cancel-requested id=ta-200-001 target=agy result=ok")),
            "{n:?}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cancel_with_nothing_queued_says_none_and_writes_nothing() {
        let d = tmp("cancel-none");
        let mut ta = TaskAsk::new(d.clone(), 60);
        let mut n = Vec::new();
        let r = ta.step("さっきの依頼やめて", 0, 1, &mut n).unwrap();
        assert_eq!((r.kind, r.text.as_str()), (Kind::CancelNone, CANCEL_NONE));
        assert_eq!(r.text, "今は止める依頼はないよ。");
        assert!(!d.exists(), "置き場も作らない");
        // 終わった札しか無くても同じ
        put(&d, "ta-1-001.done", "claude", 1);
        let r = ta.step("Claudeの依頼やめて", 0, 1, &mut n).unwrap();
        assert_eq!(r.text, CANCEL_NONE);
        assert!(cancels(&d).is_empty());
        assert!(n.iter().any(|x| x.contains("result=none")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn confirm_no_still_only_cancels_the_confirm() {
        let d = tmp("cancel-confirm");
        put(&d, "ta-1-001.json", "claude", 1);
        let mut ta = TaskAsk::new(d.clone(), 60);
        let mut n = Vec::new();
        for no in ["やめて", "だめ", "キャンセル"] {
            ta.step("Geminiに天気のこと頼んで", 0, 2, &mut n).unwrap();
            let r = ta.step(no, 1_000, 3, &mut n).unwrap();
            assert_eq!(
                (r.kind, r.text.as_str()),
                (Kind::Cancelled, CANCELLED),
                "{no}"
            );
            assert!(!ta.awaiting());
            assert!(cancels(&d).is_empty(), "{no}: 前の札は止めない");
        }
        assert_eq!(jobs(&d).len(), 1, "新しい札も書かない");
        // 聞き返し中でも、はっきり「さっきの依頼やめて」なら前の札を止める（聞き返し中の頼みもやめる）
        ta.step("Geminiに天気のこと頼んで", 0, 2, &mut n).unwrap();
        let r = ta.step("さっきの依頼やめて", 1_000, 3, &mut n).unwrap();
        assert_eq!(
            (r.kind, r.text.as_str()),
            (Kind::CancelRequested, CANCEL_REQUESTED)
        );
        assert!(!ta.awaiting());
        assert_eq!(cancels(&d), ["ta-1-001.cancel"]);
        assert_eq!(pending_jobs(&d), 1, "聞き返し中の頼みは書かない");
        // 止める札が無ければ、聞き返しをやめるだけ
        let e = tmp("cancel-confirm-empty");
        let mut ta = TaskAsk::new(e.clone(), 60);
        ta.step("Claudeに天気のこと頼んで", 0, 2, &mut n).unwrap();
        let r = ta.step("さっきの依頼キャンセル", 1_000, 3, &mut n).unwrap();
        assert_eq!((r.kind, r.text.as_str()), (Kind::Cancelled, CANCELLED));
        assert!(!ta.awaiting());
        assert!(!e.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cancel_marker_is_honored_by_task_runner_before_start() {
        let d = tmp("cancel-contract");
        let q = d.join("queue");
        let mut ta = TaskAsk::new(q.clone(), 60);
        let mut n = Vec::new();
        ta.step("Claudeに天気のこと頼んで", 0, 1_763_190_000, &mut n);
        ta.step("うん", 1, 1_763_190_001, &mut n);
        let r = ta
            .step("Claudeの依頼やめて", 2, 1_763_190_002, &mut n)
            .unwrap();
        assert_eq!(r.kind, Kind::CancelRequested);
        let cfg = desk_companion_task::config::Config {
            enabled: true,
            queue_dir: q.clone(),
            inbox_dir: d.join("inbox"),
            work_dir: d.join("work"),
            log_file: Some(d.join("runner.log")),
            claude_bin: d.join("no-such-claude"),
            agy_bin: d.join("no-such-agy"),
            ..Default::default()
        };
        let mut runner = desk_companion_task::Runner::new(cfg).unwrap();
        let got = runner.drain();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1, desk_companion_task::Done::Cancelled);
        let p = jobs(&d.join("inbox"))[0].clone();
        let stem = p.file_stem().unwrap().to_str().unwrap().to_string();
        let it = crate::inbox::parse(&stem, &std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(it.title, "Claudeへの作業");
        assert_eq!(it.summary, "依頼を止めたよ。");
        assert_eq!(
            crate::inbox::fixed_text(&it),
            "Claudeへの作業が取りやめになったよ。依頼を止めたよ。"
        );
        assert!(cancels(&q).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn confirm_window_is_clamped() {
        assert_eq!(TaskAsk::new(PathBuf::from("/x"), 1).confirm_ms, 10_000);
        assert_eq!(TaskAsk::new(PathBuf::from("/x"), 60).confirm_ms, 60_000);
        assert_eq!(TaskAsk::new(PathBuf::from("/x"), 9_999).confirm_ms, 600_000);
    }

    #[test]
    fn redact_on_masks_before_confirm_and_job_write() {
        let d = tmp("redact-on");
        let mut ta = TaskAsk::new(d.clone(), 60).with_redact(true);
        let mut notes = Vec::new();
        let email = "test@example.com";
        let phone = "090-1234-5678";
        let r = ta
            .step(
                &format!("Geminiに{email}と{phone}を調べてもらって"),
                1_000,
                1_763_190_000,
                &mut notes,
            )
            .unwrap();
        assert_eq!(r.kind, Kind::Asked);
        assert!(!r.text.contains(email), "{}", r.text);
        assert!(!r.text.contains(phone), "{}", r.text);
        assert!(
            r.text.contains(desk_companion_task::redact::MASK),
            "{}",
            r.text
        );
        assert!(
            r.text.ends_with("伏せたところがあるよ。いい？"),
            "{}",
            r.text
        );

        let r2 = ta.step("うん", 2_000, 1_763_190_001, &mut notes).unwrap();
        assert_eq!(r2.kind, Kind::Enqueued);
        let j = jobs(&d);
        assert_eq!(j.len(), 1);
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&j[0]).unwrap()).unwrap();
        let req = v["request"].as_str().unwrap();
        let title = v["title"].as_str().unwrap();
        assert!(!req.contains(email) && !req.contains(phone), "{req}");
        assert!(!title.contains(email) && !title.contains(phone), "{title}");
        assert!(req.contains(desk_companion_task::redact::MASK), "{req}");
        assert!(title.contains(desk_companion_task::redact::MASK), "{title}");
        assert!(notes.iter().any(|n| n.contains("伏せ字 2 件")), "{notes:?}");
        assert!(
            notes
                .iter()
                .all(|n| !n.contains(email) && !n.contains(phone) && !n.contains("調べて")),
            "{notes:?}"
        );

        // 中身なし→次の文で中身を受け取る経路も伏せ字を通る
        notes.clear();
        let r = ta
            .step("Geminiに頼みたい", 3_000, 1_763_190_002, &mut notes)
            .unwrap();
        assert_eq!(r.kind, Kind::NeedRequest);
        let r = ta
            .step(
                &format!("{email} の件を確認して"),
                4_000,
                1_763_190_003,
                &mut notes,
            )
            .unwrap();
        assert_eq!(r.kind, Kind::Asked);
        assert!(!r.text.contains(email), "{}", r.text);
        assert!(
            r.text.ends_with("伏せたところがあるよ。いい？"),
            "{}",
            r.text
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn redact_on_without_matches_and_redact_off_unchanged() {
        let d_on = tmp("redact-noop");
        let d_off = tmp("redact-off");
        let mut on = TaskAsk::new(d_on.clone(), 60).with_redact(true);
        let mut off = TaskAsk::new(d_off.clone(), 60);
        let mut n_on = Vec::new();
        let mut n_off = Vec::new();
        let r_on = on
            .step("Geminiに来週の天気を調べてもらって", 0, 0, &mut n_on)
            .unwrap();
        let r_off = off
            .step("Geminiに来週の天気を調べてもらって", 0, 0, &mut n_off)
            .unwrap();
        assert_eq!(r_on.text, r_off.text);
        assert!(!r_on.text.contains("伏せたところがあるよ"));

        // オフなら合成メールも伏せず、お知らせも付かない
        let mut off2 = TaskAsk::new(d_off.clone(), 60);
        let mut n2 = Vec::new();
        let r = off2
            .step("Geminiにtest@example.comを調べてもらって", 0, 0, &mut n2)
            .unwrap();
        assert!(r.text.contains("test@example.com"), "{}", r.text);
        assert!(!r.text.contains("伏せたところがあるよ"), "{}", r.text);
        assert!(
            !r.text.contains(desk_companion_task::redact::MASK),
            "{}",
            r.text
        );
    }

    #[test]
    fn held_jobs_count_as_pending_and_are_cancel_candidates() {
        let d = tmp("held-luna");
        // .held が無いときは従来どおり
        put(&d, "ta-100-001.json", "claude", 100);
        assert_eq!(pending_jobs(&d), 1);
        assert_eq!(
            cancel_candidate(&d, None),
            Some(("ta-100-001".to_string(), Target::Claude))
        );

        // .held は待ちに含める（.hold や先頭 . は数えない）
        put(&d, "ta-200-001.held", "agy", 200);
        std::fs::write(
            d.join("ta-200-001.hold"),
            "reason=quota\nheld_at=200\ncreated=200\n",
        )
        .unwrap();
        std::fs::write(d.join(".hidden.held"), "{}").unwrap();
        put(&d, "ta-300-001.done", "agy", 300);
        assert_eq!(pending_jobs(&d), 2);

        // 新しい .held が .json より選ばれる（.running が無ければ）
        assert_eq!(
            cancel_candidate(&d, None),
            Some(("ta-200-001".to_string(), Target::Agy))
        );
        assert_eq!(
            cancel_candidate(&d, Some(Target::Agy)),
            Some(("ta-200-001".to_string(), Target::Agy))
        );
        assert_eq!(
            cancel_candidate(&d, Some(Target::Claude)),
            Some(("ta-100-001".to_string(), Target::Claude))
        );

        // .running があれば .held より優先
        put(&d, "ta-050-001.running", "claude", 50);
        assert_eq!(
            cancel_candidate(&d, None),
            Some(("ta-050-001".to_string(), Target::Claude))
        );
        assert_eq!(
            cancel_candidate(&d, Some(Target::Agy)),
            Some(("ta-200-001".to_string(), Target::Agy))
        );
        std::fs::remove_file(d.join("ta-050-001.running")).unwrap();

        // MAX_PENDING_JOBS（3 件）に .held を含めて達すれば Busy
        put(&d, "ta-250-001.held", "agy", 250);
        assert_eq!(pending_jobs(&d), 3);
        let mut ta = TaskAsk::new(d.clone(), 60);
        let mut n = Vec::new();
        ta.step("Geminiに天気のこと頼んで", 0, 300, &mut n).unwrap();
        let r = ta.step("うん", 1, 301, &mut n).unwrap();
        assert_eq!((r.kind, r.text.as_str()), (Kind::Busy, BUSY));

        // 声のキャンセルで最新の .held に .cancel を書く
        let r = ta.step("Geminiの依頼やめて", 2, 302, &mut n).unwrap();
        assert_eq!(r.kind, Kind::CancelRequested);
        assert_eq!(cancels(&d), ["ta-250-001.cancel"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn status_intent_positive() {
        for (t, want) in [
            ("作業どうなってる？", None),
            ("ねえルナ、さっきの作業どうなった？", None),
            ("頼んだやつ終わった？", None),
            ("依頼の状況は", None),
            ("頼んだ作業の進み具合はどう", None),
            ("お願いしたやつまだかな", None),
            ("作業の進捗教えて", None),
            ("Claudeに頼んだやつどうなってる", Some(Target::Claude)),
            ("クロードの作業終わった？", Some(Target::Claude)),
            ("Geminiの依頼どこまで進んだ？", Some(Target::Agy)),
            ("ジェミニさんへの頼みどうなりましたか", Some(Target::Agy)),
        ] {
            assert_eq!(status_intent(t), Some(StatusAsk { target: want }), "{t}");
            // 頼み・止める頼みとは取り合わない
            assert!(intent(t).is_none(), "{t}");
            assert!(cancel_intent(t).is_none(), "{t}");
        }
    }

    #[test]
    fn status_intent_negative() {
        for t in [
            "どうなってる？",
            "終わった",
            "今日どうだった？",
            "仕事どうなってる",
            "Claudeどう思う？",
            "Claudeに天気のこと頼んで",
            "さっきの依頼やめて",
            "作業",
            "作業どうなってるか、あとでClaudeに調べてもらって、まとめてから教えてほしいな",
        ] {
            assert_eq!(status_intent(t), None, "{t}");
        }
    }

    #[test]
    fn status_reads_the_queue_without_writing() {
        let d = tmp("status");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        // 置き場が無い
        let (t, ..) = status_text(&d, None, now);
        assert_eq!(t, "今は頼んでる作業はないよ。");
        // 終わった札だけ（ここ数時間）
        put(&d, "ta-100-001.done", "claude", 100);
        let (t, r, w, last) = status_text(&d, None, now);
        assert_eq!((r, w, last), (0, 0, Some("done")));
        assert_eq!(t, "今は頼んでる作業はないよ。最後に頼んだ「秘密の題」は終わってるよ。");
        // ずっと前に終わったものは言わない
        let (t, ..) = status_text(&d, None, now + RECENT_DONE_S + 60);
        assert_eq!(t, "今は頼んでる作業はないよ。");
        // 動いている札と待ちの札
        put(&d, "ta-200-001.running", "agy", 200);
        put(&d, "ta-300-001.json", "claude", 300);
        put(&d, "ta-301-001.held", "agy", 301);
        let (t, r, w, _) = status_text(&d, None, now + 600);
        assert_eq!((r, w), (1, 2));
        assert_eq!(
            t,
            "今はGeminiが「秘密の題」をやってるところ。10分くらい前からやってるよ。あと2件待ってるよ（うち1件は保留中）。"
        );
        // 名前を言ったらその頼む先だけ
        let (t, ..) = status_text(&d, Some(Target::Claude), now);
        assert_eq!(t, "今は待ってる作業が1件あるよ。");
        let before = jobs(&d);
        let mut ta = TaskAsk::new(d.clone(), 60);
        let mut n = Vec::new();
        let r = ta.step("作業どうなってる？", 0, now + 7200, &mut n).unwrap();
        assert_eq!(r.kind, Kind::Status);
        assert!(r.text.contains("2時間くらい前から"), "{}", r.text);
        assert!(!r.wants_answer);
        assert_eq!(jobs(&d), before, "様子を聞いても置き場に書かない");
        // 記録に件名・頼みの文を出さない
        assert!(n.iter().all(|l| !l.contains("秘密")), "{n:?}");
        assert!(n[0].contains("event=status target=- running=1 waiting=2"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn status_during_confirm_keeps_the_pending_ask() {
        let d = tmp("status-pending");
        let mut ta = TaskAsk::new(d.clone(), 60);
        let mut n = Vec::new();
        let r = ta.step("Claudeに天気のこと頼んで", 0, 100, &mut n).unwrap();
        assert_eq!(r.kind, Kind::Asked);
        let r = ta.step("今の作業どうなってる？", 1000, 101, &mut n).unwrap();
        assert_eq!((r.kind, r.text.as_str()), (Kind::Status, "今は頼んでる作業はないよ。"));
        assert!(ta.awaiting(), "聞き返しはそのまま");
        let r = ta.step("うん", 2000, 102, &mut n).unwrap();
        assert_eq!(r.kind, Kind::Enqueued);
        let r = ta.step("Claudeの作業どうなってる？", 3000, 103, &mut n).unwrap();
        assert_eq!(r.text, "今は待ってる作業が1件あるよ。");
        let _ = std::fs::remove_dir_all(&d);
    }
}
