//! r158: task-runner の設定（JSON）。`_` で始まる鍵は説明として読まない。知らない鍵はエラー。
use serde_json::Value;
use std::path::{Path, PathBuf};

/// `timeout_s` の上限（秒。0 は上限なし）
pub const TIMEOUT_S_MAX: u64 = 3600;
pub const MAX_PER_HOUR_MAX: u64 = 60;
pub const POLL_S_MAX: u64 = 60;
pub const QUOTA_PATTERNS_MAX: usize = 16;
pub const QUOTA_PATTERN_MAX_CHARS: usize = 200;
pub const QUOTA_BACKOFF_MAX_LEN: usize = 8;
pub const QUOTA_BACKOFF_MIN: u64 = 1;
pub const QUOTA_BACKOFF_MAX: u64 = 1440;
pub const GUARD_QUIET_MAX: usize = 4;
pub const GUARD_MARGIN_MAX: u64 = 120;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// 既定 false。false なら札を拾わない（起動しても 1 行出して 0 で終わる）
    pub enabled: bool,
    /// 本体（`--task-queue`）が札を置く場所
    pub queue_dir: PathBuf,
    /// 結果を置く inbox（本体の `--inbox` と同じ場所。r18 の形）
    pub inbox_dir: PathBuf,
    /// 作業の場所の親。札ごとに空の子（0700）を作り、CLI にはその子だけを渡す。終わったら消す
    pub work_dir: PathBuf,
    /// 記録（0600、追記）。無ければ標準エラー
    pub log_file: Option<PathBuf>,
    /// 結果の報告を置く場所（既定 None = 置かない）。discord-bridge が拾って Discord に書き、消す。
    /// inbox の一言と違い、うまくいったときは答えの全文（伏せ字をかけて `REPORT_CHARS` 字まで）
    pub report_dir: Option<PathBuf>,
    /// 調べものの結果をノート（Markdown）にして置く場所（既定 None = 置かない）。相棒の Obsidian の保管庫の中の
    /// `調べもの/` などを指す。うまくいった作業だけ、件名・頼んだこと・答えの全文（伏せ字をかける）を 1 件 1 ファイルで
    pub notes_dir: Option<PathBuf>,
    pub claude_bin: PathBuf,
    pub agy_bin: PathBuf,
    /// 1 件の時間の上限（秒）。既定 0 = 上限なし（CLI が終わるか、声や打った文で止める（`{id}.cancel`）まで待つ。
    /// 作業によってかかる時間が違うため）。1 以上なら agy には `--print-timeout` でも渡し、こちらでも止める（SIGTERM → SIGKILL）
    pub timeout_s: u64,
    /// 直近 1 時間に始めてよい件数
    pub max_per_hour: u64,
    /// 置き場を見る間隔（秒）
    pub poll_s: u64,
    /// 時間切れ・止める札で SIGTERM を送ってから SIGKILL までの待ち（秒）
    pub kill_grace_s: u64,
    /// agy に渡す `--mode` の値（既定 None。`"auto"` は実行時に未設定と同じ扱い）
    pub agy_mode: Option<String>,
    /// agy の出力を `--output-format stream-json` で読み分ける（既定 false）
    pub agy_stream_result: bool,
    /// agy の stderr の先頭 4 KiB を分類のためだけに読む（既定 false）
    pub agy_stderr_classify: bool,
    /// agy の `useG1Credits` が `false` であることを確かめる（既定 false）
    pub credits_check: bool,
    /// サンドボックスの肯定の印（毎回と起動時の確かめ、B15.3 の 1・2）を行う（既定 false）
    pub sandbox_check: bool,
    /// agy に `--mode` を必ず付ける（既定 false）
    pub mode_required: bool,
    /// agy の権限・`toolPermission`・`agentMode` を確かめる（既定 false）
    pub permissions_check: bool,
    /// 実行後の stream-json の道具の行を見張る（既定 false）
    pub tool_watch: bool,
    /// `permissions.allow` にあってよい規則の一覧（既定空）
    pub allowed_rules: Vec<String>,
    /// `--mode` を使わないときに `agentMode` にあってよい値の一覧（既定空）
    pub allowed_agent_modes: Vec<String>,
    /// 道具の見張りで許す道具の名前の一覧（既定空。空の間は道具の呼び出しがあれば全部違反）
    pub known_tools: Vec<String>,
    /// 起動時の確かめでコマンドを動かす道具の名前（既定 None。None の間は確かめを始めない）
    pub probe_tool: Option<String>,
    /// 起動時の確かめで道具の `parameters` からコマンドを取り出す鍵の名前（既定 None）
    pub probe_command_key: Option<String>,
    /// 起動時の確かめで道具の `parameters` にあってよい追加の一番上の鍵の名前（既定空）
    pub probe_extra_keys: Vec<String>,
    /// サンドボックス拒否の標準エラーに当たる文の型（既定空。空の間は確かめは通らない）
    pub deny_signatures: Vec<String>,
    /// soft-deny の記録分類用の型（既定空。通るかどうかの判定には使わない）
    pub softdeny_signatures: Vec<String>,
    /// 状態ファイル（`credits.stop`・`tool.stop`・`sandbox-ok` など）を置く場所（0700）
    pub state_dir: PathBuf,
    /// 既定 false。true なら CLI に渡す前に頼みの文へ伏せ字を掛ける（`redact.enabled`）
    pub redact_enabled: bool,
    /// 枠待ち（B7 ステップ 2〜4。既定 false）
    pub quota_enabled: bool,
    /// 枠切れを検出する文字列の一覧（既定は PR-3 の 4 件。`429` は含めない）
    pub quota_patterns: Vec<String>,
    /// 再開時刻が読めないときの段階待ち（分、既定 `[30, 60, 120, 300]`）
    pub quota_backoff_min: Vec<u64>,
    /// 時間の見張りとモデル作業の印（B8。既定 false）
    pub guard_enabled: bool,
    /// 静かな時間帯（JST、`HH:MM-HH:MM`、1〜4 件、既定 `["01:00-06:00"]`）
    pub guard_quiet: Vec<String>,
    /// 静かな時間帯の開始前に新しく始めない余裕（分、0〜120、既定 15）
    pub guard_margin_min: u64,
    /// モデル作業の印のファイル（絶対パス、既定 `/Users/example/desk-companion/run/model-work.busy`）
    pub guard_model_work_marker: PathBuf,
}

impl Config {
    /// 安全の確かめ（設定ファイル・サンドボックス・mode・権限）のどれかがオンか（すべてオフなら既定どおり）
    pub fn safety_on(&self) -> bool {
        self.credits_check || self.sandbox_check || self.mode_required || self.permissions_check
    }

    /// 保留（`.held` / `.hold`）が起きうる機能が 1 つでもオンか
    pub fn holds_enabled(&self) -> bool {
        self.safety_on()
            || self.sandbox_check
            || self.tool_watch
            || self.quota_enabled
            || self.guard_enabled
    }

    /// B18: `state_dir` でロックと 1 時間の履歴を共有するか（`guard.enabled || quota.enabled`）
    pub fn state_shared(&self) -> bool {
        self.guard_enabled || self.quota_enabled
    }

