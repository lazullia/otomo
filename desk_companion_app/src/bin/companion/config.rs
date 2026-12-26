//! r138: 任意の設定ファイル（`--config FILE`）と、受け付ける引数の一覧・非推奨の引数。
//!
//! 設定ファイルは TOML の平らな `key = value` だけ（表・複数行の文字列・日時は使えない）。key は引数の名前から
//! 頭の `--` を外したもの（`barge-in = true`・`llm-history = 40`・`ext-quiet = "22:00-07:00"`・
//! `haas = ["LIB", "GGUF"]`）。`--config` を付けない限り何も読まない。読んだ分は引数の前に並べ、引数で書いた名前は
//! ファイルの分を使わない（引数が勝つ）。知らない名前は日本語 1 行の知らせを出して飛ばす。書き方の誤り・型の違いは
//! 1 行出して終わる。秘密はこのファイルに書かない（合言葉などはファイルのパスで渡す引数だけ）。
use std::collections::HashSet;
use std::path::Path;

/// 引数が後ろに取る値の数
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Arity {
    /// 値を取らない（設定ファイルでは true / false）
    Switch,
    /// 値を 1 つ（文字列か数）
    Value,
    /// 値を 2 つ（`--haas LIB GGUF`。設定ファイルでは 2 つの並び）
    Two,
    /// 次の `--` までのいくつか（`--ref`・`--mic-wav`。設定ファイルでは並びか文字列 1 つ）
    Many,
}
use Arity::{Many, Switch, Two, Value};

