//! r42: mail-bridge の設定（JSON。ha-bridge・cal-bridge と同じ流儀: 知らない鍵はエラー、既定はオフ）。
//! メールのパスワード・トークン・サーバーの URL は設定ファイルに書かない（この試作はローカルの .eml / Maildir だけを読む）。
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct Sender {
    /// `name@example.com`（アドレス）か `@example.com` / `example.com`（ドメイン。サブドメインも含む）
    pub pattern: String,
    /// 呼び名（無ければ表示名を整えて使う）
    pub alias: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Notify {
    pub senders: Vec<Sender>,
    /// X-Gmail-Labels などのラベル（小文字で比べる）
    pub labels: Vec<String>,
    /// Importance: high / X-Priority: 1・2 を「重要」とみなす
    pub importance_header: bool,
    /// 件名・本文のキーワード（一致したことだけを使う。語そのものは出さない）
    pub keywords: Vec<String>,
    /// 同じ送り主の知らせの間隔（分）
    pub min_interval_min: f64,
    pub max_per_day: u32,
    pub priority: String,
    /// 怪しい点数がこれを超えるか、認証が失敗（AUTH_DMARC_FAIL / AUTH_FAIL）なら、怪しい知らせに届かなくても通常の知らせは出さない
    pub max_doubt_score: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Suspicious {
    pub enabled: bool,
    /// 点数がこれ以上、かつ強い信号の種類が `min_strong` 以上で「怪しい」
    pub threshold: u32,
    pub min_strong: u32,
    /// この重み以上を「強い信号」とみなす
    pub strong_weight: u32,
    pub max_per_day: u32,
    /// 同じ送り主ドメインの怪しい知らせの間隔（分）
    pub domain_window_min: f64,
    /// 怪しいと判断した送り主の通常の知らせを止める時間（時間）
    pub sender_block_h: f64,
    pub priority: String,
    pub weights: BTreeMap<String, u32>,
    /// 認証が通っていればこのドメイン（組織ドメイン）は怪しい扱いにしない
    pub trusted_domains: Vec<String>,
    /// 計測用リンク（メルマガ）とみなして表示文字との食い違いを数えないドメイン
    pub tracking_domains: Vec<String>,
    pub shorteners: Vec<String>,
    pub urgent_words: Vec<String>,
    pub credential_words: Vec<String>,
    pub generic_greetings: Vec<String>,
    pub dangerous_ext: Vec<String>,
}

/// r43: 取り口（既定はローカルの .eml / Maildir）
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Local,
    Imap(crate::imap::ImapCfg),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub enabled: bool,
    pub source: Source,
    pub socket: String,
    /// .eml を置くフォルダか Maildir（new/・cur/ があれば Maildir として読む）
    pub dirs: Vec<String>,
    pub scan_s: f64,
    /// 起動時にあったメールも知らせる（既定 false: 既読扱い）
    pub notify_existing: bool,
    pub max_bytes: u64,
    pub notify: Notify,
    pub suspicious: Suspicious,
}

/// (理由コード, 既定の重み)
pub const DEFAULT_WEIGHTS: &[(&str, u32)] = &[
    ("FROM_NAME_DOMAIN", 3),
    ("REPLY_TO_MISMATCH", 2),
    ("RETURN_PATH_MISMATCH", 1),
    ("AUTH_DMARC_FAIL", 3),
    ("AUTH_FAIL", 2),
    ("AUTH_SOFTFAIL", 1),
    ("AUTH_NONE", 1),
    ("LINK_TEXT_MISMATCH", 3),
    ("LINK_IP", 3),
    ("LINK_AT", 3),
    ("LINK_PUNYCODE", 2),
    ("LINK_NON_ASCII", 2),
    ("LINK_SHORTENER", 1),
    ("LINK_HTTP", 1),
    ("URGENT", 1),
    ("URGENT_MANY", 2),
    ("CREDENTIAL", 2),
    ("ATTACH_DANGEROUS", 3),
    ("ATTACH_DOUBLE_EXT", 2),
    ("GENERIC_GREETING", 1),
    ("NO_TO", 1),
];

fn sv(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

impl Default for Suspicious {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold: 7,
            min_strong: 2,
            strong_weight: 3,
            max_per_day: 3,
            domain_window_min: 360.0,
            sender_block_h: 24.0,
            priority: "normal".into(),
            weights: DEFAULT_WEIGHTS
                .iter()
                .map(|(k, w)| (k.to_string(), *w))
                .collect(),
            trusted_domains: vec![],
            tracking_domains: vec![],
            // 広く知られた短縮 URL のホスト名（判定用。見本のメールには使わない）
            shorteners: sv(&[
                "bit.ly",
                "tinyurl.com",
                "t.co",
                "goo.gl",
                "is.gd",
                "ow.ly",
                "buff.ly",
                "cutt.ly",
            ]),
            // 「重要」「お知らせ」は正規の会社もよく使うので既定には入れない
            urgent_words: sv(&[
                "至急",
                "緊急",
                "本日中",
                "24時間以内",
                "アカウントが停止",
                "アカウントを停止",
                "利用停止",
                "凍結",
                "法的措置",
                "異常なログイン",
                "不正なアクセス",
                "urgent",
                "immediately",
                "suspended",
                "within 24 hours",
                "final notice",
                "legal action",
                "unusual sign-in",
            ]),
            credential_words: sv(&[
                "パスワードを入力",
                "パスワードの再設定",
                "暗証番号",
                "本人確認",
                "カード番号",
                "セキュリティコード",
                "ログインして確認",
                "verify your account",
                "confirm your password",
                "enter your password",
                "update your payment",
                "security code",
            ]),
            generic_greetings: sv(&[
                "お客様各位",
                "お客様へ",
                "会員様",
                "dear customer",
                "dear user",
                "dear member",
                "dear valued",
            ]),
            dangerous_ext: sv(&[
                "exe", "scr", "com", "bat", "cmd", "pif", "js", "jse", "vbs", "vbe", "wsf", "hta",
                "msi", "jar", "ps1", "lnk", "iso", "img", "vhd", "docm", "xlsm", "pptm", "html",
                "htm", "svg",
            ]),
        }
    }
}

