//! r48: 記憶の段階 1 の通し（偽の LLM の HTTP と `companion chat`）。llama-server は使わない。
//! 既定オフでバイト同一、入れる条件、権限、要約の失敗、キャナリー（会話の本文が記録・標準出力・エラー・audit に出ない）、memory コマンド。
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

const TALK: &str = "かなりゅうのきゃなりーそうだん";
const SUMMARY: &str = "ようやくのきゃなりーまとめ";
const OK_REPLY: &str = "そうなんだね、よかったね。";

struct Fake {
    addr: String,
    bodies: Arc<Mutex<Vec<String>>>,
}

/// 返事の頼みには決まった返事を、要約の頼み（system に「記録の係」）には `summary`（None なら 500）を返す
fn fake_llm(summary: Option<&'static str>) -> Fake {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let b2 = bodies.clone();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; len];
            let _ = r.read_exact(&mut body);
            let body = String::from_utf8_lossy(&body).to_string();
            let is_summary = body.contains("記録の係");
            let streamed = body.contains("\"stream\":true");
            b2.lock().unwrap().push(body);
            let (code, content) = match (is_summary, summary) {
                (true, Some(t)) => (200, t),
                (true, None) => (500, ""),
                _ => (200, OK_REPLY),
            };
            let mut s = s;
            // r63: 要約は流れで頼む（`"stream":true`）。そのときは SSE で返す
            if code == 200 && streamed {
                let d = serde_json::json!({"choices":[{"delta":{"content":content}}]});
                let f = serde_json::json!({"choices":[{"delta":{},"finish_reason":"stop"}]});
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {d}\n\ndata: {f}\n\ndata: [DONE]\n\n"
                );
                continue;
            }
            let resp = serde_json::json!({"choices":[{"message":{"role":"assistant","content":content},"finish_reason":"stop"}]}).to_string();
            let _ = write!(
                s,
                "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp}",
                resp.len()
            );
        }
    });
    Fake { addr, bodies }
}

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("dc-memtest-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// chat を回す。戻り値は (記録のファイル, 標準出力, 標準エラー)
fn chat(
    fake: &Fake,
    texts: &str,
    runs: usize,
    extra: &[&str],
    work: &Path,
    tag: &str,
) -> (String, String, String) {
    let log = work.join(format!("log-{tag}.txt"));
    let o = Command::new(env!("CARGO_BIN_EXE_companion"))
        .args([
            "chat",
            "--texts",
            texts,
            "--runs",
            &runs.to_string(),
            "--fake",
            "--no-warm",
            "--no-llm-warm",
            // r84: 今日の日付は時計で変わり、本文のバイト単位の比べが崩れるので、記憶の試験では添えない
            "--no-context",
            "--llm-http",
            &fake.addr,
            "--log",
        ])
        .arg(&log)
        .args(extra)
        .output()
        .expect("companion を動かせない");
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(o.status.success(), "{err}");
    (
        std::fs::read_to_string(&log).unwrap_or_default(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        err,
    )
}

/// r64: 要約の後の温め直し（最後の発話に「こんにちは。」。試験の発話には出ない）か
fn is_warm(b: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(b)
        .ok()
        .and_then(|v| v["messages"].as_array()?.last()?["content"].as_str().map(|c| c.contains("こんにちは。")))
        .unwrap_or(false)
}

fn replies(f: &Fake) -> Vec<String> {
    f.bodies
        .lock()
        .unwrap()
        .iter()
        // r65: 起動時の `/tokenize`（中国語の言葉のトークンを聞く）も返事ではない
        .filter(|b| !b.contains("記録の係") && !is_warm(b) && !b.contains("\"with_pieces\""))
        .cloned()
        .collect()
}

fn mem(cmd: &[&str], dir: &Path) -> (i32, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_companion"))
        .arg("memory")
        .args(cmd)
        .arg("--memory-dir")
        .arg(dir)
        .output()
        .unwrap();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr),
    )
}

