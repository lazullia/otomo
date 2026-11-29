//! `agent-notify`: Claude Code と Gemini（Antigravity の `agy`）の hooks から呼ばれ、作業の様子を本体の
//! `--ext-events` ソケットへ 1 行 JSON で渡す（既定オフ。docs/agent-notify.md）。
//!
//! - 確認待ち（`agent_wait`）: Claude Code の `Notification`（`permission_prompt`・`elicitation_dialog`）。頼んでから
//!   `wait_after_s` 秒より後のものだけ（頼んですぐの確認は、相手がまだ画面の前にいる）。同じ会話では `wait_every_s` 秒に 1 回まで
//! - ひと区切り（`agent_done`）: `Stop`。頼んでから `long_s` 秒以上かかった回だけ（短いやり取りのたびには言わない）。
//!   頼んだ時刻は Claude Code の `UserPromptSubmit`、agy の回の最初の `PreInvocation` で覚える
//! - エラー（`agent_error`）: agy の `Stop` の `terminationReason` が `ERROR`（長さは問わない）。`USER_CANCELED` は言わない
//! - `skip_dirs` の下で動いている会話（task-runner の作業場所・自動の作業者）は何もしない
//! - 本体に渡すのは頼む先の名前・種類・かかった分だけ。頼みの文・フォルダ名・会話の id は渡さない。
//!   覚えるのは会話ごとの時刻だけ（`state_dir`、0700・0600）。記録にも種類と頼む先だけを書く
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const LONG_S_DEFAULT: u64 = 300;
pub const WAIT_AFTER_S_DEFAULT: u64 = 60;
pub const WAIT_EVERY_S_DEFAULT: u64 = 600;
/// agy の回の始めの印がこれより古ければ、前の回の残り（落ちた）とみなして書き直す
pub const STALE_START_S: i64 = 12 * 3600;
pub const SOCKET_DEFAULT: &str = "/tmp/desk-companion-ext.sock";

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub enabled: bool,
    pub socket: PathBuf,
    pub state_dir: PathBuf,
    pub long_s: u64,
    pub wait_after_s: u64,
    pub wait_every_s: u64,
    pub skip_dirs: Vec<PathBuf>,
    pub log_file: Option<PathBuf>,
}

const KEYS: &[&str] = &[
    "enabled",
    "socket",
    "state_dir",
    "long_s",
    "wait_after_s",
    "wait_every_s",
    "skip_dirs",
    "log_file",
];

fn abs_path(v: &Value, k: &str) -> Result<Option<PathBuf>, String> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if s.trim().starts_with('/') => Ok(Some(PathBuf::from(s.trim()))),
        _ => Err(format!("{k} は / で始まる文字列")),
    }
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

/// 設定（JSON）。`_` で始まる鍵は説明として読まない。知らない鍵はエラー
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
    let get = |k: &str| o.get(k).cloned().unwrap_or(Value::Null);
    let state_dir = abs_path(&get("state_dir"), "state_dir")?.ok_or("state_dir が要る")?;
    let socket = abs_path(&get("socket"), "socket")?.unwrap_or_else(|| SOCKET_DEFAULT.into());
    let skip_dirs = match get("skip_dirs") {
        Value::Null => Vec::new(),
        Value::Array(a) => a
            .iter()
            .map(|x| abs_path(x, "skip_dirs の中身")?.ok_or("skip_dirs に null は置けない".to_string()))
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err("skip_dirs は文字列の配列".into()),
    };
    Ok(Config {
        enabled,
        socket,
        state_dir,
        long_s: num(o, "long_s", LONG_S_DEFAULT, 30, 86_400)?,
        wait_after_s: num(o, "wait_after_s", WAIT_AFTER_S_DEFAULT, 0, 3600)?,
        wait_every_s: num(o, "wait_every_s", WAIT_EVERY_S_DEFAULT, 0, 86_400)?,
        skip_dirs,
        log_file: abs_path(&get("log_file"), "log_file")?,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Agy,
}

impl Agent {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "claude" => Some(Self::Claude),
            "agy" | "gemini" => Some(Self::Agy),
            _ => None,
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Agy => "agy",
        }
    }
    /// 声で言う名前
    pub fn say(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Agy => "Gemini",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Wait,
    Done,
    Error,
}

impl Kind {
    pub fn key(self) -> &'static str {
        match self {
            Self::Wait => "agent_wait",
            Self::Done => "agent_done",
            Self::Error => "agent_error",
        }
    }
}

/// 本体に渡す知らせ
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub agent: Agent,
    pub kind: Kind,
    /// 頼んでからの分（分からなければ None）
    pub minutes: Option<i64>,
}

