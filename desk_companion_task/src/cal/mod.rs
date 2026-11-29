//! task-cal: task-runner の作業の状態（待ち・実行中・完了・失敗など）を Google カレンダーの予定にする。既定オフ。
//!
//! - 読むのは札の置き場（`queue_dir`）と task-runner の記録だけ。task-runner・札には触らない（task-runner が止まっていても害はない）
//! - 作業 1 件 = 予定 1 件（予定の ID は札の id から決まる）。状態が変わるたびに件名・色・時刻を書き直す。動いている間は
//!   `running_refresh_s` ごとに終わりを今まで伸ばす
//! - カレンダーに出るのは札の件名（頼みの文の先頭 24 字まで）・頼む先・状態・時刻だけ。頼みの全文と答えは出さない
//! - 書けなかったときは次の見回りでやり直す（間隔は 30 秒から 10 分まで倍にする）。覚え（`state_dir/state.json`）は書けたあとに置く
pub mod config;
pub mod gcal;
pub mod plan;

use gcal::{Client, Http};
use plan::{Synced, Track};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

pub const STATE_FILE: &str = "state.json";
pub const BACKOFF_MIN_S: i64 = 30;
pub const BACKOFF_MAX_S: i64 = 600;
/// task-runner の記録は末尾のこの大きさだけ読む
const RUNNER_LOG_TAIL: u64 = 512 * 1024;

pub struct Log(Option<std::fs::File>);

impl Log {
    pub fn open(p: Option<&std::path::Path>) -> std::io::Result<Self> {
        Ok(Log(match p {
            Some(p) => {
                if let Some(d) = p.parent() {
                    std::fs::create_dir_all(d)?;
                }
                Some(crate::open_private(p, true)?)
            }
            None => None,
        }))
    }
    pub fn line(&mut self, m: &str) {
        let l = format!("{} task-cal {m}\n", crate::iso_utc(crate::unix_now()));
        match self.0.as_mut() {
            Some(f) => {
                let _ = f.write_all(l.as_bytes());
            }
            None => eprint!("{l}"),
        }
    }
}

pub struct Syncer<H: Http> {
    pub cfg: config::Config,
    pub client: Client<H>,
    pub tracks: BTreeMap<String, Track>,
    pub log: Log,
    /// 書けなかったあと、次に書こうとする時刻と、今の待ちの長さ
    retry_at: i64,
    backoff: i64,
}

fn state_path(cfg: &config::Config) -> PathBuf {
    cfg.state_dir.join(STATE_FILE)
}

impl<H: Http> Syncer<H> {
    pub fn new(cfg: config::Config, client: Client<H>, log: Log) -> Self {
        let tracks = std::fs::read_to_string(state_path(&cfg))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .map(|v| plan::from_json(&v))
            .unwrap_or_default();
        Self {
            cfg,
            client,
            tracks,
            log,
            retry_at: 0,
            backoff: 0,
        }
    }

    fn runner_logs(&self) -> BTreeMap<String, plan::LogTimes> {
        use std::io::{Read, Seek, SeekFrom};
        let Some(p) = &self.cfg.runner_log else {
            return BTreeMap::new();
        };
        let Ok(mut f) = std::fs::File::open(p) else {
            return BTreeMap::new();
        };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        let _ = f.seek(SeekFrom::Start(len.saturating_sub(RUNNER_LOG_TAIL)));
        let mut b = Vec::new();
        let _ = f.read_to_end(&mut b);
        plan::log_times(&String::from_utf8_lossy(&b))
    }

    fn save(&mut self) {
        let body = plan::to_json(&self.tracks).to_string();
        if let Err(e) = crate::write_private_atomic(&self.cfg.state_dir, STATE_FILE, body.as_bytes()) {
            self.log.line(&format!("event=save-fail err={:?}", e.kind()));
        }
    }