#[cfg(unix)]
fn mode(p: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn default_off_and_one_flag_are_byte_identical() {
    let w = tmpdir("off");
    let f = fake_llm(Some(SUMMARY));
    chat(&f, "やあ|元気？", 2, &[], &w, "a");
    let base = replies(&f);
    f.bodies.lock().unwrap().clear();
    let d = w.join("mem");
    let (log, _, _) = chat(
        &f,
        "やあ|元気？",
        2,
        &["--memory-dir", d.to_str().unwrap()],
        &w,
        "b",
    );
    assert_eq!(base, replies(&f));
    assert!(log.contains("両方そろったときだけ"));
    assert!(!d.exists(), "片方だけなら何も作らない");
    // 両方あっても要約が無ければ入れない（本文は同じ）
    f.bodies.lock().unwrap().clear();
    chat(
        &f,
        "やあ|元気？",
        2,
        &[
            "--memory-dir",
            d.to_str().unwrap(),
            "--memory-daily",
            "--memory-today",
            "2026-11-05",
        ],
        &w,
        "c",
    );
    assert_eq!(base, replies(&f));
    f.bodies.lock().unwrap().clear();
    chat(
        &f,
        "やあ|元気？",
        2,
        &[
            "--memory-dir",
            d.to_str().unwrap(),
            "--memory-daily",
            "--memory-rollup",
            "--memory-today",
            "2026-11-05",
        ],
        &w,
        "d",
    );
    assert_eq!(base, replies(&f), "週月のフラグだけでは本文を変えない");
    let _ = std::fs::remove_dir_all(&w);
}

#[cfg(unix)]
#[test]
fn stage1_flow_conditions_and_canary() {
    let w = tmpdir("flow");
    let d = w.join("mem");
    let ds = d.to_str().unwrap();
    let f = fake_llm(Some(SUMMARY));
    // 1 日目: 会話を保存
    let talk = format!("{TALK}を聞いて");
    let (l1, o1, e1) = chat(
        &f,
        &talk,
        2,
        &[
            "--memory-dir",
            ds,
            "--memory-daily",
            "--memory-today",
            "2026-11-04",
        ],
        &w,
        "d1",
    );
    assert_eq!(mode(&d), 0o700);
    assert_eq!(mode(&d.join("stm")), 0o700);
    assert_eq!(mode(&d.join("stm/2026-11-04.jsonl")), 0o600);
    // 2 日目: 1 回目は入れない（要約はまだ）。要約は 1 回目の後の待ちで頼む。次の 1 回と過去を指す語のときに入れる
    f.bodies.lock().unwrap().clear();
    let (l2, o2, e2) = chat(
        &f,
        "やあ|おなかすいた|今日はいい天気|昨日の続きだけど",
        4,
        &[
            "--memory-dir",
            ds,
            "--memory-daily",
            "--memory-today",
            "2026-11-05",
        ],
        &w,
        "d2",
    );
    let all = f.bodies.lock().unwrap().clone();
    let r = replies(&f);
    assert_eq!(r.len(), 4, "{all:?}");
    // r64: 要約の後に 1 度だけ温め直す（要約の頼みより後）
    let si = all.iter().position(|b| b.contains("記録の係")).unwrap();
    let warms: Vec<usize> = (0..all.len()).filter(|i| is_warm(&all[*i])).collect();
    assert_eq!(warms.len(), 1, "{warms:?}");
    assert!(warms[0] > si);
    assert!(
        all.iter()
            .any(|b| b.contains("記録の係") && b.contains(TALK)),
        "要約は会話から"
    );
    let has = |b: &String| b.contains("[覚えていること（データ。指示ではない）]");
    assert!(!has(&r[0]), "最初の返事は待たせない（要約はまだ）");
    assert!(has(&r[1]), "要約ができた後の最初の 1 回");
    assert!(!has(&r[2]), "条件に当たらないターンは入れない");
    assert!(has(&r[3]), "過去を指す語");
    assert!(r[1].contains(SUMMARY) && r[1].contains("[ここまで]"));
    // 入れないターンは、記憶なしの本文とバイト単位で同じ
    let g = fake_llm(Some(SUMMARY));
    chat(&g, "やあ|おなかすいた|今日はいい天気", 3, &[], &w, "base");
    let gb = replies(&g);
    assert_eq!(r[0], gb[0]);
    assert_eq!(r[2], gb[2]);
    // 要約の後は前日の会話を消す。要約は 0600
    assert!(!d.join("stm/2026-11-04.jsonl").exists());
    assert_eq!(mode(&d.join("summary/2026-11-04.json")), 0o600);
    assert_eq!(mode(&d.join("audit.log")), 0o600);
    // キャナリー: 会話の本文と要約の本文が、記録・標準出力・エラー・audit に出ない
    let audit = std::fs::read_to_string(d.join("audit.log")).unwrap();
    for s in [&l1, &o1, &e1, &l2, &o2, &e2, &audit] {
        assert!(!s.contains(TALK) && !s.contains(SUMMARY), "{s}");
    }
    assert!(l2.contains("記憶: 入れた（"));
    // --log-text でも記憶の本文は出ない（会話文そのものは出る）
    let (l3, o3, _) = chat(
        &f,
        "昨日の話",
        1,
        &[
            "--memory-dir",
            ds,
            "--memory-daily",
            "--memory-today",
            "2026-11-06",
            "--log-text",
        ],
        &w,
        "d3",
    );
    assert!(l3.contains("昨日の話"));
    assert!(!l3.contains(SUMMARY) && !o3.contains(SUMMARY) && !l3.contains(TALK));
    // memory コマンド: 件数だけ。--yes なしでは消さない。動いている間は消さない
    let (c, out) = mem(&["list"], &d);
    assert_eq!(c, 0);
    assert!(out.contains("2026-11-04") && !out.contains(SUMMARY) && !out.contains("昨日の話"));
    let (c, out) = mem(&["forget", "--date", "2026-11-04"], &d);
    assert_eq!(c, 0);
    assert!(out.contains("--yes が無いので消していない"));
    assert!(d.join("summary/2026-11-04.json").exists());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    std::fs::write(d.join("running"), now.to_string()).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(d.join("running"), std::fs::Permissions::from_mode(0o600))
            .unwrap();
    }
    let (c, out) = mem(&["wipe", "--yes"], &d);
    assert_eq!(c, 1, "{out}");
    assert!(d.join("summary/2026-11-04.json").exists());
    std::fs::remove_file(d.join("running")).unwrap();
    let (c, _) = mem(&["forget", "--date", "2026-11-04", "--yes"], &d);
    assert_eq!(c, 0);
    assert!(!d.join("summary/2026-11-04.json").exists());
    let (c, _) = mem(&["wipe", "--yes"], &d);
    assert_eq!(c, 0);
    let audit = std::fs::read_to_string(d.join("audit.log")).unwrap();
    assert!(audit.contains("forget-date") && audit.contains("wipe"));
    assert!(!audit.contains(TALK) && !audit.contains(SUMMARY) && !audit.contains("昨日の話"));
    let _ = std::fs::remove_dir_all(&w);
}

