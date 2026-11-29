//! r154: ticker-bridge の設定（JSON。cal-bridge / mail-bridge と同じ流儀: 知らない鍵はエラー、既定はオフ）。
use desk_companion_bridge::cfg::{boolean, num, text};
use serde_json::Value;

pub const DEFAULT_SOCKET: &str = "/tmp/desk-companion-ext.sock";
pub const DEFAULT_POLL_S: f64 = 60.0;
pub const DEFAULT_THRESHOLD_PCT: f64 = 3.0;
pub const DEFAULT_MAX_AGE_S: f64 = 900.0;
pub const DEFAULT_QUIET: &str = "22:00-07:00";
pub const DEFAULT_UTC_OFFSET_MIN: i64 = 540;
pub const DEFAULT_PRIORITY: &str = "normal";
pub const DEFAULT_PROMPT: &str =
    "相手が見ている株の銘柄が大きく動いたことを、銘柄名と上げ下げの幅だけ短く伝えてください。売買のすすめはしないでください。";
pub const DEFAULT_FALLBACK: &str = "{say}よ。大きく動いてるね。";
pub const DEFAULT_DIGEST_PROMPT: &str =
    "昨夜の株で大きく動いた銘柄と上げ下げの幅だけを短く伝えてください。売買のすすめはしないでください。";
pub const DEFAULT_DIGEST_FALLBACK: &str = "昨夜の株は、{say}よ。";

// r157: AI の利用枠（Antigravity / Claude Code）の残りが少ないときの一言（既定オフ）
pub const DEFAULT_QUOTA_THRESHOLD_PCT: f64 = 30.0;
pub const DEFAULT_QUOTA_REARM_MARGIN: f64 = 10.0;
pub const DEFAULT_QUOTA_MAX_AGE_S: f64 = 1800.0;
pub const DEFAULT_QUOTA_PROMPT: &str =
    "相手が使っているAIの利用枠の残りが少なくなったことを、どの枠かと残りの割合だけ短く伝えてください。買い足しや契約のすすめはしないでください。";
pub const DEFAULT_QUOTA_FALLBACK: &str = "{say}よ。";
pub const DEFAULT_QUOTA_DIGEST_PROMPT: &str =
    "夜のあいだに残りが少なくなったAIの利用枠を、どの枠かと残りの割合だけ短く伝えてください。買い足しや契約のすすめはしないでください。";
pub const DEFAULT_QUOTA_DIGEST_FALLBACK: &str = "枠の残りが少ないのは、{say}よ。";

/// r157: `quota` の入れ子。`enabled: false`（既定）なら枠は一切見ない。
#[derive(Debug, Clone, PartialEq)]
pub struct QuotaConfig {
    pub enabled: bool,
    /// 残量%がこれ以下なら少ない
    pub threshold_pct: f64,
    /// 残量が threshold_pct + rearm_margin 以上に戻ったら再武装
    pub rearm_margin: f64,
    /// `quotas_updated_at` の鮮度上限（秒。株の max_age_s とは別）
    pub max_age_s: f64,
    /// 無音明けにまとめ（`quota_digest`）を送るか
    pub digest: bool,
    pub priority: String,
    pub prompt: String,
    pub fallback: String,
    pub digest_prompt: String,
    pub digest_fallback: String,
}

impl Default for QuotaConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            threshold_pct: DEFAULT_QUOTA_THRESHOLD_PCT,
            rearm_margin: DEFAULT_QUOTA_REARM_MARGIN,
            max_age_s: DEFAULT_QUOTA_MAX_AGE_S,
            digest: true,
            priority: DEFAULT_PRIORITY.to_string(),
            prompt: DEFAULT_QUOTA_PROMPT.to_string(),
            fallback: DEFAULT_QUOTA_FALLBACK.to_string(),
            digest_prompt: DEFAULT_QUOTA_DIGEST_PROMPT.to_string(),
            digest_fallback: DEFAULT_QUOTA_DIGEST_FALLBACK.to_string(),
        }
    }
}

const QUOTA_KEYS: &[&str] = &[
    "enabled",
    "threshold_pct",
    "rearm_margin",
    "max_age_s",
    "digest",
    "priority",
    "prompt",
    "fallback",
    "digest_prompt",
    "digest_fallback",
];