    /// 新しい鍵の組み合わせの誤り（B11。鍵の名前だけを返す。値は含めない）
    pub fn combo_errors(&self) -> Vec<&'static str> {
        let mut errs = Vec::new();
        if self.sandbox_check && !self.agy_stream_result {
            errs.push("safety.sandbox_check+agy.stream_result");
        }
        if self.tool_watch && !self.agy_stream_result {
            errs.push("safety.tool_watch+agy.stream_result");
        }
        if self.quota_enabled && !self.agy_stream_result {
            errs.push("quota.enabled+agy.stream_result");
        }
        if self.quota_enabled && !self.agy_stderr_classify {
            errs.push("quota.enabled+agy.stderr_classify");
        }
        errs
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            queue_dir: "/Users/example/desk-companion/task-queue".into(),
            inbox_dir: "/Users/example/desk-companion/inbox".into(),
            work_dir: "/Users/example/desk-companion/task-work".into(),
            log_file: Some("/Users/example/desk-companion/logs/task-runner.log".into()),
            report_dir: None,
            notes_dir: None,
            claude_bin: "/Users/example/.local/bin/claude".into(),
            agy_bin: "/Users/example/.local/bin/agy".into(),
            timeout_s: 0,
            max_per_hour: 3,
            poll_s: 3,
            kill_grace_s: 5,
            agy_mode: None,
            agy_stream_result: false,
            agy_stderr_classify: false,
            credits_check: false,
            sandbox_check: false,
            mode_required: false,
            permissions_check: false,
            tool_watch: false,
            allowed_rules: Vec::new(),
            allowed_agent_modes: Vec::new(),
            known_tools: Vec::new(),
            probe_tool: None,
            probe_command_key: None,
            probe_extra_keys: Vec::new(),
            deny_signatures: Vec::new(),
            softdeny_signatures: Vec::new(),
            state_dir: "/Users/example/desk-companion/task-state".into(),
            redact_enabled: false,
            quota_enabled: false,
            quota_patterns: crate::result::QUOTA_PATTERNS
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            quota_backoff_min: vec![30, 60, 120, 300],
            guard_enabled: false,
            guard_quiet: vec!["01:00-06:00".to_string()],
            guard_margin_min: 15,
            guard_model_work_marker: "/Users/example/desk-companion/run/model-work.busy".into(),
        }
    }
}

const KEYS: &[&str] = &[
    "enabled",
    "queue_dir",
    "inbox_dir",
    "work_dir",
    "log_file",
    "report_dir",
    "notes_dir",
    "claude_bin",
    "agy_bin",
    "timeout_s",
    "max_per_hour",
    "poll_s",
    "kill_grace_s",
    "agy",
    "safety",
    "state_dir",
    "redact",
    "quota",
    "guard",
];
const AGY_KEYS: &[&str] = &["mode", "stream_result", "stderr_classify"];
const QUOTA_KEYS: &[&str] = &["enabled", "patterns", "backoff_min"];
const GUARD_KEYS: &[&str] = &["enabled", "quiet", "margin_min", "model_work_marker"];
const SAFETY_KEYS: &[&str] = &[
    "credits_check",
    "sandbox_check",
    "mode_required",
    "permissions_check",
    "tool_watch",
    "allowed_rules",
    "allowed_agent_modes",
    "known_tools",
    "probe_tool",
    "probe_command_key",
    "probe_extra_keys",
    "deny_signatures",
    "softdeny_signatures",
];

fn opt_string_key(
    o: &serde_json::Map<String, Value>,
    full: &str,
    k: &str,
) -> Result<Option<String>, String> {
    match o.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.clone())),
        Some(_) => Err(format!("{full} は空でない文字列か null")),
    }
}

fn bool_key(o: &serde_json::Map<String, Value>, full: &str, k: &str) -> Result<bool, String> {
    match o.get(k) {
        None => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("{full} は true / false")),
    }
}

fn string_list(
    o: &serde_json::Map<String, Value>,
    full: &str,
    k: &str,
) -> Result<Vec<String>, String> {
    match o.get(k) {
        None => Ok(Vec::new()),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                x.as_str()
                    .map(String::from)
                    .ok_or_else(|| format!("{full} は文字列の配列"))
            })
            .collect(),
        Some(_) => Err(format!("{full} は文字列の配列")),
    }
}

fn path(v: &Value, k: &str) -> Result<Option<PathBuf>, String> {
    match v.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(PathBuf::from(s))),
        Some(_) => Err(format!("{k} は空でない文字列")),
    }
}

fn int(v: &Value, k: &str, d: u64, lo: u64, hi: u64) -> Result<u64, String> {
    match v.get(k) {
        None => Ok(d),
        Some(x) => x
            .as_u64()
            .filter(|n| (lo..=hi).contains(n))
            .ok_or(format!("{k} は {lo}〜{hi} の整数")),
    }
}

/// `a` が `b` と同じか、`b` の上の階層か（字の並びで見る。どちらも絶対パス）
fn covers(a: &Path, b: &Path) -> bool {
    b.starts_with(a)
}