    /// 1 回の見回り。書いた件数を返す
    pub fn step(&mut self, now: i64) -> usize {
        let seen = plan::scan(&self.cfg.queue_dir);
        // 記録は、まだ見ていない札があるときだけ読む
        let logs = if seen.iter().any(|s| !self.tracks.contains_key(&s.id) || s.state.finished()) {
            self.runner_logs()
        } else {
            BTreeMap::new()
        };
        let before = self.tracks.clone();
        plan::observe(&mut self.tracks, &seen, &logs, now);
        let mut wrote = 0;
        if now >= self.retry_at {
            let refresh = self.cfg.running_refresh_s as i64;
            let ids: Vec<String> = self
                .tracks
                .iter()
                .filter(|(_, t)| plan::needs_sync(t, now, refresh))
                .map(|(id, _)| id.clone())
                .collect();
            for id in ids {
                let t = &self.tracks[&id];
                let (body, end) = plan::event_body(&id, t, now);
                let state = t.state;
                match self.client.put_event(&plan::event_id(&id), &body, now) {
                    Ok(how) => {
                        wrote += 1;
                        self.log.line(&format!("job={id} event=put state={} how={how:?}", state.key()));
                        if let Some(t) = self.tracks.get_mut(&id) {
                            t.synced = Some(Synced { state, end, at: now });
                        }
                        self.backoff = 0;
                    }
                    Err(e) => {
                        self.backoff = (self.backoff * 2).clamp(BACKOFF_MIN_S, BACKOFF_MAX_S);
                        self.retry_at = now + self.backoff;
                        self.log.line(&format!("job={id} event=put-fail retry_s={} why={e}", self.backoff));
                        break;
                    }
                }
            }
        }
        if self.tracks != before {
            self.save();
        }
        wrote
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gcal::Key;
    use std::collections::VecDeque;

    #[derive(Default)]
    struct Fake {
        replies: VecDeque<u16>,
        puts: Vec<serde_json::Value>,
    }
    impl Http for Fake {
        fn call(&mut self, m: &str, _u: &str, _b: Option<&str>, body: Option<&str>, form: bool) -> Result<(u16, String), String> {
            if form {
                return Ok((200, r#"{"access_token":"t","expires_in":3600}"#.into()));
            }
            if m == "PUT" {
                self.puts.push(serde_json::from_str(body.unwrap()).unwrap());
            }
            Ok((self.replies.pop_front().unwrap_or(200), "{}".into()))
        }
        fn sign(&mut self, _k: &str, _i: &[u8]) -> Result<Vec<u8>, String> {
            Ok(vec![0])
        }
    }

    fn setup(name: &str) -> (PathBuf, Syncer<Fake>) {
        let d = std::env::temp_dir().join(format!("task-cal-sync-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("q")).unwrap();
        let cfg = config::parse(&format!(
            r#"{{"enabled":true,"queue_dir":"{0}/q","state_dir":"{0}/s","key_file":"{0}/k","calendar_id":"c@x","runner_log":"{0}/runner.log"}}"#,
            d.display()
        ))
        .unwrap();
        let key = Key { client_email: "b@x".into(), private_key: "k".into() };
        let s = Syncer::new(cfg, Client::new(Fake::default(), key, "c@x".into()), Log(None));
        (d, s)
    }

    fn card(d: &std::path::Path, id: &str, ext: &str) {
        let q = d.join("q");
        for e in ["json", "running", "done", "failed"] {
            let _ = std::fs::remove_file(q.join(format!("{id}.{e}")));
        }
        std::fs::write(
            q.join(format!("{id}.{ext}")),
            format!(r#"{{"created":1000,"id":"{id}","request":"PR を見て","target":"claude","title":"PR を見て"}}"#),
        )
        .unwrap();
    }

    #[test]
    fn follows_a_job_through_its_states() {
        let (d, mut s) = setup("flow");
        card(&d, "t1", "json");
        assert_eq!(s.step(1000), 1);
        assert_eq!(s.step(1003), 0, "変わらなければ書かない");
        card(&d, "t1", "running");
        assert_eq!(s.step(1010), 1);
        assert_eq!(s.step(1010 + 299), 0);
        assert_eq!(s.step(1010 + 300), 1, "動いている間は終わりを伸ばす");
        card(&d, "t1", "done");
        assert_eq!(s.step(2000), 1);
        let p = &s.client.http.puts;
        let sums: Vec<&str> = p.iter().map(|b| b["summary"].as_str().unwrap()).collect();
        assert_eq!(sums, ["【待ち】PR を見て", "【実行中】PR を見て", "【実行中】PR を見て", "【完了】PR を見て"]);
        assert_eq!(p[3]["start"]["dateTime"], crate::iso_utc(1010));
        assert!(p[3]["description"].as_str().unwrap().contains("16 分 30 秒"));
        // 覚えは置き直しても続く（もう一度は書かない）
        let cfg = s.cfg.clone();
        let mut s2 = Syncer::new(cfg, Client::new(Fake::default(), Key { client_email: "b".into(), private_key: "k".into() }, "c".into()), Log(None));
        assert_eq!(s2.step(2010), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn backs_off_after_failure_and_keeps_unsynced() {
        let (d, mut s) = setup("fail");
        card(&d, "t1", "json");
        card(&d, "t2", "json");
        s.client.http.replies = VecDeque::from([500]);
        assert_eq!(s.step(1000), 0);
        assert_eq!(s.client.http.puts.len(), 1, "落ちたらその回はやめる");
        assert_eq!(s.step(1029), 0, "30 秒は待つ");
        assert_eq!(s.step(1030), 2);
        let _ = std::fs::remove_dir_all(&d);
    }
}