pub(crate) fn only(v: &Value, keys: &[&str], at: &str) -> Result<(), String> {
    let o = v
        .as_object()
        .ok_or_else(|| format!("{at}: オブジェクトで書いてください"))?;
    for k in o.keys() {
        if !keys.contains(&k.as_str()) {
            let l = k.to_ascii_lowercase();
            if [
                "token",
                "secret",
                "password",
                "passwd",
                "oauth",
                "imap",
                "server",
                "url",
                "user",
                "credential",
            ]
            .iter()
            .any(|w| l.contains(w))
            {
                return Err(format!(
                    "{at}: メールのパスワード・トークン・サーバーは設定ファイルに書かないでください（この試作はローカルのファイルだけを読みます）"
                ));
            }
            return Err(format!("{at}: 知らない鍵 {k}"));
        }
    }
    Ok(())
}
pub(crate) fn num(v: &Value, k: &str, d: f64) -> Result<f64, String> {
    match v.get(k) {
        None => Ok(d),
        Some(x) => x
            .as_f64()
            .filter(|x| *x >= 0.0)
            .ok_or_else(|| format!("{k} は 0 以上の数で書いてください")),
    }
}
pub(crate) fn int(v: &Value, k: &str, d: u32) -> Result<u32, String> {
    match v.get(k) {
        None => Ok(d),
        Some(x) => x
            .as_u64()
            .and_then(|x| u32::try_from(x).ok())
            .ok_or_else(|| format!("{k} は 0 以上の整数で書いてください")),
    }
}
pub(crate) fn boolean(v: &Value, k: &str, d: bool) -> Result<bool, String> {
    match v.get(k) {
        None => Ok(d),
        Some(x) => x
            .as_bool()
            .ok_or_else(|| format!("{k} は true / false で書いてください")),
    }
}
fn strs(v: &Value, k: &str, d: Vec<String>) -> Result<Vec<String>, String> {
    match v.get(k) {
        None => Ok(d),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                x.as_str()
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| format!("{k} は空でない文字列の配列で書いてください"))
            })
            .collect(),
        Some(_) => Err(format!("{k} は文字列の配列で書いてください")),
    }
}
fn prio(v: &Value, k: &str) -> Result<String, String> {
    match v.get(k) {
        None => Ok("normal".into()),
        Some(x) => match x.as_str() {
            Some(p @ ("low" | "normal" | "high")) => Ok(p.into()),
            _ => Err(format!("{k} は low / normal / high のどれか")),
        },
    }
}