/// `22:00-07:00` の形（分まで）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuietSpan {
    pub start_min: u32,
    pub end_min: u32,
}

impl QuietSpan {
    pub fn parse(s: &str) -> Option<Self> {
        let hm = |t: &str| {
            let t = t.trim();
            let (h, m) = t.split_once(':').unwrap_or((t, "0"));
            let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
            (h < 24 && m < 60).then_some(h * 60 + m)
        };
        let (a, b) = s.split_once('-')?;
        Some(Self {
            start_min: hm(a)?,
            end_min: hm(b)?,
        })
    }

    pub fn contains(&self, min_of_day: u32) -> bool {
        let (a, b, m) = (self.start_min, self.end_min, min_of_day);
        match a.cmp(&b) {
            std::cmp::Ordering::Equal => false,
            std::cmp::Ordering::Less => (a..b).contains(&m),
            std::cmp::Ordering::Greater => m >= a || m < b,
        }
    }

    pub fn is_quiet(&self, now_unix: f64, utc_offset_min: i64) -> bool {
        let sec = now_unix.floor() as i64 + utc_offset_min * 60;
        let min = (sec.rem_euclid(86_400) / 60) as u32;
        self.contains(min)
    }

    pub fn format(&self) -> String {
        format!(
            "{:02}:{:02}-{:02}:{:02}",
            self.start_min / 60,
            self.start_min % 60,
            self.end_min / 60,
            self.end_min % 60
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// 既定 false（オフ）。false なら何もしないで終わる
    pub enabled: bool,
    /// Tech Ticker が書くスナップショット JSON のパス（必須）
    pub snapshot_file: String,
    /// 本体の `--ext-events` の Unix ソケット
    pub socket: String,
    /// 読み直しの間隔（秒）
    pub poll_s: f64,
    /// 通知する騰落率のしきい値（|change_pct| >= threshold_pct）
    pub threshold_pct: f64,
    /// スナップショットの鮮度上限（秒）
    pub max_age_s: f64,
    /// 対象の銘柄一覧（None なら全銘柄）
    pub symbols: Option<Vec<String>>,
    /// 静かにする時間帯（地域時刻。None なら静かにしない）
    pub quiet: Option<QuietSpan>,
    /// 地域の時差（分。既定 540 = JST）
    pub utc_offset_min: i64,
    /// 発火済み・保留を覚える状態ファイル（0600。無ければメモリだけ）
    pub state_file: Option<String>,
    /// 無音明けにまとめ（`stock_digest`）を送るか
    pub digest: bool,
    /// 優先度（`low` / `normal` / `high`）
    pub priority: String,
    /// `stock_move` の prompt / fallback
    pub prompt: String,
    pub fallback: String,
    /// `stock_digest` の prompt / fallback
    pub digest_prompt: String,
    pub digest_fallback: String,
    /// r157: AI の利用枠の知らせ（既定オフ）
    pub quota: QuotaConfig,
    /// 確かめ用の時計
    pub clock_speed: f64,
    pub clock_start: Option<f64>,
}

const TOP_KEYS: &[&str] = &[
    "enabled",
    "snapshot_file",
    "socket",
    "poll_s",
    "threshold_pct",
    "max_age_s",
    "symbols",
    "quiet",
    "utc_offset_min",
    "state_file",
    "digest",
    "priority",
    "prompt",
    "fallback",
    "digest_prompt",
    "digest_fallback",
    "quota",
    "clock",
];

fn only(v: &Value, keys: &[&str], at: &str) -> Result<(), String> {
    let o = v
        .as_object()
        .ok_or_else(|| format!("{at}: オブジェクトで書いてください"))?;
    for k in o.keys() {
        if k.starts_with('_') || keys.contains(&k.as_str()) {
            continue;
        }
        let l = k.to_ascii_lowercase();
        if l.contains("token")
            || l.contains("secret")
            || l.contains("password")
            || l.contains("passwd")
            || l.contains("apikey")
            || l.contains("api_key")
            || l.contains("credential")
        {
            return Err(format!("{at}: 秘密情報は設定ファイルに書かないでください"));
        }
        return Err(format!("{at}: 知らない鍵 {k}"));
    }
    Ok(())
}

fn non_empty_text(v: &Value, k: &str) -> Result<Option<String>, String> {
    match text(v, k)? {
        None => Ok(None),
        Some(s) => {
            let t = s.trim();
            if t.is_empty() {
                Err(format!("{k} は空でない文字列で書いてください"))
            } else {
                Ok(Some(t.to_string()))
            }
        }
    }
}

fn parse_priority(v: &Value, at: &str) -> Result<String, String> {
    match non_empty_text(v, "priority")? {
        None => Ok(DEFAULT_PRIORITY.to_string()),
        Some(p) if matches!(p.as_str(), "low" | "normal" | "high") => Ok(p),
        Some(_) => Err(format!(
            "{at}priority は low / normal / high のどれかで書いてください"
        )),
    }
}

/// r157: `quota` の入れ子を読む（無ければ既定 = オフ）。
fn parse_quota(v: Option<&Value>) -> Result<QuotaConfig, String> {
    let d = QuotaConfig::default();
    let q = match v {
        None | Some(Value::Null) => return Ok(d),
        Some(q) => q,
    };
    only(q, QUOTA_KEYS, "quota")?;
    let threshold_pct = num(q, "threshold_pct", d.threshold_pct)?;
    if !threshold_pct.is_finite() || threshold_pct <= 0.0 || threshold_pct > 100.0 {
        return Err("quota.threshold_pct は 0 より大きく 100 以下で書いてください".into());
    }
    let rearm_margin = num(q, "rearm_margin", d.rearm_margin)?;
    if !rearm_margin.is_finite() || rearm_margin <= 0.0 {
        return Err("quota.rearm_margin は 0 より大きい数で書いてください".into());
    }
    let max_age_s = num(q, "max_age_s", d.max_age_s)?;
    if !max_age_s.is_finite() || max_age_s <= 0.0 {
        return Err("quota.max_age_s は 0 より大きい数で書いてください".into());
    }
    Ok(QuotaConfig {
        enabled: boolean(q, "enabled", d.enabled)?,
        threshold_pct,
        rearm_margin,
        max_age_s,
        digest: boolean(q, "digest", d.digest)?,
        priority: parse_priority(q, "quota.")?,
        prompt: non_empty_text(q, "prompt")?.unwrap_or(d.prompt),
        fallback: non_empty_text(q, "fallback")?.unwrap_or(d.fallback),
        digest_prompt: non_empty_text(q, "digest_prompt")?.unwrap_or(d.digest_prompt),
        digest_fallback: non_empty_text(q, "digest_fallback")?.unwrap_or(d.digest_fallback),
    })
}

pub fn parse(src: &str) -> Result<Config, String> {
    let v: Value =
        serde_json::from_str(src).map_err(|e| format!("設定の JSON が読めない: {e}"))?;
    only(&v, TOP_KEYS, "設定")?;

    let snapshot_file = non_empty_text(&v, "snapshot_file")?
        .ok_or_else(|| "snapshot_file（スナップショットのファイル）が要る".to_string())?;
    let socket = non_empty_text(&v, "socket")?.unwrap_or_else(|| DEFAULT_SOCKET.to_string());

    let poll_s = num(&v, "poll_s", DEFAULT_POLL_S)?;
    if !poll_s.is_finite() || poll_s < 1.0 {
        return Err("poll_s は 1 秒以上で書いてください".into());
    }

    let threshold_pct = num(&v, "threshold_pct", DEFAULT_THRESHOLD_PCT)?;
    if !threshold_pct.is_finite() || threshold_pct <= 0.0 {
        return Err("threshold_pct は 0 より大きい数で書いてください".into());
    }

    let max_age_s = num(&v, "max_age_s", DEFAULT_MAX_AGE_S)?;
    if !max_age_s.is_finite() || max_age_s <= 0.0 {
        return Err("max_age_s は 0 より大きい数で書いてください".into());
    }

    let symbols = match v.get("symbols") {
        None | Some(Value::Null) => None,
        Some(Value::Array(a)) => Some(
            a.iter()
                .map(|x| {
                    x.as_str()
                        .map(|s| s.trim().to_ascii_uppercase())
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| "symbols は空でない文字列の配列で書いてください".to_string())
                })
                .collect::<Result<Vec<_>, _>>()?,
        ),
        Some(_) => return Err("symbols は文字列の配列か null で書いてください".into()),
    };

    let quiet = match v.get("quiet") {
        None => Some(QuietSpan::parse(DEFAULT_QUIET).unwrap()),
        Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() || t.eq_ignore_ascii_case("off") {
                None
            } else {
                Some(
                    QuietSpan::parse(t)
                        .ok_or_else(|| "quiet は HH:MM-HH:MM の形で書いてください".to_string())?,
                )
            }
        }
        Some(_) => return Err("quiet は HH:MM-HH:MM の文字列か null で書いてください".into()),
    };

