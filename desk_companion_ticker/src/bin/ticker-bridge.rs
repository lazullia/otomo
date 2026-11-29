//! r154: `ticker-bridge --config FILE [--once] [--dry-run] [--stdout] [--run-for 秒] [--state-file F]` / `ticker-bridge --check-config FILE`。
//! Tech Ticker が書くスナップショット JSON を読み、大きな値動きを本体の `--ext-events` の Unix ソケットへ 1 行 JSON で渡す。
//! 既定はオフ（enabled: false）。記録は標準エラーに件数・銘柄名・種別だけ（価格・騰落率は出さない）。
//! r157: `quota.enabled: true` なら AI の利用枠の残りが少ないときも渡す（記録は種類・識別子・件数だけ）。
use desk_companion_bridge::{Clock, Sink};
use desk_companion_ticker::rules::Engine;
use desk_companion_ticker::state::PersistState;
use desk_companion_ticker::{config, event_line, snapshot, state};
use std::path::Path;
use std::time::{Duration, Instant};

fn log(t0: Instant, m: &str) {
    desk_companion_bridge::log("ticker-bridge", t0, m);
}

fn usage() -> ! {
    eprintln!(
        "使い方: ticker-bridge --config FILE [--once] [--stdout] [--run-for 秒（確かめ用、時計の秒）] [--state-file F]"
    );
    eprintln!(
        "        ticker-bridge --config FILE --dry-run（スナップショットを 1 回読み、出す種別・銘柄名だけを出す。送らない）"
    );
    eprintln!("        ticker-bridge --check-config FILE（ファイルは読まない）");
    std::process::exit(64)
}