/// `companion`（memory を除く）が受け付ける引数のすべて（`args::parse` の match と同じ。試験でそろっているか見る）。
/// `--config` はここに入れない（`expand` が先に取り除く）
pub const FLAGS: &[(&str, Arity)] = &[
    ("--runs", Value),
    ("--text", Value),
    ("--texts", Value),
    ("--fake", Switch),
    ("--no-warm", Switch),
    ("--haas", Two),
    ("--haas-device", Value),
    ("--scripted", Value),
    ("--log", Value),
    ("--trace-levels", Value),
    ("--window", Value),
    ("--idle", Value),
    ("--core", Value),
    ("--size", Value),
    ("--upper", Value),
    ("--no-ambient", Switch),
    ("--mouth-voice-level", Switch),
    ("--irodori", Value),
    ("--caption", Value),
    ("--no-fallback", Switch),
    ("--no-ref", Switch),
    ("--self-ref", Switch),
    ("--ref", Many),
    ("--ref-dir", Value),
    ("--no-fast-first", Switch),
    ("--duration-scale", Value),
    ("--short-pad", Value),
    ("--melt-pick", Value),
    ("--melt-punct", Switch),
    ("--melt-retry", Switch),
    ("--no-melt-retry", Switch),
    ("--irodori-model", Value),
    ("--log-text", Switch),
    ("--first-split-min", Value),
    ("--first-steps", Value),
    ("--split-min", Value),
    ("--no-split-comma", Switch),
    ("--tail-clean", Value),
    ("--tail-retry", Switch),
    ("--end-bang", Switch),
    ("--end-bang-on-cut", Switch),
    ("--no-warm-ping", Switch),
    ("--irodori-timeout", Value),
    ("--max-restarts", Value),
    ("--wake", Value),
    ("--wake-config", Value),
    ("--wake-window", Value),
    ("--wake-follow", Value),
    ("--wake-fuzzy", Switch),
    ("--wake-sound", Switch),
    ("--wake-log-text", Switch),
    ("--wake-tail", Switch),
    ("--hold-fragments", Switch),
    ("--window-resizable", Switch),
    ("--window-borderless", Switch),
    ("--window-topmost", Switch),
    ("--story", Switch),
    ("--story-window", Value),
    ("--story-minutes", Value),
    ("--story-dark-s", Value),
    ("--story-gap-ms", Value),
    ("--story-dir", Value),
    ("--story-caption", Value),
    ("--story-prefix", Value),
    ("--story-prepare", Value),
    ("--story-prepare-dir", Value),
    ("--story-pick", Value),
    ("--story-volume", Value),
    ("--web-view", Value),
    ("--web-view-fps", Value),
    ("--web-view-story-audio", Switch),
    ("--web-view-all-audio", Switch),
    ("--web-view-memory", Switch),
    ("--web-view-token", Value),
    ("--window-follow-extra", Switch),
    ("--window-pos", Value),
    ("--window-fps", Value),
    ("--window-idle-fps", Value),
    ("--window-threads", Value),
    ("--window-idle-threads", Value),
    ("--background-dir", Value),
    ("--background-hours", Value),
    ("--background-fade-ms", Value),
    ("--room-cam", Value),
    ("--room-watch", Switch),
    ("--room-watch-min", Value),
    ("--sleepy-hours", Value),
    ("--task-ask", Switch),
    ("--task-redact", Switch),
    ("--script-read", Switch),
    ("--script-dir", Value),
    ("--task-queue", Value),
    ("--task-confirm-s", Value),
    ("--haas-keywords", Value),
    ("--drop-trivial-utterance", Switch),
    ("--barge-in", Switch),
    ("--early-end", Switch),
    ("--early-end-ms", Value),
    ("--hang-incomplete", Value),
    ("--listen-long-ms", Value),
    ("--filler", Switch),
    ("--early-reply", Switch),
    ("--barge-backchannel", Switch),
    ("--delegate-search", Value),
    ("--delegate-auto", Switch),
    ("--place", Value),
    ("--weather", Value),
    ("--morning-agenda", Value),
    ("--eval-items", Value),
    ("--eval-out", Value),
    ("--eval-gap-ms", Value),
    ("--context-config", Value),
    ("--no-context", Switch),
    ("--listen-backchannel", Switch),
    ("--no-backchannel", Switch),
    ("--backchannel-level", Value),
    ("--barge-decide-ms", Value),
    ("--filler-delay-ms", Value),
    ("--llm-history", Value),
    ("--barge-in-guard-ms", Value),
    ("--barge-in-db", Value),
    ("--trivial-acoustic", Switch),
    ("--trivial-short-ms", Value),
    ("--trivial-quiet-db", Value),
    ("--trivial-mode", Value),
    ("--wake-off", Switch),
    ("--show-text", Switch),
    ("--out", Value),
    ("--freeform", Switch),
    ("--score-only", Value),
    ("--asr-keywords-all", Switch),
    ("--asr-no-keywords", Switch),
    ("--asr-keywords-alpha", Value),
    ("--score-out", Value),
    ("--score-from-jsonl", Value),
    ("--prompts", Value),
    ("--sim-button", Value),
    ("--tail-fade", Value),
    ("--warm-start", Value),
    ("--hold-margin", Value),
    ("--hold-max", Value),
    ("--hold-adaptive", Switch),
    ("--hold-first", Switch),
    ("--no-ext-voice-gather", Switch),
    ("--latency-every", Value),
    ("--out-buffer-frames", Value),
    ("--startup-test-tone", Switch),
    ("--audio-null", Switch),
    ("--gap-stretch", Switch),
    ("--gap-stretch-ratio", Value),
    ("--tts-join", Switch),
    ("--mic-gap", Value),
    ("--mute-minutes", Value),
    ("--sim-clock", Value),
    ("--sim-speed", Value),
    ("--sim-keys", Value),
    ("--ext-events", Value),
    ("--discord-audio", Value),
    ("--ext-quiet", Value),
    ("--ext-max-per-hour", Value),
    ("--ext-queue-ttl", Value),
    ("--ext-convo-hold", Value),
    ("--ext-quiet-exempt", Value),
    ("--ext-dark-policy", Value),
    ("--ext-log", Value),
    ("--ext-night-mail-hold", Switch),
    ("--ext-night-mail-wait", Value),
    ("--inbox", Value),
    ("--inbox-state", Value),
    ("--inbox-every", Value),
    ("--inbox-after-talk", Value),
    ("--quiet", Value),
    ("--llm-http", Value),
    ("--llm-slot", Value),
    ("--llm-ext-slot", Value),
    ("--asr-fix", Switch),
    ("--asr-fix-ms", Value),
    ("--asr-fix-slot", Value),
    ("--llm-keep-warm", Value),
    ("--llm-model", Value),
    ("--llm-timeout", Value),
    ("--llm-max-chars", Value),
    ("--llm-max-tokens", Value),
    ("--llm-system", Value),
    ("--llm-examples", Value),
    ("--llm-examples-file", Value),
    ("--llm-lora", Value),
    ("--llm-lora-when", Value),
    ("--plan-critique", Value),
    ("--llm-dump", Value),
    ("--avoid-short", Value),
    ("--avoid-short-min", Value),
    ("--llm-temperature", Value),
    ("--memory-dir", Value),
    ("--memory-daily", Switch),
    ("--memory-rollup", Switch),
    ("--memory-recall", Switch),
    ("--memory-forget-voice", Switch),
    ("--memory-diary-voice", Switch),
    ("--memory-reflect", Switch),
    ("--memory-mood", Switch),
    ("--memory-impression", Switch),
    ("--memory-dream", Value),
    ("--memory-notes", Value),
    ("--tone", Value),
    ("--tone-state", Value),
    ("--memory-today", Value),
    ("--memory-max-chars", Value),
    ("--memory-guard", Switch),
    ("--memory-keep-versions", Switch),
    ("--memory-avoid", Many),
    ("--memory-avoid-margin-min", Value),
    ("--memory-busy-file", Value),
    ("--memory-busy-stale-min", Value),
    ("--radio-briefing", Switch),
    ("--music", Switch),
    ("--touch", Switch),
    ("--heard-doubt", Switch),
    ("--radio-at", Value),
    ("--radio-state", Value),
    ("--evening-recap", Switch),
    ("--evening-recap-at", Value),
    ("--evening-recap-state", Value),
    ("--shiori-night", Switch),
    ("--shiori-model", Value),
    ("--shiori-unidic", Value),
    ("--shiori-margin-min", Value),
    ("--shiori-timeout-min", Value),
    ("--shiori-start-delay-min", Value),
    ("--shiori-min-free-pct", Value),
    ("--shiori-min-free-mb", Value),
    ("--shiori-window", Value),
    ("--pomodoro", Switch),
    ("--mic-reopen", Switch),
    ("--no-mic-reopen", Switch),
    ("--no-pomodoro", Switch),
    ("--pomodoro-work", Value),
    ("--pomodoro-break", Value),
    ("--pomodoro-long-break", Value),
    ("--pomodoro-cycles", Value),
    ("--pomodoro-state", Value),
    ("--voice-timer", Switch),
    ("--no-voice-timer", Switch),
    ("--voice-timer-state", Value),
    ("--medicine", Switch),
    ("--medicine-at", Value),
    ("--medicine-state", Value),
    ("--medicine-report-dir", Value),
    ("--no-voice-schedule", Switch),
    ("--voice-schedule-state", Value),
    ("--grokbot-digest", Switch),
    ("--ask-mailcal", Switch),
    ("--no-ask-mailcal", Switch),
    ("--grokbot-dir", Value),
    ("--grokbot-state", Value),
    ("--no-llm", Switch),
    ("--llm-stream", Switch),
    ("--no-llm-warm", Switch),
    ("--no-zh-ban", Switch),
    ("--mic-wav", Many),
    ("--turns", Value),
    ("--seconds", Value),
    ("--hang", Value),
    ("--start-db", Value),
    ("--preroll", Value),
];

