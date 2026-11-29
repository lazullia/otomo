//! 設定の JSON。`_` で始まる鍵は説明で読まない。
//!
//! ID は文字列で書く（Discord の ID は 2^53 を超えるので、JSON の数だと崩れる道具がある）。数でも受ける。
use desk_companion_bridge::cfg;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub enabled: bool,
    /// bot のトークンを置いたファイル。オーナーだけが読める（0600）こと。中身は記録に出さない
    pub token_file: String,
    pub guild_id: u64,
    pub owner_user_id: u64,
    /// 入ってよいボイスチャンネル。空ならサーバーのどれでも
    pub channel_ids: Vec<u64>,
    /// ほかの人がいても居座るボイスチャンネル（`channel_ids` に無くてもよい）。その間、companion は呼びかけを要る
    pub shared_channel_ids: Vec<u64>,
    /// チャットのテキストチャンネル（オーナーだけが見られる所）。オーナーが書いた文に相棒が文字で返す。None なら使わない
    pub chat_channel_id: Option<u64>,
    /// task-runner の報告の置き場（task-runner の `report_dir`）。None なら報告を書かない
    pub report_dir: Option<String>,
    /// 報告の全文を書くテキストチャンネル（オーナーだけが見られる所）
    pub report_channel_id: Option<u64>,
    /// 報告の件名と結末だけを書くテキストチャンネル（ほかの人も見る所。答えの中身は出さない）
    pub report_brief_channel_id: Option<u64>,
    /// companion が待つ Unix ソケット（companion の `--discord-audio`）
    pub socket: String,
    pub activity: Option<desk_companion_apps::config::Config>,
}

const KEYS: &[&str] = &["enabled", "token_file", "guild_id", "owner_user_id", "channel_ids", "shared_channel_ids", "chat_channel_id", "report_dir", "report_channel_id", "report_brief_channel_id", "socket", "activity"];

fn opt_id(v: &Value, k: &str) -> Result<Option<u64>, String> {
    match v.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => id(v, k).map(Some),
    }
}

fn id(v: &Value, k: &str) -> Result<u64, String> {
    match v.get(k) {
        Some(Value::String(s)) => s.trim().parse().map_err(|_| format!("{k} が ID でない")),
        Some(Value::Number(n)) => n.as_u64().ok_or_else(|| format!("{k} が ID でない")),
        Some(_) => Err(format!("{k} が ID でない")),
        None => Err(format!("{k} が要る")),
    }
}

fn ids(v: &Value, k: &str) -> Result<Vec<u64>, String> {
    match v.get(k) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| id(&serde_json::json!({ "c": x }), "c").map_err(|_| format!("{k} に ID でないもの")))
            .collect(),
        Some(_) => Err(format!("{k} は ID の並び")),
    }
}

pub fn parse(src: &str) -> Result<Config, String> {
    let v: Value = serde_json::from_str(src).map_err(|e| format!("JSON の誤り（{} 行目）", e.line()))?;
    let obj = v.as_object().ok_or("設定は JSON のオブジェクト")?;
    for k in obj.keys() {
        if !k.starts_with('_') && !KEYS.contains(&k.as_str()) {
            return Err(format!("知らない鍵: {k}"));
        }
    }
    let enabled = cfg::boolean(&v, "enabled", false)?;
    let token_file = cfg::text(&v, "token_file")?.ok_or("token_file が要る")?;
    let socket = cfg::text(&v, "socket")?.unwrap_or_else(|| "/tmp/desk-companion-discord.sock".into());
    let channel_ids = ids(&v, "channel_ids")?;
    let shared_channel_ids = ids(&v, "shared_channel_ids")?;
    let report_dir = cfg::text(&v, "report_dir")?;
    let report_channel_id = opt_id(&v, "report_channel_id")?;
    let report_brief_channel_id = opt_id(&v, "report_brief_channel_id")?;
    match (&report_dir, report_channel_id.or(report_brief_channel_id)) {
        (Some(d), _) if !d.starts_with('/') => return Err("report_dir は絶対パス".into()),
        (Some(_), None) => return Err("report_dir を書くなら report_channel_id か report_brief_channel_id も要る".into()),
        (None, Some(_)) => return Err("報告のチャンネルを書くなら report_dir も要る".into()),
        _ => {}
    }
    Ok(Config {
        enabled,
        token_file,
        guild_id: id(&v, "guild_id")?,
        owner_user_id: id(&v, "owner_user_id")?,
        channel_ids,
        shared_channel_ids,
        chat_channel_id: opt_id(&v, "chat_channel_id")?,
        report_dir,
        report_channel_id,
        report_brief_channel_id,
        socket,
        activity: crate::activity::parse_config(v.get("activity"))?,
    })
}