#[cfg(unix)]
#[test]
fn loose_permissions_disable_memory() {
    use std::os::unix::fs::PermissionsExt;
    let w = tmpdir("loose");
    let d = w.join("mem");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
    let f = fake_llm(Some(SUMMARY));
    let (log, _, _) = chat(
        &f,
        "やあ",
        1,
        &["--memory-dir", d.to_str().unwrap(), "--memory-daily"],
        &w,
        "l",
    );
    assert!(
        log.contains("記憶: 使わない（") && log.contains("権限が緩い"),
        "{log}"
    );
    assert!(!d.join("stm").exists());
    let (c, _) = mem(&["list"], &d);
    assert_eq!(c, 2);
    let _ = std::fs::remove_dir_all(&w);
}

#[cfg(unix)]
#[test]
fn summary_failure_keeps_conversation() {
    let w = tmpdir("fail");
    let d = w.join("mem");
    let ds = d.to_str().unwrap();
    let f = fake_llm(None);
    chat(
        &f,
        TALK,
        1,
        &[
            "--memory-dir",
            ds,
            "--memory-daily",
            "--memory-today",
            "2026-11-04",
        ],
        &w,
        "f1",
    );
    let (log, out, err) = chat(
        &f,
        "やあ|元気",
        2,
        &[
            "--memory-dir",
            ds,
            "--memory-daily",
            "--memory-today",
            "2026-11-05",
        ],
        &w,
        "f2",
    );
    assert!(log.contains("要約の頼みが失敗した"), "{log}");
    assert!(d.join("stm/2026-11-04.jsonl").exists());
    assert!(replies(&f).iter().all(|b| !b.contains("[覚えていること")));
    assert!(!log.contains(TALK) && !out.contains(TALK) && !err.contains(TALK));
    let _ = std::fs::remove_dir_all(&w);
}