/// 受け付けるが、今は何も変えない古い引数（常駐の `autostart/run-all.sh` が付けているので、パースは通す）。
/// 使われたら、起動の記録に日本語 1 行を 1 度だけ出す
pub const DEPRECATED: &[(&str, &str)] = &[
    (
        "--listen-backchannel",
        "非推奨の引数 --listen-backchannel: r135 から聞いている間のあいづちは既定オンなので、付けても何も変わらない（止めるのは --no-backchannel）",
    ),
    (
        "--ask-mailcal",
        "非推奨の引数 --ask-mailcal: r112 から予定・メールの問いは既定オンなので、付けても何も変わらない（止めるのは --no-ask-mailcal）",
    ),
];

pub fn arity(flag: &str) -> Option<Arity> {
    FLAGS.iter().find(|(f, _)| *f == flag).map(|(_, a)| *a)
}

/// 非推奨の引数なら、記録に出す 1 行
pub fn deprecation(flag: &str) -> Option<&'static str> {
    DEPRECATED.iter().find(|(f, _)| *f == flag).map(|(_, m)| *m)
}

/// 設定ファイルの値
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Bool(bool),
    Str(String),
    /// 数（書いたまま。`_` だけ外す。読み取りは引数と同じ所でする）
    Num(String),
    List(Vec<String>),
}

