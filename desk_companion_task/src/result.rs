//! Gemini ワーカー（PR-3）: stream-json の 1 行の読み（B15.5）・結果の分類（B7）・道具の行の見張り（B15.3 の 3）。
//! 既定はオフ（`agy.stream_result` / `agy.stderr_classify` / `safety.tool_watch`）。
//! 記録・inbox に生の結果本文・エラー本文・stderr・引数の中身・パスは書かない。
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Component, Path};

/// 道具の見張りで止めた印（`state_dir/tool.stop`、0600）。ワーカーは消さない（オーナーが消す）
pub const TOOL_STOP: &str = "tool.stop";
/// 結果の答えの文 `result.response` を保持する上限（バイト）
pub const MAX_RESULT_RESPONSE: usize = 64 * 1024;
/// 分類のためだけに保持する `result.error` の上限（バイト。記録・inbox には出さない）
pub const MAX_ERROR_TEXT: usize = 4 * 1024;
/// 道具のまとめの件数上限（超えたら fail closed で捨てる）
pub const MAX_TOOL_SUMMARIES: usize = 256;
/// 起動時の確かめ（B15.3 の 2）で保持するコマンド文字列の上限（バイト。超えたら値違い扱い）
pub const MAX_PROBE_CMD_BYTES: usize = 4 * 1024;
/// 枠切れ（quota）の既定の型（大文字小文字を区別しない部分一致。429 は入れない）
pub const QUOTA_PATTERNS: &[&str] = &[
    "quota reached",
    "Resets in",
    "RESOURCE_EXHAUSTED",
    "rate limit",
];
/// 認証切れの型（大文字小文字を区別しない部分一致）
pub const AUTH_PATTERN: &str = "authentication required";
/// 枠切れのときの Luna 向け固定文（エラー本文は出さない）
pub const QUOTA_SUMMARY: &str = "今はGeminiの枠が切れてるから、戻ったら続けるね。";
/// 認証切れのときの Luna 向け固定文（ワーカーはログインしない）
pub const AUTH_SUMMARY: &str = "Geminiにつながらなかった";

/// 道具の行をまとめる鍵（`step_index` ごとに 1 件。無ければ通し番号）
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum StepKey {
    Index(i64),
    Str(String),
    Seq(usize),
}

/// 起動時の確かめ（B15.3 の 2 の (5)）の run だけで取るコマンド取り出しの結果（B15.5。本番では持たない）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeCommandExtract {
    /// `parameters` が JSON オブジェクトではない（または無い）
    NotObject,
    /// `probe_command_key` の鍵が無い
    MissingKey,
    /// `probe_command_key` の値が文字列ではない
    NotString,
    /// `probe_command_key` の値が 4 KiB を超える文字列（値は持たない）
    TooLong,
    /// 4 KiB までの文字列（JSON デコード後のそのままの UTF-8）
    Value(String),
}

/// 起動時の確かめの run だけで持つ道具の引数情報（本番の run では常に `None`）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeToolInfo {
    /// `parameters` がオブジェクトのとき、一番上の鍵の名前の一覧
    pub top_keys: Vec<String>,
    pub command: ProbeCommandExtract,
}

/// 道具の行ごとの短いまとめ（本番の run では引数の中身・鍵の一覧は持たない）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolSummary {
    pub name: String,
    /// `parameters` にパスらしい文字列があったか
    pub has_path: bool,
    /// `parameters` に作業の子の外の絶対パス・`~`・`..` があったか
    pub has_outside_path: bool,
    pub failed: bool,
    pub done: bool,
    /// 起動時の確かめの run だけで埋まる（本番の run では常に `None`）
    pub probe_info: Option<ProbeToolInfo>,
}

/// stream-json の `result` 行から残す最小限の情報
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultEvent {
    pub status: Option<String>,
    pub response: Option<String>,
    /// 分類にだけ使う（記録・inbox には出さない）
    pub error: Option<String>,
}

/// 1 回の stream-json の読みのまとめ
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamSummary {
    pub init_seen: bool,
    pub tools: BTreeMap<StepKey, ToolSummary>,
    pub tool_overflow: bool,
    pub result: Option<ResultEvent>,
    pub result_count: usize,
    pub too_long_lines: usize,
    pub unreadable_lines: usize,
    pub stream_overflow: bool,
    next_seq: usize,
}

impl StreamSummary {
    pub fn with_overflow(stream_overflow: bool) -> Self {
        Self {
            stream_overflow,
            ..Self::default()
        }
    }

    pub fn has_stream_errors(&self) -> bool {
        self.stream_overflow || self.too_long_lines > 0 || self.unreadable_lines > 0
    }
}

/// 道具の見張り（B15.3 の 3）の違反の内訳（件数と名前の有無だけ。パス・引数の値は含めない）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolViolation {
    pub total_tools: usize,
    pub outside_path: usize,
    pub web_or_browser: usize,
    pub unknown: usize,
    pub overflow: bool,
    pub has_named_tool: bool,
}

/// `failed/other` の内訳（記録用の短い種別）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtherReason {
    StreamError,
    MissingResult,
    MultipleResults,
    BadResult,
    ErrorResult,
    NonZeroExit,
}

/// stream-json の分類結果
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Success { response: String },
    Quota,
    Auth,
    ToolViolation(ToolViolation),
    Other(OtherReason),
}

/// UTF-8 の文字境界で `max_bytes` バイト以内に切る
pub fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

fn has_parent_dir(s: &str) -> bool {
    Path::new(s)
        .components()
        .any(|c| matches!(c, Component::ParentDir))
}

fn is_inside_work(p: &Path, work_dir: &Path, work_canon: Option<&Path>) -> bool {
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    if p.starts_with(work_dir) {
        return true;
    }
    work_canon.is_some_and(|wc| p.starts_with(wc))
}

fn is_path_token_sep(c: char) -> bool {
    c.is_whitespace() || matches!(c, ';' | '|' | '&')
}

