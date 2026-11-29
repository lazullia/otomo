//! r36: HA の WebSocket API の手順（つなぎ方とは切り離した、メッセージだけの状態機械）。
//!
//! auth_required → {"type":"auth","access_token"} → auth_ok（または auth_invalid）→ get_states（id 1。今の値で初期化し、
//! 話さない）→ subscribe_events state_changed（id 2）→ event を受ける。不正な JSON・知らない形は数えて捨てる。
use crate::rules::{Engine, Fire};
use crate::token::Token;
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    /// HA へ送る文（トークンを含むことがあるので記録しない）
    Send(String),
    Fire(Fire),
    Log(String),
    /// つなぎ直しても直らない（トークンが違う）
    Fatal(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stage {
    WaitAuthRequired,
    WaitAuthOk,
    WaitStates,
    Running,
}

pub struct Session {
    pub stage: Stage,
    pub bad_json: usize,
    next_id: u64,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            stage: Stage::WaitAuthRequired,
            bad_json: 0,
            next_id: 1,
        }
    }
}

impl Session {
    fn id(&mut self) -> u64 {
        let i = self.next_id;
        self.next_id += 1;
        i
    }

    /// ping の文（Running のときだけ）。
    pub fn ping(&mut self) -> Option<String> {
        (self.stage == Stage::Running).then(|| json!({"id": self.id(), "type": "ping"}).to_string())
    }

    pub fn on_text(
        &mut self,
        txt: &str,
        token: &Token,
        engines: &mut [Engine],
        now: f64,
    ) -> Vec<Out> {
        let Ok(v) = serde_json::from_str::<Value>(txt) else {
            self.bad_json += 1;
            return vec![Out::Log(format!(
                "JSON でないメッセージを捨てた（{} 字）",
                txt.chars().count()
            ))];
        };
        // HA はまとめて送ることがある（並び）
        if let Some(a) = v.as_array() {
            return a
                .iter()
                .flat_map(|m| self.on_value(m, token, engines, now))
                .collect();
        }
        self.on_value(&v, token, engines, now)
    }

    fn on_value(&mut self, v: &Value, token: &Token, engines: &mut [Engine], now: f64) -> Vec<Out> {
        let ty = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
        match (self.stage, ty) {
            (_, "auth_required") => {
                self.stage = Stage::WaitAuthOk;
                vec![Out::Send(
                    json!({"type": "auth", "access_token": token.expose()}).to_string(),
                )]
            }
            (Stage::WaitAuthOk, "auth_ok") => {
                self.stage = Stage::WaitStates;
                let a = json!({"id": self.id(), "type": "get_states"}).to_string();
                vec![Out::Log("認証できた（auth_ok）".into()), Out::Send(a)]
            }
            (_, "auth_invalid") => vec![Out::Fatal(
                "認証できない（auth_invalid）。トークンを確かめてください".into(),
            )],
            (Stage::WaitStates, "result") => {
                let mut out = Vec::new();
                if v.get("success").and_then(|s| s.as_bool()) != Some(true) {
                    return vec![Out::Fatal("get_states が失敗した".into())];
                }
                let mut seen = 0;
                if let Some(a) = v.get("result").and_then(|r| r.as_array()) {
                    for s in a {
                        let (Some(e), Some(st)) = (
                            s.get("entity_id").and_then(|x| x.as_str()),
                            s.get("state").and_then(|x| x.as_str()),
                        ) else {
                            continue;
                        };
                        for g in engines.iter_mut().filter(|g| g.watches(e)) {
                            if g.rule.entity == e {
                                seen += 1;
                            }
                            let at = s
                                .get("last_reported")
                                .or_else(|| s.get("last_updated"))
                                .and_then(|x| x.as_str())
                                .and_then(parse_iso);
                            if let Some(f) = g.prime_at(e, st, at, now) {
                                out.push(Out::Fire(f));
                            }
                            if let Some(n) = g.last_note.take() {
                                out.push(Out::Log(format!("{}: {n}", g.rule.name)));
                            }
                        }
                    }
                }
                out.push(Out::Log(format!(
                    "今の値で初期化した（{seen}/{} 件。初期状態では話さない）",
                    engines.len()
                )));
                self.stage = Stage::Running;
                let sub = json!({"id": self.id(), "type": "subscribe_events", "event_type": "state_changed"}).to_string();
                out.push(Out::Send(sub));
                out
            }
            (Stage::Running, "event") => {
                let d = &v["event"]["data"];
                let Some(e) = d.get("entity_id").and_then(|x| x.as_str()) else {
                    return Vec::new();
                };
                let Some(st) = d
                    .get("new_state")
                    .and_then(|n| n.get("state"))
                    .and_then(|x| x.as_str())
                else {
                    return Vec::new();
                };
                let mut out = Vec::new();
                for g in engines.iter_mut().filter(|g| g.watches(e)) {
                    match g.update_entity(e, st, now) {
                        Some(f) => out.push(Out::Fire(f)),
                        None => {
                            if let Some(n) = g.last_note.take() {
                                out.push(Out::Log(format!("{}: {n}", g.rule.name)));
                            }
                        }
                    }
                }
                out
            }
            (_, "result") | (_, "pong") => Vec::new(),
            _ => Vec::new(),
        }
    }
}

