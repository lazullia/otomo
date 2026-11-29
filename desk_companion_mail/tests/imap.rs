//! r43: IMAP の取り口の結合テスト。偽の curl（tests/fake_curl.sh、ネットワークに出ない）を使う。
//! 偽のサーバーのメールは r42 の見本（架空。件名・本文・URL・アドレスに canary）。
use desk_companion_mail::imap::{self, ImapSource, Status};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const HOST: &str = "canary-host.example.invalid";
const USER: &str = "canary-user";
const PASS: &str = r#"canary-pass"q\uo:te x"#;

fn samples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/mail-samples")
}

struct Fake {
    d: PathBuf,
}

impl Fake {
    fn new(name: &str) -> Self {
        let d = std::env::temp_dir().join(format!("mailimap-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("msgs")).unwrap();
        let c = d.join("curl");
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake_curl.sh"),
            &c,
        )
        .unwrap();
        std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(d.join("uidvalidity"), "100").unwrap();
        std::fs::write(d.join("pw"), format!("{PASS}\n")).unwrap();
        std::fs::set_permissions(d.join("pw"), std::fs::Permissions::from_mode(0o600)).unwrap();
        Self { d }
    }
    fn put(&self, uid: u64, sample: &str) {
        std::fs::copy(
            samples().join(sample),
            self.d.join(format!("msgs/{uid}.eml")),
        )
        .unwrap();
    }
    fn set(&self, f: &str, v: &str) {
        std::fs::write(self.d.join(f), v).unwrap();
    }
    fn read(&self, f: &str) -> String {
        std::fs::read_to_string(self.d.join(f)).unwrap_or_default()
    }
    fn json(&self, extra: &str) -> serde_json::Value {
        serde_json::from_str(&format!(
            r#"{{"type":"imap","url_host":"{HOST}","username":"{USER}","password_file":"{}","transport":"curl","curl_path":"{}","poll_interval_secs":30{extra}}}"#,
            self.d.join("pw").display(),
            self.d.join("curl").display()
        ))
        .unwrap()
    }
    fn source(&self, extra: &str) -> ImapSource {
        ImapSource::new(imap::parse_cfg(&self.json(extra)).unwrap()).unwrap()
    }
    /// 送ったコマンドが全部許可のリストにあること、argv に秘密・接続先が無いこと
    fn check_sent(&self) {
        let stdin = self.read("stdin.log");
        for l in stdin.lines() {
            if let Some(r) = l.strip_prefix("request = ") {
                let r = r.trim_matches('"');
                assert!(imap::allowed(r), "許可していないコマンド {r}");
            }
        }
        assert!(self.read("unexpected.log").is_empty());
        let argv = self.read("argv.log");
        assert!(!argv.is_empty());
        for l in argv.lines() {
            assert!(
                ["-q", "-K", "-", "--"].contains(&l),
                "argv に余計なもの: {l}"
            );
        }
        for bad in ["canary", "example", "pass", "INBOX", "imaps"] {
            assert!(!argv.contains(bad));
        }
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.d);
    }
}

/// 送った検索（`UID SEARCH UID …` の範囲）を順に
fn searches(f: &Fake) -> Vec<String> {
    f.read("stdin.log")
        .lines()
        .filter_map(|l| l.strip_prefix("request = \"UID SEARCH UID "))
        .map(|r| r.trim_end_matches('"').to_string())
        .collect()
}

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

fn names(f: &[desk_companion_mail::scan::Found]) -> Vec<String> {
    f.iter().map(|x| x.path.display().to_string()).collect()
}

