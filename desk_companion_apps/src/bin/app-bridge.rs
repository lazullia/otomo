use desk_companion_apps::engine::Engine;
use desk_companion_apps::{config, event_line, probe};
use desk_companion_bridge::{Clock, Sink};
use std::time::{Duration, Instant};

fn log(t0: Instant, m: &str) {
    desk_companion_bridge::log("app-bridge", t0, m);
}

fn usage() -> ! {
    eprintln!("使い方: app-bridge --config FILE [--stdout] [--run-for 秒（確かめ用、時計の秒）]");
    eprintln!("        app-bridge --config FILE --dry-run（前面のアプリと操作なしの秒を 1 回読んで出す。送らない）");
    eprintln!("        app-bridge --check-config FILE");
    std::process::exit(64)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (mut cfg_path, mut check, mut dry, mut stdout, mut run_for) =
        (None, false, false, false, None::<f64>);
    let mut i = 1;
    while i < a.len() {
        match a[i].as_str() {
            "--config" | "--check-config" => {
                check = a[i] == "--check-config";
                cfg_path = a.get(i + 1).cloned();
                i += 1;
            }
            "--dry-run" => dry = true,
            "--stdout" => stdout = true,
            "--run-for" => {
                run_for = a.get(i + 1).and_then(|x| x.parse().ok());
                i += 1;
            }
            _ => usage(),
        }
        i += 1;
    }
    let Some(path) = cfg_path else { usage() };
    let t0 = Instant::now();
    let src = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        log(t0, &format!("設定が読めない（{}）", e.kind()));
        std::process::exit(2)
    });
    let cfg = config::parse(&src).unwrap_or_else(|e| {
        log(t0, &format!("設定の誤り: {e}"));
        std::process::exit(2)
    });

    if check {
        for l in config::describe(&cfg) {
            println!("{l}");
        }
        println!("設定は読めた（前面のアプリは読んでいない）");
        return;
    }

    if dry {
        let s = probe::sample();
        let eng = Engine::new(cfg);
        match &s.front {
            None => println!("前面のアプリ: 読めない"),
            Some(f) => {
                let r = eng.rule_for(f);
                println!(
                    "前面のアプリ: {}（{}）、一覧: {}",
                    f.name,
                    f.bundle,
                    match &r {
                        Some(r) if r.watch => format!("あり（{}、見るもの）", r.say),
                        Some(r) => format!("あり（{}）", r.say),
                        None => "なし（数えない）".to_string(),
                    }
                );
            }
        }
        println!("操作なし: {:.0} 秒", s.idle_s);
        return;
    }

    if !cfg.enabled {
        log(t0, "無効（enabled: false）なので何もしない");
        return;
    }

    let clock = Clock::new(cfg.clock_start, cfg.clock_speed);
    if clock.simulated {
        log(t0, &format!("時計: 確かめ用（{} 倍）", clock.speed));
    }
    let poll_s = cfg.poll_s;
    let mut sink = Sink::new(cfg.socket.clone(), stdout);
    let mut eng = Engine::new(cfg);
    let end_at = run_for.map(|r| clock.now() + r);
    let sleep_step = Duration::from_millis(if clock.speed > 1.0 { 10 } else { 500 });
    let mut next_poll = f64::NEG_INFINITY;
    log(t0, "前面のアプリの名前と使った時間だけを見る（画面は読まない）");

    loop {
        let t = clock.now();
        if end_at.is_some_and(|e| t >= e) {
            log(t0, "--run-for の時間が来たので終わる");
            return;
        }
        if t >= next_poll {
            next_poll = t + poll_s;
            let s = probe::sample();
            for f in eng.tick(t, &s) {
                let line = event_line(&f, t);
                match sink.send_event(&f.event(), &line) {
                    Ok(()) => log(t0, &format!("渡した: {} ({})", f.kind, f.entity)),
                    Err(e) => log(t0, &format!("渡せなかった（捨てた）: {} {e}", f.kind)),
                }
            }
        }
        std::thread::sleep(sleep_step);
    }
}
