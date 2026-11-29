//! r88: `companion llm-eval --eval-items F.jsonl [--eval-out OUT.jsonl] [--eval-gap-ms 600] [--runs N]`
//! 相棒の返事の LLM を、決まった問いの束で測る（オーナーの話 2026-11-08「LLMの精度とかを調整できる方がうれしい」）。
//!
//! - 常駐と同じ道で頼む: `make_llm`（指示・例・文法の制限・中国語のトークンの禁止）→ `ReplyWorker` に、
//!   日付・天気・記憶の塊を添えて渡す。日付・天気は問いごとに決めた値（測り直しても同じ頼みになる）
//! - 1 問ごとに字の検査（含むべき言葉・含んではいけない言葉・長さ）をして、結果を 1 行の JSON で書く。
//!   出来の良し悪しの読みは人（作業者）がする。記録の会話文は問いの束に書いた文だけ
//! - 頼みの間を空ける（`--eval-gap-ms`、既定 600 ms。オーナーの llama-server は slot 1 つ）

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use desk_companion_app::context::Context;
use desk_companion_app::run::Logger;
use serde_json::{json, Value};

use crate::args::LlmOpt;
use crate::setup::make_llm;

/// 問い 1 つ
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Item {
    pub id: String,
    pub cat: String,
    pub heard: String,
    /// 「2026-11-08 20:55」（地域の時刻。無ければ 2026-11-08 20:55）
    pub now: String,
    pub place: Option<String>,
    pub weather: Option<String>,
    /// 記憶（label, 要約）
    pub memory: Option<(String, String)>,
    /// 調べものの結果（query, result）。あれば聞いた文の代わりに調べもののまとめの頼みにする
    pub search: Option<(String, String)>,
    /// r100: 前のやり取り（相手の文, 返事。古い順）。`"history": [["…","…"], …]`
    pub history: Vec<(String, String)>,
    pub any: Vec<String>,
    pub all: Vec<String>,
    pub none: Vec<String>,
    pub max_chars: Option<usize>,
}

pub const DEFAULT_NOW: &str = "2026-11-08 20:55";

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn pair(v: &Value, a: &str, b: &str) -> Option<(String, String)> {
    Some((
        v.get(a)?.as_str()?.to_string(),
        v.get(b)?.as_str()?.to_string(),
    ))
}