/// `--check-config` の表示（トークンのファイルは読まない）。
pub fn describe(c: &Config) -> Vec<String> {
    vec![
        format!("enabled: {}", c.enabled),
        format!("token_file: {}（読まない）", c.token_file),
        format!("guild_id: {}", c.guild_id),
        format!("owner_user_id: {}", c.owner_user_id),
        if c.channel_ids.is_empty() {
            "channel_ids: サーバーのどのボイスチャンネルでも".into()
        } else {
            format!("channel_ids: {:?}", c.channel_ids)
        },
        if c.shared_channel_ids.is_empty() {
            "shared_channel_ids: なし（ほかの人が来たら出る）".into()
        } else {
            format!("shared_channel_ids: {:?}（ほかの人がいても居座る。呼びかけが要る）", c.shared_channel_ids)
        },
        match c.chat_channel_id {
            None => "chat_channel_id: なし（チャットは使わない）".into(),
            Some(ch) => format!("chat_channel_id: {ch}（オーナーの書き込みに文字で返す。Message Content Intent が要る）"),
        },
        match &c.report_dir {
            None => "report_dir: なし（作業の報告は書かない）".into(),
            Some(d) => format!(
                "report_dir: {d}（全文 → {}・件名と結末だけ → {}）",
                c.report_channel_id.map(|x| x.to_string()).unwrap_or_else(|| "なし".into()),
                c.report_brief_channel_id.map(|x| x.to_string()).unwrap_or_else(|| "なし".into())
            ),
        },
        format!("socket: {}", c.socket),
        match &c.activity {
            None => "activity: なし（プレイ中などは見ない）".into(),
            Some(a) => format!(
                "activity: オーナーのプレイ中・視聴中を見て一言（{} 分から・外のイベントの口 {}。Presence Intent が要る）",
                (a.long_after_s / 60.0).round(),
                a.socket
            ),
        },
    ]
}

