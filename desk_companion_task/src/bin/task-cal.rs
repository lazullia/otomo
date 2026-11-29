//! `task-cal --config FILE [--once]` / `task-cal --check-config FILE`。
//! task-runner の札の置き場を見て、作業の状態を Google カレンダーの予定にする（既定オフ。docs/task-cal.md）。
//! `--once` は 1 回だけ見て書いて終わる（試しに使う）。
use desk_companion_task::cal::{config, gcal, Log, Syncer};
use desk_companion_task::{make_private_dir, unix_now, Lock};
use std::time::Duration;

fn usage() -> ! {
    eprintln!("使い方: task-cal --config FILE [--once]");
    eprintln!("        task-cal --check-config FILE（設定と鍵を読んで場所だけ出す。書かない）");
    std::process::exit(64)
}

fn die(m: &str, code: i32) -> ! {
    eprintln!("task-cal: {m}");
    std::process::exit(code)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (mut path, mut check, mut once) = (None, false, false);
    let mut i = 1;
    while i < a.len() {
        match a[i].as_str() {
            "--config" | "--check-config" => {
                check = a[i] == "--check-config";
                path = a.get(i + 1).cloned();
                i += 1;
            }
            "--once" => once = true,
            _ => usage(),
        }
        i += 1;
    }
    let Some(path) = path else { usage() };
    let src = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| die(&format!("設定が読めない（{}）", e.kind()), 2));
    let cfg = config::parse(&src).unwrap_or_else(|e| die(&format!("設定の誤り: {e}"), 2));
    if !cfg.enabled && !check {
        eprintln!("task-cal: enabled が false（既定）なので、何もしないで終わる");
        return;
    }
    let key = gcal::read_key(&cfg.key_file).unwrap_or_else(|e| die(&e, 2));
    if check {
        config::describe(&cfg).iter().for_each(|l| println!("{l}"));
        // カレンダーの共有先に入れるのはこのアドレス
        println!("service_account={}", key.client_email);
        return;
    }
    make_private_dir(&cfg.state_dir)
        .unwrap_or_else(|e| die(&format!("state_dir を作れない（{}）", e.kind()), 2));
    let _lock = Lock::take(&cfg.state_dir).unwrap_or_else(|e| die(&e, 3));
    let log = Log::open(cfg.log_file.as_deref())
        .unwrap_or_else(|e| die(&format!("記録を開けない（{}）", e.kind()), 2));
    let http = gcal::Curl {
        curl: cfg.curl_bin.clone(),
        openssl: cfg.openssl_bin.clone(),
        tmp_dir: cfg.state_dir.join("tmp"),
    };
    let client = gcal::Client::new(http, key, cfg.calendar_id.clone());
    let poll = Duration::from_secs(cfg.poll_s);
    let mut s = Syncer::new(cfg, client, log);
    s.log.line(&format!("event=up once={once} known={}", s.tracks.len()));
    loop {
        s.step(unix_now());
        if once {
            s.log.line("event=down");
            return;
        }
        std::thread::sleep(poll);
    }
}
