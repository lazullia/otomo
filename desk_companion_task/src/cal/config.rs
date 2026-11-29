//! task-cal の設定（JSON）。`_` で始まる鍵は説明として読まない。知らない鍵はエラー。
use serde_json::Value;
use std::path::PathBuf;

pub const POLL_S_MAX: u64 = 60;
pub const REFRESH_S_MIN: u64 = 60;
pub const REFRESH_S_MAX: u64 = 3600;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// 既定 false。false なら何もしないで終わる
    pub enabled: bool,
    /// task-runner の札の置き場（読むだけ。書かない）
    pub queue_dir: PathBuf,
    /// task-cal だけの置き場（0700）。見た状態（`state.json`）・ロック・署名の下書きを置く
    pub state_dir: PathBuf,
    /// サービスアカウントの鍵（Google Cloud の JSON。0600）
    pub key_file: PathBuf,
    /// 書き込むカレンダーの ID（カレンダーの設定の「カレンダーの統合」にある）
    pub calendar_id: String,
    /// 記録（0600、追記）。無ければ標準エラー
    pub log_file: Option<PathBuf>,
    /// task-runner の記録。task-cal が止まっていた間の始め・終わりの時刻をここから補う（無くてよい）
    pub runner_log: Option<PathBuf>,
    pub poll_s: u64,
    /// 動いている作業の予定の終わりを伸ばす間隔（秒）
    pub running_refresh_s: u64,
    pub curl_bin: PathBuf,
    pub openssl_bin: PathBuf,
}

fn path(o: &serde_json::Map<String, Value>, k: &str) -> Result<Option<PathBuf>, String> {
    match o.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(PathBuf::from(s.trim()))),
        _ => Err(format!("{k} は空でない文字列")),
    }
}

fn need(o: &serde_json::Map<String, Value>, k: &str) -> Result<PathBuf, String> {
    path(o, k)?.ok_or_else(|| format!("{k} が要る"))
}

fn num(o: &serde_json::Map<String, Value>, k: &str, d: u64, lo: u64, hi: u64) -> Result<u64, String> {
    match o.get(k) {
        None => Ok(d),
        Some(v) => v
            .as_u64()
            .filter(|n| (lo..=hi).contains(n))
            .ok_or_else(|| format!("{k} は {lo}〜{hi} の整数")),
    }
}

const KEYS: &[&str] = &[
    "enabled",
    "queue_dir",
    "state_dir",
    "key_file",
    "calendar_id",
    "log_file",
    "runner_log",
    "poll_s",
    "running_refresh_s",
    "curl_bin",
    "openssl_bin",
];

pub fn parse(src: &str) -> Result<Config, String> {
    let v: Value = serde_json::from_str(src).map_err(|_| "JSON を読めない".to_string())?;
    let o = v.as_object().ok_or("一番上はオブジェクト")?;
    if let Some(k) = o.keys().find(|k| !k.starts_with('_') && !KEYS.contains(&k.as_str())) {
        return Err(format!("知らない鍵 {k}"));
    }
    let enabled = match o.get("enabled") {
        None => false,
        Some(Value::Bool(b)) => *b,
        _ => return Err("enabled は true か false".into()),
    };
    let calendar_id = match o.get("calendar_id") {
        Some(Value::String(s)) if !s.trim().is_empty() && !s.contains(char::is_control) => {
            s.trim().to_string()
        }
        _ => return Err("calendar_id が要る（空でない 1 行）".into()),
    };
    let cfg = Config {
        enabled,
        queue_dir: need(o, "queue_dir")?,
        state_dir: need(o, "state_dir")?,
        key_file: need(o, "key_file")?,
        calendar_id,
        log_file: path(o, "log_file")?,
        runner_log: path(o, "runner_log")?,
        poll_s: num(o, "poll_s", 5, 1, POLL_S_MAX)?,
        running_refresh_s: num(o, "running_refresh_s", 300, REFRESH_S_MIN, REFRESH_S_MAX)?,
        curl_bin: path(o, "curl_bin")?.unwrap_or_else(|| "/usr/bin/curl".into()),
        openssl_bin: path(o, "openssl_bin")?.unwrap_or_else(|| "/usr/bin/openssl".into()),
    };
    // task-runner の置き場にロックや状態を置かない（`.runner.lock` が重なる）
    if cfg.state_dir == cfg.queue_dir {
        return Err("state_dir は queue_dir と別の場所にする".into());
    }
    Ok(cfg)
}

/// `--check-config` で出す行（場所と数だけ。カレンダー ID は先頭だけ）
pub fn describe(c: &Config) -> Vec<String> {
    let cal: String = c.calendar_id.chars().take(6).collect();
    vec![
        format!("enabled={}", c.enabled),
        format!("queue_dir={}", c.queue_dir.display()),
        format!("state_dir={}", c.state_dir.display()),
        format!("key_file={}", c.key_file.display()),
        format!("calendar_id={cal}…"),
        format!("poll_s={} running_refresh_s={}", c.poll_s, c.running_refresh_s),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = r#"{"_c":"x","enabled":true,"queue_dir":"/q","state_dir":"/s","key_file":"/k.json","calendar_id":"abc@group.calendar.google.com"}"#;

    #[test]
    fn reads_minimal_and_defaults() {
        let c = parse(OK).unwrap();
        assert!(c.enabled);
        assert_eq!(c.poll_s, 5);
        assert_eq!(c.running_refresh_s, 300);
        assert_eq!(c.curl_bin, PathBuf::from("/usr/bin/curl"));
        assert!(describe(&c).iter().all(|l| !l.contains("group.calendar")));
    }

    #[test]
    fn rejects_bad_input() {
        assert!(parse(&OK.replace("\"enabled\"", "\"enabeld\"")).is_err());
        assert!(parse(&OK.replace("\"/s\"", "\"/q\"")).unwrap_err().contains("state_dir"));
        assert!(parse(&OK.replace("abc@group.calendar.google.com", " ")).is_err());
        assert!(parse(&OK.replace("}", ",\"poll_s\":0}")).is_err());
        assert!(parse(&OK.replace("}", ",\"running_refresh_s\":10}")).is_err());
        assert!(!parse(&OK.replace("\"enabled\":true,", "")).unwrap().enabled);
    }

    #[test]
    fn example_config_parses_and_is_off() {
        let c = parse(include_str!("../../task-cal.example.json")).unwrap();
        assert!(!c.enabled);
        assert!(c.runner_log.is_some());
    }
}
