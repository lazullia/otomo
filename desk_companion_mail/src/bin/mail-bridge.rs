//! r42: `mail-bridge --config FILE [--once] [--dry-run] [--stdout] [--run-for 秒] [--state-file F]` / `mail-bridge --check-config FILE`。
//! ローカルの .eml / Maildir の新着を見て、本体の `--ext-events` の Unix ソケットへ 1 行 JSON で渡す。既定はオフ（enabled: false）。
//! 記録は標準エラーに時刻・数・匿名 ID・理由コードだけ（件名・本文・アドレス・URL は出さない）。
use desk_companion_bridge::{unix_now, Sink};
use desk_companion_mail::config::Source;
use desk_companion_mail::imap::{self, ImapSource, Status};
use desk_companion_mail::scan::{Counts, Found};
use desk_companion_mail::{config, describe, mime, rules, scan::Scanner, Bridge, Decision};
use std::time::{Duration, Instant};

/// 1 日の区切り（JST の日付）
fn day_of(t: f64) -> i64 {
    ((t + 9.0 * 3600.0) / 86400.0).floor() as i64
}

fn log(t0: Instant, m: &str) {
    desk_companion_bridge::log("mail-bridge", t0, m);
}

fn usage() -> ! {
    eprintln!("使い方: mail-bridge --config FILE [--once] [--stdout] [--run-for 秒] [--state-file F（r106: IMAP の最後の UID を 0600 で書き、起動し直しても続きから。設定の source.state_file より優先）]");
    eprintln!("        mail-bridge --config FILE --dry-run（ローカルは全部、IMAP は新しい方から max_per_poll 通を 1 通ずつ判定して、ファイル名・匿名 ID・判定・理由コードだけを出す。送らない）");
    eprintln!("        mail-bridge --check-config FILE（数だけを出す）");
    std::process::exit(64)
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
    // r106: --state-file は設定の source.state_file より優先（IMAP のときだけ意味がある）
    if let (Some(sf), Source::Imap(i)) = (&state_file, &mut cfg.source) {
        i.state_file = Some(sf.clone());
    }
    if check {
        for l in config::describe(&cfg) {
            println!("{l}");
        }
        if let Source::Imap(i) = &cfg.source {
            match imap::read_password(&i.password_file) {
                Ok(_) => println!("パスワードのファイル: あり、権限 OK（中身は出さない）"),
                Err(e) => {
                    println!("パスワードのファイル: {e}");
                    std::process::exit(2)
                }
            }
        }
        println!("設定は読めた（メールは読んでいない・接続していない）");
        return;
    }
    let salt = (unix_now() * 1e6) as u64 ^ u64::from(std::process::id());
    let mut src = match &cfg.source {
        Source::Local => Src::Local(Scanner::new(cfg.dirs.clone(), cfg.max_bytes)),
        Source::Imap(i) => match ImapSource::new(i.clone()) {
            Ok(x) => Src::Imap(Box::new(x)),
            Err(e) => {
                log(t0, &format!("IMAP を使えない: {e}"));
                std::process::exit(2)
            }
        },
    };
    if dry {
        // 判定だけ（1 通ずつ別に判定する: 間隔・上限は数えない。送らない）
        let (found, c) = match &mut src {
            Src::Local(sc) => sc.scan(false),
            Src::Imap(im) => match im.dry() {
                Ok((f, mut c)) => {
                    // 2026-11-11: 読めなかった分も数に入れる（中身が取れないと黙って「計 0 通」になっていた）
                    c.files = f.len() + c.unreadable;
                    (f, c)
                }
                Err(e) => {
                    log(
                        t0,
                        &format!(
                            "IMAP で取れない: {}（curl の終了コード {}）",
                            imap::reason(e.code),
                            e.code
                        ),
                    );
                    std::process::exit(3)
                }
            },
        };
        let now = unix_now();
        let mut n = [0usize; 4];
        for f in &found {
            let name = f
                .path
                .file_name()
                .map(|x| x.to_string_lossy().to_string())
                .unwrap_or_default();
            match mime::parse(&f.raw) {
                Ok(m) => {
                    let mut br = Bridge::new(cfg.clone(), salt);
                    let v = rules::classify(&br.cfg, &m);
                    let out = br.decide(&v, now, day_of(now));
                    n[match out.decision {
                        Decision::Notify => 0,
                        Decision::Suspicious => 1,
                        Decision::Skip(_) => 2,
                    }] += 1;
                    println!("{name}\t{}\t{}", out.id, describe(&v, &out.decision));
                }
                Err(_) => {
                    n[3] += 1;
                    println!("{name}\t-\tnone(parse) 読めないので知らせない");
                }
            }
        }
        println!(
            "計 {} 通: notify {}、suspicious {}、none {}、読めない {}（大きすぎ {}、開けない {}）",
            c.files, n[0], n[1], n[2], n[3], c.too_big, c.unreadable
        );
        return;
    }
    if !cfg.enabled {
        log(t0, "無効（enabled: false）なので何もしない");
        return;
    }
    let skip_existing = !cfg.notify_existing;
    let scan_every = Duration::from_secs_f64(cfg.scan_s);
    let mut sink = Sink::new(cfg.socket.clone(), stdout);
    let mut br = Bridge::new(cfg, salt);
    let end_at = run_for.map(|r| Instant::now() + Duration::from_secs_f64(r));
    match &src {
        Src::Local(_) => log(
            t0,
            &format!("見るフォルダ {} 個（中身は出さない）", br.cfg.dirs.len()),
        ),
        Src::Imap(im) => {
            log(t0, "取り口: IMAP（読み取りだけ。接続先は出さない）");
            log(
                t0,
                match im.state_load {
                    imap::StateLoad::Off => "IMAP: 状態ファイルなし（メモリだけ。起動し直すと UIDNEXT から）",
                    imap::StateLoad::Loaded(..) => "IMAP: 状態ファイルから続きを見る",
                    imap::StateLoad::Missing => "IMAP: 状態ファイルがまだ無い（UIDNEXT から始める。過去のメールは流さない）",
                    imap::StateLoad::Broken => "IMAP: 状態ファイルが読めない・壊れている・別の口座のもの（UIDNEXT から始め、書き直す。過去のメールは流さない）",
                },
            );
        }
    }
    let mut save_errors = 0;
    let mut first_imap = true;
    loop {
        let (first, found, c): (bool, Vec<Found>, Counts) = match &mut src {
            Src::Local(sc) => {
                let first = !sc.started;
                let (f, c) = sc.scan(skip_existing);
                (first, f, c)
            }
            Src::Imap(im) => {
                let (f, c, st) = im.poll(unix_now(), once, skip_existing);
                let mut first = false;
                match st {
                    Status::Idle | Status::Stopped => {}
                    Status::Baseline => first = true,
                    Status::Ok => {
                        if first_imap && !skip_existing {
                            first = true;
                        }
                        if c.files > 0 {
                            log(t0, &format!("IMAP: 新着 {} 通（取れた {}、取れない {}、上限で切った {}）", c.files, c.new, c.unreadable, c.too_big));
                        }
                    }
                    Status::UidValidityChanged => log(t0, "IMAP: UIDVALIDITY が変わったので、今ある分を既読にし直した"),
                    Status::Failed(r, code) => log(t0, &format!("IMAP: 取れない {r}（curl の終了コード {code}）。間隔を伸ばす")),
                    Status::StoppedAuth => log(t0, "IMAP: auth_failed が続いたので見回りを止めた（話さない。設定を確かめて起動し直す）"),
                }
                if im.save_errors > save_errors {
                    save_errors = im.save_errors;
                    log(t0, &format!("IMAP: 状態ファイルを書けない（{save_errors} 回目。見回りは続ける。起動し直すと UIDNEXT から）"));
                }
                if !matches!(
                    st,
                    Status::Idle | Status::Failed(..) | Status::Stopped | Status::StoppedAuth
                ) {
                    first_imap = false;
                }
                (first, f, c)
            }
        };
        if first {
            log(
                t0,
                &format!(
                    "起動時: {} 通（{}）",
                    c.files,
                    if skip_existing {
                        "既読として扱う"
                    } else {
                        "知らせる対象にする"
                    }
                ),
            );
        }
        for f in found {
            let now = unix_now();
            let Ok(m) = mime::parse(&f.raw) else {
                log(t0, "新着 1 通: 読めないので知らせない");
                continue;
            };
            let v = rules::classify(&br.cfg, &m);
            let out = br.decide(&v, now, day_of(now));
            let note = describe(&v, &out.decision);
            match out.line {
                Some(l) => match sink.send(&l) {
                    Ok(()) => log(
                        t0,
                        &format!("新着 {:016x}: 渡した（送り主 {}）{note}", f.key, out.id),
                    ),
                    Err(e) => log(
                        t0,
                        &format!("新着 {:016x}: 渡せなかった（捨てた）{e}", f.key),
                    ),
                },
                None => log(
                    t0,
                    &format!("新着 {:016x}: 送り主 {} {note}", f.key, out.id),
                ),
            }
        }
        if once {
            return;
        }
        let wake = Instant::now()
            + match src {
                Src::Local(_) => scan_every,
                Src::Imap(_) => Duration::from_secs(1),
            };
        loop {
            let t = Instant::now();
            if end_at.is_some_and(|e| t >= e) {
                log(t0, "--run-for の時間が来たので終わる");
                return;
            }
            if t >= wake {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

enum Src {
    Local(Scanner),
    Imap(Box<ImapSource>),
}
