//! r158: `task-runner --config FILE [--once]` / `task-runner --check-config FILE`。
//! 本体の `--task-ask --task-queue DIR` が置いた作業の札を 1 件ずつ claude / agy に渡し、結果を inbox に置く。
//! 既定はオフ: `enabled: false` なら 1 行出して 0 で終わる（札は拾わない）。`--once` は待っている札を全部動かして終わる。
//! 時間の上限は既定なし（`timeout_s` 0）。止めるのは本体の「さっきの依頼やめて」が置く `{id}.cancel`（間の見回りでも拾う）。
//! 公式の `autostart/run-all.sh` が立てる（`keep task`）。始め方は docs/records/history.md の 159 と例の設定（task-runner.example.json）。
use desk_companion_task::{config, guard, unix_now, Lock, Runner};
use std::time::Duration;

fn usage() -> ! {
    eprintln!("使い方: task-runner --config FILE [--once]");
    eprintln!(
        "        task-runner --check-config FILE（設定を読んで場所と数だけ出す。札は拾わない）"
    );
    std::process::exit(64)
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
    let src = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        eprintln!("task-runner: 設定が読めない（{}）", e.kind());
        std::process::exit(2)
    });
    let cfg = config::parse(&src).unwrap_or_else(|e| {
        eprintln!("task-runner: 設定の誤り: {e}");
        std::process::exit(2)
    });
    if check {
        config::describe(&cfg).iter().for_each(|l| println!("{l}"));
        return;
    }
    if !cfg.enabled {
        eprintln!("task-runner: enabled が false（既定）なので、札を拾わずに終わる");
        return;
    }
    let poll = Duration::from_secs(cfg.poll_s);
    let mut r = Runner::new(cfg).unwrap_or_else(|e| {
        eprintln!("task-runner: {e}");
        std::process::exit(2)
    });
    let _lock = Lock::take(&r.cfg.queue_dir).unwrap_or_else(|e| {
        eprintln!("task-runner: {e}");
        std::process::exit(3)
    });
    let _state_lock = if r.cfg.state_shared() {
        if let Err(refusal) = guard::check_state_dir(&r.cfg.state_dir) {
            drop(_lock);
            eprintln!("task-runner: {}", refusal.detail());
            std::process::exit(3)
        }
        match Lock::take(&r.cfg.state_dir) {
            Ok(l) => Some(l),
            Err(e) => {
                drop(_lock);
                eprintln!("task-runner: {e}");
                std::process::exit(3)
            }
        }
    } else {
        None
    };
    r.log.line(&format!(
        "event=up once={once} timeout_s={} max_per_hour={}",
        r.cfg.timeout_s, r.cfg.max_per_hour
    ));
    r.recover(unix_now());
    if r.cfg.sandbox_check && r.cfg.combo_errors().is_empty() {
        let _ = r.probe_gated(unix_now());
    }
    if once {
        let n = r.drain().len();
        r.log.line(&format!("event=down jobs={n}"));
        return;
    }
    loop {
        r.maybe_reprobe(unix_now());
        while r.step(unix_now()).is_some() {}
        // 1 件ずつ順に動かすので、ここでは動いている札は無い（古い終わった札を消すだけ）
        r.recover(unix_now());
        std::thread::sleep(poll);
    }
}