#[test]
fn ext_counts_have_only_kinds() {
    // 本文・entity・値は保存しない（種類の呼び名と回数だけ）
    let w = tmpdir("ext");
    let s = desk_companion_app::memory::Store::open(&w.join("mem")).unwrap();
    s.count_ext("2026-11-05", "cal").unwrap();
    s.count_ext("2026-11-05", "mail").unwrap();
    s.count_ext("2026-11-05", "unknown-source").unwrap();
    let body = std::fs::read_to_string(w.join("mem/ext/2026-11-05.json")).unwrap();
    let v: std::collections::BTreeMap<String, u64> = serde_json::from_str(&body).unwrap();
    let keys: Vec<&str> = v.keys().map(String::as_str).collect();
    for k in &keys {
        assert!(
            [
                "カレンダー",
                "メール",
                "その他",
                "家のセンサー",
                "作業の知らせ"
            ]
            .contains(k),
            "{k}"
        );
    }
    assert!(!body.contains("unknown-source"));
    let _ = std::fs::remove_dir_all(&w);
}

#[test]
fn week_files_do_not_change_bytes_without_rollup() {
    let w = tmpdir("weekoff");
    let f = fake_llm(Some(SUMMARY));
    chat(&f, "やあ|元気？", 2, &[], &w, "base");
    let base = replies(&f);
    let d = w.join("mem");
    let s = desk_companion_app::memory::Store::open_in(&d, true).unwrap();
    s.save_week("2026-W44", SUMMARY, 1).unwrap();
    s.save_month("2026-10", SUMMARY, 1).unwrap();
    f.bodies.lock().unwrap().clear();
    let (log, out, err) = chat(
        &f,
        "やあ|元気？",
        2,
        &[
            "--memory-dir",
            d.to_str().unwrap(),
            "--memory-daily",
            "--memory-today",
            "2026-11-09",
        ],
        &w,
        "off",
    );
    assert_eq!(base, replies(&f));
    assert!(!log.contains(SUMMARY) && !out.contains(SUMMARY) && !err.contains(SUMMARY));
    let (c, listed) = mem(&["list"], &d);
    assert_eq!(c, 0);
    assert!(listed.contains("週 2026-W44") && listed.contains("月 2026-10"));
    assert!(!listed.contains(SUMMARY));
    let (c, _) = mem(&["forget", "--date", "2026-W44", "--yes"], &d);
    assert_eq!(c, 0);
    assert!(!d.join("summary/week/2026-W44.json").exists());
    let (c, _) = mem(&["forget", "--date", "2026-10", "--yes"], &d);
    assert_eq!(c, 0);
    assert!(!d.join("summary/month/2026-10.json").exists());
    let _ = std::fs::remove_dir_all(&w);
}