#[derive(Debug, PartialEq)]
pub struct Entry {
    pub key: String,
    pub val: Val,
    /// 1 から数えた行
    pub line: usize,
}

/// 平らな TOML を読む。誤りは「N 行目: …」の 1 行で返す
pub fn parse_toml(text: &str) -> Result<Vec<Entry>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out: Vec<Entry> = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let line = n + 1;
        let t = raw.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let err = |m: &str| format!("{line} 行目: {m}");
        if t.starts_with('[') {
            return Err(err("表（[…]）は使えない。平らな key = value だけ"));
        }
        let Some((k, rest)) = t.split_once('=') else {
            return Err(err("key = value の形でない"));
        };
        let k = k.trim();
        let k = k.strip_prefix("--").unwrap_or(k);
        if k.is_empty()
            || !k
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(err(
                "名前は英数字と - だけ（引数の名前から -- を外したもの）",
            ));
        }
        let (val, tail) = value(rest.trim_start()).map_err(|m| err(&m))?;
        let tail = tail.trim_start();
        if !(tail.is_empty() || tail.starts_with('#')) {
            return Err(err("値の後ろに余計なものがある"));
        }
        if out.iter().any(|e| e.key == k) {
            return Err(err(&format!("{k} が 2 回ある")));
        }
        out.push(Entry {
            key: k.to_string(),
            val,
            line,
        });
    }
    Ok(out)
}

/// 値 1 つを読み、残りを返す
fn value(s: &str) -> Result<(Val, &str), String> {
    if s.starts_with('"') || s.starts_with('\'') {
        let (v, r) = string(s)?;
        return Ok((Val::Str(v), r));
    }
    if let Some(mut r) = s.strip_prefix('[') {
        let mut items = Vec::new();
        loop {
            r = r.trim_start();
            if let Some(x) = r.strip_prefix(']') {
                return Ok((Val::List(items), x));
            }
            let (v, x) = if r.starts_with('"') || r.starts_with('\'') {
                string(r)?
            } else {
                let (w, x) = word(r);
                match number(w) {
                    Some(n) => (n, x),
                    None => return Err("並びの中は文字列か数だけ（1 行で、] で閉じる）".into()),
                }
            };
            items.push(v);
            r = x.trim_start();
            if let Some(x) = r.strip_prefix(',') {
                r = x;
            } else if !r.starts_with(']') {
                return Err("並びは , で区切って ] で閉じる（1 行で）".into());
            }
        }
    }
    let (w, r) = word(s);
    match w {
        "true" => Ok((Val::Bool(true), r)),
        "false" => Ok((Val::Bool(false), r)),
        "" => Err("値が無い".into()),
        _ => match number(w) {
            Some(n) => Ok((Val::Num(n), r)),
            None => Err(
                "値は true・false・数・\"文字列\"・[並び] のどれか（文字列は \" で囲む）".into(),
            ),
        },
    }
}

/// 区切り（空白・#・,・]）までの語
fn word(s: &str) -> (&str, &str) {
    let end = s
        .find(|c: char| c.is_whitespace() || matches!(c, '#' | ',' | ']'))
        .unwrap_or(s.len());
    (&s[..end], &s[end..])
}

fn number(w: &str) -> Option<String> {
    let ok = w.chars().any(|c| c.is_ascii_digit())
        && w.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | '_' | 'e' | 'E'));
    ok.then(|| w.replace('_', ""))
}