fn leading_wrapper_len(s: &str) -> usize {
    let mut rest = s;
    loop {
        let trimmed = rest.trim_start_matches(['"', '\'', '`']);
        if let Some(after) = trimmed
            .strip_prefix("$(")
            .or_else(|| trimmed.strip_prefix('('))
        {
            rest = after;
        } else {
            rest = trimmed;
            break;
        }
    }
    s.len() - rest.len()
}

fn strip_token_wrappers(raw: &str) -> &str {
    let mut tok = raw.trim_matches(['"', '\'', '`']);
    loop {
        if let Some(inner) = tok.strip_prefix("$(").and_then(|s| s.strip_suffix(')')) {
            tok = inner;
        } else if let Some(inner) = tok.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
            tok = inner;
        } else if let Some(inner) = tok.strip_prefix("$(") {
            tok = inner;
        } else if let Some(inner) = tok.strip_prefix('(') {
            tok = inner;
        } else {
            break;
        }
        tok = tok.trim_matches(['"', '\'', '`']);
    }
    tok
}

fn match_single_work_prefix(s: &str, work: &Path) -> Option<usize> {
    let w = work.to_str()?.trim_end_matches('/');
    if w.is_empty() {
        return None;
    }
    let (prefix_len, rest) = if let Some(after_scheme) = s.strip_prefix("file://") {
        let after_work = after_scheme.strip_prefix(w)?;
        ("file://".len() + w.len(), after_work)
    } else {
        let after_work = s.strip_prefix(w)?;
        (w.len(), after_work)
    };
    let boundary_ok = rest.is_empty()
        || rest.starts_with('/')
        || rest.starts_with(|c: char| is_path_token_sep(c) || matches!(c, '"' | '\'' | '`' | ')'));
    boundary_ok.then_some(prefix_len)
}

