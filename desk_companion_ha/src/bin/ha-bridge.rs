//! r36: `ha-bridge --config FILE [--stdout]`。HA の WebSocket に外向きにつなぎ、ルールに合ったイベントを本体の
//! `--ext-events` の Unix ソケットへ 1 行 JSON で渡す。`--stdout` なら本体へは渡さず標準出力に書く（確かめ用）。
//! 記録は標準エラーに数と種類だけ（トークンは出さない）。
//! r41: `ha-bridge --check-config FILE` はファイルだけを見る（つながない、トークンを読まない、何も送らない）。
//! r56: `ha-bridge --config FILE --dry-run [--replay 台本]` もつながない・トークンを読まない・送らない。設定を起動と同じ
//! 読み方で読み、ルールの数・種類を出す。台本（`ha_mock/script-*.json` の形）があれば、本番と同じルールに通して
//! 出すはずのルール名・種類・値を標準出力へ。`--once` は持たない（HA は流れを受け続ける作りで、「1 回」の区切りが無い）。
use desk_companion_bridge::{Clock, Sink};
use desk_companion_ha::{config, ha, rules::Engine, token, ws};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_sig: i32) {
    STOP.store(true, Ordering::Relaxed);
}

#[cfg(unix)]
fn install_signal_handlers() {
    extern "C" {
        fn signal(sig: i32, handler: usize) -> usize;
    }
    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    // SAFETY: `on_signal` only stores to an `AtomicBool` (async-signal-safe).
    unsafe {
        signal(SIGINT, on_signal as *const () as usize);
        signal(SIGTERM, on_signal as *const () as usize);
    }
}

#[cfg(not(unix))]
fn install_signal_handlers() {}

fn log(t0: Instant, m: &str) {
    desk_companion_bridge::log("ha-bridge", t0, m);
}