/// "…"（エスケープあり）か '…'（そのまま）。複数行の文字列は使えない
fn string(s: &str) -> Result<(String, &str), String> {
    if s.starts_with("\"\"\"") || s.starts_with("'''") {
        return Err("複数行の文字列は使えない（1 行で書く）".into());
    }
    let q = s.chars().next().unwrap_or('"');
    let body = &s[1..];
    if q == '\'' {
        return match body.find('\'') {
            Some(e) => Ok((body[..e].to_string(), &body[e + 1..])),
            None => Err("文字列が ' で閉じていない".into()),
        };
    }
    let mut out = String::new();
    let mut it = body.char_indices();
    while let Some((i, c)) = it.next() {
        match c {
            '"' => return Ok((out, &body[i + 1..])),
            '\\' => {
                let Some((_, e)) = it.next() else { break };
                match e {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'b' => out.push('\u{8}'),
                    'f' => out.push('\u{c}'),
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    'u' | 'U' => {
                        let len = if e == 'u' { 4 } else { 8 };
                        let hex: String = it.by_ref().take(len).map(|(_, h)| h).collect();
                        let ch = u32::from_str_radix(&hex, 16)
                            .ok()
                            .filter(|_| hex.len() == len)
                            .and_then(char::from_u32)
                            .ok_or("\\u の後ろが読めない")?;
                        out.push(ch);
                    }
                    _ => return Err(format!("知らないエスケープ \\{e}")),
                }
            }
            _ => out.push(c),
        }
    }
    Err("文字列が \" で閉じていない".into())
}

/// 引数を読む前に `--config FILE` を広げる。返すのは (引数, 起動の記録に出す行)。
/// `--config` が無ければ引数をそのまま返し、何も読まない
pub fn expand(a: &[String]) -> Result<(Vec<String>, Vec<String>), String> {
    expand_with(a, |p| std::fs::read_to_string(p))
}

pub fn expand_with(
    a: &[String],
    read: impl Fn(&Path) -> std::io::Result<String>,
) -> Result<(Vec<String>, Vec<String>), String> {
    if a.len() < 2 {
        return Ok((a.to_vec(), Vec::new()));
    }
    // 引数を頭から見て、--config を取り除き、書いた名前を覚える（値は引数の数に合わせて飛ばす）
    let mut path: Option<String> = None;
    let mut rest: Vec<String> = Vec::new();
    let mut cli: HashSet<&str> = HashSet::new();
    let mut i = 2;
    while i < a.len() {
        let t = a[i].as_str();
        if t == "--config" {
            let Some(p) = a.get(i + 1).filter(|p| !p.starts_with("--")) else {
                return Err(
                    "--config にはファイルのパスが要る（例 --config companion.toml）".into(),
                );
            };
            if path.is_some() {
                return Err("--config は 1 つだけ".into());
            }
            path = Some(p.clone());
            i += 2;
            continue;
        }
        let step = if t.starts_with("--") {
            cli.insert(t);
            match arity(t) {
                Some(Switch) | None => 1,
                Some(Value) => 2,
                Some(Two) => 3,
                Some(Many) => {
                    1 + a[i + 1..]
                        .iter()
                        .take_while(|x| !x.starts_with("--"))
                        .count()
                }
            }
        } else {
            1
        };
        let end = (i + step).min(a.len());
        rest.extend_from_slice(&a[i..end]);
        i = end;
    }
    let Some(path) = path else {
        return Ok((a.to_vec(), Vec::new()));
    };
    let text =
        read(Path::new(&path)).map_err(|e| format!("設定ファイル {path} を読めない: {e}"))?;
    let entries = parse_toml(&text).map_err(|e| format!("設定ファイル {path}: {e}"))?;
    let mut notes = Vec::new();
    let mut from_file: Vec<String> = Vec::new();
    let (mut used, mut by_cli) = (0usize, 0usize);
    for Entry { key, val, line } in entries {
        let flag = format!("--{key}");
        let bad = |m: &str| format!("設定ファイル {path}: {line} 行目: {key} は{m}");
        if key == "config" {
            notes.push(format!(
                "設定ファイル: {line} 行目の config は読まない（設定ファイルの中から別の設定ファイルは読まない）"
            ));
            continue;
        }
        let Some(ar) = arity(&flag) else {
            notes.push(format!(
                "設定ファイル: {line} 行目の {key} は知らない名前なので飛ばした"
            ));
            continue;
        };
        if cli.contains(flag.as_str()) {
            by_cli += 1;
            continue;
        }
        match (ar, val) {
            (Switch, Val::Bool(true)) => from_file.push(flag),
            (Switch, Val::Bool(false)) => {
                if arity(&format!("--no-{key}")).is_some() {
                    notes.push(format!(
                        "設定ファイル: {line} 行目の {key} = false は書かないのと同じ（止めるときは no-{key} = true）"
                    ));
                }
                continue;
            }
            (Switch, _) => return Err(bad(" true か false")),
            (Value, Val::Str(s) | Val::Num(s)) => {
                from_file.push(flag);
                from_file.push(s);
            }
            (Value, _) => return Err(bad("文字列か数（\"…\" か 40 など）")),
            (Two, Val::List(v)) if v.len() == 2 => {
                from_file.push(flag);
                from_file.extend(v);
            }
            (Two, _) => return Err(bad(" 2 つの並び（[\"…\", \"…\"]）")),
            (Many, Val::Str(s)) if !s.starts_with("--") => {
                from_file.push(flag);
                from_file.push(s);
            }
            (Many, Val::List(v)) if !v.is_empty() && v.iter().all(|x| !x.starts_with("--")) => {
                from_file.push(flag);
                from_file.extend(v);
            }
            (Many, _) => return Err(bad("文字列か並び（-- で始まらないもの）")),
        }
        used += 1;
    }
    notes.insert(
        0,
        format!("設定ファイルを読んだ: {path}（使った {used} 個。引数でも書いた {by_cli} 個は引数の方を使う）"),
    );
    let mut out = a[..2].to_vec();
    out.extend(from_file);
    out.extend(rest);
    Ok((out, notes))
}