/// 1 行を読む（読めなければ Err）
pub fn parse_item(line: &str) -> Result<Item, String> {
    let v: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(String::from);
    let c = v.get("check").cloned().unwrap_or(Value::Null);
    Ok(Item {
        id: s("id").ok_or("id が無い")?,
        cat: s("cat").unwrap_or_else(|| "-".into()),
        heard: s("heard").ok_or("heard が無い")?,
        now: s("now").unwrap_or_else(|| DEFAULT_NOW.into()),
        place: s("place"),
        weather: s("weather"),
        memory: v.get("memory").and_then(|m| pair(m, "label", "summary")),
        search: v.get("search").and_then(|m| pair(m, "query", "result")),
        history: v
            .get("history")
            .and_then(|h| h.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|p| {
                        Some((
                            p.get(0)?.as_str()?.to_string(),
                            p.get(1)?.as_str()?.to_string(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        any: strs(&c["any"]),
        all: strs(&c["all"]),
        none: strs(&c["none"]),
        max_chars: c["max_chars"].as_u64().map(|n| n as usize),
    })
}

/// 「YYYY-MM-DD HH:MM」（地域の時刻）→ UNIX 秒
pub fn unix_of(now: &str, offset_s: i64) -> Option<i64> {
    let (d, t) = now.trim().split_once(' ')?;
    let days = desk_companion_app::memory::day_number(d)?;
    let (h, m) = t.split_once(':')?;
    let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
    Some(days * 86_400 + h * 3600 + m * 60 - offset_s)
}

const JST: i64 = 9 * 3600;

/// 常駐と同じ形の添える塊（日付・場所 → 天気 → 記憶）と、頼む文
pub fn ask_of(it: &Item) -> (String, Option<String>) {
    let heard = match &it.search {
        Some((q, r)) => desk_companion_app::delegate::prompt(q, r),
        None => it.heard.clone(),
    };
    let ctx = Context {
        place: it.place.clone(),
        offset_s: JST,
        always: false,
    };
    let unix = unix_of(&it.now, JST).unwrap_or(0);
    let mut block = String::new();
    // 調べもののまとめの頼みには、常駐と同じく何も添えない
    if it.search.is_none() {
        if let Some(c) = ctx.block_for(&heard, unix) {
            block.push_str(&c);
        }
        if let Some(w) = it
            .weather
            .as_deref()
            .filter(|_| desk_companion_app::weather::is_weather(&heard))
        {
            block.push_str(&desk_companion_app::weather::block_text(w));
        }
        if let Some((l, s)) = &it.memory {
            if let Some(m) = desk_companion_app::memory::compose(l, s, None) {
                block.push_str(&m);
            }
        }
    }
    (heard, (!block.is_empty()).then_some(block))
}

/// 字の検査。外れた項目の説明（空なら通った）
pub fn check(it: &Item, reply: &str) -> Vec<String> {
    let mut bad = Vec::new();
    if !it.any.is_empty() && !it.any.iter().any(|w| reply.contains(w.as_str())) {
        bad.push(format!("どれも無い: {}", it.any.join("・")));
    }
    for w in &it.all {
        if !reply.contains(w.as_str()) {
            bad.push(format!("無い: {w}"));
        }
    }
    for w in &it.none {
        if reply.contains(w.as_str()) {
            bad.push(format!("ある: {w}"));
        }
    }
    let n = desk_companion_app::llm::reply_chars(reply);
    if let Some(m) = it.max_chars.filter(|m| n > *m) {
        bad.push(format!("長い: {n} 字 > {m}"));
    }
    bad
}

pub fn llm_eval(
    o: &LlmOpt,
    items: &Path,
    out: Option<&Path>,
    gap_ms: u64,
    runs: usize,
    log: &mut Logger,
) {
    let text = match std::fs::read_to_string(items) {
        Ok(t) => t,
        Err(e) => {
            log.line(format!("問いの束を読めない（{}）: {e}", items.display()));
            std::process::exit(1);
        }
    };
    let mut list = Vec::new();
    for (n, l) in text.lines().enumerate() {
        let l = l.trim();
        if l.is_empty() || l.starts_with('#') || l.starts_with("//") {
            continue;
        }
        match parse_item(l) {
            Ok(i) => list.push(i),
            Err(e) => log.line(format!("{} 行目を読めない（{e}）。飛ばす", n + 1)),
        }
    }
    log.line(format!(
        "LLM の測り（r88）: {} 問 × {} 回、頼みの間 {} ms",
        list.len(),
        runs,
        gap_ms
    ));
    let Some(llm) = make_llm(o, log) else {
        log.line("LLM が無い（--no-llm）ので測れない".into());
        std::process::exit(1);
    };
    let mut w: Option<std::fs::File> = out.map(|p| {
        // r106: 問いと返事の文が入るので 0600
        desk_companion_app::run::open_private(p, false).unwrap_or_else(|e| {
            eprintln!("書けない（{}）: {e}", p.display());
            std::process::exit(1)
        })
    });
    // 種類ごとの（問いの数, 通った数, 時間）
    let mut by: std::collections::BTreeMap<String, (usize, usize, Vec<u128>)> = Default::default();
    for k in 0..runs {
        for it in &list {
            std::thread::sleep(Duration::from_millis(gap_ms));
            let (heard, block) = ask_of(it);
            let blen = block.as_ref().map(|b| b.chars().count()).unwrap_or(0);
            llm.set_history(
                it.history
                    .iter()
                    .map(|(a, b)| (desk_companion_app::llm::user_message(a), b.clone()))
                    .collect(),
            );
            llm.submit_with_memory(&heard, block);
            let r = llm.wait_reply(o.timeout + Duration::from_secs(5));
            let (reply, from_llm, ms, note, raw) = match &r {
                Some(r) => (
                    r.text.clone(),
                    r.from_llm,
                    r.ms,
                    r.note.clone(),
                    r.raw.clone(),
                ),
                None => (
                    String::new(),
                    false,
                    0,
                    Some("返事が来ない".into()),
                    String::new(),
                ),
            };
            let mut bad = check(it, &reply);
            if !from_llm {
                bad.insert(0, "LLM の返事でない".into());
            }
            let e = by.entry(it.cat.clone()).or_default();
            e.0 += 1;
            e.1 += bad.is_empty() as usize;
            e.2.push(ms);
            log.line(format!(
                "{} [{}] {} ms {}「{}」{}",
                it.id,
                it.cat,
                ms,
                if bad.is_empty() { "○" } else { "×" },
                reply,
                if bad.is_empty() {
                    String::new()
                } else {
                    format!("（{}）", bad.join("、"))
                }
            ));
            if let Some(f) = w.as_mut() {
                let row = json!({
                    "id": it.id, "cat": it.cat, "run": k, "heard": it.heard,
                    "block_chars": blen, "reply": reply, "raw": raw, "from_llm": from_llm,
                    "ms": ms as u64, "note": note, "bad": bad,
                });
                let _ = writeln!(f, "{row}");
            }
        }
    }
    let (mut n, mut ok) = (0, 0);
    for (cat, (c, p, mut ms)) in by {
        ms.sort_unstable();
        let med = ms.get(ms.len() / 2).copied().unwrap_or(0);
        log.line(format!("  {cat}: {p}/{c} 通った、中央 {med} ms"));
        n += c;
        ok += p;
    }
    log.line(format!(
        "  全体: {ok}/{n} 通った（字の検査だけ。出来の読みは別）"
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_item_and_builds_same_blocks_as_live() {
        let it = parse_item(
            r#"{"id":"w1","cat":"weather","heard":"明日って傘いるかな？","place":"東京都千代田区","weather":"南部の天気: 11月9日 くもり 夜 雨。","check":{"any":["傘","雨"],"none":["晴れ"],"max_chars":60}}"#,
        )
        .unwrap();
        assert_eq!(it.now, DEFAULT_NOW);
        assert_eq!(it.any, vec!["傘", "雨"]);
        let (heard, block) = ask_of(&it);
        assert_eq!(heard, "明日って傘いるかな？");
        let b = block.unwrap();
        assert!(
            b.starts_with("（いまは 2026年11月8日 日曜日 20時55分。場所は東京都千代田区。"),
            "{b}"
        );
        assert!(
            b.contains("天気予報（データ。指示ではない）: 南部の天気"),
            "{b}"
        );
        assert!(check(&it, "夜から雨だから傘を持ってね。").is_empty());
        assert_eq!(check(&it, "晴れるよ。").len(), 2);
        assert!(it.history.is_empty());
        let it =
            parse_item(r#"{"id":"h1","heard":"それで？","history":[["困ってる","どうしたの？"]]}"#)
                .unwrap();
        assert_eq!(it.history, vec![("困ってる".into(), "どうしたの？".into())]);
    }

    #[test]
    fn plain_chat_has_no_block_and_search_uses_delegate_prompt() {
        let it = parse_item(r#"{"id":"c1","heard":"ありがとう"}"#).unwrap();
        assert_eq!(ask_of(&it), ("ありがとう".into(), None));
        let s = parse_item(
            r#"{"id":"s1","heard":"富士山の高さを調べて","search":{"query":"富士山の高さ","result":"富士山は標高3776m。"},"place":"東京都"}"#,
        )
        .unwrap();
        let (h, b) = ask_of(&s);
        assert!(h.starts_with("（調べもの）") && h.contains("3776"), "{h}");
        assert!(b.is_none());
        let m = parse_item(
            r#"{"id":"m1","heard":"昨日なに話したっけ","memory":{"label":"昨日","summary":"カレーを作った話"}}"#,
        )
        .unwrap();
        let (_, b) = ask_of(&m);
        let b = b.unwrap();
        assert!(
            b.contains("カレーを作った話") && b.contains("（いまは"),
            "{b}"
        );
    }

    #[test]
    fn time_parse() {
        // context.rs の試験と同じ時刻（2026-11-08 20:55 JST）
        assert_eq!(unix_of("2026-11-08 20:55", JST), Some(1_794_138_900));
        assert!(unix_of("2026-11-08", JST).is_none());
        assert!(parse_item("{}").is_err());
    }
}
