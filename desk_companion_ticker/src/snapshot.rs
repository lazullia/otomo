//! r154: Tech Ticker が書くスナップショット JSON の読み取り。
use serde_json::Value;

pub const SUPPORTED_VERSION: u64 = 1;

#[derive(Debug, Clone, PartialEq)]
pub struct Quote {
    pub symbol: String,
    pub change_pct: Option<f64>,
}

/// r157: AI の利用枠の読み（Antigravity / Claude Code）。識別子と残量%だけ。
#[derive(Debug, Clone, PartialEq)]
pub struct QuotaReading {
    /// `agy` か `claude_code`
    pub source: String,
    /// 短い ASCII 識別子（例: `gemini` / `argon` / `claude`）
    pub pool: String,
    /// 短い ASCII 識別子（例: `week` / `5h` / `fable`）
    pub window: String,
    /// 声用の短い日本語（無ければ識別子から作る）
    pub label: Option<String>,
    /// 0〜100 の有限の数
    pub remaining_pct: f64,
    /// 枠が戻る時刻（Unix 秒、任意）
    pub resets_at: Option<f64>,
}

/// r157: 枠の source として受け付けるもの。
pub const QUOTA_SOURCES: &[&str] = &["agy", "claude_code"];
/// r157: 1 回のスナップショットで読む枠の上限（これを超えた分は飛ばす）。
pub const QUOTA_MAX_ENTRIES: usize = 32;
/// r157: pool / window の長さの上限（ASCII）。
pub const QUOTA_IDENT_MAX: usize = 16;
/// r157: label の長さの上限（文字）。
pub const QUOTA_LABEL_MAX: usize = 20;

impl QuotaReading {
    /// 同一性（1 回だけ・再武装）の鍵: `source:pool:window`。
    pub fn id(&self) -> String {
        format!("{}:{}:{}", self.source, self.pool, self.window)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub written_at: Option<f64>,
    pub updated_at: Option<f64>,
    pub market_open: bool,
    pub session_day: String,
    pub quotes: Vec<Quote>,
    /// r157: 枠の更新時刻（無ければ枠の知らせは出さない）。株の鮮度とは独立
    pub quotas_updated_at: Option<f64>,
    /// r157: 枠の読み（鍵が無ければ空）
    pub quotas: Vec<QuotaReading>,
    /// r157: 形が悪くて飛ばした枠の件数（記録には件数だけ出す）
    pub quota_skipped: usize,
}

impl Snapshot {
    /// `now` 時点で `written_at` / `updated_at` の両方が `max_age_s` 以内なら true。
    pub fn is_fresh(&self, now: f64, max_age_s: f64) -> bool {
        let (Some(w), Some(u)) = (self.written_at, self.updated_at) else {
            return false;
        };
        now - w <= max_age_s && now - u <= max_age_s
    }

    /// r157: `quotas_updated_at` があり、`now` から `max_age_s` 以内なら true（株の鮮度とは独立）。
    pub fn quotas_fresh(&self, now: f64, max_age_s: f64) -> bool {
        self.quotas_updated_at.is_some_and(|u| now - u <= max_age_s)
    }
}

fn quota_ident(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?.trim();
    (!s.is_empty()
        && s.len() <= QUOTA_IDENT_MAX
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
    .then(|| s.to_ascii_lowercase())
}

/// 声用の label。制御文字・パスや URL に見えるもの・長すぎるものは使わない（識別子から作り直す）。
fn quota_label(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?.trim();
    if s.is_empty()
        || s.chars().count() > QUOTA_LABEL_MAX
        || s.chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '{' | '}' | '<' | '>' | '@'))
    {
        return None;
    }
    Some(s.to_string())
}

fn parse_quota(q: &Value) -> Option<QuotaReading> {
    let o = q.as_object()?;
    let source = o.get("source")?.as_str()?.trim();
    if !QUOTA_SOURCES.contains(&source) {
        return None;
    }
    let pool = quota_ident(o.get("pool"))?;
    let window = quota_ident(o.get("window"))?;
    let remaining_pct = o
        .get("remaining_pct")?
        .as_f64()
        .filter(|x| x.is_finite() && (0.0..=100.0).contains(x))?;
    let resets_at = match o.get("resets_at") {
        None | Some(Value::Null) => None,
        Some(x) => Some(x.as_f64().filter(|n| n.is_finite())?),
    };
    Some(QuotaReading {
        source: source.to_string(),
        pool,
        window,
        label: quota_label(o.get("label")),
        remaining_pct,
        resets_at,
    })
}

