//! r41: cal-bridge の結合テスト。モックの受け手（Unix ソケット）と確かめ用の時計（600 倍）で、実時間を待たない。
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

const START: i64 = 1_793_923_200; // 2026-11-06 09:00 JST（= 00:00 UTC）

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("calb-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ics(events: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//r41 test//EN\r\n{events}END:VCALENDAR\r\n")
}

/// 受け手を立て、cal-bridge を動かし、受けた行と標準エラーを返す。
fn run(
    name: &str,
    ics_text: &str,
    extra: &str,
    start_offset_s: i64,
    run_for: u32,
) -> (Vec<serde_json::Value>, String) {
    let d = dir(name);
    let sock = d.join("ext.sock");
    let l = UnixListener::bind(&sock).unwrap();
    l.set_nonblocking(true).unwrap();
    std::fs::write(d.join("a.ics"), ics_text).unwrap();
    let cfg = format!(
        r#"{{"enabled":true,"socket":"{}","source":{{"ics_file":"{}"}},"clock":{{"speed":600,"start_unix":{}}}{extra}}}"#,
        sock.display(),
        d.join("a.ics").display(),
        START + start_offset_s
    );
    std::fs::write(d.join("c.json"), cfg).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_cal-bridge"))
        .args([
            "--config",
            d.join("c.json").to_str().unwrap(),
            "--run-for",
            &run_for.to_string(),
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let mut lines = Vec::new();
    while let Ok((s, _)) = l.accept() {
        // macOS: 相手が先に閉じたソケットへの設定は EINVAL になりうる（受けたデータは読める）
        let _ = s.set_nonblocking(false);
        let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
        for ln in BufReader::new(s).lines().map_while(Result::ok) {
            lines.push(serde_json::from_str(&ln).unwrap());
        }
    }
    let _ = std::fs::remove_dir_all(&d);
    (lines, String::from_utf8_lossy(&out.stderr).to_string())
}

const MEETING: &str = "BEGIN:VEVENT\r\nUID:r41-test-1\r\nDTSTART:20261106T000000Z\r\nDTEND:20261106T003000Z\r\nSUMMARY:架空の打ち合わせ\r\nEND:VEVENT\r\n";

#[test]
fn ten_minutes_before_once() {
    // 15 分前から 20 分（時計の秒）動かす: 10 分前に 1 回だけ
    let (l, err) = run("once", &ics(MEETING), "", -900, 1200);
    let pre: Vec<_> = l.iter().filter(|v| v["kind"] == "pre_event").collect();
    assert_eq!(pre.len(), 1, "{l:?} {err}");
    let v = pre[0];
    assert_eq!(v["source"], "cal");
    // 600 倍速時計のため CI 負荷による数十〜百 ms の揺らぎで 8〜10分 になることがある（±120 仮想秒 = 実時間 200ms）
    let val = v["value"].as_str().unwrap();
    assert!(
        matches!(val, "10分" | "9分" | "8分"),
        "unexpected value: {val}"
    );
    assert_eq!(v["priority"], "normal");
    let fb = v["fallback"].as_str().unwrap();
    assert!(
        fb == format!("あと{val}で予定の時間だよ。"),
        "unexpected fallback: {fb}"
    );
    let ts = v["ts"].as_f64().unwrap();
    assert!((ts - (START - 600) as f64).abs() < 120.0, "ts {ts}");
    assert!(
        !v.to_string().contains("架空の打ち合わせ"),
        "既定は予定名を渡さない"
    );
    assert!(!err.contains("架空の打ち合わせ"), "記録に予定名を出さない");
}

#[test]
fn title_only_when_enabled_and_never_in_log() {
    let (l, err) = run(
        "title",
        &ics(MEETING),
        r#","pre_event":{"include_title":true}"#,
        -700,
        300,
    );
    assert_eq!(l.len(), 1, "{err}");
    assert!(l[0]["prompt"]
        .as_str()
        .unwrap()
        .contains("架空の打ち合わせ"));
    assert!(!err.contains("架空の打ち合わせ"));
}

#[test]
fn late_start_beyond_grace_is_quiet_and_cancelled_is_skipped() {
    // 5 分前に起動（10 分前から 300 秒過ぎ、grace 90 秒）: 話さない
    let (l, _) = run("late", &ics(MEETING), "", -300, 200);
    assert!(l.is_empty(), "{l:?}");
    let cancelled = MEETING.replace("SUMMARY", "STATUS:CANCELLED\r\nSUMMARY");
    let (l, _) = run("cancel", &ics(&cancelled), "", -900, 600);
    assert!(l.is_empty());
}

#[test]
fn in_meeting_context_and_disabled() {
    let (l, _) = run(
        "ctx",
        &ics(MEETING),
        r#","in_meeting":{"enabled":true},"pre_event":{"enabled":false}"#,
        -60,
        1900,
    );
    let vals: Vec<&str> = l.iter().map(|v| v["value"].as_str().unwrap()).collect();
    assert_eq!(vals, vec!["free", "busy", "free"]);
    assert!(l
        .iter()
        .all(|v| v["kind"] == "context" && v["priority"] == "low"));
    // enabled: false（既定）は何もしないで終わる
    let d = dir("off");
    std::fs::write(
        d.join("c.json"),
        r#"{"socket":"/nonexistent/x.sock","source":{"ics_file":"/nonexistent/a.ics"}}"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_cal-bridge"))
        .args(["--config", d.join("c.json").to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("無効"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn check_config_hides_url() {
    let d = dir("check");
    std::fs::write(
        d.join("c.json"),
        r#"{"enabled":true,"socket":"/tmp/x.sock","source":{"url_env":"CAL_ICS_URL"}}"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_cal-bridge"))
        .env(
            "CAL_ICS_URL",
            "https://example.invalid/private-dummy-0000/basic.ics",
        )
        .args(["--check-config", d.join("c.json").to_str().unwrap()])
        .output()
        .unwrap();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{all}");
    assert!(
        all.contains("CAL_ICS_URL")
            && !all.contains("private-dummy")
            && !all.contains("example.invalid")
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// r56: `--dry-run` は送らず、数・種類・時刻だけを標準出力へ。enabled: false でも動く。予定名・URL を出さない
#[test]
fn dry_run_counts_only_and_sends_nothing() {
    let d = dir("dry");
    let sock = d.join("ext.sock");
    let l = UnixListener::bind(&sock).unwrap();
    l.set_nonblocking(true).unwrap();
    std::fs::write(d.join("a.ics"), ics(MEETING)).unwrap();
    std::fs::write(
        d.join("c.json"),
        format!(
            r#"{{"socket":"{}","source":{{"ics_file":"{}"}},"clock":{{"start_unix":{}}},"pre_event":{{"include_title":true}}}}"#,
            sock.display(),
            d.join("a.ics").display(),
            START - 900
        ),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_cal-bridge"))
        .args([
            "--config",
            d.join("c.json").to_str().unwrap(),
            "--dry-run",
            "--hours",
            "2",
        ])
        .output()
        .unwrap();
    let so = String::from_utf8_lossy(&out.stdout).to_string();
    let se = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(out.status.success(), "{so}{se}");
    assert!(so.contains("予定: 1 件"), "{so}");
    assert!(so.contains("+00:05\tpre_event\t10分"), "{so}");
    assert!(so.contains("pre_event 1"), "{so}");
    assert!(!so.contains("架空") && !se.contains("架空"), "{so}{se}");
    assert!(l.accept().is_err(), "dry-run は本体へ送らない");
    let _ = std::fs::remove_dir_all(&d);
}

/// r56: URL の取り元で `--dry-run`。偽の curl が失敗しても成功しても、URL は出さない。失敗は終了 3
#[test]
fn dry_run_url_never_printed() {
    use std::os::unix::fs::PermissionsExt;
    let d = dir("dryurl");
    let curl = d.join("curl");
    let body = ics(MEETING).replace("\r\n", "\\r\\n");
    std::fs::write(
        &curl,
        format!("#!/bin/sh\ncat >/dev/null\nif [ -n \"$FAIL\" ]; then echo 'curl: https://example.invalid/private-dummy' >&2; exit 22; fi\nprintf '{body}'\n"),
    )
    .unwrap();
    std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        d.join("c.json"),
        format!(
            r#"{{"socket":"/nonexistent/x.sock","source":{{"url_env":"CAL_ICS_URL"}},"curl":"{}","clock":{{"start_unix":{}}}}}"#,
            curl.display(),
            START - 900
        ),
    )
    .unwrap();
    for fail in [false, true] {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cal-bridge"));
        c.env(
            "CAL_ICS_URL",
            "https://example.invalid/private-dummy-0000/basic.ics",
        )
        .args(["--config", d.join("c.json").to_str().unwrap(), "--dry-run"]);
        if fail {
            c.env("FAIL", "1");
        }
        let out = c.output().unwrap();
        let all = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !all.contains("private-dummy")
                && !all.contains("example.invalid")
                && !all.contains("架空"),
            "{all}"
        );
        if fail {
            assert_eq!(out.status.code(), Some(3), "{all}");
        } else {
            assert!(out.status.success(), "{all}");
            assert!(all.contains("pre_event 1"), "{all}");
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// r56: `--once` は 1 回だけ判定して終わる（10 分前ちょうどに起動 → 1 回渡す。15 分前 → 何も渡さず終わる）
#[test]
fn once_runs_one_cycle() {
    for (off, want) in [(-600i64, 1usize), (-900, 0)] {
        let d = dir(&format!("once{}", -off));
        let sock = d.join("ext.sock");
        let l = UnixListener::bind(&sock).unwrap();
        l.set_nonblocking(true).unwrap();
        std::fs::write(d.join("a.ics"), ics(MEETING)).unwrap();
        std::fs::write(
            d.join("c.json"),
            format!(
                r#"{{"enabled":true,"socket":"{}","source":{{"ics_file":"{}"}},"clock":{{"start_unix":{}}}}}"#,
                sock.display(),
                d.join("a.ics").display(),
                START + off
            ),
        )
        .unwrap();
        let t = std::time::Instant::now();
        let out = Command::new(env!("CARGO_BIN_EXE_cal-bridge"))
            .args(["--config", d.join("c.json").to_str().unwrap(), "--once"])
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(t.elapsed() < Duration::from_secs(10), "1 回で終わる");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("--once"), "{err}");
        let mut n = 0;
        while let Ok((s, _)) = l.accept() {
            let _ = s.set_nonblocking(false);
            let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
            n += BufReader::new(s).lines().map_while(Result::ok).count();
        }
        assert_eq!(n, want, "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }
    // 取れない ICS は終了 3
    let d = dir("oncebad");
    std::fs::write(
        d.join("c.json"),
        r#"{"enabled":true,"socket":"/nonexistent/x.sock","source":{"ics_file":"/nonexistent/a.ics"}}"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_cal-bridge"))
        .args(["--config", d.join("c.json").to_str().unwrap(), "--once"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    let _ = std::fs::remove_dir_all(&d);
}