fn usage() -> ! {
    eprintln!("使い方: ha-bridge --config FILE [--stdout]");
    eprintln!("       ha-bridge --check-config FILE");
    eprintln!("       ha-bridge --config FILE --dry-run [--replay 台本.json]（つながない・トークンを読まない・送らない。数・種類・値だけ）");
    eprintln!(
        "トークンは環境変数 HA_TOKEN か設定の token_file（--check-config はトークンを読まない）"
    );
    eprintln!("--check-config の終了: 正常 0、警告だけ 0、エラー 2");
    std::process::exit(2);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut cfg_path = None;
    let mut check_path = None;
    let mut stdout = false;
    let mut dry = false;
    let mut replay = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--config" => {
                cfg_path = args.get(i + 1).cloned();
                i += 1;
            }
            "--check-config" => {
                check_path = args.get(i + 1).cloned();
                i += 1;
            }
            "--stdout" => stdout = true,
            "--dry-run" => dry = true,
            "--replay" => {
                replay = args.get(i + 1).cloned();
                i += 1;
            }
            _ => usage(),
        }
        i += 1;
    }
    if let Some(cp) = check_path {
        // 追加の確かめ。ここまでで終わり、下の起動（接続・トークン・送信）には進まない
        let src = match std::fs::read_to_string(&cp) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("設定を読めない（{}）", e.kind());
                std::process::exit(2);
            }
        };
        let c = config::check(&src);
        print!("{}", c.render());
        std::process::exit(c.exit_code());
    }
    let t0 = Instant::now();
    let Some(cp) = cfg_path else {
        usage();
    };
    let cfg = match std::fs::read_to_string(&cp)
        .map_err(|e| format!("設定を読めない（{}）", e.kind()))
        .and_then(|s| config::parse(&s))
    {
        Ok(c) => c,
        Err(e) => {
            log(t0, &format!("設定: {e}"));
            std::process::exit(2);
        }
    };
    if replay.is_some() && !dry {
        usage();
    }
    if dry {
        // ここで終わる。下のトークン・接続・送信には進まない
        for l in desk_companion_ha::dry::describe(&cfg) {
            println!("{l}");
        }
        if let Some(rp) = replay {
            let r = std::fs::read_to_string(&rp)
                .map_err(|e| format!("台本を読めない（{}）", e.kind()))
                .and_then(|s| {
                    let start = cfg
                        .clock_start
                        .unwrap_or_else(desk_companion_bridge::unix_now);
                    desk_companion_ha::dry::replay(&cfg, &s, start)
                });
            match r {
                Ok(r) => {
                    for l in desk_companion_ha::dry::render(&r) {
                        println!("{l}");
                    }
                }
                Err(e) => {
                    log(t0, &e);
                    std::process::exit(2);
                }
            }
        }
        println!("設定は読めた（HA にはつないでいない・本体へは送っていない）");
        return;
    }
    let (tok, warns) = match token::load(std::env::var("HA_TOKEN").ok(), cfg.token_file.as_deref())
    {
        Ok(x) => x,
        Err(e) => {
            log(t0, &e);
            std::process::exit(2);
        }
    };
    for w in warns {
        log(t0, &format!("警告: {w}"));
    }
    let (host, port, path) = ws::parse_url(&cfg.url).unwrap_or_else(|e| {
        log(t0, &e);
        std::process::exit(2)
    });
    let mut engines: Vec<Engine> = cfg.rules.iter().cloned().map(Engine::new).collect();
    let mut sink = Sink::new(cfg.socket.clone(), stdout);
    log(
        t0,
        &format!(
            "始める: {host}:{port}{path}、ルール {} 個、渡し先 {}",
            engines.len(),
            if stdout {
                "標準出力"
            } else {
                "本体のソケット"
            }
        ),
    );
    // r37: 確かめ用の時計（clock.speed 倍。90 分・3 時間を実時間で待たずに確かめる）
    let clock = Clock::new(cfg.clock_start, cfg.clock_speed);
    let c_speed = clock.speed;
    let unix_now = move || clock.now();
    if clock.simulated {
        log(t0, &format!("時計: 確かめ用（{c_speed} 倍）"));
    }
    let poll_ms = if c_speed > 1.0 { 20 } else { 200 };
    let mut backoff = cfg.backoff_min_s;
    install_signal_handlers();
    let mut fires = 0usize;
    loop {
        if STOP.load(Ordering::Relaxed) {
            log(t0, &format!("合図を受けて終わる（出した数 {fires}）"));
            break;
        }
        let res = (|| -> Result<(), String> {
            let addr = (host.as_str(), port)
                .to_socket_addrs()
                .map_err(|e| format!("名前を引けない（{}）", e.kind()))?
                .next()
                .ok_or("アドレスが無い")?;
            let s = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
                .map_err(|e| format!("つながらない（{}）", e.kind()))?;
            s.set_read_timeout(Some(Duration::from_secs(5))).ok();
            let mut c = ws::Client::handshake(s, &host, port, &path)?;
            c.s.set_read_timeout(Some(Duration::from_millis(poll_ms)))
                .ok();
            log(t0, "つながった（WebSocket）");
            let mut sess = ha::Session::default();
            let mut last_rx = Instant::now();
            let mut last_ping = Instant::now();
            loop {
                if STOP.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let now = unix_now();
                for g in engines.iter_mut() {
                    if let Some(f) = g.tick(now) {
                        fires += 1;
                        if let Some(n) = g.last_note.take() {
                            log(t0, &format!("{}: {n}", g.rule.name));
                        }
                        log(t0, &format!("出す: {}（{}、{}）", f.rule, f.kind, f.value));
                        if let Err(e) = sink.send_event(&f.event(), &ha::event_line(&f, now)) {
                            log(t0, &format!("{e}。このイベントは捨てた"));
                            if f.kind == "morning" {
                                // r38: 本体へ渡せなかった朝の一言は「今日は済み」にしない
                                g.morning_undo(now);
                                log(t0, "朝の一言を渡せなかったので、今日の朝はまだ済んでいないことにした");
                            }
                        }
                    } else if let Some(n) = g.last_note.take() {
                        log(t0, &format!("{}: {n}", g.rule.name));
                    }
                }
                if last_ping.elapsed().as_secs_f64() >= cfg.ping_s {
                    last_ping = Instant::now();
                    if let Some(p) = sess.ping() {
                        c.send_text(&p)
                            .map_err(|e| format!("ping を送れない（{}）", e.kind()))?;
                    }
                }
                if last_rx.elapsed().as_secs_f64() > cfg.ping_s * 3.0 {
                    return Err("しばらく何も届かない（pong も無い）".into());
                }
                let Some(m) = c.poll()? else { continue };
                last_rx = Instant::now();
                match m {
                    ws::Incoming::Close => return Err("相手が切った".into()),
                    ws::Incoming::Ping(_) | ws::Incoming::Pong => {}
                    ws::Incoming::Text(t) => {
                        for o in sess.on_text(&t, &tok, &mut engines, now) {
                            match o {
                                ha::Out::Send(s) => c
                                    .send_text(&s)
                                    .map_err(|e| format!("送れない（{}）", e.kind()))?,
                                ha::Out::Log(l) => {
                                    if l.starts_with("認証できた") {
                                        backoff = cfg.backoff_min_s;
                                    }
                                    log(t0, &l)
                                }
                                ha::Out::Fatal(f) => {
                                    log(t0, &f);
                                    std::process::exit(3);
                                }
                                ha::Out::Fire(f) => {
                                    fires += 1;
                                    log(
                                        t0,
                                        &format!("出す: {}（{}、{}）", f.rule, f.kind, f.value),
                                    );
                                    if let Err(e) =
                                        sink.send_event(&f.event(), &ha::event_line(&f, now))
                                    {
                                        log(t0, &format!("{e}。このイベントは捨てた"));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        })();
        if let Err(e) = res {
            log(
                t0,
                &format!("切れた: {e}。{backoff:.1} 秒後につなぎ直す（出した数 {fires}）"),
            );
        }
        if STOP.load(Ordering::Relaxed) {
            log(t0, &format!("合図を受けて終わる（出した数 {fires}）"));
            break;
        }
        let until = Instant::now() + Duration::from_secs_f64(backoff);
        while Instant::now() < until && !STOP.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
        }
        backoff = (backoff * 2.0).min(cfg.backoff_max_s);
    }
}