#[test]
fn baseline_then_new_once_and_uid_advances() {
    let f = Fake::new("base");
    f.put(1, "05-ordinary.eml");
    f.put(2, "01-friend-alias.eml");
    let mut s = f.source("");
    let (got, c, st) = s.poll(0.0, false, true);
    assert_eq!((got.len(), c.files, st), (0, 2, Status::Baseline));
    assert_eq!(s.state, Some((100, 2)));
    // 時間前は呼ばない
    assert_eq!(s.poll(10.0, false, true).2, Status::Idle);
    // 新着なし（n:* は最大の 1 通を返すが、知らせない）
    let (got, _, st) = s.poll(31.0, false, true);
    assert_eq!((got.len(), st), (0, Status::Ok));
    f.put(3, "02-family-display-name.eml");
    let (got, c, st) = s.poll(62.0, false, true);
    assert_eq!(
        (names(&got), c.new, st),
        (vec!["imap-uid-3".to_string()], 1, Status::Ok)
    );
    assert!(String::from_utf8_lossy(&got[0].raw).contains("CANARY-BODY-02"));
    assert_eq!(s.state, Some((100, 3)));
    // もう一度見ても同じものは来ない
    assert!(s.poll(93.0, false, true).0.is_empty());
    f.put(4, "08-phishing-bank.eml");
    f.put(5, "15-broken.eml");
    let (got, _, _) = s.poll(124.0, false, true);
    assert_eq!(names(&got), vec!["imap-uid-4", "imap-uid-5"]);
    assert_eq!(s.state, Some((100, 5)));
    f.check_sent();
    // パスワードは標準入力の設定の中だけ（逃がした形）
    assert!(f
        .read("stdin.log")
        .contains(r#"user = "canary-user:canary-pass\"q\\uo:te x""#));
    assert!(f
        .read("stdin.log")
        .contains("url = \"imaps://canary-host.example.invalid:993/\""));
    assert!(!f.read("stdin.log").contains("SELECT") && !f.read("stdin.log").contains("insecure"));
}

/// r106: 起動時は EXAMINE の UIDNEXT だけで基準を取る（`UID SEARCH UID 1:*` を送らない）
#[test]
fn baseline_uses_uidnext_not_search_all() {
    let f = Fake::new("uidnext");
    for u in [3, 9, 40] {
        f.put(u, "05-ordinary.eml");
    }
    let mut s = f.source("");
    let (got, c, st) = s.poll(0.0, false, true);
    assert_eq!((got.len(), c.files, st), (0, 3, Status::Baseline));
    assert_eq!(s.state, Some((100, 40)));
    assert!(searches(&f).is_empty(), "{:?}", searches(&f));
    assert_eq!(f.read("stdin.log").matches("request = ").count(), 1);
    f.put(41, "01-friend-alias.eml");
    assert_eq!(names(&s.poll(31.0, false, true).0), vec!["imap-uid-41"]);
    assert_eq!(searches(&f), vec!["41:*"]);
    f.check_sent();
}

/// r106: UIDNEXT の無いサーバーでは全件の検索に切り替えず、失敗として間隔を伸ばす
#[test]
fn no_uidnext_does_not_fall_back_to_search_all() {
    let f = Fake::new("nouidnext");
    f.put(1, "05-ordinary.eml");
    f.set("no_uidnext", "1");
    let mut s = f.source("");
    assert_eq!(
        s.poll(0.0, false, true).2,
        Status::Failed("no_uidnext", 1001)
    );
    assert!(s.state.is_none() && s.next_at >= 60.0);
    assert!(s.dry().is_err());
    assert!(searches(&f).is_empty(), "{:?}", searches(&f));
}

/// r106: 状態ファイル（0600）に最後の UID を書き、起動し直すと続きから（止まっている間の新着も 1 回だけ）
#[test]
fn state_file_carries_over_restart() {
    let f = Fake::new("state");
    let sp = f.d.join("st/imap.state");
    let extra = format!(r#","state_file":"{}""#, sp.display());
    f.put(1, "05-ordinary.eml");
    f.put(2, "01-friend-alias.eml");
    let mut s = f.source(&extra);
    assert_eq!(s.state_load, imap::StateLoad::Missing);
    assert_eq!(s.poll(0.0, false, true).2, Status::Baseline);
    assert_eq!(mode(&sp), 0o600);
    let body = std::fs::read_to_string(&sp).unwrap();
    assert!(body.contains("uidvalidity=100 last=2"), "{body}");
    for bad in ["canary", "example", "INBOX", "pass"] {
        assert!(!body.contains(bad), "{body}");
    }
    f.put(3, "02-family-display-name.eml");
    assert_eq!(names(&s.poll(31.0, false, true).0), vec!["imap-uid-3"]);
    assert!(std::fs::read_to_string(&sp).unwrap().contains("last=3"));
    drop(s);
    // 止まっている間に 2 通
    f.put(4, "08-phishing-bank.eml");
    f.put(5, "03-important-label.eml");
    let mut s = f.source(&extra);
    assert_eq!(s.state_load, imap::StateLoad::Loaded(100, 3));
    let (got, _, st) = s.poll(0.0, false, true);
    assert_eq!(
        (names(&got), st),
        (vec!["imap-uid-4".into(), "imap-uid-5".into()], Status::Ok)
    );
    assert!(s.poll(31.0, false, true).0.is_empty());
    assert_eq!(s.save_errors, 0);
    assert!(
        !searches(&f).iter().any(|r| r == "1:*"),
        "{:?}",
        searches(&f)
    );
    // UIDVALIDITY が変わったら、新しい UIDNEXT の手前を既読にし直して書く
    f.set("uidvalidity", "300");
    assert_eq!(s.poll(62.0, false, true).2, Status::UidValidityChanged);
    assert!(std::fs::read_to_string(&sp)
        .unwrap()
        .contains("uidvalidity=300 last=5"));
    f.check_sent();
}

/// r106: 状態ファイルが壊れている・別の口座・読めない・無いときは UIDNEXT から（過去のメールを流さない）
#[test]
fn broken_or_missing_state_never_replays() {
    let f = Fake::new("broken");
    for u in 1..=6 {
        f.put(u, "01-friend-alias.eml");
    }
    let sp = f.d.join("imap.state");
    let extra = format!(r#","state_file":"{}""#, sp.display());
    let other = "desk-companion-mail-imap v1 key=0123456789abcdef uidvalidity=100 last=1\n";
    for (body, want) in [
        (Some("garbage\n"), imap::StateLoad::Broken),
        (Some(""), imap::StateLoad::Broken),
        (Some(other), imap::StateLoad::Broken),
        (None, imap::StateLoad::Missing),
    ] {
        let _ = std::fs::remove_file(&sp);
        if let Some(b) = body {
            std::fs::write(&sp, b).unwrap();
            std::fs::set_permissions(&sp, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let mut s = f.source(&extra);
        assert_eq!(s.state_load, want, "{body:?}");
        // notify_existing でなければ 1 通も渡さない
        let (got, _, st) = s.poll(0.0, false, true);
        assert_eq!((got.len(), st), (0, Status::Baseline), "{body:?}");
        assert_eq!(s.state, Some((100, 6)));
        assert_eq!(mode(&sp), 0o600);
        assert!(std::fs::read_to_string(&sp).unwrap().contains("last=6"));
    }
    // 状態ファイルのパスがフォルダ（読めない・書けない）: 落ちず、過去も流さず、書けなかった回数を数える
    let dir = f.d.join("adir");
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = f.source(&format!(r#","state_file":"{}""#, dir.display()));
    assert_eq!(s.state_load, imap::StateLoad::Broken);
    let (got, _, st) = s.poll(0.0, false, true);
    assert_eq!((got.len(), st), (0, Status::Baseline));
    assert_eq!(s.save_errors, 1);
    assert!(
        !searches(&f).iter().any(|r| r == "1:*"),
        "{:?}",
        searches(&f)
    );
}

/// r106: notify_existing（skip_existing: false）の起動時と `--dry-run` は、直近 max_per_poll 通だけを両端のある範囲で見る
#[test]
fn notify_existing_and_dry_use_bounded_recent_range() {
    let f = Fake::new("recent");
    for u in [2, 10, 11, 13, 20] {
        f.put(u, "01-friend-alias.eml");
    }
    let mut s = f.source(r#","max_per_poll":3"#);
    let got = s.dry().unwrap().0;
    // UID が飛び飛び: 幅 3（18:20）で足りないので 12（9:20）に広げる
    assert_eq!(
        names(&got),
        vec!["imap-uid-11", "imap-uid-13", "imap-uid-20"]
    );
    assert_eq!(searches(&f), vec!["18:20", "9:20"]);
    assert!(s.state.is_none(), "--dry-run は状態を変えない");
    let (got, c, st) = s.poll(0.0, false, false);
    assert_eq!((names(&got).len(), c.new, st), (3, 3, Status::Ok));
    assert_eq!(s.state, Some((100, 20)));
    assert_eq!(searches(&f), vec!["18:20", "9:20", "18:20", "9:20"]);
    // 広げても最大 64 倍まで（それより古いものは見ない）。1 通だけ遠くにあると見つからない
    let g = Fake::new("recent-far");
    g.put(1, "01-friend-alias.eml");
    g.put(1000, "05-ordinary.eml");
    let mut s = g.source(r#","max_per_poll":3"#);
    assert_eq!(names(&s.dry().unwrap().0), vec!["imap-uid-1000"]);
    assert_eq!(
        searches(&g),
        vec!["998:1000", "989:1000", "953:1000", "809:1000"]
    );
    // 空のメールボックス: 検索も取りもしない
    let e = Fake::new("recent-empty");
    let mut s = e.source("");
    assert!(s.dry().unwrap().0.is_empty());
    assert_eq!(s.poll(0.0, false, false).2, Status::Ok);
    assert_eq!(s.state, Some((100, 0)));
    assert!(searches(&e).is_empty());
    f.check_sent();
    e.check_sent();
}

#[test]
fn uidvalidity_change_resets() {
    let f = Fake::new("uidv");
    f.put(1, "05-ordinary.eml");
    let mut s = f.source("");
    s.poll(0.0, false, true);
    f.set("uidvalidity", "200");
    f.put(7, "01-friend-alias.eml");
    let (got, _, st) = s.poll(31.0, false, true);
    assert_eq!((got.len(), st), (0, Status::UidValidityChanged));
    assert_eq!(s.state, Some((200, 7)));
    f.put(8, "02-family-display-name.eml");
    assert_eq!(names(&s.poll(62.0, false, true).0), vec!["imap-uid-8"]);
}

#[test]
fn max_per_poll_and_size_limit() {
    let f = Fake::new("limit");
    let mut s = f.source(r#","max_per_poll":2,"fetch_max_bytes":1024"#);
    s.poll(0.0, false, true);
    for (u, n) in [
        (1, "01-friend-alias.eml"),
        (2, "06-newsletter-tracking.eml"),
        (3, "08-phishing-bank.eml"),
    ] {
        f.put(u, n);
    }
    let (got, c, _) = s.poll(31.0, false, true);
    assert_eq!(names(&got), vec!["imap-uid-1", "imap-uid-2"]);
    assert!(got.iter().all(|g| g.raw.len() <= 1024));
    assert!(c.too_big >= 1, "{c:?}");
    // 上限で切れても、ヘッダは読めて判定は落ちない
    let m = desk_companion_mail::mime::parse(&got[1].raw).unwrap();
    assert!(m.header("from").is_some());
    assert_eq!(names(&s.poll(62.0, false, true).0), vec!["imap-uid-3"]);
    assert!(f.read("stdin.log").contains("BODY.PEEK[]<0.1024>"));
}

#[test]
fn failures_backoff_and_auth_stop() {
    let f = Fake::new("fail");
    f.put(1, "05-ordinary.eml");
    let mut s = f.source(r#","auth_fail_limit":3"#);
    f.set("exit", "28");
    assert_eq!(s.poll(0.0, false, true).2, Status::Failed("timeout", 28));
    assert!(s.next_at >= 60.0, "{}", s.next_at);
    f.set("exit", "7");
    assert_eq!(
        s.poll(s.next_at, false, true).2,
        Status::Failed("network", 7)
    );
    let t = s.next_at;
    f.set("exit", "0");
    assert_eq!(s.poll(t, false, true).2, Status::Baseline);
    assert_eq!(s.errs, 0);
    // 認証の失敗: 3 回で止まる。間隔は伸び、15 分を超えない
    f.set("exit", "67");
    let mut t = s.next_at;
    let mut sts = vec![];
    for _ in 0..4 {
        let st = s.poll(t, false, true).2;
        assert!(s.next_at - t <= 900.0);
        t = s.next_at;
        sts.push(st);
    }
    assert_eq!(
        sts,
        vec![
            Status::Failed("auth_failed", 67),
            Status::Failed("auth_failed", 67),
            Status::StoppedAuth,
            Status::Stopped
        ]
    );
    // 止まったら curl も呼ばない
    let calls = f.read("argv.log").matches("--").count();
    assert_eq!(s.poll(t + 10000.0, true, true).2, Status::Stopped);
    assert_eq!(f.read("argv.log").matches("--").count(), calls);
}

#[test]
fn garbage_responses_do_not_crash() {
    let f = Fake::new("garbage");
    let mut s = f.source("");
    for g in [
        "".to_string(),
        "* OK [UIDVALIDITY abc]\r\n* SEARCH x y\r\n".into(),
        "* OK [UIDVALIDITY 5]\r\n* SEARCH 99999999999999999999999 7\r\n".into(),
        "\u{0}\u{1}\u{ff}".into(),
    ] {
        f.set("garbage", &g);
        let _ = s.poll(1e9, true, true);
    }
    // FETCH の長さがおかしい
    f.set(
        "garbage",
        "* OK [UIDVALIDITY 5]\r\n* SEARCH 8 9\r\n* 1 FETCH (UID 8 BODY[]<0> {99999}\r\nshort",
    );
    let mut s = f.source("");
    s.state = Some((5, 7));
    let (got, c, _) = s.poll(0.0, true, true);
    assert!(got.is_empty() && c.unreadable == 2, "{c:?}");
}

#[test]
fn password_file_rules() {
    let f = Fake::new("pw");
    std::fs::set_permissions(f.d.join("pw"), std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(ImapSource::new(imap::parse_cfg(&f.json("")).unwrap()).is_err());
    std::fs::set_permissions(f.d.join("pw"), std::fs::Permissions::from_mode(0o600)).unwrap();
    for (body, ok) in [
        ("\n", false),
        ("", false),
        ("a\nb\n", false),
        ("a\u{7}b", false),
        ("ok\r\n", true),
    ] {
        std::fs::write(f.d.join("pw"), body).unwrap();
        assert_eq!(
            imap::read_password(f.d.join("pw").to_str().unwrap()).is_ok(),
            ok,
            "{body:?}"
        );
    }
    assert!(imap::read_password(f.d.join("nope").to_str().unwrap()).is_err());
}

// ---- バイナリ（mail-bridge）で ----

fn bridge(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_mail-bridge"))
        .args(args)
        .output()
        .unwrap()
}

fn assert_clean(s: &str) {
    let l = s.to_lowercase();
    for bad in [
        "canary",
        "@",
        "://",
        "example.",
        ".invalid",
        "inbox",
        "pass",
        "見積もり",
        "至急",
    ] {
        assert!(!l.contains(bad), "{bad:?} が出た:\n{s}");
    }
}

fn write_cfg(f: &Fake, extra_top: &str, extra_src: &str) -> PathBuf {
    let src = serde_json::to_string(&f.json(extra_src)).unwrap();
    let all = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/mail/all-rules.json"),
    )
    .unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&all).unwrap();
    v["source"] = serde_json::from_str(&src).unwrap();
    v["enabled"] = true.into();
    v["socket"] = f.d.join("ext.sock").display().to_string().into();
    if !extra_top.is_empty() {
        let e: serde_json::Value = serde_json::from_str(extra_top).unwrap();
        for (k, x) in e.as_object().unwrap() {
            v[k] = x.clone();
        }
    }
    let p = f.d.join("c.json");
    std::fs::write(&p, v.to_string()).unwrap();
    p
}

#[test]
fn bin_check_config_imap() {
    let f = Fake::new("chk");
    let p = write_cfg(&f, "", "");
    let o = bridge(&["--check-config", p.to_str().unwrap()]);
    let s = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(o.status.success(), "{s}");
    assert!(s.contains("host: set") && s.contains("権限 OK"), "{s}");
    assert_clean(&s);
    assert!(
        f.read("argv.log").is_empty(),
        "--check-config で curl を呼んだ"
    );
    // 権限が緩い・空のパスワード・imap:// ・範囲外は拒否（値は出さない）
    std::fs::set_permissions(f.d.join("pw"), std::fs::Permissions::from_mode(0o640)).unwrap();
    let o = bridge(&["--check-config", p.to_str().unwrap()]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stdout).contains("権限が緩い"));
    std::fs::set_permissions(f.d.join("pw"), std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::write(f.d.join("pw"), "\n").unwrap();
    assert!(!bridge(&["--check-config", p.to_str().unwrap()])
        .status
        .success());
    for (extra, want) in [
        (r#","poll_interval_secs":5"#, "30"),
        (r#","tls_verify":false"#, "拒否"),
        (r#","fetch_max_bytes":1"#, "fetch_max_bytes"),
    ] {
        let p = write_cfg(&f, "", extra);
        let o = bridge(&["--check-config", p.to_str().unwrap()]);
        let e = String::from_utf8_lossy(&o.stderr).to_string();
        assert!(!o.status.success() && e.contains(want), "{e}");
        assert_clean(&e);
    }
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    v["source"]["url_host"] = "imap://canary-host.example.invalid".into();
    std::fs::write(&p, v.to_string()).unwrap();
    let o = bridge(&["--check-config", p.to_str().unwrap()]);
    let e = String::from_utf8_lossy(&o.stderr).to_string();
    assert!(!o.status.success() && e.contains("スキーム"), "{e}");
    assert_clean(&e);
}

#[test]
fn bin_dry_run_and_once_with_socket() {
    use std::io::{BufRead, BufReader};
    let f = Fake::new("bin");
    for (u, n) in [
        (1, "05-ordinary.eml"),
        (2, "01-friend-alias.eml"),
        (3, "08-phishing-bank.eml"),
        (4, "09-spoofed-friend.eml"),
    ] {
        f.put(u, n);
    }
    let p = write_cfg(&f, "", "");
    let o = bridge(&["--config", p.to_str().unwrap(), "--dry-run"]);
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(o.status.success(), "{out}");
    assert!(
        out.contains("imap-uid-2\t") && out.contains("計 4 通: notify 1、suspicious 2、none 1"),
        "{out}"
    );
    assert_clean(&out);
    assert_clean(&String::from_utf8_lossy(&o.stderr));
    // r106: --dry-run は全件を検索しない
    assert_eq!(searches(&f), vec!["1:4"]);
    // --once（起動時は既読）: 何も送らない
    let l = std::os::unix::net::UnixListener::bind(f.d.join("ext.sock")).unwrap();
    l.set_nonblocking(true).unwrap();
    let o = bridge(&["--config", p.to_str().unwrap(), "--once"]);
    let err = String::from_utf8_lossy(&o.stderr).to_string();
    assert!(
        o.status.success() && err.contains("起動時: 4 通（既読として扱う）"),
        "{err}"
    );
    assert!(l.accept().is_err());
    // notify_existing: true の --once は今ある分を判定して送る（友だちは 1 回、なりすましは怪しい知らせだけ）
    let p = write_cfg(&f, r#"{"notify_existing":true}"#, "");
    let o = bridge(&["--config", p.to_str().unwrap(), "--once"]);
    let err = String::from_utf8_lossy(&o.stderr).to_string();
    assert!(o.status.success(), "{err}");
    let mut raw = String::new();
    while let Ok((s, _)) = l.accept() {
        let _ = s.set_nonblocking(false);
        let _ = s.set_read_timeout(Some(std::time::Duration::from_millis(500)));
        for ln in BufReader::new(s).lines().map_while(Result::ok) {
            raw.push_str(&ln);
            raw.push('\n');
        }
    }
    assert_eq!(raw.matches("\"mail_new\"").count(), 1, "{raw}\n{err}");
    assert_eq!(raw.matches("\"mail_suspicious\"").count(), 2, "{raw}");
    assert_eq!(
        raw.lines().filter(|l| l.contains("たろう")).count(),
        1,
        "{raw}"
    );
    assert_clean(&raw);
    assert_clean(&err);
    // 認証の失敗: 理由コードだけ。落ちない
    f.set("exit", "67");
    let o = bridge(&["--config", p.to_str().unwrap(), "--once"]);
    let err = String::from_utf8_lossy(&o.stderr).to_string();
    assert!(
        o.status.success() && err.contains("auth_failed") && err.contains("67"),
        "{err}"
    );
    assert_clean(&err);
    f.check_sent();
}

/// r106: `--state-file` で、起動し直した --once が止まっている間の新着を 1 回だけ渡す（ファイルは 0600）
#[test]
fn bin_state_file_once_resumes() {
    use std::io::{BufRead, BufReader};
    let f = Fake::new("binstate");
    f.put(1, "05-ordinary.eml");
    f.put(2, "01-friend-alias.eml");
    let p = write_cfg(&f, "", "");
    let sp = f.d.join("mail-imap.state");
    let run = || {
        let o = bridge(&[
            "--config",
            p.to_str().unwrap(),
            "--once",
            "--state-file",
            sp.to_str().unwrap(),
        ]);
        let err = String::from_utf8_lossy(&o.stderr).to_string();
        assert!(o.status.success(), "{err}");
        assert_clean(&err);
        err
    };
    let l = std::os::unix::net::UnixListener::bind(f.d.join("ext.sock")).unwrap();
    l.set_nonblocking(true).unwrap();
    let err = run();
    assert!(
        err.contains("状態ファイルがまだ無い") && err.contains("起動時: 2 通"),
        "{err}"
    );
    assert!(l.accept().is_err());
    assert_eq!(mode(&sp), 0o600);
    f.put(3, "02-family-display-name.eml");
    let err = run();
    assert!(err.contains("状態ファイルから続きを見る"), "{err}");
    let mut raw = String::new();
    while let Ok((s, _)) = l.accept() {
        let _ = s.set_nonblocking(false);
        let _ = s.set_read_timeout(Some(std::time::Duration::from_millis(500)));
        for ln in BufReader::new(s).lines().map_while(Result::ok) {
            raw.push_str(&ln);
            raw.push('\n');
        }
    }
    assert_eq!(raw.matches("\"mail_new\"").count(), 1, "{raw}\n{err}");
    // 3 回目: 新着なし
    run();
    assert!(l.accept().is_err());
    assert!(
        !searches(&f).iter().any(|r| r == "1:*"),
        "{:?}",
        searches(&f)
    );
    // 壊れた状態ファイル: 過去を流さない
    std::fs::write(&sp, "x").unwrap();
    f.put(4, "02-family-display-name.eml");
    let err = run();
    assert!(
        err.contains("壊れている") && err.contains("起動時: 4 通"),
        "{err}"
    );
    assert!(l.accept().is_err());
    f.check_sent();
}
