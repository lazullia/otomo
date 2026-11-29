//! 札の置き場を見て、作業ごとの「今の状態」と「カレンダーに書く予定」を決める（ネットには出ない）。
//!
//! 状態は札のファイルの拡張子だけで決まる（task-runner が `{id}.json` → `.running` → `.done` などと名前を変える）。
//! 名前を変えても更新時刻は変わらないので、始め・終わりの時刻は task-cal が見た時刻（無ければ task-runner の記録）を使う。
use crate::{iso_utc, job};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

/// 予定の最短の長さ（秒）。数秒で終わる作業もカレンダーで見えるようにする。本当の長さは説明に書く
pub const MIN_BLOCK_S: i64 = 15 * 60;
/// 札が消えてから覚えておく長さ（秒）。task-runner は終わった札を 7 日で消す
pub const FORGET_S: i64 = 8 * 24 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Waiting,
    Held,
    Running,
    Done,
    Failed,
    Cancelled,
    Skipped,
}

impl State {
    pub fn from_ext(ext: &str) -> Option<State> {
        Some(match ext {
            "json" => State::Waiting,
            "held" => State::Held,
            "running" => State::Running,
            "done" => State::Done,
            "failed" => State::Failed,
            "cancelled" => State::Cancelled,
            "skipped" => State::Skipped,
            // `.invalid`（読めない札）・`.cancel`（止める札）・`.hold`（保留の理由）は作業の状態ではない
            _ => return None,
        })
    }
    pub fn key(self) -> &'static str {
        match self {
            State::Waiting => "waiting",
            State::Held => "held",
            State::Running => "running",
            State::Done => "done",
            State::Failed => "failed",
            State::Cancelled => "cancelled",
            State::Skipped => "skipped",
        }
    }
    fn from_key(k: &str) -> Option<State> {
        [
            State::Waiting,
            State::Held,
            State::Running,
            State::Done,
            State::Failed,
            State::Cancelled,
            State::Skipped,
        ]
        .into_iter()
        .find(|s| s.key() == k)
    }
    pub fn label(self) -> &'static str {
        match self {
            State::Waiting => "待ち",
            State::Held => "保留",
            State::Running => "実行中",
            State::Done => "完了",
            State::Failed => "失敗",
            State::Cancelled => "中止",
            State::Skipped => "見送り",
        }
    }
    /// Google カレンダーの予定の色（colorId）。実行中は黄、完了は緑、失敗は赤、止めた・見送りは灰、待ちは紫
    pub fn color(self) -> &'static str {
        match self {
            State::Waiting | State::Held => "1",
            State::Running => "5",
            State::Done => "10",
            State::Failed => "11",
            State::Cancelled | State::Skipped => "8",
        }
    }
    pub fn finished(self) -> bool {
        matches!(
            self,
            State::Done | State::Failed | State::Cancelled | State::Skipped
        )
    }
}

/// 置き場で見えた札 1 件
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    pub id: String,
    pub state: State,
    pub title: String,
    pub target: String,
    pub created: i64,
}

/// 置き場を読む。読めない札は飛ばす（task-runner が `.invalid` にする）
pub fn scan(queue: &Path) -> Vec<Seen> {
    let Ok(rd) = std::fs::read_dir(queue) else {
        return Vec::new();
    };
    let mut v = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let Some((stem, ext)) = name.rsplit_once('.') else {
            continue;
        };
        let Some(state) = State::from_ext(ext) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(e.path()) else {
            continue;
        };
        let Ok(j) = job::parse(stem, &text) else {
            continue;
        };
        v.push(Seen {
            id: j.id,
            state,
            title: j.title,
            target: j.target.title().trim_end_matches("への作業").to_string(),
            created: job::parse_created(&text),
        });
    }
    v.sort_by(|a, b| a.id.cmp(&b.id));
    v
}

/// カレンダーに書いたときの形（同じなら書き直さない）
#[derive(Debug, Clone, PartialEq)]
pub struct Synced {
    pub state: State,
    pub end: i64,
    pub at: i64,
}

/// 作業 1 件について覚えていること（`state.json` に置く）
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub state: State,
    pub title: String,
    pub target: String,
    pub created: i64,
    pub started: Option<i64>,
    pub finished: Option<i64>,
    /// 時刻を task-cal が見ていない（止まっていた間に動いた）
    pub guessed: bool,
    pub last_seen: i64,
    pub synced: Option<Synced>,
}

/// task-runner の記録から拾った始め・終わり（UNIX 秒）
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LogTimes {
    pub start: Option<i64>,
    pub end: Option<i64>,
}