/// 本体の `--ext-events` に渡す 1 行（改行なし）
pub fn event_line(n: &Notice, now: i64) -> String {
    let who = n.agent.say();
    let (prompt, fallback, priority) = match n.kind {
        Kind::Wait => (
            "AIの作業の道具が、相手の確認を待って止まっていることを、道具の名前を入れて一言で短く知らせてください。",
            format!("{who}が確認を待ってるよ。"),
            "high",
        ),
        Kind::Done => (
            "AIに頼んでいた長い作業がひと区切りついたことを、道具の名前を入れて一言で短く知らせてください。",
            format!("{who}の作業、ひと区切りついたよ。"),
            "normal",
        ),
        Kind::Error => (
            "AIの作業がエラーで止まったことを、道具の名前を入れて一言で短く知らせてください。",
            format!("{who}の作業、エラーで止まったみたい。"),
            "normal",
        ),
    };
    let value = match n.minutes {
        Some(m) if n.kind == Kind::Done && m >= 1 => format!("{who} {m}分"),
        _ => who.to_string(),
    };
    serde_json::json!({
        "source": "agent",
        "kind": n.kind.key(),
        "entity": format!("agent.{}", n.agent.key()),
        "value": value,
        "ts": now,
        "prompt": prompt,
        "fallback": fallback,
        "priority": priority,
    })
    .to_string()
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// 会話の id をファイル名に使える形に（英数字・`-`・`_` だけ、64 字まで）
fn session_key(raw: &str) -> String {
    let k: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect();
    if k.is_empty() {
        "none".into()
    } else {
        k
    }
}

/// hooks の入力（JSON）の読み: (できごと, 会話の id, 作業場所)
fn read_input(agent: Agent, v: &Value) -> (String, String, String) {
    match agent {
        Agent::Claude => (
            s(v, "hook_event_name").to_string(),
            session_key(s(v, "session_id")),
            s(v, "cwd").to_string(),
        ),
        Agent::Agy => (
            s(v, "hookEventName").to_string(),
            session_key(s(v, "conversationId")),
            s(v, "cwd").to_string(),
        ),
    }
}

/// 会話ごとの小さな印（中身は UNIX 秒だけ）
struct Marks<'a> {
    dir: &'a Path,
    agent: Agent,
    sid: &'a str,
}

impl Marks<'_> {
    fn path(&self, what: &str) -> PathBuf {
        self.dir
            .join(format!("{}-{}.{what}", self.agent.key(), self.sid))
    }
    fn get(&self, what: &str) -> Option<i64> {
        std::fs::read_to_string(self.path(what))
            .ok()?
            .trim()
            .parse()
            .ok()
    }
    fn set(&self, what: &str, t: i64) -> std::io::Result<()> {
        crate::make_private_dir(self.dir)?;
        crate::write_private_atomic(
            self.dir,
            &format!("{}-{}.{what}", self.agent.key(), self.sid),
            t.to_string().as_bytes(),
        )
        .map(|_| ())
    }
    fn clear(&self, what: &str) {
        let _ = std::fs::remove_file(self.path(what));
    }
}

