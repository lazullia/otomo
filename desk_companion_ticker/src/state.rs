//! r154: 発火済み銘柄と夜間保留まとめの永続化（0600、価格情報は持たない）。
//! r157: AI の利用枠の発火済み・保留まとめを、銘柄と混ざらない `quota_*` の鍵で足す
//! （識別子 `source:pool:window`、整数%、戻る時刻だけ。空なら鍵ごと書かないので、枠オフの状態ファイルは r154 と同じ）。
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct PendingEntry {
    pub symbol: String,
    pub change_pct: f64,
}

/// r157: 知らせた枠（再武装までは繰り返さない）。
#[derive(Debug, Clone, PartialEq)]
pub struct QuotaFired {
    /// `source:pool:window`
    pub id: String,
    /// 知らせたときの読みの resets_at（これを過ぎた新しい読みで再武装）
    pub resets_at: Option<f64>,
}

/// r157: 夜間に少なくなった枠（明けにまとめる）。残量は整数%だけ。
#[derive(Debug, Clone, PartialEq)]
pub struct QuotaPending {
    pub id: String,
    pub pct: u8,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PersistState {
    pub session_day: Option<String>,
    pub fired: Vec<String>,
    pub pending_day: Option<String>,
    pub pending_ts: Option<f64>,
    pub pending: Vec<PendingEntry>,
    pub quota_fired: Vec<QuotaFired>,
    pub quota_pending_ts: Option<f64>,
    pub quota_pending: Vec<QuotaPending>,
}

fn quota_id_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':'))
}

pub fn render(st: &PersistState) -> String {
    let pending: Vec<Value> = st
        .pending
        .iter()
        .map(|p| {
            serde_json::json!({
                "symbol": p.symbol,
                "change_pct": p.change_pct,
            })
        })
        .collect();
    let mut v = serde_json::json!({
        "version": 1,
        "session_day": st.session_day,
        "fired": st.fired,
        "pending_day": st.pending_day,
        "pending_ts": st.pending_ts,
        "pending": pending,
    });
    let o = v.as_object_mut().expect("object");
    if !st.quota_fired.is_empty() {
        let a: Vec<Value> = st
            .quota_fired
            .iter()
            .map(|f| serde_json::json!({"id": f.id, "resets_at": f.resets_at}))
            .collect();
        o.insert("quota_fired".into(), Value::Array(a));
    }
    if !st.quota_pending.is_empty() || st.quota_pending_ts.is_some() {
        let a: Vec<Value> = st
            .quota_pending
            .iter()
            .map(|p| serde_json::json!({"id": p.id, "pct": p.pct}))
            .collect();
        o.insert("quota_pending".into(), Value::Array(a));
        o.insert(
            "quota_pending_ts".into(),
            serde_json::json!(st.quota_pending_ts),
        );
    }
    v.to_string() + "\n"
}

pub fn parse(src: &str) -> Result<PersistState, String> {
    let v: Value =
        serde_json::from_str(src).map_err(|e| format!("状態 JSON が読めない: {e}"))?;
    let obj = v
        .as_object()
        .ok_or_else(|| "状態ファイルがオブジェクトでない".to_string())?;
    if obj.get("version").and_then(Value::as_u64) != Some(1) {
        return Err("状態ファイルの version が不正".into());
    }
    let opt_str = |k: &str| match obj.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("状態ファイル: {k} が文字列でない")),
    };
    let session_day = opt_str("session_day")?;
    let pending_day = opt_str("pending_day")?;
    let pending_ts = match obj.get("pending_ts") {
        None | Some(Value::Null) => None,
        Some(x) => Some(
            x.as_f64()
                .filter(|n| n.is_finite())
                .ok_or_else(|| "状態ファイル: pending_ts が数値でない".to_string())?,
        ),
    };
    let fired = match obj.get("fired") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                x.as_str()
                    .map(String::from)
                    .ok_or_else(|| "状態ファイル: fired の要素が文字列でない".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err("状態ファイル: fired が配列でない".into()),
    };
    let pending = match obj.get("pending") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                let o = x
                    .as_object()
                    .ok_or_else(|| "状態ファイル: pending の要素がオブジェクトでない".to_string())?;
                let symbol = o
                    .get("symbol")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "状態ファイル: pending.symbol が無い".to_string())?
                    .to_string();
                let change_pct = o
                    .get("change_pct")
                    .and_then(Value::as_f64)
                    .filter(|n| n.is_finite())
                    .ok_or_else(|| "状態ファイル: pending.change_pct が数値でない".to_string())?;
                Ok(PendingEntry { symbol, change_pct })
            })
            .collect::<Result<Vec<_>, String>>()?,
        Some(_) => return Err("状態ファイル: pending が配列でない".into()),
    };
    let quota_pending_ts = match obj.get("quota_pending_ts") {
        None | Some(Value::Null) => None,
        Some(x) => Some(
            x.as_f64()
                .filter(|n| n.is_finite())
                .ok_or_else(|| "状態ファイル: quota_pending_ts が数値でない".to_string())?,
        ),
    };
    let quota_fired = match obj.get("quota_fired") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                let o = x.as_object().ok_or_else(|| {
                    "状態ファイル: quota_fired の要素がオブジェクトでない".to_string()
                })?;
                let id = o
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| quota_id_ok(s))
                    .ok_or_else(|| "状態ファイル: quota_fired.id が不正".to_string())?
                    .to_string();
                let resets_at = match o.get("resets_at") {
                    None | Some(Value::Null) => None,
                    Some(x) => Some(x.as_f64().filter(|n| n.is_finite()).ok_or_else(|| {
                        "状態ファイル: quota_fired.resets_at が数値でない".to_string()
                    })?),
                };
                Ok(QuotaFired { id, resets_at })
            })
            .collect::<Result<Vec<_>, String>>()?,
        Some(_) => return Err("状態ファイル: quota_fired が配列でない".into()),
    };
    let quota_pending = match obj.get("quota_pending") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                let o = x.as_object().ok_or_else(|| {
                    "状態ファイル: quota_pending の要素がオブジェクトでない".to_string()
                })?;
                let id = o
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| quota_id_ok(s))
                    .ok_or_else(|| "状態ファイル: quota_pending.id が不正".to_string())?
                    .to_string();
                let pct = o
                    .get("pct")
                    .and_then(Value::as_u64)
                    .filter(|n| *n <= 100)
                    .ok_or_else(|| "状態ファイル: quota_pending.pct が不正".to_string())?
                    as u8;
                Ok(QuotaPending { id, pct })
            })
            .collect::<Result<Vec<_>, String>>()?,
        Some(_) => return Err("状態ファイル: quota_pending が配列でない".into()),
    };
    Ok(PersistState {
        session_day,
        fired,
        pending_day,
        pending_ts,
        pending,
        quota_fired,
        quota_pending_ts,
        quota_pending,
    })
}