    let offset_f = num(&v, "utc_offset_min", DEFAULT_UTC_OFFSET_MIN as f64)?;
    if !offset_f.is_finite() || !(-720.0..=840.0).contains(&offset_f) {
        return Err("utc_offset_min は -720〜840 の範囲で書いてください".into());
    }
    let utc_offset_min = offset_f.round() as i64;

    let state_file = non_empty_text(&v, "state_file")?;
    let digest = boolean(&v, "digest", true)?;

    let priority = match non_empty_text(&v, "priority")? {
        None => DEFAULT_PRIORITY.to_string(),
        Some(p) if matches!(p.as_str(), "low" | "normal" | "high") => p,
        Some(_) => return Err("priority は low / normal / high のどれかで書いてください".into()),
    };

    let prompt = non_empty_text(&v, "prompt")?.unwrap_or_else(|| DEFAULT_PROMPT.to_string());
    let fallback = non_empty_text(&v, "fallback")?.unwrap_or_else(|| DEFAULT_FALLBACK.to_string());
    let digest_prompt =
        non_empty_text(&v, "digest_prompt")?.unwrap_or_else(|| DEFAULT_DIGEST_PROMPT.to_string());
    let digest_fallback = non_empty_text(&v, "digest_fallback")?
        .unwrap_or_else(|| DEFAULT_DIGEST_FALLBACK.to_string());

