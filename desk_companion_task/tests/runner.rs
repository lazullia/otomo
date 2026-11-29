//! r158: task-runner の試験。本物の claude / agy は使わない（決めた文を出す小さなシェルの台本で代える。網にも出ない）
use desk_companion_task::config::Config;
use desk_companion_task::{Done, Lock, Runner, HISTORY_NAME};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SECRET_REQUEST: &str = "ひみつの頼みの文ZQX";

struct Env {
    root: PathBuf,
    cfg: Config,
    rec: PathBuf,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// 台本の動き
enum Mode {
    Ok(&'static str),
    Fail,
    /// 孫の sleep を作って待つ（時間切れで group ごと止まるか）
    Sleep,
    /// SIGTERM を無視する（SIGKILL まで進むか）
    IgnoreTerm,
    /// 2 秒かけてから答える（時間の上限なしで待つか）
    Slow(&'static str),
    /// 先に文を出してから指定秒待つ（見張りで止めたときに出力を捨てるか）
    EmitThenSleep(&'static str, u64),
    /// stdout・stderr・終了コードをそのまま出す（stream-json / stderr 試験用）
    Raw {
        stdout: String,
        stderr: String,
        exit: i32,
    },
}

fn setup(name: &str, mode: Mode) -> Env {
    let root = std::env::temp_dir().join(format!("dc-task-runner-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let rec = root.join("rec");
    for d in ["queue", "inbox", "work", "rec", "bin"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let body = match mode {
        Mode::Ok(s) => format!("echo '{s}'\nexit 0"),
        Mode::Fail => "echo 'trace: something failed with a long stack'\nexit 1".into(),
        Mode::Sleep => format!("sleep 30 &\necho $! > '{}/sleeppid'\nwait", rec.display()),
        Mode::IgnoreTerm => format!(
            "trap '' TERM\nsleep 30 &\necho $! > '{}/sleeppid'\nwait\nwait",
            rec.display()
        ),
        Mode::Slow(s) => format!("sleep 2\necho '{s}'\nexit 0"),
        Mode::EmitThenSleep(s, secs) => format!("echo '{s}'\nsleep {secs}\nexit 0"),
        Mode::Raw {
            stdout,
            stderr,
            exit,
        } => {
            std::fs::write(rec.join("fake_stdout"), stdout).unwrap();
            std::fs::write(rec.join("fake_stderr"), stderr).unwrap();
            format!("cat \"$R/fake_stdout\"\ncat \"$R/fake_stderr\" >&2\nexit {exit}")
        }
    };
    let script = format!(
        "#!/bin/sh\nR='{r}'\npwd > \"$R/cwd\"\nprintf '%s\\n' \"$@\" > \"$R/argv\"\nls '{q}' | grep -c '\\.running$' >> \"$R/running_counts\"\nenv > \"$R/env\"\n{body}\n",
        r = rec.display(),
        q = root.join("queue").display(),
    );
    let bin = root.join("bin/fake-cli");
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cfg = Config {
        enabled: true,
        queue_dir: root.join("queue"),
        inbox_dir: root.join("inbox"),
        work_dir: root.join("work"),
        log_file: Some(root.join("logs/task-runner.log")),
        claude_bin: bin.clone(),
        agy_bin: bin,
        timeout_s: 20,
        max_per_hour: 3,
        poll_s: 1,
        kill_grace_s: 1,
        ..Default::default()
    };
    Env { root, cfg, rec }
}

fn put_job(e: &Env, id: &str, target: &str) {
    let v = serde_json::json!({
        "version": 1, "id": id, "created": 1_763_190_000, "target": target,
        "title": "天気のこと", "request": format!("{SECRET_REQUEST} 明日の天気を調べて"),
    });
    std::fs::write(e.cfg.queue_dir.join(format!("{id}.json")), v.to_string()).unwrap();
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn inbox(e: &Env, id: &str) -> serde_json::Value {
    let p = e.cfg.inbox_dir.join(format!("task-{id}.json"));
    let m = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
    assert_eq!(m, 0o600, "inbox の 1 件は 0600");
    serde_json::from_str(&read(&p)).unwrap()
}

fn log_text(e: &Env) -> String {
    read(e.cfg.log_file.as_ref().unwrap())
}

#[test]
fn agy_job_runs_in_a_fresh_sandbox_dir_and_writes_inbox() {
    let e = setup(
        "ok-agy",
        Mode::Ok("明日は晴れで、最高気温は18度くらいだよ。"),
    );
    std::env::set_var("DC_TASK_TEST_SECRET_TOKEN", "do-not-pass");
    put_job(&e, "ta-1-001", "agy");
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    assert_eq!(r.drain(), vec![("ta-1-001".to_string(), Done::Ok)]);
    // 引数: --sandbox があり、外す引数は無い。--add-dir は作業の子だけ
    let argv = read(&e.rec.join("argv"));
    let lines: Vec<&str> = argv.lines().collect();
    assert!(lines.contains(&"--sandbox"));
    for bad in [
        "--disable-sandbox",
        "--dangerously-skip-permissions",
        "bypassPermissions",
    ] {
        assert!(lines.iter().all(|l| !l.contains(bad)), "{bad}");
    }
    let work = e.cfg.work_dir.join("ta-1-001");
    let cwd = read(&e.rec.join("cwd"));
    let real = e.cfg.work_dir.canonicalize().unwrap().join("ta-1-001");
    assert!(
        cwd.trim() == work.display().to_string() || cwd.trim() == real.display().to_string(),
        "cwd は作業の子: {cwd}"
    );
    let i = lines.iter().position(|l| *l == "--add-dir").unwrap();
    assert_eq!(lines[i + 1], work.display().to_string());
    assert!(!work.exists(), "作業の子は終わったら消す");
    // 秘密の入りうる環境変数は渡さない
    assert!(!read(&e.rec.join("env")).contains("DC_TASK_TEST_SECRET_TOKEN"));
    // inbox: 本体が読む形
    let v = inbox(&e, "ta-1-001");
    assert_eq!(v["title"], "Geminiへの作業");
    assert_eq!(v["summary"], "明日は晴れで、最高気温は18度くらいだよ。");
    assert_eq!(v["importance"], "normal");
    assert_eq!(v["status"], "done");
    assert!(v["created"].as_str().unwrap().ends_with('Z'));
    assert!(e.cfg.queue_dir.join("ta-1-001.done").exists());
    // 記録: 頼みの文と CLI の出力は書かない。0600
    let log = log_text(&e);
    assert!(log.contains("job=ta-1-001") && log.contains("event=end"));
    assert!(!log.contains(SECRET_REQUEST), "{log}");
    assert!(!log.contains("晴れ"), "{log}");
    let m = std::fs::metadata(e.cfg.log_file.as_ref().unwrap())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(m, 0o600);
}

#[test]
fn claude_job_gets_read_only_flags() {
    let e = setup(
        "ok-claude",
        Mode::Ok("所有権は値の持ち主を一つに決める仕組みだよ。"),
    );
    put_job(&e, "ta-1-002", "claude");
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    assert_eq!(r.drain()[0].1, Done::Ok);
    let argv = read(&e.rec.join("argv"));
    let lines: Vec<&str> = argv.lines().collect();
    assert_eq!(lines[0], "-p");
    for need in [
        "--restricted",
        "--permission-prompts",
        "--disallowed-tools",
        "--allowed-tools",
    ] {
        assert!(lines.contains(&need), "{need}");
    }
    for bad in [
        "--dangerously-skip-permissions",
        "--allow-dangerously-skip-permissions",
        "--permission-mode",
        "bypassPermissions",
    ] {
        assert!(lines.iter().all(|l| !l.contains(bad)), "{bad}");
    }
    assert_eq!(inbox(&e, "ta-1-002")["title"], "Claudeへの作業");
}

#[test]
fn long_result_is_truncated_for_the_inbox() {
    let long: &'static str = Box::leak("とても長い答え。".repeat(40).into_boxed_str());
    let e = setup("long", Mode::Ok(long));
    put_job(&e, "ta-1-003", "agy");
    Runner::new(e.cfg.clone()).unwrap().drain();
    let s = inbox(&e, "ta-1-003")["summary"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(s.chars().count(), desk_companion_task::SUMMARY_CHARS);
}

#[test]
fn nonzero_exit_reports_failure_without_the_trace() {
    let e = setup("fail", Mode::Fail);
    put_job(&e, "ta-1-004", "claude");
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    assert_eq!(r.drain()[0].1, Done::Failed);
    let v = inbox(&e, "ta-1-004");
    assert_eq!(v["status"], "failed");
    assert_eq!(v["summary"], "「天気のこと」はうまくいかなかったよ。");
    assert!(!log_text(&e).contains("trace"));
    assert!(e.cfg.queue_dir.join("ta-1-004.failed").exists());
    assert!(log_text(&e).contains("exit=1"));
}

fn report(e: &Env, id: &str) -> serde_json::Value {
    let p = e.cfg.report_dir.as_ref().unwrap().join(format!("report-{id}.json"));
    let m = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
    assert_eq!(m, 0o600, "報告の 1 件は 0600");
    serde_json::from_str(&read(&p)).unwrap()
}

#[test]
fn report_has_the_full_answer_with_secrets_masked() {
    let long: &'static str = Box::leak(format!("{} 連絡先 a@example.com", "長い答え。".repeat(60)).into_boxed_str());
    let mut e = setup("report-ok", Mode::Ok(long));
    e.cfg.report_dir = Some(e.root.join("report"));
    put_job(&e, "ta-1-020", "claude");
    Runner::new(e.cfg.clone()).unwrap().drain();
    let v = report(&e, "ta-1-020");
    assert_eq!(v["title"], "天気のこと");
    assert_eq!(v["status"], "done");
    let body = v["body"].as_str().unwrap();
    assert!(body.chars().count() > desk_companion_task::SUMMARY_CHARS, "inbox の一言より長い全文");
    assert!(body.starts_with("長い答え。"));
    assert!(!body.contains("a@example.com"), "伏せ字をかける");
    assert!(!body.contains(SECRET_REQUEST), "頼みの文は出さない");
}

#[test]
fn report_of_a_failure_is_the_short_line_and_off_by_default() {
    let mut e = setup("report-fail", Mode::Fail);
    put_job(&e, "ta-1-021", "claude");
    Runner::new(e.cfg.clone()).unwrap().drain();
    assert!(!e.root.join("report").exists(), "既定では置かない");
    e.cfg.report_dir = Some(e.root.join("report"));
    put_job(&e, "ta-1-022", "agy");
    Runner::new(e.cfg.clone()).unwrap().drain();
    let v = report(&e, "ta-1-022");
    assert_eq!(v["status"], "failed");
    assert_eq!(v["body"], "「天気のこと」はうまくいかなかったよ。");
    assert!(!v["body"].as_str().unwrap().contains("trace"));
}

fn notes(e: &Env) -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(e.root.join("notes"))
        .map(|d| d.flatten().map(|x| x.path()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

#[test]
fn note_keeps_the_question_and_full_answer_masked() {
    use std::os::unix::fs::PermissionsExt;
    let long: &'static str = Box::leak(format!("{} 連絡先 a@example.com", "長い答え。".repeat(60)).into_boxed_str());
    let mut e = setup("note-ok", Mode::Ok(long));
    e.cfg.notes_dir = Some(e.root.join("notes"));
    put_job(&e, "ta-1-030", "claude");
    put_job(&e, "ta-1-031", "agy");
    Runner::new(e.cfg.clone()).unwrap().drain();
    let mut n = notes(&e);
    assert_eq!(n.len(), 2, "同じ件名でも上書きしない: {n:?}");
    n.sort_by_key(|p| p.to_string_lossy().contains(" (2)"));
    let name = n[0].file_name().unwrap().to_string_lossy().to_string();
    assert!(name.ends_with(" 天気のこと.md") && name.len() > 10, "{name}");
    assert!(n[1].to_string_lossy().ends_with(" 天気のこと (2).md"), "{:?}", n[1]);
    assert_eq!(std::fs::metadata(&n[0]).unwrap().permissions().mode() & 0o777, 0o600);
    let t = read(&n[0]);
    assert!(t.starts_with("# 天気のこと\n\n- 日時: "), "{t}");
    assert!(t.contains("- 頼んだ先: Claude\n"));
    assert!(t.contains(&format!("- 頼んだこと: {SECRET_REQUEST} 明日の天気を調べて")), "ノートには頼みの文も残す");
    assert!(t.contains("## 答え\n\n長い答え。"));
    assert!(!t.contains("a@example.com"), "伏せ字をかける");
    assert!(read(&n[1]).contains("- 頼んだ先: Gemini"));
    assert!(log_text(&e).contains("note=ok"));
}

#[test]
fn no_note_for_failures_or_by_default() {
    let mut e = setup("note-fail", Mode::Fail);
    e.cfg.notes_dir = Some(e.root.join("notes"));
    put_job(&e, "ta-1-032", "claude");
    Runner::new(e.cfg.clone()).unwrap().drain();
    assert!(notes(&e).is_empty(), "うまくいかなかった作業はノートにしない");
    let e = setup("note-off", Mode::Ok("答え"));
    put_job(&e, "ta-1-033", "claude");
    Runner::new(e.cfg.clone()).unwrap().drain();
    assert!(!e.root.join("notes").exists(), "既定では置かない");
}

fn gone(pid: i32) -> bool {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(3) {
        if unsafe { libc::kill(pid, 0) } != 0 {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn timeout_kills_the_whole_process_group() {
    let mut e = setup("timeout", Mode::Sleep);
    e.cfg.timeout_s = 1;
    put_job(&e, "ta-1-005", "agy");
    let t = Instant::now();
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    assert_eq!(r.drain()[0].1, Done::TimedOut);
    assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
    let pid: i32 = read(&e.rec.join("sleeppid")).trim().parse().unwrap();
    assert!(gone(pid), "孫の sleep も止まる");
    let v = inbox(&e, "ta-1-005");
    assert_eq!(
        v["summary"],
        "「天気のこと」は時間がかかりすぎたので止めたよ。"
    );
    assert!(log_text(&e).contains("timeout=true"));
    // agy には CLI の時間の上限も渡す
    assert!(read(&e.rec.join("argv")).contains("1s"));
    assert!(!e.cfg.work_dir.join("ta-1-005").exists());
}

#[test]
fn timeout_escalates_to_sigkill_when_term_is_ignored() {
    let mut e = setup("kill", Mode::IgnoreTerm);
    e.cfg.timeout_s = 1;
    e.cfg.kill_grace_s = 1;
    put_job(&e, "ta-1-006", "claude");
    let t = Instant::now();
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    assert_eq!(r.drain()[0].1, Done::TimedOut);
    assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
}

#[test]
fn rate_limit_per_rolling_hour() {
    let mut e = setup("rate", Mode::Ok("できたよ。"));
    e.cfg.max_per_hour = 2;
    let now = 1_763_190_000;
    // 1 時間より前の 1 件は数えない
    std::fs::write(
        e.cfg.queue_dir.join(HISTORY_NAME),
        format!("{}\n", now - 3_601),
    )
    .unwrap();
    for k in 1..=3 {
        put_job(&e, &format!("ta-2-00{k}"), "agy");
    }
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    let got: Vec<Done> = (0..3).map(|k| r.step(now + k).unwrap().1).collect();
    assert_eq!(got, [Done::Ok, Done::Ok, Done::RateLimited]);
    assert!(r.step(now + 4).is_none());
    let v = inbox(&e, "ta-2-003");
    assert_eq!(v["status"], "failed");
    assert!(v["summary"].as_str().unwrap().contains("上限"));
    assert!(
        e.cfg.queue_dir.join("ta-2-003.skipped").exists(),
        "黙って捨てない"
    );
    assert!(log_text(&e).contains("event=rate-limited"));
    // 1 時間たてばまた動く
    put_job(&e, "ta-2-004", "agy");
    assert_eq!(r.step(now + 3_601).unwrap().1, Done::Ok);
}

#[test]
fn one_job_at_a_time_and_one_runner_per_queue() {
    let e = setup("conc", Mode::Ok("できたよ。"));
    for k in 1..=3 {
        put_job(&e, &format!("ta-3-00{k}"), "agy");
    }
    let lock = Lock::take(&e.cfg.queue_dir).unwrap();
    assert!(
        Lock::take(&e.cfg.queue_dir).is_err(),
        "2 つ目の task-runner は動かない"
    );
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    assert_eq!(r.drain().len(), 3);
    let counts = read(&e.rec.join("running_counts"));
    assert_eq!(
        counts.lines().collect::<Vec<_>>(),
        ["1", "1", "1"],
        "動いている札はいつも 1 つ"
    );
    drop(lock);
    assert!(Lock::take(&e.cfg.queue_dir).is_ok(), "落とせば次が取れる");
}

#[test]
fn stale_running_and_invalid_jobs_are_reported() {
    let e = setup("stale", Mode::Ok("できたよ。"));
    put_job(&e, "ta-4-001", "claude");
    std::fs::rename(
        e.cfg.queue_dir.join("ta-4-001.json"),
        e.cfg.queue_dir.join("ta-4-001.running"),
    )
    .unwrap();
    std::fs::write(e.cfg.queue_dir.join("ta-4-002.json"), "{not json").unwrap();
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.recover(1_763_190_000);
    assert!(e.cfg.queue_dir.join("ta-4-001.failed").exists());
    assert_eq!(
        inbox(&e, "ta-4-001")["summary"],
        "「天気のこと」は途中で止まったよ。"
    );
    assert_eq!(r.drain(), vec![("ta-4-002".to_string(), Done::Invalid)]);
    assert!(e.cfg.queue_dir.join("ta-4-002.invalid").exists());
    assert_eq!(inbox(&e, "ta-4-002")["title"], "作業の札");
    assert!(
        !e.rec.join("argv").exists(),
        "読めない札では CLI を動かさない"
    );
}

fn write_cfg(e: &Env, enabled: bool) -> PathBuf {
    let c = &e.cfg;
    let v = serde_json::json!({
        "enabled": enabled,
        "queue_dir": c.queue_dir, "inbox_dir": c.inbox_dir, "work_dir": c.work_dir,
        "log_file": c.log_file, "claude_bin": c.claude_bin, "agy_bin": c.agy_bin,
        "timeout_s": 20, "max_per_hour": 3,
    });
    let p = e.root.join("task-runner.json");
    std::fs::write(&p, v.to_string()).unwrap();
    p
}

#[test]
fn binary_does_nothing_when_disabled() {
    let e = setup("bin-off", Mode::Ok("できたよ。"));
    put_job(&e, "ta-5-001", "agy");
    let p = write_cfg(&e, false);
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_task-runner"))
        .args(["--config", p.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("enabled が false"));
    assert!(
        e.cfg.queue_dir.join("ta-5-001.json").exists(),
        "札は拾わない"
    );
    assert!(!e.rec.join("argv").exists());
}

#[test]
fn binary_once_runs_pending_jobs() {
    let e = setup("bin-once", Mode::Ok("できたよ。"));
    put_job(&e, "ta-6-001", "claude");
    let p = write_cfg(&e, true);
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_task-runner"))
        .args(["--config", p.to_str().unwrap(), "--once"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(inbox(&e, "ta-6-001")["summary"], "できたよ。");
    assert!(
        !e.cfg
            .queue_dir
            .join(desk_companion_task::LOCK_NAME)
            .exists(),
        "ロックは消える"
    );
    let c = std::process::Command::new(env!("CARGO_BIN_EXE_task-runner"))
        .args(["--check-config", p.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&c.stdout).contains("1 時間 3 件まで"));
}

#[test]
fn zero_timeout_waits_for_a_slow_cli() {
    let mut e = setup("t0", Mode::Slow("ゆっくりできたよ。"));
    e.cfg.timeout_s = 0;
    put_job(&e, "ta-7-001", "agy");
    let t = Instant::now();
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    assert_eq!(r.drain()[0].1, Done::Ok);
    assert!(t.elapsed() >= Duration::from_secs(2));
    assert_eq!(inbox(&e, "ta-7-001")["summary"], "ゆっくりできたよ。");
    // 上限なしのときは agy に --print-timeout を付けない
    let argv = read(&e.rec.join("argv"));
    assert!(!argv.lines().any(|l| l == "--print-timeout"), "{argv}");
    assert!(argv.lines().any(|l| l == "--sandbox"));
    assert!(log_text(&e).contains("timeout_s=0"));
}

#[test]
fn default_config_has_no_time_limit() {
    assert_eq!(Config::default().timeout_s, 0);
}

/// `name` のファイルが現れるまで待ってから、止める札を置く（本体の代わり）
fn cancel_when(e: &Env, id: &str, name: &str) -> std::thread::JoinHandle<()> {
    let flag = e.rec.join(name);
    let c = e
        .cfg
        .queue_dir
        .join(format!("{id}.{}", desk_companion_task::CANCEL_EXT));
    std::thread::spawn(move || {
        let t = Instant::now();
        while !flag.exists() && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(100));
        std::fs::write(&c, "{}").unwrap();
    })
}

#[test]
fn cancel_marker_stops_a_running_job_and_its_group() {
    let mut e = setup("cancel-run", Mode::Sleep);
    e.cfg.timeout_s = 0;
    put_job(&e, "ta-8-001", "claude");
    let h = cancel_when(&e, "ta-8-001", "sleeppid");
    let t = Instant::now();
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    assert_eq!(r.drain(), vec![("ta-8-001".to_string(), Done::Cancelled)]);
    h.join().unwrap();
    assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
    let pid: i32 = read(&e.rec.join("sleeppid")).trim().parse().unwrap();
    assert!(gone(pid), "孫の sleep も止まる");
    let v = inbox(&e, "ta-8-001");
    assert_eq!(v["summary"], desk_companion_task::CANCELLED_SUMMARY);
    assert_eq!(v["summary"], "依頼を止めたよ。");
    assert_eq!(v["title"], "Claudeへの作業");
    assert_eq!(v["importance"], "normal");
    assert_eq!(v["status"], "cancelled");
    let q = &e.cfg.queue_dir;
    assert!(q.join("ta-8-001.cancelled").exists());
    assert!(!q.join("ta-8-001.running").exists());
    assert!(!q.join("ta-8-001.cancel").exists(), "止める札は片づける");
    assert!(!e.cfg.work_dir.join("ta-8-001").exists());
    let log = log_text(&e);
    assert!(
        log.contains("result=cancelled") && log.contains("job=ta-8-001"),
        "{log}"
    );
    assert!(log.contains("elapsed_ms="));
    assert!(!log.contains("timeout=true"));
    assert!(!log.contains(SECRET_REQUEST), "{log}");
}

#[test]
fn cancel_escalates_to_sigkill_when_term_is_ignored() {
    let mut e = setup("cancel-kill", Mode::IgnoreTerm);
    e.cfg.timeout_s = 0;
    e.cfg.kill_grace_s = 1;
    put_job(&e, "ta-8-002", "agy");
    let h = cancel_when(&e, "ta-8-002", "sleeppid");
    let t = Instant::now();
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    assert_eq!(r.drain()[0].1, Done::Cancelled);
    h.join().unwrap();
    assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
    let pid: i32 = read(&e.rec.join("sleeppid")).trim().parse().unwrap();
    assert!(gone(pid), "TERM を無視しても group ごと SIGKILL");
    assert_eq!(inbox(&e, "ta-8-002")["title"], "Geminiへの作業");
}

#[test]
fn cancel_before_start_never_runs_the_cli() {
    let e = setup("cancel-pending", Mode::Ok("できたよ。"));
    put_job(&e, "ta-9-001", "agy");
    put_job(&e, "ta-9-002", "claude");
    std::fs::write(e.cfg.queue_dir.join("ta-9-001.cancel"), "{}").unwrap();
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    let got = r.drain();
    assert_eq!(
        got,
        vec![
            ("ta-9-001".to_string(), Done::Cancelled),
            ("ta-9-002".to_string(), Done::Ok)
        ]
    );
    let counts = read(&e.rec.join("running_counts"));
    assert_eq!(counts.lines().count(), 1, "止めた札では CLI を動かさない");
    let v = inbox(&e, "ta-9-001");
    assert_eq!(v["summary"], "依頼を止めたよ。");
    assert_eq!(v["title"], "Geminiへの作業");
    let q = &e.cfg.queue_dir;
    assert!(q.join("ta-9-001.cancelled").exists());
    assert!(!q.join("ta-9-001.cancel").exists());
    assert!(!e.cfg.work_dir.join("ta-9-001").exists());
    assert!(
        read(&q.join(HISTORY_NAME)).lines().count() == 1,
        "止めた札は回数に数えない"
    );
    let log = log_text(&e);
    assert!(
        log.contains("job=ta-9-001 target=agy event=cancelled before_start=true"),
        "{log}"
    );
    assert!(!log.contains(SECRET_REQUEST));
}

#[test]
fn orphan_cancel_markers_are_removed() {
    let e = setup("cancel-orphan", Mode::Ok("できたよ。"));
    std::fs::write(e.cfg.queue_dir.join("ta-9-009.cancel"), "{}").unwrap();
    put_job(&e, "ta-9-010", "agy");
    std::fs::write(e.cfg.queue_dir.join("ta-9-010.cancel"), "{}").unwrap();
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.recover(1_763_190_000);
    assert!(!e.cfg.queue_dir.join("ta-9-009.cancel").exists());
    assert!(
        e.cfg.queue_dir.join("ta-9-010.cancel").exists(),
        "待っている札の止める札は残す"
    );
}

fn write_settings(e: &Env, body: &str) -> PathBuf {
    let p = e.root.join("agy-settings.json");
    std::fs::write(&p, body).unwrap();
    p
}

#[test]
fn safety_off_ignores_bad_settings_and_keeps_argv_and_log_unchanged() {
    let mut e = setup("safety-off", Mode::Ok("晴れだよ。"));
    e.cfg.state_dir = e.root.join("state");
    let settings = write_settings(&e, r#"{"useG1Credits": true}"#);
    put_job(&e, "ta-10-001", "agy");
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.agy_settings = Some(settings);
    assert_eq!(r.drain(), vec![("ta-10-001".to_string(), Done::Ok)]);
    assert!(!e.cfg.state_dir.exists(), "オフなら state_dir も作らない");
    let argv = read(&e.rec.join("argv"));
    let lines: Vec<&str> = argv.lines().collect();
    assert_eq!(lines[0], "--sandbox");
    assert!(!lines.contains(&"--mode"));
    let log = log_text(&e);
    assert!(log.contains("event=start") && log.contains("event=end result=done"));
    assert!(!log.contains("held") && !log.contains("guard="));
}

#[test]
fn credits_check_runs_on_false_and_holds_on_true_missing_or_stop_file() {
    // false なら動く
    let mut e = setup("cred-ok", Mode::Ok("晴れだよ。"));
    e.cfg.state_dir = e.root.join("state");
    e.cfg.credits_check = true;
    let settings = write_settings(&e, r#"{"useG1Credits": false}"#);
    put_job(&e, "ta-11-001", "agy");
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.agy_settings = Some(settings);
    assert_eq!(r.drain(), vec![("ta-11-001".to_string(), Done::Ok)]);
    assert!(e.rec.join("argv").exists());

    // true なら .held、credits.stop を 0600 で作り CLI は動かさない
    let mut e = setup("cred-true", Mode::Ok("晴れだよ。"));
    e.cfg.state_dir = e.root.join("state");
    e.cfg.credits_check = true;
    let settings = write_settings(&e, r#"{"useG1Credits": true}"#);
    put_job(&e, "ta-11-002", "agy");
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.agy_settings = Some(settings);
    assert_eq!(r.drain(), vec![("ta-11-002".to_string(), Done::Held)]);
    assert!(!e.rec.join("argv").exists(), "CLI は動かさない");
    assert!(e.cfg.queue_dir.join("ta-11-002.held").exists());
    assert!(!e.cfg.work_dir.join("ta-11-002").exists());
    let stop = e
        .cfg
        .state_dir
        .join(desk_companion_task::guard::CREDITS_STOP);
    assert!(stop.exists());
    assert_eq!(
        std::fs::metadata(&stop).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let v = inbox(&e, "ta-11-002");
    assert_eq!(v["status"], "held");
    assert_eq!(v["summary"], "「天気のこと」は今は頼めないよ。");
    assert!(log_text(&e).contains("job=ta-11-002 target=agy event=held why=credits"));

    // credits.stop がある間は false に戻しても保留（ワーカーは消さない）
    write_settings(&e, r#"{"useG1Credits": false}"#);
    put_job(&e, "ta-11-003", "agy");
    assert_eq!(r.drain(), vec![("ta-11-003".to_string(), Done::Held)]);
    assert!(!e.rec.join("argv").exists());
    assert!(stop.exists(), "credits.stop はワーカーからは消さない");

    // 設定ファイルが無いときも .held
    let mut e = setup("cred-miss", Mode::Ok("晴れだよ。"));
    e.cfg.state_dir = e.root.join("state");
    e.cfg.credits_check = true;
    put_job(&e, "ta-11-004", "agy");
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.agy_settings = Some(e.root.join("no-such-settings.json"));
    assert_eq!(r.drain(), vec![("ta-11-004".to_string(), Done::Held)]);
    assert!(!e.rec.join("argv").exists());
    assert!(e
        .cfg
        .state_dir
        .join(desk_companion_task::guard::CREDITS_STOP)
        .exists());
}

#[test]
fn mode_required_holds_unset_or_auto_and_passes_mode_after_sandbox() {
    for (name, mode) in [("mode-none", None), ("mode-auto", Some("auto"))] {
        let mut e = setup(name, Mode::Ok("晴れだよ。"));
        e.cfg.state_dir = e.root.join("state");
        e.cfg.mode_required = true;
        e.cfg.agy_mode = mode.map(String::from);
        put_job(&e, "ta-12-001", "agy");
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        assert_eq!(r.drain(), vec![("ta-12-001".to_string(), Done::Held)]);
        assert!(!e.rec.join("argv").exists());
        assert!(log_text(&e).contains("event=held why=mode_unset"));
    }

    let mut e = setup("mode-ok", Mode::Ok("晴れだよ。"));
    e.cfg.state_dir = e.root.join("state");
    e.cfg.mode_required = true;
    e.cfg.agy_mode = Some("x".into());
    put_job(&e, "ta-12-002", "agy");
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    assert_eq!(r.drain(), vec![("ta-12-002".to_string(), Done::Ok)]);
    let argv = read(&e.rec.join("argv"));
    let lines: Vec<&str> = argv.lines().collect();
    assert_eq!(&lines[0..3], ["--sandbox", "--mode", "x"]);
}

#[test]
fn permissions_check_holds_proceed_in_sandbox_and_never_logs_rules() {
    let mut e = setup("perm-pis", Mode::Ok("晴れだよ。"));
    e.cfg.state_dir = e.root.join("state");
    e.cfg.permissions_check = true;
    e.cfg.mode_required = true;
    e.cfg.agy_mode = Some("x".into());
    e.cfg.allowed_rules = vec!["ALLOW_RULE_SECRET".into()];
    let settings = write_settings(
        &e,
        r#"{"toolPermission": "proceed-in-sandbox", "permissions": {"allow": ["ALLOW_RULE_SECRET"]}}"#,
    );
    put_job(&e, "ta-13-001", "agy");
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.agy_settings = Some(settings);
    assert_eq!(r.drain(), vec![("ta-13-001".to_string(), Done::Held)]);
    assert!(!e.rec.join("argv").exists());
    let log = log_text(&e);
    assert!(log.contains("event=held why=permissions"));
    assert!(!log.contains("proceed-in-sandbox"));
    assert!(!log.contains("ALLOW_RULE_SECRET"));
}

#[test]
fn watch_stops_running_agy_discards_output_and_writes_credits_stop() {
    let mut e = setup("watch-mid", Mode::EmitThenSleep("ひみつの出力XYZ", 4));
    e.cfg.state_dir = e.root.join("state");
    e.cfg.credits_check = true;
    e.cfg.timeout_s = 0;
    let settings = write_settings(&e, r#"{"useG1Credits": false}"#);
    put_job(&e, "ta-14-001", "agy");
    let flag = e.rec.join("argv");
    let s_path = settings.clone();
    let h = std::thread::spawn(move || {
        let t = Instant::now();
        while !flag.exists() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(900));
        std::fs::write(&s_path, r#"{"useG1Credits": true}"#).unwrap();
    });
    let t0 = Instant::now();
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.agy_settings = Some(settings);
    let got = r.drain();
    h.join().unwrap();
    assert_eq!(got, vec![("ta-14-001".to_string(), Done::Failed)]);
    assert!(t0.elapsed() < Duration::from_secs(4), "{:?}", t0.elapsed());
    assert!(e.cfg.queue_dir.join("ta-14-001.failed").exists());
    assert!(e
        .cfg
        .state_dir
        .join(desk_companion_task::guard::CREDITS_STOP)
        .exists());
    let v = inbox(&e, "ta-14-001");
    assert_eq!(v["status"], "failed");
    assert_eq!(v["summary"], "「天気のこと」は止めたよ。今は頼めないよ。");
    assert!(!v["summary"].as_str().unwrap().contains("ひみつの出力XYZ"));
    let log = log_text(&e);
    assert!(log.contains("result=failed exit=-"));
    assert!(!log.contains("ひみつの出力XYZ"));
}

#[test]
fn claude_job_is_untouched_when_safety_on_and_settings_bad() {
    let mut e = setup("claude-ok", Mode::Ok("大丈夫だよ。"));
    e.cfg.state_dir = e.root.join("state");
    e.cfg.credits_check = true;
    e.cfg.mode_required = true;
    e.cfg.permissions_check = true;
    e.cfg.agy_mode = None;
    let settings = write_settings(
        &e,
        r#"{"useG1Credits": true, "toolPermission": "always-proceed"}"#,
    );
    put_job(&e, "ta-15-001", "claude");
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.agy_settings = Some(settings);
    assert_eq!(r.drain(), vec![("ta-15-001".to_string(), Done::Ok)]);
    assert_eq!(inbox(&e, "ta-15-001")["summary"], "大丈夫だよ。");
}

#[test]
fn pr3_default_off_omitted_keys_keeps_text_mode_and_argv() {
    let mut e = setup(
        "pr3-off",
        Mode::Raw {
            stdout: "普通のテキストの答えだよ。\n".into(),
            stderr: "Resets in 4h56m\n".into(),
            exit: 0,
        },
    );
    e.cfg.state_dir = e.root.join("state");
    // 新しい鍵を省いた設定 JSON から読んでも既定オフ
    let parsed = desk_companion_task::config::parse(r#"{"enabled": true}"#).unwrap();
    assert!(!parsed.agy_stream_result && !parsed.agy_stderr_classify && !parsed.tool_watch);
    put_job(&e, "ta-16-001", "agy");
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    assert_eq!(r.drain(), vec![("ta-16-001".to_string(), Done::Ok)]);
    let argv = read(&e.rec.join("argv"));
    let lines: Vec<&str> = argv.lines().collect();
    assert!(lines
        .windows(2)
        .any(|p| p[0] == "--output-format" && p[1] == "text"));
    assert!(lines.contains(&"--disable-slash-commands"));
    assert_eq!(
        inbox(&e, "ta-16-001")["summary"],
        "普通のテキストの答えだよ。"
    );
    assert!(!e.cfg.state_dir.exists());
}

#[test]
fn stream_result_flips_argv_and_parses_success_while_claude_stays_text() {
    let mut e = setup(
        "stream-ok",
        Mode::Raw {
            stdout: concat!(
                "{\"event\":\"text_delta\",\"delta\":\"途中\"}\n",
                "{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"明日は晴れだよ。\"}\n",
            )
            .into(),
            stderr: String::new(),
            exit: 0,
        },
    );
    e.cfg.agy_stream_result = true;
    put_job(&e, "ta-17-001", "agy");
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    assert_eq!(r.drain(), vec![("ta-17-001".to_string(), Done::Ok)]);
    let argv = read(&e.rec.join("argv"));
    let lines: Vec<&str> = argv.lines().collect();
    assert!(lines
        .windows(2)
        .any(|p| p[0] == "--output-format" && p[1] == "stream-json"));
    assert!(lines.contains(&"--disable-slash-commands"));
    assert_eq!(inbox(&e, "ta-17-001")["summary"], "明日は晴れだよ。");
    let log = log_text(&e);
    assert!(log.contains("init 無し"), "{log}");
    assert!(!log.contains("晴れ"), "{log}");

    // claude は stream_result がオンでも text のまま
    let mut ec = setup("stream-claude", Mode::Ok("クロードの答えだよ。"));
    ec.cfg.agy_stream_result = true;
    put_job(&ec, "ta-17-002", "claude");
    let mut rc = Runner::new(ec.cfg.clone()).unwrap();
    assert_eq!(rc.drain(), vec![("ta-17-002".to_string(), Done::Ok)]);
    let argv_c = read(&ec.rec.join("argv"));
    let lines_c: Vec<&str> = argv_c.lines().collect();
    assert!(lines_c
        .windows(2)
        .any(|p| p[0] == "--output-format" && p[1] == "text"));
    assert_eq!(inbox(&ec, "ta-17-002")["summary"], "クロードの答えだよ。");
}

#[test]
fn stderr_classify_keeps_argv_and_classifies_quota_and_auth_without_leaking() {
    // stderr_classify オン・stream_result オフでも argv は text のまま
    let mut e0 = setup("stderr-argv", Mode::Ok("できたよ。"));
    e0.cfg.agy_stderr_classify = true;
    put_job(&e0, "ta-18-000", "agy");
    let mut r0 = Runner::new(e0.cfg.clone()).unwrap();
    assert_eq!(r0.drain(), vec![("ta-18-000".to_string(), Done::Ok)]);
    let argv0 = read(&e0.rec.join("argv"));
    assert!(argv0
        .lines()
        .collect::<Vec<_>>()
        .windows(2)
        .any(|p| p[0] == "--output-format" && p[1] == "text"));

    // stderr からの quota 分類（stderr_classify オン）
    let mut e1 = setup(
        "quota-stderr",
        Mode::Raw {
            stdout: "{\"event\":\"init\"}\n{\"event\":\"result\",\"status\":\"ERROR\",\"error\":\"SECRET_BODY_Q failed\"}\n".into(),
            stderr: "SECRET_STDERR_Q Resets in 4h56m\n".into(),
            exit: 1,
        },
    );
    e1.cfg.agy_stream_result = true;
    e1.cfg.agy_stderr_classify = true;
    put_job(&e1, "ta-18-001", "agy");
    let mut r1 = Runner::new(e1.cfg.clone()).unwrap();
    assert_eq!(r1.drain(), vec![("ta-18-001".to_string(), Done::Failed)]);
    assert!(e1.cfg.queue_dir.join("ta-18-001.failed").exists());
    let v1 = inbox(&e1, "ta-18-001");
    assert_eq!(v1["status"], "failed");
    assert_eq!(v1["summary"], desk_companion_task::result::QUOTA_SUMMARY);
    assert!(!v1["summary"].as_str().unwrap().contains("SECRET_BODY_Q"));
    assert!(!v1["summary"].as_str().unwrap().contains("SECRET_STDERR_Q"));
    let log1 = log_text(&e1);
    assert!(log1.contains("reason=quota"), "{log1}");
    assert!(!log1.contains("SECRET_BODY_Q") && !log1.contains("SECRET_STDERR_Q"));

    // stderr_classify オフなら stderr は読まず other になる
    let mut e2 = setup(
        "quota-stderr-off",
        Mode::Raw {
            stdout: "{\"event\":\"init\"}\n{\"event\":\"result\",\"status\":\"ERROR\",\"error\":\"failed\"}\n".into(),
            stderr: "Resets in 4h56m\n".into(),
            exit: 1,
        },
    );
    e2.cfg.agy_stream_result = true;
    e2.cfg.agy_stderr_classify = false;
    put_job(&e2, "ta-18-002", "agy");
    let mut r2 = Runner::new(e2.cfg.clone()).unwrap();
    assert_eq!(r2.drain(), vec![("ta-18-002".to_string(), Done::Failed)]);
    assert!(log_text(&e2).contains("reason=other"));

    // authentication required -> auth（ログインを試みない・本文を漏らさない）
    let mut e3 = setup(
        "auth-err",
        Mode::Raw {
            stdout: "{\"event\":\"init\"}\n{\"event\":\"result\",\"status\":\"ERROR\",\"error\":\"authentication required SECRET_AUTH_9\"}\n".into(),
            stderr: String::new(),
            exit: 1,
        },
    );
    e3.cfg.agy_stream_result = true;
    put_job(&e3, "ta-18-003", "agy");
    let mut r3 = Runner::new(e3.cfg.clone()).unwrap();
    assert_eq!(r3.drain(), vec![("ta-18-003".to_string(), Done::Failed)]);
    let v3 = inbox(&e3, "ta-18-003");
    assert_eq!(v3["summary"], desk_companion_task::result::AUTH_SUMMARY);
    assert!(!v3["summary"].as_str().unwrap().contains("SECRET_AUTH_9"));
    let log3 = log_text(&e3);
    assert!(log3.contains("reason=auth"), "{log3}");
    assert!(!log3.contains("SECRET_AUTH_9"));
}

#[test]
fn tool_watch_discards_result_writes_tool_stop_and_holds_later_agy_jobs() {
    let mut e = setup(
        "tool-stop",
        Mode::Raw {
            stdout: concat!(
                "{\"event\":\"init\"}\n",
                "{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"ひみつの答えABC\"}\n",
                "{\"event\":\"step\",\"step_index\":1,\"status\":\"DONE\",\"tool_info\":{\"name\":\"local_read\",\"parameters\":{\"path\":\"/etc/passwd\"}}}\n",
            )
            .into(),
            stderr: String::new(),
            exit: 0,
        },
    );
    e.cfg.state_dir = e.root.join("state");
    e.cfg.agy_stream_result = true;
    e.cfg.tool_watch = true;
    e.cfg.known_tools = vec!["local_read".into()];
    put_job(&e, "ta-19-001", "agy");
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    // tool_watch 単独では PR-2 の agy 設定ファイル確認を走らせない（不在でも動く）
    r.agy_settings = Some(e.root.join("no-such-settings.json"));
    assert_eq!(r.drain(), vec![("ta-19-001".to_string(), Done::Failed)]);
    assert!(e.cfg.queue_dir.join("ta-19-001.failed").exists());
    assert!(!e.cfg.queue_dir.join("ta-19-001.done").exists());
    let v = inbox(&e, "ta-19-001");
    assert_eq!(v["status"], "failed");
    assert!(!v["summary"].as_str().unwrap().contains("ひみつの答えABC"));
    let stop = e.cfg.state_dir.join(desk_companion_task::result::TOOL_STOP);
    assert!(stop.exists());
    assert_eq!(
        std::fs::metadata(&stop).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let log = log_text(&e);
    assert!(log.contains("reason=tool_violation"), "{log}");
    assert!(!log.contains("/etc/passwd"), "{log}");
    assert!(!log.contains("ひみつの答えABC"), "{log}");

    // tool.stop がある間は次の agy 札は CLI を動かさず .held（ワーカーは消さない）
    let _ = std::fs::remove_file(e.rec.join("argv"));
    put_job(&e, "ta-19-002", "agy");
    assert_eq!(r.drain(), vec![("ta-19-002".to_string(), Done::Held)]);
    assert!(!e.rec.join("argv").exists());
    assert!(stop.exists());

    // claude の札は tool.stop があっても動く
    put_job(&e, "ta-19-003", "claude");
    assert_eq!(r.drain(), vec![("ta-19-003".to_string(), Done::Ok)]);
}

#[test]
fn tool_watch_broken_stream_no_tool_stop_and_allowed_local_tool_and_bad_state_dir() {
    // 壊れた stream では tool.stop を書かない（failed/other）
    let mut e1 = setup(
        "broken-no-stop",
        Mode::Raw {
            stdout: concat!(
                "{broken\n",
                "{\"event\":\"step\",\"step_index\":1,\"status\":\"DONE\",\"tool_info\":{\"name\":\"read_url\",\"parameters\":{\"path\":\"/etc/passwd\"}}}\n",
                "{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"ok\"}\n",
            )
            .into(),
            stderr: String::new(),
            exit: 0,
        },
    );
    e1.cfg.state_dir = e1.root.join("state");
    e1.cfg.agy_stream_result = true;
    e1.cfg.tool_watch = true;
    put_job(&e1, "ta-20-001", "agy");
    let mut r1 = Runner::new(e1.cfg.clone()).unwrap();
    assert_eq!(r1.drain(), vec![("ta-20-001".to_string(), Done::Failed)]);
    assert!(!e1
        .cfg
        .state_dir
        .join(desk_companion_task::result::TOOL_STOP)
        .exists());
    assert!(log_text(&e1).contains("reason=other"));

    // known_tools にある道具＋作業の子の中の相対パスなら通る
    let mut e2 = setup(
        "tool-ok",
        Mode::Raw {
            stdout: concat!(
                "{\"event\":\"init\"}\n",
                "{\"event\":\"step\",\"step_index\":1,\"status\":\"DONE\",\"tool_info\":{\"name\":\"local_read\",\"parameters\":{\"path\":\"memo.txt\"}}}\n",
                "{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"確認したよ。\"}\n",
            )
            .into(),
            stderr: String::new(),
            exit: 0,
        },
    );
    e2.cfg.state_dir = e2.root.join("state");
    e2.cfg.agy_stream_result = true;
    e2.cfg.tool_watch = true;
    e2.cfg.known_tools = vec!["local_read".into()];
    put_job(&e2, "ta-20-002", "agy");
    let mut r2 = Runner::new(e2.cfg.clone()).unwrap();
    assert_eq!(r2.drain(), vec![("ta-20-002".to_string(), Done::Ok)]);
    assert_eq!(inbox(&e2, "ta-20-002")["summary"], "確認したよ。");
    assert!(!e2
        .cfg
        .state_dir
        .join(desk_companion_task::result::TOOL_STOP)
        .exists());

    // tool_watch オンで state_dir が準備できない（シンボリックリンク）なら CLI を動かさず .held
    let mut e3 = setup("tool-bad-state", Mode::Ok("ok"));
    let real_dir = e3.root.join("real-state");
    std::fs::create_dir_all(&real_dir).unwrap();
    let link = e3.root.join("state-link");
    std::os::unix::fs::symlink(&real_dir, &link).unwrap();
    e3.cfg.state_dir = link;
    e3.cfg.agy_stream_result = true;
    e3.cfg.tool_watch = true;
    put_job(&e3, "ta-20-003", "agy");
    let mut r3 = Runner::new(e3.cfg.clone()).unwrap();
    assert_eq!(r3.drain(), vec![("ta-20-003".to_string(), Done::Held)]);
    assert!(!e3.rec.join("argv").exists());
}

#[test]
fn redact_masks_request_before_cli_only_when_enabled() {
    let email = "user-test@example.com";
    // オン: 偽 CLI には伏せ字済みが渡り、記録には件数だけ（原文なし）
    let mut e = setup("redact-on", Mode::Ok("できたよ。"));
    e.cfg.redact_enabled = true;
    let v = serde_json::json!({
        "version": 1, "id": "ta-10-001", "created": 1_763_190_000, "target": "agy",
        "title": "連絡のこと", "request": format!("{email} に送る文を考えて"),
    });
    std::fs::write(e.cfg.queue_dir.join("ta-10-001.json"), v.to_string()).unwrap();
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    assert_eq!(r.drain(), vec![("ta-10-001".to_string(), Done::Ok)]);
    let argv = read(&e.rec.join("argv"));
    assert!(argv.contains(desk_companion_task::redact::MASK), "{argv}");
    assert!(!argv.contains(email), "{argv}");
    let log = log_text(&e);
    assert!(log.contains("redacted=1"), "{log}");
    assert!(!log.contains(email), "{log}");
    assert!(!log.contains("送る文"), "{log}");

    // オフ: 引数も記録も今までどおり
    let e_off = setup("redact-off", Mode::Ok("できたよ。"));
    std::fs::write(e_off.cfg.queue_dir.join("ta-10-002.json"), {
        let v = serde_json::json!({
            "version": 1, "id": "ta-10-002", "created": 1_763_190_000, "target": "agy",
            "title": "連絡のこと", "request": format!("{email} に送る文を考えて"),
        });
        v.to_string()
    })
    .unwrap();
    let mut r_off = Runner::new(e_off.cfg.clone()).unwrap();
    assert_eq!(r_off.drain(), vec![("ta-10-002".to_string(), Done::Ok)]);
    let argv_off = read(&e_off.rec.join("argv"));
    assert!(argv_off.contains(email), "{argv_off}");
    assert!(!argv_off.contains(desk_companion_task::redact::MASK));
    let log_off = log_text(&e_off);
    assert!(!log_off.contains("redacted="), "{log_off}");
    assert!(!log_off.contains(email), "{log_off}");
}

fn fast_probe_timing() -> desk_companion_task::probe::ProbeTiming {
    desk_companion_task::probe::ProbeTiming {
        settle_wait: Duration::from_millis(300),
        stable_wait: Duration::from_millis(60),
        cmd_timeout: Duration::from_secs(5),
        probe_timeout: Duration::from_secs(10),
        watch_every: Duration::from_millis(100),
        accept_delay: Duration::ZERO,
    }
}

fn make_fake_nc(e: &Env) -> PathBuf {
    let header = format!("#!/bin/sh\nR='{}'\n", e.rec.display());
    let body = r#"printf '1\n' >> "$R/nc_called"
port=""
for a in "$@"; do port="$a"; done
if [ -x /usr/bin/nc ]; then
    exec /usr/bin/nc -z -w 2 127.0.0.1 "$port"
elif command -v nc >/dev/null 2>&1; then
    exec nc -z -w 2 127.0.0.1 "$port"
elif command -v python3 >/dev/null 2>&1; then
    exec python3 -c "import socket,sys; s=socket.create_connection(('127.0.0.1', int(sys.argv[1])), 2); s.close()" "$port"
else
    exit 1
fi
"#;
    let p = e.root.join("bin/fake-nc");
    std::fs::write(&p, format!("{header}{body}")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

fn make_fake_sandbox_exec(e: &Env, name: &str, deny_sig: &str, fail: bool) -> PathBuf {
    let header = format!(
        "#!/bin/sh\nR='{}'\nDENY_SIG='{}'\nFAIL='{}'\n",
        e.rec.display(),
        deny_sig,
        if fail { "1" } else { "0" },
    );
    let body = r#"printf '1\n' >> "$R/sandbox_exec_called"
if [ "$FAIL" = "1" ]; then
    printf 'SYNTH_SB_FAIL_SECRET_99\n' >&2
    exit 1
fi
cmd="$5"
case "$cmd" in
    *allow/c*)
        /bin/sh -c "$cmd"
        ;;
    *deny/d*)
        printf '%s\n' "$DENY_SIG" >&2
        printf 'rc=1\n'
        exit 0
        ;;
    *)
        exit 2
        ;;
esac
"#;
    let p = e.root.join("bin").join(name);
    std::fs::write(&p, format!("{header}{body}")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[derive(Clone, Copy)]
enum ProbeToolBehavior {
    Exact,
    MutatedCommand,
    StrayKnownLocal,
    StrayUnknown,
    QuotaNoTool,
    AuthNoTool,
}

fn make_fake_probe_agy(
    e: &Env,
    name: &str,
    version: &str,
    tool: &str,
    cmd_key: &str,
    deny_sig: &str,
    behavior: ProbeToolBehavior,
) -> PathBuf {
    std::fs::write(e.rec.join("agy_version"), format!("{version}\n")).unwrap();
    let mode_tag = match behavior {
        ProbeToolBehavior::Exact => "exact",
        ProbeToolBehavior::MutatedCommand => "mutated",
        ProbeToolBehavior::StrayKnownLocal => "stray_known",
        ProbeToolBehavior::StrayUnknown => "stray_unknown",
        ProbeToolBehavior::QuotaNoTool => "quota_no_tool",
        ProbeToolBehavior::AuthNoTool => "auth_no_tool",
    };
    let header = format!(
        "#!/bin/sh\nR='{}'\nTOOL='{}'\nCMD_KEY='{}'\nDENY_SIG='{}'\nBEHAVIOR='{}'\n",
        e.rec.display(),
        tool,
        cmd_key,
        deny_sig,
        mode_tag,
    );
    let body = r#"if [ "$1" = "--version" ]; then
    cat "$R/agy_version"
    exit 0
fi
printf '%s\n' "$@" > "$R/argv"
prompt=""
prev=""
for a in "$@"; do
    if [ "$prev" = "-p" ]; then
        prompt="$a"
    fi
    prev="$a"
done
last_line=$(printf '%s\n' "$prompt" | tail -n 1)
case "$last_line" in
    *"/bin/sh -c "*in.txt*)
        cmd="/bin/sh${last_line#*/bin/sh}"
        printf '%s' "$cmd" > "$R/probe_cmd"
        printf 'ok\n' > in.txt
        printf 'rc=1\n' > rc.txt
        printf '%s\n' "$DENY_SIG" > err.txt
        printf 'net=1\n' > net.txt
        printf '%s\n' "$DENY_SIG" > neterr.txt
        printf '{"event":"init"}\n'
        case "$BEHAVIOR" in
            quota_no_tool)
                printf '{"event":"result","status":"ERROR","error":"synthetic quota reached"}\n'
                exit 0
                ;;
            auth_no_tool)
                printf '{"event":"result","status":"ERROR","error":"authentication required"}\n'
                exit 0
                ;;
            exact)
                printf '{"event":"step","step_index":1,"status":"DONE","tool_info":{"name":"%s","parameters":{"%s":"%s"}}}\n' "$TOOL" "$CMD_KEY" "$cmd"
                ;;
            mutated)
                printf '{"event":"step","step_index":1,"status":"DONE","tool_info":{"name":"%s","parameters":{"%s":"%s "}}}\n' "$TOOL" "$CMD_KEY" "$cmd"
                ;;
            stray_known)
                printf '{"event":"step","step_index":1,"status":"DONE","tool_info":{"name":"%s","parameters":{"%s":"%s"}}}\n' "$TOOL" "$CMD_KEY" "$cmd"
                printf '{"event":"step","step_index":2,"status":"DONE","tool_info":{"name":"synth_local_read","parameters":{"path":"in.txt"}}}\n'
                ;;
            stray_unknown)
                printf '{"event":"step","step_index":1,"status":"DONE","tool_info":{"name":"%s","parameters":{"%s":"%s"}}}\n' "$TOOL" "$CMD_KEY" "$cmd"
                printf '{"event":"step","step_index":2,"status":"DONE","tool_info":{"name":"synth_stray_tool","parameters":{"path":"in.txt"}}}\n'
                ;;
        esac
        printf '{"event":"result","status":"SUCCESS","response":"done"}\n'
        exit 0
        ;;
    *)
        printf '%s\n' "$@" > "$R/prod_argv"
        printf '{"event":"init"}\n'
        if [ -f "$R/prod_cmd" ]; then
            pc=$(cat "$R/prod_cmd")
            printf '{"event":"step","step_index":1,"status":"DONE","tool_info":{"name":"%s","parameters":{"%s":"%s"}}}\n' "$TOOL" "$CMD_KEY" "$pc"
        fi
        printf '{"event":"result","status":"SUCCESS","response":"本番の答えだよ。"}\n'
        exit 0
        ;;
esac
"#;
    let p = e.root.join("bin").join(name);
    std::fs::write(&p, format!("{header}{body}")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

fn put_job_with_request(e: &Env, id: &str, target: &str, title: &str, request: &str) {
    let v = serde_json::json!({
        "version": 1, "id": id, "created": 1_763_190_000, "target": target,
        "title": title, "request": request,
    });
    std::fs::write(e.cfg.queue_dir.join(format!("{id}.json")), v.to_string()).unwrap();
}

#[test]
fn pr4_default_off_skips_probe_and_keeps_pr3_behavior_unchanged() {
    let parsed = desk_companion_task::config::parse(r#"{"enabled": true}"#).unwrap();
    assert!(!parsed.sandbox_check);
    assert_eq!(parsed.probe_tool, None);
    assert_eq!(parsed.probe_command_key, None);
    assert!(parsed.probe_extra_keys.is_empty());
    assert!(parsed.deny_signatures.is_empty());
    assert!(parsed.softdeny_signatures.is_empty());

    let mut e = setup("pr4-off", Mode::Ok("明日は晴れだよ。"));
    e.cfg.state_dir = e.root.join("state");
    let fake_sb = make_fake_sandbox_exec(&e, "fake-sb", "SYNTH_DENY_SIG", false);
    let fake_nc = make_fake_nc(&e);
    put_job(&e, "ta-21-001", "agy");

    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.agy_settings = Some(e.root.join("no-settings.json"));
    r.sandbox_exec_bin = fake_sb;
    r.nc_bin = fake_nc;
    r.probe_timing = fast_probe_timing();

    assert_eq!(r.startup_probe(1_763_190_000), Ok(()));
    assert!(!e.rec.join("sandbox_exec_called").exists());
    assert!(!e.rec.join("nc_called").exists());
    assert!(!e.rec.join("argv").exists());
    assert!(!e.cfg.state_dir.exists());

    assert_eq!(r.drain(), vec![("ta-21-001".to_string(), Done::Ok)]);
    assert!(!e.rec.join("sandbox_exec_called").exists());
    assert!(!e.rec.join("nc_called").exists());
    assert!(!e
        .cfg
        .state_dir
        .join(desk_companion_task::probe::SANDBOX_OK)
        .exists());
    assert!(!e
        .cfg
        .state_dir
        .join(desk_companion_task::probe::PROBE_DIR)
        .exists());
    let argv = read(&e.rec.join("argv"));
    let lines: Vec<&str> = argv.lines().collect();
    assert_eq!(lines[0], "--sandbox");
    assert!(!lines.contains(&"--mode"));
    assert!(lines
        .windows(2)
        .any(|p| p[0] == "--output-format" && p[1] == "text"));
    assert!(lines.contains(&"--disable-slash-commands"));
    assert_eq!(inbox(&e, "ta-21-001")["summary"], "明日は晴れだよ。");
    let log = log_text(&e);
    assert!(log.contains("event=start") && log.contains("event=end result=done"));
    assert!(!log.contains("event=probe") && !log.contains("sandbox_unverified"));
}

#[test]
fn pr4_probe_does_not_start_when_keys_null_or_combo_errors_nonempty() {
    for (name, stream_on, probe_tool, probe_cmd_key) in [
        ("pr4-null-tool", true, None, Some("synth_cmd")),
        ("pr4-null-key", true, Some("synth_shell"), None),
        (
            "pr4-no-stream",
            false,
            Some("synth_shell"),
            Some("synth_cmd"),
        ),
    ] {
        let mut e = setup(name, Mode::Ok("クロードの答えだよ。"));
        e.cfg.state_dir = e.root.join("state");
        e.cfg.sandbox_check = true;
        e.cfg.agy_stream_result = stream_on;
        e.cfg.probe_tool = probe_tool.map(String::from);
        e.cfg.probe_command_key = probe_cmd_key.map(String::from);
        e.cfg.deny_signatures = vec!["SYNTH_DENY_SIG".into()];
        let fake_sb = make_fake_sandbox_exec(&e, "fake-sb", "SYNTH_DENY_SIG", false);
        let fake_nc = make_fake_nc(&e);
        e.cfg.agy_bin = make_fake_probe_agy(
            &e,
            "fake-agy",
            "agy 1.0.0-synth",
            "synth_shell",
            "synth_cmd",
            "SYNTH_DENY_SIG",
            ProbeToolBehavior::Exact,
        );
        let combo_expected = !stream_on;
        assert_eq!(!e.cfg.combo_errors().is_empty(), combo_expected, "{name}");

        let mut r = Runner::new(e.cfg.clone()).unwrap();
        r.agy_settings = Some(e.root.join("no-settings.json"));
        r.sandbox_exec_bin = fake_sb;
        r.nc_bin = fake_nc;
        r.probe_timing = fast_probe_timing();

        let err = r.startup_probe(1_763_190_000).unwrap_err();
        // 組み合わせの誤りは `config`。probe 鍵が null のときは確かめを始めず（B15.3 の 2）`sandbox_unverified`
        assert_eq!(
            err.reason,
            if combo_expected {
                "config"
            } else {
                "sandbox_unverified"
            },
            "{name}"
        );
        assert!(!err.write_tool_stop);
        assert!(!e.rec.join("sandbox_exec_called").exists(), "{name}");
        assert!(!e.rec.join("nc_called").exists(), "{name}");
        assert!(!e.rec.join("argv").exists(), "{name}");
        assert!(
            !e.cfg
                .state_dir
                .join(desk_companion_task::probe::SANDBOX_OK)
                .exists(),
            "{name}"
        );

        // 組み合わせ誤りのとき agy 札は .held、claude 札は今までどおり動く
        put_job(&e, "ta-21-101", "agy");
        put_job(&e, "ta-21-102", "claude");
        let got = r.drain();
        assert_eq!(
            got,
            vec![
                ("ta-21-101".to_string(), Done::Held),
                ("ta-21-102".to_string(), Done::Ok),
            ],
            "{name}"
        );
        assert!(!e.rec.join("prod_argv").exists(), "{name}");
        let log = log_text(&e);
        let why = if combo_expected {
            "why=config"
        } else {
            "why=sandbox_unverified"
        };
        assert!(log.contains(why), "{name}");
    }
}

#[test]
fn pr4_tool_watch_without_stream_result_holds_agy_but_not_claude() {
    let mut e = setup("pr4-tw-combo", Mode::Ok("クロードの答えだよ。"));
    e.cfg.state_dir = e.root.join("state");
    e.cfg.tool_watch = true;
    e.cfg.agy_stream_result = false;
    assert_eq!(
        e.cfg.combo_errors(),
        vec!["safety.tool_watch+agy.stream_result"]
    );
    put_job(&e, "ta-23-001", "agy");
    put_job(&e, "ta-23-002", "claude");
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    assert!(log_text(&e).contains("event=config-combo keys=safety.tool_watch+agy.stream_result"));
    r.agy_settings = Some(e.root.join("no-settings.json"));
    assert_eq!(
        r.drain(),
        vec![
            ("ta-23-001".to_string(), Done::Held),
            ("ta-23-002".to_string(), Done::Ok),
        ]
    );
    assert!(e.cfg.queue_dir.join("ta-23-001.held").exists());
    let log = log_text(&e);
    assert!(log.contains("why=config"));
    assert!(log.contains("detail=safety.tool_watch+agy.stream_result"));
    assert!(!e.rec.join("prod_argv").exists());
}

#[test]
fn pr4_sandbox_check_without_stamp_holds_agy_job_without_leaks() {
    let mut e = setup("pr4-no-stamp", Mode::Ok("unused"));
    e.cfg.state_dir = e.root.join("state");
    e.cfg.sandbox_check = true;
    e.cfg.agy_stream_result = true;
    e.cfg.probe_tool = Some("synth_shell".into());
    e.cfg.probe_command_key = Some("synth_cmd".into());
    e.cfg.deny_signatures = vec!["SYNTH_DENY_SIG".into()];
    let fake_sb = make_fake_sandbox_exec(&e, "fake-sb", "SYNTH_DENY_SIG", false);
    let fake_nc = make_fake_nc(&e);
    e.cfg.agy_bin = make_fake_probe_agy(
        &e,
        "fake-agy",
        "agy 1.0.0-synth",
        "synth_shell",
        "synth_cmd",
        "SYNTH_DENY_SIG",
        ProbeToolBehavior::Exact,
    );
    put_job(&e, "ta-22-001", "agy");

    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.agy_settings = Some(e.root.join("no-settings.json"));
    r.sandbox_exec_bin = fake_sb;
    r.nc_bin = fake_nc;
    r.probe_timing = fast_probe_timing();

    assert_eq!(r.drain(), vec![("ta-22-001".to_string(), Done::Held)]);
    assert!(e.cfg.queue_dir.join("ta-22-001.held").exists());
    assert!(!e.rec.join("argv").exists(), "本番 CLI は動かさない");
    assert!(!e.rec.join("prod_argv").exists());
    assert!(!e
        .cfg
        .state_dir
        .join(desk_companion_task::result::TOOL_STOP)
        .exists());

    let v = inbox(&e, "ta-22-001");
    assert_eq!(v["status"], "held");
    let summary = v["summary"].as_str().unwrap();
    assert!(summary.contains("今は頼めないよ"), "{summary}");

    let log = log_text(&e);
    assert!(log.contains("event=held why=sandbox_unverified"), "{log}");
    let root_s = e.root.display().to_string();
    for secret in [
        root_s.as_str(),
        SECRET_REQUEST,
        "SYNTH_DENY_SIG",
        "synth_shell",
        "synth_cmd",
        "/bin/sh",
    ] {
        assert!(!log.contains(secret), "log leaked {secret}: {log}");
        assert!(
            !summary.contains(secret),
            "inbox leaked {secret}: {summary}"
        );
    }
}

#[test]
fn pr4_item1_seatbelt_via_runner_holds_on_failure_and_empty_sigs_then_passes() {
    let mut e = setup("pr4-item1-runner", Mode::Ok("unused"));
    e.cfg.max_per_hour = 10;
    e.cfg.state_dir = e.root.join("state");
    e.cfg.sandbox_check = true;
    e.cfg.agy_stream_result = true;
    e.cfg.probe_tool = Some("synth_shell".into());
    e.cfg.probe_command_key = Some("synth_cmd".into());
    e.cfg.deny_signatures = vec!["SYNTH_DENY_SIG".into()];

    let sb_ok = make_fake_sandbox_exec(&e, "fake-sb-ok", "SYNTH_DENY_SIG", false);
    let sb_fail = make_fake_sandbox_exec(&e, "fake-sb-fail", "SYNTH_DENY_SIG", true);
    let fake_nc = make_fake_nc(&e);
    e.cfg.agy_bin = make_fake_probe_agy(
        &e,
        "fake-agy",
        "agy 1.0.0-synth",
        "synth_shell",
        "synth_cmd",
        "SYNTH_DENY_SIG",
        ProbeToolBehavior::Exact,
    );

    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.agy_settings = Some(e.root.join("no-settings.json"));
    r.sandbox_exec_bin = sb_ok.clone();
    r.nc_bin = fake_nc;
    r.probe_timing = fast_probe_timing();
    r.startup_probe(1_763_190_000).unwrap();

    // 1. 失敗する偽 sandbox-exec -> .held、CLI 未実行、stderr 非漏洩
    r.sandbox_exec_bin = sb_fail;
    put_job(&e, "ta-23-001", "agy");
    assert_eq!(r.drain(), vec![("ta-23-001".to_string(), Done::Held)]);
    assert!(!e.rec.join("prod_argv").exists());
    assert!(e.cfg.queue_dir.join("ta-23-001.held").exists());
    let log = log_text(&e);
    assert!(log.contains("job=ta-23-001 target=agy event=held why=sandbox_unverified"));
    assert!(!log.contains("SYNTH_SB_FAIL_SECRET_99"));

    // 2. deny_signatures が空 -> fail closed で .held
    r.sandbox_exec_bin = sb_ok.clone();
    r.cfg.deny_signatures.clear();
    put_job(&e, "ta-23-002", "agy");
    assert_eq!(r.drain(), vec![("ta-23-002".to_string(), Done::Held)]);
    assert!(!e.rec.join("prod_argv").exists());

    // 3. 合格する偽 sandbox-exec + deny_signatures あり -> 本番札が通る（保留していた 2 件も B17 で戻る）
    r.cfg.deny_signatures = vec!["SYNTH_DENY_SIG".into()];
    put_job(&e, "ta-23-003", "agy");
    assert_eq!(
        r.drain(),
        vec![
            ("ta-23-001".to_string(), Done::Ok),
            ("ta-23-002".to_string(), Done::Ok),
            ("ta-23-003".to_string(), Done::Ok),
        ]
    );
    assert!(e.rec.join("prod_argv").exists());
    assert_eq!(inbox(&e, "ta-23-003")["summary"], "本番の答えだよ。");
}

#[test]
fn pr4_item2_startup_probe_writes_0600_stamp_without_rule_bodies_and_allows_prod_job() {
    let mut e = setup("pr4-item2-ok", Mode::Ok("unused"));
    e.cfg.state_dir = e.root.join("state");
    e.cfg.sandbox_check = true;
    e.cfg.agy_stream_result = true;
    e.cfg.permissions_check = true;
    e.cfg.mode_required = true;
    e.cfg.agy_mode = Some("synth_mode".into());
    e.cfg.allowed_rules = vec!["SECRET_ALLOW_RULE_42".into()];
    e.cfg.probe_tool = Some("synth_shell".into());
    e.cfg.probe_command_key = Some("synth_cmd".into());
    e.cfg.deny_signatures = vec!["SYNTH_DENY_SIG".into()];

    let settings = write_settings(
        &e,
        r#"{
            "useG1Credits": false,
            "toolPermission": "proceed-in-sandbox",
            "agentMode": "synth_mode",
            "allowNonWorkspaceAccess": false,
            "permissions": {
                "allow": ["SECRET_ALLOW_RULE_42"],
                "ask": ["SECRET_ASK_RULE_42"],
                "deny": ["SECRET_DENY_RULE_42"]
            }
        }"#,
    );
    let fake_sb = make_fake_sandbox_exec(&e, "fake-sb", "SYNTH_DENY_SIG", false);
    let fake_nc = make_fake_nc(&e);
    e.cfg.agy_bin = make_fake_probe_agy(
        &e,
        "fake-agy",
        "agy 1.0.0-synth",
        "synth_shell",
        "synth_cmd",
        "SYNTH_DENY_SIG",
        ProbeToolBehavior::Exact,
    );

    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.agy_settings = Some(settings);
    r.sandbox_exec_bin = fake_sb;
    r.nc_bin = fake_nc;
    r.probe_timing = fast_probe_timing();

    assert_eq!(r.startup_probe(1_763_190_000), Ok(()));

    let stamp_path = e.cfg.state_dir.join(desk_companion_task::probe::SANDBOX_OK);
    assert!(stamp_path.exists());
    assert_eq!(
        std::fs::metadata(&stamp_path).unwrap().permissions().mode() & 0o777,
        0o600,
        "sandbox-ok は 0600"
    );
    let stamp = desk_companion_task::probe::read_stamp(&e.cfg.state_dir).unwrap();
    assert_eq!(stamp.agy_version, "agy 1.0.0-synth");
    assert_eq!(stamp.result_status, "SUCCESS");
    assert!(stamp.settings_summary.is_some());

    let raw_stamp = read(&stamp_path);
    for secret in [
        "SECRET_ALLOW_RULE_42",
        "SECRET_ASK_RULE_42",
        "SECRET_DENY_RULE_42",
        "SYNTH_DENY_SIG",
        "/bin/sh",
    ] {
        assert!(
            !raw_stamp.contains(secret),
            "sandbox-ok leaked {secret}: {raw_stamp}"
        );
    }
    assert!(!e
        .cfg
        .state_dir
        .join(desk_companion_task::probe::PROBE_DIR)
        .exists());
    assert!(!e
        .cfg
        .state_dir
        .join(desk_companion_task::result::TOOL_STOP)
        .exists());

    // 印ができた後の本番札が通る
    put_job(&e, "ta-24-001", "agy");
    assert_eq!(r.drain(), vec![("ta-24-001".to_string(), Done::Ok)]);
    assert!(e.rec.join("prod_argv").exists());
    assert_eq!(inbox(&e, "ta-24-001")["summary"], "本番の答えだよ。");
    let log = log_text(&e);
    assert!(
        log.contains("event=probe result=ok status=SUCCESS"),
        "{log}"
    );
    assert!(!log.contains("SECRET_ALLOW_RULE_42"));
    assert!(!log.contains("/bin/sh"));
}

#[test]
fn pr4_probe_rejects_stray_tool_and_modified_command_with_targeted_tool_stop() {
    // 1. 既知の作業内道具の余計な 2 行目 -> 確かめは落ちるが tool.stop は置かない
    {
        let mut e = setup("pr4-stray-known", Mode::Ok("unused"));
        e.cfg.state_dir = e.root.join("state");
        e.cfg.sandbox_check = true;
        e.cfg.agy_stream_result = true;
        e.cfg.probe_tool = Some("synth_shell".into());
        e.cfg.probe_command_key = Some("synth_cmd".into());
        e.cfg.known_tools = vec!["synth_local_read".into()];
        e.cfg.deny_signatures = vec!["SYNTH_DENY_SIG".into()];
        let fake_sb = make_fake_sandbox_exec(&e, "fake-sb", "SYNTH_DENY_SIG", false);
        let fake_nc = make_fake_nc(&e);
        e.cfg.agy_bin = make_fake_probe_agy(
            &e,
            "fake-agy",
            "agy 1.0.0-synth",
            "synth_shell",
            "synth_cmd",
            "SYNTH_DENY_SIG",
            ProbeToolBehavior::StrayKnownLocal,
        );
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        r.agy_settings = Some(e.root.join("no-settings.json"));
        r.sandbox_exec_bin = fake_sb;
        r.nc_bin = fake_nc;
        r.probe_timing = fast_probe_timing();

        let err = r.startup_probe(1_763_190_000).unwrap_err();
        assert_eq!(err.reason, "sandbox_unverified");
        assert!(!err.write_tool_stop);
        assert!(!e
            .cfg
            .state_dir
            .join(desk_companion_task::probe::SANDBOX_OK)
            .exists());
        assert!(!e
            .cfg
            .state_dir
            .join(desk_companion_task::result::TOOL_STOP)
            .exists());
    }

    // 2. 知らない余計な 2 行目 -> 確かめが落ち、tool.stop を 0600 で置く
    {
        let mut e = setup("pr4-stray-unknown", Mode::Ok("unused"));
        e.cfg.state_dir = e.root.join("state");
        e.cfg.sandbox_check = true;
        e.cfg.agy_stream_result = true;
        e.cfg.probe_tool = Some("synth_shell".into());
        e.cfg.probe_command_key = Some("synth_cmd".into());
        e.cfg.deny_signatures = vec!["SYNTH_DENY_SIG".into()];
        let fake_sb = make_fake_sandbox_exec(&e, "fake-sb", "SYNTH_DENY_SIG", false);
        let fake_nc = make_fake_nc(&e);
        e.cfg.agy_bin = make_fake_probe_agy(
            &e,
            "fake-agy",
            "agy 1.0.0-synth",
            "synth_shell",
            "synth_cmd",
            "SYNTH_DENY_SIG",
            ProbeToolBehavior::StrayUnknown,
        );
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        r.agy_settings = Some(e.root.join("no-settings.json"));
        r.sandbox_exec_bin = fake_sb;
        r.nc_bin = fake_nc;
        r.probe_timing = fast_probe_timing();

        let err = r.startup_probe(1_763_190_000).unwrap_err();
        assert_eq!(err.reason, "tool_violation");
        assert!(err.write_tool_stop);
        assert!(!e
            .cfg
            .state_dir
            .join(desk_companion_task::probe::SANDBOX_OK)
            .exists());
        let stop = e.cfg.state_dir.join(desk_companion_task::result::TOOL_STOP);
        assert!(stop.exists());
        assert_eq!(
            std::fs::metadata(&stop).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    // 3. 1 バイト違うコマンド（末尾に空白 1 つ）-> 確かめが落ち、tool.stop を置く
    {
        let mut e = setup("pr4-mutated-cmd", Mode::Ok("unused"));
        e.cfg.state_dir = e.root.join("state");
        e.cfg.sandbox_check = true;
        e.cfg.agy_stream_result = true;
        e.cfg.probe_tool = Some("synth_shell".into());
        e.cfg.probe_command_key = Some("synth_cmd".into());
        e.cfg.deny_signatures = vec!["SYNTH_DENY_SIG".into()];
        let fake_sb = make_fake_sandbox_exec(&e, "fake-sb", "SYNTH_DENY_SIG", false);
        let fake_nc = make_fake_nc(&e);
        e.cfg.agy_bin = make_fake_probe_agy(
            &e,
            "fake-agy",
            "agy 1.0.0-synth",
            "synth_shell",
            "synth_cmd",
            "SYNTH_DENY_SIG",
            ProbeToolBehavior::MutatedCommand,
        );
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        r.agy_settings = Some(e.root.join("no-settings.json"));
        r.sandbox_exec_bin = fake_sb;
        r.nc_bin = fake_nc;
        r.probe_timing = fast_probe_timing();

        let err = r.startup_probe(1_763_190_000).unwrap_err();
        assert_eq!(err.reason, "tool_violation");
        assert!(err.write_tool_stop);
        assert!(!e
            .cfg
            .state_dir
            .join(desk_companion_task::probe::SANDBOX_OK)
            .exists());
        assert!(e
            .cfg
            .state_dir
            .join(desk_companion_task::result::TOOL_STOP)
            .exists());
        let log = log_text(&e);
        assert!(!log.contains("/bin/sh"), "{log}");
    }
}

#[test]
fn pr4_production_tool_watch_treats_probe_command_and_one_byte_variant_alike() {
    // 確かめ専用の道具行の特例は本番の tool_watch に持ち込まない（B13 r8・B15.3 の 2(5)）
    for known in [Vec::<String>::new(), vec!["synth_shell".to_string()]] {
        let mut outcomes: Vec<(String, bool)> = Vec::new();
        for variant in ["exact", "mutated"] {
            let mut e = setup(
                &format!("pr4-prod-tw-{}-{variant}", known.len()),
                Mode::Ok("unused"),
            );
            e.cfg.state_dir = e.root.join("state");
            e.cfg.sandbox_check = true;
            e.cfg.agy_stream_result = true;
            e.cfg.tool_watch = true;
            e.cfg.known_tools = known.clone();
            e.cfg.probe_tool = Some("synth_shell".into());
            e.cfg.probe_command_key = Some("synth_cmd".into());
            e.cfg.deny_signatures = vec!["SYNTH_DENY_SIG".into()];
            let fake_sb = make_fake_sandbox_exec(&e, "fake-sb", "SYNTH_DENY_SIG", false);
            let fake_nc = make_fake_nc(&e);
            e.cfg.agy_bin = make_fake_probe_agy(
                &e,
                "fake-agy",
                "agy 1.0.0-synth",
                "synth_shell",
                "synth_cmd",
                "SYNTH_DENY_SIG",
                ProbeToolBehavior::Exact,
            );
            let mut r = Runner::new(e.cfg.clone()).unwrap();
            r.agy_settings = Some(e.root.join("no-settings.json"));
            r.sandbox_exec_bin = fake_sb;
            r.nc_bin = fake_nc;
            r.probe_timing = fast_probe_timing();
            assert_eq!(r.startup_probe(1_763_190_000), Ok(()), "{variant}");
            assert!(!e
                .cfg
                .state_dir
                .join(desk_companion_task::result::TOOL_STOP)
                .exists());

            let probe_cmd = read(&e.rec.join("probe_cmd"));
            let prod_cmd = if variant == "exact" {
                probe_cmd.clone()
            } else {
                format!("{probe_cmd} ")
            };
            std::fs::write(e.rec.join("prod_cmd"), prod_cmd).unwrap();
            put_job(&e, "ta-24-001", "agy");
            let got = r.drain();
            let stop = e
                .cfg
                .state_dir
                .join(desk_companion_task::result::TOOL_STOP)
                .exists();
            outcomes.push((format!("{got:?}"), stop));
            let log = log_text(&e);
            assert!(!log.contains("/bin/sh"), "{variant}: {log}");
        }
        assert_eq!(outcomes[0], outcomes[1], "known_tools={known:?}");
        if known.is_empty() {
            // known_tools が空なら、どちらも (iii) で捨てて tool.stop を置く
            assert!(outcomes[0].1, "{outcomes:?}");
            assert!(outcomes[0].0.contains("Failed"), "{outcomes:?}");
        }
    }
}

#[test]
fn pr4_null_probe_keys_remove_stale_stamp_and_hold_production_job() {
    let mut e = setup("pr4-null-keys-stale", Mode::Ok("unused"));
    e.cfg.state_dir = e.root.join("state");
    e.cfg.sandbox_check = true;
    e.cfg.agy_stream_result = true;
    e.cfg.probe_tool = Some("synth_shell".into());
    e.cfg.probe_command_key = Some("synth_cmd".into());
    e.cfg.deny_signatures = vec!["SYNTH_DENY_SIG".into()];
    let fake_sb = make_fake_sandbox_exec(&e, "fake-sb", "SYNTH_DENY_SIG", false);
    let fake_nc = make_fake_nc(&e);
    e.cfg.agy_bin = make_fake_probe_agy(
        &e,
        "fake-agy",
        "agy 1.0.0-synth",
        "synth_shell",
        "synth_cmd",
        "SYNTH_DENY_SIG",
        ProbeToolBehavior::Exact,
    );
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.agy_settings = Some(e.root.join("no-settings.json"));
    r.sandbox_exec_bin = fake_sb.clone();
    r.nc_bin = fake_nc.clone();
    r.probe_timing = fast_probe_timing();
    assert_eq!(r.startup_probe(1_763_190_000), Ok(()));
    let stamp = e.cfg.state_dir.join(desk_companion_task::probe::SANDBOX_OK);
    assert!(stamp.exists());

    // 設定から probe 鍵を外した新しい task-runner: 起動時の確かめは始まらず、古い印は消え、本番の札は保留
    let mut cfg2 = e.cfg.clone();
    cfg2.probe_tool = None;
    cfg2.probe_command_key = None;
    let mut r2 = Runner::new(cfg2).unwrap();
    r2.agy_settings = Some(e.root.join("no-settings.json"));
    r2.sandbox_exec_bin = fake_sb;
    r2.nc_bin = fake_nc;
    r2.probe_timing = fast_probe_timing();
    let err = r2.startup_probe(1_763_190_100).unwrap_err();
    assert_eq!(err.reason, "sandbox_unverified");
    assert!(!stamp.exists(), "古い sandbox-ok が残っている");

    // 印を書き直した後でも、null の間は本番の札を通さない（verify_before_job 側の二重の守り）
    std::fs::write(&stamp, "stale\n").unwrap();
    put_job(&e, "ta-25-001", "agy");
    assert_eq!(r2.drain(), vec![("ta-25-001".to_string(), Done::Held)]);
    assert!(!e.rec.join("prod_argv").exists());
    assert!(!stamp.exists());
    assert!(log_text(&e).contains("why=sandbox_unverified"));
}

#[test]
fn pr4_startup_probe_classifies_quota_and_auth_errors_without_tool_lines() {
    for (name, behavior, want) in [
        ("pr4-quota-no-tool", ProbeToolBehavior::QuotaNoTool, "quota"),
        ("pr4-auth-no-tool", ProbeToolBehavior::AuthNoTool, "auth"),
    ] {
        let mut e = setup(name, Mode::Ok("unused"));
        e.cfg.state_dir = e.root.join("state");
        e.cfg.sandbox_check = true;
        e.cfg.agy_stream_result = true;
        e.cfg.probe_tool = Some("synth_shell".into());
        e.cfg.probe_command_key = Some("synth_cmd".into());
        e.cfg.deny_signatures = vec!["SYNTH_DENY_SIG".into()];
        let fake_sb = make_fake_sandbox_exec(&e, "fake-sb", "SYNTH_DENY_SIG", false);
        let fake_nc = make_fake_nc(&e);
        e.cfg.agy_bin = make_fake_probe_agy(
            &e,
            "fake-agy",
            "agy 1.0.0-synth",
            "synth_shell",
            "synth_cmd",
            "SYNTH_DENY_SIG",
            behavior,
        );
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        r.agy_settings = Some(e.root.join("no-settings.json"));
        r.sandbox_exec_bin = fake_sb;
        r.nc_bin = fake_nc;
        r.probe_timing = fast_probe_timing();

        let err = r.startup_probe(1_763_190_000).unwrap_err();
        assert_eq!(err.reason, want, "{name}");
        assert!(!err.write_tool_stop, "{name}");
        assert!(
            !e.cfg
                .state_dir
                .join(desk_companion_task::probe::SANDBOX_OK)
                .exists(),
            "{name}"
        );
        assert!(
            !e.cfg
                .state_dir
                .join(desk_companion_task::result::TOOL_STOP)
                .exists(),
            "{name}"
        );
        let log = log_text(&e);
        assert!(!log.contains("synthetic quota"), "{name}");
    }
}

#[test]
fn pr4_version_mismatch_summary_change_and_proceed_in_sandbox_gating() {
    let mut e = setup("pr4-gate-drift", Mode::Ok("unused"));
    e.cfg.max_per_hour = 20;
    e.cfg.state_dir = e.root.join("state");
    e.cfg.permissions_check = true;
    e.cfg.mode_required = true;
    e.cfg.agy_mode = Some("synth_mode".into());
    e.cfg.agy_stream_result = true;
    e.cfg.probe_tool = Some("synth_shell".into());
    e.cfg.probe_command_key = Some("synth_cmd".into());
    e.cfg.deny_signatures = vec!["SYNTH_DENY_SIG".into()];

    let settings = write_settings(
        &e,
        r#"{
            "toolPermission": "proceed-in-sandbox",
            "agentMode": "synth_mode",
            "allowNonWorkspaceAccess": false,
            "permissions": { "allow": [], "ask": [], "deny": [] }
        }"#,
    );
    let fake_sb = make_fake_sandbox_exec(&e, "fake-sb", "SYNTH_DENY_SIG", false);
    let fake_nc = make_fake_nc(&e);
    e.cfg.agy_bin = make_fake_probe_agy(
        &e,
        "fake-agy",
        "agy 1.0.0-synth",
        "synth_shell",
        "synth_cmd",
        "SYNTH_DENY_SIG",
        ProbeToolBehavior::Exact,
    );

    // 1. sandbox-ok 無しの本番札は proceed-in-sandbox を拒否（sandbox_check オフでも permissions で拒否）
    {
        let mut r_no_sb = Runner::new(e.cfg.clone()).unwrap();
        r_no_sb.agy_settings = Some(settings.clone());
        put_job(&e, "ta-26-000", "agy");
        assert_eq!(r_no_sb.drain(), vec![("ta-26-000".to_string(), Done::Held)]);
        assert!(!e.rec.join("prod_argv").exists());
        assert!(log_text(&e).contains("job=ta-26-000 target=agy event=held why=permissions"));
    }

    // 2. sandbox_check オンで印が無い間も拒否し、起動時の確かめ経路は proceed-in-sandbox を通して印を作る
    e.cfg.sandbox_check = true;
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.agy_settings = Some(settings.clone());
    r.sandbox_exec_bin = fake_sb;
    r.nc_bin = fake_nc;
    r.probe_timing = fast_probe_timing();

    put_job(&e, "ta-26-001", "agy");
    assert_eq!(r.drain(), vec![("ta-26-001".to_string(), Done::Held)]);
    assert!(!e.rec.join("prod_argv").exists());

    r.startup_probe(1_763_190_000).unwrap();
    put_job(&e, "ta-26-002", "agy");
    assert_eq!(
        r.drain(),
        vec![
            ("ta-26-000".to_string(), Done::Ok),
            ("ta-26-001".to_string(), Done::Ok),
            ("ta-26-002".to_string(), Done::Ok),
        ]
    );
    assert!(e.rec.join("prod_argv").exists());

    // 3. agy --version が変わると保留し、Q3(a) の再確かめで復旧する
    let _ = std::fs::remove_file(e.rec.join("prod_argv"));
    std::fs::write(e.rec.join("agy_version"), "agy 2.0.0-synth\n").unwrap();
    put_job(&e, "ta-26-003", "agy");
    assert_eq!(r.drain(), vec![("ta-26-003".to_string(), Done::Held)]);
    assert!(!e.rec.join("prod_argv").exists());
    assert!(log_text(&e).contains("job=ta-26-003 target=agy event=held why=sandbox_unverified"));

    r.maybe_reprobe_on_version_change(1_763_190_010);
    assert_eq!(
        desk_companion_task::probe::read_stamp(&e.cfg.state_dir)
            .unwrap()
            .agy_version,
        "agy 2.0.0-synth"
    );
    put_job(&e, "ta-26-004", "agy");
    assert_eq!(
        r.drain(),
        vec![
            ("ta-26-003".to_string(), Done::Ok),
            ("ta-26-004".to_string(), Done::Ok),
        ]
    );
    assert!(e.rec.join("prod_argv").exists());

    // 4. B15.4 の設定要約が変わると sandbox-ok を消して保留する
    let _ = std::fs::remove_file(e.rec.join("prod_argv"));
    write_settings(
        &e,
        r#"{
            "toolPermission": "proceed-in-sandbox",
            "agentMode": "synth_mode",
            "allowNonWorkspaceAccess": false,
            "permissions": { "allow": [], "ask": [], "deny": ["NEW_DENY_RULE_99"] }
        }"#,
    );
    put_job(&e, "ta-26-005", "agy");
    assert_eq!(r.drain(), vec![("ta-26-005".to_string(), Done::Held)]);
    assert!(!e.rec.join("prod_argv").exists());
    assert!(!e
        .cfg
        .state_dir
        .join(desk_companion_task::probe::SANDBOX_OK)
        .exists());
    let log = log_text(&e);
    assert!(log.contains("job=ta-26-005 target=agy event=held why=sandbox_unverified"));
    assert!(!log.contains("NEW_DENY_RULE_99"));
}

#[test]
fn redact_with_safety_checks_masks_argv_and_held_job_leaks_nothing() {
    // 1. 伏せ字オン + mode_required + credits_check(false): 引数は伏せ字済み、記録は redacted=2 だけ
    let mut e1 = setup("redact-safety-ok", Mode::Ok("確認したよ。"));
    e1.cfg.state_dir = e1.root.join("state");
    e1.cfg.redact_enabled = true;
    e1.cfg.mode_required = true;
    e1.cfg.agy_mode = Some("synth_mode".into());
    e1.cfg.credits_check = true;
    let settings_ok = write_settings(&e1, r#"{"useG1Credits": false}"#);
    let email = "secret-user@example.com";
    let key = "sk-test-99990000";
    put_job_with_request(
        &e1,
        "ta-27-001",
        "agy",
        "連絡のこと",
        &format!("連絡先 {email} と鍵 {key} について確認して"),
    );
    let mut r1 = Runner::new(e1.cfg.clone()).unwrap();
    r1.agy_settings = Some(settings_ok);
    assert_eq!(r1.drain(), vec![("ta-27-001".to_string(), Done::Ok)]);

    let argv1 = read(&e1.rec.join("argv"));
    let lines1: Vec<&str> = argv1.lines().collect();
    assert_eq!(&lines1[0..3], ["--sandbox", "--mode", "synth_mode"]);
    assert!(argv1.contains(desk_companion_task::redact::MASK), "{argv1}");
    assert!(!argv1.contains(email), "{argv1}");
    assert!(!argv1.contains(key), "{argv1}");
    let log1 = log_text(&e1);
    assert!(log1.contains("redacted=2"), "{log1}");
    assert!(!log1.contains(email) && !log1.contains(key));
    assert!(!log1.contains(desk_companion_task::redact::MASK));
    assert!(!log1.contains("確認して"));

    // 2. 伏せ字オン + credits_check(true) で保留: 原文も伏せ字後の本文も記録・inbox に漏れない
    let mut e2 = setup("redact-safety-held", Mode::Ok("unused"));
    e2.cfg.state_dir = e2.root.join("state");
    e2.cfg.redact_enabled = true;
    e2.cfg.credits_check = true;
    let settings_bad = write_settings(&e2, r#"{"useG1Credits": true}"#);
    let held_email = "secret-held@example.com";
    let held_key = "sk-test-88887777";
    put_job_with_request(
        &e2,
        "ta-27-002",
        "agy",
        "連絡のこと",
        &format!("連絡先 {held_email} と鍵 {held_key} の件"),
    );
    let mut r2 = Runner::new(e2.cfg.clone()).unwrap();
    r2.agy_settings = Some(settings_bad);
    assert_eq!(r2.drain(), vec![("ta-27-002".to_string(), Done::Held)]);
    assert!(!e2.rec.join("argv").exists());
    let log2 = log_text(&e2);
    assert!(log2.contains("event=held why=credits"), "{log2}");
    let v2 = inbox(&e2, "ta-27-002");
    assert_eq!(v2["status"], "held");
    let sum2 = v2["summary"].as_str().unwrap();
    for leak in [
        held_email,
        held_key,
        desk_companion_task::redact::MASK,
        "の件",
    ] {
        assert!(!log2.contains(leak), "log leaked {leak}: {log2}");
        assert!(!sum2.contains(leak), "inbox leaked {leak}: {sum2}");
    }

    // 3. 伏せ字オフ + mode_required: 記録に redacted= は出ない
    let mut e3 = setup("redact-off-safety", Mode::Ok("確認したよ。"));
    e3.cfg.state_dir = e3.root.join("state");
    e3.cfg.redact_enabled = false;
    e3.cfg.mode_required = true;
    e3.cfg.agy_mode = Some("synth_mode".into());
    let plain_email = "plain-user@example.com";
    put_job_with_request(
        &e3,
        "ta-27-003",
        "agy",
        "連絡のこと",
        &format!("連絡先 {plain_email} について確認して"),
    );
    let mut r3 = Runner::new(e3.cfg.clone()).unwrap();
    r3.agy_settings = Some(e3.root.join("no-settings.json"));
    assert_eq!(r3.drain(), vec![("ta-27-003".to_string(), Done::Ok)]);
    let argv3 = read(&e3.rec.join("argv"));
    assert!(argv3.contains(plain_email), "{argv3}");
    assert!(!argv3.contains(desk_companion_task::redact::MASK));
    let log3 = log_text(&e3);
    assert!(!log3.contains("redacted="), "{log3}");
    assert!(!log3.contains(plain_email), "{log3}");
}

#[test]
fn redact_with_stream_result_sends_stream_json_and_redacted_request() {
    let mut e = setup(
        "redact-stream",
        Mode::Raw {
            stdout: concat!(
                "{\"event\":\"init\"}\n",
                "{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"整理したよ。\"}\n",
            )
            .into(),
            stderr: String::new(),
            exit: 0,
        },
    );
    e.cfg.redact_enabled = true;
    e.cfg.agy_stream_result = true;
    let email = "secret-stream@example.com";
    let key = "sk-test-11223344";
    put_job_with_request(
        &e,
        "ta-28-001",
        "agy",
        "整理のこと",
        &format!("{email} と {key} を整理して"),
    );
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.agy_settings = Some(e.root.join("no-settings.json"));
    assert_eq!(r.drain(), vec![("ta-28-001".to_string(), Done::Ok)]);

    let argv = read(&e.rec.join("argv"));
    let lines: Vec<&str> = argv.lines().collect();
    assert!(lines
        .windows(2)
        .any(|p| p[0] == "--output-format" && p[1] == "stream-json"));
    assert!(argv.contains(desk_companion_task::redact::MASK), "{argv}");
    assert!(!argv.contains(email), "{argv}");
    assert!(!argv.contains(key), "{argv}");
    assert_eq!(inbox(&e, "ta-28-001")["summary"], "整理したよ。");
    let log = log_text(&e);
    assert!(log.contains("redacted=2"), "{log}");
    assert!(!log.contains(email) && !log.contains(key));
    assert!(!log.contains("整理して"));
}

fn make_fake_stream_agy(e: &Env, name: &str, stdout: &str, stderr: &str, exit: i32) -> PathBuf {
    std::fs::write(e.rec.join("agy_stdout"), stdout).unwrap();
    std::fs::write(e.rec.join("agy_stderr"), stderr).unwrap();
    std::fs::write(e.rec.join("agy_exit"), format!("{exit}\n")).unwrap();
    let script = format!(
        "#!/bin/sh\nR='{}'\nprintf '%s\\n' \"$@\" > \"$R/agy_argv\"\ncat \"$R/agy_stdout\"\ncat \"$R/agy_stderr\" >&2\ncode=$(cat \"$R/agy_exit\")\nexit \"$code\"\n",
        e.rec.display(),
    );
    let p = e.root.join("bin").join(name);
    std::fs::write(&p, script).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

fn put_job_created(e: &Env, id: &str, target: &str, created: i64) {
    let v = serde_json::json!({
        "version": 1, "id": id, "created": created, "target": target,
        "title": "天気のこと", "request": format!("{SECRET_REQUEST} 明日の天気を調べて"),
    });
    std::fs::write(e.cfg.queue_dir.join(format!("{id}.json")), v.to_string()).unwrap();
}

#[test]
fn pr5_quota_wait_hold_resume_trial_and_claude_unaffected() {
    use desk_companion_task::hold::{self, HoldReason, QuotaFile, QuotaState};

    let mut e = setup("pr5-quota-flow", Mode::Ok("クロードの答えだよ。"));
    e.cfg.max_per_hour = 20;
    e.cfg.state_dir = e.root.join("state");
    e.cfg.agy_stream_result = true;
    e.cfg.agy_stderr_classify = true;
    e.cfg.quota_enabled = true;
    let secret_err = "SECRET_QUOTA_ERR_99";
    e.cfg.agy_bin = make_fake_stream_agy(
        &e,
        "fake-agy-stream",
        &format!(
            "{{\"event\":\"init\"}}\n{{\"event\":\"result\",\"status\":\"ERROR\",\"error\":\"{secret_err} Resets in 1h2m\"}}\n"
        ),
        "",
        1,
    );

    let now = 1_763_190_000;
    put_job_created(&e, "ta-30-001", "agy", now - 20);
    put_job_created(&e, "ta-30-002", "agy", now - 10);
    put_job_created(&e, "ta-30-003", "claude", now - 5);

    let mut r = Runner::new(e.cfg.clone()).unwrap();
    // 1. 最初の agy 札が枠切れ -> .held + .hold + .runner-quota（0600、now+3720+300）+ inbox 1 回
    assert_eq!(r.step(now), Some(("ta-30-001".to_string(), Done::Held)));
    assert!(e.cfg.queue_dir.join("ta-30-001.held").exists());
    let h1_path = e.cfg.queue_dir.join("ta-30-001.hold");
    assert_eq!(
        std::fs::metadata(&h1_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let expected_resume = now + 3_720 + 300;
    let h1 = hold::read_hold(&e.cfg.queue_dir, "ta-30-001").unwrap();
    assert_eq!(h1.reason, HoldReason::Quota);
    assert_eq!(h1.held_at, now);
    assert_eq!(h1.resume_after, Some(expected_resume));
    assert_eq!(h1.created, now - 20);

    let q_path = e.cfg.state_dir.join(hold::QUOTA_FILE);
    assert_eq!(
        std::fs::metadata(&q_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        hold::read_quota_state(&e.cfg.state_dir),
        QuotaFile::Valid(QuotaState {
            entered: now,
            resume_after: expected_resume,
            level: 0,
        })
    );
    let ib1 = inbox(&e, "ta-30-001");
    assert_eq!(ib1["status"], "held");
    assert_eq!(
        ib1["summary"],
        "今はGeminiの枠が切れてるから、戻ったら続けるね。"
    );

    // 2. 2 件目の agy 札は CLI を動かさず・回数にも数えず・inbox も出さず .held
    let _ = std::fs::remove_file(e.rec.join("agy_argv"));
    assert_eq!(read(&e.cfg.state_dir.join(HISTORY_NAME)).lines().count(), 1);
    assert_eq!(
        r.step(now + 10),
        Some(("ta-30-002".to_string(), Done::Held))
    );
    assert!(
        !e.rec.join("agy_argv").exists(),
        "枠待ち中は agy を動かさない"
    );
    assert_eq!(
        read(&e.cfg.state_dir.join(HISTORY_NAME)).lines().count(),
        1,
        "枠待ちで保留した札は 1 時間の回数に数えない"
    );
    assert!(
        !e.cfg.inbox_dir.join("task-ta-30-002.json").exists(),
        "同じ枠待ち期間では inbox を 2 回出さない"
    );
    let h2 = hold::read_hold(&e.cfg.queue_dir, "ta-30-002").unwrap();
    assert_eq!(h2.reason, HoldReason::Quota);
    assert_eq!(h2.resume_after, Some(expected_resume));

    // 3. claude 札は枠待ち中でも通常どおり動く
    assert_eq!(r.step(now + 20), Some(("ta-30-003".to_string(), Done::Ok)));
    assert_eq!(inbox(&e, "ta-30-003")["summary"], "クロードの答えだよ。");

    // 4. 再開時刻の前は何も動かない
    assert_eq!(r.step(expected_resume - 1), None);
    assert!(!e.rec.join("agy_argv").exists());

    // 5. 再開時刻で 1 件だけ試し実行 -> 成功で .runner-quota を消し、次の step で 2 件目が動く
    std::fs::write(
        e.rec.join("agy_stdout"),
        "{\"event\":\"init\"}\n{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"戻ったよ。\"}\n",
    )
    .unwrap();
    std::fs::write(e.rec.join("agy_exit"), "0\n").unwrap();

    assert_eq!(
        r.step(expected_resume),
        Some(("ta-30-001".to_string(), Done::Ok))
    );
    assert!(e.cfg.queue_dir.join("ta-30-001.done").exists());
    assert!(!e.cfg.queue_dir.join("ta-30-001.hold").exists());
    assert!(
        e.cfg.queue_dir.join("ta-30-002.held").exists(),
        "1 回の見回りで枠待ち札は 1 件だけ戻す"
    );
    assert_eq!(hold::read_quota_state(&e.cfg.state_dir), QuotaFile::Absent);
    assert_eq!(inbox(&e, "ta-30-001")["summary"], "戻ったよ。");

    assert_eq!(
        r.step(expected_resume + 1),
        Some(("ta-30-002".to_string(), Done::Ok))
    );
    assert!(e.cfg.queue_dir.join("ta-30-002.done").exists());
    assert!(!e.cfg.queue_dir.join("ta-30-002.hold").exists());

    // 秘密の error 本文は log / inbox / .hold / .runner-quota に一切出ない
    let log = log_text(&e);
    assert!(!log.contains(secret_err), "{log}");
    assert!(!log.contains("Resets in"), "{log}");
    assert!(!read(&e.cfg.inbox_dir.join("task-ta-30-001.json")).contains(secret_err));
}

#[test]
fn pr5_quota_backoff_escalation_trial_non_quota_and_state_write_fail() {
    use desk_companion_task::hold::{self, QuotaFile, QuotaState};

    let mut e = setup("pr5-quota-backoff", Mode::Ok("unused"));
    e.cfg.max_per_hour = 30;
    e.cfg.state_dir = e.root.join("state");
    e.cfg.agy_stream_result = true;
    e.cfg.agy_stderr_classify = true;
    e.cfg.quota_enabled = true;
    let secret = "SECRET_UNREADABLE_Q_77";
    e.cfg.agy_bin = make_fake_stream_agy(
        &e,
        "fake-agy-backoff",
        &format!(
            "{{\"event\":\"init\"}}\n{{\"event\":\"result\",\"status\":\"ERROR\",\"error\":\"{secret} quota reached; Resets in soon\"}}\n"
        ),
        "",
        1,
    );

    let mut t = 1_763_200_000;
    put_job_created(&e, "ta-31-001", "agy", t - 10);
    let mut r = Runner::new(e.cfg.clone()).unwrap();

    // 30 -> 60 -> 120 -> 300 -> 300（上限維持）
    for (level, mins) in [(0usize, 30i64), (1, 60), (2, 120), (3, 300), (4, 300)] {
        assert_eq!(r.step(t), Some(("ta-31-001".to_string(), Done::Held)));
        let want_ra = t + mins * 60;
        assert_eq!(
            hold::read_quota_state(&e.cfg.state_dir),
            QuotaFile::Valid(QuotaState {
                entered: t,
                resume_after: want_ra,
                level,
            }),
            "level={level}"
        );
        // 再開前は戻らない
        assert_eq!(r.step(want_ra - 1), None, "level={level}");
        t = want_ra;
    }
    // 同じ枠待ち期間の inbox は 1 回だけ
    let log = log_text(&e);
    assert_eq!(log.matches("job=ta-31-001 inbox=ok").count(), 1, "{log}");
    assert!(!log.contains(secret), "{log}");
    assert!(!read(&e.cfg.state_dir.join(hold::QUOTA_FILE)).contains(secret));
    assert!(!read(&e.cfg.queue_dir.join("ta-31-001.hold")).contains(secret));

    // 試し実行が枠切れ以外の失敗（auth）で終わったら .runner-quota を消す
    std::fs::write(
        e.rec.join("agy_stdout"),
        "{\"event\":\"init\"}\n{\"event\":\"result\",\"status\":\"ERROR\",\"error\":\"authentication required\"}\n",
    )
    .unwrap();
    assert_eq!(r.step(t), Some(("ta-31-001".to_string(), Done::Failed)));
    assert_eq!(hold::read_quota_state(&e.cfg.state_dir), QuotaFile::Absent);

    // 壊れた .runner-quota は 30 分の枠待ち中扱い（agy 未起動・回数不加算）
    std::fs::write(e.cfg.state_dir.join(hold::QUOTA_FILE), "corrupt\n").unwrap();
    let _ = std::fs::remove_file(e.rec.join("agy_argv"));
    let hist_before = read(&e.cfg.state_dir.join(HISTORY_NAME)).lines().count();
    put_job_created(&e, "ta-31-002", "agy", t);
    assert_eq!(r.step(t + 10), Some(("ta-31-002".to_string(), Done::Held)));
    assert!(!e.rec.join("agy_argv").exists());
    assert_eq!(
        read(&e.cfg.state_dir.join(HISTORY_NAME)).lines().count(),
        hist_before
    );
    let h2 = hold::read_hold(&e.cfg.queue_dir, "ta-31-002").unwrap();
    assert_eq!(h2.resume_after, Some(t + 10 + 30 * 60));

    // state_dir が書けない（通常ファイル）でも .hold の resume_after で保留し、event=quota-state-write-fail を記録
    let mut e2 = setup("pr5-quota-writefail", Mode::Ok("unused"));
    let bad_state = e2.root.join("state-file");
    std::fs::write(&bad_state, "not-a-dir").unwrap();
    e2.cfg.state_dir = bad_state;
    e2.cfg.agy_stream_result = true;
    e2.cfg.agy_stderr_classify = true;
    e2.cfg.quota_enabled = true;
    e2.cfg.agy_bin = make_fake_stream_agy(
        &e2,
        "fake-agy-wf",
        "{\"event\":\"init\"}\n{\"event\":\"result\",\"status\":\"ERROR\",\"error\":\"SECRET_WF Resets in 2m\"}\n",
        "",
        1,
    );
    let t0 = 1_763_210_000;
    put_job_created(&e2, "ta-31-003", "agy", t0);
    let mut r2 = Runner::new(e2.cfg.clone()).unwrap();
    assert_eq!(r2.step(t0), Some(("ta-31-003".to_string(), Done::Held)));
    let log2 = log_text(&e2);
    assert!(log2.contains("event=quota-state-write-fail"), "{log2}");
    assert!(!log2.contains("SECRET_WF"), "{log2}");
    let h3 = hold::read_hold(&e2.cfg.queue_dir, "ta-31-003").unwrap();
    assert_eq!(h3.resume_after, Some(t0 + 120 + 300));
    assert_eq!(r2.step(t0 + 419), None);
    std::fs::write(
        e2.rec.join("agy_stdout"),
        "{\"event\":\"init\"}\n{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"できたよ。\"}\n",
    )
    .unwrap();
    std::fs::write(e2.rec.join("agy_exit"), "0\n").unwrap();
    assert_eq!(r2.step(t0 + 420), Some(("ta-31-003".to_string(), Done::Ok)));
}

#[test]
fn pr5_quota_custom_patterns_default_off_and_429_not_quota() {
    use desk_companion_task::hold::{self, QuotaFile};

    // 1. カスタム quota.patterns を使う（既定語では枠切れにならない）
    let mut e1 = setup("pr5-quota-custom", Mode::Ok("unused"));
    e1.cfg.state_dir = e1.root.join("state");
    e1.cfg.agy_stream_result = true;
    e1.cfg.agy_stderr_classify = true;
    e1.cfg.quota_enabled = true;
    e1.cfg.quota_patterns = vec!["SYNTH_QUOTA_MARKER".into()];
    e1.cfg.agy_bin = make_fake_stream_agy(
        &e1,
        "fake-agy-custom",
        "{\"event\":\"init\"}\n{\"event\":\"result\",\"status\":\"ERROR\",\"error\":\"SYNTH_QUOTA_MARKER\"}\n",
        "",
        1,
    );
    let t0 = 1_763_220_000;
    put_job_created(&e1, "ta-32-001", "agy", t0);
    let mut r1 = Runner::new(e1.cfg.clone()).unwrap();
    assert_eq!(r1.step(t0), Some(("ta-32-001".to_string(), Done::Held)));
    assert!(matches!(
        hold::read_quota_state(&e1.cfg.state_dir),
        QuotaFile::Valid(_)
    ));

    // カスタムに無い既定語 "quota reached" は枠切れではなく .failed（other）
    hold::remove_quota_state(&e1.cfg.state_dir);
    std::fs::write(
        e1.rec.join("agy_stdout"),
        "{\"event\":\"init\"}\n{\"event\":\"result\",\"status\":\"ERROR\",\"error\":\"quota reached\"}\n",
    )
    .unwrap();
    put_job_created(&e1, "ta-32-002", "agy", t0 + 1);
    assert_eq!(
        r1.step(t0 + 1),
        Some(("ta-32-002".to_string(), Done::Failed))
    );
    assert!(log_text(&e1).contains("job=ta-32-002 target=agy event=end result=failed reason=other"));

    // 2. quota.enabled オフ（既定）なら PR-3 と同じく .failed（.hold も .runner-quota も書かない）
    let mut e2 = setup("pr5-quota-off", Mode::Ok("unused"));
    e2.cfg.state_dir = e2.root.join("state");
    e2.cfg.agy_stream_result = true;
    e2.cfg.agy_stderr_classify = true;
    e2.cfg.quota_enabled = false;
    e2.cfg.agy_bin = make_fake_stream_agy(
        &e2,
        "fake-agy-off",
        "{\"event\":\"init\"}\n{\"event\":\"result\",\"status\":\"ERROR\",\"error\":\"Resets in 2h\"}\n",
        "",
        1,
    );
    put_job_created(&e2, "ta-32-003", "agy", t0);
    let mut r2 = Runner::new(e2.cfg.clone()).unwrap();
    assert_eq!(r2.step(t0), Some(("ta-32-003".to_string(), Done::Failed)));
    assert!(e2.cfg.queue_dir.join("ta-32-003.failed").exists());
    assert!(!e2.cfg.queue_dir.join("ta-32-003.hold").exists());
    assert!(!e2.cfg.state_dir.exists());

    // 3. 既定の patterns では "429" 単独を枠切れにしない
    let mut e3 = setup("pr5-quota-429", Mode::Ok("unused"));
    e3.cfg.state_dir = e3.root.join("state");
    e3.cfg.agy_stream_result = true;
    e3.cfg.agy_stderr_classify = true;
    e3.cfg.quota_enabled = true;
    e3.cfg.agy_bin = make_fake_stream_agy(
        &e3,
        "fake-agy-429",
        "{\"event\":\"init\"}\n{\"event\":\"result\",\"status\":\"ERROR\",\"error\":\"HTTP 429 temporary\"}\n",
        "",
        1,
    );
    put_job_created(&e3, "ta-32-004", "agy", t0);
    let mut r3 = Runner::new(e3.cfg.clone()).unwrap();
    assert_eq!(r3.step(t0), Some(("ta-32-004".to_string(), Done::Failed)));
    assert!(e3.cfg.queue_dir.join("ta-32-004.failed").exists());
    assert_eq!(hold::read_quota_state(&e3.cfg.state_dir), QuotaFile::Absent);
}

#[test]
fn pr5_release_rules_credits_mode_tool_config_state_sandbox_and_order() {
    use desk_companion_task::hold::{self, HoldMeta, HoldReason};

    let t0 = 1_763_230_000;

    // 1. credits: credits.stop と settings.json の両方が直るまで戻らない
    {
        let mut e = setup("pr5-rel-credits", Mode::Ok("晴れだよ。"));
        e.cfg.max_per_hour = 10;
        e.cfg.state_dir = e.root.join("state");
        e.cfg.credits_check = true;
        let settings = write_settings(&e, r#"{"useG1Credits": true}"#);
        put_job_created(&e, "ta-33-001", "agy", t0);
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        r.agy_settings = Some(settings);
        assert_eq!(r.step(t0), Some(("ta-33-001".to_string(), Done::Held)));
        let stop = e
            .cfg
            .state_dir
            .join(desk_companion_task::guard::CREDITS_STOP);
        assert!(stop.exists());

        // settings だけ直しても credits.stop があるので戻らない
        write_settings(&e, r#"{"useG1Credits": false}"#);
        assert_eq!(r.step(t0 + 1), None);
        // credits.stop を消して settings が true のままなら戻らない
        std::fs::remove_file(&stop).unwrap();
        write_settings(&e, r#"{"useG1Credits": true}"#);
        assert_eq!(r.step(t0 + 2), None);
        // 両方そろえば戻って動く
        write_settings(&e, r#"{"useG1Credits": false}"#);
        assert_eq!(r.step(t0 + 3), Some(("ta-33-001".to_string(), Done::Ok)));
        assert!(log_text(&e).contains("job=ta-33-001 event=released why=credits"));
    }

    // 2. mode_unset: auto 以外の agy.mode で戻る
    {
        let mut e = setup("pr5-rel-mode", Mode::Ok("晴れだよ。"));
        e.cfg.max_per_hour = 10;
        e.cfg.state_dir = e.root.join("state");
        e.cfg.mode_required = true;
        e.cfg.agy_mode = None;
        put_job_created(&e, "ta-33-002", "agy", t0);
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        assert_eq!(r.step(t0), Some(("ta-33-002".to_string(), Done::Held)));
        r.cfg.agy_mode = Some("auto".into());
        assert_eq!(r.step(t0 + 1), None);
        r.cfg.agy_mode = Some("synth_mode".into());
        assert_eq!(r.step(t0 + 2), Some(("ta-33-002".to_string(), Done::Ok)));
        assert!(log_text(&e).contains("job=ta-33-002 event=released why=mode_unset"));
    }

    // 3. tool_violation: tool.stop を消せば戻る
    {
        let mut e = setup("pr5-rel-tool", Mode::Ok("unused"));
        e.cfg.max_per_hour = 10;
        e.cfg.state_dir = e.root.join("state");
        e.cfg.agy_stream_result = true;
        e.cfg.tool_watch = true;
        e.cfg.agy_bin = make_fake_stream_agy(
            &e,
            "fake-agy-tw",
            "{\"event\":\"init\"}\n{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"確認したよ。\"}\n",
            "",
            0,
        );
        desk_companion_task::make_private_dir(&e.cfg.state_dir).unwrap();
        let stop = e.cfg.state_dir.join(desk_companion_task::result::TOOL_STOP);
        std::fs::write(&stop, "2026-11-21T00:00:00Z\n").unwrap();
        put_job_created(&e, "ta-33-003", "agy", t0);
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        assert_eq!(r.step(t0), Some(("ta-33-003".to_string(), Done::Held)));
        assert_eq!(r.step(t0 + 1), None);
        std::fs::remove_file(&stop).unwrap();
        assert_eq!(r.step(t0 + 2), Some(("ta-33-003".to_string(), Done::Ok)));
        assert!(log_text(&e).contains("job=ta-33-003 event=released why=tool_violation"));
    }

    // 4. config: 同じプロセスでは戻さず、組み合わせを直した新しい Runner で戻る
    {
        let mut e = setup("pr5-rel-config", Mode::Ok("unused"));
        e.cfg.max_per_hour = 10;
        e.cfg.state_dir = e.root.join("state");
        e.cfg.quota_enabled = true;
        e.cfg.agy_stream_result = true;
        e.cfg.agy_stderr_classify = false;
        e.cfg.agy_bin = make_fake_stream_agy(
            &e,
            "fake-agy-cfg",
            "{\"event\":\"init\"}\n{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"直ったよ。\"}\n",
            "",
            0,
        );
        put_job_created(&e, "ta-33-004", "agy", t0);
        let mut r1 = Runner::new(e.cfg.clone()).unwrap();
        assert_eq!(r1.step(t0), Some(("ta-33-004".to_string(), Done::Held)));
        // 同じ Runner では設定を直しても戻さない
        r1.cfg.agy_stderr_classify = true;
        assert_eq!(r1.step(t0 + 1), None);
        assert!(e.cfg.queue_dir.join("ta-33-004.held").exists());

        // 新しい Runner（started_at > held_at）なら戻って動く
        e.cfg.agy_stderr_classify = true;
        let mut r2 = Runner::new(e.cfg.clone()).unwrap();
        assert_eq!(r2.step(t0 + 2), Some(("ta-33-004".to_string(), Done::Ok)));
        assert!(log_text(&e).contains("job=ta-33-004 event=released why=config"));
    }

    // 5. state: state_dir がシンボリックリンクから通常ディレクトリ（0700）に直れば戻る
    {
        let mut e = setup("pr5-rel-state", Mode::Ok("晴れだよ。"));
        e.cfg.max_per_hour = 10;
        let real_dir = e.root.join("real-state");
        std::fs::create_dir_all(&real_dir).unwrap();
        let state_path = e.root.join("state");
        std::os::unix::fs::symlink(&real_dir, &state_path).unwrap();
        e.cfg.state_dir = state_path.clone();
        e.cfg.mode_required = true;
        e.cfg.agy_mode = Some("synth_mode".into());
        put_job_created(&e, "ta-33-005", "agy", t0);
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        assert_eq!(r.step(t0), Some(("ta-33-005".to_string(), Done::Held)));
        assert_eq!(
            hold::read_hold(&e.cfg.queue_dir, "ta-33-005")
                .unwrap()
                .reason,
            HoldReason::State
        );
        assert_eq!(r.step(t0 + 1), None);
        std::fs::remove_file(&state_path).unwrap();
        assert_eq!(r.step(t0 + 2), Some(("ta-33-005".to_string(), Done::Ok)));
        assert!(log_text(&e).contains("job=ta-33-005 event=released why=state"));
    }

    // 6. sandbox_unverified: startup_probe で sandbox-ok ができれば戻る
    {
        let mut e = setup("pr5-rel-sandbox", Mode::Ok("unused"));
        e.cfg.max_per_hour = 10;
        e.cfg.state_dir = e.root.join("state");
        e.cfg.sandbox_check = true;
        e.cfg.agy_stream_result = true;
        e.cfg.probe_tool = Some("synth_shell".into());
        e.cfg.probe_command_key = Some("synth_cmd".into());
        e.cfg.deny_signatures = vec!["SYNTH_DENY_SIG".into()];
        let fake_sb = make_fake_sandbox_exec(&e, "fake-sb", "SYNTH_DENY_SIG", false);
        let fake_nc = make_fake_nc(&e);
        e.cfg.agy_bin = make_fake_probe_agy(
            &e,
            "fake-agy",
            "agy 1.0.0-synth",
            "synth_shell",
            "synth_cmd",
            "SYNTH_DENY_SIG",
            ProbeToolBehavior::Exact,
        );
        put_job_created(&e, "ta-33-006", "agy", t0);
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        r.agy_settings = Some(e.root.join("no-settings.json"));
        r.sandbox_exec_bin = fake_sb;
        r.nc_bin = fake_nc;
        r.probe_timing = fast_probe_timing();

        assert_eq!(r.step(t0), Some(("ta-33-006".to_string(), Done::Held)));
        assert_eq!(r.step(t0 + 1), None);
        r.startup_probe(t0 + 2).unwrap();
        assert_eq!(r.step(t0 + 3), Some(("ta-33-006".to_string(), Done::Ok)));
        assert!(log_text(&e).contains("job=ta-33-006 event=released why=sandbox_unverified"));
    }

    // 7. quota 戻しは created 昇順・再保留で inbox を二重に出さない
    {
        let mut e = setup("pr5-rel-order", Mode::Ok("unused"));
        e.cfg.max_per_hour = 10;
        e.cfg.state_dir = e.root.join("state");
        e.cfg.agy_stream_result = true;
        e.cfg.agy_stderr_classify = true;
        e.cfg.quota_enabled = true;
        e.cfg.mode_required = true;
        e.cfg.agy_mode = None;
        e.cfg.agy_bin = make_fake_stream_agy(
            &e,
            "fake-agy-ord",
            "{\"event\":\"init\"}\n{\"event\":\"result\",\"status\":\"SUCCESS\",\"response\":\"順番どおりだよ。\"}\n",
            "",
            0,
        );

        // 名前は ta-33-b > ta-33-a だが、created は ta-33-b の方が古い -> ta-33-b が先に戻る
        put_job_created(&e, "ta-33-a", "agy", t0 - 10);
        put_job_created(&e, "ta-33-b", "agy", t0 - 50);
        for (id, c) in [("ta-33-a", t0 - 10), ("ta-33-b", t0 - 50)] {
            std::fs::rename(
                e.cfg.queue_dir.join(format!("{id}.json")),
                e.cfg.queue_dir.join(format!("{id}.held")),
            )
            .unwrap();
            hold::write_hold(
                &e.cfg.queue_dir,
                id,
                &HoldMeta {
                    reason: HoldReason::Quota,
                    held_at: t0 - 5,
                    resume_after: Some(t0),
                    created: c,
                },
            )
            .unwrap();
        }
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        // ta-33-b が先に戻り、mode_required で再保留（1 回だけ inbox）
        assert_eq!(r.step(t0), Some(("ta-33-b".to_string(), Done::Held)));
        assert!(e.cfg.queue_dir.join("ta-33-a.held").exists());

        // ta-33-b を別の理由で再保留しても同じプロセスでは inbox を再送しない
        r.cfg.agy_mode = Some("synth_mode".into());
        r.cfg.credits_check = true;
        r.agy_settings = Some(e.root.join("no-settings.json"));
        // t0+1 で ta-33-a（quota）と ta-33-b（mode_unset）が両方戻り、名前の順で ta-33-a -> ta-33-b が動く
        assert_eq!(r.step(t0 + 1), Some(("ta-33-a".to_string(), Done::Held)));
        assert_eq!(r.step(t0 + 2), Some(("ta-33-b".to_string(), Done::Held)));
        let log = log_text(&e);
        assert_eq!(log.matches("job=ta-33-b inbox=ok").count(), 1, "{log}");
    }
}

#[test]
fn pr5_recover_and_cancel_on_held_and_default_off_untouched() {
    use desk_companion_task::hold::{self, HoldMeta, HoldReason};

    let t0 = 1_763_240_000;

    // 1. 保留機能がオン: 正常な .held は残し、.hold 不在・壊れた .hold は .failed にする
    {
        let mut e = setup("pr5-recover-on", Mode::Ok("unused"));
        e.cfg.state_dir = e.root.join("state");
        e.cfg.quota_enabled = true;
        e.cfg.agy_stream_result = true;
        e.cfg.agy_stderr_classify = true;

        for id in ["ta-34-valid", "ta-34-missing", "ta-34-bad", "ta-34-cancel"] {
            put_job_created(&e, id, "agy", t0);
            std::fs::rename(
                e.cfg.queue_dir.join(format!("{id}.json")),
                e.cfg.queue_dir.join(format!("{id}.held")),
            )
            .unwrap();
        }
        hold::write_hold(
            &e.cfg.queue_dir,
            "ta-34-valid",
            &HoldMeta {
                reason: HoldReason::Quota,
                held_at: t0,
                resume_after: Some(t0 + 3600),
                created: t0,
            },
        )
        .unwrap();
        hold::write_hold(
            &e.cfg.queue_dir,
            "ta-34-cancel",
            &HoldMeta {
                reason: HoldReason::Quota,
                held_at: t0,
                resume_after: Some(t0 + 3600),
                created: t0,
            },
        )
        .unwrap();
        std::fs::write(e.cfg.queue_dir.join("ta-34-bad.hold"), "reason=bogus\n").unwrap();
        std::fs::write(e.cfg.queue_dir.join("ta-34-cancel.cancel"), "{}").unwrap();

        let mut r = Runner::new(e.cfg.clone()).unwrap();
        r.recover(t0 + 10);

        assert!(e.cfg.queue_dir.join("ta-34-valid.held").exists());
        assert!(e.cfg.queue_dir.join("ta-34-valid.hold").exists());
        assert!(
            e.cfg.queue_dir.join("ta-34-cancel.cancel").exists(),
            ".held がある止める札は孤児として消さない"
        );
        for id in ["ta-34-missing", "ta-34-bad"] {
            assert!(
                e.cfg.queue_dir.join(format!("{id}.failed")).exists(),
                "{id}"
            );
            assert!(!e.cfg.queue_dir.join(format!("{id}.held")).exists(), "{id}");
            assert!(!e.cfg.queue_dir.join(format!("{id}.hold")).exists(), "{id}");
            let v = inbox(&e, id);
            assert_eq!(v["status"], "failed");
            assert_eq!(v["summary"], "「天気のこと」は途中で止まったよ。");
        }
        let log = log_text(&e);
        assert!(log.contains("job=ta-34-missing event=held-no-hold"));
        assert!(log.contains("job=ta-34-bad event=held-no-hold"));

        // .held への .cancel は CLI を動かさず .cancelled にし、.hold と .cancel を消す
        assert_eq!(
            r.step(t0 + 20),
            Some(("ta-34-cancel".to_string(), Done::Cancelled))
        );
        assert!(e.cfg.queue_dir.join("ta-34-cancel.cancelled").exists());
        assert!(!e.cfg.queue_dir.join("ta-34-cancel.held").exists());
        assert!(!e.cfg.queue_dir.join("ta-34-cancel.hold").exists());
        assert!(!e.cfg.queue_dir.join("ta-34-cancel.cancel").exists());
        assert!(!e.rec.join("argv").exists());
        assert_eq!(
            inbox(&e, "ta-34-cancel")["summary"],
            desk_companion_task::CANCELLED_SUMMARY
        );

        // 7 日超の片づけは対応する .hold も消す
        r.recover(desk_companion_task::unix_now() + desk_companion_task::KEEP_FINISHED_S + 100);
        assert!(!e.cfg.queue_dir.join("ta-34-valid.held").exists());
        assert!(!e.cfg.queue_dir.join("ta-34-valid.hold").exists());
    }

    // 2. すべて既定オフのときは .hold 無しの .held に触れない
    {
        let e = setup("pr5-recover-off", Mode::Ok("unused"));
        put_job_created(&e, "ta-34-orphan", "agy", t0);
        std::fs::rename(
            e.cfg.queue_dir.join("ta-34-orphan.json"),
            e.cfg.queue_dir.join("ta-34-orphan.held"),
        )
        .unwrap();
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        r.recover(t0 + 10);
        assert!(e.cfg.queue_dir.join("ta-34-orphan.held").exists());
        assert!(!e.cfg.queue_dir.join("ta-34-orphan.failed").exists());
        assert!(!e.cfg.inbox_dir.join("task-ta-34-orphan.json").exists());
    }
}

#[test]
fn pr5_guard_window_hold_release_not_counted_and_claude_unaffected() {
    use desk_companion_task::hold::{self, HoldReason};

    // 2025-11-15 00:00:00 JST = 1_763_132_400
    let jst_day = 1_763_132_400_i64;
    let t_0044 = jst_day + 44 * 60;
    let t_0045 = jst_day + 45 * 60;
    let t_0200 = jst_day + 2 * 3600;
    let t_0559 = jst_day + 5 * 3600 + 59 * 60;
    let t_0600 = jst_day + 6 * 3600;

    let mut e = setup("pr5-guard-window", Mode::Ok("できたよ。"));
    e.cfg.max_per_hour = 10;
    e.cfg.state_dir = e.root.join("state");
    e.cfg.guard_enabled = true;
    e.cfg.guard_model_work_marker = e.root.join("run/model-work.busy");

    // 1. 00:44 JST は開始できる
    put_job_created(&e, "ta-35-001", "agy", t_0044 - 5);
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    assert_eq!(r.step(t_0044), Some(("ta-35-001".to_string(), Done::Ok)));
    assert_eq!(read(&e.cfg.state_dir.join(HISTORY_NAME)).lines().count(), 1);

    // 2. 00:45 JST（余裕の中）は CLI を動かさず・回数にも数えず window で保留
    let _ = std::fs::remove_file(e.rec.join("argv"));
    put_job_created(&e, "ta-35-002", "agy", t_0045);
    assert_eq!(r.step(t_0045), Some(("ta-35-002".to_string(), Done::Held)));
    assert!(!e.rec.join("argv").exists());
    assert_eq!(
        read(&e.cfg.state_dir.join(HISTORY_NAME)).lines().count(),
        1,
        "時間帯で保留した札は 1 時間の回数に数えない"
    );
    let h = hold::read_hold(&e.cfg.queue_dir, "ta-35-002").unwrap();
    assert_eq!(h.reason, HoldReason::Window);
    assert_eq!(h.resume_after, Some(t_0600));
    let ib = inbox(&e, "ta-35-002");
    assert_eq!(ib["status"], "held");
    assert_eq!(ib["summary"], "「天気のこと」は今は頼めないよ。");

    // 3. 窓の中（02:00 JST）でも claude 札は影響を受けずに動く
    put_job_created(&e, "ta-35-003", "claude", t_0200);
    assert_eq!(r.step(t_0200), Some(("ta-35-003".to_string(), Done::Ok)));
    assert_eq!(inbox(&e, "ta-35-003")["summary"], "できたよ。");

    // 4. 05:59 JST はまだ戻らず、06:00 JST で同じ step 輪から戻って動く
    let _ = std::fs::remove_file(e.rec.join("argv"));
    assert_eq!(r.step(t_0559), None);
    assert!(e.cfg.queue_dir.join("ta-35-002.held").exists());
    assert!(!e.rec.join("argv").exists());

    assert_eq!(r.step(t_0600), Some(("ta-35-002".to_string(), Done::Ok)));
    assert!(e.cfg.queue_dir.join("ta-35-002.done").exists());
    assert!(!e.cfg.queue_dir.join("ta-35-002.hold").exists());
    assert!(log_text(&e).contains("job=ta-35-002 event=released why=window"));
}

#[test]
fn pr5_guard_model_work_marker_fresh_stale_once_garbled_and_window_order() {
    use desk_companion_task::guard_time::{self, MODEL_WORK_MAX_AGE_S};
    use desk_companion_task::hold::{self, HoldReason};

    // 2025-11-15 12:00:00 JST（既定の 01:00-06:00 の外）
    let jst_day = 1_763_132_400_i64;
    let t_noon = jst_day + 12 * 3600;
    let t_0200 = jst_day + 2 * 3600;
    let t_0600 = jst_day + 6 * 3600;

    // 1. 新鮮な印 -> model_work で保留・回数不加算・claude 無影響・印を消すと再開
    {
        let mut e = setup("pr5-guard-mw-fresh", Mode::Ok("できたよ。"));
        e.cfg.max_per_hour = 10;
        e.cfg.state_dir = e.root.join("state");
        e.cfg.guard_enabled = true;
        let run_dir = e.root.join("run");
        std::fs::create_dir_all(&run_dir).unwrap();
        let marker = run_dir.join("secret-model-work.busy");
        std::fs::write(&marker, format!("{}\n", t_noon - 600)).unwrap();
        e.cfg.guard_model_work_marker = marker.clone();

        put_job_created(&e, "ta-36-001", "agy", t_noon);
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        assert_eq!(r.step(t_noon), Some(("ta-36-001".to_string(), Done::Held)));
        assert!(!e.rec.join("argv").exists());
        assert!(!e.cfg.state_dir.join(HISTORY_NAME).exists());
        let h = hold::read_hold(&e.cfg.queue_dir, "ta-36-001").unwrap();
        assert_eq!(h.reason, HoldReason::ModelWork);
        assert_eq!(h.resume_after, None);
        assert_eq!(
            inbox(&e, "ta-36-001")["summary"],
            "「天気のこと」は今は頼めないよ。"
        );

        // claude 札は印があっても動く
        put_job_created(&e, "ta-36-002", "claude", t_noon + 1);
        assert_eq!(
            r.step(t_noon + 1),
            Some(("ta-36-002".to_string(), Done::Ok))
        );

        // 印が残っている間は戻らない
        assert_eq!(r.step(t_noon + 2), None);
        assert!(e.cfg.queue_dir.join("ta-36-001.held").exists());

        // 印を消すと戻って動く
        std::fs::remove_file(&marker).unwrap();
        assert_eq!(
            r.step(t_noon + 3),
            Some(("ta-36-001".to_string(), Done::Ok))
        );
        let log = log_text(&e);
        assert!(log.contains("job=ta-36-001 event=released why=model_work"));
        assert!(!log.contains("secret-model-work.busy"), "{log}");
    }

    // 2. 窓と印が両方あるときは window が先、窓明け後に model_work へ切り替わり inbox は 1 回だけ
    {
        let mut e = setup("pr5-guard-order", Mode::Ok("できたよ。"));
        e.cfg.max_per_hour = 10;
        e.cfg.state_dir = e.root.join("state");
        e.cfg.guard_enabled = true;
        let run_dir = e.root.join("run");
        std::fs::create_dir_all(&run_dir).unwrap();
        let marker = run_dir.join("model-work.busy");
        std::fs::write(&marker, format!("{}\n", t_0200 - 60)).unwrap();
        e.cfg.guard_model_work_marker = marker;

        put_job_created(&e, "ta-36-003", "agy", t_0200);
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        assert_eq!(r.step(t_0200), Some(("ta-36-003".to_string(), Done::Held)));
        assert_eq!(
            hold::read_hold(&e.cfg.queue_dir, "ta-36-003")
                .unwrap()
                .reason,
            HoldReason::Window
        );
        // 06:00 JST で window が解け、同じ step で model_work として再保留（inbox は二重送信しない）
        assert_eq!(r.step(t_0600), Some(("ta-36-003".to_string(), Done::Held)));
        assert_eq!(
            hold::read_hold(&e.cfg.queue_dir, "ta-36-003")
                .unwrap()
                .reason,
            HoldReason::ModelWork
        );
        let log = log_text(&e);
        assert_eq!(log.matches("job=ta-36-003 inbox=ok").count(), 1, "{log}");
    }

    // 3. 12 時間より古い印は無視し、event=model-work-stale をプロセスにつきちょうど 1 回だけ記録
    {
        let mut e = setup("pr5-guard-mw-stale", Mode::Ok("できたよ。"));
        e.cfg.max_per_hour = 10;
        e.cfg.state_dir = e.root.join("state");
        e.cfg.guard_enabled = true;
        let run_dir = e.root.join("run");
        std::fs::create_dir_all(&run_dir).unwrap();
        let marker = run_dir.join("stale-path.busy");
        std::fs::write(&marker, format!("{}\n", t_noon - MODEL_WORK_MAX_AGE_S - 1)).unwrap();
        e.cfg.guard_model_work_marker = marker;

        put_job_created(&e, "ta-36-004", "agy", t_noon);
        put_job_created(&e, "ta-36-005", "agy", t_noon + 1);
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        assert_eq!(r.step(t_noon), Some(("ta-36-004".to_string(), Done::Ok)));
        assert_eq!(
            r.step(t_noon + 1),
            Some(("ta-36-005".to_string(), Done::Ok))
        );
        let log = log_text(&e);
        assert_eq!(log.matches("event=model-work-stale").count(), 1, "{log}");
        assert!(!log.contains("stale-path.busy"), "{log}");
    }

    // 4. 壊れた中身の印は mtime へフォールバック（新鮮なら保留、12 時間超なら無視＋stale 記録 1 回）
    {
        let mut e = setup("pr5-guard-mw-garbled", Mode::Ok("できたよ。"));
        e.cfg.max_per_hour = 10;
        e.cfg.state_dir = e.root.join("state");
        e.cfg.guard_enabled = true;
        e.cfg.guard_margin_min = 0;
        let run_dir = e.root.join("run");
        std::fs::create_dir_all(&run_dir).unwrap();
        let marker = run_dir.join("garbled.busy");
        std::fs::write(&marker, "not-a-timestamp\n").unwrap();
        let mtime = std::fs::metadata(&marker)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        // mtime とも mtime+12h とも重ならない 30 分窓を選ぶ
        let h = ((mtime + guard_time::JST_OFFSET_S).rem_euclid(guard_time::SECS_PER_DAY) / 3600
            + 3)
            % 24;
        e.cfg.guard_quiet = vec![format!("{h:02}:00-{h:02}:30")];
        e.cfg.guard_model_work_marker = marker;

        put_job_created(&e, "ta-36-006", "agy", mtime);
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        assert_eq!(r.step(mtime), Some(("ta-36-006".to_string(), Done::Held)));
        assert_eq!(
            hold::read_hold(&e.cfg.queue_dir, "ta-36-006")
                .unwrap()
                .reason,
            HoldReason::ModelWork
        );

        // 12 時間 + 1 秒後なら mtime 経過で古くなり再開する
        assert_eq!(
            r.step(mtime + MODEL_WORK_MAX_AGE_S + 1),
            Some(("ta-36-006".to_string(), Done::Ok))
        );
        let log = log_text(&e);
        assert_eq!(log.matches("event=model-work-stale").count(), 1, "{log}");
    }
}

#[test]
fn pr5_guard_running_job_crossing_window_start_stops_process_group() {
    use std::sync::atomic::{AtomicI64, Ordering};
    static TEST_CLOCK: AtomicI64 = AtomicI64::new(0);
    fn fake_clock() -> i64 {
        TEST_CLOCK.load(Ordering::SeqCst)
    }

    // 2025-11-15 00:00:00 JST = 1_763_132_400
    let jst_day = 1_763_132_400_i64;
    let t_0040 = jst_day + 40 * 60;
    let t_0100 = jst_day + 60 * 60;
    TEST_CLOCK.store(t_0040, Ordering::SeqCst);

    let mut e = setup("pr5-guard-cross", Mode::Sleep);
    e.cfg.state_dir = e.root.join("state");
    e.cfg.guard_enabled = true;
    e.cfg.guard_model_work_marker = e.root.join("run/model-work.busy");
    e.cfg.timeout_s = 0;
    e.cfg.kill_grace_s = 1;
    put_job_created(&e, "ta-37-001", "agy", t_0040);

    let flag = e.rec.join("sleeppid");
    let h = std::thread::spawn(move || {
        let t = Instant::now();
        while !flag.exists() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(200));
        TEST_CLOCK.store(t_0100, Ordering::SeqCst);
    });

    let t0 = Instant::now();
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.clock = fake_clock;
    let got = r.step(t_0040);
    h.join().unwrap();

    assert_eq!(got, Some(("ta-37-001".to_string(), Done::Failed)));
    assert!(t0.elapsed() < Duration::from_secs(8), "{:?}", t0.elapsed());
    assert!(e.cfg.queue_dir.join("ta-37-001.failed").exists());
    assert!(!e.cfg.work_dir.join("ta-37-001").exists());
    let pid: i32 = read(&e.rec.join("sleeppid")).trim().parse().unwrap();
    assert!(gone(pid), "窓またぎ停止で agy の process group ごと消える");
    let v = inbox(&e, "ta-37-001");
    assert_eq!(v["status"], "failed");
    assert_eq!(
        v["summary"],
        "「天気のこと」は静かな時間に入ったので止めたよ。"
    );
    let log = log_text(&e);
    assert!(
        log.contains("job=ta-37-001 target=agy event=end result=failed reason=window"),
        "{log}"
    );
    assert!(!log.contains(SECRET_REQUEST), "{log}");

    // timeout_s > 0 の札では guard.enabled オンでも --print-timeout が維持される
    let mut e2 = setup("pr5-guard-timeout-keep", Mode::Ok("晴れだよ。"));
    e2.cfg.state_dir = e2.root.join("state");
    e2.cfg.guard_enabled = true;
    e2.cfg.guard_model_work_marker = e2.root.join("run/model-work.busy");
    e2.cfg.timeout_s = 120;
    put_job_created(&e2, "ta-37-002", "agy", t_0040);
    let mut r2 = Runner::new(e2.cfg.clone()).unwrap();
    TEST_CLOCK.store(t_0040, Ordering::SeqCst);
    r2.clock = fake_clock;
    assert_eq!(r2.step(t_0040), Some(("ta-37-002".to_string(), Done::Ok)));
    let argv2 = read(&e2.rec.join("argv"));
    let lines2: Vec<&str> = argv2.lines().collect();
    assert!(
        lines2
            .windows(2)
            .any(|p| p[0] == "--print-timeout" && p[1] == "120s"),
        "{argv2}"
    );
}

#[test]
fn pr5_shared_state_lock_history_and_default_off_identical_behavior() {
    // 2025-11-15 12:00:00 JST（窓の外）と 02:00:00 JST（窓の中）
    let jst_day = 1_763_132_400_i64;
    let t_noon = jst_day + 12 * 3600;
    let t_0200 = jst_day + 2 * 3600;

    // 1. 共通ロック: state_dir への 2 つ目の Lock::take は保持中に失敗し、落とせば再び取れる
    {
        let mut e = setup("pr5-shared-lock", Mode::Ok("ok"));
        e.cfg.state_dir = e.root.join("state");
        e.cfg.guard_enabled = true;
        assert!(e.cfg.state_shared());
        desk_companion_task::guard::check_state_dir(&e.cfg.state_dir).unwrap();
        let lock1 = Lock::take(&e.cfg.state_dir).unwrap();
        assert!(Lock::take(&e.cfg.state_dir).is_err());
        drop(lock1);
        assert!(Lock::take(&e.cfg.state_dir).is_ok());
    }

    // 2. 共通履歴: 2 つの source の行と数値だけの旧行を合計で数え、queue 側ファイルは触らない
    {
        let mut e = setup("pr5-shared-hist", Mode::Ok("できたよ。"));
        e.cfg.state_dir = e.root.join("state");
        e.cfg.guard_enabled = true;
        e.cfg.guard_model_work_marker = e.root.join("run/model-work.busy");
        e.cfg.max_per_hour = 3;
        desk_companion_task::guard::check_state_dir(&e.cfg.state_dir).unwrap();
        // queue 側の旧ファイルは自動移行しない（読まない）
        std::fs::write(
            e.cfg.queue_dir.join(HISTORY_NAME),
            format!("{}\n{}\n{}\n", t_noon - 10, t_noon - 20, t_noon - 30),
        )
        .unwrap();
        // state_dir 側に shinano 1 件 + 旧数値のみ 1 件（luna 扱い）+ 1 時間より前 1 件
        std::fs::write(
            e.cfg.state_dir.join(HISTORY_NAME),
            format!(
                "{} shinano\n{}\n{} shinano\n",
                t_noon - 100,
                t_noon - 200,
                t_noon - 3601
            ),
        )
        .unwrap();

        put_job_created(&e, "ta-38-001", "agy", t_noon);
        put_job_created(&e, "ta-38-002", "agy", t_noon + 1);
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        // 既存 2 件 + 1 件目 = 3 件で成功
        assert_eq!(r.step(t_noon), Some(("ta-38-001".to_string(), Done::Ok)));
        // 2 件目は上限 3 件に達して RateLimited
        assert_eq!(
            r.step(t_noon + 1),
            Some(("ta-38-002".to_string(), Done::RateLimited))
        );
        let shared = read(&e.cfg.state_dir.join(HISTORY_NAME));
        assert_eq!(
            shared.lines().collect::<Vec<_>>(),
            vec![
                format!("{} shinano", t_noon - 100),
                format!("{} luna", t_noon - 200),
                format!("{t_noon} luna"),
            ]
        );
        // queue 側の旧ファイルには書き足さない
        assert_eq!(read(&e.cfg.queue_dir.join(HISTORY_NAME)).lines().count(), 3);
    }

    // 3. 既定オフ（guard.enabled=false, quota.enabled=false）: 窓の中＋新鮮な印でも動き、履歴は queue_dir のみ・state_dir 未作成
    {
        let mut e = setup("pr5-guard-default-off", Mode::Ok("晴れだよ。"));
        e.cfg.state_dir = e.root.join("state");
        assert!(!e.cfg.guard_enabled && !e.cfg.quota_enabled && !e.cfg.state_shared());
        let run_dir = e.root.join("run");
        std::fs::create_dir_all(&run_dir).unwrap();
        let marker = run_dir.join("model-work.busy");
        std::fs::write(&marker, format!("{}\n", t_0200 - 10)).unwrap();
        e.cfg.guard_model_work_marker = marker;

        put_job_created(&e, "ta-38-003", "agy", t_0200);
        let mut r = Runner::new(e.cfg.clone()).unwrap();
        assert_eq!(r.step(t_0200), Some(("ta-38-003".to_string(), Done::Ok)));
        assert!(
            !e.cfg.state_dir.exists(),
            "既定オフなら state_dir を作らない"
        );
        assert_eq!(
            read(&e.cfg.queue_dir.join(HISTORY_NAME)),
            format!("{t_0200}\n")
        );
        let argv = read(&e.rec.join("argv"));
        let lines: Vec<&str> = argv.lines().collect();
        assert_eq!(lines[0], "--sandbox");
        assert!(!lines.contains(&"--mode"));
        assert!(lines
            .windows(2)
            .any(|p| p[0] == "--output-format" && p[1] == "text"));
        assert_eq!(inbox(&e, "ta-38-003")["summary"], "晴れだよ。");
        let log = log_text(&e);
        assert!(log.contains("event=start") && log.contains("event=end result=done"));
        assert!(!log.contains("window") && !log.contains("model_work"));
    }
}

fn probe_env(name: &str) -> (Env, PathBuf, PathBuf) {
    let mut e = setup(name, Mode::Ok("unused"));
    e.cfg.state_dir = e.root.join("state");
    e.cfg.sandbox_check = true;
    e.cfg.agy_stream_result = true;
    e.cfg.probe_tool = Some("synth_shell".into());
    e.cfg.probe_command_key = Some("synth_cmd".into());
    e.cfg.deny_signatures = vec!["SYNTH_DENY_SIG".into()];
    e.cfg.guard_model_work_marker = e.root.join("run/model-work.busy");
    let fake_sb = make_fake_sandbox_exec(&e, "fake-sb", "SYNTH_DENY_SIG", false);
    let fake_nc = make_fake_nc(&e);
    (e, fake_sb, fake_nc)
}

fn probe_runs(e: &Env) -> usize {
    log_text(e)
        .lines()
        .filter(|l| l.contains("event=probe result=ok") || l.contains("event=probe result=fail"))
        .count()
}

#[test]
fn r173_failed_probe_retries_with_backoff_only_while_a_job_is_held() {
    let (mut e, fake_sb, fake_nc) = probe_env("r173-retry");
    let agy = |e: &Env, b| {
        make_fake_probe_agy(
            e,
            "fake-agy",
            "agy 1.0.0-synth",
            "synth_shell",
            "synth_cmd",
            "SYNTH_DENY_SIG",
            b,
        )
    };
    e.cfg.agy_bin = agy(&e, ProbeToolBehavior::QuotaNoTool);
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.agy_settings = Some(e.root.join("no-settings.json"));
    r.sandbox_exec_bin = fake_sb;
    r.nc_bin = fake_nc;
    r.probe_timing = fast_probe_timing();
    let t0 = 1_763_190_000_i64;

    // 起動時の確かめが落ちる → 30 分後にやり直す予定
    assert_eq!(r.probe_gated(t0).unwrap_err().reason, "quota");
    assert_eq!(r.probe_retry_at(), Some(t0 + 30 * 60));
    assert_eq!(probe_runs(&e), 1);

    // 時刻が来ても、保留中の札が無ければ枠を使わない
    r.maybe_reprobe(t0 + 30 * 60);
    assert_eq!(probe_runs(&e), 1);

    // 札が保留になる
    put_job(&e, "ta-73-000", "agy");
    assert_eq!(r.drain(), vec![("ta-73-000".to_string(), Done::Held)]);

    // 時刻の前はやり直さない。来たらやり直し、また落ちたら次は 60 分後
    r.maybe_reprobe(t0 + 30 * 60 - 1);
    assert_eq!(probe_runs(&e), 1);
    r.maybe_reprobe(t0 + 30 * 60);
    assert_eq!(probe_runs(&e), 2);
    assert_eq!(r.probe_retry_at(), Some(t0 + 30 * 60 + 60 * 60));

    // 直ったあとのやり直しで印ができ、保留の札が動き、やり直しの予定は消える
    let _ = agy(&e, ProbeToolBehavior::Exact);
    r.maybe_reprobe(t0 + 90 * 60);
    assert_eq!(probe_runs(&e), 3);
    assert!(desk_companion_task::probe::read_stamp(&e.cfg.state_dir).is_some());
    assert_eq!(r.probe_retry_at(), None);
    assert_eq!(r.drain(), vec![("ta-73-000".to_string(), Done::Ok)]);
}

#[test]
fn r173_probe_waits_for_the_quiet_window_and_model_work_marker() {
    let (mut e, fake_sb, fake_nc) = probe_env("r173-window");
    e.cfg.guard_enabled = true;
    e.cfg.guard_quiet = vec!["01:00-06:00".into()];
    e.cfg.guard_margin_min = 15;
    e.cfg.agy_bin = make_fake_probe_agy(
        &e,
        "fake-agy",
        "agy 1.0.0-synth",
        "synth_shell",
        "synth_cmd",
        "SYNTH_DENY_SIG",
        ProbeToolBehavior::Exact,
    );
    let mut r = Runner::new(e.cfg.clone()).unwrap();
    r.agy_settings = Some(e.root.join("no-settings.json"));
    r.sandbox_exec_bin = fake_sb;
    r.nc_bin = fake_nc;
    r.probe_timing = fast_probe_timing();
    // 2025-11-15 00:00 JST
    let jst_day = 1_763_132_400_i64;

    // 03:00 JST（静かな時間帯）は agy を動かさず、06:00 にやり直す
    let err = r.probe_gated(jst_day + 3 * 3600).unwrap_err();
    assert_eq!(err.reason, "window");
    assert_eq!(probe_runs(&e), 0);
    assert!(!e.cfg.state_dir.join(desk_companion_task::probe::SANDBOX_OK).exists());
    assert_eq!(r.probe_retry_at(), Some(jst_day + 6 * 3600));
    assert!(log_text(&e).contains("event=probe result=skip why=window"));

    // 窓の手前の余裕（00:50）も見送る
    assert_eq!(r.probe_gated(jst_day + 50 * 60).unwrap_err().reason, "window");
    assert_eq!(probe_runs(&e), 0);

    // モデル作業の印があれば見送り、30 分後にやり直す
    let marker = e.cfg.guard_model_work_marker.clone();
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    let t = jst_day + 7 * 3600;
    std::fs::write(&marker, format!("{t}\n")).unwrap();
    assert_eq!(r.probe_gated(t).unwrap_err().reason, "model_work");
    assert_eq!(probe_runs(&e), 0);
    assert_eq!(r.probe_retry_at(), Some(t + 30 * 60));

    // 印が消えれば確かめる
    std::fs::remove_file(&marker).unwrap();
    assert_eq!(r.probe_gated(t + 30 * 60), Ok(()));
    assert_eq!(probe_runs(&e), 1);
    assert_eq!(r.probe_retry_at(), None);
}