pub fn parse(src: &str) -> Result<Config, String> {
    let v: Value = serde_json::from_str(src)
        .map_err(|e| format!("JSON として読めない（{} 行目）", e.line()))?;
    only(
        &v,
        &[
            "enabled",
            "socket",
            "source",
            "dirs",
            "scan_s",
            "notify_existing",
            "max_bytes",
            "notify",
            "suspicious",
            "_comment",
        ],
        "全体",
    )?;
    let socket = v
        .get("socket")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let enabled = boolean(&v, "enabled", false)?;
    let dirs: Vec<String> = match v.get("dirs") {
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                x.as_str()
                    .map(str::to_string)
                    .ok_or("dirs は文字列の配列".to_string())
            })
            .collect::<Result<_, _>>()?,
        None => vec![],
        _ => return Err("dirs は文字列の配列".into()),
    };
    let source = match v.get("source") {
        None => Source::Local,
        Some(s) => match s.get("type").and_then(Value::as_str) {
            Some("local") => {
                only(s, &["type", "_comment"], "source")?;
                Source::Local
            }
            Some("imap") => Source::Imap(crate::imap::parse_cfg(s)?),
            _ => return Err("source.type は local か imap".into()),
        },
    };
    if enabled && (socket.is_empty() || (source == Source::Local && dirs.is_empty())) {
        return Err("enabled: true なら socket と（local なら）dirs が要ります".into());
    }
    let scan_s = num(&v, "scan_s", 30.0)?;
    if scan_s < 1.0 {
        return Err("scan_s は 1 秒以上".into());
    }
    let empty = Value::Object(Default::default());
    let n = v.get("notify").unwrap_or(&empty);
    only(
        n,
        &[
            "senders",
            "labels",
            "importance_header",
            "keywords",
            "min_interval_min",
            "max_per_day",
            "priority",
            "max_doubt_score",
            "_comment",
        ],
        "notify",
    )?;
    let mut senders = Vec::new();
    if let Some(a) = n.get("senders") {
        let a = a.as_array().ok_or("notify.senders は配列")?;
        for (i, s) in a.iter().enumerate() {
            let at = format!("notify.senders[{i}]");
            only(s, &["match", "alias"], &at)?;
            let p = s
                .get("match")
                .and_then(Value::as_str)
                .map(|x| x.trim().to_ascii_lowercase())
                .filter(|x| x.contains('.'))
                .ok_or_else(|| format!("{at}.match はアドレスかドメイン"))?;
            let alias = match s.get("alias") {
                None => None,
                Some(x) => Some(
                    x.as_str()
                        .map(crate::sanitize::name)
                        .filter(|x| !x.is_empty())
                        .ok_or_else(|| format!("{at}.alias は空でない文字列"))?,
                ),
            };
            senders.push(Sender { pattern: p, alias });
        }
    }
    let notify = Notify {
        senders,
        labels: strs(n, "labels", vec![])?,
        importance_header: boolean(n, "importance_header", false)?,
        keywords: strs(n, "keywords", vec![])?,
        min_interval_min: num(n, "min_interval_min", 10.0)?,
        max_per_day: int(n, "max_per_day", 30)?,
        priority: prio(n, "priority")?,
        max_doubt_score: int(n, "max_doubt_score", 4)?,
    };
    let s = v.get("suspicious").unwrap_or(&empty);
    only(
        s,
        &[
            "enabled",
            "threshold",
            "min_strong",
            "strong_weight",
            "max_per_day",
            "domain_window_min",
            "sender_block_h",
            "priority",
            "weights",
            "trusted_domains",
            "tracking_domains",
            "shorteners",
            "urgent_words",
            "credential_words",
            "generic_greetings",
            "dangerous_ext",
            "_comment",
        ],
        "suspicious",
    )?;
    let d = Suspicious::default();
    let mut weights = d.weights.clone();
    if let Some(w) = s.get("weights") {
        let o = w.as_object().ok_or("suspicious.weights はオブジェクト")?;
        for (k, x) in o {
            if !weights.contains_key(k) {
                return Err(format!("suspicious.weights: 知らない理由コード {k}"));
            }
            let x = x
                .as_u64()
                .filter(|x| *x <= 10)
                .ok_or_else(|| format!("suspicious.weights.{k} は 0〜10 の整数"))?;
            weights.insert(k.clone(), x as u32);
        }
    }
    let susp = Suspicious {
        enabled: boolean(s, "enabled", d.enabled)?,
        threshold: int(s, "threshold", d.threshold)?.max(1),
        min_strong: int(s, "min_strong", d.min_strong)?,
        strong_weight: int(s, "strong_weight", d.strong_weight)?.max(1),
        max_per_day: int(s, "max_per_day", d.max_per_day)?,
        domain_window_min: num(s, "domain_window_min", d.domain_window_min)?,
        sender_block_h: num(s, "sender_block_h", d.sender_block_h)?,
        priority: prio(s, "priority")?,
        weights,
        trusted_domains: strs(s, "trusted_domains", d.trusted_domains)?,
        tracking_domains: strs(s, "tracking_domains", d.tracking_domains)?,
        shorteners: strs(s, "shorteners", d.shorteners)?,
        urgent_words: strs(s, "urgent_words", d.urgent_words)?,
        credential_words: strs(s, "credential_words", d.credential_words)?,
        generic_greetings: strs(s, "generic_greetings", d.generic_greetings)?,
        dangerous_ext: strs(s, "dangerous_ext", d.dangerous_ext)?,
    };
    Ok(Config {
        enabled,
        source,
        socket,
        dirs,
        scan_s,
        notify_existing: boolean(&v, "notify_existing", false)?,
        max_bytes: num(&v, "max_bytes", 10.0 * 1024.0 * 1024.0)? as u64,
        notify,
        suspicious: susp,
    })
}