/// r157: 任意の `quotas` / `quotas_updated_at` を読む。形が悪くても株の読みは失敗させない
/// （その 1 件を飛ばして件数を数えるだけ。中身は返さない）。
fn parse_quotas(obj: &serde_json::Map<String, Value>) -> (Option<f64>, Vec<QuotaReading>, usize) {
    let mut skipped = 0;
    let updated_at = match obj.get("quotas_updated_at") {
        None | Some(Value::Null) => None,
        Some(x) => {
            let u = x.as_f64().filter(|n| n.is_finite());
            if u.is_none() {
                skipped += 1;
            }
            u
        }
    };
    let mut out: Vec<QuotaReading> = Vec::new();
    match obj.get("quotas") {
        None | Some(Value::Null) => {}
        Some(Value::Array(a)) => {
            for q in a {
                match parse_quota(q) {
                    Some(r)
                        if out.len() < QUOTA_MAX_ENTRIES
                            && !out.iter().any(|o| o.id() == r.id()) =>
                    {
                        out.push(r)
                    }
                    _ => skipped += 1,
                }
            }
        }
        Some(_) => skipped += 1,
    }
    (updated_at, out, skipped)
}

fn opt_finite_f64(v: &Value, k: &str) -> Result<Option<f64>, String> {
    match v {
        Value::Null => Ok(None),
        _ => v
            .as_f64()
            .filter(|x| x.is_finite())
            .map(Some)
            .ok_or_else(|| format!("{k} が数値でない")),
    }
}