/// HA の時刻（`2026-11-21T21:11:46.123456+00:00` など）を UNIX 秒に。読めなければ None
pub fn parse_iso(t: &str) -> Option<f64> {
    let b = t.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| t.get(r)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?);
    let mut rest = &t[19..];
    let mut frac = 0.0;
    if let Some(r) = rest.strip_prefix('.') {
        let k = r.bytes().take_while(u8::is_ascii_digit).count();
        frac = format!("0.{}", &r[..k]).parse().unwrap_or(0.0);
        rest = &r[k..];
    }
    let off = match rest {
        "" | "Z" => 0,
        o if o.len() == 6 && (o.starts_with('+') || o.starts_with('-')) => {
            let s = if o.starts_with('-') { -1 } else { 1 };
            s * (o[1..3].parse::<i64>().ok()? * 3600 + o[4..6].parse::<i64>().ok()? * 60)
        }
        _ => return None,
    };
    // 日付から日数（Howard Hinnant の days_from_civil）
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * ((mo + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + h * 3600 + mi * 60 + se - off) as f64 + frac)
}

/// 本体へ渡す 1 行（改行で終わる）。
pub fn event_line(f: &Fire, ts: f64) -> String {
    desk_companion_bridge::event_line("ha", &f.event(), desk_companion_bridge::round_ms(ts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{Rule, RuleKind};

    fn eng() -> Vec<Engine> {
        vec![Engine::new(Rule {
            name: "cold".into(),
            entity: "sensor.t".into(),
            kind: RuleKind::TempLow {
                below: 18.0,
                rearm_margin: 1.0,
                cooldown_s: 0.0,
            },
            prompt: "p".into(),
            fallback: "{value}度".into(),
            priority: "high".into(),
        })]
    }
    fn tok() -> Token {
        crate::token::load(Some("dummy-token-xyz".into()), None)
            .unwrap()
            .0
    }

    #[test]
    fn iso_times() {
        assert_eq!(parse_iso("1970-01-01T00:00:00Z"), Some(0.0));
        assert_eq!(parse_iso("2026-11-21T21:11:46+00:00"), Some(1_795_295_506.0));
        assert_eq!(parse_iso("2026-11-22T06:11:46+09:00"), Some(1_795_295_506.0));
        assert_eq!(parse_iso("2026-11-21T21:11:46.5+00:00"), Some(1_795_295_506.5));
        assert_eq!(parse_iso("x"), None);
        assert_eq!(parse_iso("2026-11-21T21:11:46+0000"), None);
    }

    #[test]
    fn stale_measure_at_start_is_unknown() {
        let mut s = Session::default();
        let mut e = eng();
        let t = tok();
        s.on_text(r#"{"type":"auth_required"}"#, &t, &mut e, 0.0);
        s.on_text(r#"{"type":"auth_ok"}"#, &t, &mut e, 0.0);
        let now = 1_795_295_506.0 + 7.0 * 3600.0;
        let o = s.on_text(
            r#"{"id":1,"type":"result","success":true,"result":[{"entity_id":"sensor.t","state":"17.0","last_reported":"2026-11-21T21:11:46+00:00"}]}"#,
            &t,
            &mut e,
            now,
        );
        assert!(o.iter().any(|x| matches!(x, Out::Log(l) if l.contains("7 時間前"))), "{o:?}");
        // 古い 17.0 は使わず、次に届いた新しい数で初期化する（19.5 で武装、17.5 で話す）
        let ev = |v: &str| format!(r#"{{"type":"event","event":{{"event_type":"state_changed","data":{{"entity_id":"sensor.t","new_state":{{"state":"{v}"}}}}}}}}"#);
        let o = s.on_text(&ev("19.5"), &t, &mut e, now + 10.0);
        assert!(!o.iter().any(|x| matches!(x, Out::Fire(_))), "{o:?}");
        let o = s.on_text(&ev("17.5"), &t, &mut e, now + 20.0);
        assert!(o.iter().any(|x| matches!(x, Out::Fire(_))), "{o:?}");
    }

    #[test]
    fn full_handshake_and_events() {
        let mut s = Session::default();
        let mut e = eng();
        let t = tok();
        let o = s.on_text(
            r#"{"type":"auth_required","ha_version":"2026.1"}"#,
            &t,
            &mut e,
            0.0,
        );
        assert!(matches!(&o[0], Out::Send(x) if x.contains("\"type\":\"auth\"")));
        let o = s.on_text(r#"{"type":"auth_ok"}"#, &t, &mut e, 0.0);
        assert!(o
            .iter()
            .any(|x| matches!(x, Out::Send(m) if m.contains("get_states"))));
        assert!(o
            .iter()
            .all(|x| !matches!(x, Out::Log(l) if l.contains("dummy-token"))));
        let o = s.on_text(
            r#"{"id":1,"type":"result","success":true,"result":[{"entity_id":"sensor.t","state":"17.0"},{"entity_id":"other","state":"on"}]}"#,
            &t,
            &mut e,
            0.0,
        );
        assert!(o.iter().any(|x| matches!(x, Out::Send(m) if m.contains("subscribe_events") && m.contains("state_changed"))));
        assert_eq!(s.stage, Stage::Running);
        let ev = |st: &str| {
            format!(
                r#"{{"type":"event","event":{{"event_type":"state_changed","data":{{"entity_id":"sensor.t","new_state":{{"state":"{st}"}}}}}}}}"#
            )
        };
        // 初期値 17.0（下限の下）なので、さらに下がっても話さない
        assert!(s
            .on_text(&ev("16.0"), &t, &mut e, 1.0)
            .iter()
            .all(|x| !matches!(x, Out::Fire(_))));
        s.on_text(&ev("19.5"), &t, &mut e, 2.0);
        let o = s.on_text(&ev("17.5"), &t, &mut e, 3.0);
        let Out::Fire(f) = o.iter().find(|x| matches!(x, Out::Fire(_))).unwrap() else {
            unreachable!()
        };
        let line = event_line(f, 3.0);
        let v: Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(v["kind"], "temp_low");
        assert_eq!(v["value"], "17.5");
        assert_eq!(v["fallback"], "17.5度");
        assert_eq!(v["priority"], "high");
        assert!(line.ends_with('\n'));
        // 不正な JSON は捨てる
        s.on_text("{not json", &t, &mut e, 4.0);
        assert_eq!(s.bad_json, 1);
        assert!(s.ping().unwrap().contains("ping"));
    }

    #[test]
    fn auth_invalid_is_fatal() {
        let mut s = Session::default();
        let mut e = eng();
        let t = tok();
        s.on_text(r#"{"type":"auth_required"}"#, &t, &mut e, 0.0);
        let o = s.on_text(
            r#"{"type":"auth_invalid","message":"Invalid access token or password"}"#,
            &t,
            &mut e,
            0.0,
        );
        assert!(matches!(&o[0], Out::Fatal(m) if !m.contains("dummy")));
    }
}