/// `--check-config` 用。数だけ（アドレス・呼び名・キーワード・パスは出さない）
pub fn describe(c: &Config) -> Vec<String> {
    let s = &c.suspicious;
    vec![
        format!("有効: {}", if c.enabled { "はい" } else { "いいえ（enabled: false）" }),
        match &c.source {
            Source::Local => format!(
                "取り口: ローカル（読むフォルダ {} 個、間隔 {} 秒）、起動時のメールを知らせる: {}",
                c.dirs.len(),
                c.scan_s,
                c.notify_existing
            ),
            Source::Imap(i) => format!("{}、起動時のメールを知らせる: {}", crate::imap::describe(i), c.notify_existing),
        },
        format!(
            "知らせる送り主: {} 件（呼び名あり {} 件）、ラベル {} 件、キーワード {} 件、重要ヘッダ: {}",
            c.notify.senders.len(),
            c.notify.senders.iter().filter(|x| x.alias.is_some()).count(),
            c.notify.labels.len(),
            c.notify.keywords.len(),
            c.notify.importance_header
        ),
        format!(
            "知らせの上限: 同じ送り主は {} 分あける、1 日 {} 回、priority {}、怪しさ {} 点を超えるか認証の失敗なら通常の知らせは出さない",
            c.notify.min_interval_min, c.notify.max_per_day, c.notify.priority, c.notify.max_doubt_score
        ),
        format!(
            "怪しいメール: {}、しきい値 {} 点・強い信号 {} 種類以上（重み {} 以上が強い）、1 日 {} 回、同じドメインは {} 分あける、priority {}",
            if s.enabled { "知らせる" } else { "知らせない" },
            s.threshold,
            s.min_strong,
            s.strong_weight,
            s.max_per_day,
            s.domain_window_min,
            s.priority
        ),
        format!(
            "怪しさの語・一覧: 急がせる語 {}、資格情報の語 {}、宛名なしの語 {}、危ない拡張子 {}、短縮 URL {}、信頼ドメイン {}、計測リンクのドメイン {}",
            s.urgent_words.len(),
            s.credential_words.len(),
            s.generic_greetings.len(),
            s.dangerous_ext.len(),
            s.shorteners.len(),
            s.trusted_domains.len(),
            s.tracking_domains.len()
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_off_and_rejects_secrets() {
        let c = parse("{}").unwrap();
        assert!(!c.enabled);
        assert_eq!(c.suspicious.threshold, 7);
        assert!(parse(r#"{"password":"x"}"#)
            .unwrap_err()
            .contains("書かないで"));
        assert!(parse(r#"{"imap_server":"x"}"#)
            .unwrap_err()
            .contains("書かないで"));
        assert!(parse(r#"{"notify":{"oauth_token":"x"}}"#)
            .unwrap_err()
            .contains("書かないで"));
        assert!(parse(r#"{"foo":1}"#).unwrap_err().contains("知らない鍵"));
        assert!(parse(r#"{"suspicious":{"weights":{"NOPE":1}}}"#).is_err());
        assert!(parse(r#"{"enabled":true}"#).is_err());
        let c = parse(
            r#"{"notify":{"senders":[{"match":"Friend@Example.com","alias":"「たろう」"}]}}"#,
        )
        .unwrap();
        assert_eq!(c.notify.senders[0].pattern, "friend@example.com");
        assert_eq!(c.notify.senders[0].alias.as_deref(), Some("たろう"));
        let d = describe(&c).join("\n");
        assert!(!d.contains("friend") && !d.contains("たろう"));
    }
}