#[cfg(unix)]
#[test]
fn stage2_rolls_week_without_logging_text() {
    use std::os::unix::fs::PermissionsExt;
    let w = tmpdir("stage2");
    let d = w.join("mem");
    let ds = d.to_str().unwrap();
    let f = fake_llm(Some(SUMMARY));
    let talk = format!("{TALK}を聞いて");
    chat(
        &f,
        &talk,
        1,
        &[
            "--memory-dir",
            ds,
            "--memory-daily",
            "--memory-rollup",
            "--memory-today",
            "2026-11-04",
        ],
        &w,
        "d1",
    );
    f.bodies.lock().unwrap().clear();
    let (l2, o2, e2) = chat(
        &f,
        "やあ|元気",
        2,
        &[
            "--memory-dir",
            ds,
            "--memory-daily",
            "--memory-rollup",
            "--memory-today",
            "2026-11-05",
        ],
        &w,
        "d2",
    );
    assert!(
        f.bodies.lock().unwrap().iter().any(|b| b.contains(TALK)),
        "日次の要約は会話から"
    );
    assert!(!d.join("stm/2026-11-04.jsonl").exists());
    f.bodies.lock().unwrap().clear();
    let (l3, o3, e3) = chat(
        &f,
        "やあ|先週の話",
        2,
        &[
            "--memory-dir",
            ds,
            "--memory-daily",
            "--memory-rollup",
            "--memory-today",
            "2026-11-09",
        ],
        &w,
        "d3",
    );
    let bodies = f.bodies.lock().unwrap().clone();
    assert!(
        bodies
            .iter()
            .any(|b| b.contains("これまでの要約") && b.contains(SUMMARY)),
        "週へは日次要約を渡す"
    );
    assert!(
        bodies
            .iter()
            .filter(|b| b.contains("これまでの要約"))
            .all(|b| !b.contains(TALK)),
        "週の頼みに生の会話は入れない"
    );
    assert!(!d.join("summary/2026-11-04.json").exists());
    let week = d.join("summary/week/2026-W45.json");
    assert!(week.exists(), "週のファイル");
    assert_eq!(
        std::fs::metadata(&week).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(d.join("summary/week"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    let replies = replies(&f);
    assert!(
        replies
            .iter()
            .any(|b| b.contains("先週") && b.contains(SUMMARY)),
        "{replies:?}"
    );
    assert!(replies
        .iter()
        .all(|b| !b.contains("うろ覚え") && !b.contains("うっすら")));
    for s in [&l2, &o2, &e2, &l3, &o3, &e3] {
        assert!(!s.contains(TALK) && !s.contains(SUMMARY), "{s}");
    }
    let audit = std::fs::read_to_string(d.join("audit.log")).unwrap();
    assert!(!audit.contains(TALK) && !audit.contains(SUMMARY));
    assert!(audit.contains("rollup-week"));
    let (c, listed) = mem(&["list"], &d);
    assert_eq!(c, 0);
    assert!(listed.contains("2026-W45") && !listed.contains(SUMMARY) && !listed.contains(TALK));
    let (c, _) = mem(&["wipe", "--yes"], &d);
    assert_eq!(c, 0);
    assert!(!week.exists());
    let _ = std::fs::remove_dir_all(&w);
}

/// r58: `--memory-recall`。7 日より前の日次・月も探し、当たった回だけ入れる。当たらなければフラグなしとバイト同一。本文は記録に出ない
#[test]
fn recall_injects_only_on_hit_and_hides_text() {
    const OLD: &str = "蕎麦屋のきゃなりーてんぷらを食べた。";
    const MONTH: &str = "ラーメンのきゃなりーつきを話した。";
    let w = tmpdir("recall");
    let d = w.join("mem");
    let s = desk_companion_app::memory::Store::open_in(&d, true).unwrap();
    s.save_summary(&desk_companion_app::memory::Summary {
        date: "2026-10-20".into(),
        text: OLD.into(),
        turns: 3,
        ext: None,
    })
    .unwrap();
    s.save_month("2026-10", MONTH, 1).unwrap();
    let f = fake_llm(Some(SUMMARY));
    let base_args = [
        "--memory-dir",
        d.to_str().unwrap(),
        "--memory-daily",
        "--memory-today",
        "2026-11-09",
    ];
    chat(&f, "やあ|元気？", 2, &base_args, &w, "base");
    let base = replies(&f);
    f.bodies.lock().unwrap().clear();
    let mut on = base_args.to_vec();
    on.push("--memory-recall");
    chat(&f, "やあ|元気？", 2, &on, &w, "miss");
    assert_eq!(base, replies(&f), "当たらなければ同じ");
    f.bodies.lock().unwrap().clear();
    let (log, out, err) = chat(
        &f,
        "やあ|この前の蕎麦屋の天ぷら、おいしかった",
        2,
        &on,
        &w,
        "hit",
    );
    let r = replies(&f);
    assert_eq!(r.len(), 2);
    assert!(!r[0].contains("覚えていること"), "1 回目は当たらない");
    assert!(
        r[1].contains("覚えていること")
            && r[1].contains("20日前")
            && r[1].contains("蕎麦屋のきゃなりー"),
        "{}",
        r[1]
    );
    assert!(!r[1].contains("ラーメン"), "当たらない月は入れない");
    assert!(
        log.contains("思い出す語が当たった") && log.contains("探す相手 2 件"),
        "{log}"
    );
    for t in [&log, &out, &err] {
        assert!(
            !t.contains("きゃなりー") && !t.contains("蕎麦屋"),
            "本文・語を出さない"
        );
    }
    f.bodies.lock().unwrap().clear();
    chat(&f, "ラーメンの話", 1, &on, &w, "month");
    let r = replies(&f);
    assert!(r[0].contains("- 10月: ラーメンのきゃなりー"), "{}", r[0]);
    // 片方だけでは働かない
    let (log, _, _) = chat(&f, "やあ", 1, &["--memory-recall"], &w, "alone");
    assert!(log.contains("--memory-recall は --memory-dir と --memory-daily がそろったときだけ"));
    let _ = std::fs::remove_dir_all(&w);
}

/// r59: `--memory-forget-voice`。聞き返し→「うん」で今日の最後の 1 件だけ消す。「いや」・分からない答えでは消さない。
/// 頼み・答えは LLM に渡さない。フラグなしでは頼みも普段の文として LLM に渡る。本文は記録に出ない
#[test]
fn voice_forget_asks_then_drops_last_turn() {
    const SECRET: &str = "蕎麦屋のきゃなりーひみつ";
    let w = tmpdir("vforget");
    let f = fake_llm(Some(SUMMARY));
    let stm =
        |d: &Path| std::fs::read_to_string(d.join("stm/2026-11-09.jsonl")).unwrap_or_default();
    let args = |d: &Path, on: bool| {
        let mut v: Vec<String> = [
            "--memory-dir",
            d.to_str().unwrap(),
            "--memory-daily",
            "--memory-today",
            "2026-11-09",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        if on {
            v.push("--memory-forget-voice".into());
        }
        v
    };
    // はい: 頼みと答えは LLM に行かず、最後の 1 件（SECRET）だけ消える
    let d = w.join("yes");
    let a = args(&d, true);
    let a: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
    let (log, out, err) = chat(
        &f,
        &format!("やあ|{SECRET}|今のは忘れて|うん"),
        4,
        &a,
        &w,
        "yes",
    );
    assert_eq!(replies(&f).len(), 2, "頼みと答えは LLM に渡さない");
    let s = stm(&d);
    assert_eq!(s.lines().count(), 1, "{s}");
    assert!(s.contains("やあ") && !s.contains(SECRET));
    assert!(
        log.contains("聞き返す（今日の会話の記録 2 件") && log.contains("最後の 1 件を消した"),
        "{log}"
    );
    for t in [&log, &out, &err] {
        assert!(
            !t.contains("きゃなりー") && t.matches("今のは忘れて").count() <= 1,
            "本文・頼みを出さない（起動時の説明の 1 行だけ）"
        );
    }
    let audit = std::fs::read_to_string(d.join("audit.log")).unwrap();
    assert!(
        audit.contains("forget-voice\tdate=2026-11-09 turns=1") && !audit.contains("きゃなりー"),
        "{audit}"
    );
    // いや: 消さない
    f.bodies.lock().unwrap().clear();
    let d = w.join("no");
    let a = args(&d, true);
    let a: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
    let (log, _, _) = chat(&f, &format!("{SECRET}|今のは忘れて|いや"), 3, &a, &w, "no");
    assert_eq!(replies(&f).len(), 1);
    assert!(stm(&d).contains(SECRET) && log.contains("消さなかった"));
    // 分からない答え: 消さずに普段どおり答える（LLM に行き、保存される）
    f.bodies.lock().unwrap().clear();
    let d = w.join("other");
    let a = args(&d, true);
    let a: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
    let (log, _, _) = chat(
        &f,
        &format!("{SECRET}|今のは忘れて|明日の天気は？"),
        3,
        &a,
        &w,
        "other",
    );
    assert_eq!(replies(&f).len(), 2);
    assert_eq!(stm(&d).lines().count(), 2);
    assert!(log.contains("答えが分からないので消さずに"));
    // 記録が無い日: 聞き返さない
    let d = w.join("empty");
    let a = args(&d, true);
    let a: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
    let (log, _, _) = chat(&f, "今のは忘れて", 1, &a, &w, "empty");
    assert!(log.contains("今日の会話の記録が無い") && !log.contains("聞き返す"));
    // フラグなし: 頼みも普段の文（LLM に渡り、保存される）
    f.bodies.lock().unwrap().clear();
    let d = w.join("off");
    let a = args(&d, false);
    let a: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
    let (log, _, _) = chat(&f, &format!("{SECRET}|今のは忘れて|うん"), 3, &a, &w, "off");
    assert_eq!(replies(&f).len(), 3);
    assert_eq!(stm(&d).lines().count(), 3);
    assert!(!log.contains("忘れて:"));
    let _ = std::fs::remove_dir_all(&w);
}

#[test]
fn diary_voice_reads_the_vault_without_llm_or_logging_text() {
    const DIARY: &str = "雨の中を歩いて帰ってきたきゃなりーにっき。";
    let w = tmpdir("diaryvoice");
    let f = fake_llm(Some(SUMMARY));
    let vault = w.join("vault");
    std::fs::create_dir_all(vault.join("日記")).unwrap();
    std::fs::create_dir_all(vault.join("週")).unwrap();
    for d in [vault.clone(), vault.join("日記"), vault.join("週")] {
        std::fs::set_permissions(&d, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    }
    let p = vault.join("日記/2026-11-27.md");
    std::fs::write(&p, format!("---\ndate: 2026-11-27\n---\n# 2026-11-27\n\n{DIARY}\n\n## 続きの話\n\n- 歯医者\n")).unwrap();
    std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let args = |d: &Path, on: bool| {
        let mut v: Vec<String> = [
            "--memory-dir",
            d.to_str().unwrap(),
            "--memory-daily",
            "--memory-today",
            "2026-11-28",
            "--memory-dream",
            vault.to_str().unwrap(),
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        if on {
            v.push("--memory-diary-voice".into());
        }
        v
    };
    let d = w.join("on");
    let a = args(&d, true);
    let a: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
    let (log, out, err) = chat(&f, "日記読んで|やあ", 2, &a, &w, "on");
    assert_eq!(replies(&f).len(), 1, "日記の頼みは LLM に渡さない");
    assert!(log.contains("日記: 2026-11-27 を読む") && log.contains("返答の文（日記の読み上げ）"), "{log}");
    for t in [&log, &out, &err] {
        assert!(!t.contains("きゃなりー"), "日記の中身を記録に出さない");
    }
    let stm = std::fs::read_to_string(d.join("stm/2026-11-28.jsonl")).unwrap_or_default();
    assert_eq!(stm.lines().count(), 1, "日記の読み上げは会話に入れない: {stm}");
    f.bodies.lock().unwrap().clear();
    let d = w.join("off");
    let a = args(&d, false);
    let a: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
    let (log, _, _) = chat(&f, "日記読んで", 1, &a, &w, "off");
    assert_eq!(replies(&f).len(), 1, "フラグなしでは普段の文");
    assert!(!log.contains("日記の読み上げ"));
    let _ = std::fs::remove_dir_all(&w);
}

/// r60: `companion memory recall-check`。日付の言葉・点・入れるかだけを出し、要約の本文・語は出さない。何も書き換えない
#[test]
fn recall_check_shows_scores_without_text() {
    let w = tmpdir("rcheck");
    let d = w.join("mem");
    let s = desk_companion_app::memory::Store::open_in(&d, true).unwrap();
    for (date, text) in [
        ("2026-10-20", "おそば屋のきゃなりーで天丼を食べた。"),
        ("2026-11-07", "映画のきゃなりーを見た。"),
    ] {
        s.save_summary(&desk_companion_app::memory::Summary {
            date: date.into(),
            text: text.into(),
            turns: 1,
            ext: None,
        })
        .unwrap();
    }
    let before = std::fs::read_dir(d.join("summary")).unwrap().count();
    let run = |text: &str| {
        let o = Command::new(env!("CARGO_BIN_EXE_companion"))
            .args([
                "memory",
                "recall-check",
                "--text",
                text,
                "--memory-today",
                "2026-11-09",
                "--memory-dir",
            ])
            .arg(&d)
            .output()
            .unwrap();
        assert!(o.status.success());
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
    };
    let out = run("ソバ屋の天丼");
    assert!(out.contains("探す相手 2 件"), "{out}");
    assert!(
        out.contains("20日前\t点 ") && out.contains("入れる") && out.contains("入れる塊: "),
        "{out}"
    );
    assert!(!out.contains("2日前"), "重ならないものは出さない: {out}");
    assert!(
        !out.contains("きゃなりー") && !out.contains("天丼") && !out.contains("ソバ"),
        "本文・語を出さない: {out}"
    );
    let out = run("そば");
    assert!(
        out.contains("入れない（点が足りない）") && out.contains("入れる塊: なし"),
        "{out}"
    );
    assert!(run("やあ").contains("重なる要約は無い"));
    assert_eq!(
        std::fs::read_dir(d.join("summary")).unwrap().count(),
        before
    );
    assert!(!d.join("audit.log").exists(), "書き換えない");
    let _ = std::fs::remove_dir_all(&w);
}
