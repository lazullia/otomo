//! r41: `cal-bridge --config FILE [--stdout] [--run-for 秒]` / `cal-bridge --check-config FILE`。
//! r56: `--once`（1 回取りに行き、今の時刻で 1 回判定して終わる。取れなければ終了 3）と
//! `--dry-run [--hours N]`（1 回読んで、この先 N 時間（既定 24）に渡すはずの種類と時刻を標準出力へ。送らない。
//! `enabled: false` でも動く。予定名・URL は出さない。取れなければ終了 3）。
//! 予定（ICS）を読み、「予定の N 分前」を本体の `--ext-events` の Unix ソケットへ 1 行 JSON で渡す。既定はオフ（enabled: false）。
//! 記録は標準エラーに時刻・数・種類だけ（予定名・URL は出さない）。`--run-for` は確かめ用（時計の秒で止まる）。
use desk_companion_bridge::{Clock, Sink};
use desk_companion_cal::{config, event_line, fetch, ics, rules::Engine};
use std::time::{Duration, Instant};

fn log(t0: Instant, m: &str) {
    desk_companion_bridge::log("cal-bridge", t0, m);
}

fn usage() -> ! {
    eprintln!(
        "使い方: cal-bridge --config FILE [--once] [--stdout] [--run-for 秒（確かめ用、時計の秒）]"
    );
    eprintln!("        cal-bridge --config FILE --dry-run [--hours N]（1 回読んで、この先 N 時間（既定 24）に渡すはずの数・種類・時刻だけを出す。送らない。URL・予定名は出さない）");
    eprintln!("        cal-bridge --check-config FILE（ネットワークなし。URL・予定名は出さない）");
    std::process::exit(64)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (mut cfg_path, mut check, mut stdout, mut run_for) = (None, false, false, None::<f64>);
    let (mut once, mut dry, mut hours) = (false, false, 24.0f64);
    let mut i = 1;
    while i < a.len() {
        match a[i].as_str() {
            "--config" | "--check-config" => {
                check = a[i] == "--check-config";
                cfg_path = a.get(i + 1).cloned();
                i += 1;
            }
            "--stdout" => stdout = true,
            "--once" => once = true,
            "--dry-run" => dry = true,
            "--hours" => {
                hours = a
                    .get(i + 1)
                    .and_then(|x| x.parse().ok())
                    .filter(|h: &f64| *h > 0.0 && *h <= 24.0 * 14.0)
                    .unwrap_or_else(|| usage());
                i += 1;
            }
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
        println!("設定は読めた（ネットワークには出ていない）");
        return;
    }
    let clock = Clock::new(cfg.clock_start, cfg.clock_speed);
    if dry {
        // 判定だけ（送らない。enabled に関わらず動く。ソケットには触らない）
        let start = Instant::now();
        let text = fetch::fetch(&cfg.source, &cfg.curl).unwrap_or_else(|e| {
            log(t0, &format!("予定を読めない: {e}"));
            std::process::exit(3)
        });
        let ms = start.elapsed().as_millis();
        let s = desk_companion_cal::dry::simulate(
            &text,
            &cfg,
            clock.now() as i64,
            (hours * 3600.0) as i64,
        );
        for l in desk_companion_cal::dry::render(&s, ms) {
            println!("{l}");
        }
        return;
    }
    if !cfg.enabled {
        log(t0, "無効（enabled: false）なので何もしない");
        return;
    }
    let off = cfg.utc_offset_min * 60;
    let zone = ics::Zone {
        offset_s: off,
        tzids: cfg.tzids.clone(),
    };
    let speed = clock.speed;
    let now = move || clock.now();
    if clock.simulated {
        log(t0, &format!("時計: 確かめ用（{speed} 倍）"));
    }
    log(t0, &format!("予定の取り元: {}", cfg.source.describe()));
    let mut eng = Engine::new(cfg.pre.clone(), cfg.meeting.clone());
    let mut sink = Sink::new(cfg.socket.clone(), stdout);
    let mut events: Vec<ics::Event> = Vec::new();
    let mut last_load = f64::NEG_INFINITY;
    let mut errs = 0u32;
    let mut last_agenda = String::new();
    let poll = Duration::from_millis(if speed > 1.0 { 10 } else { 250 });
    let end_at = run_for.map(|r| now() + r);
    loop {
        let t = now();
        if end_at.is_some_and(|e| t >= e) {
            log(t0, "--run-for の時間が来たので終わる");
            return;
        }
        // 取り直しの間隔: 失敗が続いたら伸ばす（最大 8 倍）
        if t - last_load >= cfg.reload_s * f64::from(1u32 << errs.min(3)) {
            last_load = t;
            match fetch::fetch(&cfg.source, &cfg.curl) {
                Ok(text) => {
                    errs = 0;
                    let p = ics::parse(&text, &zone);
                    for w in &p.warnings {
                        log(t0, &format!("警告: {w}"));
                    }
                    events = p.events;
                    let n = ics::occurrences(&events, t as i64 - 86400, t as i64 + 2 * 86400).len();
                    log(
                        t0,
                        &format!(
                            "予定を読んだ: {} 件（前後 2 日に {n} 回）、警告 {}",
                            events.len(),
                            p.warnings.len()
                        ),
                    );
                }
                // 取れなければ前の予定のまま（オフライン）
                Err(e) => {
                    if once {
                        log(t0, &format!("予定を読めない（--once なので終わる）: {e}"));
                        std::process::exit(3)
                    }
                    errs += 1;
                    log(t0, &format!("予定を読めない（前の予定のまま）: {e}"));
                }
            }
        }
        let ti = t as i64;
        let occ = ics::occurrences(&events, ti - 86400, ti + 2 * 86400);
        // r103: 今日の予定の書き出し（読み直しのたびと、日付が変わったとき。中身が変わったときだけ書く。
        // 同じ中身ならファイルも読まない）
        if let Some(a) = &cfg.agenda {
            let body = desk_companion_cal::agenda::render(&occ, ti, off, a.include_title);
            if body != last_agenda {
                match desk_companion_cal::agenda::write_if_changed(&a.file, &body) {
                    Ok(n) => {
                        if let Some(n) = n {
                            log(t0, &format!("今日の予定を書き出した（{n} 件）"));
                        }
                        last_agenda = body;
                    }
                    Err(e) => log(t0, &format!("今日の予定を書き出せない（{}）", e.kind())),
                }
            }
        }
        for f in eng.tick(ti, &occ, off) {
            if f.kind.is_empty() {
                log(t0, &f.note);
                continue;
            }
            let line = event_line(&f, t);
            match sink.send_event(&f.event(), &line) {
                Ok(()) => log(t0, &format!("渡した: {}（{}）{}", f.kind, f.value, f.note)),
                Err(e) => log(t0, &format!("渡せなかった（捨てた）: {} {e}", f.kind)),
            }
        }
        if once {
            log(t0, "--once なので 1 回で終わる");
            return;
        }
        std::thread::sleep(poll);
    }
}