pub fn parse(src: &str) -> Result<Config, String> {
    let v: Value = serde_json::from_str(src).map_err(|e| format!("JSON を読めない: {e}"))?;
    let o = v.as_object().ok_or("設定は {...} の形")?;
    for k in o.keys() {
        if !k.starts_with('_') && !KEYS.contains(&k.as_str()) {
            return Err(format!("知らない鍵: {k}"));
        }
    }
    let d = Config::default();
    let enabled = match v.get("enabled") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("enabled は true / false".into()),
    };
    let log_file = match v.get("log_file") {
        Some(Value::Null) => None,
        _ => path(&v, "log_file")?.or(d.log_file),
    };
    let (agy_mode, agy_stream_result, agy_stderr_classify) = match v.get("agy") {
        None => (None, false, false),
        Some(Value::Object(ao)) => {
            for k in ao.keys() {
                if !k.starts_with('_') && !AGY_KEYS.contains(&k.as_str()) {
                    return Err(format!("agy に知らない鍵: {k}"));
                }
            }
            let mode = match ao.get("mode") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
                Some(_) => return Err("agy.mode は空でない文字列か null".into()),
            };
            let stream_result = bool_key(ao, "agy.stream_result", "stream_result")?;
            let stderr_classify = bool_key(ao, "agy.stderr_classify", "stderr_classify")?;
            (mode, stream_result, stderr_classify)
        }
        Some(_) => return Err("agy は {...} の形".into()),
    };
    struct SafetyParsed {
        credits_check: bool,
        sandbox_check: bool,
        mode_required: bool,
        permissions_check: bool,
        tool_watch: bool,
        allowed_rules: Vec<String>,
        allowed_agent_modes: Vec<String>,
        known_tools: Vec<String>,
        probe_tool: Option<String>,
        probe_command_key: Option<String>,
        probe_extra_keys: Vec<String>,
        deny_signatures: Vec<String>,
        softdeny_signatures: Vec<String>,
    }
    let safety = match v.get("safety") {
        None => SafetyParsed {
            credits_check: false,
            sandbox_check: false,
            mode_required: false,
            permissions_check: false,
            tool_watch: false,
            allowed_rules: Vec::new(),
            allowed_agent_modes: Vec::new(),
            known_tools: Vec::new(),
            probe_tool: None,
            probe_command_key: None,
            probe_extra_keys: Vec::new(),
            deny_signatures: Vec::new(),
            softdeny_signatures: Vec::new(),
        },
        Some(Value::Object(so)) => {
            for k in so.keys() {
                if !k.starts_with('_') && !SAFETY_KEYS.contains(&k.as_str()) {
                    return Err(format!("safety に知らない鍵: {k}"));
                }
            }
            SafetyParsed {
                credits_check: bool_key(so, "safety.credits_check", "credits_check")?,
                sandbox_check: bool_key(so, "safety.sandbox_check", "sandbox_check")?,
                mode_required: bool_key(so, "safety.mode_required", "mode_required")?,
                permissions_check: bool_key(so, "safety.permissions_check", "permissions_check")?,
                tool_watch: bool_key(so, "safety.tool_watch", "tool_watch")?,
                allowed_rules: string_list(so, "safety.allowed_rules", "allowed_rules")?,
                allowed_agent_modes: string_list(
                    so,
                    "safety.allowed_agent_modes",
                    "allowed_agent_modes",
                )?,
                known_tools: string_list(so, "safety.known_tools", "known_tools")?,
                probe_tool: opt_string_key(so, "safety.probe_tool", "probe_tool")?,
                probe_command_key: opt_string_key(
                    so,
                    "safety.probe_command_key",
                    "probe_command_key",
                )?,
                probe_extra_keys: string_list(so, "safety.probe_extra_keys", "probe_extra_keys")?,
                deny_signatures: string_list(so, "safety.deny_signatures", "deny_signatures")?,
                softdeny_signatures: string_list(
                    so,
                    "safety.softdeny_signatures",
                    "softdeny_signatures",
                )?,
            }
        }
        Some(_) => return Err("safety は {...} の形".into()),
    };
    let redact_enabled = match v.get("redact") {
        None => false,
        Some(Value::Object(ro)) => {
            for k in ro.keys() {
                if !k.starts_with('_') && k != "enabled" {
                    return Err(format!("redact の知らない鍵: {k}"));
                }
            }
            match ro.get("enabled") {
                None => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => return Err("redact.enabled は true / false".into()),
            }
        }
        Some(_) => return Err("redact は {...} の形".into()),
    };
    let (quota_enabled, quota_patterns, quota_backoff_min) = match v.get("quota") {
        None => (false, d.quota_patterns, d.quota_backoff_min),
        Some(Value::Object(qo)) => {
            for k in qo.keys() {
                if !k.starts_with('_') && !QUOTA_KEYS.contains(&k.as_str()) {
                    return Err(format!("quota に知らない鍵: {k}"));
                }
            }
            let q_enabled = bool_key(qo, "quota.enabled", "enabled")?;
            let patterns = match qo.get("patterns") {
                None => d.quota_patterns,
                Some(Value::Array(a)) => {
                    if a.is_empty() || a.len() > QUOTA_PATTERNS_MAX {
                        return Err(format!(
                            "quota.patterns は 1〜{QUOTA_PATTERNS_MAX} 件の文字列の配列"
                        ));
                    }
                    let mut out = Vec::with_capacity(a.len());
                    for x in a {
                        let Some(s) = x.as_str() else {
                            return Err("quota.patterns は空でない文字列の配列".into());
                        };
                        if s.trim().is_empty() || s.chars().count() > QUOTA_PATTERN_MAX_CHARS {
                            return Err(format!(
                                "quota.patterns の各項目は 1〜{QUOTA_PATTERN_MAX_CHARS} 字の空でない文字列"
                            ));
                        }
                        out.push(s.to_string());
                    }
                    out
                }
                Some(_) => return Err("quota.patterns は文字列の配列".into()),
            };
            let backoff_min = match qo.get("backoff_min") {
                None => d.quota_backoff_min,
                Some(Value::Array(a)) => {
                    if a.is_empty() || a.len() > QUOTA_BACKOFF_MAX_LEN {
                        return Err(format!(
                            "quota.backoff_min は 1〜{QUOTA_BACKOFF_MAX_LEN} 件の整数の配列"
                        ));
                    }
                    let mut out = Vec::with_capacity(a.len());
                    for x in a {
                        let Some(n) = x
                            .as_u64()
                            .filter(|n| (QUOTA_BACKOFF_MIN..=QUOTA_BACKOFF_MAX).contains(n))
                        else {
                            return Err(format!(
                                "quota.backoff_min の各項目は {QUOTA_BACKOFF_MIN}〜{QUOTA_BACKOFF_MAX} の整数"
                            ));
                        };
                        out.push(n);
                    }
                    out
                }
                Some(_) => return Err("quota.backoff_min は整数の配列".into()),
            };
            (q_enabled, patterns, backoff_min)
        }
        Some(_) => return Err("quota は {...} の形".into()),
    };
    let (guard_enabled, guard_quiet, guard_margin_min, guard_model_work_marker) = match v
        .get("guard")
    {
        None => (
            false,
            d.guard_quiet,
            d.guard_margin_min,
            d.guard_model_work_marker,
        ),
        Some(Value::Object(go)) => {
            for k in go.keys() {
                if !k.starts_with('_') && !GUARD_KEYS.contains(&k.as_str()) {
                    return Err(format!("guard に知らない鍵: {k}"));
                }
            }
            let g_enabled = bool_key(go, "guard.enabled", "enabled")?;
            let quiet = match go.get("quiet") {
                None => d.guard_quiet,
                Some(Value::Array(a)) => {
                    if a.is_empty() || a.len() > GUARD_QUIET_MAX {
                        return Err(format!(
                            "guard.quiet は 1〜{GUARD_QUIET_MAX} 件の HH:MM-HH:MM 文字列の配列"
                        ));
                    }
                    let mut out = Vec::with_capacity(a.len());
                    for x in a {
                        let Some(s) = x.as_str() else {
                            return Err("guard.quiet は HH:MM-HH:MM 文字列の配列".into());
                        };
                        if crate::guard_time::parse_window(s).is_none() {
                            return Err(
                                "guard.quiet の各項目は同日の HH:MM-HH:MM（開始 < 終了）".into()
                            );
                        }
                        out.push(s.to_string());
                    }
                    out
                }
                Some(_) => return Err("guard.quiet は文字列の配列".into()),
            };
            let margin_min = match go.get("margin_min") {
                None => d.guard_margin_min,
                Some(x) => x
                    .as_u64()
                    .filter(|n| *n <= GUARD_MARGIN_MAX)
                    .ok_or_else(|| format!("guard.margin_min は 0〜{GUARD_MARGIN_MAX} の整数"))?,
            };
            let marker = match go.get("model_work_marker") {
                None => d.guard_model_work_marker,
                Some(Value::String(s)) if !s.trim().is_empty() => {
                    let p = PathBuf::from(s);
                    if !p.is_absolute() {
                        return Err("guard.model_work_marker は絶対パス".into());
                    }
                    if p.components()
                        .any(|x| matches!(x, std::path::Component::ParentDir))
                    {
                        return Err("guard.model_work_marker に .. は使えない".into());
                    }
                    p
                }
                Some(_) => return Err("guard.model_work_marker は空でない絶対パス文字列".into()),
            };
            (g_enabled, quiet, margin_min, marker)
        }
        Some(_) => return Err("guard は {...} の形".into()),
    };
    let c = Config {
        enabled,
        queue_dir: path(&v, "queue_dir")?.unwrap_or(d.queue_dir),
        inbox_dir: path(&v, "inbox_dir")?.unwrap_or(d.inbox_dir),
        work_dir: path(&v, "work_dir")?.unwrap_or(d.work_dir),
        log_file,
        report_dir: path(&v, "report_dir")?,
        notes_dir: path(&v, "notes_dir")?,
        claude_bin: path(&v, "claude_bin")?.unwrap_or(d.claude_bin),
        agy_bin: path(&v, "agy_bin")?.unwrap_or(d.agy_bin),
        timeout_s: int(&v, "timeout_s", d.timeout_s, 0, TIMEOUT_S_MAX)?,
        max_per_hour: int(&v, "max_per_hour", d.max_per_hour, 1, MAX_PER_HOUR_MAX)?,
        poll_s: int(&v, "poll_s", d.poll_s, 1, POLL_S_MAX)?,
        kill_grace_s: int(&v, "kill_grace_s", d.kill_grace_s, 1, 60)?,
        agy_mode,
        agy_stream_result,
        agy_stderr_classify,
        credits_check: safety.credits_check,
        sandbox_check: safety.sandbox_check,
        mode_required: safety.mode_required,
        permissions_check: safety.permissions_check,
        tool_watch: safety.tool_watch,
        allowed_rules: safety.allowed_rules,
        allowed_agent_modes: safety.allowed_agent_modes,
        known_tools: safety.known_tools,
        probe_tool: safety.probe_tool,
        probe_command_key: safety.probe_command_key,
        probe_extra_keys: safety.probe_extra_keys,
        deny_signatures: safety.deny_signatures,
        softdeny_signatures: safety.softdeny_signatures,
        state_dir: path(&v, "state_dir")?.unwrap_or(d.state_dir),
        redact_enabled,
        quota_enabled,
        quota_patterns,
        quota_backoff_min,
        guard_enabled,
        guard_quiet,
        guard_margin_min,
        guard_model_work_marker,
    };
    check_paths(
        &c,
        std::env::var_os("HOME").map(PathBuf::from).as_deref(),
        std::env::var_os("TMPDIR").map(PathBuf::from).as_deref(),
    )?;
    Ok(c)
}