/// 設定ファイルの誤りを 1 行出して終わる（使い方と同じ終わりの番号）
pub fn fail(e: &str) -> ! {
    eprintln!("{e}");
    std::process::exit(64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(s: &[&str]) -> Vec<String> {
        let mut a = vec!["companion".to_string(), "live".to_string()];
        a.extend(s.iter().map(|x| x.to_string()));
        a
    }

    fn ex(file: &str, s: &[&str]) -> Result<(Vec<String>, Vec<String>), String> {
        let f = file.to_string();
        expand_with(&argv(s), move |_| Ok(f.clone()))
    }

    #[test]
    fn toml_flat_values() {
        let t = "\u{feff}# 頭の注釈\n\
                 barge-in = true\n\
                 \n\
                 wake-off = false   # 後ろの注釈\n\
                 llm-history = 40\n\
                 start-db = -3.5\n\
                 llm-keep-warm = 1_200\n\
                 ext-quiet = \"22:00-07:00\"\n\
                 caption = \"a\\\"b # c\\u3042\\n\"\n\
                 place = '東京 # そのまま \\n'\n\
                 haas = [\"/x/lib.dylib\", '/x/m.gguf',]\n\
                 sim-button = [ 1 , 2 ]\n\
                 --log = \"/tmp/l\"\n";
        let e = parse_toml(t).unwrap();
        let kv: Vec<(&str, &Val)> = e.iter().map(|e| (e.key.as_str(), &e.val)).collect();
        assert_eq!(
            kv,
            vec![
                ("barge-in", &Val::Bool(true)),
                ("wake-off", &Val::Bool(false)),
                ("llm-history", &Val::Num("40".into())),
                ("start-db", &Val::Num("-3.5".into())),
                ("llm-keep-warm", &Val::Num("1200".into())),
                ("ext-quiet", &Val::Str("22:00-07:00".into())),
                ("caption", &Val::Str("a\"b # cあ\n".into())),
                ("place", &Val::Str("東京 # そのまま \\n".into())),
                (
                    "haas",
                    &Val::List(vec!["/x/lib.dylib".into(), "/x/m.gguf".into()])
                ),
                ("sim-button", &Val::List(vec!["1".into(), "2".into()])),
                ("log", &Val::Str("/tmp/l".into())),
            ]
        );
        assert_eq!(e[0].line, 2);
        assert_eq!(e[1].line, 4);
        assert!(parse_toml("").unwrap().is_empty());
    }

    #[test]
    fn toml_errors_name_the_line() {
        for (t, want) in [
            ("[live]\nx = 1", "1 行目: 表"),
            ("a = 1\nb", "2 行目: key = value"),
            ("a = abc", "1 行目: 値は"),
            ("a = \"abc", "閉じていない"),
            ("a = 'abc", "閉じていない"),
            ("a = \"\"\"x", "複数行"),
            ("a = [\"x\"", "閉じる"),
            ("a = [true]", "並びの中"),
            ("a = 1 2", "余計"),
            ("a = ", "値が無い"),
            ("a b = 1", "名前は"),
            ("a = 1\na = 2", "2 行目: a が 2 回"),
            ("a = \"\\q\"", "エスケープ"),
            ("a = \"\\u30\"", "\\u"),
        ] {
            let e = parse_toml(t).unwrap_err();
            assert!(e.contains(want), "{t:?} → {e}");
        }
    }

    #[test]
    fn no_config_means_nothing_is_read() {
        let a = argv(&["--barge-in", "--llm-history", "40"]);
        let (b, notes) = expand_with(&a, |_| panic!("読まない")).unwrap();
        assert_eq!(b, a);
        assert!(notes.is_empty());
        let a = vec!["companion".to_string()];
        assert_eq!(expand_with(&a, |_| panic!()).unwrap().0, a);
    }

    #[test]
    fn file_goes_first_and_cli_wins() {
        let f = "barge-in = true\nllm-history = 10\nhaas = [\"L\", \"G\"]\nref = [\"a\", \"b\"]\nmic-wav = \"w.wav\"\n";
        let (b, notes) = ex(
            f,
            &[
                "--llm-history",
                "40",
                "--config",
                "c.toml",
                "--ref",
                "z",
                "--turns",
                "1",
            ],
        )
        .unwrap();
        assert_eq!(
            b,
            argv(&[
                "--barge-in",
                "--haas",
                "L",
                "G",
                "--mic-wav",
                "w.wav",
                "--llm-history",
                "40",
                "--ref",
                "z",
                "--turns",
                "1"
            ])
        );
        assert_eq!(
            notes,
            vec![
                "設定ファイルを読んだ: c.toml（使った 3 個。引数でも書いた 2 個は引数の方を使う）"
            ]
        );
    }

    #[test]
    fn config_word_inside_a_value_is_not_the_flag() {
        let (b, notes) = expand_with(&argv(&["--text", "--config", "--turns", "1"]), |_| {
            panic!("読まない")
        })
        .unwrap();
        assert_eq!(b, argv(&["--text", "--config", "--turns", "1"]));
        assert!(notes.is_empty());
    }

    #[test]
    fn unknown_keys_and_false_switches_only_note() {
        let f = "no-such-flag = 1\nconfig = \"other.toml\"\npomodoro = false\nbarge-in = false\n";
        let (b, notes) = ex(f, &["--config", "c.toml"]).unwrap();
        assert_eq!(b, argv(&[]));
        assert_eq!(notes.len(), 4, "{notes:?}");
        assert!(notes[0].starts_with("設定ファイルを読んだ: c.toml（使った 0 個"));
        assert_eq!(
            notes[1],
            "設定ファイル: 1 行目の no-such-flag は知らない名前なので飛ばした"
        );
        assert!(notes[2].contains("2 行目の config は読まない"));
        assert!(notes[3].contains(
            "3 行目の pomodoro = false は書かないのと同じ（止めるときは no-pomodoro = true）"
        ));
    }

    #[test]
    fn wrong_types_and_bad_config_flag_are_errors() {
        for (f, want) in [
            ("barge-in = 1", "1 行目: barge-in は true か false"),
            ("llm-history = true", "llm-history は文字列か数"),
            ("llm-history = [\"1\"]", "llm-history は文字列か数"),
            ("haas = [\"L\"]", "haas は 2 つの並び"),
            ("haas = \"L\"", "haas は 2 つの並び"),
            ("ref = []", "ref は文字列か並び"),
            ("ref = [\"--x\"]", "ref は文字列か並び"),
            ("[t]", "c.toml: 1 行目: 表"),
        ] {
            let e = ex(f, &["--config", "c.toml"]).unwrap_err();
            assert!(e.contains(want), "{f:?} → {e}");
        }
        assert!(ex("", &["--config"]).unwrap_err().contains("パスが要る"));
        assert!(ex("", &["--config", "--barge-in"])
            .unwrap_err()
            .contains("パスが要る"));
        assert!(ex("", &["--config", "a", "--config", "b"])
            .unwrap_err()
            .contains("1 つだけ"));
        let e = expand_with(&argv(&["--config", "/no/such"]), |p| {
            std::fs::read_to_string(p)
        })
        .unwrap_err();
        assert!(e.starts_with("設定ファイル /no/such を読めない: "), "{e}");
    }

    #[test]
    fn deprecated_flags_are_known_and_have_one_line() {
        for (f, m) in DEPRECATED {
            assert_eq!(arity(f), Some(Switch), "{f} はパースを通す");
            assert!(m.starts_with("非推奨の引数 ") && !m.contains('\n'));
            assert_eq!(deprecation(f), Some(*m));
        }
        assert_eq!(deprecation("--no-backchannel"), None);
        assert_eq!(deprecation("--barge-backchannel"), None);
    }

    /// FLAGS と args::parse の match の腕がそろっていること（足し忘れの見張り）
    #[test]
    fn flag_table_matches_the_parser() {
        let src = include_str!("args.rs");
        let body =
            &src[src.find("pub fn parse(").unwrap()..src.find("pub fn out_buffer_frames").unwrap()];
        let mut arms: Vec<&str> = Vec::new();
        for l in body.lines() {
            let t = l.trim_start();
            if !t.starts_with("\"--") || !t.contains("=>") {
                continue;
            }
            let head = &t[..t.find("=>").unwrap()];
            arms.extend(head.split('|').map(|x| x.trim().trim_matches('"')));
        }
        let mut table: Vec<&str> = FLAGS.iter().map(|(f, _)| *f).collect();
        let mut sorted = arms.clone();
        sorted.sort_unstable();
        table.sort_unstable();
        assert_eq!(sorted, table);
        let set: HashSet<&str> = table.iter().copied().collect();
        assert_eq!(set.len(), table.len(), "FLAGS に重なりがある");
        assert!(arity("--config").is_none());
    }

    /// 常駐の起動（autostart/run-all.sh の live と scripts/app-run.sh の live の既定）の引数がすべて知っている名前であること
    #[test]
    fn resident_flags_are_all_known() {
        let run_all = include_str!("../../../../autostart/run-all.sh");
        let live = &run_all[run_all.find("live() {").unwrap()..];
        let live = &live[..live.find("\n}").unwrap()];
        let app_run = include_str!("../../../../scripts/app-run.sh");
        let defaults = &app_run[app_run.find("args=(--haas").unwrap()..];
        let defaults = &defaults[..defaults.find("\nfi").unwrap()];
        let mut n = 0;
        for w in live.split_whitespace().chain(defaults.split_whitespace()) {
            let w = w.trim_start_matches("args=(");
            if !w.starts_with("--") {
                continue;
            }
            assert!(arity(w).is_some(), "{w} を知らない");
            n += 1;
        }
        assert!(n >= 50, "数え {n}");
    }

    /// examples/companion.toml がそのまま読めて、知らない名前が無いこと
    #[test]
    fn example_file_reads_clean() {
        let f = include_str!("../../../../examples/companion.toml");
        let entries = parse_toml(f).unwrap();
        assert!(entries.len() >= 10);
        let (b, notes) = ex(f, &["--config", "companion.toml"]).unwrap();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(b.len() > 10);
        for e in &entries {
            assert!(arity(&format!("--{}", e.key)).is_some(), "{}", e.key);
            assert!(
                !e.key.contains("token")
                    || matches!(&e.val, Val::Str(s) if s == "off" || s.starts_with('/')),
                "合言葉そのものは書かない"
            );
        }
    }
}