/// hooks の入力 1 件を見て、本体に渡す知らせを決める（印の読み書きはここ。送るのは呼ぶ側）。
/// 戻り値の文字列は記録用（種類と頼む先だけ）
pub fn decide(cfg: &Config, agent: Agent, input: &Value, now: i64) -> (Option<Notice>, String) {
    let (event, sid, cwd) = read_input(agent, input);
    let tag = format!("agent={} event={event}", agent.key());
    if !cwd.is_empty() && cfg.skip_dirs.iter().any(|d| Path::new(&cwd).starts_with(d)) {
        return (None, format!("{tag} result=skip-dir"));
    }
    let m = Marks {
        dir: &cfg.state_dir,
        agent,
        sid: &sid,
    };
    let since = |start: Option<i64>| start.map(|t| now - t);
    match (agent, event.as_str()) {
        (Agent::Claude, "UserPromptSubmit") => {
            let _ = m.set("start", now);
            (None, format!("{tag} result=start"))
        }
        (Agent::Agy, "PreInvocation") => {
            // 回の最初の呼び出しだけ覚える（古すぎる印は前の回の残り）
            if m.get("start").is_none_or(|t| now - t > STALE_START_S) {
                let _ = m.set("start", now);
                return (None, format!("{tag} result=start"));
            }
            (None, format!("{tag} result=-"))
        }
        (Agent::Claude, "Notification") => {
            let ty = s(input, "notification_type");
            let wants = matches!(ty, "permission_prompt" | "elicitation_dialog")
                || (ty.is_empty() && s(input, "message").contains("permission"));
            if !wants {
                return (None, format!("{tag} result=other-notification"));
            }
            let waited = since(m.get("start"));
            if waited.is_some_and(|w| w < cfg.wait_after_s as i64) {
                return (None, format!("{tag} result=too-soon"));
            }
            if m
                .get("waitsaid")
                .is_some_and(|t| now - t < cfg.wait_every_s as i64)
            {
                return (None, format!("{tag} result=said-recently"));
            }
            let _ = m.set("waitsaid", now);
            (
                Some(Notice {
                    agent,
                    kind: Kind::Wait,
                    minutes: None,
                }),
                format!("{tag} result=wait"),
            )
        }
        (_, "Stop") => {
            let start = m.get("start");
            m.clear("start");
            m.clear("waitsaid");
            if agent == Agent::Claude && input.get("stop_hook_active") == Some(&Value::Bool(true)) {
                return (None, format!("{tag} result=-"));
            }
            let reason = s(input, "terminationReason");
            if reason == "USER_CANCELED" {
                return (None, format!("{tag} result=cancelled"));
            }
            let took = since(start);
            if reason == "ERROR" {
                return (
                    Some(Notice {
                        agent,
                        kind: Kind::Error,
                        minutes: took.map(|t| t / 60),
                    }),
                    format!("{tag} result=error"),
                );
            }
            match took {
                Some(t) if t >= cfg.long_s as i64 => (
                    Some(Notice {
                        agent,
                        kind: Kind::Done,
                        minutes: Some(t / 60),
                    }),
                    format!("{tag} result=done minutes={}", t / 60),
                ),
                Some(_) => (None, format!("{tag} result=short")),
                None => (None, format!("{tag} result=no-start")),
            }
        }
        _ => (None, format!("{tag} result=-")),
    }
}

