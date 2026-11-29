//! r41: cal-bridge の設定（JSON。ha-bridge と同じ流儀: 知らない鍵はエラー、既定はオフ）。
//! URL・トークンは設定ファイルに書かない（環境変数 `CAL_ICS_URL` か、リポジトリの外の 0600 のファイル）。
use crate::agenda::Agenda;
use crate::rules::{InMeeting, PreEvent};
use desk_companion_bridge::cfg::{boolean, num, text};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// ローカルの .ics
    File(String),
    /// 秘密の URL を環境変数から（既定 `CAL_ICS_URL`）
    UrlEnv(String),
    /// 秘密の URL をファイルから（リポジトリの外。0600 でなければ警告）
    UrlFile(String),
}

impl Source {
    /// 記録・`--check-config` 用（URL は出さない）
    pub fn describe(&self) -> String {
        match self {
            Source::File(p) => format!("ICS ファイル {p}"),
            Source::UrlEnv(k) => format!("URL（環境変数 {k}。中身は出さない）"),
            Source::UrlFile(p) => format!("URL（ファイル {p}。中身は出さない）"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// 既定 false（オフ）。false なら何もしないで終わる
    pub enabled: bool,
    /// 本体の `--ext-events` の Unix ソケット
    pub socket: String,
    pub source: Source,
    /// 読み直しの間隔（秒、時計の秒）
    pub reload_s: f64,
    /// floating・TZID の時刻のずれ（分。既定 540 = JST）
    pub utc_offset_min: i64,
    /// 固定のずれとして扱ってよい TZID の名前（ほかは警告して飛ばす）
    pub tzids: Vec<String>,
    /// URL のとき呼ぶ curl（既定 "curl"。確かめ用に差し替えられる）
    pub curl: String,
    pub clock_speed: f64,
    pub clock_start: Option<f64>,
    pub pre: PreEvent,
    pub meeting: InMeeting,
    /// r103: 今日の予定の書き出し（無ければ書かない）
    pub agenda: Option<Agenda>,
}

fn only(v: &Value, keys: &[&str], at: &str) -> Result<(), String> {
    let o = v
        .as_object()
        .ok_or_else(|| format!("{at}: オブジェクトで書いてください"))?;
    for k in o.keys() {
        if !keys.contains(&k.as_str()) {
            let l = k.to_ascii_lowercase();
            if l.contains("token") || l == "url" || l.contains("secret") || l.contains("password") {
                return Err(format!(
                    "{at}: URL・トークンは設定ファイルに書かないでください（環境変数 CAL_ICS_URL か url_file）"
                ));
            }
            return Err(format!("{at}: 知らない鍵 {k}"));
        }
    }
    Ok(())
}

pub fn parse(src: &str) -> Result<Config, String> {
    let v: Value = serde_json::from_str(src).map_err(|e| format!("設定の JSON が読めない: {e}"))?;
    only(
        &v,
        &[
            "_comment",
            "enabled",
            "socket",
            "source",
            "reload_s",
            "utc_offset_min",
            "tzids",
            "curl",
            "clock",
            "pre_event",
            "in_meeting",
            "agenda",
        ],
        "設定",
    )?;
    let s = v
        .get("source")
        .ok_or("source が要る（ics_file・url_env・url_file のどれか 1 つ）")?;
    only(s, &["ics_file", "url_env", "url_file"], "source")?;
    let srcs: Vec<Source> = [
        text(s, "ics_file")?.map(Source::File),
        text(s, "url_env")?.map(Source::UrlEnv),
        text(s, "url_file")?.map(Source::UrlFile),
    ]
    .into_iter()
    .flatten()
    .collect();
    if srcs.len() != 1 {
        return Err(
            "source には ics_file・url_env・url_file のどれか 1 つだけを書いてください".into(),
        );
    }
    let mut pre = PreEvent::default();
    if let Some(p) = v.get("pre_event") {
        only(
            p,
            &[
                "_comment",
                "enabled",
                "entity",
                "lead_min",
                "lead_min_list",
                "grace_s",
                "include_title",
                "min_gap_min",
                "priority",
                "prompt",
                "prompt_title",
                "fallback",
                "fallback_title",
            ],
            "pre_event",
        )?;
        pre.enabled = boolean(p, "enabled", true)?;
        if let Some(e) = text(p, "entity")? {
            pre.entity = e;
        }
        let one = num(p, "lead_min", 10.0)?;
        pre.leads_min = match p.get("lead_min_list") {
            Some(Value::Array(a)) => a
                .iter()
                .map(|x| {
                    x.as_u64()
                        .map(|n| n as u32)
                        .ok_or("lead_min_list は分の整数の並び")
                })
                .collect::<Result<_, _>>()?,
            Some(_) => return Err("lead_min_list は分の整数の並び".into()),
            None => vec![one as u32],
        };
        if pre.leads_min.is_empty() || pre.leads_min.iter().any(|m| *m == 0 || *m > 24 * 60) {
            return Err("pre_event: 何分前は 1〜1440 分".into());
        }
        pre.grace_s = num(p, "grace_s", 90.0)? as i64;
        pre.include_title = boolean(p, "include_title", false)?;
        pre.min_gap_min = num(p, "min_gap_min", 5.0)? as u32;
        if let Some(x) = text(p, "priority")? {
            if !["low", "normal", "high"].contains(&x.as_str()) {
                return Err("pre_event: priority は low・normal・high".into());
            }
            pre.priority = x;
        }
        for (k, slot) in [
            ("prompt", &mut pre.prompt),
            ("prompt_title", &mut pre.prompt_title),
            ("fallback", &mut pre.fallback),
            ("fallback_title", &mut pre.fallback_title),
        ] {
            if let Some(x) = text(p, k)? {
                *slot = x;
            }
        }
        if !pre.fallback.contains("{min}") {
            return Err("pre_event: fallback には {min}（何分前）を入れてください".into());
        }
    }
    let mut meeting = InMeeting::default();
    if let Some(m) = v.get("in_meeting") {
        only(m, &["_comment", "enabled", "entity"], "in_meeting")?;
        meeting.enabled = boolean(m, "enabled", false)?;
        if let Some(e) = text(m, "entity")? {
            meeting.entity = e;
        }
    }
    let agenda = match v.get("agenda") {
        None => None,
        Some(a) => {
            only(
                a,
                &["_comment", "enabled", "file", "include_title"],
                "agenda",
            )?;
            if boolean(a, "enabled", true)? {
                Some(Agenda {
                    file: text(a, "file")?.ok_or("agenda.file（書き出すファイル）が要る")?,
                    include_title: boolean(a, "include_title", true)?,
                })
            } else {
                None
            }
        }
    };
    let (mut speed, mut start) = (1.0, None);
    if let Some(c) = v.get("clock") {
        only(c, &["_comment", "speed", "start_unix"], "clock")?;
        speed = num(c, "speed", 1.0)?;
        start = c.get("start_unix").and_then(|x| x.as_f64());
        if speed <= 0.0 {
            return Err("clock.speed は 0 より大きく".into());
        }
    }
    let tzids = match v.get("tzids") {
        None => vec!["Asia/Tokyo".to_string(), "Japan".to_string()],
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| x.as_str().map(String::from).ok_or("tzids は文字列の並び"))
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("tzids は文字列の並び".into()),
    };
    let reload_s = num(&v, "reload_s", 300.0)?;
    if reload_s < 10.0 {
        return Err("reload_s は 10 秒以上（取りに行きすぎない）".into());
    }
    Ok(Config {
        enabled: boolean(&v, "enabled", false)?,
        socket: text(&v, "socket")?.ok_or("socket（本体の --ext-events）が要る")?,
        source: srcs.into_iter().next().unwrap(),
        reload_s,
        utc_offset_min: num(&v, "utc_offset_min", 540.0)? as i64,
        tzids,
        curl: text(&v, "curl")?.unwrap_or_else(|| "curl".into()),
        clock_speed: speed,
        clock_start: start,
        pre,
        meeting,
        agenda,
    })
}

/// `--check-config` の表示（URL・予定名は出さない）。
pub fn describe(c: &Config) -> Vec<String> {
    vec![
        format!("有効: {}（既定 false）", c.enabled),
        format!("本体のソケット: {}", c.socket),
        format!("予定の取り元: {}、読み直し {} 秒", c.source.describe(), c.reload_s),
        format!("時刻のずれ: {} 分、固定のずれとして読む TZID: {:?}", c.utc_offset_min, c.tzids),
        format!(
            "予定の前の一言: {}、{:?} 分前、grace {} 秒、予定名を渡す {}、続けての予定 {} 分、優先度 {}",
            if c.pre.enabled { "オン" } else { "オフ" },
            c.pre.leads_min,
            c.pre.grace_s,
            c.pre.include_title,
            c.pre.min_gap_min,
            c.pre.priority
        ),
        format!("予定の時間帯（context）: {}", if c.meeting.enabled { "オン" } else { "オフ" }),
        match &c.agenda {
            Some(a) => format!("今日の予定の書き出し: {}（予定名 {}）", a.file, if a.include_title { "あり" } else { "なし" }),
            None => "今日の予定の書き出し: なし".into(),
        },
        format!("時計: {} 倍{}", c.clock_speed, if c.clock_start.is_some() { "（開始を指定）" } else { "" }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    const MIN: &str = r#"{"socket":"/tmp/x.sock","source":{"ics_file":"/tmp/a.ics"}}"#;

    #[test]
    fn defaults_are_off() {
        let c = parse(MIN).unwrap();
        assert!(!c.enabled);
        assert_eq!(c.pre.leads_min, vec![10]);
        assert!(!c.pre.include_title);
        assert!(!c.meeting.enabled);
        assert_eq!(c.utc_offset_min, 540);
    }

    #[test]
    fn rejects_url_and_token_in_file_and_unknown_keys() {
        for bad in [
            r#"{"socket":"s","source":{"ics_file":"a"},"url":"https://example.invalid/x.ics"}"#,
            r#"{"socket":"s","source":{"ics_file":"a"},"token":"dummy"}"#,
            r#"{"socket":"s","source":{"url":"https://example.invalid/x.ics"}}"#,
        ] {
            let e = parse(bad).unwrap_err();
            assert!(e.contains("書かないで"), "{e}");
            assert!(!e.contains("example.invalid") && !e.contains("dummy"));
        }
        assert!(
            parse(r#"{"socket":"s","source":{"ics_file":"a"},"leadmin":3}"#)
                .unwrap_err()
                .contains("知らない鍵")
        );
        assert!(parse(r#"{"socket":"s","source":{"ics_file":"a","url_env":"X"}}"#).is_err());
    }

    #[test]
    fn lead_list_and_checks() {
        let c = parse(r#"{"enabled":true,"socket":"s","source":{"url_env":"CAL_ICS_URL"},"pre_event":{"lead_min_list":[30,10],"include_title":true}}"#).unwrap();
        assert_eq!(c.pre.leads_min, vec![30, 10]);
        assert!(describe(&c).iter().all(|l| !l.contains("http")));
        assert!(
            parse(r#"{"socket":"s","source":{"ics_file":"a"},"pre_event":{"lead_min":0}}"#)
                .is_err()
        );
        assert!(parse(
            r#"{"socket":"s","source":{"ics_file":"a"},"pre_event":{"fallback":"そろそろ"}}"#
        )
        .is_err());
        assert!(parse(r#"{"socket":"s","source":{"ics_file":"a"},"reload_s":1}"#).is_err());
    }
}