/// 場所の決まり: どれも絶対パス。作業の場所の親（`work_dir`）は `/`・ホーム・ホームの上ではいけない。
/// 置き場・inbox・記録を含んではいけない（作業の子から見えないように）。
/// 安全の確かめのどれかがオンのときは、`state_dir` の決まりも確かめる
pub fn check_paths(c: &Config, home: Option<&Path>, tmpdir: Option<&Path>) -> Result<(), String> {
    let mut all = vec![
        ("queue_dir", &c.queue_dir),
        ("inbox_dir", &c.inbox_dir),
        ("work_dir", &c.work_dir),
        ("claude_bin", &c.claude_bin),
        ("agy_bin", &c.agy_bin),
    ];
    if let Some(l) = &c.log_file {
        all.push(("log_file", l));
    }
    if let Some(r) = &c.report_dir {
        all.push(("report_dir", r));
    }
    if let Some(n) = &c.notes_dir {
        all.push(("notes_dir", n));
    }
    for (k, p) in &all {
        if !p.is_absolute() {
            return Err(format!("{k} は絶対パス"));
        }
        if p.components()
            .any(|x| matches!(x, std::path::Component::ParentDir))
        {
            return Err(format!("{k} に .. は使えない"));
        }
    }
    let w = &c.work_dir;
    if w.parent().is_none() {
        return Err("work_dir に / は使えない".into());
    }
    if let Some(h) = home {
        if covers(w, h) {
            return Err("work_dir にホームやその上は使えない".into());
        }
    }
    for (k, p) in &all[..2] {
        if covers(w, p) || covers(p, w) {
            return Err(format!("work_dir と {k} は分ける（含み合ってはいけない）"));
        }
    }
    if let Some(l) = &c.log_file {
        if covers(w, l) {
            return Err("work_dir の中に log_file は置けない".into());
        }
    }
    if let Some(r) = &c.report_dir {
        if covers(w, r) || covers(r, w) {
            return Err("work_dir と report_dir は分ける（含み合ってはいけない）".into());
        }
    }
    if let Some(n) = &c.notes_dir {
        if covers(w, n) || covers(n, w) {
            return Err("work_dir と notes_dir は分ける（含み合ってはいけない）".into());
        }
    }
    if c.safety_on() || c.tool_watch || c.quota_enabled || c.guard_enabled {
        let s = &c.state_dir;
        if !s.is_absolute() {
            return Err("state_dir は絶対パス".into());
        }
        if s.components()
            .any(|x| matches!(x, std::path::Component::ParentDir))
        {
            return Err("state_dir に .. は使えない".into());
        }
        for (k, p) in [
            ("work_dir", &c.work_dir),
            ("queue_dir", &c.queue_dir),
            ("inbox_dir", &c.inbox_dir),
        ] {
            if covers(s, p) || covers(p, s) {
                return Err(format!("state_dir と {k} は分ける（含み合ってはいけない）"));
            }
        }
        let mut temps: Vec<&Path> = vec![
            Path::new("/tmp"),
            Path::new("/private/tmp"),
            Path::new("/var/folders"),
            Path::new("/private/var/folders"),
        ];
        if let Some(t) = tmpdir {
            if t.is_absolute() && t.parent().is_some() {
                temps.push(t);
            }
        }
        for t in temps {
            if covers(t, s) {
                return Err("state_dir は一時フォルダの下に置けない".into());
            }
        }
        if c.sandbox_check {
            let probe = s.join("probe");
            for (k, p) in [
                ("work_dir", &c.work_dir),
                ("queue_dir", &c.queue_dir),
                ("inbox_dir", &c.inbox_dir),
            ] {
                if covers(&probe, p) || covers(p, &probe) {
                    return Err(format!(
                        "state_dir/probe と {k} は分ける（含み合ってはいけない）"
                    ));
                }
            }
            if let Some(l) = &c.log_file {
                if covers(&probe, l) {
                    return Err("state_dir/probe の中に log_file は置けない".into());
                }
            }
        }
    }
    if c.guard_enabled {
        let m = &c.guard_model_work_marker;
        if !m.is_absolute() {
            return Err("guard.model_work_marker は絶対パス".into());
        }
        if m.components()
            .any(|x| matches!(x, std::path::Component::ParentDir))
        {
            return Err("guard.model_work_marker に .. は使えない".into());
        }
        for (k, p) in [
            ("work_dir", &c.work_dir),
            ("queue_dir", &c.queue_dir),
            ("inbox_dir", &c.inbox_dir),
            ("state_dir", &c.state_dir),
        ] {
            if covers(m, p) || covers(p, m) {
                return Err(format!(
                    "guard.model_work_marker と {k} は分ける（含み合ってはいけない）"
                ));
            }
        }
    }
    Ok(())
}