fn read_snapshot(path: &str) -> Result<snapshot::Snapshot, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("スナップショットを読めない（{}）", e.kind()))?;
    snapshot::parse(&raw)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (mut cfg_path, mut check, mut once, mut dry, mut stdout, mut run_for) =
        (None, false, false, false, false, None::<f64>);
    let mut state_file: Option<String> = None;
    let mut i = 1;
    while i < a.len() {
        match a[i].as_str() {
            "--config" | "--check-config" => {
                check = a[i] == "--check-config";
                cfg_path = a.get(i + 1).cloned();
                i += 1;
            }
            "--once" => once = true,
            "--dry-run" => dry = true,
            "--stdout" => stdout = true,
            "--run-for" => {
                run_for = a.get(i + 1).and_then(|x| x.parse().ok());
                i += 1;
            }
            "--state-file" => {
                match a.get(i + 1).filter(|x| !x.is_empty()) {
                    Some(x) => state_file = Some(x.clone()),
                    None => usage(),
                }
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
    let mut cfg = config::parse(&src).unwrap_or_else(|e| {
        log(t0, &format!("設定の誤り: {e}"));
        std::process::exit(2)
    });
    if let Some(sf) = state_file {
        cfg.state_file = Some(sf);
    }

    if check {
        for l in config::describe(&cfg) {
            println!("{l}");
        }
        println!("設定は読めた（スナップショットは読んでいない）");
        return;
    }

    let clock = Clock::new(cfg.clock_start, cfg.clock_speed);
    if dry {
        let snap = read_snapshot(&cfg.snapshot_file).unwrap_or_else(|e| {
            log(t0, &e);
            std::process::exit(3)
        });
        let now = clock.now();
        let fresh = snap.is_fresh(now, cfg.max_age_s);
        let with_pct = snap.quotes.iter().filter(|q| q.change_pct.is_some()).count();
        let quota_on = cfg.quota.enabled;
        let quota_fresh = snap.quotas_fresh(now, cfg.quota.max_age_s);
        let mut eng = Engine::new(cfg, PersistState::default());
        let out = eng.tick(now, Some(&snap));
        println!(
            "session_day: {}、market_open: {}、fresh: {}、quiet: {}",
            snap.session_day, snap.market_open, fresh, out.quiet_now
        );
        println!(
            "銘柄: {} 件（騰落率あり {} 件）、保留: {} 件、送る予定: {} 件",
            snap.quotes.len(),
            with_pct,
            out.held_count,
            out.fires.len()
        );
        if quota_on {
            println!(
                "枠: {} 件（飛ばした {} 件）、fresh: {}、保留: {} 件",
                snap.quotas.len(),
                snap.quota_skipped,
                quota_fresh,
                out.quota_held_count
            );
        }
        for f in &out.fires {
            println!("  fire: kind={} entity={} count={}", f.kind, f.entity, f.symbol_count);
        }
        return;
    }

    if !cfg.enabled {
        log(t0, "無効（enabled: false）なので何もしない");
        return;
    }

    let initial_state = match &cfg.state_file {
        None => PersistState::default(),
        Some(p) => match state::load(Path::new(p)) {
            Ok(Some(st)) => {
                log(
                    t0,
                    &if cfg.quota.enabled {
                        format!(
                            "状態を読んだ（発火済み {} 件、保留 {} 件、枠の発火済み {} 件、枠の保留 {} 件）",
                            st.fired.len(),
                            st.pending.len(),
                            st.quota_fired.len(),
                            st.quota_pending.len()
                        )
                    } else {
                        format!(
                            "状態を読んだ（発火済み {} 件、保留 {} 件）",
                            st.fired.len(),
                            st.pending.len()
                        )
                    },
                );
                st
            }
            Ok(None) => {
                log(t0, "状態ファイルはまだ無い（空から始める）");
                PersistState::default()
            }
            Err(e) => {
                log(t0, &format!("状態ファイルが壊れているため初期化: {e}"));
                PersistState::default()
            }
        },
    };

    if clock.simulated {
        log(t0, &format!("時計: 確かめ用（{} 倍）", clock.speed));
    }
    log(t0, &format!("スナップショット: {}", cfg.snapshot_file));
    let quota_on = cfg.quota.enabled;
    if quota_on {
        log(t0, "AI の利用枠の知らせ: オン（r157）");
    }

    let state_path = cfg.state_file.clone();
    let poll_s = cfg.poll_s;
    let socket_path = cfg.socket.clone();
    let snapshot_path = cfg.snapshot_file.clone();
    let mut eng = Engine::new(cfg, initial_state);
    let mut sink = Sink::new(socket_path, stdout);

    let end_at = run_for.map(|r| clock.now() + r);
    let sleep_step = Duration::from_millis(if clock.speed > 1.0 { 10 } else { 250 });
    let mut next_poll = f64::NEG_INFINITY;

    loop {
        let t = clock.now();
        if end_at.is_some_and(|e| t >= e) {
            log(t0, "--run-for の時間が来たので終わる");
            return;
        }
        if t >= next_poll {
            next_poll = t + poll_s;
            let snap = match read_snapshot(&snapshot_path) {
                Ok(s) => Some(s),
                Err(e) => {
                    log(t0, &e);
                    None
                }
            };
            let out = eng.tick(t, snap.as_ref());
            if out.dropped_stale_digest {
                log(t0, "12 時間を過ぎたため保留中の朝まとめを破棄した");
            }
            if quota_on {
                if let Some(n) = snap.as_ref().map(|s| s.quota_skipped).filter(|n| *n > 0) {
                    log(t0, &format!("枠の読みを {n} 件飛ばした（形が違う）"));
                }
                if out.quota_dropped_stale_digest {
                    log(t0, "12 時間を過ぎたため保留中の枠のまとめを破棄した");
                }
                if out.quota_rearmed > 0 {
                    log(t0, &format!("枠を {} 件再武装した", out.quota_rearmed));
                }
            }
            for f in &out.fires {
                let line = event_line(f, t);
                match sink.send_event(&f.event(), &line) {
                    Ok(()) => log(
                        t0,
                        &format!("渡した: {} ({}、{} 件)", f.kind, f.entity, f.symbol_count),
                    ),
                    Err(e) => log(t0, &format!("渡せなかった（捨てた）: {} {e}", f.kind)),
                }
            }
            if let (true, Some(p)) = (out.state_changed, &state_path) {
                if let Err(e) = state::save(Path::new(p), eng.state()) {
                    log(t0, &e);
                }
            }
            if once {
                log(t0, "--once なので 1 回で終わる");
                return;
            }
        }
        std::thread::sleep(sleep_step);
    }
}