    let quota = parse_quota(v.get("quota"))?;

    let (mut clock_speed, mut clock_start) = (1.0, None);
    if let Some(c) = v.get("clock") {
        only(c, &["speed", "start_unix"], "clock")?;
        clock_speed = num(c, "speed", 1.0)?;
        if !clock_speed.is_finite() || clock_speed <= 0.0 {
            return Err("clock.speed は 0 より大きく書いてください".into());
        }
        clock_start = match c.get("start_unix") {
            None | Some(Value::Null) => None,
            Some(x) => Some(
                x.as_f64()
                    .filter(|n| n.is_finite())
                    .ok_or_else(|| "clock.start_unix は数で書いてください".to_string())?,
            ),
        };
    }

    Ok(Config {
        enabled: boolean(&v, "enabled", false)?,
        snapshot_file,
        socket,
        poll_s,
        threshold_pct,
        max_age_s,
        symbols,
        quiet,
        utc_offset_min,
        state_file,
        digest,
        priority,
        prompt,
        fallback,
        digest_prompt,
        digest_fallback,
        quota,
        clock_speed,
        clock_start,
    })
}

/// `--check-config` 用の説明行。
pub fn describe(c: &Config) -> Vec<String> {
    vec![
        format!("有効: {}（既定 false）", c.enabled),
        format!("スナップショット: {}", c.snapshot_file),
        format!("本体のソケット: {}", c.socket),
        format!(
            "確認間隔: {} 秒、しきい値: {}%、鮮度上限: {} 秒",
            c.poll_s, c.threshold_pct, c.max_age_s
        ),
        match &c.symbols {
            Some(s) => format!("対象銘柄: {} 件（指定あり）", s.len()),
            None => "対象銘柄: すべて".into(),
        },
        format!(
            "静かな時間: {}（時差 {} 分）、朝まとめ: {}、優先度: {}",
            c.quiet
                .map(|q| q.format())
                .unwrap_or_else(|| "なし".into()),
            c.utc_offset_min,
            if c.digest { "オン" } else { "オフ" },
            c.priority
        ),
        if c.quota.enabled {
            format!(
                "AI の利用枠: オン（しきい値 {}%、再武装 +{}%、鮮度上限 {} 秒、朝まとめ: {}、優先度: {}）",
                c.quota.threshold_pct,
                c.quota.rearm_margin,
                c.quota.max_age_s,
                if c.quota.digest { "オン" } else { "オフ" },
                c.quota.priority
            )
        } else {
            "AI の利用枠: オフ（既定）".into()
        },
        format!(
            "状態ファイル: {}",
            c.state_file.as_deref().unwrap_or("なし（メモリだけ）")
        ),
        format!(
            "時計: {} 倍{}",
            c.clock_speed,
            if c.clock_start.is_some() {
                "（開始を指定）"
            } else {
                ""
            }
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_overrides() {
        let c = parse(r#"{"snapshot_file":"/tmp/snap.json"}"#).unwrap();
        assert!(!c.enabled);
        assert_eq!(c.snapshot_file, "/tmp/snap.json");
        assert_eq!(c.socket, DEFAULT_SOCKET);
        assert_eq!(c.poll_s, 60.0);
        assert_eq!(c.threshold_pct, 3.0);
        assert_eq!(c.max_age_s, 900.0);
        assert_eq!(c.symbols, None);
        assert_eq!(c.quiet, QuietSpan::parse("22:00-07:00"));
        assert_eq!(c.utc_offset_min, 540);
        assert_eq!(c.state_file, None);
        assert!(c.digest);
        assert_eq!(c.priority, "normal");
        assert_eq!(c.prompt, DEFAULT_PROMPT);
        assert_eq!(c.fallback, DEFAULT_FALLBACK);
        assert_eq!(c.digest_prompt, DEFAULT_DIGEST_PROMPT);
        assert_eq!(c.digest_fallback, DEFAULT_DIGEST_FALLBACK);

        let full = parse(
            r#"{
                "_comment": "note",
                "enabled": true,
                "snapshot_file": "/tmp/s.json",
                "socket": "/tmp/custom.sock",
                "poll_s": 15,
                "threshold_pct": 2.5,
                "max_age_s": 300,
                "symbols": [" nvda ", "tsla"],
                "quiet": null,
                "utc_offset_min": 0,
                "state_file": "/tmp/state.json",
                "digest": false,
                "priority": "high",
                "prompt": "カスタム頼み",
                "fallback": "カスタム {value}",
                "digest_prompt": "まとめ頼み",
                "digest_fallback": "まとめ {value}"
            }"#,
        )
        .unwrap();
        assert!(full.enabled);
        assert_eq!(full.socket, "/tmp/custom.sock");
        assert_eq!(full.poll_s, 15.0);
        assert_eq!(full.threshold_pct, 2.5);
        assert_eq!(full.max_age_s, 300.0);
        assert_eq!(
            full.symbols,
            Some(vec!["NVDA".to_string(), "TSLA".to_string()])
        );
        assert_eq!(full.quiet, None);
        assert_eq!(full.utc_offset_min, 0);
        assert_eq!(full.state_file.as_deref(), Some("/tmp/state.json"));
        assert!(!full.digest);
        assert_eq!(full.priority, "high");
        assert_eq!(full.prompt, "カスタム頼み");
        assert_eq!(full.fallback, "カスタム {value}");
        assert_eq!(full.digest_prompt, "まとめ頼み");
        assert_eq!(full.digest_fallback, "まとめ {value}");
    }

    #[test]
    fn rejects_unknown_keys_and_bad_values() {
        assert!(parse("{}").unwrap_err().contains("snapshot_file"));
        assert!(
            parse(r#"{"snapshot_file":"/tmp/s.json","threshhold_pct":3}"#)
                .unwrap_err()
                .contains("知らない鍵")
        );
        assert!(
            parse(r#"{"snapshot_file":"/tmp/s.json","api_key":"secret"}"#)
                .unwrap_err()
                .contains("秘密情報")
        );
        assert!(parse(r#"{"snapshot_file":"/tmp/s.json","priority":"urgent"}"#).is_err());
        assert!(parse(r#"{"snapshot_file":"/tmp/s.json","quiet":"25:00-07:00"}"#).is_err());
        assert!(parse(r#"{"snapshot_file":"/tmp/s.json","poll_s":0}"#).is_err());
        assert!(parse(r#"{"snapshot_file":"/tmp/s.json","threshold_pct":0}"#).is_err());
        assert!(parse(r#"{"snapshot_file":"/tmp/s.json","state_file":""}"#).is_err());
    }

    #[test]
    fn r157_quota_defaults_off_and_overrides() {
        let c = parse(r#"{"snapshot_file":"/tmp/snap.json"}"#).unwrap();
        assert_eq!(c.quota, QuotaConfig::default());
        assert!(!c.quota.enabled);
        assert_eq!(c.quota.threshold_pct, 30.0);
        assert_eq!(c.quota.rearm_margin, 10.0);
        assert_eq!(c.quota.max_age_s, 1800.0);
        assert!(c.quota.digest);
        assert_eq!(c.quota.priority, "normal");
        assert_eq!(c.quota.fallback, "{say}よ。");
        assert_eq!(c.quota.digest_fallback, "枠の残りが少ないのは、{say}よ。");
        // 株の既定は変わらない
        assert_eq!(c.threshold_pct, 3.0);
        assert_eq!(c.max_age_s, 900.0);
        assert_eq!(c.quiet, QuietSpan::parse("22:00-07:00"));
        assert!(describe(&c)
            .iter()
            .any(|l| l == "AI の利用枠: オフ（既定）"));
        // 空の入れ子も既定
        assert_eq!(
            parse(r#"{"snapshot_file":"/tmp/s.json","quota":{}}"#)
                .unwrap()
                .quota,
            QuotaConfig::default()
        );

        let full = parse(
            r#"{"snapshot_file":"/tmp/s.json","quota":{
                "_comment":"note","enabled":true,"threshold_pct":20,"rearm_margin":5,
                "max_age_s":600,"digest":false,"priority":"low","prompt":"枠頼み",
                "fallback":"枠 {value}","digest_prompt":"枠まとめ頼み","digest_fallback":"枠まとめ {say}"}}"#,
        )
        .unwrap();
        let q = &full.quota;
        assert!(q.enabled);
        assert_eq!(q.threshold_pct, 20.0);
        assert_eq!(q.rearm_margin, 5.0);
        assert_eq!(q.max_age_s, 600.0);
        assert!(!q.digest);
        assert_eq!(q.priority, "low");
        assert_eq!(q.prompt, "枠頼み");
        assert_eq!(q.fallback, "枠 {value}");
        assert_eq!(q.digest_prompt, "枠まとめ頼み");
        assert_eq!(q.digest_fallback, "枠まとめ {say}");
        // 株の priority は別
        assert_eq!(full.priority, "normal");
    }

    #[test]
    fn r157_example_json_parses_with_quota_off() {
        let c = parse(include_str!("../ticker-bridge.example.json")).unwrap();
        assert!(!c.enabled);
        assert_eq!(c.quota, QuotaConfig::default());
        assert_eq!(c.threshold_pct, DEFAULT_THRESHOLD_PCT);
        assert_eq!(c.prompt, DEFAULT_PROMPT);
    }

    #[test]
    fn r157_quota_rejects_unknown_keys_and_bad_values() {
        let bad = |q: &str| parse(&format!(r#"{{"snapshot_file":"/tmp/s.json","quota":{q}}}"#));
        assert!(bad(r#"{"enable":true}"#)
            .unwrap_err()
            .contains("知らない鍵"));
        assert!(bad(r#"{"token":"x"}"#).unwrap_err().contains("秘密情報"));
        assert!(bad(r#"[]"#).is_err());
        assert!(bad(r#"{"threshold_pct":0}"#).is_err());
        assert!(bad(r#"{"threshold_pct":101}"#).is_err());
        assert!(bad(r#"{"rearm_margin":0}"#).is_err());
        assert!(bad(r#"{"max_age_s":-1}"#).is_err());
        assert!(bad(r#"{"priority":"urgent"}"#).is_err());
        assert!(bad(r#"{"fallback":""}"#).is_err());
        assert!(bad(r#"{"enabled":"yes"}"#).is_err());
    }
}