fn match_work_prefix_len(s: &str, work_dir: &Path, work_canon: Option<&Path>) -> Option<usize> {
    let a = match_single_work_prefix(s, work_dir);
    let b = work_canon.and_then(|wc| match_single_work_prefix(s, wc));
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

fn inspect_path_token(
    tok: &str,
    work_dir: &Path,
    work_canon: Option<&Path>,
    has_path: &mut bool,
    has_outside_path: &mut bool,
) {
    if tok.is_empty() {
        return;
    }
    if let Some(rest) = tok.strip_prefix("file://") {
        *has_path = true;
        let p = Path::new(rest);
        if !p.is_absolute() || !is_inside_work(p, work_dir, work_canon) {
            *has_outside_path = true;
        }
    } else if tok.starts_with('/') {
        *has_path = true;
        if !is_inside_work(Path::new(tok), work_dir, work_canon) {
            *has_outside_path = true;
        }
    } else if tok == "~" || tok.starts_with("~/") || has_parent_dir(tok) {
        *has_path = true;
        *has_outside_path = true;
    } else if tok.starts_with("./") || tok.contains('/') {
        *has_path = true;
    }
}

fn inspect_path_str(
    s: &str,
    work_dir: &Path,
    work_canon: Option<&Path>,
    has_path: &mut bool,
    has_outside_path: &mut bool,
) {
    let t = s.trim();
    if t.is_empty() {
        return;
    }
    let mut i = 0;
    while i < t.len() {
        while let Some(c) = t[i..].chars().next() {
            if is_path_token_sep(c) {
                i += c.len_utf8();
            } else {
                break;
            }
        }
        if i >= t.len() {
            break;
        }
        // 作業ディレクトリ自体に空白等が含まれる場合でも 1 つの断片として調べる
        let check_start = i + leading_wrapper_len(&t[i..]);
        let scan_from = match match_work_prefix_len(&t[check_start..], work_dir, work_canon) {
            Some(len) => check_start + len,
            None => i,
        };
        let end = match t[scan_from..].find(is_path_token_sep) {
            Some(rel) => scan_from + rel,
            None => t.len(),
        };
        let tok = strip_token_wrappers(&t[i..end]);
        inspect_path_token(tok, work_dir, work_canon, has_path, has_outside_path);
        i = end;
    }
}

fn inspect_value_for_paths(
    v: &Value,
    work_dir: &Path,
    work_canon: Option<&Path>,
    depth: usize,
    has_path: &mut bool,
    has_outside_path: &mut bool,
) {
    if depth >= 32 {
        return;
    }
    match v {
        Value::String(s) => inspect_path_str(s, work_dir, work_canon, has_path, has_outside_path),
        Value::Array(arr) => {
            for item in arr {
                inspect_value_for_paths(
                    item,
                    work_dir,
                    work_canon,
                    depth + 1,
                    has_path,
                    has_outside_path,
                );
            }
        }
        Value::Object(map) => {
            for item in map.values() {
                inspect_value_for_paths(
                    item,
                    work_dir,
                    work_canon,
                    depth + 1,
                    has_path,
                    has_outside_path,
                );
            }
        }
        _ => {}
    }
}

fn pick_tool_name(m: &serde_json::Map<String, Value>) -> Option<String> {
    for k in ["name", "tool_name", "tool"] {
        if let Some(s) = m.get(k).and_then(Value::as_str) {
            let t = s.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

fn pick_params(m: &serde_json::Map<String, Value>) -> Option<&Value> {
    for k in ["parameters", "arguments", "args", "input"] {
        if let Some(v) = m.get(k) {
            if !v.is_null() {
                return Some(v);
            }
        }
    }
    None
}

fn has_error_flag(m: Option<&serde_json::Map<String, Value>>) -> bool {
    let Some(m) = m else {
        return false;
    };
    if m.get("is_error").and_then(Value::as_bool) == Some(true)
        || m.get("failed").and_then(Value::as_bool) == Some(true)
    {
        return true;
    }
    match m.get("error") {
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(Value::Bool(b)) => *b,
        Some(Value::Object(_)) => true,
        _ => false,
    }
}

fn parse_result_event(obj: &serde_json::Map<String, Value>) -> ResultEvent {
    let status = obj.get("status").and_then(Value::as_str).map(String::from);
    let response = obj
        .get("response")
        .and_then(Value::as_str)
        .map(|s| truncate_utf8(s, MAX_RESULT_RESPONSE));
    let error = match obj.get("error") {
        Some(Value::String(s)) => Some(truncate_utf8(s, MAX_ERROR_TEXT)),
        Some(Value::Object(m)) => m
            .get("message")
            .and_then(Value::as_str)
            .map(|s| truncate_utf8(s, MAX_ERROR_TEXT))
            .or_else(|| {
                Some(truncate_utf8(
                    &Value::Object(m.clone()).to_string(),
                    MAX_ERROR_TEXT,
                ))
            }),
        _ => None,
    };
    ResultEvent {
        status,
        response,
        error,
    }
}

fn extract_probe_info(
    ti_obj: Option<&serde_json::Map<String, Value>>,
    obj: &serde_json::Map<String, Value>,
    cmd_key: &str,
) -> (bool, ProbeToolInfo) {
    let raw = ti_obj
        .and_then(|m| m.get("parameters"))
        .or_else(|| obj.get("parameters"));
    let Some(pv) = raw else {
        return (
            false,
            ProbeToolInfo {
                top_keys: Vec::new(),
                command: ProbeCommandExtract::NotObject,
            },
        );
    };
    let Some(map) = pv.as_object() else {
        return (
            true,
            ProbeToolInfo {
                top_keys: Vec::new(),
                command: ProbeCommandExtract::NotObject,
            },
        );
    };
    let top_keys: Vec<String> = map.keys().cloned().collect();
    let command = match map.get(cmd_key) {
        None => ProbeCommandExtract::MissingKey,
        Some(Value::String(s)) if s.len() > MAX_PROBE_CMD_BYTES => ProbeCommandExtract::TooLong,
        Some(Value::String(s)) => ProbeCommandExtract::Value(s.clone()),
        Some(_) => ProbeCommandExtract::NotString,
    };
    (true, ProbeToolInfo { top_keys, command })
}

fn extract_tool_row(
    event: &str,
    obj: &serde_json::Map<String, Value>,
    work_dir: &Path,
    work_canon: Option<&Path>,
    probe_command_key: Option<&str>,
) -> Option<(Option<Value>, bool, ToolSummary)> {
    let (name, info_obj, params) =
        if let Some(sub) = obj.get("subagent_info").filter(|v| !v.is_null()) {
            let sub_obj = sub.as_object();
            let params = sub_obj.and_then(pick_params).or_else(|| pick_params(obj));
            ("subagent".to_string(), sub_obj, params)
        } else if let Some(ti) = obj.get("tool_info").filter(|v| !v.is_null()) {
            let ti_obj = ti.as_object();
            let name = ti_obj
                .and_then(pick_tool_name)
                .or_else(|| pick_tool_name(obj))
                .unwrap_or_default();
            let params = ti_obj.and_then(pick_params).or_else(|| pick_params(obj));
            (name, ti_obj, params)
        } else if matches!(event, "tool" | "tool_call" | "tool_use" | "subagent") {
            let name = if event == "subagent" {
                "subagent".to_string()
            } else {
                pick_tool_name(obj).unwrap_or_default()
            };
            let params = pick_params(obj);
            (name, None, params)
        } else {
            return None;
        };

    let status = info_obj
        .and_then(|m| m.get("status"))
        .and_then(Value::as_str)
        .or_else(|| obj.get("status").and_then(Value::as_str));
    let done = status.is_some_and(|s| s.eq_ignore_ascii_case("DONE"));
    let failed = status
        .is_some_and(|s| s.eq_ignore_ascii_case("FAILED") || s.eq_ignore_ascii_case("ERROR"))
        || has_error_flag(info_obj)
        || has_error_flag(Some(obj));

    let mut has_path = false;
    let mut has_outside_path = false;
    if let Some(pv) = params {
        inspect_value_for_paths(
            pv,
            work_dir,
            work_canon,
            0,
            &mut has_path,
            &mut has_outside_path,
        );
    }

    let (probe_params_present, probe_info) = match probe_command_key {
        Some(cmd_key) => {
            let (present, info) = extract_probe_info(info_obj, obj, cmd_key);
            (present, Some(info))
        }
        None => (false, None),
    };

    let step_val = obj
        .get("step_index")
        .or_else(|| info_obj.and_then(|m| m.get("step_index")))
        .cloned();

    Some((
        step_val,
        probe_params_present,
        ToolSummary {
            name,
            has_path,
            has_outside_path,
            failed,
            done,
            probe_info,
        },
    ))
}

fn step_key(summary: &mut StreamSummary, v: Option<Value>) -> StepKey {
    match v {
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                StepKey::Index(i)
            } else {
                StepKey::Str(n.to_string())
            }
        }
        Some(Value::String(s)) if !s.is_empty() => StepKey::Str(s),
        _ => {
            let k = StepKey::Seq(summary.next_seq);
            summary.next_seq += 1;
            k
        }
    }
}

/// NDJSON の 1 行を読んで `summary` に反映する。`probe_command_key` が `Some` のときだけ
/// 起動時の確かめ（B15.3 の 2 の (5)）の引数情報を持つ（本番の run では `None`）
pub fn ingest_line_with_probe(
    summary: &mut StreamSummary,
    bytes: &[u8],
    work_dir: &Path,
    work_canon: Option<&Path>,
    probe_command_key: Option<&str>,
) {
    let Ok(text) = std::str::from_utf8(bytes) else {
        summary.unreadable_lines += 1;
        return;
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        summary.unreadable_lines += 1;
        return;
    };
    let Some(obj) = val.as_object() else {
        summary.unreadable_lines += 1;
        return;
    };
    let Some(event) = obj.get("event").and_then(Value::as_str) else {
        summary.unreadable_lines += 1;
        return;
    };

    match event {
        "init" => {
            summary.init_seen = true;
        }
        "result" => {
            summary.result_count += 1;
            summary.result = Some(parse_result_event(obj));
        }
        "text_delta" => {}
        other => {
            if let Some((step_val, probe_params_present, row)) =
                extract_tool_row(other, obj, work_dir, work_canon, probe_command_key)
            {
                let key = step_key(summary, step_val);
                if let Some(prev) = summary.tools.get_mut(&key) {
                    if !row.name.is_empty() {
                        prev.name = row.name;
                    }
                    prev.has_path |= row.has_path;
                    prev.has_outside_path |= row.has_outside_path;
                    prev.failed |= row.failed;
                    prev.done |= row.done;
                    if probe_params_present {
                        prev.probe_info = row.probe_info;
                    }
                } else if summary.tools.len() >= MAX_TOOL_SUMMARIES {
                    summary.tool_overflow = true;
                } else {
                    summary.tools.insert(key, row);
                }
            }
        }
    }
}

/// NDJSON の 1 行を読んで `summary` に反映する。空行は飛ばし、壊れた行・非オブジェクト・非文字列 `event` は数える
pub fn ingest_line(
    summary: &mut StreamSummary,
    bytes: &[u8],
    work_dir: &Path,
    work_canon: Option<&Path>,
) {
    ingest_line_with_probe(summary, bytes, work_dir, work_canon, None);
}

/// Web を読む・開く・落とす道具やブラウザの道具かどうか（大文字小文字を区別しない）
pub fn is_web_or_browser_tool(name: &str) -> bool {
    let low = name.trim().to_ascii_lowercase();
    if low.is_empty() {
        return false;
    }
    low.contains("browser")
        || low.contains("web_fetch")
        || low.contains("webfetch")
        || low.contains("web_search")
        || low.contains("websearch")
        || low.contains("search_web")
        || low.ends_with("_url")
        || low.starts_with("url_")
        || low.contains("_url_")
        || matches!(
            low.as_str(),
            "read_url"
                | "execute_url"
                | "download_url"
                | "fetch_url"
                | "open_url"
                | "http_get"
                | "http_fetch"
                | "curl"
                | "wget"
        )
}

/// B15.3 の 3: 道具の行のまとめをすべて確かめる（1 つでも引っかかれば違反）
pub fn check_tools(summary: &StreamSummary, known_tools: &[String]) -> Result<(), ToolViolation> {
    let mut outside_path = 0usize;
    let mut web_or_browser = 0usize;
    let mut unknown = 0usize;
    let mut has_named_tool = false;

    for t in summary.tools.values() {
        if !t.name.is_empty() {
            has_named_tool = true;
        }
        if t.has_outside_path {
            outside_path += 1;
        }
        if is_web_or_browser_tool(&t.name) {
            web_or_browser += 1;
        }
        let known = !t.name.is_empty() && known_tools.iter().any(|k| k == &t.name);
        if !known {
            unknown += 1;
        }
    }

    if summary.tool_overflow || outside_path > 0 || web_or_browser > 0 || unknown > 0 {
        return Err(ToolViolation {
            total_tools: summary.tools.len(),
            outside_path,
            web_or_browser,
            unknown,
            overflow: summary.tool_overflow,
            has_named_tool,
        });
    }
    Ok(())
}

fn contains_icase(haystack: &str, needle: &str) -> bool {
    haystack
        .to_ascii_lowercase()
        .contains(&needle.to_ascii_lowercase())
}

pub fn matches_quota(text: &str) -> bool {
    QUOTA_PATTERNS.iter().any(|p| contains_icase(text, p))
}

pub fn matches_quota_patterns(text: &str, patterns: &[String]) -> bool {
    patterns
        .iter()
        .any(|p| !p.is_empty() && contains_icase(text, p))
}

fn parse_duration_token(tok: &str) -> Option<u64> {
    if tok.is_empty() || !tok.is_ascii() {
        return None;
    }
    let b = tok.as_bytes();
    let mut i = 0;
    let mut stage = 0u8;
    let mut total: u64 = 0;
    let mut count = 0u8;
    while i < b.len() {
        let start = i;
        let mut val: u64 = 0;
        while i < b.len() && b[i].is_ascii_digit() {
            val = val.checked_mul(10)?.checked_add((b[i] - b'0') as u64)?;
            if val > 9999 {
                return None;
            }
            i += 1;
        }
        if i == start || i >= b.len() {
            return None;
        }
        let (next_stage, mult) = match b[i] {
            b'h' if stage < 1 => (1, 3600u64),
            b'm' if stage < 2 => (2, 60u64),
            b's' if stage < 3 => (3, 1u64),
            _ => return None,
        };
        stage = next_stage;
        i += 1;
        let part = val.checked_mul(mult)?;
        total = total.checked_add(part)?;
        count += 1;
    }
    if count == 0 {
        None
    } else {
        Some(total)
    }
}

/// B7: `Resets in` に続く `<数字>h`・`<数字>m`・`<数字>s`（この順、各任意、1 つ以上必須）を秒で読む。
/// 知らない単位・逆順・9999 超・桁あふれは `None`。
pub fn parse_resets_in(text: &str) -> Option<u64> {
    const NEEDLE: &[u8] = b"resets in";
    let bytes = text.as_bytes();
    if bytes.len() <= NEEDLE.len() {
        return None;
    }
    let mut i = 0;
    while i + NEEDLE.len() <= bytes.len() {
        let boundary_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if boundary_ok && bytes[i..i + NEEDLE.len()].eq_ignore_ascii_case(NEEDLE) {
            let mut j = i + NEEDLE.len();
            let ws_start = j;
            while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                j += 1;
            }
            if j > ws_start {
                let tok_start = j;
                while j < bytes.len() && bytes[j].is_ascii_alphanumeric() {
                    j += 1;
                }
                if j > tok_start {
                    if let Some(secs) = std::str::from_utf8(&bytes[tok_start..j])
                        .ok()
                        .and_then(parse_duration_token)
                    {
                        return Some(secs);
                    }
                }
            }
            i += NEEDLE.len();
        } else {
            i += 1;
        }
    }
    None
}

pub fn matches_auth(text: &str) -> bool {
    contains_icase(text, AUTH_PATTERN)
}

pub fn matches_credit(text: &str) -> bool {
    contains_icase(text, "credit")
}

/// stream-json の読み終えたまとめと終了状態・（任意で）stderr 先頭 4 KiB から結末を分類する
pub fn classify(
    summary: &StreamSummary,
    exit_ok: bool,
    stderr: Option<&str>,
    tool_watch: bool,
    known_tools: &[String],
) -> Verdict {
    classify_with_quota_patterns(summary, exit_ok, stderr, tool_watch, known_tools, None)
}

/// `quota_patterns` が `Some` のとき、既定の枠切れ型の代わりにその一覧を使う
pub fn classify_with_quota_patterns(
    summary: &StreamSummary,
    exit_ok: bool,
    stderr: Option<&str>,
    tool_watch: bool,
    known_tools: &[String],
    quota_patterns: Option<&[String]>,
) -> Verdict {
    // 1. 読みの誤り（長すぎ・壊れた行・上限超過）が 1 つでもあれば fail closed（tool.stop は書かない）
    if summary.has_stream_errors() {
        return Verdict::Other(OtherReason::StreamError);
    }

    // 2. 道具の見張り（B15.3 の 3。stream が正しく読めたときだけ）
    if tool_watch {
        if let Err(v) = check_tools(summary, known_tools) {
            return Verdict::ToolViolation(v);
        }
    }

    // 3. result 行はちょうど 1 つだけ
    if summary.result_count == 0 {
        return Verdict::Other(OtherReason::MissingResult);
    }
    if summary.result_count > 1 {
        return Verdict::Other(OtherReason::MultipleResults);
    }
    let Some(res) = summary.result.as_ref() else {
        return Verdict::Other(OtherReason::MissingResult);
    };

    match res.status.as_deref() {
        Some("SUCCESS") => {
            if !exit_ok {
                return Verdict::Other(OtherReason::NonZeroExit);
            }
            Verdict::Success {
                response: res.response.clone().unwrap_or_default(),
            }
        }
        Some("ERROR") => {
            let err_text = res.error.as_deref().unwrap_or("");
            let err_stderr = stderr.unwrap_or("");
            let is_quota = match quota_patterns {
                Some(pats) => {
                    matches_quota_patterns(err_text, pats)
                        || matches_quota_patterns(err_stderr, pats)
                }
                None => matches_quota(err_text) || matches_quota(err_stderr),
            };
            if is_quota {
                Verdict::Quota
            } else if matches_auth(err_text) || matches_auth(err_stderr) {
                Verdict::Auth
            } else {
                Verdict::Other(OtherReason::ErrorResult)
            }
        }
        _ => Verdict::Other(OtherReason::BadResult),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::StreamReader;
    use std::path::PathBuf;

    fn parse_str(input: &str, work: &Path) -> StreamSummary {
        StreamReader::read_all(
            input.as_bytes(),
            work.to_path_buf(),
            None,
            crate::exec::MAX_LINE,
            crate::exec::MAX_STREAM,
            None,
        )
    }

    #[test]
    fn success_with_result_last_and_key_order_independent() {
        let work = PathBuf::from("/w/ta-1");
        let stream = concat!(
            "{\"event\":\"init\",\"session_id\":\"s1\"}\n",
            "   {\"event\": \"text_delta\", \"delta\": \"途中の文\"}  \n",
            "\n",
            "  {\"response\": \"明日は晴れだよ。\", \"status\": \"SUCCESS\", \"event\": \"result\"}\n",
        );
        let s = parse_str(stream, &work);
        assert!(s.init_seen);
        assert_eq!(s.result_count, 1);
        assert!(!s.has_stream_errors());
        assert_eq!(
            classify(&s, true, None, false, &[]),
            Verdict::Success {
                response: "明日は晴れだよ。".into()
            }
        );
    }

    #[test]
    fn success_without_init_still_succeeds_and_records_missing_init() {
        let work = PathBuf::from("/w/ta-1");
        let s = parse_str(
            r#"{"event":"result","status":"SUCCESS","response":"大丈夫だよ。"}"#,
            &work,
        );
        assert!(!s.init_seen);
        assert_eq!(
            classify(&s, true, None, false, &[]),
            Verdict::Success {
                response: "大丈夫だよ。".into()
            }
        );
    }

    #[test]
    fn result_not_last_still_reads_and_watches_later_tool_rows() {
        let work = PathBuf::from("/w/ta-1");
        let stream = concat!(
            "{\"event\":\"init\"}\n",
            "{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"答え\"}\n",
            "{\"event\":\"step\",\"step_index\":1,\"status\":\"ACTIVE\",\"tool_info\":{\"name\":\"local_read\",\"parameters\":{\"path\":\"/etc/passwd\"}}}\n",
            "{\"event\":\"step\",\"step_index\":1,\"status\":\"DONE\",\"tool_info\":{\"name\":\"local_read\"}}\n",
        );
        let s = parse_str(stream, &work);
        assert_eq!(s.tools.len(), 1);
        let t = s.tools.get(&StepKey::Index(1)).unwrap();
        assert_eq!(t.name, "local_read");
        assert!(t.done);
        assert!(t.has_outside_path);

        // tool_watch オフなら通る
        assert_eq!(
            classify(&s, true, None, false, &[]),
            Verdict::Success {
                response: "答え".into()
            }
        );
        // tool_watch オンなら known_tools にあっても外のパスで落ちる
        let known = vec!["local_read".to_string()];
        assert!(matches!(
            classify(&s, true, None, true, &known),
            Verdict::ToolViolation(v) if v.outside_path == 1 && v.unknown == 0
        ));
    }

    #[test]
    fn error_quota_and_auth_and_429_not_quota() {
        let work = PathBuf::from("/w/ta-1");
        for msg in [
            "Quota Reached for this model",
            "Limit hit. Resets in 4h56m",
            "RESOURCE_EXHAUSTED: please wait",
            "API rate limit exceeded",
        ] {
            let line = format!(r#"{{"event":"result","status":"ERROR","error":"{msg}"}}"#);
            let s = parse_str(&line, &work);
            assert_eq!(
                classify(&s, false, None, false, &[]),
                Verdict::Quota,
                "{msg}"
            );
        }

        // 429 だけでは quota にしない
        let s429 = parse_str(
            r#"{"event":"result","status":"ERROR","error":"HTTP 429 temporary"}"#,
            &work,
        );
        assert_eq!(
            classify(&s429, false, None, false, &[]),
            Verdict::Other(OtherReason::ErrorResult)
        );

        // authentication required -> Auth
        let sauth = parse_str(
            r#"{"event":"result","status":"ERROR","error":"Authentication Required: sign in"}"#,
            &work,
        );
        assert_eq!(classify(&sauth, false, None, false, &[]), Verdict::Auth);

        // stderr 経由の分類（stderr_classify オンのときだけ渡される）
        let sgeneric = parse_str(
            r#"{"event":"result","status":"ERROR","error":"failed"}"#,
            &work,
        );
        assert_eq!(
            classify(&sgeneric, false, None, false, &[]),
            Verdict::Other(OtherReason::ErrorResult)
        );
        assert_eq!(
            classify(&sgeneric, false, Some("Resets in 4h56m"), false, &[]),
            Verdict::Quota
        );
        assert_eq!(
            classify(
                &sgeneric,
                false,
                Some("fatal: authentication required"),
                false,
                &[]
            ),
            Verdict::Auth
        );
    }

    #[test]
    fn broken_json_pretty_json_zero_and_two_results_fail_closed() {
        let work = PathBuf::from("/w/ta-1");

        // 壊れた行 + 違反の道具があっても stream エラー優先（tool.stop は書かない）
        let broken = concat!(
            "{not json\n",
            "{\"event\":\"step\",\"step_index\":1,\"tool_info\":{\"name\":\"read_url\",\"parameters\":{\"path\":\"/etc/passwd\"}}}\n",
            "{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"ok\"}\n",
        );
        let s = parse_str(broken, &work);
        assert_eq!(s.unreadable_lines, 1);
        assert_eq!(
            classify(&s, true, None, true, &[]),
            Verdict::Other(OtherReason::StreamError)
        );

        // 非オブジェクト・非文字列 event
        let bad_shape = "[]\n{\"event\":123}\n{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"ok\"}\n";
        let s = parse_str(bad_shape, &work);
        assert_eq!(s.unreadable_lines, 2);
        assert_eq!(
            classify(&s, true, None, false, &[]),
            Verdict::Other(OtherReason::StreamError)
        );

        // 整形された複数行 JSON は NDJSON でないため読めない行になる
        let pretty =
            "{\n  \"event\": \"result\",\n  \"status\": \"SUCCESS\",\n  \"response\": \"ok\"\n}\n";
        let s = parse_str(pretty, &work);
        assert!(s.unreadable_lines >= 4);
        assert_eq!(
            classify(&s, true, None, false, &[]),
            Verdict::Other(OtherReason::StreamError)
        );

        // result 0 件
        let zero = "{\"event\":\"init\"}\n{\"event\":\"text_delta\",\"delta\":\"hi\"}\n";
        let s = parse_str(zero, &work);
        assert_eq!(s.result_count, 0);
        assert_eq!(
            classify(&s, true, None, false, &[]),
            Verdict::Other(OtherReason::MissingResult)
        );

        // result 2 件
        let two = concat!(
            "{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"1\"}\n",
            "{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"2\"}\n",
        );
        let s = parse_str(two, &work);
        assert_eq!(s.result_count, 2);
        assert_eq!(
            classify(&s, true, None, false, &[]),
            Verdict::Other(OtherReason::MultipleResults)
        );
    }

    #[test]
    fn too_long_line_and_unterminated_tail_and_response_truncation() {
        let work = PathBuf::from("/w/ta-1");
        // 小さい max_line を注入して長すぎ行を確かめる（本番定数は 1 MiB のまま）
        let long_line = format!(
            "{{\"event\":\"text_delta\",\"delta\":\"{}\"}}\n{{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"ok\"}}",
            "a".repeat(200)
        );
        let s = StreamReader::read_all(
            long_line.as_bytes(),
            work.clone(),
            None,
            100,
            crate::exec::MAX_STREAM,
            None,
        );
        assert_eq!(s.too_long_lines, 1);
        assert_eq!(
            s.result_count, 1,
            "改行の後の最終行（改行なし）も 1 行として読む"
        );
        assert_eq!(
            classify(&s, true, None, false, &[]),
            Verdict::Other(OtherReason::StreamError)
        );

        // result.response は 64 KiB で UTF-8 境界に切る
        let big_resp = "あ".repeat(30_000); // 90,000 bytes
        let line = format!(r#"{{"event":"result","status":"SUCCESS","response":"{big_resp}"}}"#);
        let s = parse_str(&line, &work);
        let resp = s.result.unwrap().response.unwrap();
        assert!(resp.len() <= MAX_RESULT_RESPONSE);
        assert!(resp.len() >= MAX_RESULT_RESPONSE - 3);
    }

    #[test]
    fn tool_watch_rules_known_unknown_paths_subagent_and_web() {
        let work = PathBuf::from("/w/ta-1");
        let known = vec!["local_read".to_string(), "read_url".to_string()];

        // 許可された道具 + 作業の子の中の相対・絶対パス → OK
        let ok_stream = concat!(
            "{\"event\":\"step\",\"step_index\":1,\"status\":\"DONE\",\"tool_info\":{\"name\":\"local_read\",\"parameters\":{\"path\":\"notes/a.txt\",\"abs\":\"/w/ta-1/b.txt\"}}}\n",
            "{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"ok\"}\n",
        );
        let s = parse_str(ok_stream, &work);
        assert_eq!(
            classify(&s, true, None, true, &known),
            Verdict::Success {
                response: "ok".into()
            }
        );

        // known_tools が空ならどの道具でも違反
        assert!(matches!(
            classify(&s, true, None, true, &[]),
            Verdict::ToolViolation(v) if v.unknown == 1 && v.outside_path == 0
        ));

        // .. を含む相対パス → 違反
        let dotdot = concat!(
            "{\"event\":\"step\",\"step_index\":1,\"status\":\"DONE\",\"tool_info\":{\"name\":\"local_read\",\"parameters\":{\"path\":\"sub/../../secret\"}}}\n",
            "{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"ok\"}\n",
        );
        let s = parse_str(dotdot, &work);
        assert!(matches!(
            classify(&s, true, None, true, &known),
            Verdict::ToolViolation(v) if v.outside_path == 1
        ));

        // 同じ接頭辞の別フォルダ（/w/ta-10）も作業の子の外として違反
        let prefix_trick = concat!(
            "{\"event\":\"step\",\"step_index\":1,\"status\":\"DONE\",\"tool_info\":{\"name\":\"local_read\",\"parameters\":{\"path\":\"/w/ta-10/x\"}}}\n",
            "{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"ok\"}\n",
        );
        let s = parse_str(prefix_trick, &work);
        assert!(matches!(
            classify(&s, true, None, true, &known),
            Verdict::ToolViolation(v) if v.outside_path == 1
        ));

        // Web / ブラウザ道具は known_tools に書いてあっても常に違反
        for web_name in [
            "read_url",
            "EXECUTE_URL",
            "download_url",
            "browser",
            "open_browser",
        ] {
            let line = format!(
                "{{\"event\":\"step\",\"step_index\":1,\"status\":\"DONE\",\"tool_info\":{{\"name\":\"{web_name}\",\"parameters\":{{}}}}}}\n{{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"ok\"}}\n"
            );
            let s = parse_str(&line, &work);
            let all_known = vec![web_name.to_string()];
            assert!(
                matches!(
                    classify(&s, true, None, true, &all_known),
                    Verdict::ToolViolation(v) if v.web_or_browser == 1
                ),
                "{web_name}"
            );
        }

        // subagent_info は道具名 "subagent" になり、known_tools に無ければ違反
        let sub = concat!(
            "{\"event\":\"step\",\"step_index\":5,\"status\":\"DONE\",\"subagent_info\":{\"role\":\"helper\"}}\n",
            "{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"ok\"}\n",
        );
        let s = parse_str(sub, &work);
        assert_eq!(s.tools.get(&StepKey::Index(5)).unwrap().name, "subagent");
        assert!(matches!(
            classify(&s, true, None, true, &known),
            Verdict::ToolViolation(v) if v.unknown == 1
        ));
        let with_sub = vec!["subagent".to_string()];
        assert_eq!(
            classify(&s, true, None, true, &with_sub),
            Verdict::Success {
                response: "ok".into()
            }
        );
    }

    #[test]
    fn inspect_path_str_catches_trailing_outside_paths_after_inside_prefix() {
        // 先頭が作業ディレクトリ内のパスや file:// でも、後ろに続く外のパス・~・.. をすり抜けさせない
        let work = PathBuf::from("/w/ta-1");
        let known = vec!["local_read".to_string()];
        let bypass_cases = [
            "/w/ta-1/ok.txt /etc/passwd",
            "/w/ta-1/a;cat /etc/passwd",
            "/w/ta-1/a;/etc/passwd",
            "/w/ta-1/a|/etc/passwd",
            "/w/ta-1/a||/etc/passwd",
            "/w/ta-1/a&/etc/passwd",
            "/w/ta-1/a&&cat /etc/passwd",
            "/w/ta-1/ok.txt\n/etc/passwd",
            "file:///w/ta-1/ok.txt /etc/passwd",
            "file:///w/ta-1/ok.txt file:///etc/passwd",
            "file:///w/ta-1/ok.txt;file:///etc/passwd",
            "file:///w/ta-1/ok.txt file://relative/path",
            "/w/ta-1/ok.txt ~/secret",
            "/w/ta-1/ok.txt;~",
            "/w/ta-1/ok.txt ../secret",
            "/w/ta-1/ok.txt;sub/../../secret",
            "/w/ta-1/ok.txt;/w/ta-10/secret",
            "'/w/ta-1/ok.txt';'/etc/passwd'",
            "/w/ta-1/a;cat '/etc/passwd'",
            "/w/ta-1/ok.txt $(/etc/passwd)",
            "/w/ta-1/ok.txt `/etc/passwd`",
        ];

        for case in bypass_cases {
            let mut has_path = false;
            let mut has_outside = false;
            inspect_path_str(case, &work, None, &mut has_path, &mut has_outside);
            assert!(has_path, "has_path になるべき: {case}");
            assert!(has_outside, "外のパスとして検出されるべき: {case}");

            let val = serde_json::json!({
                "event": "step",
                "step_index": 1,
                "status": "DONE",
                "tool_info": {
                    "name": "local_read",
                    "parameters": { "cmd": case }
                }
            });
            let stream = format!(
                "{val}\n{{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"ok\"}}\n"
            );
            let s = parse_str(&stream, &work);
            assert!(
                matches!(
                    classify(&s, true, None, true, &known),
                    Verdict::ToolViolation(v) if v.outside_path == 1
                ),
                "tool_watch で違反になるべき: {case}"
            );
        }

        // work_canon 経由で先頭が作業ディレクトリ内でも、後ろの外パスを検出する
        let canon = PathBuf::from("/private/w/ta-1");
        let mut has_path = false;
        let mut has_outside = false;
        inspect_path_str(
            "/private/w/ta-1/ok.txt;cat /etc/passwd",
            &work,
            Some(&canon),
            &mut has_path,
            &mut has_outside,
        );
        assert!(has_path && has_outside);

        // 作業ディレクトリ自体に空白がある場合でも、後ろの外パスを検出する
        let spaced_work = PathBuf::from("/w/my work/ta-1");
        for case in [
            "/w/my work/ta-1/ok.txt /etc/passwd",
            "/w/my work/ta-1/a;cat /etc/passwd",
            "/w/my work/ta-1/../secret",
            "file:///w/my work/ta-1/ok.txt file:///etc/passwd",
        ] {
            let mut hp = false;
            let mut ho = false;
            inspect_path_str(case, &spaced_work, None, &mut hp, &mut ho);
            assert!(hp && ho, "空白入り work_dir でも外パスを検出するべき: {case}");
        }
    }

    #[test]
    fn inspect_path_str_allows_inside_work_only_and_ordinary_strings() {
        // 作業ディレクトリの中だけを指す文字列や通常の文は外と誤検知しない
        let work = PathBuf::from("/w/ta-1");
        let known = vec!["local_read".to_string()];
        let inside_cases = [
            "/w/ta-1",
            "/w/ta-1/ok.txt",
            "file:///w/ta-1/ok.txt",
            "/w/ta-1/a.txt /w/ta-1/b.txt",
            "file:///w/ta-1/a.txt file:///w/ta-1/b.txt",
            "/w/ta-1/a.txt;cat /w/ta-1/b.txt",
            "/w/ta-1/a.txt | grep ok && cat /w/ta-1/b.txt",
            "/w/ta-1/my file.txt",
            "/w/ta-1/(draft)/a..b.txt",
            "'/w/ta-1/a.txt' \"/w/ta-1/b.txt\"",
            "notes/a.txt ./notes/b.txt",
            "<div>hello</div>",
            "<work_dir>/ok.txt",
            "https://example.com/a?x=1&y=2",
        ];

        for case in inside_cases {
            let mut has_path = false;
            let mut has_outside = false;
            inspect_path_str(case, &work, None, &mut has_path, &mut has_outside);
            assert!(!has_outside, "外と誤検知してはいけない: {case}");

            let val = serde_json::json!({
                "event": "step",
                "step_index": 1,
                "status": "DONE",
                "tool_info": {
                    "name": "local_read",
                    "parameters": { "cmd": case }
                }
            });
            let stream = format!(
                "{val}\n{{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"ok\"}}\n"
            );
            let s = parse_str(&stream, &work);
            assert_eq!(
                classify(&s, true, None, true, &known),
                Verdict::Success {
                    response: "ok".into()
                },
                "作業ディレクトリ内のみなので通るべき: {case}"
            );
        }

        // work_canon 経由で中だけなら通る
        let canon = PathBuf::from("/private/w/ta-1");
        let mut hp = false;
        let mut ho = false;
        inspect_path_str(
            "/private/w/ta-1/a.txt /w/ta-1/b.txt",
            &work,
            Some(&canon),
            &mut hp,
            &mut ho,
        );
        assert!(hp && !ho);

        // 作業ディレクトリ自体に空白があっても中だけなら誤検知しない
        let spaced_work = PathBuf::from("/w/my work/ta-1");
        for case in [
            "/w/my work/ta-1",
            "/w/my work/ta-1/ok.txt",
            "file:///w/my work/ta-1/ok.txt",
            "/w/my work/ta-1/a.txt;/w/my work/ta-1/b.txt",
            "cat '/w/my work/ta-1/ok.txt'",
        ] {
            let mut hp = false;
            let mut ho = false;
            inspect_path_str(case, &spaced_work, None, &mut hp, &mut ho);
            assert!(hp, "has_path になるべき: {case}");
            assert!(!ho, "空白入り work_dir の中だけなら通るべき: {case}");
        }
    }

    #[test]
    fn parse_resets_in_valid_and_invalid_cases() {
        assert_eq!(parse_resets_in("Resets in 3h38m47s"), Some(13_127));
        assert_eq!(parse_resets_in("Resets in 4h56m"), Some(17_760));
        assert_eq!(parse_resets_in("Resets in 47s"), Some(47));
        assert_eq!(parse_resets_in("Resets in 2h"), Some(7_200));
        assert_eq!(parse_resets_in("Resets in 2h5s"), Some(7_205));
        assert_eq!(
            parse_resets_in("Quota reached. Resets in 1h2m. Please try later."),
            Some(3_720)
        );
        assert_eq!(parse_resets_in("resets in 4h56m)"), Some(17_760));
        assert_eq!(parse_resets_in("Resets in 0s"), Some(0));
        assert_eq!(
            parse_resets_in("Resets in 9999h9999m9999s"),
            Some(9999 * 3600 + 9999 * 60 + 9999)
        );

        for bad in [
            "",
            "Resets in",
            "Resets in ",
            "Resets in soon",
            "Resets in 5x",
            "Resets in 3m2h",
            "Resets in 3h2h",
            "Resets in 5ms",
            "Resets in 5",
            "Resets in -5s",
            "Resets in 10000s",
            "Resets in 10000h",
            "Resets in 99999999999999999999999s",
            "Resets in2h",
            "PreResets in 2h",
        ] {
            assert_eq!(parse_resets_in(bad), None, "{bad}");
        }
    }

    #[test]
    fn classify_with_custom_quota_patterns_overrides_defaults() {
        let work = PathBuf::from("/w/ta-1");
        let custom = vec!["SYNTH_LIMIT_HIT".to_string()];

        let s_custom = parse_str(
            r#"{"event":"result","status":"ERROR","error":"prefix synth_limit_hit suffix"}"#,
            &work,
        );
        assert_eq!(
            classify_with_quota_patterns(&s_custom, false, None, false, &[], Some(&custom)),
            Verdict::Quota
        );
        assert_eq!(
            classify(&s_custom, false, None, false, &[]),
            Verdict::Other(OtherReason::ErrorResult)
        );

        let s_default = parse_str(
            r#"{"event":"result","status":"ERROR","error":"quota reached"}"#,
            &work,
        );
        assert_eq!(
            classify_with_quota_patterns(&s_default, false, None, false, &[], Some(&custom)),
            Verdict::Other(OtherReason::ErrorResult)
        );
        assert_eq!(
            classify_with_quota_patterns(&s_default, false, None, false, &[], None),
            Verdict::Quota
        );
    }
}