pub fn load(path: &Path) -> Result<Option<PersistState>, String> {
    match std::fs::read_to_string(path) {
        Ok(s) => parse(&s).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("状態ファイルを読めない（{}）", e.kind())),
    }
}

pub fn save(path: &Path, st: &PersistState) -> Result<(), String> {
    if let Some(d) = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty() && !d.exists())
    {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(d)
            .map_err(|e| format!("状態フォルダを作れない（{}）", e.kind()))?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let _ = std::fs::remove_file(&tmp);

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(&tmp)
        .map_err(|e| format!("状態ファイルを書き出せない（{}）", e.kind()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
    }
    let body = render(st);
    let res = f
        .write_all(body.as_bytes())
        .and_then(|_| f.sync_all())
        .and_then(|_| std::fs::rename(&tmp, path));
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("状態ファイルを保存できない（{}）", e.kind()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_permissions() {
        let dir = std::env::temp_dir().join(format!("dc-ticker-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("nested").join("ticker-state.json");
        assert_eq!(load(&p), Ok(None));

        let st = PersistState {
            session_day: Some("2026-11-13".into()),
            fired: vec!["NVDA".into(), "TSLA".into()],
            pending_day: Some("2026-11-13".into()),
            pending_ts: Some(1_763_150_000.0),
            pending: vec![PendingEntry {
                symbol: "NVDA".into(),
                change_pct: 4.1,
            }],
            ..PersistState::default()
        };
        save(&p, &st).unwrap();
        let got = load(&p).unwrap().unwrap();
        assert_eq!(got, st);
        let raw = std::fs::read_to_string(&p).unwrap();
        assert!(!raw.contains("price"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn r157_quota_keys_round_trip_and_absent_when_empty() {
        // 枠が空なら r154 と同じ鍵だけ（枠オフで状態ファイルは変わらない）
        let stock_only = PersistState {
            session_day: Some("2026-11-13".into()),
            fired: vec!["NVDA".into()],
            ..PersistState::default()
        };
        let raw = render(&stock_only);
        assert!(!raw.contains("quota"), "{raw}");
        // r154 の書き方そのまま（バイト単位で同じ）
        let r154 = serde_json::json!({
            "version": 1,
            "session_day": stock_only.session_day,
            "fired": stock_only.fired,
            "pending_day": stock_only.pending_day,
            "pending_ts": stock_only.pending_ts,
            "pending": Vec::<Value>::new(),
        })
        .to_string()
            + "\n";
        assert_eq!(raw, r154);

        let st = PersistState {
            quota_fired: vec![
                QuotaFired {
                    id: "claude_code:claude:5h".into(),
                    resets_at: Some(1_763_160_000.0),
                },
                QuotaFired {
                    id: "agy:gemini:week".into(),
                    resets_at: None,
                },
            ],
            quota_pending_ts: Some(1_763_150_000.0),
            quota_pending: vec![QuotaPending {
                id: "claude_code:claude:5h".into(),
                pct: 15,
            }],
            ..stock_only
        };
        let raw = render(&st);
        assert!(!raw.contains("label") && !raw.contains("remaining"));
        assert_eq!(parse(&raw).unwrap(), st);
        // 古い（枠の鍵が無い）状態ファイルも読める
        let old = parse(r#"{"version":1,"session_day":null,"fired":[],"pending":[]}"#).unwrap();
        assert_eq!(old, PersistState::default());
        // 識別子に変なものは入れない
        assert!(parse(r#"{"version":1,"quota_fired":[{"id":"/etc/passwd"}]}"#).is_err());
        assert!(parse(r#"{"version":1,"quota_pending":[{"id":"agy:a:b","pct":101}]}"#).is_err());
    }
}
