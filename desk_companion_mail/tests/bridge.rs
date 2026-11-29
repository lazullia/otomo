//! r42: mail-bridge の結合テスト。見本のメール（架空。件名・本文・URL・アドレスに CANARY を入れてある）と
//! モックの受け手（Unix ソケット）で、知らせの形・起動時の既読扱い・二重に知らせないこと・中身を出さないことを確かめる。
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

fn samples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/mail-samples")
}
fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/mail")
}
fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mailb-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_mail-bridge"))
}

/// 中身（件名・本文・URL・アドレス・添付の中身）が漏れていないか
fn assert_no_content(s: &str) {
    let l = s.to_lowercase();
    for bad in [
        "canary",
        "@",
        "http:",
        "https:",
        "://",
        "example.",
        ".test",
        ".invalid",
        "見積もり",
        "請求書",
        "至急",
        "パスワード",
    ] {
        assert!(
            !l.contains(bad),
            "出してはいけないもの {bad:?} が出た:\n{s}"
        );
    }
}

#[test]
fn check_config_shows_counts_only() {
    for c in ["minimal", "all-rules", "strict", "lenient"] {
        let o = bin()
            .args([
                "--check-config",
                examples().join(format!("{c}.json")).to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(o.status.success(), "{c}");
        let s = format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        assert!(
            s.contains("知らせる送り主") && s.contains("有効: いいえ"),
            "{s}"
        );
        assert_no_content(&s);
        assert!(!s.contains("たろう") && !s.contains("mail-samples"), "{s}");
    }
}

#[test]
fn disabled_does_nothing() {
    let o = bin()
        .args([
            "--config",
            examples().join("minimal.json").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("無効"));
    assert!(o.stdout.is_empty());
}

#[test]
fn rejects_secrets_in_config() {
    let d = dir("secret");
    std::fs::write(d.join("c.json"), r#"{"imap_password":"hunter2-CANARY"}"#).unwrap();
    let o = bin()
        .args(["--check-config", d.join("c.json").to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!o.status.success());
    let s = String::from_utf8_lossy(&o.stderr);
    assert!(s.contains("書かないで") && !s.contains("hunter2"), "{s}");
    let _ = std::fs::remove_dir_all(&d);
}

/// 見本のメール 1 通ずつの判定（all-rules の設定）
#[test]
fn dry_run_table() {
    let d = dir("dry");
    let cfg = std::fs::read_to_string(examples().join("all-rules.json"))
        .unwrap()
        .replace(
            "\"examples/mail-samples\"",
            &format!("{:?}", samples().to_str().unwrap()),
        );
    std::fs::write(d.join("c.json"), cfg).unwrap();
    let o = bin()
        .args(["--config", d.join("c.json").to_str().unwrap(), "--dry-run"])
        .output()
        .unwrap();
    assert!(o.status.success());
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    let get = |f: &str| -> String {
        out.lines()
            .find(|l| l.starts_with(f))
            .unwrap_or_else(|| panic!("{f} が無い"))
            .split('\t')
            .nth(2)
            .unwrap()
            .to_string()
    };
    let want = [
        ("01-", "notify"),
        ("02-", "notify"),
        ("03-", "notify"),
        ("04-", "notify"),
        ("05-", "none(none)"),
        ("06-", "none(none)"),
        ("07-", "none(none)"),
        ("08-", "suspicious"),
        ("09-", "suspicious"),
        ("10-", "none(none)"),
        ("11-", "suspicious"),
        ("12-", "notify"),
        ("13-", "none(none)"),
        ("14-", "notify"),
        ("15-", "none(parse)"),
        ("16-", "none(none)"),
        ("17-", "suspicious"),
    ];
    for (f, w) in want {
        assert!(get(f).starts_with(w), "{f}: {}", get(f));
    }
    // 理由コードだけ（語・URL・アドレスは出さない）
    let body: String = out
        .lines()
        .map(|l| l.split('\t').skip(1).collect::<Vec<_>>().join("\t") + "\n")
        .collect();
    assert_no_content(&body);
    assert_no_content(&String::from_utf8_lossy(&o.stderr));
    let _ = std::fs::remove_dir_all(&d);
}

fn copy(name: &str, to: &Path, as_name: &str) {
    std::fs::copy(samples().join(name), to.join(as_name)).unwrap();
}

/// 起動時のメールは既読、新着は 1 通 1 回、怪しいものは怪しい知らせだけ、中身は出さない
#[test]
fn socket_new_mail_once_and_no_content() {
    let d = dir("sock");
    let inbox = d.join("inbox");
    std::fs::create_dir_all(inbox.join("new")).unwrap();
    std::fs::create_dir_all(inbox.join("cur")).unwrap();
    std::fs::create_dir_all(inbox.join("tmp")).unwrap();
    // 起動時にあるメール（知らせない）
    copy("01-friend-alias.eml", &inbox.join("cur"), "1000.a:2,S");
    copy("04-keyword.eml", &inbox.join("cur"), "1001.a:2,S");
    let sock = d.join("ext.sock");
    let l = UnixListener::bind(&sock).unwrap();
    l.set_nonblocking(true).unwrap();
    let cfg = std::fs::read_to_string(examples().join("all-rules.json"))
        .unwrap()
        .replace(
            "\"examples/mail-samples\"",
            &format!("{:?}", inbox.to_str().unwrap()),
        )
        .replace(
            "\"/tmp/desk-companion-ext.sock\"",
            &format!("{:?}", sock.to_str().unwrap()),
        )
        .replace("\"enabled\": false", "\"enabled\": true")
        .replace("\"scan_s\": 30", "\"scan_s\": 1");
    std::fs::write(d.join("c.json"), cfg).unwrap();
    let child = bin()
        .args([
            "--config",
            d.join("c.json").to_str().unwrap(),
            "--run-for",
            "5",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    copy("02-family-display-name.eml", &inbox.join("new"), "2000.b");
    copy("03-important-label.eml", &inbox.join("new"), "2001.b");
    copy("08-phishing-bank.eml", &inbox.join("new"), "2002.b");
    copy("09-spoofed-friend.eml", &inbox.join("new"), "2003.b");
    copy("15-broken.eml", &inbox.join("new"), "2004.b");
    copy("05-ordinary.eml", &inbox.join("new"), "2005.b");
    std::thread::sleep(Duration::from_millis(1500));
    // 同じメール（同じ Message-ID）が cur/ に移っても、名前違いで来ても知らせ直さない
    std::fs::rename(inbox.join("new/2000.b"), inbox.join("cur/2000.b:2,S")).unwrap();
    copy("02-family-display-name.eml", &inbox.join("new"), "2006.dup");
    let o = child.wait_with_output().unwrap();
    assert!(o.status.success());
    let mut raw = String::new();
    while let Ok((s, _)) = l.accept() {
        let _ = s.set_nonblocking(false);
        let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
        for ln in BufReader::new(s).lines().map_while(Result::ok) {
            raw.push_str(&ln);
            raw.push('\n');
        }
    }
    let lines: Vec<serde_json::Value> = raw
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let kinds: Vec<&str> = lines.iter().map(|v| v["kind"].as_str().unwrap()).collect();
    let err = String::from_utf8_lossy(&o.stderr).to_string();
    assert_eq!(
        kinds.iter().filter(|k| **k == "mail_new").count(),
        2,
        "{raw}\n{err}"
    );
    assert_eq!(
        kinds.iter().filter(|k| **k == "mail_suspicious").count(),
        2,
        "{raw}\n{err}"
    );
    for v in &lines {
        for k in [
            "source", "kind", "entity", "value", "ts", "prompt", "fallback", "priority",
        ] {
            assert!(v.get(k).is_some(), "{k} が無い: {v}");
        }
        assert_eq!(v["source"], "mail");
        assert!(v["fallback"].as_str().unwrap().chars().count() >= 2);
    }
    let fb: Vec<&str> = lines
        .iter()
        .map(|v| v["fallback"].as_str().unwrap())
        .collect();
    assert!(fb.contains(&"お母さんからメールが来たよ。"), "{fb:?}");
    assert!(fb.contains(&"メールが来たよ（重要）。"), "{fb:?}");
    // なりすましの「たろう」には通常の知らせを出さない（怪しい知らせだけ）
    assert!(!raw.contains("たろう"), "{raw}");
    for v in lines.iter().filter(|v| v["kind"] == "mail_suspicious") {
        assert_eq!(v["fallback"], "怪しいメールが来てるよ、開かないでね。");
        assert_eq!(v["value"], "怪しいメール");
    }
    assert_no_content(&raw);
    assert_no_content(&err);
    assert_no_content(&String::from_utf8_lossy(&o.stdout));
    assert!(err.contains("起動時: 2 通（既読として扱う）"), "{err}");
    assert!(err.contains("読めないので知らせない"), "{err}");
    let _ = std::fs::remove_dir_all(&d);
}