/// `--check-config` の行（場所と数だけ）
pub fn describe(c: &Config) -> Vec<String> {
    let mut lines = vec![
        format!(
            "task-runner（r158）: {}",
            if c.enabled {
                "オン"
            } else {
                "オフ（既定。札を拾わない）"
            }
        ),
        format!("札の置き場: {}", c.queue_dir.display()),
        format!("結果の inbox: {}", c.inbox_dir.display()),
        format!(
            "作業の場所の親: {}（札ごとに空の子を作って消す）",
            c.work_dir.display()
        ),
        format!(
            "記録: {}",
            c.log_file
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "標準エラー".into())
        ),
        format!("claude: {}", c.claude_bin.display()),
        format!("agy: {}（いつも --sandbox）", c.agy_bin.display()),
        format!(
            "1 件 {}・1 時間 {} 件まで・同時に 1 件・{} 秒ごとに見る（声や打った文で止められる）",
            if c.timeout_s == 0 {
                "時間の上限なし（既定）".to_string()
            } else {
                format!("{} 秒まで", c.timeout_s)
            },
            c.max_per_hour,
            c.poll_s
        ),
    ];
    if c.safety_on() || c.tool_watch {
        let mut on = Vec::new();
        if c.credits_check {
            on.push("credits_check");
        }
        if c.sandbox_check {
            on.push("sandbox_check");
        }
        if c.mode_required {
            on.push("mode_required");
        }
        if c.permissions_check {
            on.push("permissions_check");
        }
        if c.tool_watch {
            on.push("tool_watch");
        }
        let mode_state = match c.agy_mode.as_deref() {
            Some(m) if !m.eq_ignore_ascii_case("auto") => "設定あり",
            _ => "未設定",
        };
        lines.push(format!(
            "安全の確かめ: {}（agy.mode: {mode_state}）",
            on.join(" ")
        ));
    }
    if c.agy_stream_result || c.agy_stderr_classify {
        let mut on = Vec::new();
        if c.agy_stream_result {
            on.push("stream_result");
        }
        if c.agy_stderr_classify {
            on.push("stderr_classify");
        }
        lines.push(format!("agy の読み方: {}", on.join(" ")));
    }
    if let Some(r) = &c.report_dir {
        lines.push(format!(
            "結果の報告: {}（discord-bridge が拾って書く。全文に伏せ字をかける）",
            r.display()
        ));
    }
    if let Some(n) = &c.notes_dir {
        lines.push(format!(
            "調べもののノート: {}（うまくいった作業だけ。全文に伏せ字をかける）",
            n.display()
        ));
    }
    if c.redact_enabled {
        lines.push("伏せ字: オン".into());
    }
    if c.quota_enabled {
        lines.push(format!(
            "枠待ち: オン（patterns {} 件、backoff {} 段）",
            c.quota_patterns.len(),
            c.quota_backoff_min.len()
        ));
    }
    if c.guard_enabled {
        lines.push(format!(
            "時間の見張り: オン（quiet {} 件、margin {} 分、model_work_marker あり）",
            c.guard_quiet.len(),
            c.guard_margin_min
        ));
    }
    let combo = c.combo_errors();
    if !combo.is_empty() {
        lines.push(format!("組み合わせの誤り: {}", combo.join(" ")));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_file_is_off_and_parses() {
        let c = parse(include_str!("../task-runner.example.json")).unwrap();
        assert!(!c.enabled);
        assert_eq!(c.timeout_s, 0, "例も時間の上限なし");
        assert_eq!(c.max_per_hour, 3);
        assert_eq!(
            c.claude_bin,
            PathBuf::from("/Users/example/.local/bin/claude")
        );
        assert_eq!(c.agy_bin, PathBuf::from("/Users/example/.local/bin/agy"));
        assert!(!c.safety_on());
    }

    #[test]
    fn defaults_and_errors() {
        let c = parse("{}").unwrap();
        assert_eq!(c, Config::default());
        assert!(!c.enabled);
        assert!(parse(r#"{"enabled": "yes"}"#).is_err());
        assert!(parse(r#"{"surprise": 1}"#).is_err());
        assert!(parse(r#"{"_comment": "ok"}"#).is_ok());
        assert_eq!(c.timeout_s, 0, "既定は時間の上限なし");
        assert_eq!(parse(r#"{"timeout_s": 0}"#).unwrap().timeout_s, 0);
        assert_eq!(parse(r#"{"timeout_s": 900}"#).unwrap().timeout_s, 900);
        assert!(parse(r#"{"timeout_s": 3601}"#).is_err());
        assert!(parse(r#"{"timeout_s": -1}"#).is_err());
        assert!(parse(r#"{"max_per_hour": 0}"#).is_err());
        assert!(parse(r#"{"queue_dir": "relative/q"}"#).is_err());
        assert!(parse(r#"{"work_dir": "/"}"#).is_err());
        assert!(parse(r#"{"work_dir": "/Users/example/desk-companion/task-queue"}"#).is_err());
        assert!(parse(r#"{"work_dir": "/Users/example/desk-companion"}"#).is_err());
        assert!(parse(r#"{"work_dir": "/tmp/w/../x"}"#).is_err());
        assert!(parse(r#"{"log_file": null}"#).unwrap().log_file.is_none());
        assert!(c.report_dir.is_none(), "既定は報告を置かない");
        assert_eq!(
            parse(r#"{"report_dir": "/Users/example/desk-companion/task-report"}"#)
                .unwrap()
                .report_dir,
            Some(PathBuf::from("/Users/example/desk-companion/task-report"))
        );
        assert!(parse(r#"{"report_dir": "rel"}"#).is_err());
        assert!(parse(r#"{"report_dir": "/Users/example/desk-companion/task-work/r"}"#).is_err());
        assert!(c.notes_dir.is_none(), "既定はノートを置かない");
        assert!(parse(r#"{"notes_dir": "/Users/example/desk-companion/obsidian/CompanionNotes/調べもの"}"#)
            .unwrap()
            .notes_dir
            .is_some());
        assert!(parse(r#"{"notes_dir": "rel"}"#).is_err());
        assert!(parse(r#"{"notes_dir": "/Users/example/desk-companion/task-work/n"}"#).is_err());
    }

    #[test]
    fn work_dir_cannot_be_home_or_above() {
        let mut c = Config {
            work_dir: "/Users/someone".into(),
            ..Config::default()
        };
        let home = Path::new("/Users/someone");
        assert!(check_paths(&c, Some(home), None).is_err());
        c.work_dir = "/Users".into();
        assert!(check_paths(&c, Some(home), None).is_err());
        c.work_dir = "/Users/someone/task-work".into();
        assert!(check_paths(&c, Some(home), None).is_ok());
    }

    #[test]
    fn safety_and_agy_keys_parse_and_validate() {
        let c = parse(
            r#"{
                "agy": { "_memo": "ok", "mode": "plan" },
                "safety": {
                    "_memo": "ok",
                    "credits_check": true,
                    "mode_required": true,
                    "permissions_check": true,
                    "allowed_rules": ["r1"],
                    "allowed_agent_modes": ["plan"]
                },
                "state_dir": "/Users/example/desk-companion/task-state"
            }"#,
        )
        .unwrap();
        assert_eq!(c.agy_mode.as_deref(), Some("plan"));
        assert!(c.credits_check && c.mode_required && c.permissions_check);
        assert_eq!(c.allowed_rules, vec!["r1"]);
        assert_eq!(c.allowed_agent_modes, vec!["plan"]);
        assert!(c.safety_on());

        // "auto" は設定の読みでは受け付け、実行時に未設定として扱う
        assert_eq!(
            parse(r#"{"agy": {"mode": "auto"}}"#)
                .unwrap()
                .agy_mode
                .as_deref(),
            Some("auto")
        );
        assert_eq!(parse(r#"{"agy": {"mode": null}}"#).unwrap().agy_mode, None);

        for bad in [
            r#"{"agy": 1}"#,
            r#"{"agy": {"unknown": 1}}"#,
            r#"{"agy": {"mode": ""}}"#,
            r#"{"agy": {"mode": "  "}}"#,
            r#"{"agy": {"mode": 123}}"#,
            r#"{"safety": []}"#,
            r#"{"safety": {"unknown": true}}"#,
            r#"{"safety": {"credits_check": "yes"}}"#,
            r#"{"safety": {"mode_required": 1}}"#,
            r#"{"safety": {"permissions_check": null}}"#,
            r#"{"safety": {"allowed_rules": "x"}}"#,
            r#"{"safety": {"allowed_rules": [1]}}"#,
            r#"{"safety": {"allowed_agent_modes": [true]}}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn state_dir_rules_enforced_only_when_safety_on() {
        let mut c = Config {
            state_dir: "/tmp/dc-state".into(),
            ..Config::default()
        };
        // 安全の確かめがすべてオフなら state_dir の決まりは掛けない
        assert!(check_paths(&c, None, Some(Path::new("/custom/tmp"))).is_ok());

        c.credits_check = true;
        for bad in [
            "relative/state",
            "/Users/example/desk-companion/../state",
            "/Users/example/desk-companion/task-work",
            "/Users/example/desk-companion/task-work/sub",
            "/Users/example/desk-companion",
            "/Users/example/desk-companion/task-queue",
            "/Users/example/desk-companion/inbox",
            "/tmp/state",
            "/private/tmp/state",
            "/var/folders/aa/bb/state",
            "/private/var/folders/aa/bb/state",
            "/custom/tmp/state",
        ] {
            c.state_dir = bad.into();
            assert!(
                check_paths(&c, None, Some(Path::new("/custom/tmp"))).is_err(),
                "{bad}"
            );
        }
        c.state_dir = "/Users/example/desk-companion/task-state".into();
        assert!(check_paths(&c, None, Some(Path::new("/custom/tmp"))).is_ok());
    }

    #[test]
    fn describe_adds_one_line_only_when_safety_on_without_rules() {
        let mut c = Config::default();
        let off = describe(&c);
        assert_eq!(off.len(), 8);
        assert!(off.iter().all(|l| !l.contains("安全の確かめ")));

        c.credits_check = true;
        c.mode_required = true;
        c.allowed_rules = vec!["SECRET_RULE_123".into()];
        let on = describe(&c);
        assert_eq!(on.len(), 9);
        assert_eq!(
            on.last().unwrap(),
            "安全の確かめ: credits_check mode_required（agy.mode: 未設定）"
        );
        assert!(on.iter().all(|l| !l.contains("SECRET_RULE_123")));

        c.agy_mode = Some("auto".into());
        assert!(describe(&c).last().unwrap().contains("agy.mode: 未設定"));

        c.agy_mode = Some("plan".into());
        let last = describe(&c).pop().unwrap();
        assert!(last.contains("agy.mode: 設定あり"));
        assert!(!last.contains("plan"));
    }

    #[test]
    fn pr3_keys_default_off_parse_validate_and_keep_describe_and_safety_on_unchanged() {
        // 新しい鍵を省いた設定は既定オフで、describe() も前と同じ 8 行
        let omitted = parse(r#"{"enabled": true}"#).unwrap();
        assert!(!omitted.agy_stream_result);
        assert!(!omitted.agy_stderr_classify);
        assert!(!omitted.tool_watch);
        assert!(omitted.known_tools.is_empty());
        assert!(!omitted.safety_on());
        let expected = Config {
            enabled: true,
            ..Config::default()
        };
        assert_eq!(describe(&omitted), describe(&expected));
        assert_eq!(describe(&omitted).len(), 8);

        // 新しい鍵の読み込み
        let c = parse(
            r#"{
                "agy": {
                    "_memo": "ok",
                    "stream_result": true,
                    "stderr_classify": true
                },
                "safety": {
                    "_memo": "ok",
                    "tool_watch": true,
                    "known_tools": ["local_read", "local_list"]
                }
            }"#,
        )
        .unwrap();
        assert!(c.agy_stream_result);
        assert!(c.agy_stderr_classify);
        assert!(c.tool_watch);
        assert_eq!(c.known_tools, vec!["local_read", "local_list"]);
        // tool_watch だけでは PR-2 の safety_on() をオンにしない
        assert!(!c.safety_on());

        // tool_watch オン時は state_dir の決まりを見る
        let mut bad_state = c.clone();
        bad_state.state_dir = "/tmp/dc-state".into();
        assert!(check_paths(&bad_state, None, None).is_err());

        // describe() に known_tools の中身を出さない
        let lines = describe(&c);
        assert!(lines.iter().any(|l| l.contains("tool_watch")));
        assert!(lines
            .iter()
            .any(|l| l.contains("stream_result") && l.contains("stderr_classify")));
        assert!(lines.iter().all(|l| !l.contains("local_read")));

        // 型違い・知らない鍵はエラー
        for bad in [
            r#"{"agy": {"stream_result": "yes"}}"#,
            r#"{"agy": {"stderr_classify": 1}}"#,
            r#"{"safety": {"tool_watch": "yes"}}"#,
            r#"{"safety": {"known_tools": "local_read"}}"#,
            r#"{"safety": {"known_tools": [123]}}"#,
            r#"{"agy": {"extra": true}}"#,
            r#"{"safety": {"extra": []}}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn redact_config_parse_and_describe() {
        let off = parse("{}").unwrap();
        assert!(!off.redact_enabled);
        let d_off = describe(&off);
        assert_eq!(d_off.len(), 8);
        assert!(d_off.iter().all(|l| !l.contains("伏せ字")));

        let on = parse(r#"{"redact": {"_comment": "ok", "enabled": true}}"#).unwrap();
        assert!(on.redact_enabled);
        let d_on = describe(&on);
        assert_eq!(d_on.len(), 9);
        assert_eq!(d_on.last().unwrap(), "伏せ字: オン");

        assert!(!parse(r#"{"redact": {}}"#).unwrap().redact_enabled);
        assert!(parse(r#"{"redact": {"unknown": true}}"#).is_err());
        assert!(parse(r#"{"redact": {"enabled": "yes"}}"#).is_err());
        assert!(parse(r#"{"redact": true}"#).is_err());
    }

    #[test]
    fn pr4_keys_default_off_parse_validate_combo_errors_and_describe() {
        // 新しい鍵を省いた設定は既定オフで、describe()・safety_on()・combo_errors() は PR-3 と同じ
        let omitted = parse(r#"{"enabled": true}"#).unwrap();
        assert!(!omitted.sandbox_check);
        assert_eq!(omitted.probe_tool, None);
        assert_eq!(omitted.probe_command_key, None);
        assert!(omitted.probe_extra_keys.is_empty());
        assert!(omitted.deny_signatures.is_empty());
        assert!(omitted.softdeny_signatures.is_empty());
        assert!(!omitted.safety_on());
        assert!(omitted.combo_errors().is_empty());
        assert_eq!(describe(&omitted).len(), 8);

        // PR-4 の全鍵の読み込み
        let c = parse(
            r#"{
                "agy": { "stream_result": true },
                "safety": {
                    "sandbox_check": true,
                    "probe_tool": "synth_shell",
                    "probe_command_key": "synth_cmd",
                    "probe_extra_keys": ["synth_extra"],
                    "deny_signatures": ["SYNTH_DENY_SIG"],
                    "softdeny_signatures": ["SYNTH_SOFTDENY_SIG"]
                }
            }"#,
        )
        .unwrap();
        assert!(c.sandbox_check);
        assert!(c.safety_on());
        assert_eq!(c.probe_tool.as_deref(), Some("synth_shell"));
        assert_eq!(c.probe_command_key.as_deref(), Some("synth_cmd"));
        assert_eq!(c.probe_extra_keys, vec!["synth_extra"]);
        assert_eq!(c.deny_signatures, vec!["SYNTH_DENY_SIG"]);
        assert_eq!(c.softdeny_signatures, vec!["SYNTH_SOFTDENY_SIG"]);
        assert!(c.combo_errors().is_empty());

        // describe() は鍵の名前だけを出し、値・パスは出さない
        let lines = describe(&c);
        assert!(lines.iter().any(|l| l.contains("sandbox_check")));
        assert!(lines.iter().all(|l| !l.contains("組み合わせの誤り")));
        for secret in [
            "synth_shell",
            "synth_cmd",
            "synth_extra",
            "SYNTH_DENY_SIG",
            "SYNTH_SOFTDENY_SIG",
        ] {
            assert!(lines.iter().all(|l| !l.contains(secret)), "{secret}");
        }

        // B11 組み合わせの誤り: parse は Ok、describe に鍵の名前だけの行を足す
        let c1 = parse(r#"{"safety": {"sandbox_check": true}}"#).unwrap();
        assert!(c1
            .combo_errors()
            .contains(&"safety.sandbox_check+agy.stream_result"));
        let d1 = describe(&c1);
        assert!(d1
            .last()
            .unwrap()
            .starts_with("組み合わせの誤り: safety.sandbox_check+agy.stream_result"));

        let c2 = parse(r#"{"safety": {"tool_watch": true}}"#).unwrap();
        assert_eq!(
            c2.combo_errors(),
            vec!["safety.tool_watch+agy.stream_result"]
        );

        // sandbox_check オン時は state_dir/probe のパスの決まりを見る
        let mut bad_probe_log = c.clone();
        bad_probe_log.log_file = Some(bad_probe_log.state_dir.join("probe/runner.log"));
        assert!(check_paths(&bad_probe_log, None, None).is_err());

        // 型違い・空文字はエラー
        for bad in [
            r#"{"safety": {"sandbox_check": "yes"}}"#,
            r#"{"safety": {"probe_tool": ""}}"#,
            r#"{"safety": {"probe_tool": 1}}"#,
            r#"{"safety": {"probe_command_key": "  "}}"#,
            r#"{"safety": {"probe_command_key": true}}"#,
            r#"{"safety": {"probe_extra_keys": "x"}}"#,
            r#"{"safety": {"probe_extra_keys": [1]}}"#,
            r#"{"safety": {"deny_signatures": "x"}}"#,
            r#"{"safety": {"deny_signatures": [false]}}"#,
            r#"{"safety": {"softdeny_signatures": 1}}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn pr5_quota_keys_default_off_parse_validate_combo_errors_and_describe() {
        // 既定オフ: defaults・describe・combo_errors が PR-4 とバイト単位で同じ
        let omitted = parse(r#"{"enabled": true}"#).unwrap();
        assert!(!omitted.quota_enabled);
        assert_eq!(
            omitted.quota_patterns,
            vec![
                "quota reached",
                "Resets in",
                "RESOURCE_EXHAUSTED",
                "rate limit",
            ]
        );
        assert!(!omitted.quota_patterns.iter().any(|p| p == "429"));
        assert_eq!(omitted.quota_backoff_min, vec![30, 60, 120, 300]);
        assert!(!omitted.holds_enabled());
        assert!(omitted.combo_errors().is_empty());
        let d_off = describe(&omitted);
        assert_eq!(d_off.len(), 8);
        assert!(d_off.iter().all(|l| !l.contains("枠待ち")));

        // オン + コメント + 既定の patterns/backoff_min
        let on_def = parse(
            r#"{
                "agy": { "stream_result": true, "stderr_classify": true },
                "quota": { "_memo": "ok", "enabled": true }
            }"#,
        )
        .unwrap();
        assert!(on_def.quota_enabled);
        assert!(on_def.holds_enabled());
        assert!(on_def.combo_errors().is_empty());
        let d_on = describe(&on_def);
        assert!(d_on
            .iter()
            .any(|l| l == "枠待ち: オン（patterns 4 件、backoff 4 段）"));
        assert!(d_on.iter().all(|l| !l.contains("quota reached")));

        // カスタム patterns / backoff_min（describe にパターン本文は出さない）
        let custom = parse(
            r#"{
                "agy": { "stream_result": true, "stderr_classify": true },
                "quota": {
                    "enabled": true,
                    "patterns": ["SECRET_PAT_ONE", "SECRET_PAT_TWO"],
                    "backoff_min": [1, 15, 1440]
                }
            }"#,
        )
        .unwrap();
        assert_eq!(
            custom.quota_patterns,
            vec!["SECRET_PAT_ONE", "SECRET_PAT_TWO"]
        );
        assert_eq!(custom.quota_backoff_min, vec![1, 15, 1440]);
        let d_custom = describe(&custom);
        assert!(d_custom
            .iter()
            .any(|l| l == "枠待ち: オン（patterns 2 件、backoff 3 段）"));
        assert!(d_custom
            .iter()
            .all(|l| !l.contains("SECRET_PAT_ONE") && !l.contains("SECRET_PAT_TWO")));

        // 境界値 OK: patterns 16 件・200 字、backoff_min 8 件
        let max_pat = "a".repeat(QUOTA_PATTERN_MAX_CHARS);
        let pats_16 = vec![max_pat; QUOTA_PATTERNS_MAX];
        let ok_bounds = serde_json::json!({
            "quota": {
                "enabled": false,
                "patterns": pats_16,
                "backoff_min": [1, 2, 3, 4, 5, 6, 7, 1440]
            }
        });
        assert!(parse(&ok_bounds.to_string()).is_ok());

        // B11 (2) 組み合わせの誤り: parse は Ok、鍵の名前だけ返す
        let c_both = parse(r#"{"quota": {"enabled": true}}"#).unwrap();
        assert_eq!(
            c_both.combo_errors(),
            vec![
                "quota.enabled+agy.stream_result",
                "quota.enabled+agy.stderr_classify",
            ]
        );
        let d_both = describe(&c_both);
        assert_eq!(
            d_both.last().unwrap(),
            "組み合わせの誤り: quota.enabled+agy.stream_result quota.enabled+agy.stderr_classify"
        );
        let c_no_stderr =
            parse(r#"{"agy": {"stream_result": true}, "quota": {"enabled": true}}"#).unwrap();
        assert_eq!(
            c_no_stderr.combo_errors(),
            vec!["quota.enabled+agy.stderr_classify"]
        );
        let c_no_stream =
            parse(r#"{"agy": {"stderr_classify": true}, "quota": {"enabled": true}}"#).unwrap();
        assert_eq!(
            c_no_stream.combo_errors(),
            vec!["quota.enabled+agy.stream_result"]
        );

        // quota.enabled オン時は state_dir の決まりを見る
        let mut bad_state = on_def.clone();
        bad_state.state_dir = "/tmp/dc-state".into();
        assert!(check_paths(&bad_state, None, None).is_err());

        // 異常系
        let too_long_pat = serde_json::json!({
            "quota": { "patterns": ["a".repeat(QUOTA_PATTERN_MAX_CHARS + 1)] }
        })
        .to_string();
        let too_many_pats = serde_json::json!({
            "quota": { "patterns": vec!["x"; QUOTA_PATTERNS_MAX + 1] }
        })
        .to_string();
        let too_many_backoffs = serde_json::json!({
            "quota": { "backoff_min": vec![10u64; QUOTA_BACKOFF_MAX_LEN + 1] }
        })
        .to_string();
        for bad in [
            r#"{"quota": true}"#,
            r#"{"quota": []}"#,
            r#"{"quota": {"unknown": 1}}"#,
            r#"{"quota": {"enabled": "yes"}}"#,
            r#"{"quota": {"enabled": null}}"#,
            r#"{"quota": {"patterns": "x"}}"#,
            r#"{"quota": {"patterns": []}}"#,
            r#"{"quota": {"patterns": [""]}}"#,
            r#"{"quota": {"patterns": ["   "]}}"#,
            r#"{"quota": {"patterns": [123]}}"#,
            r#"{"quota": {"backoff_min": 30}}"#,
            r#"{"quota": {"backoff_min": []}}"#,
            r#"{"quota": {"backoff_min": [0]}}"#,
            r#"{"quota": {"backoff_min": [1441]}}"#,
            r#"{"quota": {"backoff_min": [-1]}}"#,
            r#"{"quota": {"backoff_min": ["30"]}}"#,
            r#"{"quota": {"backoff_min": [1.5]}}"#,
            too_long_pat.as_str(),
            too_many_pats.as_str(),
            too_many_backoffs.as_str(),
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn pr5_guard_keys_default_off_parse_validate_paths_and_describe() {
        // 既定オフ: defaults・describe・holds_enabled・state_shared が PART 1（quota オフ）とバイト単位で同じ
        let omitted = parse(r#"{"enabled": true}"#).unwrap();
        assert!(!omitted.guard_enabled);
        assert_eq!(omitted.guard_quiet, vec!["01:00-06:00"]);
        assert_eq!(omitted.guard_margin_min, 15);
        assert_eq!(
            omitted.guard_model_work_marker,
            PathBuf::from("/Users/example/desk-companion/run/model-work.busy")
        );
        assert!(!omitted.holds_enabled());
        assert!(!omitted.state_shared());
        let expected = Config {
            enabled: true,
            ..Config::default()
        };
        let d_off = describe(&omitted);
        assert_eq!(d_off, describe(&expected));
        assert_eq!(d_off.len(), 8);
        assert!(d_off.iter().all(|l| !l.contains("時間の見張り")));

        // オン + コメント + カスタム設定（最大 4 件・margin 0/120）
        let on_custom = parse(
            r#"{
                "guard": {
                    "_memo": "ok",
                    "enabled": true,
                    "quiet": ["01:00-06:00", "12:00-13:00", "15:00-15:30", "22:00-23:00"],
                    "margin_min": 0,
                    "model_work_marker": "/Users/example/desk-companion/run/custom-secret.busy"
                }
            }"#,
        )
        .unwrap();
        assert!(on_custom.guard_enabled);
        assert!(on_custom.holds_enabled());
        assert!(on_custom.state_shared());
        assert_eq!(on_custom.guard_quiet.len(), 4);
        assert_eq!(on_custom.guard_margin_min, 0);
        assert_eq!(
            on_custom.guard_model_work_marker,
            PathBuf::from("/Users/example/desk-companion/run/custom-secret.busy")
        );
        let d_on = describe(&on_custom);
        assert_eq!(d_on.len(), 9);
        assert_eq!(
            d_on.last().unwrap(),
            "時間の見張り: オン（quiet 4 件、margin 0 分、model_work_marker あり）"
        );
        assert!(d_on.iter().all(|l| !l.contains("custom-secret.busy")));
        assert!(d_on.iter().all(|l| !l.contains("01:00-06:00")));

        assert_eq!(
            parse(r#"{"guard": {"margin_min": 120}}"#)
                .unwrap()
                .guard_margin_min,
            120
        );

        // check_paths: guard.enabled オン時は state_dir と model_work_marker の決まりを見る
        let mut bad_state = on_custom.clone();
        bad_state.state_dir = "/tmp/dc-state".into();
        assert!(check_paths(&bad_state, None, None).is_err());

        for bad_marker in [
            "relative/model-work.busy",
            "/Users/example/desk-companion/run/../model-work.busy",
            "/Users/example/desk-companion/task-work/model-work.busy",
            "/Users/example/desk-companion/task-queue/model-work.busy",
            "/Users/example/desk-companion/inbox/model-work.busy",
            "/Users/example/desk-companion/task-state/model-work.busy",
            "/Users/example/desk-companion/task-work",
            "/Users/example/desk-companion",
        ] {
            let mut bad = on_custom.clone();
            bad.guard_model_work_marker = bad_marker.into();
            assert!(check_paths(&bad, None, None).is_err(), "{bad_marker}");
        }

        // 異常系（min_free_mb は入れないので未知鍵エラー）
        for bad in [
            r#"{"guard": true}"#,
            r#"{"guard": []}"#,
            r#"{"guard": {"unknown": 1}}"#,
            r#"{"guard": {"min_free_mb": 1500}}"#,
            r#"{"guard": {"enabled": "yes"}}"#,
            r#"{"guard": {"enabled": null}}"#,
            r#"{"guard": {"quiet": "01:00-06:00"}}"#,
            r#"{"guard": {"quiet": []}}"#,
            r#"{"guard": {"quiet": ["01:00-02:00","03:00-04:00","05:00-06:00","07:00-08:00","09:00-10:00"]}}"#,
            r#"{"guard": {"quiet": ["06:00-01:00"]}}"#,
            r#"{"guard": {"quiet": ["01:00-01:00"]}}"#,
            r#"{"guard": {"quiet": ["24:00-25:00"]}}"#,
            r#"{"guard": {"quiet": ["01:60-06:00"]}}"#,
            r#"{"guard": {"quiet": ["1:00-6:00"]}}"#,
            r#"{"guard": {"quiet": [123]}}"#,
            r#"{"guard": {"margin_min": -1}}"#,
            r#"{"guard": {"margin_min": 121}}"#,
            r#"{"guard": {"margin_min": "15"}}"#,
            r#"{"guard": {"margin_min": 1.5}}"#,
            r#"{"guard": {"model_work_marker": ""}}"#,
            r#"{"guard": {"model_work_marker": "   "}}"#,
            r#"{"guard": {"model_work_marker": null}}"#,
            r#"{"guard": {"model_work_marker": "relative/model-work.busy"}}"#,
            r#"{"guard": {"model_work_marker": "/Users/example/desk-companion/run/../busy"}}"#,
            r#"{"guard": {"enabled": true, "model_work_marker": "/Users/example/desk-companion/task-work/busy"}}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