/// スナップショット JSON を読む（`version: 1` のみ受け付ける）。
pub fn parse(src: &str) -> Result<Snapshot, String> {
    let v: Value =
        serde_json::from_str(src).map_err(|e| format!("スナップショット JSON が読めない: {e}"))?;
    let obj = v
        .as_object()
        .ok_or_else(|| "スナップショットが JSON オブジェクトでない".to_string())?;

    let ver = obj
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| "version が無い、または整数でない".to_string())?;
    if ver != SUPPORTED_VERSION {
        return Err(format!("未対応の version: {ver}"));
    }

    let written_at = match obj.get("written_at") {
        None => return Err("written_at が無い".into()),
        Some(x) => opt_finite_f64(x, "written_at")?,
    };
    let updated_at = match obj.get("updated_at") {
        None => written_at,
        Some(x) => opt_finite_f64(x, "updated_at")?,
    };

    let market_open = obj
        .get("market_open")
        .and_then(Value::as_bool)
        .ok_or_else(|| "market_open が真偽でない".to_string())?;

    let session_day = obj
        .get("session_day")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "session_day が無い".to_string())?
        .to_string();

    let arr = obj
        .get("quotes")
        .and_then(Value::as_array)
        .ok_or_else(|| "quotes が配列でない".to_string())?;

    let mut quotes = Vec::with_capacity(arr.len());
    for (i, q) in arr.iter().enumerate() {
        let qo = q
            .as_object()
            .ok_or_else(|| format!("quotes[{i}] がオブジェクトでない"))?;
        let symbol = qo
            .get("symbol")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("quotes[{i}].symbol が無い"))?;
        let change_pct = match qo.get("change_pct") {
            None | Some(Value::Null) => None,
            Some(x) => opt_finite_f64(x, "change_pct")?,
        };
        quotes.push(Quote { symbol, change_pct });
    }

    let (quotas_updated_at, quotas, quota_skipped) = parse_quotas(obj);

    Ok(Snapshot {
        written_at,
        updated_at,
        market_open,
        session_day,
        quotes,
        quotas_updated_at,
        quotas,
        quota_skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_good_and_null_fields() {
        let s = parse(
            r#"{"version":1,"written_at":1763150000.0,"updated_at":1763149900.0,"market_open":true,"session_day":"2026-11-13","source":"IEX","quotes":[{"symbol":"NVDA","price":190.1,"prev_close":183.2,"change_pct":3.77},{"symbol":"AAPL","price":null,"prev_close":null,"change_pct":null}]}"#,
        )
        .unwrap();
        assert!(s.market_open);
        assert_eq!(s.session_day, "2026-11-13");
        assert_eq!(s.quotes.len(), 2);
        assert_eq!(s.quotes[0].symbol, "NVDA");
        assert_eq!(s.quotes[0].change_pct, Some(3.77));
        assert_eq!(s.quotes[1].symbol, "AAPL");
        assert_eq!(s.quotes[1].change_pct, None);
        assert!(s.is_fresh(1_763_150_100.0, 900.0));
        assert!(!s.is_fresh(1_763_151_000.0, 900.0));
        // r157: 枠の鍵が無い version 1 は今どおり読め、枠は空
        assert_eq!(s.quotas_updated_at, None);
        assert!(s.quotas.is_empty());
        assert_eq!(s.quota_skipped, 0);
        assert!(!s.quotas_fresh(1_763_150_100.0, 1800.0));
    }

    #[test]
    fn r157_parse_quotas_and_skip_bad_entries() {
        let s = parse(
            r#"{"version":1,"written_at":1763150000.0,"updated_at":1763150000.0,"market_open":false,"session_day":"2026-11-13","quotes":[],
               "quotas_updated_at":1763150000.0,
               "quotas":[
                 {"source":"agy","pool":"gemini","window":"week","label":"Antigravity 通常 週","remaining_pct":90,"resets_at":1763600000.0},
                 {"source":"claude_code","pool":"claude","window":"5h","remaining_pct":15.4,"future_key":"ignored"},
                 {"source":"agy","pool":"gemini","window":"week","remaining_pct":10},
                 {"source":"other","pool":"x","window":"y","remaining_pct":10},
                 {"source":"agy","pool":"bad pool","window":"week","remaining_pct":10},
                 {"source":"agy","pool":"argon","window":"week","remaining_pct":101},
                 {"source":"agy","pool":"argon","window":"week","remaining_pct":"10"},
                 {"source":"agy","pool":"argon","window":"week"},
                 {"source":"agy","pool":"argon","window":"5h","label":"/Users/x/secret","remaining_pct":20,"resets_at":null},
                 "junk"
               ]}"#,
        )
        .unwrap();
        assert_eq!(s.quotas_updated_at, Some(1_763_150_000.0));
        assert_eq!(s.quotas.len(), 3);
        assert_eq!(s.quotas[0].id(), "agy:gemini:week");
        assert_eq!(s.quotas[0].label.as_deref(), Some("Antigravity 通常 週"));
        assert_eq!(s.quotas[0].remaining_pct, 90.0);
        assert_eq!(s.quotas[0].resets_at, Some(1_763_600_000.0));
        assert_eq!(s.quotas[1].id(), "claude_code:claude:5h");
        assert_eq!(s.quotas[1].label, None);
        assert_eq!(s.quotas[1].resets_at, None);
        // パスに見える label は使わない（識別子から作り直す）
        assert_eq!(s.quotas[2].id(), "agy:argon:5h");
        assert_eq!(s.quotas[2].label, None);
        // 重複 1・source 1・pool 1・範囲外 1・非数 1・欠け 1・オブジェクトでない 1
        assert_eq!(s.quota_skipped, 7);
        assert!(s.quotas_fresh(1_763_151_800.0, 1800.0));
        assert!(!s.quotas_fresh(1_763_151_801.0, 1800.0));
    }

    #[test]
    fn r157_bad_quota_shape_does_not_break_stock_parse() {
        let s = parse(
            r#"{"version":1,"written_at":1763150000.0,"updated_at":1763150000.0,"market_open":true,"session_day":"2026-11-13","quotes":[{"symbol":"NVDA","change_pct":3.2}],"quotas_updated_at":"soon","quotas":{"a":1}}"#,
        )
        .unwrap();
        assert_eq!(s.quotes.len(), 1);
        assert_eq!(s.quotas_updated_at, None);
        assert!(s.quotas.is_empty());
        assert_eq!(s.quota_skipped, 2);
    }

    #[test]
    fn parse_null_updated_at_is_not_fresh() {
        let s = parse(
            r#"{"version":1,"written_at":1763150000.0,"updated_at":null,"market_open":true,"session_day":"2026-11-13","quotes":[]}"#,
        )
        .unwrap();
        assert!(!s.is_fresh(1_763_150_010.0, 900.0));
    }

    #[test]
    fn parse_rejects_bad_json_and_old_version() {
        assert!(parse("{broken").is_err());
        assert!(parse(
            r#"{"version":0,"written_at":1763150000.0,"updated_at":1763150000.0,"market_open":true,"session_day":"2026-11-13","quotes":[]}"#
        )
        .unwrap_err()
        .contains("未対応の version"));
        assert!(parse(
            r#"{"version":2,"written_at":1763150000.0,"updated_at":1763150000.0,"market_open":true,"session_day":"2026-11-13","quotes":[]}"#
        )
        .unwrap_err()
        .contains("未対応の version"));
    }
}