/// task-runner の記録（`<ISO> task-runner job=ID ... event=start|end ...`）から、作業ごとの最後の始め・終わりを拾う
pub fn log_times(text: &str) -> BTreeMap<String, LogTimes> {
    let mut m: BTreeMap<String, LogTimes> = BTreeMap::new();
    for l in text.lines() {
        let mut it = l.split(' ');
        let (Some(ts), Some("task-runner")) = (it.next(), it.next()) else {
            continue;
        };
        let (mut id, mut ev) = (None, None);
        for w in it {
            if let Some(x) = w.strip_prefix("job=") {
                id = Some(x);
            } else if let Some(x) = w.strip_prefix("event=") {
                ev = Some(x);
            }
        }
        let (Some(id), Some(ev), Some(t)) = (id, ev, parse_iso_utc(ts)) else {
            continue;
        };
        let e = m.entry(id.to_string()).or_default();
        match ev {
            "start" => {
                e.start = Some(t);
                e.end = None;
            }
            "end" => e.end = Some(t),
            _ => {}
        }
    }
    m
}

/// `YYYY-MM-DDTHH:MM:SSZ`（`iso_utc` の形）だけを読む
pub fn parse_iso_utc(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[19] != b'Z' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (h, mi, se) = (n(11..13)?, n(14..16)?, n(17..19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || se > 60 {
        return None;
    }
    // 日付から日数（Howard Hinnant の days_from_civil）
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + h * 3600 + mi * 60 + se)
}

/// 見えた札で覚えを更新する。`now` は今の時刻、`logs` は task-runner の記録（無ければ空）
pub fn observe(
    tracks: &mut BTreeMap<String, Track>,
    seen: &[Seen],
    logs: &BTreeMap<String, LogTimes>,
    now: i64,
) {
    for s in seen {
        let lt = logs.get(&s.id).cloned().unwrap_or_default();
        let t = tracks.entry(s.id.clone()).or_insert_with(|| {
            // 初めて見た札。動いている・終わっているなら、その時刻は見ていないので記録から補う
            let mut started = None;
            let mut finished = None;
            let mut guessed = false;
            if s.state == State::Running || s.state.finished() {
                started = lt.start;
                guessed = true;
            }
            if s.state.finished() {
                finished = lt.end;
            }
            if s.state == State::Running && started.is_none() {
                started = Some(now);
            }
            Track {
                state: s.state,
                title: s.title.clone(),
                target: s.target.clone(),
                created: s.created,
                started,
                finished,
                guessed,
                last_seen: now,
                synced: None,
            }
        });
        t.last_seen = now;
        t.title = s.title.clone();
        if t.state == s.state {
            continue;
        }
        match s.state {
            State::Running => {
                // 見ていて変わったので今が始め（記録の始めは前の回のものかもしれない）
                t.started = Some(now);
                t.finished = None;
            }
            st if st.finished() => {
                // 数秒の作業は見回りの間に終わり、動いているところを見ないことが多い。そのときは記録の時刻を使う
                if t.started.is_none() {
                    t.started = lt.start;
                }
                t.finished = Some(
                    lt.end
                        .filter(|e| t.started.is_some_and(|s| *e >= s) && *e <= now)
                        .unwrap_or(now),
                );
            }
            _ => {
                t.started = None;
                t.finished = None;
            }
        }
        t.state = s.state;
    }
    tracks.retain(|_, t| now - t.last_seen <= FORGET_S);
}

/// カレンダーに書く予定の中身（Google Calendar API の Event）
pub fn event_body(id: &str, t: &Track, now: i64) -> (Value, i64) {
    let start = t.started.unwrap_or(if t.created > 0 { t.created } else { now });
    let real_end = match t.state {
        s if s.finished() => t.finished.unwrap_or(start),
        _ => now,
    }
    .max(start);
    let end = real_end.max(start + MIN_BLOCK_S);
    let mut desc = format!("頼む先: {}\n状態: {}", t.target, t.state.label());
    if t.started.is_some() && (t.state == State::Running || t.state.finished()) {
        desc.push_str(&format!("\nかかった時間: {}", dur(real_end - start)));
    }
    if t.guessed {
        desc.push_str("\n（task-cal が止まっていた間の作業。時刻は task-runner の記録から）");
    }
    desc.push_str(&format!("\n札: {id}"));
    let body = json!({
        "id": event_id(id),
        "summary": format!("【{}】{}", t.state.label(), t.title),
        "description": desc,
        "start": {"dateTime": iso_utc(start)},
        "end": {"dateTime": iso_utc(end)},
        "colorId": t.state.color(),
        // 空き時間の判定に入れない（作業はオーナーの予定ではない）
        "transparency": "transparent",
    });
    (body, real_end)
}

fn dur(s: i64) -> String {
    match s {
        s if s < 60 => format!("{s} 秒"),
        s if s < 3600 => format!("{} 分 {} 秒", s / 60, s % 60),
        s => format!("{} 時間 {} 分", s / 3600, s % 3600 / 60),
    }
}

/// 予定の ID。Google は base32hex（0-9 と a-v）で 5〜1024 字。札の id を 16 進にすれば必ず収まる
pub fn event_id(id: &str) -> String {
    let mut s = String::from("dc");
    for b in id.bytes() {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// 書き直しが要るか（状態が変わった・まだ書いていない・動いている間は `refresh_s` ごとに終わりを伸ばす）
pub fn needs_sync(t: &Track, now: i64, refresh_s: i64) -> bool {
    match &t.synced {
        None => true,
        Some(s) if s.state != t.state => true,
        Some(s) => t.state == State::Running && now - s.at >= refresh_s,
    }
}

// --- state.json ---

pub fn to_json(tracks: &BTreeMap<String, Track>) -> Value {
    let m: serde_json::Map<String, Value> = tracks
        .iter()
        .map(|(id, t)| {
            (
                id.clone(),
                json!({
                    "state": t.state.key(),
                    "title": t.title,
                    "target": t.target,
                    "created": t.created,
                    "started": t.started,
                    "finished": t.finished,
                    "guessed": t.guessed,
                    "last_seen": t.last_seen,
                    "synced": t.synced.as_ref().map(|s| json!({"state": s.state.key(), "end": s.end, "at": s.at})),
                }),
            )
        })
        .collect();
    json!({"version": 1, "tracks": m})
}

/// 読めない・形が違う部分は捨てる（捨てた作業は次に見たとき書き直す）
pub fn from_json(v: &Value) -> BTreeMap<String, Track> {
    let mut m = BTreeMap::new();
    let Some(o) = v.get("tracks").and_then(|x| x.as_object()) else {
        return m;
    };
    for (id, t) in o {
        let st = |k: &str| t.get(k).and_then(|x| x.as_str()).and_then(State::from_key);
        let int = |k: &str| t.get(k).and_then(|x| x.as_i64());
        let text = |k: &str| t.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let Some(state) = st("state") else { continue };
        let synced = t.get("synced").and_then(|s| {
            Some(Synced {
                state: s
                    .get("state")
                    .and_then(|x| x.as_str())
                    .and_then(State::from_key)?,
                end: s.get("end")?.as_i64()?,
                at: s.get("at")?.as_i64()?,
            })
        });
        m.insert(
            id.clone(),
            Track {
                state,
                title: text("title"),
                target: text("target"),
                created: int("created").unwrap_or(0),
                started: int("started"),
                finished: int("finished"),
                guessed: t.get("guessed").and_then(|x| x.as_bool()).unwrap_or(false),
                last_seen: int("last_seen").unwrap_or(0),
                synced,
            },
        );
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(id: &str, st: State) -> Seen {
        Seen {
            id: id.into(),
            state: st,
            title: "明日の天気を調べて".into(),
            target: "Claude".into(),
            created: 1000,
        }
    }

    #[test]
    fn iso_roundtrip() {
        for t in [0, 1_795_282_988, 1_795_283_000 + 86399, 951_782_400] {
            assert_eq!(parse_iso_utc(&iso_utc(t)), Some(t), "{}", iso_utc(t));
        }
        assert_eq!(parse_iso_utc("2026-11-21T17:43:09"), None);
        assert_eq!(parse_iso_utc("2026-13-21T17:43:09Z"), None);
    }

    #[test]
    fn scan_reads_states_and_skips_others() {
        let d = std::env::temp_dir().join(format!("task-cal-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let card = |id: &str| {
            format!(r#"{{"created":1795282988,"id":"{id}","request":"明日の天気を調べて","target":"agy","title":"天気","version":1}}"#)
        };
        std::fs::write(d.join("a-1.running"), card("a-1")).unwrap();
        std::fs::write(d.join("a-2.done"), card("a-2")).unwrap();
        std::fs::write(d.join("a-3.invalid"), card("a-3")).unwrap();
        std::fs::write(d.join("a-4.cancel"), "").unwrap();
        std::fs::write(d.join("a-5.json"), card("other")).unwrap(); // id とファイル名が違う
        std::fs::write(d.join(".runner.lock"), "1").unwrap();
        let v = scan(&d);
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].id.as_str(), v[0].state), ("a-1", State::Running));
        assert_eq!(v[0].target, "Gemini");
        assert_eq!(v[0].created, 1795282988);
        assert_eq!(v[1].state, State::Done);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn observed_times_follow_state_changes() {
        let mut m = BTreeMap::new();
        let none = BTreeMap::new();
        observe(&mut m, &[seen("x", State::Waiting)], &none, 1010);
        assert_eq!(m["x"].started, None);
        observe(&mut m, &[seen("x", State::Running)], &none, 1020);
        assert_eq!(m["x"].started, Some(1020));
        observe(&mut m, &[seen("x", State::Running)], &none, 1030);
        assert_eq!(m["x"].started, Some(1020), "同じ状態では変えない");
        observe(&mut m, &[seen("x", State::Done)], &none, 1100);
        assert_eq!((m["x"].started, m["x"].finished), (Some(1020), Some(1100)));
        assert!(!m["x"].guessed);
    }

    #[test]
    fn unseen_finished_job_uses_runner_log() {
        let log = "2026-11-21T17:43:09Z task-runner job=x target=claude event=start request_chars=9 timeout_s=0\n\
                   2026-11-21T17:43:13Z task-runner job=x target=claude event=end result=done exit=0\n\
                   2026-11-21T17:43:13Z task-runner job=x inbox=ok status=done summary_chars=61\n\
                   broken line\n";
        let lt = log_times(log);
        let s = parse_iso_utc("2026-11-21T17:43:09Z").unwrap();
        assert_eq!(lt["x"], LogTimes { start: Some(s), end: Some(s + 4) });
        let mut m = BTreeMap::new();
        observe(&mut m, &[seen("x", State::Done)], &lt, s + 999);
        assert_eq!((m["x"].started, m["x"].finished), (Some(s), Some(s + 4)));
        assert!(m["x"].guessed);
        let (b, real_end) = event_body("x", &m["x"], s + 999);
        assert_eq!(real_end, s + 4);
        assert_eq!(b["summary"], "【完了】明日の天気を調べて");
        assert_eq!(b["start"]["dateTime"], "2026-11-21T17:43:09Z");
        assert_eq!(b["end"]["dateTime"], iso_utc(s + MIN_BLOCK_S), "短い作業も 15 分で見せる");
        let d = b["description"].as_str().unwrap();
        assert!(d.contains("かかった時間: 4 秒") && d.contains("記録から"), "{d}");
        assert_eq!(b["colorId"], "10");
    }

    #[test]
    fn running_event_grows_and_resyncs() {
        let mut m = BTreeMap::new();
        observe(&mut m, &[seen("x", State::Running)], &BTreeMap::new(), 5000);
        let t = m.get_mut("x").unwrap();
        assert!(needs_sync(t, 5000, 300));
        t.synced = Some(Synced { state: State::Running, end: 5000, at: 5000 });
        assert!(!needs_sync(t, 5299, 300));
        assert!(needs_sync(t, 5300, 300));
        let (b, _) = event_body("x", t, 5000 + 3600);
        assert_eq!(b["end"]["dateTime"], iso_utc(8600));
        assert!(b["description"].as_str().unwrap().contains("1 時間 0 分"));
        t.state = State::Failed;
        assert!(needs_sync(t, 5001, 300), "状態が変わったらすぐ");
    }

    #[test]
    fn forgets_long_gone_and_state_roundtrips() {
        let mut m = BTreeMap::new();
        observe(&mut m, &[seen("x", State::Done), seen("y", State::Held)], &BTreeMap::new(), 100);
        m.get_mut("x").unwrap().synced = Some(Synced { state: State::Done, end: 100, at: 100 });
        let back = from_json(&to_json(&m));
        assert_eq!(back, m);
        observe(&mut m, &[seen("y", State::Held)], &BTreeMap::new(), 100 + FORGET_S + 1);
        assert!(!m.contains_key("x") && m.contains_key("y"));
        assert!(from_json(&serde_json::json!({"tracks": {"z": {"state": "??"}}})).is_empty());
    }

    #[test]
    fn event_id_is_base32hex() {
        let e = event_id("ta-1795282988-001");
        assert!(e.len() >= 5 && e.chars().all(|c| c.is_ascii_digit() || ('a'..='v').contains(&c)));
    }
}