/// 本体のソケットへ 1 行送る（本体が動いていなければエラー。待つのは 1 秒まで）
pub fn send(socket: &Path, line: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut st = std::os::unix::net::UnixStream::connect(socket)?;
    st.set_write_timeout(Some(std::time::Duration::from_secs(1)))?;
    st.write_all(line.as_bytes())?;
    st.write_all(b"\n")?;
    st.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cfg(name: &str) -> Config {
        let d = std::env::temp_dir().join(format!(
            "dc-agent-notify-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        parse(&format!(
            r#"{{"enabled":true,"state_dir":"{}","skip_dirs":["/T/task-work"]}}"#,
            d.display()
        ))
        .unwrap()
    }

    fn claude(ev: &str, extra: Value) -> Value {
        let mut v = json!({"hook_event_name": ev, "session_id": "s-1", "cwd": "/Users/x/proj"});
        if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        v
    }

    #[test]
    fn config_defaults_and_errors() {
        let c = parse(r#"{"state_dir":"/s"}"#).unwrap();
        assert!(!c.enabled);
        assert_eq!(c.socket, PathBuf::from(SOCKET_DEFAULT));
        assert_eq!((c.long_s, c.wait_after_s, c.wait_every_s), (300, 60, 600));
        assert!(parse(r#"{"state_dir":"rel"}"#).is_err());
        assert!(parse(r#"{"state_dir":"/s","longs":1}"#).is_err());
        assert!(parse(r#"{"state_dir":"/s","long_s":1}"#).is_err());
        assert!(parse(r#"{"state_dir":"/s","skip_dirs":["x"]}"#).is_err());
        assert!(parse(r#"{"_c":"説明","state_dir":"/s"}"#).is_ok());
        let ex = parse(include_str!("../agent-notify.example.json")).unwrap();
        assert!(!ex.enabled && !ex.skip_dirs.is_empty());
    }

    #[test]
    fn claude_long_turn_says_done_short_turn_does_not() {
        let c = cfg("done");
        let (n, _) = decide(&c, Agent::Claude, &claude("UserPromptSubmit", json!({"prompt":"秘密QZX"})), 1000);
        assert!(n.is_none());
        let (n, l) = decide(&c, Agent::Claude, &claude("Stop", json!({})), 1100);
        assert!(n.is_none() && l.contains("short"), "{l}");
        decide(&c, Agent::Claude, &claude("UserPromptSubmit", json!({})), 2000);
        let (n, l) = decide(&c, Agent::Claude, &claude("Stop", json!({})), 2000 + 720);
        assert_eq!(
            n,
            Some(Notice {
                agent: Agent::Claude,
                kind: Kind::Done,
                minutes: Some(12)
            })
        );
        assert!(!l.contains("秘密") && !l.contains("proj"), "{l}");
        // 終わったら印を消す（次の Stop は始めが分からないので言わない）
        let (n, l) = decide(&c, Agent::Claude, &claude("Stop", json!({})), 9999);
        assert!(n.is_none() && l.contains("no-start"));
        let _ = std::fs::remove_dir_all(&c.state_dir);
    }

    #[test]
    fn claude_wait_only_after_a_while_and_not_too_often() {
        let c = cfg("wait");
        let perm = json!({"notification_type":"permission_prompt","message":"Claude needs your permission to use Bash"});
        decide(&c, Agent::Claude, &claude("UserPromptSubmit", json!({})), 1000);
        // 頼んですぐの確認は言わない
        let (n, l) = decide(&c, Agent::Claude, &claude("Notification", perm.clone()), 1010);
        assert!(n.is_none() && l.contains("too-soon"));
        let (n, _) = decide(&c, Agent::Claude, &claude("Notification", perm.clone()), 1100);
        assert_eq!(n.map(|n| n.kind), Some(Kind::Wait));
        // 10 分のうちは 1 回
        let (n, l) = decide(&c, Agent::Claude, &claude("Notification", perm.clone()), 1200);
        assert!(n.is_none() && l.contains("said-recently"));
        let (n, _) = decide(&c, Agent::Claude, &claude("Notification", perm.clone()), 1800);
        assert!(n.is_some());
        // 入力待ちの知らせ（idle_prompt）は言わない
        let (n, _) = decide(
            &c,
            Agent::Claude,
            &claude("Notification", json!({"notification_type":"idle_prompt","message":"Claude is waiting for your input"})),
            5000,
        );
        assert!(n.is_none());
        let _ = std::fs::remove_dir_all(&c.state_dir);
    }

    #[test]
    fn skip_dirs_and_agy() {
        let c = cfg("agy");
        let mut v = claude("UserPromptSubmit", json!({}));
        v["cwd"] = json!("/T/task-work/ta-1");
        let (_, l) = decide(&c, Agent::Claude, &v, 1);
        assert!(l.contains("skip-dir"));
        let agy = |ev: &str, extra: Value| {
            let mut v = json!({"hookEventName": ev, "conversationId": "c/../1", "cwd": "/Users/x/p"});
            v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            v
        };
        // 回の最初の PreInvocation だけを始めとする
        decide(&c, Agent::Agy, &agy("PreInvocation", json!({"invocationNum":0})), 1000);
        decide(&c, Agent::Agy, &agy("PreInvocation", json!({"invocationNum":1})), 1500);
        let (n, _) = decide(&c, Agent::Agy, &agy("Stop", json!({"terminationReason":"NO_TOOL_CALL"})), 1400);
        assert_eq!(n.map(|n| (n.kind, n.minutes)), Some((Kind::Done, Some(6))));
        // エラーは長さを問わず、取り消しは言わない
        decide(&c, Agent::Agy, &agy("PreInvocation", json!({})), 2000);
        let (n, _) = decide(&c, Agent::Agy, &agy("Stop", json!({"terminationReason":"ERROR"})), 2010);
        assert_eq!(n.map(|n| n.kind), Some(Kind::Error));
        decide(&c, Agent::Agy, &agy("PreInvocation", json!({})), 3000);
        let (n, _) = decide(&c, Agent::Agy, &agy("Stop", json!({"terminationReason":"USER_CANCELED"})), 9000);
        assert!(n.is_none());
        // 会話の id はファイル名に使える字だけ
        let names: Vec<String> = std::fs::read_dir(&c.state_dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.contains('/') && !n.contains("..")), "{names:?}");
        let _ = std::fs::remove_dir_all(&c.state_dir);
    }

    #[test]
    fn event_line_is_what_the_companion_reads() {
        let l = event_line(
            &Notice {
                agent: Agent::Agy,
                kind: Kind::Done,
                minutes: Some(12),
            },
            5,
        );
        let v: Value = serde_json::from_str(&l).unwrap();
        assert_eq!(v["source"], "agent");
        assert_eq!(v["kind"], "agent_done");
        assert_eq!(v["value"], "Gemini 12分");
        assert_eq!(v["fallback"], "Geminiの作業、ひと区切りついたよ。");
        assert_eq!(v["priority"], "normal");
        let w: Value = serde_json::from_str(&event_line(
            &Notice {
                agent: Agent::Claude,
                kind: Kind::Wait,
                minutes: None,
            },
            5,
        ))
        .unwrap();
        assert_eq!((w["value"].as_str(), w["priority"].as_str()), (Some("Claude"), Some("high")));
    }
}