/// トークンを読む。ほかの人が読めるファイルは使わない（漏れたら bot を乗っ取られる）。
pub fn read_token(path: &str) -> Result<String, String> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(path).map_err(|e| format!("トークンのファイルが読めない（{}）", e.kind()))?;
    if meta.permissions().mode() & 0o077 != 0 {
        return Err("トークンのファイルをほかの人も読める。chmod 600 にする".into());
    }
    let t = std::fs::read_to_string(path).map_err(|e| format!("トークンのファイルが読めない（{}）", e.kind()))?;
    let t = t.trim().to_string();
    if t.is_empty() {
        return Err("トークンのファイルが空".into());
    }
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = r#"{"_comment":"x","enabled":true,"token_file":"/t","guild_id":"123456789012345678","owner_user_id":42,"channel_ids":["7",8],"shared_channel_ids":["9"],"chat_channel_id":"10"}"#;

    #[test]
    fn parses_ids_as_strings_or_numbers_and_defaults_socket() {
        let c = parse(OK).unwrap();
        assert!(c.enabled);
        assert_eq!(c.guild_id, 123456789012345678);
        assert_eq!(c.owner_user_id, 42);
        assert_eq!(c.channel_ids, vec![7, 8]);
        assert_eq!(c.shared_channel_ids, vec![9]);
        assert_eq!(c.chat_channel_id, Some(10));
        assert_eq!(parse(r#"{"token_file":"/t","guild_id":"1","owner_user_id":"1"}"#).unwrap().chat_channel_id, None);
        assert!(parse(r#"{"token_file":"/t","guild_id":"1","owner_user_id":"1","chat_channel_id":"x"}"#).is_err());
        assert!(parse(r#"{"token_file":"/t","guild_id":"1","owner_user_id":"1"}"#).unwrap().shared_channel_ids.is_empty());
        assert_eq!(c.socket, "/tmp/desk-companion-discord.sock");
        assert!(describe(&c).iter().any(|l| l.contains("読まない")));
        assert_eq!(c.activity, None);
    }

    #[test]
    fn activity_is_read_only_when_enabled() {
        let base = r#"{"token_file":"/t","guild_id":"1","owner_user_id":"1""#;
        let on = parse(&format!(r#"{base},"activity":{{"enabled":true,"long_after_min":90}}}}"#)).unwrap();
        let a = on.activity.as_ref().unwrap();
        assert_eq!(a.long_after_s, 5400.0);
        assert!(a.others);
        assert!(describe(&on).iter().any(|l| l.contains("Presence Intent")));
        assert_eq!(parse(&format!(r#"{base},"activity":{{"enabled":false}}}}"#)).unwrap().activity, None);
        assert!(parse(&format!(r#"{base},"activity":{{"enabled":true,"poll_s":1}}}}"#)).is_err());
    }

    #[test]
    fn errors() {
        assert!(parse("[]").is_err());
        assert!(parse(r#"{"token_file":"/t","guild_id":"1"}"#).unwrap_err().contains("owner_user_id"));
        assert!(parse(r#"{"token_file":"/t","guild_id":"x","owner_user_id":"1"}"#).is_err());
        assert!(parse(r#"{"token_file":"/t","guild_id":"1","owner_user_id":"1","channel":[]}"#).unwrap_err().contains("知らない鍵"));
        assert!(parse(r#"{"token_file":"/t","guild_id":"1","owner_user_id":"1","channel_ids":["a"]}"#).is_err());
        assert!(parse(r#"{"token_file":"/t","guild_id":"1","owner_user_id":"1","shared_channel_ids":"9"}"#).unwrap_err().contains("shared_channel_ids"));
        assert!(parse(r#"{"guild_id":"1","owner_user_id":"1"}"#).unwrap_err().contains("token_file"));
    }

    #[test]
    fn report_keys() {
        const B: &str = r#""token_file":"/t","guild_id":"1","owner_user_id":"1""#;
        let c = parse(&format!(r#"{{{B}}}"#)).unwrap();
        assert_eq!((c.report_dir, c.report_channel_id, c.report_brief_channel_id), (None, None, None));
        let c = parse(&format!(r#"{{{B},"report_dir":"/r","report_channel_id":"5","report_brief_channel_id":6}}"#)).unwrap();
        assert_eq!(c.report_dir.as_deref(), Some("/r"));
        assert_eq!((c.report_channel_id, c.report_brief_channel_id), (Some(5), Some(6)));
        assert!(describe(&c).iter().any(|l| l.contains("全文 → 5")));
        assert!(parse(&format!(r#"{{{B},"report_dir":"/r","report_brief_channel_id":"6"}}"#)).is_ok(), "片方だけでもよい");
        assert!(parse(&format!(r#"{{{B},"report_dir":"/r"}}"#)).is_err(), "チャンネルが要る");
        assert!(parse(&format!(r#"{{{B},"report_channel_id":"5"}}"#)).is_err(), "置き場が要る");
        assert!(parse(&format!(r#"{{{B},"report_dir":"r","report_channel_id":"5"}}"#)).is_err(), "絶対パス");
        assert!(parse(&format!(r#"{{{B},"report_dir":"/r","report_channel_id":"x"}}"#)).is_err());
    }

    #[test]
    fn token_file_must_be_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("dc-discord-tok-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("tok");
        std::fs::write(&p, " abc \n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_token(p.to_str().unwrap()).unwrap_err().contains("chmod 600"));
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read_token(p.to_str().unwrap()).unwrap(), "abc");
        std::fs::write(&p, "\n").unwrap();
        assert!(read_token(p.to_str().unwrap()).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
